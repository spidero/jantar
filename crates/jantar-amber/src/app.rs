//! The window: Wayland objects, keys, the pointer, and what they do to the panels.
//!
//! One window per process. It draws only when something changed, at most once per
//! frame callback. File operations run in a thread (see `ops`) and report through a
//! calloop channel.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use jantar_config::{Amber, AmberSort, AmberView, Config, Lang};
use jantar_ui::Text;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData},
    delegate_registry,
    dispatch2::Dispatch2,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{
            EventLoop, Interest, LoopHandle, Mode, PostAction, RegistrationToken, channel,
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
            BTN_LEFT, BTN_RIGHT, PointerEvent, PointerEventKind, PointerHandler,
            cursor_shape::CursorShapeManager,
        },
    },
    shell::{
        WaylandSurface,
        xdg::{
            XdgShell,
            window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use tiny_skia::Pixmap;

use crate::archive::{self, Format, Pick};
use crate::dialog::{Action, CHOICE_ROWS, Choice, Choices, Dialog, Form, Key, Outcome, Press, Row};
use crate::draw::{self, Geometry, Hit, IconCache, Layout, Look, Scene, Spot};
use crate::encoding::Encoding;
use crate::keys::{BOUND, Chord, Keymap};
use crate::menu::{self, Cmd, MENUS, PopAct, PopItem, Popup};
use crate::ops::{self, Answer, Job, Kind, Meta, Report, Tally, Worker};
use crate::panel::{self, Activate, Entry, Panel, Sort, SortKey};
use crate::perms;
use crate::query;
use crate::rename;
use crate::servers;
use crate::thumbs::{self, Thumbs};
use crate::tr::{self, Msg, tr};
use crate::viewer::{self, Body, How, Viewer};
use crate::watch::Watch;

/// The project's home page, for About.
const HOMEPAGE: &str = "https://github.com/spidero/jantar";
/// Changes in the shown folders settle this long before the panels are read again.
const SETTLE: Duration = Duration::from_millis(200);

const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// While text is being selected past the edge of the viewer, it scrolls this often.
const PULL_EVERY: Duration = Duration::from_millis(50);
/// Rows a wheel notch scrolls.
const WHEEL_ROWS: isize = 3;
const DEFAULT_SIZE: (u32, u32) = (980, 620);
/// Reading an archive shows a dialog (with Stop) only when it takes longer.
const OPENING_SHOWN: Duration = Duration::from_millis(300);

/// How the window starts.
pub struct Start {
    pub dirs: [PathBuf; 2],
    /// The panel shows the Trash.
    pub trash: [bool; 2],
    pub single: bool,
    /// Folders were named on the command line (else the last session's tabs may open).
    pub given: bool,
    /// The tabs and folders are kept at the end (not in another window, a server's).
    pub remember: bool,
}

pub struct App {
    registry: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    pub(crate) compositor: CompositorState,
    shm: Shm,
    pub(crate) qh: QueueHandle<App>,
    pub(crate) handle: LoopHandle<'static, App>,
    pub(crate) window: Window,
    pool: Option<SlotPool>,
    /// Logical size and the scale in 1/120 units.
    size: (u32, u32),
    scale120: u32,
    fractional: Option<WpFractionalScaleV1>,
    viewport: Option<WpViewport>,
    configured: bool,
    waiting_frame: bool,
    dirty: bool,
    title: String,

    pub(crate) look: Look,
    pub(crate) lang: Lang,
    home: Option<PathBuf>,
    text: Text,
    pub(crate) icons: IconCache,
    pub(crate) layout: Layout,
    pub(crate) panels: [Panel; 2],
    /// Each side's tabs; the shown one's slot holds a placeholder while the panel
    /// itself is in `panels`.
    tabs: [Vec<Panel>; 2],
    tab: [usize; 2],
    pub(crate) active: usize,
    pub(crate) single: bool,
    /// The left panel's part of the width; the line between the panels is dragged
    /// (`resizing`), a double click on it (the last click's time) makes them equal.
    split: f32,
    resizing: bool,
    last_divider: Option<Instant>,
    /// The sidebar's width in logical pixels, changed the same way by the line right of it.
    side_w: f32,
    side_resizing: bool,
    last_side_edge: Option<Instant>,
    /// A column's width being dragged at its head (the line held), and the last click
    /// on such a line (a double click gives the column its usual width).
    widening: Option<draw::Edge>,
    last_edge: Option<(String, Instant)>,
    /// The serial of the pointer's enter and the cursor shape set.
    enter_serial: u32,
    shape: Shape,
    /// The path line of a panel being typed in.
    path_edit: Option<crate::pathbar::PathEdit>,
    /// The folders gone to from the path line, the latest first.
    recent: Vec<PathBuf>,
    /// The folder of a path line under the pointer (panel, folder).
    crumb: Option<(usize, PathBuf)>,
    free: [Option<u64>; 2],
    pub(crate) dialog: Option<Dialog>,
    pub(crate) job: Option<Job>,
    pub(crate) reports: channel::Sender<Report>,
    /// Where the menus, heads and buttons were drawn.
    geo: Geometry,
    menu: Option<menu::Open>,
    /// The context menu or the list of places.
    popup: Option<Popup>,
    /// F3: a file over the whole window.
    viewer: Option<Viewer>,
    /// The last clicks at one place in the viewer: where, how many, when.
    view_clicks: Option<((i32, i32), u8, Instant)>,
    /// The timer that scrolls the viewer while text is selected past its edge runs.
    pulling: bool,
    /// Stops the counting of a folder whose properties are shown.
    counting: Option<Arc<AtomicBool>>,
    pub(crate) dnd: crate::dnd::Dnd,
    /// A left press on a row: panel, entry, where (logical) and its serial; moving
    /// far enough from it starts a drag.
    pressed: Option<(usize, usize, (f64, f64), u32)>,
    /// The quick search typed in the active panel.
    search: String,
    /// The active panel's filter (Ctrl+S) is being typed.
    filtering: bool,
    /// Folders waiting to be counted for the Size column, and the one being counted.
    to_size: std::collections::VecDeque<PathBuf>,
    sizing: Option<(Arc<AtomicBool>, PathBuf)>,
    /// The checksums shown: stops their counting, how far it is, and the result.
    sums: Option<Summing>,
    /// Alt+F7 running.
    searching: Option<Searching>,
    /// The quick view (Ctrl+Shift+Q) in the place of the panel without the keys.
    pub(crate) quick: Option<crate::quick::Quick>,
    /// Looking for the same files, for this panel: set to stop it.
    duplicates: Option<(Arc<AtomicBool>, usize, PathBuf)>,
    /// Comparing the two folders to synchronize them: set to stop it.
    comparing: Option<Arc<AtomicBool>>,
    /// A server being mounted.
    connecting: Option<Connecting>,
    /// A server's folder being read in a thread, for each panel.
    loading: [Option<Loading>; 2],
    loading_id: u64,
    /// The latest connection started (its events carry it: a stopped one's are dropped).
    connect_id: u64,
    /// The addresses of the servers connected to in this run (by their folder).
    server_addresses: HashMap<PathBuf, String>,
    /// The server address typed last.
    last_server: String,
    /// "Open in a new window" ticked when connecting last.
    connect_window: bool,
    /// The search form as filled in last.
    last_search: Option<Vec<Row>>,
    /// The shortcuts, with those of `[amber.keys]`.
    pub(crate) keys: Keymap,
    /// Small pictures for the icon view, and which panels show them now.
    thumbs: Thumbs,
    pictured: [bool; 2],
    /// Whether the folder last shown as icons in each panel is on a network.
    net: [Option<(PathBuf, bool)>; 2],
    watch: Option<Watch>,
    /// `[amber]` of `jantar.toml`, followed while the window is open.
    prefs: Amber,
    /// Watches the folder of `jantar.toml`.
    config_watch: Option<Watch>,
    /// The sidebar's places (read again every [`PLACES_EVERY`]), and the one under the
    /// pointer.
    places: Vec<Option<PopItem>>,
    place_hover: Option<usize>,
    /// What the sidebar tells of the entry under the active panel's cursor.
    info: Option<draw::Info>,
    /// The programs for 7z and RAR (`[amber.archivers]`).
    tools: archive::Tools,
    /// Plugins' columns (`[amber] columns`) and the plugins running for them.
    pub(crate) plugins: crate::plugins::Plugins,
    /// An archive being read for Enter: its stop flag and file.
    opening: Option<(Arc<AtomicBool>, PathBuf)>,
    /// A file being taken out of an archive, viewed (true) or opened when it is out.
    after: Option<(bool, PathBuf)>,
    /// Numbers the folders files are taken out to.
    taken: u32,
    /// A reload waiting for changes to settle.
    refresh: Option<RegistrationToken>,

    keyboard: Option<WlKeyboard>,
    pointer: Option<WlPointer>,
    modifiers: Modifiers,
    repeat_info: Option<(Duration, Duration)>,
    repeating: Option<(u32, RegistrationToken)>,
    shapes: Option<CursorShapeManager>,
    shape_device: Option<WpCursorShapeDeviceV1>,
    pointer_at: (f64, f64),
    /// The last left click on an entry: panel, entry, when (for a double click).
    last_click: Option<(usize, usize, Instant)>,
    /// The last click on a line of the dialog's list (for a double click).
    last_choice: Option<(usize, Instant)>,
    /// The programs "Open with" lists, read when it opens.
    apps: Vec<jantar_xdg::apps::App>,
    exit: bool,
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// How often the sidebar's places (drives, servers, the Trash) are read again.
const PLACES_EVERY: Duration = Duration::from_secs(2);

/// Files of a panel sorted by a plugin's column the plugin is asked about.
const MAX_SORTED: usize = 5000;
/// The same on a server, where each file is read over the network.
const MAX_SORTED_SERVER: usize = 500;

fn sorted_limit(dir: &Path) -> usize {
    if servers::root_of(dir).is_some() {
        MAX_SORTED_SERVER
    } else {
        MAX_SORTED
    }
}

/// The connect dialog's line follows the server picked in its list (Up, Down, a click).
fn follow_pick(d: &mut Dialog) {
    let Some(c) = &mut d.choices else {
        return;
    };
    let Some(picked) = c.picked().map(|p| p.id.clone()) else {
        return;
    };
    if c.query != picked {
        c.query.clone_from(&picked);
        d.input = Some(picked);
        d.caret = None;
    }
}

/// How long a server's folder is read before "Reading…" shows.
const LOADING_SHOWN: Duration = Duration::from_millis(400);

/// A server's folder being read in a thread.
struct Loading {
    id: u64,
    side: usize,
    dir: PathBuf,
    then: Then,
    stop: Arc<AtomicBool>,
}

/// What is done with a server's folder once read.
enum Then {
    /// Show it, the cursor on this name.
    Go(Option<String>),
    /// Show it again where it is shown.
    Reload,
}

/// A server being mounted (in a thread).
struct Connecting {
    /// Its events carry it ([`App::connect_id`]).
    id: u64,
    /// As typed (kept in `[amber] servers` once connected).
    address: String,
    replies: std::sync::mpsc::Sender<servers::Reply>,
    stop: Arc<AtomicBool>,
    /// As the dialogs name it.
    name: String,
    /// The panel that shows it once mounted.
    side: usize,
    /// Shown in a new window instead (both panels on it).
    window: bool,
}

/// The sorting `[amber]` asks for.
fn sort_of(prefs: &Amber) -> Sort {
    let key = match prefs.sort {
        AmberSort::Name => SortKey::Name,
        AmberSort::Ext => SortKey::Ext,
        AmberSort::Size => SortKey::Size,
        AmberSort::Date => SortKey::Date,
    };
    Sort {
        key,
        reverse: prefs.sort_reverse,
    }
}

/// A panel on `dir` with nothing read yet, sorted and filtered as `[amber]` says.
fn blank_panel(dir: &Path, trash_root: Option<PathBuf>, prefs: &Amber) -> Panel {
    let mut p = Panel::empty(dir, trash_root);
    p.show_hidden = prefs.hidden;
    p.sort = sort_of(prefs);
    p.icons = prefs.view == AmberView::Icons;
    p
}

/// A panel on `dir` (the Trash when `trash`), else on the home folder, else on `/`.
fn open_panel(dir: &Path, trash: bool, prefs: &Amber) -> Panel {
    // Every panel knows the Trash, to tell when it is in there.
    let trash_root = jantar_xdg::trash::files_dir();
    let mut tries = vec![dir.to_path_buf()];
    if trash && let Some(root) = &trash_root {
        let _ = std::fs::create_dir_all(root);
        tries[0] = root.clone();
    }
    tries.extend(home());
    tries.push(PathBuf::from("/"));
    for d in tries {
        let mut p = blank_panel(&d, trash_root.clone(), prefs);
        match p.reload() {
            Ok(()) => return p,
            Err(e) => log::warn!("{}: {e}", d.display()),
        }
    }
    // Not even "/" can be read: an empty panel.
    blank_panel(Path::new("/"), trash_root, prefs)
}

/// The look of the window: the theme, the text size of `[amber]` if set.
fn look_of(config: &Config) -> Look {
    let theme = &config.theme;
    let size = match config.amber.font_size.get() {
        0 => theme.font_size.get(),
        n => config.larger(n.max(6)),
    };
    Look {
        bg: theme.background,
        fg: theme.foreground,
        accent: theme.accent,
        font: theme.font.clone(),
        font_px: size as f32,
    }
}

/// The panels, their tabs, the tab shown and the active side of the last session.
type Restored = ([Panel; 2], [Vec<Panel>; 2], [usize; 2], usize);

/// The last session's tabs: only the shown ones are read now, the others when shown.
fn restore(saved: crate::state::Saved, prefs: &Amber) -> Restored {
    let trash_root = jantar_xdg::trash::files_dir();
    let mut shown = [0, 0];
    let mut tabs: [Vec<Panel>; 2] = [Vec::new(), Vec::new()];
    let mut panels = [placeholder(), placeholder()];
    for side in 0..2 {
        let dirs = &saved.tabs[side];
        shown[side] = saved.shown[side].min(dirs.len() - 1);
        for (i, dir) in dirs.iter().enumerate() {
            if i == shown[side] {
                panels[side] = open_panel(dir, false, prefs);
                tabs[side].push(placeholder());
            } else {
                tabs[side].push(blank_panel(dir, trash_root.clone(), prefs));
            }
        }
    }
    for (side, icons) in saved.icons.into_iter().enumerate() {
        if let Some(icons) = icons {
            panels[side].icons = icons;
            tabs[side].iter_mut().for_each(|p| p.icons = icons);
        }
    }
    (panels, tabs, shown, saved.active.min(1))
}

/// Free bytes on the file system of `dir`.
fn free_space(dir: &Path) -> Option<u64> {
    // A server's may take long (or forever, with the connection gone).
    if servers::root_of(dir).is_some() {
        return None;
    }
    rustix::fs::statvfs(dir)
        .ok()
        .map(|v| v.f_bavail.saturating_mul(v.f_frsize))
}

pub fn run(start: Start) -> Result<(), String> {
    let start_remember = start.remember;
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

    let config = match jantar_config::default_path().map(|p| jantar_config::load(&p)) {
        Some(Ok(loaded)) => loaded.config,
        Some(Err(e)) => {
            log::warn!("{e}; default settings");
            Config::default()
        }
        None => Config::default(),
    };
    let look = look_of(&config);
    let prefs = config.amber.clone();
    let tools = archive::Tools::find(&prefs.archivers);
    clean_temp();

    let (reports, receiver) = channel::channel::<Report>();
    handle
        .insert_source(receiver, |event, _, app| {
            if let channel::Event::Msg(report) = event {
                app.report(report);
            }
        })
        .map_err(|e| format!("event loop: {e}"))?;

    let watch = match Watch::new() {
        Ok(w) => match w.fd() {
            Ok(fd) => {
                let source = Generic::new(fd, Interest::READ, Mode::Level);
                let added = handle.insert_source(source, |_, _, app: &mut App| {
                    if app.watch.as_mut().is_some_and(Watch::read) {
                        app.settle();
                    }
                    Ok(PostAction::Continue)
                });
                added.ok().map(|_| w)
            }
            Err(e) => {
                log::warn!("cannot watch folders: {e}");
                None
            }
        },
        Err(e) => {
            log::warn!("cannot watch folders: {e}");
            None
        }
    };

    let surface = compositor.create_surface(&qh);
    let window = xdg.create_window(surface, WindowDecorations::RequestServer, &qh);
    window.set_title("Amber");
    window.set_app_id("jantar-amber");
    window.set_min_size(Some((360, 240)));
    let (viewport, fractional) = match (&viewporter, &fractions) {
        (Some(v), Some(f)) => (
            Some(v.get_viewport(window.wl_surface(), &qh, Ignore)),
            Some(f.get_fractional_scale(window.wl_surface(), &qh, FractionalScale)),
        ),
        _ => (None, None),
    };
    window.commit();

    let loaded = prefs.remember.then(crate::state::load).flatten();
    let split = loaded.as_ref().map_or(0.5, |s| s.split);
    let side_w = loaded.as_ref().and_then(|s| s.sidebar).unwrap_or(draw::SIDEBAR_W);
    let saved = loaded.filter(|_| !start.given);
    let (panels, tabs, tab, active) = match saved {
        Some(saved) => restore(saved, &prefs),
        None => (
            [
                open_panel(&start.dirs[0], start.trash[0], &prefs),
                open_panel(&start.dirs[1], start.trash[1], &prefs),
            ],
            [vec![placeholder()], vec![placeholder()]],
            [0, 0],
            0,
        ),
    };
    let config_watch = jantar_config::default_path()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .and_then(|dir| watch_config(&handle, &dir));
    let free = [free_space(&panels[0].dir), free_space(&panels[1].dir)];
    let tx = reports.clone();
    let thumbs = Thumbs::new(move |done| {
        let _ = tx.send(Report::Thumb(done));
    });
    let mut plugins = crate::plugins::Plugins::new(reports.clone(), Lang::detect());
    plugins.configure(&config);
    let mut app = App {
        registry: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        compositor,
        shm,
        qh: qh.clone(),
        handle,
        window,
        pool: None,
        size: (0, 0),
        scale120: 120,
        fractional,
        viewport,
        configured: false,
        waiting_frame: false,
        dirty: false,
        title: String::new(),
        look,
        lang: Lang::detect(),
        home: home(),
        text: Text::new(),
        icons: IconCache::new(),
        layout: Layout::new(0, 0, 1.0, 14.0, &[0, 1], false, 0.5, None),
        tabs,
        tab,
        panels,
        active,
        single: start.single || prefs.single,
        split,
        resizing: false,
        last_divider: None,
        side_w,
        side_resizing: false,
        last_side_edge: None,
        widening: None,
        last_edge: None,
        enter_serial: 0,
        shape: Shape::Default,
        path_edit: None,
        recent: if prefs.remember {
            crate::state::load_recent()
        } else {
            Vec::new()
        },
        crumb: None,
        free,
        dialog: None,
        job: None,
        reports,
        geo: Geometry::default(),
        menu: None,
        popup: None,
        viewer: None,
        view_clicks: None,
        pulling: false,
        filtering: false,
        to_size: Default::default(),
        sizing: None,
        sums: None,
        counting: None,
        search: String::new(),
        searching: None,
        quick: None,
        duplicates: None,
        comparing: None,
        connecting: None,
        loading: [None, None],
        connect_id: 0,
        loading_id: 0,
        server_addresses: HashMap::new(),
        last_server: String::new(),
        connect_window: false,
        last_search: None,
        keys: Keymap::new(&prefs.keys),
        thumbs,
        pictured: [false; 2],
        net: [None, None],
        watch,
        prefs,
        config_watch,
        places: Vec::new(),
        place_hover: None,
        info: None,
        tools,
        plugins,
        opening: None,
        after: None,
        taken: 0,
        refresh: None,
        keyboard: None,
        pointer: None,
        modifiers: Modifiers::default(),
        repeat_info: Some((Duration::from_millis(600), Duration::from_millis(40))),
        repeating: None,
        shapes: CursorShapeManager::bind(&globals, &qh).ok(),
        dnd: crate::dnd::Dnd::new(&globals, &qh),
        pressed: None,
        shape_device: None,
        pointer_at: (0.0, 0.0),
        last_click: None,
        last_choice: None,
        apps: Vec::new(),
        exit: false,
    };
    app.places = app.side_places();
    // Drives come and go: the sidebar looks again now and then.
    let watched = app
        .handle
        .insert_source(Timer::from_duration(PLACES_EVERY), |_, _, app| {
            app.refresh_places();
            TimeoutAction::ToDuration(PLACES_EVERY)
        });
    if let Err(e) = watched {
        log::warn!("cannot follow the drives: {e}");
    }
    // The xdg shell must live as long as its windows.
    let _xdg = xdg;
    while !app.exit {
        event_loop
            .dispatch(None, &mut app)
            .map_err(|e| format!("event loop: {e}"))?;
    }
    if let Some(job) = &app.job {
        job.stop();
    }
    let _ = std::fs::remove_dir_all(temp_dir(TEMP_VIEW, std::process::id()));
    if start_remember {
        let saved = app.prefs.remember.then(|| app.saved());
        crate::state::store(saved.as_ref());
    }
    Ok(())
}

/// Watch the folder of `jantar.toml` (the settings replace the file, so the file
/// itself cannot be watched).
fn watch_config(handle: &LoopHandle<'static, App>, dir: &Path) -> Option<Watch> {
    let mut w = Watch::new().ok()?;
    w.set(&[dir]);
    let source = Generic::new(w.fd().ok()?, Interest::READ, Mode::Level);
    let added = handle.insert_source(source, |_, _, app: &mut App| {
        if app.config_watch.as_mut().is_some_and(Watch::read) {
            app.reload_config();
        }
        Ok(PostAction::Continue)
    });
    if let Err(e) = added {
        log::warn!("cannot watch the settings: {e}");
        return None;
    }
    Some(w)
}

impl App {
    /// The tabs to remember: the folder of each.
    fn saved(&self) -> crate::state::Saved {
        let dirs = |side: usize| -> Vec<PathBuf> {
            (0..self.tabs[side].len())
                .map(|i| {
                    let p = if i == self.tab[side] {
                        &self.panels[side]
                    } else {
                        &self.tabs[side][i]
                    };
                    p.dir.clone()
                })
                .collect()
        };
        let usual = self.prefs.view == AmberView::Icons;
        crate::state::Saved {
            icons: [0, 1].map(|i| Some(self.panels[i].icons).filter(|on| *on != usual)),
            tabs: [dirs(0), dirs(1)],
            shown: self.tab,
            active: self.active,
            split: self.split,
            sidebar: Some(self.side_w).filter(|w| *w != draw::SIDEBAR_W),
        }
    }

    /// `jantar.toml` changed: the theme and `[amber]` apply at once; a file with an
    /// error changes nothing.
    fn reload_config(&mut self) {
        let Some(path) = jantar_config::default_path() else {
            return;
        };
        let config = match jantar_config::load(&path) {
            Ok(loaded) => loaded.config,
            Err(e) => {
                log::warn!("{e}");
                return;
            }
        };
        self.look = look_of(&config);
        self.plugins.configure(&config);
        self.places = self.side_places_with(&config.amber);
        if config.amber != self.prefs {
            log::debug!("[amber] changed: {:?}", config.amber);
        }
        let old = std::mem::replace(&mut self.prefs, config.amber);
        self.tools = archive::Tools::find(&self.prefs.archivers);
        let new = &self.prefs;
        if new.single != old.single {
            self.single = new.single;
            if self.single {
                self.active = 0;
                self.quick = None;
            }
        }
        if new.keys != old.keys {
            self.keys = Keymap::new(&new.keys);
        }
        if new.view != old.view {
            let icons = new.view == AmberView::Icons;
            for p in self.panels.iter_mut().chain(self.tabs.iter_mut().flatten()) {
                p.icons = icons;
            }
        }
        let hidden = new.hidden != old.hidden;
        let sort = (new.sort, new.sort_reverse) != (old.sort, old.sort_reverse);
        if hidden || sort {
            let (show, by) = (new.hidden, sort_of(new));
            for p in self.panels.iter_mut().chain(self.tabs.iter_mut().flatten()) {
                if hidden {
                    p.show_hidden = show;
                }
                if sort {
                    p.sort = by;
                    p.sort_column = None;
                    p.sort_values.clear();
                }
            }
            self.reload();
            self.follow_hidden();
        }
        self.redraw();
    }

    pub(crate) fn scale_factor(&self) -> f64 {
        if self.fractional.is_some() {
            f64::from(self.scale120) / 120.0
        } else {
            f64::from((self.scale120 / 120).max(1))
        }
    }

    /// Which panels show thumbnails, and those needed now. None of files on servers and
    /// network disks: each would be read whole.
    fn want_thumbs(&mut self) {
        self.pictured = [false; 2];
        if self.viewer.is_some() {
            return;
        }
        let mut wanted = Vec::new();
        for b in &self.layout.panels {
            let (i, Some(g)) = (b.index, b.grid) else {
                continue;
            };
            if self.layout.cover == Some(i) {
                continue;
            }
            let p = &self.panels[i];
            if !self.prefs.thumbnails || p.arc.is_some() || servers::root_of(&p.dir).is_some() {
                continue;
            }
            let net = match &self.net[i] {
                Some((dir, net)) if *dir == p.dir => *net,
                _ => {
                    let net = on_network(&p.dir);
                    self.net[i] = Some((p.dir.clone(), net));
                    net
                }
            };
            if net {
                continue;
            }
            self.pictured[i] = true;
            let shown = p.entries.iter().skip(p.top).take(b.rows * g.cols);
            wanted.extend(shown.filter(|e| !e.dir).map(|e| thumbs::Key {
                path: p.dir.join(&e.name),
                mtime: e.mtime,
                px: g.icon,
            }));
        }
        if self.pictured == [false; 2] {
            self.thumbs.clear();
        } else {
            self.thumbs.want(wanted);
        }
    }

    /// Ask the plugins for the columns of the files shown; icons have none. Files in
    /// an archive have no path of their own and get none. A panel sorted by a plugin's
    /// column asks for all its files (up to [`MAX_SORTED`]) and is sorted again as the
    /// answers come.
    fn ask_columns(&mut self) {
        if self.plugins.shown().is_empty() || self.viewer.is_some() {
            return;
        }
        let shown: Vec<(&Panel, usize)> = self
            .visible()
            .into_iter()
            .map(|i| (&self.panels[i], self.layout.rows_of(i)))
            .filter(|(p, _)| p.arc.is_none() && (!p.icons || p.sort.key == SortKey::Plugin))
            .collect();
        let files = shown.iter().flat_map(|&(p, rows)| {
            let (skip, take) = if p.sort.key == SortKey::Plugin {
                (0, sorted_limit(&p.dir))
            } else {
                (p.top, rows)
            };
            p.entries
                .iter()
                .skip(skip)
                .take(take)
                .filter(|e| !e.dir)
                .map(|e| (p.dir.join(&e.name), e.name.as_str(), e.size, e.mtime))
        });
        let icons = &self.icons;
        self.plugins
            .ask(files, |name| icons.mime_of(name).map(str::to_owned));
    }

    /// Panels sorted by a plugin's column: back to names when the column is no longer
    /// shown, else sorted by the texts answered so far.
    fn follow_plugin_sort(&mut self) {
        let plugins = &self.plugins;
        for p in self.panels.iter_mut().chain(self.tabs.iter_mut().flatten()) {
            if p.sort.key != SortKey::Plugin {
                continue;
            }
            let key = p.sort_column.clone().unwrap_or_default();
            if !plugins.shown().iter().any(|c| c.key == key) {
                log::debug!("column {key} no longer shown: sorted by name");
                if let Err(e) = p.set_sort(Sort::default()) {
                    log::info!("{e}");
                }
                continue;
            }
            if p.arc.is_some() {
                continue;
            }
            let limit = sorted_limit(&p.dir);
            let values = p
                .entries
                .iter()
                .filter(|e| !e.dir)
                .take(limit)
                .filter_map(|e| {
                    let text = plugins.cell(&p.dir.join(&e.name), e.mtime, &key)?;
                    Some((e.name.clone(), text.to_owned()))
                })
                .collect();
            p.sort_by_values(values);
        }
    }

    /// Sort `panel` by the plugin's column shown at `index`.
    fn sort_by_column(&mut self, panel: usize, index: usize) {
        let Some(key) = self.plugins.shown().get(index).map(|c| c.key.clone()) else {
            return;
        };
        self.panels[panel].sort_by_plugin(&key);
        self.follow_plugin_sort();
    }

    fn visible(&self) -> Vec<usize> {
        if self.single {
            vec![self.active]
        } else {
            vec![0, 1]
        }
    }

    fn panel(&mut self) -> &mut Panel {
        &mut self.panels[self.active]
    }

    /// Something changed: draw now, or at the next frame callback.
    pub(crate) fn redraw(&mut self) {
        self.dirty = true;
        if !self.waiting_frame {
            self.draw();
        }
    }

    fn draw(&mut self) {
        if !self.configured {
            return;
        }
        self.dirty = false;
        let (lw, lh) = self.size;
        let s = self.scale_factor();
        let (w, h) = (
            ((f64::from(lw) * s).round() as u32).max(1),
            ((f64::from(lh) * s).round() as u32).max(1),
        );
        let tabs_shown = self.visible().iter().any(|&i| self.tabs[i].len() > 1);
        self.layout = Layout::new(
            w,
            h,
            s as f32,
            self.look.font_px,
            &self.visible(),
            tabs_shown,
            self.split,
            self.prefs.sidebar.then_some(self.side_w),
        );
        if self.quick.is_some() && !self.single {
            self.layout.cover = Some(1 - self.active);
        }
        for i in self.visible() {
            if self.panels[i].icons {
                self.layout.set_grid(i, self.prefs.icon_size.get());
            }
        }
        self.follow_plugin_sort();
        for (i, p) in self.panels.iter_mut().enumerate() {
            let shown = self.layout.panels.iter().find(|b| b.index == i);
            p.cols = shown.and_then(|b| b.grid).map_or(1, |g| g.cols);
            p.keep_visible(self.layout.rows_of(i));
        }
        self.ask_columns();
        self.want_thumbs();
        if let Some(watch) = &mut self.watch {
            watch.set(&[&self.panels[0].dir, &self.panels[1].dir]);
        }
        let Some(mut pixmap) = Pixmap::new(w, h) else {
            return;
        };
        if let Some(viewer) = &mut self.viewer {
            viewer.draw(&mut pixmap, &mut self.text, &self.look, s as f32, self.lang);
            self.geo = Geometry::default();
        } else {
            self.draw_scene(&mut pixmap);
        }

        let title = match &self.viewer {
            Some(v) => format!("{} — Amber", v.path.display()),
            None => format!(
                "{} — Amber",
                draw::shown_path(&self.panels[self.active], self.lang, self.home.as_deref())
            ),
        };
        if title != self.title {
            self.window.set_title(&title);
            self.title = title;
        }
        self.present(&pixmap);
    }

    fn tab_labels(&self, side: usize) -> Vec<String> {
        (0..self.tabs[side].len())
            .map(|i| {
                let p = if i == self.tab[side] {
                    &self.panels[side]
                } else {
                    &self.tabs[side][i]
                };
                tab_label(p, self.lang)
            })
            .collect()
    }

    fn draw_scene(&mut self, pixmap: &mut Pixmap) {
        if self.layout.side.is_some() {
            self.follow_info();
        }
        self.follow_quick();
        let s = self.scale_factor() as f32;
        let quick = self.layout.cover_rect().and_then(|r| {
            let mut pm = Pixmap::new(r.w, r.h)?;
            pm.fill(tiny_skia::Color::from_rgba8(
                self.look.bg.r,
                self.look.bg.g,
                self.look.bg.b,
                255,
            ));
            if let Some(v) = self.quick.as_mut().and_then(|q| q.viewer.as_mut()) {
                v.draw(&mut pm, &mut self.text, &self.look, s, self.lang);
            }
            Some(pm)
        });
        let quick_on = quick.is_some();
        let tabs = [self.tab_labels(0), self.tab_labels(1)];
        let (panels, active, single, busy) = (&self.panels, self.active, self.single, self.job.is_some());
        let tab_count = self.tabs[active].len();
        let sidebar = self.prefs.sidebar;
        let state = |cmd| {
            if cmd == Cmd::Sidebar {
                return menu::State {
                    enabled: true,
                    checked: Some(sidebar),
                };
            }
            if cmd == Cmd::QuickView {
                return menu::State {
                    enabled: true,
                    checked: Some(quick_on),
                };
            }
            state_of(panels, active, single, busy, tab_count, cmd)
        };
        let scene = Scene {
            panels: [&self.panels[0], &self.panels[1]],
            quick: quick.as_ref(),
            active: self.active,
            free: self.free,
            dialog: self.dialog.as_ref(),
            job: self.job.as_ref(),
            lang: self.lang,
            home: self.home.as_deref(),
            menu: self.menu,
            state: &state,
            search: (!self.search.is_empty()).then_some(self.search.as_str()),
            filtering: self.filtering,
            tabs,
            tab: self.tab,
            popup: self.popup.as_ref(),
            drop: self.drop_target(),
            path_edit: self.path_edit.as_ref(),
            crumb: self.crumb.as_ref().map(|(side, p)| (*side, p.as_path())),
            plugins: &self.plugins,
            size_column: self.prefs.size_column,
            date_column: self.prefs.date_column,
            widths: &self.prefs.widths,
            places: &self.places,
            place_hover: self.place_hover,
            split: self.resizing.then_some(self.split),
            info: self.info.as_ref(),
            keys: &self.keys,
            thumbs: self.pictured.map(|on| on.then_some(&self.thumbs)),
        };
        self.geo = draw::draw(
            pixmap,
            &mut self.text,
            &mut self.icons,
            &self.look,
            &self.layout,
            &scene,
        );
    }

    /// Put `pixmap` on the window.
    fn present(&mut self, pixmap: &Pixmap) {
        let (lw, lh) = self.size;
        let (w, h) = (pixmap.width(), pixmap.height());
        let len = (w * h * 4) as usize;
        let pool = match &mut self.pool {
            Some(pool) => pool,
            None => match SlotPool::new(len * 2, &self.shm) {
                Ok(pool) => self.pool.insert(pool),
                Err(e) => {
                    log::error!("cannot create shm pool: {e}");
                    return;
                }
            },
        };
        let (buffer, canvas) =
            match pool.create_buffer(w as i32, h as i32, w as i32 * 4, wl_shm::Format::Abgr8888) {
                Ok(b) => b,
                Err(e) => {
                    log::error!("cannot create shm buffer {w}x{h}: {e}");
                    return;
                }
            };
        let Some(canvas) = canvas.get_mut(..len) else {
            return;
        };
        // tiny-skia's premultiplied RGBA is ABGR8888 in little-endian words.
        canvas.copy_from_slice(pixmap.data());
        let surface = self.window.wl_surface();
        match &self.viewport {
            Some(viewport) => viewport.set_destination(lw as i32, lh as i32),
            None => surface.set_buffer_scale((self.scale120 / 120).max(1) as i32),
        }
        surface.damage_buffer(0, 0, w as i32, h as i32);
        surface.frame(&self.qh, FrameCallbackData(surface.clone()));
        if let Err(e) = buffer.attach_to(surface) {
            log::error!("cannot attach buffer: {e}");
            return;
        }
        surface.commit();
        self.waiting_frame = true;
    }

    /// Put the label of a drag of `count` files, held by `entry`, on its `surface`.
    pub(crate) fn draw_drag_label(&mut self, surface: &WlSurface, panel: usize, entry: &Entry, count: usize) {
        // Whole scales only: the compositor makes it smaller on a fractional one.
        let scale = self.scale_factor().ceil().max(1.0);
        let label = draw::drag_label(
            &mut self.text,
            &mut self.icons,
            &self.look,
            scale as f32,
            (&self.panels[panel].dir, entry),
            count,
        );
        let (Some(label), Some(pool)) = (label, &mut self.pool) else {
            return;
        };
        // A buffer's size is a multiple of its scale.
        let whole = |v: u32| v.next_multiple_of(scale as u32);
        let (w, h) = (whole(label.width()), whole(label.height()));
        let (buffer, canvas) =
            match pool.create_buffer(w as i32, h as i32, w as i32 * 4, wl_shm::Format::Abgr8888) {
                Ok(b) => b,
                Err(e) => {
                    log::error!("cannot create shm buffer {w}x{h}: {e}");
                    return;
                }
            };
        canvas.fill(0);
        let rows = canvas.chunks_exact_mut(w as usize * 4);
        for (to, from) in rows.zip(label.data().chunks_exact(label.width() as usize * 4)) {
            to[..from.len()].copy_from_slice(from);
        }
        surface.set_buffer_scale(scale as i32);
        surface.damage_buffer(0, 0, w as i32, h as i32);
        if let Err(e) = buffer.attach_to(surface) {
            log::error!("cannot attach buffer: {e}");
            return;
        }
        surface.commit();
    }

    fn set_scale(&mut self, scale120: u32) {
        if scale120 != self.scale120 && scale120 > 0 {
            self.scale120 = scale120;
            self.redraw();
        }
    }

    fn show_error(&mut self, prompt: String, lines: Vec<String>) {
        let mut d = Dialog::message(prompt, lines);
        d.icon = Some("dialog-warning");
        self.dialog = Some(d);
    }

    /// Something changed in a shown folder: read the panels again once it settles.
    fn settle(&mut self) {
        if self.refresh.is_some() {
            return;
        }
        let token = self
            .handle
            .insert_source(Timer::from_duration(SETTLE), |_, _, app| {
                app.refresh = None;
                app.reload();
                app.redraw();
                TimeoutAction::Drop
            });
        self.refresh = token.ok();
    }

    fn go(&mut self, dir: &Path) {
        if servers::root_of(dir).is_some() {
            self.load(self.active, dir.to_path_buf(), Then::Go(None));
            return;
        }
        match self.panel().go(dir, None) {
            Ok(()) => self.free[self.active] = free_space(dir),
            Err(e) => self.show_error(format!("{}: {e}", dir.display()), Vec::new()),
        }
    }

    fn sort(&mut self, panel: usize, key: SortKey) {
        let sort = self.panels[panel].sort.by(key);
        if let Err(e) = self.panels[panel].set_sort(sort) {
            log::info!("{e}");
        }
    }

    /// Names (for a question) of `items`.
    fn names(items: &[PathBuf]) -> Vec<String> {
        items
            .iter()
            .filter_map(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .collect()
    }

    fn ask(&mut self, prompt: String, action: Action, lines: Vec<String>) {
        let lang = self.lang;
        let mut d = Dialog::ask(prompt, action, tr(lang, Msg::Ok), tr(lang, Msg::Cancel));
        d.lines = lines;
        d.icon = Some("dialog-question");
        self.dialog = Some(d);
    }

    fn about(&mut self) {
        let lang = self.lang;
        let mut d = Dialog::message(
            "Amber".into(),
            vec![
                tr(lang, Msg::AboutText).into(),
                String::new(),
                format!("{}\t{}", tr(lang, Msg::Version), env!("CARGO_PKG_VERSION")),
                format!("{}\tPiotr Skwarna", tr(lang, Msg::Author)),
                format!("{}\tGPL-3.0-or-later", tr(lang, Msg::License)),
                format!("www\t{HOMEPAGE}"),
            ],
        );
        d.action = Action::About;
        d.icon = Some("jantar-amber");
        d.buttons = vec![
            (tr(lang, Msg::Homepage).into(), Press::Accept),
            (tr(lang, Msg::Close).into(), Press::Cancel),
        ];
        d.focus = 1;
        self.dialog = Some(d);
    }

    fn keys_help(&mut self) {
        let lang = self.lang;
        let mut lines = vec![
            format!("Tab\t{}", tr(lang, Msg::OtherPanel)),
            format!("a…z\t{}", tr(lang, Msg::QuickSearch)),
            format!("{}\t{}", self.keys.all_shown(Cmd::Menu), tr(lang, Msg::Menu)),
            tr(lang, Msg::HelpPath).into(),
            tr(lang, Msg::HelpCrumb).into(),
            tr(lang, Msg::HelpDivider).into(),
        ];
        // Pairs share a line, so the whole list fits.
        let pair = |a: Cmd, b: Cmd| -> Option<(Cmd, Cmd)> {
            [
                (Cmd::MarkAll, Cmd::UnmarkAll),
                (Cmd::MarkMask, Cmd::UnmarkMask),
                (Cmd::Back, Cmd::Forward),
                (Cmd::View, Cmd::Edit),
                (Cmd::NewFolder, Cmd::NewFile),
                (Cmd::ClipCopy, Cmd::ClipCut),
                (Cmd::NewTab, Cmd::CloseTab),
                (Cmd::ListView, Cmd::Icons),
                (Cmd::Hidden, Cmd::Panels),
            ]
            .into_iter()
            .find(|&(x, y)| x == a && y == b)
        };
        for (_, items) in &MENUS[..MENUS.len() - 1] {
            let items: Vec<_> = items
                .iter()
                .flatten()
                .map(|it| (it, self.keys.shown(it.cmd)))
                .filter(|(_, key)| !key.is_empty())
                .collect();
            let mut i = 0;
            while i < items.len() {
                let (it, key) = &items[i];
                match items
                    .get(i + 1)
                    .filter(|(next, _)| pair(it.cmd, next.cmd).is_some())
                {
                    Some((next, next_key)) => {
                        lines.push(format!(
                            "{key} / {next_key}\t{} / {}",
                            tr(lang, it.msg),
                            tr(lang, next.msg)
                        ));
                        i += 2;
                    }
                    None => {
                        lines.push(format!("{key}\t{}", tr(lang, it.msg)));
                        i += 1;
                    }
                }
            }
        }
        let mut d = Dialog::message(tr(lang, Msg::KeysHelp).into(), lines);
        d.wide = true;
        d.buttons = vec![(tr(lang, Msg::Close).into(), Press::Cancel)];
        self.dialog = Some(d);
    }

    /// A name is taken while copying or moving: ask what to do.
    /// "Exists: replace?" `metas` (size, time) stand for a side not on the disk (an
    /// entry of an archive).
    fn conflict(&mut self, source: &Path, target: &Path, metas: (Meta, Meta)) {
        let lang = self.lang;
        let about = |p: &Path, given: Option<(u64, i64)>| {
            if let Some((size, mtime)) = given {
                return format!("{} · {}", tr::size(lang, size), draw::date(mtime));
            }
            let Ok(meta) = std::fs::symlink_metadata(p) else {
                return String::new();
            };
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);
            if meta.is_dir() {
                draw::date(mtime)
            } else {
                format!("{} · {}", tr::size(lang, meta.len()), draw::date(mtime))
            }
        };
        let name = target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut d = Dialog::message(
            format!("{} {name}", tr(lang, Msg::Exists)),
            vec![
                format!("{}\t{}", tr(lang, Msg::ConflictNew), about(source, metas.0)),
                format!("{}\t{}", tr(lang, Msg::ConflictOld), about(target, metas.1)),
            ],
        );
        d.action = Action::Conflict;
        d.icon = Some("dialog-question");
        d.buttons = vec![
            (tr(lang, Msg::Replace).into(), Press::Choice(0)),
            (tr(lang, Msg::Skip).into(), Press::Choice(1)),
            (tr(lang, Msg::KeepBoth).into(), Press::Choice(2)),
            (tr(lang, Msg::Cancel).into(), Press::Choice(3)),
        ];
        d.focus = 1;
        d.check = Some((tr(lang, Msg::ForAll).into(), false));
        self.dialog = Some(d);
    }

    /// What a key or a click did to the dialog.
    fn outcome(&mut self, outcome: Outcome) {
        if outcome == Outcome::Open {
            return;
        }
        let Some(d) = self.dialog.take() else {
            return;
        };
        if matches!(d.action, Action::Properties(_)) {
            self.stop_counting();
        }
        if matches!(d.action, Action::Checksums(_)) {
            if let Some(s) = self.sums.take() {
                s.stop.store(true, Ordering::Relaxed);
                if let (Outcome::Choice(0), Some(Ok(sums))) = (&outcome, &s.done) {
                    self.clip_put_text(sums.all[crate::sums::SHA256].clone());
                }
            }
            return;
        }
        if d.action == Action::Searching {
            self.finish_search(true);
            return;
        }
        if d.action == Action::Duplicates {
            if let Some((stop, ..)) = self.duplicates.take() {
                stop.store(true, Ordering::Relaxed);
            }
            return;
        }
        if matches!(d.action, Action::Comparing | Action::ComparingFiles) {
            if let Some(stop) = self.comparing.take() {
                stop.store(true, Ordering::Relaxed);
            }
            return;
        }
        if d.action == Action::Connect {
            self.connect_window =
                matches!(outcome, Outcome::Accept(_)) && d.check.as_ref().is_some_and(|c| c.1);
        }
        if d.action == Action::Quit {
            if matches!(outcome, Outcome::Accept(_)) {
                self.quit_answered(d.check.as_ref().is_some_and(|c| c.1));
            }
            return;
        }
        if d.action == Action::Connecting {
            if let Some(c) = self.connecting.take() {
                c.stop.store(true, Ordering::Relaxed);
            }
            return;
        }
        if d.action == Action::ServerReply {
            self.server_reply(outcome);
            return;
        }
        if d.action == Action::Loading {
            for l in self.loading.iter_mut().filter_map(Option::take) {
                l.stop.store(true, Ordering::Relaxed);
            }
            return;
        }
        if let Action::Gone { root, address } = &d.action {
            match outcome {
                Outcome::Choice(0) => self.reconnect(root.clone(), address.clone()),
                Outcome::Choice(1) => self.disconnect_root(root.clone(), None),
                _ => {}
            }
            return;
        }
        if d.action == Action::Opening {
            if let Some((stop, _)) = self.opening.take() {
                stop.store(true, Ordering::Relaxed);
            }
            return;
        }
        let all = d.check.as_ref().is_some_and(|c| c.1);
        if matches!(d.action, Action::Shortcuts { .. }) {
            // A double click on a line: its new key is waited for.
            if matches!(outcome, Outcome::Accept(_)) {
                self.dialog = Some(d);
                self.wait_shortcut(true);
            }
            return;
        }
        if d.action == Action::Search {
            if let (Outcome::Accept(_), Some(form)) = (&outcome, &d.form) {
                let side = self.active;
                let (root, hidden) = (self.panels[side].dir.clone(), self.panels[side].show_hidden);
                match search_of(self.lang, form, root, hidden) {
                    Ok((search, what)) => {
                        self.last_search = Some(form.rows.clone());
                        self.start_search(search, what);
                    }
                    // Typed wrong: the dialog stays, its line says what.
                    Err(_) => self.dialog = Some(d),
                }
            }
            return;
        }
        if let (Action::Split(file, size), Outcome::Accept(_), Some(form)) = (&d.action, &outcome, &d.form) {
            let part = query::size(form.text(0)).filter(|p| crate::split::count(*size, *p).is_some());
            let (file, dir) = (file.clone(), self.resolve(form.text(1)));
            match part {
                // Typed wrong: the dialog stays, its line says what.
                None => self.dialog = Some(d),
                Some(part) => self.split(file, dir, part),
            }
            return;
        }
        if let (Action::MultiRename(items), Outcome::Accept(_)) = (&d.action, &outcome) {
            let (moves, problem) = rename::plan(items, &rule_of(d.form.as_ref()));
            if problem.is_some() {
                self.dialog = Some(d);
            } else {
                self.rename_many(&moves);
            }
            return;
        }
        if let (Action::OpenWith { path, mime }, Outcome::Accept(line)) = (&d.action, &outcome) {
            let picked = d.choices.as_ref().and_then(Choices::picked).map(|c| c.id.clone());
            if picked.is_none() && line.trim().is_empty() {
                self.dialog = Some(d);
                return;
            }
            let (path, mime, line) = (path.clone(), mime.clone(), line.clone());
            self.run_open_with(&path, &mime, picked.as_deref(), &line, all);
            return;
        }
        if let (Action::Perms(items), Outcome::Accept(line)) = (&d.action, &outcome) {
            // Typed wrong: the dialog stays, its preview says so.
            match perms::Change::parse(line) {
                Some(how) => self.set_perms(items.clone(), &how, all),
                None => self.dialog = Some(d),
            }
            return;
        }
        match (d.action, outcome) {
            (Action::Conflict, outcome) => {
                let answer = match outcome {
                    Outcome::Choice(0) => Answer::Replace,
                    Outcome::Choice(1) => Answer::Skip,
                    Outcome::Choice(2) => Answer::Rename,
                    _ => Answer::Cancel,
                };
                if let Some(job) = &self.job {
                    job.answer(answer, all);
                }
            }
            (Action::About, Outcome::Accept(_)) => open_uri(HOMEPAGE),
            (Action::Properties(path), Outcome::Choice(0)) => self.open_with(path),
            (action, Outcome::Accept(line)) => self.accept(action, line),
            _ => {}
        }
    }

    /// Enter on the cursor of the active panel.
    fn enter(&mut self) {
        // A server's folder is read in a thread.
        let p = &self.panels[self.active];
        if p.arc.is_none()
            && let Some(e) = p.current().filter(|e| e.dir)
        {
            if e.is_parent() {
                self.up();
                return;
            }
            let path = p.dir.join(&e.name);
            if servers::root_of(&path).is_some() {
                self.load(self.active, path, Then::Go(None));
                return;
            }
        }
        match self.panel().activate() {
            Ok(Activate::Entered) => self.free[self.active] = free_space(&self.panels[self.active].dir),
            Ok(Activate::File(path)) => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
                match name.as_deref().and_then(archive::format_of) {
                    Some(format) => self.read_archive(self.active, path, format, Some(String::new())),
                    None => open(&path),
                }
            }
            Ok(Activate::ArcFile(inner)) => self.take_out(inner, false),
            Ok(Activate::Nothing) => {}
            Err(e) => self.show_error(e.to_string(), Vec::new()),
        }
    }

    fn up(&mut self) {
        let p = &self.panels[self.active];
        if p.arc.is_none()
            && p.found.is_none()
            && let Some(parent) = p.dir.parent().filter(|d| servers::root_of(d).is_some())
        {
            let left = p.dir.file_name().map(|n| n.to_string_lossy().into_owned());
            self.load(self.active, parent.to_path_buf(), Then::Go(left));
            return;
        }
        match self.panel().up() {
            Ok(_) => self.free[self.active] = free_space(&self.panels[self.active].dir),
            Err(e) => self.show_error(e.to_string(), Vec::new()),
        }
    }

    fn reload(&mut self) {
        for i in 0..2 {
            if let Some(arc) = &self.panels[i].arc {
                let (file, format, stamp) = (arc.file.clone(), arc.format, arc.stamp);
                if !file.is_file() {
                    // The archive went away: its folder.
                    let dir = self.panels[i].dir.clone();
                    let _ = self.panels[i].cd(&dir, None);
                } else if panel::stamp(&file) != stamp {
                    self.read_archive(i, file, format, None);
                }
            }
            if self.panels[i].arc.is_none()
                && self.panels[i].found.is_none()
                && servers::root_of(&self.panels[i].dir).is_some()
            {
                // A server's: read in a thread, unless being read already.
                if self.loading[i].is_none() {
                    let dir = self.panels[i].dir.clone();
                    self.load(i, dir, Then::Reload);
                }
                self.free[i] = None;
                continue;
            }
            if let Err(e) = self.panels[i].reload() {
                // The folder went away: up to the first that is still there.
                log::info!("{}: {e}", self.panels[i].dir.display());
                let mut dir = self.panels[i].dir.clone();
                while !dir.is_dir() && dir.pop() {}
                let _ = self.panels[i].cd(&dir, None);
            }
            self.free[i] = free_space(&self.panels[i].dir);
        }
    }

    fn cmd(&mut self, cmd: Cmd) {
        self.menu = None;
        self.search.clear();
        self.filtering = false;
        self.popup = None;
        let tab_count = self.tabs[self.active].len();
        if !state_of(
            &self.panels,
            self.active,
            self.single,
            self.job.is_some(),
            tab_count,
            cmd,
        )
        .enabled
        {
            return;
        }
        let lang = self.lang;
        let a = self.active;
        match cmd {
            Cmd::Open => self.enter(),
            Cmd::OpenWith => {
                if let Some(path) = self.current_path().filter(|p| !p.is_dir()) {
                    self.open_with(path);
                }
            }
            Cmd::Perms => self.perms_dialog(),
            Cmd::WriteImage => {
                if let Some(path) = self.current_path().filter(|p| is_disk_image(p)) {
                    write_image(&path);
                }
            }
            Cmd::MultiRename => {
                let items = self.panels[a].targets();
                let n = items.len().to_string();
                let case = rename::Case::ALL.map(|c| tr(lang, case_name(c)).to_string());
                let d = Dialog::form(
                    tr(lang, Msg::MultiRenameAsk).replace("{n}", &n),
                    vec![
                        Row::line(tr(lang, Msg::FormMask), "[N].[E]"),
                        Row::line(tr(lang, Msg::FormFind), ""),
                        Row::line(tr(lang, Msg::FormReplace), ""),
                        Row::tick(tr(lang, Msg::FormRegex), false),
                        Row::Pick {
                            label: tr(lang, Msg::FormCase).into(),
                            options: case.into(),
                            at: 0,
                        },
                    ],
                    Action::MultiRename(items),
                    tr(lang, Msg::Rename),
                    tr(lang, Msg::Cancel),
                );
                self.dialog = Some(d);
                self.dialog_typed();
            }
            Cmd::Rename => {
                let Some(entry) = self.panels[a].current() else {
                    return;
                };
                let name = entry.name.clone();
                let path = self.panels[a].dir.join(&name);
                self.dialog = Some(Dialog::input(
                    tr(lang, Msg::RenameAsk).into(),
                    name,
                    Action::Rename(path),
                ));
            }
            Cmd::Copy if self.panels[a].arc.is_some() => self.extract_dialog(),
            Cmd::Copy if self.panels[1 - a].arc.is_some() => self.zip_add_dialog(),
            Cmd::Move if self.panels[a].arc.is_some() => {
                self.show_error(tr(lang, Msg::NoMoveOut).into(), Vec::new());
            }
            Cmd::Pack => self.pack_dialog(),
            Cmd::Unpack => self.unpack_dialog(),
            Cmd::Copy | Cmd::Move => {
                let items = self.panels[a].targets();
                let dest = self.panels[1 - a].dir.display().to_string();
                let n = items.len().to_string();
                let (msg, action) = if cmd == Cmd::Copy {
                    (Msg::CopyTo, Action::Copy(items))
                } else {
                    (Msg::MoveTo, Action::Move(items))
                };
                self.dialog = Some(Dialog::input(tr(lang, msg).replace("{n}", &n), dest, action));
            }
            Cmd::NewFolder => {
                self.dialog = Some(Dialog::input(
                    tr(lang, Msg::NewFolderAsk).into(),
                    String::new(),
                    Action::NewFolder,
                ));
            }
            Cmd::NewFile => {
                self.dialog = Some(Dialog::input(
                    tr(lang, Msg::NewFileAsk).into(),
                    String::new(),
                    Action::NewFile,
                ));
            }
            Cmd::Terminal => {
                let dir = self.panels[a].dir.clone();
                if !open_terminal(&dir) {
                    self.show_error(tr(lang, Msg::NoTerminal).into(), Vec::new());
                }
            }
            Cmd::Checksums => {
                if let Some(path) = self.current_path() {
                    self.checksums(path);
                }
            }
            Cmd::FolderSizes => {
                let dirs = self.panels[a].dirs_to_count(true);
                self.count_dirs(dirs);
            }
            Cmd::Filter => self.filtering = true,
            Cmd::Trash if self.panels[a].arc.is_some() => {
                let panel = &self.panels[a];
                let remove = panel.arc_targets();
                let name = panel
                    .arc
                    .as_ref()
                    .map(|arc| file_name(&arc.file))
                    .unwrap_or_default();
                let prompt = tr(lang, Msg::ArcDeleteAsk)
                    .replace("{n}", &remove.len().to_string())
                    .replace("{name}", &name);
                let names = remove
                    .iter()
                    .map(|r| r.rsplit('/').next().unwrap_or(r).to_string())
                    .collect();
                self.ask(prompt, Action::ArcDelete(remove), names);
            }
            Cmd::Trash if self.panels[a].in_trash() => self.cmd(Cmd::Delete),
            Cmd::Trash
                if self.panels[a]
                    .targets()
                    .iter()
                    .any(|i| servers::root_of(i).is_some()) =>
            {
                // A server has no Trash: deleted there for good, after asking.
                let items = self.panels[a].targets();
                let names = Self::names(&items);
                self.ask(
                    tr(lang, Msg::DeleteOnServerAsk).into(),
                    Action::Delete(items),
                    names,
                );
            }
            Cmd::Trash => {
                let items = self.panels[a].targets();
                let prompt = tr(lang, Msg::TrashAsk).replace("{n}", &items.len().to_string());
                if self.prefs.confirm_trash {
                    let names = Self::names(&items);
                    self.ask(prompt, Action::Trash(items), names);
                } else {
                    self.start_job(Kind::Trash, items, None);
                }
            }
            Cmd::Delete => {
                let items = self.panels[a].targets();
                let names = Self::names(&items);
                self.ask(tr(lang, Msg::DeleteAsk).into(), Action::Delete(items), names);
            }
            Cmd::EmptyTrash => self.ask(tr(lang, Msg::EmptyAsk).into(), Action::EmptyTrash, Vec::new()),
            Cmd::Restore => {
                let mut errors = Vec::new();
                for item in self.panels[a].targets() {
                    let name = item.file_name().map(|n| n.to_string_lossy().into_owned());
                    if let Some(name) = name
                        && let Err(e) = jantar_xdg::trash::restore(&name)
                    {
                        errors.push(format!("{name}: {e}"));
                    }
                }
                self.panels[a].marked.clear();
                self.reload();
                if !errors.is_empty() {
                    self.show_error(tr(lang, Msg::Failed).into(), errors);
                }
            }
            Cmd::MarkToggle => {
                self.panel().toggle_mark();
                self.panel().move_by(1);
            }
            Cmd::MarkAll | Cmd::UnmarkAll | Cmd::InvertMarks => {
                let panel = self.panel();
                let names = panel
                    .entries
                    .iter()
                    .filter(|e| !e.is_parent())
                    .map(|e| e.name.clone());
                panel.marked = match cmd {
                    Cmd::MarkAll => names.collect(),
                    Cmd::InvertMarks => names.filter(|n| !panel.marked.contains(n)).collect(),
                    _ => Default::default(),
                };
            }
            Cmd::Goto => self.edit_path(a, true),
            Cmd::Back | Cmd::Forward => {
                if self.panel().history(cmd == Cmd::Forward) {
                    self.free[a] = free_space(&self.panels[a].dir);
                }
            }
            Cmd::Home => {
                if let Some(home) = self.home.clone() {
                    self.go(&home);
                }
            }
            Cmd::Reload => {
                self.panels.iter_mut().for_each(Panel::forget_sizes);
                self.reload();
                if self.panels[a].flat {
                    self.all_files(a);
                }
            }
            Cmd::Swap => {
                self.panels.swap(0, 1);
                self.free.swap(0, 1);
                self.tabs.swap(0, 1);
                self.tab.swap(0, 1);
            }
            Cmd::View => self.view(),
            Cmd::Edit => {
                if let Some(path) = self.current_path() {
                    edit(&path, self.lang);
                }
            }
            Cmd::Properties => {
                if let Some(path) = self.current_path() {
                    self.properties(path);
                }
            }
            Cmd::MarkMask | Cmd::UnmarkMask => {
                let on = cmd == Cmd::MarkMask;
                let msg = if on { Msg::MaskAsk } else { Msg::UnmaskAsk };
                self.dialog = Some(Dialog::input(tr(lang, msg).into(), "*".into(), Action::Mask(on)));
            }
            Cmd::Favourites => self.favourites_menu(a),
            Cmd::AddFavourite => self.set_favourite(true),
            Cmd::RemoveFavourite => self.set_favourite(false),
            Cmd::Search => {
                let shown = draw::shown_path(&self.panels[a], lang, self.home.as_deref());
                let rows = self.last_search.clone().unwrap_or_else(|| search_rows(lang));
                let mut d = Dialog::form(
                    tr(lang, Msg::SearchAsk).replace("{dir}", &shown),
                    rows,
                    Action::Search,
                    tr(lang, Msg::Search).trim_end_matches('…'),
                    tr(lang, Msg::Cancel),
                );
                d.icon = Some("system-search");
                self.dialog = Some(d);
                self.dialog_typed();
            }
            Cmd::CompareFiles => self.compare_files(),
            Cmd::Compare => {
                // By all the names, not only those a filter shows.
                self.panels.iter_mut().for_each(|p| p.set_filter(""));
                let left = self.panels[0].differing(&self.panels[1]);
                let right = self.panels[1].differing(&self.panels[0]);
                self.panels[0].marked = left;
                self.panels[1].marked = right;
            }
            Cmd::Sync => self.start_sync(),
            // Again: back to the folder.
            Cmd::AllFiles if self.panels[a].flat => self.up(),
            Cmd::AllFiles => self.all_files(a),
            Cmd::Duplicates => self.find_duplicates(),
            // The active panel's: the session takes Alt+F2 (run a command), so with the left
            // one's here, as in Total Commander, the right panel would be left without.
            Cmd::Places => self.places(a),
            Cmd::PlacesRight => self.places(if self.single { a } else { 1 }),
            Cmd::Up => self.up(),
            Cmd::ContextMenu => {
                let at = self.under_cursor(a);
                let cursor = self.panels[a].cursor;
                self.context_menu(at, a, Some(cursor));
            }
            Cmd::ListView | Cmd::Icons => {
                // The icons' key goes back to the list too.
                let icons = cmd == Cmd::Icons && !self.panels[a].icons;
                self.panels[a].icons = icons;
                log::info!("panel {a}: icons {icons}");
            }
            Cmd::Shortcuts => self.shortcuts_dialog(),
            Cmd::Connect => self.connect_dialog(),
            Cmd::Disconnect => self.disconnect(),
            Cmd::NewTab => self.new_tab(a),
            Cmd::CloseTab => self.close_tab(a),
            Cmd::NextTab => {
                let n = self.tabs[a].len();
                self.switch_tab(a, (self.tab[a] + 1) % n);
            }
            Cmd::PrevTab => {
                let n = self.tabs[a].len();
                self.switch_tab(a, (self.tab[a] + n - 1) % n);
            }
            Cmd::SortName => self.sort(a, SortKey::Name),
            Cmd::SortExt => self.sort(a, SortKey::Ext),
            Cmd::SortDate => self.sort(a, SortKey::Date),
            Cmd::SortSize => self.sort(a, SortKey::Size),
            Cmd::Hidden => {
                let show = !self.panels[0].show_hidden;
                for p in &mut self.panels {
                    p.show_hidden = show;
                }
                self.reload();
                self.follow_hidden();
            }
            Cmd::Panels => {
                self.single = !self.single;
                if self.single {
                    self.quick = None;
                }
            }
            Cmd::QuickView => self.toggle_quick(),
            Cmd::Split => self.split_dialog(),
            Cmd::Join => self.join_dialog(),
            Cmd::Sidebar => self.toggle_sidebar(),
            Cmd::Menu => {
                let (panels, single, busy) = (&self.panels, self.single, self.job.is_some());
                self.menu = Some(menu::Open::new(0, true, |c| {
                    state_of(panels, a, single, busy, tab_count, c).enabled
                }));
            }
            Cmd::Keys => self.keys_help(),
            Cmd::Columns => self.columns_dialog(),
            Cmd::About => self.about(),
            Cmd::Settings => spawn_detached("jantar-settings", &["--page", "amber"]),
            Cmd::ClipCopy | Cmd::ClipCut => {
                let items = self.panels[a].targets();
                self.clip_put(items, cmd == Cmd::ClipCut);
            }
            Cmd::Paste => {
                let dir = self.panels[a].dir.clone();
                self.clip_paste(dir);
            }
            Cmd::Quit => self.quit(),
        }
    }

    /// A dialog was accepted with the typed `line`.
    fn accept(&mut self, action: Action, line: String) {
        let dir = self.panels[self.active].dir.clone();
        match action {
            Action::Columns(list) => self.save_columns(&list),
            Action::Connect => self.connect(&line),
            Action::NewFolder | Action::NewFile => {
                let made = jantar_xdg::files::valid_name(&line)
                    .map(str::to_string)
                    .and_then(|name| {
                        let path = dir.join(&name);
                        if action == Action::NewFile {
                            std::fs::File::create_new(path)?;
                        } else {
                            std::fs::create_dir(path)?;
                        }
                        Ok(name)
                    });
                match made {
                    Ok(name) => {
                        let panel = self.panel();
                        let _ = panel.reload();
                        if let Some(i) = panel.entries.iter().position(|e| e.name == name) {
                            panel.set_cursor(i);
                        }
                    }
                    Err(e) => self.show_error(e.to_string(), Vec::new()),
                }
            }
            Action::Join(parts) if !line.trim().is_empty() => {
                let to = self.resolve(&line);
                let wrong = tr(self.lang, Msg::BadCrc).to_string();
                self.run_archive(Kind::Join, 1, move |w, _| {
                    crate::split::join(w, parts, &to, &wrong);
                });
            }
            Action::Join(_) => {}
            Action::Copy(_) | Action::Move(_) | Action::Pack(_) | Action::Extract { .. }
                if line.trim().is_empty() => {}
            Action::Extract { file, format, pick } => {
                let dest = self.resolve(&line);
                if let Err(e) = std::fs::create_dir_all(&dest) {
                    self.show_error(format!("{}: {e}", dest.display()), Vec::new());
                    return;
                }
                let n = pick.wanted.len().max(1);
                self.run_archive(Kind::Extract, n, move |w, tools| {
                    archive::extract(w, &file, format, tools, &pick, &dest);
                });
            }
            Action::Pack(items) => self.pack(items, &line),
            Action::ZipAdd(items) => {
                let Some(arc) = &self.panels[1 - self.active].arc else {
                    return;
                };
                let (file, base) = (arc.file.clone(), arc.inner.clone());
                self.run_archive(Kind::Update, items.len(), move |w, _| {
                    archive::zip_update(w, &file, &[], &items, &base);
                });
            }
            Action::ArcDelete(remove) => {
                let Some(arc) = &self.panels[self.active].arc else {
                    return;
                };
                let (file, base) = (arc.file.clone(), arc.inner.clone());
                self.run_archive(Kind::Update, remove.len(), move |w, _| {
                    archive::zip_update(w, &file, &remove, &[], &base);
                });
            }
            Action::Copy(items) => self.start_job(Kind::Copy, items, Some(self.resolve(&line))),
            Action::Move(items) => self.start_job(Kind::Move, items, Some(self.resolve(&line))),
            Action::Trash(items) => self.start_job(Kind::Trash, items, None),
            Action::Delete(items) => self.start_job(Kind::Delete, items, None),
            Action::EmptyTrash => {
                let items = jantar_xdg::trash::files_dir()
                    .and_then(|d| std::fs::read_dir(d).ok())
                    .map(|rd| rd.flatten().map(|e| e.path()).collect())
                    .unwrap_or_default();
                self.start_job(Kind::Delete, items, None);
            }
            Action::Rename(path) => match jantar_xdg::files::rename(&path, &line) {
                Ok(new) => {
                    let panel = self.panel();
                    let _ = panel.reload();
                    let name = new.file_name().map(|n| n.to_string_lossy().into_owned());
                    if let Some(i) = panel.entries.iter().position(|e| Some(&e.name) == name.as_ref()) {
                        panel.set_cursor(i);
                    }
                }
                Err(e) => self.show_error(e.to_string(), Vec::new()),
            },
            Action::Mask(on) => {
                self.panel().mark_mask(&line, on);
            }
            Action::Sync { left, right, diffs } => self.sync(&left, &right, &diffs),
            Action::Conflict
            | Action::About
            | Action::Properties(_)
            | Action::Checksums(_)
            | Action::Perms(_)
            | Action::MultiRename(_)
            | Action::Search
            | Action::Shortcuts { .. }
            | Action::ComparingFiles
            | Action::Searching
            | Action::Opening
            | Action::Connecting
            | Action::ServerReply
            | Action::Loading
            | Action::Gone { .. }
            | Action::Comparing
            | Action::Duplicates
            | Action::Split(..)
            | Action::OpenWith { .. }
            | Action::Quit
            | Action::Close => {}
        }
    }

    /// The entry under the cursor of the active panel (not "..").
    fn current_path(&self) -> Option<PathBuf> {
        let p = &self.panels[self.active];
        p.current()
            .filter(|e| !e.is_parent())
            .map(|e| p.dir.join(&e.name))
    }

    /// F3: a file in the viewer, a folder's properties (its size).
    fn view(&mut self) {
        let p = &self.panels[self.active];
        if let Some(arc) = &p.arc {
            // Taken out first, then viewed.
            if let Some(e) = p.current().filter(|e| !e.is_parent() && !e.dir) {
                let inner = archive::join(&arc.inner, &e.name);
                self.take_out(inner, true);
            }
            return;
        }
        let Some(path) = self.current_path() else {
            return;
        };
        if path.is_dir() {
            self.properties(path);
            return;
        }
        self.view_path(path);
    }

    fn view_path(&mut self, path: PathBuf) {
        let mut v = Viewer::open(&path, self.lang);
        // A plugin's view first, when one shows such files.
        if let Ok(meta) = std::fs::metadata(&path)
            && meta.is_file()
        {
            use std::os::unix::fs::MetadataExt;
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mime = self.icons.mime_of(&name).map(str::to_owned);
            if let Some((plugin, title)) =
                self.plugins
                    .ask_preview(&path, &name, meta.len(), meta.mtime(), mime)
            {
                v.preview = Some(viewer::Preview::waiting(plugin, title));
            }
        }
        self.viewer = Some(v);
        self.decode_viewed();
    }

    /// Decode the picture the viewer waits for (if it does) in a thread.
    fn decode_viewed(&self) {
        if let Some(v) = &self.viewer
            && matches!(v.body, Body::Loading)
        {
            let tx = self.reports.clone();
            let path = v.path.clone();
            std::thread::spawn(move || {
                let picture = viewer::decode(&path);
                let _ = tx.send(Report::Picture { path, picture });
            });
        }
    }

    /// Keys while the viewer is open.
    fn viewer_key(&mut self, sym: Keysym) {
        let s = self.scale_factor() as f32;
        let rows = Viewer::rows(self.layout.h, s, &self.look);
        let Some(v) = &mut self.viewer else {
            return;
        };
        let page = rows.saturating_sub(1).max(1) as isize;
        let alt = self.modifiers.alt;
        if self.modifiers.ctrl {
            match sym {
                Keysym::c | Keysym::C | Keysym::Insert | Keysym::KP_Insert => {
                    if let Some(text) = v.copy() {
                        log::info!("viewer: {} character(s) copied", text.chars().count());
                        self.clip_put_text(text);
                        self.redraw();
                    }
                    return;
                }
                Keysym::a | Keysym::A => {
                    v.select_all();
                    self.redraw();
                    return;
                }
                _ => {}
            }
        }
        // As in Total Commander's Lister.
        let how = match sym {
            Keysym::_1 | Keysym::KP_1 => Some(How::Text(None)),
            Keysym::_3 | Keysym::KP_3 => Some(How::Hex),
            Keysym::_4 | Keysym::KP_4 => Some(How::Auto),
            Keysym::_7 | Keysym::KP_7 => Some(How::Text(Some(Encoding::Utf8))),
            Keysym::a | Keysym::A => Some(How::Text(Some(Encoding::windows(self.lang)))),
            Keysym::s | Keysym::S => Some(How::Text(Some(Encoding::Cp852))),
            Keysym::e | Keysym::E => {
                let next = v.encoding.map_or(Encoding::Utf8, Encoding::next);
                Some(How::Text(Some(next)))
            }
            _ => None,
        };
        if let Some(how) = how {
            if v.show_as(how) {
                log::info!("viewer: {how:?}, {:?}", v.encoding);
                self.decode_viewed();
                self.redraw();
            }
            return;
        }
        match sym {
            Keysym::n | Keysym::N if !v.go_to_difference(1, rows) => return,
            Keysym::Down if alt && !v.go_to_difference(1, rows) => return,
            Keysym::p | Keysym::P if !v.go_to_difference(-1, rows) => return,
            Keysym::Up if alt && !v.go_to_difference(-1, rows) => return,
            Keysym::n | Keysym::N | Keysym::p | Keysym::P => {}
            Keysym::Up | Keysym::Down if alt => {}
            Keysym::Left | Keysym::KP_Left if !v.sideways(-4) => return,
            Keysym::Right | Keysym::KP_Right if !v.sideways(4) => return,
            Keysym::Left | Keysym::KP_Left | Keysym::Right | Keysym::KP_Right => {}
            Keysym::Escape | Keysym::F3 | Keysym::F10 | Keysym::q | Keysym::Q => self.viewer = None,
            Keysym::Up | Keysym::KP_Up => v.scroll(-1, rows),
            Keysym::Down | Keysym::KP_Down | Keysym::Return => v.scroll(1, rows),
            Keysym::Page_Up | Keysym::KP_Page_Up => v.scroll(-page, rows),
            Keysym::Page_Down | Keysym::KP_Page_Down | Keysym::space => v.scroll(page, rows),
            Keysym::Home | Keysym::KP_Home => v.top = 0,
            Keysym::Tab => {
                if !v.toggle() {
                    return;
                }
            }
            Keysym::End | Keysym::KP_End => v.scroll(isize::MAX, rows),
            _ => return,
        }
        self.redraw();
    }

    /// The left button in the viewer: text is selected.
    fn viewer_click(&mut self) {
        let at = self.device(self.pointer_at);
        let s = self.scale_factor() as f32;
        let now = Instant::now();
        let near = (4.0 * s) as i32;
        let clicks = match self.view_clicks {
            Some(((x, y), n, t))
                if n < 3
                    && now - t < DOUBLE_CLICK
                    && (x - at.0).abs() <= near
                    && (y - at.1).abs() <= near =>
            {
                n + 1
            }
            _ => 1,
        };
        self.view_clicks = Some((at, clicks, now));
        let extend = self.modifiers.shift;
        if let Some(v) = &mut self.viewer {
            v.press(&mut self.text, &self.look, s, at, clicks, extend);
            self.redraw();
        }
    }

    /// The pointer moved in the viewer: the selection being made follows it, past the edge
    /// the text scrolls.
    fn viewer_select(&mut self) {
        let at = self.device(self.pointer_at);
        let s = self.scale_factor() as f32;
        let Some(v) = &mut self.viewer else { return };
        let changed = v.select_to(&mut self.text, &self.look, s, at);
        let pull = v.pull(at.1) != 0;
        if changed {
            self.redraw();
        }
        if pull && !self.pulling {
            let timer = self
                .handle
                .insert_source(Timer::from_duration(PULL_EVERY), |_, _, app| app.viewer_pull());
            match timer {
                Ok(_) => self.pulling = true,
                Err(e) => log::warn!("event loop: {e}"),
            }
        }
    }

    fn viewer_pull(&mut self) -> TimeoutAction {
        let at = self.device(self.pointer_at);
        let s = self.scale_factor() as f32;
        let rows = Viewer::rows(self.layout.h, s, &self.look);
        let by = self.viewer.as_ref().map_or(0, |v| v.pull(at.1));
        let Some(v) = self.viewer.as_mut().filter(|_| by != 0) else {
            self.pulling = false;
            return TimeoutAction::Drop;
        };
        let top = v.top;
        v.scroll(by, rows);
        if v.select_to(&mut self.text, &self.look, s, at) || v.top != top {
            self.redraw();
        }
        TimeoutAction::ToDuration(PULL_EVERY)
    }

    /// Change permissions: the mode typed as a number or as chmod's clauses, shown
    /// before and after for the first entry while it is typed.
    fn perms_dialog(&mut self) {
        let items = self.panels[self.active].targets();
        let Some(meta) = items.first().and_then(|p| std::fs::symlink_metadata(p).ok()) else {
            return;
        };
        use std::os::unix::fs::MetadataExt;
        let mut d = Dialog::input(
            tr(self.lang, Msg::PermsAsk).replace("{n}", &items.len().to_string()),
            perms::octal(meta.mode()),
            Action::Perms(Vec::new()),
        );
        if items.iter().any(|p| p.is_dir()) {
            d.check = Some((tr(self.lang, Msg::AlsoInside).into(), false));
        }
        d.icon = Some("emblem-readonly");
        d.action = Action::Perms(items);
        self.dialog = Some(d);
        self.dialog_typed();
    }

    /// The open dialog's line changed: its preview follows.
    fn dialog_typed(&mut self) {
        let lang = self.lang;
        let Some(d) = &mut self.dialog else {
            return;
        };
        if let Action::MultiRename(items) = &d.action {
            d.lines = rename_preview(lang, items, &rule_of(d.form.as_ref()));
            return;
        }
        if let (Action::Search, Some(form)) = (&d.action, &d.form) {
            // Always two lines: the dialog keeps its place while what is typed is wrong.
            let wrong = search_of(lang, form, PathBuf::new(), false).err();
            d.lines = vec![
                tr(lang, Msg::SearchHint).into(),
                wrong.map(|w| format!("✗ {w}")).unwrap_or_default(),
            ];
            return;
        }
        if let (Action::Split(_, size), Some(form)) = (&d.action, &d.form) {
            let n = query::size(form.text(0)).and_then(|p| crate::split::count(*size, p));
            d.lines = vec![n.map_or_else(
                || format!("✗ {}", tr(lang, Msg::SplitBad)),
                |n| format!("{}\t{n}", tr(lang, Msg::SplitParts)),
            )];
            return;
        }
        if d.action == Action::Connect {
            follow_pick(d);
            return;
        }
        if let Action::OpenWith { path, mime } = &d.action {
            let typed = d.input.clone().unwrap_or_default();
            if d.choices.as_ref().is_some_and(|c| c.query == typed) {
                return;
            }
            let default = default_app(&self.apps, mime);
            let rows = open_choices(&self.apps, mime, default.as_deref(), &typed, lang);
            let mut choices = Choices::new(rows);
            d.lines = vec![open_with_hint(lang, path, &typed, &choices)];
            choices.query = typed;
            d.choices = Some(choices);
            return;
        }
        if matches!(d.action, Action::Checksums(_)) {
            if let Some(s) = &self.sums {
                d.lines = sums_lines(lang, s, d.input.as_deref().unwrap_or_default());
            }
            return;
        }
        let Action::Perms(items) = &d.action else {
            return;
        };
        let Some(first) = items.first() else {
            return;
        };
        let Ok(meta) = std::fs::symlink_metadata(first) else {
            return;
        };
        use std::os::unix::fs::MetadataExt;
        let mode = meta.mode();
        let names: Vec<String> = items
            .iter()
            .take(20)
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        let after = match perms::Change::parse(d.input.as_deref().unwrap_or_default()) {
            Some(how) => {
                let new = how.apply(mode, meta.is_dir()) | (mode & !0o7777);
                format!("{} ({})", perms::rwx(new), perms::octal(new))
            }
            None => tr(lang, Msg::BadPerms).into(),
        };
        d.lines = vec![
            names.join(", "),
            format!(
                "{}\t{} ({})",
                tr(lang, Msg::PermsNow),
                perms::rwx(mode),
                perms::octal(mode)
            ),
            format!("{}\t{after}", tr(lang, Msg::PermsAfter)),
            tr(lang, Msg::PermsHint).into(),
        ];
    }

    /// File > Checksums…: counted in a thread while the dialog is open.
    fn checksums(&mut self, path: PathBuf) {
        let lang = self.lang;
        let stop = Arc::new(AtomicBool::new(false));
        let tx = self.reports.clone();
        let of = path.clone();
        crate::sums::start(path.clone(), stop.clone(), move |part, done| {
            let _ = tx.send(Report::Sums {
                path: of.clone(),
                part,
                done,
            });
        });
        self.sums = Some(Summing {
            stop,
            part: 0.0,
            done: None,
        });
        let mut d = Dialog::input(
            tr(lang, Msg::ChecksumsOf).replace("{name}", &file_name(&path)),
            String::new(),
            Action::Checksums(path),
        );
        d.buttons = vec![(tr(lang, Msg::Close).into(), Press::Cancel)];
        self.dialog = Some(d);
        self.dialog_typed();
    }

    /// The checksums' thread told how far it is, or its result.
    fn summed(&mut self, path: &Path, part: f32, done: Option<Result<crate::sums::Sums, String>>) {
        let lang = self.lang;
        let (Some(s), Some(d)) = (&mut self.sums, &mut self.dialog) else {
            return;
        };
        if d.action != Action::Checksums(path.to_path_buf()) {
            return;
        }
        s.part = part;
        if let Some(done) = done {
            if let Ok(sums) = &done {
                log::debug!("checksums of {}: {:?}", path.display(), sums);
                // The sum in a file beside it, unless one was typed meanwhile.
                if let (Some(sum), Some(input)) = (&sums.expected, &mut d.input)
                    && input.is_empty()
                {
                    input.clone_from(sum);
                }
                d.buttons
                    .insert(0, (tr(lang, Msg::CopySum).into(), Press::Choice(0)));
                d.focus = 1;
            }
            s.done = Some(done);
        }
        self.dialog_typed();
    }

    /// Count these folders for the Size column, one after another.
    fn count_dirs(&mut self, dirs: Vec<PathBuf>) {
        for d in dirs {
            if !self.to_size.contains(&d) && self.sizing.as_ref().is_none_or(|s| s.1 != d) {
                self.to_size.push_back(d);
            }
        }
        self.count_next();
    }

    fn count_next(&mut self) {
        if self.sizing.is_some() {
            return;
        }
        let Some(path) = self.to_size.pop_front() else {
            return;
        };
        let stop = Arc::new(AtomicBool::new(false));
        self.sizing = Some((stop.clone(), path.clone()));
        let tx = self.reports.clone();
        ops::count(path.clone(), stop, move |tally, done| {
            let _ = tx.send(Report::DirSize {
                path: path.clone(),
                bytes: tally.bytes,
                done,
            });
        });
    }

    /// A folder counted (so far): into its line, or stopped when no panel shows it.
    fn dir_sized(&mut self, path: &Path, bytes: u64, done: bool) {
        if self.sizing.as_ref().is_none_or(|s| s.1 != path) {
            return;
        }
        let mut shown = false;
        for p in &mut self.panels {
            shown |= p.set_dir_size(path, bytes, done);
        }
        if done {
            log::debug!("counted {}: {bytes}", path.display());
        }
        if done || !shown {
            if let Some((stop, _)) = self.sizing.take() {
                stop.store(true, Ordering::Relaxed);
            }
            if !shown {
                // Left: the others waiting there are not wanted either.
                let parent = path.parent();
                self.to_size.retain(|d| d.parent() != parent);
            }
            self.count_next();
        }
    }

    /// Space: mark or unmark, and count a folder just marked (not on a server or a
    /// network share, where that can take long: Alt+Shift+Enter does it there).
    fn mark_here(&mut self) {
        let p = self.panel();
        p.toggle_mark();
        let wanted = p
            .current()
            .is_some_and(|e| p.marked.contains(&e.name) && !p.dir_size_known(&e.name));
        if !wanted {
            return;
        }
        let dirs = p.dirs_to_count(false);
        if dirs
            .iter()
            .all(|d| servers::root_of(d).is_none() && !on_network(d))
        {
            self.count_dirs(dirs);
        }
    }

    /// A key while the filter is typed. Whether it was the filter's.
    fn filter_key(&mut self, sym: Keysym, utf8: Option<&str>, modified: bool) -> bool {
        let mut text = self.panel().filter.clone();
        match sym {
            Keysym::Escape => {
                self.filtering = false;
                text.clear();
            }
            Keysym::Return | Keysym::KP_Enter if !modified => {
                self.filtering = false;
                return true;
            }
            Keysym::BackSpace => {
                if text.pop().is_none() {
                    self.filtering = false;
                }
            }
            _ => match utf8 {
                Some(t) if !modified && !t.is_empty() && t.chars().all(|c| !c.is_control()) => {
                    text.push_str(t);
                }
                _ => return false,
            },
        }
        self.panel().set_filter(&text);
        true
    }

    /// Ctrl+V where a line is typed: the clipboard's text into it.
    fn paste_text(&mut self) {
        self.clip_text(|app, text| {
            if let Some(d) = app.dialog.as_mut().filter(|d| d.types()) {
                d.key(Key::Text(text));
                app.dialog_typed();
            } else if app.path_edit.is_some() {
                app.path_key(Keysym::NoSymbol, Some(text), false);
            }
        });
    }

    fn rename_many(&mut self, moves: &[(PathBuf, String)]) {
        let errors = rename::apply(moves);
        log::info!("{} entries renamed, {} failed", moves.len(), errors.len());
        for p in &mut self.panels {
            let _ = p.reload();
        }
        if !errors.is_empty() {
            self.show_error(tr(self.lang, Msg::Failed).into(), errors);
        }
    }

    fn set_perms(&mut self, items: Vec<PathBuf>, how: &perms::Change, inside: bool) {
        let errors = perms::change(&items, how, inside);
        log::info!(
            "permissions of {} entries changed, {} failed",
            items.len(),
            errors.len()
        );
        for p in &mut self.panels {
            let _ = p.reload();
        }
        if !errors.is_empty() {
            self.show_error(tr(self.lang, Msg::Failed).into(), errors);
        }
    }

    /// Alt+Enter: what an entry is, and for a folder how much it holds (counted in a
    /// thread while the dialog is open).
    fn properties(&mut self, path: PathBuf) {
        let lang = self.lang;
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            return;
        };
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let kind = if meta.is_dir() {
            tr(lang, Msg::FolderKind).to_string()
        } else {
            self.icons
                .mime_of(&name)
                .unwrap_or("application/octet-stream")
                .to_string()
        };
        let place = path.parent().map(|p| p.display().to_string()).unwrap_or_default();
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs() as i64);
        let mut lines = vec![
            format!("{}\t{kind}", tr(lang, Msg::Type)),
            format!("{}\t{place}", tr(lang, Msg::Location)),
        ];
        if meta.is_dir() {
            lines.push(format!(
                "{}\t{}",
                tr(lang, Msg::Contents),
                tr(lang, Msg::Counting)
            ));
        } else {
            lines.push(format!("{}\t{}", tr(lang, Msg::Size), tr::size(lang, meta.len())));
        }
        lines.push(format!("{}\t{}", tr(lang, Msg::Modified), draw::date(mtime)));
        use std::os::unix::fs::MetadataExt;
        let mode = meta.mode();
        lines.push(format!(
            "{}\t{} ({})",
            tr(lang, Msg::Permissions),
            perms::rwx(mode),
            perms::octal(mode)
        ));
        lines.push(format!(
            "{}\t{}:{}",
            tr(lang, Msg::Owner),
            id_name("/etc/passwd", meta.uid()),
            id_name("/etc/group", meta.gid())
        ));
        if meta.file_type().is_symlink()
            && let Ok(to) = std::fs::read_link(&path)
        {
            lines.push(format!("{}\t{}", tr(lang, Msg::LinkTo), to.display()));
        }
        let file = meta.is_file();
        if file {
            let opener = opener_name(&kind, lang).unwrap_or_else(|| tr(lang, Msg::NoApp).into());
            lines.insert(1, format!("{}\t{opener}", tr(lang, Msg::OpensWith)));
        }
        let mut d = Dialog::message(name, lines);
        d.action = Action::Properties(path.clone());
        d.icon = Some(if meta.is_dir() { "folder" } else { "text-x-generic" });
        d.buttons = vec![(tr(lang, Msg::Close).into(), Press::Cancel)];
        if file {
            d.buttons
                .insert(0, (tr(lang, Msg::ChangeApp).into(), Press::Choice(0)));
            d.focus = 1;
        }
        self.dialog = Some(d);
        if meta.is_dir() {
            self.stop_counting();
            let stop = Arc::new(AtomicBool::new(false));
            self.counting = Some(stop.clone());
            let tx = self.reports.clone();
            ops::count(path.clone(), stop, move |tally, done| {
                let _ = tx.send(Report::Size {
                    path: path.clone(),
                    tally,
                    done,
                });
            });
        }
    }

    /// Shift+Enter: the program to open a file with, picked from a list or typed, and
    /// maybe made the default for files of its type.
    fn open_with(&mut self, path: PathBuf) {
        let lang = self.lang;
        let name = file_name(&path);
        let mime = self
            .icons
            .mime_of(&name)
            .unwrap_or("application/octet-stream")
            .to_string();
        self.apps = jantar_xdg::apps::scan(lang.code());
        // A default kept out of menus (a typed command made the default) is still listed.
        let on_disk = |id: &str| jantar_xdg::apps::dirs().iter().any(|d| d.join(id).is_file());
        if let Some(id) = jantar_xdg::defaults::opener_for(&mime, on_disk)
            && !self.apps.iter().any(|a| a.id == id)
            && let Some(app) = jantar_xdg::apps::by_id(&id, lang.code())
        {
            self.apps.push(app);
        }
        let kind = match name.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => format!(".{}", ext.to_lowercase()),
            _ => mime.clone(),
        };
        let mut d = Dialog::input(
            tr(lang, Msg::OpenWithAsk).replace("{name}", &name),
            String::new(),
            Action::OpenWith { path, mime },
        );
        d.check = Some((tr(lang, Msg::AlwaysOpen).replace("{type}", &kind), false));
        d.buttons = vec![
            (tr(lang, Msg::Open).into(), Press::Accept),
            (tr(lang, Msg::Cancel).into(), Press::Cancel),
        ];
        self.last_choice = None;
        self.dialog = Some(d);
        self.dialog_typed();
    }

    /// Open `path` with the program `picked` from the list, else with the typed `line`;
    /// with `always` that becomes the default for `mime`.
    fn run_open_with(&mut self, path: &Path, mime: &str, picked: Option<&str>, line: &str, always: bool) {
        let lang = self.lang;
        let chosen = match picked.and_then(|id| self.apps.iter().find(|a| a.id == id)) {
            Some(app) => Some((app.entry.clone(), app.file.clone(), Some(app.id.clone()))),
            None => typed_entry(line).map(|e| (e, PathBuf::new(), None)),
        };
        let command = chosen.as_ref().and_then(|(entry, desktop, _)| {
            let cmd = entry.command_with(desktop, &[path])?;
            jantar_xdg::terminal::command_for(cmd, entry.terminal)
        });
        let Some((entry_id, (program, args))) = chosen
            .map(|c| c.2)
            .zip(command.as_deref().and_then(|c| c.split_first()))
        else {
            self.show_error(tr(lang, Msg::Failed).into(), vec![line.trim().to_string()]);
            return;
        };
        if let Err(e) = std::process::Command::new(program)
            .args(args)
            .current_dir(path.parent().unwrap_or(Path::new("/")))
            .spawn()
            .map(|mut child| std::thread::spawn(move || child.wait()))
        {
            self.show_error(tr(lang, Msg::Failed).into(), vec![format!("{program}: {e}")]);
            return;
        }
        if always {
            let made = match entry_id {
                Some(id) => Ok(id),
                None => own_entry(line, mime),
            };
            if let Err(e) = made.and_then(|id| jantar_xdg::defaults::set_default(&[mime], &id)) {
                self.show_error(tr(lang, Msg::Failed).into(), vec![e.to_string()]);
            }
        }
    }

    /// Look for `search`, called `what`, from the active panel's folder.
    fn start_search(&mut self, search: ops::Search, what: String) {
        self.start_search_in(self.active, search, what);
    }

    fn start_search_in(&mut self, side: usize, search: ops::Search, what: String) {
        let (dir, hidden) = (search.root.clone(), search.hidden);
        let (flat, limit) = (search.flat, search.limit());
        log::info!("search: {what} in {}", search.root.display());
        let stop = Arc::new(AtomicBool::new(false));
        let tx = self.reports.clone();
        ops::search(search, stop.clone(), move |entries, scanned, done| {
            let _ = tx.send(Report::Found {
                entries,
                scanned,
                done,
            });
        });
        self.searching = Some(Searching {
            stop,
            side,
            dir,
            hidden,
            what,
            flat,
            limit,
            entries: Vec::new(),
            scanned: 0,
        });
        let mut d = Dialog::message(tr(self.lang, Msg::Searching).into(), Vec::new());
        d.action = Action::Searching;
        d.icon = Some("system-search");
        d.buttons = vec![(tr(self.lang, Msg::Stop).into(), Press::Cancel)];
        self.dialog = Some(d);
        self.searching_lines();
    }

    /// The counts in the search's dialog.
    fn searching_lines(&mut self) {
        let lang = self.lang;
        let (Some(s), Some(d)) = (&self.searching, &mut self.dialog) else {
            return;
        };
        if d.action == Action::Searching {
            d.lines = vec![
                format!("{}\t{}", tr(lang, Msg::FoundCount), s.entries.len()),
                format!("{}\t{}", tr(lang, Msg::Scanned), s.scanned),
            ];
        }
    }

    /// Found so far by the search; at its end the results go into its panel.
    fn found(&mut self, entries: Vec<Entry>, scanned: usize, done: bool) {
        let Some(s) = &mut self.searching else {
            return;
        };
        s.entries.extend(entries);
        s.scanned = scanned;
        if done {
            if self
                .dialog
                .as_ref()
                .is_some_and(|d| d.action == Action::Searching)
            {
                self.dialog = None;
            }
            self.finish_search(false);
        } else {
            self.searching_lines();
        }
    }

    /// The two files to compare: marked in the active panel, or one marked in each, or
    /// those under the cursors of both. The left panel's comes first.
    fn compare_pair(&self) -> Option<(PathBuf, PathBuf)> {
        let marked = |p: &Panel| -> Vec<PathBuf> {
            let marked = p.entries.iter().filter(|e| p.marked.contains(&e.name));
            marked.map(|e| p.dir.join(&e.name)).collect()
        };
        let (pair, needed) = match marked(&self.panels[self.active]) {
            two if two.len() == 2 => (two, 1),
            _ if self.single => return None,
            _ => {
                let marks = [marked(&self.panels[0]), marked(&self.panels[1])];
                if marks.iter().all(|m| m.len() == 1) {
                    (marks.concat(), 2)
                } else {
                    let under = self.panels.iter().filter_map(|p| {
                        let e = p.current().filter(|e| !e.is_parent())?;
                        Some(p.dir.join(&e.name))
                    });
                    (under.collect(), 2)
                }
            }
        };
        // What is in an archive is not on the disk.
        if needed == 2 && self.panels.iter().any(|p| p.arc.is_some()) {
            return None;
        }
        let [left, right] = <[PathBuf; 2]>::try_from(pair).ok()?;
        (left != right && left.is_file() && right.is_file()).then_some((left, right))
    }

    /// Mark > Compare files: in a thread, the difference shown in the viewer.
    fn compare_files(&mut self) {
        let lang = self.lang;
        let Some((left, right)) = self.compare_pair() else {
            self.show_error(tr(lang, Msg::CompareNeedsTwo).into(), Vec::new());
            return;
        };
        log::info!("comparing {} and {}", left.display(), right.display());
        let stop = Arc::new(AtomicBool::new(false));
        self.comparing = Some(stop.clone());
        let (tx, flag) = (self.reports.clone(), stop.clone());
        std::thread::spawn(move || {
            let result = crate::compare::compare(&left, &right, lang, &flag);
            // Stopped: nobody waits for it.
            if !flag.load(Ordering::Relaxed) {
                let _ = tx.send(Report::Diffed(result));
            }
        });
        // Only when it takes longer: "Comparing…", with Stop.
        let shown = self
            .handle
            .insert_source(Timer::from_duration(OPENING_SHOWN), move |_, _, app| {
                let going = app.comparing.as_ref().is_some_and(|c| Arc::ptr_eq(c, &stop));
                if going && app.dialog.is_none() {
                    let mut d = Dialog::message(tr(app.lang, Msg::ComparingFiles).into(), Vec::new());
                    d.action = Action::ComparingFiles;
                    d.buttons = vec![(tr(app.lang, Msg::Stop).into(), Press::Cancel)];
                    app.dialog = Some(d);
                    app.redraw();
                }
                TimeoutAction::Drop
            });
        if let Err(e) = shown {
            log::warn!("event loop: {e}");
        }
    }

    fn diffed(&mut self, result: std::io::Result<crate::compare::Outcome>) {
        // Stopped just as it ended.
        if self.comparing.take().is_none() {
            return;
        }
        if self
            .dialog
            .as_ref()
            .is_some_and(|d| d.action == Action::ComparingFiles)
        {
            self.dialog = None;
        }
        match result {
            Ok(crate::compare::Outcome::Same) => {
                log::info!("compared: the same");
                let mut d = Dialog::message(tr(self.lang, Msg::FilesSame).into(), Vec::new());
                d.icon = Some("dialog-information");
                self.dialog = Some(d);
            }
            Ok(crate::compare::Outcome::Differ(diff)) => {
                log::info!("compared: {} differences", diff.marks.len());
                self.viewer = Some(Viewer::of_diff(diff, self.lang));
            }
            Err(e) => self.show_error(e.to_string(), Vec::new()),
        }
    }

    /// Help > Change shortcuts…: every command with its keys.
    fn shortcuts_dialog(&mut self) {
        let lang = self.lang;
        let mut d = Dialog::message(tr(lang, Msg::Shortcuts).trim_end_matches('…').into(), Vec::new());
        d.action = Action::Shortcuts { waiting: false };
        d.icon = Some("preferences-desktop-keyboard-shortcuts");
        d.buttons = vec![(tr(lang, Msg::Close).into(), Press::Cancel)];
        let mut choices = Choices::new(self.shortcut_rows());
        // As many as the window has room for beside the rest of the dialog.
        let room = (self.layout.h / self.layout.row_h.max(1)) as usize;
        choices.shown = room.saturating_sub(9).clamp(4, 14);
        d.choices = Some(choices);
        self.dialog = Some(d);
        self.wait_shortcut(false);
    }

    fn shortcut_rows(&self) -> Vec<Choice> {
        BOUND
            .iter()
            .map(|b| Choice {
                name: tr(self.lang, b.msg).trim_end_matches('…').into(),
                icon: String::new(),
                id: b.id.into(),
                note: self.keys.all_shown(b.cmd),
                lead: String::new(),
            })
            .collect()
    }

    /// The shortcuts' dialog waits for the picked command's new key, or no more.
    fn wait_shortcut(&mut self, wait: bool) {
        let lang = self.lang;
        let Some(d) = &mut self.dialog else { return };
        let picked = d.choices.as_ref().and_then(Choices::picked);
        let name = picked.map(|c| c.name.clone()).unwrap_or_default();
        d.action = Action::Shortcuts { waiting: wait };
        d.lines = vec![if wait {
            tr(lang, Msg::ShortcutPress).replace("{name}", &name)
        } else {
            tr(lang, Msg::ShortcutsKeys).into()
        }];
    }

    /// A key in the shortcuts' dialog.
    fn shortcuts_key(&mut self, sym: Keysym, waiting: bool) {
        let chord = Chord::new(sym, &self.modifiers);
        let plain = !chord.ctrl && !chord.alt && !chord.shift;
        if waiting {
            if sym.is_modifier_key() {
                return;
            }
            if sym == Keysym::Escape && plain {
                self.wait_shortcut(false);
                return;
            }
            let Some(name) = chord.name() else { return };
            if chord.is_fixed() {
                let line = tr(self.lang, Msg::ShortcutFixed).replace("{key}", &chord.shown());
                if let Some(d) = &mut self.dialog {
                    d.lines = vec![format!("✗ {line}")];
                }
                return;
            }
            self.set_shortcut(Some((chord, name)));
            return;
        }
        let page = self
            .dialog
            .as_ref()
            .and_then(|d| d.choices.as_ref())
            .map_or(1, |c| c.shown as isize);
        let step = match sym {
            Keysym::Escape => {
                self.dialog = None;
                return;
            }
            Keysym::Return | Keysym::KP_Enter => {
                self.wait_shortcut(true);
                return;
            }
            Keysym::Delete | Keysym::KP_Delete => {
                self.set_shortcut(None);
                return;
            }
            Keysym::BackSpace => {
                self.usual_shortcut();
                return;
            }
            Keysym::Up | Keysym::KP_Up => -1,
            Keysym::Down | Keysym::KP_Down => 1,
            Keysym::Page_Up | Keysym::KP_Page_Up => -page,
            Keysym::Page_Down | Keysym::KP_Page_Down => page,
            Keysym::Home | Keysym::KP_Home => -(BOUND.len() as isize),
            Keysym::End | Keysym::KP_End => BOUND.len() as isize,
            _ => return,
        };
        if let Some(c) = self.dialog.as_mut().and_then(|d| d.choices.as_mut()) {
            c.step(step);
        }
    }

    fn picked_shortcut(&self) -> Option<String> {
        let choices = self.dialog.as_ref()?.choices.as_ref()?;
        Some(choices.picked()?.id.clone())
    }

    /// The picked command gets the key `new` (`None`: no key at all) and no other; the
    /// command that had it is told.
    fn set_shortcut(&mut self, new: Option<(Chord, String)>) {
        let Some(id) = self.picked_shortcut() else {
            return;
        };
        let mut keys = self.prefs.keys.clone();
        let mut told = None;
        if let Some((chord, _)) = &new {
            let had = self.keys.cmd(*chord);
            told = BOUND.iter().find(|b| Some(b.cmd) == had && b.id != id).map(|b| {
                tr(self.lang, Msg::ShortcutTaken)
                    .replace("{key}", &chord.shown())
                    .replace("{name}", tr(self.lang, b.msg).trim_end_matches('…'))
            });
            // Out of the other commands' own keys; a usual one gives way by itself.
            for own in keys.values_mut() {
                let left = own.split_whitespace().filter(|w| Chord::parse(w) != Some(*chord));
                *own = left.collect::<Vec<_>>().join(" ");
            }
        }
        keys.insert(id, new.map(|(_, name)| name).unwrap_or_default());
        self.keep_shortcuts(keys, told);
    }

    /// The picked command's usual keys again.
    fn usual_shortcut(&mut self) {
        let Some(id) = self.picked_shortcut() else {
            return;
        };
        let mut keys = self.prefs.keys.clone();
        keys.remove(&id);
        self.keep_shortcuts(keys, None);
    }

    /// Write what changed to `[amber.keys]` and show the list again, `told` under it.
    fn keep_shortcuts(&mut self, keys: std::collections::BTreeMap<String, String>, told: Option<String>) {
        let Some(path) = jantar_config::default_path() else {
            return;
        };
        let old = &self.prefs.keys;
        let kept = jantar_config::edit::ConfigDoc::load(&path).and_then(|mut doc| {
            doc.change(|d| {
                for id in old.keys().filter(|id| !keys.contains_key(*id)) {
                    d.remove(&["amber", "keys", id]);
                }
                for (id, text) in keys.iter().filter(|(id, text)| old.get(*id) != Some(text)) {
                    d.set(&["amber", "keys", id], text.as_str());
                }
            })
        });
        match kept {
            Ok(config) => {
                self.prefs.keys = config.amber.keys;
                self.keys = Keymap::new(&self.prefs.keys);
                log::info!("shortcuts: {:?}", self.prefs.keys);
            }
            Err(e) => {
                self.show_error(e, Vec::new());
                return;
            }
        }
        let rows = self.shortcut_rows();
        if let Some(c) = self.dialog.as_mut().and_then(|d| d.choices.as_mut()) {
            c.rows = rows;
        }
        self.wait_shortcut(false);
        if let (Some(told), Some(d)) = (told, &mut self.dialog) {
            d.lines = vec![told];
        }
    }

    /// Synchronize: compare the two panels' folders in a thread, then list what differs.
    fn start_sync(&mut self) {
        if self.single || self.job.is_some() {
            return;
        }
        let (left, right) = (self.panels[0].dir.clone(), self.panels[1].dir.clone());
        let hidden = self.panels[0].show_hidden;
        log::info!("sync: comparing {} and {}", left.display(), right.display());
        let stop = Arc::new(AtomicBool::new(false));
        self.comparing = Some(stop.clone());
        let tx = self.reports.clone();
        std::thread::spawn(move || {
            let result = crate::sync::compare(&left, &right, hidden, &stop);
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let result = result.map_err(|e| e.to_string());
            let _ = tx.send(Report::Compared { left, right, result });
        });
        let mut d = Dialog::message(tr(self.lang, Msg::Comparing).into(), Vec::new());
        d.action = Action::Comparing;
        d.icon = Some("view-dual");
        d.buttons = vec![(tr(self.lang, Msg::Stop).into(), Press::Cancel)];
        self.dialog = Some(d);
    }

    /// The comparison is over: the differences to choose from, or a word that there are
    /// none.
    fn compared(
        &mut self,
        left: PathBuf,
        right: PathBuf,
        result: Result<(Vec<crate::sync::Diff>, bool), String>,
    ) {
        if self.comparing.take().is_none() {
            return;
        }
        if self
            .dialog
            .as_ref()
            .is_some_and(|d| d.action == Action::Comparing)
        {
            self.dialog = None;
        }
        let lang = self.lang;
        let (diffs, more) = match result {
            Ok(r) => r,
            Err(e) => {
                self.show_error(e, Vec::new());
                return;
            }
        };
        log::info!("sync: {} difference(s)", diffs.len());
        let shown = |p: &Path| draw::home_path(p, self.home.as_deref());
        let (l, r) = (format!("◧  {}", shown(&left)), format!("◨  {}", shown(&right)));
        if diffs.is_empty() {
            let mut d = Dialog::message(tr(lang, Msg::SyncSame).into(), vec![l, r]);
            d.icon = Some("view-dual");
            self.dialog = Some(d);
            return;
        }
        let rows = diffs.iter().map(|x| sync_row(lang, x)).collect();
        let mut choices = Choices::new(rows);
        choices.shown = diffs.len().clamp(4, SYNC_ROWS);
        let mut lines = vec![l, r, tr(lang, Msg::SyncKeys).into()];
        if more {
            lines.push(tr(lang, Msg::SyncMore).replace("{n}", &crate::sync::MAX_DIFFS.to_string()));
        }
        let mut d = Dialog::ask(
            String::new(),
            Action::Sync { left, right, diffs },
            tr(lang, Msg::Synchronize),
            tr(lang, Msg::Cancel),
        );
        d.lines = lines;
        d.icon = Some("view-dual");
        d.wide = true;
        d.choices = Some(choices);
        sync_counts(&mut d, lang);
        self.dialog = Some(d);
    }

    /// View > Columns…: Size and Modified, then the plugins' columns, the shown ones ticked.
    fn columns_dialog(&mut self) {
        let lang = self.lang;
        let shown: Vec<&str> = self.plugins.shown().iter().map(|c| c.key.as_str()).collect();
        let mut list: Vec<(String, bool)> = vec![
            (BUILTIN_SIZE.into(), self.prefs.size_column),
            (BUILTIN_DATE.into(), self.prefs.date_column),
        ];
        let mut rows = vec![
            column_row(tr(lang, Msg::Size), "", self.prefs.size_column),
            column_row(tr(lang, Msg::Modified), "", self.prefs.date_column),
        ];
        for (p, c) in self.plugins.available() {
            let on = shown.contains(&c.key.as_str());
            list.push((c.key.clone(), on));
            rows.push(column_row(&c.title, &p.title, on));
        }
        let plugins = list.len() > 2;
        let mut choices = Choices::new(rows);
        choices.shown = list.len().clamp(3, CHOICE_ROWS);
        let mut d = Dialog::ask(
            tr(lang, Msg::ColumnsAsk).into(),
            Action::Columns(list),
            tr(lang, Msg::Ok),
            tr(lang, Msg::Cancel),
        );
        d.lines = vec![tr(lang, Msg::ColumnsKeys).into()];
        if !plugins {
            // Where more columns come from.
            d.lines.push(tr(lang, Msg::NoColumnsHint).into());
        }
        d.icon = Some("view-list-details");
        d.choices = Some(choices);
        self.dialog = Some(d);
    }

    /// Show or hide the column of line `i` of the columns' list (`None`: the picked one).
    fn toggle_column(&mut self, i: Option<usize>) {
        let Some(d) = &mut self.dialog else { return };
        let Action::Columns(list) = &mut d.action else {
            return;
        };
        let Some(i) = i.or_else(|| d.choices.as_ref().and_then(|c| c.sel)) else {
            return;
        };
        let Some((_, on)) = list.get_mut(i) else { return };
        *on = !*on;
        let on = *on;
        if let Some(c) = d.choices.as_mut() {
            c.pick(i);
            if let Some(row) = c.rows.get_mut(i) {
                row.lead = tick(on).into();
            }
        }
    }

    /// Keep the columns shown: Size and Modified in `[amber] size_column` and
    /// `date_column`, plugins' in `[amber] columns` (those shown before keep their
    /// order, newly ticked ones come after them).
    fn save_columns(&mut self, list: &[(String, bool)]) {
        let builtin = |key: &String| key == BUILTIN_SIZE || key == BUILTIN_DATE;
        let shown = |key: &str| list.iter().any(|(k, on)| k == key && *on);
        let mut keys: Vec<String> = self.prefs.columns.iter().filter(|k| shown(k)).cloned().collect();
        for (k, on) in list {
            if *on && !builtin(k) && !keys.contains(k) {
                keys.push(k.clone());
            }
        }
        let (size, date) = (shown(BUILTIN_SIZE), shown(BUILTIN_DATE));
        let Some(path) = jantar_config::default_path() else {
            return;
        };
        match jantar_config::edit::ConfigDoc::load(&path).and_then(|mut doc| {
            doc.change(|d| {
                d.set_strings(&["amber", "columns"], &keys);
                d.set(&["amber", "size_column"], size);
                d.set(&["amber", "date_column"], date);
            })
        }) {
            Ok(config) => {
                log::info!("columns: size {size}, date {date}, {keys:?}");
                self.plugins.configure(&config);
                self.prefs.columns = config.amber.columns;
                self.prefs.size_column = config.amber.size_column;
                self.prefs.date_column = config.amber.date_column;
            }
            Err(e) => self.show_error(e, Vec::new()),
        }
    }

    /// A way chosen for line `i` of the synchronizing list (`None`: the next one).
    fn sync_way(&mut self, i: Option<usize>, way: Option<crate::sync::Way>) {
        let lang = self.lang;
        let Some(d) = &mut self.dialog else { return };
        let Action::Sync { diffs, .. } = &mut d.action else {
            return;
        };
        let Some(i) = i.or_else(|| d.choices.as_ref().and_then(|c| c.sel)) else {
            return;
        };
        let Some(diff) = diffs.get_mut(i) else { return };
        diff.way = way.unwrap_or_else(|| diff.way.next());
        let row = sync_row(lang, diff);
        if let Some(c) = d.choices.as_mut().and_then(|c| c.rows.get_mut(i)) {
            *c = row;
        }
        sync_counts(d, lang);
    }

    /// Copy the differences each its chosen way.
    fn sync(&mut self, left: &Path, right: &Path, diffs: &[crate::sync::Diff]) {
        let pairs = crate::sync::pairs(left, right, diffs);
        if pairs.is_empty() || self.job.is_some() {
            return;
        }
        log::info!("sync: copying {} entries", pairs.len());
        let n = pairs.len();
        self.run_archive(Kind::Copy, n, move |w, _| w.sync(&pairs));
    }

    /// Stop the search (`stopped`: before its end) and show what it found.
    fn finish_search(&mut self, stopped: bool) {
        let Some(s) = self.searching.take() else {
            return;
        };
        s.stop.store(true, Ordering::Relaxed);
        log::info!("search: {} found", s.entries.len());
        let p = &mut self.panels[s.side];
        // The panel went elsewhere meanwhile: the names are not in its folder.
        if p.dir != s.dir || p.arc.is_some() {
            log::info!("search: its panel shows another folder now");
            return;
        }
        // All the files read again, but not to the end: the whole list stays.
        if stopped && s.flat && p.flat {
            return;
        }
        if s.entries.is_empty() {
            let mut d = Dialog::message(tr(self.lang, Msg::NothingFound).into(), vec![s.what]);
            d.icon = Some("system-search");
            self.dialog = Some(d);
            return;
        }
        let mut what = s.what;
        if s.entries.len() >= s.limit {
            what += &format!(
                " ({})",
                tr(self.lang, Msg::FirstOnly).replace("{n}", &s.limit.to_string())
            );
        }
        let p = &mut self.panels[s.side];
        // Read again: the filter, the marks and the cursor stay.
        let again = s.flat && p.flat;
        let before = again.then(|| {
            (
                std::mem::take(&mut p.marked),
                p.current().cloned(),
                p.filter.clone(),
            )
        });
        p.show_found(what, s.entries);
        p.flat = s.flat;
        p.flat_hidden = s.hidden;
        if let Some((mut marked, current, filter)) = before {
            if !filter.is_empty() {
                p.set_filter(&filter);
            }
            let there: std::collections::HashSet<&str> = p.entries.iter().map(|e| e.name.as_str()).collect();
            marked.retain(|m| there.contains(m.as_str()));
            p.marked = marked;
            if let Some(i) = current.and_then(|c| p.entries.iter().position(|e| e.name == c.name)) {
                p.set_cursor(i);
            }
        }
        if again {
            self.follow_hidden();
        } else {
            self.active = s.side;
        }
    }

    /// Ctrl+Shift+B: every file under the panel's folder in one list.
    fn all_files(&mut self, side: usize) {
        let p = &self.panels[side];
        let search = ops::Search::all_files(p.dir.clone(), p.show_hidden);
        self.start_search_in(side, search, tr(self.lang, Msg::AllFiles).to_lowercase());
    }

    /// Hidden files shown or not since all the files were looked for: look anew.
    fn follow_hidden(&mut self) {
        if self.dialog.is_some() || self.searching.is_some() {
            return;
        }
        let stale = |i: &usize| {
            let p = &self.panels[*i];
            p.flat && p.flat_hidden != p.show_hidden
        };
        if let Some(side) = [self.active, 1 - self.active].into_iter().find(stale) {
            self.all_files(side);
        }
    }

    /// Commands > Find duplicates: in the marked folders and files, else in the whole
    /// folder of the active panel.
    fn find_duplicates(&mut self) {
        let side = self.active;
        let p = &self.panels[side];
        let roots = if p.marked.is_empty() {
            vec![p.dir.clone()]
        } else {
            p.targets()
        };
        log::info!("duplicates: looking in {}", p.dir.display());
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, end) = (self.reports.clone(), self.reports.clone());
        crate::dup::start(
            p.dir.clone(),
            roots,
            p.show_hidden,
            stop.clone(),
            move |at| {
                let _ = tx.send(Report::Duplicates { at, groups: None });
            },
            move |groups| {
                let _ = end.send(Report::Duplicates {
                    at: Default::default(),
                    groups: Some(groups),
                });
            },
        );
        self.duplicates = Some((stop, side, self.panels[side].dir.clone()));
        let mut d = Dialog::message(tr(self.lang, Msg::DuplicatesNow).into(), Vec::new());
        d.action = Action::Duplicates;
        d.icon = Some("system-search");
        d.buttons = vec![(tr(self.lang, Msg::Stop).into(), Press::Cancel)];
        self.dialog = Some(d);
        self.duplicates_at(Default::default(), None);
    }

    /// How far the duplicates are; at the end they go into their panel.
    fn duplicates_at(&mut self, at: crate::dup::Progress, groups: Option<Vec<Vec<Entry>>>) {
        let lang = self.lang;
        let Some((_, side, dir)) = self.duplicates.clone() else {
            return;
        };
        let Some(groups) = groups else {
            if let Some(d) = self.dialog.as_mut().filter(|d| d.action == Action::Duplicates) {
                let part = at.part.map_or("…".into(), |p| tr::percent(lang, p));
                d.lines = vec![
                    format!("{}\t{}", tr(lang, Msg::Scanned), at.scanned),
                    format!("{}\t{part}", tr(lang, Msg::Compared)),
                ];
            }
            return;
        };
        self.duplicates = None;
        if self
            .dialog
            .as_ref()
            .is_some_and(|d| d.action == Action::Duplicates)
        {
            self.dialog = None;
        }
        log::info!("duplicates: {} group(s)", groups.len());
        if groups.is_empty() {
            let mut d = Dialog::message(tr(lang, Msg::NoDuplicates).into(), Vec::new());
            d.icon = Some("system-search");
            self.dialog = Some(d);
            return;
        }
        // The names are in the folder that was searched.
        if self.panels[side].dir != dir || self.panels[side].arc.is_some() {
            log::info!("duplicates: their panel shows another folder now");
            return;
        }
        self.panels[side].show_groups(groups);
        self.active = side;
    }

    fn stop_counting(&mut self) {
        if let Some(stop) = self.counting.take() {
            stop.store(true, Ordering::Relaxed);
        }
    }

    /// The counted size of `path`, into its properties if they are still shown.
    fn counted(&mut self, path: &Path, tally: Tally, done: bool) {
        let lang = self.lang;
        let Some(d) = &mut self.dialog else {
            return;
        };
        if d.action != Action::Properties(path.to_path_buf()) {
            return;
        }
        let head = format!("{}\t", tr(lang, Msg::Contents));
        // Mid-sentence here: in lower case where the word for files is (not in German).
        let files = tr(lang, Msg::Files);
        let folders = if files.starts_with(char::is_lowercase) {
            tr(lang, Msg::Folders).to_lowercase()
        } else {
            tr(lang, Msg::Folders).to_string()
        };
        let text = format!(
            "{head}{}{} · {}: {} · {}: {}",
            tr::size(lang, tally.bytes),
            if done { "" } else { "…" },
            files,
            tally.files,
            folders,
            tally.dirs
        );
        if let Some(line) = d.lines.iter_mut().find(|l| l.starts_with(&head)) {
            *line = text;
        }
        if done {
            self.counting = None;
        }
    }

    /// Show tab `i` of `side`.
    fn switch_tab(&mut self, side: usize, i: usize) {
        let cur = self.tab[side];
        if i == cur || i >= self.tabs[side].len() {
            return;
        }
        std::mem::swap(&mut self.panels[side], &mut self.tabs[side][cur]);
        std::mem::swap(&mut self.panels[side], &mut self.tabs[side][i]);
        self.tab[side] = i;
        self.active = side;
        // Hidden files are one setting for all panels.
        let hidden = self.panels[1 - side].show_hidden;
        self.panels[side].show_hidden = hidden;
        self.reload();
        self.follow_hidden();
    }

    /// A new tab next to the shown one, on the same folder.
    fn new_tab(&mut self, side: usize) {
        let old = &self.panels[side];
        let mut p = Panel::empty(&old.dir, old.trash_root.clone());
        p.show_hidden = old.show_hidden;
        p.sort = old.sort;
        p.sort_column = old.sort_column.clone();
        p.sort_values = old.sort_values.clone();
        p.icons = old.icons;
        if let Err(e) = p.reload() {
            log::info!("{e}");
        }
        let cur = self.tab[side];
        std::mem::swap(&mut self.panels[side], &mut self.tabs[side][cur]);
        self.tabs[side].insert(cur + 1, placeholder());
        self.panels[side] = p;
        self.tab[side] = cur + 1;
    }

    fn close_tab(&mut self, side: usize) {
        let n = self.tabs[side].len();
        if n < 2 {
            return;
        }
        let cur = self.tab[side];
        self.tabs[side].remove(cur);
        let next = cur.min(n - 2);
        self.panels[side] = std::mem::replace(&mut self.tabs[side][next], placeholder());
        self.tab[side] = next;
        self.reload();
    }

    /// Alt+F1: the home folder, the root, the Trash and the mounted drives,
    /// under the panel's title.
    fn places(&mut self, side: usize) {
        self.active = side;
        let lang = self.lang;
        let mut items = Vec::new();
        let mut place = |label: String, icon, dir: PathBuf| {
            let key = free_space(&dir).map(|f| tr::size(lang, f)).unwrap_or_default();
            items.push(Some(PopItem {
                label,
                key,
                icon: Some(icon),
                enabled: dir.is_dir(),
                act: PopAct::Go(dir),
            }));
        };
        if let Some(home) = self.home.clone() {
            place(tr(lang, Msg::HomeDir).into(), "user-home", home);
        }
        place(tr(lang, Msg::RootFs).into(), "drive-harddisk", PathBuf::from("/"));
        let drives = mounted_drives();
        if let Some(trash) = jantar_xdg::trash::files_dir() {
            let icon = if jantar_xdg::trash::is_empty() {
                "user-trash"
            } else {
                "user-trash-full"
            };
            items.push(Some(PopItem {
                label: tr(lang, Msg::Trash).into(),
                key: String::new(),
                icon: Some(icon),
                enabled: true,
                act: PopAct::Go(trash),
            }));
        }
        let favourites = self.favourites();
        if !favourites.is_empty() {
            items.push(None);
        }
        for (label, dir) in favourites {
            items.push(Some(PopItem {
                label,
                key: String::new(),
                icon: Some("folder"),
                enabled: dir.is_dir(),
                act: PopAct::Go(dir),
            }));
        }
        if !drives.is_empty() {
            items.push(None);
        }
        for dir in drives {
            let label = dir
                .file_name()
                .map_or_else(|| dir.display().to_string(), |n| n.to_string_lossy().into_owned());
            let key = free_space(&dir).map(|f| tr::size(lang, f)).unwrap_or_default();
            items.push(Some(PopItem {
                label,
                key,
                icon: Some("drive-removable-media"),
                enabled: true,
                act: PopAct::Go(dir),
            }));
        }
        // Servers: those mounted (not asked for their free space: it can take long),
        // and connecting to another.
        items.push(None);
        let here = self.panels[side].dir.clone();
        let mut on_server = None;
        let mounted = servers::mounted();
        for (label, dir) in &mounted {
            if here.starts_with(dir) {
                on_server = Some(label.clone());
            }
            items.push(Some(PopItem {
                label: label.clone(),
                key: String::new(),
                icon: Some("network-server"),
                enabled: true,
                act: PopAct::Go(dir.clone()),
            }));
        }
        // Servers connected to before: a click connects again.
        for address in &self.prefs.servers {
            if servers::is_mounted(address, &mounted) {
                continue;
            }
            items.push(Some(PopItem {
                label: address.clone(),
                key: String::new(),
                icon: Some("network-workgroup"),
                enabled: true,
                act: PopAct::Connect(address.clone()),
            }));
        }
        items.push(Some(PopItem {
            label: tr(lang, Msg::Connect).into(),
            key: String::new(),
            icon: Some("network-server"),
            enabled: true,
            act: PopAct::Cmd(Cmd::Connect),
        }));
        if let Some(name) = on_server {
            items.push(Some(PopItem {
                label: tr(lang, Msg::Disconnect).replace("{name}", &name),
                key: String::new(),
                icon: Some("media-eject"),
                enabled: true,
                act: PopAct::Cmd(Cmd::Disconnect),
            }));
        }
        self.popup = Some(Popup::new(self.under_head(side), side, items));
    }

    /// Where a popup of panel `side` opens: under its path.
    fn under_head(&self, side: usize) -> (u32, u32) {
        self.layout
            .panels
            .iter()
            .find(|b| b.index == side)
            .map_or((0, 0), |b| (b.x + (4.0 * self.layout.s) as u32, b.head_y))
    }

    /// Where the menu of the entry under the cursor of panel `side` opens.
    fn under_cursor(&self, side: usize) -> (u32, u32) {
        let Some(b) = self.layout.panels.iter().find(|b| b.index == side) else {
            return (0, 0);
        };
        let p = &self.panels[side];
        let at = p.cursor.saturating_sub(p.top) as u32;
        let indent = (30.0 * self.layout.s) as u32;
        match b.grid {
            Some(g) => {
                let cols = g.cols as u32;
                let (x, y) = (b.x + at % cols * g.cell_w, b.rows_y + at / cols * g.cell_h);
                (x + g.cell_w / 2, y + g.cell_h / 2)
            }
            None => (b.x + indent, b.rows_y + (at + 1) * self.layout.row_h),
        }
    }

    /// Quit, after asking when [amber] confirm_quit says so.
    fn quit(&mut self) {
        if !self.prefs.confirm_quit {
            self.exit = true;
            return;
        }
        let lang = self.lang;
        let mut d = Dialog::ask(
            tr(lang, Msg::QuitAsk).into(),
            Action::Quit,
            tr(lang, Msg::Quit),
            tr(lang, Msg::Cancel),
        );
        d.check = Some((tr(lang, Msg::DontAskAgain).into(), false));
        d.icon = Some("dialog-question");
        self.dialog = Some(d);
    }

    /// The quit question answered yes; its box ticked: never asked again.
    fn quit_answered(&mut self, never_again: bool) {
        if never_again {
            self.prefs.confirm_quit = false;
            log::info!("quit asked no more");
            if let Some(path) = jantar_config::default_path() {
                let result = jantar_config::edit::ConfigDoc::load(&path)
                    .and_then(|mut doc| doc.change(|d| d.set(&["amber", "confirm_quit"], false)));
                if let Err(e) = result {
                    log::warn!("cannot keep [amber] confirm_quit: {e}");
                }
            }
        }
        self.exit = true;
    }

    /// Ctrl+B: the sidebar shown or not, kept in `[amber] sidebar`.
    fn toggle_sidebar(&mut self) {
        let show = !self.prefs.sidebar;
        self.prefs.sidebar = show;
        self.place_hover = None;
        if show {
            self.places = self.side_places();
        }
        let Some(path) = jantar_config::default_path() else {
            return;
        };
        log::info!("sidebar shown: {show}");
        let result = jantar_config::edit::ConfigDoc::load(&path)
            .and_then(|mut doc| doc.change(|d| d.set(&["amber", "sidebar"], show)));
        if let Err(e) = result {
            self.show_error(e, Vec::new());
        }
    }

    /// A click on line `i` of the sidebar: the active panel goes there.
    fn place_act(&mut self, i: usize) {
        match self.places.get(i).cloned().flatten().map(|it| it.act) {
            Some(PopAct::Go(dir)) => {
                log::info!("sidebar: {}", dir.display());
                self.popup = None;
                self.path_edit = None;
                self.go(&dir);
            }
            Some(PopAct::Connect(address)) => self.connect(&address),
            Some(PopAct::Cmd(cmd)) => self.cmd(cmd),
            Some(PopAct::Pin(dir)) => self.pin(dir, true),
            Some(PopAct::Unpin(dir)) => self.pin(dir, false),
            Some(PopAct::Window(dir)) => open_window(&dir),
            None => {}
        }
    }

    /// Read the places again; drawn again when they changed (a drive came or went).
    fn refresh_places(&mut self) {
        if !self.prefs.sidebar {
            return;
        }
        let places = self.side_places();
        if places != self.places {
            self.places = places;
            self.redraw();
        }
    }

    fn side_places(&self) -> Vec<Option<PopItem>> {
        self.side_places_with(&self.prefs)
    }

    /// The sidebar's lines: the home folder and its usual folders, the Trash, the
    /// file system, favourites, drives (with their free space) and servers.
    fn side_places_with(&self, prefs: &Amber) -> Vec<Option<PopItem>> {
        let lang = self.lang;
        let go = |label: String, icon, dir: PathBuf, key: String| {
            Some(PopItem {
                label,
                key,
                icon: Some(icon),
                enabled: true,
                act: PopAct::Go(dir),
            })
        };
        let named = |dir: &Path| {
            dir.file_name()
                .map_or_else(|| dir.display().to_string(), |n| n.to_string_lossy().into_owned())
        };
        let mut items = Vec::new();
        if let Some(home) = &self.home {
            items.push(go(
                tr(lang, Msg::HomeDir).into(),
                "user-home",
                home.clone(),
                String::new(),
            ));
            const USUAL: [(&str, &str, &str); 6] = [
                ("XDG_DESKTOP_DIR", "Desktop", "user-desktop"),
                ("XDG_DOCUMENTS_DIR", "Documents", "folder-documents"),
                ("XDG_DOWNLOAD_DIR", "Downloads", "folder-download"),
                ("XDG_MUSIC_DIR", "Music", "folder-music"),
                ("XDG_PICTURES_DIR", "Pictures", "folder-pictures"),
                ("XDG_VIDEOS_DIR", "Videos", "folder-videos"),
            ];
            for (key, fallback, icon) in USUAL {
                if let Some(dir) = jantar_config::xdg_user_dir(key, fallback)
                    && dir != *home
                    && dir.is_dir()
                {
                    items.push(go(named(&dir), icon, dir, String::new()));
                }
            }
        }
        if let Some(trash) = jantar_xdg::trash::files_dir() {
            let icon = if jantar_xdg::trash::is_empty() {
                "user-trash"
            } else {
                "user-trash-full"
            };
            items.push(go(tr(lang, Msg::Trash).into(), icon, trash, String::new()));
        }
        let base = jantar_config::config_dir().unwrap_or_default();
        let favourites: Vec<PathBuf> = prefs
            .favourites
            .iter()
            .filter_map(|f| jantar_config::resolve_path(f.trim(), &base))
            .collect();
        // The user's own folders, under the usual ones.
        items.push(None);
        for dir in favourites {
            items.push(go(named(&dir), "folder", dir, String::new()));
        }
        items.push(Some(PopItem {
            label: tr(lang, Msg::AddThisFolder).into(),
            key: String::new(),
            icon: Some("list-add"),
            enabled: true,
            act: PopAct::Cmd(Cmd::AddFavourite),
        }));
        items.push(None);
        let root = PathBuf::from("/");
        let free = free_space(&root).map(|f| tr::size(lang, f)).unwrap_or_default();
        items.push(go(tr(lang, Msg::RootFs).into(), "drive-harddisk", root, free));
        // Read every few seconds: a network share that stopped answering would hang
        // the window, so only local drives tell their free space.
        let remote = network_mounts();
        for dir in mounted_drives() {
            let free = if remote.contains(&dir) {
                String::new()
            } else {
                free_space(&dir).map(|f| tr::size(lang, f)).unwrap_or_default()
            };
            let icon = if remote.contains(&dir) {
                "folder-remote"
            } else {
                "drive-removable-media"
            };
            items.push(go(named(&dir), icon, dir, free));
        }
        let mounted = servers::mounted();
        if !mounted.is_empty() {
            items.push(None);
        }
        for (label, dir) in mounted {
            items.push(go(label, "network-server", dir, String::new()));
        }
        items
    }

    /// The right button on line `i` of the sidebar: a favourite can be taken off.
    fn place_menu(&mut self, at: (u32, u32), i: usize) {
        let Some(Some(PopItem {
            act: PopAct::Go(dir), ..
        })) = self.places.get(i)
        else {
            self.popup = None;
            return;
        };
        let mut items = vec![Some(PopItem {
            label: tr(self.lang, Msg::OpenInWindow).into(),
            key: String::new(),
            icon: Some("window-new"),
            enabled: true,
            act: PopAct::Window(dir.clone()),
        })];
        if self.favourites().iter().any(|(_, p)| p == dir) {
            items.push(Some(PopItem {
                label: tr(self.lang, Msg::RemoveFromSidebar).into(),
                key: String::new(),
                icon: Some("list-remove"),
                enabled: true,
                act: PopAct::Unpin(dir.clone()),
            }));
        }
        self.popup = Some(Popup::new(at, self.active, items));
    }

    /// The entry under the active panel's cursor, for the sidebar: read again only when
    /// it is another one or it changed.
    fn follow_info(&mut self) {
        let p = &self.panels[self.active];
        let Some(e) = p.current() else {
            self.info = None;
            return;
        };
        let in_arc = p.arc.is_some();
        let path = if e.is_parent() {
            p.dir.clone()
        } else {
            p.dir.join(&e.name)
        };
        if !self
            .info
            .as_ref()
            .is_some_and(|i| i.path == path && i.size == e.size && i.mtime == e.mtime && i.arc == in_arc)
        {
            let info = self.info_of(&path, e, in_arc);
            log::debug!("details: {} {:?}", info.path.display(), info.rows);
            self.info = Some(info);
        }
        // Plugins tell more about a file of the disk (they answer later: asked again at
        // each drawing until then).
        let Some(info) = self.info.as_mut() else { return };
        if info.arc || info.entry.dir || info.entry.is_parent() {
            return;
        }
        let mime = self.icons.mime_of(&info.name).map(str::to_owned);
        let extra = self
            .plugins
            .details(&info.path, &info.name, info.size, info.mtime, mime);
        if extra != info.extra {
            log::debug!("details from plugins: {} {:?}", info.path.display(), extra);
            info.extra = extra;
        }
    }

    fn info_of(&self, path: &Path, e: &Entry, in_arc: bool) -> draw::Info {
        use std::os::unix::fs::MetadataExt;
        let lang = self.lang;
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let dir = e.dir || e.is_parent();
        // Nothing is read from a server or a network share here, on the window's
        // thread: one that stopped answering would hang it.
        let far = in_arc || servers::root_of(path).is_some() || on_network(path);
        let mut rows = Vec::new();
        let kind = if dir {
            tr(lang, Msg::FolderKind).to_string()
        } else {
            self.icons
                .mime_of(&name)
                .unwrap_or("application/octet-stream")
                .to_string()
        };
        rows.push((Msg::Type, kind));
        if dir {
            // Counted with Space.
            if e.size > 0 {
                rows.push((Msg::Size, tr::size(lang, e.size)));
            }
            // Counted only on this computer: a server's folder can take long.
            if !far && let Ok(read) = std::fs::read_dir(path) {
                let (mut files, mut folders) = (0usize, 0usize);
                for d in read.flatten().take(100_000) {
                    if d.file_type().is_ok_and(|t| t.is_dir()) {
                        folders += 1;
                    } else {
                        files += 1;
                    }
                }
                rows.push((
                    Msg::Contents,
                    format!(
                        "{}: {folders} · {}: {files}",
                        tr(lang, Msg::Folders),
                        capitalized(tr(lang, Msg::Files))
                    ),
                ));
            }
        } else {
            rows.push((Msg::Size, tr::size(lang, e.size)));
        }
        let meta = (!far).then(|| std::fs::metadata(path).ok()).flatten();
        if let Some(meta) = &meta {
            let mode = meta.mode();
            rows.push((
                Msg::Permissions,
                format!("{} ({})", perms::rwx(mode), perms::octal(mode)),
            ));
            rows.push((
                Msg::Owner,
                format!(
                    "{}:{}",
                    id_name("/etc/passwd", meta.uid()),
                    id_name("/etc/group", meta.gid())
                ),
            ));
        }
        // ".." has no time of its own: the folder's, from the disk.
        let mtime = meta
            .as_ref()
            .filter(|_| e.mtime <= 0)
            .map_or(e.mtime, MetadataExt::mtime);
        if mtime > 0 {
            rows.push((Msg::Modified, draw::date(mtime)));
        }
        if e.link
            && !far
            && let Ok(to) = std::fs::read_link(path)
        {
            rows.push((Msg::LinkTo, to.display().to_string()));
        }
        // ".." tells of the folder shown, with a folder's icon.
        let entry = if e.is_parent() {
            Entry {
                name: name.clone(),
                ..e.clone()
            }
        } else {
            e.clone()
        };
        draw::Info {
            path: path.to_path_buf(),
            name,
            entry,
            size: e.size,
            mtime: e.mtime,
            arc: in_arc,
            rows,
            extra: Vec::new(),
        }
    }

    /// The favourite folders of `[amber]`: as written there, and where they are.
    fn favourites(&self) -> Vec<(String, PathBuf)> {
        let base = jantar_config::config_dir().unwrap_or_default();
        self.prefs
            .favourites
            .iter()
            .filter_map(|f| jantar_config::resolve_path(f.trim(), &base).map(|p| (f.clone(), p)))
            .collect()
    }

    /// Ctrl+D: the favourites of panel `side`, and adding or removing its folder.
    fn favourites_menu(&mut self, side: usize) {
        self.active = side;
        let lang = self.lang;
        let dir = self.panels[side].dir.clone();
        let favourites = self.favourites();
        let known = favourites.iter().any(|(_, p)| *p == dir);
        let mut items: Vec<Option<PopItem>> = favourites
            .into_iter()
            .map(|(label, path)| {
                Some(PopItem {
                    label,
                    key: String::new(),
                    icon: Some("folder"),
                    enabled: path.is_dir(),
                    act: PopAct::Go(path),
                })
            })
            .collect();
        if !items.is_empty() {
            items.push(None);
        }
        let (msg, cmd, icon) = if known {
            (Msg::RemoveFavourite, Cmd::RemoveFavourite, "list-remove")
        } else {
            (Msg::AddFavourite, Cmd::AddFavourite, "list-add")
        };
        items.push(Some(PopItem {
            label: tr(lang, msg).into(),
            key: String::new(),
            icon: Some(icon),
            enabled: true,
            act: PopAct::Cmd(cmd),
        }));
        self.popup = Some(Popup::new(self.under_head(side), side, items));
    }

    /// Add the active panel's folder to the favourites (at the end) or take it out,
    /// in `jantar.toml`.
    fn set_favourite(&mut self, add: bool) {
        let dir = self.panels[self.active].dir.clone();
        self.pin(dir, add);
    }

    /// Folder `dir` added to the favourites (and the sidebar) or taken off them.
    fn pin(&mut self, dir: PathBuf, add: bool) {
        let mut list: Vec<String> = self
            .favourites()
            .into_iter()
            .filter(|(_, p)| *p != dir)
            .map(|(written, _)| written)
            .collect();
        if add {
            // Under the home folder as "~/...", so the file works on another computer.
            list.push(
                match self.home.as_deref().and_then(|h| dir.strip_prefix(h).ok()) {
                    Some(rest) if rest.as_os_str().is_empty() => "~".into(),
                    Some(rest) => format!("~/{}", rest.display()),
                    None => dir.display().to_string(),
                },
            );
        }
        let Some(path) = jantar_config::default_path() else {
            return;
        };
        match jantar_config::edit::ConfigDoc::load(&path)
            .and_then(|mut doc| doc.change(|d| d.set_strings(&["amber", "favourites"], &list)))
        {
            Ok(config) => {
                log::info!("favourites: {list:?}");
                self.prefs.favourites = config.amber.favourites;
                self.places = self.side_places();
            }
            Err(e) => self.show_error(e, Vec::new()),
        }
    }

    /// The right button at `at` (buffer pixels) on `panel`, over entry `index` or not.
    fn context_menu(&mut self, at: (u32, u32), panel: usize, index: Option<usize>) {
        self.active = panel;
        let lang = self.lang;
        let item = |cmd: Cmd, msg: Msg, icon: &'static str, this: &Self| {
            let tab_count = this.tabs[panel].len();
            Some(PopItem {
                label: tr(lang, msg).into(),
                key: this.keys.shown(cmd),
                icon: Some(icon),
                enabled: state_of(
                    &this.panels,
                    panel,
                    this.single,
                    this.job.is_some(),
                    tab_count,
                    cmd,
                )
                .enabled,
                act: PopAct::Cmd(cmd),
            })
        };
        let on_entry =
            index.is_some_and(|i| self.panels[panel].entries.get(i).is_some_and(|e| !e.is_parent()));
        let items = if on_entry {
            if let Some(i) = index {
                self.panels[panel].set_cursor(i);
            }
            let trash = self.panels[panel].in_trash();
            let mut items = vec![
                item(Cmd::Open, Msg::Open, "document-open", self),
                item(Cmd::OpenWith, Msg::OpenWith, "system-run", self),
                item(Cmd::View, Msg::View, "document-preview", self),
                item(Cmd::Edit, Msg::Edit, "document-edit", self),
                None,
                item(Cmd::Copy, Msg::Copy, "edit-copy", self),
                item(Cmd::Move, Msg::Move, "go-next", self),
                item(Cmd::Rename, Msg::Rename, "edit-rename", self),
                item(Cmd::MultiRename, Msg::MultiRename, "edit-rename", self),
                item(Cmd::Trash, Msg::ToTrash, "user-trash", self),
                item(Cmd::Pack, Msg::Pack, "package-x-generic", self),
                item(Cmd::Unpack, Msg::Unpack, "package-x-generic", self),
                None,
                item(Cmd::ClipCopy, Msg::ClipCopy, "edit-copy", self),
                item(Cmd::ClipCut, Msg::ClipCut, "edit-cut", self),
                None,
                item(Cmd::Properties, Msg::Properties, "document-properties", self),
                item(Cmd::Perms, Msg::ChangePerms, "emblem-readonly", self),
            ];
            // Only for disk images (the File menu has it always, greyed out).
            if self.panels[panel]
                .current()
                .is_some_and(|e| !e.dir && is_disk_image(Path::new(&e.name)))
            {
                let at = items.iter().position(|it| it.is_none()).unwrap_or(items.len());
                let write = item(Cmd::WriteImage, Msg::WriteImage, "drive-removable-media", self);
                items.insert(at, write);
            }
            // A folder on this computer can be added to the sidebar.
            let p = &self.panels[panel];
            if !trash
                && p.arc.is_none()
                && let Some(e) = p.current().filter(|e| e.dir)
            {
                let dir = p.dir.join(&e.name);
                if !self.favourites().iter().any(|(_, f)| *f == dir) {
                    items.push(None);
                    items.push(Some(PopItem {
                        label: tr(lang, Msg::AddToSidebar).into(),
                        key: String::new(),
                        icon: Some("list-add"),
                        enabled: true,
                        act: PopAct::Pin(dir),
                    }));
                }
            }
            if trash || self.panels[panel].arc.is_some() {
                items.retain(|it| it.as_ref().is_none_or(|it| it.enabled));
            }
            items
        } else {
            vec![
                item(Cmd::NewFolder, Msg::NewFolder, "folder-new", self),
                item(Cmd::NewFile, Msg::NewFile, "document-new", self),
                item(Cmd::Terminal, Msg::Terminal, "utilities-terminal", self),
                item(Cmd::Reload, Msg::Reload, "view-refresh", self),
                item(Cmd::Paste, Msg::Paste, "edit-paste", self),
                None,
                item(Cmd::NewTab, Msg::NewTab, "tab-new", self),
            ]
        };
        self.popup = Some(Popup::new(at, panel, items));
    }

    /// What line `i` of the popup does.
    fn popup_act(&mut self, i: usize) {
        let Some(popup) = self.popup.take() else {
            return;
        };
        self.active = popup.panel;
        match popup.act(i) {
            Some(PopAct::Cmd(cmd)) => self.cmd(cmd),
            Some(PopAct::Go(dir)) => self.go(&dir),
            Some(PopAct::Connect(address)) => self.connect(&address),
            Some(PopAct::Pin(dir)) => self.pin(dir, true),
            Some(PopAct::Unpin(dir)) => self.pin(dir, false),
            Some(PopAct::Window(dir)) => open_window(&dir),
            None => self.popup = Some(popup),
        }
    }

    fn popup_key(&mut self, sym: Keysym) {
        let Some(popup) = &mut self.popup else {
            return;
        };
        match sym {
            Keysym::Up | Keysym::KP_Up => popup.sel = popup.step(-1),
            Keysym::Down | Keysym::KP_Down => popup.sel = popup.step(1),
            Keysym::Return | Keysym::KP_Enter | Keysym::space => {
                if let Some(i) = popup.sel {
                    self.popup_act(i);
                }
            }
            _ => self.popup = None,
        }
    }

    /// A typed path: `~/…` in the home folder, a relative one in the active panel's folder.
    fn resolve(&self, line: &str) -> PathBuf {
        self.resolve_in(self.active, line)
    }

    /// `line` as a path: `~` is the home folder, a relative path is in panel `side`'s.
    fn resolve_in(&self, side: usize, line: &str) -> PathBuf {
        let line = line.trim();
        if let (Some(rest), Some(home)) = (line.strip_prefix('~'), &self.home)
            && (rest.is_empty() || rest.starts_with('/'))
        {
            return home.join(rest.trim_start_matches('/'));
        }
        self.panels[side].dir.join(line)
    }

    pub(crate) fn start_job(&mut self, kind: Kind, items: Vec<PathBuf>, dest: Option<PathBuf>) {
        if self.job.is_some() || items.is_empty() {
            return;
        }
        let tx = self.reports.clone();
        self.job = Some(ops::start(kind, items, dest, move |r| {
            let _ = tx.send(r);
        }));
    }

    /// Read the archive `file` in a thread, to show it in panel `side` at `inner`
    /// (Enter) or, with `None`, again where it is shown (it changed).
    fn read_archive(&mut self, side: usize, file: PathBuf, format: Format, inner: Option<String>) {
        if !self.tools.can_read(format) {
            if inner.is_some() {
                self.missing_program(if format == Format::Rar { "unrar" } else { "7z" });
            }
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        if inner.is_some() {
            if let Some((old, _)) = self.opening.take() {
                old.store(true, Ordering::Relaxed);
            }
            self.opening = Some((stop.clone(), file.clone()));
            let shown = file.clone();
            let _ = self
                .handle
                .insert_source(Timer::from_duration(OPENING_SHOWN), move |_, _, app| {
                    if app.dialog.is_none() && app.opening.as_ref().is_some_and(|(_, f)| *f == shown) {
                        let prompt = tr(app.lang, Msg::Reading).replace("{name}", &file_name(&shown));
                        let mut d = Dialog::message(prompt, Vec::new());
                        d.action = Action::Opening;
                        d.icon = Some("package-x-generic");
                        d.buttons = vec![(tr(app.lang, Msg::Stop).into(), Press::Cancel)];
                        app.dialog = Some(d);
                        app.redraw();
                    }
                    TimeoutAction::Drop
                });
        }
        let tx = self.reports.clone();
        let tools = self.tools.clone();
        std::thread::spawn(move || {
            let items = archive::list(&file, format, &tools, &stop).map_err(|e| e.to_string());
            if !stop.load(Ordering::Relaxed) {
                let _ = tx.send(Report::Listed {
                    side,
                    file,
                    format,
                    inner,
                    items,
                });
            }
        });
    }

    fn listed(
        &mut self,
        side: usize,
        file: PathBuf,
        format: Format,
        inner: Option<String>,
        items: Result<Vec<archive::Item>, String>,
    ) {
        let Some(inner) = inner else {
            // Read again: only if the panel still shows it.
            if let Ok(items) = items
                && self.panels[side].arc.as_ref().is_some_and(|a| a.file == file)
            {
                self.panels[side].relisted(items);
            }
            return;
        };
        if !self.opening.as_ref().is_some_and(|(_, f)| *f == file) {
            return;
        }
        self.opening = None;
        if self.dialog.as_ref().is_some_and(|d| d.action == Action::Opening) {
            self.dialog = None;
        }
        match items {
            Ok(items) => {
                log::info!("archive: {} entries in {}", items.len(), file.display());
                self.panels[side].open_archive(&file, format, items, &inner);
                self.free[side] = free_space(&self.panels[side].dir);
            }
            Err(e) => self.show_error(tr(self.lang, Msg::CannotRead).into(), vec![e]),
        }
    }

    /// Commands > Connect to a server…: the address, and what the system has for it.
    fn connect_dialog(&mut self) {
        let lang = self.lang;
        let tools = servers::Tools::find();
        let mut lines: Vec<String> = tr(lang, Msg::ConnectExamples)
            .lines()
            .map(str::to_owned)
            .collect();
        lines.push(String::new());
        for need in tools.needs() {
            lines.push(if need.found {
                format!("✓ {} — {}", need.name, need.serves)
            } else {
                format!(
                    "✗ {} — {} · {}",
                    need.name,
                    need.serves,
                    tr(lang, Msg::InstallPackage).replace("{p}", need.package)
                )
            });
        }
        let recent = &self.prefs.servers;
        let first = if self.last_server.is_empty() {
            recent.first().cloned().unwrap_or_default()
        } else {
            self.last_server.clone()
        };
        let mut d = Dialog::input(tr(lang, Msg::ConnectAsk).into(), first.clone(), Action::Connect);
        d.lines = lines;
        // The server in a window of its own: both panels on it, as if amber ran there.
        // Unticked each time, so Ctrl+N connects in the active tab, as in Total Commander.
        d.check = Some((tr(lang, Msg::OpenInWindow).into(), false));
        d.icon = Some("network-server");
        if !recent.is_empty() {
            // Up and Down pick one of the servers connected to lately.
            let rows = recent
                .iter()
                .map(|a| Choice {
                    name: a.clone(),
                    icon: "network-server".into(),
                    id: a.clone(),
                    note: String::new(),
                    lead: String::new(),
                })
                .collect();
            let mut choices = Choices::new(rows);
            choices.shown = recent.len().min(CHOICE_ROWS);
            choices.sel = recent.iter().position(|a| *a == first);
            choices.query = first;
            d.choices = Some(choices);
        }
        self.dialog = Some(d);
    }

    /// Mount the server at `line` in a thread; the active panel shows it once mounted.
    fn connect(&mut self, line: &str) {
        let lang = self.lang;
        // "Open in a new window" is for the connection the dialog asked for, not for a
        // later one from the places or "Connect again".
        let window = std::mem::take(&mut self.connect_window);
        if line.trim().is_empty() {
            return;
        }
        if servers::Address::has_password(line) {
            // Not shown back, not kept: the line holds a password.
            self.last_server.clear();
            self.show_error(tr(lang, Msg::PasswordInAddress).into(), Vec::new());
            return;
        }
        self.last_server = line.trim().to_owned();
        let Some(address) = servers::Address::parse(line) else {
            let mut lines = vec![line.trim().to_owned()];
            lines.extend(tr(lang, Msg::ConnectExamples).lines().map(str::to_owned));
            self.show_error(tr(lang, Msg::BadAddress).into(), lines);
            return;
        };
        let tools = servers::Tools::find();
        let Some(how) = tools.how(address.scheme) else {
            let packages = tools.missing_for(address.scheme).join(", ");
            let mut d = Dialog::message(
                tr(lang, Msg::ServerNeeds).replace("{s}", address.scheme.title()),
                vec![tr(lang, Msg::InstallPackage).replace("{p}", &packages)],
            );
            d.icon = Some("dialog-warning");
            self.dialog = Some(d);
            return;
        };
        if let Some(old) = self.connecting.take() {
            old.stop.store(true, Ordering::Relaxed);
        }
        self.connect_id += 1;
        let id = self.connect_id;
        log::info!("server: connecting to {} ({how:?})", address.uri());
        let (replies, answers) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let tx = self.reports.clone();
        self.connecting = Some(Connecting {
            id,
            address: line.trim().to_owned(),
            replies,
            stop: stop.clone(),
            name: address.label(),
            side: self.active,
            window,
        });
        servers::connect(
            address,
            how,
            tools,
            move |event| {
                let _ = tx.send(Report::Server(id, event));
            },
            answers,
            stop,
        );
        self.connecting_dialog();
    }

    /// Unmount the server the active panel is on; panels on it go home first.
    fn disconnect(&mut self) {
        let here = self.panels[self.active].dir.clone();
        let Some((name, dir)) = servers::mounted().into_iter().find(|(_, d)| here.starts_with(d)) else {
            return;
        };
        self.disconnect_named(&name, &dir, None);
    }

    /// Disconnect the server at folder `root`.
    fn disconnect_root(&mut self, root: PathBuf, then_connect: Option<String>) {
        let name = servers::root_of(&root).map_or_else(|| root.display().to_string(), |(_, n)| n);
        self.disconnect_named(&name, &root, then_connect);
    }

    /// Connect again to the server whose connection is gone (at folder `root`), once
    /// its dead mount is gone (else it would count as connected).
    fn reconnect(&mut self, root: PathBuf, address: String) {
        self.disconnect_root(root, Some(address));
    }

    /// Unmount the server at `dir` in a thread (a dead server can keep `gio mount -u` or
    /// `fusermount` waiting); panels on it go home at once.
    fn disconnect_named(&mut self, name: &str, dir: &Path, then_connect: Option<String>) {
        for slot in &mut self.loading {
            if let Some(l) = slot.take_if(|l| l.dir.starts_with(dir)) {
                l.stop.store(true, Ordering::Relaxed);
            }
        }
        let home = self.home.clone().unwrap_or_else(|| PathBuf::from("/"));
        let active = self.active;
        for side in 0..2 {
            if self.panels[side].dir.starts_with(dir) {
                self.active = side;
                self.go(&home);
            }
        }
        self.active = active;
        for p in self.tabs.iter_mut().flatten() {
            if p.dir.starts_with(dir) {
                let _ = p.go(&home, None);
            }
        }
        self.server_addresses.retain(|d, _| !d.starts_with(dir));
        let tx = self.reports.clone();
        let (name, dir) = (name.to_owned(), dir.to_path_buf());
        std::thread::spawn(move || {
            let result = servers::disconnect(&dir, &servers::Tools::find());
            let _ = tx.send(Report::Disconnected {
                name,
                result,
                then_connect,
            });
        });
    }

    /// A server unmounted, or not.
    fn disconnected(&mut self, name: &str, result: Result<(), String>, then_connect: Option<String>) {
        match result {
            Ok(()) => log::info!("server {name} disconnected"),
            Err(e) => {
                self.show_error(
                    tr(self.lang, Msg::CannotDisconnect).replace("{name}", name),
                    vec![e],
                );
                return;
            }
        }
        if let Some(address) = then_connect {
            self.connect(&address);
        }
    }

    /// Read the server's folder `dir` for panel `side` in a thread, then do `then`; after
    /// a moment "Reading…" shows, with a button that stops waiting.
    fn load(&mut self, side: usize, dir: PathBuf, then: Then) {
        log::debug!("panel {side}: reading {}", dir.display());
        // A panel reads one folder at a time; the other panel's reading goes on.
        if let Some(old) = self.loading[side].take() {
            old.stop.store(true, Ordering::Relaxed);
        }
        self.loading_id += 1;
        let id = self.loading_id;
        let stop = Arc::new(AtomicBool::new(false));
        self.loading[side] = Some(Loading {
            id,
            side,
            dir: dir.clone(),
            then,
            stop: stop.clone(),
        });
        let tx = self.reports.clone();
        let hidden = self.panels[side].show_hidden;
        let read = dir.clone();
        std::thread::spawn(move || {
            let entries = panel::list_dir(&read, hidden);
            if !stop.load(Ordering::Relaxed) {
                let _ = tx.send(Report::DirRead { id, entries });
            }
        });
        let _ = self
            .handle
            .insert_source(Timer::from_duration(LOADING_SHOWN), move |_, _, app| {
                if app.dialog.is_none() && app.loading.iter().flatten().any(|l| l.id == id) {
                    let lang = app.lang;
                    let name = draw::home_path(&dir, app.home.as_deref());
                    let mut d =
                        Dialog::message(tr(lang, Msg::ReadingFolder).replace("{name}", &name), Vec::new());
                    d.action = Action::Loading;
                    d.icon = Some("network-server");
                    d.buttons = vec![(tr(lang, Msg::Stop).into(), Press::Cancel)];
                    app.dialog = Some(d);
                    app.redraw();
                }
                TimeoutAction::Drop
            });
    }

    /// A server's folder was read: shown as asked, or why not.
    fn dir_read(&mut self, id: u64, entries: std::io::Result<Vec<Entry>>) {
        let Some(l) = self
            .loading
            .iter_mut()
            .find_map(|slot| slot.take_if(|l| l.id == id))
        else {
            return;
        };
        if self.loading.iter().all(Option::is_none)
            && self.dialog.as_ref().is_some_and(|d| d.action == Action::Loading)
        {
            self.dialog = None;
        }
        let side = l.side;
        match entries {
            Ok(entries) => {
                let p = &mut self.panels[side];
                p.preread = Some((l.dir.clone(), entries));
                let done = match l.then {
                    Then::Go(select) => p.go(&l.dir, select.as_deref()),
                    Then::Reload if p.dir == l.dir => p.reload(),
                    Then::Reload => Ok(()),
                };
                p.preread = None;
                self.free[side] = None;
                if let Err(e) = done {
                    self.show_error(format!("{}: {e}", l.dir.display()), Vec::new());
                }
            }
            Err(e) if servers::gone(&e) => self.connection_gone(&l.dir, &e),
            Err(e) => {
                if matches!(l.then, Then::Reload) {
                    // Gone while shown: up to a folder of the server that is there.
                    log::info!("{}: {e}", l.dir.display());
                    if let Some(parent) = l.dir.parent().filter(|d| servers::root_of(d).is_some()) {
                        self.load(side, parent.to_path_buf(), Then::Go(None));
                    }
                } else {
                    let shown = draw::home_path(&l.dir, self.home.as_deref());
                    self.show_error(format!("{shown}: {e}"), Vec::new());
                }
            }
        }
        self.redraw();
    }

    /// The connection of the server holding `dir` is gone: say so, offer to connect again
    /// or to disconnect.
    fn connection_gone(&mut self, dir: &Path, e: &std::io::Error) {
        let lang = self.lang;
        let Some((root, name)) = servers::root_of(dir) else {
            self.show_error(format!("{}: {e}", dir.display()), Vec::new());
            return;
        };
        log::info!("server {name}: connection gone ({e})");
        // The address connected to: the one whose folder is nearest above `dir` (two
        // folders of one server share a mount), else the shortest one on the mount.
        let on_mount: Vec<_> = self
            .server_addresses
            .iter()
            .filter(|(d, _)| d.starts_with(&root))
            .collect();
        let address = on_mount
            .iter()
            .filter(|(d, _)| dir.starts_with(d))
            .max_by_key(|(d, _)| d.components().count())
            .or_else(|| on_mount.iter().min_by_key(|(d, a)| (d.components().count(), *a)))
            .map_or_else(|| name.clone(), |(_, a)| (*a).clone());
        let mut d = Dialog::message(
            tr(lang, Msg::ConnectionGone).replace("{name}", &name),
            vec![e.to_string()],
        );
        d.action = Action::Gone { root, address };
        d.icon = Some("network-error");
        d.buttons = vec![
            (tr(lang, Msg::Reconnect).into(), Press::Choice(0)),
            (tr(lang, Msg::DisconnectButton).into(), Press::Choice(1)),
            (tr(lang, Msg::Close).into(), Press::Cancel),
        ];
        self.dialog = Some(d);
    }

    /// `address` first in `[amber] servers` (at most `AMBER_SERVERS`).
    fn remember_server(&mut self, address: &str) {
        let mut list = vec![address.to_owned()];
        list.extend(self.prefs.servers.iter().filter(|a| *a != address).cloned());
        list.truncate(jantar_config::AMBER_SERVERS);
        if list == self.prefs.servers {
            return;
        }
        let Some(path) = jantar_config::default_path() else {
            return;
        };
        match jantar_config::edit::ConfigDoc::load(&path)
            .and_then(|mut doc| doc.change(|d| d.set_strings(&["amber", "servers"], &list)))
        {
            Ok(config) => {
                log::info!("servers: {list:?}");
                self.prefs.servers = config.amber.servers;
            }
            Err(e) => log::warn!("[amber] servers: {e}"),
        }
    }

    /// "Connecting to …", with a button that gives up.
    fn connecting_dialog(&mut self) {
        let Some(c) = &self.connecting else {
            return;
        };
        let lang = self.lang;
        let mut d = Dialog::message(tr(lang, Msg::Connecting).replace("{name}", &c.name), Vec::new());
        d.action = Action::Connecting;
        d.icon = Some("network-server");
        d.buttons = vec![(tr(lang, Msg::Stop).into(), Press::Cancel)];
        self.dialog = Some(d);
    }

    /// The mounting thread asks something, or is done.
    fn server_event(&mut self, id: u64, event: servers::Event) {
        let lang = self.lang;
        // A connection given up (Stop, or another begun) may still end later: not this one.
        let Some(c) = self.connecting.as_ref().filter(|c| c.id == id) else {
            return;
        };
        let name = c.name.clone();
        let closing = |app: &mut Self| {
            if app
                .dialog
                .as_ref()
                .is_some_and(|d| matches!(d.action, Action::Connecting | Action::ServerReply))
            {
                app.dialog = None;
            }
        };
        match event {
            servers::Event::Ask(prompt) => {
                let d = match prompt {
                    servers::Prompt::User { default } => Dialog::input(
                        tr(lang, Msg::ServerUser).replace("{name}", &name),
                        default,
                        Action::ServerReply,
                    ),
                    servers::Prompt::Domain { default } => {
                        Dialog::input(tr(lang, Msg::ServerDomain).into(), default, Action::ServerReply)
                    }
                    servers::Prompt::Password => {
                        let mut d = Dialog::input(
                            tr(lang, Msg::ServerPassword).replace("{name}", &name),
                            String::new(),
                            Action::ServerReply,
                        );
                        d.secret = true;
                        d
                    }
                    servers::Prompt::Choice { message, choices } => {
                        let mut lines = message.into_iter();
                        let prompt = lines.next().unwrap_or_else(|| name.clone());
                        let mut d = Dialog::message(prompt, lines.collect());
                        d.action = Action::ServerReply;
                        d.buttons = choices
                            .into_iter()
                            .enumerate()
                            .map(|(i, c)| (c, Press::Choice(i.min(255) as u8)))
                            .collect();
                        d
                    }
                    servers::Prompt::HostKey { fingerprints } => {
                        let mut lines = fingerprints;
                        lines.push(String::new());
                        lines.extend(tr(lang, Msg::HostKeyNote).lines().map(str::to_owned));
                        let mut d =
                            Dialog::message(tr(lang, Msg::HostKeyAsk).replace("{name}", &name), lines);
                        d.action = Action::ServerReply;
                        d.buttons = vec![
                            (tr(lang, Msg::ConnectButton).into(), Press::Choice(0)),
                            (tr(lang, Msg::Cancel).into(), Press::Choice(1)),
                        ];
                        d
                    }
                };
                let mut d = d;
                d.icon = Some("network-server");
                self.dialog = Some(d);
            }
            servers::Event::Done(result) => {
                let Some(c) = self.connecting.take() else {
                    return;
                };
                closing(self);
                match result {
                    Ok(dir) if c.window => {
                        self.server_addresses.insert(dir.clone(), c.address.clone());
                        open_window(&dir);
                        self.remember_server(&c.address);
                    }
                    Ok(dir) => {
                        self.active = c.side;
                        self.server_addresses.insert(dir.clone(), c.address.clone());
                        self.go(&dir);
                        self.remember_server(&c.address);
                    }
                    Err(Some(e)) => {
                        let why = match e.as_str() {
                            "gvfs-fuse" => tr(lang, Msg::InstallPackage).replace("{p}", "gvfs-fuse"),
                            "gvfs-fuse-off" => tr(lang, Msg::GvfsFuseOff).into(),
                            "host key changed" => tr(lang, Msg::HostKeyChanged).into(),
                            _ => e,
                        };
                        self.show_error(tr(lang, Msg::CannotConnect).replace("{name}", &name), vec![why]);
                    }
                    Err(None) => {}
                }
            }
        }
        self.redraw();
    }

    /// The answer of a server's question, back to the mounting thread.
    fn server_reply(&mut self, outcome: Outcome) {
        let Some(c) = &self.connecting else {
            return;
        };
        let reply = match outcome {
            Outcome::Accept(line) => servers::Reply::Text(line),
            Outcome::Choice(i) => servers::Reply::Choice(usize::from(i)),
            Outcome::Cancel | Outcome::Open => servers::Reply::Cancel,
        };
        let cancel = reply == servers::Reply::Cancel;
        let _ = c.replies.send(reply);
        if cancel {
            if let Some(c) = self.connecting.take() {
                c.stop.store(true, Ordering::Relaxed);
            }
        } else {
            self.connecting_dialog();
        }
    }

    fn missing_program(&mut self, program: &str) {
        let lang = self.lang;
        let mut d = Dialog::message(
            tr(lang, Msg::NeedsProgram).replace("{p}", program),
            vec![tr(lang, Msg::InstallHint).into()],
        );
        d.icon = Some("dialog-warning");
        self.dialog = Some(d);
    }

    /// Archive work in a thread, with its progress in the bar.
    pub(crate) fn run_archive(
        &mut self,
        kind: Kind,
        items: usize,
        work: impl FnOnce(&mut Worker, &archive::Tools) + Send + 'static,
    ) {
        if self.job.is_some() {
            return;
        }
        let tx = self.reports.clone();
        let tools = self.tools.clone();
        self.job = Some(ops::start_task(
            kind,
            items,
            move |r| {
                let _ = tx.send(r);
            },
            move |w| work(w, &tools),
        ));
    }

    /// Take the file `inner` of the shown archive out to a folder of its own, then
    /// view it (F3) or open it with its program (Enter).
    fn take_out(&mut self, inner: String, view: bool) {
        let Some(arc) = &self.panels[self.active].arc else {
            return;
        };
        if self.job.is_some() {
            return;
        }
        let (file, format, base) = (arc.file.clone(), arc.format, arc.inner.clone());
        self.taken += 1;
        let which = if view { TEMP_VIEW } else { TEMP_OPEN };
        let dest = match own_temp(which).and_then(|d| {
            let dest = d.join(self.taken.to_string());
            std::fs::create_dir_all(&dest).map(|()| dest)
        }) {
            Ok(dest) => dest,
            Err(e) => {
                self.show_error(
                    format!("{}: {e}", temp_dir(which, std::process::id()).display()),
                    Vec::new(),
                );
                return;
            }
        };
        let name = inner.rsplit('/').next().unwrap_or(&inner).to_string();
        self.after = Some((view, dest.join(name)));
        let pick = Pick {
            wanted: vec![inner],
            base,
        };
        self.run_archive(Kind::Extract, 1, move |w, tools| {
            archive::extract(w, &file, format, tools, &pick, &dest);
        });
    }

    /// F5 in an archive: take out what is marked (or under the cursor).
    fn extract_dialog(&mut self) {
        let a = self.active;
        let Some(arc) = &self.panels[a].arc else {
            return;
        };
        let wanted = self.panels[a].arc_targets();
        let n = wanted.len().to_string();
        let action = Action::Extract {
            file: arc.file.clone(),
            format: arc.format,
            pick: Pick {
                wanted,
                base: arc.inner.clone(),
            },
        };
        let dest = self.panels[1 - a].dir.display().to_string();
        let prompt = tr(self.lang, Msg::ExtractAsk).replace("{n}", &n);
        self.dialog = Some(Dialog::input(prompt, dest, action));
    }

    /// F5 towards an archive: add to it, if it is a ZIP.
    fn zip_add_dialog(&mut self) {
        let a = self.active;
        let Some(arc) = &self.panels[1 - a].arc else {
            return;
        };
        let lang = self.lang;
        if !arc.format.writable() {
            self.show_error(tr(lang, Msg::ReadOnlyArchive).into(), Vec::new());
            return;
        }
        let name = file_name(&arc.file);
        let items = self.panels[a].targets();
        let prompt = tr(lang, Msg::AddToArchive)
            .replace("{n}", &items.len().to_string())
            .replace("{name}", &name);
        let names = Self::names(&items);
        self.ask(prompt, Action::ZipAdd(items), names);
    }

    /// Alt+F5: the name of the new archive, its kind by the ending typed.
    fn pack_dialog(&mut self) {
        let a = self.active;
        let items = self.panels[a].targets();
        let stem = match items.as_slice() {
            [one] if !one.is_dir() => one.file_stem(),
            [one] => one.file_name(),
            _ => self.panels[a].dir.file_name(),
        }
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "archive".into());
        let out = self.panels[1 - a].dir.join(format!("{stem}.zip"));
        let lang = self.lang;
        let prompt = tr(lang, Msg::PackAsk).replace("{n}", &items.len().to_string());
        let mut d = Dialog::input(prompt, out.display().to_string(), Action::Pack(items));
        let endings = archive::pack_endings(&self.tools).join("  ");
        d.lines = vec![tr(lang, Msg::PackHint).replace("{list}", &endings)];
        self.dialog = Some(d);
    }

    fn pack(&mut self, items: Vec<PathBuf>, line: &str) {
        let out = self.resolve(line);
        let lang = self.lang;
        let name = file_name(&out);
        let Some(format) = archive::format_of(&name) else {
            self.show_error(tr(lang, Msg::UnknownArchive).into(), vec![name]);
            return;
        };
        match format {
            Format::SevenZip if self.tools.sevenzip.is_none() => return self.missing_program("7z"),
            Format::Rar if self.tools.rar.is_none() => return self.missing_program("rar"),
            _ => {}
        }
        if items.iter().any(|i| out.starts_with(i)) {
            // Into itself: it would pack its own growing file.
            self.show_error(tr(lang, Msg::Failed).into(), vec![out.display().to_string()]);
            return;
        }
        if out.symlink_metadata().is_ok() {
            if format == Format::Zip && out.is_file() {
                self.run_archive(Kind::Update, items.len(), move |w, _| {
                    archive::zip_update(w, &out, &[], &items, "");
                });
            } else {
                self.show_error(tr(lang, Msg::Exists).into(), vec![name]);
            }
            return;
        }
        self.run_archive(Kind::Pack, items.len(), move |w, tools| {
            archive::pack(w, &items, &out, format, tools);
        });
    }

    /// File > Split file…: into parts of the typed size, in the other panel's folder.
    fn split_dialog(&mut self) {
        let Some(file) = self.current_path() else {
            return;
        };
        let size = file.metadata().map_or(0, |m| m.len());
        let lang = self.lang;
        let dir = self.panels[1 - self.active].dir.display().to_string();
        // The first usual size that gives parts; for a small file about half of it.
        let usual = [
            (4_000_000_000, "4 GB"),
            (700_000_000, "700 MB"),
            (100_000_000, "100 MB"),
            (10_000_000, "10 MB"),
        ];
        let part = usual
            .iter()
            .find(|(p, _)| crate::split::count(size, *p).is_some())
            .map_or_else(|| size.div_ceil(2).to_string(), |(_, t)| (*t).to_string());
        let mut d = Dialog::form(
            tr(lang, Msg::SplitAsk)
                .replace("{name}", &file_name(&file))
                .replace("{size}", &tr::size(lang, size)),
            vec![
                Row::line(tr(lang, Msg::SplitSize), &part),
                Row::line(tr(lang, Msg::SplitTo), &dir),
            ],
            Action::Split(file, size),
            tr(lang, Msg::Split).trim_end_matches('…'),
            tr(lang, Msg::Cancel),
        );
        d.icon = Some("edit-cut");
        self.dialog = Some(d);
        self.dialog_typed();
    }

    fn split(&mut self, file: PathBuf, dir: PathBuf, part: u64) {
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.show_error(format!("{}: {e}", dir.display()), Vec::new());
            return;
        }
        // Nothing is written over; parts of an earlier splitting would get mixed up.
        let there = crate::split::in_the_way(&dir, &file_name(&file));
        if !there.is_empty() {
            self.show_error(tr(self.lang, Msg::Exists).into(), there);
            return;
        }
        self.run_archive(Kind::Split, 1, move |w, _| {
            crate::split::split(w, &file, &dir, part)
        });
    }

    /// File > Join files…: the parts of the one under the cursor, in the other panel's
    /// folder.
    fn join_dialog(&mut self) {
        let Some(file) = self.current_path() else {
            return;
        };
        let lang = self.lang;
        let parts = match crate::split::parts_of(&file) {
            Ok(p) => p,
            Err(problem) => {
                use crate::split::Problem;
                let text = match problem {
                    Problem::Missing(name) => tr(lang, Msg::PartMissing).replace("{name}", &name),
                    Problem::Size { are, should } => tr(lang, Msg::PartsShort)
                        .replace("{are}", &tr::size(lang, are))
                        .replace("{should}", &tr::size(lang, should)),
                    Problem::Failed(e) => e,
                };
                self.show_error(text, Vec::new());
                return;
            }
        };
        let to = self.panels[1 - self.active].dir.join(&parts.name);
        let prompt = tr(lang, Msg::JoinAsk)
            .replace("{n}", &parts.files.len().to_string())
            .replace("{size}", &tr::size(lang, parts.size));
        let hint = if parts.sum.is_some() {
            Msg::JoinChecked
        } else {
            Msg::JoinUnchecked
        };
        let mut d = Dialog::input(prompt, to.display().to_string(), Action::Join(parts));
        d.lines = vec![tr(lang, hint).into()];
        self.dialog = Some(d);
    }

    /// Alt+F9: the whole archive under the cursor (or the one shown) out.
    fn unpack_dialog(&mut self) {
        let a = self.active;
        let (file, format) = match &self.panels[a].arc {
            Some(arc) => (arc.file.clone(), arc.format),
            None => {
                let Some(path) = self.current_path() else {
                    return;
                };
                let Some(format) = archive::format_of(&file_name(&path)) else {
                    return;
                };
                (path, format)
            }
        };
        if !self.tools.can_read(format) {
            self.missing_program(if format == Format::Rar { "unrar" } else { "7z" });
            return;
        }
        let prompt = tr(self.lang, Msg::UnpackAsk).replace("{name}", &file_name(&file));
        let dest = self.panels[1 - a].dir.display().to_string();
        let action = Action::Extract {
            file,
            format,
            pick: Pick::default(),
        };
        self.dialog = Some(Dialog::input(prompt, dest, action));
    }

    fn report(&mut self, report: Report) {
        match report {
            Report::Plugin(crate::plugins::Answer::Preview { plugin, path, lines }) => {
                let quick = self.quick.as_mut().and_then(|q| q.viewer.as_mut());
                for v in self.viewer.iter_mut().chain(quick) {
                    v.previewed(&plugin, &path, lines.clone());
                }
            }
            Report::Quick { what, viewer } => self.quick_read(what, *viewer),
            Report::Plugin(answer) => {
                if let crate::plugins::Answer::Off { plugin } = &answer {
                    let quick = self.quick.as_mut().and_then(|q| q.viewer.as_mut());
                    for v in self.viewer.iter_mut().chain(quick) {
                        v.plugin_off(plugin);
                    }
                }
                self.plugins.answered(answer);
            }
            Report::Progress(progress) => {
                if let Some(job) = &mut self.job {
                    job.progress = progress;
                }
            }
            Report::Conflict {
                source,
                target,
                source_meta,
                target_meta,
            } => self.conflict(&source, &target, (source_meta, target_meta)),
            Report::Size { path, tally, done } => self.counted(&path, tally, done),
            Report::DirSize { path, bytes, done } => self.dir_sized(&path, bytes, done),
            Report::Sums { path, part, done } => self.summed(&path, part, done),
            Report::Found {
                entries,
                scanned,
                done,
            } => self.found(entries, scanned, done),
            Report::Listed {
                side,
                file,
                format,
                inner,
                items,
            } => self.listed(side, file, format, inner, items),
            Report::Duplicates { at, groups } => self.duplicates_at(at, groups),
            Report::Diffed(result) => self.diffed(result),
            Report::Thumb(done) => self.thumbs.done(done),
            Report::Compared { left, right, result } => self.compared(left, right, result),
            Report::Server(id, event) => self.server_event(id, event),
            Report::Disconnected {
                name,
                result,
                then_connect,
            } => self.disconnected(&name, result, then_connect),
            Report::DirRead { id, entries } => self.dir_read(id, entries),
            Report::Picture { path, picture } => {
                // Unless shown another way (hex) since.
                if let Some(v) = &mut self.viewer
                    && v.path == path
                    && matches!(v.body, Body::Loading)
                {
                    v.body = match picture {
                        Ok(p) => Body::Picture(p),
                        Err(e) => Body::Error(e),
                    };
                }
            }
            Report::Finished { errors } => {
                self.job = None;
                if self.dialog.as_ref().is_some_and(|d| d.action == Action::Conflict) {
                    self.dialog = None;
                }
                self.panels.iter_mut().for_each(Panel::forget_sizes);
                let after = self.after.take();
                let dragged = self.dnd_taken(errors.is_empty());
                if after.is_none() && !dragged {
                    self.panels[self.active].marked.clear();
                }
                self.reload();
                if !errors.is_empty() {
                    self.show_error(tr(self.lang, Msg::Failed).into(), errors);
                } else if let Some((view, path)) = after
                    && path.exists()
                {
                    if view {
                        self.view_path(path);
                    } else {
                        open(&path);
                    }
                }
            }
        }
        self.redraw();
    }

    fn key(&mut self, event: &KeyEvent) {
        let sym = event.keysym;
        let (ctrl, alt, shift) = (self.modifiers.ctrl, self.modifiers.alt, self.modifiers.shift);
        if let Some(Action::Shortcuts { waiting }) = self.dialog.as_ref().map(|d| &d.action) {
            self.shortcuts_key(sym, *waiting);
            self.redraw();
            return;
        }
        if self.viewer.is_some() {
            self.viewer_key(sym);
            return;
        }
        if let Some(dialog) = &mut self.dialog {
            // With a line to type, Space is text: Ctrl+Space toggles the check box.
            if sym == Keysym::space && ctrl {
                dialog.toggle_check();
                self.redraw();
                return;
            }
            let paste = matches!(sym, Keysym::v | Keysym::V) && ctrl
                || matches!(sym, Keysym::Insert | Keysym::KP_Insert) && shift;
            if paste {
                if dialog.types() {
                    self.paste_text();
                    self.redraw();
                }
                return;
            }
            if matches!(dialog.action, Action::Columns(_)) && sym == Keysym::space {
                self.toggle_column(None);
                self.redraw();
                return;
            }
            if matches!(dialog.action, Action::Sync { .. }) {
                use crate::sync::Way;
                let way = match sym {
                    Keysym::space => Some(None),
                    Keysym::Left | Keysym::KP_Left => Some(Some(Way::Left)),
                    Keysym::Right | Keysym::KP_Right => Some(Some(Way::Right)),
                    Keysym::Delete | Keysym::KP_Delete => Some(Some(Way::Skip)),
                    _ => None,
                };
                if let Some(way) = way {
                    self.sync_way(None, way);
                    self.redraw();
                    return;
                }
            }
            let key = match sym {
                Keysym::Return | Keysym::KP_Enter => Key::Enter,
                Keysym::Escape => Key::Escape,
                Keysym::BackSpace => Key::Backspace,
                Keysym::Delete | Keysym::KP_Delete => Key::Delete,
                Keysym::Left | Keysym::KP_Left => Key::Left,
                Keysym::Right | Keysym::KP_Right => Key::Right,
                Keysym::Home | Keysym::KP_Home => Key::Home,
                Keysym::End | Keysym::KP_End => Key::End,
                Keysym::ISO_Left_Tab => Key::BackTab,
                Keysym::Tab => Key::Tab,
                Keysym::Up | Keysym::KP_Up => Key::Up,
                Keysym::Down | Keysym::KP_Down => Key::Down,
                Keysym::Page_Up | Keysym::KP_Page_Up => Key::PageUp,
                Keysym::Page_Down | Keysym::KP_Page_Down => Key::PageDown,
                Keysym::u if ctrl => Key::Clear,
                _ => match event.utf8.as_deref() {
                    Some(t) if !ctrl && !t.is_empty() => Key::Text(t),
                    _ => return,
                },
            };
            let outcome = dialog.key(key);
            self.outcome(outcome);
            self.dialog_typed();
            self.redraw();
            return;
        }
        if self.menu.is_some() {
            self.menu_key(sym);
            self.redraw();
            return;
        }
        if self.popup.is_some() {
            self.popup_key(sym);
            self.redraw();
            return;
        }
        if self.path_edit.is_some() {
            if matches!(sym, Keysym::v | Keysym::V) && ctrl {
                self.paste_text();
            } else {
                self.path_key(sym, event.utf8.as_deref(), ctrl);
            }
            self.redraw();
            return;
        }
        if self.filtering && self.filter_key(sym, event.utf8.as_deref(), ctrl || alt) {
            self.redraw();
            return;
        }
        if let Some(cmd) = self.keys.cmd(Chord::new(sym, &self.modifiers)) {
            self.cmd(cmd);
            self.keep_cursor_visible();
            self.redraw();
            return;
        }
        if self.quick_search(sym, event.utf8.as_deref(), ctrl || alt) {
            self.redraw();
            return;
        }
        let page = (self.layout.rows_of(self.active) as isize - 1).max(1);
        match sym {
            Keysym::Escape => {
                if let Some(job) = &self.job {
                    job.stop();
                } else if !self.panel().filter.is_empty() {
                    self.panel().set_filter("");
                }
            }
            Keysym::Up | Keysym::KP_Up => self.panel().move_rows(-1),
            Keysym::Down | Keysym::KP_Down => self.panel().move_rows(1),
            Keysym::Left | Keysym::KP_Left if self.panel().icons => self.panel().move_by(-1),
            Keysym::Right | Keysym::KP_Right if self.panel().icons => self.panel().move_by(1),
            Keysym::Page_Up | Keysym::KP_Page_Up if shift && self.quick.is_some() => {
                self.scroll_quick(-1, true);
            }
            Keysym::Page_Down | Keysym::KP_Page_Down if shift && self.quick.is_some() => {
                self.scroll_quick(1, true);
            }
            Keysym::Page_Up | Keysym::KP_Page_Up => self.panel().move_rows(-page),
            Keysym::Page_Down | Keysym::KP_Page_Down => self.panel().move_rows(page),
            Keysym::Home | Keysym::KP_Home => self.panel().set_cursor(0),
            Keysym::End | Keysym::KP_End => self.panel().set_cursor(usize::MAX),
            Keysym::Tab | Keysym::ISO_Left_Tab => {
                self.filtering = false;
                if !self.single {
                    self.active = 1 - self.active;
                }
            }
            Keysym::BackSpace => self.up(),
            Keysym::space => self.mark_here(),
            _ => return,
        }
        self.keep_cursor_visible();
        self.redraw();
    }

    fn keep_cursor_visible(&mut self) {
        let rows = self.layout.rows_of(self.active);
        self.panel().keep_visible(rows);
    }

    /// Typed letters jump to the first name starting with them; a letter that matches
    /// nothing is not taken. Whether the key was the search's.
    fn quick_search(&mut self, sym: Keysym, utf8: Option<&str>, modified: bool) -> bool {
        if !self.search.is_empty() {
            match sym {
                Keysym::Escape => {
                    self.search.clear();
                    return true;
                }
                Keysym::BackSpace => {
                    self.search.pop();
                    if let Some(i) = self.panels[self.active].find(&self.search.clone()) {
                        self.panel().set_cursor(i);
                    }
                    return true;
                }
                _ => {}
            }
        }
        let typed = utf8.filter(|t| {
            !modified
                && !t.is_empty()
                && t.chars().all(|c| !c.is_control())
                && (*t != " " || !self.search.is_empty())
        });
        let Some(typed) = typed else {
            // Any other key ends the search (and does what it does).
            self.search.clear();
            return false;
        };
        let wanted = format!("{}{typed}", self.search);
        if let Some(i) = self.panels[self.active].find(&wanted) {
            self.search = wanted;
            self.panel().set_cursor(i);
            self.keep_cursor_visible();
        }
        true
    }

    fn menu_key(&mut self, sym: Keysym) {
        let Some(mut open) = self.menu else {
            return;
        };
        let (panels, active, single, busy) = (&self.panels, self.active, self.single, self.job.is_some());
        let tab_count = self.tabs[active].len();
        let enabled = |c| state_of(panels, active, single, busy, tab_count, c).enabled;
        match sym {
            Keysym::Escape | Keysym::F9 | Keysym::F10 => self.menu = None,
            Keysym::Left | Keysym::KP_Left => {
                self.menu = Some(menu::Open::new(open.menu + MENUS.len() - 1, true, enabled));
            }
            Keysym::Right | Keysym::KP_Right => {
                self.menu = Some(menu::Open::new(open.menu + 1, true, enabled));
            }
            Keysym::Up | Keysym::KP_Up => {
                open.item = open.step(open.item, -1, &enabled);
                self.menu = Some(open);
            }
            Keysym::Down | Keysym::KP_Down => {
                open.item = open.step(open.item, 1, &enabled);
                self.menu = Some(open);
            }
            Keysym::Return | Keysym::KP_Enter | Keysym::space => {
                if let Some(cmd) = open.cmd() {
                    self.cmd(cmd);
                    self.keep_cursor_visible();
                }
            }
            _ => {}
        }
    }

    fn stop_repeat(&mut self) {
        if let Some((_, token)) = self.repeating.take() {
            self.handle.remove(token);
        }
    }

    fn drop_target(&self) -> Option<(usize, Option<usize>)> {
        self.dnd.target()
    }

    /// Remember a left press on an entry: it may become a drag.
    fn press_row(&mut self, serial: u32) {
        self.pressed = None;
        if self.dialog.is_some() || self.menu.is_some() || self.popup.is_some() || self.viewer.is_some() {
            return;
        }
        let (x, y) = self.device(self.pointer_at);
        if let Hit::Row { panel, row } = self.layout.hit(x, y) {
            let index = self.panels[panel].top + row;
            if self.panels[panel]
                .entries
                .get(index)
                .is_some_and(|e| !e.is_parent())
            {
                self.pressed = Some((panel, index, self.pointer_at, serial));
            }
        }
    }

    /// Start dragging when the pointer went far enough with the button down.
    fn drag_maybe(&mut self) {
        let Some((panel, index, (x0, y0), serial)) = self.pressed else {
            return;
        };
        let (x, y) = self.pointer_at;
        if (x - x0).hypot(y - y0) < crate::dnd::DRAG_START {
            return;
        }
        self.pressed = None;
        let p = &self.panels[panel];
        let Some(entry) = p.entries.get(index).cloned() else {
            return;
        };
        if let Some(arc) = &p.arc {
            // Out of an archive: they are taken out to a folder of their own when a
            // program asks for them (or straight into our other panel's folder).
            let wanted = if p.marked.contains(&entry.name) {
                p.arc_targets()
            } else {
                vec![archive::join(&arc.inner, &entry.name)]
            };
            self.taken += 1;
            let dest = match own_temp(TEMP_OPEN) {
                Ok(d) => d.join(format!("drag-{}", self.taken)),
                Err(e) => {
                    log::warn!("{}: {e}", temp_dir(TEMP_OPEN, std::process::id()).display());
                    return;
                }
            };
            let files = wanted
                .iter()
                .map(|w| dest.join(w.rsplit('/').next().unwrap_or(w)))
                .collect();
            let pick = Pick {
                wanted,
                base: arc.inner.clone(),
            };
            let drag = crate::dnd::ArcDrag::new(arc.file.clone(), arc.format, pick, dest);
            self.dnd_start(files, (panel, &entry), serial, Some(drag));
            return;
        }
        let files: Vec<PathBuf> = if p.marked.contains(&entry.name) {
            p.targets()
        } else {
            vec![p.dir.join(&entry.name)]
        };
        // Files in the Trash are dragged as they are stored; a drop elsewhere moves
        // them out of it without restoring.
        self.dnd_start(files, (panel, &entry), serial, None);
    }

    pub(crate) fn device(&self, (x, y): (f64, f64)) -> (i32, i32) {
        let s = self.scale_factor();
        ((x * s) as i32, (y * s) as i32)
    }

    fn click(&mut self) {
        if self.viewer.is_some() {
            self.viewer_click();
            return;
        }
        let (x, y) = self.device(self.pointer_at);
        let spot = self.geo.at(x, y);
        self.filtering = false;
        if self.dialog.is_some() {
            let outcome = match spot {
                Spot::Button(i) => self.dialog.as_ref().map(|d| d.press(i)),
                Spot::Check => {
                    if let Some(d) = &mut self.dialog {
                        d.toggle_check();
                    }
                    None
                }
                Spot::Row(i, at) => {
                    if let Some(f) = self.dialog.as_mut().and_then(|d| d.form.as_mut()) {
                        f.click(i, at);
                    }
                    self.dialog_typed();
                    None
                }
                Spot::Field(at) => {
                    if let Some(d) = &mut self.dialog {
                        d.set_caret(at);
                    }
                    None
                }
                Spot::Choice(i)
                    if self
                        .dialog
                        .as_ref()
                        .is_some_and(|d| matches!(d.action, Action::Columns(_))) =>
                {
                    // A click picks the line and shows or hides its column.
                    self.toggle_column(Some(i));
                    None
                }
                Spot::Choice(i)
                    if self
                        .dialog
                        .as_ref()
                        .is_some_and(|d| matches!(d.action, Action::Sync { .. })) =>
                {
                    // The arrow (or a double click) turns the line's way; it never accepts.
                    let lead = self.layout.lh * 2 + (18.0 * self.layout.s) as u32;
                    let on_arrow = self
                        .geo
                        .choices
                        .iter()
                        .find(|(_, j)| *j == i)
                        .is_some_and(|(r, _)| i64::from(x) < i64::from(r.x + lead));
                    let now = Instant::now();
                    let double = self
                        .last_choice
                        .is_some_and(|(j, t)| j == i && now - t < DOUBLE_CLICK);
                    self.last_choice = if double { None } else { Some((i, now)) };
                    if let Some(c) = self.dialog.as_mut().and_then(|d| d.choices.as_mut()) {
                        c.pick(i);
                    }
                    if on_arrow || double {
                        self.sync_way(Some(i), None);
                    }
                    None
                }
                Spot::Choice(i) => {
                    let now = Instant::now();
                    let double = self
                        .last_choice
                        .is_some_and(|(j, t)| j == i && now - t < DOUBLE_CLICK);
                    self.last_choice = if double { None } else { Some((i, now)) };
                    self.dialog.as_mut().and_then(|d| {
                        d.choices.as_mut()?.pick(i);
                        if d.action == Action::Connect {
                            follow_pick(d);
                        }
                        double.then(|| Outcome::Accept(d.input.clone().unwrap_or_default()))
                    })
                }
                _ => None,
            };
            if let Some(outcome) = outcome {
                self.outcome(outcome);
            }
            self.redraw();
            return;
        }
        if self.popup.is_some() {
            match spot {
                Spot::Pop(i) => self.popup_act(i),
                Spot::PopBox => {}
                // A click elsewhere only closes it.
                _ => self.popup = None,
            }
            self.redraw();
            return;
        }
        if let Some(open) = self.menu {
            match spot {
                Spot::Item(i) => {
                    let cmd = open.items().get(i).copied().flatten().map(|it| it.cmd);
                    if let Some(cmd) = cmd {
                        self.cmd(cmd);
                    }
                }
                Spot::Title(i) if i != open.menu => self.menu = Some(menu::Open::new(i, false, |_| true)),
                Spot::Dropdown => {}
                // A click elsewhere only closes the menu.
                _ => self.menu = None,
            }
            self.redraw();
            return;
        }
        if let Spot::Sugg(i) = spot {
            if let Some(e) = &mut self.path_edit {
                e.sel = Some(i);
            }
            self.path_go();
            self.redraw();
            return;
        }
        let on_line = self.layout.hit(x, y);
        if let Some(e) = &self.path_edit
            && on_line != Hit::Path(e.side)
        {
            // A click elsewhere leaves the line as it was.
            self.path_edit = None;
        }
        match spot {
            Spot::Title(i) => {
                self.search.clear();
                self.menu = Some(menu::Open::new(i, false, |_| true));
                self.redraw();
                return;
            }
            Spot::Head(panel, key) => {
                self.active = panel;
                self.sort(panel, key);
                self.redraw();
                return;
            }
            Spot::Column(panel, index) => {
                self.active = panel;
                self.sort_by_column(panel, index);
                self.redraw();
                return;
            }
            Spot::Edge(i) => {
                let Some(edge) = self.geo.edges.get(i).cloned() else {
                    return;
                };
                let now = Instant::now();
                let double = self
                    .last_edge
                    .as_ref()
                    .is_some_and(|(k, t)| *k == edge.key && now - *t < DOUBLE_CLICK);
                if double {
                    self.last_edge = None;
                    self.prefs.widths.remove(&edge.key);
                    self.save_widths();
                } else {
                    self.last_edge = Some((edge.key.clone(), now));
                    self.widening = Some(edge);
                }
                self.redraw();
                return;
            }
            Spot::Tab(panel, i) => {
                self.search.clear();
                self.active = panel;
                self.switch_tab(panel, i);
                self.redraw();
                return;
            }
            Spot::Place(i) => {
                self.search.clear();
                self.place_act(i);
                self.redraw();
                return;
            }
            _ => {}
        }
        self.search.clear();
        match self.layout.hit(x, y) {
            Hit::Row { panel, row } => {
                self.active = panel;
                let index = self.panels[panel].top + row;
                if index >= self.panels[panel].entries.len() {
                    self.last_click = None;
                } else {
                    self.panels[panel].set_cursor(index);
                    let now = Instant::now();
                    let double = self
                        .last_click
                        .is_some_and(|(p, i, t)| p == panel && i == index && now - t < DOUBLE_CLICK);
                    if double {
                        self.last_click = None;
                        self.enter();
                    } else {
                        self.last_click = Some((panel, index, now));
                    }
                }
            }
            Hit::Path(panel) => {
                if self.path_edit.is_some() {
                } else if let Some((side, dir)) = self.geo.crumb(x, y) {
                    let dir = dir.to_path_buf();
                    self.active = side;
                    self.crumb = None;
                    // The cursor on the folder that was left, as with "..".
                    let from = self.panels[side].dir.clone();
                    let select = from
                        .strip_prefix(&dir)
                        .ok()
                        .and_then(|r| r.components().next())
                        .map(|c| c.as_os_str().to_string_lossy().into_owned());
                    log::info!("path line: {} (from {})", dir.display(), from.display());
                    match self.panels[side].go(&dir, select.as_deref()) {
                        Ok(()) => self.free[side] = free_space(&dir),
                        Err(e) => self.show_error(format!("{}: {e}", dir.display()), Vec::new()),
                    }
                } else {
                    self.edit_path(panel, false);
                }
            }
            Hit::Panel(panel) => self.active = panel,
            Hit::Key(cmd) => self.cmd(cmd),
            Hit::Divider => {
                let now = Instant::now();
                if self.last_divider.is_some_and(|t| now - t < DOUBLE_CLICK) {
                    self.last_divider = None;
                    self.split = 0.5;
                } else {
                    self.last_divider = Some(now);
                    self.resizing = true;
                }
            }
            Hit::SideEdge => {
                let now = Instant::now();
                if self.last_side_edge.is_some_and(|t| now - t < DOUBLE_CLICK) {
                    self.last_side_edge = None;
                    self.side_w = draw::SIDEBAR_W;
                } else {
                    self.last_side_edge = Some(now);
                    self.side_resizing = true;
                }
            }
            Hit::Menu | Hit::Side | Hit::Cover | Hit::Nothing => {}
        }
        self.redraw();
    }

    /// Turn the path line of panel `side` into a line to type in, all of it selected
    /// when `all` (typing replaces it).
    fn edit_path(&mut self, side: usize, all: bool) {
        self.search.clear();
        self.active = side;
        let text = draw::edit_path(&self.panels[side], self.home.as_deref());
        let home = self.home.as_deref();
        let recent = self
            .recent
            .iter()
            // A server's folder is not asked (its connection may be gone).
            .filter(|p| servers::root_of(p).is_some() || p.is_dir())
            .map(|p| format!("{}/", draw::home_only(p, home).trim_end_matches('/')))
            .collect();
        self.path_edit = Some(crate::pathbar::PathEdit::new(side, text, all, recent));
    }

    /// A key for the path line being typed in.
    fn path_key(&mut self, sym: Keysym, utf8: Option<&str>, ctrl: bool) {
        use crate::pathbar::Key as K;
        let key = match sym {
            Keysym::Escape => {
                self.path_edit = None;
                return;
            }
            Keysym::Return | Keysym::KP_Enter => {
                self.path_go();
                return;
            }
            Keysym::l | Keysym::L if ctrl => {
                if let Some(e) = &mut self.path_edit {
                    e.all = true;
                }
                return;
            }
            Keysym::BackSpace if ctrl => K::DeleteWord,
            Keysym::w if ctrl => K::DeleteWord,
            Keysym::u if ctrl => K::Clear,
            Keysym::BackSpace => K::Backspace,
            Keysym::Delete | Keysym::KP_Delete => K::Delete,
            Keysym::Left | Keysym::KP_Left => K::Left,
            Keysym::Right | Keysym::KP_Right => K::Right,
            Keysym::Home | Keysym::KP_Home => K::Home,
            Keysym::End | Keysym::KP_End => K::End,
            Keysym::Up | Keysym::KP_Up => K::Up,
            Keysym::Down | Keysym::KP_Down => K::Down,
            Keysym::Tab => K::Tab,
            _ => match utf8 {
                Some(t) if !ctrl && !t.is_empty() => K::Text(t),
                _ => return,
            },
        };
        let Some(mut e) = self.path_edit.take() else {
            return;
        };
        if e.key(key) {
            let side = e.side;
            let hidden = self.panels[side].show_hidden;
            e.suggest(|t| self.resolve_in(side, t), hidden);
        }
        self.path_edit = Some(e);
    }

    /// Enter on the path line: show the folder typed (or picked); a file's folder with
    /// the file under the cursor. What is not there is drawn as an error.
    fn path_go(&mut self) {
        let Some(e) = &self.path_edit else { return };
        let (side, target) = (e.side, e.target().to_string());
        let path = tidy(&self.resolve_in(side, &target));
        self.active = side;
        let result = if path.is_dir() {
            Some(self.panels[side].go(&path, None).map(|()| path.clone()))
        } else if path.is_file()
            && let (Some(dir), Some(name)) = (path.parent(), path.file_name())
        {
            let name = name.to_string_lossy().into_owned();
            Some(self.panels[side].go(dir, Some(&name)).map(|()| dir.to_path_buf()))
        } else {
            None
        };
        match result {
            Some(Ok(dir)) => {
                self.free[side] = free_space(&dir);
                self.path_edit = None;
                self.remember_path(dir);
            }
            Some(Err(err)) => {
                self.path_edit = None;
                self.show_error(format!("{}: {err}", path.display()), Vec::new());
            }
            None => {
                if let Some(e) = &mut self.path_edit {
                    e.bad = true;
                    e.sel = None;
                }
            }
        }
    }

    /// Keep `dir`, gone to from the path line, first among the recent folders.
    fn remember_path(&mut self, dir: PathBuf) {
        self.recent.retain(|p| *p != dir);
        self.recent.insert(0, dir);
        self.recent.truncate(crate::pathbar::RECENT);
        if self.prefs.remember {
            crate::state::store_recent(&self.recent);
        }
    }

    /// The pointer moved with the line before a column's head held.
    fn widen(&mut self) {
        let Some(edge) = &self.widening else { return };
        let (x, _) = self.device(self.pointer_at);
        let w = edge.width_at(x);
        if self.prefs.widths.get(&edge.key) != Some(&w) {
            self.prefs.widths.insert(edge.key.clone(), w);
            self.redraw();
        }
    }

    /// Keep the columns' widths in `[amber] widths` (the whole table, as it is now).
    fn save_widths(&mut self) {
        let Some(path) = jantar_config::default_path() else {
            return;
        };
        let widths = self.prefs.widths.clone();
        let result = jantar_config::edit::ConfigDoc::load(&path).and_then(|mut doc| {
            doc.change(|d| {
                d.remove(&["amber", "widths"]);
                for (key, w) in &widths {
                    d.set(&["amber", "widths", key], i64::from(*w));
                }
            })
        });
        match result {
            Ok(config) => {
                log::info!("column widths: {:?}", config.amber.widths);
                self.prefs.widths = config.amber.widths;
            }
            Err(e) => self.show_error(e, Vec::new()),
        }
    }

    /// The pointer moved with the line between the panels held.
    fn resize(&mut self) {
        let (x, _) = self.device(self.pointer_at);
        let w = self.layout.area_w.max(1) as f32;
        let x = x - self.layout.area_x as i32;
        let split = (x as f32 / w).clamp(draw::SPLIT_MIN, 1.0 - draw::SPLIT_MIN);
        if (split - self.split).abs() > f32::EPSILON {
            self.split = split;
            self.redraw();
        }
    }

    /// The pointer moved with the line right of the sidebar held.
    fn resize_side(&mut self) {
        let width = draw::sidebar_width(self.pointer_at.0 as f32, self.size.0 as f32).round();
        if width != self.side_w {
            self.side_w = width;
            self.redraw();
        }
    }

    /// The cursor: arrows over a line that can be dragged, a text cursor over a path line.
    fn update_shape(&mut self) {
        let (x, y) = self.device(self.pointer_at);
        let over = || {
            if let Some(v) = &self.viewer {
                let text = v.selecting || v.over_text(x, y);
                return if text { Shape::Text } else { Shape::Default };
            }
            let mut lines = self.geo.rows.iter().filter(|(_, _, stops)| !stops.is_empty());
            if self.dialog.is_some()
                && (self
                    .geo
                    .field
                    .as_ref()
                    .is_some_and(|(r, _)| draw::inside(r, x, y))
                    || lines.any(|(r, _, _)| draw::inside(r, x, y)))
            {
                return Shape::Text;
            }
            if self.dialog.is_some() || self.menu.is_some() || self.popup.is_some() {
                return Shape::Default;
            }
            if self.geo.edges.iter().any(|e| draw::inside(&e.rect, x, y)) {
                return Shape::ColResize;
            }
            match self.layout.hit(x, y) {
                Hit::Divider | Hit::SideEdge => Shape::ColResize,
                Hit::Path(_) if self.geo.crumb(x, y).is_some() => Shape::Pointer,
                Hit::Path(_) => Shape::Text,
                Hit::Side if self.geo.places.iter().any(|(r, _)| draw::inside(r, x, y)) => Shape::Pointer,
                _ => Shape::Default,
            }
        };
        let shape = if self.resizing || self.side_resizing || self.widening.is_some() {
            Shape::ColResize
        } else {
            over()
        };
        if shape != self.shape
            && let Some(device) = &self.shape_device
        {
            device.set_shape(self.enter_serial, shape);
            self.shape = shape;
        }
    }

    /// The pointer moved: an open menu follows it.
    fn hover(&mut self) {
        let (x, y) = self.device(self.pointer_at);
        let crumb = if self.dialog.is_none() && self.menu.is_none() && self.popup.is_none() {
            self.geo.crumb(x, y).map(|(side, p)| (side, p.to_path_buf()))
        } else {
            None
        };
        let place = if self.dialog.is_none() && self.menu.is_none() && self.popup.is_none() {
            self.geo
                .places
                .iter()
                .find(|(r, _)| draw::inside(r, x, y))
                .map(|(_, i)| *i)
        } else {
            None
        };
        if place != self.place_hover {
            self.place_hover = place;
            self.redraw();
        }
        if crumb != self.crumb {
            self.crumb = crumb;
            self.redraw();
        }
        if let Some(e) = &mut self.path_edit
            && let Spot::Sugg(i) = self.geo.at(x, y)
            && e.sel != Some(i)
        {
            e.sel = Some(i);
            self.redraw();
            return;
        }
        if let Some(popup) = &mut self.popup {
            if let Spot::Pop(i) = self.geo.at(x, y)
                && popup.sel != Some(i)
            {
                popup.sel = Some(i);
                self.redraw();
            }
            return;
        }
        let Some(open) = self.menu else {
            return;
        };
        let next = match self.geo.at(x, y) {
            Spot::Item(i) => menu::Open {
                item: Some(i),
                ..open
            },
            Spot::Title(i) if i != open.menu => menu::Open::new(i, false, |_| true),
            _ => open,
        };
        if next != open {
            self.menu = Some(next);
            self.redraw();
        }
    }

    /// The right button: the context menu of the entry under the pointer.
    fn right_click(&mut self) {
        if self.dialog.is_some() || self.viewer.is_some() {
            return;
        }
        self.menu = None;
        self.search.clear();
        let (x, y) = self.device(self.pointer_at);
        let at = (x.max(0) as u32, y.max(0) as u32);
        match self.layout.hit(x, y) {
            Hit::Row { panel, row } => {
                let index = self.panels[panel].top + row;
                self.context_menu(at, panel, Some(index));
            }
            Hit::Panel(panel) => self.context_menu(at, panel, None),
            Hit::Side => match self.geo.at(x, y) {
                Spot::Place(i) => self.place_menu(at, i),
                _ => self.popup = None,
            },
            _ => self.popup = None,
        }
        self.redraw();
    }

    fn wheel(&mut self, steps: isize) {
        if self.viewer.is_some() {
            let s = self.scale_factor() as f32;
            let rows = Viewer::rows(self.layout.h, s, &self.look);
            if let Some(v) = &mut self.viewer {
                v.scroll(steps * WHEEL_ROWS, rows);
            }
            self.viewer_select();
            self.redraw();
            return;
        }
        let (x, y) = self.device(self.pointer_at);
        let panel = match self.layout.hit(x, y) {
            Hit::Row { panel, .. } | Hit::Panel(panel) => panel,
            Hit::Cover => {
                self.scroll_quick(steps * WHEEL_ROWS, false);
                self.redraw();
                return;
            }
            _ => return,
        };
        let rows = self.layout.rows_of(panel);
        let by = if self.panels[panel].icons { 1 } else { WHEEL_ROWS };
        self.panels[panel].scroll(steps * by, rows);
        self.redraw();
    }
}

/// Open a file with its program (xdg-open), without waiting for it.
fn open(path: &Path) {
    open_uri(path.as_os_str());
}

/// A disk image the shell can write to a USB stick (.iso, .img).
fn is_disk_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("iso") || e.eq_ignore_ascii_case("img"))
}

/// Hand `path` to the shell, which asks which stick and whether to overwrite it
/// (`jantar-shell msg write-image PATH`).
fn write_image(path: &Path) {
    // Next to amber first (a build tree), else from PATH.
    let shell = std::env::current_exe()
        .ok()
        .and_then(|e| Some(e.parent()?.join("jantar-shell")))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("jantar-shell"));
    match std::process::Command::new(&shell)
        .args(["msg", "write-image"])
        .arg(path)
        .stdout(std::process::Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => log::warn!("{}: {e}", shell.display()),
    }
}

/// A terminal window in `dir`: `$TERMINAL` (Jantar's session sets it), else the first
/// one installed. False when there is none.
fn open_terminal(dir: &Path) -> bool {
    let Some(command) = jantar_xdg::terminal::shell() else {
        return false;
    };
    log::info!("terminal {:?} in {}", command, dir.display());
    let started = std::process::Command::new(&command[0])
        .args(&command[1..])
        .current_dir(dir)
        .env("PWD", dir)
        .spawn();
    match started {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
            true
        }
        Err(e) => {
            log::warn!("{}: {e}", command[0]);
            false
        }
    }
}

/// The lines of the checksums' dialog, with how `typed` compares.
fn sums_lines(lang: Lang, s: &Summing, typed: &str) -> Vec<String> {
    let sums = match &s.done {
        None => return vec![format!("{} {:.0}%", tr(lang, Msg::Counting), s.part * 100.0)],
        Some(Err(e)) => return vec![e.clone()],
        Some(Ok(sums)) => sums,
    };
    let mut lines: Vec<String> = crate::sums::KINDS
        .iter()
        .zip(&sums.all)
        .map(|((kind, _), sum)| format!("{kind}\t{sum}"))
        .collect();
    lines.push(match crate::sums::parse(typed) {
        Some((kind, sum)) if sums.all[kind] == sum => {
            format!("✓ {}", tr(lang, Msg::SumSame)).replace("{kind}", crate::sums::KINDS[kind].0)
        }
        Some((kind, _)) => {
            format!("✗ {}", tr(lang, Msg::SumDiffers)).replace("{kind}", crate::sums::KINDS[kind].0)
        }
        None if typed.trim().is_empty() => tr(lang, Msg::SumHint).into(),
        None => tr(lang, Msg::SumUnknown).into(),
    });
    lines
}

/// Start `program` and leave it running (reaped in a thread).
/// Another amber showing `dir` in both panels (a server's: as if amber ran there).
fn open_window(dir: &Path) {
    let me = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("jantar-amber"));
    log::info!("new window: {}", dir.display());
    let (me, dir) = (
        me.to_string_lossy().into_owned(),
        dir.to_string_lossy().into_owned(),
    );
    spawn_detached(&me, &["--no-remember", &dir, &dir]);
}

/// Whether Jantar's settings are installed: amber also runs on its own (in another
/// desktop), where View > Settings has nothing to open.
fn settings_installed() -> bool {
    static FOUND: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FOUND.get_or_init(|| jantar_config::find_program("jantar-settings", &["jantar-settings"]).is_some())
}

fn spawn_detached(program: &str, args: &[&str]) {
    match std::process::Command::new(program).args(args).spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => log::warn!("{program}: {e}"),
    }
}

fn open_uri(what: impl AsRef<std::ffi::OsStr>) {
    let what = what.as_ref();
    match std::process::Command::new("xdg-open").arg(what).spawn() {
        // Reaped in a thread: xdg-open ends soon, the program it starts lives on.
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => log::warn!("xdg-open {}: {e}", what.to_string_lossy()),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Files taken out of archives to view; removed when amber ends.
const TEMP_VIEW: &str = "amber-view-";
/// Files taken out to open with other programs, which may still read them after
/// amber ends: removed at a later start, once the amber that made them is gone.
const TEMP_OPEN: &str = "amber-open-";

fn temp_dir(which: &str, pid: u32) -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|d| !d.is_empty())
        .map_or_else(std::env::temp_dir, PathBuf::from);
    base.join(format!("{which}{pid}"))
}

/// The folder `which` of this amber, made for the user alone. One that is there already
/// is used only when it is ours, a folder (not a link) and closed to others: in a shared
/// `/tmp` (no `XDG_RUNTIME_DIR`) another user could have made it first.
fn own_temp(which: &str) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    let dir = temp_dir(which, std::process::id());
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => return Ok(dir),
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e),
        Err(_) => {}
    }
    let me = std::fs::metadata("/proc/self")?.uid();
    let m = std::fs::symlink_metadata(&dir)?;
    if m.is_dir() && m.uid() == me && m.mode() & 0o077 == 0 {
        Ok(dir)
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "a folder of the same name belongs to someone else",
        ))
    }
}

/// Remove what ended ambers left (only ours: our folders, not links).
fn clean_temp() {
    use std::os::unix::fs::MetadataExt;
    let Some(base) = temp_dir("", 0).parent().map(Path::to_path_buf) else {
        return;
    };
    let Ok(me) = std::fs::metadata("/proc/self").map(|m| m.uid()) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(&base) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let pid = [TEMP_VIEW, TEMP_OPEN]
            .iter()
            .find_map(|w| name.strip_prefix(w))
            .and_then(|p| p.parse::<u32>().ok());
        let Some(pid) = pid else { continue };
        let ours = entry.metadata().is_ok_and(|m| m.is_dir() && m.uid() == me);
        if ours && !Path::new(&format!("/proc/{pid}")).exists() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// The slot of a shown tab (its panel is in `App::panels`).
/// Lines of the synchronizing list shown at once.
const SYNC_ROWS: usize = 12;

/// One line of the synchronizing list: the way as an arrow, the path, why it differs.
fn sync_row(lang: Lang, d: &crate::sync::Diff) -> Choice {
    use crate::sync::Why;
    let why = match d.why {
        Why::OnlyLeft => Msg::OnlyLeft,
        Why::OnlyRight => Msg::OnlyRight,
        Why::LeftNewer => Msg::LeftNewer,
        Why::RightNewer => Msg::RightNewer,
        Why::Differ => Msg::Differ,
    };
    Choice {
        name: if d.dir {
            format!("{}/", d.rel)
        } else {
            d.rel.clone()
        },
        icon: String::new(),
        id: String::new(),
        note: tr(lang, why).into(),
        lead: d.way.arrow().into(),
    }
}

/// A line of the columns' list: the column, its plugin, ticked when shown.
/// The Size and Modified columns in the columns' list (no plugin's key has no dot).
const BUILTIN_SIZE: &str = "size";
const BUILTIN_DATE: &str = "date";

fn column_row(title: &str, plugin: &str, on: bool) -> Choice {
    Choice {
        name: title.into(),
        icon: String::new(),
        id: String::new(),
        note: plugin.into(),
        lead: tick(on).into(),
    }
}

fn tick(on: bool) -> &'static str {
    if on { "✓" } else { "" }
}

/// The synchronizing dialog's question: how much goes each way.
fn sync_counts(d: &mut Dialog, lang: Lang) {
    if let Action::Sync { diffs, .. } = &d.action {
        let (r, l) = crate::sync::counts(diffs);
        d.prompt = tr(lang, Msg::SyncAsk)
            .replace("{r}", &r.to_string())
            .replace("{l}", &l.to_string());
    }
}

fn placeholder() -> Panel {
    Panel::empty(Path::new("/"), None)
}

fn tab_label(p: &Panel, lang: Lang) -> String {
    if p.found.is_some() {
        return tr(lang, Msg::Results).into();
    }
    if p.in_trash() && p.trash_root.as_deref() == Some(p.dir.as_path()) {
        return tr(lang, Msg::Trash).into();
    }
    p.dir
        .file_name()
        .map_or_else(|| "/".into(), |n| n.to_string_lossy().into_owned())
}

/// The desktop file ID of the program that opens `mime` now, among `apps`.
fn default_app(apps: &[jantar_xdg::apps::App], mime: &str) -> Option<String> {
    jantar_xdg::defaults::opener_for(mime, |id| apps.iter().any(|a| a.id == id))
}

/// The name of the program that opens `mime` now (shown in the properties).
fn opener_name(mime: &str, lang: Lang) -> Option<String> {
    let dirs = jantar_xdg::apps::dirs();
    let find = |id: &str| dirs.iter().map(|d| d.join(id)).find(|p| p.is_file());
    let id = jantar_xdg::defaults::opener_for(mime, |id| find(id).is_some())?;
    jantar_xdg::entry::DesktopEntry::load(&find(&id)?, lang.code()).map(|e| e.name)
}

/// The programs "Open with" lists. Nothing typed: those that open `mime` (all, when none
/// does), the default first; typed: every program matching it, best first.
fn open_choices(
    apps: &[jantar_xdg::apps::App],
    mime: &str,
    default: Option<&str>,
    typed: &str,
    lang: Lang,
) -> Vec<Choice> {
    let row = |a: &jantar_xdg::apps::App| Choice {
        name: a.entry.name.clone(),
        icon: a.entry.icon.clone(),
        id: a.id.clone(),
        note: if default == Some(a.id.as_str()) {
            tr(lang, Msg::DefaultApp).into()
        } else {
            String::new()
        },
        lead: String::new(),
    };
    if !typed.trim().is_empty() {
        return jantar_xdg::apps::search(apps, typed)
            .into_iter()
            .map(row)
            .collect();
    }
    let major = mime.split('/').next().unwrap_or_default();
    let opens = |a: &jantar_xdg::apps::App| {
        default == Some(a.id.as_str())
            || a.entry.mime_types.iter().any(|m| {
                m == mime || m.strip_suffix("/*") == Some(major) || (major == "text" && m == "text/plain")
            })
    };
    let mut rows: Vec<&jantar_xdg::apps::App> = apps.iter().filter(|a| opens(a)).collect();
    if rows.is_empty() {
        rows = apps.iter().collect();
    }
    // Stable: the rest stay in name order.
    rows.sort_by_key(|a| default != Some(a.id.as_str()));
    rows.into_iter().map(row).collect()
}

/// The line over the list: how to use it, or the command the typed line runs.
fn open_with_hint(lang: Lang, path: &Path, typed: &str, choices: &Choices) -> String {
    if typed.trim().is_empty() || !choices.rows.is_empty() {
        return tr(lang, Msg::OpenWithHint).into();
    }
    let shown = typed_entry(typed)
        .and_then(|e| e.command_with(Path::new(""), &[path]))
        .map_or_else(|| typed.trim().to_string(), |c| c.join(" "));
    format!("{}\t{shown}", tr(lang, Msg::RunCommand))
}

/// A typed command as a desktop entry (`%f` and the others work in it).
fn typed_entry(line: &str) -> Option<jantar_xdg::entry::DesktopEntry> {
    let line = line.trim();
    let program = jantar_xdg::entry::split_args(line)?.into_iter().next()?;
    let name = program.rsplit('/').next().unwrap_or(&program).to_string();
    jantar_xdg::entry::DesktopEntry::parse(
        &format!("[Desktop Entry]\nType=Application\nName={name}\nExec={line}\n"),
        "",
    )
}

/// A typed command made the default: a hidden desktop file of the user's for it
/// (`amber-<program>.desktop`), as other file managers do; its ID.
fn own_entry(line: &str, mime: &str) -> std::io::Result<String> {
    let entry = typed_entry(line).ok_or_else(|| std::io::Error::other("bad command"))?;
    let slug: String = entry
        .name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let id = format!("amber-{slug}.desktop");
    let dir = jantar_xdg::dirs::data_home()
        .ok_or_else(|| std::io::Error::other("no home directory"))?
        .join("applications");
    std::fs::create_dir_all(&dir)?;
    let line = line.trim();
    let takes_file = jantar_xdg::entry::split_args(line)
        .is_some_and(|a| a.iter().any(|a| matches!(a.as_str(), "%f" | "%F" | "%u" | "%U")));
    let exec = if takes_file {
        line.to_string()
    } else {
        format!("{line} %f")
    };
    let text = format!(
        "[Desktop Entry]\nType=Application\nName={}\nIcon=application-x-executable\nExec={exec}\nMimeType={mime};\nNoDisplay=true\n",
        entry.name
    );
    std::fs::write(dir.join(&id), text)?;
    Ok(id)
}

/// F4: the file in the default text editor, else in its own program.
fn edit(path: &Path, lang: Lang) {
    let desktop = jantar_xdg::defaults::default_for("text/plain", |id| {
        jantar_xdg::apps::dirs().iter().any(|d| d.join(id).is_file())
    })
    .and_then(|id| {
        jantar_xdg::apps::dirs()
            .into_iter()
            .map(|d| d.join(&id))
            .find(|p| p.is_file())
    });
    let command = desktop.as_deref().and_then(|d| {
        let entry = jantar_xdg::entry::DesktopEntry::load(d, lang.code())?;
        let mut cmd = entry.command(d)?;
        cmd.push(path.to_string_lossy().into_owned());
        Some(cmd)
    });
    let Some((program, args)) = command.as_deref().and_then(|c| c.split_first()) else {
        open(path);
        return;
    };
    match std::process::Command::new(program).args(args).spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => {
            log::warn!("{program}: {e}");
            open(path);
        }
    }
}

/// Removable and other mounted drives: what is mounted under /media, /run/media and /mnt.
fn mounted_drives() -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string("/proc/self/mountinfo") else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = text
        .lines()
        .filter_map(|l| l.split(' ').nth(4))
        .map(unescape_mount)
        .filter(|m| {
            ["/media/", "/run/media/", "/mnt/"]
                .iter()
                .any(|p| m.starts_with(p))
        })
        .map(PathBuf::from)
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Mount points of network file systems (NFS, SMB, sshfs, …), from mountinfo.
fn network_mounts() -> std::collections::HashSet<PathBuf> {
    let Ok(text) = std::fs::read_to_string("/proc/self/mountinfo") else {
        return Default::default();
    };
    network_in(&text)
}

fn network_in(mountinfo: &str) -> std::collections::HashSet<PathBuf> {
    mounts_in(mountinfo)
        .into_iter()
        .filter(|(_, kind)| !local_kind(kind))
        .map(|(point, _)| point)
        .collect()
}

/// Mount points and their file systems' types, from mountinfo.
fn mounts_in(mountinfo: &str) -> Vec<(PathBuf, String)> {
    mountinfo
        .lines()
        .filter_map(|l| {
            let point = l.split(' ').nth(4)?;
            // The file system's type comes after the " - " separator.
            let kind = l.split(" - ").nth(1)?.split(' ').next()?;
            Some((PathBuf::from(unescape_mount(point)), kind.to_owned()))
        })
        .collect()
}

/// File systems on this computer's own disks or memory. Any other type (NFS, SMB,
/// sshfs, s3fs, davfs, …) may hang when its server stops answering, so amber reads
/// nothing there on the window's thread.
fn local_kind(kind: &str) -> bool {
    const LOCAL: [&str; 29] = [
        "ext2", "ext3", "ext4", "xfs", "btrfs", "bcachefs", "f2fs", "jfs", "reiserfs", "nilfs2", "zfs",
        "vfat", "msdos", "exfat", "ntfs", "ntfs3", "fuseblk", "hfs", "hfsplus", "apfs", "udf", "iso9660",
        "squashfs", "erofs", "overlay", "tmpfs", "ramfs", "devtmpfs", "proc",
    ];
    LOCAL.contains(&kind)
}

/// Whether `path` lies on a file system that is not local (see [`local_kind`]).
fn on_network(path: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string("/proc/self/mountinfo") else {
        return false;
    };
    on_network_in(&text, path)
}

fn on_network_in(mountinfo: &str, path: &Path) -> bool {
    mounts_in(mountinfo)
        .into_iter()
        .filter(|(point, _)| path.starts_with(point))
        .max_by_key(|(point, _)| point.as_os_str().len())
        .is_some_and(|(_, kind)| !local_kind(&kind))
}

/// Mount points in mountinfo have spaces and such as octal escapes (`\040`).
pub(crate) fn unescape_mount(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && let Some(oct) = s.get(i + 1..i + 4)
            && let Ok(v) = u8::from_str_radix(oct, 8)
        {
            out.push(v);
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `s` with its first letter in upper case.
fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// The name of user or group `id` from `/etc/passwd` or `/etc/group`, else the number.
fn id_name(file: &str, id: u32) -> String {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|t| {
            t.lines().find_map(|l| {
                let mut f = l.split(':');
                let name = f.next()?;
                (f.nth(1)?.parse::<u32>().ok()? == id).then(|| name.to_string())
            })
        })
        .unwrap_or_else(|| id.to_string())
}

fn case_name(case: rename::Case) -> Msg {
    match case {
        rename::Case::Same => Msg::CaseSame,
        rename::Case::Lower => Msg::CaseLower,
        rename::Case::Upper => Msg::CaseUpper,
        rename::Case::First => Msg::CaseFirst,
        rename::Case::Words => Msg::CaseWords,
    }
}

/// What the form of the Ctrl+M dialog says.
fn rule_of(form: Option<&Form>) -> rename::Rule {
    let Some(f) = form else {
        return rename::Rule::default();
    };
    rename::Rule {
        mask: f.text(0).into(),
        find: f.text(1).into(),
        replace: f.text(2).into(),
        regex: f.on(3),
        case: rename::Case::ALL[f.picked(4).min(rename::Case::ALL.len() - 1)],
    }
}

/// The search form (Alt+F7), empty.
fn search_rows(lang: Lang) -> Vec<Row> {
    let line = |msg, text| Row::line(tr(lang, msg), text);
    vec![
        line(Msg::FormNames, "*"),
        line(Msg::FormText, ""),
        line(Msg::FormSizeFrom, ""),
        line(Msg::FormSizeTo, ""),
        line(Msg::FormDateFrom, ""),
        line(Msg::FormDateTo, ""),
        Row::tick(tr(lang, Msg::FormRegexNames), false),
        Row::tick(tr(lang, Msg::FormRegexText), false),
    ]
}

/// The search [`search_rows`] ask for, from `root`, and what to call it; the error of the
/// first row filled in wrong.
fn search_of(lang: Lang, f: &Form, root: PathBuf, hidden: bool) -> Result<(ops::Search, String), String> {
    let bad = |msg: Msg, text: &str| tr(lang, msg).replace("{text}", text);
    let names = f.text(0).trim();
    let text = f.text(1);
    let size = |i: usize| match f.text(i).trim() {
        "" => Ok(None),
        t => query::size(t).map(Some).ok_or_else(|| bad(Msg::BadSize, t)),
    };
    let now = jiff::Timestamp::now().as_second();
    let time = |i: usize, end: bool| match f.text(i).trim() {
        "" => Ok(None),
        t => query::moment(t, end, now)
            .map(Some)
            .ok_or_else(|| bad(Msg::BadDate, t)),
    };
    let search = ops::Search {
        names: match names {
            "" => ops::Names::All,
            n if f.on(6) => ops::Names::Regex(query::regex(n).map_err(|e| bad(Msg::BadRegex, &e))?),
            n => ops::Names::Masks(n.into()),
        },
        text: match text {
            "" => ops::Holds::Anything,
            t if f.on(7) => ops::Holds::Regex(query::bytes_regex(t).map_err(|e| bad(Msg::BadRegex, &e))?),
            t => ops::Holds::Text(t.into()),
        },
        size: (size(2)?, size(3)?),
        time: (time(4, false)?, time(5, true)?),
        root,
        hidden,
        flat: false,
    };
    let mut what = if names.is_empty() { "*" } else { names }.to_string();
    if !text.is_empty() {
        what += &format!(" „{text}”");
    }
    for (from, to) in [(2, 3), (4, 5)] {
        let (from, to) = (f.text(from).trim(), f.text(to).trim());
        if !from.is_empty() || !to.is_empty() {
            what += &format!(" · {from} … {to}");
        }
    }
    Ok((search, what))
}

/// The lines of the Ctrl+M dialog: what is wrong, the first renames, the tokens.
fn rename_preview(lang: Lang, items: &[PathBuf], rule: &rename::Rule) -> Vec<String> {
    const SHOWN: usize = 6;
    let (moves, problem) = rename::plan(items, rule);
    let mut lines = Vec::new();
    if let Some(p) = problem {
        let (msg, name) = match p {
            rename::Problem::Invalid(n) => (Msg::BadName, n),
            rename::Problem::Twice(n) => (Msg::NameTwice, n),
            rename::Problem::Taken(n) => (Msg::NameTaken, n),
            rename::Problem::Regex(e) => (Msg::BadRegex, e),
        };
        let told = tr(lang, msg).replace("{name}", &name).replace("{text}", &name);
        lines.push(format!("✗ {told}"));
    }
    for (path, new) in moves.iter().take(SHOWN) {
        let old = path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
        lines.push(format!("{old}  →  {new}"));
    }
    if moves.len() > SHOWN {
        lines.push(tr(lang, Msg::AndMore).replace("{n}", &(moves.len() - SHOWN).to_string()));
    }
    // The tokens in lines as wide as the dialog.
    let mut line = String::new();
    for part in tr(lang, Msg::RenameHint).split(", ") {
        if !line.is_empty() && line.chars().count() + part.chars().count() > 58 {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line += ", ";
        }
        line += part;
    }
    lines.push(line);
    lines
}

/// A search (Alt+F7) running: what it found so far, for panel `side`.
struct Searching {
    stop: Arc<AtomicBool>,
    side: usize,
    /// The panel's folder, that the names found are in.
    dir: PathBuf,
    hidden: bool,
    what: String,
    /// All the files from the subfolders, not a search.
    flat: bool,
    /// It stops at this many.
    limit: usize,
    entries: Vec<Entry>,
    scanned: usize,
}

/// The checksums being counted, or shown.
struct Summing {
    stop: Arc<AtomicBool>,
    part: f32,
    done: Option<Result<crate::sums::Sums, String>>,
}

/// Whether `cmd` can be used now, and its tick in the menu.
fn state_of(
    panels: &[Panel; 2],
    active: usize,
    single: bool,
    busy: bool,
    tabs: usize,
    cmd: Cmd,
) -> menu::State {
    let p = &panels[active];
    let other = &panels[1 - active];
    if p.arc.is_some()
        && let Some(enabled) = arc_state(p, other, busy, cmd)
    {
        return menu::State {
            enabled,
            checked: None,
        };
    }
    let in_trash = p.in_trash();
    // Search results: no new folders or pasting there, renaming in their own folders.
    let results = p.found.is_some();
    let at_trash_root = in_trash && p.trash_root.as_deref() == Some(p.dir.as_path());
    let has_targets = !p.targets().is_empty();
    let on_entry = p.current().is_some_and(|e| !e.is_parent());
    let on_file = p.current().is_some_and(|e| !e.is_parent() && !e.dir);
    let sorted = |k: SortKey| Some(p.sort.key == k);
    let (enabled, checked) = match cmd {
        Cmd::Rename => (on_entry && !in_trash && !results, None),
        Cmd::View | Cmd::Properties => (on_entry, None),
        Cmd::Perms => (has_targets && !in_trash, None),
        Cmd::MultiRename => (has_targets && !in_trash, None),
        Cmd::Edit | Cmd::OpenWith => (on_file && !in_trash, None),
        Cmd::WriteImage => (
            on_file && !in_trash && p.current().is_some_and(|e| is_disk_image(Path::new(&e.name))),
            None,
        ),
        Cmd::Compare => (!single, None),
        // Two folders on the disk (not archives, search results or the Trash).
        Cmd::Sync => (
            !single
                && !busy
                && panels
                    .iter()
                    .all(|q| q.arc.is_none() && q.found.is_none() && !q.in_trash()),
            None,
        ),
        Cmd::CloseTab | Cmd::NextTab | Cmd::PrevTab => (tabs > 1, None),
        Cmd::ListView => (true, Some(!p.icons)),
        Cmd::Icons => (true, Some(p.icons)),
        Cmd::Copy => (has_targets && !busy, None),
        // Into an archive only by copying (to a ZIP).
        Cmd::Move => (has_targets && !busy && other.arc.is_none(), None),
        Cmd::Trash => (has_targets && !busy, None),
        Cmd::Pack => (has_targets && !busy && !in_trash, None),
        Cmd::Unpack => (
            on_file && !busy && p.current().is_some_and(|e| archive::format_of(&e.name).is_some()),
            None,
        ),
        Cmd::ClipCopy => (has_targets, None),
        Cmd::ClipCut => (has_targets && !in_trash, None),
        Cmd::Search => (!busy, None),
        Cmd::AllFiles => (!busy && !in_trash, Some(p.flat)),
        Cmd::Duplicates => (!busy && !in_trash, None),
        Cmd::NewFolder | Cmd::NewFile | Cmd::Paste => (!in_trash && !results, None),
        Cmd::Checksums => (on_file, None),
        Cmd::Split => (on_file && !busy && !in_trash, None),
        Cmd::Join => (
            on_file
                && !busy
                && !in_trash
                && p.current()
                    .is_some_and(|e| crate::split::number(&e.name).is_some()),
            None,
        ),
        Cmd::FolderSizes => (p.entries.iter().any(|e| e.dir && !e.is_parent()), None),
        Cmd::Back => (!p.back.is_empty(), None),
        Cmd::Forward => (!p.forward.is_empty(), None),
        Cmd::Restore => (at_trash_root && has_targets, None),
        Cmd::Delete => (in_trash && has_targets && !busy, None),
        Cmd::EmptyTrash => (!busy && !jantar_xdg::trash::is_empty(), None),
        Cmd::SortName => (true, sorted(SortKey::Name)),
        Cmd::SortExt => (true, sorted(SortKey::Ext)),
        Cmd::SortDate => (true, sorted(SortKey::Date)),
        Cmd::SortSize => (true, sorted(SortKey::Size)),
        Cmd::Hidden => (true, Some(p.show_hidden)),
        Cmd::Panels => (true, Some(!single)),
        Cmd::Settings => (settings_installed(), None),
        _ => (true, None),
    };
    menu::State { enabled, checked }
}

/// What a panel showing an archive changes: `None` for what works as anywhere
/// (moving about, marking, sorting, tabs).
fn arc_state(p: &Panel, other: &Panel, busy: bool, cmd: Cmd) -> Option<bool> {
    let writable = p.arc.as_ref().is_some_and(|a| a.format.writable());
    let has_targets = !p.arc_targets().is_empty();
    let on_file = p.current().is_some_and(|e| !e.is_parent() && !e.dir);
    Some(match cmd {
        Cmd::View => on_file && !busy,
        Cmd::Copy => has_targets && !busy && other.arc.is_none(),
        // Says why not (F6 is only copying out of an archive).
        Cmd::Move => has_targets,
        Cmd::Trash => has_targets && writable && !busy,
        Cmd::Unpack => !busy,
        Cmd::Edit
        | Cmd::OpenWith
        | Cmd::WriteImage
        | Cmd::Properties
        | Cmd::Perms
        | Cmd::Rename
        | Cmd::MultiRename
        | Cmd::NewFolder
        | Cmd::NewFile
        | Cmd::Checksums
        | Cmd::Split
        | Cmd::Join
        | Cmd::CompareFiles
        | Cmd::FolderSizes
        | Cmd::Pack
        | Cmd::ClipCopy
        | Cmd::ClipCut
        | Cmd::Paste
        | Cmd::Search
        | Cmd::AllFiles
        | Cmd::Duplicates
        | Cmd::AddFavourite
        | Cmd::Restore
        | Cmd::Delete => false,
        _ => return None,
    })
}

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &WlSurface,
        factor: i32,
    ) {
        // Not the scale of a drag's label over another monitor.
        if self.fractional.is_none() && surface == self.window.wl_surface() {
            self.set_scale(factor.max(1) as u32 * 120);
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

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlSurface, _: u32) {
        self.waiting_frame = false;
        if self.dirty {
            self.draw();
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
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
        self.exit = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &Window,
        configure: WindowConfigure,
        _: u32,
    ) {
        self.size = match configure.new_size {
            (Some(w), Some(h)) => (w.get(), h.get()),
            _ if self.size.0 == 0 => DEFAULT_SIZE,
            _ => self.size,
        };
        self.configured = true;
        // A configure always gets a new buffer (also while waiting for a frame).
        self.waiting_frame = false;
        self.draw();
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
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            match self.seat_state.get_keyboard(qh, &seat, None) {
                Ok(k) => self.keyboard = Some(k),
                Err(e) => log::warn!("keyboard: {e}"),
            }
        }
        if capability == Capability::Pointer {
            self.dnd.add_seat(qh, &seat);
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
            self.stop_repeat();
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
        _: &WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlKeyboard, _: &WlSurface, _: u32) {
        self.stop_repeat();
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        serial: u32,
        event: KeyEvent,
    ) {
        self.dnd.serial = serial;
        self.stop_repeat();
        self.key(&event);
        if let Some((delay, interval)) = self.repeat_info
            && is_repeating(event.keysym)
            && !self.modifiers.alt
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

/// Keys that repeat when held: moving and typing, not commands (F8 held would ask
/// again and again).
fn is_repeating(sym: Keysym) -> bool {
    matches!(
        sym,
        Keysym::Up
            | Keysym::Down
            | Keysym::Page_Up
            | Keysym::Page_Down
            | Keysym::Left
            | Keysym::Right
            | Keysym::KP_Up
            | Keysym::KP_Down
            | Keysym::KP_Left
            | Keysym::KP_Right
            | Keysym::Insert
            | Keysym::BackSpace
    ) || sym.key_char().is_some_and(|c| !c.is_control())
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
            self.pointer_at = event.position;
            match &event.kind {
                PointerEventKind::Enter { serial } => {
                    if self.shape_device.is_none()
                        && let Some(shapes) = &self.shapes
                    {
                        self.shape_device = Some(shapes.get_shape_device(pointer, &self.qh));
                    }
                    self.enter_serial = *serial;
                    self.shape = Shape::Default;
                    if let Some(device) = &self.shape_device {
                        device.set_shape(*serial, Shape::Default);
                    }
                    self.update_shape();
                }
                PointerEventKind::Press { button, serial, .. } if *button == BTN_LEFT => {
                    self.dnd.serial = *serial;
                    self.click();
                    if !self.resizing && !self.side_resizing && self.widening.is_none() {
                        self.press_row(*serial);
                    }
                }
                PointerEventKind::Release { button, .. } if *button == BTN_LEFT => {
                    self.pressed = None;
                    if let Some(v) = &mut self.viewer {
                        v.selecting = false;
                    }
                    if std::mem::take(&mut self.resizing) {
                        // The percentage on the line goes away.
                        self.redraw();
                    }
                    self.side_resizing = false;
                    if self.widening.take().is_some() {
                        self.save_widths();
                    }
                    self.update_shape();
                }
                PointerEventKind::Press { button, .. } if *button == BTN_RIGHT => self.right_click(),
                PointerEventKind::Motion { .. } => {
                    if self.resizing {
                        self.resize();
                    } else if self.side_resizing {
                        self.resize_side();
                    } else if self.widening.is_some() {
                        self.widen();
                    } else if self.viewer.is_some() {
                        self.viewer_select();
                    } else {
                        self.drag_maybe();
                        self.hover();
                    }
                    self.update_shape();
                }
                PointerEventKind::Leave { .. } => {
                    self.pressed = None;
                    if let Some(v) = &mut self.viewer {
                        v.selecting = false;
                    }
                    if std::mem::take(&mut self.resizing) {
                        // The percentage on the line goes away.
                        self.redraw();
                    }
                    self.side_resizing = false;
                    if self.widening.take().is_some() {
                        self.save_widths();
                    }
                }
                PointerEventKind::Axis { vertical, .. } => {
                    let steps = if vertical.discrete != 0 {
                        vertical.discrete as isize
                    } else {
                        (vertical.absolute / 10.0) as isize
                    };
                    if steps != 0 {
                        self.wheel(steps);
                    }
                }
                _ => {}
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

/// User data for wp_fractional_scale_v1: the window's preferred scale.
pub struct FractionalScale;

impl Dispatch2<WpFractionalScaleV1, App> for FractionalScale {
    fn event(
        &self,
        app: &mut App,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            app.set_scale(scale);
        }
    }
}

/// `path` written out plainly: no trailing slash, no "." and ".." taken off with the
/// folder before it (by the text, not following links), as a typed path should show.
fn tidy(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !out.pop() && !out.has_root() {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_mounts_by_their_type() {
        let info = "36 35 8:17 / /media/ola/PENDRIVE rw,nosuid shared:1 - vfat /dev/sdb1 rw\n\
                    40 35 0:52 / /mnt/nas\\040foto rw shared:2 - cifs //nas/foto rw\n\
                    41 35 0:53 / /mnt/kopie rw shared:3 - fuse.sshfs ola@host:/ rw\n";
        let remote = network_in(info);
        assert!(remote.contains(Path::new("/mnt/nas foto")));
        assert!(remote.contains(Path::new("/mnt/kopie")));
        assert!(!remote.contains(Path::new("/media/ola/PENDRIVE")));
        // Types not known to be local count as remote too.
        let more = "50 35 0:60 / /mnt/s3 rw shared:4 - fuse.s3fs s3fs rw\n";
        assert!(network_in(more).contains(Path::new("/mnt/s3")));
    }

    #[test]
    fn a_path_is_on_the_mount_nearest_to_it() {
        let info = "1 0 8:2 / / rw shared:1 - ext4 /dev/sda2 rw\n\
                    2 1 0:40 / /mnt/nas rw shared:2 - nfs4 nas:/srv rw\n\
                    3 2 8:17 / /mnt/nas/usb rw shared:3 - vfat /dev/sdb1 rw\n";
        assert!(!on_network_in(info, Path::new("/home/ola/a.txt")));
        assert!(on_network_in(info, Path::new("/mnt/nas/photos")));
        assert!(!on_network_in(info, Path::new("/mnt/nas/usb/x")));
        assert!(!on_network_in(info, Path::new("/mnt/nasty")));
    }

    #[test]
    fn typed_paths_tidied() {
        assert_eq!(tidy(Path::new("/a/b/")), PathBuf::from("/a/b"));
        assert_eq!(tidy(Path::new("/a/./b/../c")), PathBuf::from("/a/c"));
        assert_eq!(tidy(Path::new("/")), PathBuf::from("/"));
        assert_eq!(tidy(Path::new("/..")), PathBuf::from("/"));
    }

    #[test]
    fn open_with_list() {
        let dir = std::env::temp_dir().join(format!("amber-open-with-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let app = |id: &str, name: &str, mime: &str| {
            let text =
                format!("[Desktop Entry]\nType=Application\nName={name}\nExec={id} %f\nMimeType={mime}\n");
            std::fs::write(dir.join(format!("{id}.desktop")), text).expect("write");
        };
        app("view", "Viewer", "image/png;");
        app("paint", "Paint", "image/*;");
        app("edit", "Editor", "text/plain;");
        app("web", "Browser", "text/html;");
        let apps = jantar_xdg::apps::scan_dirs(std::slice::from_ref(&dir), "", &[]);
        let _ = std::fs::remove_dir_all(&dir);
        let ids = |rows: Vec<Choice>| rows.into_iter().map(|c| c.id).collect::<Vec<_>>();
        let lang = Lang::detect();
        let png = open_choices(&apps, "image/png", Some("view.desktop"), "", lang);
        assert!(!png[0].note.is_empty());
        assert_eq!(ids(png), ["view.desktop", "paint.desktop"]);
        assert_eq!(
            ids(open_choices(&apps, "text/x-csrc", None, "", lang)),
            ["edit.desktop"]
        );
        assert_eq!(ids(open_choices(&apps, "audio/ogg", None, "", lang)).len(), 4);
        assert_eq!(
            ids(open_choices(&apps, "image/png", None, "brow", lang)),
            ["web.desktop"]
        );
        let none = Choices::new(open_choices(&apps, "image/png", None, "mytool %f", lang));
        let hint = open_with_hint(lang, Path::new("/t/a.png"), "mytool -x %f", &none);
        assert!(hint.ends_with("\tmytool -x /t/a.png"), "{hint}");
    }
}
