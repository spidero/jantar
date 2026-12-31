//! The "Accessibility" page (`[accessibility]`): high contrast, larger text and pointer, the
//! magnifier, and speech for people who do not see the screen. The shell applies every
//! change at once.

use std::fmt;

use iced::widget::{checkbox, column, pick_list, radio, row, rule, slider, text};
use iced::{Element, Length as ILength};
use jantar_config::{Config, KeyCombo, Lang, Scheme, find_program};

use crate::cursor_page::{SizeChoice, sizes};
use crate::keys_page::readable;
use crate::panel_page::{SCREEN_KEYBOARD, Write};
use crate::tr::{Msg, tr};

/// Percentages offered; one written by hand shows too.
const TEXT: [u32; 6] = [100, 115, 130, 150, 175, 200];
const ZOOM: [u32; 6] = [150, 200, 250, 300, 400, 600];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Percent(u32);

impl fmt::Display for Percent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}%", self.0)
    }
}

fn percents(offered: &[u32], now: u32) -> Vec<Percent> {
    let mut list = offered.to_vec();
    if !list.contains(&now) {
        list.push(now);
        list.sort_unstable();
    }
    list.into_iter().map(Percent).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slider {
    Side,
    Rate,
}

#[derive(Debug, Clone)]
pub enum Message {
    HighContrast(bool),
    Text(Percent),
    Pointer(SizeChoice),
    Zoom(Percent),
    FullScreen(bool),
    Speech(bool),
    Reader(bool),
    Keyboard(bool),
    Drag(Slider, f32),
    Release,
}

pub struct AccessibilityPage {
    dragged: Option<(Slider, f32)>,
    /// Speech Dispatcher and Orca are installed.
    can_speak: bool,
    can_read: bool,
    /// wvkbd too.
    can_type: bool,
}

impl Default for AccessibilityPage {
    fn default() -> Self {
        let mut page = Self {
            dragged: None,
            can_speak: false,
            can_read: false,
            can_type: false,
        };
        page.look_for_programs();
        page
    }
}

impl AccessibilityPage {
    /// Again whenever the page opens: they may have been installed meanwhile.
    pub fn look_for_programs(&mut self) {
        self.can_speak = find_program("", &["speech-dispatcher"]).is_some();
        self.can_read = find_program("", &["orca"]).is_some();
        self.can_type = find_program("", &["wvkbd-mobintl"]).is_some();
    }

    /// The write a message makes, if any.
    pub fn update(&mut self, message: Message) -> Option<Write> {
        Some(match message {
            Message::HighContrast(on) => Write::HighContrast(on),
            Message::Text(p) => Write::Int(&["accessibility", "text_scale"], i64::from(p.0)),
            Message::Pointer(s) => Write::Int(&["cursor", "size"], i64::from(s.0)),
            Message::Zoom(p) => Write::Int(&["accessibility", "magnifier", "zoom"], i64::from(p.0)),
            Message::FullScreen(on) => Write::Bool(&["accessibility", "magnifier", "full_screen"], on),
            Message::Speech(on) => Write::Bool(&["accessibility", "speech"], on),
            Message::Reader(on) => Write::Bool(&["accessibility", "screen_reader"], on),
            Message::Keyboard(on) => Write::ScreenKeyboard(on),
            Message::Drag(s, v) => {
                self.dragged = Some((s, v));
                return None;
            }
            Message::Release => {
                let (s, v) = self.dragged.take()?;
                let int = v.round() as i64;
                match s {
                    Slider::Side => Write::Int(&["accessibility", "magnifier", "size"], int),
                    Slider::Rate => Write::Int(&["accessibility", "speech_rate"], int),
                }
            }
        })
    }

    pub fn view<'a>(&self, config: &'a Config, lang: Lang) -> Element<'a, Message> {
        let t = |m| tr(lang, m);
        let a = &config.accessibility;
        let labeled = |label: Msg, content: Element<'a, Message>| -> Element<'a, Message> {
            row![text(t(label)).width(170), content]
                .spacing(12)
                .align_y(iced::Center)
                .into()
        };
        let help = |words: String| text(words).size(12).style(text::secondary);
        let missing = |words: Msg| text(t(words)).size(13).style(text::danger);
        let key = |id: &str| {
            config
                .keys
                .get(id)
                .map_or_else(|| "—".to_owned(), |k| readable(KeyCombo::as_str(k)))
        };
        let dragging =
            |s: Slider, range: std::ops::RangeInclusive<f32>, step: f32, saved: u32, unit: &str| {
                let v = match self.dragged {
                    Some((d, v)) if d == s => v,
                    _ => saved as f32,
                };
                let el: Element<'a, Message> = row![
                    slider(range, v, move |v| Message::Drag(s, v))
                        .step(step)
                        .on_release(Message::Release)
                        .width(ILength::Fill),
                    text(format!("{v:.0}{unit}")).width(64),
                ]
                .spacing(12)
                .align_y(iced::Center)
                .into();
                el
            };

        let pointer = config.cursor.size.get();
        let seeing = column![
            checkbox(config.theme.scheme == Scheme::Contrast)
                .label(t(Msg::SchemeContrast))
                .on_toggle(Message::HighContrast),
            help(t(Msg::AccessContrastHelp).into()),
            labeled(
                Msg::AccessText,
                pick_list(
                    percents(&TEXT, a.text_scale.get()),
                    Some(Percent(a.text_scale.get())),
                    Message::Text
                )
                .width(120)
                .into()
            ),
            help(t(Msg::AccessTextHelp).into()),
            labeled(
                Msg::AccessPointer,
                pick_list(sizes(pointer), Some(SizeChoice(pointer)), Message::Pointer)
                    .width(120)
                    .into()
            ),
        ]
        .spacing(12);

        let m = &a.magnifier;
        let mut magnifier = column![
            text(t(Msg::AccessMagnifier)).size(18),
            help(
                t(Msg::AccessMagnifierKeys)
                    .replace("{0}", &key("magnifier"))
                    .replace("{1}", &key("zoom-in"))
                    .replace("{2}", &key("zoom-out"))
            ),
            labeled(
                Msg::AccessZoom,
                pick_list(
                    percents(&ZOOM, m.zoom.get()),
                    Some(Percent(m.zoom.get())),
                    Message::Zoom
                )
                .width(120)
                .into()
            ),
            labeled(
                Msg::AccessArea,
                column![
                    radio(
                        t(Msg::AccessSquare),
                        false,
                        Some(m.full_screen),
                        Message::FullScreen
                    ),
                    radio(t(Msg::AccessFull), true, Some(m.full_screen), Message::FullScreen),
                ]
                .spacing(8)
                .into()
            ),
        ]
        .spacing(12);
        if !m.full_screen {
            magnifier = magnifier.push(labeled(
                Msg::AccessSide,
                dragging(Slider::Side, 100.0..=1000.0, 50.0, m.size.get(), " px"),
            ));
        }

        let button = config.panel.widgets.iter().any(|w| w == SCREEN_KEYBOARD);
        let hands = column![
            text(t(Msg::WKeyboard)).size(18),
            checkbox(button)
                .label(t(Msg::AccessKeyboard))
                .on_toggle_maybe((self.can_type || button).then_some(Message::Keyboard)),
            (!self.can_type).then(|| missing(Msg::AccessNoKeyboard)),
            help(t(Msg::AccessKeyboardHelp).into()),
        ]
        .spacing(12);

        // One that is on can be turned off, installed or not.
        let blind = column![
            text(t(Msg::AccessBlind)).size(18),
            checkbox(a.speech)
                .label(t(Msg::AccessSpeech))
                .on_toggle_maybe((self.can_speak || a.speech).then_some(Message::Speech)),
            (!self.can_speak).then(|| missing(Msg::AccessNoSpeech)),
            help(
                t(Msg::AccessSpeechHelp)
                    .replace("{0}", &key("speech"))
                    .replace("{1}", &key("speak-status"))
            ),
            labeled(
                Msg::AccessRate,
                dragging(Slider::Rate, 0.0..=100.0, 5.0, a.speech_rate.get(), "")
            ),
            checkbox(a.screen_reader)
                .label(t(Msg::AccessReader))
                .on_toggle_maybe((self.can_read || a.screen_reader).then_some(Message::Reader)),
            (!self.can_read).then(|| missing(Msg::AccessNoReader)),
            help(t(Msg::AccessReaderHelp).into()),
        ]
        .spacing(12);

        column![
            text(t(Msg::Access)).size(22),
            rule::horizontal(1),
            seeing,
            rule::horizontal(1),
            magnifier,
            rule::horizontal(1),
            hands,
            rule::horizontal(1),
            blind,
        ]
        .spacing(16)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jantar_config::edit::ConfigDoc;

    fn after(text: &str, writes: Vec<Write>) -> (String, Config) {
        let mut doc = ConfigDoc::from_text(std::path::Path::new("x.toml"), text).expect("parses");
        for w in writes {
            w.apply(&mut doc);
        }
        (doc.text(), doc.config().expect("valid"))
    }

    #[test]
    fn high_contrast_gives_the_look_back() {
        let dark = "version = 1\n[theme]\nscheme = \"dark\"\naccent = \"#ff0000\"\n";
        let (text, config) = after(dark, vec![Write::HighContrast(true)]);
        assert_eq!(config.theme.scheme, Scheme::Contrast);
        assert!(text.contains("scheme = \"dark\""), "{text}");
        let (_, config) = after(&text, vec![Write::HighContrast(false)]);
        assert_eq!(config.theme.scheme, Scheme::Dark);
        assert_eq!(config.theme.accent.to_string(), "#ff0000");
        // The scheme itself chosen on the Appearance page: the checkbox turns that off too.
        let (_, config) = after(
            "version = 1\n[theme]\nscheme = \"contrast\"\n",
            vec![Write::HighContrast(false)],
        );
        assert_ne!(config.theme.scheme, Scheme::Contrast);
    }

    #[test]
    fn the_keyboards_button_comes_and_goes() {
        let start = "version = 1\n[panel]\nwidgets = [\"launcher\", \"spacer\", \"clock\"]\n";
        let (text, config) = after(
            start,
            vec![Write::ScreenKeyboard(true), Write::ScreenKeyboard(true)],
        );
        assert_eq!(
            config.panel.widgets,
            ["launcher", "spacer", SCREEN_KEYBOARD, "clock"]
        );
        let (_, config) = after(&text, vec![Write::ScreenKeyboard(false)]);
        assert_eq!(config.panel.widgets, ["launcher", "spacer", "clock"]);
    }

    #[test]
    fn changes_become_writes_that_load() {
        let mut page = AccessibilityPage::default();
        assert_eq!(page.update(Message::Drag(Slider::Side, 1000.0)), None);
        let mut writes: Vec<Write> = [Message::Release]
            .into_iter()
            .filter_map(|m| page.update(m))
            .collect();
        let _ = page.update(Message::Drag(Slider::Rate, 100.0));
        for m in [
            Message::Release,
            Message::Text(Percent(TEXT[5])),
            Message::Zoom(Percent(ZOOM[5])),
            Message::FullScreen(true),
            Message::Speech(true),
            Message::Reader(true),
            Message::Pointer(SizeChoice(48)),
        ] {
            writes.extend(page.update(m));
        }
        let (_, config) = after("version = 1\n", writes);
        let a = &config.accessibility;
        assert_eq!((a.text_scale.get(), a.speech_rate.get()), (200, 100));
        assert_eq!((a.magnifier.zoom.get(), a.magnifier.size.get()), (600, 1000));
        assert!(a.magnifier.full_screen && a.speech && a.screen_reader);
        assert_eq!(config.cursor.size.get(), 48);
    }
}
