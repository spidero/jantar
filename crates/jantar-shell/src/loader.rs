//! Wallpaper images are decoded and scaled on a worker thread, never in the event loop.
//!
//! The worker writes the finished `Xrgb8888` pixels straight into a memfd, row by row, so
//! the event loop only has to wrap the file in a `wl_shm_pool` — no copy, and no full-size
//! buffer in the process heap. The thread starts with the first job and ends after a
//! minute without work, so a plain-color desktop keeps a single thread.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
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
    jobs: Option<mpsc::Sender<Job>>,
    next_id: u64,
}

impl Loader {
    pub fn new(done: Sender<Done>) -> Self {
        Self {
            done,
            jobs: None,
            next_id: 1,
        }
    }

    /// Queue a job; returns its id (results arrive on the channel given to `new`).
    pub fn submit(&mut self, key: Key) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let mut job = Job { id, key };
        // The worker may have exited after idling: start a new one and retry once.
        for _ in 0..2 {
            let jobs = match &self.jobs {
                Some(j) => j,
                None => match self.spawn() {
                    Some(j) => self.jobs.insert(j),
                    None => break,
                },
            };
            match jobs.send(job) {
                Ok(()) => return id,
                Err(mpsc::SendError(j)) => {
                    job = j;
                    self.jobs = None;
                }
            }
        }
        let _ = self.done.send(Done {
            id,
            result: Err("cannot start the image thread".into()),
        });
        id
    }

    fn spawn(&self) -> Option<mpsc::Sender<Job>> {
        let (tx, rx) = mpsc::channel::<Job>();
        let done = self.done.clone();
        let spawned = std::thread::Builder::new()
            .name("jantar-images".into())
            .spawn(move || {
                log::debug!("image thread started");
                while let Ok(job) = rx.recv_timeout(IDLE_EXIT) {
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
            Ok(_) => Some(tx),
            Err(e) => {
                log::error!("cannot start the image thread: {e}");
                None
            }
        }
    }
}

/// Decode `key.path` and write the wallpaper for `key` into a new memfd.
fn render(key: &Key) -> Result<Frame, String> {
    let img = decode(&key.path)?.into_rgb8();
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
