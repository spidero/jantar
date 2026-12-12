//! Desktop icons (stage 3): the system icons and the XDG desktop directory, on the main
//! monitor, in a grid of cells filled column by column from the top left.
//!
//! Each icon is a `wl_subsurface` of that monitor's wallpaper with a small buffer of its
//! own: moving an icon only changes the subsurface position, selecting one redraws one
//! icon, and clicks between icons reach the wallpaper (its menu, deselecting).

mod items;
mod positions;
pub mod tiles;
mod watch;

use std::time::{Duration, Instant};

use jantar_config::{Color, Config, Lang};
use jantar_ui::line_height;
use jantar_ui::{Rect, Text};
use jantar_xdg::icons::Icons;
use jantar_xdg::mime::MimeDb;
use smithay_client_toolkit::{
    compositor::Region,
    reexports::{
        client::{
            QueueHandle,
            protocol::{
                wl_buffer::WlBuffer, wl_shm::Format, wl_subsurface::WlSubsurface, wl_surface::WlSurface,
            },
        },
        protocols::wp::viewporter::client::wp_viewport::WpViewport,
    },
    seat::keyboard::{KeyEvent, Keysym},
    seat::pointer::{PointerEvent, PointerEventKind},
    shm::slot::SlotPool,
};
use tiny_skia::{Pixmap, Transform};

use items::Item;
pub use items::{Open, entry_item, locale, trusted};
use positions::Positions;
pub use watch::DirWatch;

use crate::render::{self, Target};
use crate::shell::{Globals, Ignore, Shell};

/// Room around the grid (logical px).
const MARGIN: i32 = 8;
/// Two presses within this time on one icon open it.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// The pointer must move this far (logical px) before a press becomes a drag.
pub(super) const DRAG_START: f64 = 4.0;

/// Linux input button codes (linux/input-event-codes.h).
pub(super) const BTN_LEFT: u32 = 0x110;
pub(super) const BTN_RIGHT: u32 = 0x111;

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
    /// Selected icons dropped on icon `target` (the trash or a folder): `files` are their
    /// files; the icons are back in their cells. `at`: the pointer on the wallpaper.
    Drop {
        target: usize,
        files: Vec<std::path::PathBuf>,
        at: (f64, f64),
    },
    /// Right button on icon `index` at `at` (wallpaper coordinates).
    Menu {
        index: usize,
        at: (f64, f64),
        serial: u32,
    },
    /// Icons with files started moving: drag `files` to other programs too, from the
    /// press with `serial` on icon `surface`.
    DragOut {
        surface: WlSurface,
        serial: u32,
        files: Vec<std::path::PathBuf>,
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
    /// Drawn wider than its cell (its name is being edited).
    wide: bool,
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
    serial: u32,
    /// Pointer position on the icon at the press.
    grab: (f64, f64),
    dragging: bool,
    /// Where the dragged icons stood, to put them back after a drop on an icon.
    starts: Vec<(usize, (i32, i32))>,
    /// The icon under the pointer that takes the dragged files (trash, folder).
    target: Option<usize>,
}

/// The selection rectangle: from where the button went down on the wallpaper to the
/// pointer. Drawn with 1x1 buffers stretched by viewports (a fill and four edges), so
/// moving it redraws nothing.
struct Band {
    start: (f64, f64),
    parts: Vec<View>,
    buffers: Vec<WlBuffer>,
}

impl Band {
    fn destroy(self) {
        for p in self.parts {
            p.destroy();
        }
        for b in self.buffers {
            b.destroy();
        }
    }
}

pub struct Desktop {
    items: Vec<Item>,
    /// Parallel to `items` while a host is set.
    views: Vec<View>,
    host: Option<Host>,
    positions: Positions,
    /// Selected icons, in selection order.
    selected: Vec<usize>,
    /// The selection rectangle being dragged on the wallpaper.
    band: Option<Band>,
    hovered: Option<usize>,
    press: Option<Press>,
    last_click: Option<(usize, Instant)>,
    icons: Icons,
    mime: MimeDb,
    pool: Option<SlotPool>,
    format: Format,
    /// The desktop directory shown (None: icons off or no such directory).
    dir: Option<std::path::PathBuf>,
    /// The name being edited in place.
    edit: Option<Edit>,
    /// The icon (trash or folder) under files dragged in from another program.
    dnd_target: Option<usize>,
}

/// A name edited under its icon: the text, the cursor and the other end of the
/// selection (byte offsets at char boundaries).
struct Edit {
    index: usize,
    text: String,
    cursor: usize,
    anchor: usize,
}

impl Edit {
    fn selection(&self) -> (usize, usize) {
        (self.cursor.min(self.anchor), self.cursor.max(self.anchor))
    }

    /// Replace the selection with `s`.
    fn insert(&mut self, s: &str) {
        let (a, b) = self.selection();
        self.text.replace_range(a..b, s);
        self.cursor = a + s.len();
        self.anchor = self.cursor;
    }

    fn prev(&self, i: usize) -> usize {
        self.text[..i].char_indices().next_back().map_or(0, |(p, _)| p)
    }

    fn next(&self, i: usize) -> usize {
        self.text[i..].chars().next().map_or(i, |c| i + c.len_utf8())
    }

    /// A key; Some(true) to save, Some(false) to cancel.
    fn key(&mut self, ev: &KeyEvent) -> Option<bool> {
        let (a, b) = self.selection();
        match ev.keysym {
            Keysym::Return | Keysym::KP_Enter => return Some(true),
            Keysym::Escape => return Some(false),
            Keysym::BackSpace if a == b => {
                self.anchor = self.prev(a);
                self.insert("");
            }
            Keysym::Delete | Keysym::KP_Delete if a == b => {
                self.anchor = self.next(a);
                self.insert("");
            }
            Keysym::BackSpace | Keysym::Delete | Keysym::KP_Delete => self.insert(""),
            Keysym::Left | Keysym::KP_Left => {
                self.cursor = if a == b { self.prev(a) } else { a };
                self.anchor = self.cursor;
            }
            Keysym::Right | Keysym::KP_Right => {
                self.cursor = if a == b { self.next(b) } else { b };
                self.anchor = self.cursor;
            }
            Keysym::Home | Keysym::KP_Home => (self.cursor, self.anchor) = (0, 0),
            Keysym::End | Keysym::KP_End => (self.cursor, self.anchor) = (self.text.len(), self.text.len()),
            _ => {
                let typed: String = ev
                    .utf8
                    .as_deref()
                    .unwrap_or_default()
                    .chars()
                    .filter(|c| !c.is_control() && *c != '/')
                    .collect();
                if !typed.is_empty() {
                    self.insert(&typed);
                }
            }
        }
        None
    }
}

/// How editing a name ended.
pub enum EditEnd {
    /// Rename `path` to `name` (it differs).
    Save {
        path: std::path::PathBuf,
        name: String,
    },
    Cancel,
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
            selected: Vec::new(),
            band: None,
            hovered: None,
            press: None,
            last_click: None,
            icons,
            mime,
            pool: None,
            format: render::pick_format(&globals.shm),
            dir: None,
            edit: None,
            dnd_target: None,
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
        self.dir = dir;
        if items == self.items {
            return false;
        }
        log::debug!("desktop: {} icons", items.len());
        let selected: Vec<String> = self
            .selected
            .iter()
            .filter_map(|&i| self.items.get(i))
            .map(|i| i.id.clone())
            .collect();
        let edited = self
            .edit
            .as_ref()
            .and_then(|e| self.items.get(e.index))
            .map(|i| i.id.clone());
        let old = std::mem::replace(&mut self.items, items);
        // The name being edited follows its file; gone, the edit ends.
        match edited.and_then(|id| self.items.iter().position(|i| i.id == id)) {
            Some(i) => {
                if let Some(e) = self.edit.as_mut() {
                    e.index = i;
                }
            }
            None => self.edit = None,
        }
        self.selected = selected
            .iter()
            .filter_map(|id| self.items.iter().position(|i| i.id == *id))
            .collect();
        self.hovered = None;
        // A drag in progress ends here: the dragged surfaces may be kept, so they take
        // input again.
        if let Some(press) = self.press.take() {
            self.pass_through(Some(globals), &press, false);
        }
        self.last_click = None;
        self.dnd_target = None;
        self.update_views(globals, qh, text, config, old);
        true
    }

    /// After a rescan: keep the surfaces of items still there (redrawing the changed
    /// ones), make surfaces for new items and drop the rest. Icons that stay keep their
    /// cells, saved or not, so a new file does not shuffle the desktop.
    fn update_views(
        &mut self,
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        text: &mut Text,
        config: &Config,
        old_items: Vec<Item>,
    ) {
        let Some(host) = &self.host else { return };
        if self.views.len() != old_items.len() {
            self.rebuild(globals, qh, text, config);
            return;
        }
        let grid = Grid::new(config, host.area);
        let mut old: Vec<Option<(Item, View)>> = old_items
            .into_iter()
            .zip(self.views.drain(..))
            .map(Some)
            .collect();
        let current = |id: &str| {
            old.iter()
                .flatten()
                .find(|(item, _)| item.id == id)
                .map(|(_, v)| {
                    let (c, r) = grid.cell_at(v.pos);
                    (c as u32, r as u32)
                })
        };
        let cells = grid.assign_with(&self.items, |id| current(id).or_else(|| self.positions.get(id)));
        let mut redraw = Vec::new();
        for (i, (item, cell)) in self.items.iter().zip(cells).enumerate() {
            let pos = grid.origin(cell);
            let reused = old
                .iter_mut()
                .find(|o| o.as_ref().is_some_and(|(it, _)| it.id == item.id))
                .and_then(Option::take);
            let view = match reused {
                Some((before, mut view)) => {
                    if before != *item {
                        view.image = None;
                        redraw.push(i);
                    }
                    if view.pos != pos {
                        view.pos = pos;
                        view.subsurface.set_position(pos.0, pos.1);
                    }
                    view
                }
                None => {
                    redraw.push(i);
                    match self.new_view(globals, qh, &host.parent, pos) {
                        Some(v) => v,
                        None => return,
                    }
                }
            };
            self.views.push(view);
        }
        for (_, view) in old.into_iter().flatten() {
            view.destroy();
        }
        let parent = host.parent.clone();
        for i in redraw {
            self.draw(globals, text, config, i);
        }
        parent.commit();
    }

    fn new_view(
        &self,
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        parent: &WlSurface,
        pos: (i32, i32),
    ) -> Option<View> {
        let Some(subcompositor) = &globals.subcompositor else {
            log::warn!("desktop icons need wl_subcompositor");
            return None;
        };
        let surface = globals.compositor.create_surface(qh);
        let subsurface = subcompositor.get_subsurface(&surface, parent, qh, Ignore);
        subsurface.set_desync();
        subsurface.set_position(pos.0, pos.1);
        let viewport = globals
            .viewporter
            .as_ref()
            .map(|v| v.get_viewport(&surface, qh, Ignore));
        Some(View {
            surface,
            subsurface,
            viewport,
            pos,
            image: None,
            wide: false,
        })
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
        let grid = Grid::new(config, host.area);
        let cells = grid.assign(&self.items, &self.positions);
        let parent = host.parent.clone();
        for cell in cells {
            let Some(view) = self.new_view(globals, qh, &parent, grid.origin(cell)) else {
                return;
            };
            self.views.push(view);
        }
        for i in 0..self.views.len() {
            self.draw(globals, text, config, i);
        }
        // New subsurfaces and positions take effect with the parent's commit.
        parent.commit();
    }

    /// Draw icon `index` (selection, hover, the name being edited) and commit it.
    fn draw(&mut self, globals: &Globals, text: &mut Text, config: &Config, index: usize) {
        let (Some(host), Some(item)) = (&self.host, self.items.get(index)) else {
            return;
        };
        let grid = Grid::new(config, host.area);
        let factor = host.scale120 as f32 / 120.0;
        let fractional = host.scale120 % 120 != 0;
        let dev = |v: u32| (v as f32 * factor).round() as u32;
        let font_px = config.theme.font_size.get() as f32 * factor;
        let style = jantar_ui::Style {
            font: &config.theme.font,
            px: font_px,
            color: Color::rgb(0xff, 0xff, 0xff),
        };
        let edit = self.edit.as_ref().filter(|e| e.index == index);
        // While its name is edited the icon grows wider (up to three cells) for the field.
        let width = match edit {
            Some(e) => {
                let (w, _) = text.measure(&e.text, &style);
                ((w as f32 / factor).ceil() as i32 + 16).clamp(grid.cell.0, grid.cell.0 * 3)
            }
            None => grid.cell.0,
        };
        let (cw, ch) = (dev(width as u32), dev(grid.cell.1 as u32));
        // Where the surface stands: centred on its cell while wider, but not past the edges
        // of the icons' area; the icon itself stays above its cell.
        let pos = self.views.get(index).map_or((0, 0), |v| v.pos);
        let surface_x = (pos.0 - (width - grid.cell.0) / 2)
            .min(host.area.0 + host.area.2 - width)
            .max(host.area.0);
        let icon_mid = dev((pos.0 + grid.cell.0 / 2 - surface_x).max(0) as u32) as i32;
        let Some(mut pixmap) = Pixmap::new(cw.max(1), ch.max(1)) else {
            return;
        };
        let target =
            self.press.as_ref().and_then(|p| p.target) == Some(index) || self.dnd_target == Some(index);
        let state = if self.selected.contains(&index) || target {
            Some(true)
        } else if self.hovered == Some(index) {
            Some(false)
        } else {
            None
        };
        if let Some(selected) = state.filter(|_| edit.is_none()) {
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
            render::fill_rounded(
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
            let x = icon_mid - img.width() as i32 / 2;
            pixmap.draw_pixmap(
                x,
                dev(6) as i32,
                img.as_ref(),
                &tiny_skia::PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
        let line_h = line_height(font_px);
        let top = dev(6 + grid.icon + 4) as i32;
        let clip = Rect {
            x: 0,
            y: 0,
            w: cw,
            h: ch,
        };
        match edit {
            Some(e) => draw_field(
                &mut pixmap,
                text,
                &style,
                config.theme.accent,
                e,
                top,
                line_h,
                factor,
            ),
            None => {
                let shadow = jantar_ui::Style {
                    color: Color {
                        a: 0xd0,
                        ..Color::rgb(0, 0, 0)
                    },
                    ..style
                };
                let max_w = cw.saturating_sub(dev(6));
                for (n, line) in text.wrap(&item.label, &style, max_w, 2).iter().enumerate() {
                    let (w, _) = text.measure(line, &style);
                    let x = (cw as i32 - w as i32) / 2;
                    let y = top + n as i32 * line_h as i32;
                    text.draw(&mut pixmap, line, &shadow, x + 1, y + 1, clip);
                    text.draw(&mut pixmap, line, &style, x, y, clip);
                }
            }
        }
        // Centred on its cell while wider (and back after).
        let moved = edit.is_some() || view.wide;
        view.wide = edit.is_some();
        if moved {
            view.subsurface.set_position(surface_x, view.pos.1);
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
            (Some(v), true) => Target::Viewport(v, (width as u32, grid.cell.1 as u32)),
            _ => Target::BufferScale(host.scale120.div_ceil(120) as i32),
        };
        if !fractional && let Some(v) = &view.viewport {
            // An earlier fractional scale may have left a destination size.
            v.set_destination(-1, -1);
        }
        render::present(pool, self.format, &view.surface, &pixmap, target, &[]);
        if moved {
            host.parent.commit();
        }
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
            PointerEventKind::Press {
                button: BTN_LEFT,
                serial,
                ..
            } => {
                // A press on a selected icon keeps the group (to drag it).
                if !self.selected.contains(&index) {
                    self.select(globals, text, config, Some(index));
                }
                self.press = Some(Press {
                    index,
                    serial,
                    grab: ev.position,
                    dragging: false,
                    starts: Vec::new(),
                    target: None,
                });
            }
            PointerEventKind::Press {
                button: BTN_RIGHT,
                serial,
                ..
            } => {
                if !self.selected.contains(&index) {
                    self.select(globals, text, config, Some(index));
                }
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
                let start = !press.dragging;
                if start {
                    press.starts = self.selected.iter().map(|&i| (i, self.views[i].pos)).collect();
                }
                press.dragging = true;
                let serial = press.serial;
                // Events keep coming from the pressed icon's surface (implicit grab), in
                // its coordinates.
                let p = self.views[index].pos;
                let at = (f64::from(p.0) + ev.position.0, f64::from(p.1) + ev.position.1);
                self.drag_motion(globals, text, config, Some(at));
                // Files go to other programs too (then the compositor takes the pointer
                // and drag and drop events drive the icons).
                if start {
                    let files: Vec<_> = self.selected.iter().filter_map(|&i| self.file(i)).collect();
                    if !files.is_empty() {
                        return Some(Event::DragOut {
                            surface: ev.surface.clone(),
                            serial,
                            files,
                        });
                    }
                }
            }
            PointerEventKind::Release { button: BTN_LEFT, .. } => {
                if self.press.as_ref().is_some_and(|p| p.dragging) {
                    let p = self.views[index].pos;
                    let at = (f64::from(p.0) + ev.position.0, f64::from(p.1) + ev.position.1);
                    return self.drag_end(globals, text, config, Some(at));
                }
                self.press.take()?;
                // A click (no drag) in a group selects that one icon.
                if self.selected.len() > 1 {
                    self.select(globals, text, config, Some(index));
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

    /// Dragged icons follow the pointer, at `at` on the wallpaper (None: it left the
    /// desktop for another program; the icons wait in their cells).
    pub fn drag_motion(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        config: &Config,
        at: Option<(f64, f64)>,
    ) {
        let Some(press) = self.press.as_ref().filter(|p| p.dragging) else {
            return;
        };
        let pressed = press.index;
        let mut places: Vec<(usize, (i32, i32))> = press.starts.clone();
        if let Some(at) = at {
            // The pressed icon keeps the grab point under the pointer, the rest of the
            // selection moves with it.
            let start = press
                .starts
                .iter()
                .find(|s| s.0 == pressed)
                .map_or(self.views[pressed].pos, |s| s.1);
            let dx = (at.0 - press.grab.0).round() as i32 - start.0;
            let dy = (at.1 - press.grab.1).round() as i32 - start.1;
            for (_, pos) in &mut places {
                *pos = (pos.0 + dx, pos.1 + dy);
            }
        }
        for (i, pos) in places {
            if let Some(v) = self.views.get_mut(i) {
                v.pos = pos;
                v.subsurface.set_position(pos.0, pos.1);
            }
        }
        if let Some(host) = &self.host {
            host.parent.commit();
        }
        // Over a trash or folder icon?
        let target = at.and_then(|at| self.drop_target(config, at));
        self.set_target(globals, text, config, target);
    }

    /// Dragged icons were let go at `at` on the wallpaper (None: elsewhere, or the drag
    /// was cancelled: they go back to their cells).
    pub fn drag_end(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        config: &Config,
        at: Option<(f64, f64)>,
    ) -> Option<Event> {
        let press = self.press.take().filter(|p| p.dragging)?;
        self.last_click = None;
        self.pass_through(None, &press, false);
        if let Some(target) = press.target {
            self.draw(globals, text, config, target); // no longer highlighted
        }
        let Some(at) = at else {
            self.put_back(&press);
            return None;
        };
        if let Some(target) = press.target {
            // Back to their cells: the files go, and their icons with them, only when
            // that works (and the trash asks first).
            self.put_back(&press);
            let files: Vec<_> = self.selected.iter().filter_map(|&i| self.file(i)).collect();
            return (!files.is_empty()).then_some(Event::Drop { target, files, at });
        }
        self.drop_icons(config, press.index);
        None
    }

    /// While a drag runs, the dragged icons let the pointer through to what is under
    /// them (the drag events then name the wallpaper or an icon that stands still).
    pub fn drag_pass_through(&self, globals: &Globals) {
        if let Some(press) = &self.press {
            self.pass_through(Some(globals), press, true);
        }
    }

    fn pass_through(&self, globals: Option<&Globals>, press: &Press, on: bool) {
        let region = match globals.filter(|_| on).map(|g| Region::new(&g.compositor)) {
            Some(Ok(r)) => Some(r),
            Some(Err(e)) => {
                log::warn!("desktop: no input region: {e}");
                return;
            }
            None => None,
        };
        for &(i, _) in &press.starts {
            if let Some(v) = self.views.get(i) {
                v.surface.set_input_region(region.as_ref().map(Region::wl_region));
                v.surface.commit();
            }
        }
        if let Some(host) = &self.host {
            host.parent.commit();
        }
    }

    fn put_back(&mut self, press: &Press) {
        for &(i, pos) in &press.starts {
            if let Some(v) = self.views.get_mut(i) {
                v.pos = pos;
                v.subsurface.set_position(pos.0, pos.1);
            }
        }
        if let Some(host) = &self.host {
            host.parent.commit();
        }
    }

    /// The image under the pointer while icons are dragged over other programs: the
    /// pressed icon, held where it was grabbed. Over the desktop (`show` false) nothing,
    /// the icons themselves move there. `placed`: the grab offset was given already
    /// (offsets add up).
    pub fn drag_image(
        &mut self,
        globals: &Globals,
        config: &Config,
        surface: &WlSurface,
        show: bool,
        placed: &mut bool,
    ) {
        if !show {
            surface.attach(None, 0, 0);
            surface.commit();
            return;
        }
        let (Some(host), Some(press)) = (&self.host, &self.press) else {
            return;
        };
        let Some(item) = self.items.get(press.index) else {
            return;
        };
        let grid = Grid::new(config, host.area);
        let scale = host.scale120.div_ceil(120).max(1);
        let names: Vec<&str> = item.icons.iter().map(String::as_str).collect();
        let Some(image) = self
            .icons
            .lookup_any(&names, grid.icon, scale)
            .and_then(|path| jantar_xdg::icons::render(&path, grid.icon * scale))
        else {
            return;
        };
        if !*placed && smithay_client_toolkit::reexports::client::Proxy::version(surface) >= 5 {
            // The icon stands in its cell like on the desktop, the grab point at the pointer.
            let x = grid.cell.0 / 2 - grid.icon as i32 / 2 - press.grab.0.round() as i32;
            let y = 6 - press.grab.1.round() as i32;
            surface.offset(x, y);
        }
        *placed = true;
        let pool = match &mut self.pool {
            Some(p) => p,
            None => match SlotPool::new((image.width() * image.height() * 4) as usize, &globals.shm) {
                Ok(p) => self.pool.insert(p),
                Err(e) => {
                    log::warn!("desktop: cannot create shm pool: {e}");
                    return;
                }
            },
        };
        render::present(
            pool,
            self.format,
            surface,
            &image,
            Target::BufferScale(scale as i32),
            &[],
        );
    }

    /// Dragged icons were let go: snap each to the nearest free cell (the pressed one
    /// first, so it lands where it was dropped) and remember the places.
    fn drop_icons(&mut self, config: &Config, pressed: usize) {
        let Some(host) = &self.host else { return };
        let grid = Grid::new(config, host.area);
        let mut moving: Vec<usize> = vec![pressed];
        moving.extend(self.selected.iter().copied().filter(|&i| i != pressed));
        let mut taken: Vec<(i32, i32)> = self
            .views
            .iter()
            .enumerate()
            .filter(|(i, _)| !moving.contains(i))
            .map(|(_, v)| grid.cell_at(v.pos))
            .collect();
        for &i in &moving {
            let cell = grid.nearest_free(self.views[i].pos, &taken);
            taken.push(cell);
            let pos = grid.origin(cell);
            let v = &mut self.views[i];
            v.pos = pos;
            v.subsurface.set_position(pos.0, pos.1);
        }
        host.parent.commit();
        // Saved positions of all icons: the ones never moved keep their current cells, so
        // a later change of the item list does not shuffle them.
        for (item, view) in self.items.iter().zip(&self.views) {
            let (c, r) = grid.cell_at(view.pos);
            self.positions.set(&item.id, (c as u32, r as u32));
        }
        self.positions.save();
        log::debug!(
            "desktop: {} moved to cell {:?}",
            self.items[pressed].id,
            grid.cell_at(self.views[pressed].pos)
        );
    }

    /// The icon at `at` (wallpaper coordinates) that can take the dragged icons: the trash
    /// or a folder, not one of the dragged ones.
    fn drop_target(&self, config: &Config, at: (f64, f64)) -> Option<usize> {
        self.icon_at(config, at, &self.selected)
    }

    /// The trash or folder icon at `at` (wallpaper coordinates), but none of `skip`.
    fn icon_at(&self, config: &Config, at: (f64, f64), skip: &[usize]) -> Option<usize> {
        let host = self.host.as_ref()?;
        let grid = Grid::new(config, host.area);
        let (x, y) = (at.0 as i32, at.1 as i32);
        self.views
            .iter()
            .enumerate()
            .filter(|(i, _)| !skip.contains(i))
            .find(|(_, v)| overlaps((x, y, 1, 1), (v.pos.0, v.pos.1, grid.cell.0, grid.cell.1)))
            .map(|(i, _)| i)
            .filter(|&i| self.takes_drops(i))
    }

    /// Whether icon `index` is the trash or a folder.
    pub fn takes_drops(&self, index: usize) -> bool {
        self.items.get(index).is_some_and(|item| match &item.open {
            Open::Trash => true,
            Open::Path(p) => p.is_dir(),
            _ => false,
        })
    }

    fn set_target(&mut self, globals: &Globals, text: &mut Text, config: &Config, target: Option<usize>) {
        let Some(press) = self.press.as_mut() else {
            return;
        };
        if press.target == target {
            return;
        }
        let old = std::mem::replace(&mut press.target, target);
        for i in [old, target].into_iter().flatten() {
            self.draw(globals, text, config, i);
        }
    }

    /// Where a drag from another program is over the desktop, in wallpaper coordinates:
    /// `pos` is on `surface`, the wallpaper or one of the icons (None: neither).
    pub fn dnd_point(&self, surface: &WlSurface, pos: (f64, f64)) -> Option<(f64, f64)> {
        if self.is_host(surface) {
            return Some(pos);
        }
        let v = self.views.iter().find(|v| v.surface == *surface)?;
        Some((f64::from(v.pos.0) + pos.0, f64::from(v.pos.1) + pos.1))
    }

    /// Files from another program are dragged over `at` (None: gone): the trash or a
    /// folder under them lights up. Returns that icon.
    pub fn dnd_hover(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        config: &Config,
        at: Option<(f64, f64)>,
    ) -> Option<usize> {
        let target = at.and_then(|at| self.icon_at(config, at, &[]));
        if target != self.dnd_target {
            let old = std::mem::replace(&mut self.dnd_target, target);
            for i in [old, target].into_iter().flatten() {
                self.draw(globals, text, config, i);
            }
        }
        target
    }

    /// The trash or folder icon at `at` (wallpaper coordinates) for dropped files.
    pub fn dnd_target_at(&self, config: &Config, at: (f64, f64)) -> Option<usize> {
        self.icon_at(config, at, &[])
    }

    /// Whether `surface` is the wallpaper the icons stand on.
    pub fn is_host(&self, surface: &WlSurface) -> bool {
        self.host.as_ref().is_some_and(|h| h.parent == *surface)
    }

    /// A pointer event on the host's wallpaper (between icons): the left button drags
    /// a selection rectangle; a click without dragging clears the selection.
    pub fn wallpaper_pointer(
        &mut self,
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        text: &mut Text,
        config: &Config,
        ev: &PointerEvent,
    ) {
        match ev.kind {
            PointerEventKind::Press { button: BTN_LEFT, .. } => {
                self.select(globals, text, config, None);
                if let Some(old) = self.band.take() {
                    old.destroy();
                }
                self.band = self.new_band(globals, qh, config, ev.position);
            }
            PointerEventKind::Motion { .. } => {
                let Some(band) = &self.band else { return };
                let rect = band_rect(band.start, ev.position);
                self.place_band(rect);
                let grid = self.host.as_ref().map(|h| Grid::new(config, h.area));
                let Some(grid) = grid else { return };
                let hit: Vec<usize> = self
                    .views
                    .iter()
                    .enumerate()
                    .filter(|(_, v)| overlaps(rect, (v.pos.0, v.pos.1, grid.cell.0, grid.cell.1)))
                    .map(|(i, _)| i)
                    .collect();
                self.set_selection(globals, text, config, hit);
            }
            PointerEventKind::Release { button: BTN_LEFT, .. } => {
                if let Some(band) = self.band.take() {
                    band.destroy();
                    if let Some(host) = &self.host {
                        host.parent.commit();
                    }
                }
            }
            _ => {}
        }
    }

    /// The rectangle's surfaces, not shown until the pointer moves.
    fn new_band(
        &self,
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        config: &Config,
        start: (f64, f64),
    ) -> Option<Band> {
        let host = self.host.as_ref()?;
        let spb = globals.single_pixel.as_ref()?;
        globals.viewporter.as_ref()?;
        let accent = config.theme.accent;
        let pixel = |a: u8| {
            // Premultiplied, each channel over the full u32 range.
            let ch = |c: u8| (u32::from(c) * u32::from(a) / 255) * 0x0101_0101;
            spb.create_u32_rgba_buffer(
                ch(accent.r),
                ch(accent.g),
                ch(accent.b),
                u32::from(a) * 0x0101_0101,
                qh,
                Ignore,
            )
        };
        let buffers = vec![pixel(0x40), pixel(0xd0)];
        let mut parts = Vec::new();
        for _ in 0..5 {
            let view = self.new_view(globals, qh, &host.parent, (start.0 as i32, start.1 as i32))?;
            parts.push(view);
        }
        Some(Band {
            start,
            parts,
            buffers,
        })
    }

    /// Show the rectangle at `rect` (x, y, w, h).
    fn place_band(&self, (x, y, w, h): (i32, i32, i32, i32)) {
        let (Some(band), Some(host)) = (&self.band, &self.host) else {
            return;
        };
        let edges = [
            (x, y, w, h),         // fill
            (x, y, w, 1),         // top
            (x, y + h - 1, w, 1), // bottom
            (x, y, 1, h),         // left
            (x + w - 1, y, 1, h), // right
        ];
        for (i, (part, (px, py, pw, ph))) in band.parts.iter().zip(edges).enumerate() {
            let buffer = &band.buffers[usize::from(i > 0)];
            part.subsurface.set_position(px, py);
            if let Some(v) = &part.viewport {
                v.set_destination(pw.max(1), ph.max(1));
            }
            part.surface.set_buffer_scale(1);
            part.surface.attach(Some(buffer), 0, 0);
            part.surface.damage_buffer(0, 0, 1, 1);
            part.surface.commit();
        }
        host.parent.commit();
    }

    /// Make `indices` the selection, redrawing the icons that changed.
    fn set_selection(&mut self, globals: &Globals, text: &mut Text, config: &Config, indices: Vec<usize>) {
        if indices == self.selected {
            return;
        }
        let old = std::mem::replace(&mut self.selected, indices);
        let changed: Vec<usize> = old
            .iter()
            .filter(|i| !self.selected.contains(i))
            .chain(self.selected.iter().filter(|i| !old.contains(i)))
            .copied()
            .collect();
        for i in changed {
            self.draw(globals, text, config, i);
        }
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
        self.set_selection(globals, text, config, index.into_iter().collect());
    }

    /// The desktop directory, when icons show it.
    pub fn dir(&self) -> Option<&std::path::Path> {
        self.dir.as_deref()
    }

    /// The file of icon `index` (None for "Computer" and "Trash").
    pub fn file(&self, index: usize) -> Option<std::path::PathBuf> {
        let item = self.items.get(index)?;
        (!item.id.starts_with('/')).then(|| self.dir.as_ref().map(|d| d.join(&item.id)))?
    }

    pub fn editing(&self) -> bool {
        self.edit.is_some()
    }

    /// Edit the name of icon `index` (a file) in place: all of it selected but the
    /// extension. The caller gives the wallpaper the keyboard.
    pub fn start_edit(&mut self, globals: &Globals, text: &mut Text, config: &Config, index: usize) -> bool {
        if self.file(index).is_none() {
            return false;
        }
        self.cancel_edit(globals, text, config);
        let name = self.items[index].id.clone();
        let is_dir = self.file(index).is_some_and(|p| p.is_dir());
        let stem = match name.rfind('.') {
            Some(dot) if dot > 0 && !is_dir => dot,
            _ => name.len(),
        };
        self.edit = Some(Edit {
            index,
            text: name,
            cursor: stem,
            anchor: 0,
        });
        self.select(globals, text, config, Some(index));
        self.draw(globals, text, config, index);
        true
    }

    /// A key while a name is edited; Some when the edit ends.
    pub fn edit_key(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        config: &Config,
        ev: &KeyEvent,
    ) -> Option<EditEnd> {
        let edit = self.edit.as_mut()?;
        let index = edit.index;
        match edit.key(ev) {
            None => {
                self.draw(globals, text, config, index);
                None
            }
            Some(save) => {
                let edit = self.edit.take()?;
                self.draw(globals, text, config, index);
                let path = self.file(index)?;
                let name = edit.text.trim().to_string();
                Some(if save && name != self.items[index].id {
                    EditEnd::Save { path, name }
                } else {
                    EditEnd::Cancel
                })
            }
        }
    }

    /// Stop editing without renaming.
    pub fn cancel_edit(&mut self, globals: &Globals, text: &mut Text, config: &Config) {
        if let Some(edit) = self.edit.take() {
            self.draw(globals, text, config, edit.index);
        }
    }

    /// Whether `surface` is the icon whose name is edited.
    pub fn is_edited(&self, surface: &WlSurface) -> bool {
        self.edit
            .as_ref()
            .and_then(|e| self.views.get(e.index))
            .is_some_and(|v| v.surface == *surface)
    }

    /// A file was renamed from `old` to `new`: its icon keeps its cell.
    pub fn renamed(&mut self, config: &Config, old: &str, new: &str) {
        // Its current cell, saved or not.
        let shown = self.index_of(old).zip(self.host.as_ref()).map(|(i, host)| {
            let (c, r) = Grid::new(config, host.area).cell_at(self.views[i].pos);
            (c as u32, r as u32)
        });
        if let Some(cell) = shown.or_else(|| self.positions.get(old)) {
            self.positions.set(new, cell);
            self.positions.save();
        }
    }

    /// The icon of the item with this id (file name).
    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.items.iter().position(|i| i.id == id)
    }

    /// The selected icons.
    pub fn selection(&self) -> &[usize] {
        &self.selected
    }

    /// Put the item with file name `id` (made just now) in the cell at `at` on the
    /// wallpaper, before the rescan that shows it.
    pub fn place_new(&mut self, config: &Config, id: &str, at: (f64, f64)) {
        self.place_new_many(config, &[id], at);
    }

    /// `place_new` for several new items: the first in the cell at `at`, the others in
    /// the free cells nearest to it.
    pub fn place_new_many(&mut self, config: &Config, ids: &[&str], at: (f64, f64)) {
        let Some(host) = &self.host else { return };
        let grid = Grid::new(config, host.area);
        let (x, y) = (at.0 as i32 - grid.cell.0 / 2, at.1 as i32 - grid.cell.1 / 2);
        let mut taken: Vec<(i32, i32)> = self.views.iter().map(|v| grid.cell_at(v.pos)).collect();
        for id in ids {
            let (c, r) = grid.nearest_free((x, y), &taken);
            taken.push((c, r));
            self.positions.set(id, (c as u32, r as u32));
        }
        self.positions.save();
    }

    pub fn item(&self, index: usize) -> Option<(&str, &Open, bool)> {
        self.items
            .get(index)
            .map(|i| (i.label.as_str(), &i.open, i.is_trash()))
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        if let Some(band) = self.band.take() {
            band.destroy();
        }
        for v in self.views.drain(..) {
            v.destroy();
        }
    }
}

/// The name field under an icon: a light box, the selection in the accent color, the
/// cursor; the text scrolls to keep the cursor in view.
#[allow(clippy::too_many_arguments)]
fn draw_field(
    pixmap: &mut Pixmap,
    text: &mut Text,
    style: &jantar_ui::Style,
    accent: Color,
    edit: &Edit,
    top: i32,
    line_h: u32,
    factor: f32,
) {
    let pad = (4.0 * factor).round() as i32;
    let (w, h) = (pixmap.width() as i32, pixmap.height() as i32);
    let (fx, fy) = (pad / 2, (top - pad / 2).max(0));
    let (fw, fh) = (w - pad, (line_h as i32 + pad).min(h - fy));
    render::fill_rounded(
        pixmap,
        fx as f32,
        fy as f32,
        fw as f32,
        fh as f32,
        3.0 * factor,
        Color::rgb(0xfa, 0xfa, 0xfa),
    );
    let dark = jantar_ui::Style {
        color: Color::rgb(0x1a, 0x1a, 0x1a),
        ..*style
    };
    let at = |text: &mut Text, i: usize| text.measure(&edit.text[..i], &dark).0 as i32;
    let (a, b) = edit.selection();
    let (xa, xb, xc) = (at(text, a), at(text, b), at(text, edit.cursor));
    let full = text.measure(&edit.text, &dark).0 as i32;
    let room = fw - 2 * pad;
    // Centred when it fits, else scrolled so the cursor shows.
    let x0 = if full <= room {
        fx + (fw - full) / 2
    } else {
        fx + pad - (xc - room + pad).clamp(0, full - room)
    };
    if a != b {
        let sel = Color { a: 0x90, ..accent };
        render::fill_rounded(
            pixmap,
            (x0 + xa) as f32,
            top as f32,
            (xb - xa) as f32,
            line_h as f32,
            0.0,
            sel,
        );
    } else {
        let caret = Color::rgb(0x1a, 0x1a, 0x1a);
        render::fill_rounded(
            pixmap,
            (x0 + xc) as f32,
            top as f32,
            factor.max(1.0),
            line_h as f32,
            0.0,
            caret,
        );
    }
    let field = Rect {
        x: fx.max(0) as u32,
        y: fy as u32,
        w: fw.max(0) as u32,
        h: fh.max(0) as u32,
    };
    text.draw(pixmap, &edit.text, &dark, x0, top, field);
}

/// The rectangle between two points (x, y, w, h), at least 1x1.
fn band_rect(a: (f64, f64), b: (f64, f64)) -> (i32, i32, i32, i32) {
    let (x0, x1) = (a.0.min(b.0).round() as i32, a.0.max(b.0).round() as i32);
    let (y0, y1) = (a.1.min(b.1).round() as i32, a.1.max(b.1).round() as i32);
    (x0, y0, (x1 - x0).max(1), (y1 - y0).max(1))
}

fn overlaps(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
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
        self.assign_with(items, |id| positions.get(id))
    }

    /// [`Grid::assign`] with the wanted cells from `wanted`.
    fn assign_with(&self, items: &[Item], wanted: impl Fn(&str) -> Option<(u32, u32)>) -> Vec<(i32, i32)> {
        let mut out: Vec<Option<(i32, i32)>> = vec![None; items.len()];
        let mut taken: Vec<(i32, i32)> = Vec::new();
        for (i, item) in items.iter().enumerate() {
            if let Some((c, r)) = wanted(&item.id) {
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

    #[test]
    fn a_new_item_does_not_move_the_others() {
        let grid = Grid::new(&Config::default(), (0, 0, 1920, 1040));
        let before = grid.assign(&[item("a"), item("c")], &Positions::default());
        // "b" sorts between them; the icons there keep their current cells.
        let now = |id: &str| match id {
            "a" => Some((before[0].0 as u32, before[0].1 as u32)),
            "c" => Some((before[1].0 as u32, before[1].1 as u32)),
            _ => None,
        };
        let cells = grid.assign_with(&[item("a"), item("b"), item("c")], now);
        assert_eq!((cells[0], cells[2]), (before[0], before[1]));
        assert!(cells[1] != cells[0] && cells[1] != cells[2]);
    }
}
