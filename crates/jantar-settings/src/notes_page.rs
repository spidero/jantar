//! The "Notifications" page: whether the shell shows them, in which corner, for how long,
//! how many at once, "do not disturb" and how many the panel's list keeps.

use iced::widget::{checkbox, column, pick_list, row, rule, slider, text};
use iced::{Element, Length as ILength};
use jantar_config::{Config, Corner, Lang};

use crate::panel_page::Write;
use crate::tr::{Msg, tr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slider {
    Timeout,
    MaxVisible,
    History,
}

impl Slider {
    fn key(self) -> &'static [&'static str] {
        match self {
            Self::Timeout => &["notifications", "timeout"],
            Self::MaxVisible => &["notifications", "max_visible"],
            Self::History => &["notifications", "history"],
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Enabled(bool),
    Quiet(bool),
    Corner(Choice),
    Drag(Slider, f32),
    Release,
}

/// A corner with its name, for the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    corner: Corner,
    name: &'static str,
}

impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name)
    }
}

fn corner_key(c: Corner) -> &'static str {
    match c {
        Corner::TopRight => "top-right",
        Corner::TopLeft => "top-left",
        Corner::BottomRight => "bottom-right",
        Corner::BottomLeft => "bottom-left",
    }
}

#[derive(Default)]
pub struct NotesPage {
    dragged: Option<(Slider, f32)>,
}

impl NotesPage {
    /// The write a message makes, if any.
    pub fn update(&mut self, message: Message) -> Option<Write> {
        match message {
            Message::Enabled(on) => Some(Write::Bool(&["notifications", "enabled"], on)),
            Message::Quiet(on) => Some(Write::Bool(&["notifications", "do_not_disturb"], on)),
            Message::Corner(c) => Some(Write::Str(
                &["notifications", "corner"],
                corner_key(c.corner).into(),
            )),
            Message::Drag(s, v) => {
                self.dragged = Some((s, v));
                None
            }
            Message::Release => {
                let (s, v) = self.dragged.take()?;
                Some(Write::Int(s.key(), v.round() as i64))
            }
        }
    }

    fn value(&self, s: Slider, saved: f32) -> f32 {
        match self.dragged {
            Some((d, v)) if d == s => v,
            _ => saved,
        }
    }

    pub fn view<'a>(&self, config: &'a Config, lang: Lang) -> Element<'a, Message> {
        let t = |m| tr(lang, m);
        let n = &config.notifications;
        let labeled = |label: &'a str, content: Element<'a, Message>| -> Element<'a, Message> {
            row![text(label).width(170), content]
                .spacing(12)
                .align_y(iced::Center)
                .into()
        };
        let with_value = |s: Slider, range: std::ops::RangeInclusive<f32>, saved: f32, unit: &'a str| {
            let v = self.value(s, saved);
            let el: Element<'a, Message> = row![
                slider(range, v, move |v| Message::Drag(s, v))
                    .step(1.0_f32)
                    .on_release(Message::Release)
                    .width(ILength::Fill),
                text(format!("{v:.0}{unit}")).width(64),
            ]
            .spacing(12)
            .align_y(iced::Center)
            .into();
            el
        };
        let corners = [
            (Corner::TopRight, Msg::NotesTopRight),
            (Corner::TopLeft, Msg::NotesTopLeft),
            (Corner::BottomRight, Msg::NotesBottomRight),
            (Corner::BottomLeft, Msg::NotesBottomLeft),
        ]
        .map(|(corner, m)| Choice { corner, name: t(m) });
        let chosen = corners.iter().copied().find(|c| c.corner == n.corner);
        let mut page = column![
            text(t(Msg::Notifications)).size(22),
            rule::horizontal(1),
            checkbox(n.enabled)
                .label(t(Msg::NotesEnabled))
                .on_toggle(Message::Enabled),
        ]
        .spacing(16);
        if n.enabled {
            page = page
                .push(
                    checkbox(n.do_not_disturb)
                        .label(t(Msg::NotesQuiet))
                        .on_toggle(Message::Quiet),
                )
                .push(text(t(Msg::NotesQuietHelp)).size(12).style(text::secondary))
                .push(labeled(
                    t(Msg::NotesCorner),
                    pick_list(corners.to_vec(), chosen, Message::Corner).into(),
                ))
                .push(labeled(
                    t(Msg::NotesTimeout),
                    with_value(Slider::Timeout, 1.0..=60.0, n.timeout.get() as f32, " s"),
                ))
                .push(labeled(
                    t(Msg::NotesMaxVisible),
                    with_value(Slider::MaxVisible, 1.0..=10.0, n.max_visible.get() as f32, ""),
                ))
                .push(labeled(
                    t(Msg::NotesHistory),
                    with_value(Slider::History, 0.0..=200.0, n.history.get() as f32, ""),
                ))
                .push(text(t(Msg::NotesHistoryHelp)).size(12).style(text::secondary));
        } else {
            page = page.push(text(t(Msg::NotesOffHelp)).size(12).style(text::secondary));
        }
        page.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_become_writes() {
        let mut page = NotesPage::default();
        assert_eq!(
            page.update(Message::Quiet(true)),
            Some(Write::Bool(&["notifications", "do_not_disturb"], true))
        );
        let c = Choice {
            corner: Corner::BottomLeft,
            name: "",
        };
        assert_eq!(
            page.update(Message::Corner(c)),
            Some(Write::Str(&["notifications", "corner"], "bottom-left".into()))
        );
        assert_eq!(page.update(Message::Drag(Slider::History, 20.2)), None);
        assert_eq!(
            page.update(Message::Release),
            Some(Write::Int(&["notifications", "history"], 20))
        );
    }

    #[test]
    fn written_values_load_back() {
        let corners = [
            Corner::TopRight,
            Corner::TopLeft,
            Corner::BottomRight,
            Corner::BottomLeft,
        ];
        for c in corners {
            let text = format!(
                "[notifications]\ncorner = \"{}\"\ndo_not_disturb = true\nhistory = 0\n",
                corner_key(c)
            );
            let loaded = jantar_config::parse(&text).map(|l| l.config.notifications);
            assert!(loaded.is_ok_and(|n| n.corner == c && n.do_not_disturb && n.history.get() == 0));
        }
    }
}
