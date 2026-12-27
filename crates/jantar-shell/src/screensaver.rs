//! The screensaver: after `[screensaver] after` idle minutes every monitor shows its
//! wallpaper, blurred and dimmed, with the time and the date, until the computer is used
//! again; the screens go off later (`[power] screen_off_after`).
//!
//! The picture is drawn once from the small copy of the wallpaper the panel's blur also
//! uses. On it stand the panels of `[[screensaver.panels]]` (the clock, the date, the
//! month, the battery, plugins' tiles), each a subsurface of its own: they are drawn again
//! each minute (and a plugin's when its view changes) without drawing the picture, and
//! every few minutes they move by a few pixels, so that nothing burns into a screen. The
//! "drift" animation moves a few soft lights under them: each light is a subsurface drawn
//! once and only moved, so the compositor does the work and the shell draws nothing per
//! frame. Any other animation is a plugin's board of cells (see `cells`) on one subsurface
//! under them, drawn small and enlarged by the compositor. The plugin runs only while the
//! screensaver is shown, once for each monitor.
//!
//! It covers the panel, takes the keyboard (the key that wakes the computer does not reach
//! a window) and hides the pointer. Everything is dropped when it goes away. Shown to
//! place the panels (`Mode::Edit`), it keeps the pointer, a panel is dragged with the left
//! button and Esc or the right button ends it.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jantar_config::{Color, Fraction, Lang, Screensaver as Config, ScreensaverAnimation, Theme, TileSize};
use jantar_ui::{Rect, Style, Text};
use smithay_client_toolkit::{
    reexports::client::{
        QueueHandle,
        protocol::{wl_output::WlOutput, wl_subsurface::WlSubsurface, wl_surface::WlSurface},
    },
    reexports::protocols::wp::viewporter::client::wp_viewport::WpViewport,
    seat::pointer::{PointerEvent, PointerEventKind},
    shell::{
        WaylandSurface,
        wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerSurface},
    },
    shm::slot::SlotPool,
};
use tiny_skia::{
    FilterQuality, GradientStop, IntSize, Paint, Pixmap, PixmapPaint, Point, RadialGradient, Rect as SkRect,
    SpreadMode, Transform,
};

use crate::battery::{BatState, Charge};
use crate::calendar::Calendar;
use crate::cells::{self, Cells, Picture};
use crate::desktop::tiles::{IconCache, faded, paint_tile};
use crate::desktop::{BTN_LEFT, BTN_RIGHT};
use crate::loader::SharedBackdrop;
use crate::plugins::{self, Plugin, Stage, View as PluginView};
use crate::render::{self, Target};
use crate::shell::{Globals, Ignore, Shell};
use crate::tr::{Msg, tr};
use crate::widgets::IconTheme;

/// How often the lights move (a low rate: they are slow and soft).
pub const FRAME: Duration = Duration::from_millis(100);
/// Input in the first moment after it shows is not taken as a wish to end it (the hand
/// still on the mouse after "Preview").
const SETTLE: Duration = Duration::from_millis(1000);
/// Lights per monitor.
const LIGHTS: usize = 3;
/// Every so many minutes the panels move a little (against burn-in)...
const SHIFT_EVERY: i64 = 5;
/// ...to one of these offsets (logical px).
const SHIFTS: [(i32, i32); 4] = [(-2, -2), (2, -2), (2, 2), (-2, 2)];

/// Why it is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// No use for a while.
    #[default]
    Idle,
    /// The settings' "Preview": like `Idle`.
    Preview,
    /// To place the panels with the mouse: input does not end it.
    Edit,
}

/// What the shell should do after a pointer event while the panels are placed.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Panel `index` of `[[screensaver.panels]]` now has its middle at `at` (fractions).
    Moved { index: usize, at: (Fraction, Fraction) },
    /// Done (the right button).
    End,
}

/// What a panel shows.
#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Clock,
    Date,
    Calendar,
    Battery,
    Plugin(String),
}

impl Kind {
    fn of(name: &str) -> Self {
        match name {
            "clock" => Self::Clock,
            "date" => Self::Date,
            "calendar" => Self::Calendar,
            "battery" => Self::Battery,
            other => Self::Plugin(other.to_owned()),
        }
    }
}

struct Panel {
    /// Its place in `[[screensaver.panels]]`.
    index: usize,
    kind: Kind,
    size: TileSize,
    /// Where its middle is (fractions of the monitor).
    at: (f32, f32),
    surface: WlSurface,
    sub: WlSubsurface,
    pool: Option<SlotPool>,
    /// Top left and size, logical px (size 0: nothing to show).
    pos: (i32, i32),
    dim: (i32, i32),
    icon: IconCache,
    /// The cells of the animation's board it covers.
    covers: Vec<(u32, u32)>,
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.sub.destroy();
        self.surface.destroy();
    }
}

struct Press {
    /// The monitor's layer surface: the pointer is followed on it, which does not move
    /// (a panel's own surface moves under the pointer while it is dragged).
    view: WlSurface,
    panel: usize,
    /// The pointer from the panel's corner at the press.
    grab: (f64, f64),
}

/// One monitor's screensaver.
pub struct View {
    output: WlOutput,
    layer: LayerSurface,
    pool: Option<SlotPool>,
    /// Logical size, from the compositor.
    size: (u32, u32),
    /// Buffer scale (the output's scale rounded up).
    scale: i32,
    backdrop: Option<SharedBackdrop>,
    configured: bool,
    lights: Vec<Light>,
    board: Option<Board>,
    panels: Vec<Panel>,
}

struct Light {
    surface: WlSurface,
    sub: WlSubsurface,
    /// Top left, logical px.
    pos: (f32, f32),
    /// Logical px per second.
    vel: (f32, f32),
    /// Diameter, logical px.
    d: f32,
    /// Holds the light's buffer while it is shown.
    _pool: SlotPool,
}

impl Drop for Light {
    fn drop(&mut self) {
        self.sub.destroy();
        self.surface.destroy();
    }
}

/// A plugin's animation on one monitor.
struct Board {
    plugin: Plugin,
    stage: Arc<Mutex<Stage>>,
    /// Columns and rows, once the plugin gave its first board.
    grid: Option<(u32, u32)>,
    cells: Option<Arc<Cells>>,
    /// Cells close to a panel's text, drawn fainter.
    shade: Vec<bool>,
    picture: Picture,
    surface: WlSurface,
    sub: WlSubsurface,
    viewport: WpViewport,
    pool: SlotPool,
    /// Logical size.
    dim: (u32, u32),
}

impl Board {
    /// Show the board as it is now (applied with the picture's next commit).
    fn draw(&mut self, globals: &Globals, accent: Color) {
        let Some(cells) = &self.cells else {
            // The plugin was turned off, or has nothing to show.
            self.surface.attach(None, 0, 0);
            self.surface.commit();
            self.picture = Picture::default();
            return;
        };
        self.picture.update(cells, &self.shade, accent);
        // The same picture is not sent again.
        if self.picture.damage().is_empty() {
            return;
        }
        let Some(picture) = self.picture.pixmap() else {
            return;
        };
        render::present(
            &mut self.pool,
            render::pick_format(&globals.shm),
            &self.surface,
            picture,
            Target::Viewport(&self.viewport, self.dim),
            self.picture.damage(),
        );
    }
}

impl Drop for Board {
    fn drop(&mut self) {
        self.viewport.destroy();
        self.sub.destroy();
        self.surface.destroy();
    }
}

#[derive(Default)]
pub struct Screensaver {
    views: Vec<View>,
    since: Option<Instant>,
    /// The screens went off (or the screen locked): nothing moves.
    paused: bool,
    /// The minute the panels show, to redraw when it changes.
    minute: Option<i64>,
    seed: u32,
    mode: Mode,
    press: Option<Press>,
}

impl Screensaver {
    pub fn is_shown(&self) -> bool {
        self.since.is_some()
    }

    /// Past the first moment: input now ends it.
    pub fn settled(&self) -> bool {
        self.since.is_some_and(|t| t.elapsed() >= SETTLE)
    }

    /// Shown to place the panels.
    pub fn editing(&self) -> bool {
        self.is_shown() && self.mode == Mode::Edit
    }

    /// One of its surfaces (the picture and the panels; the lights take no input).
    pub fn owns(&self, surface: &WlSurface) -> bool {
        self.views
            .iter()
            .any(|v| v.layer.wl_surface() == surface || v.panels.iter().any(|p| p.surface == *surface))
    }

    /// Whether frames are wanted now (a plugin's board has a clock of its own).
    pub fn animating(&self, cfg: &Config) -> bool {
        self.is_shown() && !self.paused && cfg.animation == ScreensaverAnimation::Drift
    }

    /// Show it on `outputs` (output, its scale in 120ths, the wallpaper's small copy).
    pub fn show(
        &mut self,
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        outputs: Vec<(WlOutput, u32, Option<SharedBackdrop>)>,
        mode: Mode,
    ) {
        self.paused = false;
        if self.is_shown() {
            // Shown for the idle time: placing the panels starts afresh.
            if mode != Mode::Edit || self.mode == Mode::Edit {
                return;
            }
            self.hide();
        }
        self.mode = mode;
        self.press = None;
        self.since = Some(Instant::now());
        self.minute = None;
        self.seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.subsec_nanos() | 1);
        for (output, scale120, backdrop) in outputs {
            let surface = globals.compositor.create_surface(qh);
            let layer = globals.layer_shell.create_layer_surface(
                qh,
                surface,
                Layer::Overlay,
                Some("jantar-screensaver"),
                Some(&output),
            );
            layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
            // Over the panel too.
            layer.set_exclusive_zone(-1);
            layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
            layer.commit();
            self.views.push(View {
                output,
                layer,
                pool: None,
                size: (0, 0),
                scale: scale120.div_ceil(120).max(1) as i32,
                backdrop,
                configured: false,
                lights: Vec::new(),
                board: None,
                panels: Vec::new(),
            });
        }
        log::info!("screensaver shown on {} output(s) ({mode:?})", self.views.len());
    }

    /// Take it away (use again, or the settings changed).
    pub fn hide(&mut self) {
        if self.since.take().is_none() {
            return;
        }
        self.views.clear();
        self.paused = false;
        self.press = None;
        self.mode = Mode::Idle;
        log::info!("screensaver hidden");
    }

    /// The screens went off or the screen locked: stop moving.
    pub fn pause(&mut self) {
        if self.is_shown() && !self.paused {
            self.paused = true;
            // The plugins end; their last picture stays.
            for board in self.views.iter().filter_map(|v| v.board.as_ref()) {
                board.plugin.end();
            }
            log::debug!("screensaver paused");
        }
    }

    /// An output went away, or the compositor closed its surface.
    pub fn output_gone(&mut self, output: &WlOutput) {
        self.views.retain(|v| &v.output != output);
        self.press = None;
    }

    pub fn closed(&mut self, surface: &WlSurface) {
        self.views.retain(|v| v.layer.wl_surface() != surface);
        self.press = None;
        if self.views.is_empty() {
            self.hide();
        }
    }

    pub fn configure(
        &mut self,
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        surface: &WlSurface,
        size: (u32, u32),
        look: Look,
        text: &mut Text,
    ) {
        let mode = self.mode;
        let shift = self.shift();
        let seed = &mut self.seed;
        let Some(view) = self.views.iter_mut().find(|v| v.layer.wl_surface() == surface) else {
            return;
        };
        if size.0 == 0 || size.1 == 0 {
            return;
        }
        let resized = view.size != size;
        view.size = size;
        view.configured = true;
        view.draw(globals, text, &look, mode);
        if resized {
            // The animation first: the panels stand over it.
            match &look.cfg.animation {
                ScreensaverAnimation::None => {}
                ScreensaverAnimation::Drift => view.make_lights(globals, qh, &look, seed),
                ScreensaverAnimation::Plugin(name) => view.make_board(globals, qh, &look, name),
            }
            view.make_panels(globals, qh, &look, text, shift);
        }
    }

    /// The panels made again (`[[screensaver.panels]]` changed while it is shown).
    pub fn rebuild_panels(
        &mut self,
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        look: Look,
        text: &mut Text,
    ) {
        self.press = None;
        let shift = self.shift();
        for view in self.views.iter_mut().filter(|v| v.configured) {
            view.make_panels(globals, qh, &look, text, shift);
        }
    }

    /// Draw plugin `name`'s panels again (its view changed).
    pub fn redraw_plugin(&mut self, globals: &Globals, look: Look, text: &mut Text, name: &str) {
        let shift = self.shift();
        for view in self.views.iter_mut().filter(|v| v.configured) {
            let mut drawn = false;
            for i in 0..view.panels.len() {
                if view.panels[i].kind == Kind::Plugin(name.to_owned()) {
                    view.draw_panel(globals, &look, text, i, shift);
                    drawn = true;
                }
            }
            if drawn {
                view.cover();
                view.layer.wl_surface().commit();
            }
        }
    }

    /// The panels' offset now (none while they are placed).
    fn shift(&self) -> (i32, i32) {
        if self.mode == Mode::Edit {
            return (0, 0);
        }
        let minute = jantar_config::time::unix_seconds().div_euclid(60);
        SHIFTS[(minute / SHIFT_EVERY).rem_euclid(SHIFTS.len() as i64) as usize]
    }

    /// A pointer event while the panels are placed.
    pub fn pointer(&mut self, ev: &PointerEvent) -> Option<Event> {
        match ev.kind {
            PointerEventKind::Press { button, .. } if button == BTN_RIGHT => Some(Event::End),
            PointerEventKind::Press { button, .. } if button == BTN_LEFT => {
                let v = self.views.iter().find(|v| *v.layer.wl_surface() == ev.surface)?;
                let (x, y) = ev.position;
                // The top one under the pointer (later panels lie over earlier ones).
                let panel = v.panels.iter().rposition(|p| {
                    let (px, py) = (f64::from(p.pos.0), f64::from(p.pos.1));
                    x >= px && y >= py && x < px + f64::from(p.dim.0) && y < py + f64::from(p.dim.1)
                })?;
                let p = &v.panels[panel];
                self.press = Some(Press {
                    view: ev.surface.clone(),
                    panel,
                    grab: (x - f64::from(p.pos.0), y - f64::from(p.pos.1)),
                });
                None
            }
            PointerEventKind::Motion { .. } => {
                let press = self.press.as_ref().filter(|p| p.view == ev.surface)?;
                let view = self
                    .views
                    .iter_mut()
                    .find(|v| *v.layer.wl_surface() == press.view)?;
                let (w, h) = (view.size.0 as i32, view.size.1 as i32);
                let p = view.panels.get_mut(press.panel)?;
                let wanted = (
                    (ev.position.0 - press.grab.0).round() as i32,
                    (ev.position.1 - press.grab.1).round() as i32,
                );
                let pos = (
                    wanted.0.clamp(0, (w - p.dim.0).max(0)),
                    wanted.1.clamp(0, (h - p.dim.1).max(0)),
                );
                if pos != p.pos {
                    p.pos = pos;
                    p.sub.set_position(pos.0, pos.1);
                    view.layer.wl_surface().commit();
                }
                None
            }
            PointerEventKind::Release { button, .. } if button == BTN_LEFT => {
                let press = self.press.take()?;
                let view = self
                    .views
                    .iter_mut()
                    .find(|v| *v.layer.wl_surface() == press.view)?;
                let (w, h) = (view.size.0 as f32, view.size.1 as f32);
                let p = view.panels.get_mut(press.panel)?;
                let at = (
                    Fraction::clamped((p.pos.0 as f32 + p.dim.0 as f32 / 2.0) / w),
                    Fraction::clamped((p.pos.1 as f32 + p.dim.1 as f32 / 2.0) / h),
                );
                p.at = (at.0.get(), at.1.get());
                Some(Event::Moved { index: p.index, at })
            }
            _ => None,
        }
    }

    /// A plugin's thread sent the animation of load `generation` a new view.
    pub fn board_changed(
        &mut self,
        globals: &Globals,
        look: Look,
        text: &mut Text,
        generation: u64,
        new: PluginView,
    ) {
        if self.paused {
            return;
        }
        let shift = self.shift();
        let Some(view) = self.views.iter_mut().find(|v| {
            v.board
                .as_ref()
                .is_some_and(|b| b.plugin.generation() == generation)
        }) else {
            // Of a screensaver that is gone.
            return;
        };
        let Some(board) = &mut view.board else { return };
        let grid = new.cells.as_ref().map(|c| (c.width, c.height));
        let resized = grid.is_some() && grid != board.grid;
        board.cells = new.cells;
        if resized {
            // The board's size is known only now: which cells the panels cover.
            board.grid = grid;
            for i in 0..view.panels.len() {
                view.draw_panel(globals, &look, text, i, shift);
            }
            view.cover();
        }
        if let Some(board) = &mut view.board {
            board.draw(globals, look.theme.accent);
        }
        view.layer.wl_surface().commit();
    }

    /// Each frame: move the lights; each minute: draw the clock again.
    pub fn tick(&mut self, globals: &Globals, look: Look, text: &mut Text, dt: Duration) {
        if !self.is_shown() {
            return;
        }
        let minute = jantar_config::time::unix_seconds().div_euclid(60);
        if self.minute.is_some_and(|m| m != minute) {
            let shift = self.shift();
            for view in self
                .views
                .iter_mut()
                .filter(|v| v.configured && !v.panels.is_empty())
            {
                for i in 0..view.panels.len() {
                    view.draw_panel(globals, &look, text, i, shift);
                }
                view.cover();
                view.layer.wl_surface().commit();
            }
        }
        self.minute = Some(minute);
        if self.paused {
            return;
        }
        let dt = dt.as_secs_f32().min(0.5);
        for view in self
            .views
            .iter_mut()
            .filter(|v| v.configured && !v.lights.is_empty())
        {
            let (w, h) = (view.size.0 as f32, view.size.1 as f32);
            for l in &mut view.lights {
                for (p, v, max) in [(&mut l.pos.0, &mut l.vel.0, w), (&mut l.pos.1, &mut l.vel.1, h)] {
                    *p += *v * dt;
                    // Half a light may leave the screen, then it turns back.
                    let (lo, hi) = (-l.d / 2.0, max - l.d / 2.0);
                    if *p < lo || *p > hi {
                        *v = -*v;
                        *p = p.clamp(lo, hi);
                    }
                }
                l.sub.set_position(l.pos.0.round() as i32, l.pos.1.round() as i32);
            }
            // The new positions apply with the picture's commit.
            view.layer.wl_surface().commit();
        }
    }

    /// Time until the next tick, if one is wanted.
    pub fn next_tick(&self, cfg: &Config) -> Option<Duration> {
        if !self.is_shown() {
            return None;
        }
        if self.animating(cfg) {
            return Some(FRAME);
        }
        cfg.shown_panels().next().map(|_| {
            let s = jantar_config::time::unix_seconds().rem_euclid(60) as u64;
            Duration::from_secs(60 - s) + Duration::from_millis(50)
        })
    }

    pub fn note_minute(&mut self) {
        self.minute = Some(jantar_config::time::unix_seconds().div_euclid(60));
    }
}

/// What it looks like (from the configuration), and what its panels show.
#[derive(Clone, Copy)]
pub struct Look<'a> {
    pub cfg: &'a Config,
    /// All of it: a plugin's settings are taken from there.
    pub all: &'a jantar_config::Config,
    pub theme: &'a Theme,
    /// The wallpaper's color, when there is no picture.
    pub color: Color,
    pub lang: Lang,
    pub plugins: &'a plugins::Host,
    pub icons: &'a IconTheme,
    pub battery: &'a BatState,
}

impl View {
    fn draw(&mut self, globals: &Globals, text: &mut Text, look: &Look, mode: Mode) {
        let f = self.scale as f32;
        let (pw, ph) = ((self.size.0 as f32 * f) as u32, (self.size.1 as f32 * f) as u32);
        let Some(mut pm) = Pixmap::new(pw, ph) else { return };
        let c = look.color;
        pm.fill(tiny_skia::Color::from_rgba8(c.r, c.g, c.b, 255));
        if let Some(b) = &self.backdrop
            && let Some(small) = blurred(b)
        {
            let paint = PixmapPaint {
                quality: FilterQuality::Bilinear,
                ..PixmapPaint::default()
            };
            let (sx, sy) = (
                pw as f32 / small.width() as f32,
                ph as f32 / small.height() as f32,
            );
            pm.draw_pixmap(0, 0, small.as_ref(), &paint, Transform::from_scale(sx, sy), None);
        }
        let dim = (look.cfg.dim.get().clamp(0.0, 1.0) * 255.0).round() as u8;
        if let Some(rect) = SkRect::from_xywh(0.0, 0.0, pw as f32, ph as f32) {
            pm.fill_rect(
                rect,
                &solid(Color {
                    a: dim,
                    ..Color::rgb(0, 0, 0)
                }),
                Transform::identity(),
                None,
            );
        }
        if mode == Mode::Edit {
            hint(&mut pm, text, look);
        }
        let surface = self.layer.wl_surface().clone();
        if self.pool.is_none() {
            match SlotPool::new((pw * ph * 4) as usize, &globals.shm) {
                Ok(p) => self.pool = Some(p),
                Err(e) => {
                    log::error!("screensaver: cannot create shm pool: {e}");
                    return;
                }
            }
        }
        if let Some(pool) = &mut self.pool {
            let format = render::pick_format(&globals.shm);
            render::present(pool, format, &surface, &pm, Target::BufferScale(self.scale), &[]);
        }
    }

    /// The panels of `[[screensaver.panels]]`, as subsurfaces over the lights.
    fn make_panels(
        &mut self,
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        look: &Look,
        text: &mut Text,
        shift: (i32, i32),
    ) {
        self.panels.clear();
        let Some(subcompositor) = &globals.subcompositor else {
            return;
        };
        let parent = self.layer.wl_surface().clone();
        for (index, p) in look.cfg.shown_panels() {
            let kind = Kind::of(&p.panel);
            // A plugin that is not installed (or not running) is left out.
            if let Kind::Plugin(name) = &kind
                && look.plugins.get(name).is_none()
            {
                continue;
            }
            let surface = globals.compositor.create_surface(qh);
            let sub = subcompositor.get_subsurface(&surface, &parent, qh, Ignore);
            // The pointer goes to the monitor's layer under it (see `Press`).
            let region = globals.compositor.wl_compositor().create_region(qh, Ignore);
            surface.set_input_region(Some(&region));
            region.destroy();
            self.panels.push(Panel {
                index,
                kind,
                size: p.size,
                at: (p.x.get(), p.y.get()),
                surface,
                sub,
                pool: None,
                pos: (0, 0),
                dim: (0, 0),
                icon: None,
                covers: Vec::new(),
            });
        }
        for i in 0..self.panels.len() {
            self.draw_panel(globals, look, text, i, shift);
        }
        self.cover();
        parent.commit();
    }

    /// Draw panel `i` and put it in its place (applied with the picture's next commit).
    fn draw_panel(&mut self, globals: &Globals, look: &Look, text: &mut Text, i: usize, shift: (i32, i32)) {
        let scale = self.scale;
        let (w, h) = (self.size.0 as i32, self.size.1 as i32);
        let Some(p) = self.panels.get_mut(i) else { return };
        let f = scale as f32;
        let pm = match &p.kind {
            Kind::Clock => clock(text, look, h as f32, f, p.size),
            Kind::Date => date(text, look, h as f32, f, p.size),
            Kind::Calendar => calendar(text, look, f, p.size),
            Kind::Battery => battery(text, look, f, p.size, &mut p.icon),
            Kind::Plugin(name) => plugin(text, look, f, p.size, name, &mut p.icon),
        };
        let Some(pm) = pm.and_then(|pm| whole(pm, scale)) else {
            // Nothing to show (no battery): no buffer, no room.
            p.surface.attach(None, 0, 0);
            p.surface.commit();
            p.dim = (0, 0);
            p.covers.clear();
            return;
        };
        p.dim = (
            (pm.width() as f32 / f).ceil() as i32,
            (pm.height() as f32 / f).ceil() as i32,
        );
        let pool = match &mut p.pool {
            Some(pool) => pool,
            None => match SlotPool::new((pm.width() * pm.height() * 4) as usize, &globals.shm) {
                Ok(pool) => p.pool.insert(pool),
                Err(e) => {
                    log::error!("screensaver: cannot create shm pool: {e}");
                    return;
                }
            },
        };
        let format = render::pick_format(&globals.shm);
        render::present(pool, format, &p.surface, &pm, Target::BufferScale(scale), &[]);
        p.pos = place(p.at, p.dim, (w, h), shift);
        p.sub.set_position(p.pos.0, p.pos.1);
        p.covers = match self.board.as_ref().and_then(|b| b.grid) {
            Some(grid) => cells::covered(grid, self.size, &pm, p.pos, f),
            None => Vec::new(),
        };
    }

    /// The soft lights: a few round glows in warm colors and the accent, each its own
    /// subsurface, drawn once.
    fn make_lights(&mut self, globals: &Globals, qh: &QueueHandle<Shell>, look: &Look, seed: &mut u32) {
        self.lights.clear();
        let Some(sub) = &globals.subcompositor else {
            log::info!("screensaver: no wl_subcompositor, no animation");
            return;
        };
        let parent = self.layer.wl_surface().clone();
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let colors = [AMBER, look.theme.accent, WARM_WHITE];
        let format = render::pick_format(&globals.shm);
        for (i, color) in colors.into_iter().enumerate().take(LIGHTS) {
            let d = (h * [0.55, 0.42, 0.33][i]).round();
            let px = (d * self.scale as f32).round() as u32;
            let Some(pm) = glow(px, color) else { continue };
            let surface = globals.compositor.create_surface(qh);
            let subsurface = sub.get_subsurface(&surface, &parent, qh, Ignore);
            // Clicks and motion belong to the picture under it.
            let region = globals.compositor.wl_compositor().create_region(qh, Ignore);
            surface.set_input_region(Some(&region));
            region.destroy();
            let mut rnd = || (random(seed) % 10_000) as f32 / 10_000.0;
            let pos = (rnd() * (w - d / 2.0), rnd() * (h - d / 2.0));
            let speed = 14.0 + rnd() * 14.0;
            let angle = rnd() * std::f32::consts::TAU;
            let vel = (speed * angle.cos(), speed * angle.sin());
            subsurface.set_position(pos.0 as i32, pos.1 as i32);
            let mut pool = match SlotPool::new((px * px * 4) as usize, &globals.shm) {
                Ok(pool) => pool,
                Err(e) => {
                    log::error!("screensaver: cannot create shm pool: {e}");
                    continue;
                }
            };
            render::present(
                &mut pool,
                format,
                &surface,
                &pm,
                Target::BufferScale(self.scale),
                &[],
            );
            self.lights.push(Light {
                surface,
                sub: subsurface,
                pos,
                vel,
                d,
                _pool: pool,
            });
        }
        parent.commit();
    }

    /// Plugin `name`'s animation over the whole monitor (empty until its first view).
    fn make_board(&mut self, globals: &Globals, qh: &QueueHandle<Shell>, look: &Look, name: &str) {
        self.board = None;
        let (Some(sub), Some(viewporter)) = (&globals.subcompositor, &globals.viewporter) else {
            log::info!("screensaver: no wl_subcompositor or wp_viewporter, no animation");
            return;
        };
        // Room for a small picture; it grows when needed.
        let pool = match SlotPool::new(1 << 20, &globals.shm) {
            Ok(pool) => pool,
            Err(e) => {
                log::error!("screensaver: cannot create shm pool: {e}");
                return;
            }
        };
        let stage = Arc::new(Mutex::new(Stage {
            size: self.size,
            mask: None,
        }));
        let Some(plugin) = look.plugins.animation(name, look.all, look.lang, stage.clone()) else {
            log::warn!("screensaver: animation \"{name}\" is not an installed plugin");
            return;
        };
        let parent = self.layer.wl_surface().clone();
        let surface = globals.compositor.create_surface(qh);
        let subsurface = sub.get_subsurface(&surface, &parent, qh, Ignore);
        subsurface.set_position(0, 0);
        // Clicks and motion belong to the picture under it.
        let region = globals.compositor.wl_compositor().create_region(qh, Ignore);
        surface.set_input_region(Some(&region));
        region.destroy();
        let viewport = viewporter.get_viewport(&surface, qh, Ignore);
        self.board = Some(Board {
            plugin,
            stage,
            grid: None,
            cells: None,
            shade: Vec::new(),
            picture: Picture::default(),
            surface,
            sub: subsurface,
            viewport,
            pool,
            dim: self.size,
        });
        parent.commit();
    }

    /// Tell the animation which cells the panels cover now.
    fn cover(&mut self) {
        let Some(board) = &mut self.board else { return };
        let Some(grid) = board.grid else { return };
        let covers: Vec<(u32, u32)> = self
            .panels
            .iter()
            .flat_map(|p| p.covers.iter().copied())
            .collect();
        let mask = cells::mask(grid, &covers);
        if let Ok(mut stage) = board.stage.lock() {
            if stage.mask.as_deref() == Some(&mask[..]) {
                return;
            }
            stage.mask = Some(mask.into());
        }
        board.shade = cells::around(grid, &covers);
        board.plugin.stage_changed();
    }
}

/// The wallpaper's small copy, blurred.
fn blurred(b: &SharedBackdrop) -> Option<Pixmap> {
    let (w, h) = b.size;
    let mut data = b.rgba.clone();
    let r = (w.max(h) / 40).max(2) as usize;
    render::box_blur(&mut data, w as usize, h as usize, r);
    Pixmap::from_vec(data, IntSize::from_wh(w, h)?)
}

/// Top left of a panel `dim` large with its middle at `at` on a monitor `size` large,
/// moved by `shift`, kept on the monitor (logical px).
fn place(at: (f32, f32), dim: (i32, i32), size: (i32, i32), shift: (i32, i32)) -> (i32, i32) {
    let one = |at: f32, d: i32, s: i32, by: i32| {
        let x = (at * s as f32).round() as i32 - d / 2 + by;
        x.clamp(0, (s - d).max(0))
    };
    (
        one(at.0, dim.0, size.0, shift.0),
        one(at.1, dim.1, size.1, shift.1),
    )
}

/// The next number of a xorshift generator (`seed` is never 0).
fn random(seed: &mut u32) -> u32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    *seed
}

const WHITE: Color = Color::rgb(0xff, 0xff, 0xff);
const WARM_WHITE: Color = Color::rgb(0xff, 0xf1, 0xdc);
const AMBER: Color = Color::rgb(0xf2, 0xb2, 0x5c);

/// How large text panels are, as a part of the monitor's height.
fn text_scale(size: TileSize) -> f32 {
    match size {
        TileSize::Small => 0.5,
        TileSize::Medium => 0.72,
        TileSize::Large => 1.0,
    }
}

/// Lines of white text one under the other, centred, with a soft shadow (the picture
/// behind may be light).
fn text_panel(text: &mut Text, lines: &[(&str, Style)], f: f32) -> Option<Pixmap> {
    let sizes: Vec<(u32, u32)> = lines.iter().map(|(s, st)| text.measure(s, st)).collect();
    let pad = (8.0 * f).round() as u32;
    let w = sizes.iter().map(|s| s.0).max()? + 2 * pad;
    let h = sizes.iter().map(|s| s.1).sum::<u32>() + 2 * pad;
    let mut pm = Pixmap::new(w, h)?;
    let full = Rect { x: 0, y: 0, w, h };
    let off = (2.0 * f).round().max(1.0) as i32;
    let mut y = pad as i32;
    for ((s, st), (tw, th)) in lines.iter().zip(&sizes) {
        let x = (w as i32 - *tw as i32) / 2;
        let shadow = Style {
            color: Color {
                a: 90,
                ..Color::rgb(0, 0, 0)
            },
            ..*st
        };
        text.draw(&mut pm, s, &shadow, x + off, y + off, full);
        text.draw(&mut pm, s, st, x, y, full);
        y += *th as i32;
    }
    Some(pm)
}

/// The time, large, and the date under it.
fn clock(text: &mut Text, look: &Look, h: f32, f: f32, size: TileSize) -> Option<Pixmap> {
    let now = jantar_config::time::now();
    let k = text_scale(size);
    let time = now.strftime("%H:%M").to_string();
    let big = Style {
        font: &look.theme.font,
        px: (h * 0.14 * k).max(24.0) * f,
        color: WHITE,
    };
    let date = jantar_config::full_date(look.lang, now.date());
    let small = Style {
        font: &look.theme.font,
        px: (h * 0.032 * k.sqrt()).max(12.0) * f,
        color: Color { a: 220, ..WHITE },
    };
    text_panel(text, &[(&time, big), (&date, small)], f)
}

/// The full date alone.
fn date(text: &mut Text, look: &Look, h: f32, f: f32, size: TileSize) -> Option<Pixmap> {
    let date = jantar_config::full_date(look.lang, jantar_config::time::today());
    let st = Style {
        font: &look.theme.font,
        px: (h * 0.045 * text_scale(size)).max(13.0) * f,
        color: WHITE,
    };
    text_panel(text, &[(&date, st)], f)
}

/// Cards on the screensaver: dark glass, white text, the theme's accent and font.
fn glass(theme: &Theme) -> (Theme, Color) {
    let mut g = theme.clone();
    g.background = Color::rgb(0, 0, 0);
    g.foreground = WHITE;
    (
        g,
        Color {
            a: 100,
            ..Color::rgb(0, 0, 0)
        },
    )
}

/// This month, on a card.
fn calendar(text: &mut Text, look: &Look, f: f32, size: TileSize) -> Option<Pixmap> {
    let (theme, card) = glass(look.theme);
    let mut cal = Calendar::new(look.lang).plain();
    let (w, h) = cal.size(text, &theme);
    let s = f * match size {
        TileSize::Small => 0.85,
        TileSize::Medium => 1.1,
        TileSize::Large => 1.4,
    };
    let (pw, ph) = ((w as f32 * s).round() as u32, (h as f32 * s).round() as u32);
    let mut pm = Pixmap::new(pw, ph)?;
    render::fill_rounded(&mut pm, 0.0, 0.0, pw as f32, ph as f32, 12.0 * s, card);
    cal.draw(text, &theme, &mut pm, s);
    Some(pm)
}

/// `pm` grown to a whole number of logical pixels, the picture in its top left corner:
/// the compositor refuses a buffer of scale `scale` whose size it does not divide.
fn whole(pm: Pixmap, scale: i32) -> Option<Pixmap> {
    let s = scale.max(1).unsigned_abs();
    let (w, h) = (pm.width().div_ceil(s) * s, pm.height().div_ceil(s) * s);
    if (w, h) == (pm.width(), pm.height()) {
        return Some(pm);
    }
    let mut out = Pixmap::new(w, h)?;
    out.draw_pixmap(
        0,
        0,
        pm.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    Some(out)
}

/// The battery as a tile: the charge, a bar, the state (nothing without a battery).
fn battery(text: &mut Text, look: &Look, f: f32, size: TileSize, icon: &mut IconCache) -> Option<Pixmap> {
    let b = look.battery;
    if !b.present {
        return None;
    }
    let (state, until) = match b.charge {
        Charge::Charging => (Msg::BatCharging, Some(Msg::BatUntilFull)),
        Charge::Full => (Msg::BatFull, None),
        Charge::NotCharging => (Msg::BatNotCharging, None),
        Charge::Discharging => (Msg::BatDischarging, Some(Msg::BatLeft)),
    };
    let mut line = tr(look.lang, state).to_owned();
    if let Some(until) = until
        && b.seconds > 0
    {
        line = format!(
            "{line}, {} {}",
            crate::battery::duration(b.seconds),
            tr(look.lang, until)
        );
    }
    let name = match (b.charge, b.percent) {
        (Charge::Charging | Charge::Full, _) => "battery-good-charging",
        (_, 80..) => "battery-full",
        (_, 40..) => "battery-good",
        (_, 15..) => "battery-low",
        _ => "battery-caution",
    };
    let view = PluginView {
        text: format!("{}%", b.percent),
        icon: Some(name.into()),
        value: Some(f32::from(b.percent) / 100.0),
        lines: vec![line],
        ..PluginView::default()
    };
    card(text, look, f, size, &view, tr(look.lang, Msg::BatTitle), icon)
}

/// A plugin's tile.
fn plugin(
    text: &mut Text,
    look: &Look,
    f: f32,
    size: TileSize,
    name: &str,
    icon: &mut IconCache,
) -> Option<Pixmap> {
    let p = look.plugins.get(name)?;
    let p = p.borrow();
    let (view, title) = (p.tile("").clone(), p.title().to_owned());
    drop(p);
    card(text, look, f, size, &view, &title, icon)
}

fn card(
    text: &mut Text,
    look: &Look,
    f: f32,
    size: TileSize,
    view: &PluginView,
    title: &str,
    icon: &mut IconCache,
) -> Option<Pixmap> {
    let (theme, card) = glass(look.theme);
    let (w, h) = size.size();
    let mut pm = Pixmap::new((w as f32 * f).round() as u32, (h as f32 * f).round() as u32)?;
    paint_tile(
        &mut pm, text, &theme, card, view, title, size, icon, look.icons, f,
    );
    Some(pm)
}

/// How to place the panels, at the top.
fn hint(pm: &mut Pixmap, text: &mut Text, look: &Look) {
    let (w, h) = (pm.width(), pm.height());
    let st = Style {
        font: &look.theme.font,
        px: (h as f32 * 0.022).max(14.0),
        color: WHITE,
    };
    let s = tr(look.lang, Msg::SaverEditHint);
    let (tw, th) = text.measure(s, &st);
    let pad = (st.px * 0.6).round();
    let (x, y) = ((w as f32 - tw as f32) / 2.0, h as f32 * 0.04);
    render::fill_rounded(
        pm,
        x - pad,
        y - pad / 2.0,
        tw as f32 + 2.0 * pad,
        th as f32 + pad,
        (th as f32 + pad) / 2.0,
        faded(Color::rgb(0, 0, 0), 0.55),
    );
    text.draw(pm, s, &st, x as i32, y as i32, Rect { x: 0, y: 0, w, h });
}

/// A round glow `px` wide: `color` at a low opacity in the middle, nothing at the edge.
fn glow(px: u32, color: Color) -> Option<Pixmap> {
    let mut pm = Pixmap::new(px, px)?;
    let r = px as f32 / 2.0;
    let c = |a: u8| tiny_skia::Color::from_rgba8(color.r, color.g, color.b, a);
    let shader = RadialGradient::new(
        Point::from_xy(r, r),
        0.0,
        Point::from_xy(r, r),
        r,
        vec![
            GradientStop::new(0.0, c(70)),
            GradientStop::new(0.45, c(36)),
            GradientStop::new(1.0, c(0)),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    )?;
    let paint = Paint {
        shader,
        anti_alias: true,
        ..Paint::default()
    };
    pm.fill_rect(
        SkRect::from_xywh(0.0, 0.0, px as f32, px as f32)?,
        &paint,
        Transform::identity(),
        None,
    );
    Some(pm)
}

fn solid(c: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c.r, c.g, c.b, c.a);
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panels_stay_on_the_monitor() {
        // The middle where asked...
        assert_eq!(place((0.5, 0.5), (100, 40), (1000, 600), (0, 0)), (450, 280));
        // ...moved a little...
        assert_eq!(place((0.5, 0.5), (100, 40), (1000, 600), (2, -2)), (452, 278));
        // ...but never off the edge, even when larger than the monitor.
        assert_eq!(place((1.0, 0.0), (100, 40), (1000, 600), (2, -2)), (900, 0));
        assert_eq!(place((0.5, 0.5), (2000, 40), (1000, 600), (0, 0)), (0, 280));
    }

    #[test]
    fn names_make_kinds() {
        assert_eq!(Kind::of("clock"), Kind::Clock);
        assert_eq!(Kind::of("calendar"), Kind::Calendar);
        assert_eq!(Kind::of("weather"), Kind::Plugin("weather".into()));
        for name in jantar_config::SAVER_PANELS {
            assert!(!matches!(Kind::of(name), Kind::Plugin(_)), "{name}");
        }
    }

    #[test]
    fn a_glow_fades_to_nothing_at_the_edge() {
        let pm = glow(64, Color::rgb(255, 200, 100)).expect("pixmap");
        let at = |x, y| pm.pixel(x, y).expect("pixel").alpha();
        assert!(at(32, 32) > 50);
        assert_eq!(at(0, 0), 0);
        assert!(at(32, 32) > at(48, 32));
    }

    #[test]
    fn the_blurred_copy_keeps_its_size() {
        let b = std::rc::Rc::new(crate::loader::Backdrop {
            size: (40, 20),
            rgba: (0..40 * 20)
                .flat_map(|i| {
                    if i % 2 == 0 {
                        [255, 0, 0, 255]
                    } else {
                        [0, 0, 255, 255]
                    }
                })
                .collect(),
            full: (160, 80),
        });
        let pm = blurred(&b).expect("pixmap");
        assert_eq!((pm.width(), pm.height()), (40, 20));
        // Stripes one pixel wide blend.
        let p = pm.pixel(20, 10).expect("pixel");
        assert!(p.red() > 60 && p.blue() > 60);
    }
}
