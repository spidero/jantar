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
use jantar_config::{Config, DisplayLayout, Lang, Profile, assign, parse_mode};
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
    /// Profiles to save after a successful "Apply" (or a new main monitor), waiting for
    /// the app to write them.
    to_save: Option<SavedLayouts>,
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
    save: SavedLayouts,
}

struct Confirm {
    seconds: u32,
    save: SavedLayouts,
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
    /// The outcome, and the monitors as they were just before when more than their
    /// places changed (to go back to).
    Applied(Result<(Outcome, Option<Vec<Setting>>), String>),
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

/// Apply `settings`, first reading how the monitors stand: that is what an undo goes back
/// to when more than places change. Read here, not taken from the page's list, which may
/// not have caught up with the last apply yet.
fn apply(settings: Vec<Setting>) -> Task<Message> {
    Task::perform(
        async move {
            let mut displays = Displays::connect().map_err(|e| e.to_string())?;
            let now = displays.list();
            let previous = risky(&now, &settings).then(|| now.iter().map(Setting::current).collect());
            let outcome = displays.configure(&settings, true).map_err(|e| e.to_string())?;
            Ok((outcome, previous))
        },
        Message::Applied,
    )
}

/// Whether `settings` change more than where the monitors in `now` stand.
fn risky(now: &[Display], settings: &[Setting]) -> bool {
    settings.iter().any(|s| {
        now.iter().find(|d| d.name == s.name).is_some_and(|d| {
            let placed = Setting {
                position: Some(d.position),
                ..s.clone()
            };
            saved::differs(d, &placed)
        })
    })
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
    pub fn take_save(&mut self) -> Option<SavedLayouts> {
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

    /// Whether monitor `i` of the list carries the panel.
    fn main_of(&self, i: usize) -> Main {
        let name = self.list()[i].name.as_str();
        match self.primary.as_deref() {
            Some(p) if p == name => Main::Saved,
            Some(_) => Main::No,
            None if auto_primary(self.list()) == Some(i) => Main::Auto,
            None => Main::No,
        }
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

    pub fn update(&mut self, message: Message, config: &Config) -> Task<Message> {
        let task = self.handle(message, config);
        if self.to_save.is_none() {
            self.primary = primary_of(self.list(), active(config, self.list()));
        }
        task
    }

    fn handle(&mut self, message: Message, config: &Config) -> Task<Message> {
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
                let entries = with_primary(active(config, self.list()), self.list(), main.as_deref());
                self.to_save = Some(profiles_with(config, self.list(), entries));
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
                self.pending = Some(Pending {
                    save: profiles_with(
                        config,
                        self.list(),
                        merged_layout(active(config, self.list()), self.list(), &self.edits),
                    ),
                });
                self.to_save = None;
                pending::begin();
                return apply(self.edits.clone());
            }
            Message::Applied(result) => {
                self.busy = false;
                let pending = self.pending.take();
                match (result, pending) {
                    (Ok((Outcome::Succeeded, Some(previous))), Some(Pending { save })) => {
                        self.confirm_id += 1;
                        self.confirm = Some(Confirm {
                            seconds: CONFIRM_SECS,
                            save,
                            previous,
                        });
                        self.note = None;
                        return Task::batch([self.load(), tick(self.confirm_id)]);
                    }
                    (Ok((Outcome::Succeeded, _)), waiting) => {
                        pending::end();
                        self.to_save = waiting.map(|p| p.save);
                        self.note = Some(Note::Applied);
                    }
                    (Ok((other, _)), _) => {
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
                    return self.handle(Message::Undo, config);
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
                        self.main_of(i),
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

/// The saved layout for the monitors in `list`: their profile, else the loose list.
fn active<'a>(config: &'a Config, list: &[Display]) -> &'a [DisplayLayout] {
    let seen: Vec<_> = list.iter().map(saved::seen).collect();
    config.layout_for(&seen).1
}

/// The saved entry of each monitor in `list` (one entry per monitor at most).
fn entries<'a>(saved: &'a [DisplayLayout], list: &[Display]) -> Vec<Option<&'a DisplayLayout>> {
    let seen: Vec<_> = list.iter().map(saved::seen).collect();
    assign(saved, &seen)
        .into_iter()
        .map(|e| e.map(|e| &saved[e]))
        .collect()
}

/// The entries for the monitors in `list` set as `edits` (the main monitor kept).
fn merged_layout(active: &[DisplayLayout], list: &[Display], edits: &[Setting]) -> Vec<DisplayLayout> {
    list.iter()
        .zip(edits)
        .zip(entries(active, list))
        .map(|((d, s), old)| DisplayLayout {
            primary: old.is_some_and(|e| e.primary),
            ..saved::to_saved(d, s)
        })
        .collect()
}

/// Whether a monitor carries the panel: saved as the main one, chosen by the shell because
/// none is saved, or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Main {
    Saved,
    Auto,
    No,
}

/// The monitor the shell puts the panel on when none is saved as the main one: the enabled
/// monitor at (0, 0), else any enabled one; ties go to the lowest connector name (as
/// `primary_output` in the shell, which numbers outputs differently from this list).
fn auto_primary(list: &[Display]) -> Option<usize> {
    let on = || list.iter().enumerate().filter(|(_, d)| d.enabled);
    let lowest = |(_, d): &(usize, &Display)| d.name.clone();
    on().filter(|(_, d)| d.position == (0, 0))
        .min_by_key(lowest)
        .or_else(|| on().min_by_key(lowest))
        .map(|(i, _)| i)
}

/// Connector name of the connected monitor saved as the main one.
fn primary_of(list: &[Display], saved: &[DisplayLayout]) -> Option<String> {
    list.iter()
        .zip(entries(saved, list))
        .find(|(_, e)| e.is_some_and(|e| e.primary))
        .map(|(d, _)| d.name.clone())
}

/// The entries for the monitors in `list` with `main` (a connector name) as the only
/// main monitor, or none; monitors without an entry get their current settings.
fn with_primary(active: &[DisplayLayout], list: &[Display], main: Option<&str>) -> Vec<DisplayLayout> {
    list.iter()
        .zip(entries(active, list))
        .map(|(d, old)| DisplayLayout {
            primary: main == Some(d.name.as_str()),
            ..old
                .cloned()
                .unwrap_or_else(|| saved::to_saved(d, &Setting::current(d)))
        })
        .collect()
}

/// What to save: all profiles, the one for the monitors in `list` replaced by (or added
/// as) `entries`; the loose list of older files keeps only monitors not connected now
/// (another desk, another day), the others are in the profile.
fn profiles_with(config: &Config, list: &[Display], entries: Vec<DisplayLayout>) -> SavedLayouts {
    let seen: Vec<_> = list.iter().map(saved::seen).collect();
    let mut profiles: Vec<Profile> = config
        .profiles
        .iter()
        .filter(|p| !p.fits(&seen))
        .cloned()
        .collect();
    profiles.push(Profile {
        name: profile_name(list),
        displays: entries,
    });
    let connected: Vec<usize> = assign(&config.displays, &seen).into_iter().flatten().collect();
    let loose = config
        .displays
        .iter()
        .enumerate()
        .filter(|(i, _)| !connected.contains(i))
        .map(|(_, e)| e.clone())
        .collect();
    SavedLayouts { profiles, loose }
}

/// The monitor part of `jantar.toml`: `[[profile]]` and the loose `[[display]]` list.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedLayouts {
    pub profiles: Vec<Profile>,
    pub loose: Vec<DisplayLayout>,
}

/// "BenQ G2420HD + BenQ G2220HD" (connector names for monitors without a model).
fn profile_name(list: &[Display]) -> String {
    list.iter()
        .map(|d| {
            if d.model.is_empty() {
                d.name.as_str()
            } else {
                d.model.as_str()
            }
        })
        .collect::<Vec<_>>()
        .join(" + ")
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

fn details<'a>(d: &'a Display, s: &Setting, main: Main, locked: bool, lang: Lang) -> Element<'a, Message> {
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
        // The automatic one shows as on; clicking it saves it as the main one (it stays on).
        let toggle = toggler(main != Main::No)
            .on_toggle_maybe((!locked).then_some(move |on| Message::SetPrimary(on || main == Main::Auto)));
        let value: Element<'a, Message> = if main == Main::Auto {
            row![toggle, text(t(Msg::PrimaryAuto)).size(12).style(text::secondary)]
                .spacing(12)
                .align_y(iced::Center)
                .into()
        } else {
            toggle.into()
        };
        col = col.push(line(Msg::Primary, value));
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
    fn profiles_per_set_and_one_main_monitor() {
        let d = |name: &str, serial: &str| Display {
            name: name.into(),
            description: String::new(),
            make: "BNQ".into(),
            model: format!("BenQ {serial}"),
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
        let both = [d("DP-1", "A"), d("DVI-D-1", "B")];
        let alone = [d("DP-1", "A")];
        let mut config = Config::default();
        // The main monitor for both; then a layout for one alone: two profiles.
        let entries = with_primary(active(&config, &both), &both, Some("DVI-D-1"));
        config.profiles = profiles_with(&config, &both, entries).profiles;
        let edits: Vec<Setting> = alone.iter().map(Setting::current).collect();
        let entries = merged_layout(active(&config, &alone), &alone, &edits);
        config.profiles = profiles_with(&config, &alone, entries).profiles;
        assert_eq!(config.profiles.len(), 2);
        assert_eq!(config.profiles[0].name, "BenQ A + BenQ B");
        assert_eq!(
            primary_of(&both, active(&config, &both)).as_deref(),
            Some("DVI-D-1")
        );
        assert_eq!(primary_of(&alone, active(&config, &alone)), None);
        // Applying again for both replaces their profile and keeps the main monitor.
        let edits: Vec<Setting> = both.iter().map(Setting::current).collect();
        let entries = merged_layout(active(&config, &both), &both, &edits);
        config.profiles = profiles_with(&config, &both, entries).profiles;
        assert_eq!(config.profiles.len(), 2);
        assert_eq!(
            primary_of(&both, active(&config, &both)).as_deref(),
            Some("DVI-D-1")
        );
    }

    #[test]
    fn without_a_saved_main_monitor_the_one_at_the_origin_carries_the_panel() {
        let d = |name: &str, position, enabled| Display {
            name: name.into(),
            description: String::new(),
            make: String::new(),
            model: String::new(),
            serial: String::new(),
            physical_mm: (0, 0),
            enabled,
            modes: Vec::new(),
            current_mode: None,
            position,
            transform: jantar_displays::Transform::Normal,
            scale: 1.0,
            adaptive_sync: None,
        };
        assert_eq!(
            auto_primary(&[d("HDMI-A-1", (2560, 0), true), d("DP-2", (0, 0), true)]),
            Some(1)
        );
        // The one at the origin is off: the first enabled one.
        assert_eq!(
            auto_primary(&[d("DP-2", (0, 0), false), d("HDMI-A-1", (2560, 0), true)]),
            Some(1)
        );
        assert_eq!(auto_primary(&[d("DP-2", (0, 0), false)]), None);
        // Ties go to the lowest connector name, whatever the list order.
        assert_eq!(
            auto_primary(&[d("HDMI-A-1", (0, 0), true), d("DP-2", (0, 0), true)]),
            Some(1)
        );
        assert_eq!(
            auto_primary(&[d("HDMI-A-1", (10, 0), true), d("DP-2", (1930, 0), true)]),
            Some(1)
        );
    }

    #[test]
    fn only_more_than_places_needs_a_confirmation() {
        let d = |name: &str, position| Display {
            name: name.into(),
            description: String::new(),
            make: String::new(),
            model: String::new(),
            serial: String::new(),
            physical_mm: (0, 0),
            enabled: true,
            modes: Vec::new(),
            current_mode: None,
            position,
            transform: jantar_displays::Transform::Normal,
            scale: 1.0,
            adaptive_sync: None,
        };
        // As they stand now (swapped by an apply the page's list has not caught up with).
        let now = [d("HEADLESS-1", (0, 0)), d("HEADLESS-2", (1280, 0))];
        let mut settings: Vec<Setting> = [d("HEADLESS-2", (0, 0)), d("HEADLESS-1", (1280, 0))]
            .iter()
            .map(Setting::current)
            .collect();
        assert!(!risky(&now, &settings), "places only, matched by name");
        settings[0].scale = Some(1.5);
        assert!(risky(&now, &settings), "a new scale");
        settings[0].scale = Some(1.0);
        settings[1].enabled = false;
        assert!(risky(&now, &settings), "a monitor turned off");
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
