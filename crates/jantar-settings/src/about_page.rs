//! The "About Jantar" page: the version, the author, the license and links.

use iced::widget::{button, column, row, text};
use iced::{Element, Length};
use jantar_config::Lang;

use crate::tr::{Msg, tr};

const WEBSITE: &str = "https://spidero.github.io/jantar/";
const CHANGES: &str = "https://spidero.github.io/jantar/changelog.html";
const SOURCE: &str = "https://github.com/spidero/jantar";
const ISSUES: &str = "https://github.com/spidero/jantar/issues";
const SUPPORT: &str = "https://github.com/sponsors/spidero";
const AUTHOR: &str = "Piotr Skwarna";

#[derive(Debug, Clone)]
pub enum Message {
    Open(&'static str),
}

pub fn update(message: Message) {
    match message {
        Message::Open(url) => {
            if let Err(e) = std::process::Command::new("xdg-open")
                .arg(url)
                .stdin(std::process::Stdio::null())
                .spawn()
            {
                eprintln!("jantar-settings: xdg-open {url}: {e}");
            }
        }
    }
}

/// The compositor's name and version (`labwc --version`), asked once.
fn compositor() -> &'static str {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION.get_or_init(|| {
        std::process::Command::new("labwc")
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            // "labwc 0.9.3 (+xwayland +nls ...)": the build options are left out.
            .and_then(|s| {
                s.lines()
                    .next()
                    .map(|l| l.split(" (").next().unwrap_or(l).trim().to_string())
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "labwc".to_string())
    })
}

pub fn view<'a>(lang: Lang) -> Element<'a, Message> {
    let t = |m| tr(lang, m);
    let line = |label: Msg, value: String| {
        row![text(t(label)).width(170).style(text::secondary), text(value)]
            .spacing(12)
            .align_y(iced::Center)
    };
    let link = |label: Msg, url: &'static str| {
        row![
            button(text(t(label)))
                .style(button::secondary)
                .width(200)
                .on_press(Message::Open(url)),
            text(url).size(12).style(text::secondary),
        ]
        .spacing(12)
        .align_y(iced::Center)
    };
    column![
        text("Jantar").size(32),
        text(t(Msg::AboutTagline)),
        column![
            line(Msg::AboutVersion, env!("CARGO_PKG_VERSION").to_string()),
            line(Msg::AboutAuthor, AUTHOR.to_string()),
            line(Msg::AboutLicense, env!("CARGO_PKG_LICENSE").to_string()),
            line(Msg::AboutCompositor, compositor().to_string()),
        ]
        .spacing(8),
        column![
            link(Msg::AboutWebsite, WEBSITE),
            link(Msg::AboutChanges, CHANGES),
            link(Msg::AboutSource, SOURCE),
            link(Msg::AboutBug, ISSUES),
            link(Msg::AboutSupport, SUPPORT),
        ]
        .spacing(8),
    ]
    .spacing(20)
    .width(Length::Fill)
    .into()
}
