//! Slideshow order: which image of the slideshow directory comes next.
//!
//! The directory is re-read at every step (a few hundred file names take well under a
//! millisecond), so added and removed images are picked up without a file watcher. In order
//! mode the images go alphabetically; with `shuffle` every cycle is a new random permutation
//! that does not start with the image just shown.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const EXTENSIONS: [&str; 4] = ["jpg", "jpeg", "png", "webp"];

pub struct Slideshow {
    dir: PathBuf,
    shuffle: bool,
    /// Shuffle mode: the current cycle's permutation and the position in it.
    order: Vec<PathBuf>,
    pos: usize,
    current: Option<PathBuf>,
    rng: u64,
}

impl Slideshow {
    pub fn new(dir: PathBuf, shuffle: bool) -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
        Self {
            dir,
            shuffle,
            order: Vec::new(),
            pos: 0,
            current: None,
            // xorshift must not start at 0.
            rng: (now ^ u64::from(std::process::id()).rotate_left(32)) | 1,
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn shuffles(&self) -> bool {
        self.shuffle
    }

    pub fn current(&self) -> Option<&Path> {
        self.current.as_deref()
    }

    /// Move to the next image; None when the directory has no images.
    pub fn next(&mut self) -> Option<&Path> {
        self.step(true)
    }

    /// Move to the previous image.
    pub fn prev(&mut self) -> Option<&Path> {
        self.step(false)
    }

    fn step(&mut self, forward: bool) -> Option<&Path> {
        let files = scan(&self.dir);
        if files.is_empty() {
            self.current = None;
            self.order.clear();
            return None;
        }
        self.current = Some(if self.shuffle {
            self.step_shuffled(&files, forward)
        } else {
            step_sorted(&files, self.current.as_deref(), forward)
        });
        self.current.as_deref()
    }

    fn step_shuffled(&mut self, files: &[PathBuf], forward: bool) -> PathBuf {
        let present = |p: &PathBuf| files.binary_search(p).is_ok();
        if !self.order.is_empty() {
            // Walk the current permutation, skipping images that were removed.
            let n = self.order.len();
            let candidates: Vec<usize> = if forward {
                (self.pos + 1..n).collect()
            } else {
                (0..self.pos.min(n)).rev().collect()
            };
            if let Some(i) = candidates.into_iter().find(|&i| present(&self.order[i])) {
                self.pos = i;
                return self.order[i].clone();
            }
            if !forward {
                // Before the start of this cycle: stay on the current image if it is still there.
                if let Some(cur) = self.current.clone().filter(|c| present(c)) {
                    return cur;
                }
            }
        }
        // New cycle (also picks up added images).
        let mut order = files.to_vec();
        for i in (1..order.len()).rev() {
            let j = (self.random() % (i as u64 + 1)) as usize;
            order.swap(i, j);
        }
        if order.len() > 1 && self.current.as_ref() == Some(&order[0]) {
            order.swap(0, 1);
        }
        self.pos = 0;
        self.order = order;
        self.order[0].clone()
    }

    fn random(&mut self) -> u64 {
        // xorshift64
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        x
    }
}

/// Alphabetical neighbour of `current` (wrapping); the first image when there is none.
fn step_sorted(files: &[PathBuf], current: Option<&Path>, forward: bool) -> PathBuf {
    let Some(cur) = current else {
        return files[0].clone();
    };
    let n = files.len();
    let i = if forward {
        files.partition_point(|f| f.as_path() <= cur) % n
    } else {
        (files.partition_point(|f| f.as_path() < cur) + n - 1) % n
    };
    files[i].clone()
}

/// Image files directly in `dir` (no subdirectories), sorted.
pub fn scan(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file() || t.is_symlink()))
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
        })
        .collect();
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str, files: &[&str]) -> Self {
            let dir = std::env::temp_dir().join(format!("jantar-slideshow-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("sub.jpg")).ok();
            for f in files {
                std::fs::write(dir.join(f), b"x").ok();
            }
            Self(dir)
        }
        fn name(p: Option<&Path>) -> String {
            p.and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn scan_keeps_images_only() {
        let d = TempDir::new("scan", &["b.JPG", "a.png", "c.webp", "notes.txt", "d.jpeg"]);
        let names: Vec<String> = scan(&d.0).iter().map(|p| TempDir::name(Some(p))).collect();
        assert_eq!(names, ["a.png", "b.JPG", "c.webp", "d.jpeg"]);
    }

    #[test]
    fn sorted_order_wraps_both_ways() {
        let d = TempDir::new("sorted", &["a.jpg", "b.jpg", "c.jpg"]);
        let mut s = Slideshow::new(d.0.clone(), false);
        let seq: Vec<String> = (0..4).map(|_| TempDir::name(s.next())).collect();
        assert_eq!(seq, ["a.jpg", "b.jpg", "c.jpg", "a.jpg"]);
        assert_eq!(TempDir::name(s.prev()), "c.jpg");
        assert_eq!(TempDir::name(s.prev()), "b.jpg");
    }

    #[test]
    fn sorted_order_follows_directory_changes() {
        let d = TempDir::new("changes", &["a.jpg", "c.jpg"]);
        let mut s = Slideshow::new(d.0.clone(), false);
        assert_eq!(TempDir::name(s.next()), "a.jpg");
        std::fs::write(d.0.join("b.jpg"), b"x").ok();
        assert_eq!(TempDir::name(s.next()), "b.jpg");
        std::fs::remove_file(d.0.join("c.jpg")).ok();
        assert_eq!(TempDir::name(s.next()), "a.jpg");
    }

    #[test]
    fn shuffle_shows_every_image_once_per_cycle() {
        let names = ["1.jpg", "2.jpg", "3.jpg", "4.jpg", "5.jpg"];
        let d = TempDir::new("shuffle", &names);
        let mut s = Slideshow::new(d.0.clone(), true);
        let mut last = String::new();
        for _ in 0..3 {
            let cycle: Vec<String> = (0..5).map(|_| TempDir::name(s.next())).collect();
            let unique: HashSet<&String> = cycle.iter().collect();
            assert_eq!(unique.len(), 5, "{cycle:?}");
            assert_ne!(cycle[0], last, "a cycle must not repeat the previous image");
            last = cycle[4].clone();
        }
    }

    #[test]
    fn shuffle_prev_goes_back_within_the_cycle() {
        let d = TempDir::new("shuffle-prev", &["1.jpg", "2.jpg", "3.jpg"]);
        let mut s = Slideshow::new(d.0.clone(), true);
        let first = TempDir::name(s.next());
        let second = TempDir::name(s.next());
        assert_ne!(first, second);
        assert_eq!(TempDir::name(s.prev()), first);
        assert_eq!(TempDir::name(s.prev()), first, "stays at the start of the cycle");
    }

    #[test]
    fn empty_or_missing_directory() {
        let d = TempDir::new("empty", &[]);
        assert!(Slideshow::new(d.0.clone(), true).next().is_none());
        assert!(Slideshow::new(d.0.join("missing"), false).next().is_none());
    }
}
