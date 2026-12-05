//! Pinned applications (`[panel.widget.pinned] apps`): one square button per program.
//! A click starts it, the right button opens its menu (unpin).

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
    /// Rendered icons and the size they were rendered at (physical px).
    images: Vec<Option<Pixmap>>,
    image_px: u32,
    hovered: Option<usize>,
    pressed: Option<usize>,
}

impl Pinned {
    pub fn new(apps: Vec<PinnedApp>) -> Self {
        Self {
            apps,
            images: Vec::new(),
            image_px: 0,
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
        let inset = (4.0 * ctx.scale) as u32;
        for i in 0..self.apps.len() {
            let off = i as u32 * cell;
            let (cx, cy) = if ctx.horizontal {
                (rect.x + off, rect.y)
            } else {
                (rect.x, rect.y + off)
            };
            let alpha = if self.pressed == Some(i) {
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
    }

    fn pointer(&mut self, ctx: &mut Ctx, rect: Rect, ev: PointerEvent) -> Response {
        let (hovered, pressed) = (self.hovered, self.pressed);
        let mut request = None;
        match ev {
            PointerEvent::Enter => {}
            PointerEvent::Leave => (self.hovered, self.pressed) = (None, None),
            PointerEvent::Motion { x, y } => self.hovered = self.index_at(ctx, rect, x, y),
            PointerEvent::Press { button, x, y } => {
                let i = self.index_at(ctx, rect, x, y);
                match button {
                    Button::Left => self.pressed = i,
                    Button::Right => {
                        if let Some(i) = i {
                            request = Some(Request::AppItemMenu {
                                id: self.apps[i].id.clone(),
                                x: x / ctx.scale,
                                y: y / ctx.scale,
                            });
                        }
                    }
                    Button::Middle => {}
                }
            }
            PointerEvent::Release {
                button: Button::Left,
                x,
                y,
            } => {
                // Started when released over the button it was pressed on.
                if let Some(i) = self.pressed.take()
                    && self.index_at(ctx, rect, x, y) == Some(i)
                {
                    request = Some(Request::Launch(self.apps[i].id.clone()));
                }
            }
            PointerEvent::Release { .. } => {}
        }
        Response {
            redraw: (hovered, pressed) != (self.hovered, self.pressed),
            request,
        }
    }
}
