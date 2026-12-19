//! The one dialog shown over the panels: a line to type (new folder, copy target),
//! a question, or a message.

use std::path::PathBuf;

/// What a dialog does when accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    NewFolder,
    /// Copy or move these entries to the typed path.
    Copy(Vec<PathBuf>),
    Move(Vec<PathBuf>),
    Trash(Vec<PathBuf>),
    /// Only to read (errors).
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dialog {
    pub prompt: String,
    /// The line being typed; `None` for a question or a message.
    pub input: Option<String>,
    /// More lines under the prompt (errors).
    pub lines: Vec<String>,
    pub action: Action,
}

/// What a key did to the dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Still open.
    Open,
    Cancel,
    /// Accepted, with the typed line (empty without one).
    Accept(String),
}

impl Dialog {
    pub fn input(prompt: String, text: String, action: Action) -> Self {
        Self {
            prompt,
            input: Some(text),
            lines: Vec::new(),
            action,
        }
    }

    pub fn ask(prompt: String, action: Action) -> Self {
        Self {
            prompt,
            input: None,
            lines: Vec::new(),
            action,
        }
    }

    pub fn message(prompt: String, lines: Vec<String>) -> Self {
        Self {
            prompt,
            input: None,
            lines,
            action: Action::Close,
        }
    }

    /// Enter accepts, Escape cancels; with a line, Backspace and typed text edit it
    /// and Ctrl+U clears it. A message closes on any of Enter, Escape or Space.
    pub fn key(&mut self, key: Key<'_>) -> Outcome {
        match key {
            Key::Enter => Outcome::Accept(self.input.clone().unwrap_or_default()),
            Key::Escape => Outcome::Cancel,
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
                    None if self.action == Action::Close && s == " " => return Outcome::Cancel,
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
}
