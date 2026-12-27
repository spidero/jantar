//! The login and password of the remote desktop, on its card of the "Plugins" page. The
//! program of the plugin's package (`jantar-remote`) reads and writes them, with the key:
//! they are wayvnc's, not Jantar's, and never go to `jantar.toml`, which people copy.

use std::fmt;
use std::io::Write as _;
use std::process::{Command, Stdio};

use iced::widget::{button, checkbox, column, row, text, text_input};
use iced::{Element, Length, Task};
use jantar_config::Lang;

use crate::tr::{Msg, tr};

/// The plugin's name.
pub const PLUGIN: &str = "remote";
const PROGRAM: &str = "jantar-remote";
/// As `jantar-remote` insists.
const SHORTEST: usize = 12;
const LONGEST: usize = 255;

/// A password: not in debug output.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret(String);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret")
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    State(Result<State, String>),
    Login(String),
    Password(Secret),
    Show(bool),
    Save,
    MakeUp,
    /// Saved; with the password when one was made up.
    Saved(Result<(Option<Secret>, State), String>),
}

/// What `jantar-remote state` says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    login: String,
    set: bool,
    fingerprint: Option<String>,
}

#[derive(Default)]
pub struct RemoteLogin {
    state: Option<State>,
    login: String,
    password: Secret,
    show: bool,
    busy: bool,
    saved: bool,
    /// The password in the field was made up here.
    made_up: bool,
    error: Option<String>,
}

impl RemoteLogin {
    /// Ask what is set up, when the card's settings open.
    pub fn opened(&mut self) -> Task<Message> {
        *self = Self::default();
        Task::perform(async { state() }, Message::State)
    }

    /// The card's settings close: the password does not stay in memory or on the screen.
    pub fn closed(&mut self) {
        *self = Self::default();
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::State(Ok(s)) => {
                self.login.clone_from(&s.login);
                self.state = Some(s);
            }
            Message::State(Err(e)) => self.error = Some(e),
            Message::Login(l) => {
                self.login = l;
                // Another login can be saved with the password made up a moment ago.
                (self.saved, self.made_up) = (false, false);
            }
            Message::Password(p) => {
                self.password = p;
                (self.saved, self.made_up) = (false, false);
            }
            Message::Show(on) => self.show = on,
            Message::Save if self.can_save() => return self.save(self.password.clone()),
            Message::MakeUp if self.can_make_up() => return self.save(Secret::default()),
            Message::Save | Message::MakeUp => {}
            Message::Saved(result) => {
                self.busy = false;
                match result {
                    Ok((made_up, state)) => {
                        self.made_up = made_up.is_some();
                        // One made up is shown, to be written down; one typed is known.
                        self.show = self.made_up;
                        self.password = made_up.unwrap_or_default();
                        self.state = Some(state);
                        self.saved = true;
                    }
                    Err(e) => self.error = Some(e),
                }
            }
        }
        Task::none()
    }

    fn save(&mut self, password: Secret) -> Task<Message> {
        (self.busy, self.saved, self.error) = (true, false, None);
        let login = self.login.clone();
        Task::perform(async move { save(&login, &password) }, Message::Saved)
    }

    fn can_make_up(&self) -> bool {
        !self.busy && self.state.is_some() && fits(&self.login, 1)
    }

    fn can_save(&self) -> bool {
        self.can_make_up() && !self.made_up && fits(&self.password.0, SHORTEST)
    }

    pub fn view(&self, lang: Lang) -> Element<'_, Message> {
        let t = |m| tr(lang, m);
        let small = |s: String| text(s).size(12);
        let label = |m| text(t(m)).width(Length::Fill);
        let mut form = column![
            column![
                text(t(Msg::RemoteLoginTitle)),
                small(t(Msg::RemoteLoginHelp).to_owned()).style(text::secondary),
            ]
            .spacing(2)
        ]
        .spacing(10);
        let Some(state) = &self.state else {
            if let Some(e) = &self.error {
                form = form.push(small(e.clone()).style(text::danger));
            }
            return form.into();
        };
        let hint = if state.set {
            t(Msg::RemotePasswordSet)
        } else {
            t(Msg::RemotePasswordNone)
        };
        form = form
            .push(
                row![
                    label(Msg::RemoteLogin),
                    text_input("", &self.login)
                        .on_input(Message::Login)
                        .on_submit(Message::Save)
                        .width(Length::Fixed(FIELD)),
                ]
                .spacing(12)
                .align_y(iced::Center),
            )
            .push(
                row![
                    label(Msg::RemotePassword),
                    text_input(hint, &self.password.0)
                        .secure(!self.show)
                        .on_input(|p| Message::Password(Secret(p)))
                        .on_submit(Message::Save)
                        .width(Length::Fixed(FIELD)),
                ]
                .spacing(12)
                .align_y(iced::Center),
            )
            .push(
                row![
                    checkbox(self.show)
                        .label(t(Msg::RemoteShow))
                        .text_size(14)
                        .on_toggle(Message::Show),
                    iced::widget::space().width(Length::Fill),
                    button(text(t(Msg::RemoteMakeUp)).size(13))
                        .style(button::secondary)
                        .on_press_maybe(self.can_make_up().then_some(Message::MakeUp)),
                    button(text(t(Msg::RemoteSave)).size(13))
                        .on_press_maybe(self.can_save().then_some(Message::Save)),
                ]
                .spacing(8)
                .align_y(iced::Center),
            );
        if !self.password.0.is_empty() && !fits(&self.password.0, SHORTEST) {
            form = form.push(small(t(Msg::RemoteRules).to_owned()).style(text::danger));
        }
        if self.saved {
            form = form.push(small(t(Msg::RemoteSaved).to_owned()).style(text::success));
        }
        if self.made_up {
            form = form.push(small(t(Msg::RemoteMadeUp).to_owned()));
        }
        if let Some(e) = &self.error {
            form = form.push(small(e.clone()).style(text::danger));
        }
        if let Some(print) = &state.fingerprint {
            form = form.push(small(t(Msg::RemoteKey).replace("{}", print)).style(text::secondary));
        }
        form.into()
    }
}

/// The width of the fields, as in the form below.
const FIELD: f32 = 220.0;

fn fits(s: &str, shortest: usize) -> bool {
    s.chars().count() >= shortest && s.len() <= LONGEST && s.trim() == s && !s.chars().any(char::is_control)
}

fn state() -> Result<State, String> {
    run("state", "").map(|s| parse(&s))
}

fn parse(said: &str) -> State {
    let get = |key: &str| {
        said.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(str::to_owned)
    };
    State {
        login: get("login").unwrap_or_default(),
        set: get("password").as_deref() == Some("set"),
        fingerprint: get("fingerprint"),
    }
}

fn save(login: &str, password: &Secret) -> Result<(Option<Secret>, State), String> {
    let said = run("login", &format!("{login}\n{}\n", password.0))?;
    let made_up = said
        .lines()
        .find_map(|l| l.strip_prefix("password="))
        .map(|p| Secret(p.to_owned()));
    Ok((made_up, state()?))
}

/// Run `jantar-remote COMMAND`; what goes in, goes on its standard input, not in arguments.
fn run(command: &str, input: &str) -> Result<String, String> {
    let failed = |e: std::io::Error| format!("{PROGRAM}: {e}");
    let mut child = Command::new(PROGRAM)
        .arg(command)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    if let Some(mut stdin) = child.stdin.take() {
        // One that ended already says why itself.
        let _ = stdin.write_all(input.as_bytes());
    }
    let out = child.wait_with_output().map_err(failed)?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_program_says() {
        assert_eq!(
            parse("login=anna=b\npassword=set\nfingerprint=aa-bb\n"),
            State {
                login: "anna=b".into(),
                set: true,
                fingerprint: Some("aa-bb".into())
            }
        );
        assert_eq!(parse("login=\npassword=missing\n"), State::default());
    }

    #[test]
    fn a_password_is_checked_and_not_printed() {
        assert!(fits("twelve chars", SHORTEST));
        assert!(!fits("eleven char", SHORTEST));
        assert!(!fits(" twelve chars", SHORTEST));
        assert_eq!(
            format!("{:?}", Message::Password(Secret("x".into()))),
            "Password(Secret)"
        );
    }
}
