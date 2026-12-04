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
}
