//! Files that are the same (Commands > Find duplicates): by size, then by the start of
//! what they hold, then by all of it (SHA-256). Nothing is deleted or marked here.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use sha2::Digest;

use crate::panel::Entry;

/// Files that begin differently are not read any further.
const HEAD: u64 = 16 * 1024;

/// How far it is: files looked at, then the part of the reading done (0..=1).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Progress {
    pub scanned: usize,
    pub part: Option<f32>,
}

type Sum = [u8; 32];

/// Look for the same files among `roots` (folders with all they hold, or files) in a
/// thread: `tell` gets the progress about ten times a second, `done` the groups, those
/// taking the most space first; the names are paths under `dir`. Setting `stop` ends it
/// early, without `done`.
pub fn start(
    dir: PathBuf,
    roots: Vec<PathBuf>,
    hidden: bool,
    stop: Arc<AtomicBool>,
    tell: impl Fn(Progress) + Send + 'static,
    done: impl FnOnce(Vec<Vec<Entry>>) + Send + 'static,
) {
    std::thread::spawn(move || {
        if let Some(groups) = find(&dir, &roots, hidden, &stop, &tell) {
            done(groups);
        }
    });
}

/// `None` when stopped.
fn find(
    dir: &Path,
    roots: &[PathBuf],
    hidden: bool,
    stop: &AtomicBool,
    tell: &dyn Fn(Progress),
) -> Option<Vec<Vec<Entry>>> {
    let mut at = Progress::default();
    let mut last = Instant::now();
    let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    // Hard links are one file: only the first name of each counts. So is a file met twice.
    let mut seen: HashSet<(u64, u64)> = HashSet::new();
    let mut look = |path: &Path| {
        at.scanned += 1;
        if let Ok(meta) = path.symlink_metadata()
            && meta.is_file()
            && meta.len() > 0
            && seen.insert((meta.dev(), meta.ino()))
        {
            by_size.entry(meta.len()).or_default().push(path.to_path_buf());
        }
        if last.elapsed() >= Duration::from_millis(100) {
            last = Instant::now();
            tell(at);
        }
        true
    };
    for root in roots {
        let is_dir = root.symlink_metadata().is_ok_and(|m| m.is_dir());
        if is_dir {
            crate::ops::walk(root, hidden, stop, |path, _, kind| kind.is_dir() || look(path));
        } else {
            look(root);
        }
    }
    drop(seen);
    by_size.retain(|_, paths| paths.len() > 1);

    let mut reader = Reader {
        stop,
        tell,
        at,
        read: 0,
        total: by_size
            .iter()
            .map(|(size, paths)| size.min(&HEAD) * paths.len() as u64)
            .sum(),
        last,
    };
    let mut same: Vec<(u64, Vec<PathBuf>)> = Vec::new();
    let mut longer: Vec<(u64, Vec<PathBuf>)> = Vec::new();
    for (size, paths) in by_size {
        let to = if size <= HEAD { &mut same } else { &mut longer };
        to.extend(reader.split(paths, HEAD)?.into_iter().map(|g| (size, g)));
    }
    reader.total += longer.iter().map(|(size, g)| size * g.len() as u64).sum::<u64>();
    for (size, paths) in longer {
        same.extend(reader.split(paths, u64::MAX)?.into_iter().map(|g| (size, g)));
    }

    let mut groups: Vec<Vec<Entry>> = same
        .into_iter()
        .map(|(_, mut paths)| {
            paths.sort();
            paths
                .iter()
                .filter_map(|p| {
                    let name = p.strip_prefix(dir).ok()?.to_string_lossy().into_owned();
                    Entry::of(p, name)
                })
                .collect::<Vec<_>>()
        })
        .filter(|g| g.len() > 1)
        .collect();
    groups.sort_by(|a, b| wasted(b).cmp(&wasted(a)).then_with(|| a[0].name.cmp(&b[0].name)));
    (!stop.load(Ordering::Relaxed)).then_some(groups)
}

/// Bytes that all but one of the group take.
fn wasted(group: &[Entry]) -> u64 {
    group.iter().skip(1).map(|e| e.size).sum()
}

struct Reader<'a> {
    stop: &'a AtomicBool,
    tell: &'a dyn Fn(Progress),
    at: Progress,
    read: u64,
    total: u64,
    last: Instant,
}

impl Reader<'_> {
    /// `paths` split into groups that hold the same, by their first `limit` bytes;
    /// files alone in what they hold, or that cannot be read, are left out.
    fn split(&mut self, paths: Vec<PathBuf>, limit: u64) -> Option<Vec<Vec<PathBuf>>> {
        let mut by_sum: HashMap<Sum, Vec<PathBuf>> = HashMap::new();
        for path in paths {
            match self.sum(&path, limit) {
                Ok(sum) => by_sum.entry(sum).or_default().push(path),
                Err(_) if self.stop.load(Ordering::Relaxed) => return None,
                Err(e) => log::info!("duplicates: {} left out: {e}", path.display()),
            }
        }
        Some(by_sum.into_values().filter(|g| g.len() > 1).collect())
    }

    fn sum(&mut self, path: &Path, limit: u64) -> io::Result<Sum> {
        let mut file = File::open(path)?.take(limit);
        let mut sum = sha2::Sha256::new();
        let mut buf = vec![0u8; if limit == HEAD { HEAD as usize } else { 256 * 1024 }];
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let n = match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            sum.update(&buf[..n]);
            self.read += n as u64;
            if self.last.elapsed() >= Duration::from_millis(100) {
                self.last = Instant::now();
                self.at.part = Some((self.read as f64 / self.total.max(1) as f64).min(1.0) as f32);
                (self.tell)(self.at);
            }
        }
        Ok(sum.finalize().into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_files_in_groups() {
        let d = std::env::temp_dir().join(format!("amber-dup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("a/.hid")).expect("test");
        let put = |name: &str, data: &[u8]| std::fs::write(d.join(name), data).expect("test");
        put("x.txt", b"mleko");
        put("a/y.txt", b"mleko");
        put("a/other.txt", b"chleb"); // the same size
        put("a/.hid/z.txt", b"mleko");
        put("empty1", b"");
        put("empty2", b"");
        // The same start, a different end.
        let mut big = vec![7u8; 100_000];
        put("big1", &big);
        put("a/big2", &big);
        big[99_999] = 8;
        put("big3", &big);
        std::fs::hard_link(d.join("big3"), d.join("a/big3-link")).expect("test");
        std::os::unix::fs::symlink(d.join("x.txt"), d.join("link.txt")).expect("test");

        let names = |roots: &[PathBuf], hidden| -> Vec<Vec<String>> {
            find(&d, roots, hidden, &AtomicBool::new(false), &|_| {})
                .expect("not stopped")
                .into_iter()
                .map(|g| g.into_iter().map(|e| e.name).collect())
                .collect()
        };
        let whole = [d.clone()];
        assert_eq!(names(&whole, false), [["a/big2", "big1"], ["a/y.txt", "x.txt"]]);
        assert_eq!(names(&whole, true)[1], ["a/.hid/z.txt", "a/y.txt", "x.txt"]);
        // Only what was marked.
        assert_eq!(
            names(&[d.join("a"), d.join("x.txt")], false),
            [["a/y.txt", "x.txt"]]
        );
        assert!(find(&d, &whole, false, &AtomicBool::new(true), &|_| {}).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }
}
