//! The removable disks widget: a USB stick drawn in the theme's colours, in the accent
//! colour while one of the disks is mounted (it has to be ejected before it is pulled
//! out); hidden while no removable disk is plugged in. A click opens the disks popup.

use std::cell::RefCell;
use std::rc::Rc;

use jantar_ui::{Button, Ctx, PointerEvent, Rect, Request, Response, Size, Widget};
use tiny_skia::{Color, FillRule, PathBuilder, Pixmap, Rect as SkRect, Transform};

use super::basic::paint;
use crate::disks::Disk;

pub type List = Rc<RefCell<Vec<Disk>>>;

pub struct Disks {
    disks: List,
    hovered: bool,
    pressed: bool,
}

impl Disks {
    pub fn new(disks: List) -> Self {
        Self {
            disks,
            hovered: false,
            pressed: false,
        }
    }
}

impl Widget for Disks {
    fn name(&self) -> &'static str {
        "disks"
    }

    fn size(&mut self, ctx: &mut Ctx) -> Size {
        if self.disks.borrow().is_empty() {
            Size::Fixed(0)
        } else {
            Size::Fixed(ctx.thickness)
        }
    }

    fn draw(&mut self, ctx: &mut Ctx, pixmap: &mut Pixmap, rect: Rect) {
        let disks = self.disks.borrow();
        if disks.is_empty() {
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
        let c = if disks.iter().any(|d| d.mounted.is_some()) {
            ctx.theme.accent
        } else {
            ctx.theme.foreground
        };
        stick(pixmap, cx, cy, side / 12.0, Color::from_rgba8(c.r, c.g, c.b, c.a));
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
                request = Some(Request::Disks);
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

/// A USB stick standing upright, centred at (`cx`, `cy`), 12 units high: the body with
/// the plug on top and the plug's two holes cut out.
pub(crate) fn stick(pm: &mut Pixmap, cx: f32, cy: f32, u: f32, color: Color) {
    let mut pb = PathBuilder::new();
    // The body (rounded at the bottom).
    let (bw, top, bottom, r) = (6.0 * u, cy - 1.0 * u, cy + 6.0 * u, 1.4 * u);
    let (l, rt) = (cx - bw / 2.0, cx + bw / 2.0);
    pb.move_to(l, top);
    pb.line_to(rt, top);
    pb.line_to(rt, bottom - r);
    pb.quad_to(rt, bottom, rt - r, bottom);
    pb.line_to(l + r, bottom);
    pb.quad_to(l, bottom, l, bottom - r);
    pb.close();
    // The plug: an outline, narrower than the body.
    let (pw, ptop) = (4.0 * u, cy - 6.0 * u);
    if let Some(rect) = SkRect::from_ltrb(cx - pw / 2.0, ptop, cx + pw / 2.0, top - 0.6 * u) {
        pb.push_rect(rect);
    }
    if let Some(rect) = SkRect::from_ltrb(
        cx - pw / 2.0 + 0.9 * u,
        ptop + 0.9 * u,
        cx + pw / 2.0 - 0.9 * u,
        top - 1.5 * u,
    ) {
        pb.push_rect(rect);
    }
    if let Some(path) = pb.finish() {
        pm.fill_path(
            &path,
            &paint(color),
            FillRule::EvenOdd,
            Transform::identity(),
            None,
        );
    }
}
