//! The wallpaper page's gradient part (`[wallpaper.gradient]`): ready-made gradients, the
//! list of colors, the shape and the direction.

use std::fmt;

use iced::widget::{Space, button, column, container, pick_list, row, slider, text, text_input};
use iced::{Background, Border, Element, Length as ILength, Theme, gradient};
use jantar_config::{Color, GRADIENT_PRESETS, Gradient, GradientKind, Lang, MAX_GRADIENT_COLORS};

use crate::panel_page::Write;
use crate::tr::{Msg, tr};

const COLORS: &[&str] = &["wallpaper", "gradient", "colors"];
const KIND: &[&str] = &["wallpaper", "gradient", "kind"];
const ANGLE: &[&str] = &["wallpaper", "gradient", "angle"];

#[derive(Debug, Clone)]
pub enum Message {
    Preset(usize),
    ColorText(usize, String),
    Remove(usize),
    Add,
    Reverse,
    Kind(KindChoice),
    AngleDrag(f32),
    AngleRelease,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KindChoice {
    kind: GradientKind,
    label: &'static str,
}

impl fmt::Display for KindChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label)
    }
}

#[derive(Default)]
pub struct GradientEditor {
    /// The color fields as typed (an invalid one is kept here, not written).
    texts: Vec<String>,
    angle: Option<f32>,
}

impl GradientEditor {
    pub fn new(g: &Gradient) -> Self {
        let mut e = Self::default();
        e.show(g.colors.as_slice());
        e
    }

    fn show(&mut self, colors: &[Color]) {
        self.texts = colors.iter().map(Color::to_string).collect();
    }

    /// The write a message makes, if any. `g` is the gradient as saved.
    pub fn update(&mut self, message: Message, g: &Gradient) -> Option<Write> {
        let saved = g.colors.as_slice();
        let colors_write = |e: &mut Self, colors: Vec<Color>| {
            e.show(&colors);
            Write::List(COLORS, colors.iter().map(Color::to_string).collect())
        };
        match message {
            Message::Preset(i) => {
                let (hex, angle) = GRADIENT_PRESETS.get(i)?;
                let colors = hex
                    .iter()
                    .filter_map(|h| Color::try_from((*h).to_string()).ok())
                    .collect();
                let colors = colors_write(self, colors);
                Some(Write::Batch(vec![colors, Write::Int(ANGLE, i64::from(*angle))]))
            }
            Message::ColorText(i, s) => {
                let parsed = Color::try_from(s.trim().to_string()).ok();
                if let Some(t) = self.texts.get_mut(i) {
                    *t = s;
                }
                let c = parsed?;
                let mut colors = saved.to_vec();
                *colors.get_mut(i)? = c;
                Some(Write::List(COLORS, colors.iter().map(Color::to_string).collect()))
            }
            Message::Remove(i) => {
                if saved.len() <= 2 || i >= saved.len() {
                    return None;
                }
                let mut colors = saved.to_vec();
                colors.remove(i);
                Some(colors_write(self, colors))
            }
            Message::Add => {
                if saved.len() >= MAX_GRADIENT_COLORS {
                    return None;
                }
                let mut colors = saved.to_vec();
                colors.extend(saved.last().copied());
                Some(colors_write(self, colors))
            }
            Message::Reverse => Some(colors_write(self, saved.iter().rev().copied().collect())),
            Message::Kind(k) => Some(Write::Str(KIND, k.kind.as_str().into())),
            Message::AngleDrag(v) => {
                self.angle = Some(v);
                None
            }
            Message::AngleRelease => {
                let v = self.angle.take()?;
                Some(Write::Int(ANGLE, (v.round() as i64).rem_euclid(360)))
            }
        }
    }

    pub fn view<'a>(&'a self, g: &'a Gradient, lang: Lang) -> Element<'a, Message> {
        let t = |m| tr(lang, m);
        let labeled = |label: &'a str, content: Element<'a, Message>| -> Element<'a, Message> {
            row![text(label).width(170), content]
                .spacing(12)
                .align_y(iced::Center)
                .into()
        };

        let presets = GRADIENT_PRESETS
            .iter()
            .enumerate()
            .fold(row![].spacing(6), |r, (i, (hex, angle))| {
                let colors: Vec<Color> = hex
                    .iter()
                    .filter_map(|h| Color::try_from((*h).to_string()).ok())
                    .collect();
                let current = colors == g.colors.as_slice();
                r.push(preview(&colors, *angle, current, Message::Preset(i)))
            })
            .wrap();

        let saved = g.colors.as_slice();
        let mut list = column![].spacing(6);
        for (i, typed) in self.texts.iter().enumerate() {
            let c = saved.get(i).copied().unwrap_or(Color::rgb(0, 0, 0));
            let mut line = row![
                chip(c),
                text_input("#rrggbb", typed)
                    .on_input(move |s| Message::ColorText(i, s))
                    .width(110),
            ]
            .spacing(8)
            .align_y(iced::Center);
            if saved.len() > 2 {
                line = line.push(button(text("−")).on_press(Message::Remove(i)).style(button::text));
            }
            list = list.push(line);
        }
        let mut actions = row![].spacing(8);
        if saved.len() < MAX_GRADIENT_COLORS {
            actions = actions.push(button(text(t(Msg::GradientAdd))).on_press(Message::Add));
        }
        actions = actions.push(button(text(t(Msg::GradientReverse))).on_press(Message::Reverse));
        list = list.push(actions);

        let kinds = [
            KindChoice {
                kind: GradientKind::Linear,
                label: t(Msg::GradientLinear),
            },
            KindChoice {
                kind: GradientKind::Radial,
                label: t(Msg::GradientRadial),
            },
        ];
        let kind = kinds.iter().copied().find(|k| k.kind == g.kind);

        let mut page = column![
            labeled(t(Msg::GradientPresets), presets.into()),
            labeled(t(Msg::GradientColors), list.into()),
            labeled(t(Msg::GradientKind), pick_list(kinds, kind, Message::Kind).into()),
        ]
        .spacing(14);
        if g.kind == GradientKind::Linear {
            let v = self.angle.unwrap_or(g.angle.get() as f32);
            page = page.push(labeled(
                t(Msg::GradientAngle),
                row![
                    slider(0.0_f32..=355.0, v, Message::AngleDrag)
                        .step(5.0_f32)
                        .on_release(Message::AngleRelease)
                        .width(220),
                    text(format!("{v:.0}°")),
                ]
                .spacing(12)
                .align_y(iced::Center)
                .into(),
            ));
        }
        page.push(text(t(Msg::GradientHelp)).size(12).style(text::secondary))
            .into()
    }
}

fn icolor(c: Color) -> iced::Color {
    iced::Color::from_rgb8(c.r, c.g, c.b)
}

/// A small gradient to click; `current` gets
/// an accent border.
fn preview<'a>(colors: &[Color], angle: u32, current: bool, on: Message) -> Element<'a, Message> {
    let last = colors.len().saturating_sub(1).max(1) as f32;
    let linear = colors.iter().enumerate().fold(
        gradient::Linear::new(iced::Degrees(angle as f32)),
        |l, (i, &c)| l.add_stop(i as f32 / last, icolor(c)),
    );
    let background = Background::Gradient(linear.into());
    let border = move |theme: &Theme| Border {
        color: if current {
            theme.palette().text
        } else {
            theme.palette().text.scale_alpha(0.25)
        },
        width: if current { 2.0 } else { 1.0 },
        radius: 4.0.into(),
    };
    button(
        Space::new()
            .width(ILength::Fixed(48.0))
            .height(ILength::Fixed(30.0)),
    )
    .padding(0)
    .on_press(on)
    .style(move |theme: &Theme, _| button::Style {
        background: Some(background),
        border: border(theme),
        ..button::Style::default()
    })
    .into()
}

/// A square of one color, next to its field.
fn chip<'a>(c: Color) -> Element<'a, Message> {
    container(Space::new())
        .width(22)
        .height(22)
        .style(move |theme: &Theme| container::Style {
            background: Some(Background::Color(icolor(c))),
            border: Border {
                color: theme.palette().text.scale_alpha(0.25),
                width: 1.0,
                radius: 4.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colors(w: &Write) -> Vec<String> {
        match w {
            Write::List(_, v) => v.clone(),
            Write::Batch(list) => list
                .iter()
                .find_map(|w| Some(colors(w)).filter(|c| !c.is_empty()))
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    #[test]
    fn edits_write_the_whole_list() {
        let g = Gradient::default();
        let mut e = GradientEditor::new(&g);
        let n = g.colors.as_slice().len();
        let add = e.update(Message::Add, &g).map(|w| colors(&w)).unwrap_or_default();
        assert_eq!(add.len(), n + 1);
        let rev = e
            .update(Message::Reverse, &g)
            .map(|w| colors(&w))
            .unwrap_or_default();
        assert_eq!(
            rev.first(),
            g.colors.as_slice().last().map(Color::to_string).as_ref()
        );
        // A half-typed color stays in the field and writes nothing.
        assert!(e.update(Message::ColorText(0, "#12".into()), &g).is_none());
        assert_eq!(e.texts[0], "#12");
        let set = e
            .update(Message::ColorText(0, "#123456".into()), &g)
            .map(|w| colors(&w))
            .unwrap_or_default();
        assert_eq!(set[0], "#123456");
    }

    #[test]
    fn two_colors_stay() {
        let g = Gradient {
            colors: jantar_config::GradientColors::try_from(vec![Color::rgb(0, 0, 0), Color::rgb(9, 9, 9)])
                .unwrap_or_else(|_| Gradient::default().colors),
            ..Gradient::default()
        };
        let mut e = GradientEditor::new(&g);
        assert!(e.update(Message::Remove(0), &g).is_none());
    }

    #[test]
    fn a_preset_sets_colors_and_angle() {
        let g = Gradient::default();
        let mut e = GradientEditor::new(&g);
        let w = e.update(Message::Preset(1), &g);
        assert!(matches!(&w, Some(Write::Batch(list)) if list.len() == 2));
        assert_eq!(e.texts.len(), GRADIENT_PRESETS[1].0.len());
    }
}
