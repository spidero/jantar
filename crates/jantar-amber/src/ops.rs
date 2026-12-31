//! File operations in a thread of their own: the window stays responsive and shows
//! progress in bytes. A name already taken at the target is a question for the user
//! (replace, skip, a new name, or cancel; once or for all); a folder into a folder of
//! the same name is merged, asking only about the files that clash. A copy into its
//! own folder gets a free name, "name (2)", without asking.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Copy,
    Move,
    Trash,
    /// Out of the Trash for good.
    Delete,
    /// Out of an archive.
    Extract,
    /// Into a new archive.
    Pack,
    /// Into parts, and parts into one file.
    Split,
    Join,
    /// Into or out of an archive that is there (a ZIP).
    Update,
}

/// The user's answer to a name already taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Replace,
    Skip,
    /// The copy gets a free name, "name (2)".
    Rename,
    Cancel,
}

/// How far an operation is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Progress {
    pub items_done: usize,
    pub items_total: usize,
    /// Bytes to copy (0 when nothing is copied: a rename, the Trash).
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub name: String,
}

impl Progress {
    /// Done, 0..=1: by bytes when there are bytes to copy, else by entries.
    pub fn part(&self) -> f32 {
        if self.bytes_total > 0 {
            (self.bytes_done as f64 / self.bytes_total as f64).min(1.0) as f32
        } else if self.items_total > 0 {
            (self.items_done as f32 / self.items_total as f32).min(1.0)
        } else {
            0.0
        }
    }
}

/// Size and time (seconds) of an entry that is not on the disk.
pub type Meta = Option<(u64, i64)>;

/// What the thread reports.
#[derive(Debug)]
pub enum Report {
    Progress(Progress),
    /// A plugin answered (its columns' texts) or was turned off.
    Plugin(crate::plugins::Answer),
    /// `target` exists: the thread waits for `Job::answer`.
    Conflict {
        source: PathBuf,
        target: PathBuf,
        /// Size and time of an entry that is not on the disk (inside an archive).
        source_meta: Option<(u64, i64)>,
        target_meta: Option<(u64, i64)>,
    },
    /// All done (or cancelled): one line per entry that failed.
    Finished {
        errors: Vec<String>,
    },
    /// Counting the size of `path` (Properties): found so far, `done` at the end.
    Size {
        path: PathBuf,
        tally: Tally,
        done: bool,
    },
    /// Counting the folder at `path` for its line in a panel (Space).
    DirSize {
        path: PathBuf,
        bytes: u64,
        done: bool,
    },
    /// The checksums of `path`: how much is read (0..=1), at the end all of them.
    Sums {
        path: PathBuf,
        part: f32,
        done: Option<Result<crate::sums::Sums, String>>,
    },
    /// Searching (Alt+F7): entries found since the last report, files looked at so
    /// far, and whether it is over.
    Found {
        entries: Vec<crate::panel::Entry>,
        scanned: usize,
        done: bool,
    },
    /// An archive read (Enter on it, or again when it changed): to be shown in
    /// panel `side` at its folder `inner` (`None`: where it is shown already).
    Listed {
        side: usize,
        file: PathBuf,
        format: crate::archive::Format,
        inner: Option<String>,
        items: Result<Vec<crate::archive::Item>, String>,
    },
    /// The two folders compared (synchronizing): the differences, and whether there
    /// were more than listed.
    Compared {
        left: PathBuf,
        right: PathBuf,
        result: Result<(Vec<crate::sync::Diff>, bool), String>,
    },
    /// Files that are the same: how far it is, at the end the groups.
    Duplicates {
        at: crate::dup::Progress,
        groups: Option<Vec<Vec<crate::panel::Entry>>>,
    },
    /// The quick view's file read.
    Quick {
        what: crate::quick::Shown,
        viewer: Box<crate::viewer::Viewer>,
    },
    /// A server's folder read in a thread (`id` of the [`crate::app`] loading).
    DirRead {
        id: u64,
        entries: std::io::Result<Vec<crate::panel::Entry>>,
    },
    /// A server being mounted asks something, or is mounted (or not).
    /// An event of the connection with this id.
    Server(u64, crate::servers::Event),
    /// A server unmounted (its name), or why not; then connected to this address again.
    Disconnected {
        name: String,
        result: Result<(), String>,
        then_connect: Option<String>,
    },
    /// Two files compared (F3's place shows how they differ).
    Diffed(std::io::Result<crate::compare::Outcome>),
    /// A small picture for the icon view, or that there is none.
    Thumb(crate::thumbs::Done),
    /// The picture for the viewer, decoded in a thread.
    Picture {
        path: PathBuf,
        picture: Result<tiny_skia::Pixmap, String>,
    },
}

/// What counting a folder found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    pub bytes: u64,
    pub files: u64,
    pub dirs: u64,
}

/// Count what is in `dir` (links not followed) in a thread: `send` gets the tally about
/// ten times a second and once more at the end (`true`). Setting `stop` ends it early,
/// without the last call.
pub fn count(dir: PathBuf, stop: Arc<AtomicBool>, send: impl Fn(Tally, bool) + Send + 'static) {
    std::thread::spawn(move || {
        let mut tally = Tally::default();
        let mut todo = vec![dir];
        let mut last = Instant::now();
        while let Some(d) = todo.pop() {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let Ok(entries) = std::fs::read_dir(&d) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(meta) = entry.path().symlink_metadata() else {
                    continue;
                };
                if meta.is_dir() {
                    tally.dirs += 1;
                    todo.push(entry.path());
                } else {
                    tally.files += 1;
                    tally.bytes += meta.len();
                }
            }
            if last.elapsed() >= Duration::from_millis(100) {
                last = Instant::now();
                send(tally, false);
            }
        }
        if !stop.load(Ordering::Relaxed) {
            send(tally, true);
        }
    });
}

/// What Alt+F7 looks for.
#[derive(Debug, Clone)]
pub struct Search {
    pub root: PathBuf,
    pub names: Names,
    pub text: Holds,
    /// Bytes, from and to (both included); with either, only files are found.
    pub size: (Option<u64>, Option<u64>),
    /// Modification time in Unix seconds, from and to (both included).
    pub time: (Option<i64>, Option<i64>),
    /// Hidden files and folders too.
    pub hidden: bool,
    /// Every file but no folders ("All files from subfolders").
    pub flat: bool,
}

/// Which names a search takes.
#[derive(Debug, Clone)]
pub enum Names {
    All,
    /// See [`crate::panel::matches_masks`].
    Masks(String),
    Regex(regex::Regex),
}

/// What the files found hold.
#[derive(Debug, Clone)]
pub enum Holds {
    Anything,
    /// This text, case ignored.
    Text(String),
    /// A line matching it.
    Regex(regex::bytes::Regex),
}

impl Search {
    /// All the files under `root` in one list.
    pub fn all_files(root: PathBuf, hidden: bool) -> Self {
        Self {
            root,
            names: Names::All,
            text: Holds::Anything,
            size: (None, None),
            time: (None, None),
            hidden,
            flat: true,
        }
    }

    /// At most this many results; the search stops there.
    pub fn limit(&self) -> usize {
        if self.flat { MAX_FLAT } else { MAX_FOUND }
    }

    fn takes_name(&self, name: &str) -> bool {
        match &self.names {
            Names::All => true,
            Names::Masks(m) => crate::panel::matches_masks(m, name),
            Names::Regex(re) => re.is_match(name),
        }
    }

    fn takes_entry(&self, e: &crate::panel::Entry) -> bool {
        fn within<T: PartialOrd>(v: T, (from, to): (Option<T>, Option<T>)) -> bool {
            from.is_none_or(|f| v >= f) && to.is_none_or(|t| v <= t)
        }
        let sized = self.size.0.is_some() || self.size.1.is_some();
        !(self.flat && e.dir)
            && (!sized || (!e.dir && within(e.size, self.size)))
            && within(e.mtime, self.time)
    }

    /// Whether the regular file at `path` holds what is looked for.
    fn takes_file(&self, path: &Path, stop: &AtomicBool) -> bool {
        match &self.text {
            Holds::Anything => true,
            // Lower case once here for all files: see `search`.
            Holds::Text(needle) => contains(path, needle, stop).unwrap_or(false),
            Holds::Regex(re) => has_line(path, re, stop).unwrap_or(false),
        }
    }
}

/// [`Search::limit`] of a search, and of all the files in one list.
const MAX_FOUND: usize = 10_000;
const MAX_FLAT: usize = 50_000;

/// Folders of the system that are not files on a disk: not searched from "/".
const PSEUDO: [&str; 4] = ["/proc", "/sys", "/dev", "/run"];

/// Look for `what` under its root in a thread (links not followed): `send` gets what
/// was found about ten times a second and once more at the end (`true`). Setting
/// `stop` ends it early, without the last call. Names are paths under the root.
pub fn search(
    mut what: Search,
    stop: Arc<AtomicBool>,
    send: impl Fn(Vec<crate::panel::Entry>, usize, bool) + Send + 'static,
) {
    std::thread::spawn(move || {
        if let Holds::Text(t) = &mut what.text {
            *t = t.to_lowercase();
        }
        let mut found = Vec::new();
        let (mut total, mut scanned) = (0, 0);
        let mut last = Instant::now();
        walk(&what.root, what.hidden, &stop, |path, name, kind| {
            scanned += 1;
            if what.takes_name(name)
                && let Ok(rel) = path.strip_prefix(&what.root)
                && let Some(entry) = crate::panel::Entry::of(path, rel.to_string_lossy().into_owned())
                && what.takes_entry(&entry)
                && (matches!(what.text, Holds::Anything) || (kind.is_file() && what.takes_file(path, &stop)))
            {
                found.push(entry);
                total += 1;
            }
            if last.elapsed() >= Duration::from_millis(100) {
                last = Instant::now();
                send(std::mem::take(&mut found), scanned, false);
            }
            total < what.limit()
        });
        if !stop.load(Ordering::Relaxed) {
            send(found, scanned, true);
        }
    });
}

/// Everything under `root` (links not followed, [`PSEUDO`] not entered) given to `each`
/// with its path, name and kind, until that says `false` or `stop` is set. Folders that
/// cannot be read are left out.
pub(crate) fn walk(
    root: &Path,
    hidden: bool,
    stop: &AtomicBool,
    mut each: impl FnMut(&Path, &str, std::fs::FileType) -> bool,
) {
    let mut todo = vec![root.to_path_buf()];
    while let Some(d) = todo.pop() {
        let Ok(items) = std::fs::read_dir(&d) else {
            continue;
        };
        for item in items.flatten() {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let name = item.file_name();
            let name = name.to_string_lossy();
            if !hidden && name.starts_with('.') {
                continue;
            }
            let path = item.path();
            let Ok(kind) = item.file_type() else { continue };
            if !each(&path, &name, kind) {
                return;
            }
            if kind.is_dir() && !PSEUDO.iter().any(|p| path == Path::new(p)) {
                todo.push(path);
            }
        }
    }
}

/// Whether the file at `path` holds `needle` (already in lower case), read a piece at
/// a time; a piece's end is kept for a match across two pieces.
fn contains(path: &Path, needle: &str, stop: &AtomicBool) -> io::Result<bool> {
    const PIECE: usize = 256 * 1024;
    let mut file = std::fs::File::open(path)?;
    let keep = needle.len() * 2 + 8;
    let mut buf = Vec::with_capacity(PIECE + keep);
    let mut piece = vec![0; PIECE];
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(false);
        }
        let n = file.read(&mut piece)?;
        if n == 0 {
            return Ok(false);
        }
        buf.extend_from_slice(&piece[..n]);
        if String::from_utf8_lossy(&buf).to_lowercase().contains(needle) {
            return Ok(true);
        }
        let cut = buf.len().saturating_sub(keep);
        buf.drain(..cut);
    }
}

/// Whether a line of the file at `path` matches `re`; a line longer than a piece (a
/// binary file) is matched piece by piece.
fn has_line(path: &Path, re: &regex::bytes::Regex, stop: &AtomicBool) -> io::Result<bool> {
    use std::io::BufRead;
    const PIECE: u64 = 1 << 20;
    let mut file = io::BufReader::with_capacity(64 * 1024, File::open(path)?);
    let mut line = Vec::new();
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(false);
        }
        line.clear();
        if (&mut file).take(PIECE).read_until(b'\n', &mut line)? == 0 {
            return Ok(false);
        }
        // Without its end, so `$` is the end of the text also in a Windows file.
        let text = line.strip_suffix(b"\n").unwrap_or(&line);
        if re.is_match(text.strip_suffix(b"\r").unwrap_or(text)) {
            return Ok(true);
        }
    }
}

/// A running operation: `cancel` stops it (within a moment, also inside a big file).
pub struct Job {
    pub kind: Kind,
    pub cancel: Arc<AtomicBool>,
    pub progress: Progress,
    pub started: Instant,
    answers: mpsc::Sender<(Answer, bool)>,
}

impl Job {
    /// Answer a conflict; `all`: the same for every conflict still to come.
    pub fn answer(&self, answer: Answer, all: bool) {
        let _ = self.answers.send((answer, all));
    }

    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        // A thread waiting for an answer is waiting no more.
        self.answer(Answer::Cancel, true);
    }

    /// Seconds still to go, from the speed so far (None until it can be told).
    pub fn eta(&self) -> Option<u64> {
        let p = &self.progress;
        let secs = self.started.elapsed().as_secs_f64();
        if p.bytes_total == 0 || p.bytes_done == 0 || secs < 1.0 {
            return None;
        }
        let rate = p.bytes_done as f64 / secs;
        Some((p.bytes_total.saturating_sub(p.bytes_done) as f64 / rate).ceil() as u64)
    }

    /// Bytes per second so far.
    pub fn speed(&self) -> Option<u64> {
        let secs = self.started.elapsed().as_secs_f64();
        (secs >= 1.0 && self.progress.bytes_done > 0).then(|| (self.progress.bytes_done as f64 / secs) as u64)
    }
}

/// Where `item` goes when copied or moved to `dest`: into `dest` when that is a folder,
/// else `dest` itself is the new name (one entry only).
pub fn target(item: &Path, dest: &Path, single: bool) -> Option<PathBuf> {
    if dest.is_dir() || !single {
        let name = item.file_name()?;
        if item.parent() == Some(dest) {
            // A copy into its own folder: "name (2)" (a move there is left out before).
            return jantar_xdg::files::free_name(dest, name).ok();
        }
        Some(dest.join(name))
    } else {
        Some(dest.to_path_buf())
    }
}

/// Run `kind` on `items` (into `dest` for copy and move), reporting through `send`.
pub fn start(
    kind: Kind,
    items: Vec<PathBuf>,
    dest: Option<PathBuf>,
    send: impl Fn(Report) + Send + 'static,
) -> Job {
    let cancel = Arc::new(AtomicBool::new(false));
    let (answers, answer_rx) = mpsc::channel();
    let stop = cancel.clone();
    let total = items.len();
    std::thread::spawn(move || {
        let mut w = Worker {
            kind,
            cancel: &stop,
            send: &send,
            answers: &answer_rx,
            progress: Progress {
                items_total: total,
                ..Progress::default()
            },
            last_sent: None,
            always: None,
            errors: Vec::new(),
            // Copies within a server are made there (asked once, in this thread: it
            // checks the connection).
            remote: dest
                .as_deref()
                .filter(|_| kind == Kind::Copy)
                .and_then(crate::servers::Remote::of),
        };
        w.run(&items, dest.as_deref());
        let errors = w.errors;
        send(Report::Finished { errors });
    });
    Job {
        kind,
        cancel,
        progress: Progress {
            items_total: total,
            ..Progress::default()
        },
        started: Instant::now(),
        answers,
    }
}

/// Run `work` in a thread as an operation of `kind` on `items` entries: it gets the
/// worker for progress, questions and errors, as the operations above use it.
pub fn start_task(
    kind: Kind,
    items: usize,
    send: impl Fn(Report) + Send + 'static,
    work: impl FnOnce(&mut Worker) + Send + 'static,
) -> Job {
    let cancel = Arc::new(AtomicBool::new(false));
    let (answers, answer_rx) = mpsc::channel();
    let stop = cancel.clone();
    std::thread::spawn(move || {
        let mut w = Worker {
            kind,
            cancel: &stop,
            send: &send,
            answers: &answer_rx,
            progress: Progress {
                items_total: items,
                ..Progress::default()
            },
            last_sent: None,
            always: None,
            errors: Vec::new(),
            remote: None,
        };
        w.tick(true);
        work(&mut w);
        w.tick(true);
        let errors = w.errors;
        send(Report::Finished { errors });
    });
    Job {
        kind,
        cancel,
        progress: Progress {
            items_total: items,
            ..Progress::default()
        },
        started: Instant::now(),
        answers,
    }
}

const CHUNK: usize = 1 << 20;
/// Progress reports at most this often.
const TICK: Duration = Duration::from_millis(100);

pub(crate) fn interrupted() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "cancelled")
}

pub(crate) struct Worker<'a> {
    kind: Kind,
    cancel: &'a AtomicBool,
    send: &'a dyn Fn(Report),
    answers: &'a mpsc::Receiver<(Answer, bool)>,
    pub(crate) progress: Progress,
    last_sent: Option<Instant>,
    /// The answer chosen "for all".
    always: Option<Answer>,
    errors: Vec<String>,
    /// The server a copy goes to, when it can run commands there.
    remote: Option<crate::servers::Remote>,
}

impl Worker<'_> {
    pub(crate) fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub(crate) fn tick(&mut self, force: bool) {
        if force || self.last_sent.is_none_or(|t| t.elapsed() >= TICK) {
            self.last_sent = Some(Instant::now());
            (self.send)(Report::Progress(self.progress.clone()));
        }
    }

    pub(crate) fn note(&mut self, line: String) {
        self.errors.push(line);
    }

    pub(crate) fn error(&mut self, path: &Path, e: &io::Error) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        self.errors.push(format!("{name}: {e}"));
    }

    fn run(&mut self, items: &[PathBuf], dest: Option<&Path>) {
        let single = items.len() == 1;
        // Bytes that will be copied: everything for a copy, a move only across disks.
        let on_server = |item: &Path| self.remote.as_ref().is_some_and(|r| item.starts_with(&r.point));
        let copies = |item: &Path| match (self.kind, dest) {
            // Within a server the server copies: no bytes come here.
            (Kind::Copy, _) => !on_server(item),
            (Kind::Move, Some(d)) => !jantar_xdg::files::same_device(item, d),
            _ => false,
        };
        let mut total = 0;
        for item in items {
            if self.cancelled() {
                break;
            }
            if copies(item) {
                total += tree_size(item, self.cancel);
            }
        }
        self.progress.bytes_total = total;
        for (i, item) in items.iter().enumerate() {
            if self.cancelled() {
                break;
            }
            self.progress.items_done = i;
            self.progress.name = item
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.tick(true);
            let done = match (self.kind, dest) {
                // Moved where it already is: nothing to do (a copy there gets "name (2)").
                (Kind::Move, Some(dest)) if item.parent() == Some(dest) && dest.is_dir() => Ok(()),
                (Kind::Copy | Kind::Move, Some(dest)) => match target(item, dest, single) {
                    Some(to) => self.transfer(item, &to),
                    None => Err(io::Error::new(io::ErrorKind::InvalidInput, "no target")),
                },
                (Kind::Copy | Kind::Move, None) => {
                    Err(io::Error::new(io::ErrorKind::InvalidInput, "no target"))
                }
                (Kind::Trash, _) => jantar_xdg::trash::put(item).map(|_| ()),
                (Kind::Delete, _) => delete(item, self.cancel),
                // Archives run through `start_task`.
                (Kind::Extract | Kind::Pack | Kind::Update | Kind::Split | Kind::Join, _) => {
                    Err(io::Error::new(io::ErrorKind::Unsupported, "archive work"))
                }
            };
            match done {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => break,
                Err(e) => self.error(item, &e),
                Ok(()) => {}
            }
        }
        self.progress.items_done = items.len();
        self.tick(true);
    }

    /// Copy each `from` to its `to` (synchronizing two folders): what is at `to` is
    /// replaced without asking (the user chose it from the list of differences), the
    /// folders on the way are made. Times are kept, so the copies compare the same.
    pub(crate) fn sync(&mut self, pairs: &[(PathBuf, PathBuf)]) {
        self.always = Some(Answer::Replace);
        let mut total = 0;
        for (from, _) in pairs {
            if self.cancelled() {
                return;
            }
            total += tree_size(from, self.cancel);
        }
        self.progress.bytes_total = total;
        for (i, (from, to)) in pairs.iter().enumerate() {
            if self.cancelled() {
                break;
            }
            self.progress.items_done = i;
            self.progress.name = from
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.tick(true);
            let made = to.parent().map_or(Ok(()), std::fs::create_dir_all);
            match made.and_then(|()| self.copy_item(from, to)) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => break,
                Err(e) => self.error(from, &e),
                Ok(()) => {}
            }
        }
        self.progress.items_done = pairs.len();
        self.tick(true);
    }

    /// Copy or move one selected entry to `to`.
    fn transfer(&mut self, item: &Path, to: &Path) -> io::Result<()> {
        if to == item {
            return Ok(());
        }
        let meta = item.symlink_metadata()?;
        // A folder cannot go into itself or one of its subfolders.
        if meta.is_dir()
            && let (Ok(from), Some(Ok(parent))) = (item.canonicalize(), to.parent().map(Path::canonicalize))
            && parent.starts_with(&from)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a folder cannot go into itself",
            ));
        }
        if self.kind == Kind::Move {
            self.move_item(item, to)
        } else {
            self.copy_item(item, to)
        }
    }

    /// `to` is taken: what to do. A cancel stops the whole operation.
    fn ask(&mut self, from: &Path, to: &Path) -> Answer {
        self.ask_about(from, to, (None, None))
    }

    /// [`Self::ask`] with the size and time of entries not on the disk.
    pub(crate) fn ask_about(&mut self, from: &Path, to: &Path, metas: (Meta, Meta)) -> Answer {
        if let Some(a) = self.always {
            return a;
        }
        (self.send)(Report::Conflict {
            source: from.to_path_buf(),
            target: to.to_path_buf(),
            source_meta: metas.0,
            target_meta: metas.1,
        });
        let (answer, all) = self.answers.recv().unwrap_or((Answer::Cancel, true));
        if all {
            self.always = Some(answer);
        }
        if answer == Answer::Cancel {
            self.cancel.store(true, Ordering::Relaxed);
        }
        answer
    }

    /// Resolve a taken target: Ok(None) skips, else the path to write and whether it
    /// replaces what is there.
    fn resolve(&mut self, from: &Path, to: &Path, copied: bool) -> io::Result<Option<(PathBuf, bool)>> {
        match self.ask(from, to) {
            Answer::Cancel => Err(interrupted()),
            Answer::Skip => {
                if copied {
                    self.progress.bytes_done += tree_size(from, self.cancel);
                }
                Ok(None)
            }
            Answer::Rename => {
                let dir = to.parent().unwrap_or(Path::new("/"));
                let name = to.file_name().unwrap_or_default();
                Ok(Some((jantar_xdg::files::free_name(dir, name)?, false)))
            }
            Answer::Replace => {
                if is_real_dir(to) {
                    // Only a folder is put in a folder's place (merged above).
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "a folder of that name is there",
                    ));
                }
                Ok(Some((to.to_path_buf(), true)))
            }
        }
    }

    /// Where an entry of an archive (`shown`, of `meta`) is written: `to`, or after a
    /// question when `to` is taken. Ok(None) skips; else the path and whether it
    /// replaces what is there.
    pub(crate) fn claim(
        &mut self,
        shown: &Path,
        meta: (u64, i64),
        to: &Path,
    ) -> io::Result<Option<(PathBuf, bool)>> {
        if to.symlink_metadata().is_err() {
            return Ok(Some((to.to_path_buf(), false)));
        }
        match self.ask_about(shown, to, (Some(meta), None)) {
            Answer::Cancel => Err(interrupted()),
            Answer::Skip => {
                self.progress.bytes_done += meta.0;
                Ok(None)
            }
            Answer::Rename => {
                let dir = to.parent().unwrap_or(Path::new("/"));
                let name = to.file_name().unwrap_or_default();
                Ok(Some((jantar_xdg::files::free_name(dir, name)?, false)))
            }
            Answer::Replace if is_real_dir(to) => Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "a folder of that name is there",
            )),
            Answer::Replace => Ok(Some((to.to_path_buf(), true))),
        }
    }

    /// Copy `from` to `to`; errors inside a folder are noted and the rest goes on.
    fn copy_item(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        if self.cancelled() {
            return Err(interrupted());
        }
        // Within a server, to a free name: copied there (`cp -a`), not through here.
        if let Some(r) = &self.remote
            && from.starts_with(&r.point)
            && to.starts_with(&r.point)
            && to.symlink_metadata().is_err()
            && let (Some(a), Some(b)) = (r.path(from), r.path(to))
        {
            let r = r.clone();
            r.run(&["cp", "-a", "--", &a, &b], self.cancel)?;
            if let Some(parent) = to.parent() {
                crate::servers::refresh(parent);
            }
            return Ok(());
        }
        let meta = from.symlink_metadata()?;
        let mut to = to.to_path_buf();
        let mut replace = false;
        if to.symlink_metadata().is_ok() {
            if meta.is_dir() && is_real_dir(&to) {
                return self.copy_children(from, &to);
            }
            match self.resolve(from, &to, true)? {
                None => return Ok(()),
                Some((t, r)) => (to, replace) = (t, r),
            }
        }
        let kind = meta.file_type();
        if kind.is_dir() {
            // The file in its place may be gone already (removed before the rename failed).
            if replace
                && let Err(e) = std::fs::remove_file(&to)
                && e.kind() != io::ErrorKind::NotFound
            {
                return Err(e);
            }
            std::fs::create_dir(&to)?;
            self.copy_children(from, &to)?;
            copy_dir_extras(from, &to, &meta);
            Ok(())
        } else if kind.is_symlink() {
            if replace {
                std::fs::remove_file(&to)?;
            }
            symlink(std::fs::read_link(from)?, &to)
        } else if kind.is_file() {
            self.copy_file(from, &to, &meta, replace)
        } else {
            // Devices, pipes and sockets are not copied.
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "not a regular file or folder",
            ))
        }
    }

    fn copy_children(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            match self.copy_item(&entry.path(), &to.join(entry.file_name())) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => return Err(e),
                Err(e) => self.error(&entry.path(), &e),
                Ok(()) => {}
            }
        }
        Ok(())
    }

    /// Copy a file in chunks (progress, cancel). A replaced file is written next to the
    /// old one and renamed over it: the old one stays whole until the new one is.
    fn copy_file(
        &mut self,
        from: &Path,
        to: &Path,
        meta: &std::fs::Metadata,
        replace: bool,
    ) -> io::Result<()> {
        let mut src = File::open(from)?;
        let whole = src.try_clone()?;
        self.write_from(
            &mut src,
            Some((&whole, meta.len())),
            to,
            replace,
            Some(meta.permissions()),
            meta.modified().ok(),
        )
    }

    /// Write what `src` gives to `to` in chunks (progress, cancel), as
    /// [`Self::copy_file`] does; `perms` and `mtime` are set when given. `whole` is the
    /// file `src` reads (with its size): cloned at once where the file system can
    /// (Btrfs, XFS), and its extended attributes are copied.
    pub(crate) fn write_from(
        &mut self,
        src: &mut dyn Read,
        whole: Option<(&File, u64)>,
        to: &Path,
        replace: bool,
        perms: Option<std::fs::Permissions>,
        mtime: Option<std::time::SystemTime>,
    ) -> io::Result<()> {
        let write_to = if replace {
            let name = to.file_name().unwrap_or_default().to_string_lossy();
            to.with_file_name(format!(".{name}.amber-part"))
        } else {
            to.to_path_buf()
        };
        let mut dst = std::fs::File::create_new(&write_to)?;
        let copied = (|| {
            let cloned = whole.is_some_and(|(f, _)| clone_file(f, &dst));
            if let Some((_, len)) = whole.filter(|_| cloned) {
                self.progress.bytes_done += len;
                self.tick(false);
            }
            let mut buf = vec![0u8; if cloned { 0 } else { CHUNK }];
            if !cloned {
                loop {
                    if self.cancelled() {
                        return Err(interrupted());
                    }
                    let n = match src.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(e) => return Err(e),
                    };
                    dst.write_all(&buf[..n])?;
                    self.progress.bytes_done += n as u64;
                    self.tick(false);
                }
            }
            // Before the permissions: a read-only file takes none.
            if let Some((f, _)) = whole {
                copy_xattrs(f, &dst, "user.");
            }
            if let Some(p) = perms {
                dst.set_permissions(p)?;
            }
            if let Some((f, _)) = whole {
                copy_xattrs(f, &dst, ACL);
            }
            if let Some(t) = mtime {
                let _ = dst.set_modified(t);
            }
            Ok(())
        })();
        drop(dst);
        let done = copied.and_then(|()| {
            if replace {
                std::fs::rename(&write_to, to)
            } else {
                Ok(())
            }
        });
        if done.is_err() {
            // Nothing half-made stays behind.
            let _ = std::fs::remove_file(&write_to);
        }
        done
    }

    /// Move `from` to `to`: a rename on one disk, a copy and removal across disks (each
    /// file removed once its copy is whole).
    pub(crate) fn move_item(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        if self.cancelled() {
            return Err(interrupted());
        }
        let meta = from.symlink_metadata()?;
        let mut to = to.to_path_buf();
        let mut replace = false;
        if to.symlink_metadata().is_ok() {
            if meta.is_dir() && is_real_dir(&to) {
                self.move_children(from, &to)?;
                // Left behind only when something in it stayed (skipped, failed).
                let _ = std::fs::remove_dir(from);
                return Ok(());
            }
            let across = !jantar_xdg::files::same_device(from, to.parent().unwrap_or(Path::new("/")));
            match self.resolve(from, &to, across)? {
                None => return Ok(()),
                Some((t, r)) => (to, replace) = (t, r),
            }
        }
        let renamed = if replace {
            if meta.is_dir() {
                // A folder in a file's place: the file goes first.
                std::fs::remove_file(&to).and_then(|()| jantar_xdg::files::rename_new(from, &to))
            } else {
                std::fs::rename(from, &to)
            }
        } else {
            jantar_xdg::files::rename_new(from, &to)
        };
        match renamed {
            Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
            other => return other,
        }
        let kind = meta.file_type();
        if kind.is_dir() {
            if replace {
                std::fs::remove_file(&to)?;
            }
            std::fs::create_dir(&to)?;
            self.move_children(from, &to)?;
            copy_dir_extras(from, &to, &meta);
            std::fs::remove_dir(from)
        } else if kind.is_symlink() {
            if replace {
                std::fs::remove_file(&to)?;
            }
            symlink(std::fs::read_link(from)?, &to)?;
            std::fs::remove_file(from)
        } else if kind.is_file() {
            self.copy_file(from, &to, &meta, replace)?;
            std::fs::remove_file(from)
        } else {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "not a regular file or folder",
            ))
        }
    }

    fn move_children(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            match self.move_item(&entry.path(), &to.join(entry.file_name())) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => return Err(e),
                Err(e) => self.error(&entry.path(), &e),
                Ok(()) => {}
            }
        }
        Ok(())
    }
}

/// Access lists (`setfacl`), beside the plain permissions.
const ACL: &str = "system.posix_acl_";

/// Make the empty `to` share the data of `from`; false where the file system cannot
/// (or they are on two of them).
fn clone_file(from: &File, to: &File) -> bool {
    rustix::fs::ioctl_ficlone(to, from).is_ok()
}

/// Copy the extended attributes whose names start with `prefix` (tags, where a file was
/// downloaded from). One that the target cannot hold is left out: the file matters more.
fn copy_xattrs(from: &File, to: &File, prefix: &str) {
    let Ok(size @ 1..) = rustix::fs::flistxattr_query(from) else {
        return;
    };
    let mut names = vec![0u8; size];
    let Ok(n) = rustix::fs::flistxattr(from, names.as_mut_slice()) else {
        return;
    };
    for name in names[..n].split(|b| *b == 0) {
        if !name.starts_with(prefix.as_bytes()) {
            continue;
        }
        let copied = rustix::fs::fgetxattr_query(from, name).and_then(|size| {
            let mut value = vec![0u8; size];
            let n = rustix::fs::fgetxattr(from, name, value.as_mut_slice())?;
            rustix::fs::fsetxattr(to, name, &value[..n], rustix::fs::XattrFlags::empty())
        });
        if let Err(e) = copied {
            log::debug!("attribute {} not copied: {e}", String::from_utf8_lossy(name));
        }
    }
}

/// The permissions and attributes of the folder `from` for its copy `to`.
fn copy_dir_extras(from: &Path, to: &Path, meta: &std::fs::Metadata) {
    let dirs = File::open(from).and_then(|a| Ok((a, File::open(to)?)));
    if let Ok((a, b)) = &dirs {
        copy_xattrs(a, b, "user.");
    }
    let _ = std::fs::set_permissions(to, meta.permissions());
    if let Ok((a, b)) = &dirs {
        copy_xattrs(a, b, ACL);
    }
}

pub(crate) fn is_real_dir(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
}

/// Bytes of the files in `path` (links not followed).
pub(crate) fn tree_size(path: &Path, cancel: &AtomicBool) -> u64 {
    let Ok(meta) = path.symlink_metadata() else {
        return 0;
    };
    if !meta.is_dir() {
        return if meta.is_file() { meta.len() } else { 0 };
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    let mut sum = 0;
    for entry in entries.flatten() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        sum += tree_size(&entry.path(), cancel);
    }
    sum
}

/// Delete for good: an item of the Trash with its info, something inside one of its
/// folders, or something on a server (which has no Trash), removed there when amber
/// can run commands on it.
fn delete(item: &Path, cancel: &AtomicBool) -> io::Result<()> {
    if let Some(r) = crate::servers::Remote::of(item)
        && item != r.point
        && let Some(path) = r.path(item)
    {
        r.run(&["rm", "-rf", "--", &path], cancel)?;
        if let Some(parent) = item.parent() {
            crate::servers::refresh(parent);
        }
        return Ok(());
    }
    let root = jantar_xdg::trash::files_dir();
    if let (Some(root), Some(name)) = (root, item.file_name())
        && item.parent() == Some(root.as_path())
    {
        return jantar_xdg::trash::delete(&name.to_string_lossy());
    }
    if is_real_dir(item) {
        std::fs::remove_dir_all(item)
    } else {
        std::fs::remove_file(item)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every result of a search, sorted.
    fn found(what: Search) -> Vec<String> {
        let (tx, rx) = mpsc::channel();
        search(what, Arc::new(AtomicBool::new(false)), move |e, _, done| {
            let _ = tx.send((e, done));
        });
        let mut names = Vec::new();
        for (entries, done) in rx {
            names.extend(entries.into_iter().map(|e| e.name));
            if done {
                break;
            }
        }
        names.sort();
        names
    }

    #[test]
    fn searching_names_and_text() {
        let root = tmp("search");
        std::fs::create_dir_all(root.join("a/b")).expect("dirs");
        std::fs::create_dir_all(root.join(".hidden")).expect("dirs");
        std::fs::write(root.join("x.txt"), "Kupić MLEKO i chleb").expect("write");
        std::fs::write(root.join("a/b/y.txt"), "nic").expect("write");
        std::fs::write(root.join("a/z.md"), "mleko").expect("write");
        std::fs::write(root.join(".hidden/w.txt"), "mleko").expect("write");
        // Across two pieces of the reading.
        let mut big = vec![b'x'; 256 * 1024 - 3];
        big.extend_from_slice(b"mleko");
        std::fs::write(root.join("a/big.log"), big).expect("write");
        let what = |masks: &str, text: &str, hidden| Search {
            root: root.clone(),
            names: match masks {
                "" => Names::All,
                m => Names::Masks(m.into()),
            },
            text: match text {
                "" => Holds::Anything,
                t => Holds::Text(t.into()),
            },
            size: (None, None),
            time: (None, None),
            hidden,
            flat: false,
        };
        assert_eq!(found(what("*.txt", "", false)), ["a/b/y.txt", "x.txt"]);
        assert_eq!(found(what("", "Mleko", false)), ["a/big.log", "a/z.md", "x.txt"]);
        assert_eq!(found(what("*.txt", "mleko", true)), [".hidden/w.txt", "x.txt"]);
        assert_eq!(found(what("b", "", false)), ["a/b"]);
        assert_eq!(
            found(Search::all_files(root.clone(), false)),
            ["a/b/y.txt", "a/big.log", "a/z.md", "x.txt"]
        );

        // By size (files only), by time, by regular expressions.
        let mut w = what("", "", false);
        w.size = (Some(5), Some(100));
        assert_eq!(found(w), ["a/z.md", "x.txt"]);
        let old = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
        File::open(root.join("a/z.md"))
            .and_then(|f| f.set_modified(old))
            .expect("time");
        let mut w = what("", "", false);
        w.time = (Some(900), Some(1000));
        assert_eq!(found(w), ["a/z.md"]);
        let mut w = what("", "", false);
        w.names = Names::Regex(crate::query::regex(r"^[xyz]\.(txt|md)$").expect("regex"));
        w.text = Holds::Regex(crate::query::bytes_regex(r"mleko( i|$)").expect("regex"));
        assert_eq!(found(w), ["a/z.md", "x.txt"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("amber-ops-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        dir
    }

    #[test]
    fn counting_a_tree() {
        let d = tmp("count");
        std::fs::create_dir_all(d.join("a/b")).expect("dirs");
        std::fs::write(d.join("x"), "12345").expect("write");
        std::fs::write(d.join("a/b/y"), "123").expect("write");
        symlink("/usr", d.join("link")).expect("link");
        let (tx, rx) = mpsc::channel();
        count(d.clone(), Arc::new(AtomicBool::new(false)), move |t, done| {
            if done {
                let _ = tx.send(t);
            }
        });
        let t = rx.recv_timeout(Duration::from_secs(5)).expect("tally");
        // The link counts as a file (its own size), not as the tree it points to.
        assert_eq!((t.dirs, t.files), (2, 3));
        assert!(t.bytes >= 8 && t.bytes < 100);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Run to the end, answering every conflict with `answer`; the errors and how many
    /// conflicts were asked.
    fn run(
        kind: Kind,
        items: Vec<PathBuf>,
        dest: Option<PathBuf>,
        answer: (Answer, bool),
    ) -> (Vec<String>, usize) {
        let (tx, rx) = mpsc::channel();
        let job = start(kind, items, dest, move |r| {
            let _ = tx.send(r);
        });
        let mut asked = 0;
        loop {
            match rx.recv().expect("report") {
                Report::Finished { errors } => return (errors, asked),
                Report::Conflict { .. } => {
                    asked += 1;
                    job.answer(answer.0, answer.1);
                }
                Report::Progress(p) => assert!(p.bytes_done <= p.bytes_total || p.bytes_total == 0),
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    fn read(p: &Path) -> String {
        std::fs::read_to_string(p).expect("read")
    }

    #[test]
    fn conflicts_are_asked() {
        let d = tmp("cm");
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::create_dir_all(a.join("sub")).expect("mkdir");
        std::fs::create_dir_all(b.join("sub")).expect("mkdir");
        std::fs::write(a.join("f.txt"), "new").expect("write");
        std::fs::write(a.join("sub/g.txt"), "2").expect("write");
        std::fs::write(a.join("sub/h.txt"), "3").expect("write");
        std::fs::write(b.join("f.txt"), "old").expect("write");
        std::fs::write(b.join("sub/g.txt"), "old").expect("write");
        let items = || vec![a.join("f.txt"), a.join("sub")];

        // Skip: nothing replaced, the folder merged (h.txt is new there).
        let (errors, asked) = run(Kind::Copy, items(), Some(b.clone()), (Answer::Skip, false));
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(asked, 2);
        assert_eq!(read(&b.join("f.txt")), "old");
        assert_eq!(read(&b.join("sub/g.txt")), "old");
        assert_eq!(read(&b.join("sub/h.txt")), "3");

        // Replace for all: asked once.
        let (errors, asked) = run(Kind::Copy, items(), Some(b.clone()), (Answer::Replace, true));
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(asked, 1);
        assert_eq!(read(&b.join("f.txt")), "new");
        assert_eq!(read(&b.join("sub/g.txt")), "2");
        assert!(!b.join(".f.txt.amber-part").exists());

        // A new name.
        let (_, asked) = run(
            Kind::Copy,
            vec![a.join("f.txt")],
            Some(b.clone()),
            (Answer::Rename, false),
        );
        assert_eq!(asked, 1);
        assert_eq!(read(&b.join("f (2).txt")), "new");

        // Cancel: nothing more happens.
        std::fs::write(a.join("z.txt"), "z").expect("write");
        let (_, asked) = run(
            Kind::Copy,
            vec![a.join("f.txt"), a.join("z.txt")],
            Some(b.clone()),
            (Answer::Cancel, false),
        );
        assert_eq!(asked, 1);
        assert!(!b.join("z.txt").exists());

        // Into its own folder: a free name, no question.
        let (errors, asked) = run(
            Kind::Copy,
            vec![a.join("f.txt")],
            Some(a.clone()),
            (Answer::Cancel, false),
        );
        assert!(errors.is_empty() && asked == 0);
        assert!(a.join("f (2).txt").exists());

        // Move with merge: the source folder goes once empty.
        let (errors, _) = run(
            Kind::Move,
            vec![a.join("sub")],
            Some(b.clone()),
            (Answer::Replace, true),
        );
        assert!(errors.is_empty(), "{errors:?}");
        assert!(!a.join("sub").exists());
        // One entry to a new name.
        let (errors, _) = run(
            Kind::Move,
            vec![a.join("f (2).txt")],
            Some(b.join("new.txt")),
            (Answer::Skip, false),
        );
        assert!(errors.is_empty(), "{errors:?}");
        assert!(b.join("new.txt").exists() && !a.join("f (2).txt").exists());
        // Not into itself.
        std::fs::create_dir_all(a.join("x/y")).expect("mkdir");
        let (errors, _) = run(
            Kind::Copy,
            vec![a.join("x")],
            Some(a.join("x/y")),
            (Answer::Skip, false),
        );
        assert_eq!(errors.len(), 1, "{errors:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn attributes_are_copied() {
        let d = tmp("xattr");
        std::fs::create_dir_all(d.join("src/in")).expect("mkdir");
        std::fs::create_dir(d.join("dst")).expect("mkdir");
        std::fs::write(d.join("src/f"), "abc").expect("write");
        let set = |p: PathBuf, v: &[u8]| {
            rustix::fs::setxattr(p, "user.xdg.tags", v, rustix::fs::XattrFlags::empty())
        };
        if set(d.join("src/f"), b"work").is_err() {
            eprintln!("no extended attributes in {}: not tested", d.display());
            return;
        }
        set(d.join("src/in"), b"home").expect("xattr");
        // Read-only, as downloads sometimes are: the attributes still get there.
        std::fs::set_permissions(
            d.join("src/f"),
            std::os::unix::fs::PermissionsExt::from_mode(0o444),
        )
        .expect("chmod");
        let (errors, _) = run(
            Kind::Copy,
            vec![d.join("src")],
            Some(d.join("dst")),
            (Answer::Skip, true),
        );
        assert!(errors.is_empty(), "{errors:?}");
        let get = |p: PathBuf| {
            let mut buf = [0u8; 16];
            let n = rustix::fs::getxattr(p, "user.xdg.tags", buf.as_mut_slice()).expect("xattr");
            buf[..n].to_vec()
        };
        assert_eq!(get(d.join("dst/src/f")), b"work");
        assert_eq!(get(d.join("dst/src/in")), b"home");
        assert_eq!(read(&d.join("dst/src/f")), "abc");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn bytes_are_counted() {
        let d = tmp("bytes");
        std::fs::create_dir_all(d.join("src/in")).expect("mkdir");
        std::fs::create_dir(d.join("dst")).expect("mkdir");
        std::fs::write(d.join("src/big"), vec![7u8; 3 * CHUNK + 5]).expect("write");
        std::fs::write(d.join("src/in/small"), "abc").expect("write");
        let (tx, rx) = mpsc::channel();
        start(Kind::Copy, vec![d.join("src")], Some(d.join("dst")), move |r| {
            let _ = tx.send(r);
        });
        let mut last = Progress::default();
        loop {
            match rx.recv().expect("report") {
                Report::Progress(p) => last = p,
                Report::Finished { errors } => {
                    assert!(errors.is_empty(), "{errors:?}");
                    break;
                }
                Report::Conflict { .. } => panic!("no conflict here"),
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(last.bytes_total, 3 * CHUNK as u64 + 8);
        assert_eq!(last.bytes_done, last.bytes_total);
        assert!((last.part() - 1.0).abs() < f32::EPSILON);
        assert_eq!(
            std::fs::metadata(d.join("dst/src/big")).expect("meta").len(),
            3 * CHUNK as u64 + 5
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
