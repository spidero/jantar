//! The "Displays" page (stage 11 prototype): the monitor layout drawn to scale and the
//! details of the selected monitor. Read only for now; changing the layout comes in 11.2.

use iced::widget::{Space, button, column, container, row, rule, stack, text};
use iced::{Background, Border, Color as IColor, Element, Length, Padding, Task, Theme};
use jantar_config::Lang;
use jantar_displays::{Display, Displays, Mode, Transform};

use crate::tr::{Msg, tr};

/// Size of the layout preview (logical px).
const AREA: (f32, f32) = (560.0, 220.0);
/// Gap between monitors in the preview, so neighbours stay apart.
const GAP: f32 = 4.0;

#[derive(Default)]
pub struct DisplaysPage {
    state: State,
    selected: usize,
}

#[derive(Default)]
enum State {
    #[default]
    NotLoaded,
    Loading,
    Ready(Vec<Display>),
    Failed(String),
}

#[derive(Debug, Clone)]
pub enum Message {
    Loaded(Result<Vec<Display>, String>),
    Select(usize),
    Reload,
}

impl DisplaysPage {
    /// Read the monitors unless that was done already.
    pub fn ensure_loaded(&mut self) -> Task<Message> {
        match self.state {
            State::NotLoaded => self.load(),
            _ => Task::none(),
        }
    }

    fn load(&mut self) -> Task<Message> {
        if matches!(self.state, State::Loading) {
            return Task::none();
        }
        self.state = State::Loading;
        // A short-lived connection of our own; the read takes a few roundtrips.
        Task::perform(
            async { Displays::connect().map(|d| d.list()).map_err(|e| e.to_string()) },
            Message::Loaded,
        )
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Loaded(Ok(mut list)) => {
                // Left to right, then top to bottom, as they stand.
                list.sort_by_key(|d| (!d.enabled, d.position.0, d.position.1));
                self.selected = self.selected.min(list.len().saturating_sub(1));
                self.state = State::Ready(list);
            }
            Message::Loaded(Err(e)) => self.state = State::Failed(e),
            Message::Select(i) => self.selected = i,
            Message::Reload => return self.load(),
        }
        Task::none()
    }

    pub fn view(&self, lang: Lang) -> Element<'_, Message> {
        let t = |m| tr(lang, m);
        let body: Element<'_, Message> = match &self.state {
            State::NotLoaded | State::Loading => text(t(Msg::Reading)).into(),
            State::Failed(e) => text(format!("{}: {e}", t(Msg::NoDisplays)))
                .style(text::danger)
                .into(),
            State::Ready(list) if list.is_empty() => text(t(Msg::NoDisplays)).into(),
            State::Ready(list) => column![
                self.layout(list),
                rule::horizontal(1),
                details(&list[self.selected], lang),
            ]
            .spacing(16)
            .into(),
        };
        column![
            row![
                text(t(Msg::Displays)).size(22),
                Space::new().width(Length::Fill),
                button(text(t(Msg::Reload))).on_press(Message::Reload),
            ]
            .align_y(iced::Center),
            rule::horizontal(1),
            body,
            text(t(Msg::ReadOnly)).size(13).style(text::secondary),
        ]
        .spacing(16)
        .into()
    }

    /// The enabled monitors as rectangles, scaled to fit the preview area.
    fn layout<'a>(&self, list: &'a [Display]) -> Element<'a, Message> {
        let boxes: Vec<(usize, (f32, f32, f32, f32))> = list
            .iter()
            .enumerate()
            .filter_map(|(i, d)| {
                let (w, h) = d.logical_size()?;
                Some((i, (d.position.0 as f32, d.position.1 as f32, w as f32, h as f32)))
            })
            .collect();
        let Some(fit) = Fit::new(boxes.iter().map(|(_, r)| *r)) else {
            return text("").into();
        };
        let layers = boxes.into_iter().map(|(i, r)| {
            let (x, y, w, h) = fit.apply(r);
            let d = &list[i];
            let selected = i == self.selected;
            let label = column![
                text(d.name.clone()).size(14),
                text(d.current_mode.map(|m| m.label()).unwrap_or_default()).size(12),
            ]
            .align_x(iced::Center);
            let monitor = button(container(label).center(Length::Fill))
                .width(w)
                .height(h)
                .on_press(Message::Select(i))
                .style(move |theme: &Theme, status| monitor_style(theme, status, selected));
            container(monitor)
                .padding(Padding {
                    top: y,
                    left: x,
                    ..Padding::ZERO
                })
                .into()
        });
        container(stack(layers).width(AREA.0).height(AREA.1))
            .center_x(Length::Fill)
            .into()
    }
}

/// Maps the global layout into the preview area: one scale, centred.
struct Fit {
    origin: (f32, f32),
    scale: f32,
    offset: (f32, f32),
}

impl Fit {
    fn new(rects: impl Iterator<Item = (f32, f32, f32, f32)>) -> Option<Self> {
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        let mut any = false;
        for (x, y, w, h) in rects {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + w), y1.max(y + h));
            any = true;
        }
        if !any || x1 <= x0 || y1 <= y0 {
            return None;
        }
        let scale = (AREA.0 / (x1 - x0)).min(AREA.1 / (y1 - y0));
        let offset = (
            (AREA.0 - (x1 - x0) * scale) / 2.0,
            (AREA.1 - (y1 - y0) * scale) / 2.0,
        );
        Some(Self {
            origin: (x0, y0),
            scale,
            offset,
        })
    }

    /// Preview rectangle of a global one, shrunk by half the gap on each side.
    fn apply(&self, (x, y, w, h): (f32, f32, f32, f32)) -> (f32, f32, f32, f32) {
        let px = |v: f32, o: f32, off: f32| (v - o) * self.scale + off;
        (
            px(x, self.origin.0, self.offset.0) + GAP / 2.0,
            px(y, self.origin.1, self.offset.1) + GAP / 2.0,
            (w * self.scale - GAP).max(1.0),
            (h * self.scale - GAP).max(1.0),
        )
    }
}

fn monitor_style(theme: &Theme, status: button::Status, selected: bool) -> button::Style {
    let p = theme.palette();
    let border = match status {
        _ if selected => p.primary,
        button::Status::Hovered => p.primary.scale_alpha(0.6),
        _ => IColor::from_rgba8(255, 255, 255, 0.25),
    };
    button::Style {
        background: Some(Background::Color(if selected {
            p.primary.scale_alpha(0.25)
        } else {
            IColor::from_rgba8(255, 255, 255, 0.06)
        })),
        text_color: p.text,
        border: Border {
            color: border,
            width: if selected { 2.0 } else { 1.0 },
            radius: 4.0.into(),
        },
        ..button::Style::default()
    }
}

fn details(d: &Display, lang: Lang) -> Element<'_, Message> {
    let t = |m| tr(lang, m);
    let line = |label: Msg, value: String| row![text(t(label)).width(170), text(value)].spacing(12);
    let name = [d.make.as_str(), d.model.as_str()]
        .iter()
        .filter(|s| !s.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    let mut col = column![
        text(format!(
            "{} — {}",
            d.name,
            if name.is_empty() { &d.description } else { &name }
        ))
        .size(16),
        line(Msg::DisplayOn, yes_no(d.enabled, lang).into()),
        line(
            Msg::Resolution,
            d.current_mode.map(|m| m.label()).unwrap_or_else(|| "—".into())
        ),
        line(Msg::Scale, format!("{} %", (d.scale * 100.0).round())),
        line(Msg::Rotation, rotation(d.transform).into()),
        line(Msg::Position, format!("{}, {}", d.position.0, d.position.1)),
    ]
    .spacing(8);
    if d.physical_mm.0 > 0 && d.physical_mm.1 > 0 {
        let inches = f64::from(d.physical_mm.0).hypot(f64::from(d.physical_mm.1)) / 25.4;
        col = col.push(line(
            Msg::PhysicalSize,
            format!("{} × {} mm ({inches:.1}\")", d.physical_mm.0, d.physical_mm.1),
        ));
    }
    if !d.serial.is_empty() {
        col = col.push(line(Msg::Serial, d.serial.clone()));
    }
    col.push(line(Msg::Modes, modes(&d.modes).join("  "))).into()
}

/// Mode labels without repeats (the protocol lists variants that look the same).
fn modes(modes: &[Mode]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in modes {
        let label = m.label();
        if !out.contains(&label) {
            out.push(label);
        }
    }
    out
}

fn rotation(t: Transform) -> &'static str {
    match t {
        Transform::Normal => "0°",
        Transform::_90 => "90°",
        Transform::_180 => "180°",
        Transform::_270 => "270°",
        Transform::Flipped => "0° ⇋",
        Transform::Flipped90 => "90° ⇋",
        Transform::Flipped180 => "180° ⇋",
        Transform::Flipped270 => "270° ⇋",
        _ => "?",
    }
}

fn yes_no(v: bool, lang: Lang) -> &'static str {
    match (v, lang) {
        (true, Lang::Pl) => "tak",
        (false, Lang::Pl) => "nie",
        (true, Lang::En) => "yes",
        (false, Lang::En) => "no",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_monitors_side_by_side_fill_the_width() {
        let rects = [(0.0, 0.0, 1920.0, 1080.0), (1920.0, 0.0, 1920.0, 1080.0)];
        let fit = Fit::new(rects.into_iter()).expect("fit");
        let (x, y, w, h) = fit.apply(rects[1]);
        // 3840 wide -> 560: scale 0.1458; height 157.5, centred vertically.
        assert!((x - (280.0 + GAP / 2.0)).abs() < 0.01, "{x}");
        assert!((w - (280.0 - GAP)).abs() < 0.01, "{w}");
        assert!((y - ((AREA.1 - 157.5) / 2.0 + GAP / 2.0)).abs() < 0.01, "{y}");
        assert!((h - (157.5 - GAP)).abs() < 0.01, "{h}");
        assert!(Fit::new(std::iter::empty()).is_none());
    }

    #[test]
    fn repeated_modes_are_listed_once() {
        let m = |w, refresh| Mode {
            width: w,
            height: 1080,
            refresh,
            preferred: false,
        };
        assert_eq!(
            modes(&[m(1920, 60_000), m(1920, 60_000), m(1920, 59_940), m(1680, 60_000)]),
            vec!["1920x1080@60", "1920x1080@59.94", "1680x1080@60"]
        );
    }
}
