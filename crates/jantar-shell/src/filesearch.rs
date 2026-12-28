//! Files found by name for the application menu's search. There is no index and nothing
//! runs in the background: a thread walks the home folder when something was typed, and
//! ends with the menu.
//!
//! The walk goes level by level, so the files nearest to the home folder come first. It
//! stays on the home folder's file system (no network folders, no other disks), does not
//! follow symbolic links, skips hidden files and folders and gives up after [`TIME`].

use std::collections::{HashSet, VecDeque};
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use jantar_xdg::apps::fold;
use jantar_xdg::mime::MimeDb;
use smithay_client_toolkit::reexports::calloop::channel::Sender;

/// Fewer letters than this are in too many names.
const MIN_LETTERS: usize = 3;
/// Files shown at most.
const MAX_SHOWN: usize = 8;
/// Matches collected at most, to pick the best from.
const MAX_FOUND: usize = 400;
const MAX_DEPTH: usize = 10;
const TIME: Duration = Duration::from_millis(2500);
/// Wait this long for the next letter before walking.
const PAUSE: Duration = Duration::from_millis(150);
/// Folders full of files nobody looks for by name.
const SKIPPED: [&str; 3] = ["node_modules", "__pycache__", "lost+found"];

/// A file or folder found.
pub struct Found {
    pub path: PathBuf,
    pub name: String,
    /// The folder it is in, `~` for the home folder.
    pub place: String,
    /// Icon names, best first.
    pub icons: Vec<String>,
}

/// The files for search number `search`.
pub struct Answer {
    pub search: u64,
    pub files: Vec<Found>,
}

/// The searching thread; dropping this ends it.
pub struct Finder {
    ask: mpsc::Sender<(u64, String)>,
    current: Arc<AtomicU64>,
}

impl Finder {
    pub fn start(home: PathBuf, answers: Sender<Answer>) -> Option<Self> {
        let (ask, asked) = mpsc::channel::<(u64, String)>();
        let current = Arc::new(AtomicU64::new(0));
        let now = current.clone();
        std::thread::Builder::new()
            .name("file-search".into())
            .spawn(move || run(&home, &asked, &now, &answers))
            .map_err(|e| log::warn!("cannot start the file search: {e}"))
            .ok()?;
        Some(Self { ask, current })
    }

    /// Look for `query`; a search still running stops. The number is the answer's.
    pub fn search(&self, query: &str) -> u64 {
        let number = self.stop();
        if query.chars().filter(|c| c.is_alphanumeric()).count() >= MIN_LETTERS {
            // An error: the thread is gone, and there are no answers.
            let _ = self.ask.send((number, query.to_owned()));
        }
        number
    }

    fn stop(&self) -> u64 {
        self.current.fetch_add(1, Ordering::Relaxed) + 1
    }
}

impl Drop for Finder {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(home: &Path, asked: &mpsc::Receiver<(u64, String)>, now: &AtomicU64, answers: &Sender<Answer>) {
    let mut mime = None;
    while let Ok(mut ask) = asked.recv() {
        // Only the last of what was typed quickly.
        loop {
            match asked.recv_timeout(PAUSE) {
                Ok(newer) => ask = newer,
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
        let (search, query) = ask;
        let start = Instant::now();
        let stop = || now.load(Ordering::Relaxed) != search;
        let Some(paths) = walk(home, &query, &stop, start + TIME) else {
            continue;
        };
        log::debug!(
            "file search: {} shown for {query:?} in {} ms",
            paths.len(),
            start.elapsed().as_millis()
        );
        let mime = mime.get_or_insert_with(MimeDb::load);
        let files = paths
            .into_iter()
            .map(|path| Found {
                name: path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                place: place(home, &path),
                icons: mime.icon_names(&path),
                path,
            })
            .collect();
        if answers.send(Answer { search, files }).is_err() {
            return;
        }
    }
}

/// The folder of `path`, short: `~/Documents`.
fn place(home: &Path, path: &Path) -> String {
    let dir = path.parent().unwrap_or(path);
    match dir.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => dir.display().to_string(),
    }
}

/// The best matches for `query` below `home`; None when stopped.
fn walk(home: &Path, query: &str, stop: &dyn Fn() -> bool, until: Instant) -> Option<Vec<PathBuf>> {
    let query = fold(query);
    let words: Vec<&str> = query.split_whitespace().collect();
    let mounts = mount_points(&std::fs::read("/proc/self/mountinfo").unwrap_or_default());
    let mut found: Vec<(u32, PathBuf)> = Vec::new();
    let mut dirs = VecDeque::from([(home.to_path_buf(), 0)]);
    'walk: while let Some((dir, depth)) = dirs.pop_front() {
        if stop() {
            return None;
        }
        if Instant::now() > until {
            log::debug!("file search: out of time");
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let Ok(kind) = entry.file_type() else { continue };
            // A desktop entry is a program from who knows where, not a document; the
            // installed ones are among the applications.
            if name.starts_with('.') || name.ends_with(".desktop") || SKIPPED.contains(&&*name) {
                continue;
            }
            if kind.is_dir() {
                let path = entry.path();
                // Another file system may be a network one that does not answer: even
                // asking it for a file's type could wait.
                if mounts.contains(&path) {
                    continue;
                }
                if depth < MAX_DEPTH {
                    dirs.push_back((path, depth + 1));
                }
            }
            if (kind.is_dir() || kind.is_file())
                && let Some(rank) = rank(&fold(&name), &words)
            {
                found.push((rank, entry.path()));
                if found.len() >= MAX_FOUND {
                    break 'walk;
                }
            }
        }
    }
    // A stable sort: equal ones stay nearest first.
    found.sort_by_key(|(rank, _)| *rank);
    Some(found.into_iter().map(|(_, p)| p).take(MAX_SHOWN).collect())
}

/// Where file systems are mounted, from `/proc/self/mountinfo` (the fifth field; spaces
/// and the like are written as `\\040`).
fn mount_points(info: &[u8]) -> HashSet<PathBuf> {
    info.split(|b| *b == b'\n')
        .filter_map(|line| line.split(|b| *b == b' ').nth(4))
        .map(|field| {
            let mut out = Vec::with_capacity(field.len());
            let mut rest = field;
            while let [first, tail @ ..] = rest {
                if let (b'\\', [a @ b'0'..=b'3', b @ b'0'..=b'7', c @ b'0'..=b'7', after @ ..]) =
                    (first, tail)
                {
                    out.push((a - b'0') * 64 + (b - b'0') * 8 + (c - b'0'));
                    rest = after;
                } else {
                    out.push(*first);
                    rest = tail;
                }
            }
            PathBuf::from(OsString::from_vec(out))
        })
        .collect()
}

/// How well a (folded) name matches, 0 is best; None when a word is not in it.
fn rank(name: &str, words: &[&str]) -> Option<u32> {
    let mut sum = 0;
    for word in words {
        let at = name.find(word)?;
        let starts = |i: usize| !name[..i].ends_with(char::is_alphanumeric);
        sum += if at == 0 {
            0
        } else if name.match_indices(word).any(|(i, _)| starts(i)) {
            1
        } else {
            2
        };
    }
    Some(sum)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn mounts_with_spaces() {
        let info =
            b"36 35 98:0 / /home/a/My\\040disk rw - ext4 /dev/sda1 rw\n37 35 0:5 / /proc rw - proc proc rw\n";
        let want = [PathBuf::from("/home/a/My disk"), PathBuf::from("/proc")];
        assert_eq!(mount_points(info), HashSet::from(want));
    }

    fn names(home: &Path, query: &str) -> Vec<String> {
        walk(home, query, &|| false, Instant::now() + Duration::from_secs(20))
            .unwrap()
            .iter()
            .map(|p| p.strip_prefix(home).unwrap().display().to_string())
            .collect()
    }

    /// How long a walk of the real home folder takes: `cargo test --release -p jantar-shell
    /// real_home -- --ignored --nocapture`.
    #[test]
    #[ignore = "walks the real home folder"]
    fn real_home() {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        for query in ["qzxqzx", "readme", "umowa"] {
            let start = Instant::now();
            let n = walk(&home, query, &|| false, start + Duration::from_secs(60))
                .unwrap()
                .len();
            println!("{query}: {n} in {} ms", start.elapsed().as_millis());
        }
    }

    #[test]
    fn finds_by_name_nearest_and_best_first() {
        let home = std::env::temp_dir().join(format!("jantar-filesearch-{}", std::process::id()));
        for d in ["Dokumenty/Umowy", ".cache", "node_modules"] {
            std::fs::create_dir_all(home.join(d)).unwrap();
        }
        for f in [
            "Dokumenty/Umowy/Umowa najmu 2026.pdf",
            "Dokumenty/stara umowa.odt",
            "Dokumenty/przedumowa.txt",
            "Dokumenty/Zażalenie.txt",
            ".cache/umowa.txt",
            "node_modules/umowa.js",
            "umowa.desktop",
        ] {
            std::fs::write(home.join(f), "").unwrap();
        }
        std::os::unix::fs::symlink(&home, home.join("Dokumenty/umowa-link")).unwrap();
        assert_eq!(
            names(&home, "umow"),
            [
                "Dokumenty/Umowy",
                "Dokumenty/Umowy/Umowa najmu 2026.pdf",
                "Dokumenty/stara umowa.odt",
                "Dokumenty/przedumowa.txt",
            ]
        );
        assert_eq!(
            names(&home, "2026 UMOWA"),
            ["Dokumenty/Umowy/Umowa najmu 2026.pdf"]
        );
        assert_eq!(names(&home, "zazal"), ["Dokumenty/Zażalenie.txt"]);
        assert!(walk(&home, "umow", &|| true, Instant::now() + TIME).is_none());
        assert_eq!(place(&home, &home.join("a.txt")), "~");
        assert_eq!(place(&home, &home.join("Dokumenty/a.txt")), "~/Dokumenty");
        std::fs::remove_dir_all(&home).unwrap();
    }
}
