use std::time::Instant;

use jantar_config::Theme;
use tiny_skia::Pixmap;

use crate::{Size, Text};

/// A rectangle in physical (buffer) pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// A side of a rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Side {
    #[default]
    Top,
    Bottom,
    Left,
    Right,
}

impl Rect {
    /// A strip `thickness` px wide along `side`, inside the rectangle.
    pub fn strip(self, side: Side, thickness: u32) -> Rect {
        let t = thickness.min(self.w).min(self.h).max(1);
        match side {
            Side::Top => Rect { h: t, ..self },
            Side::Bottom => Rect {
                y: self.y + self.h - t,
                h: t,
                ..self
            },
            Side::Left => Rect { w: t, ..self },
            Side::Right => Rect {
                x: self.x + self.w - t,
                w: t,
                ..self
            },
        }
    }
}

/// Shared things a widget needs to measure and draw itself.
pub struct Ctx<'a> {
    pub text: &'a mut Text,
    pub theme: &'a Theme,
    /// Buffer scale (physical pixels per logical pixel).
    pub scale: f32,
    /// Whether the panel is horizontal (main axis = x).
    pub horizontal: bool,
    /// Panel thickness in logical pixels.
    pub thickness: u32,
    /// The panel's side facing the middle of the screen (top for a bottom panel): where
    /// marks like the active window's line go.
    pub inner: Side,
    /// Icon magnification under the pointer, when on.
    pub magnify: Option<Magnify>,
    /// Transparent room beyond the widgets' rects on the inner side (physical px): for
    /// magnified icons and the launcher's logo.
    pub room: u32,
}

/// Icon magnification (like a macOS dock): icons near the pointer grow towards the
/// screen into a transparent room beyond the widget's rect.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Magnify {
    /// Size of the icon right under the pointer, relative to normal.
    pub scale: f32,
    /// How many neighbouring icons (on each side) grow too.
    pub range: u32,
    /// The room beyond the widget's rect on the inner side (physical px).
    pub room: u32,
}

/// A pointer event on a widget; positions in physical pixels of the panel (the widget's
/// rect is passed along).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PointerEvent {
    Enter,
    Leave,
    Motion { x: f32, y: f32 },
    Press { button: Button, x: f32, y: f32 },
    Release { button: Button, x: f32, y: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

/// What a widget asks of the shell.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    /// Open (or close, when open) the application menu next to the widget.
    AppMenu,
    /// Start the application with this desktop file ID.
    Launch(String),
    /// The menu of an application item (pinned icon) at this position of the panel.
    AppItemMenu { id: String, x: f32, y: f32 },
    /// A pinned program clicked: its window comes up when it has one, else it starts.
    AppClick(String),
    /// A window's button clicked: activate it, or minimize it when it is active.
    WindowClick(u64),
    /// Close a window.
    WindowClose(u64),
    /// The menu of a window's button at this position of the panel (logical px).
    WindowMenu { key: u64, x: f32, y: f32 },
    /// The network menu at this position of the panel (logical px).
    NetworkMenu { x: f32, y: f32 },
    /// The Wi-Fi popup next to the network widget (the network menu at this position of
    /// the panel when the computer has no Wi-Fi).
    Wifi { x: f32, y: f32 },
    /// The battery menu at this position of the panel (logical px).
    BatteryMenu { x: f32, y: f32 },
    /// The calendar next to the widget.
    Calendar,
    /// The volume popup (slider, mute, mixer) next to the widget.
    Volume,
    /// The Bluetooth popup (devices, switch) next to the widget.
    Bluetooth,
    /// The removable disks popup (open, unmount, eject) next to the widget.
    Disks,
    /// The clipboard history popup next to the widget.
    Clipboard,
    /// Show the on-screen keyboard, or hide it.
    ScreenKeyboard,
    /// The notification history and "do not disturb" next to the widget.
    Notifications,
    /// The panel's own menu (edit mode, settings) at this position (logical px).
    PanelMenu { x: f32, y: f32 },
    /// The clock's menu at this position of the panel (logical px).
    ClockMenu { x: f32, y: f32 },
    /// A tray item clicked at this position of the panel (logical px).
    Tray {
        key: String,
        button: Button,
        x: f32,
        y: f32,
    },
    /// Wheel steps over a tray item.
    TrayScroll { key: String, steps: i32 },
    /// Switch to the virtual desktop with this index (from 0).
    Desktop(usize),
    /// Switch to the previous (-1) or next (1) virtual desktop.
    DesktopStep(i32),
}

/// The outcome of a pointer event.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Response {
    /// The widget looks different now.
    pub redraw: bool,
    pub request: Option<Request>,
}

/// A panel element. Built-in widgets and (later) plugins implement this.
pub trait Widget {
    /// Name used in `panel.widgets`.
    fn name(&self) -> &'static str;

    /// Main-axis size in logical pixels.
    fn size(&mut self, ctx: &mut Ctx) -> Size;

    /// Draw into `rect` (physical pixels) of the panel pixmap.
    fn draw(&mut self, ctx: &mut Ctx, pixmap: &mut Pixmap, rect: Rect);

    /// When the widget next needs to update itself (e.g. the clock's next minute).
    fn next_update(&self) -> Option<Instant> {
        None
    }

    /// Called at or after `next_update`; returns true when the widget must be redrawn.
    fn update(&mut self, _now: Instant) -> bool {
        false
    }

    /// A pointer event inside `rect` (the widget's last drawn place). While a button is
    /// held, events keep going to the widget it was pressed on.
    fn pointer(&mut self, _ctx: &mut Ctx, _rect: Rect, _ev: PointerEvent) -> Response {
        Response::default()
    }

    /// Wheel steps over the widget (positive: down or towards the user).
    fn scroll(&mut self, _ctx: &mut Ctx, _rect: Rect, _steps: i32) -> Response {
        Response::default()
    }
}
