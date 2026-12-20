//! The path line of a panel turned into a line to type (a click on it, Ctrl+L): the
//! folder can be edited, the folders matching what is typed are offered under it.

use std::path::{Path, PathBuf};

/// Suggestions shown at once.
pub const ROWS: usize = 8;
/// Suggestions kept at most.
const MAX: usize = 200;
/// Folders gone to from the line, kept at most.
pub const RECENT: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathEdit {
    /// The panel whose line it is.
    pub side: usize,
    pub text: String,
    /// The caret, a byte offset at a char boundary.
    pub caret: usize,
    /// All the text is selected: typing replaces it.
    pub all: bool,
    /// The folders matching the text, as they would be typed.
    pub sugg: Vec<String>,
    /// How many of the suggestions, at the start, are folders gone to before.
    pub from_recent: usize,
    /// The folders gone to from the line before, the latest first, as they would be
    /// typed (with a "/" at the end).
    recent: Vec<String>,
    /// The picked suggestion (Up/Down), and the first one shown.
    pub sel: Option<usize>,
    pub top: usize,
    /// What was typed is not a folder (Enter said so): drawn as an error.
    pub bad: bool,
    /// The folder last listed for suggestions and its subfolders.
    cache: Option<(PathBuf, Vec<String>)>,
}

/// A key for the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key<'a> {
    Text(&'a str),
    Backspace,
    Delete,
    /// Ctrl+Backspace, Ctrl+W: the last part of the path.
    DeleteWord,
    Clear,
    Left,
    Right,
    Home,
    End,
    Up,
    Down,
    Tab,
}

impl PathEdit {
    /// A line showing `text`; `recent` are the folders gone to from it before, offered
    /// at once (all but the one shown).
    pub fn new(side: usize, text: String, all: bool, recent: Vec<String>) -> Self {
        let shown = format!("{}/", text.trim_end_matches('/'));
        let sugg: Vec<String> = recent.iter().filter(|r| **r != shown).cloned().collect();
        Self {
            side,
            caret: text.len(),
            text,
            all,
            from_recent: sugg.len(),
            sugg,
            recent,
            sel: None,
            top: 0,
            bad: false,
            cache: None,
        }
    }

    /// Apply `key`; whether the text changed (the suggestions are to be made again).
    pub fn key(&mut self, key: Key<'_>) -> bool {
        let all = std::mem::take(&mut self.all);
        if all && matches!(key, Key::Text(_) | Key::Backspace | Key::Delete | Key::DeleteWord) {
            self.text.clear();
            self.caret = 0;
            if !matches!(key, Key::Text(_)) {
                return true;
            }
        }
        match key {
            Key::Text(s) => {
                let s: String = s.chars().filter(|c| !c.is_control()).collect();
                self.text.insert_str(self.caret, &s);
                self.caret += s.len();
            }
            Key::Backspace => match self.text[..self.caret].chars().next_back() {
                Some(c) => {
                    self.caret -= c.len_utf8();
                    self.text.remove(self.caret);
                }
                None => return false,
            },
            Key::Delete => {
                if self.caret >= self.text.len() {
                    return false;
                }
                self.text.remove(self.caret);
            }
            Key::DeleteWord => {
                let before = &self.text[..self.caret];
                // The "/" right before the caret goes with the part before it.
                let cut = before.trim_end_matches('/').rfind('/').map_or(0, |i| i + 1);
                if cut == self.caret {
                    return false;
                }
                self.text.replace_range(cut..self.caret, "");
                self.caret = cut;
            }
            Key::Clear => {
                self.text.clear();
                self.caret = 0;
            }
            Key::Left => {
                if let Some(c) = self.text[..self.caret].chars().next_back() {
                    self.caret -= c.len_utf8();
                }
                return false;
            }
            Key::Right => {
                if let Some(c) = self.text[self.caret..].chars().next() {
                    self.caret += c.len_utf8();
                }
                return false;
            }
            Key::Home => {
                self.caret = 0;
                return false;
            }
            Key::End => {
                self.caret = self.text.len();
                return false;
            }
            Key::Up | Key::Down => {
                self.step(if key == Key::Up { -1 } else { 1 });
                return false;
            }
            Key::Tab => return self.complete(),
        }
        self.bad = false;
        true
    }

    /// Move the pick by `by`; above the first suggestion nothing is picked.
    pub fn step(&mut self, by: isize) {
        if self.sugg.is_empty() {
            return;
        }
        let last = self.sugg.len() as isize - 1;
        let at = self.sel.map_or(-1, |i| i as isize) + by;
        self.sel = (at >= 0).then(|| at.min(last) as usize);
        if let Some(i) = self.sel {
            if i < self.top {
                self.top = i;
            } else if i >= self.top + ROWS {
                self.top = i + 1 - ROWS;
            }
        }
    }

    /// Tab: the picked suggestion, the only one, or what all of them start with.
    fn complete(&mut self) -> bool {
        let to = match (self.sel.and_then(|i| self.sugg.get(i)), self.sugg.as_slice()) {
            (Some(s), _) => s.clone(),
            (None, [one]) => one.clone(),
            (None, [first, rest @ ..]) => {
                let mut n = first.len();
                for s in rest {
                    n = common_prefix(&first[..n], s);
                }
                first[..n].to_string()
            }
            (None, []) => return false,
        };
        // Only ever longer: what the suggestions share may be shorter (case differs).
        if to.len() <= self.text.len() {
            return false;
        }
        self.caret = to.len();
        self.text = to;
        self.bad = false;
        true
    }

    /// Make the suggestions for the text: the subfolders of the folder before the last
    /// "/" whose names start with what follows it (case ignored). `resolve` turns typed
    /// text into a path; hidden folders only when `hidden` or a "." is typed.
    pub fn suggest(&mut self, resolve: impl Fn(&str) -> PathBuf, hidden: bool) {
        self.sel = None;
        self.top = 0;
        // The folders gone to before whose path starts with the text come first.
        let typed = self.text.to_lowercase();
        let recent: Vec<String> = self
            .recent
            .iter()
            .filter(|r| **r != self.text && r.to_lowercase().starts_with(&typed))
            .cloned()
            .collect();
        self.from_recent = recent.len();
        let (head, part) = match self.text.rfind('/') {
            Some(i) => self.text.split_at(i + 1),
            None if self.text == "~" => {
                self.sugg = recent;
                if !self.sugg.iter().any(|s| s == "~/") {
                    self.sugg.push("~/".into());
                }
                return;
            }
            None => ("", self.text.as_str()),
        };
        let base = resolve(head);
        if self.cache.as_ref().is_none_or(|(dir, _)| *dir != base) {
            self.cache = Some((base.clone(), subfolders(&base)));
        }
        let names = self.cache.as_ref().map_or(&[][..], |(_, n)| n.as_slice());
        let low = part.to_lowercase();
        let show_hidden = hidden || part.starts_with('.');
        let mut sugg: Vec<String> = names
            .iter()
            .filter(|n| show_hidden || !n.starts_with('.'))
            .filter(|n| n.to_lowercase().starts_with(&low))
            .take(MAX)
            .map(|n| format!("{head}{n}/"))
            .collect();
        // What was typed in full is no suggestion, nor what is already offered as recent.
        sugg.retain(|s| *s != self.text && !recent.contains(s));
        self.sugg = recent;
        self.sugg.append(&mut sugg);
    }

    /// Where Enter goes: the picked suggestion, else the text.
    pub fn target(&self) -> &str {
        self.sel
            .and_then(|i| self.sugg.get(i))
            .map_or(&self.text, String::as_str)
    }
}

/// The byte length of the common start of `a` and `b`, case kept, at a char boundary.
fn common_prefix(a: &str, b: &str) -> usize {
    a.char_indices()
        .zip(b.chars())
        .find(|((_, x), y)| x != y)
        .map_or_else(|| a.len().min(b.len()), |((i, _), _)| i)
}

/// The names of the folders (and links to folders) in `dir`, sorted.
fn subfolders(dir: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = rd
        .flatten()
        .filter(|e| {
            e.file_type()
                .is_ok_and(|t| t.is_dir() || (t.is_symlink() && e.path().is_dir()))
        })
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing() {
        let mut e = PathEdit::new(0, "~/Doc".into(), false, Vec::new());
        e.key(Key::Left);
        e.key(Key::Text("ł"));
        assert_eq!((e.text.as_str(), e.caret), ("~/Dołc", 6));
        e.key(Key::Backspace);
        assert_eq!(e.text, "~/Doc");
        e.key(Key::End);
        e.key(Key::Text("s/a"));
        e.key(Key::DeleteWord);
        assert_eq!(e.text, "~/Docs/");
        e.key(Key::DeleteWord);
        assert_eq!(e.text, "~/");
        e.key(Key::Home);
        e.key(Key::Delete);
        assert_eq!((e.text.as_str(), e.caret), ("/", 0));
        let mut a = PathEdit::new(0, "/usr/share".into(), true, Vec::new());
        a.key(Key::Text("/"));
        assert_eq!(a.text, "/");
        let mut b = PathEdit::new(0, "/usr".into(), true, Vec::new());
        b.key(Key::End);
        b.key(Key::Text("/"));
        assert_eq!(b.text, "/usr/");
    }

    #[test]
    fn suggestions() {
        let root = std::env::temp_dir().join(format!("amber-pathbar-{}", std::process::id()));
        for d in ["Docs", "downloads", "Desktop", ".dots", "music"] {
            std::fs::create_dir_all(root.join(d)).expect("dir");
        }
        std::fs::write(root.join("dfile"), "").expect("file");
        let resolve = |t: &str| root.join(t);
        let mut e = PathEdit::new(0, "d".into(), false, Vec::new());
        e.suggest(resolve, false);
        assert_eq!(e.sugg, ["Desktop/", "Docs/", "downloads/"]);
        assert!(!e.key(Key::Tab));
        e.key(Key::Text("oc"));
        e.suggest(resolve, false);
        assert!(e.key(Key::Tab));
        assert_eq!(e.text, "Docs/");
        e.text = "De".into();
        e.suggest(resolve, false);
        e.key(Key::Tab);
        assert_eq!(e.text, "Desktop/");
        e.text = ".".into();
        e.suggest(resolve, false);
        assert_eq!(e.sugg, [".dots/"]);
        e.text = "m".into();
        e.suggest(resolve, false);
        e.step(1);
        assert_eq!(e.target(), "music/");
        e.step(-1);
        assert_eq!(e.target(), "m");
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(common_prefix("abć", "abd"), 2);
        assert_eq!(common_prefix("ab", "abc"), 2);
    }

    #[test]
    fn recent_folders() {
        let recent = vec!["~/Docs/".to_string(), "/usr/share/".into(), "~/".into()];
        let e = PathEdit::new(0, "~/Docs".into(), true, recent.clone());
        assert_eq!(e.sugg, ["/usr/share/", "~/"]);
        assert_eq!(e.from_recent, 2);
        let root = std::env::temp_dir().join(format!("amber-recent-{}", std::process::id()));
        std::fs::create_dir_all(root.join("usr/share")).expect("dir");
        std::fs::create_dir_all(root.join("usr/sbin")).expect("dir");
        let resolve = |t: &str| root.join(t.trim_start_matches('/'));
        let mut e = PathEdit::new(0, String::new(), false, recent);
        e.text = "/usr/s".into();
        e.suggest(resolve, false);
        assert_eq!(e.sugg, ["/usr/share/", "/usr/sbin/"]);
        assert_eq!(e.from_recent, 1);
        e.text = "~".into();
        e.suggest(resolve, false);
        assert_eq!(e.sugg, ["~/Docs/", "~/"]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
