//! The "Displays" page (stage 11): the monitor layout drawn to scale, monitors moved by
//! dragging, "Apply" changes the layout at once and saves it in `jantar.toml`
//! (`[[display]]`), from where the shell restores it at login and when a monitor is
//! plugged in. Resolution, scale and rotation are shown, changed in a later step.

use iced::widget::{Space, button, column, container, mouse_area, row, rule, stack, text};
use iced::{Background, Border, Color as IColor, Element, Length, Padding, Point, Task, Theme};
use jantar_config::{DisplayLayout, Lang};
use jantar_displays::{Display, Displays, Mode, Outcome, Setting, Transform, layout};

use crate::tr::{Msg, tr};

/// Size of the layout preview (logical px).
const AREA: (f32, f32) = (560.0, 220.0);
/// Gap between monitors in the preview, so neighbours stay apart.
const GAP: f32 = 4.0;

#[derive(Default)]
pub struct DisplaysPage {
    state: State,
    /// Connector name of the selected monitor.
    selected: String,
    /// Edited top-left corners, parallel to the list (equal to it when nothing changed).
    positions: Vec<(i32, i32)>,
    /// Cursor in the preview (from the preview's mouse area).
    cursor: Point,
    drag: Option<Drag>,
    busy: bool,
    note: Option<Note>,
    /// The layout being applied, saved when the compositor accepts it.
    pending_save: Option<Vec<DisplayLayout>>,
    /// A layout applied successfully, waiting for the app to save it.
    to_save: Option<Vec<DisplayLayout>>,
}

#[derive(Default)]
enum State {
    #[default]
    NotLoaded,
    Loading,
    Ready(Vec<Display>),
    Failed(String),
}

/// A monitor being dragged in the preview.
struct Drag {
    index: usize,
    /// Cursor offset from the monitor's top-left corner in the preview.
    grab: (f32, f32),
    /// The preview mapping frozen at the start, so the picture does not jump around.
    fit: Fit,
}

enum Note {
    Applied,
    Error(String),
}

#[derive(Debug, Clone)]
pub enum Message {
    Loaded(Result<Vec<Display>, String>),
    Reload,
    Moved(Point),
    Grab(usize),
    Drop,
    Apply,
    Applied(Result<Outcome, String>),
    Revert,
}

impl DisplaysPage {
    /// Read the monitors unless that was done already.
    pub fn ensure_loaded(&mut self) -> Task<Message> {
        match self.state {
            State::NotLoaded => self.load(),
            _ => Task::none(),
        }
    }

    /// The layout to write to `jantar.toml` after a successful "Apply", once.
    pub fn take_save(&mut self) -> Option<Vec<DisplayLayout>> {
        self.to_save.take()
    }

    fn load(&mut self) -> Task<Message> {
        if matches!(self.state, State::Loading) {
            return Task::none();
        }
        self.state = State::Loading;
        // A short-lived connection of our own; the read takes a few roundtrips (blocking,
        // on one of the executor's threads).
        Task::perform(
            async { Displays::connect().map(|d| d.list()).map_err(|e| e.to_string()) },
            Message::Loaded,
        )
    }

    fn list(&self) -> &[Display] {
        match &self.state {
            State::Ready(list) => list,
            _ => &[],
        }
    }

    /// Enabled monitors with their edited corners: (index, global rectangle).
    fn rects(&self) -> Vec<(usize, layout::Rect)> {
        self.list()
            .iter()
            .zip(&self.positions)
            .enumerate()
            .filter_map(|(i, (d, &(x, y)))| {
                let (w, h) = d.logical_size()?;
                Some((i, (x, y, w, h)))
            })
            .collect()
    }

    fn changed(&self) -> bool {
        self.list()
            .iter()
            .zip(&self.positions)
            .any(|(d, p)| d.enabled && d.position != *p)
    }

    pub fn update(&mut self, message: Message, saved: &[DisplayLayout]) -> Task<Message> {
        match message {
            Message::Loaded(Ok(mut list)) => {
                // Left to right, then top to bottom, as they stand.
                list.sort_by_key(|d| (!d.enabled, d.position.0, d.position.1));
                if !list.iter().any(|d| d.name == self.selected) {
                    self.selected = list.first().map(|d| d.name.clone()).unwrap_or_default();
                }
                self.positions = list.iter().map(|d| d.position).collect();
                self.drag = None;
                self.state = State::Ready(list);
            }
            Message::Loaded(Err(e)) => self.state = State::Failed(e),
            Message::Reload => {
                self.note = None;
                return self.load();
            }
            Message::Moved(p) => self.cursor = p,
            Message::Grab(index) => {
                let rects = self.rects();
                if let (Some(fit), Some((_, r))) = (Fit::new(&rects), rects.iter().find(|(i, _)| *i == index))
                {
                    let (x, y, ..) = fit.apply(*r);
                    self.drag = Some(Drag {
                        index,
                        grab: (self.cursor.x - x, self.cursor.y - y),
                        fit,
                    });
                }
                if let Some(d) = self.list().get(index) {
                    self.selected = d.name.clone();
                }
            }
            Message::Drop => {
                let Some(drag) = self.drag.take() else {
                    return Task::none();
                };
                let rects = self.rects();
                let Some(moved) = rects.iter().position(|(i, _)| *i == drag.index) else {
                    return Task::none();
                };
                let to = drag
                    .fit
                    .to_global((self.cursor.x - drag.grab.0, self.cursor.y - drag.grab.1));
                let only: Vec<layout::Rect> = rects.iter().map(|(_, r)| *r).collect();
                for ((i, _), p) in rects.iter().zip(layout::snap(&only, moved, to)) {
                    self.positions[*i] = p;
                }
                self.note = None;
            }
            Message::Revert => {
                self.positions = self.list().iter().map(|d| d.position).collect();
                self.note = None;
            }
            Message::Apply => {
                if self.busy || !self.changed() {
                    return Task::none();
                }
                self.busy = true;
                let settings: Vec<Setting> = self
                    .list()
                    .iter()
                    .zip(&self.positions)
                    .map(|(d, &p)| Setting {
                        position: Some(p),
                        ..Setting::current(d)
                    })
                    .collect();
                let saved = merged_layout(saved, self.list(), &self.positions);
                self.to_save = None;
                self.pending_save = Some(saved);
                return Task::perform(
                    async move {
                        let mut displays = Displays::connect().map_err(|e| e.to_string())?;
                        displays.configure(&settings, true).map_err(|e| e.to_string())
                    },
                    Message::Applied,
                );
            }
            Message::Applied(result) => {
                self.busy = false;
                let pending = self.pending_save.take();
                match result {
                    Ok(Outcome::Succeeded) => {
                        self.to_save = pending;
                        self.note = Some(Note::Applied);
                    }
                    Ok(other) => self.note = Some(Note::Error(format!("{other:?}"))),
                    Err(e) => self.note = Some(Note::Error(e)),
                }
                return self.load();
            }
        }
        Task::none()
    }

    pub fn view(&self, lang: Lang) -> Element<'_, Message> {
        let t = |m| tr(lang, m);
        let body: Element<'_, Message> = match &self.state {
            State::NotLoaded | State::Loading if self.positions.is_empty() => text(t(Msg::Reading)).into(),
            State::Failed(e) => text(format!("{}: {e}", t(Msg::NoDisplays)))
                .style(text::danger)
                .into(),
            State::Ready(list) if list.is_empty() => text(t(Msg::NoOutputs)).into(),
            _ => {
                let list = self.list();
                let selected = list.iter().find(|d| d.name == self.selected).or(list.first());
                let changed = self.changed();
                let note = match &self.note {
                    Some(Note::Applied) => text(t(Msg::LayoutSaved)).style(text::success),
                    Some(Note::Error(e)) => {
                        text(format!("{}: {e}", t(Msg::LayoutFailed))).style(text::danger)
                    }
                    None if changed => text(t(Msg::LayoutChanged)),
                    None => text(t(Msg::DragHint)).style(text::secondary),
                };
                let actions = row![
                    note.size(13).width(Length::Fill),
                    button(text(t(Msg::Revert)))
                        .on_press_maybe((changed && !self.busy).then_some(Message::Revert)),
                    button(text(t(Msg::Apply)))
                        .on_press_maybe((changed && !self.busy).then_some(Message::Apply)),
                ]
                .spacing(8)
                .align_y(iced::Center);
                let mut col = column![self.preview(), actions].spacing(16);
                if let Some(d) = selected {
                    col = col.push(rule::horizontal(1)).push(details(d, lang));
                }
                col.into()
            }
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
        ]
        .spacing(16)
        .into()
    }

    /// The enabled monitors as rectangles, scaled to fit the preview area; drag to move.
    fn preview(&self) -> Element<'_, Message> {
        let rects = self.rects();
        let fit = match &self.drag {
            Some(d) => Some(d.fit.clone()),
            None => Fit::new(&rects),
        };
        let Some(fit) = fit else {
            return text("").into();
        };
        let list = self.list();
        // The dragged monitor is drawn last, on top, under the cursor.
        let mut order: Vec<&(usize, layout::Rect)> = rects.iter().collect();
        order.sort_by_key(|(i, _)| self.drag.as_ref().is_some_and(|d| d.index == *i));
        let layers = order.into_iter().map(|&(i, r)| {
            let (mut x, mut y, w, h) = fit.apply(r);
            if let Some(d) = self.drag.as_ref().filter(|d| d.index == i) {
                x = self.cursor.x - d.grab.0;
                y = self.cursor.y - d.grab.1;
            }
            let d = &list[i];
            let selected = d.name == self.selected;
            let label = column![
                text(d.name.clone()).size(14),
                text(d.current_mode.map(|m| m.label()).unwrap_or_default()).size(12),
            ]
            .align_x(iced::Center);
            let monitor = container(label)
                .center(Length::Fill)
                .width(w)
                .height(h)
                .style(move |theme: &Theme| monitor_style(theme, selected));
            container(
                mouse_area(monitor)
                    .on_press(Message::Grab(i))
                    .interaction(iced::mouse::Interaction::Grab),
            )
            .padding(Padding {
                top: y.max(0.0),
                left: x.max(0.0),
                ..Padding::ZERO
            })
            .into()
        });
        let area = mouse_area(stack(layers).width(AREA.0).height(AREA.1))
            .on_move(Message::Moved)
            .on_release(Message::Drop)
            .on_exit(Message::Drop);
        container(area).center_x(Length::Fill).into()
    }
}

/// The saved layout after applying `positions` to the monitors in `list`: their entries
/// replaced, entries of monitors not connected now kept (another desk, another day).
fn merged_layout(saved: &[DisplayLayout], list: &[Display], positions: &[(i32, i32)]) -> Vec<DisplayLayout> {
    let mut out: Vec<DisplayLayout> = saved
        .iter()
        .filter(|s| {
            !list
                .iter()
                .any(|d| s.matches(&d.name, &d.make, &d.model, &d.serial))
        })
        .cloned()
        .collect();
    for (d, p) in list.iter().zip(positions).filter(|(d, _)| d.enabled) {
        let identified = !(d.make.is_empty() && d.model.is_empty() && d.serial.is_empty());
        out.push(DisplayLayout {
            make: d.make.clone(),
            model: d.model.clone(),
            serial: d.serial.clone(),
            name: if identified { String::new() } else { d.name.clone() },
            position: [p.0, p.1],
        });
    }
    out
}

/// Maps the global layout into the preview area: one scale, centred.
#[derive(Clone)]
struct Fit {
    origin: (f32, f32),
    scale: f32,
    offset: (f32, f32),
}

impl Fit {
    fn new(rects: &[(usize, layout::Rect)]) -> Option<Self> {
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        let mut any = false;
        for &(_, (x, y, w, h)) in rects {
            let (x, y, w, h) = (x as f32, y as f32, w as f32, h as f32);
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

    /// Global position of a preview point (the inverse of [`Self::apply`] for corners).
    fn to_global(&self, (x, y): (f32, f32)) -> (i32, i32) {
        (
            ((x - GAP / 2.0 - self.offset.0) / self.scale + self.origin.0).round() as i32,
            ((y - GAP / 2.0 - self.offset.1) / self.scale + self.origin.1).round() as i32,
        )
    }

    /// Preview rectangle of a global one, shrunk by half the gap on each side.
    fn apply(&self, (x, y, w, h): layout::Rect) -> (f32, f32, f32, f32) {
        let (x, y, w, h) = (x as f32, y as f32, w as f32, h as f32);
        let px = |v: f32, o: f32, off: f32| (v - o) * self.scale + off;
        (
            px(x, self.origin.0, self.offset.0) + GAP / 2.0,
            px(y, self.origin.1, self.offset.1) + GAP / 2.0,
            (w * self.scale - GAP).max(1.0),
            (h * self.scale - GAP).max(1.0),
        )
    }
}

fn monitor_style(theme: &Theme, selected: bool) -> container::Style {
    let p = theme.palette();
    container::Style {
        background: Some(Background::Color(if selected {
            p.primary.scale_alpha(0.25)
        } else {
            IColor::from_rgba8(255, 255, 255, 0.06)
        })),
        text_color: Some(p.text),
        border: Border {
            color: if selected {
                p.primary
            } else {
                IColor::from_rgba8(255, 255, 255, 0.25)
            },
            width: if selected { 2.0 } else { 1.0 },
            radius: 4.0.into(),
        },
        ..container::Style::default()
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
        let rects = [(0, (0, 0, 1920, 1080)), (1, (1920, 0, 1920, 1080))];
        let fit = Fit::new(&rects).expect("fit");
        let (x, y, w, h) = fit.apply(rects[1].1);
        assert_eq!(fit.to_global((x, y)), (1920, 0));
        // 3840 wide -> 560: scale 0.1458; height 157.5, centred vertically.
        assert!((x - (280.0 + GAP / 2.0)).abs() < 0.01, "{x}");
        assert!((w - (280.0 - GAP)).abs() < 0.01, "{w}");
        assert!((y - ((AREA.1 - 157.5) / 2.0 + GAP / 2.0)).abs() < 0.01, "{y}");
        assert!((h - (157.5 - GAP)).abs() < 0.01, "{h}");
        assert!(Fit::new(&[]).is_none());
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
