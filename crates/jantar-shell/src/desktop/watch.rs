//! Watching the desktop directory and the trash for changes (inotify, no thread).

use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::path::PathBuf;

use inotify::{Inotify, WatchMask};

const MASK: WatchMask = WatchMask::CREATE
    .union(WatchMask::DELETE)
    .union(WatchMask::MOVED_TO)
    .union(WatchMask::MOVED_FROM)
    .union(WatchMask::CLOSE_WRITE)
    .union(WatchMask::ATTRIB)
    .union(WatchMask::DELETE_SELF)
    .union(WatchMask::MOVE_SELF);

pub struct DirWatch {
    inotify: Inotify,
    dirs: Vec<PathBuf>,
}

impl DirWatch {
    /// Watch the directories of `dirs` that exist; [`Self::rearm`] picks up those created
    /// later (the trash appears with the first deleted file).
    pub fn new(dirs: Vec<PathBuf>) -> io::Result<Self> {
        let inotify = Inotify::init()?;
        let w = Self { inotify, dirs };
        w.rearm();
        Ok(w)
    }

    pub fn fd(&self) -> io::Result<OwnedFd> {
        self.inotify.as_fd().try_clone_to_owned()
    }

    /// Add watches again (adding an existing one is harmless).
    pub fn rearm(&self) {
        for d in self.dirs.iter().filter(|d| d.is_dir()) {
            if let Err(e) = self.inotify.watches().add(d, MASK) {
                log::debug!("cannot watch {}: {e}", d.display());
            }
        }
    }

    /// Drain the events; whether there were any.
    pub fn read(&mut self) -> bool {
        let mut buf = [0u8; 4096];
        let mut any = false;
        // Non-blocking: ends with WouldBlock when drained.
        while let Ok(events) = self.inotify.read_events(&mut buf) {
            if events.count() == 0 {
                break;
            }
            any = true;
        }
        any
    }
}
