//! Plugin tiles on the desktop (`[[desktop.tiles]]`): each a `wl_subsurface` of its
//! monitor's wallpaper (`output`, else the main monitor), like the icons, drawn from the
//! plugin's `view("desktop")`. A tile is dragged with the left button, also to another
//! monitor (its place is saved), clicked like the plugin's panel widget, and has a menu on
//! the right button.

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

use super::{BTN_LEFT, BTN_RIGHT, DRAG_START, Host, Spot, spot_at};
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
    /// Right button on tile `index` (its place in `desktop.tiles`) at `at`.
    Menu { index: usize, at: Spot, serial: u32 },
    /// Tile `index` was dragged to `pos` (wallpaper coordinates) on monitor `output` (also
    /// when it was waiting there for its own monitor): save it.
    Moved {
        index: usize,
        output: Option<String>,
        pos: (i32, i32),
    },
}

struct TileView {
    tile: Tile,
    /// Its place in `config.desktop.tiles` (tiles with a bad name are skipped, so it can
    /// differ from its place in `views`).
    slot: usize,
    surface: WlSurface,
    subsurface: WlSubsurface,
    viewport: Option<WpViewport>,
    /// Its monitor: an index in `Tiles::hosts`.
    host: usize,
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

struct Press {
    index: usize,
    button: u32,
    /// Pointer position on the tile at the press.
    grab: (f64, f64),
    dragging: bool,
}

pub struct Tiles {
    views: Vec<TileView>,
    /// The monitors tiles stand on, the main one first.
    hosts: Vec<Host>,
    pool: Option<SlotPool>,
    format: Format,
    press: Option<Press>,
}

impl Tiles {
    pub fn new(globals: &Globals) -> Self {
        Self {
            views: Vec::new(),
            hosts: Vec::new(),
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

    /// The tiles of `config` on `hosts` (empty: nowhere): surfaces made, moved or
    /// dropped, everything drawn when something changed.
    #[allow(clippy::too_many_arguments)]
    pub fn sync(
        &mut self,
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        text: &mut Text,
        icons: &IconTheme,
        config: &Config,
        plugins: &plugins::Host,
        hosts: &[Host],
    ) {
        // Each tile on its monitor; none named or not connected: the main one.
        let host_of = |t: &Tile| {
            t.output
                .as_deref()
                .and_then(|o| hosts.iter().position(|h| h.name == o))
                .unwrap_or(0)
        };
        let tiles: Vec<(usize, &Tile, usize)> = config
            .desktop
            .tiles
            .iter()
            .enumerate()
            .filter(|(_, t)| jantar_config::is_plugin_name(&t.plugin))
            .map(|(slot, t)| (slot, t, host_of(t)))
            .collect();
        let same_hosts = self.hosts == hosts;
        let same_tiles = self.views.len() == tiles.len()
            && self.views.iter().zip(&tiles).all(|(v, (slot, t, h))| {
                v.slot == *slot && v.tile.plugin == t.plugin && v.tile.size == t.size && v.host == *h
            });
        if same_hosts && same_tiles {
            // Only places may have changed (a drag saved, the file edited).
            let mut moved = false;
            for (v, (_, t, _)) in self.views.iter_mut().zip(&tiles) {
                if v.tile != **t {
                    v.tile = (*t).clone();
                    let pos = place(&v.tile, self.hosts.get(v.host).map(|h| h.area));
                    if pos != v.pos {
                        v.pos = pos;
                        v.subsurface.set_position(pos.0, pos.1);
                        moved = true;
                    }
                }
            }
            if moved {
                self.commit_hosts();
            }
            return;
        }
        self.press = None;
        for v in self.views.drain(..) {
            v.destroy();
        }
        self.hosts = hosts.to_vec();
        if self.hosts.is_empty() {
            return;
        }
        let Some(subcompositor) = &globals.subcompositor else {
            log::warn!("desktop tiles need wl_subcompositor");
            return;
        };
        for (slot, t, host) in tiles {
            let surface = globals.compositor.create_surface(qh);
            let subsurface = subcompositor.get_subsurface(&surface, &self.hosts[host].parent, qh, Ignore);
            subsurface.set_desync();
            let pos = place(t, Some(self.hosts[host].area));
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
                host,
                pos,
                icon: None,
            });
        }
        for i in 0..self.views.len() {
            self.draw(globals, text, icons, config, plugins, i);
        }
        self.commit_hosts();
        log::debug!("desktop: {} tiles", self.views.len());
        for v in &self.views {
            let name = self.hosts.get(v.host).map_or("?", |h| h.name.as_str());
            log::debug!("desktop: tile {} on {name} at {:?}", v.tile.plugin, v.pos);
        }
    }

    fn commit_hosts(&self) {
        for h in &self.hosts {
            h.parent.commit();
        }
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
        let Some(view) = self.views.get_mut(index) else {
            return;
        };
        let Some(scale120) = self.hosts.get(view.host).map(|h| h.scale120) else {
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
                    let v = &self.views[index];
                    let at = Spot {
                        output: self.hosts.get(v.host)?.output,
                        at: (v.pos.0 as f64 + ev.position.0, v.pos.1 as f64 + ev.position.1),
                    };
                    return Some(Event::Menu {
                        index: v.slot,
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
                let v = self.views.get_mut(i)?;
                let host = self.hosts.get(v.host)?;
                // Over another monitor it waits at the edge; it goes there when let go.
                let wanted = (v.pos.0 + dx.round() as i32, v.pos.1 + dy.round() as i32);
                let pos = clamp(wanted, v.tile.size, Some(host.area));
                if pos != v.pos {
                    v.pos = pos;
                    v.subsurface.set_position(pos.0, pos.1);
                    host.parent.commit();
                }
                None
            }
            PointerEventKind::Release { .. } => {
                let press = self.press.take()?;
                let v = self.views.get(press.index)?;
                if press.dragging {
                    // Let go on another monitor: the tile goes there, its grab point under
                    // the pointer (kept inside when the next sync places it).
                    let own = self.hosts.get(v.host)?;
                    let layout = (
                        f64::from(own.origin.0 + v.pos.0) + ev.position.0,
                        f64::from(own.origin.1 + v.pos.1) + ev.position.1,
                    );
                    let to = spot_at(&self.hosts, layout)
                        .and_then(|s| {
                            self.hosts
                                .iter()
                                .position(|h| h.output == s.output)
                                .map(|h| (h, s))
                        })
                        .filter(|&(h, _)| h != v.host);
                    let (host, pos) = match to {
                        Some((h, s)) => (
                            h,
                            (
                                (s.at.0 - press.grab.0).round() as i32,
                                (s.at.1 - press.grab.1).round() as i32,
                            ),
                        ),
                        None => (v.host, v.pos),
                    };
                    // Saved with the monitor it was let go on (like the icons), also when
                    // it was only waiting there for its own: its place is there now.
                    Some(Event::Moved {
                        index: v.slot,
                        output: self.hosts.get(host).map(|h| h.name.clone()),
                        pos,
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
