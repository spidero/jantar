//! Synchronizing the two panels' folders: what differs between them, file by file in
//! every folder under them, and which way each difference is copied. Nothing is ever
//! deleted: a file only on one side is copied to the other, a newer one over the older.

use std::collections::BTreeMap;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Why an entry is listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    OnlyLeft,
    OnlyRight,
    LeftNewer,
    RightNewer,
    /// The same time but another size, or a file on one side and a folder on the other:
    /// not copied unless asked.
    Differ,
}

/// Which way a difference is copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// From the left panel's folder to the right one's.
    Right,
    Left,
    Skip,
}

impl Way {
    /// The next one for Space: right, left, skipped.
    pub fn next(self) -> Self {
        match self {
            Way::Right => Way::Left,
            Way::Left => Way::Skip,
            Way::Skip => Way::Right,
        }
    }

    pub fn arrow(self) -> &'static str {
        match self {
            Way::Right => "→",
            Way::Left => "←",
            Way::Skip => "–",
        }
    }
}

impl Why {
    /// The way a difference goes unless changed: towards the side that lacks it or has
    /// it older.
    pub fn way(self) -> Way {
        match self {
            Why::OnlyLeft | Why::LeftNewer => Way::Right,
            Why::OnlyRight | Why::RightNewer => Way::Left,
            Why::Differ => Way::Skip,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diff {
    /// The path under both folders ("a/b.txt").
    pub rel: String,
    /// A folder (on the side that has it): copied whole.
    pub dir: bool,
    pub why: Why,
    pub way: Way,
}

/// At most this many differences are listed.
pub const MAX_DIFFS: usize = 10_000;

/// Times closer than this many seconds are the same (FAT keeps them to two seconds).
const SLACK: i64 = 2;

#[derive(Clone, Copy)]
struct Meta {
    dir: bool,
    size: u64,
    mtime: i64,
}

/// What differs between `left` and `right` and the folders under them, by path (case
/// ignored); `true` with it when there was more than [`MAX_DIFFS`]. Links are not
/// followed (one is compared as a file). Names starting with a dot are left out unless
/// `hidden`. Setting `stop` ends it early (`Interrupted`).
pub fn compare(left: &Path, right: &Path, hidden: bool, stop: &AtomicBool) -> io::Result<(Vec<Diff>, bool)> {
    let mut out = Vec::new();
    // The two folders themselves have to be there; below them an unreadable folder is
    // only left out.
    let (l, r) = (list(left, hidden)?, list(right, hidden)?);
    let full = walk(left, right, "", (l, r), hidden, stop, &mut out)?;
    // Shown as the panels sort names: without regard to case.
    out.sort_by_cached_key(|d| d.rel.to_lowercase());
    Ok((out, full))
}

/// Compare the listed folder `rel`; returns whether the list got full.
fn walk(
    left: &Path,
    right: &Path,
    rel: &str,
    (l, r): (BTreeMap<String, Meta>, BTreeMap<String, Meta>),
    hidden: bool,
    stop: &AtomicBool,
    out: &mut Vec<Diff>,
) -> io::Result<bool> {
    let mut names: Vec<&String> = l.keys().chain(r.keys()).collect();
    names.sort();
    names.dedup();
    for name in names {
        if stop.load(Ordering::Relaxed) {
            return Err(crate::ops::interrupted());
        }
        if out.len() >= MAX_DIFFS {
            return Ok(true);
        }
        let path = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        let mut push = |dir: bool, why: Why| {
            out.push(Diff {
                rel: path.clone(),
                dir,
                why,
                way: why.way(),
            });
        };
        match (l.get(name), r.get(name)) {
            (Some(a), None) => push(a.dir, Why::OnlyLeft),
            (None, Some(b)) => push(b.dir, Why::OnlyRight),
            (Some(a), Some(b)) if a.dir && b.dir => {
                let lists = (
                    list(&left.join(&path), hidden).unwrap_or_default(),
                    list(&right.join(&path), hidden).unwrap_or_default(),
                );
                if walk(left, right, &path, lists, hidden, stop, out)? {
                    return Ok(true);
                }
            }
            (Some(a), Some(b)) if a.dir || b.dir => push(false, Why::Differ),
            (Some(a), Some(b)) => {
                let dt = a.mtime - b.mtime;
                if dt > SLACK {
                    push(false, Why::LeftNewer);
                } else if dt < -SLACK {
                    push(false, Why::RightNewer);
                } else if a.size != b.size {
                    push(false, Why::Differ);
                }
            }
            (None, None) => {}
        }
    }
    Ok(false)
}

fn list(dir: &Path, hidden: bool) -> io::Result<BTreeMap<String, Meta>> {
    let mut map = BTreeMap::new();
    for item in std::fs::read_dir(dir)? {
        let item = item?;
        let name = item.file_name().to_string_lossy().into_owned();
        if !hidden && name.starts_with('.') {
            continue;
        }
        let Ok(meta) = item.path().symlink_metadata() else {
            continue;
        };
        map.insert(
            name,
            Meta {
                dir: meta.is_dir(),
                size: meta.len(),
                mtime: meta.mtime(),
            },
        );
    }
    Ok(map)
}

/// What to copy where: (from, to) for each difference not skipped.
pub fn pairs(left: &Path, right: &Path, diffs: &[Diff]) -> Vec<(PathBuf, PathBuf)> {
    diffs
        .iter()
        .filter_map(|d| match d.way {
            Way::Right => Some((left.join(&d.rel), right.join(&d.rel))),
            Way::Left => Some((right.join(&d.rel), left.join(&d.rel))),
            Way::Skip => None,
        })
        .collect()
}

/// How many go right and how many left.
pub fn counts(diffs: &[Diff]) -> (usize, usize) {
    diffs.iter().fold((0, 0), |(r, l), d| match d.way {
        Way::Right => (r + 1, l),
        Way::Left => (r, l + 1),
        Way::Skip => (r, l),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{Duration, SystemTime};

    fn at(path: &Path, text: &str, secs_ago: u64) {
        fs::write(path, text).expect("test files");
        let t = SystemTime::now() - Duration::from_secs(secs_ago);
        fs::File::options()
            .write(true)
            .open(path)
            .expect("test files")
            .set_modified(t)
            .expect("test files");
    }

    #[test]
    fn differences_both_ways() {
        let tmp = std::env::temp_dir().join(format!("amber-sync-{}", std::process::id()));
        let (a, b) = (tmp.join("a"), tmp.join("b"));
        for d in [&a, &b] {
            fs::create_dir_all(d.join("sub")).expect("test files");
        }
        fs::create_dir_all(a.join("nowy")).expect("test files");
        at(&a.join("nowy/x"), "x", 100);
        at(&a.join("same"), "s", 100);
        at(&b.join("same"), "s", 101);
        at(&a.join("sub/newer"), "new", 10);
        at(&b.join("sub/newer"), "old", 1000);
        at(&a.join("sub/older"), "old", 1000);
        at(&b.join("sub/older"), "new", 10);
        at(&b.join("only-b"), "b", 50);
        at(&a.join("size"), "abc", 100);
        at(&b.join("size"), "abcdef", 100);
        at(&a.join(".hidden"), "h", 100);
        let stop = AtomicBool::new(false);
        let (diffs, full) = compare(&a, &b, false, &stop).expect("test files");
        assert!(!full);
        let got: Vec<(&str, Why, Way, bool)> = diffs
            .iter()
            .map(|d| (d.rel.as_str(), d.why, d.way, d.dir))
            .collect();
        assert_eq!(
            got,
            vec![
                ("nowy", Why::OnlyLeft, Way::Right, true),
                ("only-b", Why::OnlyRight, Way::Left, false),
                ("size", Why::Differ, Way::Skip, false),
                ("sub/newer", Why::LeftNewer, Way::Right, false),
                ("sub/older", Why::RightNewer, Way::Left, false),
            ]
        );
        assert_eq!(counts(&diffs), (2, 2));
        let p = pairs(&a, &b, &diffs);
        assert_eq!(p[0], (a.join("nowy"), b.join("nowy")));
        assert_eq!(p[1], (b.join("only-b"), a.join("only-b")));
        assert_eq!(p.len(), 4);
        let (with_hidden, _) = compare(&a, &b, true, &stop).expect("test files");
        assert_eq!(with_hidden[0].rel, ".hidden");
        stop.store(true, Ordering::Relaxed);
        assert!(compare(&a, &b, false, &stop).is_err());
        assert!(compare(&a, &tmp.join("none"), false, &AtomicBool::new(false)).is_err());
        fs::remove_dir_all(&tmp).expect("test files");
    }
}
