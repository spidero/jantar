//! Moving, renaming and making files for the desktop, never replacing what is there:
//! a clash is an error (`AlreadyExists`), not an overwrite.

use std::io;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};

use rustix::fs::{CWD, RenameFlags, renameat_with};
use rustix::io::Errno;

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
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        // Not every file system knows the flag: encrypted home folders (ecryptfs) and some
        // network ones do not.
        Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => rename_new_plain(from, to),
        done => done.map_err(io::Error::from),
    }
}

/// `rename_new` without the flag. A hard link never replaces anything, so a file goes
/// through one; folders, and file systems without hard links, are looked at first.
fn rename_new_plain(from: &Path, to: &Path) -> io::Result<()> {
    if !from.symlink_metadata()?.is_dir() {
        match std::fs::hard_link(from, to) {
            Ok(()) => {
                return std::fs::remove_file(from).inspect_err(|_| {
                    // Not left in both places.
                    let _ = std::fs::remove_file(to);
                });
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(e),
            Err(_) => {}
        }
    }
    match to.symlink_metadata() {
        Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => std::fs::rename(from, to),
        Err(e) => Err(e),
    }
}

/// Local files in a `text/uri-list` (what programs offer when files are dragged): only
/// `file://` URIs without a host (or `localhost`), decoded; comments and other schemes
/// (web addresses) are left out.
pub fn parse_uri_list(list: &str) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    list.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.strip_prefix("file://"))
        .filter_map(|rest| {
            let path = rest.strip_prefix("localhost").unwrap_or(rest);
            path.starts_with('/').then_some(path)
        })
        .filter_map(|path| {
            let bytes = percent_decode(path)?;
            (!bytes.contains(&0)).then(|| PathBuf::from(std::ffi::OsString::from_vec(bytes)))
        })
        .collect()
}

/// A `file://` URI for an absolute `path` (bytes outside the unreserved set escaped).
pub fn to_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            uri.push(char::from(b));
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri
}

/// `%XX` escapes to bytes (None: a broken escape).
pub(crate) fn percent_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Some(out)
}

/// A path in `dir` for a file named `name` that does not exist yet: `name`, else
/// `stem (2).ext`, `stem (3).ext`…
pub fn free_name(dir: &Path, name: &std::ffi::OsStr) -> io::Result<PathBuf> {
    free_name_besides(dir, name, &[])
}

/// [`free_name`], also skipping the names in `taken` (planned, not made yet).
pub fn free_name_besides(dir: &Path, name: &std::ffi::OsStr, taken: &[PathBuf]) -> io::Result<PathBuf> {
    let free = |p: &Path| p.symlink_metadata().is_err() && !taken.iter().any(|t| t == p);
    let first = dir.join(name);
    if free(&first) {
        return Ok(first);
    }
    // "archive.tar.gz" keeps its whole suffix; ".hidden" and folders their whole name.
    let text = name.to_string_lossy();
    let (stem, ext) = match text.find('.').filter(|&i| i > 0 && !first.is_dir()) {
        Some(i) => (&text[..i], &text[i..]),
        None => (&text[..], ""),
    };
    for n in 2..1000 {
        let candidate = dir.join(format!("{stem} ({n}){ext}"));
        if free(&candidate) {
            return Ok(candidate);
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "no free file name"))
}

/// Whether two paths are on the same file system (a move there is a rename).
pub fn same_device(a: &Path, b: &Path) -> bool {
    match (a.symlink_metadata(), b.metadata()) {
        (Ok(a), Ok(b)) => a.dev() == b.dev(),
        _ => false,
    }
}

/// Copy `from` (a file, a link or a whole folder) to `to`, which must not exist:
/// permissions, modification times and symbolic links are kept. On failure what was
/// made of `to` is removed again.
pub fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    if let (Ok(f), Some(parent)) = (from.canonicalize(), to.parent())
        && parent.canonicalize().is_ok_and(|p| p.starts_with(&f))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a folder cannot be copied into itself",
        ));
    }
    let mut created = false;
    let made = copy_inner(from, to, &mut created);
    // Only what this copy made goes; something already at `to` stays.
    if made.is_err() && created {
        let _ = if to.is_dir() && !to.is_symlink() {
            std::fs::remove_dir_all(to)
        } else {
            std::fs::remove_file(to)
        };
    }
    made
}

/// `created`: set once `to` itself was made (its contents may still fail).
fn copy_inner(from: &Path, to: &Path, created: &mut bool) -> io::Result<()> {
    let meta = from.symlink_metadata()?;
    let kind = meta.file_type();
    if kind.is_symlink() {
        symlink(std::fs::read_link(from)?, to)?;
        *created = true;
        Ok(())
    } else if kind.is_dir() {
        std::fs::create_dir(to)?;
        *created = true;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_inner(&entry.path(), &to.join(entry.file_name()), &mut false)?;
        }
        std::fs::set_permissions(to, meta.permissions())
    } else if kind.is_file() {
        let mut src = std::fs::File::open(from)?;
        let mut dst = std::fs::File::create_new(to)?;
        *created = true;
        io::copy(&mut src, &mut dst)?;
        dst.set_permissions(meta.permissions())?;
        if let Ok(t) = meta.modified() {
            let _ = dst.set_modified(t);
        }
        Ok(())
    } else {
        // Devices, pipes and sockets are not copied.
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "not a regular file or folder",
        ))
    }
}

/// Move `from` to `to` (which must not exist): a rename on one file system, otherwise
/// a copy and then the original removed, only once the copy is whole.
pub fn move_to(from: &Path, to: &Path) -> io::Result<()> {
    match rename_new(from, to) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            copy_tree(from, to)?;
            if from.is_dir() && !from.is_symlink() {
                std::fs::remove_dir_all(from)
            } else {
                std::fs::remove_file(from)
            }
        }
        other => other,
    }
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
    fn rename_without_the_flag() {
        let d = tmp("plain");
        let p = |name: &str| d.join(name);
        let clash = |from: &str, to: &str| {
            let e = rename_new_plain(&p(from), &p(to)).expect_err("clash");
            assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{from} {to}");
        };
        std::fs::write(p("a"), "a").expect("write");
        std::fs::write(p("b"), "b").expect("write");
        std::fs::create_dir(p("dir")).expect("dir");
        std::fs::create_dir(p("empty")).expect("dir");
        symlink("nowhere", p("link")).expect("link");
        for (from, to) in [
            ("a", "b"),
            ("a", "empty"),
            ("a", "link"),
            ("dir", "empty"),
            ("dir", "b"),
        ] {
            clash(from, to);
        }
        assert_eq!(std::fs::read_to_string(p("b")).expect("b"), "b");
        for (from, to) in [("a", "a2"), ("dir", "dir2"), ("link", "link2")] {
            rename_new_plain(&p(from), &p(to)).expect("rename");
            assert!(p(from).symlink_metadata().is_err(), "{from}");
        }
        assert_eq!(std::fs::read_to_string(p("a2")).expect("a2"), "a");
        assert!(p("dir2").is_dir());
        assert_eq!(
            std::fs::read_link(p("link2")).expect("link2"),
            Path::new("nowhere")
        );
        assert!(rename_new_plain(&p("none"), &p("x")).is_err());
        let _ = std::fs::remove_dir_all(&d);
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

    #[test]
    fn uri_lists() {
        let list = "# comment\r\nfile:///home/a/Zdj%C4%99cie%201.jpg\r\nhttps://example.com/x.png\r\n\
                    file://localhost/tmp/b\r\nfile://otherhost/c\r\nfile:///bad%2\r\nfile:///n%00ul\r\n";
        assert_eq!(
            parse_uri_list(list),
            vec![PathBuf::from("/home/a/Zdjęcie 1.jpg"), PathBuf::from("/tmp/b")]
        );
        let odd = PathBuf::from("/home/a/Zdjęcie 1#%?.jpg");
        assert_eq!(to_uri(&odd), "file:///home/a/Zdj%C4%99cie%201%23%25%3F.jpg");
        assert_eq!(parse_uri_list(&to_uri(&odd)), vec![odd]);
    }

    #[test]
    fn free_names_and_copies() {
        let d = tmp("copy");
        std::fs::write(d.join("a.txt"), "a").expect("write");
        assert_eq!(free_name(&d, "b.txt".as_ref()).expect("free"), d.join("b.txt"));
        assert_eq!(
            free_name(&d, "a.txt".as_ref()).expect("free"),
            d.join("a (2).txt")
        );
        std::fs::write(d.join("a (2).txt"), "a").expect("write");
        assert_eq!(
            free_name(&d, "a.txt".as_ref()).expect("free"),
            d.join("a (3).txt")
        );
        // Two files of one name in one drop.
        let taken = [d.join("b.txt")];
        assert_eq!(
            free_name_besides(&d, "b.txt".as_ref(), &taken).expect("free"),
            d.join("b (2).txt")
        );
        // A folder with a file, a link and a read-only file, copied whole.
        let src = d.join("src");
        std::fs::create_dir_all(src.join("sub")).expect("dir");
        std::fs::write(src.join("sub/f"), "f").expect("write");
        symlink("sub/f", src.join("link")).expect("link");
        std::fs::write(src.join("ro"), "r").expect("write");
        let mut perm = std::fs::metadata(src.join("ro")).expect("meta").permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(src.join("ro"), perm).expect("perm");
        assert_eq!(free_name(&d, "src".as_ref()).expect("free"), d.join("src (2)"));
        let dst = d.join("dst");
        copy_tree(&src, &dst).expect("copy");
        assert_eq!(std::fs::read_to_string(dst.join("sub/f")).expect("f"), "f");
        assert_eq!(
            std::fs::read_link(dst.join("link")).expect("link"),
            Path::new("sub/f")
        );
        assert!(
            std::fs::metadata(dst.join("ro"))
                .expect("ro")
                .permissions()
                .readonly()
        );
        // Never over something there, never into itself.
        assert!(copy_tree(&src, &dst).is_err());
        assert!(dst.exists());
        assert!(copy_tree(&src, &src.join("sub/inner")).is_err());
        assert!(!src.join("sub/inner").exists());
        // A move on one file system is a rename.
        assert!(same_device(&src, &d));
        move_to(&dst, &d.join("moved")).expect("move");
        assert!(!dst.exists() && d.join("moved/sub/f").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
