//! Desktop icons (stage 3): the system icons and the XDG desktop directory, on the main
//! monitor, in a grid of cells filled column by column from the top left.
//!
//! Each icon is a `wl_subsurface` of that monitor's wallpaper with a small buffer of its
//! own: moving an icon only changes the subsurface position, selecting one redraws one
//! icon, and clicks between icons reach the wallpaper (its menu, deselecting).

mod items;
mod positions;
mod watch;

use std::time::{Duration, Instant};

use jantar_config::{Color, Config, Lang};
use jantar_ui::line_height;
use jantar_ui::{Rect, Text};
use jantar_xdg::icons::Icons;
use jantar_xdg::mime::MimeDb;
use smithay_client_toolkit::{
    reexports::{
        client::{
            QueueHandle,
            protocol::{wl_shm::Format, wl_subsurface::WlSubsurface, wl_surface::WlSurface},
        },
        protocols::wp::viewporter::client::wp_viewport::WpViewport,
    },
    seat::pointer::{PointerEvent, PointerEventKind},
    shm::slot::SlotPool,
};
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform};

use items::Item;
pub use items::{Open, locale};
use positions::Positions;
pub use watch::DirWatch;

use crate::render::{self, Target};
use crate::shell::{Globals, Ignore, Shell};

/// Room around the grid (logical px).
const MARGIN: i32 = 8;
/// Two presses within this time on one icon open it.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// The pointer must move this far (logical px) before a press becomes a drag.
const DRAG_START: f64 = 4.0;

/// Linux input button codes (linux/input-event-codes.h).
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;

/// The monitor that shows the icons.
pub struct Host {
    /// Registry id of the output.
    pub output: u32,
    /// Its wallpaper surface (the icons' parent).
    pub parent: WlSurface,
    /// Where icons may stand, in the wallpaper's coordinates (logical px): the output
    /// without the panel.
    pub area: (i32, i32, i32, i32),
    pub scale120: u32,
}

/// What the shell should do after a pointer event on an icon.
pub enum Event {
    Open(Open),
    /// Right button on icon `index` at `at` (wallpaper coordinates).
    Menu {
        index: usize,
        at: (f64, f64),
        serial: u32,
    },
}

struct View {
    surface: WlSurface,
    subsurface: WlSubsurface,
    viewport: Option<WpViewport>,
    /// Top-left corner on the parent (logical px).
    pos: (i32, i32),
    /// The icon image at the current device size, drawn once.
    image: Option<Pixmap>,
}

impl View {
    fn destroy(self) {
        if let Some(v) = self.viewport {
            v.destroy();
        }
        self.subsurface.destroy();
        self.surface.destroy();
    }
}

struct Press {
    index: usize,
    /// Pointer position on the icon at the press.
    grab: (f64, f64),
    dragging: bool,
}

pub struct Desktop {
    items: Vec<Item>,
    /// Parallel to `items` while a host is set.
    views: Vec<View>,
    host: Option<Host>,
    positions: Positions,
    selected: Option<usize>,
    hovered: Option<usize>,
    press: Option<Press>,
    last_click: Option<(usize, Instant)>,
    icons: Icons,
    mime: MimeDb,
    pool: Option<SlotPool>,
    format: Format,
}

impl Desktop {
    pub fn new(globals: &Globals) -> Self {
        let t = Instant::now();
        let icons = Icons::new();
        let mime = MimeDb::load();
        log::debug!(
            "desktop: icon theme {} and MIME types read in {} ms",
            jantar_xdg::icons::current_theme(),
            t.elapsed().as_millis()
        );
        Self {
            items: Vec::new(),
            views: Vec::new(),
            host: None,
            positions: Positions::load(),
            selected: None,
            hovered: None,
            press: None,
            last_click: None,
            icons,
            mime,
            pool: None,
            format: render::pick_format(&globals.shm),
        }
    }

    /// Directories whose changes change the icons: the desktop and the trash.
    pub fn watched_dirs() -> Vec<std::path::PathBuf> {
        let mut dirs: Vec<std::path::PathBuf> = jantar_config::desktop_dir().into_iter().collect();
        if let Some(trash) = jantar_xdg::trash::dir() {
            dirs.push(trash.join("files"));
            dirs.push(trash);
        }
        dirs
    }

    /// The icon theme (shared with the application menu).
    pub fn icons_mut(&mut self) -> &mut Icons {
        &mut self.icons
    }

    pub fn host_output(&self) -> Option<u32> {
        self.host.as_ref().map(|h| h.output)
    }

    pub fn owns(&self, surface: &WlSurface) -> bool {
        self.views.iter().any(|v| v.surface == *surface)
    }

    /// Read the items again; redraw when something changed (then true).
    pub fn rescan(
        &mut self,
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        text: &mut Text,
        config: &Config,
        lang: Lang,
    ) -> bool {
        let dir = jantar_config::desktop_dir().filter(|_| config.desktop.icons);
        let system = if config.desktop.icons {
            config.desktop.system_icons.as_slice()
        } else {
            &[]
        };
        let items = items::scan(dir.as_deref(), system, lang, &self.mime);
        if items == self.items {
            return false;
        }
        log::debug!("desktop: {} icons", items.len());
        let selected = self
            .selected
            .and_then(|i| self.items.get(i))
            .map(|i| i.id.clone());
        self.items = items;
        self.selected = selected.and_then(|id| self.items.iter().position(|i| i.id == id));
        self.hovered = None;
        self.press = None;
        self.last_click = None;
        self.rebuild(globals, qh, text, config);
        true
    }

    /// Show the icons on `host` (None: nowhere).
    pub fn set_host(
        &mut self,
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        text: &mut Text,
        config: &Config,
        host: Option<Host>,
    ) {
        let same = match (&self.host, &host) {
            (Some(a), Some(b)) => {
                a.output == b.output && a.parent == b.parent && a.area == b.area && a.scale120 == b.scale120
            }
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.host = host;
        self.rebuild(globals, qh, text, config);
    }

    /// Recreate all icon surfaces and draw them.
    pub fn rebuild(&mut self, globals: &Globals, qh: &QueueHandle<Shell>, text: &mut Text, config: &Config) {
        for v in self.views.drain(..) {
            v.destroy();
        }
        let Some(host) = &self.host else { return };
        let Some(subcompositor) = &globals.subcompositor else {
            log::warn!("desktop icons need wl_subcompositor");
            return;
        };
        let grid = Grid::new(config, host.area);
        let cells = grid.assign(&self.items, &self.positions);
        for cell in cells {
            let surface = globals.compositor.create_surface(qh);
            let subsurface = subcompositor.get_subsurface(&surface, &host.parent, qh, Ignore);
            subsurface.set_desync();
            let pos = grid.origin(cell);
            subsurface.set_position(pos.0, pos.1);
            let viewport = globals
                .viewporter
                .as_ref()
                .map(|v| v.get_viewport(&surface, qh, Ignore));
            self.views.push(View {
                surface,
                subsurface,
                viewport,
                pos,
                image: None,
            });
        }
        let parent = host.parent.clone();
        for i in 0..self.views.len() {
            self.draw(globals, text, config, i);
        }
        // New subsurfaces and positions take effect with the parent's commit.
        parent.commit();
    }

    /// Draw icon `index` (selection, hover) and commit it.
    fn draw(&mut self, globals: &Globals, text: &mut Text, config: &Config, index: usize) {
        let (Some(host), Some(item)) = (&self.host, self.items.get(index)) else {
            return;
        };
        let grid = Grid::new(config, host.area);
        let factor = host.scale120 as f32 / 120.0;
        let fractional = host.scale120 % 120 != 0;
        let dev = |v: u32| (v as f32 * factor).round() as u32;
        let (cw, ch) = (dev(grid.cell.0 as u32), dev(grid.cell.1 as u32));
        let Some(mut pixmap) = Pixmap::new(cw.max(1), ch.max(1)) else {
            return;
        };
        let state = if self.selected == Some(index) {
            Some(true)
        } else if self.hovered == Some(index) {
            Some(false)
        } else {
            None
        };
        if let Some(selected) = state {
            let theme = &config.theme;
            let fill = if selected {
                Color {
                    a: 0x60,
                    ..theme.accent
                }
            } else {
                Color {
                    a: 0x20,
                    ..Color::rgb(0xff, 0xff, 0xff)
                }
            };
            rounded(
                &mut pixmap,
                1.0,
                1.0,
                cw as f32 - 2.0,
                ch as f32 - 2.0,
                4.0 * factor,
                fill,
            );
        }
        let icon_px = dev(grid.icon);
        let Some(view) = self.views.get_mut(index) else {
            return;
        };
        if view.image.as_ref().is_none_or(|p| p.width() != icon_px) {
            let names: Vec<&str> = item.icons.iter().map(String::as_str).collect();
            let scale = host.scale120.div_ceil(120);
            view.image = self
                .icons
                .lookup_any(&names, grid.icon, scale)
                .and_then(|path| jantar_xdg::icons::render(&path, icon_px));
        }
        if let Some(img) = &view.image {
            let x = (cw as i32 - img.width() as i32) / 2;
            pixmap.draw_pixmap(
                x,
                dev(6) as i32,
                img.as_ref(),
                &tiny_skia::PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
        let font_px = config.theme.font_size.get() as f32 * factor;
        let style = jantar_ui::Style {
            font: &config.theme.font,
            px: font_px,
            color: Color::rgb(0xff, 0xff, 0xff),
        };
        let shadow = jantar_ui::Style {
            color: Color {
                a: 0xd0,
                ..Color::rgb(0, 0, 0)
            },
            ..style
        };
        let line_h = line_height(font_px);
        let top = dev(6 + grid.icon + 4) as i32;
        let max_w = cw.saturating_sub(dev(6));
        let clip = Rect {
            x: 0,
            y: 0,
            w: cw,
            h: ch,
        };
        for (n, line) in wrap(text, &item.label, &style, max_w, 2).iter().enumerate() {
            let (w, _) = text.measure(line, &style);
            let x = (cw as i32 - w as i32) / 2;
            let y = top + n as i32 * line_h as i32;
            text.draw(&mut pixmap, line, &shadow, x + 1, y + 1, clip);
            text.draw(&mut pixmap, line, &style, x, y, clip);
        }
        let pool = match &mut self.pool {
            Some(p) => p,
            None => match SlotPool::new((cw * ch * 4) as usize * 4, &globals.shm) {
                Ok(p) => self.pool.insert(p),
                Err(e) => {
                    log::warn!("desktop: cannot create shm pool: {e}");
                    return;
                }
            },
        };
        let target = match (&view.viewport, fractional) {
            (Some(v), true) => Target::Viewport(v, (grid.cell.0 as u32, grid.cell.1 as u32)),
            _ => Target::BufferScale(host.scale120.div_ceil(120) as i32),
        };
        if !fractional && let Some(v) = &view.viewport {
            // An earlier fractional scale may have left a destination size.
            v.set_destination(-1, -1);
        }
        render::present(pool, self.format, &view.surface, &pixmap, target, &[]);
    }

    /// A pointer event on one of the icons.
    pub fn pointer(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        config: &Config,
        ev: &PointerEvent,
    ) -> Option<Event> {
        let index = self.views.iter().position(|v| v.surface == ev.surface)?;
        match ev.kind {
            PointerEventKind::Enter { .. } => self.set_hovered(globals, text, config, Some(index)),
            PointerEventKind::Leave { .. } => {
                if self.press.as_ref().is_none_or(|p| !p.dragging) {
                    self.set_hovered(globals, text, config, None);
                }
            }
            PointerEventKind::Press { button: BTN_LEFT, .. } => {
                self.select(globals, text, config, Some(index));
                self.press = Some(Press {
                    index,
                    grab: ev.position,
                    dragging: false,
                });
            }
            PointerEventKind::Press {
                button: BTN_RIGHT,
                serial,
                ..
            } => {
                self.select(globals, text, config, Some(index));
                let pos = self.views[index].pos;
                return Some(Event::Menu {
                    index,
                    at: (f64::from(pos.0) + ev.position.0, f64::from(pos.1) + ev.position.1),
                    serial,
                });
            }
            PointerEventKind::Motion { .. } => {
                let press = self.press.as_mut()?;
                let (dx, dy) = (ev.position.0 - press.grab.0, ev.position.1 - press.grab.1);
                if !press.dragging && dx.hypot(dy) < DRAG_START {
                    return None;
                }
                press.dragging = true;
                // Events keep coming from the pressed icon's surface (implicit grab), in
                // its coordinates: move it by the pointer's offset from the grab point.
                let v = &mut self.views[press.index];
                v.pos = (v.pos.0 + dx.round() as i32, v.pos.1 + dy.round() as i32);
                v.subsurface.set_position(v.pos.0, v.pos.1);
                if let Some(host) = &self.host {
                    host.parent.commit();
                }
            }
            PointerEventKind::Release { button: BTN_LEFT, .. } => {
                let press = self.press.take()?;
                if press.dragging {
                    self.drop_icon(config, press.index);
                    self.last_click = None;
                    return None;
                }
                let now = Instant::now();
                let double = self
                    .last_click
                    .is_some_and(|(i, t)| i == index && now.duration_since(t) < DOUBLE_CLICK);
                if double {
                    self.last_click = None;
                    return self.items.get(index).map(|i| Event::Open(i.open.clone()));
                }
                self.last_click = Some((index, now));
            }
            _ => {}
        }
        None
    }

    /// A dragged icon was let go: snap it to the nearest free cell and remember it.
    fn drop_icon(&mut self, config: &Config, index: usize) {
        let Some(host) = &self.host else { return };
        let grid = Grid::new(config, host.area);
        let taken: Vec<(i32, i32)> = self
            .views
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != index)
            .map(|(_, v)| grid.cell_at(v.pos))
            .collect();
        let cell = grid.nearest_free(self.views[index].pos, &taken);
        let pos = grid.origin(cell);
        let v = &mut self.views[index];
        v.pos = pos;
        v.subsurface.set_position(pos.0, pos.1);
        host.parent.commit();
        // Saved positions of all icons: the ones never moved keep their current cells, so
        // a later change of the item list does not shuffle them.
        for (item, view) in self.items.iter().zip(&self.views) {
            let (c, r) = grid.cell_at(view.pos);
            self.positions.set(&item.id, (c as u32, r as u32));
        }
        self.positions.save();
        log::debug!("desktop: {} moved to cell {cell:?}", self.items[index].id);
    }

    fn set_hovered(&mut self, globals: &Globals, text: &mut Text, config: &Config, index: Option<usize>) {
        if self.hovered == index {
            return;
        }
        let old = std::mem::replace(&mut self.hovered, index);
        for i in [old, index].into_iter().flatten() {
            self.draw(globals, text, config, i);
        }
    }

    /// Select icon `index` (None: nothing); used when the wallpaper is clicked too.
    pub fn select(&mut self, globals: &Globals, text: &mut Text, config: &Config, index: Option<usize>) {
        if self.selected == index {
            return;
        }
        let old = std::mem::replace(&mut self.selected, index);
        for i in [old, index].into_iter().flatten() {
            self.draw(globals, text, config, i);
        }
    }

    pub fn item(&self, index: usize) -> Option<(&str, &Open, bool)> {
        self.items
            .get(index)
            .map(|i| (i.label.as_str(), &i.open, i.is_trash()))
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        for v in self.views.drain(..) {
            v.destroy();
        }
    }
}

/// The icon grid on the host's area (logical px).
struct Grid {
    /// Icon size.
    icon: u32,
    /// Cell size.
    cell: (i32, i32),
    area: (i32, i32, i32, i32),
    cols: i32,
    rows: i32,
}

impl Grid {
    fn new(config: &Config, area: (i32, i32, i32, i32)) -> Self {
        let icon = config.desktop.icon_size.get();
        let line = line_height(config.theme.font_size.get() as f32) as i32;
        let cell = ((icon as i32 * 2).max(84), 6 + icon as i32 + 4 + 2 * line + 6);
        let cols = ((area.2 - 2 * MARGIN) / cell.0).max(1);
        let rows = ((area.3 - 2 * MARGIN) / cell.1).max(1);
        Self {
            icon,
            cell,
            area,
            cols,
            rows,
        }
    }

    fn origin(&self, (c, r): (i32, i32)) -> (i32, i32) {
        (
            self.area.0 + MARGIN + c * self.cell.0,
            self.area.1 + MARGIN + r * self.cell.1,
        )
    }

    /// The cell nearest to a top-left corner, inside the grid.
    fn cell_at(&self, (x, y): (i32, i32)) -> (i32, i32) {
        let c = ((x - self.area.0 - MARGIN) as f32 / self.cell.0 as f32).round() as i32;
        let r = ((y - self.area.1 - MARGIN) as f32 / self.cell.1 as f32).round() as i32;
        (c.clamp(0, self.cols - 1), r.clamp(0, self.rows - 1))
    }

    /// The free cell nearest to a top-left corner.
    fn nearest_free(&self, pos: (i32, i32), taken: &[(i32, i32)]) -> (i32, i32) {
        let want = self.cell_at(pos);
        let mut best = want;
        let mut best_d = i32::MAX;
        for c in 0..self.cols {
            for r in 0..self.rows {
                if taken.contains(&(c, r)) {
                    continue;
                }
                let d = (c - want.0).pow(2) + (r - want.1).pow(2);
                if d < best_d {
                    (best, best_d) = ((c, r), d);
                }
            }
        }
        best
    }

    /// A cell for every item: its saved one when inside the grid and free, else the
    /// first free cell, column by column.
    fn assign(&self, items: &[Item], positions: &Positions) -> Vec<(i32, i32)> {
        let mut out: Vec<Option<(i32, i32)>> = vec![None; items.len()];
        let mut taken: Vec<(i32, i32)> = Vec::new();
        for (i, item) in items.iter().enumerate() {
            if let Some((c, r)) = positions.get(&item.id) {
                let cell = (c as i32, r as i32);
                if cell.0 < self.cols && cell.1 < self.rows && !taken.contains(&cell) {
                    out[i] = Some(cell);
                    taken.push(cell);
                }
            }
        }
        let mut free = (0..self.cols)
            .flat_map(|c| (0..self.rows).map(move |r| (c, r)))
            .filter(|cell| !taken.contains(cell))
            .collect::<Vec<_>>()
            .into_iter();
        out.into_iter()
            // More items than cells: the rest share the last cell.
            .map(|cell| {
                cell.or_else(|| free.next())
                    .unwrap_or((self.cols - 1, self.rows - 1))
            })
            .collect()
    }
}

/// Fill a rounded rectangle.
fn rounded(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, color: Color) {
    let r = r.min(w / 2.0).min(h / 2.0);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    let Some(path) = pb.finish() else { return };
    let mut paint = Paint::default();
    paint.set_color_rgba8(color.r, color.g, color.b, color.a);
    paint.anti_alias = true;
    pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
}

/// Break `label` into at most `max_lines` lines of at most `max_w` pixels, by words (a
/// word too long is cut), the last line ending with "…" when text is left over.
fn wrap(text: &mut Text, label: &str, style: &jantar_ui::Style, max_w: u32, max_lines: usize) -> Vec<String> {
    let fits = |text: &mut Text, s: &str| text.measure(s, style).0 <= max_w;
    let mut lines: Vec<String> = Vec::new();
    let mut rest: &str = label.trim();
    while !rest.is_empty() && lines.len() < max_lines {
        let last = lines.len() + 1 == max_lines;
        if fits(text, rest) {
            lines.push(rest.to_string());
            break;
        }
        if last {
            lines.push(ellipsize(text, rest, style, max_w));
            break;
        }
        // The longest run of whole words that fits; else as many characters as fit.
        let mut cut = None;
        for (i, _) in rest.match_indices(' ') {
            if fits(text, &rest[..i]) {
                cut = Some(i);
            } else {
                break;
            }
        }
        let cut = cut.unwrap_or_else(|| {
            let mut end = 0;
            for (i, c) in rest.char_indices() {
                if !fits(text, &rest[..i + c.len_utf8()]) {
                    break;
                }
                end = i + c.len_utf8();
            }
            end.max(rest.chars().next().map_or(0, char::len_utf8))
        });
        lines.push(rest[..cut].trim_end().to_string());
        rest = rest[cut..].trim_start();
    }
    lines
}

fn ellipsize(text: &mut Text, s: &str, style: &jantar_ui::Style, max_w: u32) -> String {
    let mut end = s.len();
    loop {
        let candidate = format!("{}…", s[..end].trim_end());
        if end == 0 || text.measure(&candidate, style).0 <= max_w {
            return candidate;
        }
        end = s[..end].char_indices().last().map_or(0, |(i, _)| i);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str) -> Item {
        Item {
            id: id.into(),
            label: id.into(),
            icons: Vec::new(),
            open: Open::Computer,
        }
    }

    #[test]
    fn cells_fill_columns_and_keep_saved_places() {
        let config = Config::default();
        let grid = Grid::new(&config, (0, 0, 1920, 1040));
        assert!(grid.rows > 5 && grid.cols > 10, "{} x {}", grid.cols, grid.rows);
        let mut positions = Positions::default();
        positions.set("b", (3, 2));
        positions.set("c", (3, 2)); // taken by b: c gets a free cell
        positions.set("far", (500, 0)); // outside the grid
        let cells = grid.assign(&[item("a"), item("b"), item("c"), item("far")], &positions);
        assert_eq!(cells, vec![(0, 0), (3, 2), (0, 1), (0, 2)]);
        assert_eq!(grid.cell_at(grid.origin((3, 2))), (3, 2));
        // Dropped on a taken cell: a neighbour.
        let (c, r) = grid.nearest_free(grid.origin((3, 2)), &[(3, 2)]);
        assert_eq!((c - 3).abs() + (r - 2).abs(), 1, "{c},{r}");
    }
}
