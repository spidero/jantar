//! The battery widget: a battery drawn in the theme's colours, filled to the charge, with
//! a bolt while charging and the accent colour when low; the percentage next to it. A
//! click opens a menu with the details and the power profile. Hidden without a battery.

use std::cell::RefCell;
use std::rc::Rc;

use jantar_config::BatterySettings;
use jantar_ui::{Button, Ctx, PointerEvent, Rect, Request, Response, Size, Widget};
use tiny_skia::{Color, FillRule, PathBuilder, Pixmap, Transform};

use super::basic::{paint, stroke, style};
use crate::battery::{BatState, Charge};

pub type Bat = Rc<RefCell<BatState>>;

pub struct Battery {
    state: Bat,
    settings: BatterySettings,
    hovered: bool,
    pressed: bool,
}

impl Battery {
    pub fn new(state: Bat, settings: BatterySettings) -> Self {
        Self {
            state,
            settings,
            hovered: false,
            pressed: false,
        }
    }

    fn label(&self, state: &BatState) -> Option<String> {
        self.settings.percent.then(|| format!("{}%", state.percent))
    }
}

impl Widget for Battery {
    fn name(&self) -> &'static str {
        "battery"
    }

    fn size(&mut self, ctx: &mut Ctx) -> Size {
        let state = self.state.borrow().clone();
        if !state.present {
            return Size::Fixed(0);
        }
        let icon = ctx.thickness;
        match self.label(&state) {
            Some(text) if ctx.horizontal => {
                let (w, _) = ctx.text.measure(&text, &style(ctx.theme, 1.0));
                // The icon, then the text, with the button's padding on the right.
                Size::Fixed(icon * 3 / 4 + w + 10)
            }
            _ => Size::Fixed(icon),
        }
    }

    fn draw(&mut self, ctx: &mut Ctx, pixmap: &mut Pixmap, rect: Rect) {
        let state = self.state.borrow().clone();
        if !state.present {
            return;
        }
        if self.hovered || self.pressed {
            super::basic::button_background(ctx, pixmap, rect, if self.pressed { 110 } else { 56 });
        }
        let fg = ctx.theme.foreground;
        let accent = ctx.theme.accent;
        let low = state.low(self.settings.low.get() as u8);
        let on = if low {
            Color::from_rgba8(accent.r, accent.g, accent.b, 255)
        } else {
            Color::from_rgba8(fg.r, fg.g, fg.b, fg.a)
        };
        let label = self.label(&state).filter(|_| ctx.horizontal);
        // The icon sits in a square at the start (all of it when there is no text).
        let side = if label.is_some() {
            (rect.h as f32 * 0.75).min(rect.w as f32)
        } else {
            rect.w.min(rect.h) as f32
        };
        let (cx, cy) = (
            rect.x as f32
                + if label.is_some() {
                    side * 0.5 + 4.0 * ctx.scale
                } else {
                    rect.w as f32 / 2.0
                },
            rect.y as f32 + rect.h as f32 / 2.0,
        );
        // The battery is 17 units tall (body and nub): most of the square.
        let unit = side * 0.8 / 17.0;
        cell(pixmap, cx, cy, unit, state.percent, on);
        if matches!(state.charge, Charge::Charging | Charge::Full) {
            let bg = ctx.theme.background;
            bolt(pixmap, cx, cy, unit, on, Color::from_rgba8(bg.r, bg.g, bg.b, 255));
        }
        if let Some(text) = label {
            let mut st = style(ctx.theme, ctx.scale);
            if low {
                st.color = accent;
            }
            let (_, th) = ctx.text.measure(&text, &st);
            let x = (cx + side * 0.45) as i32 + (2.0 * ctx.scale) as i32;
            let y = rect.y as i32 + (rect.h as i32 - th as i32) / 2;
            ctx.text.draw(pixmap, &text, &st, x, y, rect);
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
                request = Some(Request::BatteryMenu {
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

/// An upright battery: an outline with a nub on top, filled from the bottom to `percent`.
fn cell(pm: &mut Pixmap, cx: f32, cy: f32, u: f32, percent: u8, color: Color) {
    let (w, h) = (9.0 * u, 15.0 * u);
    let (x, y) = (cx - w / 2.0, cy - h / 2.0 + u);
    if let Some(body) = tiny_skia::Rect::from_xywh(x, y, w, h).map(PathBuilder::from_rect) {
        pm.stroke_path(
            &body,
            &paint(color),
            &stroke(1.3 * u),
            Transform::identity(),
            None,
        );
    }
    if let Some(nub) = tiny_skia::Rect::from_xywh(cx - 2.2 * u, y - 2.0 * u, 4.4 * u, 2.0 * u) {
        pm.fill_rect(nub, &paint(color), Transform::identity(), None);
    }
    // The charge, inside the outline with a small gap; at least a sliver when not empty.
    let inner = h - 3.4 * u;
    let filled = (inner * f32::from(percent) / 100.0).max(if percent > 0 { 0.8 * u } else { 0.0 });
    if let Some(fill) =
        tiny_skia::Rect::from_xywh(x + 1.7 * u, y + 1.7 * u + inner - filled, w - 3.4 * u, filled)
    {
        pm.fill_rect(fill, &paint(color), Transform::identity(), None);
    }
}

/// A lightning bolt over the battery: cut out in the panel colour with an outline, so it
/// shows on the filled part and on the empty one alike.
fn bolt(pm: &mut Pixmap, cx: f32, cy: f32, u: f32, color: Color, edge: Color) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx + 1.2 * u, cy - 5.0 * u);
    pb.line_to(cx - 3.0 * u, cy + 1.6 * u);
    pb.line_to(cx - 0.2 * u, cy + 1.6 * u);
    pb.line_to(cx - 1.2 * u, cy + 7.0 * u);
    pb.line_to(cx + 3.0 * u, cy - 0.2 * u);
    pb.line_to(cx + 0.2 * u, cy - 0.2 * u);
    pb.close();
    if let Some(path) = pb.finish() {
        pm.fill_path(
            &path,
            &paint(edge),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
        pm.stroke_path(
            &path,
            &paint(color),
            &stroke(0.9 * u),
            Transform::identity(),
            None,
        );
    }
}
