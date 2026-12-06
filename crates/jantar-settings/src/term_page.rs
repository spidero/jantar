//! The "Terminal" page: jantar-term's start with the session, window size, font size,
//! opacity, colors and the quake terminal (F12).
//!
//! Like the panel page it keeps only slider positions while they are dragged, and every
//! change becomes one `Write`; jantar-term watches `jantar.toml` and applies it at once.

use iced::widget::{checkbox, column, radio, row, rule, slider, text};
use iced::{Element, Length as ILength};
use jantar_config::{Config, Lang, TermColors};

use crate::panel_page::Write;
use crate::tr::{Msg, tr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slider {
    Columns,
    Rows,
    FontSize,
    Opacity,
    QuakeHeight,
    QuakeWidth,
}

#[derive(Debug, Clone)]
pub enum Message {
    Autostart(bool),
    Colors(TermColors),
    Drag(Slider, f32),
    Release,
    HideOnFocusLoss(bool),
}

#[derive(Default)]
pub struct TermPage {
    dragged: Option<(Slider, f32)>,
}

pub fn colors_str(c: TermColors) -> &'static str {
    match c {
        TermColors::Standard => "standard",
        TermColors::Green => "green",
        TermColors::Amber => "amber",
        TermColors::C64 => "c64",
    }
}

impl TermPage {
    /// The write a message makes, if any.
    pub fn update(&mut self, message: Message) -> Option<Write> {
        match message {
            Message::Autostart(on) => Some(Write::Bool(&["term", "autostart"], on)),
            Message::Colors(c) => Some(Write::Str(&["term", "colors"], colors_str(c).into())),
            Message::HideOnFocusLoss(on) => Some(Write::Bool(&["term", "quake", "hide_on_focus_loss"], on)),
            Message::Drag(s, v) => {
                self.dragged = Some((s, v));
                None
            }
            Message::Release => {
                let (s, v) = self.dragged.take()?;
                let int = v.round() as i64;
                Some(match s {
                    Slider::Columns => Write::Int(&["term", "columns"], int),
                    Slider::Rows => Write::Int(&["term", "rows"], int),
                    Slider::FontSize => Write::Int(&["term", "font_size"], int),
                    Slider::Opacity => {
                        Write::Float(&["term", "opacity"], f64::from((v * 100.0).round() / 100.0))
                    }
                    Slider::QuakeHeight => Write::Int(&["term", "quake", "height"], int),
                    Slider::QuakeWidth => Write::Int(&["term", "quake", "width"], int),
                })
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
        let term = &config.term;
        let labeled = |label: &'a str, content: Element<'a, Message>| -> Element<'a, Message> {
            row![text(label).width(170), content]
                .spacing(12)
                .align_y(iced::Center)
                .into()
        };
        // A slider with its value shown as `unit` (or a percentage for the opacity).
        let with_value =
            |s: Slider, range: std::ops::RangeInclusive<f32>, step: f32, saved: f32, unit: &str| {
                let v = self.value(s, saved);
                let shown = if s == Slider::Opacity {
                    format!("{:.0}%", v * 100.0)
                } else {
                    format!("{v:.0}{unit}")
                };
                let el: Element<'a, Message> = row![
                    slider(range, v, move |v| Message::Drag(s, v))
                        .step(step)
                        .on_release(Message::Release)
                        .width(ILength::Fill),
                    text(shown).width(64),
                ]
                .spacing(12)
                .align_y(iced::Center)
                .into();
                el
            };

        let schemes = [
            (TermColors::Standard, Msg::TermColorsStandard),
            (TermColors::Green, Msg::TermColorsGreen),
            (TermColors::Amber, Msg::TermColorsAmber),
            (TermColors::C64, Msg::TermColorsC64),
        ]
        .into_iter()
        .fold(column![].spacing(8), |c, (value, m)| {
            c.push(radio(t(m), value, Some(term.colors), Message::Colors))
        });
        let chars = match lang {
            Lang::Pl => " zn.",
            _ => " ch.",
        };
        let q = &term.quake;
        column![
            text(t(Msg::Terminal)).size(22),
            rule::horizontal(1),
            checkbox(term.autostart)
                .label(t(Msg::TermAutostart))
                .on_toggle(Message::Autostart),
            labeled(
                t(Msg::TermColumns),
                with_value(
                    Slider::Columns,
                    40.0..=240.0,
                    1.0,
                    term.columns.get() as f32,
                    chars
                ),
            ),
            labeled(
                t(Msg::TermRows),
                with_value(Slider::Rows, 10.0..=80.0, 1.0, term.rows.get() as f32, ""),
            ),
            labeled(
                t(Msg::TermFontSize),
                with_value(
                    Slider::FontSize,
                    8.0..=32.0,
                    1.0,
                    term.font_size.get() as f32,
                    " px"
                ),
            ),
            labeled(
                t(Msg::Opacity),
                with_value(Slider::Opacity, 0.3..=1.0, 0.05, term.opacity.get(), ""),
            ),
            labeled(t(Msg::TermColors), schemes.into()),
            text(t(Msg::Quake)).size(18),
            labeled(
                t(Msg::QuakeHeight),
                with_value(Slider::QuakeHeight, 20.0..=100.0, 5.0, q.height.get() as f32, "%"),
            ),
            labeled(
                t(Msg::QuakeWidth),
                with_value(Slider::QuakeWidth, 30.0..=100.0, 5.0, q.width.get() as f32, "%"),
            ),
            checkbox(q.hide_on_focus_loss)
                .label(t(Msg::QuakeHide))
                .on_toggle(Message::HideOnFocusLoss),
            text(t(Msg::TermHelp)).size(12).style(text::secondary),
        ]
        .spacing(16)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_become_writes() {
        let mut page = TermPage::default();
        assert_eq!(
            page.update(Message::Autostart(false)),
            Some(Write::Bool(&["term", "autostart"], false))
        );
        assert_eq!(
            page.update(Message::Colors(TermColors::C64)),
            Some(Write::Str(&["term", "colors"], "c64".into()))
        );
        // A slider writes once, when released.
        assert_eq!(page.update(Message::Drag(Slider::Columns, 120.4)), None);
        assert_eq!(
            page.update(Message::Release),
            Some(Write::Int(&["term", "columns"], 120))
        );
        assert_eq!(page.update(Message::Release), None);
        page.update(Message::Drag(Slider::Opacity, 0.854));
        assert_eq!(
            page.update(Message::Release),
            Some(Write::Float(&["term", "opacity"], f64::from(85.0f32 / 100.0)))
        );
    }

    #[test]
    fn written_values_load_back() {
        // Every value the page can write is valid in jantar.toml.
        for c in [
            TermColors::Standard,
            TermColors::Green,
            TermColors::Amber,
            TermColors::C64,
        ] {
            let text = format!(
                "[term]\ncolors = \"{}\"\ncolumns = 240\nrows = 80\n[term.quake]\nheight = 20\nwidth = 30\n",
                colors_str(c)
            );
            let loaded = jantar_config::parse(&text).map(|l| l.config.term.colors);
            assert_eq!(loaded.ok(), Some(c));
        }
    }
}
