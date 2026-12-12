//! The desktop switcher: a button per virtual desktop with its name (its number unless
//! named), the active one in the accent colour, a dot under the names of the ones with
//! windows. A click
//! switches to the desktop, the wheel to the previous / next one.

use std::cell::RefCell;
use std::rc::Rc;

use jantar_ui::{Button, Ctx, PointerEvent, Rect, Request, Response, Size, Widget};
use tiny_skia::{Color, FillRule, PathBuilder, Pixmap, Transform};

use super::basic::{button_background, paint, style};

/// The desktops as the shell last saw them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeskState {
    /// Names in order; empty without the compositor's desktops protocol.
    pub names: Vec<String>,
    pub active: Option<usize>,
    /// Desktops with at least one window.
    pub occupied: Vec<bool>,
}

pub type Desks = Rc<RefCell<DeskState>>;

pub struct Desktops {
    state: Desks,
    /// Where the buttons were drawn (physical px along the main axis).
    shown: Vec<(u32, u32)>,
    hovered: Option<usize>,
}

impl Desktops {
    pub fn new(state: Desks) -> Self {
        Self {
            state,
            shown: Vec::new(),
            hovered: None,
        }
    }

    /// Main-axis size of each button (logical px).
    fn sizes(&self, ctx: &mut Ctx) -> Vec<u32> {
        let st = style(ctx.theme, 1.0);
        // The background is inset by 4 px on each side: a one-digit button still looks square.
        let square = ctx.thickness.saturating_sub(4);
        self.state
            .borrow()
            .names
            .iter()
            .map(|name| {
                if ctx.horizontal {
                    (ctx.text.measure(name, &st).0 + 16).max(square)
                } else {
                    square
                }
            })
            .collect()
    }

    fn index_at(&self, ctx: &Ctx, x: f32, y: f32) -> Option<usize> {
        let pos = if ctx.horizontal { x } else { y } as u32;
        self.shown
            .iter()
            .position(|&(start, len)| pos >= start && pos < start + len)
    }
}

impl Widget for Desktops {
    fn name(&self) -> &'static str {
        "desktops"
    }

    fn size(&mut self, ctx: &mut Ctx) -> Size {
        let sizes = self.sizes(ctx);
        if sizes.len() < 2 {
            return Size::Fixed(0);
        }
        Size::Fixed(sizes.iter().sum::<u32>() + 8)
    }

    fn draw(&mut self, ctx: &mut Ctx, pixmap: &mut Pixmap, rect: Rect) {
        self.shown.clear();
        let state = self.state.borrow().clone();
        if state.names.len() < 2 {
            return;
        }
        let st = style(ctx.theme, ctx.scale);
        let mut at = (if ctx.horizontal { rect.x } else { rect.y }) as f32 + 4.0 * ctx.scale;
        for (i, (name, size)) in state.names.iter().zip(self.sizes(ctx)).enumerate() {
            let len = size as f32 * ctx.scale;
            let start = at.round() as u32;
            let end = (at + len).round() as u32;
            at += len;
            let b = if ctx.horizontal {
                Rect {
                    x: start,
                    w: end - start,
                    ..rect
                }
            } else {
                Rect {
                    y: start,
                    h: end - start,
                    ..rect
                }
            };
            self.shown.push((start, end - start));
            let active = state.active == Some(i);
            if active || self.hovered == Some(i) {
                button_background(ctx, pixmap, b, if active { 150 } else { 56 });
            }
            let text = ctx
                .text
                .ellipsize(name, &st, b.w.saturating_sub((4.0 * ctx.scale) as u32));
            let (tw, th) = ctx.text.measure(&text, &st);
            let x = b.x as i32 + (b.w as i32 - tw as i32) / 2;
            let y = b.y as i32 + (b.h as i32 - th as i32) / 2;
            ctx.text.draw(pixmap, &text, &st, x, y, b);
            if state.occupied.get(i).copied().unwrap_or(false) {
                dot(ctx, pixmap, b, th);
            }
        }
    }

    fn pointer(&mut self, ctx: &mut Ctx, _: Rect, ev: PointerEvent) -> Response {
        let was = self.hovered;
        let mut request = None;
        match ev {
            PointerEvent::Enter => {}
            PointerEvent::Motion { x, y } => self.hovered = self.index_at(ctx, x, y),
            PointerEvent::Leave => self.hovered = None,
            PointerEvent::Press {
                button: Button::Left,
                x,
                y,
            } => request = self.index_at(ctx, x, y).map(Request::Desktop),
            PointerEvent::Press { .. } | PointerEvent::Release { .. } => {}
        }
        Response {
            redraw: was != self.hovered,
            request,
        }
    }

    fn scroll(&mut self, _: &mut Ctx, _: Rect, steps: i32) -> Response {
        Response {
            redraw: false,
            request: (steps != 0).then(|| Request::DesktopStep(steps.signum())),
        }
    }
}

/// A small dot under the name, inside the button's background: the desktop has windows.
fn dot(ctx: &Ctx, pixmap: &mut Pixmap, b: Rect, text_h: u32) {
    let r = 1.6 * ctx.scale;
    let (x, y) = (
        b.x as f32 + b.w as f32 / 2.0,
        b.y as f32 + (b.h + text_h) as f32 / 2.0 + 3.0 * ctx.scale,
    );
    let fg = ctx.theme.foreground;
    if let Some(path) = PathBuilder::from_circle(x, y, r) {
        let color = Color::from_rgba8(fg.r, fg.g, fg.b, fg.a);
        pixmap.fill_path(
            &path,
            &paint(color),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}
