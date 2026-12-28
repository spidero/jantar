//! The "Desktop copy" page: write the desktop to one file, look into such a file and bring
//! it back.

use std::path::{Path, PathBuf};

use iced::widget::{button, column, row, rule, text};
use iced::{Element, Length as ILength, Task};
use jantar_config::{Config, Lang};
use jantar_xdg::portal;

use crate::backup::{self, Contents, Places, Restored, Saved};
use crate::tr::{Msg, tr};

#[derive(Debug, Clone)]
pub enum Message {
    /// Choose the folder for a new copy.
    Save,
    Folder(Result<Option<PathBuf>, String>),
    Saved(Result<Saved, String>),
    /// Choose a copy to bring back.
    Open,
    File(Result<Option<PathBuf>, String>),
    Looked(Result<Contents, String>),
    Restore,
    Cancel,
    /// Brought back, from what it held.
    Finished(Box<Restored>, Contents),
    Failed(String),
    Copy(String),
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    /// Copying, reading or restoring.
    Busy,
    Saved(Saved),
    Asking(Contents),
    /// Where the previous state is, and the programs still missing.
    Done(PathBuf, Contents),
    Failed(String),
}

#[derive(Default)]
pub struct BackupPage {
    state: State,
}

/// Write a copy in `dir`, with the list of programs.
pub fn save(dir: &Path) -> Result<Saved, String> {
    backup::export(&Places::new()?, dir, &backup::installed_programs())
}

pub fn look(file: &Path) -> Result<Contents, String> {
    let here = backup::installed_programs().into_iter().map(|p| p.id).collect();
    backup::look(file, &here)
}

pub fn restore(contents: &Contents) -> Result<Restored, String> {
    let done = backup::restore(&Places::new()?, contents, &[])?;
    crate::plugins_page::tell_shell();
    Ok(done)
}

impl BackupPage {
    /// The task to run, and the settings to show when a copy was brought back.
    pub fn update(&mut self, m: Message, lang: Lang) -> (Task<Message>, Option<Config>) {
        let title = |m| tr(lang, m).to_owned();
        let task = match m {
            Message::Save => Task::perform(
                portal::choose(portal::Kind::Directory, title(Msg::BackupFolder), None),
                Message::Folder,
            ),
            Message::Open => {
                let kind = portal::Kind::Files {
                    name: title(Msg::BackupFiles),
                    extensions: &["tar.gz"],
                };
                Task::perform(
                    portal::choose(kind, title(Msg::BackupOpenTitle), None),
                    Message::File,
                )
            }
            Message::Folder(Ok(None)) | Message::File(Ok(None)) => Task::none(),
            Message::Folder(Err(e)) | Message::File(Err(e)) => {
                self.state = State::Failed(format!("{}: {e}", tr(lang, Msg::NoPortal)));
                Task::none()
            }
            Message::Folder(Ok(Some(dir))) => {
                self.state = State::Busy;
                Task::perform(async move { save(&dir) }, Message::Saved)
            }
            Message::File(Ok(Some(file))) => {
                self.state = State::Busy;
                Task::perform(async move { look(&file) }, Message::Looked)
            }
            Message::Saved(r) => {
                self.state = r.map_or_else(State::Failed, State::Saved);
                Task::none()
            }
            Message::Looked(r) => {
                self.state = r.map_or_else(State::Failed, State::Asking);
                Task::none()
            }
            Message::Cancel => {
                self.state = State::Idle;
                Task::none()
            }
            Message::Restore => {
                let State::Asking(contents) = std::mem::replace(&mut self.state, State::Busy) else {
                    self.state = State::Idle;
                    return (Task::none(), None);
                };
                Task::perform(
                    async move {
                        let done = restore(&contents)?;
                        Ok((Box::new(done), contents))
                    },
                    |r: Result<_, String>| match r {
                        Ok((done, contents)) => Message::Finished(done, contents),
                        Err(e) => Message::Failed(e),
                    },
                )
            }
            Message::Finished(done, contents) => {
                self.state = State::Done(done.before, contents);
                return (Task::none(), Some(done.config));
            }
            Message::Failed(e) => {
                self.state = State::Failed(e);
                Task::none()
            }
            Message::Copy(words) => iced::clipboard::write(words),
        };
        (task, None)
    }

    pub fn view(&self, lang: Lang) -> Element<'_, Message> {
        let t = |m| tr(lang, m);
        let help = |m| text(tr(lang, m)).size(12).style(text::secondary);
        let busy = matches!(self.state, State::Busy);
        let asking = matches!(self.state, State::Asking(_));
        let press = |m: Message| (!busy && !asking).then_some(m);
        let mut page = column![
            text(t(Msg::Backup)).size(22),
            rule::horizontal(1),
            help(Msg::BackupHelp),
            help(Msg::BackupSecrets),
            row![
                button(text(t(Msg::BackupSave))).on_press_maybe(press(Message::Save)),
                button(text(t(Msg::BackupOpen)))
                    .style(button::secondary)
                    .on_press_maybe(press(Message::Open)),
            ]
            .spacing(8),
        ]
        .spacing(16);
        page = match &self.state {
            State::Idle => page,
            State::Busy => page.push(text(t(Msg::BackupBusy))),
            State::Failed(e) => page.push(text(e.clone()).style(text::danger)),
            State::Saved(s) => {
                let file = jantar_config::portable_path(&s.file);
                let mut words =
                    column![text(t(Msg::BackupSaved).replace("{}", &file)).style(text::success)].spacing(8);
                if !s.secrets.is_empty() {
                    let list = s.secrets.join(", ");
                    words = words.push(text(t(Msg::BackupLeftOut).replace("{}", &list)).size(13));
                }
                if !s.skipped.is_empty() {
                    let list = s.skipped.join(", ");
                    words = words.push(text(t(Msg::BackupTooLarge).replace("{}", &list)).size(13));
                }
                page.push(words)
            }
            State::Asking(c) => page.push(rule::horizontal(1)).push(asking_view(c, lang)),
            State::Done(before, c) => {
                let before = jantar_config::portable_path(before);
                let mut words = column![
                    text(t(Msg::BackupDone)).style(text::success),
                    text(t(Msg::BackupBefore).replace("{}", &before)).size(13),
                ]
                .spacing(8);
                if c.kiosk {
                    words = words.push(text(t(Msg::BackupKiosk)).size(13));
                }
                page.push(words.push(missing_view(c, lang)))
            }
        };
        page.into()
    }
}

/// What the chosen file holds, and the question.
fn asking_view(c: &Contents, lang: Lang) -> Element<'_, Message> {
    let t = |m| tr(lang, m);
    let made = t(Msg::BackupMade)
        .replacen("{}", &c.created, 1)
        .replacen("{}", &c.version, 1);
    let mut words = column![text(jantar_config::portable_path(&c.file)), text(made).size(13),].spacing(8);
    if !c.plugins.is_empty() {
        words = words.push(text(t(Msg::BackupPlugins).replace("{}", &c.plugins.join(", "))).size(13));
    }
    if c.pictures > 0 {
        words = words.push(text(t(Msg::BackupPictures).replace("{}", &c.pictures.to_string())).size(13));
    }
    words
        .push(text(t(Msg::BackupReplaces)).size(13))
        .push(text(t(Msg::BackupOwn)).size(13).style(text::danger))
        .push(
            row![
                button(text(t(Msg::BackupRestore))).on_press(Message::Restore),
                button(text(t(Msg::KioskNo)))
                    .style(button::secondary)
                    .on_press(Message::Cancel),
            ]
            .spacing(8),
        )
        .into()
}

/// The programs that are not here, with commands to install them.
fn missing_view(c: &Contents, lang: Lang) -> Element<'_, Message> {
    let t = |m| tr(lang, m);
    if c.missing.is_empty() {
        return column![].into();
    }
    let names: Vec<&str> = c.missing.iter().map(|p| p.name.as_str()).collect();
    let mut words = column![text(t(Msg::BackupMissing).replace("{}", &names.join(", "))).size(13)].spacing(8);
    for command in backup::install_commands(&c.missing, backup::system_source()) {
        words = words.push(
            row![
                text(command.clone())
                    .size(13)
                    .font(iced::Font::MONOSPACE)
                    .width(ILength::Fill),
                button(text(t(Msg::BackupCopy)).size(13))
                    .style(button::secondary)
                    .on_press(Message::Copy(command)),
            ]
            .spacing(8)
            .align_y(iced::Center),
        );
    }
    words.into()
}
