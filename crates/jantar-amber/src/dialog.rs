//! The one dialog shown over the panels: a line to type (new folder, copy target,
//! rename, a path), a question with buttons, or a message.

use std::path::PathBuf;

/// What a dialog does when accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    NewFolder,
    /// Copy or move these entries to the typed path.
    Copy(Vec<PathBuf>),
    Move(Vec<PathBuf>),
    Trash(Vec<PathBuf>),
    /// Give this entry the typed name.
    Rename(PathBuf),
    /// Show the typed folder in the active panel.
    Goto,
    /// Out of the Trash for good.
    Delete(Vec<PathBuf>),
    EmptyTrash,
    /// A name taken while copying: the buttons answer it.
    Conflict,
    /// About: its first button opens the home page.
    About,
    /// Mark (true) or unmark the files matching the typed masks.
    Mask(bool),
    /// The properties of this entry (its size is counted while it is open).
    Properties(PathBuf),
    /// Give these entries the names the typed pattern makes.
    MultiRename(Vec<PathBuf>),
    /// Give these entries the typed permissions.
    Perms(Vec<PathBuf>),
    /// Alt+F7, first the names to look for, then (with them) the text.
    Search,
    SearchText(String),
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

    pub fn toggle_check(&mut self) {
        if let Some((_, on)) = &mut self.check {
            *on = !*on;
        }
    }

    /// Enter presses the focused button (accepts without buttons), Escape cancels;
    /// Left, Right and Tab move between buttons. With a line, Backspace and typed text
    /// edit it and Ctrl+U clears it; without one, Space toggles the check box, or closes
    /// a message.
    pub fn key(&mut self, key: Key<'_>) -> Outcome {
        let n = self.buttons.len();
        match key {
            Key::Enter if n > 0 => self.press(self.focus),
            Key::Enter => Outcome::Accept(self.input.clone().unwrap_or_default()),
            Key::Escape => Outcome::Cancel,
            Key::Left if n > 0 => {
                self.focus = (self.focus + n - 1) % n;
                Outcome::Open
            }
            Key::Right | Key::Tab if n > 0 => {
                self.focus = (self.focus + 1) % n;
                Outcome::Open
            }
            Key::Left | Key::Right | Key::Tab => Outcome::Open,
            Key::Backspace => {
                if let Some(t) = &mut self.input {
                    t.pop();
                }
                Outcome::Open
            }
            Key::Clear => {
                if let Some(t) = &mut self.input {
                    t.clear();
                }
                Outcome::Open
            }
            Key::Text(s) => {
                match &mut self.input {
                    Some(t) => t.extend(s.chars().filter(|c| !c.is_control())),
                    None if s == " " && self.check.is_some() => self.toggle_check(),
                    None if s == " " && self.action == Action::Close => return Outcome::Cancel,
                    None => {}
                }
                Outcome::Open
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key<'a> {
    Enter,
    Escape,
    Backspace,
    Clear,
    Left,
    Right,
    Tab,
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
}
