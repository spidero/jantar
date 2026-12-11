use jantar_config::{LauncherSettings, Theme};
use jantar_ui::{Button, Ctx, PointerEvent, Rect, Request, Response, Side, Size, Style, Widget};
use tiny_skia::{Color, FillRule, LineCap, Paint, PathBuilder, Pixmap, PixmapPaint, Stroke, Transform};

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

/// Application menu button: the logo (bigger than the panel is thick, it sticks out
/// towards the screen), and "Jantar" next to it when asked for on a horizontal panel.
pub struct Launcher {
    hovered: bool,
    pressed: bool,
    /// Configured logo size and label (logical px).
    size: u32,
    label: bool,
    /// The logo rendered at this size (physical px).
    logo: Option<(u32, Option<Pixmap>)>,
}

const LABEL: &str = "Jantar";
/// Room between the logo and the screen edge (logical px).
const MARGIN: u32 = 4;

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

/// How far a logo of `size` sticks out of a panel `thickness` thick (logical px): the
/// panel makes that much transparent room for it.
pub fn launcher_overhang(size: u32, thickness: u32) -> u32 {
    (size + MARGIN).saturating_sub(thickness)
}

/// Where a `logo` px square goes in `rect` (a slot of a panel whose screen side faces
/// away from `inner`): centred when it fits, else `margin` px from the screen edge,
/// reaching out of the rect towards the screen. Physical px.
fn logo_place(rect: Rect, inner: Side, logo: u32, margin: u32, horizontal: bool) -> (i32, i32) {
    let (x, y, w, h) = (rect.x as i32, rect.y as i32, rect.w as i32, rect.h as i32);
    let (l, m) = (logo as i32, margin as i32);
    let mid_x = x + (w - l) / 2;
    let mid_y = y + (h - l) / 2;
    let fits = if horizontal {
        l + 2 * m <= h
    } else {
        l + 2 * m <= w
    };
    if fits {
        return (mid_x, mid_y);
    }
    match inner {
        Side::Top => (mid_x, y + h - m - l),
        Side::Bottom => (mid_x, y + m),
        Side::Left => (x + w - m - l, mid_y),
        Side::Right => (x + m, mid_y),
    }
}

impl Launcher {
    pub fn new(cfg: &LauncherSettings) -> Self {
        Self {
            hovered: false,
            pressed: false,
            size: cfg.size.get(),
            label: cfg.label,
            logo: None,
        }
    }

    /// The logo's size (logical px): the configured one, as far as the panel and its room
    /// let it.
    fn logo_size(&self, ctx: &Ctx) -> u32 {
        let room = (ctx.room as f32 / ctx.scale).floor() as u32;
        self.size
            .min((ctx.thickness + room).saturating_sub(MARGIN))
            .max(8)
    }

    fn with_label(&self, ctx: &Ctx) -> bool {
        self.label && ctx.horizontal
    }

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
        // Logical pixels along the panel: the logo with some air, plus the label.
        let logo = self.logo_size(ctx);
        if self.with_label(ctx) {
            let (w, _) = ctx.text.measure(LABEL, &style(ctx.theme, 1.0));
            return Size::Fixed(12 + logo.min(ctx.thickness) + 8 + w + 14);
        }
        Size::Fixed((logo + 12).max(ctx.thickness))
    }

    fn draw(&mut self, ctx: &mut Ctx, pixmap: &mut Pixmap, rect: Rect) {
        let alpha = if self.pressed {
            140
        } else if self.hovered {
            96
        } else {
            56
        };
        let margin = (MARGIN as f32 * ctx.scale).round() as u32;
        if self.with_label(ctx) {
            // A button: tinted background, the logo inside the panel, the name.
            button_background(ctx, pixmap, rect, alpha);
            let logo_px = (self.logo_size(ctx).min(ctx.thickness.saturating_sub(2 * MARGIN)) as f32
                * ctx.scale)
                .round() as u32;
            let lx = rect.x as i32 + (12.0 * ctx.scale) as i32;
            let ly = rect.y as i32 + (rect.h as i32 - logo_px as i32) / 2;
            if let Some(logo) = self.logo(logo_px) {
                pixmap.draw_pixmap(
                    lx,
                    ly,
                    logo.as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    None,
                );
            }
            let st = style(ctx.theme, ctx.scale);
            let (_, th) = ctx.text.measure(LABEL, &st);
            let x = lx + logo_px as i32 + (8.0 * ctx.scale).round() as i32;
            let y = rect.y as i32 + (rect.h as i32 - th as i32) / 2;
            ctx.text.draw(pixmap, LABEL, &st, x, y, rect);
            return;
        }
        // The logo alone, with a soft accent glow under the pointer.
        let logo_px = (self.logo_size(ctx) as f32 * ctx.scale).round() as u32;
        let (lx, ly) = logo_place(rect, ctx.inner, logo_px, margin, ctx.horizontal);
        if self.hovered || self.pressed {
            let r = logo_px as f32 / 2.0;
            if let Some(glow) = PathBuilder::from_circle(lx as f32 + r, ly as f32 + r, r + 2.0 * ctx.scale) {
                let a = ctx.theme.accent;
                let mut p = paint(Color::from_rgba8(a.r, a.g, a.b, alpha));
                p.anti_alias = true;
                pixmap.fill_path(&glow, &p, FillRule::Winding, Transform::identity(), None);
            }
        }
        if let Some(logo) = self.logo(logo_px) {
            pixmap.draw_pixmap(
                lx,
                ly,
                logo.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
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
