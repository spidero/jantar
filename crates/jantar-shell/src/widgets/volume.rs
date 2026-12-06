//! The volume widget: a speaker drawn in the theme's colours, with waves for the level
//! (crossed out when muted). The wheel changes the volume, a left click mutes it, the
//! middle button opens the mixer (`pavucontrol`, when installed).

use std::cell::RefCell;
use std::rc::Rc;

use jantar_ui::{Button, Ctx, PointerEvent, Rect, Response, Size, Widget};
use tiny_skia::{Color, FillRule, LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform};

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
        match ev {
            PointerEvent::Enter | PointerEvent::Motion { .. } => self.hovered = true,
            PointerEvent::Leave => (self.hovered, self.pressed) = (false, false),
            PointerEvent::Press {
                button: Button::Left, ..
            } => {
                self.pressed = true;
                self.send(Cmd::ToggleMute);
            }
            PointerEvent::Press {
                button: Button::Middle,
                ..
            } => {
                self.pressed = true;
                open_mixer();
            }
            // The right button opens the panel menu.
            PointerEvent::Press { .. } => {}
            PointerEvent::Release { .. } => self.pressed = false,
            // Wheel up (negative steps) raises the volume.
            PointerEvent::Scroll { steps } => self.send(Cmd::Change(-steps * STEP)),
        }
        Response {
            redraw: (hovered, pressed) != (self.hovered, self.pressed),
            request: None,
        }
    }
}

/// The mixer, when one is installed (started detached; its exit is reaped in a thread).
fn open_mixer() {
    match std::process::Command::new("pavucontrol")
        .stdin(std::process::Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            let _ = std::thread::Builder::new()
                .name("jantar-reap".into())
                .spawn(move || child.wait());
        }
        Err(e) => log::info!("volume: no mixer to open (pavucontrol: {e})"),
    }
}

fn paint(color: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(color);
    p.anti_alias = true;
    p
}

fn stroke(width: f32) -> Stroke {
    Stroke {
        width,
        line_cap: LineCap::Round,
        ..Stroke::default()
    }
}

/// A speaker facing right, its front edge at `x`.
fn speaker(pm: &mut Pixmap, x: f32, cy: f32, u: f32, color: Color) {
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
fn wave(pm: &mut Pixmap, x: f32, cy: f32, r: f32, u: f32, color: Color) {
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
fn cross(pm: &mut Pixmap, cx: f32, cy: f32, u: f32, color: Color) {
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
