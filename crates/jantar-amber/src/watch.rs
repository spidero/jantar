//! Watching the folders the panels show (inotify, no thread): what other programs do
//! there shows up by itself.

use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};

use inotify::{Inotify, WatchDescriptor, WatchMask};

/// Anything that changes a listing or what it shows of a file.
const MASK: WatchMask = WatchMask::CREATE
    .union(WatchMask::DELETE)
    .union(WatchMask::MOVED_TO)
    .union(WatchMask::MOVED_FROM)
    .union(WatchMask::CLOSE_WRITE)
    .union(WatchMask::ATTRIB)
    .union(WatchMask::DELETE_SELF)
    .union(WatchMask::MOVE_SELF);

pub struct Watch {
    inotify: Inotify,
    watches: Vec<WatchDescriptor>,
    dirs: Vec<PathBuf>,
}

impl Watch {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            inotify: Inotify::init()?,
            watches: Vec::new(),
            dirs: Vec::new(),
        })
    }

    pub fn fd(&self) -> io::Result<OwnedFd> {
        self.inotify.as_fd().try_clone_to_owned()
    }

    /// Watch `dirs` (and nothing else); nothing happens when they are watched already.
    pub fn set(&mut self, dirs: &[&Path]) {
        if self.dirs.iter().map(PathBuf::as_path).eq(dirs.iter().copied()) {
            return;
        }
        for wd in self.watches.drain(..) {
            let _ = self.inotify.watches().remove(wd);
        }
        for d in dirs {
            // The same folder twice gets the same descriptor: kept once.
            match self.inotify.watches().add(d, MASK) {
                Ok(wd) if !self.watches.contains(&wd) => self.watches.push(wd),
                Ok(_) => {}
                Err(e) => log::debug!("cannot watch {}: {e}", d.display()),
            }
        }
        self.dirs = dirs.iter().map(|d| d.to_path_buf()).collect();
    }

    /// Drain the events; whether there were any for a watched folder.
    pub fn read(&mut self) -> bool {
        let mut buf = [0u8; 4096];
        let mut any = false;
        // Non-blocking: ends with WouldBlock when drained.
        while let Ok(events) = self.inotify.read_events(&mut buf) {
            let mut n = 0;
            for ev in events {
                n += 1;
                any |= self.watches.contains(&ev.wd);
            }
            if n == 0 {
                break;
            }
        }
        any
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_in_watched_folders() {
        let d = std::env::temp_dir().join(format!("amber-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("a")).expect("mkdir");
        std::fs::create_dir_all(d.join("b")).expect("mkdir");
        let mut w = Watch::new().expect("inotify");
        w.set(&[&d.join("a"), &d.join("a")]);
        assert!(!w.read());
        std::fs::write(d.join("a/x"), "").expect("write");
        assert!(w.read());
        std::fs::write(d.join("b/x"), "").expect("write");
        assert!(!w.read());
        w.set(&[&d.join("a"), &d.join("b")]);
        std::fs::remove_file(d.join("b/x")).expect("rm");
        assert!(w.read());
        let _ = std::fs::remove_dir_all(&d);
    }
}
