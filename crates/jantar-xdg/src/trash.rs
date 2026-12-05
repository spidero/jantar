//! The user's trash (freedesktop Trash spec): `$XDG_DATA_HOME/Trash` with `files/` and
//! `info/`.

use std::io;
use std::path::PathBuf;

use crate::dirs;

/// `$XDG_DATA_HOME/Trash`.
pub fn dir() -> Option<PathBuf> {
    Some(dirs::data_home()?.join("Trash"))
}

/// `files/` of the trash (watched for changes).
pub fn files_dir() -> Option<PathBuf> {
    Some(dir()?.join("files"))
}

/// Whether the trash holds nothing.
pub fn is_empty() -> bool {
    files_dir()
        .and_then(|d| std::fs::read_dir(d).ok())
        .is_none_or(|mut it| it.next().is_none())
}

/// How many items are in the trash.
pub fn count() -> usize {
    files_dir()
        .and_then(|d| std::fs::read_dir(d).ok())
        .map_or(0, Iterator::count)
}

/// Delete everything in the trash for good: the contents of `files/` and `info/`, and
/// the `directorysizes` cache.
pub fn empty() -> io::Result<()> {
    let Some(trash) = dir() else {
        return Ok(());
    };
    for sub in ["files", "info"] {
        let dir = trash.join(sub);
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            // symlink_metadata: a link to a directory is removed, not followed.
            let is_dir = std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir());
            if is_dir {
                std::fs::remove_dir_all(&path)?;
            } else {
                std::fs::remove_file(&path)?;
            }
        }
    }
    match std::fs::remove_file(trash.join("directorysizes")) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}
