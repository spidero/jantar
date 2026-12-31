//! The "Printers" page: a way to the program that sets printers up (system-config-printer).
//! Printing itself is CUPS. Jantar's packages install neither: without them the page says
//! which are missing and how to get them.

use std::process::{Command, Stdio};

use iced::widget::{button, column, row, text};
use iced::{Alignment, Element, Font, Task};
use jantar_config::{Lang, find_program};

use crate::tr::{Msg, tr};

const PROGRAM: &str = "system-config-printer";

#[derive(Debug, Clone)]
pub enum Message {
    Open,
    Copy(String),
}

pub fn update(message: Message) -> Task<Message> {
    match message {
        Message::Open => {
            if let Err(e) = Command::new(PROGRAM).stdin(Stdio::null()).spawn() {
                eprintln!("jantar-settings: {PROGRAM}: {e}");
            }
            Task::none()
        }
        Message::Copy(words) => iced::clipboard::write(words),
    }
}

/// The packages printing lacks: the same names on Debian, Ubuntu, Fedora and Arch.
fn missing(has: impl Fn(&str) -> bool) -> Vec<&'static str> {
    // cupsd is in a directory that is often not in a user's PATH.
    let cups = ["cupsd", "/usr/sbin/cupsd", "/usr/bin/cupsd"]
        .iter()
        .any(|p| has(p));
    [("cups", cups), (PROGRAM, has(PROGRAM))]
        .into_iter()
        .filter(|(_, there)| !there)
        .map(|(package, _)| package)
        .collect()
}

/// The command that installs `packages` with the system's package manager, if it is a known one.
fn install_command(packages: &[&str], has: impl Fn(&str) -> bool) -> Option<String> {
    let packages = packages.join(" ");
    // Debian starts the printing service by itself.
    let start = "sudo systemctl enable --now cups";
    if has("apt") {
        Some(format!("sudo apt install {packages}"))
    } else if has("dnf") {
        Some(format!("sudo dnf install {packages} && {start}"))
    } else if has("pacman") {
        Some(format!("sudo pacman -S {packages} && {start}"))
    } else {
        None
    }
}

pub fn view<'a>(lang: Lang) -> Element<'a, Message> {
    let t = |m| tr(lang, m);
    let has = |p: &str| find_program(p, &[]).is_some();
    let page = column![
        text(t(Msg::Printers)).size(22),
        text(t(Msg::PrintersHelp)).size(13).style(text::secondary),
    ]
    .spacing(14);
    let missing = missing(has);
    if missing.is_empty() {
        return page
            .push(button(t(Msg::PrintersOpen)).on_press(Message::Open))
            .push(text(t(Msg::PrintersOff)).size(13).style(text::secondary))
            .into();
    }
    let page = page.push(text(format!(
        "{} {}",
        t(Msg::PrintersMissing),
        missing.join(", ")
    )));
    match install_command(&missing, has) {
        Some(command) => page
            .push(text(t(Msg::PrintersCommand)))
            .push(
                row![
                    text(command.clone()).font(Font::MONOSPACE).size(14),
                    button(t(Msg::BackupCopy)).on_press(Message::Copy(command)),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            )
            .into(),
        None => page.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_only_what_is_missing() {
        assert_eq!(missing(|_| false), ["cups", PROGRAM]);
        assert_eq!(missing(|p| p == "/usr/sbin/cupsd"), [PROGRAM]);
        assert!(missing(|_| true).is_empty());
    }

    #[test]
    fn the_command_is_the_systems_own() {
        let on = |manager: &'static str| install_command(&["cups", PROGRAM], move |p| p == manager);
        assert_eq!(
            on("apt").as_deref(),
            Some("sudo apt install cups system-config-printer")
        );
        assert!(on("dnf").is_some_and(|c| c.starts_with("sudo dnf install cups ")));
        assert!(on("pacman").is_some_and(|c| c.ends_with("enable --now cups")));
        assert_eq!(on("zypper"), None);
    }
}
