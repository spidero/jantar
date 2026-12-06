use jantar_config::Theme;
use jantar_ui::{Button, Ctx, PointerEvent, Rect, Request, Response, Size, Style, Widget};
use tiny_skia::{Color, LineCap, Paint, Pixmap, PixmapPaint, Stroke, Transform};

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

/// A name in `panel.widgets` that is not a widget (a warning was logged on reading).
pub struct Unknown;

impl Widget for Unknown {
    fn name(&self) -> &'static str {
        "unknown"
    }

    fn size(&mut self, _: &mut Ctx) -> Size {
        Size::Fixed(0)
    }

    fn draw(&mut self, _: &mut Ctx, _: &mut Pixmap, _: Rect) {}
}

/// The Jantar logo (a drop of amber, made with Recraft), also installed as the
/// `jantar` icon.
const LOGO: &[u8] = include_bytes!("../../../../dist/icons/jantar.svg");

/// Application menu button: the logo, and "Jantar" on a horizontal panel.
#[derive(Default)]
pub struct Launcher {
    hovered: bool,
    pressed: bool,
    /// The logo rendered at this size (physical px).
    logo: Option<(u32, Option<Pixmap>)>,
}

const LABEL: &str = "Jantar";

/// A button's accent-tinted background (`alpha` 0-255) with a small inset.
pub fn button_background(ctx: &Ctx, pixmap: &mut Pixmap, rect: Rect, alpha: u8) {
    let inset = (4.0 * ctx.scale) as u32;
    if let Some(bg) = tiny_skia::Rect::from_xywh(
        (rect.x + inset) as f32,
        (rect.y + inset) as f32,
        rect.w.saturating_sub(2 * inset) as f32,
        rect.h.saturating_sub(2 * inset) as f32,
    ) {
        let a = ctx.theme.accent;
        let mut paint = Paint::default();
        paint.set_color_rgba8(a.r, a.g, a.b, alpha);
        pixmap.fill_rect(bg, &paint, Transform::identity(), None);
    }
}

/// The logo's size (logical px) on a panel `thickness` px thick.
fn logo_size(thickness: u32) -> u32 {
    (thickness as f32 * 0.6).round() as u32
}

impl Launcher {
    fn logo(&mut self, px: u32) -> Option<&Pixmap> {
        if self.logo.as_ref().is_none_or(|(size, _)| *size != px) {
            self.logo = Some((px, jantar_xdg::icons::render_svg_data(LOGO, px)));
        }
        self.logo.as_ref().and_then(|(_, p)| p.as_ref())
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
        // Logical pixels: the logo square, plus the label on a horizontal panel.
        if !ctx.horizontal {
            return Size::Fixed(ctx.thickness);
        }
        let (w, _) = ctx.text.measure(LABEL, &style(ctx.theme, 1.0));
        Size::Fixed(12 + logo_size(ctx.thickness) + 8 + w + 14)
    }

    fn draw(&mut self, ctx: &mut Ctx, pixmap: &mut Pixmap, rect: Rect) {
        // Accent-tinted button background, stronger under the pointer and while pressed.
        let alpha = if self.pressed {
            140
        } else if self.hovered {
            96
        } else {
            56
        };
        button_background(ctx, pixmap, rect, alpha);
        // The same logo size as `size` reserved, in physical px.
        let logo_px = (logo_size(ctx.thickness) as f32 * ctx.scale).round() as u32;
        let (lx, ly) = if ctx.horizontal {
            (
                rect.x + (12.0 * ctx.scale) as u32,
                rect.y + (rect.h - logo_px) / 2,
            )
        } else {
            (
                rect.x + (rect.w - logo_px) / 2,
                rect.y + (rect.h.saturating_sub(logo_px)) / 2,
            )
        };
        if let Some(logo) = self.logo(logo_px) {
            pixmap.draw_pixmap(
                lx as i32,
                ly as i32,
                logo.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
        if ctx.horizontal {
            let st = style(ctx.theme, ctx.scale);
            let (_, th) = ctx.text.measure(LABEL, &st);
            let x = (lx + logo_px) as i32 + (8.0 * ctx.scale).round() as i32;
            let y = rect.y as i32 + (rect.h as i32 - th as i32) / 2;
            ctx.text.draw(pixmap, LABEL, &st, x, y, rect);
        }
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

/// An anti-aliased paint of `color`.
pub fn paint(color: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(color);
    p.anti_alias = true;
    p
}

/// A stroke with round ends.
pub fn stroke(width: f32) -> Stroke {
    Stroke {
        width,
        line_cap: LineCap::Round,
        ..Stroke::default()
    }
}
