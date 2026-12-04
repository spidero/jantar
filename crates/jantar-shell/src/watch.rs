//! Watching `jantar.toml` for changes with inotify, without an extra thread.
//!
//! The directory is watched rather than the file, because editors usually save by writing
//! a temporary file and renaming it over the original (which would drop a file watch).
//! When the directory does not exist yet, the nearest existing ancestor is watched until
//! the next path component appears, step by step down to the config directory.
//! When `jantar.toml` is a symlink (dotfiles), the directory of its target is watched too.

use std::ffi::OsString;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};

use inotify::{EventMask, Inotify, WatchDescriptor, WatchMask};

pub struct ConfigWatcher {
    inotify: Inotify,
    dir: PathBuf,
    file_name: OsString,
    /// Watch on the config directory, when it exists.
    dir_watch: Option<WatchDescriptor>,
    /// While the config directory is missing: watch on the nearest existing ancestor and
    /// the name of the component below it that we wait for.
    ancestor_watch: Option<(WatchDescriptor, OsString)>,
    /// When the config file is a symlink: watch on the target's directory and its name.
    target_watch: Option<(WatchDescriptor, OsString)>,
}

const DIR_MASK: WatchMask = WatchMask::CLOSE_WRITE
    .union(WatchMask::MOVED_TO)
    .union(WatchMask::MOVED_FROM)
    .union(WatchMask::CREATE)
    .union(WatchMask::DELETE)
    .union(WatchMask::DELETE_SELF)
    .union(WatchMask::MOVE_SELF);
const ANCESTOR_MASK: WatchMask = WatchMask::CREATE.union(WatchMask::MOVED_TO);

impl ConfigWatcher {
    /// Start watching the directory of `path` (a config file path).
    pub fn new(path: &Path) -> io::Result<Self> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "config path has no parent");
        let dir = path.parent().ok_or_else(invalid)?.to_path_buf();
        let file_name = path.file_name().ok_or_else(invalid)?.to_owned();
        let mut watcher = Self {
            inotify: Inotify::init()?,
            dir,
            file_name,
            dir_watch: None,
            ancestor_watch: None,
            target_watch: None,
        };
        watcher.rewatch()?;
        watcher.retarget();
        Ok(watcher)
    }

    /// A duplicate of the inotify descriptor, for registering in the event loop.
    pub fn fd(&self) -> io::Result<OwnedFd> {
        self.inotify.as_fd().try_clone_to_owned()
    }

    /// Watch the config directory if it exists, otherwise its nearest existing ancestor.
    fn rewatch(&mut self) -> io::Result<()> {
        if let Some((wd, _)) = self.ancestor_watch.take() {
            // The watch may already be gone; nothing to do then.
            let _ = self.inotify.watches().remove(wd);
        }
        match self.inotify.watches().add(&self.dir, DIR_MASK) {
            Ok(wd) => {
                self.dir_watch = Some(wd);
                log::debug!("watching {}", self.dir.display());
                return Ok(());
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => self.dir_watch = None,
            Err(e) => return Err(e),
        }
        let mut child = self.dir.as_path();
        while let Some(ancestor) = child.parent() {
            let name = child.file_name().unwrap_or_default().to_owned();
            match self.inotify.watches().add(ancestor, ANCESTOR_MASK) {
                Ok(wd) => {
                    log::debug!(
                        "{} does not exist; watching {} for {}",
                        self.dir.display(),
                        ancestor.display(),
                        name.to_string_lossy()
                    );
                    self.ancestor_watch = Some((wd, name));
                    return Ok(());
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => child = ancestor,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(io::ErrorKind::NotFound, "no existing ancestor"))
    }

    /// Follow a symlinked config file: watch the directory of its current target.
    fn retarget(&mut self) {
        let old = self.target_watch.take();
        let path = self.dir.join(&self.file_name);
        let is_link = std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink());
        let target = is_link.then(|| std::fs::canonicalize(&path).ok()).flatten();
        if let Some((parent, name)) = target.as_ref().and_then(|t| Some((t.parent()?, t.file_name()?))) {
            // The same mask as the config directory, so re-adding a shared directory is harmless.
            match self.inotify.watches().add(parent, DIR_MASK) {
                Ok(wd) => {
                    log::debug!("config is a symlink; also watching {}", parent.display());
                    self.target_watch = Some((wd, name.to_owned()));
                }
                Err(e) => log::warn!("config watch: cannot watch {}: {e}", parent.display()),
            }
        }
        if let Some((wd, _)) = old {
            // inotify returns the same descriptor for the same directory: keep shared ones.
            let shared = Some(&wd) == self.dir_watch.as_ref()
                || self.target_watch.as_ref().is_some_and(|(t, _)| *t == wd);
            if !shared {
                let _ = self.inotify.watches().remove(wd);
            }
        }
    }

    /// Drain pending events; returns true when the config file may have changed.
    pub fn read(&mut self) -> bool {
        let mut buffer = [0u8; 4096];
        let mut changed = false;
        let mut rewatch = false;
        loop {
            let events = match self.inotify.read_events(&mut buffer) {
                Ok(events) => events,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => {
                    log::warn!("config watch: {e}");
                    break;
                }
            };
            let mut any = false;
            for ev in events {
                any = true;
                let in_dir = self.dir_watch.as_ref() == Some(&ev.wd);
                let awaited = self
                    .ancestor_watch
                    .as_ref()
                    .is_some_and(|(wd, name)| *wd == ev.wd && ev.name == Some(name.as_os_str()));
                if in_dir && ev.name == Some(self.file_name.as_os_str()) {
                    changed = true;
                }
                if self
                    .target_watch
                    .as_ref()
                    .is_some_and(|(wd, name)| *wd == ev.wd && ev.name == Some(name.as_os_str()))
                {
                    changed = true;
                }
                if in_dir && ev.mask.intersects(EventMask::DELETE_SELF | EventMask::MOVE_SELF) {
                    // The directory itself went away (the file with it): watch an ancestor.
                    rewatch = true;
                    changed = true;
                }
                if awaited {
                    // A missing component appeared; the directory may already hold the file.
                    rewatch = true;
                    changed = true;
                }
            }
            if !any {
                break;
            }
        }
        if rewatch {
            if let Some(wd) = self.dir_watch.take() {
                let _ = self.inotify.watches().remove(wd);
            }
            if let Err(e) = self.rewatch() {
                log::warn!("config watch: cannot watch {}: {e}", self.dir.display());
            }
        }
        if changed {
            // The link may now point elsewhere (or the file may have become a link).
            self.retarget();
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("jantar-watch-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn detects_write_and_rename() {
        let base = temp_dir("write");
        let file = base.join("jantar.toml");
        let mut w = ConfigWatcher::new(&file).expect("watcher");
        assert!(!w.read());

        fs::write(&file, "x").expect("write");
        assert!(w.read());

        // Editor-style save: write a temp file, rename over the original.
        let tmp = base.join(".jantar.toml.swp");
        fs::write(&tmp, "y").expect("write tmp");
        fs::rename(&tmp, &file).expect("rename");
        assert!(w.read());

        // Other files in the directory are ignored.
        fs::write(base.join("other.txt"), "z").expect("write other");
        assert!(!w.read());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn follows_symlinked_config() {
        let base = temp_dir("link");
        let (conf, dots) = (base.join("conf"), base.join("dotfiles"));
        fs::create_dir_all(&conf).expect("mkdir conf");
        fs::create_dir_all(&dots).expect("mkdir dotfiles");
        let real = dots.join("jantar.toml");
        fs::write(&real, "x").expect("write");
        std::os::unix::fs::symlink(&real, conf.join("jantar.toml")).expect("symlink");
        let mut w = ConfigWatcher::new(&conf.join("jantar.toml")).expect("watcher");
        assert!(!w.read());

        // Editing the target in the dotfiles directory is noticed.
        fs::write(&real, "y").expect("write target");
        assert!(w.read());
        // Other files next to the target are not.
        fs::write(dots.join("other.toml"), "z").expect("write other");
        assert!(!w.read());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn waits_for_missing_directories() {
        let base = temp_dir("deep");
        let dir = base.join("a").join("jantar");
        let file = dir.join("jantar.toml");
        let mut w = ConfigWatcher::new(&file).expect("watcher");

        fs::create_dir(base.join("a")).expect("mkdir a");
        w.read();
        fs::create_dir(&dir).expect("mkdir jantar");
        w.read();
        assert!(w.dir_watch.is_some());
        fs::write(&file, "x").expect("write");
        assert!(w.read());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn waits_for_missing_directory() {
        let base = temp_dir("missing");
        let dir = base.join("jantar");
        let file = dir.join("jantar.toml");
        let mut w = ConfigWatcher::new(&file).expect("watcher");
        assert!(w.dir_watch.is_none());

        fs::create_dir(&dir).expect("mkdir");
        assert!(w.read());
        assert!(w.dir_watch.is_some());

        fs::write(&file, "x").expect("write");
        assert!(w.read());
        let _ = fs::remove_dir_all(&base);
    }
}
