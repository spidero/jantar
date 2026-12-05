//! Wallpaper images are decoded and scaled on a worker thread, never in the event loop.
//!
//! The worker writes the finished `Xrgb8888` pixels straight into a memfd, row by row, so
//! the event loop only has to wrap the file in a `wl_shm_pool` — no copy, and no full-size
//! buffer in the process heap. The thread starts with the first job and ends after a
//! minute without work, so a plain-color desktop keeps a single thread.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant};

use image::{DynamicImage, ImageDecoder, ImageReader};
use jantar_config::{Color, Fit};
use smithay_client_toolkit::reexports::calloop::channel::Sender;

use crate::fit::{self, Rgb};

/// Everything that decides the pixels of a wallpaper buffer.
#[derive(Debug, Clone, PartialEq)]
pub struct Key {
    pub path: PathBuf,
    /// Buffer size in device pixels.
    pub size: (u32, u32),
    pub fit: Fit,
    pub color: Color,
}

pub struct Job {
    pub id: u64,
    pub key: Key,
}

/// A finished buffer: `Xrgb8888`, stride `size.0 * 4`.
pub struct Frame {
    pub file: File,
    pub size: (u32, u32),
}

pub struct Done {
    pub id: u64,
    pub result: Result<Frame, String>,
}

/// Idle time after which the worker thread exits (it is restarted on demand).
const IDLE_EXIT: Duration = Duration::from_secs(60);

pub struct Loader {
    done: Sender<Done>,
    worker: Option<Worker>,
    next_id: u64,
}

/// The running image thread: its job queue and whether it still takes jobs. Jobs are
/// sent while holding `accepting`, and the thread clears it (after checking the queue is
/// empty) under the same lock before exiting, so no job can slip in as it leaves.
struct Worker {
    jobs: mpsc::Sender<Job>,
    accepting: Arc<Mutex<bool>>,
}

fn lock(m: &Mutex<bool>) -> MutexGuard<'_, bool> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Loader {
    pub fn new(done: Sender<Done>) -> Self {
        Self {
            done,
            worker: None,
            next_id: 1,
        }
    }

    /// Queue a job; returns its id (results arrive on the channel given to `new`).
    pub fn submit(&mut self, key: Key) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let job = Job { id, key };
        // The worker may have exited after idling: start a new one.
        if self.worker.as_ref().is_none_or(|w| !*lock(&w.accepting)) {
            self.worker = self.spawn();
        }
        if let Some(w) = &self.worker {
            let accepting = lock(&w.accepting);
            if *accepting && w.jobs.send(job).is_ok() {
                return id;
            }
        }
        let _ = self.done.send(Done {
            id,
            result: Err("cannot start the image thread".into()),
        });
        id
    }

    fn spawn(&self) -> Option<Worker> {
        let (tx, rx) = mpsc::channel::<Job>();
        let accepting = Arc::new(Mutex::new(true));
        let done = self.done.clone();
        let flag = Arc::clone(&accepting);
        let spawned = std::thread::Builder::new()
            .name("jantar-images".into())
            .spawn(move || {
                log::debug!("image thread started");
                loop {
                    let job = match rx.recv_timeout(IDLE_EXIT) {
                        Ok(job) => job,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            let mut accepting = lock(&flag);
                            match rx.try_recv() {
                                // Sent just before the timeout: do it, then idle again.
                                Ok(job) => job,
                                Err(_) => {
                                    *accepting = false;
                                    break;
                                }
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                    let started = Instant::now();
                    let result = render(&job.key);
                    match &result {
                        Ok(_) => log::debug!(
                            "wallpaper {} -> {}x{} in {} ms",
                            job.key.path.display(),
                            job.key.size.0,
                            job.key.size.1,
                            started.elapsed().as_millis()
                        ),
                        Err(e) => log::debug!("wallpaper {}: {e}", job.key.path.display()),
                    }
                    if done.send(Done { id: job.id, result }).is_err() {
                        break;
                    }
                }
                log::debug!("image thread idle, exiting");
            });
        match spawned {
            Ok(_) => Some(Worker { jobs: tx, accepting }),
            Err(e) => {
                log::error!("cannot start the image thread: {e}");
                None
            }
        }
    }
}

/// Decode `key.path` and write the wallpaper for `key` into a new memfd.
fn render(key: &Key) -> Result<Frame, String> {
    let img = flatten(decode(&key.path)?, key.color);
    let (w, h) = key.size;
    if img.width() == 0 || img.height() == 0 || w == 0 || h == 0 {
        return Err("empty image".into());
    }
    let fd = rustix::fs::memfd_create(
        "jantar-wallpaper",
        rustix::fs::MemfdFlags::CLOEXEC | rustix::fs::MemfdFlags::ALLOW_SEALING,
    )
    .map_err(|e| format!("memfd_create: {e}"))?;
    let file = File::from(fd);
    let bytes = u64::from(w) * u64::from(h) * 4;
    file.set_len(bytes)
        .map_err(|e| format!("cannot size shared memory: {e}"))?;
    let rgb = Rgb {
        width: img.width(),
        height: img.height(),
        data: img.as_raw(),
    };
    let mut out = BufWriter::with_capacity(1 << 16, &file);
    fit::compose(&rgb, key.size, key.fit, key.color, |row| out.write_all(row))
        .and_then(|()| out.flush())
        .map_err(|e| format!("cannot write shared memory: {e}"))?;
    drop(out);
    Ok(Frame { file, size: key.size })
}

/// RGB pixels of `img`; transparent parts are blended over the wallpaper color (the
/// buffer is opaque, so dropping alpha would show whatever RGB the file stores there).
fn flatten(img: DynamicImage, bg: Color) -> image::RgbImage {
    if !img.color().has_alpha() {
        return img.into_rgb8();
    }
    let rgba = img.into_rgba8();
    let (w, h) = rgba.dimensions();
    let mut out = image::RgbImage::new(w, h);
    for (o, p) in out.pixels_mut().zip(rgba.pixels()) {
        let a = u32::from(p[3]);
        let mix = |c: u8, b: u8| ((u32::from(c) * a + u32::from(b) * (255 - a) + 127) / 255) as u8;
        *o = image::Rgb([mix(p[0], bg.r), mix(p[1], bg.g), mix(p[2], bg.b)]);
    }
    out
}

/// Decode an image file (JPEG, PNG, WebP), applying its EXIF orientation.
fn decode(path: &Path) -> Result<DynamicImage, String> {
    let reader = ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .map_err(|e| e.to_string())?;
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let orientation = decoder.orientation().ok();
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    Ok(img)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transparent_pixels_take_the_wallpaper_color() {
        let mut img = image::RgbaImage::new(3, 1);
        img.put_pixel(0, 0, image::Rgba([0, 0, 0, 0])); // fully transparent
        img.put_pixel(1, 0, image::Rgba([200, 100, 0, 255])); // opaque
        img.put_pixel(2, 0, image::Rgba([255, 255, 255, 128])); // half
        let out = flatten(DynamicImage::ImageRgba8(img), Color::rgb(0x3a, 0x2c, 0x1e));
        assert_eq!(out.get_pixel(0, 0).0, [0x3a, 0x2c, 0x1e]);
        assert_eq!(out.get_pixel(1, 0).0, [200, 100, 0]);
        assert_eq!(out.get_pixel(2, 0).0, [157, 150, 143]);
    }
}
