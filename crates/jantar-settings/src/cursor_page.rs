//! The "Mouse pointer" part of the appearance page (`[cursor]`): an installed cursor theme
//! and its size. The shell hands them to labwc, GTK and the programs it starts.

use std::cell::OnceCell;
use std::fmt;

use iced::widget::{column, pick_list, row, text};
use iced::{Element, Length};
use jantar_config::{Config, Lang};

use crate::panel_page::Write;
use crate::tr::{Msg, tr};

/// Sizes offered (logical pixels); one written by hand shows too.
const SIZES: [u32; 6] = [24, 32, 40, 48, 64, 96];

/// An entry of the theme list; an empty id is "the programs' default".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeChoice {
    pub id: String,
    label: String,
}

impl fmt::Display for ThemeChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SizeChoice(pub u32);

impl fmt::Display for SizeChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} px", self.0)
    }
}

/// The sizes for the list, with the one in use.
pub fn sizes(now: u32) -> Vec<SizeChoice> {
    let mut sizes = SIZES.to_vec();
    if !SIZES.contains(&now) {
        sizes.push(now);
        sizes.sort_unstable();
    }
    sizes.into_iter().map(SizeChoice).collect()
}

#[derive(Debug, Clone)]
pub enum Message {
    Theme(ThemeChoice),
    Size(SizeChoice),
}

#[derive(Default)]
pub struct CursorPage {
    /// Installed cursor themes, found once.
    installed: OnceCell<Vec<String>>,
}

impl CursorPage {
    /// The write a message makes.
    pub fn update(&mut self, message: Message) -> Option<Write> {
        Some(match message {
            Message::Theme(c) => Write::Str(&["cursor", "theme"], c.id),
            Message::Size(s) => Write::Int(&["cursor", "size"], i64::from(s.0)),
        })
    }

    fn choices(&self, lang: Lang, current: &str) -> Vec<ThemeChoice> {
        let installed = self.installed.get_or_init(jantar_xdg::dirs::cursor_themes);
        let mut list = vec![ThemeChoice {
            id: String::new(),
            label: tr(lang, Msg::CursorNone).into(),
        }];
        list.extend(installed.iter().map(|name| ThemeChoice {
            id: name.clone(),
            label: name.clone(),
        }));
        // A theme named in the file but not installed still shows as chosen.
        if !list.iter().any(|c| c.id == current) {
            list.push(ThemeChoice {
                id: current.into(),
                label: tr(lang, Msg::CursorMissing).replace("{}", current),
            });
        }
        list
    }

    pub fn view<'a>(&self, config: &'a Config, lang: Lang) -> Element<'a, Message> {
        let t = |m| tr(lang, m);
        let c = &config.cursor;
        let labeled = |label: &'a str, content: Element<'a, Message>| -> Element<'a, Message> {
            row![text(label).width(170), content]
                .spacing(12)
                .align_y(iced::Center)
                .into()
        };
        let choices = self.choices(lang, c.theme.as_str());
        let selected = choices.iter().find(|ch| ch.id == c.theme.as_str()).cloned();
        let size = c.size.get();
        column![
            text(t(Msg::Cursor)).size(18),
            labeled(
                t(Msg::CursorTheme),
                pick_list(choices, selected, Message::Theme)
                    .width(Length::Fill)
                    .into()
            ),
            labeled(
                t(Msg::CursorSize),
                pick_list(sizes(size), Some(SizeChoice(size)), Message::Size)
                    .width(200)
                    .into()
            ),
            text(t(Msg::CursorHelp)).size(12).style(text::secondary),
        ]
        .spacing(12)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes() {
        let mut page = CursorPage::default();
        assert_eq!(
            page.update(Message::Size(SizeChoice(48))),
            Some(Write::Int(&["cursor", "size"], 48))
        );
        assert_eq!(
            page.update(Message::Theme(ThemeChoice {
                id: "Adwaita".into(),
                label: "Adwaita".into()
            })),
            Some(Write::Str(&["cursor", "theme"], "Adwaita".into()))
        );
    }

    #[test]
    fn a_missing_theme_still_shows() {
        let page = CursorPage::default();
        let list = page.choices(Lang::En, "NoSuchCursorTheme");
        assert_eq!(list[0].id, "");
        assert!(
            list.iter()
                .any(|c| c.id == "NoSuchCursorTheme" && c.label.contains("not installed"))
        );
    }
}
