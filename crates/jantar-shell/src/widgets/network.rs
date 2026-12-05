//! The network widget: the connection's kind and state as an icon drawn in the theme's
//! colours (the icon themes' symbolic icons are dark, made for light panels). A click
//! opens a menu with the details.

use std::cell::RefCell;
use std::rc::Rc;

use jantar_ui::{Button, Ctx, PointerEvent, Rect, Request, Response, Size, Widget};
use tiny_skia::{Color, FillRule, LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform};

use crate::network::{Kind, Link, NetState};

pub type Net = Rc<RefCell<NetState>>;

pub struct Network {
    state: Net,
    hovered: bool,
    pressed: bool,
}

impl Network {
    pub fn new(state: Net) -> Self {
        Self {
            state,
            hovered: false,
            pressed: false,
        }
    }
}

impl Widget for Network {
    fn name(&self) -> &'static str {
        "network"
    }

    fn size(&mut self, ctx: &mut Ctx) -> Size {
        if self.state.borrow().link == Link::Unavailable {
            Size::Fixed(0)
        } else {
            Size::Fixed(ctx.thickness)
        }
    }

    fn draw(&mut self, ctx: &mut Ctx, pixmap: &mut Pixmap, rect: Rect) {
        let state = self.state.borrow().clone();
        if state.link == Link::Unavailable {
            return;
        }
        let inset = (4.0 * ctx.scale) as u32;
        if (self.hovered || self.pressed)
            && let Some(bg) = tiny_skia::Rect::from_xywh(
                (rect.x + inset) as f32,
                (rect.y + inset) as f32,
                rect.w.saturating_sub(2 * inset) as f32,
                rect.h.saturating_sub(2 * inset) as f32,
            )
        {
            let a = ctx.theme.accent;
            let mut paint = Paint::default();
            paint.set_color_rgba8(a.r, a.g, a.b, if self.pressed { 110 } else { 56 });
            pixmap.fill_rect(bg, &paint, Transform::identity(), None);
        }
        let side = rect.w.min(rect.h) as f32 * 0.55;
        let (cx, cy) = (
            rect.x as f32 + rect.w as f32 / 2.0,
            rect.y as f32 + rect.h as f32 / 2.0,
        );
        let fg = ctx.theme.foreground;
        // Dimmed while connecting and when disconnected.
        let alpha = match state.link {
            Link::Connected | Link::Limited => 1.0,
            _ => 0.45,
        };
        let on = Color::from_rgba8(fg.r, fg.g, fg.b, (f32::from(fg.a) * alpha) as u8);
        let off = Color::from_rgba8(fg.r, fg.g, fg.b, (f32::from(fg.a) * 0.25) as u8);
        let unit = side / 12.0;
        match state.kind {
            Kind::Wifi => wifi(pixmap, cx, cy, unit, state.strength.unwrap_or(100), on, off),
            Kind::Vpn => padlock(pixmap, cx, cy, unit, on),
            Kind::Wired | Kind::Other => wired(pixmap, cx, cy, unit, on),
        }
        let accent = ctx.theme.accent;
        let accent = Color::from_rgba8(accent.r, accent.g, accent.b, 255);
        match state.link {
            Link::Disconnected => slash(pixmap, cx, cy, unit, accent),
            // Connected without internet: a small "!" badge.
            Link::Limited => badge(pixmap, cx + 4.5 * unit, cy - 4.5 * unit, unit, accent),
            _ => {}
        }
    }

    fn pointer(&mut self, ctx: &mut Ctx, _: Rect, ev: PointerEvent) -> Response {
        let (hovered, pressed) = (self.hovered, self.pressed);
        let mut request = None;
        match ev {
            PointerEvent::Enter | PointerEvent::Motion { .. } => self.hovered = true,
            PointerEvent::Leave => (self.hovered, self.pressed) = (false, false),
            PointerEvent::Press {
                button: Button::Left | Button::Right,
                x,
                y,
            } => {
                self.pressed = true;
                request = Some(Request::NetworkMenu {
                    x: x / ctx.scale,
                    y: y / ctx.scale,
                });
            }
            PointerEvent::Release { .. } => self.pressed = false,
            PointerEvent::Press { .. } => {}
        }
        Response {
            redraw: (hovered, pressed) != (self.hovered, self.pressed),
            request,
        }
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

/// A dot and three arcs above it; arcs above the signal strength are faint.
fn wifi(pm: &mut Pixmap, cx: f32, cy: f32, u: f32, strength: u8, on: Color, off: Color) {
    let base = (cx, cy + 4.5 * u);
    if let Some(dot) = PathBuilder::from_circle(base.0, base.1, 1.3 * u) {
        pm.fill_path(&dot, &paint(on), FillRule::Winding, Transform::identity(), None);
    }
    for (i, r) in [3.5, 6.5, 9.5].into_iter().enumerate() {
        let lit = u32::from(strength) > [5, 40, 70][i];
        let r = r * u;
        // An arc of 90 degrees opening upwards, as a quadratic approximation.
        let a = std::f32::consts::FRAC_PI_4;
        let (s, c) = a.sin_cos();
        let mut pb = PathBuilder::new();
        pb.move_to(base.0 - r * s, base.1 - r * c);
        // Control point of a circular arc's quadratic approximation.
        let k = r / c;
        pb.quad_to(base.0, base.1 - k, base.0 + r * s, base.1 - r * c);
        if let Some(path) = pb.finish() {
            pm.stroke_path(
                &path,
                &paint(if lit { on } else { off }),
                &stroke(1.6 * u),
                Transform::identity(),
                None,
            );
        }
    }
}

/// Three boxes joined like a small network.
fn wired(pm: &mut Pixmap, cx: f32, cy: f32, u: f32, on: Color) {
    let p = paint(on);
    let boxes = [
        (cx, cy - 4.0 * u),
        (cx - 4.5 * u, cy + 4.0 * u),
        (cx + 4.5 * u, cy + 4.0 * u),
    ];
    for (x, y) in boxes {
        if let Some(r) = tiny_skia::Rect::from_xywh(x - 2.2 * u, y - 1.8 * u, 4.4 * u, 3.6 * u) {
            pm.fill_rect(r, &p, Transform::identity(), None);
        }
    }
    let mut pb = PathBuilder::new();
    pb.move_to(cx, cy - 2.0 * u);
    pb.line_to(cx, cy);
    pb.move_to(cx - 4.5 * u, cy + 2.2 * u);
    pb.line_to(cx - 4.5 * u, cy);
    pb.line_to(cx + 4.5 * u, cy);
    pb.line_to(cx + 4.5 * u, cy + 2.2 * u);
    if let Some(path) = pb.finish() {
        pm.stroke_path(&path, &p, &stroke(1.2 * u), Transform::identity(), None);
    }
}

/// A padlock (VPN).
fn padlock(pm: &mut Pixmap, cx: f32, cy: f32, u: f32, on: Color) {
    let p = paint(on);
    if let Some(body) = tiny_skia::Rect::from_xywh(cx - 4.5 * u, cy - 0.5 * u, 9.0 * u, 6.5 * u) {
        pm.fill_rect(body, &p, Transform::identity(), None);
    }
    let mut pb = PathBuilder::new();
    pb.move_to(cx - 3.0 * u, cy - 0.5 * u);
    pb.line_to(cx - 3.0 * u, cy - 2.5 * u);
    pb.quad_to(cx - 3.0 * u, cy - 6.0 * u, cx, cy - 6.0 * u);
    pb.quad_to(cx + 3.0 * u, cy - 6.0 * u, cx + 3.0 * u, cy - 2.5 * u);
    pb.line_to(cx + 3.0 * u, cy - 0.5 * u);
    if let Some(path) = pb.finish() {
        pm.stroke_path(&path, &p, &stroke(1.4 * u), Transform::identity(), None);
    }
}

/// No connection: a diagonal line across the icon.
fn slash(pm: &mut Pixmap, cx: f32, cy: f32, u: f32, color: Color) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - 6.0 * u, cy + 6.0 * u);
    pb.line_to(cx + 6.0 * u, cy - 6.0 * u);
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

/// A small round badge with "!" (connected, no internet).
fn badge(pm: &mut Pixmap, x: f32, y: f32, u: f32, color: Color) {
    if let Some(dot) = PathBuilder::from_circle(x, y, 2.6 * u) {
        pm.fill_path(
            &dot,
            &paint(color),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    let dark = Color::from_rgba8(0, 0, 0, 220);
    let mut pb = PathBuilder::new();
    pb.move_to(x, y - 1.4 * u);
    pb.line_to(x, y + 0.2 * u);
    if let Some(path) = pb.finish() {
        pm.stroke_path(&path, &paint(dark), &stroke(0.9 * u), Transform::identity(), None);
    }
    if let Some(d) = PathBuilder::from_circle(x, y + 1.3 * u, 0.5 * u) {
        pm.fill_path(&d, &paint(dark), FillRule::Winding, Transform::identity(), None);
    }
}
