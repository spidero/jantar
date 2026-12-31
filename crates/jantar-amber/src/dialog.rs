//! The one dialog shown over the panels: a line to type (new folder, copy target,
//! rename, a path), a question with buttons, or a message.

use std::path::PathBuf;

/// What a dialog does when accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    NewFolder,
    NewFile,
    /// The checksums of this file, compared with the typed one.
    Checksums(PathBuf),
    /// Copy or move these entries to the typed path.
    Copy(Vec<PathBuf>),
    Move(Vec<PathBuf>),
    Trash(Vec<PathBuf>),
    /// Give this entry the typed name.
    Rename(PathBuf),
    /// Out of the Trash for good.
    Delete(Vec<PathBuf>),
    EmptyTrash,
    /// A name taken while copying: the buttons answer it.
    Conflict,
    /// About: its first button opens the home page.
    About,
    /// Quit amber (its box: do not ask again).
    Quit,
    /// Mark (true) or unmark the files matching the typed masks.
    Mask(bool),
    /// The properties of this entry (its size is counted while it is open).
    Properties(PathBuf),
    /// Give these entries the names the form's pattern makes.
    MultiRename(Vec<PathBuf>),
    /// Give these entries the typed permissions.
    Perms(Vec<PathBuf>),
    /// Alt+F7: the form says what to look for.
    Search,
    /// The search running: any button stops it and shows what it found.
    Searching,
    /// Take `pick` out of the archive `file` into the typed folder.
    Extract {
        file: PathBuf,
        format: crate::archive::Format,
        pick: crate::archive::Pick,
    },
    /// Pack these entries into the typed archive.
    Pack(Vec<PathBuf>),
    /// Add these entries to the ZIP shown in the other panel.
    ZipAdd(Vec<PathBuf>),
    /// Take these inner paths out of the ZIP shown in the active panel.
    ArcDelete(Vec<String>),
    /// An archive being read: any button stops it.
    Opening,
    /// Open this file (of this MIME type) with the program picked from the list, or
    /// with the typed command.
    OpenWith {
        path: PathBuf,
        mime: String,
    },
    /// Split this file (of this size): the form has the parts' size and the folder.
    Split(PathBuf, u64),
    /// Join these parts into the typed file.
    Join(crate::split::Parts),
    /// Looking for files that are the same: any button stops it.
    Duplicates,
    /// The two folders being compared (synchronizing): any button stops it.
    Comparing,
    /// Copy the differences between the two folders, each its chosen way; the list's
    /// lines are the differences, in the same order.
    Sync {
        left: PathBuf,
        right: PathBuf,
        diffs: Vec<crate::sync::Diff>,
    },
    /// View > Columns…: each plugin column's key and whether it is shown, in the
    /// list's order.
    Columns(Vec<(String, bool)>),
    /// Connect to the server at the typed address.
    Connect,
    /// Help > Change shortcuts…: the list's lines are [`crate::keys::BOUND`]; `waiting`
    /// for the new key of the picked one.
    Shortcuts {
        waiting: bool,
    },
    /// Two files being compared: any button stops it.
    ComparingFiles,
    /// A server being mounted: any button gives up.
    Connecting,
    /// A server's folder being read: any button stops waiting.
    Loading,
    /// The connection to the server at this folder is gone: connect again (with this
    /// address) or disconnect.
    Gone {
        root: std::path::PathBuf,
        address: String,
    },
    /// The mounting asks (login, password, a question): the line or the button answers.
    ServerReply,
    /// Only to read (errors, the keys).
    Close,
}

/// What a button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Accept,
    Cancel,
    /// One of several answers (the conflict's).
    Choice(u8),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dialog {
    pub prompt: String,
    /// The line being typed; `None` for a question or a message.
    pub input: Option<String>,
    /// More lines under the prompt (names, errors, details).
    pub lines: Vec<String>,
    pub action: Action,
    /// Buttons: label and what it does; `focus` is the one Enter presses.
    pub buttons: Vec<(String, Press)>,
    pub focus: usize,
    /// A check box (label, on), toggled with Space or a click.
    pub check: Option<(String, bool)>,
    /// An icon (by name) beside the text.
    pub icon: Option<&'static str>,
    /// Wider, the lines in two columns (the keys).
    pub wide: bool,
    /// A list to pick from under the line (programs to open a file with).
    pub choices: Option<Choices>,
    /// The line is a password: shown as dots.
    pub secret: bool,
    /// Where typing goes in the line, a byte offset; `None` (or one no longer in the
    /// line) is its end.
    pub caret: Option<usize>,
    /// Several things to fill in instead of one line.
    pub form: Option<Form>,
}

/// What a dialog with several fields asks for: its rows and the one being filled in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Form {
    pub rows: Vec<Row>,
    pub at: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// A line to type.
    Line {
        label: String,
        text: String,
        caret: Option<usize>,
    },
    /// A check box.
    Tick { label: String, on: bool },
    /// One of several (Left and Right, a click takes the next one).
    Pick {
        label: String,
        options: Vec<String>,
        at: usize,
    },
}

impl Row {
    pub fn line(label: &str, text: &str) -> Self {
        Row::Line {
            label: label.into(),
            text: text.into(),
            caret: None,
        }
    }

    pub fn tick(label: &str, on: bool) -> Self {
        Row::Tick {
            label: label.into(),
            on,
        }
    }
}

impl Form {
    pub fn new(rows: Vec<Row>) -> Self {
        Self { rows, at: 0 }
    }

    /// The text of line `i`.
    pub fn text(&self, i: usize) -> &str {
        match self.rows.get(i) {
            Some(Row::Line { text, .. }) => text,
            _ => "",
        }
    }

    pub fn on(&self, i: usize) -> bool {
        matches!(self.rows.get(i), Some(Row::Tick { on: true, .. }))
    }

    pub fn picked(&self, i: usize) -> usize {
        match self.rows.get(i) {
            Some(Row::Pick { at, .. }) => *at,
            _ => 0,
        }
    }

    /// Move to row `i`; a tick or a pick there changes too, a line gets its caret at
    /// byte `caret`.
    pub fn click(&mut self, i: usize, caret: usize) {
        if i >= self.rows.len() {
            return;
        }
        self.at = i;
        if let Some(Row::Line { text, caret: c, .. }) = self.rows.get_mut(i) {
            let mut at = caret.min(text.len());
            while !text.is_char_boundary(at) {
                at -= 1;
            }
            *c = Some(at);
        } else {
            self.change(1);
        }
    }

    /// The tick turned over, the next (`by` 1) or previous (-1) option taken.
    fn change(&mut self, by: isize) {
        match self.rows.get_mut(self.at) {
            Some(Row::Tick { on, .. }) => *on = !*on,
            Some(Row::Pick { options, at, .. }) if !options.is_empty() => {
                *at = (*at as isize + by).rem_euclid(options.len() as isize) as usize;
            }
            _ => {}
        }
    }

    fn key(&mut self, key: Key<'_>) -> Outcome {
        let n = self.rows.len().max(1);
        match key {
            Key::Enter => return Outcome::Accept(String::new()),
            Key::Escape => return Outcome::Cancel,
            Key::Tab | Key::Down => self.at = (self.at + 1) % n,
            Key::BackTab | Key::Up => self.at = (self.at + n - 1) % n,
            key => match self.rows.get_mut(self.at) {
                Some(Row::Line { text, caret, .. }) => {
                    edit_line(text, caret, key);
                }
                _ => match key {
                    Key::Text(" ") | Key::Right => self.change(1),
                    Key::Left => self.change(-1),
                    _ => {}
                },
            },
        }
        Outcome::Open
    }
}

/// One line of a list: a program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub name: String,
    /// Its icon, by name or path ("" without one).
    pub icon: String,
    /// Its desktop file ID.
    pub id: String,
    /// Shown dimmed after the name (the default one says so).
    pub note: String,
    /// Text in the place of the icon (a sync's arrow), in the accent colour.
    pub lead: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choices {
    pub rows: Vec<Choice>,
    /// The picked line; None when nothing matches (the typed command runs).
    pub sel: Option<usize>,
    /// The first line shown.
    pub top: usize,
    /// What was typed when the list was made.
    pub query: String,
    /// Lines shown at once.
    pub shown: usize,
}

/// Lines of a list shown at once.
pub const CHOICE_ROWS: usize = 8;

impl Choices {
    pub fn new(rows: Vec<Choice>) -> Self {
        let sel = (!rows.is_empty()).then_some(0);
        Self {
            rows,
            sel,
            top: 0,
            query: String::new(),
            shown: CHOICE_ROWS,
        }
    }

    /// Move the pick by `by` lines, kept on the list and in view.
    pub fn step(&mut self, by: isize) {
        let Some(last) = self.rows.len().checked_sub(1) else {
            return;
        };
        let at = self.sel.unwrap_or(0) as isize + by;
        self.pick(at.clamp(0, last as isize) as usize);
    }

    pub fn pick(&mut self, i: usize) {
        if i >= self.rows.len() {
            return;
        }
        self.sel = Some(i);
        if i < self.top {
            self.top = i;
        } else if i >= self.top + self.shown {
            self.top = i + 1 - self.shown;
        }
    }

    pub fn picked(&self) -> Option<&Choice> {
        self.sel.and_then(|i| self.rows.get(i))
    }
}

/// What a key did to the dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Still open.
    Open,
    Cancel,
    /// Accepted, with the typed line (empty without one).
    Accept(String),
    Choice(u8),
}

impl Dialog {
    fn new(prompt: String, input: Option<String>, action: Action) -> Self {
        Self {
            prompt,
            input,
            lines: Vec::new(),
            action,
            buttons: Vec::new(),
            focus: 0,
            check: None,
            icon: None,
            wide: false,
            choices: None,
            secret: false,
            caret: None,
            form: None,
        }
    }

    /// A form with `yes` and `no` buttons; Enter accepts it from any row.
    pub fn form(prompt: String, rows: Vec<Row>, action: Action, yes: &str, no: &str) -> Self {
        let mut d = Self::ask(prompt, action, yes, no);
        d.form = Some(Form::new(rows));
        d
    }

    /// Whether typed text goes somewhere in it (so a paste does too).
    pub fn types(&self) -> bool {
        match &self.form {
            Some(f) => matches!(f.rows.get(f.at), Some(Row::Line { .. })),
            None => self.input.is_some(),
        }
    }

    pub fn input(prompt: String, text: String, action: Action) -> Self {
        Self::new(prompt, Some(text), action)
    }

    /// A question: `yes` and `no` buttons, `yes` pressed by Enter.
    pub fn ask(prompt: String, action: Action, yes: &str, no: &str) -> Self {
        let mut d = Self::new(prompt, None, action);
        d.buttons = vec![(yes.into(), Press::Accept), (no.into(), Press::Cancel)];
        d
    }

    pub fn message(prompt: String, lines: Vec<String>) -> Self {
        let mut d = Self::new(prompt, None, Action::Close);
        d.lines = lines;
        d
    }

    /// What pressing button `i` does.
    pub fn press(&self, i: usize) -> Outcome {
        match self.buttons.get(i).map(|b| b.1) {
            Some(Press::Accept) => Outcome::Accept(self.input.clone().unwrap_or_default()),
            Some(Press::Choice(c)) => Outcome::Choice(c),
            Some(Press::Cancel) | None => Outcome::Cancel,
        }
    }

    /// The caret in the line (its end when not set or no longer valid).
    pub fn caret(&self) -> usize {
        self.input.as_deref().map_or(0, |t| caret_in(t, self.caret))
    }

    /// Put the caret at byte `at` of the line (a click on it).
    pub fn set_caret(&mut self, at: usize) {
        let Some(t) = &self.input else { return };
        let mut at = at.min(t.len());
        while !t.is_char_boundary(at) {
            at -= 1;
        }
        self.caret = Some(at);
    }

    pub fn toggle_check(&mut self) {
        if let Some((_, on)) = &mut self.check {
            *on = !*on;
        }
    }

    /// Enter presses the focused button (accepts without buttons), Escape cancels;
    /// Tab moves between buttons, and so do Left and Right without a line. With a line,
    /// Left, Right, Home and End move the caret, Backspace, Delete and typed text edit
    /// it there and Ctrl+U clears it; without one, Space toggles the check box, or
    /// closes a message.
    pub fn key(&mut self, key: Key<'_>) -> Outcome {
        if let Some(form) = &mut self.form {
            return form.key(key);
        }
        let n = self.buttons.len();
        if self.input.is_some() && self.edit(key) {
            return Outcome::Open;
        }
        match key {
            Key::Enter if n > 0 => self.press(self.focus),
            Key::Enter => Outcome::Accept(self.input.clone().unwrap_or_default()),
            Key::Escape => Outcome::Cancel,
            Key::Left | Key::BackTab if n > 0 => {
                self.focus = (self.focus + n - 1) % n;
                Outcome::Open
            }
            Key::Right | Key::Tab if n > 0 => {
                self.focus = (self.focus + 1) % n;
                Outcome::Open
            }
            Key::Left | Key::Right | Key::Tab | Key::BackTab | Key::Home | Key::End | Key::Delete => {
                Outcome::Open
            }
            Key::Up | Key::Down => {
                if let Some(c) = &mut self.choices {
                    c.step(if key == Key::Up { -1 } else { 1 });
                }
                Outcome::Open
            }
            Key::PageUp | Key::PageDown => {
                if let Some(c) = &mut self.choices {
                    let page = c.shown as isize;
                    c.step(if key == Key::PageUp { -page } else { page });
                }
                Outcome::Open
            }
            Key::Backspace | Key::Clear => Outcome::Open,
            Key::Text(s) => {
                match &self.input {
                    Some(_) => {}
                    None if s == " " && self.check.is_some() => self.toggle_check(),
                    None if s == " " && self.action == Action::Close => return Outcome::Cancel,
                    None => {}
                }
                Outcome::Open
            }
        }
    }
}

impl Dialog {
    /// `key` as an edit of the line at the caret; whether it was one.
    fn edit(&mut self, key: Key<'_>) -> bool {
        match &mut self.input {
            Some(t) => edit_line(t, &mut self.caret, key),
            None => false,
        }
    }
}

/// `caret` in `t`: its end when not set or no longer valid.
pub fn caret_in(t: &str, caret: Option<usize>) -> usize {
    match caret {
        Some(c) if c <= t.len() && t.is_char_boundary(c) => c,
        _ => t.len(),
    }
}

/// `key` as an edit of the line `t` at `caret`; whether it was one.
fn edit_line(t: &mut String, caret: &mut Option<usize>, key: Key<'_>) -> bool {
    let at = caret_in(t, *caret);
    *caret = Some(match key {
        Key::Text(s) => {
            let s: String = s.chars().filter(|c| !c.is_control()).collect();
            t.insert_str(at, &s);
            at + s.len()
        }
        Key::Backspace => match t[..at].chars().next_back() {
            Some(c) => {
                t.remove(at - c.len_utf8());
                at - c.len_utf8()
            }
            None => at,
        },
        Key::Delete => {
            if at < t.len() {
                t.remove(at);
            }
            at
        }
        Key::Clear => {
            t.clear();
            0
        }
        Key::Left => t[..at].chars().next_back().map_or(at, |c| at - c.len_utf8()),
        Key::Right => t[at..].chars().next().map_or(at, |c| at + c.len_utf8()),
        Key::Home => 0,
        Key::End => t.len(),
        _ => return false,
    });
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key<'a> {
    Enter,
    Escape,
    Backspace,
    Delete,
    Clear,
    Left,
    Right,
    Home,
    End,
    Tab,
    BackTab,
    Up,
    Down,
    PageUp,
    PageDown,
    Text(&'a str),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_a_line() {
        let mut d = Dialog::input("Name:".into(), "ab".into(), Action::NewFolder);
        assert_eq!(d.key(Key::Backspace), Outcome::Open);
        assert_eq!(d.key(Key::Text("ć\u{7f}x")), Outcome::Open);
        assert_eq!(d.key(Key::Enter), Outcome::Accept("aćx".into()));
        d.key(Key::Clear);
        assert_eq!(d.input.as_deref(), Some(""));
        assert_eq!(d.key(Key::Escape), Outcome::Cancel);
        let mut m = Dialog::message("Failed".into(), vec!["x".into()]);
        assert_eq!(m.key(Key::Text(" ")), Outcome::Cancel);
    }

    #[test]
    fn editing_inside_the_line() {
        let mut d = Dialog::input("Server".into(), "ola@hst".into(), Action::Connect);
        d.buttons = vec![
            ("Connect".into(), Press::Accept),
            ("Cancel".into(), Press::Cancel),
        ];
        d.key(Key::Left);
        d.key(Key::Left);
        d.key(Key::Text("o"));
        assert_eq!(d.input.as_deref(), Some("ola@host"));
        assert_eq!(d.focus, 0, "the arrows move the caret, not the buttons");
        d.key(Key::Home);
        d.key(Key::Delete);
        d.key(Key::Text("E"));
        assert_eq!(d.input.as_deref(), Some("Ela@host"));
        d.key(Key::End);
        d.key(Key::Backspace);
        assert_eq!(d.input.as_deref(), Some("Ela@hos"));
        // A click puts the caret between characters, never inside one.
        let mut z = Dialog::input("Name".into(), "żółw".into(), Action::NewFolder);
        z.set_caret(1);
        assert_eq!(z.caret(), 0);
        z.set_caret(2);
        z.key(Key::Text("-"));
        assert_eq!(z.input.as_deref(), Some("ż-ółw"));
        d.key(Key::Tab);
        assert_eq!(d.focus, 1);
    }

    #[test]
    fn buttons_and_check() {
        let mut d = Dialog::ask("Sure?".into(), Action::EmptyTrash, "Yes", "No");
        assert_eq!(d.key(Key::Enter), Outcome::Accept(String::new()));
        d.key(Key::Right);
        assert_eq!(d.key(Key::Enter), Outcome::Cancel);
        d.key(Key::Left);
        d.key(Key::Left);
        assert_eq!(d.focus, 1);
        d.buttons.push(("Skip".into(), Press::Choice(1)));
        assert_eq!(d.press(2), Outcome::Choice(1));
        d.check = Some(("All".into(), false));
        d.key(Key::Text(" "));
        assert_eq!(d.check, Some(("All".into(), true)));
    }

    #[test]
    fn filling_in_a_form() {
        let mut d = Dialog::form(
            "Find".into(),
            vec![
                Row::line("Names", "*"),
                Row::tick("Regex", false),
                Row::Pick {
                    label: "Letters".into(),
                    options: vec!["same".into(), "small".into(), "LARGE".into()],
                    at: 0,
                },
            ],
            Action::Search,
            "OK",
            "Cancel",
        );
        assert!(d.types());
        d.key(Key::Text(".txt"));
        d.key(Key::Tab);
        assert!(!d.types());
        d.key(Key::Text("x"));
        d.key(Key::Text(" "));
        d.key(Key::Down);
        d.key(Key::Left);
        assert_eq!(d.key(Key::Enter), Outcome::Accept(String::new()));
        let f = d.form.as_mut().expect("form");
        assert_eq!((f.text(0), f.on(1), f.picked(2)), ("*.txt", true, 2));
        f.click(2, 0);
        assert_eq!(f.picked(2), 0);
        f.click(0, 1);
        d.key(Key::Text("a"));
        d.key(Key::BackTab);
        let f = d.form.as_ref().expect("form");
        assert_eq!((f.text(0), f.at), ("*a.txt", 2));
        assert_eq!(d.key(Key::Escape), Outcome::Cancel);
    }

    #[test]
    fn picking_from_a_list() {
        let row = |n: &str| Choice {
            name: n.into(),
            icon: String::new(),
            id: format!("{n}.desktop"),
            note: String::new(),
            lead: String::new(),
        };
        let mut d = Dialog::input("Open with".into(), String::new(), Action::NewFolder);
        d.choices = Some(Choices::new((0..12).map(|i| row(&i.to_string())).collect()));
        d.key(Key::Up);
        let c = d.choices.as_ref().expect("list");
        assert_eq!((c.sel, c.top), (Some(0), 0));
        d.key(Key::PageDown);
        d.key(Key::Down);
        let c = d.choices.as_ref().expect("list");
        assert_eq!((c.sel, c.top), (Some(9), 2));
        d.key(Key::PageDown);
        let c = d.choices.as_mut().expect("list");
        assert_eq!(c.picked().map(|c| c.id.as_str()), Some("11.desktop"));
        c.pick(1);
        assert_eq!((c.sel, c.top), (Some(1), 1));
        assert_eq!(Choices::new(Vec::new()).sel, None);
    }
}
