//! The "Keyboard" page: layout and variant (from the xkb rules list), Num Lock at login,
//! key repeat. labwc applies them: the shell writes its configuration and asks it to read
//! it again, so a new layout works at once.
//!
//! More layouts at once (`layout = "pl,us"` with a switching option) are kept and shown
//! as they are; this page chooses one.

use std::fmt;

use iced::widget::{checkbox, column, pick_list, row, rule, slider, text};
use iced::{Element, Length as ILength};
use jantar_config::{Config, Lang};

use crate::panel_page::Write;
use crate::tr::{Msg, tr};

/// The xkb rules list with the names of layouts and variants.
const RULES_LIST: &[&str] = &[
    "/usr/share/X11/xkb/rules/evdev.lst",
    "/usr/share/X11/xkb/rules/base.lst",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slider {
    Delay,
    Rate,
}

/// An entry of the layout or variant list; an empty id is the system's (or the default)
/// one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub id: String,
    label: String,
}

impl fmt::Display for Choice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Layout(Choice),
    Variant(Choice),
    Numlock(bool),
    Drag(Slider, f32),
    Release,
}

/// Layouts and variants from the rules list: (layout, description) and
/// (layout, variant, description).
#[derive(Default)]
struct Xkb {
    layouts: Vec<(String, String)>,
    variants: Vec<(String, String, String)>,
}

impl Xkb {
    fn load() -> Self {
        RULES_LIST
            .iter()
            .find_map(|p| std::fs::read_to_string(p).ok())
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    fn parse(text: &str) -> Self {
        let mut xkb = Self::default();
        let mut section = "";
        for line in text.lines() {
            if let Some(name) = line.strip_prefix("! ") {
                section = name.trim();
                continue;
            }
            let line = line.trim();
            let Some((id, rest)) = line.split_once(char::is_whitespace) else {
                continue;
            };
            let rest = rest.trim();
            match section {
                "layout" => xkb.layouts.push((id.to_owned(), rest.to_owned())),
                "variant" => {
                    if let Some((layout, desc)) = rest.split_once(": ") {
                        xkb.variants
                            .push((layout.to_owned(), id.to_owned(), desc.to_owned()));
                    }
                }
                _ => {}
            }
        }
        xkb.layouts.sort_by(|a, b| a.1.cmp(&b.1));
        xkb
    }
}

pub struct KeyboardPage {
    xkb: Xkb,
    dragged: Option<(Slider, f32)>,
}

impl Default for KeyboardPage {
    fn default() -> Self {
        Self {
            xkb: Xkb::load(),
            dragged: None,
        }
    }
}

impl KeyboardPage {
    /// The write a message makes, if any.
    pub fn update(&mut self, message: Message) -> Option<Write> {
        match message {
            // A variant belongs to its layout: another layout starts with its default one.
            Message::Layout(c) => Some(Write::Strs(vec![
                (&["keyboard", "layout"], c.id),
                (&["keyboard", "variant"], String::new()),
            ])),
            Message::Variant(c) => Some(Write::Str(&["keyboard", "variant"], c.id)),
            Message::Numlock(on) => Some(Write::Bool(&["keyboard", "numlock"], on)),
            Message::Drag(s, v) => {
                self.dragged = Some((s, v));
                None
            }
            Message::Release => {
                let (s, v) = self.dragged.take()?;
                let int = v.round() as i64;
                Some(match s {
                    Slider::Delay => Write::Int(&["keyboard", "repeat_delay"], int),
                    Slider::Rate => Write::Int(&["keyboard", "repeat_rate"], int),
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
        let k = &config.keyboard;
        let labeled = |label: &'a str, content: Element<'a, Message>| -> Element<'a, Message> {
            row![text(label).width(170), content]
                .spacing(12)
                .align_y(iced::Center)
                .into()
        };

        let mut layouts = vec![Choice {
            id: String::new(),
            label: t(Msg::KeyboardSystem).to_owned(),
        }];
        layouts.extend(self.xkb.layouts.iter().map(|(id, desc)| Choice {
            id: id.clone(),
            label: format!("{desc} ({id})"),
        }));
        // A value the list does not have ("pl,us", a layout of another rules file).
        if !layouts.iter().any(|c| c.id == k.layout.as_str()) {
            layouts.push(Choice {
                id: k.layout.as_str().to_owned(),
                label: k.layout.as_str().to_owned(),
            });
        }
        let layout = layouts.iter().find(|c| c.id == k.layout.as_str()).cloned();

        let mut column = column![
            text(t(Msg::Keyboard)).size(22),
            rule::horizontal(1),
            labeled(
                t(Msg::KeyboardLayout),
                pick_list(layouts, layout, Message::Layout)
                    .width(ILength::Fill)
                    .into(),
            ),
        ]
        .spacing(16);

        if !k.layout.is_empty() {
            let mut variants = vec![Choice {
                id: String::new(),
                label: t(Msg::KeyboardDefault).to_owned(),
            }];
            variants.extend(
                self.xkb
                    .variants
                    .iter()
                    .filter(|(layout, ..)| layout == k.layout.as_str())
                    .map(|(_, id, desc)| Choice {
                        id: id.clone(),
                        label: desc.clone(),
                    }),
            );
            if !variants.iter().any(|c| c.id == k.variant.as_str()) {
                variants.push(Choice {
                    id: k.variant.as_str().to_owned(),
                    label: k.variant.as_str().to_owned(),
                });
            }
            if variants.len() > 1 {
                let variant = variants.iter().find(|c| c.id == k.variant.as_str()).cloned();
                column = column.push(labeled(
                    t(Msg::KeyboardVariant),
                    pick_list(variants, variant, Message::Variant)
                        .width(ILength::Fill)
                        .into(),
                ));
            }
        }

        let with_value =
            |s: Slider, range: std::ops::RangeInclusive<f32>, step: f32, saved: f32, unit: &str| {
                let v = self.value(s, saved);
                let el: Element<'a, Message> = row![
                    slider(range, v, move |v| Message::Drag(s, v))
                        .step(step)
                        .on_release(Message::Release)
                        .width(ILength::Fill),
                    text(format!("{v:.0} {unit}")).width(64),
                ]
                .spacing(12)
                .align_y(iced::Center)
                .into();
                el
            };
        column
            .push(
                checkbox(k.numlock)
                    .label(t(Msg::Numlock))
                    .on_toggle(Message::Numlock),
            )
            .push(labeled(
                t(Msg::RepeatDelay),
                with_value(
                    Slider::Delay,
                    150.0..=1000.0,
                    50.0,
                    k.repeat_delay.get() as f32,
                    "ms",
                ),
            ))
            .push(labeled(
                t(Msg::RepeatRate),
                with_value(Slider::Rate, 5.0..=60.0, 1.0, k.repeat_rate.get() as f32, "/s"),
            ))
            .push(text(t(Msg::KeyboardHelp)).size(12).style(text::secondary))
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "! model\n  pc105  Generic 105-key PC\n\n! layout\n  us   English (US)\n  pl   Polish\n\n\
                        ! variant\n  dvorak  pl: Polish (Dvorak)\n  intl  us: English (US, intl.)\n\n\
                        ! option\n  grp  Switching\n";

    #[test]
    fn the_rules_list_is_read() {
        let xkb = Xkb::parse(LIST);
        assert_eq!(xkb.layouts.len(), 2);
        assert_eq!(xkb.layouts[0], ("us".into(), "English (US)".into()));
        assert_eq!(
            xkb.variants[0],
            ("pl".into(), "dvorak".into(), "Polish (Dvorak)".into())
        );
    }

    #[test]
    fn another_layout_resets_the_variant() {
        let mut page = KeyboardPage::default();
        let choice = Choice {
            id: "pl".into(),
            label: String::new(),
        };
        assert_eq!(
            page.update(Message::Layout(choice)),
            Some(Write::Strs(vec![
                (&["keyboard", "layout"], "pl".into()),
                (&["keyboard", "variant"], String::new()),
            ]))
        );
        page.update(Message::Drag(Slider::Rate, 30.2));
        assert_eq!(
            page.update(Message::Release),
            Some(Write::Int(&["keyboard", "repeat_rate"], 30))
        );
    }

    #[test]
    fn written_values_load_back() {
        let text = "[keyboard]\nlayout = \"pl\"\nvariant = \"\"\nnumlock = false\nrepeat_delay = 150\nrepeat_rate = 60\n";
        assert!(jantar_config::parse(text).is_ok());
    }
}
