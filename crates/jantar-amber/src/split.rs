//! Splitting a file into parts and joining them again, as Total Commander does:
//! `name.001`, `name.002`… and `name.crc` with the whole file's name, size and CRC32.
//! Its own parts (`photo.001` and `photo.crc` of `photo.zip`) are joined as well.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use crate::ops::Worker;

/// The names have three digits.
pub const MAX_PARTS: u64 = 999;

/// A `.crc` file longer than this is not one.
const MAX_CRC: u64 = 64 * 1024;

/// How many parts of `part` bytes a file of `size` makes; `None` when that is not
/// between 2 and [`MAX_PARTS`].
pub fn count(size: u64, part: u64) -> Option<u64> {
    let n = (part > 0).then(|| size.div_ceil(part))?;
    (2..=MAX_PARTS).contains(&n).then_some(n)
}

/// The number of a part's name ("a.zip.003" is 3).
pub fn number(name: &str) -> Option<u64> {
    let (stem, digits) = name.rsplit_once('.')?;
    let ok = !stem.is_empty() && digits.len() == 3 && digits.bytes().all(|b| b.is_ascii_digit());
    ok.then(|| digits.parse().ok()).flatten().filter(|n| *n > 0)
}

/// Files in `dir` that parts of `name` would be mixed up with.
pub fn in_the_way(dir: &Path, name: &str) -> Vec<String> {
    let mut there: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            n.strip_prefix(name)
                .is_some_and(|end| end == ".crc" || (end.len() == 4 && number(n).is_some()))
        })
        .collect();
    there.sort();
    there
}

/// What reads `inner` and counts the CRC32 of what went through. At the end it fails
/// with `wrong` when that is not the sum `expected`.
struct Summed<'a, R> {
    inner: R,
    sum: &'a mut crc32fast::Hasher,
    expected: Option<(u32, &'a str)>,
}

impl<R: Read> Read for Summed<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.sum.update(&buf[..n]);
        if n == 0
            && !buf.is_empty()
            && let Some((expected, wrong)) = self.expected
            && self.sum.clone().finalize() != expected
        {
            return Err(io::Error::new(io::ErrorKind::InvalidData, wrong));
        }
        Ok(n)
    }
}

/// Split `file` into parts of `part` bytes in `dir`. When it fails or is stopped, the
/// parts made so far are removed.
pub fn split(w: &mut Worker, file: &Path, dir: &Path, part: u64) {
    let mut made = Vec::new();
    if let Err(e) = split_into(w, file, dir, part, &mut made) {
        for p in made {
            let _ = std::fs::remove_file(p);
        }
        if e.kind() != io::ErrorKind::Interrupted {
            w.error(file, &e);
        }
    }
}

fn split_into(w: &mut Worker, file: &Path, dir: &Path, part: u64, made: &mut Vec<PathBuf>) -> io::Result<()> {
    let name = file
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let mut src = File::open(file)?;
    let size = src.metadata()?.len();
    let n = count(size, part).ok_or(io::ErrorKind::InvalidInput)?;
    w.progress.bytes_total = size;
    let mut sum = crc32fast::Hasher::new();
    for i in 1..=n {
        let part_name = format!("{name}.{i:03}");
        let to = dir.join(&part_name);
        w.progress.name = part_name;
        let mut piece = Summed {
            inner: (&mut src).take(part),
            sum: &mut sum,
            expected: None,
        };
        // Never over a file that is there; a part half made is removed there.
        w.write_from(&mut piece, None, &to, false, None, None)?;
        made.push(to);
    }
    let read: u64 = w.progress.bytes_done;
    if read != size {
        return Err(io::Error::other("the file changed meanwhile"));
    }
    let crc = dir.join(format!("{name}.crc"));
    let mut out = File::create_new(&crc)?;
    made.push(crc);
    let sum = sum.finalize();
    write!(out, "filename={name}\r\nsize={size}\r\ncrc32={sum:08X}\r\n")
}

/// Parts found, to be joined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parts {
    pub files: Vec<PathBuf>,
    pub size: u64,
    /// The whole file's name.
    pub name: String,
    /// Its CRC32, when a `.crc` file is there.
    pub sum: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// This part is not there.
    Missing(String),
    /// Together they are not as long as the `.crc` file says.
    Size {
        are: u64,
        should: u64,
    },
    Failed(String),
}

/// The parts that `path` (any of them) belongs to.
pub fn parts_of(path: &Path) -> Result<Parts, Problem> {
    let failed = |e: io::Error| Problem::Failed(e.to_string());
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let (Some(_), Some(dir)) = (number(&name), path.parent()) else {
        return Err(Problem::Failed(name));
    };
    let stem = &name[..name.len() - 4];
    let mut numbers: Vec<u64> = std::fs::read_dir(dir)
        .map_err(failed)?
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            (n.len() == name.len() && n.starts_with(stem)).then(|| number(&n))?
        })
        .collect();
    numbers.sort_unstable();
    if let Some((i, _)) = numbers
        .iter()
        .zip(1..)
        .find(|(n, i)| *n != i)
        .map(|(n, i)| (i, n))
    {
        return Err(Problem::Missing(format!("{stem}.{i:03}")));
    }
    let files: Vec<PathBuf> = numbers
        .iter()
        .map(|n| dir.join(format!("{stem}.{n:03}")))
        .collect();
    let mut size = 0;
    for f in &files {
        size += f.metadata().map_err(failed)?.len();
    }
    let mut parts = Parts {
        files,
        size,
        name: stem.to_string(),
        sum: None,
    };
    let crc = [".crc", ".CRC"].iter().find_map(|end| {
        let file = dir.join(format!("{stem}{end}"));
        let meta = file.metadata().ok()?;
        (meta.is_file() && meta.len() <= MAX_CRC).then(|| std::fs::read(file).ok())?
    });
    if let Some(crc) = crc {
        let text = String::from_utf8_lossy(&crc);
        let value = |key: &str| {
            text.lines().find_map(|l| {
                let (k, v) = l.split_once('=')?;
                k.trim().eq_ignore_ascii_case(key).then(|| v.trim())
            })
        };
        if let Some(should) = value("size").and_then(|v| v.parse().ok())
            && should != size
        {
            return Err(Problem::Size { are: size, should });
        }
        parts.sum = value("crc32").and_then(|v| u32::from_str_radix(v, 16).ok());
        // Only a name: never a path out of the folder.
        if let Some(n) = value("filename").and_then(|n| jantar_xdg::files::valid_name(n).ok()) {
            parts.name = n.to_string();
        }
    }
    Ok(parts)
}

/// The parts one after another, each opened when it is its turn.
struct Chain {
    left: std::vec::IntoIter<PathBuf>,
    now: Option<File>,
}

impl Read for Chain {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.now.is_none() {
                match self.left.next() {
                    Some(p) => self.now = Some(File::open(p)?),
                    None => return Ok(0),
                }
            }
            if let Some(f) = &mut self.now {
                match f.read(buf)? {
                    0 => self.now = None,
                    n => return Ok(n),
                }
            }
        }
    }
}

/// Join `parts` into `to`, asking when that is taken. With a wrong sum (told as `wrong`)
/// no file is left, and one that was there stays as it was.
pub fn join(w: &mut Worker, parts: Parts, to: &Path, wrong: &str) {
    let Some(first) = parts.files.first().cloned() else {
        return;
    };
    w.progress.bytes_total = parts.size;
    w.progress.name = parts.name.clone();
    let done = w.claim(&first, (parts.size, 0), to).and_then(|claimed| {
        let Some((to, replace)) = claimed else {
            return Ok(());
        };
        let mut sum = crc32fast::Hasher::new();
        let mut src = Summed {
            inner: Chain {
                left: parts.files.into_iter(),
                now: None,
            },
            sum: &mut sum,
            expected: parts.sum.map(|s| (s, wrong)),
        };
        w.write_from(&mut src, None, &to, replace, None, None)
    });
    if let Err(e) = done
        && e.kind() != io::ErrorKind::Interrupted
    {
        w.error(to, &e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::{Kind, Report, start_task};

    fn run(work: impl FnOnce(&mut Worker) + Send + 'static) -> Vec<String> {
        let (tx, rx) = std::sync::mpsc::channel();
        let _job = start_task(Kind::Split, 1, move |r| tx.send(r).expect("send"), work);
        loop {
            if let Report::Finished { errors } = rx.recv().expect("report") {
                return errors;
            }
        }
    }

    #[test]
    fn counts_and_numbers() {
        assert_eq!(count(100, 30), Some(4));
        assert_eq!(count(90, 30), Some(3));
        assert_eq!(count(30, 30), None);
        assert_eq!(count(30, 0), None);
        assert_eq!(count(1000, 1), None);
        assert_eq!(number("a.zip.003"), Some(3));
        assert_eq!(number("a.000"), None);
        assert_eq!(number("a.03"), None);
        assert_eq!(number(".001"), None);
    }

    #[test]
    fn split_and_joined_again() {
        let d = std::env::temp_dir().join(format!("amber-split-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("out")).expect("test");
        let out = d.join("out");
        let data: Vec<u8> = (0..2_500_000u32).map(|i| (i % 251) as u8).collect();
        let file = d.join("a b.zip");
        std::fs::write(&file, &data).expect("test");
        let (f, o) = (file.clone(), out.clone());
        assert_eq!(run(move |w| split(w, &f, &o, 1_000_000)), [""; 0]);
        let len = |n: &str| std::fs::metadata(out.join(n)).map(|m| m.len()).ok();
        assert_eq!(len("a b.zip.001"), Some(1_000_000));
        assert_eq!(len("a b.zip.003"), Some(500_000));
        assert_eq!(len("a b.zip.004"), None);
        assert_eq!(in_the_way(&out, "a b.zip").len(), 4);
        assert!(in_the_way(&out, "b.zip").is_empty());

        // From any part; the sum and the name are in the .crc file.
        let parts = parts_of(&out.join("a b.zip.002")).expect("parts");
        assert_eq!((parts.files.len(), parts.size), (3, 2_500_000));
        assert_eq!(parts.name, "a b.zip");
        assert_eq!(parts.sum, Some(crc32fast::hash(&data)));
        let (p, to) = (parts.clone(), out.join("whole"));
        assert!(run(move |w| join(w, p, &to, "bad")).is_empty());
        assert_eq!(std::fs::read(out.join("whole")).expect("test"), data);

        // A damaged part: told, and nothing left.
        let mut bad = std::fs::read(out.join("a b.zip.002")).expect("test");
        bad[5] ^= 1;
        std::fs::write(out.join("a b.zip.002"), bad).expect("test");
        let (p, to) = (parts, out.join("damaged"));
        assert_eq!(run(move |w| join(w, p, &to, "bad")), ["damaged: bad"]);
        assert_eq!(len("damaged"), None);

        // Parts missing in the middle and at the end.
        std::fs::remove_file(out.join("a b.zip.003")).expect("test");
        assert!(matches!(
            parts_of(&out.join("a b.zip.001")),
            Err(Problem::Size { are: 2_000_000, .. })
        ));
        std::fs::rename(out.join("a b.zip.002"), out.join("a b.zip.003")).expect("test");
        assert_eq!(
            parts_of(&out.join("a b.zip.001")),
            Err(Problem::Missing("a b.zip.002".into()))
        );

        // A part's name taken: nothing written over it, the parts made are taken back.
        let other = d.join("other");
        std::fs::create_dir_all(&other).expect("test");
        std::fs::write(other.join("a b.zip.002"), "mine").expect("test");
        let (f, o) = (file, other.clone());
        assert_eq!(run(move |w| split(w, &f, &o, 1_000_000)).len(), 1);
        assert_eq!(in_the_way(&other, "a b.zip"), ["a b.zip.002"]);
        assert_eq!(std::fs::read(other.join("a b.zip.002")).expect("test"), b"mine");

        // Total Commander's own: the name only in the .crc file, never a path.
        std::fs::write(d.join("photo.001"), "ab").expect("test");
        std::fs::write(d.join("photo.002"), "c").expect("test");
        std::fs::write(
            d.join("photo.crc"),
            "filename=photo.png\r\nsize=3\r\ncrc32=352441C2\r\n",
        )
        .expect("test");
        let p = parts_of(&d.join("photo.001")).expect("parts");
        assert_eq!((p.name.as_str(), p.sum), ("photo.png", Some(0x352441C2)));
        std::fs::write(d.join("photo.crc"), "filename=../../x\r\n").expect("test");
        assert_eq!(parts_of(&d.join("photo.001")).expect("parts").name, "photo");
        let _ = std::fs::remove_dir_all(&d);
    }
}
