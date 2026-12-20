//! The user's trash (freedesktop Trash spec): `$XDG_DATA_HOME/Trash` with `files/` and
//! `info/`.

use std::io;
use std::path::{Path, PathBuf};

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

/// Move `path` to the trash (`files/`), with its original place and the time in
/// `info/<name>.trashinfo`. A name already in the trash becomes `name.2.ext`, `name.3.ext`…
/// Returns the name in the trash. Only on the same file system as the trash (the home
/// directory): elsewhere `CrossesDevices`, nothing moved.
pub fn put(path: &Path) -> io::Result<String> {
    let trash = dir().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no trash directory"))?;
    put_in(&trash, path, jiff::ZonedDateTime::now().datetime())
}

fn put_in(trash: &Path, path: &Path, now: jiff::civil::DateTime) -> io::Result<String> {
    let absolute = std::path::absolute(path)?;
    let name = absolute
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?
        .to_string_lossy()
        .into_owned();
    let (files, info) = (trash.join("files"), trash.join("info"));
    std::fs::create_dir_all(&files)?;
    std::fs::create_dir_all(&info)?;
    let info_text = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        escape_path(&absolute),
        now.strftime("%Y-%m-%dT%H:%M:%S")
    );
    for n in 1..10_000 {
        let candidate = numbered(&name, n);
        // The info file, made first and exclusively, claims the name.
        let info_file = info.join(format!("{candidate}.trashinfo"));
        let mut f = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&info_file)
        {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        std::io::Write::write_all(&mut f, info_text.as_bytes())?;
        drop(f);
        match crate::files::rename_new(&absolute, &files.join(&candidate)) {
            Ok(()) => return Ok(candidate),
            // Left in files/ without an info file (another program's): try the next name.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let _ = std::fs::remove_file(&info_file);
            }
            Err(e) => {
                let _ = std::fs::remove_file(&info_file);
                return Err(e);
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free name in the trash",
    ))
}

/// `name`, or with `.n` before the extension (`a.txt` → `a.2.txt`).
fn numbered(name: &str, n: u32) -> String {
    if n == 1 {
        return name.to_string();
    }
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem}.{n}.{ext}"),
        _ => format!("{name}.{n}"),
    }
}

/// A path as the trash spec wants it: URL-escaped bytes, `/` kept.
fn escape_path(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::new();
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Where the item `name` of the trash came from (its `info/<name>.trashinfo`).
pub fn original(name: &str) -> Option<PathBuf> {
    original_in(&dir()?, name)
}

fn original_in(trash: &Path, name: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let info = std::fs::read_to_string(trash.join("info").join(format!("{name}.trashinfo"))).ok()?;
    let path = info.lines().find_map(|l| l.strip_prefix("Path="))?;
    let bytes = crate::files::percent_decode(path.trim())?;
    let path = PathBuf::from(std::ffi::OsString::from_vec(bytes));
    // Relative paths belong to trashes on other disks, not this one.
    path.is_absolute().then_some(path)
}

/// Put the item `name` of the trash back where it came from (its folder made again
/// when gone), never replacing what is there now. Returns where it went.
pub fn restore(name: &str) -> io::Result<PathBuf> {
    let trash = dir().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no trash directory"))?;
    restore_in(&trash, name)
}

fn restore_in(trash: &Path, name: &str) -> io::Result<PathBuf> {
    let to = original_in(trash, name)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no record of the original place"))?;
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    crate::files::rename_new(&trash.join("files").join(name), &to)?;
    let _ = std::fs::remove_file(trash.join("info").join(format!("{name}.trashinfo")));
    Ok(to)
}

/// Delete the item `name` of the trash for good, with its info.
pub fn delete(name: &str) -> io::Result<()> {
    let trash = dir().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no trash directory"))?;
    delete_in(&trash, name)
}

fn delete_in(trash: &Path, name: &str) -> io::Result<()> {
    let path = trash.join("files").join(name);
    // symlink_metadata: a link to a directory is removed, not followed.
    if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
        std::fs::remove_dir_all(&path)?;
    } else {
        std::fs::remove_file(&path)?;
    }
    let _ = std::fs::remove_file(trash.join("info").join(format!("{name}.trashinfo")));
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_go_to_the_trash_with_their_info() {
        let root = std::env::temp_dir().join(format!("jantar-trash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (trash, desk) = (root.join("Trash"), root.join("Pulpit zł"));
        std::fs::create_dir_all(&desk).expect("dir");
        let now = jiff::civil::date(2026, 12, 11).at(21, 5, 7, 0);
        std::fs::write(desk.join("a.txt"), "1").expect("write");
        assert_eq!(put_in(&trash, &desk.join("a.txt"), now).expect("put"), "a.txt");
        std::fs::write(desk.join("a.txt"), "2").expect("write");
        assert_eq!(put_in(&trash, &desk.join("a.txt"), now).expect("put"), "a.2.txt");
        assert!(!desk.join("a.txt").exists());
        assert_eq!(
            std::fs::read_to_string(trash.join("files/a.2.txt")).expect("f"),
            "2"
        );
        let info = std::fs::read_to_string(trash.join("info/a.2.txt.trashinfo")).expect("info");
        assert!(info.starts_with("[Trash Info]\nPath=/"), "{info}");
        assert!(info.contains("/Pulpit%20z%C5%82/a.txt\n"), "{info}");
        assert!(info.ends_with("DeletionDate=2026-12-11T21:05:07\n"), "{info}");
        // A folder too.
        std::fs::create_dir_all(desk.join("dir/sub")).expect("dir");
        assert_eq!(put_in(&trash, &desk.join("dir"), now).expect("put"), "dir");
        assert!(trash.join("files/dir/sub").is_dir());
        // Missing file: nothing left behind.
        assert!(put_in(&trash, &desk.join("none"), now).is_err());
        assert!(!trash.join("info/none.trashinfo").exists());
        // Back where it was, its folder made again; never over a file there now.
        assert_eq!(original_in(&trash, "a.2.txt"), Some(desk.join("a.txt")));
        std::fs::remove_dir_all(&desk).expect("rm");
        assert_eq!(
            restore_in(&trash, "a.2.txt").expect("restore"),
            desk.join("a.txt")
        );
        assert!(!trash.join("info/a.2.txt.trashinfo").exists());
        assert!(restore_in(&trash, "a.txt").is_err());
        assert!(trash.join("files/a.txt").exists());
        delete_in(&trash, "a.txt").expect("delete");
        delete_in(&trash, "dir").expect("delete");
        assert!(!trash.join("files/a.txt").exists() && !trash.join("files/dir").exists());
        assert!(!trash.join("info/dir.trashinfo").exists());
        assert_eq!(numbered(".bashrc", 2), ".bashrc.2");
        assert_eq!(numbered("Makefile", 3), "Makefile.3");
        let _ = std::fs::remove_dir_all(&root);
    }
}
