//! The notifications widget: a bell in the theme's colours, with a dot in the accent
//! colour when notifications came since the list was last opened, crossed out while
//! "do not disturb" is on. A click opens the list.

use jantar_ui::{Button, Ctx, PointerEvent, Rect, Request, Response, Size, Widget};
use tiny_skia::{Color, LineCap, LineJoin, PathBuilder, Pixmap, Stroke, Transform};

use super::basic::paint;
use crate::notes_popup::Log;

pub struct Bell {
    log: Log,
    hovered: bool,
    pressed: bool,
}

impl Bell {
    pub fn new(log: Log) -> Self {
        Self {
            log,
            hovered: false,
            pressed: false,
        }
    }
}

impl Widget for Bell {
    fn name(&self) -> &'static str {
        "notifications"
    }

    fn size(&mut self, ctx: &mut Ctx) -> Size {
        Size::Fixed(ctx.thickness)
    }

    fn draw(&mut self, ctx: &mut Ctx, pixmap: &mut Pixmap, rect: Rect) {
        if self.hovered || self.pressed {
            super::basic::button_background(ctx, pixmap, rect, if self.pressed { 110 } else { 56 });
        }
        let log = self.log.borrow();
        let side = rect.w.min(rect.h) as f32 * 0.55;
        let u = side / 12.0;
        let (cx, cy) = (
            rect.x as f32 + rect.w as f32 / 2.0,
            rect.y as f32 + rect.h as f32 / 2.0,
        );
        let c = ctx.theme.foreground;
        let alpha = if log.quiet { 0.55 } else { 1.0 };
        let color = Color::from_rgba8(c.r, c.g, c.b, (f32::from(c.a) * alpha) as u8);
        bell(pixmap, cx, cy, u, color, log.quiet);
        if log.unread > 0 {
            let a = ctx.theme.accent;
            let mut pb = PathBuilder::new();
            pb.push_circle(cx + 4.2 * u, cy - 4.2 * u, 2.4 * u);
            if let Some(path) = pb.finish() {
                pixmap.fill_path(
                    &path,
                    &paint(Color::from_rgba8(a.r, a.g, a.b, 255)),
                    tiny_skia::FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
    }

    fn pointer(&mut self, _: &mut Ctx, _: Rect, ev: PointerEvent) -> Response {
        let (hovered, pressed) = (self.hovered, self.pressed);
        let mut request = None;
        match ev {
            PointerEvent::Enter | PointerEvent::Motion { .. } => self.hovered = true,
            PointerEvent::Leave => (self.hovered, self.pressed) = (false, false),
            PointerEvent::Press {
                button: Button::Left | Button::Right,
                ..
            } => {
                self.pressed = true;
                request = Some(Request::Notifications);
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

/// A bell centred at (`cx`, `cy`), 12 units high; `crossed`: with a slash over it.
fn bell(pm: &mut Pixmap, cx: f32, cy: f32, u: f32, color: Color, crossed: bool) {
    let mut pb = PathBuilder::new();
    // The dome and the flared rim.
    pb.move_to(cx - 5.5 * u, cy + 3.5 * u);
    pb.quad_to(cx - 4.0 * u, cy + 2.0 * u, cx - 4.0 * u, cy - 0.5 * u);
    pb.quad_to(cx - 4.0 * u, cy - 5.0 * u, cx, cy - 5.0 * u);
    pb.quad_to(cx + 4.0 * u, cy - 5.0 * u, cx + 4.0 * u, cy - 0.5 * u);
    pb.quad_to(cx + 4.0 * u, cy + 2.0 * u, cx + 5.5 * u, cy + 3.5 * u);
    pb.close();
    // The clapper and the top knob.
    pb.move_to(cx - 1.6 * u, cy + 5.2 * u);
    pb.quad_to(cx, cy + 6.6 * u, cx + 1.6 * u, cy + 5.2 * u);
    pb.move_to(cx, cy - 5.0 * u);
    pb.line_to(cx, cy - 6.0 * u);
    if crossed {
        pb.move_to(cx - 6.0 * u, cy - 6.0 * u);
        pb.line_to(cx + 6.0 * u, cy + 6.0 * u);
    }
    if let Some(path) = pb.finish() {
        let stroke = Stroke {
            width: 1.4 * u,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pm.stroke_path(&path, &paint(color), &stroke, Transform::identity(), None);
    }
}
