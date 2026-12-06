//! Pinned applications (`[panel.widget.pinned] apps`): one square button per program.
//! A click brings up its window (starts it when it has none), the middle button starts
//! another one, the right button opens its menu (unpin). Dots show its open windows.

use std::path::PathBuf;

use jantar_ui::{Button, Ctx, PointerEvent, Rect, Request, Response, Size, Style, Widget};
use tiny_skia::{Paint, Pixmap, PixmapPaint, Transform};

/// A pinned program as the panel shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct PinnedApp {
    /// Desktop file ID.
    pub id: String,
    /// The icon file (looked up in the icon theme when the panel is built).
    pub icon: Option<PathBuf>,
    /// Its first letter, shown when there is no icon.
    pub letter: String,
}

pub struct Pinned {
    apps: Vec<PinnedApp>,
    tasks: super::Tasks,
    /// Rendered icons and the size they were rendered at (physical px).
    images: Vec<Option<Pixmap>>,
    image_px: u32,
    /// The same at the largest magnified size (rendered when magnification is on).
    big: Vec<Option<Pixmap>>,
    big_px: u32,
    /// The pointer along the panel (physical px), for the magnification.
    pointer: Option<f32>,
    hovered: Option<usize>,
    pressed: Option<(usize, Button)>,
}

impl Pinned {
    pub fn new(apps: Vec<PinnedApp>, tasks: super::Tasks) -> Self {
        Self {
            apps,
            tasks,
            images: Vec::new(),
            image_px: 0,
            big: Vec::new(),
            big_px: 0,
            pointer: None,
            hovered: None,
            pressed: None,
        }
    }

    /// The button under `(x, y)` (physical px of the panel) in `rect`.
    fn index_at(&self, ctx: &Ctx, rect: Rect, x: f32, y: f32) -> Option<usize> {
        let (pos, cell) = if ctx.horizontal {
            (x - rect.x as f32, rect.h as f32)
        } else {
            (y - rect.y as f32, rect.w as f32)
        };
        if pos < 0.0 || cell <= 0.0 {
            return None;
        }
        let i = (pos / cell) as usize;
        (i < self.apps.len()).then_some(i)
    }
}

impl Widget for Pinned {
    fn name(&self) -> &'static str {
        "pinned"
    }

    fn size(&mut self, ctx: &mut Ctx) -> Size {
        // Square buttons as thick as the panel.
        Size::Fixed(ctx.thickness * self.apps.len() as u32)
    }

    fn draw(&mut self, ctx: &mut Ctx, pixmap: &mut Pixmap, rect: Rect) {
        let cell = if ctx.horizontal { rect.h } else { rect.w };
        let icon_px = (cell as f32 * 0.6).round() as u32;
        if icon_px != self.image_px || self.images.len() != self.apps.len() {
            self.image_px = icon_px;
            self.images = self
                .apps
                .iter()
                .map(|a| {
                    a.icon
                        .as_ref()
                        .and_then(|p| jantar_xdg::icons::render(p, icon_px))
                })
                .collect();
        }
        let magnify = ctx.magnify;
        if let Some(m) = magnify {
            let big_px = (icon_px as f32 * m.scale).round() as u32;
            if big_px != self.big_px || self.big.len() != self.apps.len() {
                self.big_px = big_px;
                self.big = self
                    .apps
                    .iter()
                    .map(|a| a.icon.as_ref().and_then(|p| jantar_xdg::icons::render(p, big_px)))
                    .collect();
            }
        }
        let inset = (4.0 * ctx.scale) as u32;
        // Magnified icons are drawn after the others, so they cover their neighbours.
        let mut grown = Vec::new();
        for i in 0..self.apps.len() {
            let off = i as u32 * cell;
            let (cx, cy) = if ctx.horizontal {
                (rect.x + off, rect.y)
            } else {
                (rect.x, rect.y + off)
            };
            let alpha = if self.pressed.is_some_and(|(p, _)| p == i) {
                110
            } else if self.hovered == Some(i) {
                64
            } else {
                0
            };
            if alpha > 0
                && let Some(bg) = tiny_skia::Rect::from_xywh(
                    (cx + inset) as f32,
                    (cy + inset) as f32,
                    cell.saturating_sub(2 * inset) as f32,
                    cell.saturating_sub(2 * inset) as f32,
                )
            {
                let a = ctx.theme.accent;
                let mut paint = Paint::default();
                paint.set_color_rgba8(a.r, a.g, a.b, alpha);
                pixmap.fill_rect(bg, &paint, Transform::identity(), None);
            }
            // Up to three dots for its open windows, on the screen side.
            let open = self
                .tasks
                .borrow()
                .iter()
                .filter(|t| t.app.as_deref() == Some(self.apps[i].id.as_str()))
                .count()
                .min(3) as u32;
            if open > 0 {
                let a = ctx.theme.accent;
                let mut paint = Paint::default();
                paint.set_color_rgba8(a.r, a.g, a.b, 255);
                paint.anti_alias = true;
                let r = (2.0 * ctx.scale).max(1.5);
                let gap = r * 3.0;
                let first = -(open as f32 - 1.0) * gap / 2.0;
                for d in 0..open {
                    let off = first + d as f32 * gap;
                    // Along the panel's side that faces the screen.
                    let (mid, near, far) = (
                        cell as f32 / 2.0 + off,
                        inset as f32 + r,
                        cell as f32 - inset as f32 - r,
                    );
                    let (x, y) = match ctx.inner {
                        jantar_ui::Side::Top => (cx as f32 + mid, cy as f32 + near),
                        jantar_ui::Side::Bottom => (cx as f32 + mid, cy as f32 + far),
                        jantar_ui::Side::Left => (cx as f32 + near, cy as f32 + mid),
                        jantar_ui::Side::Right => (cx as f32 + far, cy as f32 + mid),
                    };
                    if let Some(path) = tiny_skia::PathBuilder::from_circle(x, y, r) {
                        pixmap.fill_path(
                            &path,
                            &paint,
                            tiny_skia::FillRule::Winding,
                            Transform::identity(),
                            None,
                        );
                    }
                }
            }
            let along = if ctx.horizontal { cx } else { cy } as f32 + cell as f32 / 2.0;
            let s = match (magnify, self.pointer) {
                (Some(m), Some(p)) => grow(m, (p - along).abs() / cell as f32),
                _ => 1.0,
            };
            let size = (icon_px as f32 * s).round() as u32;
            if size > icon_px && self.big.get(i).is_some_and(Option::is_some) {
                grown.push((i, cx, cy, size));
                continue;
            }
            if let Some(img) = &self.images[i] {
                pixmap.draw_pixmap(
                    (cx + (cell - img.width()) / 2) as i32,
                    (cy + (cell - img.height()) / 2) as i32,
                    img.as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    None,
                );
            } else {
                let st = Style {
                    font: &ctx.theme.font,
                    px: icon_px as f32 * 0.8,
                    color: ctx.theme.foreground,
                };
                let letter = &self.apps[i].letter;
                let (tw, th) = ctx.text.measure(letter, &st);
                let clip = Rect {
                    x: cx,
                    y: cy,
                    w: cell,
                    h: cell,
                };
                let x = cx as i32 + (cell as i32 - tw as i32) / 2;
                let y = cy as i32 + (cell as i32 - th as i32) / 2;
                ctx.text.draw(pixmap, letter, &st, x, y, clip);
            }
        }
        for (i, cx, cy, size) in grown {
            let Some(img) = self.big.get(i).and_then(Option::as_ref) else {
                continue;
            };
            // Centred on its cell along the panel, its base where the normal icon's is,
            // growing towards the screen.
            let (cell_f, icon_f, size_f) = (cell as f32, icon_px as f32, size as f32);
            let mid = (cell_f - size_f) / 2.0;
            let near = (cell_f - icon_f) / 2.0;
            let far = (cell_f + icon_f) / 2.0 - size_f;
            let (x, y) = match ctx.inner {
                jantar_ui::Side::Top => (cx as f32 + mid, cy as f32 + far),
                jantar_ui::Side::Bottom => (cx as f32 + mid, cy as f32 + near),
                jantar_ui::Side::Left => (cx as f32 + far, cy as f32 + mid),
                jantar_ui::Side::Right => (cx as f32 + near, cy as f32 + mid),
            };
            let k = size_f / img.width() as f32;
            let paint = PixmapPaint {
                quality: tiny_skia::FilterQuality::Bilinear,
                ..PixmapPaint::default()
            };
            pixmap.draw_pixmap(
                0,
                0,
                img.as_ref(),
                &paint,
                Transform::from_row(k, 0.0, 0.0, k, x, y),
                None,
            );
        }
    }

    fn pointer(&mut self, ctx: &mut Ctx, rect: Rect, ev: PointerEvent) -> Response {
        let (hovered, pressed) = (self.hovered, self.pressed);
        let mut request = None;
        // The icons' sizes follow the pointer.
        let mut magnified = false;
        match ev {
            PointerEvent::Scroll { .. } => {}
            PointerEvent::Enter => {}
            PointerEvent::Leave => {
                (self.hovered, self.pressed) = (None, None);
                if self.pointer.take().is_some() && ctx.magnify.is_some() {
                    magnified = true;
                }
            }
            PointerEvent::Motion { x, y } => {
                self.hovered = self.index_at(ctx, rect, x, y);
                if let Some(m) = ctx.magnify {
                    // Redraw only while some icon is (or was) grown: within `range` cells
                    // of the widget.
                    let (start, len, cell) = if ctx.horizontal {
                        (rect.x as f32, rect.w as f32, rect.h as f32)
                    } else {
                        (rect.y as f32, rect.h as f32, rect.w as f32)
                    };
                    let reach = m.range as f32 * cell;
                    let near = |p: f32| p > start - reach && p < start + len + reach;
                    let p = if ctx.horizontal { x } else { y };
                    magnified = near(p) || self.pointer.is_some_and(near);
                    self.pointer = Some(p);
                }
            }
            PointerEvent::Press { button, x, y } => {
                let i = self.index_at(ctx, rect, x, y);
                match button {
                    Button::Left | Button::Middle => self.pressed = i.map(|i| (i, button)),
                    Button::Right => {
                        if let Some(i) = i {
                            request = Some(Request::AppItemMenu {
                                id: self.apps[i].id.clone(),
                                x: x / ctx.scale,
                                y: y / ctx.scale,
                            });
                        }
                    }
                }
            }
            PointerEvent::Release { button, x, y } => {
                // Acts when released over the button it was pressed on.
                if let Some((i, b)) = self.pressed.take()
                    && b == button
                    && self.index_at(ctx, rect, x, y) == Some(i)
                {
                    let id = self.apps[i].id.clone();
                    request = Some(if button == Button::Middle {
                        Request::Launch(id)
                    } else {
                        Request::AppClick(id)
                    });
                }
            }
        }
        Response {
            redraw: magnified || (hovered, pressed) != (self.hovered, self.pressed),
            request,
        }
    }
}

/// Size of an icon `d` cells from the pointer, relative to normal: the full scale under
/// the pointer, falling smoothly (a cosine) to 1 at `range` cells.
fn grow(m: jantar_ui::Magnify, d: f32) -> f32 {
    let range = m.range.max(1) as f32;
    if d >= range {
        return 1.0;
    }
    let k = 0.5 * (1.0 + (std::f32::consts::PI * d / range).cos());
    1.0 + (m.scale - 1.0) * k
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_grow_near_the_pointer() {
        let m = jantar_ui::Magnify {
            scale: 2.0,
            range: 2,
            room: 0,
        };
        assert!((grow(m, 0.0) - 2.0).abs() < 1e-5);
        assert!((grow(m, 1.0) - 1.5).abs() < 1e-5);
        assert_eq!(grow(m, 2.0), 1.0);
        assert_eq!(grow(m, 5.0), 1.0);
    }
}
