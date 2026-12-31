//! One file panel: a directory's listing, the cursor, marked entries and scrolling.
//! No drawing and no Wayland here, so all of it is tested directly.

use std::collections::{HashMap, HashSet};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::archive::{self, Format};

/// One line of a panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub link: bool,
    /// Bytes (files only).
    pub size: u64,
    /// Modification time, Unix seconds.
    pub mtime: i64,
}

impl Entry {
    fn parent() -> Self {
        Self {
            name: "..".into(),
            dir: true,
            link: false,
            size: 0,
            mtime: 0,
        }
    }

    /// `path` as an entry called `name` (links shown as what they point to); `None`
    /// when it is gone.
    pub fn of(path: &Path, name: String) -> Option<Self> {
        let meta = path.symlink_metadata().ok()?;
        let link = meta.file_type().is_symlink();
        let target = if link { path.metadata().ok() } else { None };
        let shown = target.as_ref().unwrap_or(&meta);
        Some(Self {
            name,
            dir: shown.is_dir(),
            link,
            size: if shown.is_dir() { 0 } else { shown.len() },
            mtime: shown.mtime(),
        })
    }

    pub fn is_parent(&self) -> bool {
        self.name == ".."
    }
}

/// The column a panel is sorted by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortKey {
    #[default]
    Name,
    Ext,
    Size,
    Date,
    /// A plugin's column: [`Panel::sort_column`], by [`Panel::sort_values`].
    Plugin,
}

/// Sorting: the column and the direction. Folders always come before files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Sort {
    pub key: SortKey,
    pub reverse: bool,
}

impl Sort {
    /// Sorting by `key`: the same key again turns the direction around.
    pub fn by(self, key: SortKey) -> Self {
        if self.key == key {
            Self {
                key,
                reverse: !self.reverse,
            }
        } else {
            // Sizes and dates read best largest and newest first.
            Self {
                key,
                reverse: matches!(key, SortKey::Size | SortKey::Date),
            }
        }
    }

    fn cmp(self, a: &Entry, b: &Entry, values: &HashMap<String, String>) -> std::cmp::Ordering {
        let by_name = || {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.name.cmp(&b.name))
        };
        let order = match self.key {
            SortKey::Name => by_name(),
            SortKey::Ext => ext(&a.name)
                .to_lowercase()
                .cmp(&ext(&b.name).to_lowercase())
                .then_with(by_name),
            SortKey::Size => a.size.cmp(&b.size).then_with(by_name),
            SortKey::Date => a.mtime.cmp(&b.mtime).then_with(by_name),
            SortKey::Plugin => {
                let value = |e: &Entry| values.get(&e.name).map(|v| v.trim()).filter(|v| !v.is_empty());
                match (value(a), value(b)) {
                    (Some(x), Some(y)) => natural(x, y).then_with(by_name),
                    // Files the plugin had nothing for come last, either way.
                    (Some(_), None) => return std::cmp::Ordering::Less,
                    (None, Some(_)) => return std::cmp::Ordering::Greater,
                    (None, None) => return by_name(),
                }
            }
        };
        if self.reverse { order.reverse() } else { order }
    }
}

/// Texts in "natural" order: runs of digits as numbers ("9" before "10", "726×466"
/// before "4000×1844"), the rest case ignored.
pub fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let run = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut digits = String::new();
                    while let Some(c) = it.next_if(char::is_ascii_digit) {
                        digits.push(c);
                    }
                    digits
                };
                let (x, y) = (run(&mut a), run(&mut b));
                let (tx, ty) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
                let order = tx.len().cmp(&ty.len()).then_with(|| tx.cmp(ty));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// The extension of a file name ("" without one; a leading dot is not one).
pub fn ext(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext,
        _ => "",
    }
}

/// What Enter on the cursor leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Activate {
    /// The panel changed directory.
    Entered,
    /// A file to open with its program.
    File(PathBuf),
    /// A file inside the shown archive, by its inner path.
    ArcFile(String),
    Nothing,
}

/// An archive shown as a folder.
#[derive(Debug, Clone)]
pub struct ArcView {
    pub file: PathBuf,
    pub format: Format,
    /// The folder inside shown, "" for its root.
    pub inner: String,
    pub items: Arc<Vec<archive::Item>>,
    /// The archive's time when it was listed: another one lists it again.
    pub stamp: Option<std::time::SystemTime>,
}

impl ArcView {
    /// The entries of `inner`: what lies directly in it, folders also when the
    /// archive names only what they hold.
    fn entries(&self, show_hidden: bool) -> Vec<Entry> {
        let mut out: Vec<Entry> = Vec::new();
        let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for item in self.items.iter() {
            let rest = if self.inner.is_empty() {
                item.path.as_str()
            } else {
                match item
                    .path
                    .strip_prefix(self.inner.as_str())
                    .and_then(|r| r.strip_prefix('/'))
                {
                    Some(r) => r,
                    None => continue,
                }
            };
            let (name, deeper) = match rest.split_once('/') {
                Some((n, _)) => (n, true),
                None => (rest, false),
            };
            if name.is_empty() || (!show_hidden && name.starts_with('.')) {
                continue;
            }
            let entry = if deeper {
                Entry {
                    name: name.to_string(),
                    dir: true,
                    link: false,
                    size: 0,
                    mtime: 0,
                }
            } else {
                Entry {
                    name: name.to_string(),
                    dir: item.dir,
                    link: item.link,
                    size: item.size,
                    mtime: item.mtime,
                }
            };
            match seen.get(name) {
                // The entry itself is better than a folder made up from its contents.
                Some(&i) if !deeper => {
                    out[i] = Entry {
                        dir: out[i].dir || entry.dir,
                        ..entry
                    }
                }
                Some(_) => {}
                None => {
                    seen.insert(name.to_string(), out.len());
                    out.push(entry);
                }
            }
        }
        out
    }
}

/// The time of `file`, to see that it changed.
pub fn stamp(file: &Path) -> Option<std::time::SystemTime> {
    file.metadata().and_then(|m| m.modified()).ok()
}

pub struct Panel {
    pub dir: PathBuf,
    /// Where the Trash's files are (every panel knows, to tell when it is in there:
    /// [`Panel::in_trash`]); its root has no "..".
    pub trash_root: Option<PathBuf>,
    pub entries: Vec<Entry>,
    pub cursor: usize,
    /// First entry shown.
    pub top: usize,
    pub marked: HashSet<String>,
    pub show_hidden: bool,
    pub sort: Sort,
    /// The plugin's column sorted by (`"<plugin>.<column>"`) when `sort.key` is
    /// [`SortKey::Plugin`], and its texts (file name → text) known so far.
    pub sort_column: Option<String>,
    pub sort_values: HashMap<String, String>,
    /// A listing read beforehand (folder, entries): the next read of that folder takes it.
    pub preread: Option<(PathBuf, Vec<Entry>)>,
    /// Folders visited before (Alt+Left) and after (Alt+Right) this one.
    pub back: Vec<PathBuf>,
    pub forward: Vec<PathBuf>,
    /// Search results (Alt+F7) in place of the listing: what was looked for. The
    /// names are then paths under `dir`, and ".." leaves the results.
    pub found: Option<String>,
    /// The results are all the files from the subfolders: reading again looks anew.
    pub flat: bool,
    /// They were looked for with the hidden ones.
    pub flat_hidden: bool,
    /// The results are groups of the same files (Commands > Find duplicates): each
    /// name's group. They stay together, in this order, whatever the sorting.
    groups: HashMap<String, usize>,
    /// An archive shown in place of the folder; `dir` is then the folder it is in.
    pub arc: Option<ArcView>,
    /// Only names with this text (or matching these masks) are shown; "" shows all.
    pub filter: String,
    /// The entries the filter leaves out.
    filtered_out: Vec<Entry>,
    /// Shown as icons with names under them, `cols` in a row (a list has one).
    pub icons: bool,
    pub cols: usize,
    /// Folders whose contents were counted (Space): their bytes, and the folder's time
    /// then (another one makes the size unknown again).
    dir_sizes: HashMap<String, (u64, i64)>,
}

/// How many folders the history keeps.
const HISTORY: usize = 50;

impl Panel {
    /// A panel on `dir`; a directory that cannot be read gives an error.
    #[cfg(test)]
    pub fn new(dir: &Path, trash_root: Option<PathBuf>) -> io::Result<Self> {
        let mut panel = Self::empty(dir, trash_root);
        panel.entries = panel.read(dir)?;
        Ok(panel)
    }

    /// A panel on `dir` with nothing listed (when not even "/" can be read).
    pub fn empty(dir: &Path, trash_root: Option<PathBuf>) -> Self {
        Self {
            dir: dir.to_path_buf(),
            trash_root,
            entries: Vec::new(),
            cursor: 0,
            top: 0,
            marked: HashSet::new(),
            show_hidden: false,
            sort: Sort::default(),
            sort_column: None,
            sort_values: HashMap::new(),
            preread: None,
            back: Vec::new(),
            forward: Vec::new(),
            found: None,
            flat: false,
            flat_hidden: false,
            groups: HashMap::new(),
            arc: None,
            filter: String::new(),
            filtered_out: Vec::new(),
            icons: false,
            cols: 1,
            dir_sizes: HashMap::new(),
        }
    }

    /// Another folder is shown: no filter, no counted sizes.
    fn forget(&mut self) {
        self.filter.clear();
        self.filtered_out.clear();
        self.dir_sizes.clear();
        self.flat = false;
        self.groups.clear();
    }

    /// The entries in the panel's order, a group's files together.
    fn arrange(&self, entries: &mut [Entry]) {
        sort_entries(self.sort, &self.sort_values, entries);
        if !self.groups.is_empty() {
            entries.sort_by_key(|e| self.groups.get(&e.name));
        }
    }

    /// Of groups of the same files shown: how many there are now, and the bytes that all
    /// but one of each take. `None` when something else is shown.
    pub fn duplicates(&self) -> Option<(usize, u64)> {
        if self.groups.is_empty() {
            return None;
        }
        let (mut seen, mut extra) = (HashSet::new(), 0);
        for e in self.entries.iter().chain(&self.filtered_out) {
            if let Some(g) = self.groups.get(&e.name)
                && !seen.insert(g)
            {
                extra += e.size;
            }
        }
        Some((seen.len(), extra))
    }

    /// Whether the entry at `i` is the first of its group (a line is drawn above it).
    pub fn starts_group(&self, i: usize) -> bool {
        let group = |i: usize| self.entries.get(i).and_then(|e| self.groups.get(&e.name));
        i > 0 && group(i).is_some_and(|g| group(i - 1) != Some(g))
    }

    /// Give the counted folders of `entries` their sizes; one changed since is not
    /// known any more.
    fn put_sizes(&mut self, entries: &mut [Entry]) {
        if self.dir_sizes.is_empty() {
            return;
        }
        for e in entries.iter_mut().filter(|e| e.dir && !e.is_parent()) {
            match self.dir_sizes.get(&e.name) {
                Some(&(bytes, mtime)) if mtime == e.mtime => e.size = bytes,
                Some(_) => {
                    self.dir_sizes.remove(&e.name);
                }
                None => {}
            }
        }
    }

    /// Whether the size of the folder `name` was counted.
    pub fn dir_size_known(&self, name: &str) -> bool {
        self.dir_sizes.contains_key(name)
    }

    /// The folder at `path` holds `bytes` (so far, until `done`). Whether it is shown here.
    pub fn set_dir_size(&mut self, path: &Path, bytes: u64, done: bool) -> bool {
        if self.arc.is_some() {
            return false;
        }
        let dir = &self.dir;
        let Some(e) = self
            .entries
            .iter_mut()
            .chain(&mut self.filtered_out)
            .find(|e| e.dir && !e.is_parent() && dir.join(&e.name) == path)
        else {
            return false;
        };
        e.size = bytes;
        self.dir_sizes.insert(e.name.clone(), (bytes, e.mtime));
        if done && self.sort.key == SortKey::Size {
            self.resort();
        }
        true
    }

    /// The counted sizes are out of date (something was copied, moved or deleted).
    pub fn forget_sizes(&mut self) {
        self.dir_sizes.clear();
        for e in self.entries.iter_mut().chain(&mut self.filtered_out) {
            if e.dir {
                e.size = 0;
            }
        }
    }

    /// The folders to count: the marked ones, else (`all`) every folder shown, else
    /// the one under the cursor.
    pub fn dirs_to_count(&self, all: bool) -> Vec<PathBuf> {
        if self.arc.is_some() {
            return Vec::new();
        }
        let marked = self
            .entries
            .iter()
            .any(|e| e.dir && self.marked.contains(&e.name));
        self.entries
            .iter()
            .enumerate()
            .filter(|(i, e)| {
                e.dir
                    && !e.is_parent()
                    && !e.link
                    && if marked && all {
                        self.marked.contains(&e.name)
                    } else {
                        all || *i == self.cursor
                    }
            })
            .map(|(_, e)| self.dir.join(&e.name))
            .collect()
    }

    /// Show only the names with `text` in them, case ignored (or matching it, when it
    /// has `*` or `?`). What is left out is unmarked too: no command works on what is
    /// not seen.
    pub fn set_filter(&mut self, text: &str) {
        let current = self.current().map(|e| e.name.clone());
        let mut entries = std::mem::take(&mut self.entries);
        entries.append(&mut self.filtered_out);
        let start = usize::from(entries.first().is_some_and(Entry::is_parent));
        self.arrange(&mut entries[start..]);
        self.entries = entries;
        self.filter = text.to_string();
        self.sift();
        let there: HashSet<&str> = self.entries.iter().map(|e| e.name.as_str()).collect();
        self.marked.retain(|m| there.contains(m.as_str()));
        self.top = 0;
        self.cursor = current
            .filter(|n| n != "..")
            .and_then(|n| self.entries.iter().position(|e| e.name == n))
            // The first one that is left, not "..".
            .unwrap_or(usize::from(self.entries.len() > 1));
        self.set_cursor(self.cursor);
    }

    /// Take out of `entries` what the filter does not let through.
    fn sift(&mut self) {
        self.filtered_out.clear();
        let wanted = self.filter.trim().to_lowercase();
        if wanted.is_empty() {
            return;
        }
        let masks = wanted.contains(['*', '?']);
        let (shown, out) = std::mem::take(&mut self.entries).into_iter().partition(|e| {
            e.is_parent()
                || if masks {
                    matches_masks(&wanted, &e.name)
                } else {
                    e.name.to_lowercase().contains(&wanted)
                }
        });
        self.entries = shown;
        self.filtered_out = out;
    }

    /// How many entries the filter leaves out.
    pub fn left_out(&self) -> usize {
        self.filtered_out.len()
    }

    /// The archive's listing in place of the folder.
    fn arc_entries(&self, arc: &ArcView) -> Vec<Entry> {
        let mut entries = arc.entries(self.show_hidden);
        sort_entries(self.sort, &self.sort_values, &mut entries);
        entries.insert(0, Entry::parent());
        entries
    }

    /// Show the archive `file` (listed as `items`) at its folder `inner`, as a step
    /// of the history.
    pub fn open_archive(&mut self, file: &Path, format: Format, items: Vec<archive::Item>, inner: &str) {
        let Some(parent) = file.parent() else {
            return;
        };
        if self.arc.is_none() && self.dir != parent {
            self.back.push(self.dir.clone());
            self.forward.clear();
        } else if self.arc.is_none() {
            self.back.push(self.dir.clone());
        }
        self.dir = parent.to_path_buf();
        let arc = ArcView {
            file: file.to_path_buf(),
            format,
            inner: inner.to_string(),
            items: Arc::new(items),
            stamp: stamp(file),
        };
        self.found = None;
        self.arc = Some(arc);
        self.arc_cd(inner, None);
    }

    /// The archive listed again (it changed); the folder inside stays when it is
    /// still there.
    pub fn relisted(&mut self, items: Vec<archive::Item>) {
        let Some(arc) = &mut self.arc else { return };
        arc.items = Arc::new(items);
        arc.stamp = stamp(&arc.file);
        let mut inner = arc.inner.clone();
        while !inner.is_empty()
            && !arc
                .items
                .iter()
                .any(|i| archive::under(&i.path, &inner) && i.path != inner)
            && !arc.items.iter().any(|i| i.path == inner && i.dir)
        {
            inner = inner
                .rsplit_once('/')
                .map_or(String::new(), |(p, _)| p.to_string());
        }
        if inner == arc.inner {
            let _ = self.reload();
        } else {
            self.arc_cd(&inner, None);
        }
    }

    /// Into the folder `inner` of the shown archive.
    fn arc_cd(&mut self, inner: &str, select: Option<&str>) {
        let Some(arc) = &mut self.arc else { return };
        arc.inner = inner.to_string();
        let arc = arc.clone();
        self.forget();
        self.entries = self.arc_entries(&arc);
        self.marked.clear();
        self.top = 0;
        self.cursor = select
            .and_then(|n| self.entries.iter().position(|e| e.name == n))
            .unwrap_or(0);
    }

    /// The inner paths an operation in the shown archive works on: the marked
    /// entries, else the one under the cursor.
    pub fn arc_targets(&self) -> Vec<String> {
        let Some(arc) = &self.arc else {
            return Vec::new();
        };
        let names: Vec<&str> = if self.marked.is_empty() {
            self.current()
                .filter(|e| !e.is_parent())
                .map(|e| vec![e.name.as_str()])
                .unwrap_or_default()
        } else {
            self.entries
                .iter()
                .filter(|e| self.marked.contains(&e.name))
                .map(|e| e.name.as_str())
                .collect()
        };
        names.into_iter().map(|n| archive::join(&arc.inner, n)).collect()
    }

    /// The listing of `dir`: "..", folders, then files, each group in the panel's order.
    /// A listing read beforehand ([`Panel::preread`], a server's in a thread) is taken.
    fn read(&mut self, dir: &Path) -> io::Result<Vec<Entry>> {
        let mut entries = match self.preread.take() {
            Some((read, entries)) if read == dir => entries,
            _ => list_dir(dir, self.show_hidden)?,
        };
        sort_entries(self.sort, &self.sort_values, &mut entries);
        if self.has_parent(dir) {
            entries.insert(0, Entry::parent());
        }
        Ok(entries)
    }

    /// Show search results: `entries` named by their paths under `dir`.
    pub fn show_found(&mut self, what: String, mut entries: Vec<Entry>) {
        self.forget();
        self.arrange(&mut entries);
        entries.insert(0, Entry::parent());
        self.entries = entries;
        self.found = Some(what);
        self.marked.clear();
        self.top = 0;
        self.cursor = usize::from(self.entries.len() > 1);
    }

    /// [`Panel::show_found`] for groups of the same files.
    pub fn show_groups(&mut self, groups: Vec<Vec<Entry>>) {
        let numbers = groups
            .iter()
            .enumerate()
            .flat_map(|(n, g)| g.iter().map(move |e| (e.name.clone(), n)))
            .collect();
        self.show_found(String::new(), Vec::new());
        self.groups = numbers;
        let mut entries = groups.concat();
        self.arrange(&mut entries);
        self.entries.extend(entries);
        self.cursor = usize::from(self.entries.len() > 1);
    }

    /// The results again: entries gone are left out, the rest stat'ed anew. A file
    /// that changed leaves its group, and so does the last one left in it.
    fn refresh_found(&mut self) -> Vec<Entry> {
        let mut entries: Vec<Entry> = self
            .entries
            .iter()
            .chain(&self.filtered_out)
            .filter(|e| !e.is_parent())
            .filter_map(|e| {
                let new = Entry::of(&self.dir.join(&e.name), e.name.clone())?;
                let same = (new.size, new.mtime) == (e.size, e.mtime);
                (self.groups.is_empty() || same).then_some(new)
            })
            .collect();
        if !self.groups.is_empty() {
            let mut left: HashMap<usize, usize> = HashMap::new();
            for g in entries.iter().filter_map(|e| self.groups.get(&e.name)) {
                *left.entry(*g).or_default() += 1;
            }
            entries.retain(|e| self.groups.get(&e.name).is_some_and(|g| left[g] > 1));
        }
        self.arrange(&mut entries);
        entries.insert(0, Entry::parent());
        entries
    }

    /// Whether `dir` has a ".." to go up to: not the Trash's top, and not a server's
    /// root, whose parent is a folder of this computer.
    fn has_parent(&self, dir: &Path) -> bool {
        dir.parent().is_some()
            && self.trash_root.as_deref() != Some(dir)
            && !crate::servers::root_of(dir).is_some_and(|(root, _)| root == dir)
    }

    /// Read the directory again; the cursor stays on the same name when it is still there.
    pub fn reload(&mut self) -> io::Result<()> {
        let current = self.current().map(|e| e.name.clone());
        self.entries = if let Some(arc) = &self.arc {
            self.arc_entries(arc)
        } else if self.found.is_some() {
            self.refresh_found()
        } else {
            self.read(&self.dir.clone())?
        };
        if !self.dir_sizes.is_empty() {
            let mut entries = std::mem::take(&mut self.entries);
            self.put_sizes(&mut entries);
            self.entries = entries;
            self.resort();
        }
        self.sift();
        let there: HashSet<&str> = self.entries.iter().map(|e| e.name.as_str()).collect();
        self.marked.retain(|m| there.contains(m.as_str()));
        self.cursor = current
            .and_then(|n| self.entries.iter().position(|e| e.name == n))
            .unwrap_or(self.cursor)
            .min(self.entries.len().saturating_sub(1));
        Ok(())
    }

    /// Show `dir`, the cursor on `select` (by name) or on the first entry.
    pub fn cd(&mut self, dir: &Path, select: Option<&str>) -> io::Result<()> {
        let entries = self.read(dir)?;
        self.forget();
        self.dir = dir.to_path_buf();
        self.entries = entries;
        self.found = None;
        self.arc = None;
        self.marked.clear();
        self.top = 0;
        self.cursor = select
            .and_then(|n| self.entries.iter().position(|e| e.name == n))
            .unwrap_or(0);
        Ok(())
    }

    /// Show `dir` as a step of the history (entering, going up, a typed path).
    pub fn go(&mut self, dir: &Path, select: Option<&str>) -> io::Result<()> {
        let from = self.dir.clone();
        let was_arc = self.arc.is_some();
        self.cd(dir, select)?;
        if from != self.dir && !was_arc {
            self.back.push(from);
            if self.back.len() > HISTORY {
                self.back.remove(0);
            }
            self.forward.clear();
        }
        Ok(())
    }

    /// Back (`forward` false) or forward in the history; folders gone are skipped.
    /// Whether the panel moved.
    pub fn history(&mut self, forward: bool) -> bool {
        loop {
            let next = if forward {
                self.forward.pop()
            } else {
                self.back.pop()
            };
            let Some(dir) = next else { return false };
            let from = self.dir.clone();
            // Coming back, the cursor is on the folder left when it is in this one.
            let select = from
                .strip_prefix(&dir)
                .ok()
                .and_then(|rest| rest.components().next())
                .map(|c| c.as_os_str().to_string_lossy().into_owned());
            if self.cd(&dir, select.as_deref()).is_ok() {
                if forward {
                    self.back.push(from);
                } else {
                    self.forward.push(from);
                }
                return true;
            }
        }
    }

    /// Sort by `sort`, the cursor staying on its entry.
    pub fn set_sort(&mut self, sort: Sort) -> io::Result<()> {
        self.sort = sort;
        if sort.key != SortKey::Plugin {
            self.sort_column = None;
            self.sort_values.clear();
        }
        self.reload()
    }

    /// Sort by the plugin's column `key`: the one sorted by already turns the direction
    /// around, another starts from the smallest. Its texts come with
    /// [`Panel::sort_by_values`].
    pub fn sort_by_plugin(&mut self, key: &str) {
        let same = self.sort.key == SortKey::Plugin && self.sort_column.as_deref() == Some(key);
        self.sort = Sort {
            key: SortKey::Plugin,
            reverse: same && !self.sort.reverse,
        };
        if !same {
            self.sort_column = Some(key.to_owned());
            self.sort_values.clear();
        }
        self.resort();
        if same {
            self.log_order();
        }
    }

    /// New texts of the plugin's column sorted by: the entries sorted again when they
    /// changed (the cursor stays on its entry).
    pub fn sort_by_values(&mut self, values: HashMap<String, String>) {
        if values != self.sort_values {
            self.sort_values = values;
            self.resort();
            self.log_order();
        }
    }

    /// The first files in the plugin's order, in the log.
    fn log_order(&self) {
        let first: Vec<&str> = self
            .entries
            .iter()
            .filter(|e| self.sort_values.contains_key(&e.name))
            .take(10)
            .map(|e| e.name.as_str())
            .collect();
        log::debug!(
            "sorted by {}{}: {}",
            self.sort_column.as_deref().unwrap_or(""),
            if self.sort.reverse { " (reversed)" } else { "" },
            first.join(", ")
        );
    }

    /// The entries in order again, without reading the folder.
    fn resort(&mut self) {
        let current = self.current().map(|e| e.name.clone());
        let start = usize::from(self.entries.first().is_some_and(Entry::is_parent));
        let mut entries = std::mem::take(&mut self.entries);
        self.arrange(&mut entries[start..]);
        self.entries = entries;
        if let Some(i) = current.and_then(|n| self.entries.iter().position(|e| e.name == n)) {
            self.cursor = i;
        }
    }

    /// Quick search: the first entry from the cursor on (wrapping) whose name starts
    /// with `prefix`, case ignored.
    pub fn find(&self, prefix: &str) -> Option<usize> {
        let prefix = prefix.to_lowercase();
        let n = self.entries.len();
        (0..n).map(|i| (self.cursor + i) % n).find(|&i| {
            let e = &self.entries[i];
            !e.is_parent() && e.name.to_lowercase().starts_with(&prefix)
        })
    }

    pub fn current(&self) -> Option<&Entry> {
        self.entries.get(self.cursor)
    }

    /// Enter: into a folder, up for "..", or the file to open.
    pub fn activate(&mut self) -> io::Result<Activate> {
        let Some(entry) = self.current().cloned() else {
            return Ok(Activate::Nothing);
        };
        if entry.is_parent() {
            return self.up().map(|_| Activate::Entered);
        }
        if let Some(arc) = &self.arc {
            let inner = archive::join(&arc.inner, &entry.name);
            if entry.dir {
                self.arc_cd(&inner, None);
                return Ok(Activate::Entered);
            }
            return Ok(Activate::ArcFile(inner));
        }
        let path = self.dir.join(&entry.name);
        if entry.dir {
            self.go(&path, None)?;
            Ok(Activate::Entered)
        } else {
            Ok(Activate::File(path))
        }
    }

    /// To the parent folder, the cursor on the folder left.
    pub fn up(&mut self) -> io::Result<bool> {
        // Out of the results, back to the folder searched.
        if self.found.is_some() {
            self.cd(&self.dir.clone(), None)?;
            return Ok(true);
        }
        if let Some(arc) = &self.arc {
            match arc.inner.rsplit_once('/') {
                _ if arc.inner.is_empty() => {
                    // Out of the archive, the cursor on it.
                    let name = arc.file.file_name().map(|n| n.to_string_lossy().into_owned());
                    self.cd(&self.dir.clone(), name.as_deref())?;
                }
                Some((parent, left)) => {
                    let (parent, left) = (parent.to_string(), left.to_string());
                    self.arc_cd(&parent, Some(&left));
                }
                None => {
                    let left = arc.inner.clone();
                    self.arc_cd("", Some(&left));
                }
            }
            return Ok(true);
        }
        if !self.has_parent(&self.dir) {
            return Ok(false);
        }
        let Some(parent) = self.dir.parent().map(Path::to_path_buf) else {
            return Ok(false);
        };
        let left = self.dir.file_name().map(|n| n.to_string_lossy().into_owned());
        self.go(&parent, left.as_deref())?;
        Ok(true)
    }

    /// Move the cursor by `delta` entries, clamped to the list.
    pub fn move_by(&mut self, delta: isize) {
        let last = self.entries.len().saturating_sub(1) as isize;
        self.cursor = (self.cursor as isize + delta).clamp(0, last.max(0)) as usize;
    }

    pub fn set_cursor(&mut self, i: usize) {
        self.cursor = i.min(self.entries.len().saturating_sub(1));
    }

    /// Scroll so that the cursor is among the `rows` shown.
    pub fn keep_visible(&mut self, rows: usize) {
        let (rows, cols) = (rows.max(1), self.cols.max(1));
        let at = self.cursor / cols;
        let mut top = self.top / cols;
        if at < top {
            top = at;
        } else if at >= top + rows {
            top = at + 1 - rows;
        }
        self.top = top.min(self.last_top(rows)) * cols;
    }

    /// The first row shown when scrolled to the end.
    fn last_top(&self, rows: usize) -> usize {
        self.entries.len().div_ceil(self.cols.max(1)).saturating_sub(rows)
    }

    /// Move the cursor by `delta` rows, in its column of the icon view (from the last full
    /// row down to the last entry).
    pub fn move_rows(&mut self, delta: isize) {
        let cols = self.cols.max(1);
        let last = self.entries.len().saturating_sub(1);
        let row = (self.cursor / cols) as isize + delta;
        let row = row.clamp(0, (last / cols) as isize) as usize;
        self.cursor = (row * cols + self.cursor % cols).min(last);
    }

    /// Scroll by `delta` rows (the wheel); the cursor follows into the view.
    pub fn scroll(&mut self, delta: isize, rows: usize) {
        let (rows, cols) = (rows.max(1), self.cols.max(1));
        let top = (self.top / cols) as isize + delta;
        let top = top.clamp(0, self.last_top(rows) as isize) as usize;
        self.top = top * cols;
        let at = (self.cursor / cols).clamp(top, top + rows - 1);
        self.cursor = at * cols + self.cursor % cols;
        self.set_cursor(self.cursor);
    }

    /// Mark or unmark the entry under the cursor ("..": nothing).
    pub fn toggle_mark(&mut self) {
        let Some(entry) = self.current() else { return };
        if entry.is_parent() {
            return;
        }
        let name = entry.name.clone();
        if !self.marked.remove(&name) {
            self.marked.insert(name);
        }
    }

    /// What an operation works on: the marked entries, else the one under the cursor.
    pub fn targets(&self) -> Vec<PathBuf> {
        if self.arc.is_some() {
            // Not on the disk: see `arc_targets`.
            Vec::new()
        } else if self.marked.is_empty() {
            self.current()
                .filter(|e| !e.is_parent())
                .map(|e| vec![self.dir.join(&e.name)])
                .unwrap_or_default()
        } else {
            self.entries
                .iter()
                .filter(|e| self.marked.contains(&e.name))
                .map(|e| self.dir.join(&e.name))
                .collect()
        }
    }

    /// Folders and files in the listing (without "..").
    pub fn counts(&self) -> (usize, usize) {
        let dirs = self.entries.iter().filter(|e| e.dir && !e.is_parent()).count();
        let files = self.entries.iter().filter(|e| !e.dir).count();
        (dirs, files)
    }

    /// Bytes of the marked files, and of the marked folders that were counted.
    pub fn marked_size(&self) -> u64 {
        self.entries
            .iter()
            .filter(|e| self.marked.contains(&e.name))
            .map(|e| e.size)
            .sum()
    }

    pub fn in_trash(&self) -> bool {
        self.trash_root
            .as_deref()
            .is_some_and(|root| self.dir.starts_with(root))
    }

    /// Mark (`on`) or unmark the files whose names match `masks` (see [`matches_masks`]).
    /// Folders are left alone, as in Total Commander. How many entries changed.
    pub fn mark_mask(&mut self, masks: &str, on: bool) -> usize {
        let mut changed = 0;
        for e in self
            .entries
            .iter()
            .filter(|e| !e.dir && matches_masks(masks, &e.name))
        {
            let done = if on {
                self.marked.insert(e.name.clone())
            } else {
                self.marked.remove(&e.name)
            };
            changed += usize::from(done);
        }
        changed
    }

    /// The files of this panel that the other one lacks, or has older or of another
    /// size (by name; folders are not compared).
    pub fn differing(&self, other: &Panel) -> HashSet<String> {
        self.entries
            .iter()
            .filter(|e| !e.dir)
            .filter(
                |e| match other.entries.iter().find(|o| !o.dir && o.name == e.name) {
                    None => true,
                    Some(o) => e.mtime > o.mtime || (e.mtime == o.mtime && e.size != o.size),
                },
            )
            .map(|e| e.name.clone())
            .collect()
    }
}

/// The entries of `dir` (hidden ones with `show_hidden`), in no order, without "..".
pub fn list_dir(dir: &Path, show_hidden: bool) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for item in std::fs::read_dir(dir)? {
        // A folder that opens and then cannot be read (a server gone) says so.
        let item = item?;
        let name = item.file_name().to_string_lossy().into_owned();
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        // A link to a folder is entered like a folder.
        if let Some(entry) = Entry::of(&item.path(), name) {
            entries.push(entry);
        }
    }
    Ok(entries)
}

/// "..", folders, then files, each group in `sort`'s order.
/// `values`: the texts of the plugin's column sorted by (file name → text).
fn sort_entries(sort: Sort, values: &HashMap<String, String>, entries: &mut [Entry]) {
    entries.sort_by(|a, b| {
        b.dir.cmp(&a.dir).then_with(|| {
            // Folders have no extension or plugin's text, and a size only once counted:
            // the rest keep them by name.
            let by_name = || Sort::default().cmp(a, b, values);
            if a.dir && sort.key == SortKey::Size {
                let order = a.size.cmp(&b.size);
                if sort.reverse { order.reverse() } else { order }.then_with(by_name)
            } else if a.dir && matches!(sort.key, SortKey::Ext | SortKey::Plugin) {
                by_name()
            } else {
                sort.cmp(a, b, values)
            }
        })
    });
}

/// Whether `name` matches one of `masks`: patterns with `*` and `?`, split by spaces
/// or `;`, case ignored. An empty list matches nothing.
pub fn matches_masks(masks: &str, name: &str) -> bool {
    let name: Vec<char> = name.to_lowercase().chars().collect();
    masks
        .split([' ', ';', ','])
        .filter(|m| !m.is_empty())
        .any(|m| glob(&m.to_lowercase().chars().collect::<Vec<_>>(), &name))
}

/// `*` and `?` matching without recursion blow-up (the classic two-pointer walk).
fn glob(pat: &[char], name: &[char]) -> bool {
    let (mut p, mut n) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pat.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(&c) if c == '?' || c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => match star {
                Some((sp, sn)) => {
                    p = sp + 1;
                    n = sn + 1;
                    star = Some((sp, sn + 1));
                }
                None => return false,
            },
        }
    }
    pat[p..].iter().all(|&c| c == '*')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("amber-panel-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        dir
    }

    fn names(p: &Panel) -> Vec<&str> {
        p.entries.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn groups_of_the_same_files_stay_together() {
        let dir = tmp("groups");
        for (name, data) in [
            ("a", "xx"),
            ("b", "yyyy"),
            ("c", "xx"),
            ("d", "yyyy"),
            ("e", "yyyy"),
        ] {
            std::fs::write(dir.join(name), data).expect("write");
        }
        let of = |n: &str| Entry::of(&dir.join(n), n.into()).expect("entry");
        let mut p = Panel::new(&dir, None).expect("panel");
        p.show_groups(vec![vec![of("b"), of("d"), of("e")], vec![of("a"), of("c")]]);
        assert_eq!(names(&p), ["..", "b", "d", "e", "a", "c"]);
        let starts = |p: &Panel| {
            (0..p.entries.len())
                .filter(|&i| p.starts_group(i))
                .collect::<Vec<_>>()
        };
        assert_eq!(starts(&p), [1, 4]);
        assert_eq!(p.duplicates(), Some((2, 10)));
        // Another order sorts within the groups.
        p.set_sort(Sort {
            key: SortKey::Name,
            reverse: true,
        })
        .expect("sort");
        assert_eq!(names(&p), ["..", "e", "d", "b", "c", "a"]);
        // One of two is gone, one of three changed: only what is still the same is left.
        std::fs::remove_file(dir.join("a")).expect("remove");
        std::fs::write(dir.join("d"), "longer now").expect("write");
        p.reload().expect("reload");
        assert_eq!(names(&p), ["..", "e", "b"]);
        assert_eq!(p.duplicates(), Some((1, 4)));
        // Out of the results: the folder, no groups.
        assert!(p.up().expect("up"));
        assert_eq!(names(&p), ["..", "e", "d", "c", "b"]);
        assert!(starts(&p).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_archive_as_a_folder() {
        let dir = tmp("arc");
        let file = dir.join("a.zip");
        std::fs::write(&file, b"x").expect("write");
        let mut p = Panel::new(&dir, None).expect("panel");
        let item = |path: &str, dir: bool| archive::Item {
            path: path.into(),
            dir,
            link: false,
            size: 1,
            mtime: 0,
        };
        // "docs" is named only by what it holds.
        let items = vec![
            item("readme.txt", false),
            item("docs/x/y.txt", false),
            item("src", true),
            item("src/m.rs", false),
        ];
        p.open_archive(&file, Format::Zip, items, "");
        assert_eq!(names(&p), ["..", "docs", "src", "readme.txt"]);
        assert_eq!(p.back, std::slice::from_ref(&dir));
        p.set_cursor(1);
        assert!(matches!(p.activate(), Ok(Activate::Entered)));
        assert_eq!(names(&p), ["..", "x"]);
        p.set_cursor(1);
        assert!(matches!(p.activate(), Ok(Activate::Entered)));
        p.set_cursor(1);
        assert!(matches!(p.activate(), Ok(Activate::ArcFile(ref f)) if f == "docs/x/y.txt"));
        assert_eq!(p.arc_targets(), ["docs/x/y.txt"]);
        assert!(p.targets().is_empty());
        p.up().expect("up");
        p.up().expect("up");
        assert_eq!(p.current().map(|e| e.name.as_str()), Some("docs"));
        p.up().expect("up");
        // Out, the cursor on the archive.
        assert!(p.arc.is_none());
        assert_eq!(p.current().map(|e| e.name.as_str()), Some("a.zip"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn masks() {
        assert!(matches_masks("*.jpg", "Photo.JPG"));
        assert!(matches_masks("*.png; *.jpg", "a.jpg"));
        assert!(matches_masks("a?c*", "abcdef"));
        assert!(!matches_masks("a?c", "abcd"));
        assert!(matches_masks("*", "anything"));
        assert!(matches_masks("*a*b*", "xxaxxbxx"));
        assert!(!matches_masks("*a*b", "xxaxxbxx"));
        assert!(!matches_masks("", "a"));
    }

    #[test]
    fn mark_by_mask_and_compare() {
        let d = tmp("mask");
        let e = tmp("mask-other");
        for f in ["a.jpg", "b.png", "c.txt"] {
            std::fs::write(d.join(f), "x").expect("write");
        }
        std::fs::create_dir(d.join("dir.jpg")).expect("mkdir");
        std::fs::write(e.join("a.jpg"), "x").expect("write");
        std::fs::write(e.join("b.png"), "longer").expect("write");
        let mut p = Panel::new(&d, None).expect("panel");
        assert_eq!(p.mark_mask("*.jpg *.png", true), 2);
        assert!(p.marked.contains("a.jpg") && !p.marked.contains("dir.jpg"));
        assert_eq!(p.mark_mask("*.png", false), 1);
        assert_eq!(p.marked.len(), 1);
        let q = Panel::new(&e, None).expect("panel");
        // Same mtime second likely; b.png differs in size, c.txt is missing there.
        let diff = p.differing(&q);
        assert!(diff.contains("c.txt") && diff.contains("b.png") && !diff.contains("dir.jpg"));
        assert!(!q.differing(&p).contains("a.jpg"));
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&e);
    }

    #[test]
    fn folders_first_then_files_by_name() {
        let d = tmp("sort");
        for f in ["b.txt", "A.txt", ".hidden"] {
            std::fs::write(d.join(f), "x").expect("write");
        }
        for f in ["zeta", "Alpha"] {
            std::fs::create_dir(d.join(f)).expect("mkdir");
        }
        let mut p = Panel::new(&d, None).expect("panel");
        assert_eq!(names(&p), ["..", "Alpha", "zeta", "A.txt", "b.txt"]);
        assert_eq!(p.counts(), (2, 2));
        p.show_hidden = true;
        p.reload().expect("reload");
        assert!(names(&p).contains(&".hidden"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn enter_and_leave_keep_the_cursor_on_the_folder() {
        let d = tmp("cd");
        std::fs::create_dir_all(d.join("one/inner")).expect("mkdir");
        std::fs::create_dir(d.join("two")).expect("mkdir");
        std::fs::write(d.join("file"), "x").expect("write");
        let mut p = Panel::new(&d, None).expect("panel");
        p.set_cursor(2);
        assert_eq!(p.current().map(|e| e.name.as_str()), Some("two"));
        assert_eq!(p.activate().expect("enter"), Activate::Entered);
        assert_eq!(p.dir, d.join("two"));
        assert_eq!(names(&p), [".."]);
        // ".." goes back, the cursor on the folder left.
        assert_eq!(p.activate().expect("up"), Activate::Entered);
        assert_eq!(p.current().map(|e| e.name.as_str()), Some("two"));
        p.set_cursor(3);
        assert_eq!(p.activate().expect("file"), Activate::File(d.join("file")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn trash_root_has_no_parent() {
        let d = tmp("trash");
        std::fs::create_dir(d.join("sub")).expect("mkdir");
        let mut p = Panel::new(&d, Some(d.clone())).expect("panel");
        assert_eq!(names(&p), ["sub"]);
        assert!(!p.up().expect("up"));
        assert!(p.in_trash());
        p.activate().expect("enter");
        assert_eq!(names(&p), [".."]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn marks_and_targets() {
        let d = tmp("marks");
        for f in ["a", "b", "c"] {
            std::fs::write(d.join(f), "12345").expect("write");
        }
        let mut p = Panel::new(&d, None).expect("panel");
        // ".." is never a target.
        assert!(p.targets().is_empty());
        p.toggle_mark();
        assert!(p.marked.is_empty());
        p.set_cursor(1);
        assert_eq!(p.targets(), [d.join("a")]);
        p.toggle_mark();
        p.set_cursor(3);
        p.toggle_mark();
        assert_eq!(p.targets(), [d.join("a"), d.join("c")]);
        assert_eq!(p.marked_size(), 10);
        std::fs::remove_file(d.join("a")).expect("rm");
        p.reload().expect("reload");
        assert_eq!(p.targets(), [d.join("c")]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn scrolling_keeps_the_cursor_in_view() {
        let d = tmp("scroll");
        for i in 0..30 {
            std::fs::write(d.join(format!("f{i:02}")), "").expect("write");
        }
        let mut p = Panel::new(&d, None).expect("panel");
        p.move_by(20);
        p.keep_visible(10);
        assert_eq!((p.cursor, p.top), (20, 11));
        p.move_by(-100);
        p.keep_visible(10);
        assert_eq!((p.cursor, p.top), (0, 0));
        p.scroll(5, 10);
        assert_eq!((p.cursor, p.top), (5, 5));
        p.scroll(100, 10);
        assert_eq!(p.top, 21);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn moving_among_icons() {
        let mut p = Panel::empty(Path::new("/x"), None);
        p.entries = (0..23)
            .map(|i| Entry {
                name: format!("f{i}"),
                dir: false,
                link: false,
                size: 0,
                mtime: 0,
            })
            .collect();
        p.cols = 5;
        p.set_cursor(7);
        p.move_rows(1);
        assert_eq!(p.cursor, 12);
        p.move_rows(9);
        // The last row has three entries: the column of the third is there.
        assert_eq!(p.cursor, 22);
        p.keep_visible(2);
        assert_eq!(p.top, 15);
        p.move_rows(-9);
        assert_eq!(p.cursor, 2);
        p.keep_visible(2);
        assert_eq!(p.top, 0);
        p.scroll(1, 2);
        assert_eq!((p.top, p.cursor), (5, 7));
        p.scroll(100, 2);
        assert_eq!((p.top, p.cursor), (15, 17));
        // Fewer columns after a resize: the top is a row's start again.
        p.cols = 4;
        p.keep_visible(2);
        assert_eq!(p.top % 4, 0);
        assert!(p.cursor >= p.top && p.cursor < p.top + 8);
    }

    #[test]
    fn filtering_the_list() {
        let d = tmp("filter");
        std::fs::create_dir(d.join("Raporty")).expect("mkdir");
        for f in ["raport.pdf", "lista.txt", "ŻÓŁW.txt"] {
            std::fs::write(d.join(f), "x").expect("write");
        }
        let mut p = Panel::new(&d, None).expect("panel");
        p.marked = ["raport.pdf", "lista.txt"].map(String::from).into();
        p.set_cursor(0);
        p.set_filter("RAPORT");
        assert_eq!(names(&p), ["..", "Raporty", "raport.pdf"]);
        assert_eq!((p.left_out(), p.cursor), (2, 1));
        // What is not seen is not worked on.
        assert_eq!(p.targets(), [d.join("raport.pdf")]);
        // Reading the folder again keeps the filter, for new files too.
        std::fs::write(d.join("nowy raport.txt"), "x").expect("write");
        std::fs::write(d.join("inny.txt"), "x").expect("write");
        p.reload().expect("reload");
        assert_eq!(names(&p), ["..", "Raporty", "nowy raport.txt", "raport.pdf"]);
        assert_eq!(p.left_out(), 3);
        p.set_filter("*.txt");
        assert_eq!(
            names(&p),
            ["..", "inny.txt", "lista.txt", "nowy raport.txt", "ŻÓŁW.txt"]
        );
        p.set_filter("żółw");
        assert_eq!(names(&p), ["..", "ŻÓŁW.txt"]);
        p.set_filter("nothing like it");
        assert_eq!((names(&p), p.cursor), (vec![".."], 0));
        p.set_filter("");
        assert_eq!((p.entries.len(), p.left_out()), (7, 0));
        // Another folder has no filter.
        p.set_filter("raport");
        p.go(&d.join("Raporty"), None).expect("go");
        assert!(p.filter.is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn counted_folders() {
        let d = tmp("sizes");
        for f in ["a", "b", "c"] {
            std::fs::create_dir(d.join(f)).expect("mkdir");
        }
        let mut p = Panel::new(&d, None).expect("panel");
        assert_eq!(p.dirs_to_count(true).len(), 3);
        p.set_cursor(2);
        assert_eq!(p.dirs_to_count(false), [d.join("b")]);
        p.marked.insert("c".into());
        assert_eq!(p.dirs_to_count(true), [d.join("c")]);
        assert_eq!(p.dirs_to_count(false), [d.join("b")]);

        p.set_sort(Sort::default().by(SortKey::Size)).expect("sort");
        // None counted: by name.
        assert_eq!(names(&p), ["..", "a", "b", "c"]);
        assert!(p.set_dir_size(&d.join("b"), 10, true));
        assert!(p.set_dir_size(&d.join("c"), 20, true));
        assert!(!p.set_dir_size(&d.join("x/c"), 20, true));
        assert_eq!(names(&p), ["..", "c", "b", "a"]);
        assert_eq!(p.marked_size(), 20);
        p.reload().expect("reload");
        assert_eq!(names(&p), ["..", "c", "b", "a"]);
        assert!(p.dir_size_known("b") && !p.dir_size_known("a"));
        // Changed since: not known any more.
        std::fs::write(d.join("c/new"), "x").expect("write");
        std::fs::File::open(d.join("c"))
            .and_then(|f| f.set_modified(std::time::SystemTime::UNIX_EPOCH))
            .expect("time");
        p.reload().expect("reload");
        assert!(!p.dir_size_known("c") && p.dir_size_known("b"));
        p.forget_sizes();
        assert_eq!(p.marked_size(), 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn sorting_by_columns() {
        let d = tmp("columns");
        std::fs::write(d.join("b.txt"), "123").expect("write");
        std::fs::write(d.join("a.zip"), "1").expect("write");
        std::fs::write(d.join("c.md"), "12").expect("write");
        std::fs::create_dir(d.join("dir")).expect("mkdir");
        let mut p = Panel::new(&d, None).expect("panel");
        p.set_cursor(2);
        p.set_sort(p.sort.by(SortKey::Ext)).expect("sort");
        assert_eq!(names(&p), ["..", "dir", "c.md", "b.txt", "a.zip"]);
        // The cursor stays on its entry.
        assert_eq!(p.current().map(|e| e.name.as_str()), Some("a.zip"));
        p.set_sort(p.sort.by(SortKey::Size)).expect("sort");
        assert_eq!(names(&p), ["..", "dir", "b.txt", "c.md", "a.zip"]);
        p.set_sort(p.sort.by(SortKey::Size)).expect("sort");
        assert_eq!(names(&p), ["..", "dir", "a.zip", "c.md", "b.txt"]);
        assert_eq!(ext(".bashrc"), "");
        assert_eq!(ext("x.tar.gz"), "gz");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn natural_order() {
        use std::cmp::Ordering::*;
        assert_eq!(natural("726×466", "4000×1844"), Less);
        assert_eq!(natural("9", "10"), Less);
        assert_eq!(natural("007", "7"), Equal);
        assert_eq!(natural("abc", "ABD"), Less);
        assert_eq!(natural("2024-05-01 12:00", "2024-05-01 9:30"), Greater);
        assert_eq!(natural("x", "x1"), Less);
    }

    #[test]
    fn sorting_by_a_plugin_column() {
        let d = tmp("plugin-sort");
        for name in ["a.png", "b.png", "c.png", "d.txt"] {
            std::fs::write(d.join(name), "x").expect("write");
        }
        std::fs::create_dir(d.join("dir")).expect("mkdir");
        let mut p = Panel::new(&d, None).expect("panel");
        p.set_cursor(2);
        p.sort_by_plugin("img.size");
        assert_eq!(p.sort_column.as_deref(), Some("img.size"));
        assert!(!p.sort.reverse);
        let values = [("a.png", "4000×1844"), ("b.png", "726×466"), ("c.png", "")]
            .map(|(n, v)| (n.to_owned(), v.to_owned()));
        p.sort_by_values(values.into_iter().collect());
        // Files without a text last, either way; folders first, by name.
        assert_eq!(names(&p), ["..", "dir", "b.png", "a.png", "c.png", "d.txt"]);
        assert_eq!(p.current().map(|e| e.name.as_str()), Some("a.png"));
        p.sort_by_plugin("img.size");
        assert!(p.sort.reverse);
        assert_eq!(names(&p), ["..", "dir", "a.png", "b.png", "c.png", "d.txt"]);
        // A reload keeps the order.
        p.reload().expect("reload");
        assert_eq!(names(&p), ["..", "dir", "a.png", "b.png", "c.png", "d.txt"]);
        // Another column starts from the smallest, with no texts yet.
        p.sort_by_plugin("img.taken");
        assert!(!p.sort.reverse);
        assert!(p.sort_values.is_empty());
        p.set_sort(p.sort.by(SortKey::Name)).expect("sort");
        assert_eq!(p.sort_column, None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn history_back_and_forward() {
        let d = tmp("history");
        std::fs::create_dir_all(d.join("one/two")).expect("mkdir");
        let mut p = Panel::new(&d, None).expect("panel");
        p.go(&d.join("one/two"), None).expect("go");
        p.up().expect("up");
        assert_eq!(p.dir, d.join("one"));
        assert!(p.history(false));
        assert_eq!(p.dir, d.join("one/two"));
        assert!(p.history(false));
        assert_eq!(p.dir, d);
        // Back where it started: the cursor on the folder that led on.
        assert_eq!(p.current().map(|e| e.name.as_str()), Some("one"));
        assert!(!p.history(false));
        assert!(p.history(true));
        assert_eq!(p.dir, d.join("one/two"));
        // A new step forgets what was ahead.
        p.go(&d, None).expect("go");
        assert!(!p.history(true));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn quick_search() {
        let d = tmp("find");
        for f in ["apple", "Banana", "berry"] {
            std::fs::write(d.join(f), "").expect("write");
        }
        let mut p = Panel::new(&d, None).expect("panel");
        assert_eq!(p.find("b"), Some(2));
        p.set_cursor(3);
        assert_eq!(p.find("b"), Some(3));
        assert_eq!(p.find("ba"), Some(2));
        assert_eq!(p.find("x"), None);
        assert_eq!(p.find("."), None);
        let _ = std::fs::remove_dir_all(&d);
    }
}
