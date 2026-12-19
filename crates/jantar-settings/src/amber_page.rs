//! The "Amber" page: the file manager (`[amber]`). Amber follows the file while it is
//! open, so every change shows at once.

use std::fmt;

use iced::widget::{button, checkbox, column, pick_list, row, rule, text};
use iced::{Element, Length};
use jantar_config::{AmberSort, Config, Lang};

use crate::panel_page::Write;
use crate::tr::{Msg, tr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortChoice {
    pub sort: AmberSort,
    lang: Lang,
}

impl fmt::Display for SortChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let m = match self.sort {
            AmberSort::Name => Msg::AmberSortName,
            AmberSort::Ext => Msg::AmberSortExt,
            AmberSort::Size => Msg::AmberSortSize,
            AmberSort::Date => Msg::AmberSortDate,
        };
        f.write_str(tr(self.lang, m))
    }
}

/// A text size; 0 follows the theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FontChoice {
    pub size: u32,
    /// The theme's size, shown with the "as in the theme" entry.
    theme: u32,
    lang: Lang,
}

impl fmt::Display for FontChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.size {
            0 => write!(f, "{} ({})", tr(self.lang, Msg::AmberFontTheme), self.theme),
            n => write!(f, "{n}"),
        }
    }
}

const SIZES: [u32; 12] = [10, 11, 12, 13, 14, 15, 16, 18, 20, 22, 24, 28];

#[derive(Debug, Clone)]
pub enum Message {
    Single(bool),
    Hidden(bool),
    Sort(SortChoice),
    Reverse(bool),
    Font(FontChoice),
    ConfirmTrash(bool),
    Remember(bool),
    /// Show the default applications page (handled by the window).
    Defaults,
}

#[derive(Default)]
pub struct AmberPage;

impl AmberPage {
    /// The write a message makes, if any.
    pub fn update(&mut self, message: Message) -> Option<Write> {
        Some(match message {
            Message::Single(on) => Write::Bool(&["amber", "single"], on),
            Message::Hidden(on) => Write::Bool(&["amber", "hidden"], on),
            Message::Sort(c) => Write::Str(&["amber", "sort"], c.sort.name().into()),
            Message::Reverse(on) => Write::Bool(&["amber", "sort_reverse"], on),
            Message::Font(c) => Write::Int(&["amber", "font_size"], i64::from(c.size)),
            Message::ConfirmTrash(on) => Write::Bool(&["amber", "confirm_trash"], on),
            Message::Remember(on) => Write::Bool(&["amber", "remember"], on),
            Message::Defaults => return None,
        })
    }

    pub fn view<'a>(&self, config: &'a Config, lang: Lang) -> Element<'a, Message> {
        let t = |m| tr(lang, m);
        let a = &config.amber;
        let labeled = |label: &'a str, content: Element<'a, Message>| -> Element<'a, Message> {
            row![text(label).width(170), content]
                .spacing(12)
                .align_y(iced::Center)
                .into()
        };
        let sorts: Vec<SortChoice> = AmberSort::ALL
            .iter()
            .map(|&sort| SortChoice { sort, lang })
            .collect();
        let theme = config.theme.font_size.get();
        let font = |size| FontChoice { size, theme, lang };
        let mut fonts: Vec<FontChoice> = std::iter::once(0).chain(SIZES).map(font).collect();
        let size = a.font_size.get();
        // A size from the file that is not in the list still shows as chosen.
        if !fonts.iter().any(|c| c.size == size) {
            fonts.push(font(size));
        }
        column![
            text(t(Msg::AmberTitle)).size(22),
            rule::horizontal(1),
            checkbox(a.single)
                .label(t(Msg::AmberSingle))
                .on_toggle(Message::Single),
            checkbox(a.hidden)
                .label(t(Msg::AmberHidden))
                .on_toggle(Message::Hidden),
            labeled(
                t(Msg::AmberSort),
                row![
                    pick_list(sorts, Some(SortChoice { sort: a.sort, lang }), Message::Sort),
                    checkbox(a.sort_reverse)
                        .label(t(Msg::AmberSortReverse))
                        .on_toggle(Message::Reverse),
                ]
                .spacing(16)
                .align_y(iced::Center)
                .into(),
            ),
            labeled(
                t(Msg::AmberFont),
                pick_list(fonts, Some(font(size)), Message::Font).into(),
            ),
            checkbox(a.confirm_trash)
                .label(t(Msg::AmberConfirmTrash))
                .on_toggle(Message::ConfirmTrash),
            checkbox(a.remember)
                .label(t(Msg::AmberRemember))
                .on_toggle(Message::Remember),
            rule::horizontal(1),
            text(t(Msg::AmberDefaultsHelp)).size(12).style(text::secondary),
            button(text(t(Msg::AmberDefaultsButton))).on_press(Message::Defaults),
        ]
        .spacing(16)
        .width(Length::Fill)
        .into()
    }
}
