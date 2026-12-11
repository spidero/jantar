//! Moving, renaming and making files for the desktop, never replacing what is there:
//! a clash is an error (`AlreadyExists`), not an overwrite.

use std::io;
use std::path::{Path, PathBuf};

use rustix::fs::{CWD, RenameFlags, renameat_with};

/// Move `path` into directory `dir` under its own name.
pub fn move_into(path: &Path, dir: &Path) -> io::Result<PathBuf> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    // A folder cannot go into itself or one of its subfolders.
    let (from, to) = (path.canonicalize()?, dir.canonicalize()?);
    if to.starts_with(&from) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a folder cannot be moved into itself",
        ));
    }
    let target = dir.join(name);
    rename_new(path, &target)?;
    Ok(target)
}

/// Give `path` the new file name `name` in the same directory.
pub fn rename(path: &Path, name: &str) -> io::Result<PathBuf> {
    let name = valid_name(name)?;
    let target = path.with_file_name(name);
    if target == path {
        return Ok(target);
    }
    rename_new(path, &target)?;
    Ok(target)
}

/// Make a new folder in `dir` named `base`, or `base 2`, `base 3`… when taken.
pub fn new_folder(dir: &Path, base: &str) -> io::Result<PathBuf> {
    let base = valid_name(base)?;
    for n in 1..1000 {
        let name = if n == 1 {
            base.to_string()
        } else {
            format!("{base} {n}")
        };
        let path = dir.join(name);
        match std::fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free folder name",
    ))
}

/// A usable file name: not empty, no `/` or NUL, not `.` or `..`.
pub fn valid_name(name: &str) -> io::Result<&str> {
    let name = name.trim();
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("\"{name}\" is not a usable file name"),
        ));
    }
    Ok(name)
}

/// `rename` that fails instead of replacing `to` (renameat2 RENAME_NOREPLACE). Between
/// file systems it fails with `CrossesDevices`: the desktop moves, it does not copy.
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).map_err(io::Error::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("jantar-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        dir
    }

    #[test]
    fn move_rename_and_new_folders() {
        let d = tmp("ops");
        std::fs::write(d.join("a.txt"), "a").expect("write");
        std::fs::write(d.join("b.txt"), "b").expect("write");
        // Rename never replaces.
        let e = rename(&d.join("a.txt"), "b.txt").expect_err("clash");
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(d.join("b.txt")).expect("b"), "b");
        assert!(rename(&d.join("a.txt"), "x/y").is_err());
        assert!(rename(&d.join("a.txt"), " ").is_err());
        let a = rename(&d.join("a.txt"), " c.txt ").expect("rename");
        assert_eq!(a, d.join("c.txt"));
        // New folders count up.
        assert_eq!(new_folder(&d, "New folder").expect("1"), d.join("New folder"));
        assert_eq!(new_folder(&d, "New folder").expect("2"), d.join("New folder 2"));
        // Moving into a folder; not over a file there, not into itself.
        let f = d.join("New folder");
        assert_eq!(move_into(&a, &f).expect("move"), f.join("c.txt"));
        std::fs::write(d.join("c.txt"), "other").expect("write");
        assert_eq!(
            move_into(&d.join("c.txt"), &f).expect_err("clash").kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(move_into(&f, &f).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
