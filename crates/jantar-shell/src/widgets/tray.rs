//! The system tray widget: the StatusNotifierItem icons in a row (see `tray.rs`). A
//! left click is the item's main action, the middle button its second one, the right
//! button its menu; the wheel goes to the item.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use jantar_ui::{Button, Ctx, PointerEvent, Rect, Request, Response, Size, Widget};
use jantar_xdg::icons::Icons;
use tiny_skia::{Pixmap, PixmapPaint, Transform};

use super::basic::button_background;
use super::plugin::IconTheme;
use crate::tray::{Icon, TrayItem};

pub type Items = Rc<RefCell<Vec<TrayItem>>>;

pub struct Tray {
    items: Items,
    icons: IconTheme,
    /// Rendered icons by item: what they were made from, their size and the pixmap.
    cache: HashMap<String, (Icon, u32, Option<Pixmap>)>,
    hovered: Option<usize>,
    pressed: Option<usize>,
}

impl Tray {
    pub fn new(items: Items, icons: IconTheme) -> Self {
        Self {
            items,
            icons,
            cache: HashMap::new(),
            hovered: None,
            pressed: None,
        }
    }

    /// Icon size and the place each item takes along the panel (logical px).
    fn metrics(thickness: u32) -> (u32, u32) {
        let icon = (thickness as f32 * 0.5).round() as u32;
        (icon, icon + 10)
    }

    /// The item under (x, y) (physical px).
    fn index(&self, ctx: &Ctx, rect: Rect, x: f32, y: f32) -> Option<usize> {
        let slot = Self::metrics(ctx.thickness).1 as f32 * ctx.scale;
        let along = if ctx.horizontal {
            x - rect.x as f32
        } else {
            y - rect.y as f32
        };
        let i = (along / slot).floor();
        (i >= 0.0 && (i as usize) < self.items.borrow().len()).then_some(i as usize)
    }

    fn icon(&mut self, item: &TrayItem, px: u32) -> Option<&Pixmap> {
        let stale = self
            .cache
            .get(&item.key)
            .is_none_or(|(icon, size, _)| *icon != item.icon || *size != px);
        if stale {
            let pm = match &item.icon {
                Icon::None => None,
                Icon::Picture(w, h, rgba) => crate::render::picture(*w, *h, rgba, px),
                Icon::Name(name, dir) => {
                    let mut theme = self.icons.borrow_mut();
                    let icons = theme.get_or_insert_with(Icons::new);
                    // Absolute paths, the theme, then the item's own directory.
                    let path = Some(PathBuf::from(name))
                        .filter(|p| p.is_absolute() && p.is_file())
                        .or_else(|| icons.lookup(name, px, 1))
                        .or_else(|| dir.as_deref().and_then(|d| in_dir(Path::new(d), name, 0)));
                    path.and_then(|p| jantar_xdg::icons::render(&p, px))
                }
            };
            if pm.is_none() {
                log::debug!("tray: no icon for {} ({:?})", item.key, short(&item.icon));
            }
            self.cache.insert(item.key.clone(), (item.icon.clone(), px, pm));
        }
        self.cache.get(&item.key).and_then(|(_, _, p)| p.as_ref())
    }
}

impl Widget for Tray {
    fn name(&self) -> &'static str {
        "tray"
    }

    fn size(&mut self, ctx: &mut Ctx) -> Size {
        let n = self.items.borrow().len() as u32;
        Size::Fixed(n * Self::metrics(ctx.thickness).1)
    }

    fn draw(&mut self, ctx: &mut Ctx, pixmap: &mut Pixmap, rect: Rect) {
        // Borrowed, not copied: drawing happens on every panel redraw.
        let shared = Rc::clone(&self.items);
        let items = shared.borrow();
        // Icons of items that went away are dropped.
        self.cache.retain(|k, _| items.iter().any(|i| &i.key == k));
        let f = ctx.scale;
        let (icon, slot) = Self::metrics(ctx.thickness);
        let (icon, slot) = ((icon as f32 * f).round() as u32, (slot as f32 * f).round() as u32);
        for (i, item) in items.iter().enumerate() {
            let cell = if ctx.horizontal {
                Rect {
                    x: rect.x + i as u32 * slot,
                    y: rect.y,
                    w: slot,
                    h: rect.h,
                }
            } else {
                Rect {
                    x: rect.x,
                    y: rect.y + i as u32 * slot,
                    w: rect.w,
                    h: slot,
                }
            };
            if self.pressed == Some(i) || self.hovered == Some(i) {
                button_background(ctx, pixmap, cell, if self.pressed == Some(i) { 110 } else { 56 });
            }
            if let Some(pm) = self.icon(item, icon) {
                pixmap.draw_pixmap(
                    (cell.x + cell.w.saturating_sub(icon) / 2) as i32,
                    (cell.y + cell.h.saturating_sub(icon) / 2) as i32,
                    pm.as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    None,
                );
            }
        }
    }

    fn pointer(&mut self, ctx: &mut Ctx, rect: Rect, ev: PointerEvent) -> Response {
        let (hovered, pressed) = (self.hovered, self.pressed);
        let mut request = None;
        let key = |i: Option<usize>| i.and_then(|i| self.items.borrow().get(i).map(|t| t.key.clone()));
        match ev {
            PointerEvent::Motion { x, y } => self.hovered = self.index(ctx, rect, x, y),
            PointerEvent::Enter => {}
            PointerEvent::Leave => (self.hovered, self.pressed) = (None, None),
            PointerEvent::Press { button, x, y } => {
                let i = self.index(ctx, rect, x, y);
                self.pressed = i;
                if let Some(key) = key(i) {
                    request = Some(Request::Tray {
                        key,
                        button,
                        x: x / ctx.scale,
                        y: y / ctx.scale,
                    });
                } else if button == Button::Right {
                    request = Some(Request::PanelMenu {
                        x: x / ctx.scale,
                        y: y / ctx.scale,
                    });
                }
            }
            PointerEvent::Release { .. } => self.pressed = None,
        }
        Response {
            redraw: (hovered, pressed) != (self.hovered, self.pressed),
            request,
        }
    }
    fn scroll(&mut self, _: &mut Ctx, _: Rect, steps: i32) -> Response {
        let key = self
            .hovered
            .and_then(|i| self.items.borrow().get(i).map(|t| t.key.clone()));
        Response {
            redraw: false,
            request: key.map(|key| Request::TrayScroll { key, steps }),
        }
    }
}

/// `name.png` or `name.svg` in `dir` or (a few levels) below it.
fn in_dir(dir: &Path, name: &str, depth: u32) -> Option<PathBuf> {
    for ext in ["png", "svg"] {
        let p = dir.join(format!("{name}.{ext}"));
        if p.is_file() {
            return Some(p);
        }
    }
    if depth >= 4 {
        return None;
    }
    let mut subdirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    // The same choice every time (larger sizes sort after smaller ones by name only
    // roughly; any match is better than none).
    subdirs.sort();
    subdirs.iter().rev().find_map(|d| in_dir(d, name, depth + 1))
}

/// An icon for the log, without the picture's bytes.
fn short(icon: &Icon) -> String {
    match icon {
        Icon::None => "none".into(),
        Icon::Name(n, d) => format!("{n} in {d:?}"),
        Icon::Picture(w, h, _) => format!("picture {w}x{h}"),
    }
}
