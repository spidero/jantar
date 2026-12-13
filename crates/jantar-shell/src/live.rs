//! The live system (Jantar's ISO, booted by live-boot): it runs in memory unless a
//! "persistence" partition keeps the changes. Then the shell tells the user once per login
//! that files and installed programs go when the computer is turned off.

use std::path::{Path, PathBuf};

/// Where live-boot puts what it mounted; `JANTAR_LIVE_DIR` replaces it (tests).
const LIVE: &str = "/run/live";

fn live_dir() -> PathBuf {
    std::env::var_os("JANTAR_LIVE_DIR").map_or_else(|| PathBuf::from(LIVE), PathBuf::from)
}

/// The page that tells how to keep changes on a USB stick.
pub const HELP_URL: &str = "https://spidero.github.io/jantar/install.html#live";

/// A live system without persistence: live-boot mounted its medium, and no persistence
/// partition (each is mounted under `persistence/<device>`).
pub fn unsaved() -> bool {
    unsaved_in(&live_dir())
}

fn unsaved_in(dir: &Path) -> bool {
    if !dir.join("medium").is_dir() {
        return false;
    }
    let kept = std::fs::read_dir(dir.join("persistence"))
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false);
    !kept
}

/// Shown already in this login: a mark in the runtime directory (gone at logout), so a
/// restarted shell does not show it again.
pub fn first_time() -> bool {
    let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") else {
        return true;
    };
    let mark = Path::new(&runtime).join("jantar-live-note");
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(mark)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_without_persistence() {
        let dir = std::env::temp_dir().join(format!("jantar-live-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // Not live at all.
        std::fs::create_dir_all(&dir).expect("dir");
        assert!(!unsaved_in(&dir));
        // Live, nothing kept.
        std::fs::create_dir_all(dir.join("medium")).expect("medium");
        assert!(unsaved_in(&dir));
        std::fs::create_dir_all(dir.join("persistence")).expect("persistence");
        assert!(unsaved_in(&dir));
        // A persistence partition mounted.
        std::fs::create_dir_all(dir.join("persistence/sdb3")).expect("sdb3");
        assert!(!unsaved_in(&dir));
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }
}
