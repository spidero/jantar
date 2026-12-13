//! The Bluetooth widget: the Bluetooth rune in the theme's colours, faint while the
//! adapter is off and in the accent colour while a device is connected; hidden without
//! an adapter. A click opens the Bluetooth popup.

use std::cell::RefCell;
use std::rc::Rc;

use jantar_ui::{Button, Ctx, PointerEvent, Rect, Request, Response, Size, Widget};
use tiny_skia::{Color, LineCap, LineJoin, PathBuilder, Pixmap, Stroke, Transform};

use super::basic::paint;
use crate::bluetooth::BtState;

pub type Bt = Rc<RefCell<BtState>>;

pub struct Bluetooth {
    state: Bt,
    hovered: bool,
    pressed: bool,
}

impl Bluetooth {
    pub fn new(state: Bt) -> Self {
        Self {
            state,
            hovered: false,
            pressed: false,
        }
    }
}

impl Widget for Bluetooth {
    fn name(&self) -> &'static str {
        "bluetooth"
    }

    fn size(&mut self, ctx: &mut Ctx) -> Size {
        if self.state.borrow().adapter {
            Size::Fixed(ctx.thickness)
        } else {
            Size::Fixed(0)
        }
    }

    fn draw(&mut self, ctx: &mut Ctx, pixmap: &mut Pixmap, rect: Rect) {
        let state = self.state.borrow();
        if !state.adapter {
            return;
        }
        if self.hovered || self.pressed {
            super::basic::button_background(ctx, pixmap, rect, if self.pressed { 110 } else { 56 });
        }
        let side = rect.w.min(rect.h) as f32 * 0.55;
        let (cx, cy) = (
            rect.x as f32 + rect.w as f32 / 2.0,
            rect.y as f32 + rect.h as f32 / 2.0,
        );
        let c = if state.powered && state.connected() {
            ctx.theme.accent
        } else {
            ctx.theme.foreground
        };
        let alpha = if state.powered { 1.0 } else { 0.4 };
        let color = Color::from_rgba8(c.r, c.g, c.b, (f32::from(c.a) * alpha) as u8);
        rune(pixmap, cx, cy, side / 12.0, color);
    }

    fn pointer(&mut self, ctx: &mut Ctx, _: Rect, ev: PointerEvent) -> Response {
        let _ = ctx;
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
                request = Some(Request::Bluetooth);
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

/// The Bluetooth rune centred at (`cx`, `cy`), 12 units high.
pub(crate) fn rune(pm: &mut Pixmap, cx: f32, cy: f32, u: f32, color: Color) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - 3.6 * u, cy - 3.0 * u);
    pb.line_to(cx + 3.4 * u, cy + 3.0 * u);
    pb.line_to(cx, cy + 6.0 * u);
    pb.line_to(cx, cy - 6.0 * u);
    pb.line_to(cx + 3.4 * u, cy - 3.0 * u);
    pb.line_to(cx - 3.6 * u, cy + 3.0 * u);
    if let Some(path) = pb.finish() {
        let stroke = Stroke {
            width: 1.5 * u,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pm.stroke_path(&path, &paint(color), &stroke, Transform::identity(), None);
    }
}
