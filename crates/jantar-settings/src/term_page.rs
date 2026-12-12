//! The "Terminal" page: jantar-term's start with the session, window size, font size,
//! opacity, colors and the quake terminal (F12). Colors come from a list of schemes, the
//! built-in ones and the user's own (`[term.schemes]`), which are edited here.
//!
//! Like the panel page it keeps only slider positions while they are dragged, and every
//! change becomes one `Write`; jantar-term watches `jantar.toml` and applies it at once.

use std::collections::HashMap;
use std::fmt;

use iced::widget::{
    Space, button, checkbox, column, container, pick_list, row, rule, slider, text, text_input,
};
use iced::{Border, Element, Length as ILength, Theme};
use jantar_config::{Color, Config, Lang, TermScheme};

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

/// A color of a scheme that can be edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slot {
    Text,
    Background,
    Cursor,
    /// One of the 16 ANSI colors.
    Ansi(usize),
}

/// An entry of the scheme list.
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

/// Keys offered for the quake terminal (labwc syntax); jantar.toml takes any other.
const QUAKE_KEYS: &[&str] = &[
    "F12",
    "F11",
    "F10",
    "F9",
    "F8",
    "F1",
    "W-grave",
    "C-grave",
    "A-grave",
    "W-t",
    "Pause",
    "Scroll_Lock",
];

/// A key combination of the quake list, shown as "Super+`".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyChoice(pub String);

impl fmt::Display for KeyChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (mods, key) = self.0.rsplit_once('-').unwrap_or(("", &self.0));
        for m in mods.split('-').filter(|m| !m.is_empty()) {
            let name = match m {
                "W" => "Super",
                "C" => "Ctrl",
                "A" => "Alt",
                "S" => "Shift",
                other => other,
            };
            write!(f, "{name}+")?;
        }
        match key {
            "grave" => f.write_str("`"),
            "Scroll_Lock" => f.write_str("Scroll Lock"),
            k if k.len() == 1 => f.write_str(&k.to_uppercase()),
            k => f.write_str(k),
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    QuakeKey(KeyChoice),
    Autostart(bool),
    Colors(Choice),
    /// A copy of the chosen scheme as the user's own, chosen at once.
    NewScheme,
    DeleteScheme,
    SchemeName(String),
    SchemeColor(Slot, String),
    Drag(Slider, f32),
    Release,
    HideOnFocusLoss(bool),
}

#[derive(Default)]
pub struct TermPage {
    dragged: Option<(Slider, f32)>,
    /// Text typed into the color fields of the scheme being edited, kept while it is not a
    /// color yet: (scheme id, field) → text.
    typed: HashMap<(String, Slot), String>,
    /// The name field, the same way.
    typed_name: Option<(String, String)>,
}

/// The name shown for a scheme: translated for the built-in ones that have a description
/// rather than a name.
fn label(id: &str, scheme: &TermScheme, lang: Lang) -> String {
    let m = match id {
        "standard" => Msg::TermColorsStandard,
        "green" => Msg::TermColorsGreen,
        "amber" => Msg::TermColorsAmber,
        "c64" => Msg::TermColorsC64,
        _ => return scheme.name.clone(),
    };
    tr(lang, m).to_string()
}

/// The first free id for a new scheme of one's own.
fn new_id(config: &Config) -> String {
    (1..)
        .map(|n| format!("custom-{n}"))
        .find(|id| config.find_term_scheme(id).is_none())
        .expect("ids are endless")
}

/// The user's own scheme being shown, if the chosen one is.
fn own(config: &Config) -> Option<(&str, &TermScheme)> {
    let id = config.term.colors.as_str();
    if jantar_config::BUILTIN_TERM_SCHEMES.contains(&id) {
        return None;
    }
    config.term.schemes.get(id).map(|s| (id, s))
}

fn slot_color(s: &TermScheme, slot: Slot) -> Color {
    match slot {
        Slot::Text => s.foreground,
        Slot::Background => s.background,
        Slot::Cursor => s.cursor(),
        Slot::Ansi(i) => s.palette[i],
    }
}

fn icolor(c: Color) -> iced::Color {
    iced::Color::from_rgb8(c.r, c.g, c.b)
}

fn swatch<'a, M: 'a>(c: Color, size: f32) -> Element<'a, M> {
    container(Space::new())
        .width(size)
        .height(size)
        .style(move |theme: &Theme| container::Style {
            background: Some(icolor(c).into()),
            border: Border {
                color: theme.palette().text.scale_alpha(0.3),
                width: 1.0,
                radius: 3.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

impl TermPage {
    /// The write a message makes, if any.
    pub fn update(&mut self, message: Message, config: &Config, lang: Lang) -> Option<Write> {
        match message {
            Message::Autostart(on) => Some(Write::Bool(&["term", "autostart"], on)),
            Message::Colors(c) => {
                self.typed.clear();
                self.typed_name = None;
                Some(Write::Str(&["term", "colors"], c.id))
            }
            Message::NewScheme => {
                let mut scheme = config.term_scheme();
                let copy = tr(lang, Msg::TermSchemeCopy);
                scheme.name = format!("{} ({copy})", label(&config.term.colors, &scheme, lang));
                let id = new_id(config);
                self.typed.clear();
                self.typed_name = None;
                Some(Write::TermScheme {
                    select: Some(id.clone()),
                    id,
                    scheme: Some(scheme),
                })
            }
            Message::DeleteScheme => {
                let (id, _) = own(config)?;
                Some(Write::TermScheme {
                    id: id.to_string(),
                    scheme: None,
                    select: Some(jantar_config::DEFAULT_TERM_SCHEME.into()),
                })
            }
            Message::SchemeName(name) => {
                let (id, scheme) = own(config)?;
                self.typed_name = Some((id.to_string(), name.clone()));
                let name = name.trim();
                if name.is_empty() || name == scheme.name {
                    return None;
                }
                let mut scheme = scheme.clone();
                scheme.name = name.to_string();
                Some(Write::TermScheme {
                    id: id.to_string(),
                    scheme: Some(scheme),
                    select: None,
                })
            }
            Message::SchemeColor(slot, typed) => {
                let (id, scheme) = own(config)?;
                self.typed.insert((id.to_string(), slot), typed.clone());
                let mut hex = typed.trim().to_string();
                if !hex.starts_with('#') {
                    hex.insert(0, '#');
                }
                let color = Color::try_from(hex).ok()?;
                if color == slot_color(scheme, slot) {
                    return None;
                }
                let mut scheme = scheme.clone();
                match slot {
                    Slot::Text => scheme.foreground = color,
                    Slot::Background => scheme.background = color,
                    Slot::Cursor => scheme.cursor = Some(color),
                    Slot::Ansi(i) => scheme.palette[i] = color,
                }
                Some(Write::TermScheme {
                    id: id.to_string(),
                    scheme: Some(scheme),
                    select: None,
                })
            }
            Message::QuakeKey(k) => Some(Write::Str(&["term", "quake", "key"], k.0)),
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

    /// Name and colors of the user's own scheme `id`.
    fn editor<'a>(&self, id: &str, s: &TermScheme, lang: Lang) -> Element<'a, Message> {
        let t = |m| tr(lang, m);
        let field = |slot: Slot| -> Element<'a, Message> {
            let shown = self
                .typed
                .get(&(id.to_string(), slot))
                .cloned()
                .unwrap_or_else(|| slot_color(s, slot).to_string());
            row![
                swatch(slot_color(s, slot), 18.0),
                text_input("#rrggbb", &shown)
                    .on_input(move |v| Message::SchemeColor(slot, v))
                    .width(82)
                    .size(13),
            ]
            .spacing(4)
            .align_y(iced::Center)
            .into()
        };
        let name = match &self.typed_name {
            Some((n_id, n)) if n_id == id => n.clone(),
            _ => s.name.clone(),
        };
        // Eight colors in two rows of four, for the normal and the bright ones.
        let ansi = |from: usize| -> Element<'a, Message> {
            column![
                row((from..from + 4).map(|i| field(Slot::Ansi(i)))).spacing(12),
                row((from + 4..from + 8).map(|i| field(Slot::Ansi(i)))).spacing(12),
            ]
            .spacing(8)
            .into()
        };
        let caption = |m| text(t(m)).size(13).style(text::secondary);
        column![
            labeled_el(
                t(Msg::TermSchemeName),
                text_input("", &name).on_input(Message::SchemeName).into()
            ),
            row![
                column![caption(Msg::TermSchemeText), field(Slot::Text)].spacing(4),
                column![caption(Msg::TermSchemeBackground), field(Slot::Background)].spacing(4),
                column![caption(Msg::TermSchemeCursor), field(Slot::Cursor)].spacing(4),
            ]
            .spacing(12),
            column![caption(Msg::TermSchemeNormal), ansi(0)].spacing(4),
            column![caption(Msg::TermSchemeBright), ansi(8)].spacing(4),
            text(t(Msg::TermSchemeHelp)).size(12).style(text::secondary),
        ]
        .spacing(12)
        .into()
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

        let scheme = config.term_scheme();
        let choices: Vec<Choice> = config
            .term_scheme_ids()
            .into_iter()
            .filter_map(|id| {
                let s = config.find_term_scheme(&id)?;
                Some(Choice {
                    label: label(&id, &s, lang),
                    id,
                })
            })
            .collect();
        let selected = choices.iter().find(|c| c.id == term.colors).cloned();
        let own_scheme = own(config);
        let mut buttons = row![button(text(t(Msg::TermSchemeNew))).on_press(Message::NewScheme)].spacing(8);
        if own_scheme.is_some() {
            buttons = buttons.push(
                button(text(t(Msg::TermSchemeDelete)))
                    .style(button::danger)
                    .on_press(Message::DeleteScheme),
            );
        }
        let schemes: Element<'a, Message> = column![
            pick_list(choices, selected, Message::Colors).width(ILength::Fill),
            preview(&scheme),
            buttons,
        ]
        .spacing(10)
        .into();
        let editor: Element<'a, Message> = match own_scheme {
            Some((id, s)) => self.editor(id, s, lang),
            None => Space::new().into(),
        };
        let chars = lang.pick([
            " zn.", " ch.", " Z.", " car.", " simb.", " rakstz.", " märki", " tegn",
        ]);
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
            labeled(t(Msg::TermColors), schemes),
            editor,
            text(t(Msg::Quake)).size(18),
            labeled(t(Msg::QuakeKey), {
                let current = q.key.as_str();
                let mut keys: Vec<KeyChoice> =
                    QUAKE_KEYS.iter().map(|k| KeyChoice((*k).to_owned())).collect();
                if !QUAKE_KEYS.contains(&current) {
                    keys.push(KeyChoice(current.to_owned()));
                }
                pick_list(keys, Some(KeyChoice(current.to_owned())), Message::QuakeKey)
                    .width(ILength::Fill)
                    .into()
            }),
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

fn labeled_el<'a>(label: &'a str, content: Element<'a, Message>) -> Element<'a, Message> {
    row![text(label).width(170), content]
        .spacing(12)
        .align_y(iced::Center)
        .into()
}

/// The scheme's look: a prompt line in its text color on its background, its 16 colors.
fn preview<'a>(s: &TermScheme) -> Element<'a, Message> {
    let (bg, border) = (icolor(s.background), s.border.map(icolor));
    let dots = |from: usize| row((from..from + 8).map(|i| swatch(s.palette[i], 16.0))).spacing(4);
    container(
        column![
            row![
                text("jantar@pulpit")
                    .color(icolor(s.palette[10]))
                    .font(iced::Font::MONOSPACE),
                text(":").color(icolor(s.foreground)).font(iced::Font::MONOSPACE),
                text("~").color(icolor(s.palette[12])).font(iced::Font::MONOSPACE),
                text("$ ls")
                    .color(icolor(s.foreground))
                    .font(iced::Font::MONOSPACE),
                text("\u{2588}")
                    .color(icolor(s.cursor()))
                    .font(iced::Font::MONOSPACE),
            ],
            dots(0),
            dots(8),
        ]
        .spacing(6),
    )
    .padding(10)
    .width(ILength::Fill)
    .style(move |_: &Theme| container::Style {
        background: Some(bg.into()),
        border: Border {
            color: border.unwrap_or(iced::Color::TRANSPARENT),
            width: if border.is_some() { 4.0 } else { 0.0 },
            radius: 4.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jantar_config::edit::ConfigDoc;

    fn apply(text: &str, w: Write) -> (String, Config) {
        let mut doc = ConfigDoc::from_text(std::path::Path::new("/x/jantar.toml"), text).expect("parses");
        w.apply(&mut doc);
        let config = doc.config().expect("valid");
        (doc.text(), config)
    }

    #[test]
    fn changes_become_writes() {
        let config = Config::default();
        let mut page = TermPage::default();
        assert_eq!(
            page.update(Message::Autostart(false), &config, Lang::En),
            Some(Write::Bool(&["term", "autostart"], false))
        );
        let nord = Choice {
            id: "nord".into(),
            label: "Nord".into(),
        };
        assert_eq!(
            page.update(Message::Colors(nord), &config, Lang::En),
            Some(Write::Str(&["term", "colors"], "nord".into()))
        );
        // A slider writes once, when released.
        assert_eq!(
            page.update(Message::Drag(Slider::Columns, 120.4), &config, Lang::En),
            None
        );
        assert_eq!(
            page.update(Message::Release, &config, Lang::En),
            Some(Write::Int(&["term", "columns"], 120))
        );
        assert_eq!(page.update(Message::Release, &config, Lang::En), None);
        page.update(Message::Drag(Slider::Opacity, 0.854), &config, Lang::En);
        assert_eq!(
            page.update(Message::Release, &config, Lang::En),
            Some(Write::Float(&["term", "opacity"], f64::from(85.0f32 / 100.0)))
        );
    }

    #[test]
    fn every_scheme_can_be_chosen() {
        let config = Config::default();
        for id in config.term_scheme_ids() {
            let (_, loaded) = apply("version = 1\n", Write::Str(&["term", "colors"], id.clone()));
            assert_eq!(loaded.term.colors, id);
            assert!(loaded.find_term_scheme(&id).is_some(), "{id}");
        }
    }

    #[test]
    fn own_scheme_new_edit_delete() {
        let mut page = TermPage::default();
        let (text, config) = apply(
            "version = 1\n[term]\ncolors = \"nord\"\n",
            Write::Bool(&["term", "autostart"], true),
        );
        // New: a copy of Nord, chosen.
        let w = page.update(Message::NewScheme, &config, Lang::Pl).expect("write");
        let (text, config) = apply(&text, w);
        assert_eq!(config.term.colors, "custom-1");
        let mine = config.term_scheme();
        assert_eq!(mine.name, "Nord (kopia)");
        assert_eq!(
            mine.palette,
            config.find_term_scheme("nord").expect("built in").palette
        );
        // A color: nothing until it is one, then the scheme changes.
        assert_eq!(
            page.update(
                Message::SchemeColor(Slot::Ansi(1), "#ff00".into()),
                &config,
                Lang::Pl
            ),
            None
        );
        let w = page
            .update(
                Message::SchemeColor(Slot::Ansi(1), "ff0000".into()),
                &config,
                Lang::Pl,
            )
            .expect("write");
        let (text, config) = apply(&text, w);
        assert_eq!(config.term_scheme().palette[1], Color::rgb(255, 0, 0));
        let w = page
            .update(Message::SchemeName("Mój".into()), &config, Lang::Pl)
            .expect("write");
        let (text, config) = apply(&text, w);
        assert_eq!(config.term_scheme().name, "Mój");
        // Another new one gets the next id.
        assert_eq!(new_id(&config), "custom-2");
        // Delete: back to the default scheme, no table left.
        let w = page
            .update(Message::DeleteScheme, &config, Lang::Pl)
            .expect("write");
        let (text, config) = apply(&text, w);
        assert_eq!(config.term.colors, "standard");
        assert!(!text.contains("schemes"), "{text}");
        // A built-in scheme cannot be deleted or edited.
        assert_eq!(page.update(Message::DeleteScheme, &config, Lang::Pl), None);
        assert_eq!(
            page.update(Message::SchemeName("x".into()), &config, Lang::Pl),
            None
        );
    }
}

#[cfg(test)]
mod quake_key_tests {
    use super::*;

    #[test]
    fn keys_are_shown_readably_and_load_back() {
        assert_eq!(KeyChoice("W-grave".into()).to_string(), "Super+`");
        assert_eq!(KeyChoice("C-A-t".into()).to_string(), "Ctrl+Alt+T");
        assert_eq!(KeyChoice("F12".into()).to_string(), "F12");
        for k in QUAKE_KEYS {
            let text = format!("[term.quake]\nkey = \"{k}\"\n");
            assert!(jantar_config::parse(&text).is_ok(), "{k}");
        }
    }
}
