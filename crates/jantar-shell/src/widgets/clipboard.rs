//! The clipboard widget: a clipboard drawn in the theme's colours. A click opens the
//! clipboard history popup.

use jantar_ui::{Button, Ctx, PointerEvent, Rect, Request, Response, Size, Widget};
use tiny_skia::{Color, FillRule, PathBuilder, Pixmap, Rect as SkRect, Stroke, Transform};

use super::basic::paint;

#[derive(Default)]
pub struct Clipboard {
    hovered: bool,
    pressed: bool,
}

impl Widget for Clipboard {
    fn name(&self) -> &'static str {
        "clipboard"
    }

    fn size(&mut self, ctx: &mut Ctx) -> Size {
        Size::Fixed(ctx.thickness)
    }

    fn draw(&mut self, ctx: &mut Ctx, pixmap: &mut Pixmap, rect: Rect) {
        if self.hovered || self.pressed {
            super::basic::button_background(ctx, pixmap, rect, if self.pressed { 110 } else { 56 });
        }
        let side = rect.w.min(rect.h) as f32 * 0.55;
        let (cx, cy) = (
            rect.x as f32 + rect.w as f32 / 2.0,
            rect.y as f32 + rect.h as f32 / 2.0,
        );
        let c = ctx.theme.foreground;
        board(pixmap, cx, cy, side / 12.0, Color::from_rgba8(c.r, c.g, c.b, c.a));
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
                request = Some(Request::Clipboard);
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

/// A clipboard centred at (`cx`, `cy`), 12 units high: the board's outline, the clip on
/// its top edge and three lines of text.
fn board(pm: &mut Pixmap, cx: f32, cy: f32, u: f32, color: Color) {
    let p = paint(color);
    let (w, h) = (9.0 * u, 11.0 * u);
    let (l, t) = (cx - w / 2.0, cy - h / 2.0 + 0.5 * u);
    if let Some(outline) = crate::render::rounded_path(l, t, w, h, 1.3 * u) {
        let stroke = Stroke {
            width: (1.1 * u).max(1.0),
            ..Stroke::default()
        };
        pm.stroke_path(&outline, &p, &stroke, Transform::identity(), None);
    }
    let mut pb = PathBuilder::new();
    // The clip, over the top edge.
    if let Some(r) = SkRect::from_xywh(cx - 2.4 * u, t - 1.2 * u, 4.8 * u, 2.6 * u) {
        pb.push_rect(r);
    }
    // Lines of text, the last one shorter.
    for (i, len) in [5.4, 5.4, 3.4].into_iter().enumerate() {
        let y = t + 4.0 * u + i as f32 * 2.2 * u;
        if let Some(r) = SkRect::from_xywh(l + 1.8 * u, y, len * u, 0.9 * u) {
            pb.push_rect(r);
        }
    }
    if let Some(path) = pb.finish() {
        pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
    }
}
