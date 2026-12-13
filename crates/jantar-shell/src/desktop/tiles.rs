//! Plugin tiles on the desktop (`[[desktop.tiles]]`): each a `wl_subsurface` of the main
//! monitor's wallpaper, like the icons, drawn from the plugin's `view("desktop")`.
//! A tile is dragged with the left button (its place is saved), clicked like the plugin's
//! panel widget, and has a menu on the right button.

use jantar_config::{Color, Config, Theme, Tile, TileSize};
use jantar_ui::{Rect, Style, Text, line_height};
use jantar_xdg::icons::Icons;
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
use tiny_skia::{Pixmap, PixmapPaint, Transform};

use super::{BTN_LEFT, BTN_RIGHT, DRAG_START, Host};
use crate::plugins::{self, View};
use crate::render::{self, Target};
use crate::shell::{Globals, Ignore, Shell};
use crate::widgets::{IconTheme, chart};

/// Linux input button code of the middle button.
const BTN_MIDDLE: u32 = 0x112;
/// Room inside a tile (logical px).
const PAD: f32 = 12.0;

/// What the shell should do after a pointer event on a tile.
pub enum Event {
    /// Pass a click ("left" or "middle") to the plugin.
    Click(String, &'static str),
    /// Right button on tile `index` (its place in `desktop.tiles`) at `at` (wallpaper
    /// coordinates).
    Menu {
        index: usize,
        at: (f64, f64),
        serial: u32,
    },
    /// Tile `index` was dragged to `pos` (wallpaper coordinates): save it.
    Moved { index: usize, pos: (i32, i32) },
}

struct TileView {
    tile: Tile,
    /// Its place in `config.desktop.tiles` (tiles with a bad name are skipped, so it can
    /// differ from its place in `views`).
    slot: usize,
    surface: WlSurface,
    subsurface: WlSubsurface,
    viewport: Option<WpViewport>,
    /// Top-left corner on the wallpaper (logical px).
    pos: (i32, i32),
    icon: IconCache,
}

/// A tile's icon: its name, device size, tint and image (kept between draws).
pub type IconCache = Option<(String, u32, jantar_config::Color, Option<Pixmap>)>;

impl TileView {
    fn destroy(self) {
        if let Some(v) = self.viewport {
            v.destroy();
        }
        self.subsurface.destroy();
        self.surface.destroy();
    }
}

/// The wallpaper surface, the area tiles may use (logical px) and the scale.
type Place = (WlSurface, (i32, i32, i32, i32), u32);

struct Press {
    index: usize,
    button: u32,
    /// Pointer position on the tile at the press.
    grab: (f64, f64),
    dragging: bool,
}

pub struct Tiles {
    views: Vec<TileView>,
    /// The wallpaper the tiles stand on: its surface, free area and scale.
    host: Option<Place>,
    pool: Option<SlotPool>,
    format: Format,
    press: Option<Press>,
}

impl Tiles {
    pub fn new(globals: &Globals) -> Self {
        Self {
            views: Vec::new(),
            host: None,
            pool: None,
            format: render::pick_format(&globals.shm),
            press: None,
        }
    }

    pub fn owns(&self, surface: &WlSurface) -> bool {
        self.views.iter().any(|v| v.surface == *surface)
    }

    /// The tile at `slot` in `desktop.tiles`, if it is shown.
    pub fn tile(&self, slot: usize) -> Option<&Tile> {
        self.views.iter().find(|v| v.slot == slot).map(|v| &v.tile)
    }

    /// The tiles of `config` on `host` (None: nowhere): surfaces made, moved or dropped,
    /// everything drawn when something changed.
    #[allow(clippy::too_many_arguments)]
    pub fn sync(
        &mut self,
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        text: &mut Text,
        icons: &IconTheme,
        config: &Config,
        plugins: &plugins::Host,
        host: Option<&Host>,
    ) {
        let host = host.map(|h| (h.parent.clone(), h.area, h.scale120));
        let tiles: Vec<(usize, &Tile)> = config
            .desktop
            .tiles
            .iter()
            .enumerate()
            .filter(|(_, t)| jantar_config::is_plugin_name(&t.plugin))
            .collect();
        let same_host = self.host == host;
        let same_tiles =
            self.views.len() == tiles.len()
                && self.views.iter().zip(&tiles).all(|(v, (slot, t))| {
                    v.slot == *slot && v.tile.plugin == t.plugin && v.tile.size == t.size
                });
        if same_host && same_tiles {
            // Only places may have changed (a drag saved, the file edited).
            let mut moved = false;
            for (v, (_, t)) in self.views.iter_mut().zip(&tiles) {
                if v.tile != **t {
                    v.tile = (*t).clone();
                    let pos = place(&v.tile, self.host.as_ref().map(|h| h.1));
                    if pos != v.pos {
                        v.pos = pos;
                        v.subsurface.set_position(pos.0, pos.1);
                        moved = true;
                    }
                }
            }
            if moved && let Some((parent, ..)) = &self.host {
                parent.commit();
            }
            return;
        }
        self.press = None;
        for v in self.views.drain(..) {
            v.destroy();
        }
        self.host = host;
        let Some((parent, area, _)) = self.host.clone() else {
            return;
        };
        let Some(subcompositor) = &globals.subcompositor else {
            log::warn!("desktop tiles need wl_subcompositor");
            return;
        };
        for (slot, t) in tiles {
            let surface = globals.compositor.create_surface(qh);
            let subsurface = subcompositor.get_subsurface(&surface, &parent, qh, Ignore);
            subsurface.set_desync();
            let pos = place(t, Some(area));
            subsurface.set_position(pos.0, pos.1);
            let viewport = globals
                .viewporter
                .as_ref()
                .map(|v| v.get_viewport(&surface, qh, Ignore));
            self.views.push(TileView {
                tile: t.clone(),
                slot,
                surface,
                subsurface,
                viewport,
                pos,
                icon: None,
            });
        }
        for i in 0..self.views.len() {
            self.draw(globals, text, icons, config, plugins, i);
        }
        parent.commit();
        log::debug!("desktop: {} tiles", self.views.len());
    }

    /// Redraw the tiles of plugin `name` (its view changed; None: all).
    pub fn redraw(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        icons: &IconTheme,
        config: &Config,
        plugins: &plugins::Host,
        name: Option<&str>,
    ) {
        for i in 0..self.views.len() {
            if name.is_none_or(|n| self.views[i].tile.plugin == n) {
                self.draw(globals, text, icons, config, plugins, i);
            }
        }
    }

    fn draw(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        icons: &IconTheme,
        config: &Config,
        plugins: &plugins::Host,
        index: usize,
    ) {
        let Some((_, _, scale120)) = self.host.clone() else {
            return;
        };
        let Some(view) = self.views.get_mut(index) else {
            return;
        };
        let (lw, lh) = view.tile.size.size();
        let f = scale120 as f32 / 120.0;
        let fractional = scale120 % 120 != 0;
        let dev = |v: f32| (v * f).round();
        let (w, h) = (dev(lw as f32) as u32, dev(lh as f32) as u32);
        let Some(mut pixmap) = Pixmap::new(w.max(1), h.max(1)) else {
            return;
        };
        let plugin = plugins.get(&view.tile.plugin);
        let (tile, title) = match &plugin {
            Some(p) => {
                let p = p.borrow();
                (p.tile().clone(), p.title().to_owned())
            }
            None => (
                View {
                    text: "…".into(),
                    dim: true,
                    ..View::default()
                },
                view.tile.plugin.clone(),
            ),
        };
        let theme = &config.theme;
        let card = faded(theme.background, 0.82);
        paint_tile(
            &mut pixmap,
            text,
            theme,
            card,
            &tile,
            &title,
            view.tile.size,
            &mut view.icon,
            icons,
            f,
        );
        let pool = match &mut self.pool {
            Some(p) => p,
            None => match SlotPool::new((w * h * 4) as usize * 2, &globals.shm) {
                Ok(p) => self.pool.insert(p),
                Err(e) => {
                    log::warn!("desktop tiles: cannot create shm pool: {e}");
                    return;
                }
            },
        };
        let target = match (&view.viewport, fractional) {
            (Some(v), true) => Target::Viewport(v, (lw, lh)),
            _ => Target::BufferScale(scale120.div_ceil(120) as i32),
        };
        if !fractional && let Some(v) = &view.viewport {
            v.set_destination(-1, -1);
        }
        render::present(pool, self.format, &view.surface, &pixmap, target, &[]);
    }

    /// A pointer event on one of the tiles.
    pub fn pointer(&mut self, ev: &PointerEvent) -> Option<Event> {
        let index = self.views.iter().position(|v| v.surface == ev.surface)?;
        match ev.kind {
            PointerEventKind::Press { button, serial, .. } => {
                if button == BTN_RIGHT {
                    self.press = None;
                    let pos = self.views[index].pos;
                    let at = (pos.0 as f64 + ev.position.0, pos.1 as f64 + ev.position.1);
                    return Some(Event::Menu {
                        index: self.views[index].slot,
                        at,
                        serial,
                    });
                }
                self.press = Some(Press {
                    index,
                    button,
                    grab: ev.position,
                    dragging: false,
                });
                None
            }
            PointerEventKind::Motion { .. } => {
                let press = self.press.as_mut().filter(|p| p.button == BTN_LEFT)?;
                let (dx, dy) = (ev.position.0 - press.grab.0, ev.position.1 - press.grab.1);
                if !press.dragging && dx.hypot(dy) < DRAG_START {
                    return None;
                }
                press.dragging = true;
                let i = press.index;
                let area = self.host.as_ref().map(|h| h.1);
                let v = self.views.get_mut(i)?;
                let wanted = (v.pos.0 + dx.round() as i32, v.pos.1 + dy.round() as i32);
                let pos = clamp(wanted, v.tile.size, area);
                if pos != v.pos {
                    v.pos = pos;
                    v.subsurface.set_position(pos.0, pos.1);
                    if let Some((parent, ..)) = &self.host {
                        parent.commit();
                    }
                }
                None
            }
            PointerEventKind::Release { .. } => {
                let press = self.press.take()?;
                let v = self.views.get(press.index)?;
                if press.dragging {
                    Some(Event::Moved {
                        index: v.slot,
                        pos: v.pos,
                    })
                } else if press.button == BTN_LEFT {
                    Some(Event::Click(v.tile.plugin.clone(), "left"))
                } else if press.button == BTN_MIDDLE {
                    Some(Event::Click(v.tile.plugin.clone(), "middle"))
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}

impl Drop for Tiles {
    fn drop(&mut self) {
        for v in self.views.drain(..) {
            v.destroy();
        }
    }
}

/// Where tile `t` stands: its saved place, kept inside `area`.
fn place(t: &Tile, area: Option<(i32, i32, i32, i32)>) -> (i32, i32) {
    clamp((t.x, t.y), t.size, area)
}

fn clamp((x, y): (i32, i32), size: TileSize, area: Option<(i32, i32, i32, i32)>) -> (i32, i32) {
    let Some((ax, ay, aw, ah)) = area else {
        return (x, y);
    };
    let (w, h) = size.size();
    (
        x.min(ax + aw - w as i32).max(ax),
        y.min(ay + ah - h as i32).max(ay),
    )
}

/// Every pixel in color `c`, keeping its coverage.
fn tint(img: &mut Pixmap, c: Color) {
    for px in img.pixels_mut() {
        let a = px.alpha();
        let m = |v: u8| ((u16::from(v) * u16::from(a) + 127) / 255) as u8;
        if let Some(p) = tiny_skia::PremultipliedColorU8::from_rgba(m(c.r), m(c.g), m(c.b), a) {
            *px = p;
        }
    }
}

pub fn faded(c: Color, alpha: f32) -> Color {
    Color {
        a: (f32::from(c.a) * alpha) as u8,
        ..c
    }
}

/// Draw a tile: a rounded card, the plugin's icon and title, its text large with the meter
/// beside it, its lines, and its graph along the bottom.
#[allow(clippy::too_many_arguments)]
pub fn paint_tile(
    pm: &mut Pixmap,
    text: &mut Text,
    theme: &Theme,
    card: Color,
    view: &View,
    title: &str,
    size: TileSize,
    icon: &mut IconCache,
    icons: &IconTheme,
    f: f32,
) {
    let (w, h) = (pm.width() as f32, pm.height() as f32);
    render::fill_rounded(pm, 0.0, 0.0, w, h, 12.0 * f, card);
    let fade = if view.dim || view.hidden { 0.5 } else { 1.0 };
    let fg = faded(theme.foreground, fade);
    let pad = PAD * f;
    let clip = Rect {
        x: 0,
        y: 0,
        w: pm.width(),
        h: pm.height(),
    };
    let font = theme.font_size.get() as f32;
    // The header: icon and title.
    let small = Style {
        font: &theme.font,
        px: font * 0.9 * f,
        color: faded(theme.foreground, 0.7),
    };
    let head_h = line_height(small.px) as f32;
    let mut x = pad;
    if let Some(name) = &view.icon {
        let px = head_h.round() as u32;
        // (A symbolic icon takes the text's color: a new theme draws it again.)
        if icon
            .as_ref()
            .is_none_or(|(n, s, c, _)| n != name || *s != px || *c != theme.foreground)
        {
            let mut icon_theme = icons.borrow_mut();
            let image = icon_theme
                .get_or_insert_with(Icons::new)
                .lookup_or_symbolic(name, px, 1)
                .and_then(|p| {
                    let mut img = jantar_xdg::icons::render(&p, px)?;
                    // Symbolic icons are drawn dark, for light backgrounds: in the text's color.
                    if p.file_stem()
                        .is_some_and(|s| s.to_string_lossy().ends_with("-symbolic"))
                    {
                        tint(&mut img, theme.foreground);
                    }
                    Some(img)
                });
            *icon = Some((name.clone(), px, theme.foreground, image));
        }
        if let Some((_, _, _, Some(img))) = &*icon {
            let paint = PixmapPaint {
                opacity: fade,
                ..PixmapPaint::default()
            };
            pm.draw_pixmap(
                pad as i32,
                pad as i32,
                img.as_ref(),
                &paint,
                Transform::identity(),
                None,
            );
            x += head_h + 6.0 * f;
        }
    }
    let heading = if view.title.is_empty() { title } else { &view.title };
    text.draw(pm, heading, &small, x as i32, pad as i32, clip);
    let mut y = pad + head_h + 4.0 * f;
    // The graph lies along the bottom, under the text: lines may run over it, so with
    // lines it is drawn faint.
    let bottom = h - pad;
    if view.graph.len() >= 2 {
        let gh = (h * 0.3).round();
        chart::graph(
            pm,
            (pad, bottom - gh, w - 2.0 * pad, gh),
            &view.graph,
            theme.accent,
            view.dim || !view.lines.is_empty(),
        );
    }
    let meter_h = (6.0 * f).round();
    let gap = 12.0 * f;
    // The text, as large as the room allows ("—" when the plugin has nothing to show),
    // with the meter beside it when there is room, else under it.
    let main = if view.hidden { "—" } else { view.text.as_str() };
    let mut meter_done = view.value.is_none();
    if !main.is_empty() {
        let mut px = font * if size == TileSize::Small { 1.6 } else { 2.1 } * f;
        let max_w = (w - 2.0 * pad) as u32;
        let mut big = Style {
            font: &theme.font,
            px,
            color: fg,
        };
        while px > font * f && text.measure(main, &big).0 > max_w {
            px *= 0.9;
            big.px = px;
        }
        let lh = line_height(px) as f32;
        if y + lh <= bottom + 2.0 * f {
            text.draw(pm, main, &big, pad as i32, y as i32, clip);
            let room = w - 2.0 * pad - text.measure(main, &big).0 as f32 - gap;
            if let Some(value) = view.value
                && room >= 40.0 * f
            {
                let mw = room.min(160.0 * f);
                chart::meter(
                    pm,
                    (w - pad - mw, (y + (lh - meter_h) / 2.0).round(), mw, meter_h),
                    value,
                    theme.foreground,
                    theme.accent,
                    view.dim,
                );
                meter_done = true;
            }
            y += lh;
        }
    }
    if !meter_done
        && let Some(value) = view.value
        && y + meter_h <= bottom
    {
        chart::meter(
            pm,
            (pad, y + 2.0 * f, w - 2.0 * pad, meter_h),
            value,
            theme.foreground,
            theme.accent,
            view.dim,
        );
        y += meter_h + 8.0 * f;
    }
    let normal = Style {
        font: &theme.font,
        px: font * 0.95 * f,
        color: faded(theme.foreground, 0.85 * fade),
    };
    let lh = line_height(normal.px) as f32;
    for line in &view.lines {
        if y + lh > bottom + 2.0 * f {
            break;
        }
        text.draw(pm, line, &normal, pad as i32, y as i32, clip);
        y += lh;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_stay_inside_the_area() {
        let area = Some((0, 0, 1000, 600));
        assert_eq!(clamp((5000, -20), TileSize::Medium, area), (770, 0));
        assert_eq!(clamp((40, 50), TileSize::Small, area), (40, 50));
        // Larger than the area: its top-left corner stays visible.
        assert_eq!(clamp((40, 50), TileSize::Large, Some((0, 0, 100, 100))), (0, 0));
    }
}
