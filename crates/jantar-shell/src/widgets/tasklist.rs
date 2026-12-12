//! The window list: a button per open window with its icon and title. A click activates
//! the window (minimizes it when it is the active one), the middle button closes it, the
//! right button opens its menu.

use std::collections::HashMap;
use std::path::PathBuf;

use jantar_config::{TaskDesktops, TaskOutputs, TasklistSettings};
use jantar_ui::{Button, Ctx, PointerEvent, Rect, Request, Response, Size, Style, Widget};
use tiny_skia::{Paint, Pixmap, PixmapPaint, Transform};

use super::{Task, Tasks};

pub struct Tasklist {
    tasks: Tasks,
    settings: TasklistSettings,
    /// Registry name of the panel's output (for `outputs = "current"`).
    output: u32,
    /// Desktop file IDs of the pinned programs (for `hide_pinned`).
    pinned: Vec<String>,
    /// Rendered icons by file and size (physical px).
    images: HashMap<(PathBuf, u32), Option<Pixmap>>,
    /// Keys of the buttons as last drawn, and where (physical px along the main axis).
    shown: Vec<(u64, u32, u32)>,
    hovered: Option<u64>,
    pressed: Option<(u64, Button)>,
}

impl Tasklist {
    pub fn new(tasks: Tasks, settings: TasklistSettings, output: u32, pinned: Vec<String>) -> Self {
        Self {
            tasks,
            settings,
            output,
            pinned,
            images: HashMap::new(),
            shown: Vec::new(),
            hovered: None,
            pressed: None,
        }
    }

    fn listed(&self, t: &Task) -> bool {
        (self.settings.outputs == TaskOutputs::All || t.outputs.contains(&self.output))
            && (self.settings.desktop == TaskDesktops::All || t.on_current_desktop)
            && !(self.settings.hide_pinned && t.app.as_ref().is_some_and(|a| self.pinned.contains(a)))
    }

    fn key_at(&self, ctx: &Ctx, rect: Rect, x: f32, y: f32) -> Option<u64> {
        let pos = if ctx.horizontal { x as u32 } else { y as u32 };
        let _ = rect;
        self.shown
            .iter()
            .find(|(_, start, len)| pos >= *start && pos < start + len)
            .map(|(k, ..)| *k)
    }
}

impl Widget for Tasklist {
    fn name(&self) -> &'static str {
        "tasklist"
    }

    fn size(&mut self, ctx: &mut Ctx) -> Size {
        let n = self.tasks.borrow().iter().filter(|t| self.listed(t)).count() as u32;
        let each = if self.settings.titles && ctx.horizontal {
            self.settings.max_width.get()
        } else {
            ctx.thickness
        };
        Size::UpTo(n * each)
    }

    fn draw(&mut self, ctx: &mut Ctx, pixmap: &mut Pixmap, rect: Rect) {
        self.shown.clear();
        let tasks = self.tasks.clone();
        let tasks = tasks.borrow();
        let list: Vec<&Task> = tasks.iter().filter(|t| self.listed(t)).collect();
        if list.is_empty() {
            return;
        }
        let (main, cross) = if ctx.horizontal {
            (rect.w, rect.h)
        } else {
            (rect.h, rect.w)
        };
        let max = (self.settings.max_width.get() as f32 * ctx.scale) as u32;
        let each = if self.settings.titles && ctx.horizontal {
            (main / list.len() as u32).min(max)
        } else {
            (main / list.len() as u32).min(cross)
        };
        if each == 0 {
            return;
        }
        let inset = (3.0 * ctx.scale) as u32;
        let icon_px = (cross as f32 * 0.55).round() as u32;
        // Titles only where a button is wide enough for an icon and a few letters.
        let with_title = self.settings.titles && ctx.horizontal && each >= cross * 2;
        let accent = ctx.theme.accent;
        for (i, t) in list.iter().enumerate() {
            let start = i as u32 * each;
            let (bx, by, bw, bh) = if ctx.horizontal {
                (rect.x + start, rect.y, each, rect.h)
            } else {
                (rect.x, rect.y + start, rect.w, each)
            };
            self.shown
                .push((t.key, if ctx.horizontal { bx } else { by }, each));
            // Background: active stronger, hovered lighter, minimized none.
            let alpha = match (t.activated, self.hovered == Some(t.key)) {
                (true, _) => 90,
                (false, true) => 50,
                (false, false) if !t.minimized => 22,
                _ => 0,
            };
            let pressed = self.pressed.is_some_and(|(k, _)| k == t.key);
            let alpha = if pressed { 130 } else { alpha };
            if alpha > 0
                && let Some(bg) = tiny_skia::Rect::from_xywh(
                    (bx + inset) as f32,
                    (by + inset) as f32,
                    bw.saturating_sub(2 * inset) as f32,
                    bh.saturating_sub(2 * inset) as f32,
                )
            {
                let mut paint = Paint::default();
                paint.set_color_rgba8(accent.r, accent.g, accent.b, alpha);
                pixmap.fill_rect(bg, &paint, Transform::identity(), None);
            }
            // The active window also gets a line on the screen side of the button.
            let inner = Rect {
                x: bx + inset,
                y: by + inset,
                w: bw.saturating_sub(2 * inset),
                h: bh.saturating_sub(2 * inset),
            }
            .strip(ctx.inner, (2.0 * ctx.scale).round() as u32);
            if t.activated
                && let Some(line) =
                    tiny_skia::Rect::from_xywh(inner.x as f32, inner.y as f32, inner.w as f32, inner.h as f32)
            {
                let mut paint = Paint::default();
                paint.set_color_rgba8(accent.r, accent.g, accent.b, 255);
                pixmap.fill_rect(line, &paint, Transform::identity(), None);
            }
            let icon_x = if with_title {
                bx + inset * 2
            } else {
                bx + (bw.saturating_sub(icon_px)) / 2
            };
            let icon_y = by + bh.saturating_sub(icon_px) / 2;
            let image = t.icon.as_ref().and_then(|p| {
                self.images
                    .entry((p.clone(), icon_px))
                    .or_insert_with(|| jantar_xdg::icons::render(p, icon_px))
                    .as_ref()
            });
            let opacity = if t.minimized { 0.55 } else { 1.0 };
            if let Some(img) = image {
                let paint = PixmapPaint {
                    opacity,
                    ..PixmapPaint::default()
                };
                pixmap.draw_pixmap(
                    icon_x as i32,
                    icon_y as i32,
                    img.as_ref(),
                    &paint,
                    Transform::identity(),
                    None,
                );
            } else {
                let st = Style {
                    font: &ctx.theme.font,
                    px: icon_px as f32 * 0.8,
                    color: ctx.theme.foreground,
                };
                let (lw, lh) = ctx.text.measure(&t.letter, &st);
                let clip = Rect {
                    x: icon_x,
                    y: by,
                    w: icon_px,
                    h: bh,
                };
                let x = icon_x as i32 + (icon_px as i32 - lw as i32) / 2;
                let y = by as i32 + (bh as i32 - lh as i32) / 2;
                ctx.text.draw(pixmap, &t.letter, &st, x, y, clip);
            }
            if with_title {
                let mut color = ctx.theme.foreground;
                if t.minimized {
                    color.a = (f32::from(color.a) * 0.6) as u8;
                }
                let st = Style {
                    font: &ctx.theme.font,
                    px: ctx.theme.font_size.get() as f32 * ctx.scale,
                    color,
                };
                let tx = icon_x + icon_px + inset * 2;
                let room = (bx + bw).saturating_sub(tx + inset * 2);
                let title = if t.title.is_empty() { &t.letter } else { &t.title };
                let text = ctx.text.ellipsize(title, &st, room);
                let (_, th) = ctx.text.measure(&text, &st);
                let clip = Rect {
                    x: tx,
                    y: by,
                    w: room,
                    h: bh,
                };
                let ty = by as i32 + (bh as i32 - th as i32) / 2;
                ctx.text.draw(pixmap, &text, &st, tx as i32, ty, clip);
            }
        }
        // Icons of windows that are gone are not kept.
        if self.images.len() > 64 {
            self.images.clear();
        }
    }

    fn pointer(&mut self, ctx: &mut Ctx, rect: Rect, ev: PointerEvent) -> Response {
        let (hovered, pressed) = (self.hovered, self.pressed);
        let mut request = None;
        match ev {
            PointerEvent::Enter => {}
            PointerEvent::Leave => (self.hovered, self.pressed) = (None, None),
            PointerEvent::Motion { x, y } => self.hovered = self.key_at(ctx, rect, x, y),
            PointerEvent::Press { button, x, y } => {
                let key = self.key_at(ctx, rect, x, y);
                if button == Button::Right {
                    if let Some(key) = key {
                        request = Some(Request::WindowMenu {
                            key,
                            x: x / ctx.scale,
                            y: y / ctx.scale,
                        });
                    }
                } else {
                    self.pressed = key.map(|k| (k, button));
                }
            }
            PointerEvent::Release { button, x, y } => {
                // Acts when released over the button it was pressed on.
                if let Some((key, b)) = self.pressed.take()
                    && b == button
                    && self.key_at(ctx, rect, x, y) == Some(key)
                {
                    request = Some(match button {
                        Button::Middle => Request::WindowClose(key),
                        _ => Request::WindowClick(key),
                    });
                }
            }
        }
        Response {
            redraw: (hovered, pressed) != (self.hovered, self.pressed),
            request,
        }
    }
}
