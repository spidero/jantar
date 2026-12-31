//! The on-screen keyboard's button: a keyboard drawn in the theme's colours. A click shows
//! the keyboard or hides it.

use jantar_ui::{Button, Ctx, PointerEvent, Rect, Request, Response, Size, Widget};
use tiny_skia::{Color, FillRule, PathBuilder, Pixmap, Rect as SkRect, Stroke, Transform};

use super::basic::paint;

#[derive(Default)]
pub struct ScreenKeyboard {
    hovered: bool,
    pressed: bool,
}

impl Widget for ScreenKeyboard {
    fn name(&self) -> &'static str {
        "screen-keyboard"
    }

    fn size(&mut self, ctx: &mut Ctx) -> Size {
        Size::Fixed(ctx.thickness)
    }

    fn draw(&mut self, ctx: &mut Ctx, pixmap: &mut Pixmap, rect: Rect) {
        if self.hovered || self.pressed {
            super::basic::button_background(ctx, pixmap, rect, if self.pressed { 110 } else { 56 });
        }
        let side = rect.w.min(rect.h) as f32 * 0.6;
        let (cx, cy) = (
            rect.x as f32 + rect.w as f32 / 2.0,
            rect.y as f32 + rect.h as f32 / 2.0,
        );
        let c = ctx.theme.foreground;
        keyboard(pixmap, cx, cy, side / 14.0, Color::from_rgba8(c.r, c.g, c.b, c.a));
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
                request = Some(Request::ScreenKeyboard);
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

/// A keyboard centred at (`cx`, `cy`), 14 units wide: its outline, two rows of keys and the
/// space bar.
fn keyboard(pm: &mut Pixmap, cx: f32, cy: f32, u: f32, color: Color) {
    let p = paint(color);
    let (w, h) = (14.0 * u, 9.4 * u);
    let (l, t) = (cx - w / 2.0, cy - h / 2.0);
    if let Some(outline) = crate::render::rounded_path(l, t, w, h, 1.5 * u) {
        let stroke = Stroke {
            width: (1.1 * u).max(1.0),
            ..Stroke::default()
        };
        pm.stroke_path(&outline, &p, &stroke, Transform::identity(), None);
    }
    let mut pb = PathBuilder::new();
    let mut key = |x: f32, y: f32, w: f32| {
        if let Some(r) = SkRect::from_xywh(l + x * u, t + y * u, w * u, 1.3 * u) {
            pb.push_rect(r);
        }
    };
    for x in [2.1, 4.9, 7.7, 10.5] {
        key(x, 1.9, 1.4);
        key(x, 4.1, 1.4);
    }
    key(3.8, 6.3, 6.4);
    if let Some(path) = pb.finish() {
        pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
    }
}
