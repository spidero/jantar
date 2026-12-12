//! The "Desktops" page: how many virtual desktops there are, their names, the keys that
//! switch them, the name shown while switching, the wheel over the wallpaper and whether
//! the window list shows only the current desktop's windows.
//!
//! Every change becomes one `Write`; the shell rewrites labwc's configuration at once.

use iced::widget::{checkbox, column, radio, row, rule, slider, text, text_input};
use iced::{Element, Length as ILength};
use jantar_config::{Config, DesktopKeys, Lang, TaskDesktops};

use crate::panel_page::Write;
use crate::tr::{Msg, tr};

/// The most desktops the page offers (as many as `[desktops] count` takes).
const MAX: usize = 12;
/// The longest name `[desktops] names` takes (characters).
const NAME_LEN: usize = 32;

#[derive(Debug, Clone)]
pub enum Message {
    Count(f32),
    CountDone,
    Name(usize, String),
    Keys(DesktopKeys),
    Popup(bool),
    Wheel(bool),
    CurrentOnly(bool),
}

#[derive(Default)]
pub struct DesktopsPage {
    /// The count slider while it is dragged.
    dragged: Option<f32>,
    /// The name being typed, as typed: the saved one is trimmed, so a space typed
    /// between two words would vanish if the field showed the saved name.
    typed: Option<(usize, String)>,
}

impl DesktopsPage {
    /// The write a message makes, if any.
    pub fn update(&mut self, message: Message, config: &Config) -> Option<Write> {
        match message {
            Message::Count(v) => {
                self.dragged = Some(v);
                None
            }
            Message::CountDone => {
                let count = self.dragged.take()?.round() as i64;
                Some(Write::Int(&["desktops", "count"], count))
            }
            Message::Name(index, name) => {
                // What the field shows is what is saved: no control characters, 32 at most.
                let name: String = name.chars().filter(|c| !c.is_control()).take(NAME_LEN).collect();
                self.typed = Some((index, name.clone()));
                let mut names: Vec<String> = (0..config.desktops.count.get() as usize)
                    .map(|i| config.desktops.names.get(i).map_or("", |n| n.as_str()).to_owned())
                    .collect();
                *names.get_mut(index)? = name;
                // Names of desktops past the count stay for when there are more again.
                names.extend(
                    config
                        .desktops
                        .names
                        .iter()
                        .skip(names.len())
                        .map(|n| n.as_str().to_owned()),
                );
                while names.last().is_some_and(|n| n.trim().is_empty()) {
                    names.pop();
                }
                Some(Write::List(&["desktops", "names"], names))
            }
            Message::Keys(keys) => Some(Write::Str(
                &["desktops", "keys"],
                match keys {
                    DesktopKeys::Ctrl => "ctrl",
                    DesktopKeys::Super => "super",
                    DesktopKeys::Off => "off",
                }
                .into(),
            )),
            Message::Popup(on) => Some(Write::Bool(&["desktops", "popup"], on)),
            Message::Wheel(on) => Some(Write::Bool(&["desktops", "wheel"], on)),
            Message::CurrentOnly(on) => Some(Write::Str(
                &["panel", "widget", "tasklist", "desktop"],
                if on { "current" } else { "all" }.into(),
            )),
        }
    }

    pub fn view<'a>(&self, config: &'a Config, lang: Lang) -> Element<'a, Message> {
        let t = |m| tr(lang, m);
        let d = &config.desktops;
        let labeled = |label: &'a str, content: Element<'a, Message>| -> Element<'a, Message> {
            row![text(label).width(170), content]
                .spacing(12)
                .align_y(iced::Center)
                .into()
        };
        let count = self.dragged.unwrap_or(d.count.get() as f32);
        let shown = count.round() as usize;
        let names = column((0..shown).map(|i| {
            let name = match &self.typed {
                Some((t, typed)) if *t == i => typed.as_str(),
                _ => d.names.get(i).map_or("", |n| n.as_str()),
            };
            row![
                text(format!("{}.", i + 1)).width(28),
                text_input(&(i + 1).to_string(), name)
                    .on_input(move |s| Message::Name(i, s))
                    .width(ILength::Fill),
            ]
            .spacing(8)
            .align_y(iced::Center)
            .into()
        }))
        .spacing(6);
        let keys = column![
            radio(t(Msg::KeysCtrl), DesktopKeys::Ctrl, Some(d.keys), Message::Keys),
            radio(t(Msg::KeysSuper), DesktopKeys::Super, Some(d.keys), Message::Keys),
            radio(t(Msg::KeysOff), DesktopKeys::Off, Some(d.keys), Message::Keys),
        ]
        .spacing(8);
        column![
            text(t(Msg::WDesktops)).size(22),
            rule::horizontal(1),
            labeled(
                t(Msg::DesktopCount),
                row![
                    slider(1.0..=MAX as f32, count, Message::Count)
                        .step(1.0_f32)
                        .on_release(Message::CountDone)
                        .width(ILength::Fill),
                    text(shown.to_string()).width(64),
                ]
                .spacing(12)
                .align_y(iced::Center)
                .into(),
            ),
            row![text(t(Msg::DesktopNames)).width(170), names].spacing(12),
            row![text(t(Msg::DesktopKeys)).width(170), keys].spacing(12),
            checkbox(d.popup)
                .label(t(Msg::DesktopPopup))
                .on_toggle(Message::Popup),
            checkbox(d.wheel)
                .label(t(Msg::DesktopWheel))
                .on_toggle(Message::Wheel),
            checkbox(config.panel.widget.tasklist.desktop == TaskDesktops::Current)
                .label(t(Msg::TasksCurrentOnly))
                .on_toggle(Message::CurrentOnly),
            text(t(Msg::DesktopsHelp)).size(12).style(text::secondary),
        ]
        .spacing(16)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(text: &str) -> Config {
        jantar_config::parse(text).expect("valid").config
    }

    #[test]
    fn names_keep_their_places() {
        let mut page = DesktopsPage::default();
        let c = config("[desktops]\ncount = 4\n");
        assert_eq!(
            page.update(Message::Name(2, "Web".into()), &c),
            Some(Write::List(
                &["desktops", "names"],
                vec!["".into(), "".into(), "Web".into()]
            ))
        );
        let c = config("[desktops]\ncount = 2\nnames = [\"A\", \"B\", \"C\"]\n");
        // Clearing the last shown name keeps the hidden third one; control characters go.
        assert_eq!(
            page.update(Message::Name(1, "\tX\u{7}".into()), &c),
            Some(Write::List(
                &["desktops", "names"],
                vec!["A".into(), "X".into(), "C".into()]
            ))
        );
        let c = config("[desktops]\ncount = 2\nnames = [\"A\", \"B\"]\n");
        assert_eq!(
            page.update(Message::Name(1, " ".into()), &c),
            Some(Write::List(&["desktops", "names"], vec!["A".into()]))
        );
        assert_eq!(page.update(Message::Name(5, "Z".into()), &c), None);
    }

    #[test]
    fn written_values_load_back() {
        let mut page = DesktopsPage::default();
        let c = Config::default();
        assert_eq!(page.update(Message::Count(12.2), &c), None);
        assert_eq!(
            page.update(Message::CountDone, &c),
            Some(Write::Int(&["desktops", "count"], 12))
        );
        let long = "x".repeat(40);
        let Some(Write::List(_, names)) = page.update(Message::Name(0, long), &c) else {
            panic!("no names written");
        };
        let text = format!(
            "[desktops]\ncount = 12\nkeys = \"super\"\nnames = [\"{}\"]\n\
             [panel.widget.tasklist]\ndesktop = \"all\"\n",
            names[0]
        );
        let loaded = config(&text);
        assert_eq!(loaded.desktops.keys, DesktopKeys::Super);
        assert_eq!(loaded.panel.widget.tasklist.desktop, TaskDesktops::All);
    }
}
