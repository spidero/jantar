//! A marker that a monitor change is waiting for the user's "Keep" (the settings' 15 s
//! countdown). Turning monitors on or off makes the shell restore the saved layout;
//! while the marker is fresh it does not, so it does not undo what the user is trying.

use std::path::PathBuf;
use std::time::Duration;

/// A marker older than this is left over (the settings crashed): ignored.
const FRESH: Duration = Duration::from_secs(60);

fn path() -> Option<PathBuf> {
    jantar_config::runtime_file("jantar-displays", "pending")
}

/// The settings start applying a change.
pub fn begin() {
    if let Some(p) = path()
        && let Err(e) = std::fs::write(&p, b"")
    {
        log::warn!("{}: {e}", p.display());
    }
}

/// The change was kept, undone or failed.
pub fn end() {
    if let Some(p) = path() {
        let _ = std::fs::remove_file(p);
    }
}

/// Whether a change is waiting for confirmation now.
pub fn active() -> bool {
    path()
        .and_then(|p| std::fs::metadata(p).ok())
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < FRESH)
}
