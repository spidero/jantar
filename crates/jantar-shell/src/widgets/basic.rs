use jantar_config::Theme;
use jantar_ui::{Button, Ctx, PointerEvent, Rect, Request, Response, Size, Style, Widget};
use tiny_skia::{Paint, Pixmap, Transform};

/// Flexible empty space, e.g. to push the clock to the end of the panel.
pub struct Spacer;

impl Widget for Spacer {
    fn name(&self) -> &'static str {
        "spacer"
    }

    fn size(&mut self, _: &mut Ctx) -> Size {
        Size::Flex
    }

    fn draw(&mut self, _: &mut Ctx, _: &mut Pixmap, _: Rect) {}
}

/// Application menu button.
#[derive(Default)]
pub struct Launcher {
    hovered: bool,
    pressed: bool,
}

impl Launcher {
    fn label(ctx: &Ctx) -> &'static str {
        if ctx.horizontal {
            "\u{25c6} Jantar"
        } else {
            "\u{25c6}"
        }
    }
}

/// Theme text style at `scale` (physical pixels per logical pixel).
pub fn style(theme: &Theme, scale: f32) -> Style<'_> {
    Style {
        font: &theme.font,
        px: theme.font_size.get() as f32 * scale,
        color: theme.foreground,
    }
}

impl Widget for Launcher {
    fn name(&self) -> &'static str {
        "launcher"
    }

    fn size(&mut self, ctx: &mut Ctx) -> Size {
        // Measured at scale 1: sizes are in logical pixels.
        let label = Self::label(ctx);
        let (w, h) = ctx.text.measure(label, &style(ctx.theme, 1.0));
        let pad = 24;
        Size::Fixed(if ctx.horizontal { w + pad } else { h + pad / 2 })
    }

    fn draw(&mut self, ctx: &mut Ctx, pixmap: &mut Pixmap, rect: Rect) {
        // Accent-tinted button background with a small inset.
        let inset = (4.0 * ctx.scale) as u32;
        if let Some(bg) = tiny_skia::Rect::from_xywh(
            (rect.x + inset) as f32,
            (rect.y + inset) as f32,
            rect.w.saturating_sub(2 * inset) as f32,
            rect.h.saturating_sub(2 * inset) as f32,
        ) {
            let a = ctx.theme.accent;
            let mut paint = Paint::default();
            // Stronger under the pointer and while pressed.
            let alpha = if self.pressed {
                140
            } else if self.hovered {
                96
            } else {
                56
            };
            paint.set_color_rgba8(a.r, a.g, a.b, alpha);
            pixmap.fill_rect(bg, &paint, Transform::identity(), None);
        }
        let label = Self::label(ctx);
        let st = style(ctx.theme, ctx.scale);
        let (tw, th) = ctx.text.measure(label, &st);
        let x = rect.x as i32 + (rect.w as i32 - tw as i32) / 2;
        let y = rect.y as i32 + (rect.h as i32 - th as i32) / 2;
        ctx.text.draw(pixmap, label, &st, x, y, rect);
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
                // On press, as menus usually open: no wait for the release.
                request = Some(Request::AppMenu);
            }
            PointerEvent::Release {
                button: Button::Left, ..
            } => self.pressed = false,
            _ => {}
        }
        Response {
            redraw: (hovered, pressed) != (self.hovered, self.pressed),
            request,
        }
    }
}
