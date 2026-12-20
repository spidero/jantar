//! Writing a disk image (.iso, .img) to a USB stick, to start a computer from it: the
//! image is copied to the whole device, then read back and compared (unless skipped).
//!
//! The device is opened elsewhere (UDisks2 asks for the password and hands over the file
//! descriptor); this module only copies. Written data is flushed every
//! [`FLUSH_EVERY`] bytes and dropped from the page cache, so the progress is the real
//! one (not the speed of filling memory) and the reading back comes from the stick.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::AsFd;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const CHUNK: usize = 4 << 20;
const FLUSH_EVERY: u64 = 64 << 20;

/// The image endings offered and accepted.
pub const EXTENSIONS: [&str; 2] = ["iso", "img"];

/// Asked for from the shell while it runs.
#[derive(Debug, Default)]
pub struct Flags {
    pub cancel: AtomicBool,
    pub skip_check: AtomicBool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Writing,
    Checking,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub stage: Stage,
    pub done: u64,
    pub total: u64,
}

impl Progress {
    pub fn percent(&self) -> u8 {
        if self.total == 0 {
            return 100;
        }
        (self.done.min(self.total) * 100 / self.total) as u8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Written; read back and found the same (or the check was skipped).
    Done { checked: bool },
    /// Stopped on request (the stick holds part of the image).
    Cancelled,
}

/// Why an image is not written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Not .iso or .img.
    Kind,
    Empty,
    Unreadable(String),
    /// An .iso without a boot record for USB (Windows images, for one): copied as it is,
    /// it starts nothing.
    NotHybrid,
}

/// Whether `path` can be written as it is; its size when it can.
pub fn check_image(path: &Path) -> Result<u64, Refused> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if !EXTENSIONS.contains(&ext.as_str()) {
        return Err(Refused::Kind);
    }
    let mut f = File::open(path).map_err(|e| Refused::Unreadable(e.to_string()))?;
    let size = f
        .metadata()
        .map_err(|e| Refused::Unreadable(e.to_string()))?
        .len();
    if size == 0 {
        return Err(Refused::Empty);
    }
    if ext == "iso" {
        // A hybrid ISO (Linux distributions) starts with an MBR: its signature 55 AA.
        let mut mbr = [0u8; 512];
        if f.read_exact(&mut mbr).is_err() || mbr[510..] != [0x55, 0xAA] {
            return Err(Refused::NotHybrid);
        }
    }
    Ok(size)
}

/// Fill `buf` from `r` as far as it goes (short only at the end).
fn read_full(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

/// Push what was written out to the device and out of the page cache.
fn flush(dev: &File, from: u64, to: u64) -> io::Result<()> {
    dev.sync_data()?;
    let len = std::num::NonZeroU64::new(to.saturating_sub(from));
    // Only advice: a device that ignores it is no error.
    let _ = rustix::fs::fadvise(dev.as_fd(), from, len, rustix::fs::Advice::DontNeed);
    Ok(())
}

/// Copy `image` (`total` bytes) to the start of `dev`, then read it back and compare.
pub fn write(
    image: &mut File,
    dev: &mut File,
    total: u64,
    flags: &Flags,
    mut progress: impl FnMut(Progress),
) -> io::Result<Outcome> {
    let mut buf = vec![0u8; CHUNK];
    let mut done = 0u64;
    let mut flushed = 0u64;
    progress(Progress {
        stage: Stage::Writing,
        done,
        total,
    });
    while done < total {
        if flags.cancel.load(Ordering::Relaxed) {
            flush(dev, flushed, done)?;
            return Ok(Outcome::Cancelled);
        }
        let n = read_full(image, &mut buf)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the image got shorter while it was written",
            ));
        }
        dev.write_all(&buf[..n])?;
        done += n as u64;
        if done - flushed >= FLUSH_EVERY || done >= total {
            flush(dev, flushed, done)?;
            flushed = done;
        }
        progress(Progress {
            stage: Stage::Writing,
            done,
            total,
        });
    }
    dev.sync_all()?;

    // Read back from the stick, not from memory.
    let _ = rustix::fs::fadvise(dev.as_fd(), 0, None, rustix::fs::Advice::DontNeed);
    image.seek(SeekFrom::Start(0))?;
    dev.seek(SeekFrom::Start(0))?;
    let mut back = vec![0u8; CHUNK];
    let mut checked = 0u64;
    while checked < total {
        if flags.cancel.load(Ordering::Relaxed) || flags.skip_check.load(Ordering::Relaxed) {
            return Ok(Outcome::Done { checked: false });
        }
        progress(Progress {
            stage: Stage::Checking,
            done: checked,
            total,
        });
        let want = CHUNK.min((total - checked) as usize);
        let n = read_full(image, &mut buf[..want])?;
        let m = read_full(dev, &mut back[..want])?;
        if n != want || m != want || buf[..want] != back[..want] {
            let at = buf[..n.min(m)]
                .iter()
                .zip(&back[..n.min(m)])
                .position(|(a, b)| a != b)
                .unwrap_or(n.min(m));
            return Err(io::Error::other(format!(
                "the stick reads back differently at byte {}",
                checked + at as u64
            )));
        }
        checked += want as u64;
    }
    progress(Progress {
        stage: Stage::Checking,
        done: total,
        total,
    });
    Ok(Outcome::Done { checked: true })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("jantar-flash-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("mkdir");
        d
    }

    fn image(len: usize) -> Vec<u8> {
        let mut v: Vec<u8> = (0..len).map(|i| (i * 7 % 251) as u8).collect();
        if len >= 512 {
            v[510] = 0x55;
            v[511] = 0xAA;
        }
        v
    }

    #[test]
    fn images_that_start_a_computer() {
        let d = dir("check");
        let hybrid = d.join("linux.iso");
        std::fs::write(&hybrid, image(4096)).expect("write");
        assert_eq!(check_image(&hybrid), Ok(4096));
        let windows = d.join("Win11.ISO");
        std::fs::write(&windows, vec![0u8; 4096]).expect("write");
        assert_eq!(check_image(&windows), Err(Refused::NotHybrid));
        // Raw images are taken as they are.
        let raw = d.join("pi.img");
        std::fs::write(&raw, vec![1u8; 100]).expect("write");
        assert_eq!(check_image(&raw), Ok(100));
        let empty = d.join("e.img");
        std::fs::write(&empty, b"").expect("write");
        assert_eq!(check_image(&empty), Err(Refused::Empty));
        assert_eq!(check_image(&d.join("x.zip")), Err(Refused::Kind));
        assert!(matches!(
            check_image(&d.join("gone.iso")),
            Err(Refused::Unreadable(_))
        ));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn writes_and_checks() {
        let d = dir("write");
        let data = image(CHUNK * 2 + 1234);
        std::fs::write(d.join("a.img"), &data).expect("write");
        // The "device" is bigger than the image; what follows the image stays.
        std::fs::write(d.join("dev"), vec![9u8; data.len() + 100]).expect("write");
        let mut img = File::open(d.join("a.img")).expect("open");
        let mut dev = File::options()
            .read(true)
            .write(true)
            .open(d.join("dev"))
            .expect("open");
        let mut seen = Vec::new();
        let out = write(&mut img, &mut dev, data.len() as u64, &Flags::default(), |p| {
            seen.push(p)
        })
        .expect("written");
        assert_eq!(out, Outcome::Done { checked: true });
        let back = std::fs::read(d.join("dev")).expect("read");
        assert_eq!(&back[..data.len()], &data[..]);
        assert_eq!(back[data.len()], 9);
        assert_eq!(seen.first().map(|p| (p.stage, p.done)), Some((Stage::Writing, 0)));
        assert_eq!(
            seen.last().map(|p| (p.stage, p.percent())),
            Some((Stage::Checking, 100))
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn cancelled_and_skipped() {
        let d = dir("cancel");
        let data = image(CHUNK * 3);
        std::fs::write(d.join("a.img"), &data).expect("write");
        std::fs::write(d.join("dev"), b"").expect("write");
        let open = || {
            (
                File::open(d.join("a.img")).expect("open"),
                File::options()
                    .read(true)
                    .write(true)
                    .open(d.join("dev"))
                    .expect("open"),
            )
        };
        let flags = Flags::default();
        let (mut img, mut dev) = open();
        let out = write(&mut img, &mut dev, data.len() as u64, &flags, |p| {
            if p.done >= CHUNK as u64 {
                flags.cancel.store(true, Ordering::Relaxed);
            }
        });
        assert_eq!(out.expect("stopped"), Outcome::Cancelled);
        assert_eq!(std::fs::read(d.join("dev")).expect("read").len(), CHUNK);

        let flags = Flags::default();
        let (mut img, mut dev) = open();
        let out = write(&mut img, &mut dev, data.len() as u64, &flags, |p| {
            if p.stage == Stage::Checking {
                flags.skip_check.store(true, Ordering::Relaxed);
            }
        });
        assert_eq!(out.expect("written"), Outcome::Done { checked: false });
        let _ = std::fs::remove_dir_all(&d);
    }
}
