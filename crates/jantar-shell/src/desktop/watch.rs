//! Watching the desktop directory and the trash for changes (inotify, no thread).
//!
//! Each directory is watched itself, and its parent for that one name: a directory made
//! later (a new account's desktop, the trash with the first deleted file) is noticed, and
//! other files in the parent (`~/.local/share/recently-used.xbel` is written all the
//! time) are ignored.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::path::PathBuf;

use inotify::{Inotify, WatchDescriptor, WatchMask};

/// Inside a watched directory: anything that changes its list or a file.
const MASK: WatchMask = WatchMask::CREATE
    .union(WatchMask::DELETE)
    .union(WatchMask::MOVED_TO)
    .union(WatchMask::MOVED_FROM)
    .union(WatchMask::CLOSE_WRITE)
    .union(WatchMask::ATTRIB)
    .union(WatchMask::DELETE_SELF)
    .union(WatchMask::MOVE_SELF);

/// In a parent: the directory appearing or going.
const PARENT_MASK: WatchMask = WatchMask::CREATE
    .union(WatchMask::DELETE)
    .union(WatchMask::MOVED_TO)
    .union(WatchMask::MOVED_FROM);

pub struct DirWatch {
    inotify: Inotify,
    dirs: Vec<PathBuf>,
    /// Per watch: the names that matter (None: every event).
    filters: HashMap<WatchDescriptor, Option<Vec<OsString>>>,
}

impl DirWatch {
    pub fn new(dirs: Vec<PathBuf>) -> io::Result<Self> {
        let inotify = Inotify::init()?;
        let mut w = Self {
            inotify,
            dirs,
            filters: HashMap::new(),
        };
        w.rearm();
        Ok(w)
    }

    pub fn fd(&self) -> io::Result<OwnedFd> {
        self.inotify.as_fd().try_clone_to_owned()
    }

    /// Set the watches for the directories that exist now (call after a change: one may
    /// have appeared). Adding a watch again replaces its mask, so each path gets one.
    pub fn rearm(&mut self) {
        let mut plan: HashMap<PathBuf, Option<Vec<OsString>>> = HashMap::new();
        for d in self.dirs.iter().filter(|d| d.is_dir()) {
            plan.insert(d.clone(), None);
        }
        for d in &self.dirs {
            let (Some(parent), Some(name)) = (d.parent(), d.file_name()) else {
                continue;
            };
            if !parent.is_dir() {
                continue;
            }
            match plan
                .entry(parent.to_path_buf())
                .or_insert_with(|| Some(Vec::new()))
            {
                // Watched in full already.
                None => {}
                Some(names) => names.push(name.to_os_string()),
            }
        }
        self.filters.clear();
        for (path, filter) in plan {
            let mask = if filter.is_none() { MASK } else { PARENT_MASK };
            match self.inotify.watches().add(&path, mask) {
                Ok(wd) => {
                    self.filters.insert(wd, filter);
                }
                Err(e) => log::debug!("cannot watch {}: {e}", path.display()),
            }
        }
    }

    /// Drain the events; whether any of them matters.
    pub fn read(&mut self) -> bool {
        let mut buf = [0u8; 4096];
        let mut any = false;
        // Non-blocking: ends with WouldBlock when drained.
        while let Ok(events) = self.inotify.read_events(&mut buf) {
            let mut n = 0;
            for ev in events {
                n += 1;
                any |= match self.filters.get(&ev.wd) {
                    Some(None) => true,
                    Some(Some(names)) => ev.name.is_some_and(|name| names.iter().any(|n| n == name)),
                    None => false,
                };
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
    fn parent_events_only_for_the_watched_name() {
        let tmp = std::env::temp_dir().join(format!("jantar-watch-{}", std::process::id()));
        let desk = tmp.join("Desktop");
        std::fs::create_dir_all(&tmp).expect("mkdir");
        let mut w = DirWatch::new(vec![desk.clone()]).expect("watch");
        // Another file in the parent: ignored.
        std::fs::write(tmp.join("recently-used.xbel"), "x").expect("write");
        assert!(!w.read());
        // The directory appears: noticed; then watched itself.
        std::fs::create_dir(&desk).expect("mkdir desk");
        assert!(w.read());
        w.rearm();
        std::fs::write(desk.join("new.txt"), "x").expect("write");
        assert!(w.read());
        std::fs::remove_dir_all(tmp).ok();
    }
}
