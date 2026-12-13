//! The volume widget: a speaker drawn in the theme's colours, with waves for the level
//! (crossed out when muted). The wheel changes the volume, a left click opens the volume
//! popup (slider, mute, mixer), the middle button mutes it.

use std::cell::RefCell;
use std::rc::Rc;

use jantar_ui::{Button, Ctx, PointerEvent, Rect, Request, Response, Size, Widget};
use tiny_skia::{Color, FillRule, PathBuilder, Pixmap, Transform};

use super::basic::{paint, stroke};
use crate::volume::{Cmd, Mixer};

pub type Vol = Rc<RefCell<Mixer>>;

/// Percent per wheel step.
const STEP: i32 = 5;

pub struct Volume {
    mixer: Vol,
    hovered: bool,
    pressed: bool,
}

impl Volume {
    pub fn new(mixer: Vol) -> Self {
        Self {
            mixer,
            hovered: false,
            pressed: false,
        }
    }

    fn send(&self, cmd: Cmd) {
        if let Some(c) = &self.mixer.borrow().control {
            c.send(cmd);
        }
    }
}

impl Widget for Volume {
    fn name(&self) -> &'static str {
        "volume"
    }

    fn size(&mut self, ctx: &mut Ctx) -> Size {
        if self.mixer.borrow().state.level.is_none() {
            Size::Fixed(0)
        } else {
            Size::Fixed(ctx.thickness)
        }
    }

    fn draw(&mut self, ctx: &mut Ctx, pixmap: &mut Pixmap, rect: Rect) {
        let state = self.mixer.borrow().state;
        let Some(level) = state.level else { return };
        if self.hovered || self.pressed {
            super::basic::button_background(ctx, pixmap, rect, if self.pressed { 110 } else { 56 });
        }
        let u = rect.w.min(rect.h) as f32 * 0.55 / 12.0;
        let (cx, cy) = (
            rect.x as f32 + rect.w as f32 / 2.0,
            rect.y as f32 + rect.h as f32 / 2.0,
        );
        let fg = ctx.theme.foreground;
        let alpha = |k: f32| (f32::from(fg.a) * k) as u8;
        let on = Color::from_rgba8(fg.r, fg.g, fg.b, alpha(if state.muted { 0.45 } else { 1.0 }));
        let off = Color::from_rgba8(fg.r, fg.g, fg.b, alpha(0.25));
        speaker(pixmap, cx - 2.5 * u, cy, u, on);
        if state.muted {
            let a = ctx.theme.accent;
            cross(pixmap, cx + 4.0 * u, cy, u, Color::from_rgba8(a.r, a.g, a.b, 255));
            return;
        }
        // Waves: one per third of the range; none at 0 %.
        for (i, r) in [3.0, 5.5, 8.0].into_iter().enumerate() {
            let lit = level > [0, 33, 66][i];
            wave(pixmap, cx - 2.5 * u, cy, r * u, u, if lit { on } else { off });
        }
    }

    fn pointer(&mut self, _: &mut Ctx, _: Rect, ev: PointerEvent) -> Response {
        let (hovered, pressed) = (self.hovered, self.pressed);
        let mut request = None;
        match ev {
            PointerEvent::Enter | PointerEvent::Motion { .. } => self.hovered = true,
            PointerEvent::Leave => (self.hovered, self.pressed) = (false, false),
            PointerEvent::Press {
                button: Button::Left, ..
            } => {
                self.pressed = true;
                request = Some(Request::Volume);
            }
            PointerEvent::Press {
                button: Button::Middle,
                ..
            } => {
                self.pressed = true;
                self.send(Cmd::ToggleMute);
            }
            // The right button opens the panel menu.
            PointerEvent::Press { .. } => {}
            PointerEvent::Release { .. } => self.pressed = false,
        }
        Response {
            redraw: (hovered, pressed) != (self.hovered, self.pressed),
            request,
        }
    }

    fn scroll(&mut self, _: &mut Ctx, _: Rect, steps: i32) -> Response {
        // Wheel up (negative steps) raises the volume.
        self.send(Cmd::Change(-steps * STEP));
        Response::default()
    }
}

/// A speaker facing right, its front edge at `x`.
pub(crate) fn speaker(pm: &mut Pixmap, x: f32, cy: f32, u: f32, color: Color) {
    let mut pb = PathBuilder::new();
    pb.move_to(x - 6.0 * u, cy - 2.2 * u);
    pb.line_to(x - 3.5 * u, cy - 2.2 * u);
    pb.line_to(x, cy - 5.5 * u);
    pb.line_to(x, cy + 5.5 * u);
    pb.line_to(x - 3.5 * u, cy + 2.2 * u);
    pb.line_to(x - 6.0 * u, cy + 2.2 * u);
    pb.close();
    if let Some(path) = pb.finish() {
        pm.fill_path(
            &path,
            &paint(color),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

/// An arc of radius `r` opening to the right of `x`.
pub(crate) fn wave(pm: &mut Pixmap, x: f32, cy: f32, r: f32, u: f32, color: Color) {
    let (s, c) = std::f32::consts::FRAC_PI_4.sin_cos();
    let mut pb = PathBuilder::new();
    pb.move_to(x + r * c, cy - r * s);
    pb.quad_to(x + r / c, cy, x + r * c, cy + r * s);
    if let Some(path) = pb.finish() {
        pm.stroke_path(
            &path,
            &paint(color),
            &stroke(1.5 * u),
            Transform::identity(),
            None,
        );
    }
}

/// Muted: a small × right of the speaker.
pub(crate) fn cross(pm: &mut Pixmap, cx: f32, cy: f32, u: f32, color: Color) {
    let r = 2.5 * u;
    let mut pb = PathBuilder::new();
    pb.move_to(cx - r, cy - r);
    pb.line_to(cx + r, cy + r);
    pb.move_to(cx + r, cy - r);
    pb.line_to(cx - r, cy + r);
    if let Some(path) = pb.finish() {
        pm.stroke_path(
            &path,
            &paint(color),
            &stroke(1.6 * u),
            Transform::identity(),
            None,
        );
    }
}

/// Brightness: a sun (a disc and eight rays) centred at (`cx`, `cy`), about 12 `u` across.
pub(crate) fn sun(pm: &mut Pixmap, cx: f32, cy: f32, u: f32, color: Color) {
    if let Some(path) = PathBuilder::from_circle(cx, cy, 2.6 * u) {
        pm.fill_path(
            &path,
            &paint(color),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    let mut pb = PathBuilder::new();
    for i in 0..8 {
        let (s, c) = (i as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
        pb.move_to(cx + c * 4.2 * u, cy + s * 4.2 * u);
        pb.line_to(cx + c * 5.8 * u, cy + s * 5.8 * u);
    }
    if let Some(path) = pb.finish() {
        let mut st = stroke(1.4 * u);
        st.line_cap = tiny_skia::LineCap::Round;
        pm.stroke_path(&path, &paint(color), &st, Transform::identity(), None);
    }
}
