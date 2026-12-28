//! The terminal process: Wayland objects, input, and every window with its tabs.
//!
//! One thread and one calloop loop for all of them: Wayland events, each tab's PTY
//! (readable / writable) and program end (pidfd), timers and the single-instance socket
//! are all sources of the loop. A window draws only when something changed, at most
//! once per frame callback, and only its active tab.
//!
//! Tabs and windows are closed after the batch of events that asked for it (never from
//! inside the source being removed). A tab closed while its program runs gets SIGHUP and
//! waits (out of sight) for the program's end; SIGKILL follows if it does not end.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::NamedColor;
use jantar_config::{Config, Lang};
use jantar_ui::Item;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData},
    delegate_registry,
    dispatch2::Dispatch2,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{
            EventLoop, Interest, LoopHandle, Mode, PostAction, RegistrationToken,
            generic::Generic,
            timer::{TimeoutAction, Timer},
        },
        calloop_wayland_source::WaylandSource,
        client::{
            Connection, Proxy, QueueHandle,
            globals::registry_queue_init,
            protocol::{
                wl_keyboard::WlKeyboard, wl_output, wl_pointer::WlPointer, wl_seat::WlSeat, wl_shm,
                wl_surface::WlSurface,
            },
        },
        protocols::wp::{
            cursor_shape::v1::client::wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1},
            fractional_scale::v1::client::{
                wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
                wp_fractional_scale_v1::{self, WpFractionalScaleV1},
            },
            viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
        },
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers, RepeatInfo},
        pointer::{
            BTN_LEFT, BTN_MIDDLE, BTN_RIGHT, PointerEvent, PointerEventKind, PointerHandler,
            cursor_shape::CursorShapeManager,
        },
    },
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
        xdg::{
            XdgShell,
            popup::{Popup, PopupConfigure, PopupHandler},
            window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};

use crate::clipboard::Clipboard;
use crate::font::{Font, Shaper};
use crate::keys;
use crate::menu::{self, Act, TermMenu};
use crate::mouse::{self, Action, Button};
use crate::palette::Palette;
use crate::render::{self, Frame, Look};
use crate::server::{self, Kind, Request};
use crate::tab::{Input, Tab};
use crate::tabbar::{self, Hit};
use crate::tr::{Msg, tr};
use jantar_config::watch::ConfigWatcher;

/// PTY reads per wake-up before drawing (keeps the window responsive under `cat`).
const READS_PER_WAKE: usize = 16;
/// Clicks closer than this make a double (word) or triple (line) click.
const MULTI_CLICK: Duration = Duration::from_millis(400);
const BLINK: Duration = Duration::from_millis(530);
const FLASH: Duration = Duration::from_millis(120);
/// A closed tab's program gets this long after SIGHUP before SIGKILL.
const HANGUP_GRACE: Duration = Duration::from_secs(3);
const TITLE: &str = "jantar-term";
/// Longest name typed for a tab, in bytes.
const MAX_TAB_NAME: usize = 120;
/// Longest window or tab title, in bytes.
const MAX_TITLE: usize = 1024;
/// F12 held down repeats: toggles closer than this are one.
const TOGGLE_DEBOUNCE: Duration = Duration::from_millis(250);
/// Frame time of the quake slide.
const SLIDE_STEP: Duration = Duration::from_millis(8);
/// While a selection is dragged above or below the text, the history scrolls this often.
const EDGE_SCROLL: Duration = Duration::from_millis(50);
/// Lines of a multi-line paste shown in the question, and their longest shown length.
const PASTE_PREVIEW_LINES: usize = 3;
const PASTE_PREVIEW_CHARS: usize = 48;

/// The Wayland role of a window's surface.
enum Shell {
    Window(Window),
    /// The quake terminal: a layer surface on top of everything.
    Layer(LayerSurface),
}

impl Shell {
    fn surface(&self) -> &WlSurface {
        match self {
            Shell::Window(w) => w.wl_surface(),
            Shell::Layer(l) => l.wl_surface(),
        }
    }
}

/// The quake terminal's accent line along its lower edge (logical px).
const QUAKE_LINE: u32 = 2;

/// State of the quake terminal. Hidden, it has no surface (its tabs live on); shown,
/// a new layer surface is made on the monitor of the moment.
struct Quake {
    /// The first configure (full monitor) gave the size; the real one follows.
    measured: bool,
    /// Height in logical pixels.
    height: u32,
    /// How much is above the screen edge, 0..=1.
    hidden: f32,
    /// Sliding: start, and true when sliding out (the surface goes when done).
    slide: Option<(Instant, bool)>,
    timer: Option<RegistrationToken>,
}

/// Slide progress `p` (0..=1) to the hidden part: in decelerates, out accelerates.
fn slide_hidden(p: f32, out: bool) -> f32 {
    if out { p * p } else { (1.0 - p).powi(3) }
}

/// The progress at which a slide shows `hidden` (to turn around mid-way).
fn slide_progress(hidden: f32, out: bool) -> f32 {
    if out { hidden.sqrt() } else { 1.0 - hidden.cbrt() }
}

/// One terminal window and its tabs.
struct Win {
    id: u64,
    /// None while the quake terminal is hidden.
    shell: Option<Shell>,
    quake: Option<Quake>,
    pool: Option<SlotPool>,
    frame: Frame,
    /// Logical window size and the scale in 1/120 units (180 = 150 %).
    size: (u32, u32),
    scale120: u32,
    /// Fractional scaling: buffers at the exact device size, mapped by the viewport.
    fractional: Option<WpFractionalScaleV1>,
    viewport: Option<WpViewport>,
    font: Font,
    /// Space around the grid, the grid's top (below a tab bar at the top) and the tab
    /// bar's height (0 = none), physical pixels. The quake terminal has its bar at the
    /// bottom, always shown, so its "+" is there with one tab too; a window shows it with
    /// one tab when `[term] tab_bar_always`.
    pad: u32,
    top: u32,
    bar_h: u32,
    tabs: Vec<Tab>,
    active: usize,
    configured: bool,
    /// The whole frame must be drawn again (resize, focus, tab switch, colors).
    full: bool,
    /// Something changed since the last draw.
    dirty: bool,
    /// The tab bar changed (titles, hover).
    bar_dirty: bool,
    /// A frame callback is pending: draw when it comes.
    waiting_frame: bool,
    focused: bool,
    /// Visual bell on screen.
    flash: bool,
    cursor_on: bool,
    blink_timer: Option<RegistrationToken>,
    /// Rows to draw again besides the terminal's own damage (the blinking cursor).
    extra_rows: Vec<usize>,
    /// Font zoom steps (Ctrl+plus / Ctrl+minus).
    zoom: i32,
    /// What the pointer is over on the tab bar.
    hover: Option<Hit>,
    /// The name being typed for the active tab (after a double click on it).
    renaming: Option<String>,
    /// The last left click on a tab: its id and when (for a double click).
    last_click: Option<(u64, Instant)>,
    title: String,
    /// Minimize once shown (started with the session).
    minimize: bool,
}

impl Drop for Win {
    fn drop(&mut self) {
        self.unmap();
    }
}

impl Win {
    /// The quake terminal is sliding out (its surface goes when done).
    fn quake_leaving(&self) -> bool {
        self.quake
            .as_ref()
            .is_some_and(|q| matches!(q.slide, Some((_, true))))
    }

    /// Take the surface away (the quake terminal hides); tabs stay.
    fn unmap(&mut self) {
        if let Some(f) = self.fractional.take() {
            f.destroy();
        }
        if let Some(v) = self.viewport.take() {
            v.destroy();
        }
        self.shell = None;
        self.configured = false;
        self.waiting_frame = false;
        self.focused = false;
    }

    fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    /// Scale as a factor; without fractional scaling only whole steps.
    fn scale_factor(&self) -> f64 {
        if self.fractional.is_some() {
            f64::from(self.scale120) / 120.0
        } else {
            f64::from((self.scale120 / 120).max(1))
        }
    }

    /// Logical pixels to buffer pixels (at least 1 for a non-zero length).
    fn device(&self, v: u32) -> u32 {
        if v == 0 {
            0
        } else {
            ((f64::from(v) * self.scale_factor()).round() as u32).max(1)
        }
    }

    fn bar(&self) -> tabbar::Layout {
        tabbar::layout(
            self.frame.width,
            self.tabs.len(),
            &self.font,
            self.device(1),
            self.bar_y(),
        )
    }

    /// The tab bar's top edge in the frame: at the top, or just above the quake
    /// terminal's accent line.
    fn bar_y(&self) -> i32 {
        if self.quake.is_some() {
            self.frame
                .height
                .saturating_sub(self.bar_h + self.device(QUAKE_LINE)) as i32
        } else {
            0
        }
    }

    /// Whether device row `y` is on the tab bar.
    fn on_bar_row(&self, y: i32) -> bool {
        let y0 = self.bar_y();
        self.bar_h > 0 && y >= y0 && y < y0 + self.bar_h as i32
    }

    /// Viewport row of the cursor.
    fn cursor_row(&self) -> usize {
        let grid = self.tab().term.grid();
        (grid.cursor.point.line.0 + grid.display_offset() as i32).max(0) as usize
    }

    /// Pointer position (surface coordinates) in buffer pixels.
    fn to_device(&self, (x, y): (f64, f64)) -> (i32, i32) {
        let s = self.scale_factor();
        ((x * s) as i32, (y * s) as i32)
    }

    /// The cell under surface position (`x`, `y`), clamped to the grid, and the half of it.
    fn cell_at(&self, x: f64, y: f64) -> (usize, usize, Side) {
        let (cw, ch) = (f64::from(self.font.cell_w), f64::from(self.font.cell_h));
        let px = (x * self.scale_factor() - f64::from(self.pad)).max(0.0);
        let py = (y * self.scale_factor() - f64::from(self.top + self.pad)).max(0.0);
        let term = &self.tab().term;
        let col = ((px / cw) as usize).min(term.columns().saturating_sub(1));
        let row = ((py / ch) as usize).min(term.screen_lines().saturating_sub(1));
        let side = if px % cw < cw / 2.0 {
            Side::Left
        } else {
            Side::Right
        };
        (col, row, side)
    }

    fn point(&self, col: usize, row: usize) -> Point {
        let offset = self.tab().term.grid().display_offset() as i32;
        Point::new(Line(row as i32 - offset), Column(col))
    }

    fn touch(&mut self) {
        self.full = true;
        self.dirty = true;
    }
}

pub struct App {
    registry: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    xdg: XdgShell,
    shm: Shm,
    layer_shell: Option<LayerShell>,
    last_toggle: Option<Instant>,
    /// The next window starts minimized (`--autostart`).
    start_minimized: bool,
    viewporter: Option<WpViewporter>,
    fractions: Option<WpFractionalScaleManagerV1>,
    pub(crate) handle: LoopHandle<'static, App>,
    pub(crate) qh: QueueHandle<App>,

    config: Config,
    config_path: Option<PathBuf>,
    watcher: Option<ConfigWatcher>,
    shaper: Shaper,
    palette: Palette,
    wins: Vec<Win>,
    /// Tabs closed while their program ran: kept until it ends.
    closing: Vec<Tab>,
    next_id: u64,
    /// Asked for during event handling, done after it.
    ended: Vec<u64>,
    to_close: Vec<u64>,
    wins_to_close: Vec<u64>,
    pub exit: bool,
    read_buf: Vec<u8>,

    modifiers: Modifiers,
    keyboard: Option<WlKeyboard>,
    pointer: Option<WlPointer>,
    /// Window with the keyboard focus, window under the pointer.
    kbd_win: Option<u64>,
    ptr_win: Option<u64>,
    pub(crate) clip: Clipboard,
    /// The tab a pending paste goes to.
    paste_to: Option<u64>,
    shapes: Option<CursorShapeManager>,
    shape_device: Option<WpCursorShapeDeviceV1>,
    shape: Option<Shape>,
    enter_serial: u32,
    /// Pointer position, surface coordinates.
    pointer_at: (f64, f64),
    /// The button held for mouse reports.
    held: Option<Button>,
    /// Selecting with the left button.
    selecting: bool,
    /// Touchpad scrolling not yet a whole step.
    scroll_rest: f64,
    /// Dragging a tab on the bar: its window and place.
    dragging: Option<(u64, usize)>,
    /// Last left click: time, cell and how many in a row.
    last_click: Option<(Instant, Point, u8)>,
    /// Serial of the last key or button press (needed to set a selection).
    serial: u32,
    /// Key repeat from the compositor (delay, interval) and the key repeating now.
    /// Our own timer: sctk's repeat breaks when the keyboard goes away during dispatch.
    repeat_info: Option<(Duration, Duration)>,
    repeating: Option<(u32, RegistrationToken)>,
    seat: Option<WlSeat>,
    lang: Lang,
    /// The open popup menu (right click, or the question before a multi-line paste).
    menu: Option<TermMenu>,
    /// Text for the menus, made when the first one opens.
    text: Option<jantar_ui::Text>,
    /// Scrolls the history while a selection is dragged past the top or bottom edge.
    edge_timer: Option<RegistrationToken>,
}

pub fn run(
    config: Config,
    first: Request,
    listener: Option<std::os::unix::net::UnixListener>,
    minimized: bool,
    config_path: Option<PathBuf>,
) -> Result<(), String> {
    let conn =
        Connection::connect_to_env().map_err(|e| format!("cannot connect to the Wayland compositor: {e}"))?;
    let (globals, queue) = registry_queue_init::<App>(&conn).map_err(|e| format!("Wayland globals: {e}"))?;
    let qh = queue.handle();
    let mut event_loop: EventLoop<'static, App> =
        EventLoop::try_new().map_err(|e| format!("event loop: {e}"))?;
    let handle = event_loop.handle();
    WaylandSource::new(conn.clone(), queue)
        .insert(handle.clone())
        .map_err(|e| format!("event loop: {e}"))?;

    let compositor = CompositorState::bind(&globals, &qh).map_err(|e| format!("wl_compositor: {e}"))?;
    let xdg = XdgShell::bind(&globals, &qh).map_err(|e| format!("xdg_wm_base: {e}"))?;
    let shm = Shm::bind(&globals, &qh).map_err(|e| format!("wl_shm: {e}"))?;
    let viewporter: Option<WpViewporter> = globals.bind(&qh, 1..=1, Ignore).ok();
    let fractions: Option<WpFractionalScaleManagerV1> = globals.bind(&qh, 1..=1, Ignore).ok();

    let palette = Palette::new(&config.term_scheme());
    let mut app = App {
        registry: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        compositor,
        xdg,
        shm,
        layer_shell: LayerShell::bind(&globals, &qh)
            .map_err(|e| log::warn!("no layer shell, no quake terminal: {e}"))
            .ok(),
        last_toggle: None,
        start_minimized: minimized,
        viewporter,
        fractions,
        handle: handle.clone(),
        qh: qh.clone(),
        config,
        config_path: config_path.clone(),
        watcher: None,
        shaper: Shaper::new(),
        palette,
        wins: Vec::new(),
        closing: Vec::new(),
        next_id: 1,
        ended: Vec::new(),
        to_close: Vec::new(),
        wins_to_close: Vec::new(),
        exit: false,
        read_buf: vec![0; 64 * 1024],
        modifiers: Modifiers::default(),
        keyboard: None,
        pointer: None,
        kbd_win: None,
        ptr_win: None,
        clip: Clipboard::bind(&globals, &qh),
        paste_to: None,
        shapes: CursorShapeManager::bind(&globals, &qh).ok(),
        shape_device: None,
        shape: None,
        enter_serial: 0,
        pointer_at: (0.0, 0.0),
        held: None,
        selecting: false,
        scroll_rest: 0.0,
        dragging: None,
        last_click: None,
        serial: 0,
        repeat_info: Some((Duration::from_millis(600), Duration::from_millis(40))),
        repeating: None,
        seat: None,
        lang: Lang::detect(),
        menu: None,
        text: None,
        edge_timer: None,
    };
    if first.kind == Kind::Toggle {
        app.toggle_quake();
        if app.wins.is_empty() {
            return Err("cannot show the quake terminal".into());
        }
    } else {
        app.new_window(&first.command, first.cwd)?;
    }
    app.watch_config();
    let serving = listener.and_then(|l| {
        server::serve(&handle, l)
            .map_err(|e| log::warn!("terminal socket: {e}"))
            .ok()
    });

    while !app.exit {
        event_loop
            .dispatch(None, &mut app)
            .map_err(|e| format!("event loop: {e}"))?;
        app.after_dispatch();
    }
    // No new windows while closing.
    if let Some(token) = serving {
        handle.remove(token);
    }
    // Closed tabs' programs get their grace time (a shell saves its history), then SIGKILL.
    let deadline = Instant::now() + HANGUP_GRACE;
    while !app.closing.is_empty() {
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        event_loop
            .dispatch(Some(left), &mut app)
            .map_err(|e| format!("event loop: {e}"))?;
        app.after_dispatch();
    }
    for tab in app.closing.drain(..) {
        tab.hang_up(true);
    }
    Ok(())
}

fn window_size(font: &Font, width: u32, height: u32, pad: u32) -> WindowSize {
    let (cols, rows) = render::grid_size(font, width, height, pad);
    WindowSize {
        num_lines: rows.min(u16::MAX as usize) as u16,
        num_cols: cols.min(u16::MAX as usize) as u16,
        cell_width: font.cell_w.min(u16::MAX as u32) as u16,
        cell_height: font.cell_h.min(u16::MAX as u32) as u16,
    }
}

impl App {
    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn win_index(&self, id: u64) -> Option<usize> {
        self.wins.iter().position(|w| w.id == id)
    }

    fn win_of(&self, surface: &WlSurface) -> Option<usize> {
        self.wins
            .iter()
            .position(|w| w.shell.as_ref().is_some_and(|s| s.surface() == surface))
    }

    /// Window and place of the tab `id`.
    fn find_tab(&self, id: u64) -> Option<(usize, usize)> {
        self.wins
            .iter()
            .enumerate()
            .find_map(|(wi, w)| w.tabs.iter().position(|t| t.id == id).map(|ti| (wi, ti)))
    }

    fn kbd(&self) -> Option<usize> {
        self.kbd_win.and_then(|id| self.win_index(id))
    }

    /// A request from another `jantar-term` (or the first one).
    pub fn open(&mut self, request: Request) {
        let target = match request.kind {
            Kind::Tab => self.kbd().or(self.wins.iter().rposition(|w| w.quake.is_none())),
            Kind::Window | Kind::Toggle => None,
        };
        let result = match target {
            _ if request.kind == Kind::Toggle => {
                self.toggle_quake();
                Ok(())
            }
            Some(wi) => self.new_tab(wi, &request.command, request.cwd),
            None => self.new_window(&request.command, request.cwd),
        };
        if let Err(e) = result {
            log::error!("{e}");
        }
    }

    fn start_tab(
        &mut self,
        command: &[String],
        cwd: Option<PathBuf>,
        size: WindowSize,
    ) -> Result<Tab, String> {
        let id = self.new_id();
        let mut tab = Tab::new(id, &self.config.term, command, cwd, size)
            .map_err(|e| format!("cannot start the shell: {e}"))?;
        let master = tab.master().map_err(|e| format!("terminal: {e}"))?;
        tab.reader = Some(
            self.handle
                .insert_source(
                    Generic::new(master, Interest::READ, Mode::Level),
                    move |_, _, app| Ok(app.on_readable(id)),
                )
                .map_err(|e| format!("event loop: {e}"))?,
        );
        match tab.pidfd() {
            Ok(pidfd) => {
                tab.ender = self
                    .handle
                    .insert_source(
                        Generic::new(pidfd, Interest::READ, Mode::Level),
                        move |_, _, app| {
                            app.program_exited(id);
                            Ok(PostAction::Remove)
                        },
                    )
                    .ok();
            }
            // Without a pidfd the end is seen when the PTY closes.
            Err(e) => log::warn!("pidfd: {e}"),
        }
        Ok(tab)
    }

    /// A window with one tab running `command` in `cwd`, sized from the settings; no
    /// surface yet.
    fn new_win(&mut self, command: &[String], cwd: Option<PathBuf>) -> Result<Win, String> {
        let term = &self.config.term;
        let font = Font::new(
            self.shaper.clone(),
            &term.font,
            self.config.larger(term.font_size.get()) as f32,
        );
        let pad = term.padding.get();
        let width = term.columns.get() * font.cell_w + 2 * pad;
        // The rows below a tab bar shown with one tab too.
        let bar = if term.tab_bar_always {
            tabbar::height(&font)
        } else {
            0
        };
        let height = term.rows.get() * font.cell_h + 2 * pad + bar;
        let tab = self.start_tab(command, cwd, window_size(&font, width, height - bar, pad))?;
        Ok(Win {
            id: self.new_id(),
            shell: None,
            quake: None,
            pool: None,
            frame: Frame::new(width, height),
            size: (width, height),
            scale120: 120,
            fractional: None,
            viewport: None,
            font,
            pad,
            top: 0,
            bar_h: 0,
            tabs: vec![tab],
            active: 0,
            configured: false,
            full: true,
            dirty: true,
            bar_dirty: false,
            waiting_frame: false,
            focused: false,
            flash: false,
            cursor_on: true,
            blink_timer: None,
            extra_rows: Vec::new(),
            zoom: 0,
            hover: None,
            renaming: None,
            last_click: None,
            title: TITLE.into(),
            minimize: false,
        })
    }

    fn new_window(&mut self, command: &[String], cwd: Option<PathBuf>) -> Result<(), String> {
        let mut win = self.new_win(command, cwd)?;
        let qh = &self.qh;
        let surface = self.compositor.create_surface(qh);
        let window = self
            .xdg
            .create_window(surface, WindowDecorations::RequestServer, qh);
        window.set_title(TITLE);
        window.set_app_id("jantar-term");
        let (cell_w, cell_h, pad) = (win.font.cell_w, win.font.cell_h, win.pad);
        window.set_min_size(Some((cell_w * 10 + 2 * pad, cell_h * 3 + 2 * pad)));
        (win.viewport, win.fractional) = self.scale_objects(window.wl_surface());
        window.commit();
        win.shell = Some(Shell::Window(window));
        win.minimize = std::mem::take(&mut self.start_minimized);
        self.wins.push(win);
        Ok(())
    }

    /// Watch `jantar.toml`: changes (e.g. from jantar-settings) apply at once.
    fn watch_config(&mut self) {
        let Some(path) = &self.config_path else {
            return;
        };
        let watcher = match ConfigWatcher::new(path) {
            Ok(w) => w,
            Err(e) => {
                log::warn!("cannot watch {} for changes: {e}", path.display());
                return;
            }
        };
        let inserted = watcher.fd().map_err(|e| e.to_string()).and_then(|fd| {
            self.handle
                .insert_source(Generic::new(fd, Interest::READ, Mode::Level), |_, _, app| {
                    if app.watcher.as_mut().is_some_and(ConfigWatcher::read) {
                        app.reload_config();
                    }
                    Ok(PostAction::Continue)
                })
                .map_err(|e| e.to_string())
        });
        match inserted {
            Ok(_) => self.watcher = Some(watcher),
            Err(e) => log::warn!("cannot watch {} for changes: {e}", path.display()),
        }
    }

    /// Read `jantar.toml` again; on an error the current settings stay.
    fn reload_config(&mut self) {
        let Some(path) = &self.config_path else {
            return;
        };
        let config = if path.exists() {
            match jantar_config::load(path) {
                Ok(loaded) => loaded.config,
                Err(e) => {
                    log::warn!("{}: {e}; keeping the current settings", path.display());
                    return;
                }
            }
        } else {
            Config::default()
        };
        let (old, new) = (&self.config.term, &config.term);
        if old == new
            && self.config.theme == config.theme
            && self.config.accessibility == config.accessibility
        {
            return;
        }
        log::info!("settings changed");
        let font_changed = old.font != new.font;
        let size_changed = self.config.larger(old.font_size.get()) != config.larger(new.font_size.get())
            || old.padding != new.padding;
        let term_changed = old.scrollback != new.scrollback
            || old.cursor != new.cursor
            || old.cursor_blink != new.cursor_blink;
        let quake_changed = old.quake != new.quake;
        self.palette = Palette::new(&config.term_scheme());
        self.config = config;
        // A shown quake terminal takes its new size and place at once.
        if quake_changed
            && let Some(wi) = self
                .wins
                .iter()
                .position(|w| w.quake.is_some() && w.shell.is_some())
        {
            let id = self.wins[wi].id;
            if let Some(token) = self.wins[wi].quake.as_mut().and_then(|q| q.timer.take()) {
                self.handle.remove(token);
            }
            self.wins[wi].unmap();
            self.lost_keyboard(id);
            self.show_quake(wi);
        }
        for wi in 0..self.wins.len() {
            if font_changed {
                let win = &mut self.wins[wi];
                win.font = Font::new(self.shaper.clone(), &self.config.term.font, win.font.px());
            }
            if term_changed {
                let options = crate::tab::term_config(&self.config.term);
                for tab in &mut self.wins[wi].tabs {
                    tab.term.set_options(options.clone());
                }
            }
            if font_changed || size_changed {
                self.apply_font_size(wi);
            } else {
                // Colors, opacity, the C64 frame.
                self.relayout(wi);
            }
            self.wins[wi].bar_dirty = true;
        }
    }

    /// Viewport and fractional scale of a new surface (when the compositor has them).
    fn scale_objects(&self, surface: &WlSurface) -> (Option<WpViewport>, Option<WpFractionalScaleV1>) {
        match (&self.viewporter, &self.fractions) {
            (Some(v), Some(f)) => (
                Some(v.get_viewport(surface, &self.qh, Ignore)),
                Some(f.get_fractional_scale(surface, &self.qh, FractionalScale)),
            ),
            _ => (None, None),
        }
    }

    /// F12: show the quake terminal, or hide it.
    fn toggle_quake(&mut self) {
        let now = Instant::now();
        if self.last_toggle.is_some_and(|t| now - t < TOGGLE_DEBOUNCE) {
            return;
        }
        self.last_toggle = Some(now);
        match self.wins.iter().position(|w| w.quake.is_some()) {
            Some(wi) => {
                let win = &self.wins[wi];
                if win.shell.is_some() && !win.quake_leaving() {
                    self.slide(wi, true);
                } else {
                    self.show_quake(wi);
                }
            }
            None => {
                if let Err(e) = self.new_quake() {
                    log::error!("{e}");
                }
            }
        }
    }

    fn new_quake(&mut self) -> Result<(), String> {
        // In the home directory, like a new login.
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let mut win = self.new_win(&[], home)?;
        win.title = String::new();
        win.quake = Some(Quake {
            measured: false,
            height: 0,
            hidden: 1.0,
            slide: None,
            timer: None,
        });
        self.wins.push(win);
        self.show_quake(self.wins.len() - 1);
        Ok(())
    }

    /// Map the quake terminal (or turn it around while it slides out).
    fn show_quake(&mut self, wi: usize) {
        if self.wins[wi].shell.is_some() {
            self.slide(wi, false);
            return;
        }
        let Some(layer_shell) = &self.layer_shell else {
            log::warn!("the compositor has no layer shell: no quake terminal");
            return;
        };
        let name = &self.config.term.quake.output;
        let output = (!name.is_empty())
            .then(|| {
                self.output_state.outputs().find(|o| {
                    self.output_state
                        .info(o)
                        .is_some_and(|i| i.name.as_deref() == Some(name.as_str()))
                })
            })
            .flatten();
        let surface = self.compositor.create_surface(&self.qh);
        let layer = layer_shell.create_layer_surface(
            &self.qh,
            surface,
            Layer::Overlay,
            Some("jantar-quake"),
            output.as_ref(),
        );
        // First the whole monitor, to learn its size (see `configure`).
        layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        layer.set_size(0, 0);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::OnDemand);
        let (viewport, fractional) = self.scale_objects(layer.wl_surface());
        layer.commit();
        let win = &mut self.wins[wi];
        win.shell = Some(Shell::Layer(layer));
        win.viewport = viewport;
        win.fractional = fractional;
        win.configured = false;
        win.touch();
        if let Some(q) = &mut win.quake {
            q.measured = false;
            q.hidden = 1.0;
            q.slide = None;
        }
    }

    /// Slide the quake terminal in or out from where it is now.
    fn slide(&mut self, wi: usize, out: bool) {
        let ms = self.config.term.quake.animation_ms.get();
        let win = &mut self.wins[wi];
        let id = win.id;
        let Some(q) = &mut win.quake else {
            return;
        };
        if ms == 0 {
            if out {
                win.unmap();
                self.lost_keyboard(id);
            }
            return;
        }
        let dur = Duration::from_millis(u64::from(ms));
        let done = slide_progress(q.hidden, out);
        q.slide = Some((Instant::now() - dur.mul_f32(done.clamp(0.0, 1.0)), out));
        if q.timer.is_none() {
            q.timer = self
                .handle
                .insert_source(Timer::immediate(), move |_, _, app| app.slide_step(id, dur))
                .ok();
        }
    }

    fn slide_step(&mut self, id: u64, dur: Duration) -> TimeoutAction {
        let Some(wi) = self.win_index(id) else {
            return TimeoutAction::Drop;
        };
        let win = &mut self.wins[wi];
        let Some(q) = &mut win.quake else {
            return TimeoutAction::Drop;
        };
        let Some((start, out)) = q.slide else {
            q.timer = None;
            return TimeoutAction::Drop;
        };
        let p = (start.elapsed().as_secs_f32() / dur.as_secs_f32()).min(1.0);
        q.hidden = slide_hidden(p, out);
        let margin = -((q.height as f32 * q.hidden).round() as i32);
        if let Some(Shell::Layer(layer)) = &win.shell {
            layer.set_margin(margin, 0, 0, 0);
            layer.commit();
        }
        if p < 1.0 {
            return TimeoutAction::ToDuration(SLIDE_STEP);
        }
        q.slide = None;
        q.timer = None;
        if out {
            win.unmap();
            self.lost_keyboard(id);
        }
        TimeoutAction::Drop
    }

    /// Window `id` lost its surface: the compositor sends no leave for it.
    fn lost_keyboard(&mut self, id: u64) {
        if self.kbd_win == Some(id) {
            self.kbd_win = None;
            self.stop_repeat();
        }
        if self.ptr_win == Some(id) {
            self.ptr_win = None;
        }
    }

    /// A new tab after the active one of window `wi`, in the active tab's directory
    /// unless `cwd` says otherwise.
    fn new_tab(&mut self, wi: usize, command: &[String], cwd: Option<PathBuf>) -> Result<(), String> {
        let win = &self.wins[wi];
        let cwd = cwd.or_else(|| win.tab().cwd());
        let size = win.tab().size;
        let tab = self.start_tab(command, cwd, size)?;
        let win = &mut self.wins[wi];
        let at = win.active + 1;
        win.tabs.insert(at, tab);
        self.switch(wi, at);
        self.relayout(wi);
        Ok(())
    }

    /// Show tab `index` of window `wi`.
    fn switch(&mut self, wi: usize, index: usize) {
        if index >= self.wins[wi].tabs.len() {
            return;
        }
        if index != self.wins[wi].active {
            self.end_rename(wi, true);
        }
        let win = &mut self.wins[wi];
        let old = win.active;
        if index != old {
            // Programs that follow the focus hear that their tab went away / came back.
            let focused = win.focused;
            win.tabs[old].term.is_focused = false;
            win.tabs[index].term.is_focused = focused;
            win.active = index;
            let report = |t: &Tab| focused && t.term.mode().contains(TermMode::FOCUS_IN_OUT);
            let (out, inn) = (report(&win.tabs[old]), report(&win.tabs[index]));
            if out {
                self.write_tab(wi, old, b"\x1b[O");
            }
            if inn {
                self.write_tab(wi, index, b"\x1b[I");
            }
        }
        let win = &mut self.wins[wi];
        win.tab_mut().bell = false;
        win.bar_dirty = true;
        win.touch();
        self.selecting = false;
        self.update_title(wi);
    }

    /// Start typing a name for the active tab of window `wi`.
    fn start_rename(&mut self, wi: usize) {
        let win = &mut self.wins[wi];
        if win.renaming.is_some() {
            return;
        }
        log::debug!("renaming tab {}", win.active);
        win.renaming = Some(win.tab().name.clone());
        win.bar_dirty = true;
        win.dirty = true;
    }

    /// Stop typing a tab's name: `keep` it (empty = the program's title again) or not.
    fn end_rename(&mut self, wi: usize, keep: bool) {
        let win = &mut self.wins[wi];
        let Some(name) = win.renaming.take() else {
            return;
        };
        log::debug!("renaming done (keep: {keep})");
        if keep {
            let name = name.trim();
            let tab = win.tab_mut();
            // Typing nothing new keeps following the program's title.
            if name != tab.title || !tab.name.is_empty() {
                tab.name = name.to_owned();
            }
        }
        win.bar_dirty = true;
        win.dirty = true;
        self.update_title(wi);
    }

    /// A key while a tab's name is typed: always taken.
    fn rename_key(&mut self, wi: usize, event: &KeyEvent) {
        let m = self.modifiers;
        match event.keysym {
            Keysym::Return | Keysym::KP_Enter => return self.end_rename(wi, true),
            Keysym::Escape => return self.end_rename(wi, false),
            _ => {}
        }
        let win = &mut self.wins[wi];
        let Some(name) = win.renaming.as_mut() else {
            return;
        };
        match event.keysym {
            Keysym::BackSpace if m.ctrl => name.clear(),
            Keysym::BackSpace => {
                name.pop();
            }
            _ if m.ctrl || m.alt || m.logo => return,
            _ => {
                let text = event.utf8.as_deref().unwrap_or_default();
                let typed = text.chars().filter(|c| !c.is_control());
                for c in typed {
                    if name.len() + c.len_utf8() <= MAX_TAB_NAME {
                        name.push(c);
                    }
                }
            }
        }
        win.bar_dirty = true;
        win.dirty = true;
    }

    fn update_title(&mut self, wi: usize) {
        let win = &mut self.wins[wi];
        let title = match win.tab().shown_title() {
            "" => TITLE,
            t => t,
        }
        .to_string();
        if win.title != title {
            if let Some(Shell::Window(w)) = &win.shell {
                w.set_title(&title);
            }
            win.title = title;
        }
    }

    /// Move the active tab of window `wi` to `index`.
    fn move_tab(&mut self, wi: usize, index: usize) {
        let win = &mut self.wins[wi];
        let from = win.active;
        if index >= win.tabs.len() || index == from {
            return;
        }
        log::debug!("tab moved from {from} to {index}");
        let tab = win.tabs.remove(from);
        win.tabs.insert(index, tab);
        win.active = index;
        win.bar_dirty = true;
        win.dirty = true;
    }

    /// After a size, scale, zoom or tab-count change: grid sizes of all tabs.
    fn relayout(&mut self, wi: usize) {
        let border = self.palette.border.is_some();
        let base_pad = self.config.term.padding.get();
        let win = &mut self.wins[wi];
        let (bw, bh) = (win.device(win.size.0), win.device(win.size.1));
        if (bw, bh) != (win.frame.width, win.frame.height) {
            win.frame = Frame::new(bw, bh);
        }
        let pad = win.device(base_pad);
        // The C64 look: a wide frame around the screen.
        win.pad = if border {
            pad.max(win.device(win.size.0.min(win.size.1)) / 14)
        } else {
            pad
        };
        let quake = win.quake.is_some();
        win.bar_h = if quake || self.config.term.tab_bar_always || win.tabs.len() > 1 {
            tabbar::height(&win.font)
        } else {
            0
        };
        // The quake terminal's bar sits at the bottom, above its accent line.
        let reserved = win.bar_h + if quake { win.device(QUAKE_LINE) } else { 0 };
        win.top = if quake { 0 } else { win.bar_h };
        let size = window_size(&win.font, bw, bh.saturating_sub(reserved), win.pad);
        for tab in &mut win.tabs {
            tab.resize(size);
        }
        // At least 10×3 cells of the current font (zoom, font and tab bar change it).
        if let Some(Shell::Window(w)) = &win.shell {
            let s = win.scale_factor();
            let logical = |px: u32| (f64::from(px) / s).ceil() as u32;
            let min_w = logical(win.font.cell_w * 10 + 2 * win.pad);
            let min_h = logical(win.font.cell_h * 3 + 2 * win.pad + reserved);
            w.set_min_size(Some((min_w, min_h)));
        }
        win.bar_dirty = true;
        win.touch();
    }

    fn on_readable(&mut self, id: u64) -> PostAction {
        let Some((wi, ti)) = self.find_tab(id) else {
            return PostAction::Remove;
        };
        let mut post = PostAction::Continue;
        for _ in 0..READS_PER_WAKE {
            let win = &mut self.wins[wi];
            match win.tabs[ti].read(&mut self.read_buf) {
                Input::Data => win.dirty |= ti == win.active,
                Input::Empty => break,
                Input::Closed => {
                    self.ended.push(id);
                    post = PostAction::Remove;
                    break;
                }
            }
        }
        self.handle_events(wi, ti);
        post
    }

    fn handle_events(&mut self, wi: usize, ti: usize) {
        let events = self.wins[wi].tabs[ti].take_events();
        for event in events {
            let win = &mut self.wins[wi];
            let active = ti == win.active;
            match event {
                Event::PtyWrite(text) => self.write_tab(wi, ti, text.as_bytes()),
                Event::Title(mut title) => {
                    // A Wayland message is at most 4 KiB: a longer title would end the connection.
                    if title.len() > MAX_TITLE {
                        let end = (0..=MAX_TITLE)
                            .rev()
                            .find(|&i| title.is_char_boundary(i))
                            .unwrap_or(0);
                        title.truncate(end);
                    }
                    win.tabs[ti].title = title;
                    win.bar_dirty = true;
                    win.dirty = true;
                    self.update_title(wi);
                }
                Event::ResetTitle => {
                    win.tabs[ti].title.clear();
                    win.bar_dirty = true;
                    win.dirty = true;
                    self.update_title(wi);
                }
                Event::ColorRequest(index, reply) => {
                    let color = win.tabs[ti].term.colors()[index].unwrap_or_else(|| self.palette.get(index));
                    self.write_tab(wi, ti, reply(color).as_bytes());
                }
                Event::TextAreaSizeRequest(reply) => {
                    let size = win.tabs[ti].size;
                    self.write_tab(wi, ti, reply(size).as_bytes());
                }
                Event::CursorBlinkingChange | Event::MouseCursorDirty => win.dirty |= active,
                Event::Bell if active => self.bell(wi),
                Event::Bell => {
                    // Shown on the tab until it is looked at.
                    win.tabs[ti].bell = true;
                    win.bar_dirty = true;
                    win.dirty = true;
                }
                other => log::debug!("terminal event {other:?}"),
            }
        }
    }

    fn write_tab(&mut self, wi: usize, ti: usize, bytes: &[u8]) {
        let handle = &self.handle;
        let tab = &mut self.wins[wi].tabs[ti];
        if tab.write(bytes) && tab.writer.is_none() {
            let id = tab.id;
            let Ok(master) = tab.master() else {
                return;
            };
            tab.writer = handle
                .insert_source(
                    Generic::new(master, Interest::WRITE, Mode::Level),
                    move |_, _, app| {
                        let Some((wi, ti)) = app.find_tab(id) else {
                            return Ok(PostAction::Remove);
                        };
                        let tab = &mut app.wins[wi].tabs[ti];
                        if tab.flush() {
                            Ok(PostAction::Continue)
                        } else {
                            tab.writer = None;
                            Ok(PostAction::Remove)
                        }
                    },
                )
                .ok();
        }
    }

    /// Write to the active tab of window `wi`.
    fn write(&mut self, wi: usize, bytes: &[u8]) {
        let ti = self.wins[wi].active;
        self.write_tab(wi, ti, bytes);
    }

    /// After each batch of events: close what was asked, start timers, draw.
    fn after_dispatch(&mut self) {
        for id in std::mem::take(&mut self.ended) {
            self.tab_ended(id);
        }
        for id in std::mem::take(&mut self.to_close) {
            if let Some((wi, ti)) = self.find_tab(id) {
                self.remove_tab(wi, ti);
            }
        }
        for id in std::mem::take(&mut self.wins_to_close) {
            if let Some(wi) = self.win_index(id) {
                while !self.wins[wi].tabs.is_empty() {
                    self.remove_tab(wi, 0);
                    if self.win_index(id).is_none() {
                        break;
                    }
                }
            }
        }
        if self.wins.is_empty() {
            self.exit = true;
            return;
        }
        for wi in 0..self.wins.len() {
            if self.sync_wait(wi) {
                continue;
            }
            self.sync_blink(wi);
            let win = &self.wins[wi];
            if win.dirty && !win.waiting_frame {
                self.draw(wi);
            }
        }
    }

    /// While the active tab's program updates the screen in one go, wait (up to its
    /// deadline) before drawing. True while waiting.
    fn sync_wait(&mut self, wi: usize) -> bool {
        let handle = &self.handle;
        let win = &mut self.wins[wi];
        let tab = win.tab_mut();
        if tab.in_sync() {
            if tab.sync_timer.is_none()
                && let Some(deadline) = tab.sync_deadline()
            {
                let id = tab.id;
                tab.sync_timer = handle
                    .insert_source(Timer::from_deadline(deadline), move |_, _, app| {
                        if let Some((wi, ti)) = app.find_tab(id) {
                            let win = &mut app.wins[wi];
                            win.tabs[ti].sync_timer = None;
                            win.tabs[ti].stop_sync();
                            win.dirty = true;
                        }
                        TimeoutAction::Drop
                    })
                    .ok();
            }
            return true;
        }
        if let Some(token) = tab.sync_timer.take() {
            handle.remove(token);
        }
        false
    }

    /// The pidfd of tab `id` says its program has ended.
    fn program_exited(&mut self, id: u64) {
        let tab = match self.find_tab(id) {
            Some((wi, ti)) => Some(&mut self.wins[wi].tabs[ti]),
            None => self.closing.iter_mut().find(|t| t.id == id),
        };
        if let Some(tab) = tab {
            tab.exited = true;
        }
        self.ended.push(id);
    }

    /// The program of tab `id` ended (or closed the terminal).
    fn tab_ended(&mut self, id: u64) {
        if let Some(i) = self.closing.iter().position(|t| t.id == id) {
            // Dropping it reaps the program, which has ended: no wait.
            self.closing.swap_remove(i);
            return;
        }
        if let Some((wi, ti)) = self.find_tab(id) {
            self.remove_tab(wi, ti);
        }
    }

    /// Take tab `ti` out of window `wi` (closing the window with its last tab).
    fn remove_tab(&mut self, wi: usize, ti: usize) {
        let win = &mut self.wins[wi];
        if ti == win.active {
            win.renaming = None;
        }
        let mut tab = win.tabs.remove(ti);
        for token in [tab.reader.take(), tab.writer.take(), tab.sync_timer.take()]
            .into_iter()
            .flatten()
        {
            self.handle.remove(token);
        }
        if self.dragging.is_some_and(|(w, _)| w == win.id) {
            self.dragging = None;
        }
        if win.tabs.is_empty() {
            let mut win = self.wins.remove(wi);
            for token in [
                win.blink_timer.take(),
                win.quake.as_mut().and_then(|q| q.timer.take()),
            ]
            .into_iter()
            .flatten()
            {
                self.handle.remove(token);
            }
            if self.kbd_win == Some(win.id) {
                self.kbd_win = None;
                self.stop_repeat();
            }
            if self.ptr_win == Some(win.id) {
                self.ptr_win = None;
            }
        } else {
            if ti < win.active || win.active >= win.tabs.len() {
                win.active = win.active.saturating_sub(1);
            }
            // The tab now shown takes over the focus, bell and title.
            let focused = win.focused;
            win.tab_mut().term.is_focused = focused;
            let active = win.active;
            self.switch(wi, active);
            self.relayout(wi);
        }
        self.retire(tab);
    }

    /// A tab no longer shown: its program is asked to end and reaped when it has.
    /// Dropping a `Tab` waits for its program, so only an ended one is dropped here.
    fn retire(&mut self, tab: Tab) {
        if tab.exited {
            return;
        }
        tab.hang_up(false);
        let id = tab.id;
        self.closing.push(tab);
        let _ = self
            .handle
            .insert_source(Timer::from_duration(HANGUP_GRACE), move |_, _, app| {
                if let Some(i) = app.closing.iter().position(|t| t.id == id) {
                    let tab = &app.closing[i];
                    if !tab.exited {
                        log::info!("a closed tab's program did not end after SIGHUP; killing it");
                        tab.hang_up(true);
                    }
                    // Without a pidfd nothing else reaps it; after SIGKILL the wait is short.
                    if tab.ender.is_none() {
                        app.closing.swap_remove(i);
                    }
                }
                TimeoutAction::Drop
            });
    }

    fn draw(&mut self, wi: usize) {
        let palette = &self.palette;
        let alpha = (self.config.term.opacity.get() * 255.0).round() as u8;
        let win = &mut self.wins[wi];
        if !win.configured || win.shell.is_none() {
            return;
        }
        let look = Look {
            palette,
            alpha,
            pad: win.pad,
            top: win.top,
            focused: win.focused,
            cursor_on: win.cursor_on,
            scale: win.device(1),
        };
        let rows = win.tab().term.screen_lines();
        let mut damaged: Vec<usize> = Vec::new();
        let full = win.full;
        if full {
            render::draw_border(&mut win.frame, &look);
            damaged.extend(0..rows);
        } else {
            match win.tabs[win.active].term.damage() {
                alacritty_terminal::term::TermDamage::Full => damaged.extend(0..rows),
                alacritty_terminal::term::TermDamage::Partial(lines) => damaged.extend(lines.map(|l| l.line)),
            }
        }
        let active = win.active;
        win.tabs[active].term.reset_damage();
        damaged.append(&mut win.extra_rows);
        damaged.retain(|&r| r < rows);
        damaged.sort_unstable();
        damaged.dedup();
        render::draw_rows(
            &mut win.frame,
            &mut win.font,
            &win.tabs[active].term,
            &look,
            damaged.iter().copied(),
        );
        let bar = win.bar_h > 0 && (full || win.bar_dirty);
        if bar {
            let layout = win.bar();
            let views: Vec<tabbar::TabView> = win
                .tabs
                .iter()
                .enumerate()
                .map(|(i, t)| tabbar::TabView {
                    title: t.shown_title(),
                    editing: (i == win.active).then_some(()).and(win.renaming.as_deref()),
                    bell: t.bell,
                })
                .collect();
            tabbar::draw(
                &mut win.frame,
                &mut win.font,
                &layout,
                &views,
                active,
                win.hover,
                &tabbar::Colors::new(palette),
                alpha,
            );
        }
        win.bar_dirty = false;
        if full && win.quake.is_some() {
            // The quake terminal's lower edge: an accent line.
            let t = win.device(QUAKE_LINE);
            let (fw, fh) = (win.frame.width, win.frame.height);
            render::fill(
                &mut win.frame,
                0,
                fh.saturating_sub(t) as i32,
                fw,
                t,
                palette.get(NamedColor::Cursor as usize),
                255,
            );
        }
        if win.flash {
            render::flash(&mut win.frame, palette.get(NamedColor::Foreground as usize));
        }

        let (w, h) = (win.frame.width as i32, win.frame.height as i32);
        let len = (w * h * 4) as usize;
        let pool = match &mut win.pool {
            Some(pool) => pool,
            None => match SlotPool::new(len * 2, &self.shm) {
                Ok(pool) => win.pool.insert(pool),
                Err(e) => {
                    log::error!("cannot create shm pool: {e}");
                    return;
                }
            },
        };
        let (buffer, canvas) = match pool.create_buffer(w, h, w * 4, wl_shm::Format::Argb8888) {
            Ok(b) => b,
            Err(e) => {
                log::error!("cannot create shm buffer {w}x{h}: {e}");
                return;
            }
        };
        let Some(canvas) = canvas.get_mut(..len) else {
            return;
        };
        for (dst, src) in canvas.as_chunks_mut::<4>().0.iter_mut().zip(&win.frame.pixels) {
            *dst = src.to_le_bytes();
        }
        let Some(surface) = win.shell.as_ref().map(Shell::surface) else {
            return;
        };
        match &win.viewport {
            Some(viewport) => viewport.set_destination(win.size.0 as i32, win.size.1 as i32),
            None => surface.set_buffer_scale((win.scale120 / 120).max(1) as i32),
        }
        if full || win.flash {
            surface.damage_buffer(0, 0, w, h);
        } else {
            if bar {
                surface.damage_buffer(0, win.bar_y(), w, win.bar_h as i32);
            }
            let (y0, ch) = ((win.top + win.pad) as i32, win.font.cell_h as i32);
            for row in &damaged {
                surface.damage_buffer(0, y0 + *row as i32 * ch, w, ch);
            }
        }
        surface.frame(&self.qh, FrameCallbackData(surface.clone()));
        if buffer.attach_to(surface).is_err() {
            return;
        }
        surface.commit();
        if std::mem::take(&mut win.minimize)
            && let Some(Shell::Window(w)) = &win.shell
        {
            w.set_minimized();
        }
        win.waiting_frame = true;
        win.full = false;
        win.dirty = false;
    }

    fn key(&mut self, event: &KeyEvent) {
        if self.menu.is_some() {
            return self.menu_key(event.keysym);
        }
        let Some(wi) = self.kbd() else {
            return;
        };
        if self.wins[wi].renaming.is_some() {
            return self.rename_key(wi, event);
        }
        let m = self.modifiers;
        let sym = event.keysym;
        // Shift+Left / Right: the previous / next tab (with one tab the program gets them).
        let count = self.wins[wi].tabs.len();
        if m.shift && !m.alt && !m.logo && count > 1 && matches!(sym, Keysym::Left | Keysym::Right) {
            let active = self.wins[wi].active;
            let right = sym == Keysym::Right;
            if m.ctrl {
                // With Ctrl the tab moves.
                self.move_tab(
                    wi,
                    if right {
                        (active + 1).min(count - 1)
                    } else {
                        active.saturating_sub(1)
                    },
                );
            } else {
                self.switch(
                    wi,
                    if right {
                        (active + 1) % count
                    } else {
                        (active + count - 1) % count
                    },
                );
            }
            return;
        }
        // Our own shortcuts first.
        if m.ctrl && !m.alt {
            let count = self.wins[wi].tabs.len();
            let active = self.wins[wi].active;
            let next = (active + 1) % count;
            let prev = (active + count - 1) % count;
            let done = match (m.shift, sym) {
                (true, Keysym::T | Keysym::t) => {
                    if let Err(e) = self.new_tab(wi, &[], None) {
                        log::error!("{e}");
                    }
                    true
                }
                (true, Keysym::W | Keysym::w) => {
                    self.to_close.push(self.wins[wi].tab().id);
                    true
                }
                (true, Keysym::N | Keysym::n) => {
                    let cwd = self.wins[wi].tab().cwd();
                    if let Err(e) = self.new_window(&[], cwd) {
                        log::error!("{e}");
                    }
                    true
                }
                (false, Keysym::Page_Down) | (false, Keysym::Tab) => {
                    self.switch(wi, next);
                    true
                }
                (false, Keysym::Page_Up) | (true, Keysym::ISO_Left_Tab | Keysym::Tab) => {
                    self.switch(wi, prev);
                    true
                }
                (true, Keysym::Page_Down) => {
                    self.move_tab(wi, (active + 1).min(count - 1));
                    true
                }
                (true, Keysym::Page_Up) => {
                    self.move_tab(wi, active.saturating_sub(1));
                    true
                }
                (true, Keysym::C | Keysym::c) | (false, Keysym::Insert | Keysym::KP_Insert) => {
                    self.copy_selection(wi);
                    true
                }
                (true, Keysym::A | Keysym::a) => {
                    self.select_all(wi);
                    true
                }
                (true, Keysym::V | Keysym::v) => {
                    self.paste_to = Some(self.wins[wi].tab().id);
                    self.paste_from(false);
                    true
                }
                (_, Keysym::plus | Keysym::equal | Keysym::KP_Add) => {
                    self.set_zoom(wi, self.wins[wi].zoom + 1);
                    true
                }
                (_, Keysym::minus | Keysym::KP_Subtract) => {
                    self.set_zoom(wi, self.wins[wi].zoom - 1);
                    true
                }
                (_, Keysym::_0 | Keysym::KP_0) => {
                    self.set_zoom(wi, 0);
                    true
                }
                _ => false,
            };
            if done {
                return;
            }
        }
        let win = &mut self.wins[wi];
        // The alternate screen has no history: full-screen programs get these keys.
        let alt_screen = win.tab().term.mode().contains(TermMode::ALT_SCREEN);
        if m.shift && !m.ctrl && !m.alt {
            let lines = win.tab().term.screen_lines() as i32 - 1;
            let scroll = match sym {
                _ if alt_screen => None,
                Keysym::Page_Up => Some(Scroll::Delta(lines)),
                Keysym::Page_Down => Some(Scroll::Delta(-lines)),
                Keysym::Home => Some(Scroll::Top),
                Keysym::End => Some(Scroll::Bottom),
                _ => None,
            };
            if let Some(scroll) = scroll {
                win.tab_mut().term.scroll_display(scroll);
                win.dirty = true;
                return;
            }
            if sym == Keysym::Insert {
                self.paste_to = Some(win.tab().id);
                self.paste_from(false);
                return;
            }
        }
        let mode = *win.tab().term.mode();
        if let Some(bytes) = keys::encode(sym, event.utf8.as_deref(), m, mode) {
            if win.tab().term.grid().display_offset() != 0 {
                win.tab_mut().term.scroll_display(Scroll::Bottom);
                win.dirty = true;
            }
            // Typing shows the cursor at once and starts the blink over.
            if !win.cursor_on {
                win.cursor_on = true;
                win.dirty = true;
                let row = win.cursor_row();
                win.extra_rows.push(row);
            }
            if let Some(token) = win.blink_timer.take() {
                self.handle.remove(token);
            }
            self.write(wi, &bytes);
        }
    }

    pub(crate) fn set_scale(&mut self, wi: usize, scale120: u32) {
        let scale120 = scale120.max(1);
        if scale120 == self.wins[wi].scale120 {
            return;
        }
        log::debug!("scale {scale120}/120");
        self.wins[wi].scale120 = scale120;
        self.apply_font_size(wi);
    }

    fn stop_repeat(&mut self) {
        if let Some((_, token)) = self.repeating.take() {
            self.handle.remove(token);
        }
    }

    /// Font size of window `wi`: the configured one plus one logical pixel per zoom
    /// step, times the scale.
    fn apply_font_size(&mut self, wi: usize) {
        let base = self.config.larger(self.config.term.font_size.get()) as i32;
        let win = &mut self.wins[wi];
        let px = (base + win.zoom).clamp(6, 72) as f32 * win.scale_factor() as f32;
        win.font.set_size(px);
        self.relayout(wi);
    }

    fn set_zoom(&mut self, wi: usize, zoom: i32) {
        let base = self.config.larger(self.config.term.font_size.get()) as i32;
        let zoom = (base + zoom).clamp(6, 72) - base;
        if zoom != self.wins[wi].zoom {
            self.wins[wi].zoom = zoom;
            self.apply_font_size(wi);
        }
    }

    /// Visual bell: the window flashes briefly.
    fn bell(&mut self, wi: usize) {
        let win = &mut self.wins[wi];
        if !self.config.term.visual_bell || win.flash {
            return;
        }
        win.flash = true;
        win.touch();
        let id = win.id;
        let _ = self
            .handle
            .insert_source(Timer::from_duration(FLASH), move |_, _, app| {
                if let Some(wi) = app.win_index(id) {
                    app.wins[wi].flash = false;
                    app.wins[wi].touch();
                }
                TimeoutAction::Drop
            });
    }

    /// A blinking cursor blinks only while the window has focus: no wake-ups otherwise.
    fn sync_blink(&mut self, wi: usize) {
        let win = &mut self.wins[wi];
        let want = win.focused && win.tab().term.cursor_style().blinking;
        if want && win.blink_timer.is_none() {
            let id = win.id;
            win.blink_timer = self
                .handle
                .insert_source(Timer::from_duration(BLINK), move |_, _, app| {
                    let Some(wi) = app.win_index(id) else {
                        return TimeoutAction::Drop;
                    };
                    let win = &mut app.wins[wi];
                    win.cursor_on = !win.cursor_on;
                    let row = win.cursor_row();
                    win.extra_rows.push(row);
                    win.dirty = true;
                    TimeoutAction::ToDuration(BLINK)
                })
                .ok();
        } else if !want && let Some(token) = win.blink_timer.take() {
            self.handle.remove(token);
            if !win.cursor_on {
                win.cursor_on = true;
                let row = win.cursor_row();
                win.extra_rows.push(row);
                win.dirty = true;
            }
        }
    }

    pub(crate) fn paste_text(&mut self, text: &str) {
        let Some((wi, ti)) = self.paste_to.and_then(|id| self.find_tab(id)) else {
            return;
        };
        if text.is_empty() {
            return;
        }
        // Without bracketed paste every line runs at once: ask first.
        let bracketed = self.wins[wi].tabs[ti]
            .term
            .mode()
            .contains(TermMode::BRACKETED_PASTE);
        if self.config.term.confirm_multiline_paste
            && !bracketed
            && text.trim_end_matches(['\n', '\r']).contains(['\n', '\r'])
        {
            return self.ask_paste(wi, ti, text);
        }
        self.paste_now(wi, ti, text);
    }

    fn paste_now(&mut self, wi: usize, ti: usize, text: &str) {
        let win = &mut self.wins[wi];
        let bytes = mouse::paste(text, *win.tabs[ti].term.mode());
        if win.tabs[ti].term.grid().display_offset() != 0 {
            win.tabs[ti].term.scroll_display(Scroll::Bottom);
            win.dirty |= ti == win.active;
        }
        self.write_tab(wi, ti, &bytes);
    }

    /// Mouse reports go to the program unless Shift is held (Shift selects as usual).
    fn reporting(&self, wi: usize) -> bool {
        self.wins[wi].tab().term.mode().intersects(TermMode::MOUSE_MODE) && !self.modifiers.shift
    }

    fn report(&mut self, wi: usize, button: Option<Button>, action: Action) {
        let win = &self.wins[wi];
        let (col, row, _) = win.cell_at(self.pointer_at.0, self.pointer_at.1);
        let m = self.modifiers;
        let bits = mouse::modifier_bits(m.shift, m.alt, m.ctrl);
        if let Some(bytes) = mouse::report(*win.tab().term.mode(), button, action, col, row, bits) {
            self.write(wi, &bytes);
        }
    }

    /// Whether the pointer is on the tab bar of window `wi` (and not busy in the grid).
    fn on_bar(&self, wi: usize) -> bool {
        let win = &self.wins[wi];
        let (_, y) = win.to_device(self.pointer_at);
        win.on_bar_row(y) && !self.selecting && self.held.is_none()
    }

    fn set_shape(&mut self, shape: Shape) {
        if self.shape == Some(shape) {
            return;
        }
        if let Some(device) = &self.shape_device {
            device.set_shape(self.enter_serial, shape);
            self.shape = Some(shape);
        }
    }

    fn bar_button(&mut self, wi: usize, code: u32, pressed: bool) {
        let win = &self.wins[wi];
        let (x, y) = win.to_device(self.pointer_at);
        let hit = win.bar().hit(x, y);
        if !pressed {
            if code == BTN_LEFT {
                self.dragging = None;
            }
            return;
        }
        match (code, hit) {
            (BTN_LEFT, Hit::Tab(i)) => {
                let id = self.wins[wi].tabs[i].id;
                let now = Instant::now();
                let double = self.wins[wi]
                    .last_click
                    .is_some_and(|(last, at)| last == id && now.duration_since(at) < MULTI_CLICK);
                self.switch(wi, i);
                if double {
                    self.wins[wi].last_click = None;
                    self.start_rename(wi);
                } else {
                    self.wins[wi].last_click = Some((id, now));
                    self.dragging = Some((self.wins[wi].id, i));
                }
            }
            (BTN_LEFT | BTN_MIDDLE, Hit::Close(i)) | (BTN_MIDDLE, Hit::Tab(i)) => {
                self.to_close.push(self.wins[wi].tabs[i].id);
            }
            (BTN_LEFT, Hit::New) => {
                if let Err(e) = self.new_tab(wi, &[], None) {
                    log::error!("{e}");
                }
            }
            _ => {}
        }
    }

    fn bar_motion(&mut self, wi: usize) {
        let win = &self.wins[wi];
        let (x, y) = win.to_device(self.pointer_at);
        let layout = win.bar();
        let hover = win.on_bar_row(y).then(|| layout.hit(x, y));
        if let Some((id, at)) = self.dragging
            && id == win.id
        {
            let slot = layout.slot(x);
            if slot != at {
                self.move_tab(wi, slot);
                self.dragging = Some((id, slot));
            }
        }
        let win = &mut self.wins[wi];
        if win.hover != hover {
            win.hover = hover;
            win.bar_dirty = true;
            win.dirty = true;
        }
    }

    fn mouse_button(&mut self, wi: usize, code: u32, pressed: bool) {
        let button = match code {
            BTN_LEFT => Button::Left,
            BTN_MIDDLE => Button::Middle,
            BTN_RIGHT => Button::Right,
            _ => return,
        };
        // A selection started without reporting (Shift held) ends here, whatever the mode now.
        let ends_selection = self.selecting && button == Button::Left && !pressed;
        if self.reporting(wi) && !ends_selection {
            self.held = pressed.then_some(button);
            self.report(
                wi,
                Some(button),
                if pressed { Action::Press } else { Action::Release },
            );
            return;
        }
        match (button, pressed) {
            (Button::Right, true) => self.open_menu(wi),
            // Shift+click stretches the selection there.
            (Button::Left, true) if self.modifiers.shift && self.wins[wi].tab().term.selection.is_some() => {
                let win = &mut self.wins[wi];
                let (col, row, side) = win.cell_at(self.pointer_at.0, self.pointer_at.1);
                let point = win.point(col, row);
                if let Some(selection) = &mut win.tab_mut().term.selection {
                    selection.update(point, side);
                }
                win.touch();
                self.selecting = true;
            }
            (Button::Left, true) => {
                let win = &self.wins[wi];
                let (col, row, side) = win.cell_at(self.pointer_at.0, self.pointer_at.1);
                let point = win.point(col, row);
                let now = Instant::now();
                let count = match self.last_click {
                    Some((t, p, n)) if now - t < MULTI_CLICK && p == point => n % 3 + 1,
                    _ => 1,
                };
                self.last_click = Some((now, point, count));
                let ty = match count {
                    1 => SelectionType::Simple,
                    2 => SelectionType::Semantic,
                    _ => SelectionType::Lines,
                };
                let win = &mut self.wins[wi];
                win.tab_mut().term.selection = Some(Selection::new(ty, point, side));
                win.touch();
                self.selecting = true;
            }
            (Button::Left, false) => {
                self.selecting = false;
                if let Some(token) = self.edge_timer.take() {
                    self.handle.remove(token);
                }
                let win = &mut self.wins[wi];
                let text = win.tab().term.selection_to_string().filter(|t| !t.is_empty());
                match text {
                    Some(text) => {
                        let qh = self.qh.clone();
                        if self.config.term.copy_on_select {
                            self.clip.copy(&qh, text.clone(), self.serial);
                        }
                        self.clip.copy_primary(&qh, text, self.serial);
                    }
                    // A plain click: no selection left on screen.
                    None if win.tab_mut().term.selection.take().is_some() => win.touch(),
                    None => {}
                }
            }
            (Button::Middle, true) => {
                self.paste_to = Some(self.wins[wi].tab().id);
                self.paste_from(true);
            }
            _ => {}
        }
    }

    fn mouse_motion(&mut self, wi: usize) {
        if self.reporting(wi) {
            self.report(wi, self.held, Action::Motion);
            return;
        }
        if self.selecting {
            let win = &mut self.wins[wi];
            let (col, row, side) = win.cell_at(self.pointer_at.0, self.pointer_at.1);
            let point = win.point(col, row);
            if let Some(selection) = &mut win.tab_mut().term.selection {
                selection.update(point, side);
                win.touch();
            }
            self.edge_scroll(wi);
        }
    }

    fn wheel(&mut self, wi: usize, steps: i32) {
        if self.on_bar(wi) {
            // The wheel over the tabs goes through them.
            let win = &self.wins[wi];
            let count = win.tabs.len();
            let target = if steps > 0 {
                (win.active + 1).min(count - 1)
            } else {
                win.active.saturating_sub(1)
            };
            self.switch(wi, target);
            return;
        }
        if self.reporting(wi) {
            let button = if steps < 0 {
                Button::WheelUp
            } else {
                Button::WheelDown
            };
            for _ in 0..steps.unsigned_abs() {
                self.report(wi, Some(button), Action::Press);
            }
            return;
        }
        let win = &mut self.wins[wi];
        let mode = *win.tab().term.mode();
        if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
            // Full-screen programs without mouse support get arrow keys.
            let key = if steps < 0 { b'A' } else { b'B' };
            let app = mode.contains(TermMode::APP_CURSOR);
            let seq = [0x1b, if app { b'O' } else { b'[' }, key];
            for _ in 0..steps.unsigned_abs() {
                self.write(wi, &seq);
            }
        } else {
            win.tab_mut().term.scroll_display(Scroll::Delta(-steps));
            win.dirty = true;
        }
    }

    fn focus(&mut self, wi: usize, focused: bool) {
        let win = &mut self.wins[wi];
        win.focused = focused;
        let tab = win.tab_mut();
        tab.term.is_focused = focused;
        let report = tab.term.mode().contains(TermMode::FOCUS_IN_OUT);
        win.touch();
        if report {
            self.write(wi, if focused { b"\x1b[I" } else { b"\x1b[O" });
        }
    }

    /// Open a popup menu on window `wi` with its corner at `at` (logical px). Closes
    /// any menu already open.
    fn open_popup(
        &mut self,
        wi: usize,
        at: (i32, i32),
        entries: Vec<(Item, Option<Act>)>,
    ) -> Option<TermMenu> {
        self.menu = None;
        let seat = self.seat.as_ref()?;
        let win = &self.wins[wi];
        let parent = match win.shell.as_ref()? {
            Shell::Window(w) => menu::Parent::Window(w),
            Shell::Layer(l) => menu::Parent::Layer(l),
        };
        let text = self.text.get_or_insert_with(jantar_ui::Text::new);
        TermMenu::open(
            menu::Globals {
                compositor: &self.compositor,
                xdg: &self.xdg,
                viewporter: self.viewporter.as_ref(),
                seat,
                serial: self.serial,
            },
            &self.qh,
            parent,
            win.id,
            at,
            win.scale120,
            text,
            &self.config.theme,
            entries,
        )
    }

    /// The right-click menu at the pointer.
    fn open_menu(&mut self, wi: usize) {
        let lang = self.lang;
        let tab = self.wins[wi].tab();
        let selected = tab.term.selection_to_string().is_some_and(|t| !t.is_empty());
        let alt_screen = tab.term.mode().contains(TermMode::ALT_SCREEN);
        let item = |msg: Msg, on: bool| {
            if on {
                Item::action(tr(lang, msg))
            } else {
                Item::disabled(tr(lang, msg))
            }
        };
        let entries = vec![
            (
                item(Msg::Copy, selected).with_key("Ctrl+Shift+C"),
                Some(Act::Copy),
            ),
            (item(Msg::Paste, true).with_key("Ctrl+Shift+V"), Some(Act::Paste)),
            (item(Msg::PasteSelection, true), Some(Act::PasteSelection)),
            (Item::Separator, None),
            (
                item(Msg::SelectAll, true).with_key("Ctrl+Shift+A"),
                Some(Act::SelectAll),
            ),
            (item(Msg::ClearHistory, !alt_screen), Some(Act::Clear)),
            (Item::Separator, None),
            (
                item(Msg::NewTab, true).with_key("Ctrl+Shift+T"),
                Some(Act::NewTab),
            ),
            (
                item(Msg::NewWindow, true).with_key("Ctrl+Shift+N"),
                Some(Act::NewWindow),
            ),
            (Item::Separator, None),
            (item(Msg::Settings, true), Some(Act::Settings)),
        ];
        let at = (self.pointer_at.0 as i32, self.pointer_at.1 as i32);
        self.menu = self.open_popup(wi, at, entries);
    }

    /// Ask before pasting `text` (several lines) into tab `ti` of window `wi`.
    fn ask_paste(&mut self, wi: usize, ti: usize, text: &str) {
        let lang = self.lang;
        let lines: Vec<&str> = text.trim_end_matches(['\n', '\r']).lines().collect();
        let mut entries = vec![(
            Item::disabled(tr(lang, Msg::PasteAsk).replace("{}", &lines.len().to_string())),
            None,
        )];
        for line in lines.iter().take(PASTE_PREVIEW_LINES) {
            let line = line.trim_end();
            let shown: String = if line.chars().count() > PASTE_PREVIEW_CHARS {
                line.chars().take(PASTE_PREVIEW_CHARS - 1).chain(['…']).collect()
            } else {
                line.to_string()
            };
            entries.push((Item::disabled(format!("  {shown}")), None));
        }
        if lines.len() > PASTE_PREVIEW_LINES {
            entries.push((Item::disabled("  …"), None));
        }
        entries.push((Item::Separator, None));
        entries.push((Item::action(tr(lang, Msg::PasteDo)), Some(Act::PasteConfirmed)));
        entries.push((Item::action(tr(lang, Msg::Cancel)), Some(Act::Cancel)));
        // At the pointer when it is over the window, else below the cursor.
        let win = &self.wins[wi];
        let at = if self.ptr_win == Some(win.id) {
            (self.pointer_at.0 as i32, self.pointer_at.1 as i32)
        } else {
            let scale = win.scale_factor();
            let point = win.tabs[ti].term.grid().cursor.point;
            let col = point.column.0 as f64;
            let row = (point.line.0.max(0) + 1) as f64;
            (
                ((f64::from(win.pad) + col * f64::from(win.font.cell_w)) / scale) as i32,
                ((f64::from(win.top + win.pad) + row * f64::from(win.font.cell_h)) / scale) as i32,
            )
        };
        let id = win.tabs[ti].id;
        match self.open_popup(wi, at, entries) {
            Some(mut asked) => {
                asked.pending = Some((id, text.to_string()));
                self.menu = Some(asked);
            }
            None => {
                log::warn!("cannot ask before pasting several lines; pasting");
                self.paste_now(wi, ti, text);
            }
        }
    }

    /// Keys while a menu is open: arrows move, Enter chooses, Escape closes.
    fn menu_key(&mut self, sym: Keysym) {
        let Some(open) = self.menu.as_mut() else {
            return;
        };
        let text = self.text.get_or_insert_with(jantar_ui::Text::new);
        let theme = &self.config.theme;
        match sym {
            Keysym::Up | Keysym::KP_Up | Keysym::ISO_Left_Tab => open.step(&self.shm, text, theme, -1),
            Keysym::Down | Keysym::KP_Down | Keysym::Tab => open.step(&self.shm, text, theme, 1),
            Keysym::Return | Keysym::KP_Enter | Keysym::space => {
                if let Some(act) = open.chosen() {
                    self.menu_act(act);
                }
            }
            Keysym::Escape => self.menu_act(Act::Cancel),
            _ => {}
        }
    }

    /// Pointer events on the menu's surface.
    fn menu_pointer(&mut self, event: &PointerEvent) {
        let Some(open) = self.menu.as_mut() else {
            return;
        };
        let text = self.text.get_or_insert_with(jantar_ui::Text::new);
        let theme = &self.config.theme;
        let (x, y) = event.position;
        match &event.kind {
            PointerEventKind::Enter { serial } => {
                self.enter_serial = *serial;
                self.shape = None;
                open.hover(&self.shm, text, theme, Some((x, y)));
                self.set_shape(Shape::Default);
            }
            PointerEventKind::Motion { .. } => open.hover(&self.shm, text, theme, Some((x, y))),
            PointerEventKind::Leave { .. } => open.hover(&self.shm, text, theme, None),
            PointerEventKind::Press { button, serial, .. } => {
                self.serial = *serial;
                if *button == BTN_LEFT
                    && let Some(act) = open.act_at(theme, x, y)
                {
                    self.menu_act(act);
                }
            }
            // Holding the right button, moving to an item and letting go chooses it.
            PointerEventKind::Release { button, .. } => {
                if *button == BTN_RIGHT
                    && let Some(act) = open.act_at(theme, x, y)
                {
                    self.menu_act(act);
                }
            }
            PointerEventKind::Axis { .. } => {}
        }
    }

    /// Do what a menu line says, closing the menu.
    fn menu_act(&mut self, act: Act) {
        let Some(mut open) = self.menu.take() else {
            return;
        };
        let pending = open.pending.take();
        let win_id = open.win;
        drop(open);
        let Some(wi) = self.win_index(win_id) else {
            return;
        };
        match act {
            Act::Copy => self.copy_selection(wi),
            Act::Paste | Act::PasteSelection => {
                self.paste_to = Some(self.wins[wi].tab().id);
                self.paste_from(act == Act::PasteSelection);
            }
            Act::SelectAll => self.select_all(wi),
            Act::Clear => {
                let win = &mut self.wins[wi];
                let term = &mut win.tab_mut().term;
                term.grid_mut().clear_history();
                term.selection = None;
                term.scroll_display(Scroll::Bottom);
                win.touch();
                // Ctrl+L: the shell clears the screen and draws its prompt again.
                self.write(wi, b"\x0c");
            }
            Act::NewTab => {
                if let Err(e) = self.new_tab(wi, &[], None) {
                    log::error!("{e}");
                }
            }
            Act::NewWindow => {
                let cwd = self.wins[wi].tab().cwd();
                if let Err(e) = self.new_window(&[], cwd) {
                    log::error!("{e}");
                }
            }
            Act::Settings => match std::process::Command::new("jantar-settings")
                .args(["--page", "terminal"])
                .spawn()
            {
                Ok(mut child) => {
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                }
                Err(e) => log::error!("cannot start jantar-settings: {e}"),
            },
            Act::PasteConfirmed => {
                if let Some((id, text)) = pending
                    && let Some((wi, ti)) = self.find_tab(id)
                {
                    self.paste_now(wi, ti, &text);
                }
            }
            Act::Cancel => {}
        }
    }

    /// Copy the selection of window `wi` to the clipboard.
    fn copy_selection(&mut self, wi: usize) {
        if let Some(text) = self.wins[wi]
            .tab()
            .term
            .selection_to_string()
            .filter(|t| !t.is_empty())
        {
            let qh = self.qh.clone();
            self.clip.copy(&qh, text, self.serial);
        }
    }

    /// Select the whole history and screen, up to the cursor's line.
    fn select_all(&mut self, wi: usize) {
        let win = &mut self.wins[wi];
        let term = &mut win.tab_mut().term;
        let top = Point::new(Line(-(term.grid().history_size() as i32)), Column(0));
        let last = term.grid().cursor.point.line;
        let bottom = Point::new(last, Column(term.columns().saturating_sub(1)));
        let mut selection = Selection::new(SelectionType::Simple, top, Side::Left);
        selection.update(bottom, Side::Right);
        term.selection = Some(selection);
        win.touch();
        if let Some(text) = win.tab().term.selection_to_string().filter(|t| !t.is_empty()) {
            let qh = self.qh.clone();
            self.clip.copy_primary(&qh, text, self.serial);
        }
    }

    /// While selecting with the pointer above or below the grid, scroll the history
    /// that way every `EDGE_SCROLL` and stretch the selection with it.
    fn edge_scroll(&mut self, wi: usize) {
        let win = &self.wins[wi];
        let (_, y) = win.to_device(self.pointer_at);
        let grid_top = (win.top + win.pad) as i32;
        let grid_bottom = grid_top + (win.tab().term.screen_lines() as u32 * win.font.cell_h) as i32;
        let outside = y < grid_top || y >= grid_bottom;
        if !outside || !self.selecting {
            if let Some(token) = self.edge_timer.take() {
                self.handle.remove(token);
            }
            return;
        }
        if self.edge_timer.is_some() {
            return;
        }
        let id = win.id;
        let token = self
            .handle
            .insert_source(Timer::from_duration(EDGE_SCROLL), move |_, _, app| {
                let Some(wi) = app.win_index(id).filter(|_| app.selecting) else {
                    app.edge_timer = None;
                    return TimeoutAction::Drop;
                };
                let win = &app.wins[wi];
                let (_, y) = win.to_device(app.pointer_at);
                let grid_top = (win.top + win.pad) as i32;
                let lines = win.tab().term.screen_lines() as u32;
                let grid_bottom = grid_top + (lines * win.font.cell_h) as i32;
                let step = if y < grid_top {
                    1
                } else if y >= grid_bottom {
                    -1
                } else {
                    app.edge_timer = None;
                    return TimeoutAction::Drop;
                };
                let win = &mut app.wins[wi];
                win.tab_mut().term.scroll_display(Scroll::Delta(step));
                let (col, row, side) = win.cell_at(app.pointer_at.0, app.pointer_at.1);
                let point = win.point(col, row);
                if let Some(selection) = &mut win.tab_mut().term.selection {
                    selection.update(point, side);
                }
                win.touch();
                TimeoutAction::ToDuration(EDGE_SCROLL)
            });
        self.edge_timer = token.ok();
    }
}

impl PopupHandler for App {
    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, popup: &Popup, config: PopupConfigure) {
        if let Some(open) = self.menu.as_mut().filter(|m| m.is(popup)) {
            let text = self.text.get_or_insert_with(jantar_ui::Text::new);
            open.configure(&self.shm, text, &self.config.theme, (config.width, config.height));
        }
    }

    fn done(&mut self, _: &Connection, _: &QueueHandle<Self>, popup: &Popup) {
        if self.menu.as_ref().is_some_and(|m| m.is(popup)) {
            self.menu = None;
        }
    }
}

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &WlSurface,
        factor: i32,
    ) {
        // With fractional scaling the preferred scale comes from wp_fractional_scale.
        if let Some(wi) = self.win_of(surface)
            && self.wins[wi].fractional.is_none()
        {
            self.set_scale(wi, factor.max(1) as u32 * 120);
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, surface: &WlSurface, _: u32) {
        let Some(wi) = self.win_of(surface) else {
            return;
        };
        let win = &mut self.wins[wi];
        win.waiting_frame = false;
        if win.dirty && !win.tab().in_sync() {
            self.draw(wi);
        }
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl WindowHandler for App {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, window: &Window) {
        if let Some(wi) = self.win_of(window.wl_surface()) {
            self.wins_to_close.push(self.wins[wi].id);
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        window: &Window,
        configure: WindowConfigure,
        _: u32,
    ) {
        let Some(wi) = self.win_of(window.wl_surface()) else {
            return;
        };
        let win = &mut self.wins[wi];
        if let (Some(w), Some(h)) = configure.new_size {
            win.size = (w.get(), h.get());
        }
        win.configured = true;
        self.relayout(wi);
        if !self.wins[wi].waiting_frame {
            self.draw(wi);
        }
    }
}

impl LayerShellHandler for App {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        // Its monitor went away: hidden, shown again on the next F12.
        if let Some(wi) = self.win_of(layer.wl_surface()) {
            let id = self.wins[wi].id;
            if let Some(token) = self.wins[wi].quake.as_mut().and_then(|q| q.timer.take()) {
                self.handle.remove(token);
            }
            self.wins[wi].unmap();
            self.lost_keyboard(id);
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        let Some(wi) = self.win_of(layer.wl_surface()) else {
            return;
        };
        let cfg = &self.config.term.quake;
        let animate = cfg.animation_ms.get() > 0;
        let (w, h) = configure.new_size;
        let win = &mut self.wins[wi];
        let Some(q) = &mut win.quake else {
            return;
        };
        if !q.measured {
            // The monitor's size: now the real size, at the top edge.
            q.measured = true;
            let height = (h * cfg.height.get() / 100).max(1);
            q.height = height;
            q.hidden = if animate { 1.0 } else { 0.0 };
            if cfg.width.get() >= 100 {
                layer.set_anchor(Anchor::TOP | Anchor::LEFT | Anchor::RIGHT);
                layer.set_size(0, height);
            } else {
                layer.set_anchor(Anchor::TOP);
                layer.set_size((w * cfg.width.get() / 100).max(1), height);
            }
            layer.set_margin(-((height as f32 * q.hidden) as i32), 0, 0, 0);
            layer.commit();
            return;
        }
        let first = !win.configured;
        win.size = (w.max(1), h.max(1));
        win.configured = true;
        self.relayout(wi);
        if !self.wins[wi].waiting_frame {
            self.draw(wi);
        }
        if first && animate {
            self.slide(wi, false);
        }
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: WlSeat,
        capability: Capability,
    ) {
        self.clip.add_seat(qh, &seat);
        if self.seat.is_none() {
            self.seat = Some(seat.clone());
        }
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            match self.seat_state.get_keyboard(qh, &seat, None) {
                Ok(k) => self.keyboard = Some(k),
                Err(e) => log::warn!("keyboard: {e}"),
            }
        }
        if capability == Capability::Pointer && self.pointer.is_none() {
            match self.seat_state.get_pointer(qh, &seat) {
                Ok(p) => self.pointer = Some(p),
                Err(e) => log::warn!("pointer: {e}"),
            }
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard
            && let Some(k) = self.keyboard.take()
        {
            k.release();
        }
        if capability == Capability::Pointer
            && let Some(p) = self.pointer.take()
        {
            if let Some(device) = self.shape_device.take() {
                device.destroy();
            }
            p.release();
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}
}

impl KeyboardHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        surface: &WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
        if let Some(wi) = self.win_of(surface) {
            self.kbd_win = Some(self.wins[wi].id);
            self.focus(wi, true);
        }
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlKeyboard, surface: &WlSurface, _: u32) {
        self.stop_repeat();
        if let Some(wi) = self.win_of(surface) {
            // The window's own menu took the keyboard: still ours.
            if self.menu.as_ref().is_some_and(|m| m.win == self.wins[wi].id) {
                return;
            }
            if self.kbd_win == Some(self.wins[wi].id) {
                self.kbd_win = None;
            }
            self.focus(wi, false);
            let win = &self.wins[wi];
            if self.config.term.quake.hide_on_focus_loss && win.quake.is_some() && !win.quake_leaving() {
                self.slide(wi, true);
            }
        }
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        serial: u32,
        event: KeyEvent,
    ) {
        self.serial = serial;
        self.stop_repeat();
        self.key(&event);
        if let Some((delay, interval)) = self.repeat_info
            && !is_modifier(event.keysym)
        {
            let code = event.raw_code;
            let token = self
                .handle
                .insert_source(Timer::from_duration(delay), move |_, _, app| {
                    app.key(&event);
                    TimeoutAction::ToDuration(interval)
                });
            if let Ok(token) = token {
                self.repeating = Some((code, token));
            }
        }
    }

    fn update_repeat_info(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        info: RepeatInfo,
    ) {
        self.repeat_info = match info {
            RepeatInfo::Repeat { rate, delay } => Some((
                Duration::from_millis(u64::from(delay)),
                Duration::from_micros(1_000_000 / u64::from(rate.get())),
            )),
            RepeatInfo::Disable => None,
        };
    }

    fn repeat_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlKeyboard, _: u32, event: KeyEvent) {
        self.key(&event);
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        if self
            .repeating
            .as_ref()
            .is_some_and(|(code, _)| *code == event.raw_code)
        {
            self.stop_repeat();
        }
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        self.modifiers = modifiers;
    }
}

impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        pointer: &WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            if self.menu.as_ref().is_some_and(|m| m.surface() == &event.surface) {
                self.menu_pointer(event);
                continue;
            }
            let Some(wi) = self.win_of(&event.surface) else {
                continue;
            };
            self.pointer_at = event.position;
            match &event.kind {
                PointerEventKind::Enter { serial } => {
                    self.ptr_win = Some(self.wins[wi].id);
                    self.enter_serial = *serial;
                    self.shape = None;
                    if self.shape_device.is_none()
                        && let Some(shapes) = &self.shapes
                    {
                        self.shape_device = Some(shapes.get_shape_device(pointer, &self.qh));
                    }
                    self.bar_motion(wi);
                    self.set_shape(if self.on_bar(wi) {
                        Shape::Default
                    } else {
                        Shape::Text
                    });
                }
                PointerEventKind::Leave { .. } => {
                    let win = &mut self.wins[wi];
                    if win.hover.take().is_some() {
                        win.bar_dirty = true;
                        win.dirty = true;
                    }
                    if self.ptr_win == Some(win.id) {
                        self.ptr_win = None;
                    }
                }
                PointerEventKind::Motion { .. } => {
                    if self.wins[wi].bar_h > 0 {
                        self.bar_motion(wi);
                    }
                    let on_bar = self.on_bar(wi);
                    self.set_shape(if on_bar { Shape::Default } else { Shape::Text });
                    if !on_bar && self.dragging.is_none() {
                        self.mouse_motion(wi);
                    }
                }
                PointerEventKind::Press { button, serial, .. } => {
                    self.serial = *serial;
                    if self.on_bar(wi) {
                        self.bar_button(wi, *button, true);
                    } else {
                        // A click in the terminal ends typing a tab's name.
                        self.end_rename(wi, true);
                        self.mouse_button(wi, *button, true);
                    }
                }
                PointerEventKind::Release { button, .. } => {
                    if self.dragging.is_some() || (self.on_bar(wi) && !self.selecting) {
                        self.bar_button(wi, *button, false);
                    } else {
                        self.mouse_button(wi, *button, false);
                    }
                }
                PointerEventKind::Axis { vertical, .. } => {
                    // Three lines a notch; touchpads by distance.
                    let steps = if vertical.discrete != 0 {
                        self.scroll_rest = 0.0;
                        vertical.discrete * 3
                    } else {
                        // Small movements add up (a slow two-finger scroll).
                        self.scroll_rest += vertical.absolute / 10.0;
                        let whole = self.scroll_rest.trunc();
                        self.scroll_rest -= whole;
                        whole as i32
                    };
                    if steps != 0 {
                        self.wheel(wi, steps);
                    }
                }
            }
        }
    }
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

delegate_registry!(App);

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

smithay_client_toolkit::delegate_dispatch2!(App);

/// User data for objects whose events we do not need.
pub struct Ignore;

impl<I: Proxy> Dispatch2<I, App> for Ignore {
    fn event(&self, _: &mut App, _: &I, _: I::Event, _: &Connection, _: &QueueHandle<App>) {}
}

/// User data for wp_fractional_scale_v1: a window's preferred scale.
pub struct FractionalScale;

impl Dispatch2<WpFractionalScaleV1, App> for FractionalScale {
    fn event(
        &self,
        app: &mut App,
        obj: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event
            && let Some(wi) = app.wins.iter().position(|w| w.fractional.as_ref() == Some(obj))
        {
            app.set_scale(wi, scale);
        }
    }
}

/// Modifier keys alone do not repeat.
fn is_modifier(sym: Keysym) -> bool {
    matches!(
        sym,
        Keysym::Shift_L
            | Keysym::Shift_R
            | Keysym::Control_L
            | Keysym::Control_R
            | Keysym::Alt_L
            | Keysym::Alt_R
            | Keysym::Super_L
            | Keysym::Super_R
            | Keysym::Meta_L
            | Keysym::Meta_R
            | Keysym::ISO_Level3_Shift
            | Keysym::Caps_Lock
            | Keysym::Num_Lock
    )
}
