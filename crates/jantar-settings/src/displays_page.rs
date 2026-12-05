//! The "Displays" page (stage 11): the monitor layout drawn to scale, monitors moved by
//! dragging; resolution, scale, rotation and on/off set per monitor. "Apply" changes the
//! monitors at once and saves them in `jantar.toml` (`[[display]]`), from where the shell
//! restores them at login and when a monitor is plugged in. A change of anything but the
//! place must be confirmed within [`CONFIRM_SECS`], otherwise it is undone (a mode the
//! monitor cannot show leaves the user with a black screen and no way to click).

use std::time::Duration;

use iced::widget::{
    Space, button, column, container, mouse_area, pick_list, row, rule, stack, text, toggler,
};
use iced::{Background, Border, Color as IColor, Element, Length, Padding, Point, Task, Theme};
use jantar_config::{DisplayLayout, Lang, parse_mode};
use jantar_displays::{Display, Displays, Mode, Outcome, Setting, layout, pending, saved};

use crate::tr::{Msg, tr};

/// Size of the layout preview (logical px).
const AREA: (f32, f32) = (560.0, 220.0);
/// Gap between monitors in the preview, so neighbours stay apart.
const GAP: f32 = 4.0;
/// Time to confirm a new mode, scale, rotation or on/off before it is undone.
pub const CONFIRM_SECS: u32 = 15;
/// Scales offered (the current one is added when it is not among them).
const SCALES: [f64; 7] = [1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];

#[derive(Default)]
pub struct DisplaysPage {
    state: State,
    /// The monitors as last read (kept while they are read again).
    displays: Vec<Display>,
    /// Connector name of the selected monitor.
    selected: String,
    /// Edited settings, parallel to the list (equal to it when nothing changed).
    edits: Vec<Setting>,
    /// Cursor in the preview (from the preview's mouse area).
    cursor: Point,
    drag: Option<Drag>,
    busy: bool,
    note: Option<Note>,
    /// The layout being applied, saved when the compositor accepts it (and, for more
    /// than a move, when the user keeps it).
    pending: Option<Pending>,
    /// Applied, waiting for "Keep" or the end of the countdown.
    confirm: Option<Confirm>,
    /// Tells the countdown ticks of one confirmation from those of an earlier one.
    confirm_id: u32,
    /// A layout applied successfully, waiting for the app to save it.
    to_save: Option<Vec<DisplayLayout>>,
    /// Connector name of the monitor saved as the main one (where the panel stands).
    primary: Option<String>,
}

#[derive(Default)]
enum State {
    #[default]
    NotLoaded,
    Loading,
    Ready,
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

struct Pending {
    save: Vec<DisplayLayout>,
    /// The monitors as they were, to go back to; None when only places change.
    previous: Option<Vec<Setting>>,
}

struct Confirm {
    seconds: u32,
    save: Vec<DisplayLayout>,
    previous: Vec<Setting>,
}

enum Note {
    Applied,
    Reverted,
    LastOn,
    Error(String),
}

/// A scale choice in the list ("125 %").
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale(f64);

impl std::fmt::Display for Scale {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} %", (self.0 * 100.0).round())
    }
}

/// A rotation choice in the list (clockwise degrees).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rotation(u16);

impl std::fmt::Display for Rotation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}°", self.0)
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Loaded(Result<Vec<Display>, String>),
    Reload,
    Moved(Point),
    Grab(usize),
    Drop,
    SetEnabled(bool),
    SetMode(String),
    SetScale(Scale),
    SetRotation(Rotation),
    SetPrimary(bool),
    Apply,
    Applied(Result<Outcome, String>),
    Tick(u32),
    Keep,
    Undo,
    Undone(Result<Outcome, String>),
    Revert,
}

fn configure(settings: Vec<Setting>, done: fn(Result<Outcome, String>) -> Message) -> Task<Message> {
    Task::perform(
        async move {
            let mut displays = Displays::connect().map_err(|e| e.to_string())?;
            displays.configure(&settings, true).map_err(|e| e.to_string())
        },
        done,
    )
}

fn tick(id: u32) -> Task<Message> {
    // Sleeps on one of the executor's threads; a second is coarse enough for a countdown.
    Task::perform(async { std::thread::sleep(Duration::from_secs(1)) }, move |()| {
        Message::Tick(id)
    })
}

impl DisplaysPage {
    /// Read the monitors unless that was done already.
    pub fn ensure_loaded(&mut self) -> Task<Message> {
        match self.state {
            State::NotLoaded => self.load(),
            _ => Task::none(),
        }
    }

    /// Writing the layout to `jantar.toml` failed: say so instead of "saved".
    pub fn save_failed(&mut self, error: String) {
        self.note = Some(Note::Error(error));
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
        &self.displays
    }

    fn selected_index(&self) -> Option<usize> {
        let list = self.list();
        list.iter()
            .position(|d| d.name == self.selected)
            .or((!list.is_empty()).then_some(0))
    }

    /// Enabled monitors with their edited settings: (index, global rectangle).
    fn rects(&self) -> Vec<(usize, layout::Rect)> {
        self.edits
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                let (w, h) = s.logical_size()?;
                let (x, y) = s.position?;
                Some((i, (x, y, w, h)))
            })
            .collect()
    }

    fn changed(&self) -> bool {
        self.list()
            .iter()
            .zip(&self.edits)
            .any(|(d, s)| saved::differs(d, s))
    }

    /// Whether the edits change more than where monitors stand.
    fn risky(&self) -> bool {
        self.list().iter().zip(&self.edits).any(|(d, s)| {
            let placed = Setting {
                position: Some(d.position),
                ..s.clone()
            };
            saved::differs(d, &placed)
        })
    }

    /// Put monitor `index` against its neighbours again after its size changed (no
    /// overlaps, no gap), the layout starting at (0, 0).
    fn replace(&mut self, index: usize) {
        let rects = self.rects();
        let Some(moved) = rects.iter().position(|(i, _)| *i == index) else {
            return;
        };
        let only: Vec<layout::Rect> = rects.iter().map(|(_, r)| *r).collect();
        let (x, y, ..) = only[moved];
        let corners = if only.len() > 1 {
            layout::snap(&only, moved, (x, y))
        } else {
            vec![(0, 0)]
        };
        for ((i, _), p) in rects.iter().zip(corners) {
            self.edits[*i].position = Some(p);
        }
    }

    pub fn update(&mut self, message: Message, saved: &[DisplayLayout]) -> Task<Message> {
        let task = self.handle(message, saved);
        if self.to_save.is_none() {
            self.primary = primary_of(self.list(), saved);
        }
        task
    }

    fn handle(&mut self, message: Message, saved: &[DisplayLayout]) -> Task<Message> {
        match message {
            Message::Loaded(Ok(mut list)) => {
                // Left to right, then top to bottom, as they stand.
                list.sort_by_key(|d| (!d.enabled, d.position.0, d.position.1));
                if !list.iter().any(|d| d.name == self.selected) {
                    self.selected = list.first().map(|d| d.name.clone()).unwrap_or_default();
                }
                self.edits = list.iter().map(Setting::current).collect();
                self.drag = None;
                self.displays = list;
                self.state = State::Ready;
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
                    self.edits[*i].position = Some(p);
                }
                self.note = None;
            }
            Message::SetEnabled(on) => {
                let Some(i) = self.selected_index() else {
                    return Task::none();
                };
                if !on && self.edits.iter().enumerate().all(|(j, s)| j == i || !s.enabled) {
                    self.note = Some(Note::LastOn);
                    return Task::none();
                }
                let d = &self.list()[i];
                let preferred = d.modes.iter().find(|m| m.preferred).or(d.modes.first());
                let fallback = preferred.map(|m| (m.width, m.height, m.refresh));
                // Turned on: to the right of the others, then snapped.
                let right = self.rects().iter().map(|(_, r)| r.0 + r.2).max().unwrap_or(0);
                let s = &mut self.edits[i];
                s.enabled = on;
                if on {
                    s.mode = s.mode.or(fallback);
                    s.position = Some((right, 0));
                }
                self.note = None;
                self.replace(i);
            }
            Message::SetMode(label) => {
                if let (Some(i), Some(mode)) = (self.selected_index(), parse_mode(&label)) {
                    self.edits[i].mode = Some(mode);
                    self.note = None;
                    self.replace(i);
                }
            }
            Message::SetScale(Scale(v)) => {
                if let Some(i) = self.selected_index() {
                    self.edits[i].scale = Some(v);
                    self.note = None;
                    self.replace(i);
                }
            }
            Message::SetRotation(Rotation(deg)) => {
                if let Some(i) = self.selected_index() {
                    self.edits[i].transform = Some(saved::transform(deg));
                    self.note = None;
                    self.replace(i);
                }
            }
            Message::SetPrimary(on) => {
                // Only where the panel stands: saved at once, nothing to apply.
                let main = self
                    .selected_index()
                    .filter(|_| on)
                    .map(|i| self.list()[i].name.clone());
                self.to_save = Some(with_primary(saved, self.list(), main.as_deref()));
                self.primary = main;
            }
            Message::Revert => {
                self.edits = self.list().iter().map(Setting::current).collect();
                self.note = None;
            }
            Message::Apply => {
                if self.busy || self.confirm.is_some() || !self.changed() {
                    return Task::none();
                }
                self.busy = true;
                let previous = self
                    .risky()
                    .then(|| self.list().iter().map(Setting::current).collect());
                self.pending = Some(Pending {
                    save: merged_layout(saved, self.list(), &self.edits),
                    previous,
                });
                self.to_save = None;
                pending::begin();
                return configure(self.edits.clone(), Message::Applied);
            }
            Message::Applied(result) => {
                self.busy = false;
                let pending = self.pending.take();
                match (result, pending) {
                    (
                        Ok(Outcome::Succeeded),
                        Some(Pending {
                            save,
                            previous: Some(previous),
                        }),
                    ) => {
                        self.confirm_id += 1;
                        self.confirm = Some(Confirm {
                            seconds: CONFIRM_SECS,
                            save,
                            previous,
                        });
                        self.note = None;
                        return Task::batch([self.load(), tick(self.confirm_id)]);
                    }
                    (Ok(Outcome::Succeeded), waiting) => {
                        pending::end();
                        self.to_save = waiting.map(|p| p.save);
                        self.note = Some(Note::Applied);
                    }
                    (Ok(other), _) => {
                        pending::end();
                        self.note = Some(Note::Error(format!("{other:?}")));
                    }
                    (Err(e), _) => {
                        pending::end();
                        self.note = Some(Note::Error(e));
                    }
                }
                return self.load();
            }
            Message::Tick(id) => {
                let Some(c) = self.confirm.as_mut().filter(|_| id == self.confirm_id) else {
                    return Task::none();
                };
                c.seconds = c.seconds.saturating_sub(1);
                if c.seconds == 0 {
                    return self.handle(Message::Undo, saved);
                }
                return tick(id);
            }
            Message::Keep => {
                if let Some(c) = self.confirm.take() {
                    pending::end();
                    self.to_save = Some(c.save);
                    self.note = Some(Note::Applied);
                }
            }
            Message::Undo => {
                if let Some(c) = self.confirm.take() {
                    self.busy = true;
                    return configure(c.previous, Message::Undone);
                }
            }
            Message::Undone(result) => {
                pending::end();
                self.busy = false;
                self.note = Some(match result {
                    Ok(Outcome::Succeeded) => Note::Reverted,
                    Ok(other) => Note::Error(format!("{other:?}")),
                    Err(e) => Note::Error(e),
                });
                return self.load();
            }
        }
        Task::none()
    }

    pub fn view(&self, lang: Lang) -> Element<'_, Message> {
        let t = |m| tr(lang, m);
        let body: Element<'_, Message> = match &self.state {
            State::NotLoaded | State::Loading if self.edits.is_empty() => text(t(Msg::Reading)).into(),
            State::Failed(e) => text(format!("{}: {e}", t(Msg::NoDisplays)))
                .style(text::danger)
                .into(),
            State::Ready if self.displays.is_empty() => text(t(Msg::NoOutputs)).into(),
            _ => {
                let changed = self.changed();
                let actions = if let Some(c) = &self.confirm {
                    row![
                        text(t(Msg::KeepAsk).replace("{}", &c.seconds.to_string()))
                            .size(13)
                            .width(Length::Fill),
                        button(text(t(Msg::Revert))).on_press(Message::Undo),
                        button(text(t(Msg::Keep))).on_press(Message::Keep),
                    ]
                } else {
                    let note = match &self.note {
                        Some(Note::Applied) => text(t(Msg::LayoutSaved)).style(text::success),
                        Some(Note::Reverted) => text(t(Msg::Reverted)),
                        Some(Note::LastOn) => text(t(Msg::LastOn)).style(text::danger),
                        Some(Note::Error(e)) => {
                            text(format!("{}: {e}", t(Msg::LayoutFailed))).style(text::danger)
                        }
                        None if changed => text(t(Msg::LayoutChanged)),
                        None => text(t(Msg::DragHint)).style(text::secondary),
                    };
                    row![
                        note.size(13).width(Length::Fill),
                        button(text(t(Msg::Revert)))
                            .on_press_maybe((changed && !self.busy).then_some(Message::Revert)),
                        button(text(t(Msg::Apply)))
                            .on_press_maybe((changed && !self.busy).then_some(Message::Apply)),
                    ]
                }
                .spacing(8)
                .align_y(iced::Center);
                let mut col = column![self.preview(), actions].spacing(16);
                if let Some(i) = self.selected_index() {
                    let locked = self.busy || self.confirm.is_some();
                    col = col.push(rule::horizontal(1)).push(details(
                        &self.list()[i],
                        &self.edits[i],
                        self.primary.as_deref() == Some(self.list()[i].name.as_str()),
                        locked,
                        lang,
                    ));
                }
                col.into()
            }
        };
        column![
            row![
                text(t(Msg::Displays)).size(22),
                Space::new().width(Length::Fill),
                button(text(t(Msg::Reload)))
                    .on_press_maybe(self.confirm.is_none().then_some(Message::Reload)),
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
                text(self.edits[i].mode.map(saved::mode_text).unwrap_or_default()).size(12),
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

/// The saved layout after applying `edits` to the monitors in `list`: their entries
/// replaced, entries of monitors not connected now kept (another desk, another day).
fn merged_layout(saved: &[DisplayLayout], list: &[Display], edits: &[Setting]) -> Vec<DisplayLayout> {
    let mut out: Vec<DisplayLayout> = saved
        .iter()
        .filter(|s| {
            !list
                .iter()
                .any(|d| s.matches(&d.name, &d.make, &d.model, &d.serial))
        })
        .cloned()
        .collect();
    out.extend(list.iter().zip(edits).map(|(d, s)| DisplayLayout {
        primary: find(saved, d).is_some_and(|e| e.primary),
        ..saved::to_saved(d, s)
    }));
    out
}

fn find<'a>(saved: &'a [DisplayLayout], d: &Display) -> Option<&'a DisplayLayout> {
    saved
        .iter()
        .find(|s| s.matches(&d.name, &d.make, &d.model, &d.serial))
}

/// Connector name of the connected monitor saved as the main one.
fn primary_of(list: &[Display], saved: &[DisplayLayout]) -> Option<String> {
    list.iter()
        .find(|d| find(saved, d).is_some_and(|e| e.primary))
        .map(|d| d.name.clone())
}

/// The saved layout with `main` (a connector name) as the only main monitor, or none.
/// Connected monitors without an entry get one with their current settings.
fn with_primary(saved: &[DisplayLayout], list: &[Display], main: Option<&str>) -> Vec<DisplayLayout> {
    let mut out: Vec<DisplayLayout> = saved
        .iter()
        .map(|s| DisplayLayout {
            primary: false,
            ..s.clone()
        })
        .collect();
    for d in list {
        let is_main = main == Some(d.name.as_str());
        match out
            .iter_mut()
            .find(|s| s.matches(&d.name, &d.make, &d.model, &d.serial))
        {
            Some(e) => e.primary = is_main,
            None => out.push(DisplayLayout {
                primary: is_main,
                ..saved::to_saved(d, &Setting::current(d))
            }),
        }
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

fn details<'a>(d: &'a Display, s: &Setting, primary: bool, locked: bool, lang: Lang) -> Element<'a, Message> {
    let t = |m| tr(lang, m);
    let line = |label: Msg, value: Element<'a, Message>| {
        row![text(t(label)).width(170), value]
            .spacing(12)
            .align_y(iced::Center)
    };
    let name = [d.make.as_str(), d.model.as_str()]
        .iter()
        .filter(|s| !s.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    let on = toggler(s.enabled).on_toggle_maybe((!locked).then_some(Message::SetEnabled));
    let mut col = column![
        text(format!(
            "{} — {}",
            d.name,
            if name.is_empty() { &d.description } else { &name }
        ))
        .size(16),
        line(Msg::DisplayOn, on.into()),
    ]
    .spacing(8);
    if s.enabled {
        let mut scales: Vec<Scale> = SCALES.iter().map(|&v| Scale(v)).collect();
        let scale = Scale(s.scale.unwrap_or(d.scale));
        if !scales.contains(&scale) {
            scales.push(scale);
        }
        let rotations: Vec<Rotation> = [0, 90, 180, 270].map(Rotation).to_vec();
        let rotation = Rotation(saved::degrees(s.transform.unwrap_or(d.transform)));
        let mode = s.mode.map(saved::mode_text);
        // While applying or waiting for "Keep" the values are shown as text.
        col = col
            .push(line(
                Msg::Resolution,
                if locked {
                    text(mode.unwrap_or_else(|| "—".into())).into()
                } else {
                    pick_list(modes(&d.modes), mode, Message::SetMode).into()
                },
            ))
            .push(line(
                Msg::Scale,
                if locked {
                    text(scale.to_string()).into()
                } else {
                    pick_list(scales, Some(scale), Message::SetScale).into()
                },
            ))
            .push(line(
                Msg::Rotation,
                if locked {
                    text(rotation.to_string()).into()
                } else {
                    pick_list(rotations, Some(rotation), Message::SetRotation).into()
                },
            ));
        let main = toggler(primary).on_toggle_maybe((!locked).then_some(Message::SetPrimary));
        col = col.push(line(Msg::Primary, main.into()));
        if let Some((x, y)) = s.position {
            col = col.push(line(Msg::Position, text(format!("{x}, {y}")).into()));
        }
    }
    if d.physical_mm.0 > 0 && d.physical_mm.1 > 0 {
        let inches = f64::from(d.physical_mm.0).hypot(f64::from(d.physical_mm.1)) / 25.4;
        col = col.push(line(
            Msg::PhysicalSize,
            text(format!(
                "{} × {} mm ({inches:.1}\")",
                d.physical_mm.0, d.physical_mm.1
            ))
            .into(),
        ));
    }
    if !d.serial.is_empty() {
        col = col.push(line(Msg::Serial, text(d.serial.clone()).into()));
    }
    col.into()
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
    fn one_main_monitor() {
        let d = |name: &str, serial: &str| Display {
            name: name.into(),
            description: String::new(),
            make: "BNQ".into(),
            model: "BenQ".into(),
            serial: serial.into(),
            physical_mm: (0, 0),
            enabled: true,
            modes: Vec::new(),
            current_mode: None,
            position: (0, 0),
            transform: jantar_displays::Transform::Normal,
            scale: 1.0,
            adaptive_sync: None,
        };
        let list = [d("DP-1", "A"), d("DVI-D-1", "B")];
        let other_desk = DisplayLayout {
            make: "X".into(),
            primary: true,
            ..DisplayLayout::default()
        };
        let out = with_primary(&[other_desk], &list, Some("DVI-D-1"));
        assert_eq!(out.len(), 3);
        assert_eq!(out.iter().filter(|e| e.primary).count(), 1);
        assert_eq!(primary_of(&list, &out).as_deref(), Some("DVI-D-1"));
        let none = with_primary(&out, &list, None);
        assert_eq!(primary_of(&list, &none), None);
        // Applying a layout keeps the main monitor.
        let edits: Vec<Setting> = list.iter().map(Setting::current).collect();
        assert_eq!(
            primary_of(&list, &merged_layout(&out, &list, &edits)).as_deref(),
            Some("DVI-D-1")
        );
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
