//! File operations in a thread of their own: the window stays responsive and shows
//! progress. Nothing is ever replaced: a name already taken at the target is an error
//! for that entry (in the same folder a copy gets a free name, "name (2)").

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Copy,
    Move,
    Trash,
}

/// What the thread reports.
#[derive(Debug)]
pub enum Report {
    /// Entry `done` of `total` started: its name.
    Progress { done: usize, total: usize, name: String },
    /// All done (or cancelled): one line per entry that failed.
    Finished { errors: Vec<String> },
}

/// A running operation: cancel it with `cancel` (between entries).
pub struct Job {
    pub kind: Kind,
    pub cancel: Arc<AtomicBool>,
    pub done: usize,
    pub total: usize,
    pub name: String,
}

/// Where `item` goes when copied or moved to `dest`: into `dest` when that is a folder,
/// else `dest` itself is the new name (one entry only).
pub fn target(item: &Path, dest: &Path, single: bool) -> Option<PathBuf> {
    if dest.is_dir() || !single {
        let name = item.file_name()?;
        if item.parent() == Some(dest) {
            // A copy into its own folder: "name (2)".
            return jantar_xdg::files::free_name(dest, name).ok();
        }
        Some(dest.join(name))
    } else {
        Some(dest.to_path_buf())
    }
}

/// Run `kind` on `items` (into `dest` for copy and move), reporting through `send`.
pub fn start(
    kind: Kind,
    items: Vec<PathBuf>,
    dest: Option<PathBuf>,
    send: impl Fn(Report) + Send + 'static,
) -> Job {
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    let total = items.len();
    std::thread::spawn(move || {
        let mut errors = Vec::new();
        let single = items.len() == 1;
        for (i, item) in items.iter().enumerate() {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let name = item
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            send(Report::Progress {
                done: i,
                total,
                name: name.clone(),
            });
            if let Err(e) = run_one(kind, item, dest.as_deref(), single) {
                errors.push(format!("{name}: {e}"));
            }
        }
        send(Report::Finished { errors });
    });
    Job {
        kind,
        cancel,
        done: 0,
        total,
        name: String::new(),
    }
}

fn run_one(kind: Kind, item: &Path, dest: Option<&Path>, single: bool) -> std::io::Result<()> {
    let to = || {
        dest.and_then(|d| target(item, d, single))
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "no target"))
    };
    match kind {
        Kind::Copy => jantar_xdg::files::copy_tree(item, &to()?),
        Kind::Move => {
            // Moved into the folder it is in: nothing to do.
            if dest.is_some() && dest == item.parent() {
                return Ok(());
            }
            let to = to()?;
            if to == item {
                return Ok(());
            }
            jantar_xdg::files::move_to(item, &to)
        }
        Kind::Trash => jantar_xdg::trash::put(item).map(|_| ()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("amber-ops-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        dir
    }

    fn run(kind: Kind, items: Vec<PathBuf>, dest: Option<PathBuf>) -> Vec<String> {
        let (tx, rx) = mpsc::channel();
        start(kind, items, dest, move |r| {
            let _ = tx.send(r);
        });
        loop {
            match rx.recv().expect("report") {
                Report::Finished { errors } => return errors,
                Report::Progress { .. } => {}
            }
        }
    }

    #[test]
    fn copy_move_never_replace() {
        let d = tmp("cm");
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::create_dir_all(a.join("sub")).expect("mkdir");
        std::fs::create_dir(&b).expect("mkdir");
        std::fs::write(a.join("f.txt"), "1").expect("write");
        std::fs::write(a.join("sub/g.txt"), "2").expect("write");
        std::fs::write(b.join("f.txt"), "old").expect("write");

        // Into another folder: the clash is an error, the rest is copied.
        let errors = run(Kind::Copy, vec![a.join("f.txt"), a.join("sub")], Some(b.clone()));
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(std::fs::read_to_string(b.join("f.txt")).expect("read"), "old");
        assert_eq!(std::fs::read_to_string(b.join("sub/g.txt")).expect("read"), "2");

        // Into its own folder: a free name.
        assert!(run(Kind::Copy, vec![a.join("f.txt")], Some(a.clone())).is_empty());
        assert!(a.join("f (2).txt").exists());

        // One entry to a new name.
        assert!(run(Kind::Move, vec![a.join("f (2).txt")], Some(b.join("new.txt"))).is_empty());
        assert!(b.join("new.txt").exists() && !a.join("f (2).txt").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
