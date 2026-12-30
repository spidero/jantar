//! The "Printers" page: a way to the program that sets printers up (system-config-printer).
//! Printing itself is CUPS; without them, what to install.

use std::process::{Command, Stdio};

use iced::Element;
use iced::widget::{button, column, text};
use jantar_config::{Lang, find_program};

use crate::tr::{Msg, tr};

const PROGRAM: &str = "system-config-printer";
/// The same names on Debian, Ubuntu, Fedora and Arch.
const PACKAGES: &str = "cups, system-config-printer";

#[derive(Debug, Clone)]
pub enum Message {
    Open,
}

pub fn update(message: Message) {
    match message {
        Message::Open => {
            if let Err(e) = Command::new(PROGRAM).stdin(Stdio::null()).spawn() {
                eprintln!("jantar-settings: {PROGRAM}: {e}");
            }
        }
    }
}

pub fn view<'a>(lang: Lang) -> Element<'a, Message> {
    let t = |m| tr(lang, m);
    let page = column![
        text(t(Msg::Printers)).size(22),
        text(t(Msg::PrintersHelp)).size(13).style(text::secondary),
    ]
    .spacing(14);
    if find_program(PROGRAM, &[]).is_some() {
        page.push(button(t(Msg::PrintersOpen)).on_press(Message::Open))
            .push(text(t(Msg::PrintersOff)).size(13).style(text::secondary))
            .into()
    } else {
        page.push(text(format!("{} {PACKAGES}", t(Msg::PrintersMissing))))
            .into()
    }
}
