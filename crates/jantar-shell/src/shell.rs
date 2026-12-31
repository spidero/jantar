//! Wayland connection, globals, outputs, seat and the event loop.

use std::collections::HashMap;
use std::io::{self, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use jantar_config::Config;
use jantar_xdg::apps::App;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_registry,
    dispatch2::Dispatch2,
    error::GlobalError,
    globals::{GlobalData, ProvidesBoundGlobal},
    output::{OutputHandler, OutputInfo, OutputState},
    reexports::{
        calloop::{
            EventLoop, Interest, LoopHandle, Mode, PostAction, Readiness, RegistrationToken,
            channel::{self, Channel},
            generic::{Generic, NoIoDrop},
            ping::make_ping,
            timer::{TimeoutAction, Timer},
        },
        calloop_wayland_source::WaylandSource,
        client::{
            Connection, Proxy, QueueHandle,
            globals::{GlobalList, registry_queue_init},
            protocol::{
                wl_buffer::WlBuffer, wl_keyboard::WlKeyboard, wl_output::WlOutput, wl_pointer::WlPointer,
                wl_seat::WlSeat, wl_subcompositor::WlSubcompositor, wl_surface::WlSurface,
            },
        },
        protocols::wp::{
            alpha_modifier::v1::client::wp_alpha_modifier_v1::WpAlphaModifierV1,
            cursor_shape::v1::client::wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1},
            fractional_scale::v1::client::{
                wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
                wp_fractional_scale_v1::{self, WpFractionalScaleV1},
            },
            single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1,
            viewporter::client::wp_viewporter::WpViewporter,
        },
        protocols::xdg::shell::client::xdg_wm_base::XdgWmBase,
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers, RepeatInfo},
        pointer::{PointerEvent, PointerEventKind, PointerHandler, cursor_shape::CursorShapeManager},
    },
    shell::{
        WaylandSurface,
        wlr_layer::{LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure},
        xdg::popup::{Popup, PopupConfigure, PopupHandler},
    },
    shm::{Shm, ShmHandler},
};

use crate::plugins::Place;
use jantar_config::{Edge, Outputs, Seen, Transition, WallpaperMode};

use crate::appmenu::{self, AppMenu};
use crate::battery;
use crate::desktop::{self, tiles};
use crate::idle;
use crate::inhibit;
use crate::ipc;
use crate::loader::{self, Loader};
use crate::menu::Opener;
use crate::menu::{Action, ContextMenu, Parent, Placement};
use crate::network;
use crate::panel::{self, Env, Panel};
use crate::plugins;
use crate::session;
use crate::sleep;
use crate::slideshow::Slideshow;
use crate::spawn;
use crate::timechange::TimeChange;
use crate::toplevels;
use crate::tr::{self, Lang, Msg, tr};
use crate::volume_popup::Press;
use crate::wallpaper::Wallpaper;
use crate::widgets;
use crate::workspaces;
use crate::{bubbles, notifications, tray, volume};
use jantar_config::watch::ConfigWatcher;

#[path = "dnd.rs"]
mod dnd;
#[path = "vpn_import.rs"]
mod vpn_import;
#[path = "write_image.rs"]
mod write_image;

/// The mixer the volume popup opens (when it is installed).
/// The brightness keys' and the wheel's step (percent).
/// Kept free above and under a popup that fits itself to the screen.
const POPUP_AIR: u32 = 8;
const BRIGHT_STEP: i32 = 5;
/// How long the on-screen display stays after the last key.
const OSD_TIME: Duration = Duration::from_millis(1500);
/// How long a window without an icon of its own is looked at again for one (its X11 icon).
const TASK_ICON_WAIT: Duration = Duration::from_secs(10);

/// Which worker's answer the on-screen display is waiting for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OsdWait {
    Volume,
    Brightness,
}

const MIXER: &str = "org.pulseaudio.pavucontrol.desktop";

/// Error shown when the compositor lacks something we cannot work without.
#[derive(Debug)]
pub struct StartError(pub String);

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Bound protocol objects shared by all surfaces.
pub struct Globals {
    pub compositor: CompositorState,
    pub layer_shell: LayerShell,
    pub shm: Shm,
    pub viewporter: Option<WpViewporter>,
    pub single_pixel: Option<WpSinglePixelBufferManagerV1>,
    pub fractional_scale: Option<WpFractionalScaleManagerV1>,
    /// Both needed for the slideshow crossfade.
    pub subcompositor: Option<WlSubcompositor>,
    pub alpha_modifier: Option<WpAlphaModifierV1>,
    /// Popups (context menus); without it there are no menus.
    pub xdg_shell: Option<WmBase>,
    pub cursor_shape: Option<CursorShapeManager>,
}

/// xdg_wm_base alone. sctk's `XdgShell` also binds the window decoration manager, which
/// would require window handling the shell does not have; popups only need the base.
pub struct WmBase(XdgWmBase);

impl<const V: u32> ProvidesBoundGlobal<XdgWmBase, V> for WmBase {
    fn bound_global(&self) -> Result<XdgWmBase, GlobalError> {
        Ok(self.0.clone())
    }
}

/// User data for objects whose events we do not care about.
pub struct Ignore;

impl<I: Proxy> Dispatch2<I, Shell> for Ignore {
    fn event(&self, _: &mut Shell, _: &I, _: I::Event, _: &Connection, _: &QueueHandle<Shell>) {}
}

/// User data for wp_fractional_scale_v1: forwards the preferred scale to the panel.
pub struct FractionalScale;

impl Dispatch2<WpFractionalScaleV1, Shell> for FractionalScale {
    fn event(
        &self,
        shell: &mut Shell,
        obj: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &Connection,
        _: &QueueHandle<Shell>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            shell.fractional_scale_changed(obj, scale);
        }
    }
}

/// Per-output state.
struct OutputEntry {
    name: String,
    output: WlOutput,
    wallpaper: Wallpaper,
    panel: Option<Panel>,
    /// The wallpaper's small copy for the panel's blur (an image is shown, blur is on).
    backdrop: Option<loader::SharedBackdrop>,
}

/// How long a new gradient fades in over the old one (the settings change it).
const GRADIENT_FADE_MS: u32 = 400;

/// Ids of the shell's own battery warnings: from the top, far from the daemon's.
const BATTERY_NOTE: u32 = u32::MAX;
/// Notification id of the desktop's file errors (the battery takes MAX and MAX - 1).
const DESKTOP_NOTE: u32 = u32::MAX - 2;
/// Notification id of the question about an untrusted desktop entry.
const TRUST_NOTE: u32 = u32::MAX - 3;
/// The action key of its button.
const TRUST_ACTION: &str = "trust";
/// Sets GTK 3's theme to `$1`, unless someone chose another than the ones set here.
const GTK3_THEME: &str = r#"s=org.gnome.desktop.interface; t=$(gsettings get $s gtk-theme) || exit
case $t in "'$1'") ;; "'Adwaita'"|"'Adwaita-dark'"|"'HighContrastInverse'"|"''") exec gsettings set $s gtk-theme "$1" ;; esac"#;
/// Notification id of the question about files dropped on the trash, and its button.
const TRASH_NOTE: u32 = u32::MAX - 4;
const TRASH_ACTION: &str = "trash";
/// Notification id of the on-screen keyboard's program missing.
const OSK_NOTE: u32 = u32::MAX - 10;
/// Notification id of a screenshot taken, and its "show in folder" button (a click on
/// the note opens the picture).
const SHOT_NOTE: u32 = u32::MAX - 5;
const SHOT_FOLDER: &str = "folder";
/// Notification id of a removable disk plugged in (or ejected), and its buttons.
const DISK_NOTE: u32 = u32::MAX - 6;
const DISK_OPEN: &str = "open";
const DISK_EJECT: &str = "eject";
/// Notification id of the live system's "changes are not kept", and its help button.
const LIVE_NOTE: u32 = u32::MAX - 7;
const LIVE_HELP: &str = "help";
/// How long after the start the live note comes (the desktop is drawn by then).
const LIVE_NOTE_DELAY: Duration = Duration::from_secs(3);
/// How long the live note stays on the screen (long enough to be read).
const LIVE_NOTE_SHOWN: Duration = Duration::from_secs(20);
/// The Bluetooth settings program the popup offers when it is installed.
const BT_SETTINGS: &str = "blueman-manager";
/// A failed locker is started again at most this many times in a row…
const LOCK_RESTARTS: u32 = 5;
/// How long after a desktop change the focus is let settle before the windows' desktops
/// are worked out again.
const DESKTOP_SETTLE: Duration = Duration::from_millis(80);
/// …unless it had run this long (then the count starts over).
const LOCK_STEADY: Duration = Duration::from_secs(30);

pub struct Shell {
    registry_state: RegistryState,
    output_state: OutputState,
    seat_state: SeatState,
    globals: Globals,
    config: Config,
    outputs: HashMap<u32, OutputEntry>,
    pointer: Option<WlPointer>,
    seat: Option<WlSeat>,
    /// Sets our cursor (default arrow) when the pointer enters one of our surfaces.
    cursor: Option<WpCursorShapeDeviceV1>,
    /// The open context menu, if any (one at a time).
    menu: Option<ContextMenu>,
    /// Language of menu texts.
    lang: Lang,
    /// Font database and glyph cache shared by all panels.
    text: jantar_ui::Text,
    qh: QueueHandle<Shell>,
    handle: LoopHandle<'static, Shell>,
    /// The widget timer; re-armed when panels or widgets change.
    timer: Option<RegistrationToken>,
    /// The night light: the gamma tables, where the sun is watched from, a choice made
    /// over IPC (None: the schedule) and the timer of the next change.
    night: crate::night::Night,
    night_place: Option<(f64, f64)>,
    night_override: Option<bool>,
    night_timer: Option<RegistrationToken>,
    /// Notifications on screen, the daemon (None: off or not started) and the expiry timer.
    bubbles: bubbles::Bubbles,
    notifier: Option<notifications::Daemon>,
    notes_tx: channel::Sender<notifications::Event>,
    bubbles_timer: Option<(RegistrationToken, Instant)>,
    /// The tray thread (None: no "tray" widget), its events, and where the menu asked for
    /// opens: the item's key, the output and the position on its panel.
    tray: Option<tray::Tray>,
    tray_tx: channel::Sender<tray::Event>,
    tray_menu: Option<(String, u32, (f64, f64))>,
    /// The volume threads (None: no "volume" widget) and their events.
    volume: Option<volume::Backend>,
    vol_tx: channel::Sender<volume::VolState>,
    wifi_tx: channel::Sender<crate::wifi::WifiState>,
    /// The Bluetooth thread (None: no "bluetooth" widget) and its states.
    bluetooth: Option<crate::bluetooth::Control>,
    bt_tx: channel::Sender<crate::bluetooth::BtState>,
    /// NetworkManager has used Wi-Fi (the Wi-Fi popup is shown even without a Wi-Fi
    /// interface in /sys, e.g. a USB adapter just unplugged, or a test's stand-in).
    nm_wifi: bool,
    /// The output whose panel holds the keyboard for the Wi-Fi popup's password field.
    wifi_keyboard: Option<u32>,
    /// The backlight's worker (None: no backlight) and its last level (percent).
    brightness: Option<crate::brightness::Control>,
    bright_level: Option<u32>,
    /// A volume key was pressed: the sound threads run even without the widget.
    volume_keys: bool,
    /// The on-screen display for the media keys, its hide timer, and the kind of
    /// answer it waits for (the level the worker settled on replaces the guess).
    osd: crate::osd::Osd,
    osd_timer: Option<RegistrationToken>,
    osd_waits: Option<OsdWait>,
    /// The screensaver and its timer (the lights' frames, or the clock's minute).
    screensaver: crate::screensaver::Screensaver,
    saver_timer: Option<RegistrationToken>,
    saver_tick_at: Instant,
    /// Choosing an area for a screenshot, its redraw timer, where results arrive, and
    /// the last picture (for its notification's buttons).
    select: Option<crate::screenshot::Select>,
    select_timer: Option<RegistrationToken>,
    /// Hides the thickness shown after the wheel when nothing else is drawn.
    toast_timer: Option<RegistrationToken>,
    shot_tx: channel::Sender<Result<crate::screenshot::Shot, String>>,
    /// The monitors' frozen pictures are being taken (grim), for these monitors.
    grab_tx: channel::Sender<crate::screenshot::Grabbed>,
    grabbing: Option<(u64, Vec<crate::screenshot::Monitor>)>,
    grab_id: u64,
    last_shot: Option<PathBuf>,
    /// Removable disks: the UDisks2 thread, and the disk the notification is about.
    disks: Option<crate::disks::Control>,
    disk_note: Option<crate::disks::Disk>,
    /// A disk image being written to a stick (or asked about), and the file chooser's answer.
    flash: Option<write_image::Job>,
    flash_pick_tx: channel::Sender<Result<Option<PathBuf>, String>>,
    /// The WireGuard file chooser's answer and the import's result.
    vpn_tx: channel::Sender<vpn_import::Event>,
    /// The clipboard history (in memory only) and the data-control device that fills it.
    clipboard: crate::clipboard::Clipboard,
    config_path: Option<PathBuf>,
    watcher: Option<ConfigWatcher>,
    /// A reload is scheduled (editors write in several steps; wait for them to finish).
    reload_pending: bool,
    /// Cleared by the `quit` command; the event loop then ends.
    running: bool,
    /// Decodes wallpaper images off the event loop.
    loader: Loader,
    /// Where the application menu's file search answers.
    files_tx: channel::Sender<crate::filesearch::Answer>,
    /// The running slideshows: the common one (key None) in `wallpaper.mode = "slideshow"`
    /// and one for each monitor with its own slideshow, each with the timer advancing it.
    slideshows: Vec<Show>,
    /// Icons on the primary output's wallpaper.
    desktop: desktop::Desktop,
    /// Plugin tiles on the desktop.
    tiles: desktop::tiles::Tiles,
    /// The untrusted desktop entry the trust question is about.
    trust_pending: Option<PathBuf>,
    /// Files dragged in from other programs.
    dnd: dnd::Dnd,
    /// Serial of the last button press (a menu opened from a menu needs it for its grab).
    last_press: u32,
    /// The application menu, when open.
    app_menu: Option<AppMenu>,
    speech: crate::speech::Speech,
    osk: crate::osk::Keyboard,
    /// The window and desktop said last.
    spoken: (Option<u64>, Option<usize>),
    /// The level said last since a media key: the worker's answer mostly confirms it.
    spoken_level: Option<(crate::osd::Kind, u32)>,
    /// The run dialog (Alt+F2), while open.
    runner: Option<crate::runner::Runner>,
    /// The keyboard's modifiers now.
    mods: Modifiers,
    /// When the compositor last closed it: a click on the launcher that closed it must
    /// not open it again.
    app_menu_closed: Option<Instant>,
    /// Installed applications (re-read when `applications/` directories change).
    apps: Vec<App>,
    keyboard: Option<WlKeyboard>,
    /// Other programs' windows (the window list).
    toplevels: toplevels::Toplevels,
    /// Windows (with program and icon) and the network state, as the widgets see them.
    shared: widgets::Shared,
    /// Program and icon by app id (cleared when the applications change).
    task_apps: HashMap<String, (Option<String>, Option<PathBuf>)>,
    /// Icons X11 windows set for themselves (XWayland), for windows without one of theirs.
    x11_icons: crate::x11icon::X11Icons,
    /// App ids without an icon of their own yet, since when: a program may set its X11
    /// icon a moment after its window shows, so it is looked for again for a while.
    task_icon_wait: HashMap<String, std::time::Instant>,
    /// A look again for those icons is scheduled (nothing else may update the list).
    task_icon_timer: bool,
    /// A panel update for the windows is scheduled.
    windows_dirty: bool,
    /// The compositor's virtual desktops.
    workspaces: workspaces::Workspaces,
    /// The desktop (from 0) of each window by key, as the shell worked it out: a window
    /// opened or activated is on the current desktop (no protocol tells it).
    window_desktops: HashMap<u64, usize>,
    /// The desktop changed a moment ago: the focus may still be moving, so the windows'
    /// desktops wait until then.
    desktop_settling: Option<Instant>,
    /// The panels are in edit mode (new panels too).
    editing: bool,
    /// The last state NetworkManager reported.
    nm_state: network::NetState,
    /// The battery threshold last warned about (None: not low, or on the charger).
    battery_warned: Option<u8>,
    /// jantar-lock runs.
    locking: bool,
    /// Lockers started again in a row after failing (see `lock_screen`).
    lock_restarts: u32,
    idle: idle::Idle,
    /// Key repeat: the compositor's delay and interval, and the timer of the held key
    /// (its raw code). Done here, not by smithay-client-toolkit: 0.21 panics when a
    /// keyboard with its repeat is released (the repeat data removes a calloop source
    /// while the Wayland source is dispatched).
    repeat_info: Option<(Duration, Duration)>,
    repeat: Option<(u32, RegistrationToken)>,
    /// Scrolling in the application menu: what is left of wheel/touchpad deltas below
    /// one step (value120 units, logical px).
    scroll_rest: (i32, f64),
}

/// Linux input button codes (linux/input-event-codes.h).
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;

/// The settings program, started from menus.
const SETTINGS: &str = "jantar-settings";

/// A control connection must send its command within this time.
const IPC_TIMEOUT: Duration = Duration::from_secs(2);

/// Delay between a change in the config directory and re-reading the file.
const RELOAD_DELAY: Duration = Duration::from_millis(150);

fn require<T, E: std::fmt::Display>(r: Result<T, E>, what: &str) -> Result<T, StartError> {
    r.map_err(|e| {
        StartError(format!(
            "the compositor does not provide {what} ({e}); jantar-shell needs a wlroots-based \
             compositor such as labwc"
        ))
    })
}

fn bind_globals(globals: &GlobalList, qh: &QueueHandle<Shell>) -> Result<Globals, StartError> {
    Ok(Globals {
        compositor: require(CompositorState::bind(globals, qh), "wl_compositor")?,
        layer_shell: require(LayerShell::bind(globals, qh), "zwlr_layer_shell_v1")?,
        shm: require(Shm::bind(globals, qh), "wl_shm")?,
        viewporter: globals.bind(qh, 1..=1, Ignore).ok(),
        single_pixel: globals.bind(qh, 1..=1, Ignore).ok(),
        fractional_scale: globals.bind(qh, 1..=1, Ignore).ok(),
        subcompositor: globals.bind(qh, 1..=1, Ignore).ok(),
        alpha_modifier: globals.bind(qh, 1..=1, Ignore).ok(),
        xdg_shell: globals.bind(qh, 1..=6, GlobalData).ok().map(WmBase),
        cursor_shape: CursorShapeManager::bind(globals, qh).ok(),
    })
}

pub fn run(config: Config, config_path: Option<PathBuf>) -> Result<(), StartError> {
    let night_place = crate::night::place(&config.night_light);
    let conn = Connection::connect_to_env()
        .map_err(|e| StartError(format!("cannot connect to the Wayland compositor: {e}")))?;
    let (globals, event_queue) = registry_queue_init::<Shell>(&conn)
        .map_err(|e| StartError(format!("cannot read Wayland globals: {e}")))?;
    let qh = event_queue.handle();
    let mut event_loop: EventLoop<'static, Shell> =
        EventLoop::try_new().map_err(|e| StartError(format!("cannot create event loop: {e}")))?;
    WaylandSource::new(conn.clone(), event_queue)
        .insert(event_loop.handle())
        .map_err(|e| StartError(format!("cannot watch the Wayland socket: {e}")))?;

    let (done_tx, done_rx): (channel::Sender<loader::Done>, Channel<loader::Done>) = channel::channel();
    event_loop
        .handle()
        .insert_source(done_rx, |event, _, shell: &mut Shell| {
            if let channel::Event::Msg(done) = event {
                shell.on_image_done(done);
            }
        })
        .map_err(|e| StartError(format!("cannot watch the image thread: {e}")))?;

    let (net_tx, net_rx) = channel::channel::<network::NetState>();
    event_loop
        .handle()
        .insert_source(net_rx, |event, _, shell: &mut Shell| {
            if let channel::Event::Msg(state) = event {
                shell.network_changed(state);
            }
        })
        .map_err(|e| StartError(format!("cannot watch the network thread: {e}")))?;
    network::watch(net_tx);
    let (files_tx, files_rx) = channel::channel::<crate::filesearch::Answer>();
    event_loop
        .handle()
        .insert_source(files_rx, |event, _, shell: &mut Shell| {
            if let channel::Event::Msg(answer) = event {
                shell.files_found(answer);
            }
        })
        .map_err(|e| StartError(format!("cannot watch the file search: {e}")))?;
    let (bat_tx, bat_rx) = channel::channel::<battery::BatState>();
    event_loop
        .handle()
        .insert_source(bat_rx, |event, _, shell: &mut Shell| {
            if let channel::Event::Msg(state) = event {
                shell.battery_changed(state);
            }
        })
        .map_err(|e| StartError(format!("cannot watch the battery thread: {e}")))?;
    battery::watch(bat_tx);
    let (sleep_tx, sleep_rx) = channel::channel::<sleep::Asking>();
    event_loop
        .handle()
        .insert_source(sleep_rx, |event, _, shell: &mut Shell| {
            if let channel::Event::Msg(answer) = event {
                let lock = shell.config.power.lock_before_sleep;
                if lock {
                    shell.lock_screen();
                }
                let _ = answer.send(lock);
            }
        })
        .map_err(|e| StartError(format!("cannot watch the sleep thread: {e}")))?;
    sleep::watch(sleep_tx);
    let (inhibit_tx, inhibit_rx) = channel::channel::<bool>();
    event_loop
        .handle()
        .insert_source(inhibit_rx, |event, _, shell: &mut Shell| {
            if let channel::Event::Msg(inhibited) = event {
                shell.idle_inhibited(inhibited);
            }
        })
        .map_err(|e| StartError(format!("cannot watch the inhibitor thread: {e}")))?;
    inhibit::watch(inhibit_tx);
    // The kernel's view too (NetworkManager may be off or not in charge).
    match network::route_socket() {
        Ok(fd) => {
            let source = Generic::new(fd, Interest::READ, Mode::Level);
            event_loop
                .handle()
                .insert_source(source, |_, fd, shell: &mut Shell| {
                    network::drain(&**fd);
                    // While NetworkManager is in charge the kernel's view is not used.
                    if !shell.nm_state.in_charge() {
                        shell.update_network();
                    }
                    Ok(PostAction::Continue)
                })
                .map_err(|e| StartError(format!("cannot watch network changes: {e}")))?;
        }
        Err(e) => log::warn!("network: no route change events ({e})"),
    }
    // In a virtual machine the screen follows the size of the machine's window.
    match crate::vm_screen::hotplug_socket() {
        Some(Ok(fd)) => {
            let source = Generic::new(fd, Interest::READ, Mode::Level);
            event_loop
                .handle()
                .insert_source(source, |_, fd, shell: &mut Shell| {
                    if crate::vm_screen::drain(&**fd) {
                        crate::vm_screen::follow(&shell.config);
                    }
                    Ok(PostAction::Continue)
                })
                .map_err(|e| StartError(format!("cannot watch the VM screen: {e}")))?;
        }
        Some(Err(e)) => log::warn!("VM screen: no device events ({e})"),
        None => {}
    }

    let (notes_tx, notes_rx) = channel::channel::<notifications::Event>();
    event_loop
        .handle()
        .insert_source(notes_rx, |event, _, shell: &mut Shell| {
            if let channel::Event::Msg(event) = event {
                shell.notification(event);
            }
        })
        .map_err(|e| StartError(format!("cannot watch the notifications: {e}")))?;

    let (tray_tx, tray_rx) = channel::channel::<tray::Event>();
    event_loop
        .handle()
        .insert_source(tray_rx, |event, _, shell: &mut Shell| {
            if let channel::Event::Msg(event) = event {
                shell.tray_event(event);
            }
        })
        .map_err(|e| StartError(format!("cannot watch the tray: {e}")))?;

    let (vol_tx, vol_rx) = channel::channel::<volume::VolState>();
    event_loop
        .handle()
        .insert_source(vol_rx, |event, _, shell: &mut Shell| {
            if let channel::Event::Msg(state) = event {
                shell.volume_changed(state);
            }
        })
        .map_err(|e| StartError(format!("cannot watch the volume: {e}")))?;

    // The backlight, when the computer has one: its worker waits for commands.
    let (bright_tx, bright_rx) = channel::channel::<u32>();
    event_loop
        .handle()
        .insert_source(bright_rx, |event, _, shell: &mut Shell| {
            if let channel::Event::Msg(level) = event {
                shell.brightness_changed(level);
            }
        })
        .map_err(|e| StartError(format!("cannot watch the brightness: {e}")))?;
    let brightness = crate::brightness::Backlight::find().and_then(|light| {
        log::info!("backlight: {}", light.name);
        crate::brightness::start(light, bright_tx)
    });

    let (shot_tx, shot_rx) = channel::channel::<Result<crate::screenshot::Shot, String>>();
    event_loop
        .handle()
        .insert_source(shot_rx, |event, _, shell: &mut Shell| {
            if let channel::Event::Msg(result) = event {
                shell.screenshot_taken(result);
            }
        })
        .map_err(|e| StartError(format!("cannot watch screenshots: {e}")))?;

    let (grab_tx, grab_rx) = channel::channel::<crate::screenshot::Grabbed>();
    event_loop
        .handle()
        .insert_source(grab_rx, |event, _, shell: &mut Shell| {
            if let channel::Event::Msg(result) = event {
                shell.frames_ready(result);
            }
        })
        .map_err(|e| StartError(format!("cannot watch screenshots: {e}")))?;

    let (disk_tx, disk_rx) = channel::channel::<crate::disks::Event>();
    event_loop
        .handle()
        .insert_source(disk_rx, |event, _, shell: &mut Shell| {
            if let channel::Event::Msg(event) = event {
                shell.disk_event(event);
            }
        })
        .map_err(|e| StartError(format!("cannot watch the disks: {e}")))?;
    let disks = crate::disks::start(disk_tx);
    let (flash_pick_tx, flash_pick_rx) = channel::channel::<Result<Option<PathBuf>, String>>();
    event_loop
        .handle()
        .insert_source(flash_pick_rx, |event, _, shell: &mut Shell| {
            if let channel::Event::Msg(picked) = event {
                shell.flash_picked(picked);
            }
        })
        .map_err(|e| StartError(format!("cannot watch the file chooser: {e}")))?;
    let (vpn_tx, vpn_rx) = channel::channel::<vpn_import::Event>();
    event_loop
        .handle()
        .insert_source(vpn_rx, |event, _, shell: &mut Shell| {
            if let channel::Event::Msg(event) = event {
                shell.vpn_event(event);
            }
        })
        .map_err(|e| StartError(format!("cannot watch the VPN import: {e}")))?;

    let clip_settings = config.panel.widget.clipboard.clone();
    let (clip_tx, clip_rx) = channel::channel::<crate::clipboard::Copied>();
    event_loop
        .handle()
        .insert_source(clip_rx, |event, _, shell: &mut Shell| {
            if let channel::Event::Msg(crate::clipboard::Copied(entry)) = event {
                shell.clipboard_read(entry);
            }
        })
        .map_err(|e| StartError(format!("cannot watch the clipboard: {e}")))?;

    let (bt_tx, bt_rx) = channel::channel::<crate::bluetooth::BtState>();
    event_loop
        .handle()
        .insert_source(bt_rx, |event, _, shell: &mut Shell| {
            if let channel::Event::Msg(state) = event {
                shell.bluetooth_changed(state);
            }
        })
        .map_err(|e| StartError(format!("cannot watch Bluetooth: {e}")))?;

    let (wifi_tx, wifi_rx) = channel::channel::<crate::wifi::WifiState>();
    event_loop
        .handle()
        .insert_source(wifi_rx, |event, _, shell: &mut Shell| {
            if let channel::Event::Msg(state) = event {
                shell.wifi_changed(state);
            }
        })
        .map_err(|e| StartError(format!("cannot watch Wi-Fi: {e}")))?;

    let (plugin_tx, plugin_rx) = channel::channel::<plugins::Event>();
    event_loop
        .handle()
        .insert_source(plugin_rx, |event, _, shell: &mut Shell| {
            if let channel::Event::Msg(event) = event {
                shell.plugin_event(event);
            }
        })
        .map_err(|e| StartError(format!("cannot watch the plugins: {e}")))?;

    let bound = bind_globals(&globals, &qh)?;
    let yes_no = |b: bool| if b { "yes" } else { "no" };
    log::info!(
        "connected; single-pixel wallpaper: {}, fractional scale: {}, crossfade: {}",
        yes_no(bound.viewporter.is_some() && bound.single_pixel.is_some()),
        yes_no(bound.viewporter.is_some() && bound.fractional_scale.is_some()),
        yes_no(bound.subcompositor.is_some() && bound.alpha_modifier.is_some()),
    );

    let desktop = desktop::Desktop::new(&bound);
    let tiles = desktop::tiles::Tiles::new(&bound);
    let shared = widgets::Shared::default();
    let bubbles = bubbles::Bubbles::new(&bound, shared.icons.clone());
    let osd = crate::osd::Osd::new(&bound);
    let mut shell = Shell {
        registry_state: RegistryState::new(&globals),
        output_state: OutputState::new(&globals, &qh),
        seat_state: SeatState::new(&globals, &qh),
        globals: bound,
        config,
        outputs: HashMap::new(),
        pointer: None,
        seat: None,
        cursor: None,
        menu: None,
        lang: Lang::detect(),
        text: jantar_ui::Text::new(),
        qh: qh.clone(),
        handle: event_loop.handle(),
        timer: None,
        config_path,
        watcher: None,
        reload_pending: false,
        running: true,
        loader: Loader::new(done_tx),
        files_tx,
        slideshows: Vec::new(),
        desktop,
        tiles,
        last_press: 0,
        app_menu: None,
        speech: crate::speech::Speech::default(),
        osk: crate::osk::Keyboard::default(),
        spoken: (None, None),
        spoken_level: None,
        runner: None,
        mods: Modifiers::default(),
        app_menu_closed: None,
        apps: Vec::new(),
        keyboard: None,
        toplevels: toplevels::Toplevels::bind(&globals, &qh),
        night: crate::night::Night::bind(&globals, &qh),
        clipboard: crate::clipboard::Clipboard::bind(&globals, &qh, clip_tx, clip_settings),
        night_place,
        night_override: None,
        night_timer: None,
        shared,
        task_apps: HashMap::new(),
        x11_icons: crate::x11icon::X11Icons::new(),
        task_icon_wait: HashMap::new(),
        task_icon_timer: false,
        windows_dirty: false,
        workspaces: workspaces::Workspaces::bind(&globals, &qh),
        window_desktops: HashMap::new(),
        desktop_settling: None,
        nm_state: network::NetState::default(),
        battery_warned: None,
        locking: false,
        lock_restarts: 0,
        idle: idle::Idle::bind(&globals, &qh),
        editing: false,
        bubbles,
        notifier: None,
        trust_pending: None,
        dnd: dnd::Dnd::new(&globals, &qh, &event_loop.handle()),
        notes_tx,
        bubbles_timer: None,
        tray: None,
        tray_tx,
        tray_menu: None,
        volume: None,
        vol_tx,
        wifi_tx,
        bluetooth: None,
        bt_tx,
        nm_wifi: false,
        wifi_keyboard: None,
        brightness,
        bright_level: None,
        volume_keys: false,
        osd,
        osd_timer: None,
        osd_waits: None,
        screensaver: crate::screensaver::Screensaver::default(),
        saver_timer: None,
        saver_tick_at: Instant::now(),
        select: None,
        select_timer: None,
        toast_timer: None,
        shot_tx,
        grab_tx,
        grabbing: None,
        grab_id: 0,
        last_shot: None,
        disks,
        disk_note: None,
        flash: None,
        flash_pick_tx,
        vpn_tx,
        repeat_info: Some((Duration::from_millis(600), Duration::from_millis(40))),
        repeat: None,
        scroll_rest: (0, 0.0),
    };
    shell.shared.plugins.borrow_mut().set_sender(plugin_tx);
    shell.sync_notes();
    shell.sync_notifier();
    shell.sync_tray();
    // After a restart with a changed jantar.toml, or an update of the shipped rc.xml.
    shell.sync_labwc();
    shell.tell_toolkits();
    crate::qt::follow(&shell.config.theme);
    shell.tell_cursor();
    shell.tell_accessibility(&jantar_config::Accessibility::default());
    shell.autostart_terminal();
    shell.sync_volume();
    shell.sync_bluetooth();
    shell.update_night();
    shell.sync_slideshow();
    // The display thread picks the saved layout (profile) for the connected monitors;
    // the panel follows its main monitor.
    match make_ping() {
        Ok((ping, source)) => {
            crate::displays::set_waker(ping);
            let qh = shell.qh.clone();
            if let Err(e) = shell
                .handle
                .insert_source(source, move |(), (), shell: &mut Shell| shell.sync_panels(&qh))
            {
                log::warn!("cannot watch the display layout: {e}");
            }
        }
        Err(e) => log::warn!("cannot watch the display layout: {e}"),
    }
    crate::displays::restore(&shell.config);
    shell.watch_desktop();
    shell.watch_apps();
    shell.watch_plugins();
    shell.watch_config();
    shell.watch_time_changes();
    shell.live_note();
    let socket = shell.listen()?;

    while shell.running {
        if let Err(e) = event_loop.dispatch(None, &mut shell) {
            remove_socket(socket.as_ref());
            return Err(StartError(format!("event loop failed: {e}")));
        }
        shell.sync_wifi_keyboard();
    }
    log::info!("exiting");
    remove_socket(socket.as_ref());
    Ok(())
}

fn remove_socket(path: Option<&PathBuf>) {
    if let Some(path) = path {
        let _ = std::fs::remove_file(path);
    }
}

/// Answer one control connection; the connection is closed after the reply.
fn serve() -> impl FnMut(Readiness, &mut NoIoDrop<UnixStream>, &mut Shell) -> io::Result<PostAction> {
    let mut reader = ipc::LineReader::default();
    move |_, stream, shell| {
        let reply = match reader.read_from(stream) {
            ipc::Incoming::Pending => return Ok(PostAction::Continue),
            ipc::Incoming::Line(line) => shell.handle_command(&line),
            ipc::Incoming::Invalid(reason) => format!("error: {reason}"),
        };
        let mut out: &UnixStream = stream;
        if let Err(e) = out.write_all(format!("{reply}\n").as_bytes()) {
            log::debug!("ipc: cannot send reply: {e}");
        }
        Ok(PostAction::Remove)
    }
}

fn describe(info: &OutputInfo) -> String {
    let size = info
        .logical_size
        .map_or_else(|| "?".into(), |(w, h)| format!("{w}x{h}"));
    format!(
        "{} {size} at {:?} scale {} ({} {})",
        info.name.as_deref().unwrap_or("?"),
        info.logical_position,
        info.scale_factor,
        info.make,
        info.model
    )
}

/// The screensaver's [`Look`](crate::screensaver::Look) for `$body`, from the shell's
/// configuration and shared state.
macro_rules! with_saver_look {
    ($shell:expr, |$look:ident| $body:expr) => {{
        let plugins = $shell.shared.plugins.borrow();
        let battery = $shell.shared.battery.borrow();
        let $look = crate::screensaver::Look {
            cfg: &$shell.config.screensaver,
            all: &$shell.config,
            theme: &$shell.config.theme,
            color: $shell.config.wallpaper.color,
            lang: $shell.lang,
            plugins: &plugins,
            icons: &$shell.shared.icons,
            battery: &battery,
        };
        $body
    }};
}

impl Shell {
    fn fractional_scale_changed(&mut self, obj: &WpFractionalScaleV1, scale120: u32) {
        let mut env = Env {
            globals: &self.globals,
            text: &mut self.text,
            config: &self.config,
        };
        let mut wallpaper_changed = false;
        for entry in self.outputs.values_mut() {
            if entry.wallpaper.is_fractional(obj) {
                log::debug!(
                    "wallpaper on {}: preferred scale {}",
                    entry.name,
                    scale120 as f32 / 120.0
                );
                wallpaper_changed |= entry.wallpaper.set_scale120(scale120);
            }
            if let Some(panel) = entry.panel.as_mut().filter(|p| p.is_fractional(obj)) {
                log::debug!(
                    "panel on {}: preferred scale {}",
                    entry.name,
                    scale120 as f32 / 120.0
                );
                panel.set_scale120(&mut env, scale120);
            }
        }
        if let Some(select) = self.select.as_mut() {
            select.fractional_scale(obj, scale120);
            self.redraw_select();
        }
        if let Some(menu) = self.menu.as_mut().filter(|m| m.is_fractional(obj)) {
            menu.set_scale120(&self.globals, &mut self.text, &self.config.theme, scale120);
        }
        if let Some(menu) = self.app_menu.as_mut().filter(|m| m.is_fractional(obj)) {
            let icons = self.desktop.icons_mut();
            menu.set_scale120(&self.globals, &mut self.text, &self.config.theme, icons, scale120);
        }
        if let Some(runner) = self.runner.as_mut().filter(|r| r.is_fractional(obj)) {
            let icons = self.desktop.icons_mut();
            runner.set_scale120(&self.globals, &mut self.text, &self.config.theme, icons, scale120);
        }
        if wallpaper_changed {
            self.update_wallpapers();
            self.sync_desktop();
        }
    }

    /// Directory of `jantar.toml`; relative paths in it are resolved against this.
    fn config_dir(&self) -> Option<PathBuf> {
        self.config_path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(jantar_config::config_dir)
    }

    /// What a wallpaper shows now (an image resolved); None for a plain color. `key`
    /// names the slideshow: None for the common one, else the monitor.
    fn wallpaper_image(&self, cfg: &jantar_config::Wallpaper, key: Option<&str>) -> Option<loader::Source> {
        match cfg.mode {
            WallpaperMode::Slideshow => self
                .show(key)?
                .slideshow
                .as_ref()?
                .current()
                .map(|p| loader::Source::File(p.to_path_buf())),
            WallpaperMode::Single => {
                jantar_config::resolve_path(&cfg.image, &self.config_dir()?).map(loader::Source::File)
            }
            WallpaperMode::Gradient => Some(loader::Source::Gradient(cfg.gradient.clone())),
        }
    }

    fn show(&self, key: Option<&str>) -> Option<&Show> {
        self.slideshows.iter().find(|s| s.key.as_deref() == key)
    }

    /// The wallpaper settings behind slideshow `key`.
    fn show_config(&self, key: Option<&str>) -> std::borrow::Cow<'_, jantar_config::Wallpaper> {
        let w = &self.config.wallpaper;
        match key {
            Some(name) => w.for_output(name),
            None => std::borrow::Cow::Borrowed(w),
        }
    }

    /// The slideshows the configuration asks for, with their settings.
    fn wanted_slideshows(w: &jantar_config::Wallpaper) -> Vec<(Option<String>, jantar_config::Slideshow)> {
        let common = (w.mode == WallpaperMode::Slideshow).then(|| (None, w.slideshow.clone()));
        let own = w.monitors.keys().filter_map(|name| {
            let own = w.own(name)?;
            (own.mode == WallpaperMode::Slideshow).then(|| (Some(name.clone()), own.slideshow))
        });
        common.into_iter().chain(own).collect()
    }

    /// The slideshow's directory for its settings.
    fn slideshow_dir(&self, cfg: &jantar_config::Slideshow) -> Option<PathBuf> {
        self.config_dir()
            .and_then(|c| jantar_config::slideshow_source(cfg, &c))
            .map(|s| s.dir().to_path_buf())
    }

    /// Start, restart or stop the slideshows to match the configuration.
    fn sync_slideshow(&mut self) {
        let wanted = Self::wanted_slideshows(&self.config.wallpaper);
        let handle = self.handle.clone();
        self.slideshows.retain(|s| {
            let keep = wanted.iter().any(|(k, _)| *k == s.key);
            if !keep && let Some(token) = s.timer {
                handle.remove(token);
            }
            keep
        });
        for (key, _) in wanted {
            if self.show(key.as_deref()).is_none() {
                self.slideshows.push(Show {
                    key: key.clone(),
                    slideshow: None,
                    timer: None,
                });
            }
            self.rebuild_slideshow(key.as_deref());
            self.arm_slideshow_timer(key.as_deref());
        }
    }

    /// Point slideshow `key` at its directory. A new directory or order starts over;
    /// other changes (interval) keep the image.
    fn rebuild_slideshow(&mut self, key: Option<&str>) {
        let cfg = self.show_config(key).slideshow.clone();
        let dir = self.slideshow_dir(&cfg);
        let Some(show) = self.slideshows.iter_mut().find(|s| s.key.as_deref() == key) else {
            return;
        };
        let Some(dir) = dir else {
            show.slideshow = None;
            return;
        };
        if show
            .slideshow
            .as_ref()
            .is_none_or(|s| s.dir() != dir || s.shuffles() != cfg.shuffle)
        {
            let mut slideshow = Slideshow::new(dir, cfg.shuffle);
            match slideshow.next() {
                Some(first) => log::info!("slideshow{}: {}", on_monitor(key), first.display()),
                None => warn_no_images(slideshow.dir(), !cfg.dir.is_empty()),
            }
            show.slideshow = Some(slideshow);
        }
    }

    /// (Re)start the timer of slideshow `key`: the next image comes one interval from now.
    fn arm_slideshow_timer(&mut self, key: Option<&str>) {
        let interval = self.show_config(key).slideshow.interval.0;
        let Some(show) = self.slideshows.iter_mut().find(|s| s.key.as_deref() == key) else {
            return;
        };
        if let Some(token) = show.timer.take() {
            self.handle.remove(token);
        }
        // Armed even with no source yet: each tick looks again, so a wallpaper set or
        // picture folder that appears later is picked up.
        let owned = key.map(str::to_string);
        let timer = Timer::from_duration(interval);
        match self.handle.insert_source(timer, move |_, _, shell: &mut Shell| {
            let key = owned.as_deref();
            // A wallpaper set installed or removed since (automatic choice, or the named
            // set came or went) moves the slideshow to its new directory.
            let dir = |shell: &Shell| {
                shell
                    .show(key)
                    .and_then(|s| s.slideshow.as_ref())
                    .map(|s| s.dir().to_path_buf())
            };
            let before = dir(shell);
            shell.rebuild_slideshow(key);
            if dir(shell) == before {
                shell.slideshow_step(key, true);
            }
            shell.update_wallpapers();
            TimeoutAction::ToDuration(shell.show_config(key).slideshow.interval.0)
        }) {
            Ok(token) => show.timer = Some(token),
            Err(e) => log::error!("cannot create slideshow timer: {e}"),
        }
    }

    /// Move slideshow `key` to the next (or previous) image; returns its file name. The
    /// caller updates the wallpapers.
    fn slideshow_step(&mut self, key: Option<&str>, forward: bool) -> Option<String> {
        let explicit = !self.show_config(key).slideshow.dir.is_empty();
        let show = self.slideshows.iter_mut().find(|s| s.key.as_deref() == key)?;
        let slideshow = show.slideshow.as_mut()?;
        let before = slideshow.current().map(Path::to_path_buf);
        let path = if forward {
            slideshow.next()
        } else {
            slideshow.prev()
        };
        let name = path
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned());
        match path {
            Some(p) if before.as_deref() != Some(p) => {
                log::info!("slideshow{}: {}", on_monitor(key), p.display());
            }
            Some(_) => {}
            None => warn_no_images(slideshow.dir(), explicit),
        }
        name
    }

    /// Bring every wallpaper in line with the configuration, output size and scale:
    /// request images that are not shown or loading yet, or fall back to the color.
    fn update_wallpapers(&mut self) {
        // What each output shows: its own wallpaper or the common one.
        let wanted: HashMap<u32, (Option<loader::Source>, jantar_config::Fit, jantar_config::Color)> = self
            .outputs
            .iter()
            .map(|(&id, entry)| {
                let own = self.config.wallpaper.own(&entry.name);
                let key = own.is_some().then_some(entry.name.as_str());
                let cfg = own.as_ref().unwrap_or(&self.config.wallpaper);
                (id, (self.wallpaper_image(cfg, key), cfg.fit, cfg.color))
            })
            .collect();
        // Outputs of the same size share one job.
        let mut jobs: Vec<(u64, loader::Key)> = self
            .outputs
            .values()
            .filter_map(|e| e.wallpaper.pending_job().cloned())
            .collect();
        for (id, entry) in &mut self.outputs {
            let Some((image, fit, color)) = wanted.get(id) else {
                continue;
            };
            let (image, fit, color) = (image.as_ref(), *fit, *color);
            let wallpaper = &mut entry.wallpaper;
            wallpaper.note_color(color);
            if image.is_none() {
                wallpaper.show_color(&self.globals, &self.qh);
                entry.backdrop = None;
                continue;
            }
            // The small copy is for the panel's blur and the screensaver.
            let blur = self.config.panel.blur.get() > 0 || self.config.screensaver.after.get() > 0;
            let Some(key) = wallpaper.want(image, fit, color, blur) else {
                continue;
            };
            let id = match jobs.iter().find(|(_, k)| *k == key) {
                Some((id, _)) => *id,
                None => {
                    let id = self.loader.submit(key.clone());
                    jobs.push((id, key.clone()));
                    id
                }
            };
            wallpaper.set_pending(id, key);
        }
    }

    /// Give each panel the blurred-wallpaper copy of its output.
    fn update_backdrops(&mut self) {
        let mut env = Env {
            globals: &self.globals,
            text: &mut self.text,
            config: &self.config,
        };
        for entry in self.outputs.values_mut() {
            let size = entry.wallpaper.logical_size();
            if let Some(panel) = entry.panel.as_mut() {
                panel.set_backdrop(&mut env, entry.backdrop.clone(), size);
            }
        }
    }

    /// Crossfade duration on `output` for slideshow changes and a changed gradient; None
    /// for a plain switch.
    fn crossfade(&self, output: &str) -> Option<Duration> {
        let cfg = self.config.wallpaper.for_output(output);
        let ms = match cfg.mode {
            WallpaperMode::Slideshow if cfg.slideshow.transition == Transition::Crossfade => {
                cfg.slideshow.transition_ms.get()
            }
            WallpaperMode::Gradient => GRADIENT_FADE_MS,
            _ => 0,
        };
        (ms > 0).then(|| Duration::from_millis(u64::from(ms)))
    }

    /// Each output's crossfade duration.
    fn crossfades(&self) -> HashMap<u32, Option<Duration>> {
        self.outputs
            .iter()
            .map(|(&id, e)| (id, self.crossfade(&e.name)))
            .collect()
    }

    fn on_image_done(&mut self, done: loader::Done) {
        let fades = self.crossfades();
        // One small copy for every output that takes this image.
        let backdrop = done
            .result
            .as_ref()
            .ok()
            .and_then(|f| f.backdrop.clone())
            .map(std::rc::Rc::new);
        for (id, entry) in &mut self.outputs {
            let fade = fades.get(id).copied().flatten();
            if entry
                .wallpaper
                .job_done(&self.globals, &self.qh, done.id, &done.result, fade.is_some())
            {
                if done.result.is_ok() {
                    log::debug!("wallpaper image ready on {}", entry.name);
                }
                entry.backdrop = backdrop.clone();
            }
        }
        self.update_backdrops();
        self.maybe_start_crossfade();
    }

    /// Crossfades start together, once every output that fades has its image; checked
    /// when an image is ready and when an output that was still waiting for one goes
    /// away. Outputs without a crossfade show a waiting image at once.
    fn maybe_start_crossfade(&mut self) {
        let fades = self.crossfades();
        let fade = |id: &u32| fades.get(id).copied().flatten();
        for (id, entry) in &mut self.outputs {
            if fade(id).is_none() {
                // Turned off while the image waited for the others: show it now.
                entry.wallpaper.show_ready_now();
            }
        }
        let fading = || self.outputs.iter().filter(|(id, _)| fade(id).is_some());
        if fading().any(|(_, e)| e.wallpaper.pending_job().is_some())
            || !fading().any(|(_, e)| e.wallpaper.has_ready())
        {
            return;
        }
        let mut longest = Duration::ZERO;
        for (id, entry) in &mut self.outputs {
            if let Some(duration) = fade(id) {
                entry
                    .wallpaper
                    .start_transition(&self.globals, &self.qh, duration);
                longest = longest.max(duration);
            }
        }
        log::debug!("crossfade started ({} ms)", longest.as_millis());
        // Frame callbacks stop when an output is off: end the crossfades anyway. Only
        // overdue ones, so a crossfade started later is not cut short.
        let timer = Timer::from_duration(longest + Duration::from_secs(1));
        if let Err(e) = self.handle.insert_source(timer, |_, _, shell: &mut Shell| {
            for entry in shell.outputs.values_mut() {
                entry.wallpaper.finish_overdue_transition();
            }
            TimeoutAction::Drop
        }) {
            log::warn!("cannot create crossfade timer: {e}");
        }
    }

    pub fn wallpaper_buffer_released(&mut self, buffer: &WlBuffer) {
        for entry in self.outputs.values_mut() {
            if entry.wallpaper.buffer_released(buffer) {
                return;
            }
        }
        // Not ours any more (already replaced and destroyed).
    }

    /// (Re)start the single timer that drives all time-based widgets; it sleeps until the
    /// earliest update. Called when panels are created and after a config reload.
    fn arm_timer(&mut self) {
        if let Some(token) = self.timer.take() {
            self.handle.remove(token);
        }
        match self
            .handle
            .insert_source(Timer::immediate(), |_, _, shell: &mut Shell| shell.on_timer())
        {
            Ok(token) => self.timer = Some(token),
            Err(e) => log::error!("cannot create timer: {e}"),
        }
    }

    /// Watch the config file; reloads are best effort, so failures are only logged.
    fn watch_config(&mut self) {
        let Some(path) = &self.config_path else { return };
        let watcher = match ConfigWatcher::new(path) {
            Ok(w) => w,
            Err(e) => {
                log::warn!("cannot watch {} for changes: {e}", path.display());
                return;
            }
        };
        let source = match watcher.fd() {
            Ok(fd) => Generic::new(fd, Interest::READ, Mode::Level),
            Err(e) => {
                log::warn!("cannot watch {} for changes: {e}", path.display());
                return;
            }
        };
        let inserted = self.handle.insert_source(source, |_, _, shell: &mut Shell| {
            shell.on_config_event();
            Ok(PostAction::Continue)
        });
        match inserted {
            Ok(_) => self.watcher = Some(watcher),
            Err(e) => log::warn!("cannot watch {} for changes: {e}", path.display()),
        }
    }

    /// Refresh time-based widgets right after resume from suspend or a clock change.
    fn watch_time_changes(&mut self) {
        let result = TimeChange::new().and_then(|tc| {
            let source = Generic::new(tc.fd()?, Interest::READ, Mode::Level);
            self.handle
                .insert_source(source, move |_, _, shell: &mut Shell| {
                    if tc.check() {
                        shell.on_time_change();
                    }
                    Ok(PostAction::Continue)
                })
                .map_err(|e| io::Error::other(e.to_string()))
        });
        if let Err(e) = result {
            log::warn!("cannot watch for clock changes: {e}");
        }
    }

    fn on_time_change(&mut self) {
        log::info!("wall clock changed (resume or time set), refreshing");
        self.shared.plugins.borrow_mut().time_changed();
        let now = Instant::now();
        let mut env = Env {
            globals: &self.globals,
            text: &mut self.text,
            config: &self.config,
        };
        for panel in self.outputs.values_mut().filter_map(|e| e.panel.as_mut()) {
            panel.time_changed(&mut env, now);
        }
        self.arm_timer();
        self.update_night();
    }

    fn on_config_event(&mut self) {
        let changed = self.watcher.as_mut().is_some_and(|w| w.read());
        if !changed || self.reload_pending {
            return;
        }
        let scheduled =
            self.handle
                .insert_source(Timer::from_duration(RELOAD_DELAY), |_, _, shell: &mut Shell| {
                    shell.reload_pending = false;
                    // Errors are already logged; the previous configuration stays.
                    let _ = shell.reload_config();
                    TimeoutAction::Drop
                });
        match scheduled {
            Ok(_) => self.reload_pending = true,
            Err(e) => log::error!("cannot schedule config reload: {e}"),
        }
    }

    /// Write labwc's configuration (keyboard, shortcuts, desktops, windows) and have labwc read it
    /// again.
    pub fn sync_labwc(&mut self) {
        if crate::labwc::sync(&self.config)
            && let Err(e) =
                crate::spawn::spawn(&self.handle, std::path::Path::new("labwc"), &["--reconfigure"])
        {
            log::warn!("labwc --reconfigure: {e}");
        }
    }

    /// Re-read the config file; on error keep the current configuration.
    fn reload_config(&mut self) -> Result<(), String> {
        let path = self
            .config_path
            .clone()
            .ok_or("no configuration path (HOME not set)")?;
        log::info!("reloading configuration");
        match crate::read_config(&path) {
            Ok(config) => {
                self.apply_config(config);
                Ok(())
            }
            Err(e) => {
                log::warn!("keeping the previous configuration");
                Err(e)
            }
        }
    }

    /// Bind the control socket and accept connections in the event loop. Another running
    /// instance is a start error; other failures only disable the socket.
    fn listen(&mut self) -> Result<Option<PathBuf>, StartError> {
        let Some(path) = ipc::socket_path() else {
            log::warn!("XDG_RUNTIME_DIR not set, control socket disabled");
            return Ok(None);
        };
        let listener = match ipc::bind(&path) {
            Ok(l) => l,
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => return Err(StartError(e.to_string())),
            Err(e) => {
                log::warn!("control socket disabled: {}: {e}", path.display());
                return Ok(None);
            }
        };
        let accept = |_: Readiness, listener: &mut NoIoDrop<UnixListener>, shell: &mut Shell| {
            loop {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if let Err(e) = stream.set_nonblocking(true) {
                            log::debug!("ipc: {e}");
                            continue;
                        }
                        let source = Generic::new(stream, Interest::READ, Mode::Level);
                        let token = match shell.handle.insert_source(source, serve()) {
                            Ok(t) => t,
                            Err(e) => {
                                log::warn!("ipc: cannot watch connection: {e}");
                                continue;
                            }
                        };
                        // Drop clients that never send a full command. Removing an already
                        // finished connection is a no-op (tokens are versioned).
                        let timeout = Timer::from_duration(IPC_TIMEOUT);
                        let dropped = shell
                            .handle
                            .insert_source(timeout, move |_, _, shell: &mut Shell| {
                                shell.handle.remove(token);
                                TimeoutAction::Drop
                            });
                        if let Err(e) = dropped {
                            log::warn!("ipc: cannot time out connection: {e}");
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) => {
                        log::warn!("ipc: accept failed: {e}");
                        break;
                    }
                }
            }
            Ok(PostAction::Continue)
        };
        match self
            .handle
            .insert_source(Generic::new(listener, Interest::READ, Mode::Level), accept)
        {
            Ok(_) => {
                log::info!("control socket: {}", path.display());
                Ok(Some(path))
            }
            Err(e) => {
                log::warn!("control socket disabled: {e}");
                let _ = std::fs::remove_file(&path);
                Ok(None)
            }
        }
    }

    /// Run one control command and return the reply line.
    fn handle_command(&mut self, line: &str) -> String {
        let command = match ipc::Command::parse(line) {
            Ok(c) => c,
            Err(e) => return format!("error: {e}"),
        };
        log::info!("ipc: {command:?}");
        match command {
            ipc::Command::WriteImage(path) => match self.flash_start(path) {
                Ok(()) => "ok".into(),
                Err(e) => format!("error: {e}"),
            },
            ipc::Command::Reload => match self.reload_config() {
                Ok(()) => "ok".into(),
                Err(e) => format!("error: {}", e.replace('\n', " | ")),
            },
            ipc::Command::Plugins => {
                // A plugin's script that changed on disk is loaded again.
                self.sync_desktop();
                // A removed plugin leaves its widget and tiles empty.
                self.redraw_tiles(None);
                self.refresh_panels();
                "ok".into()
            }
            ipc::Command::Quit => {
                self.running = false;
                "ok".into()
            }
            ipc::Command::EditPanel => {
                if !self.outputs.values().any(|e| e.panel.is_some()) {
                    return "error: no panel to edit".into();
                }
                let on = !self.editing;
                self.set_editing(on);
                format!("ok: edit mode {}", if on { "on" } else { "off" })
            }
            ipc::Command::Run => {
                self.open_runner();
                "ok".into()
            }
            ipc::Command::Lock => {
                self.lock_screen();
                "ok".into()
            }
            ipc::Command::Screensaver => {
                self.show_screensaver(crate::screensaver::Mode::Preview);
                "ok".into()
            }
            ipc::Command::ScreensaverEdit => {
                self.show_screensaver(crate::screensaver::Mode::Edit);
                "ok".into()
            }
            ipc::Command::Session(action) => {
                self.session(action);
                "ok".into()
            }
            ipc::Command::VolumeUp
            | ipc::Command::VolumeDown
            | ipc::Command::VolumeMute
            | ipc::Command::BrightnessUp
            | ipc::Command::BrightnessDown => self.media_key(command),
            ipc::Command::Screenshot => {
                self.take_screenshot();
                "ok".into()
            }
            ipc::Command::ScreenshotArea => self.select_area(),
            ipc::Command::NightLight(on) => {
                self.night_override = on;
                self.update_night();
                format!("ok: {} K", self.night.kelvin())
            }
            ipc::Command::Quiet(on) => {
                let on = on.unwrap_or(!self.shared.notes.borrow().quiet);
                self.set_quiet(on);
                format!("ok: do not disturb {}", if on { "on" } else { "off" })
            }
            ipc::Command::NightLightToggle => {
                self.night_override = Some(self.night.kelvin() >= crate::night::NEUTRAL);
                self.update_night();
                format!("ok: {} K", self.night.kelvin())
            }
            ipc::Command::SpeechToggle => {
                let on = !self.config.accessibility.speech;
                let Some(path) = self.config_path.clone() else {
                    return "error: no configuration file".into();
                };
                match jantar_config::edit::ConfigDoc::load(&path)
                    .and_then(|mut doc| doc.change(|d| d.set(&["accessibility", "speech"], on)))
                {
                    // Said when the file is read again.
                    Ok(_) => format!("ok: speech {}", if on { "on" } else { "off" }),
                    Err(e) => format!("error: {e}"),
                }
            }
            ipc::Command::SpeakStatus => {
                self.say_status();
                "ok".into()
            }
            ipc::Command::ScreenKeyboardToggle => match self.toggle_osk() {
                Ok(shown) => format!("ok: keyboard {}", if shown { "shown" } else { "hidden" }),
                Err(e) => format!("error: wvkbd: {e}"),
            },
            ipc::Command::Version => format!("ok: jantar-shell {}", env!("CARGO_PKG_VERSION")),
            ipc::Command::WallpaperNext | ipc::Command::WallpaperPrev => {
                if self.slideshows.is_empty() {
                    return "error: the slideshow is off (wallpaper.mode is not \"slideshow\")".into();
                }
                let forward = command == ipc::Command::WallpaperNext;
                let keys: Vec<Option<String>> = self.slideshows.iter().map(|s| s.key.clone()).collect();
                let mut names = Vec::new();
                for key in keys {
                    names.extend(self.slideshow_step(key.as_deref(), forward));
                    // The next automatic change comes a full interval after this one.
                    self.arm_slideshow_timer(key.as_deref());
                }
                self.update_wallpapers();
                if names.is_empty() {
                    "error: no images in the slideshow directory".into()
                } else {
                    format!("ok: {}", names.join(", "))
                }
            }
        }
    }

    /// Bring wallpapers and panels in line with a new configuration.
    fn apply_config(&mut self, new: Config) {
        if new == self.config {
            log::info!("configuration unchanged");
            return;
        }
        let old = std::mem::replace(&mut self.config, new);
        if old.keyboard != self.config.keyboard
            || old.term.quake.key != self.config.term.quake.key
            || old.desktops != self.config.desktops
            || old.keys != self.config.keys
            || old.input != self.config.input
            || old.windows != self.config.windows
            || old.theme != self.config.theme
            || old.cursor != self.config.cursor
            || old.accessibility.magnifier != self.config.accessibility.magnifier
        {
            self.sync_labwc();
        }
        if old.cursor != self.config.cursor {
            self.tell_cursor();
        }
        if old.accessibility != self.config.accessibility {
            self.tell_accessibility(&old.accessibility);
        }
        if old.theme != self.config.theme
            || old.accessibility.text_scale != self.config.accessibility.text_scale
        {
            let scale = self.config.accessibility.text_scale.get();
            crate::qt::follow(&self.config.theme);
            self.osk.restyle(&self.config.theme, scale);
        }
        if old.night_light != self.config.night_light {
            self.night_place = crate::night::place(&self.config.night_light);
            self.update_night();
        }
        let same_but_panels = |a: &jantar_config::Screensaver, b: &jantar_config::Screensaver| {
            jantar_config::Screensaver {
                panels: Vec::new(),
                ..a.clone()
            } == jantar_config::Screensaver {
                panels: Vec::new(),
                ..b.clone()
            }
        };
        // The panels changed (one was dragged, or the settings changed the list): made again
        // where they are, below, once a newly named plugin runs.
        let rebuild_saver_panels = old.screensaver != self.config.screensaver
            && self.screensaver.is_shown()
            && same_but_panels(&old.screensaver, &self.config.screensaver);
        if old.screensaver != self.config.screensaver && !rebuild_saver_panels {
            // Shown with the old look: it goes, and comes back with the next idle time.
            self.hide_screensaver();
            if (old.screensaver.after.get() > 0) != (self.config.screensaver.after.get() > 0) {
                // The small copy of the wallpaper is made (or no longer) for it.
                self.update_wallpapers();
            }
        }
        let qh = self.qh.clone();
        self.idle.arm(
            &self.config.power,
            self.config.screensaver.after.get(),
            self.seat.as_ref(),
            &qh,
        );
        if old.displays != self.config.displays || old.profiles != self.config.profiles {
            crate::displays::restore(&self.config);
            // The primary monitor (where the panel stands) may have changed.
            self.sync_panels(&qh);
        }
        // A changed panel moves the icons' area: `sync_panels` above (`sync_desktop`) did it.
        if old.desktop.tiles != self.config.desktop.tiles
            || old.plugins != self.config.plugins
            || old.screensaver.panels != self.config.screensaver.panels
            || old.screensaver.clock != self.config.screensaver.clock
            || (old.screensaver.after.get() > 0) != (self.config.screensaver.after.get() > 0)
        {
            // (The screensaver's plugin panels are loaded there too.)
            self.sync_desktop();
        }
        if rebuild_saver_panels {
            let qh = self.qh.clone();
            with_saver_look!(self, |look| self.screensaver.rebuild_panels(
                &self.globals,
                &qh,
                look,
                &mut self.text
            ));
            self.arm_saver_timer();
        }
        if old.theme != self.config.theme {
            self.redraw_tiles(None);
        }
        // The icons, not the tiles (a dragged tile saves the file: the icons stay).
        let no_tiles = |d: &jantar_config::Desktop| jantar_config::Desktop {
            tiles: Vec::new(),
            ..d.clone()
        };
        let icons_changed = no_tiles(&old.desktop) != no_tiles(&self.config.desktop);
        if (icons_changed || old.theme != self.config.theme)
            && !self
                .desktop
                .rescan(&self.globals, &self.qh, &mut self.text, &self.config, self.lang)
        {
            self.desktop
                .rebuild(&self.globals, &self.qh, &mut self.text, &self.config);
        }
        self.sync_tray();
        self.sync_volume();
        self.sync_bluetooth();
        if toolkit_theme(old.theme.scheme) != toolkit_theme(self.config.theme.scheme) {
            self.tell_toolkits();
        }
        let clipboard = &self.config.panel.widget.clipboard;
        if old.panel.widget.clipboard != *clipboard && self.clipboard.set_images(clipboard.clone()) {
            self.clipboard_changed();
        }
        if old.notifications != self.config.notifications {
            self.sync_notes();
            self.sync_notifier();
            // Corner and number shown apply to the notifications on screen too.
            self.bubbles.closed();
            self.reshow_notes();
        }
        if old.wallpaper != self.config.wallpaper {
            // The transition's kind and length do not restart the countdown.
            let plan = |w| {
                Self::wanted_slideshows(w)
                    .into_iter()
                    .map(|(k, s)| (k, s.dir, s.set, s.interval, s.shuffle))
                    .collect::<Vec<_>>()
            };
            if plan(&old.wallpaper) != plan(&self.config.wallpaper) {
                self.sync_slideshow();
            }
            self.update_wallpapers();
        } else if (old.panel.blur.get() > 0) != (self.config.panel.blur.get() > 0) {
            // The small copy for the blur is made (or no longer) with the wallpaper.
            self.update_wallpapers();
        }
        if old.panel != self.config.panel
            || old.theme != self.config.theme
            || old.plugins != self.config.plugins
        {
            self.rebuild_panels();
            // `panel.outputs` may have changed.
            self.sync_panels(&qh);
            self.arm_timer();
        }
    }

    /// Update due widgets and schedule the next wake-up.
    fn on_timer(&mut self) -> TimeoutAction {
        let now = Instant::now();
        let mut env = Env {
            globals: &self.globals,
            text: &mut self.text,
            config: &self.config,
        };
        let mut next: Option<Instant> = None;
        // A panel with a menu open does not hide.
        let menu_on = self.menu.as_ref().map(|m| m.output);
        let app_menu_on = self.app_menu.as_ref().map(|m| m.output);
        for (id, entry) in &mut self.outputs {
            let Some(panel) = entry.panel.as_mut() else {
                continue;
            };
            let busy = menu_on == Some(*id) || app_menu_on == Some(*id);
            panel.update(&mut env, now, busy);
            next = match (next, panel.next_update()) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        }
        match next {
            Some(t) => TimeoutAction::ToInstant(t),
            // Nothing is time-based; the timer is re-armed when that changes.
            None => TimeoutAction::Drop,
        }
    }

    fn add_output(&mut self, qh: &QueueHandle<Self>, output: WlOutput) {
        let Some(info) = self.output_state.info(&output) else {
            return;
        };
        log::info!("output added: {}", describe(&info));
        let wallpaper = Wallpaper::new(
            &self.globals,
            qh,
            &output,
            self.config.wallpaper.color,
            info.scale_factor,
        );
        self.outputs.insert(
            info.id,
            OutputEntry {
                name: info.name.unwrap_or_default(),
                output,
                wallpaper,
                panel: None,
                backdrop: None,
            },
        );
        self.sync_panels(qh);
    }

    /// Registry names of the outputs that should have a panel.
    fn panel_targets(&self) -> Vec<u32> {
        let infos: Vec<OutputInfo> = self
            .outputs
            .values()
            .filter_map(|e| self.output_state.info(&e.output))
            .collect();
        match &self.config.panel.outputs {
            Outputs::All => infos.iter().map(|i| i.id).collect(),
            Outputs::Named(names) => infos
                .iter()
                .filter(|i| i.name.as_ref().is_some_and(|n| names.contains(n)))
                .map(|i| i.id)
                .collect(),
            Outputs::Primary => self.primary_output().into_iter().collect(),
        }
    }

    /// Wayland has no "primary" output: the one saved as primary (`[[display]]`), else the
    /// one at (0, 0), else any. Ties (two outputs briefly sharing (0, 0) during a layout
    /// change, or none there) go to the lowest connector name, as in jantar-settings'
    /// `auto_primary`; `update_output` re-checks it. The panel (`"primary"`) and the desktop
    /// icons stand there.
    fn primary_output(&self) -> Option<u32> {
        let infos: Vec<OutputInfo> = self
            .outputs
            .values()
            .filter_map(|e| self.output_state.info(&e.output))
            .collect();
        // The layout the display thread chose (it sees monitors that are off too);
        // before it has run, the profile for the monitors that are on.
        let layout = crate::displays::active().unwrap_or_else(|| {
            let seen: Vec<Seen> = infos.iter().map(output_seen).collect();
            self.config.layout_for(&seen).1.to_vec()
        });
        let saved = |i: &&OutputInfo| layout.iter().any(|d| d.primary && d.sees(&output_seen(i)));
        infos
            .iter()
            .filter(saved)
            .min_by_key(|i| i.id)
            .or_else(|| {
                infos
                    .iter()
                    .filter(|i| i.logical_position == Some((0, 0)))
                    .min_by_key(|i| (&i.name, i.id))
            })
            .or_else(|| infos.iter().min_by_key(|i| (&i.name, i.id)))
            .map(|i| i.id)
    }

    /// Put the desktop icons and tiles on every output (beside the panels), the primary
    /// one first: icons without a monitor of their own stand there.
    fn sync_desktop(&mut self) {
        let primary = self.primary_output();
        let mut ids: Vec<u32> = self.outputs.keys().copied().collect();
        ids.sort_by_key(|&id| (Some(id) != primary, id));
        let hosts: Vec<desktop::Host> = ids
            .into_iter()
            .filter_map(|id| {
                let entry = self.outputs.get(&id)?;
                let info = self.output_state.info(&entry.output)?;
                let (w, h) = output_size(&info);
                let (w, h) = (w as i32, h as i32);
                let mut area = (0, 0, w, h);
                if entry.panel.is_some() {
                    let t = self.config.panel.size.get() as i32;
                    area = match self.config.panel.edge {
                        Edge::Bottom => (0, 0, w, h - t),
                        Edge::Top => (0, t, w, h - t),
                        Edge::Left => (t, 0, w - t, h),
                        Edge::Right => (0, 0, w - t, h),
                    };
                }
                Some(desktop::Host {
                    output: id,
                    name: info.name.clone().unwrap_or_default(),
                    parent: entry.wallpaper.layer.wl_surface().clone(),
                    origin: info.logical_position.unwrap_or((0, 0)),
                    size: (w, h),
                    area,
                    scale120: entry.wallpaper.scale120(),
                })
            })
            .collect();
        let restarted = self.shared.plugins.borrow_mut().sync(&self.config, self.lang);
        if restarted {
            // The panels' plugin widgets hold the old plugins.
            self.rebuild_panels();
        }
        self.tiles.sync(
            &self.globals,
            &self.qh,
            &mut self.text,
            &self.shared.icons,
            &self.config,
            &self.shared.plugins.borrow(),
            &hosts,
        );
        self.desktop
            .set_hosts(&self.globals, &self.qh, &mut self.text, &self.config, hosts);
    }

    /// Redraw the tiles of `plugin` (None: all of them, e.g. the theme changed).
    fn redraw_tiles(&mut self, plugin: Option<&str>) {
        self.tiles.redraw(
            &self.globals,
            &mut self.text,
            &self.shared.icons,
            &self.config,
            &self.shared.plugins.borrow(),
            plugin,
        );
    }

    /// Panel `index` of `[[screensaver.panels]]` was dragged: write its new place.
    fn save_saver_panel(&mut self, index: usize, at: (jantar_config::Fraction, jantar_config::Fraction)) {
        let Some(path) = self.config_path.clone() else {
            log::warn!("no configuration file to save the screensaver's panels to");
            return;
        };
        // From the file as it is now, not from `self.config`: that is read again only
        // after a short delay, and a second drop in it would put the first panel back.
        let saved = jantar_config::edit::ConfigDoc::load(&path).and_then(|mut doc| {
            let mut panels = doc.config()?.screensaver.panels;
            let p = panels
                .get_mut(index)
                .ok_or("the panel is no longer in the list")?;
            (p.x, p.y) = at;
            doc.change(|d| d.set_saver_panels(&panels))
        });
        match saved {
            Ok(_) => log::info!(
                "screensaver panel {index} placed at {:.3}, {:.3}",
                at.0.get(),
                at.1.get()
            ),
            Err(e) => log::warn!("cannot save the screensaver's panels: {e}"),
        }
    }

    /// Write `[[desktop.tiles]]`.
    fn save_tiles(&mut self, tiles: &[jantar_config::Tile]) {
        let Some(path) = self.config_path.clone() else {
            log::warn!("no configuration file to save the tiles to");
            return;
        };
        match jantar_config::edit::ConfigDoc::load(&path)
            .and_then(|mut doc| doc.change(|d| d.set_tiles(tiles)))
        {
            Ok(_) => log::info!("desktop tiles saved"),
            Err(e) => log::warn!("cannot save the desktop tiles: {e}"),
        }
    }

    /// Watch the desktop directory and the trash; read the icons.
    fn watch_desktop(&mut self) {
        self.desktop
            .rescan(&self.globals, &self.qh, &mut self.text, &self.config, self.lang);
        let result = desktop::DirWatch::new(desktop::Desktop::watched_dirs()).and_then(|w| {
            let source = Generic::new(w.fd()?, Interest::READ, Mode::Level);
            let mut w = w;
            self.handle
                .insert_source(source, move |_, _, shell: &mut Shell| {
                    if w.read() {
                        // The trash may have appeared: watch it too.
                        w.rearm();
                        let editing = shell.desktop.editing();
                        shell.desktop.rescan(
                            &shell.globals,
                            &shell.qh,
                            &mut shell.text,
                            &shell.config,
                            shell.lang,
                        );
                        // The edited file went away: the keyboard goes back.
                        if editing && !shell.desktop.editing() {
                            shell.desktop_keyboard(false);
                        }
                    }
                    Ok(PostAction::Continue)
                })
                .map_err(|e| io::Error::other(e.to_string()))
        });
        if let Err(e) = result {
            log::warn!("cannot watch the desktop directory: {e}");
        }
    }

    /// The output whose panel has `surface`.
    fn panel_of(&self, surface: &WlSurface) -> Option<u32> {
        self.outputs
            .iter()
            .find(|(_, e)| e.panel.as_ref().is_some_and(|p| p.layer.wl_surface() == surface))
            .map(|(&id, _)| id)
    }

    /// What a panel widget asked for.
    fn panel_request(&mut self, output: u32, r: panel::PanelRequest) {
        log::debug!(
            "panel on output {output}: {:?} from widget at {:?}",
            r.request,
            r.widget
        );
        match r.request {
            jantar_ui::Request::AppMenu => self.toggle_app_menu(output, r.widget),
            jantar_ui::Request::Launch(id) => {
                self.close_app_menu();
                if let Some(app) = self.apps.iter().find(|a| a.id == id).cloned() {
                    self.launch(&app);
                }
            }
            jantar_ui::Request::AppClick(id) => {
                self.close_app_menu();
                self.app_click(&id);
            }
            jantar_ui::Request::WindowClick(key) => {
                self.close_app_menu();
                self.window_click(key);
            }
            jantar_ui::Request::WindowClose(key) => {
                self.toplevels
                    .act(key, toplevels::Action::Close, self.seat.as_ref());
            }
            jantar_ui::Request::NetworkMenu { x, y } => {
                self.open_network_menu(output, (f64::from(x), f64::from(y)));
            }
            jantar_ui::Request::Wifi { x, y } => {
                if self.nm_wifi || network::has_wifi() {
                    self.open_wifi(output, r.widget, true);
                } else if self.nm_state.link != network::Link::Unavailable {
                    // NetworkManager without Wi-Fi: the popup's VPN part.
                    self.open_wifi(output, r.widget, false);
                } else {
                    self.open_network_menu(output, (f64::from(x), f64::from(y)));
                }
            }
            jantar_ui::Request::BatteryMenu { x, y } => {
                self.open_battery_menu(output, (f64::from(x), f64::from(y)));
            }
            jantar_ui::Request::Calendar => self.open_calendar(output, r.widget),
            jantar_ui::Request::Volume => self.open_volume(output, r.widget),
            jantar_ui::Request::Bluetooth => self.open_bluetooth(output, r.widget),
            jantar_ui::Request::Disks => self.open_disks(output, r.widget),
            jantar_ui::Request::Clipboard => self.open_clipboard(output, r.widget),
            jantar_ui::Request::ScreenKeyboard => {
                let _ = self.toggle_osk();
            }
            jantar_ui::Request::Notifications => self.open_notes(output, r.widget),
            jantar_ui::Request::PanelMenu { x, y } => {
                self.open_panel_menu(output, (f64::from(x), f64::from(y)))
            }
            jantar_ui::Request::ClockMenu { x, y } => {
                self.open_clock_menu(output, (f64::from(x), f64::from(y)))
            }
            jantar_ui::Request::WindowMenu { key, x, y } => {
                self.open_window_menu(output, key, (f64::from(x), f64::from(y)));
            }
            jantar_ui::Request::AppItemMenu { id, x, y } => {
                self.open_app_item_menu(&id, ItemMenuOn::Panel(output, (f64::from(x), f64::from(y))));
            }
            jantar_ui::Request::Tray { key, button, x, y } => {
                self.close_app_menu();
                let Some(t) = &self.tray else { return };
                // Left: its action, or its menu when that is all it has (or it has no
                // action); right: its menu. A menu that comes opens here.
                let cmd = match button {
                    jantar_ui::Button::Left => tray::Cmd::Activate(key.clone()),
                    jantar_ui::Button::Middle => tray::Cmd::Secondary(key.clone()),
                    jantar_ui::Button::Right => tray::Cmd::Menu(key.clone()),
                };
                t.send(cmd);
                self.tray_menu = Some((key, output, (f64::from(x), f64::from(y))));
            }
            jantar_ui::Request::TrayScroll { key, steps } => {
                if let Some(t) = &self.tray {
                    t.send(tray::Cmd::Scroll(key, steps));
                }
            }
            jantar_ui::Request::Desktop(index) => self.workspaces.activate(index),
            jantar_ui::Request::DesktopStep(steps) => {
                self.workspaces.step(steps, self.config.desktops.wheel_wrap)
            }
        }
    }

    /// Start the volume threads when a panel shows the widget, stop them when none does.
    fn sync_volume(&mut self) {
        let wanted = self.volume_keys || self.config.panel.widgets.iter().any(|w| w == "volume");
        match (wanted, self.volume.is_some()) {
            (true, false) => {
                if let Some((backend, control)) = volume::start(self.vol_tx.clone()) {
                    self.volume = Some(backend);
                    self.shared.volume.borrow_mut().control = Some(control);
                }
            }
            (false, true) => {
                self.volume = None;
                *self.shared.volume.borrow_mut() = volume::Mixer::default();
            }
            _ => {}
        }
    }

    pub fn night_mut(&mut self) -> &mut crate::night::Night {
        &mut self.night
    }

    pub fn clipboard_mut(&mut self) -> &mut crate::clipboard::Clipboard {
        &mut self.clipboard
    }

    /// Text or a picture copied by some program: first in the history, and in an open popup.
    fn clipboard_read(&mut self, entry: crate::clipboard::Entry) {
        if self.clipboard.add(entry) {
            self.clipboard_changed();
        }
    }

    /// The clipboard history changed: an open popup shows it as it is now.
    fn clipboard_changed(&mut self) {
        log::debug!("clipboard: {} in the history", self.clipboard.history.len());
        if let Some(menu) = self.menu.as_mut().filter(|m| m.is_clip()) {
            let history = &self.clipboard.history;
            menu.clip_set(&self.globals, &mut self.text, &self.config.theme, history);
        }
    }

    /// The clipboard history popup beside the widget of the panel on `output`.
    fn open_clipboard(&mut self, output: u32, widget: (f64, f64, f64, f64)) {
        let Some(seat) = self.seat.clone() else { return };
        self.close_app_menu();
        self.menu = None;
        let Some(entry) = self.outputs.get(&output) else {
            return;
        };
        let Some(panel) = &entry.panel else { return };
        let place = Placement {
            parent: Parent::Layer(&panel.layer),
            output,
            at: (widget.0, widget.1),
            seat: &seat,
            serial: self.last_press,
            scale120: entry.wallpaper.scale120(),
        };
        let popup = crate::clip_popup::ClipPopup::new(self.lang, &self.clipboard.history);
        let beside = (widget, self.config.panel.edge);
        self.menu = ContextMenu::open_clip(&self.globals, &self.qh, place, beside, popup);
        if let Some(m) = self.menu.as_mut() {
            m.opener = Some(Opener::Clipboard);
            log::debug!("clipboard popup opened beside {widget:?}");
        }
    }

    /// Set the night light's colours for now and arm the timer of the next change.
    fn update_night(&mut self) {
        let mut cfg = self.config.night_light.clone();
        match self.night_override {
            Some(true) => {
                cfg.enabled = true;
                cfg.schedule = jantar_config::NightSchedule::Always;
            }
            Some(false) => cfg.enabled = false,
            None => {}
        }
        let (kelvin, wait) = crate::night::temperature(&cfg, self.night_place, &jantar_config::time::now());
        let outputs: Vec<WlOutput> = self.output_state.outputs().collect();
        let qh = self.qh.clone();
        self.night.set(kelvin, &outputs, &qh);
        if let Some(token) = self.night_timer.take() {
            self.handle.remove(token);
        }
        if !cfg.enabled {
            return;
        }
        log::debug!("night light: {kelvin} K, next check in {}s", wait.as_secs());
        let timer = Timer::from_duration(wait);
        match self.handle.insert_source(timer, |_, _, shell: &mut Shell| {
            shell.night_timer = None;
            shell.update_night();
            TimeoutAction::Drop
        }) {
            Ok(token) => self.night_timer = Some(token),
            Err(e) => log::warn!("night light timer: {e}"),
        }
    }

    /// Start the Bluetooth thread when a panel shows the widget, stop it when none does.
    fn sync_bluetooth(&mut self) {
        let wanted = self.config.panel.widgets.iter().any(|w| w == "bluetooth");
        match (wanted, self.bluetooth.is_some()) {
            (true, false) => self.bluetooth = crate::bluetooth::start(self.bt_tx.clone()),
            (false, true) => {
                self.bluetooth = None;
                *self.shared.bluetooth.borrow_mut() = crate::bluetooth::BtState::default();
                self.refresh_panels();
            }
            _ => {}
        }
    }

    /// BlueZ's state: the widget (when what it shows changed) and the open popup.
    fn bluetooth_changed(&mut self, state: crate::bluetooth::BtState) {
        let shown = |s: &crate::bluetooth::BtState| (s.adapter, s.powered, s.powered && s.connected());
        let redraw = shown(&self.shared.bluetooth.borrow()) != shown(&state);
        *self.shared.bluetooth.borrow_mut() = state.clone();
        if redraw {
            self.refresh_panels();
        }
        if let Some(menu) = self.menu.as_mut() {
            menu.bluetooth(&self.globals, &mut self.text, &self.config.theme, |b| {
                (b.set_state(state), ())
            });
        }
    }

    /// The history from `[notifications]`: its length and "do not disturb".
    fn sync_notes(&mut self) {
        let cfg = &self.config.notifications;
        let mut log = self.shared.notes.borrow_mut();
        log.trim(cfg.history.get() as usize);
        log.quiet = cfg.do_not_disturb;
        drop(log);
        self.notes_changed();
    }

    /// The history changed: the bells, and the list when it is open.
    fn notes_changed(&mut self) {
        self.refresh_panels();
        if let Some(menu) = self.menu.as_mut() {
            menu.notes(&self.globals, &mut self.text, &self.config.theme, |n| {
                (n.refresh(), ())
            });
        }
    }

    /// Turn "do not disturb" on or off and save it in jantar.toml.
    fn set_quiet(&mut self, on: bool) {
        self.shared.notes.borrow_mut().quiet = on;
        self.notes_changed();
        if self.config.notifications.do_not_disturb == on {
            return;
        }
        let Some(path) = self.config_path.clone() else {
            log::warn!("no configuration file to save \"do not disturb\" to");
            return;
        };
        match jantar_config::edit::ConfigDoc::load(&path)
            .and_then(|mut doc| doc.change(|d| d.set(&["notifications", "do_not_disturb"], on)))
        {
            Ok(_) => log::info!("do not disturb: {}", if on { "on" } else { "off" }),
            Err(e) => log::warn!("cannot save \"do not disturb\": {e}"),
        }
    }

    /// The notification history beside the widget of the panel on `output`.
    fn open_notes(&mut self, output: u32, widget: (f64, f64, f64, f64)) {
        let Some(seat) = self.seat.clone() else { return };
        self.close_app_menu();
        self.menu = None;
        let Some(entry) = self.outputs.get(&output) else {
            return;
        };
        let Some(panel) = &entry.panel else { return };
        let place = Placement {
            parent: Parent::Layer(&panel.layer),
            output,
            at: (widget.0, widget.1),
            seat: &seat,
            serial: self.last_press,
            scale120: entry.wallpaper.scale120(),
        };
        let popup = crate::notes_popup::NotesPopup::new(self.lang, self.shared.notes.clone());
        let beside = (widget, self.config.panel.edge);
        self.menu = ContextMenu::open_notes(&self.globals, &self.qh, place, beside, popup);
        if let Some(m) = self.menu.as_mut() {
            m.opener = Some(Opener::Notifications);
        }
        // The dot on the bells goes.
        self.refresh_panels();
    }

    /// The Bluetooth popup beside the widget of the panel on `output`.
    fn open_bluetooth(&mut self, output: u32, widget: (f64, f64, f64, f64)) {
        let Some(seat) = self.seat.clone() else { return };
        self.close_app_menu();
        self.menu = None;
        let Some(entry) = self.outputs.get(&output) else {
            return;
        };
        let Some(panel) = &entry.panel else { return };
        let place = Placement {
            parent: Parent::Layer(&panel.layer),
            output,
            at: (widget.0, widget.1),
            seat: &seat,
            serial: self.last_press,
            scale120: entry.wallpaper.scale120(),
        };
        let has_settings = spawn::find_own(BT_SETTINGS).is_some();
        let state = self.shared.bluetooth.borrow().clone();
        let popup = crate::bt_popup::BtPopup::new(self.lang, state, self.bluetooth.clone(), has_settings);
        let beside = (widget, self.config.panel.edge);
        self.menu = ContextMenu::open_bluetooth(&self.globals, &self.qh, place, beside, popup);
        if let Some(m) = self.menu.as_mut() {
            m.opener = Some(Opener::Bluetooth);
            log::debug!("bluetooth popup opened beside {widget:?}");
        }
    }

    /// The removable disks popup beside the widget of the panel on `output`.
    fn open_disks(&mut self, output: u32, widget: (f64, f64, f64, f64)) {
        let Some(seat) = self.seat.clone() else { return };
        self.close_app_menu();
        self.menu = None;
        let Some(entry) = self.outputs.get(&output) else {
            return;
        };
        let Some(panel) = &entry.panel else { return };
        let place = Placement {
            parent: Parent::Layer(&panel.layer),
            output,
            at: (widget.0, widget.1),
            seat: &seat,
            serial: self.last_press,
            scale120: entry.wallpaper.scale120(),
        };
        let list = self.shared.disks.borrow().clone();
        let mut popup = crate::disks_popup::DisksPopup::new(self.lang, list, self.disks.clone());
        popup.set_flash(self.flash_now());
        let beside = (widget, self.config.panel.edge);
        self.menu = ContextMenu::open_disks(&self.globals, &self.qh, place, beside, popup);
        if let Some(m) = self.menu.as_mut() {
            m.opener = Some(Opener::Disks);
            log::debug!("disks popup opened beside {widget:?}");
        }
    }

    /// The new list of removable disks: the panel widget and an open popup follow it.
    fn disks_changed(&mut self, list: Vec<crate::disks::Disk>) {
        let mounted = |l: &[crate::disks::Disk]| l.iter().any(|d| d.mounted.is_some());
        let old = self.shared.disks.replace(list.clone());
        let looks_other = old.is_empty() != list.is_empty() || mounted(&old) != mounted(&list);
        if let Some(menu) = self.menu.as_mut().filter(|m| m.is_disks()) {
            if list.is_empty() {
                self.menu = None;
            } else {
                menu.disks(&self.globals, &mut self.text, &self.config.theme, |d| {
                    (d.set_disks(list), ())
                });
            }
        }
        if looks_other {
            self.refresh_panels();
        }
    }

    /// No use for a while (see `idle`).
    pub fn idled(&mut self, kind: idle::Kind) {
        if self.idle.inhibited {
            log::debug!("idle: {kind:?} held back by a program");
            self.idle.hold(kind);
            return;
        }
        log::info!("idle: {kind:?}");
        match kind {
            idle::Kind::Screensaver => self.show_screensaver(crate::screensaver::Mode::Idle),
            idle::Kind::ScreenOff => {
                // Nothing moves on screens that are off.
                self.screensaver.pause();
                let outputs: Vec<WlOutput> = self.output_state.outputs().collect();
                self.idle.screens_off(outputs.into_iter(), &self.qh);
            }
            idle::Kind::Lock => {
                // Under the lock it is not seen.
                self.screensaver.pause();
                self.lock_screen();
            }
        }
    }

    /// A program began (or ended) keeping the computer from going idle, through logind.
    fn idle_inhibited(&mut self, inhibited: bool) {
        log::info!(
            "idle: {}",
            if inhibited {
                "held back by a program"
            } else {
                "no longer held back"
            }
        );
        self.idle.inhibited = inhibited;
        // The time without use counts from now, or what came meanwhile would not come again.
        // Not under a screensaver or on dark screens: the first use must still end those, and
        // nobody was here meanwhile, so what was held back (the lock) is due now.
        if inhibited {
            return;
        }
        if self.screensaver.is_shown() || self.idle.is_off() {
            for kind in self.idle.take_held() {
                if kind != idle::Kind::Screensaver {
                    self.idled(kind);
                }
            }
        } else {
            self.idle.disarm();
            let qh = self.qh.clone();
            self.idle.arm(
                &self.config.power,
                self.config.screensaver.after.get(),
                self.seat.as_ref(),
                &qh,
            );
        }
    }

    /// In use again.
    pub fn resumed(&mut self, kind: idle::Kind) {
        self.idle.forget(kind);
        match kind {
            idle::Kind::ScreenOff => {
                let outputs: Vec<WlOutput> = self.output_state.outputs().collect();
                self.idle.screens_on(outputs.into_iter(), &self.qh);
            }
            // (Placing the panels ends only by hand.)
            idle::Kind::Screensaver if !self.screensaver.editing() => self.hide_screensaver(),
            idle::Kind::Screensaver | idle::Kind::Lock => {}
        }
    }

    /// Cover the screens with the screensaver (any use ends it, after a moment, unless
    /// it is shown to place its panels).
    pub fn show_screensaver(&mut self, mode: crate::screensaver::Mode) {
        let outputs: Vec<_> = self
            .outputs
            .values()
            .map(|e| (e.output.clone(), e.wallpaper.scale120(), e.backdrop.clone()))
            .collect();
        if outputs.is_empty() {
            return;
        }
        self.screensaver.show(&self.globals, &self.qh, outputs, mode);
        self.screensaver.note_minute();
        self.saver_tick_at = Instant::now();
        self.arm_saver_timer();
    }

    pub fn hide_screensaver(&mut self) {
        self.screensaver.hide();
        if let Some(token) = self.saver_timer.take() {
            self.handle.remove(token);
        }
    }

    /// (Re)start the screensaver's timer for its next frame or minute.
    fn arm_saver_timer(&mut self) {
        if let Some(token) = self.saver_timer.take() {
            self.handle.remove(token);
        }
        let Some(wait) = self.screensaver.next_tick(&self.config.screensaver) else {
            return;
        };
        let inserted = self
            .handle
            .insert_source(Timer::from_duration(wait), |_, _, shell: &mut Shell| {
                let now = Instant::now();
                let dt = now - shell.saver_tick_at;
                shell.saver_tick_at = now;
                with_saver_look!(shell, |look| shell.screensaver.tick(
                    &shell.globals,
                    look,
                    &mut shell.text,
                    dt
                ));
                match shell.screensaver.next_tick(&shell.config.screensaver) {
                    Some(next) => TimeoutAction::ToDuration(next),
                    None => {
                        shell.saver_timer = None;
                        TimeoutAction::Drop
                    }
                }
            });
        match inserted {
            Ok(token) => self.saver_timer = Some(token),
            Err(e) => log::error!("screensaver: cannot create a timer: {e}"),
        }
    }

    /// Lock, sleep, log out, restart or power off.
    pub fn session(&mut self, action: session::Action) {
        match action {
            session::Action::Lock => self.lock_screen(),
            other => session::run(other),
        }
    }

    /// Start jantar-lock (once: a lock already running is enough). A locker that dies
    /// (a signal, or exit status 1) leaves the session locked: it is started again to take
    /// over the lock, a few times in a row at most. Status 0 is an unlock, 2 a lock that
    /// never was.
    pub fn lock_screen(&mut self) {
        if self.locking {
            return;
        }
        let lock = spawn::find_own("jantar-lock").unwrap_or_else(|| "jantar-lock".into());
        let started = std::time::Instant::now();
        let on_exit: spawn::OnExit = Box::new(move |shell, status| {
            shell.locking = false;
            let broken = status.is_some_and(|s| !s.success() && s.code() != Some(2));
            if !broken {
                shell.lock_restarts = 0;
                return;
            }
            // A locker that keeps failing at once would be started forever.
            if started.elapsed() > LOCK_STEADY {
                shell.lock_restarts = 0;
            }
            if shell.lock_restarts >= LOCK_RESTARTS {
                log::error!("jantar-lock keeps failing; not starting it again");
                return;
            }
            shell.lock_restarts += 1;
            log::warn!("jantar-lock ended while locked ({status:?}); starting it again");
            shell.lock_screen();
        });
        match spawn::spawn_then(&self.handle, &lock, &[] as &[&str], on_exit) {
            Ok(()) => {
                self.locking = true;
                self.say(crate::speech::Kind::Now, tr(self.lang, Msg::SpeakLocked));
            }
            Err(e) => log::error!("jantar-lock: {e}"),
        }
    }

    /// The terminal starts with the session, minimized (`[term] autostart`), so F12 and new
    /// windows open at once. jantar-term does nothing if it runs already (a shell restart).
    fn autostart_terminal(&self) {
        if !self.config.term.autostart {
            return;
        }
        // Next to the shell first, so a development build starts its own terminal.
        let term = spawn::find_own("jantar-term").unwrap_or_else(|| "jantar-term".into());
        if let Err(e) = spawn::spawn(&self.handle, &term, &["--autostart"]) {
            log::info!("jantar-term: {e}");
        }
    }

    /// GTK and Qt programs follow the scheme's light/dark preference (gsettings
    /// `color-scheme`); done by the shell so a copied or hand-edited `jantar.toml` applies it.
    /// GTK 3 knows no such preference, only a theme: without a dark one its programs stay
    /// light, and those that do read the preference (LibreOffice) draw light icons on it.
    fn tell_toolkits(&self) {
        let light = self.config.theme.scheme.is_light();
        let value = if light { "prefer-light" } else { "prefer-dark" };
        let args = ["set", "org.gnome.desktop.interface", "color-scheme", value];
        if let Err(e) = crate::spawn::spawn(&self.handle, Path::new("gsettings"), &args) {
            log::debug!("gsettings color-scheme {value}: {e}");
        }
        let mut theme = toolkit_theme(self.config.theme.scheme);
        // GTK 3 has the others built in; the dark one is a package (gnome-themes-extra).
        if theme == "Adwaita-dark" && !jantar_xdg::dirs::gtk3_theme_installed(theme) {
            log::info!("GTK 3 programs stay light: the {theme} theme is not installed");
            // Not in the high contrast that was on before.
            theme = "Adwaita";
        }
        let args = ["-c", GTK3_THEME, "sh", theme];
        if let Err(e) = crate::spawn::spawn(&self.handle, Path::new("sh"), &args) {
            log::debug!("gsettings gtk-theme {theme}: {e}");
        }
    }

    /// `[accessibility]` changed from `old`: GTK's text size and high contrast (left alone
    /// while Jantar's are the defaults, someone may have set GTK's own), Orca and speech.
    fn tell_accessibility(&mut self, old: &jantar_config::Accessibility) {
        let new = self.config.accessibility.clone();
        let mut set = Vec::new();
        if old.text_scale != new.text_scale {
            let (schema, key) = ("org.gnome.desktop.interface", "text-scaling-factor");
            set.push(if new.text_scale.get() == 100 {
                vec!["reset".to_owned(), schema.into(), key.into()]
            } else {
                let factor = format!("{:.2}", f64::from(new.text_scale.get()) / 100.0);
                vec!["set".into(), schema.into(), key.into(), factor]
            });
        }
        if old.high_contrast != new.high_contrast {
            let on = new.high_contrast.to_string();
            set.push(vec![
                "set".into(),
                "org.gnome.desktop.a11y.interface".into(),
                "high-contrast".into(),
                on,
            ]);
        }
        for args in set {
            if let Err(e) = crate::spawn::spawn(&self.handle, Path::new("gsettings"), &args) {
                log::debug!("gsettings {}: {e}", args[1..].join(" "));
            }
        }
        self.speech.read_programs(new.screen_reader);
        if old.speech != new.speech {
            let msg = if new.speech { Msg::SpeechOn } else { Msg::SpeechOff };
            // The window in use is not said over it, only the next one.
            self.spoken = (
                self.window_words().map(|(k, _)| k),
                self.desktop_words().map(|(d, _)| d),
            );
            self.speech_now(tr(self.lang, msg));
        }
    }

    /// Show or hide the on-screen keyboard; a notification when it cannot be started.
    fn toggle_osk(&mut self) -> Result<bool, String> {
        let scale = self.config.accessibility.text_scale.get();
        let done = self.osk.toggle(&self.config.theme, scale);
        match &done {
            // An unknown option or a missing protocol: it ends at once.
            Ok(true) => {
                let timer = Timer::from_duration(Duration::from_millis(700));
                let _ = self.handle.insert_source(timer, |_, _, shell: &mut Shell| {
                    if shell.osk.gave_up() {
                        log::warn!("wvkbd ended right after its start");
                        shell.osk_note(Msg::KeyboardFailed, Msg::KeyboardFailedBody);
                    }
                    TimeoutAction::Drop
                });
            }
            Ok(false) => {}
            Err(e) => {
                log::warn!("wvkbd: {e}");
                self.osk_note(Msg::KeyboardMissing, Msg::KeyboardMissingBody);
            }
        }
        done
    }

    fn osk_note(&mut self, summary: Msg, body: Msg) {
        let note = notifications::Note {
            id: OSK_NOTE,
            app: "Jantar".into(),
            summary: tr(self.lang, summary).into(),
            body: tr(self.lang, body).into(),
            icon: Some("input-keyboard".into()),
            image: None,
            actions: Vec::new(),
            timeout: None,
            critical: false,
            transient: false,
            progress: None,
        };
        self.notification(notifications::Event::Show(note));
    }

    /// Say `text` now, whether speech is on or not.
    fn speech_now(&mut self, text: &str) {
        let rate = self.config.accessibility.speech_rate.get();
        self.speech.say(self.lang, rate, crate::speech::Kind::Now, text);
    }

    /// Say `text` when speech is on.
    fn say(&mut self, kind: crate::speech::Kind, text: &str) {
        let a = &self.config.accessibility;
        if a.speech {
            self.speech.say(self.lang, a.speech_rate.get(), kind, text);
        }
    }

    /// The window in use in words (None: no window).
    fn window_words(&self) -> Option<(u64, String)> {
        let w = self.toplevels.windows().find(|w| w.activated)?;
        let app = jantar_xdg::apps::find_by_app_id(&self.apps, &w.app_id)
            .map_or(w.app_id.as_str(), |a| a.entry.name.as_str());
        let words = if w.title.is_empty() || w.title.contains(app) {
            if w.title.is_empty() { app } else { &w.title }.to_owned()
        } else {
            format!("{}, {app}", w.title)
        };
        Some((w.key, words))
    }

    fn desktop_words(&self) -> Option<(usize, String)> {
        let at = self.workspaces.active()?;
        let name = self.workspaces.names().get(at)?;
        // A name of one's own says enough; a number needs the word.
        let words = if name.chars().all(|c| c.is_ascii_digit()) {
            tr(self.lang, Msg::SpeakDesktop).replace("{}", name)
        } else {
            name.clone()
        };
        Some((at, words))
    }

    /// Say the window and the desktop when others than before are in use.
    fn say_window(&mut self) {
        if !self.config.accessibility.speech || self.locking || self.desktop_settling.is_some() {
            return;
        }
        let window = self.window_words();
        let desktop = self.desktop_words();
        let now = (
            window.as_ref().map(|(k, _)| *k),
            desktop.as_ref().map(|(d, _)| *d),
        );
        let before = std::mem::replace(&mut self.spoken, now);
        let mut words = Vec::new();
        if now.1 != before.1 && before.1.is_some() {
            words.extend(desktop.map(|(_, w)| w));
        }
        if now.0 != before.0 || !words.is_empty() {
            match window {
                Some((_, w)) => words.push(w),
                // Between two windows there may be none for a moment.
                None if !words.is_empty() => words.push(tr(self.lang, Msg::SpeakNoWindow).into()),
                None => {}
            }
        }
        self.say(crate::speech::Kind::Now, &words.join(". "));
    }

    /// The time, the window, the desktop and the battery, on a key.
    fn say_status(&mut self) {
        let mut words = vec![jantar_config::time::now().strftime("%H:%M").to_string()];
        if !self.locking {
            words.push(
                self.window_words()
                    .map_or_else(|| tr(self.lang, Msg::SpeakNoWindow).into(), |(_, w)| w),
            );
            words.extend(self.desktop_words().map(|(_, w)| w));
        }
        let battery = self.shared.battery.borrow().clone();
        if battery.present {
            words.push(format!(
                "{} {}%",
                crate::tr::widget_label(self.lang, "battery"),
                battery.percent
            ));
        }
        self.speech_now(&words.join(". "));
    }

    /// The cursor of `[cursor]` for GTK (gsettings, running programs follow it) and for the
    /// programs the shell starts from now on. labwc gets it from its `environment` file.
    fn tell_cursor(&self) {
        let theme = crate::labwc::cursor_theme(&self.config);
        let size = self.config.cursor.size.get();
        crate::spawn::set_cursor(theme, size);
        let size = size.to_string();
        // Without a theme GTK goes back to its own default.
        let theme_args = match theme {
            Some(theme) => vec!["set", "org.gnome.desktop.interface", "cursor-theme", theme],
            None => vec!["reset", "org.gnome.desktop.interface", "cursor-theme"],
        };
        let size_args = vec!["set", "org.gnome.desktop.interface", "cursor-size", size.as_str()];
        for args in [size_args, theme_args] {
            if let Err(e) = crate::spawn::spawn(&self.handle, Path::new("gsettings"), &args) {
                log::debug!("gsettings {}: {e}", args[1..].join(" "));
            }
        }
    }

    /// Start the tray when a panel shows it, stop it when none does.
    fn sync_tray(&mut self) {
        let wanted = self.config.panel.widgets.iter().any(|w| w == "tray");
        match (wanted, self.tray.is_some()) {
            (true, false) => self.tray = tray::start(self.tray_tx.clone()),
            (false, true) => {
                self.tray = None;
                self.tray_menu = None;
                self.shared.tray.borrow_mut().clear();
            }
            _ => {}
        }
    }

    fn tray_event(&mut self, event: tray::Event) {
        match event {
            tray::Event::Items(items) => {
                log::debug!("tray: {} items shown", items.len());
                *self.shared.tray.borrow_mut() = items;
                self.refresh_panels();
            }
            tray::Event::Menu { key, rows } => {
                // Only the menu last asked for, once.
                if let Some((key, output, at)) = self.tray_menu.take_if(|(k, _, _)| *k == key) {
                    self.open_tray_menu(output, at, &key, &rows);
                }
            }
        }
    }

    /// A tray item's menu (submenus flattened and indented, check marks in a column).
    fn open_tray_menu(&mut self, output: u32, at: (f64, f64), key: &str, rows: &[tray::MenuRow]) {
        let Some(seat) = self.seat.clone() else { return };
        let mut entries = Vec::new();
        for row in rows {
            if row.separator {
                // No separators at the top or two in a row.
                if entries
                    .last()
                    .is_some_and(|(i, _): &(jantar_ui::Item, _)| *i != jantar_ui::Item::Separator)
                {
                    entries.push((jantar_ui::Item::Separator, None));
                }
                continue;
            }
            let label = row.label.clone();
            let depth = u8::try_from(row.depth).unwrap_or(u8::MAX);
            if row.header || !row.enabled {
                let item = jantar_ui::Item::disabled(label).nested(depth, row.checked);
                entries.push((item, None));
            } else {
                entries.push((
                    jantar_ui::Item::action(label).nested(depth, row.checked),
                    Some(Action::Tray(key.to_owned(), row.id)),
                ));
            }
        }
        while entries
            .last()
            .is_some_and(|(i, _)| *i == jantar_ui::Item::Separator)
        {
            entries.pop();
        }
        if entries.is_empty() {
            log::debug!("tray: {key} has an empty menu");
            return;
        }
        let Some(entry) = self.outputs.get(&output) else {
            return;
        };
        let Some(panel) = &entry.panel else { return };
        let place = Placement {
            parent: Parent::Layer(&panel.layer),
            output,
            at,
            seat: &seat,
            serial: self.last_press,
            scale120: entry.wallpaper.scale120(),
        };
        self.menu = ContextMenu::open(
            &self.globals,
            &self.qh,
            &mut self.text,
            &self.config.theme,
            place,
            entries,
        );
        if self.menu.is_some() {
            log::debug!("tray menu of {key} opened ({} rows)", rows.len());
        }
    }

    /// Open the application menu next to the launcher on `output`'s panel, or close it.
    fn toggle_app_menu(&mut self, output: u32, anchor: (f64, f64, f64, f64)) {
        if self.app_menu.is_some() {
            log::debug!("application menu closed (launcher)");
            self.close_app_menu();
            return;
        }
        // The press on the launcher may itself have made the compositor close the menu.
        if self
            .app_menu_closed
            .is_some_and(|t| t.elapsed() < Duration::from_millis(300))
        {
            return;
        }
        self.menu = None;
        let Some(seat) = self.seat.clone() else { return };
        // The panel takes the keyboard first: the popup's grab then keeps it there.
        if let Some(panel) = self.outputs.get_mut(&output).and_then(|e| e.panel.as_mut()) {
            panel.set_keyboard(true);
        }
        let Some(entry) = self.outputs.get(&output) else {
            return;
        };
        let Some(panel) = &entry.panel else { return };
        let place = appmenu::Placement {
            parent: &panel.layer,
            output,
            anchor,
            edge: self.config.panel.edge,
            seat: &seat,
            serial: self.last_press,
            scale120: entry.wallpaper.scale120(),
        };
        let windows = self
            .toplevels
            .windows()
            .filter(|w| !w.has_parent && !(w.title.is_empty() && w.app_id.is_empty()))
            .map(|w| {
                let app = jantar_xdg::apps::find_by_app_id(&self.apps, &w.app_id)
                    .map_or(w.app_id.as_str(), |a| a.entry.name.as_str());
                appmenu::OpenWindow {
                    key: w.key,
                    title: if w.title.is_empty() { app } else { &w.title }.to_owned(),
                    app: app.to_owned(),
                    icon: self.task_apps.get(&w.app_id).and_then(|t| t.1.clone()),
                }
            })
            .collect();
        let finder = self
            .config
            .panel
            .widget
            .launcher
            .files
            .then(|| std::env::var_os("HOME").map(PathBuf::from))
            .flatten()
            .and_then(|home| crate::filesearch::Finder::start(home, self.files_tx.clone()));
        self.app_menu = AppMenu::open(
            &self.globals,
            &self.qh,
            place,
            self.apps.clone(),
            windows,
            finder,
            self.lang,
        );
        let open = self.app_menu.is_some();
        if let Some(panel) = self.outputs.get_mut(&output).and_then(|e| e.panel.as_mut()) {
            panel.set_keyboard(open);
        }
        log::debug!(
            "application menu opened on output {output} ({} applications)",
            self.apps.len()
        );
        if let Some(menu) = &self.app_menu {
            let words = format!("{}. {}", tr(self.lang, Msg::SpeakMenu), menu.spoken());
            self.say(crate::speech::Kind::Now, &words);
        }
    }

    fn files_found(&mut self, answer: crate::filesearch::Answer) {
        if let Some(menu) = &mut self.app_menu {
            let icons = self.desktop.icons_mut();
            menu.found(&self.globals, &mut self.text, &self.config.theme, icons, answer);
        }
    }

    /// Show the run dialog (Alt+F2); again: close it.
    fn open_runner(&mut self) {
        if self.runner.is_some() {
            self.close_runner();
            return;
        }
        self.close_app_menu();
        self.menu = None;
        let scale120 = self
            .primary_output()
            .and_then(|id| self.outputs.get(&id))
            .map_or(120, |e| e.wallpaper.scale120());
        self.runner = Some(crate::runner::Runner::open(
            &self.globals,
            &self.qh,
            self.apps.clone(),
            self.lang,
            scale120,
        ));
        self.say(crate::speech::Kind::Now, tr(self.lang, Msg::SpeakRun));
    }

    fn close_runner(&mut self) {
        if self.runner.take().is_some() {
            self.stop_repeat();
            log::debug!("run dialog closed");
        }
    }

    fn runner_event(&mut self, e: crate::runner::Event) {
        self.close_runner();
        match e {
            crate::runner::Event::Launch(app) => self.launch(&app),
            crate::runner::Event::Run(cmd) => {
                log::info!("run {}", cmd[0]);
                let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
                self.run_command(cmd, false, home.as_deref());
            }
            crate::runner::Event::Close => {}
        }
    }

    /// Start an application: its command (in a terminal when it asks for one), in its
    /// working directory.
    fn launch(&mut self, app: &App) {
        let Some(cmd) = app.command() else {
            log::warn!("{}: no command to run", app.id);
            return;
        };
        let dir = (!app.entry.path.is_empty()).then(|| Path::new(&app.entry.path));
        log::info!("launch {}", app.id);
        self.run_command(cmd, app.entry.terminal, dir);
    }

    /// Start a desktop entry's command: in a terminal when it asks for one, in `dir` when
    /// given (and it exists).
    fn run_command(&mut self, cmd: Vec<String>, terminal: bool, dir: Option<&Path>) {
        let Some(cmd) = jantar_xdg::terminal::command_for(cmd, terminal) else {
            return;
        };
        let Some((program, args)) = cmd.split_first() else {
            return;
        };
        log::debug!("run {}", cmd.join(" "));
        if let Err(e) = spawn::spawn_in(&self.handle, Path::new(program), args, dir) {
            log::warn!("cannot start {program}: {e}");
        }
    }

    /// The pinned programs that are installed, with their icons, for the panel.
    fn pinned_apps(&mut self) -> Vec<widgets::PinnedApp> {
        let icons = self.desktop.icons_mut();
        self.config
            .panel
            .widget
            .pinned
            .apps
            .iter()
            .filter_map(|id| {
                let app = self.apps.iter().find(|a| &a.id == id)?;
                let names = [app.entry.icon.as_str(), "application-x-executable"];
                Some(widgets::PinnedApp {
                    id: id.clone(),
                    // Big enough for a thick panel at scale 2; SVG icons fit any size.
                    icon: icons.lookup_any(&names, 48, 2),
                    letter: app
                        .entry
                        .name
                        .chars()
                        .next()
                        .map(String::from)
                        .unwrap_or_default(),
                })
            })
            .collect()
    }

    /// Give every panel new widgets (the configuration or the installed programs changed).
    fn rebuild_panels(&mut self) {
        let pinned = self.pinned_apps();
        let mut env = Env {
            globals: &self.globals,
            text: &mut self.text,
            config: &self.config,
        };
        for (&id, entry) in &mut self.outputs {
            let (Some(panel), Some(info)) = (entry.panel.as_mut(), self.output_state.info(&entry.output))
            else {
                continue;
            };
            let geom = panel::geometry(&env.config.panel, output_size(&info));
            let widgets = widgets::build(env.config, self.lang, &pinned, &self.shared, id);
            panel.reconfigure(&mut env, geom, widgets);
        }
    }

    /// The menu of one program: start it, pin it to the panel or unpin it.
    fn open_app_item_menu(&mut self, id: &str, on: ItemMenuOn) {
        // The application menu holds the grab: a menu on another surface can only open
        // once it is gone.
        if matches!(on, ItemMenuOn::Panel(..)) {
            self.close_app_menu();
        }
        let Some(seat) = self.seat.clone() else { return };
        let pinned = self.config.panel.widget.pinned.apps.iter().any(|a| a == id);
        let t = |m| jantar_ui::Item::action(tr::tr(self.lang, m));
        let entries = vec![
            (t(Msg::Launch), Some(Action::Launch(id.to_string()))),
            if pinned {
                (t(Msg::Unpin), Some(Action::Unpin(id.to_string())))
            } else {
                (t(Msg::PinToPanel), Some(Action::Pin(id.to_string())))
            },
        ];
        let place = match on {
            ItemMenuOn::Panel(output, at) => {
                let Some(entry) = self.outputs.get(&output) else {
                    return;
                };
                let Some(panel) = &entry.panel else { return };
                Placement {
                    parent: Parent::Layer(&panel.layer),
                    output,
                    at,
                    seat: &seat,
                    serial: self.last_press,
                    scale120: entry.wallpaper.scale120(),
                }
            }
            ItemMenuOn::AppMenu(at) => {
                let Some(menu) = &self.app_menu else { return };
                let Some(entry) = self.outputs.get(&menu.output) else {
                    return;
                };
                Placement {
                    parent: Parent::Popup(menu.popup()),
                    output: menu.output,
                    at,
                    seat: &seat,
                    serial: self.last_press,
                    scale120: entry.wallpaper.scale120(),
                }
            }
        };
        self.menu = ContextMenu::open(
            &self.globals,
            &self.qh,
            &mut self.text,
            &self.config.theme,
            place,
            entries,
        );
    }

    /// Pin or unpin a program: `[panel.widget.pinned] apps` in `jantar.toml` (the
    /// configuration watcher then rebuilds the panels). Pinning also puts the `pinned`
    /// widget on the panel when it is not there.
    fn set_pinned(&mut self, id: &str, pin: bool) {
        let Some(path) = self.config_path.clone() else {
            log::warn!("no configuration file to save pinned programs to");
            return;
        };
        let mut apps = self.config.panel.widget.pinned.apps.clone();
        apps.retain(|a| a != id);
        if pin {
            apps.push(id.to_string());
        }
        let mut widgets = self.config.panel.widgets.clone();
        let add_widget = pin && !widgets.iter().any(|w| w == "pinned");
        if add_widget {
            let at = widgets.iter().position(|w| w == "launcher").map_or(0, |i| i + 1);
            widgets.insert(at, "pinned".into());
        }
        let result = jantar_config::edit::ConfigDoc::load(&path).and_then(|mut doc| {
            doc.change(|d| {
                d.set_strings(&["panel", "widget", "pinned", "apps"], &apps);
                if add_widget {
                    d.set_strings(&["panel", "widgets"], &widgets);
                }
            })
        });
        match result {
            Ok(_) => log::info!("{} {id}", if pin { "pinned" } else { "unpinned" }),
            Err(e) => log::warn!("cannot save pinned programs: {e}"),
        }
    }

    /// Read the installed applications and re-read them when `applications/` changes.
    fn watch_apps(&mut self) {
        let t = Instant::now();
        self.apps = jantar_xdg::apps::scan(&desktop::locale());
        log::debug!(
            "{} applications read in {} ms",
            self.apps.len(),
            t.elapsed().as_millis()
        );
        let result = desktop::DirWatch::new(jantar_xdg::apps::dirs()).and_then(|mut w| {
            let source = Generic::new(w.fd()?, Interest::READ, Mode::Level);
            self.handle
                .insert_source(source, move |_, _, shell: &mut Shell| {
                    if w.read() {
                        w.rearm();
                        shell.apps = jantar_xdg::apps::scan(&desktop::locale());
                        shell.task_apps.clear();
                        log::debug!("applications changed: {}", shell.apps.len());
                        // Windows may belong to a program installed just now.
                        shell.windows_changed();
                        // A pinned program may have been installed or removed.
                        shell.rebuild_panels();
                    }
                    Ok(PostAction::Continue)
                })
                .map_err(|e| io::Error::other(e.to_string()))
        });
        if let Err(e) = result {
            log::warn!("cannot watch the application directories: {e}");
        }
    }

    /// Reload plugins whose files changed (the panels are rebuilt; unchanged plugins stay).
    fn watch_plugins(&mut self) {
        let result = desktop::DirWatch::new(jantar_xdg::dirs::plugin_dirs()).and_then(|mut w| {
            let source = Generic::new(w.fd()?, Interest::READ, Mode::Level);
            self.handle
                .insert_source(source, move |_, _, shell: &mut Shell| {
                    if w.read() {
                        w.rearm();
                        log::debug!("plugin files changed");
                        shell.rebuild_panels();
                    }
                    Ok(PostAction::Continue)
                })
                .map_err(|e| io::Error::other(e.to_string()))
        });
        if let Err(e) = result {
            log::warn!("cannot watch the plugin directories: {e}");
        }
    }

    fn app_menu_event(&mut self, ev: appmenu::Event) {
        match ev {
            appmenu::Event::Launch(app) => {
                self.close_app_menu();
                self.launch(&app);
            }
            appmenu::Event::Window(key) => {
                self.close_app_menu();
                log::debug!("application menu: window {key}");
                self.toplevels
                    .act(key, crate::toplevels::Action::Activate, self.seat.as_ref());
            }
            appmenu::Event::Copy(text) => {
                self.close_app_menu();
                log::debug!("application menu: result copied");
                self.clipboard.offer(&text, &self.qh);
            }
            appmenu::Event::File(path) => {
                self.close_app_menu();
                self.open_item(&desktop::Open::Path(path));
            }
            appmenu::Event::ItemMenu(app, at) => self.open_app_item_menu(&app.id, ItemMenuOn::AppMenu(at)),
            appmenu::Event::Session(action) => {
                self.close_app_menu();
                self.session(action);
            }
            appmenu::Event::Close => self.close_app_menu(),
        }
    }

    pub fn toplevels_mut(&mut self) -> &mut toplevels::Toplevels {
        &mut self.toplevels
    }

    pub fn workspaces_mut(&mut self) -> &mut workspaces::Workspaces {
        &mut self.workspaces
    }

    /// The desktops or the active one changed. The windows' desktops are worked out again
    /// a moment later, when the compositor has moved the focus to the new desktop's window
    /// (or kept it on the window taken along).
    pub fn desktops_changed(&mut self) {
        let until = Instant::now() + DESKTOP_SETTLE;
        self.desktop_settling = Some(until);
        let timer = Timer::from_deadline(until);
        if let Err(e) = self.handle.insert_source(timer, |_, _, shell: &mut Shell| {
            // A later change keeps its own, later deadline.
            if shell.desktop_settling.is_some_and(|u| u <= Instant::now()) {
                shell.desktop_settling = None;
                shell.windows_changed();
            }
            TimeoutAction::Drop
        }) {
            log::warn!("desktop timer: {e}");
            self.desktop_settling = None;
        }
        self.windows_changed();
    }

    /// Work out the windows' desktops (see `window_desktops`) and what the switcher shows.
    fn update_desktops(&mut self) -> widgets::DeskState {
        let count = self.workspaces.names().len();
        let current = self.workspaces.active();
        let alive: std::collections::HashSet<u64> = self.toplevels.windows().map(|w| w.key).collect();
        self.window_desktops.retain(|k, _| alive.contains(k));
        // labwc moves the windows of removed desktops to the first one.
        for d in self.window_desktops.values_mut() {
            if *d >= count.max(1) {
                *d = 0;
            }
        }
        if let Some(current) = current
            && self.desktop_settling.is_none()
        {
            for w in self.toplevels.windows() {
                if w.activated || !self.window_desktops.contains_key(&w.key) {
                    self.window_desktops.insert(w.key, current);
                }
            }
        }
        let mut occupied = vec![false; count];
        for w in self.toplevels.windows().filter(|w| !w.has_parent) {
            if let Some(o) = self
                .window_desktops
                .get(&w.key)
                .and_then(|&d| occupied.get_mut(d))
            {
                *o = true;
            }
        }
        widgets::DeskState {
            names: self.workspaces.names().to_vec(),
            active: current,
            occupied,
        }
    }

    /// The set of windows or one of them changed: the panels are updated once the
    /// current batch of Wayland events is handled (one redraw for many windows' `done`).
    pub fn windows_changed(&mut self) {
        if self.windows_dirty {
            return;
        }
        self.windows_dirty = true;
        self.handle.insert_idle(|shell: &mut Shell| shell.update_tasks());
    }

    fn update_tasks(&mut self) {
        self.windows_dirty = false;
        let desks = self.update_desktops();
        self.say_window();
        let current = desks.active;
        if log::log_enabled!(log::Level::Debug) {
            let list: Vec<String> = self
                .toplevels
                .windows()
                .map(|w| {
                    let mut flags = String::new();
                    for (on, c) in [(w.activated, 'A'), (w.minimized, 'm'), (w.maximized, 'M')] {
                        if on {
                            flags.push(c);
                        }
                    }
                    format!("{}:{}[{}]{flags}", w.key, w.app_id, w.title)
                })
                .collect();
            log::debug!("windows: {}", list.join(" "));
        }
        let mut tasks = Vec::new();
        self.task_icon_wait.retain(|_, t| t.elapsed() < TASK_ICON_WAIT);
        for w in self.toplevels.windows().filter(|w| !w.has_parent) {
            let waiting = self
                .task_icon_wait
                .get(&w.app_id)
                .is_some_and(|t| t.elapsed() < TASK_ICON_WAIT);
            if !self.task_apps.contains_key(&w.app_id) || waiting {
                let app = jantar_xdg::apps::find_by_app_id(&self.apps, &w.app_id);
                let icon_name = app.map_or(w.app_id.as_str(), |a| a.entry.icon.as_str());
                let icons = self.desktop.icons_mut();
                // Big enough for a thick panel at scale 2.
                let own = icons.lookup_any(&[icon_name, w.app_id.as_str()], 48, 2);
                let own = own.or_else(|| self.x11_icons.icon(&w.app_id, 96));
                if own.is_some() {
                    self.task_icon_wait.remove(&w.app_id);
                } else {
                    self.task_icon_wait
                        .entry(w.app_id.clone())
                        .or_insert_with(std::time::Instant::now);
                }
                let icon = own.or_else(|| {
                    self.desktop
                        .icons_mut()
                        .lookup_any(&["application-x-executable"], 48, 2)
                });
                self.task_apps
                    .insert(w.app_id.clone(), (app.map(|a| a.id.clone()), icon));
            }
            let (app, icon) = self.task_apps[&w.app_id].clone();
            let letter_from = app
                .as_ref()
                .and_then(|id| self.apps.iter().find(|a| &a.id == id))
                .map_or(w.title.as_str(), |a| a.entry.name.as_str());
            tasks.push(widgets::Task {
                key: w.key,
                title: w.title.clone(),
                app,
                icon,
                letter: letter_from.chars().next().map(String::from).unwrap_or_default(),
                activated: w.activated,
                minimized: w.minimized,
                outputs: w.outputs.clone(),
                on_current_desktop: current.is_none()
                    || self
                        .window_desktops
                        .get(&w.key)
                        .is_none_or(|&d| Some(d) == current),
            });
        }
        // A window may set its X11 icon after it shows and change nothing else: looked at
        // again every second while some wait.
        if !self.task_icon_wait.is_empty() && !self.task_icon_timer {
            let scheduled = self.handle.insert_source(
                Timer::from_duration(Duration::from_secs(1)),
                |_, _, shell: &mut Shell| {
                    shell.task_icon_timer = false;
                    shell.windows_changed();
                    TimeoutAction::Drop
                },
            );
            self.task_icon_timer = scheduled.is_ok();
        }
        if *self.shared.tasks.borrow() == tasks && *self.shared.desks.borrow() == desks {
            return;
        }
        if log::log_enabled!(log::Level::Debug) {
            let mut on: Vec<_> = self
                .window_desktops
                .iter()
                .map(|(k, d)| format!("{k}:{}", d + 1))
                .collect();
            on.sort();
            log::debug!(
                "desktops: {} of {} [{}]; windows on {}",
                desks.active.map_or(0, |a| a + 1),
                desks.names.len(),
                desks.names.join(","),
                on.join(" ")
            );
        }
        *self.shared.tasks.borrow_mut() = tasks;
        *self.shared.desks.borrow_mut() = desks;
        let mut env = Env {
            globals: &self.globals,
            text: &mut self.text,
            config: &self.config,
        };
        for entry in self.outputs.values_mut() {
            if let Some(panel) = entry.panel.as_mut() {
                panel.refresh(&mut env);
            }
        }
    }

    /// Start or stop the notification daemon as `[notifications] enabled` says.
    fn sync_notifier(&mut self) {
        match (self.config.notifications.enabled, self.notifier.is_some()) {
            (true, false) => self.notifier = notifications::start(self.notes_tx.clone()),
            (false, true) => {
                self.notifier = None;
                self.close_all_notes();
            }
            _ => {}
        }
    }

    fn close_all_notes(&mut self) {
        while let Some(id) = self.bubbles.first_id() {
            self.close_note(id, notifications::Reason::Closed);
        }
    }

    /// From the daemon: show or close a notification.
    fn notification(&mut self, event: notifications::Event) {
        match event {
            notifications::Event::Show(note) => {
                let max = self.config.notifications.history.get() as usize;
                self.shared.notes.borrow_mut().add(&note, max);
                // Not under the lock: whoever passes by would hear it.
                if !self.locking && (note.critical || !self.shared.notes.borrow().quiet) {
                    let words = format!("{}. {}", note.summary, note.body);
                    self.say(crate::speech::Kind::Whole, &words);
                }
                self.notes_changed();
                if self.shared.notes.borrow().quiet && !note.critical {
                    log::debug!("notification {} only in the history (do not disturb)", note.id);
                    return;
                }
                let Some(entry) = self.primary_output().and_then(|id| self.outputs.get(&id)) else {
                    log::debug!("notification {} not shown: no monitor", note.id);
                    return;
                };
                let output = (entry.output.clone(), entry.wallpaper.scale120());
                self.bubbles.show(
                    &self.globals,
                    &self.qh,
                    &mut self.text,
                    &self.config.theme,
                    &self.config.notifications,
                    (&output.0, output.1),
                    note,
                );
            }
            notifications::Event::Close(id) => self.close_note(id, notifications::Reason::Closed),
        }
        self.arm_bubbles_timer();
    }

    /// Lay the notifications out again on the main monitor (after their surface went).
    fn reshow_notes(&mut self) {
        let output = self
            .primary_output()
            .and_then(|id| self.outputs.get(&id))
            .map(|e| (e.output.clone(), e.wallpaper.scale120()));
        self.bubbles.refresh(
            &self.globals,
            &self.qh,
            &mut self.text,
            &self.config.theme,
            &self.config.notifications,
            output.as_ref().map(|(o, s)| (o, *s)),
        );
        self.arm_bubbles_timer();
    }

    /// Close notification `id` and tell its program why.
    fn close_note(&mut self, id: u32, reason: notifications::Reason) {
        let closed = self.bubbles.close(
            &self.globals,
            &self.qh,
            &mut self.text,
            &self.config.theme,
            &self.config.notifications,
            id,
        );
        if closed && let Some(d) = &self.notifier {
            d.reply(notifications::Reply::Closed(id, reason));
        }
    }

    /// Wake up at the next expiry.
    fn arm_bubbles_timer(&mut self) {
        let at = self.bubbles.next_deadline();
        // Pointer motion asks often; the timer is only set again when the time changed.
        if self.bubbles_timer.as_ref().map(|(_, t)| *t) == at {
            return;
        }
        if let Some((token, _)) = self.bubbles_timer.take() {
            self.handle.remove(token);
        }
        let Some(at) = at else {
            return;
        };
        let inserted = self
            .handle
            .insert_source(Timer::from_deadline(at), |_, _, shell: &mut Shell| {
                shell.bubbles_timer = None;
                for id in shell.bubbles.expired(Instant::now()) {
                    shell.close_note(id, notifications::Reason::Expired);
                }
                shell.arm_bubbles_timer();
                TimeoutAction::Drop
            });
        match inserted {
            Ok(token) => self.bubbles_timer = Some((token, at)),
            Err(e) => log::error!("notifications: cannot create a timer: {e}"),
        }
    }

    /// The pointer on the notifications.
    fn bubbles_pointer(&mut self, ev: &PointerEvent) {
        match ev.kind {
            PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                self.bubbles
                    .motion(&mut self.text, &self.config.theme, Some(ev.position));
            }
            PointerEventKind::Leave { .. } => self.bubbles.motion(&mut self.text, &self.config.theme, None),
            PointerEventKind::Press { button: 0x110, .. } => match self.bubbles.click(ev.position) {
                Some(notifications::Reply::Action(id, key)) => {
                    if id == DISK_NOTE {
                        self.close_note(id, notifications::Reason::Dismissed);
                        self.disk_action(&key);
                    } else if id == write_image::FLASH_NOTE {
                        // The progress note is replaced by the next one, not closed.
                        self.flash_action(&key);
                    } else if id == SHOT_NOTE {
                        self.close_note(id, notifications::Reason::Dismissed);
                        self.open_shot(key == SHOT_FOLDER);
                    } else if id == LIVE_NOTE {
                        self.close_note(id, notifications::Reason::Dismissed);
                        if key == LIVE_HELP {
                            self.open_live_help();
                        }
                    } else if id == TRUST_NOTE || id == TRASH_NOTE {
                        // The shell's own notes: gone before what they ask for runs.
                        self.close_note(id, notifications::Reason::Dismissed);
                        if id == TRUST_NOTE && key == TRUST_ACTION {
                            self.trust_and_run();
                        } else if id == TRASH_NOTE && key == TRASH_ACTION {
                            self.dnd_trash_confirmed();
                        }
                    } else {
                        // A program's: the action first, as clients stop at "closed".
                        if let Some(d) = &self.notifier {
                            d.reply(notifications::Reply::Action(id, key));
                        }
                        self.close_note(id, notifications::Reason::Dismissed);
                    }
                }
                Some(notifications::Reply::Closed(id, reason)) => {
                    if id == write_image::FLASH_NOTE {
                        self.flash_closed();
                    }
                    self.close_note(id, reason);
                }
                None => {}
            },
            _ => {}
        }
        self.arm_bubbles_timer();
    }

    /// A plugin's view changed (redraw every panel that may show it), or it starts a program.
    fn plugin_event(&mut self, event: plugins::Event) {
        match event {
            plugins::Event::View {
                generation,
                place: Place::Screensaver,
                view,
                ..
            } => {
                if self.screensaver.is_shown() {
                    with_saver_look!(self, |look| self.screensaver.board_changed(
                        &self.globals,
                        look,
                        &mut self.text,
                        generation,
                        *view
                    ));
                }
            }
            plugins::Event::View {
                plugin,
                generation,
                place,
                tile,
                view,
            } => {
                if self
                    .shared
                    .plugins
                    .borrow_mut()
                    .view_changed(&plugin, generation, place, tile, *view)
                {
                    match place {
                        // (Taken care of above.)
                        Place::Screensaver => {}
                        Place::Panel => self.refresh_panels(),
                        Place::Desktop => {
                            self.redraw_tiles(Some(&plugin));
                            if self.screensaver.is_shown() {
                                with_saver_look!(self, |look| self.screensaver.redraw_plugin(
                                    &self.globals,
                                    look,
                                    &mut self.text,
                                    &plugin
                                ));
                            }
                        }
                    }
                }
                // Its service ended, and with it the reason to keep its old version.
                if self.shared.plugins.borrow().update_due(&plugin) {
                    self.sync_desktop();
                }
            }
            plugins::Event::Spawn {
                plugin,
                generation,
                command,
            } => {
                // Not for a plugin that was removed or replaced meanwhile.
                if !self.shared.plugins.borrow().is_current(&plugin, generation) {
                    return;
                }
                if let Err(e) = spawn::spawn(&self.handle, Path::new("/bin/sh"), &["-c", command.as_str()]) {
                    log::warn!("a plugin could not start {command:?}: {e}");
                }
            }
        }
    }

    /// Draw every panel again (a plugin's view changed).
    fn refresh_panels(&mut self) {
        let mut env = Env {
            globals: &self.globals,
            text: &mut self.text,
            config: &self.config,
        };
        for panel in self.outputs.values_mut().filter_map(|e| e.panel.as_mut()) {
            panel.refresh(&mut env);
        }
    }

    /// The sound server's volume changed (or it appeared or went away).
    fn volume_changed(&mut self, state: volume::VolState) {
        self.shared.volume.borrow_mut().state = state;
        self.refresh_panels();
        if let Some(menu) = self.menu.as_mut() {
            menu.set_volume_state(&self.globals, &mut self.text, &self.config.theme, state);
        }
        if self.osd_waits == Some(OsdWait::Volume)
            && let Some(level) = state.level
        {
            self.show_osd(crate::osd::Kind::Volume { muted: state.muted }, level);
        }
    }

    /// NetworkManager's state changed.
    fn network_changed(&mut self, state: network::NetState) {
        self.nm_wifi |= state.kind == network::Kind::Wifi;
        self.nm_state = state;
        self.update_network();
    }

    /// Show NetworkManager's state or the kernel's, whichever is in charge.
    fn update_network(&mut self) {
        let mut state = network::merge(&self.nm_state, network::kernel_state);
        // Disconnected: keep the kind of the last connection (a Wi-Fi laptop shows a
        // crossed-out Wi-Fi icon, not a wired one).
        if state.link == network::Link::Disconnected && state.kind == network::Kind::Other {
            state.kind = self.shared.net.borrow().kind;
        }
        if *self.shared.net.borrow() == state {
            return;
        }
        log::debug!("network shown: {state:?}");
        if let Some(menu) = self.menu.as_mut() {
            menu.wifi(&self.globals, &mut self.text, &self.config.theme, |w| {
                (w.set_net(&state), ())
            });
        }
        *self.shared.net.borrow_mut() = state;
        let mut env = Env {
            globals: &self.globals,
            text: &mut self.text,
            config: &self.config,
        };
        for entry in self.outputs.values_mut() {
            if let Some(panel) = entry.panel.as_mut() {
                panel.refresh(&mut env);
            }
        }
    }

    /// UPower's state changed: redraw the panels, warn when it gets low.
    fn battery_changed(&mut self, state: battery::BatState) {
        let settings = &self.config.panel.widget.battery;
        let thresholds = [settings.low.get() as u8, settings.critical.get() as u8];
        let was_warned = self.battery_warned.is_some();
        if let Some(level) = battery::warning(&state, &thresholds, &mut self.battery_warned) {
            let critical = level == thresholds[1].min(thresholds[0]);
            let lang = self.lang;
            let summary = tr::tr(lang, if critical { Msg::BatCritical } else { Msg::BatLow });
            let mut body = format!("{}%", state.percent);
            if state.seconds > 0 {
                body.push_str(&format!(
                    ", {} {}",
                    battery::duration(state.seconds),
                    tr::tr(lang, Msg::BatLeft)
                ));
            }
            body.push_str(&format!(". {}", tr::tr(lang, Msg::BatLowBody)));
            self.notification(notifications::Event::Show(notifications::Note {
                id: BATTERY_NOTE - u32::from(critical),
                app: "Jantar".into(),
                summary: summary.into(),
                body,
                icon: Some(
                    if critical {
                        "battery-empty"
                    } else {
                        "battery-caution"
                    }
                    .into(),
                ),
                image: None,
                actions: Vec::new(),
                timeout: critical.then_some(None),
                critical,
                transient: false,
                progress: None,
            }));
        }
        // On the charger: the warnings are out of date.
        if was_warned && self.battery_warned.is_none() {
            for id in [BATTERY_NOTE, BATTERY_NOTE - 1] {
                self.close_note(id, notifications::Reason::Closed);
            }
            log::debug!("battery warning closed");
        }
        if *self.shared.battery.borrow() == state {
            return;
        }
        *self.shared.battery.borrow_mut() = state;
        let mut env = Env {
            globals: &self.globals,
            text: &mut self.text,
            config: &self.config,
        };
        for entry in self.outputs.values_mut() {
            if let Some(panel) = entry.panel.as_mut() {
                panel.refresh(&mut env);
            }
        }
    }

    /// The battery menu: charge, time left, the power profile to choose.
    fn open_battery_menu(&mut self, output: u32, at: (f64, f64)) {
        let Some(seat) = self.seat.clone() else { return };
        self.close_app_menu();
        let st = self.shared.battery.borrow().clone();
        let lang = self.lang;
        let info = |s: String| (jantar_ui::Item::disabled(s), None);
        let status = tr::tr(
            lang,
            match st.charge {
                battery::Charge::Charging => Msg::BatCharging,
                battery::Charge::Full => Msg::BatFull,
                battery::Charge::NotCharging => Msg::BatNotCharging,
                battery::Charge::Discharging => Msg::BatDischarging,
            },
        );
        let mut entries = vec![info(format!("{}% · {status}", st.percent))];
        if st.seconds > 0
            && matches!(
                st.charge,
                battery::Charge::Charging | battery::Charge::Discharging
            )
        {
            let word = tr::tr(
                lang,
                if st.charge == battery::Charge::Charging {
                    Msg::BatUntilFull
                } else {
                    Msg::BatLeft
                },
            );
            entries.push(info(format!("{} {word}", battery::duration(st.seconds))));
        }
        if !st.profiles.is_empty() {
            entries.push((jantar_ui::Item::Separator, None));
            for profile in &st.profiles {
                let name = match profile.as_str() {
                    "power-saver" => tr::tr(lang, Msg::ProfileSaver).to_string(),
                    "balanced" => tr::tr(lang, Msg::ProfileBalanced).to_string(),
                    "performance" => tr::tr(lang, Msg::ProfilePerformance).to_string(),
                    other => other.to_string(),
                };
                let mark = if *profile == st.profile { "● " } else { "    " };
                entries.push((
                    jantar_ui::Item::action(format!("{mark}{name}")),
                    Some(Action::PowerProfile(profile.clone())),
                ));
            }
        }
        let Some(entry) = self.outputs.get(&output) else {
            return;
        };
        let Some(panel) = &entry.panel else { return };
        let place = Placement {
            parent: Parent::Layer(&panel.layer),
            output,
            at,
            seat: &seat,
            serial: self.last_press,
            scale120: entry.wallpaper.scale120(),
        };
        self.menu = ContextMenu::open(
            &self.globals,
            &self.qh,
            &mut self.text,
            &self.config.theme,
            place,
            entries,
        );
        if let Some(m) = self.menu.as_mut() {
            m.opener = Some(Opener::Battery);
        }
    }

    /// The calendar above (or next to) the clock of the panel on `output`.
    fn open_calendar(&mut self, output: u32, widget: (f64, f64, f64, f64)) {
        let Some(seat) = self.seat.clone() else { return };
        self.close_app_menu();
        let Some(entry) = self.outputs.get(&output) else {
            return;
        };
        let Some(panel) = &entry.panel else { return };
        let place = Placement {
            parent: Parent::Layer(&panel.layer),
            output,
            at: (widget.0, widget.1),
            seat: &seat,
            serial: self.last_press,
            scale120: entry.wallpaper.scale120(),
        };
        let calendar = crate::calendar::Calendar::new(self.lang);
        let beside = (widget, self.config.panel.edge);
        self.menu = ContextMenu::open_calendar(
            &self.globals,
            &self.qh,
            &mut self.text,
            &self.config.theme,
            place,
            beside,
            calendar,
        );
        if let Some(m) = self.menu.as_mut() {
            m.opener = Some(Opener::Calendar);
        }
        if self.menu.is_some() {
            log::debug!("calendar opened beside {widget:?}");
        }
    }

    /// The volume popup (slider, mute, mixer) beside the volume widget of the panel on `output`.
    fn open_volume(&mut self, output: u32, widget: (f64, f64, f64, f64)) {
        let Some(seat) = self.seat.clone() else { return };
        self.close_app_menu();
        let Some(entry) = self.outputs.get(&output) else {
            return;
        };
        let Some(panel) = &entry.panel else { return };
        let place = Placement {
            parent: Parent::Layer(&panel.layer),
            output,
            at: (widget.0, widget.1),
            seat: &seat,
            serial: self.last_press,
            scale120: entry.wallpaper.scale120(),
        };
        let has_mixer = self.apps.iter().any(|a| a.id == MIXER);
        let state = self.shared.volume.borrow().state;
        // The backlight may have been changed by the firmware's own keys meanwhile.
        self.brightness_cmd(crate::brightness::Cmd::Refresh);
        let popup = crate::volume_popup::VolumePopup::new(self.lang, state, has_mixer, self.bright_level);
        let beside = (widget, self.config.panel.edge);
        self.menu = ContextMenu::open_volume(&self.globals, &self.qh, place, beside, popup);
        if let Some(m) = self.menu.as_mut() {
            m.opener = Some(Opener::Volume);
            log::debug!("volume popup opened beside {widget:?}");
        }
    }

    /// The Wi-Fi popup (networks, password, switch; then the VPN connections) beside the
    /// network widget of the panel on `output`; it talks to NetworkManager while it is
    /// open. Without `wifi` it shows only the VPN part.
    fn open_wifi(&mut self, output: u32, widget: (f64, f64, f64, f64), wifi: bool) {
        let Some(seat) = self.seat.clone() else { return };
        self.close_app_menu();
        self.menu = None;
        // The panel takes the keyboard first (for the password): the grab keeps it there.
        if let Some(panel) = self.outputs.get_mut(&output).and_then(|e| e.panel.as_mut()) {
            panel.set_keyboard(true);
            self.wifi_keyboard = Some(output);
        }
        let Some(entry) = self.outputs.get(&output) else {
            return;
        };
        let Some(panel) = &entry.panel else { return };
        let place = Placement {
            parent: Parent::Layer(&panel.layer),
            output,
            at: (widget.0, widget.1),
            seat: &seat,
            serial: self.last_press,
            scale120: entry.wallpaper.scale120(),
        };
        let control = crate::wifi::start(self.wifi_tx.clone());
        let has_editor = spawn::find_own("nm-connection-editor").is_some();
        // The screen beside the panel, a little air around the popup.
        let height = self
            .output_state
            .info(&entry.output)
            .map_or(0, |i| output_size(&i).1);
        let panel = match self.config.panel.edge {
            Edge::Top | Edge::Bottom => self.config.panel.size.get(),
            Edge::Left | Edge::Right => 0,
        };
        let room = height.saturating_sub(panel + 2 * POPUP_AIR);
        let net = self.shared.net.borrow().clone();
        let popup = crate::wifi_popup::WifiPopup::new(self.lang, control, has_editor, wifi, net, room);
        let beside = (widget, self.config.panel.edge);
        self.menu = ContextMenu::open_wifi(&self.globals, &self.qh, place, beside, popup);
        if let Some(m) = self.menu.as_mut() {
            m.opener = Some(Opener::Network);
            log::debug!("wifi popup opened beside {widget:?}");
        }
    }

    /// NetworkManager's Wi-Fi networks, for the open Wi-Fi popup.
    fn wifi_changed(&mut self, state: crate::wifi::WifiState) {
        if let Some(menu) = self.menu.as_mut() {
            menu.set_wifi_state(&self.globals, &mut self.text, &self.config.theme, state);
        }
    }

    /// Give the panel's keyboard back once the Wi-Fi popup has closed (it closes in many
    /// ways: a click elsewhere, Escape, another popup).
    fn sync_wifi_keyboard(&mut self) {
        let Some(output) = self.wifi_keyboard else { return };
        if self.menu.as_ref().is_some_and(|m| m.is_wifi()) {
            return;
        }
        self.wifi_keyboard = None;
        if self.app_menu.as_ref().is_some_and(|m| m.output == output) {
            return;
        }
        if let Some(panel) = self.outputs.get_mut(&output).and_then(|e| e.panel.as_mut()) {
            panel.set_keyboard(false);
        }
    }

    /// A media key: change the level, show it on screen at once (a guess from the last
    /// known level), and correct it when the worker answers.
    fn media_key(&mut self, command: ipc::Command) -> String {
        use crate::osd::Kind;
        self.spoken_level = None;
        match command {
            ipc::Command::BrightnessUp | ipc::Command::BrightnessDown => {
                let Some(control) = &self.brightness else {
                    return "error: no backlight".into();
                };
                let step = if command == ipc::Command::BrightnessUp {
                    BRIGHT_STEP
                } else {
                    -BRIGHT_STEP
                };
                control.send(crate::brightness::Cmd::Change(step));
                let guess = self.bright_level.map(|l| crate::brightness::step(l, step));
                if let Some(level) = guess {
                    self.bright_level = Some(level);
                    self.show_osd(Kind::Brightness, level);
                }
                self.osd_waits = Some(OsdWait::Brightness);
                "ok".into()
            }
            _ => {
                if !self.volume_keys {
                    self.volume_keys = true;
                    self.sync_volume();
                }
                let state = self.shared.volume.borrow().state;
                let (cmd, guess) = match command {
                    ipc::Command::VolumeMute => (
                        volume::Cmd::ToggleMute,
                        volume::VolState {
                            muted: !state.muted,
                            ..state
                        },
                    ),
                    _ => {
                        let step = if command == ipc::Command::VolumeUp { 5 } else { -5 };
                        let level = state.level.map(|l| (l as i32 + step).clamp(0, 100) as u32);
                        (volume::Cmd::Change(step), volume::VolState { level, ..state })
                    }
                };
                if self.shared.volume.borrow().control.is_none() {
                    return "error: no sound server".into();
                }
                self.volume_cmd(cmd);
                if let Some(level) = guess.level {
                    self.show_osd(Kind::Volume { muted: guess.muted }, level);
                }
                self.osd_waits = Some(OsdWait::Volume);
                "ok".into()
            }
        }
    }

    /// Show the on-screen display on the main monitor for a moment.
    fn show_osd(&mut self, kind: crate::osd::Kind, level: u32) {
        let words = match kind {
            crate::osd::Kind::Volume { muted: true } => tr(self.lang, Msg::SpeakMuted).to_owned(),
            crate::osd::Kind::Volume { .. } => {
                format!("{} {level}%", crate::tr::widget_label(self.lang, "volume"))
            }
            crate::osd::Kind::Brightness => format!("{} {level}%", tr(self.lang, Msg::SpeakBrightness)),
        };
        if self.spoken_level.replace((kind, level)) != Some((kind, level)) {
            self.say(crate::speech::Kind::Now, &words);
        }
        let output = self
            .primary_output()
            .and_then(|id| self.outputs.get(&id))
            .map(|e| (e.output.clone(), e.wallpaper.scale120()));
        self.osd.show(
            &self.globals,
            &self.qh,
            &mut self.text,
            &self.config.theme,
            (kind, level),
            output.as_ref().map(|(o, s)| (o, *s)),
        );
        if let Some(token) = self.osd_timer.take() {
            self.handle.remove(token);
        }
        let inserted =
            self.handle
                .insert_source(Timer::from_duration(OSD_TIME), |_, _, shell: &mut Shell| {
                    shell.osd_timer = None;
                    shell.osd_waits = None;
                    shell.osd.hide();
                    TimeoutAction::Drop
                });
        match inserted {
            Ok(token) => self.osd_timer = Some(token),
            Err(e) => log::error!("osd: cannot create a timer: {e}"),
        }
    }

    /// The backlight's worker settled on `level`.
    fn brightness_changed(&mut self, level: u32) {
        self.bright_level = Some(level);
        if let Some(menu) = self.menu.as_mut() {
            menu.set_brightness(&self.globals, &mut self.text, &self.config.theme, level);
        }
        if self.osd_waits == Some(OsdWait::Brightness) {
            self.show_osd(crate::osd::Kind::Brightness, level);
        }
    }

    /// Send a command to the backlight's worker (nothing when there is none).
    fn brightness_cmd(&self, cmd: crate::brightness::Cmd) {
        if let Some(control) = &self.brightness {
            control.send(cmd);
        }
    }

    /// Send a command to the sound server (nothing when there is none).
    fn volume_cmd(&self, cmd: volume::Cmd) {
        if let Some(control) = &self.shared.volume.borrow().control {
            control.send(cmd);
        }
    }

    /// Every panel in or out of the edit mode.
    fn set_editing(&mut self, on: bool) {
        if on == self.editing {
            return;
        }
        self.editing = on;
        if on {
            self.close_app_menu();
            self.menu = None;
        }
        let mut env = Env {
            globals: &self.globals,
            text: &mut self.text,
            config: &self.config,
        };
        for entry in self.outputs.values_mut() {
            if let Some(panel) = entry.panel.as_mut() {
                panel.set_editing(&mut env, on);
            }
        }
        // A panel that hides waits again after the editing.
        if !on && self.config.panel.autohide {
            self.arm_timer();
        }
        log::info!("panel edit mode {}", if on { "on" } else { "off" });
    }

    /// The panel's menu: the edit mode and the settings page.
    fn open_panel_menu(&mut self, output: u32, at: (f64, f64)) {
        let Some(seat) = self.seat.clone() else { return };
        self.close_app_menu();
        let lang = self.lang;
        let editing = self
            .outputs
            .get(&output)
            .and_then(|e| e.panel.as_ref())
            .is_some_and(Panel::is_editing);
        let mut entries = vec![if editing {
            (
                jantar_ui::Item::action(tr::tr(lang, Msg::EditDone)),
                Some(Action::EditPanel(false)),
            )
        } else {
            (
                jantar_ui::Item::action(tr::tr(lang, Msg::EditPanel)),
                Some(Action::EditPanel(true)),
            )
        }];
        let label = tr::tr(lang, Msg::PanelSettings);
        entries.push(match spawn::find_own(SETTINGS) {
            Some(path) => (
                jantar_ui::Item::action(label),
                Some(Action::Settings(path, "panel")),
            ),
            None => (jantar_ui::Item::disabled(label), None),
        });
        let Some(entry) = self.outputs.get(&output) else {
            return;
        };
        let Some(panel) = &entry.panel else { return };
        let place = Placement {
            parent: Parent::Layer(&panel.layer),
            output,
            at,
            seat: &seat,
            serial: self.last_press,
            scale120: entry.wallpaper.scale120(),
        };
        self.menu = ContextMenu::open(
            &self.globals,
            &self.qh,
            &mut self.text,
            &self.config.theme,
            place,
            entries,
        );
        if self.menu.is_some() {
            log::debug!("panel menu opened");
        }
    }

    /// Write a new widget list (the panel is rebuilt from the reloaded file).
    fn save_widgets(&mut self, widgets: &[String]) {
        self.save_panel(|d| d.set_strings(&["panel", "widgets"], widgets));
    }

    fn save_panel(&mut self, edit: impl FnOnce(&mut jantar_config::edit::ConfigDoc)) {
        let Some(path) = self.config_path.clone() else {
            log::warn!("no configuration file to save the panel to");
            return;
        };
        match jantar_config::edit::ConfigDoc::load(&path).and_then(|mut doc| doc.change(edit)) {
            Ok(_) => log::info!("panel saved"),
            Err(e) => log::warn!("cannot save the panel: {e}"),
        }
    }

    /// A change made in the panel's edit mode.
    fn panel_edit(&mut self, output: u32, event: crate::panel_edit::EditEvent) {
        use crate::panel_edit::EditEvent;
        log::debug!("panel edit: {event:?}");
        let mut widgets = self.config.panel.widgets.clone();
        match event {
            EditEvent::Move { from, to } if from < widgets.len() => {
                let w = widgets.remove(from);
                widgets.insert(to.min(widgets.len()), w);
                self.save_widgets(&widgets);
            }
            EditEvent::Remove(i) if i < widgets.len() => {
                widgets.remove(i);
                self.save_widgets(&widgets);
            }
            EditEvent::Move { .. } | EditEvent::Remove(_) => {}
            EditEvent::Add(rect) => self.open_add_menu(output, rect),
            EditEvent::Settings => {
                if let Some(path) = spawn::find_own(SETTINGS) {
                    self.run_action(Action::Settings(path, "panel"));
                }
            }
            EditEvent::Done => self.set_editing(false),
            EditEvent::Thickness(t) => self.save_panel(|d| d.set(&["panel", "size"], i64::from(t))),
            EditEvent::Drop(pos) => {
                let Some(entry) = self.outputs.get(&output) else {
                    return;
                };
                let Some(panel) = &entry.panel else { return };
                let out = self
                    .output_state
                    .info(&entry.output)
                    .map(|i| output_size(&i))
                    .unwrap_or((0, 0));
                let (ox, oy) = panel.origin(out);
                let edge = nearest_edge((ox + pos.0, oy + pos.1), out);
                if edge != self.config.panel.edge {
                    let name = match edge {
                        Edge::Bottom => "bottom",
                        Edge::Top => "top",
                        Edge::Left => "left",
                        Edge::Right => "right",
                    };
                    self.save_panel(|d| d.set(&["panel", "edge"], name));
                }
            }
        }
    }

    /// The edit mode's "add" button: the widgets that can be added.
    fn open_add_menu(&mut self, output: u32, rect: (f64, f64, f64, f64)) {
        let Some(seat) = self.seat.clone() else { return };
        let lang = self.lang;
        let used = &self.config.panel.widgets;
        // Each built-in widget and installed plugin once, the spacer any number of times.
        let builtin = jantar_config::BUILTIN_WIDGETS;
        let plugins = jantar_xdg::dirs::list_plugins();
        let entries: Vec<_> = builtin
            .iter()
            .copied()
            .chain(
                plugins
                    .iter()
                    .map(String::as_str)
                    .filter(|n| !builtin.contains(n)),
            )
            .filter(|w| *w == "spacer" || !used.iter().any(|u| u == w))
            .map(|w| {
                (
                    jantar_ui::Item::action(tr::widget_label(lang, w)),
                    Some(Action::AddWidget(w.to_owned())),
                )
            })
            .collect();
        let Some(entry) = self.outputs.get(&output) else {
            return;
        };
        let Some(panel) = &entry.panel else { return };
        let place = Placement {
            parent: Parent::Layer(&panel.layer),
            output,
            at: (rect.0, rect.1),
            seat: &seat,
            serial: self.last_press,
            scale120: entry.wallpaper.scale120(),
        };
        self.menu = ContextMenu::open(
            &self.globals,
            &self.qh,
            &mut self.text,
            &self.config.theme,
            place,
            entries,
        );
        if self.menu.is_some() {
            log::debug!("add widget menu opened");
        }
    }

    /// The clock's menu: its settings page.
    fn open_clock_menu(&mut self, output: u32, at: (f64, f64)) {
        let Some(seat) = self.seat.clone() else { return };
        self.close_app_menu();
        let label = tr::tr(self.lang, Msg::ClockSettings);
        let entries = vec![match spawn::find_own(SETTINGS) {
            Some(path) => (
                jantar_ui::Item::action(label),
                Some(Action::Settings(path, "clock")),
            ),
            None => (jantar_ui::Item::disabled(label), None),
        }];
        let Some(entry) = self.outputs.get(&output) else {
            return;
        };
        let Some(panel) = &entry.panel else { return };
        let place = Placement {
            parent: Parent::Layer(&panel.layer),
            output,
            at,
            seat: &seat,
            serial: self.last_press,
            scale120: entry.wallpaper.scale120(),
        };
        self.menu = ContextMenu::open(
            &self.globals,
            &self.qh,
            &mut self.text,
            &self.config.theme,
            place,
            entries,
        );
        if let Some(m) = self.menu.as_mut() {
            m.opener = Some(Opener::Clock);
        }
    }

    /// The network menu: what the connection is, and the connection editor.
    fn open_network_menu(&mut self, output: u32, at: (f64, f64)) {
        let Some(seat) = self.seat.clone() else { return };
        self.close_app_menu();
        let st = self.shared.net.borrow().clone();
        let lang = self.lang;
        let info = |s: String| (jantar_ui::Item::disabled(s), None);
        let (name, link) = crate::wifi_popup::net_lines(lang, &st);
        let mut entries: Vec<_> = name.into_iter().map(info).collect();
        entries.push(info(link.to_owned()));
        if let Some(editor) = spawn::find_own("nm-connection-editor") {
            entries.push((jantar_ui::Item::Separator, None));
            entries.push((
                jantar_ui::Item::action(tr::tr(lang, Msg::NetEdit)),
                Some(Action::Run(editor)),
            ));
        }
        let Some(entry) = self.outputs.get(&output) else {
            return;
        };
        let Some(panel) = &entry.panel else { return };
        let place = Placement {
            parent: Parent::Layer(&panel.layer),
            output,
            at,
            seat: &seat,
            serial: self.last_press,
            scale120: entry.wallpaper.scale120(),
        };
        self.menu = ContextMenu::open(
            &self.globals,
            &self.qh,
            &mut self.text,
            &self.config.theme,
            place,
            entries,
        );
        if let Some(m) = self.menu.as_mut() {
            m.opener = Some(Opener::Network);
        }
        if self.menu.is_some() {
            log::debug!("network menu opened");
        }
    }

    /// A window's button: activate it, or minimize it when it is the active one.
    fn window_click(&mut self, key: u64) {
        let active = self
            .shared
            .tasks
            .borrow()
            .iter()
            .any(|t| t.key == key && t.activated && !t.minimized);
        let action = if active {
            toplevels::Action::Minimize
        } else {
            toplevels::Action::Activate
        };
        self.toplevels.act(key, action, self.seat.as_ref());
    }

    /// A pinned program: bring up its next window (after the active one), or start it.
    fn app_click(&mut self, id: &str) {
        let keys: Vec<(u64, bool)> = self
            .shared
            .tasks
            .borrow()
            .iter()
            .filter(|t| t.app.as_deref() == Some(id))
            .map(|t| (t.key, t.activated))
            .collect();
        if keys.is_empty() {
            if let Some(app) = self.apps.iter().find(|a| a.id == id).cloned() {
                self.launch(&app);
            }
            return;
        }
        let next = match keys.iter().position(|&(_, active)| active) {
            // Only one window and it is active: minimize it, like its window button.
            Some(_) if keys.len() == 1 => return self.window_click(keys[0].0),
            Some(i) => keys[(i + 1) % keys.len()].0,
            None => keys[0].0,
        };
        self.toplevels
            .act(next, toplevels::Action::Activate, self.seat.as_ref());
    }

    /// The menu of a window's button.
    fn open_window_menu(&mut self, output: u32, key: u64, at: (f64, f64)) {
        let Some(seat) = self.seat.clone() else { return };
        let Some(t) = self.shared.tasks.borrow().iter().find(|t| t.key == key).cloned() else {
            return;
        };
        let maximized = self.toplevels.windows().any(|w| w.key == key && w.maximized);
        self.close_app_menu();
        let item = |m| jantar_ui::Item::action(tr::tr(self.lang, m));
        let entries = vec![
            if t.minimized {
                (
                    item(Msg::Restore),
                    Some(Action::Window(key, toplevels::Action::Activate)),
                )
            } else {
                (
                    item(Msg::Minimize),
                    Some(Action::Window(key, toplevels::Action::Minimize)),
                )
            },
            if maximized {
                (
                    item(Msg::Unmaximize),
                    Some(Action::Window(key, toplevels::Action::Unmaximize)),
                )
            } else {
                (
                    item(Msg::Maximize),
                    Some(Action::Window(key, toplevels::Action::Maximize)),
                )
            },
            (jantar_ui::Item::Separator, None),
            (
                item(Msg::Close),
                Some(Action::Window(key, toplevels::Action::Close)),
            ),
        ];
        let Some(entry) = self.outputs.get(&output) else {
            return;
        };
        let Some(panel) = &entry.panel else { return };
        let place = Placement {
            parent: Parent::Layer(&panel.layer),
            output,
            at,
            seat: &seat,
            serial: self.last_press,
            scale120: entry.wallpaper.scale120(),
        };
        self.menu = ContextMenu::open(
            &self.globals,
            &self.qh,
            &mut self.text,
            &self.config.theme,
            place,
            entries,
        );
    }

    /// Close the menus whose parent is a surface of output `id` (before it goes away).
    fn close_menus_on(&mut self, id: u32) {
        if self.app_menu.as_ref().is_some_and(|m| m.output == id) {
            self.close_app_menu();
        }
        self.menu.take_if(|m| m.output == id);
    }

    /// Close the application menu and give the keyboard back.
    fn close_app_menu(&mut self) {
        let Some(menu) = self.app_menu.take() else { return };
        log::debug!("application menu closed");
        // A program's menu may be its child popup: popups go topmost first.
        self.menu = None;
        if let Some(panel) = self.outputs.get_mut(&menu.output).and_then(|e| e.panel.as_mut()) {
            panel.set_keyboard(false);
        }
    }

    /// A press on one of the shell's own surfaces (wallpaper, panel) while the application
    /// menu is open: the compositor ends a popup grab only on other programs' surfaces, so
    /// the shell closes it. Marked as closed by the compositor, so a press on the launcher
    /// does not open it again at once.
    fn close_app_menu_outside(&mut self) {
        if self.app_menu.is_some() {
            log::debug!("application menu closed (click outside)");
            self.close_app_menu();
            self.app_menu_closed = Some(Instant::now());
        }
    }

    fn app_menu_pointer(&mut self, ev: &PointerEvent) {
        // A click in the application menu closes a program's menu over it.
        if matches!(ev.kind, PointerEventKind::Press { .. }) {
            self.menu = None;
        }
        let Some(menu) = self.app_menu.as_mut() else {
            return;
        };
        let (theme, icons) = (&self.config.theme, self.desktop.icons_mut());
        let event = match ev.kind {
            PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                menu.motion(&self.globals, &mut self.text, theme, icons, Some(ev.position));
                None
            }
            PointerEventKind::Leave { .. } => {
                menu.motion(&self.globals, &mut self.text, theme, icons, None);
                None
            }
            PointerEventKind::Press { button, .. } if button == BTN_LEFT || button == BTN_RIGHT => menu
                .press(
                    &self.globals,
                    &mut self.text,
                    theme,
                    icons,
                    ev.position,
                    button == BTN_RIGHT,
                ),
            PointerEventKind::Axis { vertical, .. } => {
                let steps = scroll_steps(&mut self.scroll_rest, &vertical);
                if steps != 0 {
                    menu.scroll(&self.globals, &mut self.text, theme, icons, steps);
                }
                None
            }
            _ => None,
        };
        if let Some(e) = event {
            self.app_menu_event(e);
        }
    }

    /// Open a desktop item with the system's handler (`xdg-open`) or its own program.
    fn open_item(&mut self, open: &desktop::Open) {
        log::info!("desktop: open {open:?}");
        use std::ffi::OsString;
        // Arguments as OsString: a file name need not be UTF-8.
        let xdg_open = |target: OsString| (OsString::from("xdg-open"), vec![target]);
        // Folders and the Trash go to amber unless the user chose another file manager.
        let folder = |mime: &str, target: OsString| match amber_for(mime) {
            Some(amber) => (amber.into_os_string(), vec![target]),
            None => xdg_open(target),
        };
        let (program, args) = match open {
            desktop::Open::Computer => folder("inode/directory", "/".into()),
            desktop::Open::Trash => folder("x-scheme-handler/trash", "trash:///".into()),
            desktop::Open::Path(p) if p.is_dir() => folder("inode/directory", p.clone().into_os_string()),
            desktop::Open::Path(p) => xdg_open(p.clone().into_os_string()),
            desktop::Open::Untrusted(p) => {
                self.ask_trust(p.clone());
                return;
            }
            desktop::Open::Url(u) => xdg_open(u.into()),
            desktop::Open::Command { args, terminal, dir } => {
                self.run_command(args.clone(), *terminal, dir.as_deref());
                return;
            }
        };
        if let Err(e) = spawn::spawn(&self.handle, Path::new(&program), &args) {
            log::warn!("cannot start {}: {e}", program.to_string_lossy());
        }
    }

    /// An untrusted desktop entry was opened: show what it would run and offer to trust it.
    /// Nothing else opens it (no xdg-open: its handler for `.desktop` files is whatever the
    /// system has).
    /// The folder screenshots go to: `$XDG_PICTURES_DIR/<"Screenshots" in the language>`.
    fn shots_dir(&self) -> PathBuf {
        let pictures = jantar_config::pictures_dir()
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Pictures")))
            .unwrap_or_else(std::env::temp_dir);
        pictures.join(tr::tr(self.lang, Msg::ScreenshotsDir))
    }

    /// Print: a screenshot of all monitors.
    fn take_screenshot(&mut self) {
        // A popup of the shell itself would be in the picture.
        self.menu = None;
        let dir = self.shots_dir();
        let tx = self.shot_tx.clone();
        // A moment for the popup to go.
        let timer = self.handle.insert_source(
            Timer::from_duration(Duration::ZERO),
            move |_, _, _: &mut Shell| {
                crate::screenshot::take(dir.clone(), tx.clone());
                TimeoutAction::Drop
            },
        );
        if let Err(e) = timer {
            log::error!("screenshot: no timer: {e}");
        }
    }

    /// Shift+Print: freeze every monitor, then the editor on them (or the program
    /// `[screenshot]` names instead).
    fn select_area(&mut self) -> String {
        if self.select.is_some() || self.grabbing.is_some() {
            return "ok".into();
        }
        if self.screensaver.is_shown() {
            return "ok".into();
        }
        self.menu = None;
        let shot = &self.config.screenshot;
        if shot.editor == jantar_config::ScreenshotEditor::Command
            && let Some(cmd) = jantar_xdg::entry::split_args(&shot.command).filter(|c| !c.is_empty())
        {
            log::info!("screenshot: starting {}", cmd.join(" "));
            self.run_command(cmd, false, None);
            return "ok".into();
        }
        let mut monitors = Vec::new();
        let mut targets = Vec::new();
        for e in self.outputs.values() {
            let Some(info) = self.output_state.info(&e.output) else {
                continue;
            };
            let Some((w, h)) = info.logical_size else {
                continue;
            };
            let (x, y) = info.logical_position.unwrap_or((0, 0));
            let (w, h) = (w.max(1) as u32, h.max(1) as u32);
            // From the mode and the logical size (the wallpaper's own scale can lag behind).
            let scale120 = output_scale120(&info).unwrap_or_else(|| e.wallpaper.scale120());
            monitors.push((
                e.output.clone(),
                crate::screenshot::Rect::new(x, y, w, h),
                scale120,
            ));
            log::debug!(
                "screenshot: monitor {} at {x},{y} {w}x{h}, scale {}",
                e.name,
                scale120 as f32 / 120.0
            );
            targets.push(crate::screenshot::GrabTarget {
                name: e.name.clone(),
                x,
                y,
                w,
                h,
                scale120,
            });
        }
        if monitors.is_empty() {
            return "error: no monitor".into();
        }
        log::info!("screenshot: freezing {} monitor(s)", monitors.len());
        self.grab_id += 1;
        let id = self.grab_id;
        self.grabbing = Some((id, monitors));
        let tx = self.grab_tx.clone();
        // A moment for the popup to go, so it is not in the pictures.
        let timer = self.handle.insert_source(
            Timer::from_duration(Duration::from_millis(60)),
            move |_, _, _: &mut Shell| {
                crate::screenshot::grab(id, targets.clone(), tx.clone());
                TimeoutAction::Drop
            },
        );
        if let Err(e) = timer {
            log::error!("screenshot: no timer: {e}");
            self.grabbing = None;
        }
        "ok".into()
    }

    /// The monitors changed while their pictures were being taken: the editor is not
    /// shown (the pictures that come later are dropped).
    fn cancel_grab(&mut self) {
        if self.grabbing.take().is_some() {
            log::info!("screenshot: the monitors changed, cancelled");
        }
    }

    /// The pictures of the monitors are ready (or could not be taken).
    fn frames_ready(&mut self, (id, result): crate::screenshot::Grabbed) {
        // Cancelled (the monitors changed meanwhile), or an earlier request's answer.
        if self.grabbing.as_ref().is_none_or(|g| g.0 != id) {
            log::debug!("screenshot: pictures of a cancelled request dropped");
            return;
        }
        let Some((_, monitors)) = self.grabbing.take() else {
            return;
        };
        match result {
            Ok(frames) if frames.len() == monitors.len() => {
                log::info!("screenshot: choosing an area on {} monitor(s)", monitors.len());
                let simple = self.config.screenshot.editor == jantar_config::ScreenshotEditor::None;
                let hint = if simple {
                    Msg::ScreenshotHintSimple
                } else {
                    Msg::ScreenshotHint
                };
                self.select = Some(crate::screenshot::Select::new(
                    &self.globals,
                    &self.qh,
                    monitors,
                    frames,
                    tr::tr(self.lang, hint).to_string(),
                    self.screenshot_names(),
                    simple,
                ));
            }
            Ok(_) => self.screenshot_taken(Err("the monitors changed".into())),
            Err(e) => self.screenshot_taken(Err(e)),
        }
    }

    /// The editor's button names, in its order.
    fn screenshot_names(&self) -> Vec<String> {
        let names = [
            Msg::ShotSelection,
            Msg::ShotPencil,
            Msg::ShotLine,
            Msg::ShotArrow,
            Msg::ShotRectangle,
            Msg::ShotBox,
            Msg::ShotEllipse,
            Msg::ShotMarker,
            Msg::ShotText,
            Msg::ShotCounter,
            Msg::ShotPixelate,
            Msg::ShotBlur,
            Msg::ShotColor,
            Msg::ShotUndo,
            Msg::ShotRedo,
            Msg::ShotCopy,
            Msg::ShotSave,
            Msg::ShotCancel,
        ];
        debug_assert_eq!(names.len(), crate::screenshot::NAMES);
        names
            .into_iter()
            .map(|m| tr::tr(self.lang, m).to_string())
            .collect()
    }

    /// Redraw the editor after input, at most once a frame.
    fn redraw_select(&mut self) {
        let Some(select) = self.select.as_mut() else {
            return;
        };
        if let Some((serial, shape)) = select.take_cursor()
            && let Some(cursor) = &self.cursor
        {
            cursor.set_shape(serial, shape);
        }
        // The thickness shown after the wheel goes by itself.
        if let Some(left) = select.toast_left()
            && self.toast_timer.is_none()
        {
            let timer = self.handle.insert_source(
                Timer::from_duration(left + Duration::from_millis(10)),
                |_, _, shell: &mut Shell| {
                    shell.toast_timer = None;
                    if let Some(select) = shell.select.as_mut() {
                        select.expire_toast();
                    }
                    shell.redraw_select();
                    TimeoutAction::Drop
                },
            );
            self.toast_timer = timer.ok();
        }
        if self.select_timer.is_some() || select.draw_if_due(&mut self.text, &self.config.theme) {
            return;
        }
        let timer = self.handle.insert_source(
            Timer::from_duration(crate::screenshot::FRAME),
            |_, _, shell: &mut Shell| {
                shell.select_timer = None;
                shell.redraw_select();
                TimeoutAction::Drop
            },
        );
        self.select_timer = timer.ok();
    }

    fn end_select(&mut self, outcome: crate::screenshot::Outcome) {
        for t in [self.select_timer.take(), self.toast_timer.take()]
            .into_iter()
            .flatten()
        {
            self.handle.remove(t);
        }
        // Dropping it destroys the overlays.
        self.select = None;
        match outcome {
            crate::screenshot::Outcome::Take(job) => {
                // Text is laid out here (the fonts live on this thread); the rest of the
                // picture is put together and saved in a thread.
                let p = crate::screenshot::prepare(job, &mut self.text, &self.config.theme.font);
                crate::screenshot::finish(p, self.shots_dir(), self.shot_tx.clone());
            }
            crate::screenshot::Outcome::Cancel => log::info!("screenshot: cancelled"),
        }
    }

    /// grim finished: a notification with the picture.
    fn screenshot_taken(&mut self, result: Result<crate::screenshot::Shot, String>) {
        let note = match result {
            // Only copied: nothing to open, so no buttons.
            Ok(shot) if shot.path.is_none() => {
                log::info!("screenshot copied to the clipboard");
                notifications::Note {
                    id: SHOT_NOTE,
                    app: "Jantar".into(),
                    summary: tr::tr(self.lang, Msg::ScreenshotClipboard).into(),
                    body: String::new(),
                    icon: Some("camera-photo".into()),
                    image: shot.thumb,
                    actions: Vec::new(),
                    timeout: Some(Some(Duration::from_secs(4))),
                    critical: false,
                    transient: false,
                    progress: None,
                }
            }
            Ok(shot) => {
                let path = shot.path.unwrap_or_default();
                log::info!(
                    "screenshot saved: {} (clipboard: {})",
                    path.display(),
                    shot.copied
                );
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let body = if shot.copied {
                    format!("{name}\n{}", tr::tr(self.lang, Msg::ScreenshotCopied))
                } else {
                    name
                };
                self.last_shot = Some(path);
                notifications::Note {
                    id: SHOT_NOTE,
                    app: "Jantar".into(),
                    summary: tr::tr(self.lang, Msg::ScreenshotSaved).into(),
                    body,
                    icon: Some("camera-photo".into()),
                    image: shot.thumb,
                    actions: vec![
                        ("default".into(), String::new()),
                        (
                            SHOT_FOLDER.into(),
                            tr::tr(self.lang, Msg::ScreenshotFolder).into(),
                        ),
                    ],
                    timeout: None,
                    critical: false,
                    transient: false,
                    progress: None,
                }
            }
            Err(e) => {
                log::warn!("screenshot failed: {e}");
                notifications::Note {
                    id: SHOT_NOTE,
                    app: "Jantar".into(),
                    summary: tr::tr(self.lang, Msg::ScreenshotFailed).into(),
                    body: e,
                    icon: Some("dialog-error".into()),
                    image: None,
                    actions: Vec::new(),
                    timeout: None,
                    critical: false,
                    transient: false,
                    progress: None,
                }
            }
        };
        self.notification(notifications::Event::Show(note));
    }

    /// The screenshot's note was clicked: open the picture, or its folder.
    fn open_shot(&mut self, folder: bool) {
        let Some(path) = self.last_shot.clone() else {
            return;
        };
        let target = if folder {
            path.parent().map(Path::to_path_buf).unwrap_or(path)
        } else {
            path
        };
        if let Err(e) = spawn::spawn(&self.handle, Path::new("xdg-open"), &[target.into_os_string()]) {
            log::warn!("cannot start xdg-open: {e}");
        }
    }

    /// News from the UDisks2 thread.
    fn disk_event(&mut self, event: crate::disks::Event) {
        use crate::disks::Event;
        let t = |m| tr::tr(self.lang, m).to_string();
        let note =
            |summary: String, body: String, icon: &str, actions: Vec<(String, String)>| notifications::Note {
                id: DISK_NOTE,
                app: "Jantar".into(),
                summary,
                body,
                icon: Some(icon.into()),
                image: None,
                actions,
                timeout: None,
                critical: false,
                transient: false,
                progress: None,
            };
        let shown = match event {
            Event::Added(disk) => {
                let body = format!("{} ({})", disk.name, crate::disks::human_size(disk.size));
                let n = note(
                    t(Msg::DiskAdded),
                    body,
                    "drive-removable-media",
                    vec![
                        ("default".into(), String::new()),
                        (DISK_OPEN.into(), t(Msg::DiskOpen)),
                        (DISK_EJECT.into(), t(Msg::DiskEject)),
                    ],
                );
                self.disk_note = Some(disk);
                n
            }
            Event::Removed(disk) => {
                if self.disk_note.as_ref().is_some_and(|d| d.block == disk.block) {
                    self.disk_note = None;
                    self.close_note(DISK_NOTE, notifications::Reason::Closed);
                }
                return;
            }
            Event::Opened(path) => {
                if let Err(e) = spawn::spawn(&self.handle, Path::new("xdg-open"), &[path]) {
                    log::warn!("cannot start xdg-open: {e}");
                }
                return;
            }
            Event::Ejected(Ok(name)) => note(t(Msg::DiskSafe), name, "drive-removable-media", Vec::new()),
            Event::List(list) => {
                self.disks_changed(list);
                return;
            }
            Event::Flash(progress) => {
                self.flash_progress(progress);
                return;
            }
            Event::Flashed(result) => {
                self.flash_finished(result);
                return;
            }
            Event::Ejected(Err(e)) | Event::Failed(e) => {
                log::warn!("disks: {e}");
                if let Some(menu) = self.menu.as_mut() {
                    menu.disks(&self.globals, &mut self.text, &self.config.theme, |d| {
                        (d.failed(), ())
                    });
                }
                note(t(Msg::DiskError), e, "dialog-error", Vec::new())
            }
        };
        self.notification(notifications::Event::Show(shown));
    }

    /// A button of the disk's notification ("default": a click on it opens the disk).
    /// A live system without persistence: say once per login that nothing is kept.
    fn live_note(&mut self) {
        if !crate::live::unsaved() || !crate::live::first_time() {
            return;
        }
        log::info!("live system without persistence: the note comes in {LIVE_NOTE_DELAY:?}");
        let shown = self.handle.insert_source(
            Timer::from_duration(LIVE_NOTE_DELAY),
            |_, _, shell: &mut Shell| {
                shell.notification(notifications::Event::Show(notifications::Note {
                    id: LIVE_NOTE,
                    app: "Jantar".into(),
                    summary: tr::tr(shell.lang, Msg::LiveUnsaved).into(),
                    body: tr::tr(shell.lang, Msg::LiveUnsavedBody).into(),
                    icon: Some("dialog-information".into()),
                    image: None,
                    actions: vec![(
                        LIVE_HELP.to_string(),
                        tr::tr(shell.lang, Msg::LiveHelp).to_string(),
                    )],
                    // Not until closed: it would cover the installer's window, opened
                    // from the desktop meanwhile. It stays in the bell's history.
                    timeout: Some(Some(LIVE_NOTE_SHOWN)),
                    critical: false,
                    transient: false,
                    progress: None,
                }));
                TimeoutAction::Drop
            },
        );
        if let Err(e) = shown {
            log::warn!("cannot show the live note: {e}");
        }
    }

    /// The page about keeping changes, in the browser.
    fn open_live_help(&mut self) {
        let url = crate::live::HELP_URL;
        if let Err(e) = spawn::spawn(
            &self.handle,
            Path::new("xdg-open"),
            &[std::ffi::OsString::from(url)],
        ) {
            log::warn!("cannot start xdg-open: {e}");
        }
    }

    fn disk_action(&mut self, key: &str) {
        // The note is answered: its disk going away must not close the next note.
        let (Some(disk), Some(control)) = (self.disk_note.take(), self.disks.as_ref()) else {
            return;
        };
        match key {
            DISK_EJECT => control.send(crate::disks::Cmd::Eject(disk.drive)),
            _ => control.send(crate::disks::Cmd::Open(disk.block)),
        }
    }

    fn ask_trust(&mut self, path: PathBuf) {
        use std::os::unix::fs::MetadataExt;
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let entry = jantar_xdg::entry::DesktopEntry::load(&path, &desktop::locale());
        let what = entry.as_ref().and_then(|e| match e.kind {
            jantar_xdg::entry::Kind::Application => e.command(&path).map(|args| args.join(" ")),
            jantar_xdg::entry::Kind::Link => Some(e.url.clone()),
            jantar_xdg::entry::Kind::Directory => None,
        });
        let mine = std::fs::metadata(&path).is_ok_and(|m| m.uid() == rustix::process::getuid().as_raw());
        let (body, actions) = match (entry, what) {
            (Some(e), Some(what)) if mine => (
                format!("{} ({name})\n{what}", e.name),
                vec![(
                    TRUST_ACTION.to_string(),
                    tr::tr(self.lang, Msg::TrustAndRun).to_string(),
                )],
            ),
            (Some(_), Some(_)) => (
                format!("{name}: {}", tr::tr(self.lang, Msg::NotYours)),
                Vec::new(),
            ),
            _ => (
                format!("{name}: {}", tr::tr(self.lang, Msg::NotLauncher)),
                Vec::new(),
            ),
        };
        log::info!("desktop: {} is not trusted, asking", path.display());
        self.trust_pending = (!actions.is_empty()).then_some(path);
        self.notification(notifications::Event::Show(notifications::Note {
            id: TRUST_NOTE,
            app: "Jantar".into(),
            summary: tr::tr(self.lang, Msg::Untrusted).into(),
            body,
            icon: Some("dialog-warning".into()),
            image: None,
            actions,
            // Stays until answered: a question, not a passing note.
            timeout: Some(None),
            critical: false,
            transient: false,
            progress: None,
        }));
    }

    /// "Trust and run": make the entry executable for its owner (as a file manager's
    /// "Allow launching" does) and start it.
    fn trust_and_run(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let Some(path) = self.trust_pending.take() else {
            return;
        };
        let made = std::fs::metadata(&path).and_then(|m| {
            let mut perm = m.permissions();
            perm.set_mode(perm.mode() | 0o100);
            std::fs::set_permissions(&path, perm)
        });
        if let Err(e) = made {
            let detail = self.file_error(&path, &e);
            self.desktop_error(Msg::NotTrusted, vec![detail]);
            return;
        }
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        // Checked again: the file may have changed owner or kind since the question.
        let item = desktop::trusted(&path)
            .then(|| desktop::entry_item(&path, &name, &desktop::locale()))
            .flatten();
        match item {
            Some(item) => {
                log::info!("desktop: trusted {}", path.display());
                self.open_item(&item.open);
            }
            None => self.desktop_error(
                Msg::NotTrusted,
                vec![format!("{name}: {}", tr::tr(self.lang, Msg::NotLauncher))],
            ),
        }
    }

    /// "name: why" for a desktop file operation that failed.
    fn file_error(&self, path: &Path, e: &io::Error) -> String {
        let why = match e.kind() {
            io::ErrorKind::CrossesDevices => tr::tr(self.lang, Msg::OtherDisk).to_string(),
            io::ErrorKind::AlreadyExists => tr::tr(self.lang, Msg::NameTaken).to_string(),
            _ => e.to_string(),
        };
        let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
        log::warn!("desktop: {}: {e}", path.display());
        format!("{name}: {why}")
    }

    /// Tell the user that a desktop file operation failed (one line per file).
    fn desktop_error(&mut self, summary: Msg, details: Vec<String>) {
        if details.is_empty() {
            return;
        }
        self.notification(notifications::Event::Show(notifications::Note {
            id: DESKTOP_NOTE,
            app: "Jantar".into(),
            summary: tr::tr(self.lang, summary).into(),
            body: details.join("\n"),
            icon: Some("dialog-warning".into()),
            image: None,
            actions: Vec::new(),
            timeout: None,
            critical: false,
            transient: false,
            progress: None,
        }));
    }

    /// Desktop files dropped on icon `target`: the trash asks first, a folder takes them.
    fn drop_on_icon(&mut self, target: usize, files: Vec<PathBuf>, at: desktop::Spot) {
        let Some((_, open, is_trash)) = self.desktop.item(target) else {
            return;
        };
        if is_trash {
            self.run_action(Action::TrashAsk(files, at));
            return;
        }
        let desktop::Open::Path(dir) = open.clone() else {
            return;
        };
        let mut failed = Vec::new();
        for f in &files {
            match jantar_xdg::files::move_into(f, &dir) {
                Ok(to) => log::info!("desktop: {} moved to {}", f.display(), to.display()),
                Err(e) => failed.push(self.file_error(f, &e)),
            }
        }
        self.desktop_error(Msg::NotMoved, failed);
    }

    /// Start renaming desktop icon `index` in place.
    fn start_rename(&mut self, index: usize) {
        if self
            .desktop
            .start_edit(&self.globals, &mut self.text, &self.config, index)
        {
            self.desktop_keyboard(true);
        }
    }

    /// The wallpaper with the icon whose name is edited takes the keyboard, and only then.
    fn desktop_keyboard(&self, on: bool) {
        if on && self.desktop.edit_output().is_none() {
            return;
        }
        self.wallpaper_keyboard(if on { self.desktop.edit_output() } else { None });
    }

    /// The wallpaper of `output` takes the keyboard (something on it is edited); None: no
    /// wallpaper has it.
    fn wallpaper_keyboard(&self, edited: Option<u32>) {
        use smithay_client_toolkit::shell::wlr_layer::KeyboardInteractivity;
        let on = edited.is_some();
        for (&id, entry) in &self.outputs {
            if on && Some(id) != edited {
                continue;
            }
            let layer = &entry.wallpaper.layer;
            layer.set_keyboard_interactivity(if on {
                KeyboardInteractivity::Exclusive
            } else {
                KeyboardInteractivity::None
            });
            layer.commit();
        }
    }

    /// Whether `surface` is the wallpaper of `output`.
    fn is_wallpaper_of(&self, output: Option<u32>, surface: &WlSurface) -> bool {
        output
            .and_then(|id| self.outputs.get(&id))
            .is_some_and(|entry| entry.wallpaper.layer.wl_surface() == surface)
    }

    /// A key while an icon's name is edited.
    fn desktop_key(&mut self, ev: &KeyEvent) {
        let Some(end) = self
            .desktop
            .edit_key(&self.globals, &mut self.text, &self.config, ev)
        else {
            return;
        };
        self.desktop_keyboard(false);
        if let desktop::EditEnd::Save { path, name } = end {
            match jantar_xdg::files::rename(&path, &name) {
                Ok(to) => {
                    let old = path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    let new = to.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    log::info!("desktop: {old} renamed to {new}");
                    self.desktop.renamed(&self.config, &old, &new);
                }
                Err(e) => {
                    let detail = self.file_error(&path, &e);
                    self.desktop_error(Msg::NotRenamed, vec![detail]);
                }
            }
        }
    }

    /// A click on a desktop tile: an editable one (a note) is edited, others get the click.
    fn tile_click(&mut self, index: usize, plugin: &str, id: &str, button: &'static str) {
        let Some(p) = self.shared.plugins.borrow().get(plugin) else {
            return;
        };
        let body = {
            let p = p.borrow();
            let view = p.tile(id);
            if !(button == "left" && view.editable) {
                p.tile_click(button, id);
                return;
            }
            view.body.clone()
        };
        if self.tiles.edits(index) {
            return;
        }
        self.end_tile_edit();
        self.cancel_desktop_edit();
        self.tiles.start_edit(
            &self.globals,
            &mut self.text,
            &self.shared.icons,
            &self.config,
            &self.shared.plugins.borrow(),
            index,
            body,
        );
        self.wallpaper_keyboard(self.tiles.edit_output());
    }

    /// A key while a tile's text is edited.
    fn tile_key(&mut self, ev: &KeyEvent) {
        let done = self.tiles.edit_key(
            &self.globals,
            &mut self.text,
            &self.shared.icons,
            &self.config,
            &self.shared.plugins.borrow(),
            ev,
        );
        if let Some(done) = done {
            self.tile_edited(done);
        }
    }

    /// End editing a tile's text (a click elsewhere, the keyboard gone): the plugin gets it.
    fn end_tile_edit(&mut self) {
        let done = self.tiles.end_edit(
            &self.globals,
            &mut self.text,
            &self.shared.icons,
            &self.config,
            &self.shared.plugins.borrow(),
        );
        if let Some(done) = done {
            self.tile_edited(done);
        }
    }

    fn tile_edited(&mut self, done: tiles::Edited) {
        self.wallpaper_keyboard(None);
        if let Some(p) = self.shared.plugins.borrow().get(&done.plugin) {
            p.borrow().edited(&done.id, done.text);
        }
    }

    /// A click anywhere but on the field ends editing a name, without renaming.
    fn cancel_desktop_edit(&mut self) {
        if self.desktop.editing() {
            self.desktop
                .cancel_edit(&self.globals, &mut self.text, &self.config);
            self.desktop_keyboard(false);
        }
    }

    /// The menu of desktop icon `index`.
    fn open_icon_menu(&mut self, index: usize, at: desktop::Spot, serial: u32) {
        let Some(seat) = self.seat.clone() else { return };
        let Some((_, open, is_trash)) = self.desktop.item(index) else {
            return;
        };
        let open = open.clone();
        let id = at.output;
        let lang = self.lang;
        let files: Vec<PathBuf> = self
            .desktop
            .selection()
            .iter()
            .filter_map(|&i| self.desktop.file(i))
            .collect();
        let single = self.desktop.selection().len() <= 1;
        let mut entries = Vec::new();
        if single {
            entries.push((
                jantar_ui::Item::action(tr::tr(lang, Msg::Open)),
                Some(Action::Open(open)),
            ));
            if self.desktop.file(index).is_some() {
                entries.push((
                    jantar_ui::Item::action(tr::tr(lang, Msg::Rename)),
                    Some(Action::Rename(index)),
                ));
            }
        }
        if !files.is_empty() {
            entries.push((
                jantar_ui::Item::action(tr::tr(lang, Msg::MoveToTrash)),
                Some(Action::TrashAsk(files, at)),
            ));
        }
        if single
            && let Some(file) = self.desktop.file(index)
            && let Some(settings) = spawn::find_own(SETTINGS)
        {
            entries.push((
                jantar_ui::Item::action(tr::tr(lang, Msg::Properties)),
                Some(Action::Properties(settings, file)),
            ));
        }
        if is_trash && single {
            let label = tr::tr(self.lang, Msg::EmptyTrash);
            entries.push(if jantar_xdg::trash::is_empty() {
                (jantar_ui::Item::disabled(label), None)
            } else {
                (jantar_ui::Item::action(label), Some(Action::EmptyTrashAsk(at)))
            });
        }
        self.open_menu_on(id, at.at, &seat, serial, entries);
    }

    /// A menu on output `id`'s wallpaper.
    fn open_menu_on(
        &mut self,
        id: u32,
        at: (f64, f64),
        seat: &WlSeat,
        serial: u32,
        entries: Vec<(jantar_ui::Item, Option<Action>)>,
    ) {
        // The application menu's grab must end before another surface's menu grabs.
        self.close_app_menu();
        let Some(entry) = self.outputs.get(&id) else {
            return;
        };
        let place = Placement {
            parent: Parent::Layer(&entry.wallpaper.layer),
            output: id,
            at,
            seat,
            serial,
            scale120: entry.wallpaper.scale120(),
        };
        self.menu = ContextMenu::open(
            &self.globals,
            &self.qh,
            &mut self.text,
            &self.config.theme,
            place,
            entries,
        );
    }

    /// Create, keep or remove panels so they match `panel.outputs`.
    fn sync_panels(&mut self, qh: &QueueHandle<Self>) {
        self.sync_panels_only(qh);
        // The icons follow the primary output and keep clear of its panel.
        self.sync_desktop();
    }

    fn sync_panels_only(&mut self, qh: &QueueHandle<Self>) {
        let targets = self.panel_targets();
        let going: Vec<u32> = self
            .outputs
            .iter()
            .filter(|(id, e)| e.panel.is_some() && !targets.contains(id))
            .map(|(&id, _)| id)
            .collect();
        for id in going {
            self.close_menus_on(id);
        }
        let pinned = self.pinned_apps();
        let mut created = false;
        let mut has_new = false;
        for (id, entry) in &mut self.outputs {
            let want = targets.contains(id);
            match (&entry.panel, want) {
                (None, true) => {
                    let Some(info) = self.output_state.info(&entry.output) else {
                        continue;
                    };
                    let geom = panel::geometry(&self.config.panel, output_size(&info));
                    log::info!("panel on {}: {geom:?}", entry.name);
                    let mut panel = Panel::new(
                        &self.globals,
                        qh,
                        &entry.output,
                        geom,
                        info.scale_factor,
                        widgets::build(&self.config, self.lang, &pinned, &self.shared, *id),
                    );
                    // A panel on a monitor plugged in during the edit mode joins it.
                    if self.editing {
                        panel.begin_editing(self.config.panel.edge);
                    }
                    entry.panel = Some(panel);
                    created = true;
                    has_new = true;
                }
                (Some(_), false) => {
                    log::info!("panel removed from {}", entry.name);
                    entry.panel = None;
                }
                _ => {}
            }
        }
        if created {
            self.arm_timer();
        }
        if has_new {
            self.update_backdrops();
        }
    }
}

impl Shell {
    /// Right click on a wallpaper: open the desktop menu at the pointer.
    fn open_desktop_menu(&mut self, surface: &WlSurface, at: (f64, f64), serial: u32) {
        let Some(seat) = self.seat.clone() else { return };
        self.close_app_menu();
        let Some((&id, entry)) = self
            .outputs
            .iter()
            .find(|(_, e)| e.wallpaper.layer.wl_surface() == surface)
        else {
            return;
        };
        // Only the settings entry (owner's decision), named for the whole desktop: the window
        // opens on the wallpaper page and has the rest; the slideshow is controlled there and
        // through `jantar-shell msg wallpaper-next`. Disabled until jantar-settings is
        // installed (or built next to this binary).
        let settings = tr::tr(self.lang, Msg::DesktopSettings);
        let mut entries = Vec::new();
        // The same on every monitor: a new folder and tiles where the menu opened.
        let spot = desktop::Spot { output: id, at };
        if self.desktop.dir().is_some() {
            entries.push((
                jantar_ui::Item::action(tr::tr(self.lang, Msg::NewFolder)),
                Some(Action::NewFolder(spot)),
            ));
        }
        // One entry, no list of plugins (owner's decision): the plugins page has the
        // installed ones with their "On the desktop" switch and the catalog.
        let add_tile = tr::tr(self.lang, Msg::AddTile);
        entries.push(match spawn::find_own(SETTINGS) {
            Some(path) => (
                jantar_ui::Item::action(add_tile),
                Some(Action::Settings(path.clone(), "plugins")),
            ),
            None => (jantar_ui::Item::disabled(add_tile), None),
        });
        // With more monitors the page opens on this one: its own picture is one click away.
        let monitor = (self.outputs.len() > 1).then(|| entry.name.clone());
        entries.push(match spawn::find_own(SETTINGS) {
            Some(path) => (
                jantar_ui::Item::action(settings),
                Some(match monitor {
                    Some(name) => Action::MonitorWallpaper(path, name),
                    None => Action::Settings(path, "wallpaper"),
                }),
            ),
            None => (jantar_ui::Item::disabled(settings), None),
        });
        let place = Placement {
            parent: Parent::Layer(&entry.wallpaper.layer),
            output: id,
            at,
            seat: &seat,
            serial,
            scale120: entry.wallpaper.scale120(),
        };
        self.menu = ContextMenu::open(
            &self.globals,
            &self.qh,
            &mut self.text,
            &self.config.theme,
            place,
            entries,
        );
        if self.menu.is_some() {
            log::debug!("desktop menu opened on {} at {at:?}", entry.name);
        }
    }

    /// Right click on a tile: the plugin's entries, its size and removal.
    fn open_tile_menu(&mut self, index: usize, at: desktop::Spot, serial: u32) {
        let Some(seat) = self.seat.clone() else {
            return;
        };
        let Some(tile) = self.tiles.tile(index).cloned() else {
            return;
        };
        let title = self
            .shared
            .plugins
            .borrow()
            .get(&tile.plugin)
            .map_or_else(|| tile.plugin.clone(), |p| p.borrow().title().to_owned());
        // The plugin's own entries first (a note's colors), then size, another tile of a
        // plugin that may have several, removal.
        let (own, multiple) = self
            .shared
            .plugins
            .borrow()
            .get(&tile.plugin)
            .map(|p| {
                let p = p.borrow();
                let id = tile.id.as_deref().unwrap_or_default();
                (p.tile(id).menu.clone(), p.multiple())
            })
            .unwrap_or_default();
        let mut entries = vec![(jantar_ui::Item::disabled(title), None)];
        for (key, label) in own {
            entries.push((jantar_ui::Item::action(label), Some(Action::TileMenu(index, key))));
        }
        entries.push((jantar_ui::Item::disabled(tr::tr(self.lang, Msg::TileSize)), None));
        for size in jantar_config::TileSize::ALL {
            let label = tr::tr(
                self.lang,
                match size {
                    jantar_config::TileSize::Small => Msg::TileSmall,
                    jantar_config::TileSize::Medium => Msg::TileMedium,
                    jantar_config::TileSize::Large => Msg::TileLarge,
                },
            );
            entries.push((
                jantar_ui::Item::action(label).nested(1, Some(size == tile.size)),
                Some(Action::TileSize(index, size)),
            ));
        }
        if multiple {
            entries.push((
                jantar_ui::Item::action(tr::tr(self.lang, Msg::TileAnother)),
                Some(Action::TileAnother(index)),
            ));
        }
        entries.push((
            jantar_ui::Item::action(tr::tr(self.lang, Msg::TileRemove)),
            Some(Action::TileRemove(index)),
        ));
        let label = tr::tr(self.lang, Msg::PluginSettings);
        entries.push(match spawn::find_own(SETTINGS) {
            Some(path) => (
                jantar_ui::Item::action(label),
                Some(Action::Settings(path, "plugins")),
            ),
            None => (jantar_ui::Item::disabled(label), None),
        });
        self.open_menu_on(at.output, at.at, &seat, serial, entries);
    }

    /// Pointer events on the open menu: hover highlight, activation on button release.
    fn menu_pointer(&mut self, ev: &PointerEvent) {
        let Some(menu) = self.menu.as_mut() else { return };
        let theme = &self.config.theme;
        match ev.kind {
            PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                menu.hover(&self.globals, &mut self.text, theme, Some(ev.position));
                match menu.volume_drag(&self.globals, &mut self.text, theme, ev.position.0) {
                    Some(Press::Set(level)) => self.volume_cmd(volume::Cmd::Set(level)),
                    Some(Press::SetBrightness(level)) => {
                        self.brightness_cmd(crate::brightness::Cmd::Set(level));
                    }
                    _ => {}
                }
            }
            PointerEventKind::Leave { .. } => menu.hover(&self.globals, &mut self.text, theme, None),
            PointerEventKind::Press { button: BTN_LEFT, .. } if menu.is_wifi() => {
                match menu.wifi_press(&self.globals, &mut self.text, theme, ev.position) {
                    Some(crate::wifi_popup::Press::OpenEditor) => {
                        self.menu = None;
                        if let Some(editor) = spawn::find_own("nm-connection-editor") {
                            self.run_action(Action::Run(editor));
                        }
                    }
                    Some(crate::wifi_popup::Press::ImportVpn) => {
                        self.menu = None;
                        self.vpn_choose();
                    }
                    _ => {}
                }
            }
            PointerEventKind::Press { button: BTN_LEFT, .. } if menu.is_bluetooth() => {
                if menu.bluetooth_press(&self.globals, &mut self.text, theme, ev.position)
                    == Some(crate::bt_popup::Press::OpenSettings)
                {
                    self.menu = None;
                    if let Some(program) = spawn::find_own(BT_SETTINGS) {
                        self.run_action(Action::Run(program));
                    }
                }
            }
            PointerEventKind::Press { button: BTN_LEFT, .. } if menu.is_disks() => {
                match menu.disks_press(&self.globals, &mut self.text, theme, ev.position) {
                    Some(crate::disks_popup::Press::Close) => self.menu = None,
                    Some(crate::disks_popup::Press::WriteImage) => {
                        self.menu = None;
                        self.flash_choose();
                    }
                    None => {}
                }
            }
            PointerEventKind::Press { button: BTN_LEFT, .. } if menu.is_clip() => {
                use crate::clip_popup::Press;
                match menu.clip_press(ev.position) {
                    Some(Press::Use(i)) => {
                        self.menu = None;
                        self.clipboard.use_entry(i, &self.qh);
                    }
                    Some(Press::Remove(i)) => {
                        self.clipboard.remove(i);
                        self.clipboard_changed();
                    }
                    Some(Press::Clear) => {
                        self.menu = None;
                        self.clipboard.clear();
                        self.clipboard_changed();
                    }
                    None => {}
                }
            }
            PointerEventKind::Axis { vertical, .. } if menu.is_disks() => {
                let steps = scroll_steps(&mut self.scroll_rest, &vertical);
                if steps != 0 {
                    menu.disks(&self.globals, &mut self.text, theme, |d| (d.scroll(steps), ()));
                }
            }
            PointerEventKind::Press { button: BTN_LEFT, .. } if menu.is_notes() => {
                match menu.notes_press(&self.globals, &mut self.text, theme, ev.position) {
                    Some(crate::notes_popup::Press::Quiet(on)) => self.set_quiet(on),
                    Some(crate::notes_popup::Press::Changed) => self.refresh_panels(),
                    None => {}
                }
            }
            PointerEventKind::Axis { vertical, .. } if menu.is_notes() => {
                let steps = scroll_steps(&mut self.scroll_rest, &vertical);
                if steps != 0 {
                    menu.notes(&self.globals, &mut self.text, theme, |n| (n.scroll(steps), ()));
                }
            }
            PointerEventKind::Axis { vertical, .. } if menu.is_bluetooth() => {
                let steps = scroll_steps(&mut self.scroll_rest, &vertical);
                if steps != 0 {
                    menu.bluetooth(&self.globals, &mut self.text, theme, |b| (b.scroll(steps), ()));
                }
            }
            PointerEventKind::Axis { vertical, .. } if menu.is_wifi() => {
                let steps = scroll_steps(&mut self.scroll_rest, &vertical);
                if steps != 0 {
                    menu.wifi(&self.globals, &mut self.text, theme, |w| {
                        (w.scroll(ev.position.1, steps), ())
                    });
                }
            }
            PointerEventKind::Press { button: BTN_LEFT, .. } if menu.is_volume() => {
                match menu.volume_press(&self.globals, &mut self.text, theme, ev.position) {
                    Some(Press::ToggleMute) => self.volume_cmd(volume::Cmd::ToggleMute),
                    Some(Press::Set(level)) => self.volume_cmd(volume::Cmd::Set(level)),
                    Some(Press::SetBrightness(level)) => {
                        self.brightness_cmd(crate::brightness::Cmd::Set(level));
                    }
                    Some(Press::OpenMixer) => {
                        self.menu = None;
                        if let Some(app) = self.apps.iter().find(|a| a.id == MIXER).cloned() {
                            self.launch(&app);
                        }
                    }
                    None => {}
                }
            }
            PointerEventKind::Press { button: BTN_LEFT, .. } => {
                menu.calendar_click(&self.globals, &mut self.text, theme, ev.position);
            }
            PointerEventKind::Release { button: BTN_LEFT, .. } if menu.is_volume() => {
                menu.volume_release(&self.globals, &mut self.text, theme);
            }
            PointerEventKind::Axis { vertical, .. } if menu.is_volume() => {
                let steps = scroll_steps(&mut self.scroll_rest, &vertical);
                if steps != 0 && menu.on_brightness(ev.position.1) {
                    self.brightness_cmd(crate::brightness::Cmd::Change(-steps * BRIGHT_STEP));
                } else if steps != 0 {
                    self.volume_cmd(volume::Cmd::Change(-steps * 5));
                }
            }
            PointerEventKind::Axis { vertical, .. } if menu.is_calendar() => {
                let steps = scroll_steps(&mut self.scroll_rest, &vertical);
                if steps != 0 {
                    menu.calendar_scroll(&self.globals, &mut self.text, theme, steps);
                }
            }
            PointerEventKind::Release {
                button: BTN_LEFT | BTN_RIGHT,
                ..
            } => {
                if let Some(action) = menu.action_at(theme, ev.position) {
                    self.menu = None;
                    self.run_action(action);
                }
            }
            _ => {}
        }
    }

    fn run_action(&mut self, action: Action) {
        log::info!("menu: {action:?}");
        match action {
            Action::Settings(path, page) => {
                if let Err(e) = spawn::spawn(&self.handle, &path, &["--page", page]) {
                    log::warn!("cannot start {}: {e}", path.display());
                }
            }
            Action::MonitorWallpaper(path, name) => {
                let args = ["--page", "wallpaper", "--monitor", name.as_str()];
                if let Err(e) = spawn::spawn(&self.handle, &path, &args) {
                    log::warn!("cannot start {}: {e}", path.display());
                }
            }
            Action::Open(open) => self.open_item(&open),
            Action::EmptyTrashAsk(at) => {
                // Deleting for good: one more, explicit item.
                let Some(seat) = self.seat.clone() else {
                    return;
                };
                let entries = vec![(
                    jantar_ui::Item::action(tr::tr(self.lang, Msg::EmptyTrashConfirm)),
                    Some(Action::EmptyTrash),
                )];
                self.open_menu_on(at.output, at.at, &seat, self.last_press, entries);
            }
            Action::TrashAsk(files, at) => {
                let Some(seat) = self.seat.clone() else {
                    return;
                };
                let label = match files.as_slice() {
                    [one] => tr::tr(self.lang, Msg::MoveToTrashOne)
                        .replace("{}", &one.file_name().unwrap_or_default().to_string_lossy()),
                    many => tr::tr(self.lang, Msg::MoveToTrashMany).replace("{}", &many.len().to_string()),
                };
                let entries = vec![(jantar_ui::Item::action(label), Some(Action::Trash(files)))];
                self.open_menu_on(at.output, at.at, &seat, self.last_press, entries);
            }
            Action::Trash(files) => {
                let mut failed = Vec::new();
                for f in &files {
                    match jantar_xdg::trash::put(f) {
                        Ok(name) => log::info!("desktop: {} moved to the trash as {name}", f.display()),
                        Err(e) => failed.push(self.file_error(f, &e)),
                    }
                }
                self.desktop_error(Msg::NotTrashed, failed);
            }
            Action::Rename(index) => self.start_rename(index),
            Action::Properties(settings, file) => {
                let args = [std::ffi::OsStr::new("--file"), file.as_os_str()];
                if let Err(e) = spawn::spawn(&self.handle, &settings, &args) {
                    log::warn!("cannot start {}: {e}", settings.display());
                }
            }
            Action::NewFolder(at) => {
                let Some(dir) = self.desktop.dir().map(Path::to_path_buf) else {
                    return;
                };
                match jantar_xdg::files::new_folder(&dir, tr::tr(self.lang, Msg::NewFolder)) {
                    Ok(path) => {
                        let name = path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned();
                        log::info!("desktop: new folder {name}");
                        self.desktop.place_new(&self.config, &name, at);
                        // Show it now (not at the watcher's next event) to rename it.
                        self.desktop
                            .rescan(&self.globals, &self.qh, &mut self.text, &self.config, self.lang);
                        if let Some(index) = self.desktop.index_of(&name) {
                            self.start_rename(index);
                        }
                    }
                    Err(e) => {
                        let detail = self.file_error(&dir, &e);
                        self.desktop_error(Msg::FolderNotMade, vec![detail]);
                    }
                }
            }
            Action::EmptyTrash => match jantar_xdg::trash::empty() {
                Ok(()) => log::info!("trash emptied"),
                Err(e) => log::warn!("cannot empty the trash: {e}"),
            },
            Action::Launch(id) => {
                self.close_app_menu();
                if let Some(app) = self.apps.iter().find(|a| a.id == id).cloned() {
                    self.launch(&app);
                }
            }
            Action::EditPanel(on) => self.set_editing(on),
            Action::TileSize(index, size) => {
                let mut tiles = self.config.desktop.tiles.clone();
                if let Some(t) = tiles.get_mut(index) {
                    t.size = size;
                    self.save_tiles(&tiles);
                }
            }
            Action::TileRemove(index) => {
                let mut tiles = self.config.desktop.tiles.clone();
                if index < tiles.len() {
                    let t = tiles.remove(index);
                    // The plugin may forget the tile's data (a note's text).
                    if let Some(p) = self.shared.plugins.borrow().get(&t.plugin) {
                        p.borrow().removed(t.id.as_deref().unwrap_or_default());
                    }
                    self.save_tiles(&tiles);
                }
            }
            Action::TileAnother(index) => {
                let mut tiles = self.config.desktop.tiles.clone();
                if let Some(t) = tiles.get(index) {
                    // Beside it, a little lower: the new one is seen at once.
                    let new = jantar_config::Tile {
                        id: Some(jantar_config::new_tile_id(&tiles)),
                        x: t.x + 24,
                        y: t.y + 24,
                        ..t.clone()
                    };
                    tiles.push(new);
                    self.save_tiles(&tiles);
                }
            }
            Action::TileMenu(index, key) => {
                if let Some(t) = self.config.desktop.tiles.get(index)
                    && let Some(p) = self.shared.plugins.borrow().get(&t.plugin)
                {
                    p.borrow().menu(t.id.as_deref().unwrap_or_default(), key);
                }
            }
            Action::AddWidget(name) => {
                let mut widgets = self.config.panel.widgets.clone();
                widgets.push(name);
                self.save_widgets(&widgets);
            }
            Action::Run(program) => {
                if let Err(e) = spawn::spawn::<&str>(&self.handle, &program, &[]) {
                    log::warn!("cannot start {}: {e}", program.display());
                }
            }
            Action::Window(key, action) => self.toplevels.act(key, action, self.seat.as_ref()),
            Action::PowerProfile(profile) => match spawn::find_own("powerprofilesctl") {
                Some(ctl) => {
                    if let Err(e) = spawn::spawn(&self.handle, &ctl, &["set", profile.as_str()]) {
                        log::warn!("powerprofilesctl: {e}");
                    }
                }
                None => log::warn!("no powerprofilesctl to switch the power profile"),
            },
            Action::Tray(key, id) => {
                if let Some(t) = &self.tray {
                    t.send(tray::Cmd::Clicked(key, id));
                }
            }
            Action::Pin(id) => self.set_pinned(&id, true),
            Action::Unpin(id) => self.set_pinned(&id, false),
        }
    }
}

/// Where a program's menu opens: on a panel (output, position) or in the application menu.
enum ItemMenuOn {
    Panel(u32, (f64, f64)),
    AppMenu((f64, f64)),
}

/// A folder the user chose without pictures is worth a warning; the default one, with no
/// wallpaper set installed, only means the plain color shows.
/// One running slideshow and the timer advancing it.
struct Show {
    /// None for the common slideshow, else the monitor with its own.
    key: Option<String>,
    slideshow: Option<Slideshow>,
    timer: Option<RegistrationToken>,
}

/// " on <monitor>" for a monitor's own slideshow in the log.
fn on_monitor(key: Option<&str>) -> String {
    key.map(|k| format!(" on {k}")).unwrap_or_default()
}

fn warn_no_images(dir: &Path, chosen: bool) {
    let kinds = jantar_config::IMAGE_EXTENSIONS.join(", ");
    if chosen {
        log::warn!("slideshow: no images ({kinds}) in {}", dir.display());
    } else {
        log::info!(
            "slideshow: no wallpapers installed and none in {}: the plain color shows",
            dir.display()
        );
    }
}

/// The screen edge nearest to `p` on an output of size `out`.
fn nearest_edge(p: (f64, f64), out: (u32, u32)) -> Edge {
    let (w, h) = (f64::from(out.0), f64::from(out.1));
    [
        (h - p.1, Edge::Bottom),
        (p.1, Edge::Top),
        (p.0, Edge::Left),
        (w - p.0, Edge::Right),
    ]
    .into_iter()
    .min_by(|a, b| a.0.total_cmp(&b.0))
    .map_or(Edge::Bottom, |(_, e)| e)
}

/// Logical size of an output; falls back to the current mode divided by the scale.
/// An output's scale in 120ths, from its mode and logical size (so a fractional scale is
/// exact); None when either is unknown.
fn output_scale120(info: &OutputInfo) -> Option<u32> {
    use smithay_client_toolkit::reexports::client::protocol::wl_output::Transform;
    let (lw, lh) = info.logical_size.filter(|&(w, h)| w > 0 && h > 0)?;
    let mode = info.modes.iter().find(|m| m.current)?;
    let (mut mw, mut mh) = mode.dimensions;
    if matches!(
        info.transform,
        Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270
    ) {
        std::mem::swap(&mut mw, &mut mh);
    }
    let by = |m: i32, l: i32| f64::from(m) * 120.0 / f64::from(l);
    // Width and height agree within rounding of the logical size.
    let (a, b) = (by(mw, lw), by(mh, lh));
    ((a - b).abs() < 3.0).then(|| (((a + b) / 2.0).round() as u32).max(120))
}

fn output_size(info: &OutputInfo) -> (u32, u32) {
    if let Some((w, h)) = info.logical_size {
        return (w.max(0) as u32, h.max(0) as u32);
    }
    let scale = info.scale_factor.max(1);
    info.modes.iter().find(|m| m.current).map_or((0, 0), |m| {
        ((m.dimensions.0 / scale) as u32, (m.dimensions.1 / scale) as u32)
    })
}

impl CompositorHandler for Shell {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &WlSurface,
        factor: i32,
    ) {
        let mut env = Env {
            globals: &self.globals,
            text: &mut self.text,
            config: &self.config,
        };
        let mut wallpaper_changed = false;
        for entry in self.outputs.values_mut() {
            if entry.wallpaper.layer.wl_surface() == surface {
                wallpaper_changed |= entry.wallpaper.set_scale(factor);
            }
            if let Some(panel) = entry.panel.as_mut().filter(|p| p.layer.wl_surface() == surface) {
                panel.set_scale(&mut env, factor);
            }
        }
        if let Some(select) = self.select.as_mut() {
            select.integer_scale(surface, factor);
            self.redraw_select();
        }
        if wallpaper_changed {
            self.update_wallpapers();
            self.sync_desktop();
        }
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: smithay_client_toolkit::reexports::client::protocol::wl_output::Transform,
    ) {
    }
    fn frame(&mut self, _: &Connection, qh: &QueueHandle<Self>, surface: &WlSurface, _: u32) {
        for entry in self.outputs.values_mut() {
            if entry.wallpaper.on_frame(qh, surface) {
                return;
            }
        }
    }
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlSurface, _: &WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlSurface, _: &WlOutput) {}
}

impl OutputHandler for Shell {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(&mut self, _: &Connection, qh: &QueueHandle<Self>, output: WlOutput) {
        if self.select.is_some() {
            self.end_select(crate::screenshot::Outcome::Cancel);
        }
        self.cancel_grab();
        self.add_output(qh, output);
        // A monitor plugged in (or back on): put it where it was saved.
        crate::displays::restore(&self.config);
        self.update_night();
    }

    fn update_output(&mut self, _: &Connection, qh: &QueueHandle<Self>, output: WlOutput) {
        let Some(info) = self.output_state.info(&output) else {
            return;
        };
        log::debug!("output changed: {}", describe(&info));
        let rect = info.logical_size.map(|(w, h)| {
            let pos = info.logical_position.unwrap_or((0, 0));
            crate::screenshot::Rect::new(pos.0, pos.1, w.max(1) as u32, h.max(1) as u32)
        });
        // The pictures being taken would no longer match the screens.
        if let Some((_, monitors)) = &self.grabbing
            && monitors.iter().any(|m| m.0 == output && Some(m.1) != rect)
        {
            self.cancel_grab();
        }
        // The frozen pictures no longer match the screens.
        if let Some(select) = &self.select
            && let Some(rect) = rect
            && select.output_changed(&output, rect)
        {
            self.end_select(crate::screenshot::Outcome::Cancel);
        }
        if let Some(panel) = self.outputs.get_mut(&info.id).and_then(|e| e.panel.as_mut()) {
            panel.set_geometry(panel::geometry(&self.config.panel, output_size(&info)));
        }
        // A position change may make another output the primary one.
        self.sync_panels(qh);
    }

    fn output_destroyed(&mut self, _: &Connection, qh: &QueueHandle<Self>, output: WlOutput) {
        let id = output.id().protocol_id();
        let info = self.output_state.info(&output);
        // A menu on that output goes before its parent surface (the wallpaper).
        if let Some(info) = &info {
            self.close_menus_on(info.id);
        }
        // Notifications on it move to the (new) main monitor.
        if self.bubbles.is_on(&output) {
            self.bubbles.closed();
        }
        if self.osd.is_on(&output) {
            self.osd.closed();
        }
        self.screensaver.output_gone(&output);
        if self.select.is_some() {
            self.end_select(crate::screenshot::Outcome::Cancel);
        }
        self.cancel_grab();
        let removed = info.and_then(|info| self.outputs.remove(&info.id));
        match removed {
            Some(entry) => log::info!("output removed: {}", entry.name),
            None => log::debug!("unknown output removed (wl_output {id})"),
        }
        self.update_night();
        // The panel may have to move to another (new primary) output.
        self.sync_panels(qh);
        self.reshow_notes();
        // The others may have been waiting for its image to start a crossfade.
        self.maybe_start_crossfade();
        // The remaining monitors may have been shifted by the compositor.
        crate::displays::restore(&self.config);
    }
}

impl LayerShellHandler for Shell {
    fn closed(&mut self, _: &Connection, qh: &QueueHandle<Self>, layer: &LayerSurface) {
        // Usually the output is going away (output_destroyed then drops the entry). If the
        // output is still there, recreate the surface so the desktop does not stay empty.
        let surface = layer.wl_surface();
        if self.runner.as_ref().is_some_and(|r| r.surface() == surface) {
            self.runner = None;
            return;
        }
        if self.osd.owns(surface) {
            self.osd.closed();
            return;
        }
        if self.screensaver.owns(surface) {
            self.screensaver.closed(surface);
            return;
        }
        if self.select.as_ref().is_some_and(|s| s.owns(surface)) {
            self.end_select(crate::screenshot::Outcome::Cancel);
            return;
        }
        if self.bubbles.owns(surface) {
            log::debug!("notifications closed by the compositor, shown again");
            self.bubbles.closed();
            self.reshow_notes();
            return;
        }
        let color = self.config.wallpaper.color;
        // Menus go before their parent surface.
        let owner = self
            .outputs
            .iter()
            .find(|(_, e)| {
                e.wallpaper.layer.wl_surface() == surface
                    || e.panel.as_ref().is_some_and(|p| p.layer.wl_surface() == surface)
            })
            .map(|(&id, _)| id);
        if let Some(id) = owner {
            self.close_menus_on(id);
        }
        for entry in self.outputs.values_mut() {
            if entry.wallpaper.layer.wl_surface() == surface
                && let Some(info) = self.output_state.info(&entry.output)
            {
                log::info!("wallpaper on {} closed by the compositor, recreating", entry.name);
                // Its popup goes with it.
                self.menu = None;
                entry.wallpaper = Wallpaper::new(&self.globals, qh, &entry.output, color, info.scale_factor);
            }
            if entry
                .panel
                .as_ref()
                .is_some_and(|p| p.layer.wl_surface() == surface)
            {
                log::info!("panel on {} closed by the compositor", entry.name);
                entry.panel = None;
            }
        }
        self.sync_panels(qh);
    }

    fn configure(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        layer: &LayerSurface,
        cfg: LayerSurfaceConfigure,
        _: u32,
    ) {
        let mut env = Env {
            globals: &self.globals,
            text: &mut self.text,
            config: &self.config,
        };
        let surface = layer.wl_surface();
        if self.bubbles.owns(surface) {
            self.bubbles.configure(env.text, &self.config.theme, cfg.new_size);
            return;
        }
        if self.osd.owns(surface) {
            self.osd.configure(env.text, &self.config.theme);
            return;
        }
        if self.screensaver.owns(surface) {
            with_saver_look!(self, |look| self.screensaver.configure(
                &self.globals,
                qh,
                surface,
                cfg.new_size,
                look,
                &mut self.text
            ));
            return;
        }
        if let Some(select) = self.select.as_mut().filter(|s| s.owns(surface)) {
            select.configure(&self.globals, env.text, &self.config.theme, surface, cfg.new_size);
            return;
        }
        if let Some(runner) = self.runner.as_mut().filter(|r| r.surface() == surface) {
            let icons = self.desktop.icons_mut();
            runner.configure(
                &self.globals,
                &mut self.text,
                &self.config.theme,
                icons,
                cfg.new_size,
            );
            return;
        }
        for entry in self.outputs.values_mut() {
            if entry.wallpaper.layer.wl_surface() == surface {
                if entry.wallpaper.configure(env.globals, qh, cfg.new_size) {
                    self.update_wallpapers();
                }
                return;
            }
            if let Some(panel) = entry.panel.as_mut().filter(|p| p.layer.wl_surface() == surface) {
                panel.configure(&mut env, cfg.new_size);
                if panel.fading() {
                    self.arm_timer();
                }
                return;
            }
        }
    }
}

impl SeatHandler for Shell {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: WlSeat, cap: Capability) {
        self.idle.arm(
            &self.config.power,
            self.config.screensaver.after.get(),
            Some(&seat),
            qh,
        );
        if cap == Capability::Keyboard && self.keyboard.is_none() {
            // Only the application menu takes the keyboard (while open, through its grab).
            match self.seat_state.get_keyboard(qh, &seat, None) {
                Ok(k) => {
                    log::debug!("keyboard available");
                    self.keyboard = Some(k);
                }
                Err(e) => log::warn!("cannot get keyboard: {e}"),
            }
        }
        if cap == Capability::Pointer {
            self.dnd.add_seat(qh, &seat);
        }
        self.clipboard.attach(&seat, qh);
        if cap == Capability::Pointer && self.pointer.is_none() {
            match self.seat_state.get_pointer(qh, &seat) {
                Ok(p) => {
                    log::debug!("pointer available");
                    self.cursor = self
                        .globals
                        .cursor_shape
                        .as_ref()
                        .map(|m| m.get_shape_device(&p, qh));
                    self.pointer = Some(p);
                    self.seat = Some(seat);
                }
                Err(e) => log::warn!("cannot get pointer: {e}"),
            }
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat, cap: Capability) {
        if cap == Capability::Keyboard
            && let Some(k) = self.keyboard.take()
        {
            log::debug!("keyboard gone");
            self.stop_repeat();
            k.release();
        }
        if cap == Capability::Pointer
            && let Some(p) = self.pointer.take()
        {
            if let Some(c) = self.cursor.take() {
                c.destroy();
            }
            self.menu = None;
            p.release();
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {
        self.idle.disarm();
    }
}

/// Keys worth repeating in the menu: text, deleting and moving (not Enter or Esc).
fn repeats(ev: &KeyEvent) -> bool {
    matches!(
        ev.keysym,
        Keysym::BackSpace
            | Keysym::Delete
            | Keysym::Up
            | Keysym::Down
            | Keysym::Left
            | Keysym::Right
            | Keysym::Page_Up
            | Keysym::Page_Down
    ) || ev
        .utf8
        .as_deref()
        .is_some_and(|t| !t.is_empty() && t.chars().all(|c| !c.is_control()))
}

impl Shell {
    fn stop_repeat(&mut self) {
        if let Some((_, token)) = self.repeat.take() {
            self.handle.remove(token);
        }
    }

    /// A key pressed (or repeated) while one of our surfaces has the keyboard.
    fn key(&mut self, ev: KeyEvent) {
        if self.screensaver.editing() {
            if matches!(ev.keysym, Keysym::Escape | Keysym::Return | Keysym::KP_Enter) {
                self.hide_screensaver();
            }
            return;
        }
        if self.screensaver.is_shown() {
            // The key only wakes the computer (it reaches no window).
            if self.screensaver.settled() {
                self.hide_screensaver();
            }
            return;
        }
        if let Some(select) = self.select.as_mut() {
            match select.key(&ev, self.mods) {
                Some(outcome) => self.end_select(outcome),
                None => self.redraw_select(),
            }
            return;
        }
        if let Some(runner) = self.runner.as_mut() {
            let icons = self.desktop.icons_mut();
            let mods = self.mods;
            if let Some(e) = runner.key(
                &self.globals,
                &mut self.text,
                &self.config.theme,
                icons,
                &ev,
                mods,
            ) {
                self.runner_event(e);
            }
            return;
        }
        if self.tiles.editing() {
            self.tile_key(&ev);
            return;
        }
        if self.desktop.editing() {
            self.desktop_key(&ev);
            return;
        }
        if let Some(menu) = self.menu.as_mut().filter(|m| m.is_wifi()) {
            let press = menu
                .wifi(&self.globals, &mut self.text, &self.config.theme, |w| {
                    let press = w.key(&ev);
                    (press == Some(crate::wifi_popup::Press::Redraw), press)
                })
                .flatten();
            if press == Some(crate::wifi_popup::Press::Close) {
                self.menu = None;
            }
            return;
        }
        let Some(menu) = self.app_menu.as_mut() else {
            if ev.keysym == Keysym::Escape {
                self.set_editing(false);
            }
            return;
        };
        let icons = self.desktop.icons_mut();
        let before = menu.spoken();
        if let Some(e) = menu.key(&self.globals, &mut self.text, &self.config.theme, icons, &ev) {
            self.app_menu_event(e);
        } else if let Some(words) = self.app_menu.as_ref().map(AppMenu::spoken)
            && words != before
        {
            self.say(crate::speech::Kind::Now, &words);
        }
    }
}

/// GTK 3's theme that goes with a color scheme.
fn toolkit_theme(scheme: jantar_config::Scheme) -> &'static str {
    match scheme {
        jantar_config::Scheme::Contrast => "HighContrastInverse",
        s if s.is_light() => "Adwaita",
        _ => "Adwaita-dark",
    }
}

impl KeyboardHandler for Shell {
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
        log::debug!("keyboard focus in");
    }
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlKeyboard, surface: &WlSurface, _: u32) {
        log::debug!("keyboard focus out");
        // The run dialog goes away with its keyboard (e.g. the screen locks).
        if self.runner.as_ref().is_some_and(|r| r.surface() == surface) {
            self.close_runner();
        }
        self.stop_repeat();
        // Only the wallpaper with the edit losing the keyboard ends it: the menu that
        // started the edit loses it too as it closes, just after the edit began.
        if self.is_wallpaper_of(self.desktop.edit_output(), surface) {
            self.cancel_desktop_edit();
        }
        if self.is_wallpaper_of(self.tiles.edit_output(), surface) {
            self.end_tile_edit();
        }
    }
    fn press_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlKeyboard, _: u32, ev: KeyEvent) {
        self.stop_repeat();
        if repeats(&ev)
            && let Some((delay, gap)) = self.repeat_info
        {
            let code = ev.raw_code;
            let held = ev.clone();
            let token =
                self.handle
                    .insert_source(Timer::from_duration(delay), move |_, _, shell: &mut Shell| {
                        shell.key(held.clone());
                        TimeoutAction::ToDuration(gap)
                    });
            match token {
                Ok(t) => self.repeat = Some((code, t)),
                Err(e) => log::debug!("no key repeat: {e}"),
            }
        }
        self.key(ev);
    }
    fn repeat_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlKeyboard, _: u32, _: KeyEvent) {}
    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlKeyboard, _: u32, ev: KeyEvent) {
        if self.repeat.is_some_and(|(code, _)| code == ev.raw_code) {
            self.stop_repeat();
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
                Duration::from_millis(delay.into()),
                Duration::from_micros(1_000_000 / u64::from(rate.get())),
            )),
            RepeatInfo::Disable => None,
        };
    }
    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        mods: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        self.mods = mods;
    }
}

impl PointerHandler for Shell {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        pointer: &WlPointer,
        events: &[PointerEvent],
    ) {
        for ev in events {
            log::trace!("pointer {:?} at {:?}", ev.kind, ev.position);
            // Without this the cursor keeps whatever shape it had (e.g. a resize arrow).
            if let PointerEventKind::Enter { serial } = ev.kind
                && let Some(cursor) = &self.cursor
                && (!self.screensaver.owns(&ev.surface) || self.screensaver.editing())
            {
                let shape = if self.select.as_ref().is_some_and(|s| s.owns(&ev.surface)) {
                    Shape::Crosshair
                } else {
                    Shape::Default
                };
                cursor.set_shape(serial, shape);
            }
            if self.screensaver.editing() && self.screensaver.owns(&ev.surface) {
                match self.screensaver.pointer(ev) {
                    Some(crate::screensaver::Event::End) => self.hide_screensaver(),
                    Some(crate::screensaver::Event::Moved { index, at }) => self.save_saver_panel(index, at),
                    None => {}
                }
                continue;
            }
            if self.screensaver.owns(&ev.surface) {
                match ev.kind {
                    // No pointer over the picture.
                    PointerEventKind::Enter { serial } => pointer.set_cursor(serial, None, 0, 0),
                    PointerEventKind::Leave { .. } => {}
                    _ if self.screensaver.settled() => self.hide_screensaver(),
                    _ => {}
                }
                continue;
            }
            if let Some(select) = self.select.as_mut().filter(|s| s.owns(&ev.surface)) {
                match select.pointer(ev, self.mods) {
                    Some(outcome) => self.end_select(outcome),
                    None => self.redraw_select(),
                }
                continue;
            }
            // Every press, menus included: a menu opened from a menu item grabs with it.
            if let PointerEventKind::Press { serial, .. } = ev.kind {
                self.last_press = serial;
                if !self.desktop.is_edited(&ev.surface) {
                    self.cancel_desktop_edit();
                }
                if !self.tiles.is_edited(&ev.surface) {
                    self.end_tile_edit();
                }
            }
            if let Some(runner) = self.runner.as_mut() {
                if runner.surface() == &ev.surface {
                    if let PointerEventKind::Press { button: BTN_LEFT, .. } = ev.kind
                        && let Some(e) = runner.press(ev.position)
                    {
                        self.runner_event(e);
                    }
                    continue;
                }
                // A click on the desktop or the panel closes it.
                if matches!(ev.kind, PointerEventKind::Press { .. }) {
                    self.close_runner();
                }
            }
            if self.menu.as_ref().is_some_and(|m| m.surface() == &ev.surface) {
                self.menu_pointer(ev);
                continue;
            }
            if self.bubbles.owns(&ev.surface) {
                self.bubbles_pointer(ev);
                continue;
            }
            if self.app_menu.as_ref().is_some_and(|m| m.surface() == &ev.surface) {
                self.app_menu_pointer(ev);
                continue;
            }
            // The wheel over the wallpaper or its icons switches desktops (labwc does that
            // on its own background, which ours covers).
            if let PointerEventKind::Axis { vertical, .. } = ev.kind
                && (self.desktop.owns(&ev.surface)
                    || self.desktop.is_host(&ev.surface)
                    || self.tiles.owns(&ev.surface))
            {
                let steps = scroll_steps(&mut self.scroll_rest, &vertical);
                if steps != 0 && self.config.desktops.wheel {
                    self.workspaces
                        .step(steps.signum(), self.config.desktops.wheel_wrap);
                }
                continue;
            }
            if self.tiles.owns(&ev.surface) {
                if matches!(ev.kind, PointerEventKind::Press { .. }) {
                    self.close_app_menu_outside();
                    if self.menu.take().is_some() {
                        log::debug!("menu closed (click outside)");
                    }
                }
                match self.tiles.pointer(ev) {
                    Some(tiles::Event::Click {
                        index,
                        plugin,
                        id,
                        button,
                    }) => self.tile_click(index, &plugin, &id, button),
                    Some(tiles::Event::Menu { index, at, serial }) => self.open_tile_menu(index, at, serial),
                    Some(tiles::Event::Moved { index, output, pos }) => {
                        let mut tiles = self.config.desktop.tiles.clone();
                        if let Some(t) = tiles.get_mut(index) {
                            (t.x, t.y) = pos;
                            t.output = output;
                            self.save_tiles(&tiles);
                        }
                    }
                    None => {}
                }
                continue;
            }
            if self.desktop.owns(&ev.surface) {
                if matches!(ev.kind, PointerEventKind::Press { .. }) {
                    self.close_app_menu_outside();
                    if self.menu.take().is_some() {
                        log::debug!("menu closed (click outside)");
                    }
                }
                let qh = self.qh.clone();
                match self
                    .desktop
                    .pointer(&self.globals, &qh, &mut self.text, &self.config, ev)
                {
                    Some(desktop::Event::Open(open)) => self.open_item(&open),
                    Some(desktop::Event::Menu { index, at, serial }) => {
                        self.open_icon_menu(index, at, serial)
                    }
                    Some(desktop::Event::Drop { target, files, at }) => self.drop_on_icon(target, files, at),
                    Some(desktop::Event::DragOut {
                        surface,
                        serial,
                        files,
                    }) => self.dnd_start(&self.qh.clone(), &surface, serial, files),
                    None => {}
                }
                continue;
            }
            if let Some(id) = self.panel_of(&ev.surface) {
                // A click on the clock while its calendar is open only closes it.
                let mut closed = None;
                if matches!(ev.kind, PointerEventKind::Press { .. }) {
                    self.close_app_menu_outside();
                }
                if matches!(ev.kind, PointerEventKind::Press { .. })
                    && let Some(menu) = self.menu.take()
                {
                    closed = menu.opener.map(|o| (menu.output, o));
                    log::debug!("menu closed (click outside)");
                }
                let mut env = Env {
                    globals: &self.globals,
                    text: &mut self.text,
                    config: &self.config,
                };
                let panel = self.outputs.get_mut(&id).and_then(|e| e.panel.as_mut());
                let fading = panel.as_ref().is_some_and(|p| p.fading());
                let request = panel.and_then(|p| p.pointer(&mut env, &ev.kind, ev.position));
                // Autohide: entering or leaving starts a fade or its delay.
                if matches!(
                    ev.kind,
                    PointerEventKind::Enter { .. } | PointerEventKind::Leave { .. }
                ) && !fading
                    && self
                        .outputs
                        .get(&id)
                        .and_then(|e| e.panel.as_ref())
                        .is_some_and(|p| p.fading())
                {
                    self.arm_timer();
                }
                match request {
                    Some(panel::PanelOut::Widget(r))
                        if !closed.is_some_and(|c| Some(c) == opener_of(id, &r.request)) =>
                    {
                        self.panel_request(id, r)
                    }
                    Some(panel::PanelOut::Edit(e)) => self.panel_edit(id, e),
                    _ => {}
                }
                continue;
            }
            // Between the icons: a click deselects them, a drag selects with a rectangle.
            if self.desktop.is_host(&ev.surface) {
                self.desktop
                    .wallpaper_pointer(&self.globals, &self.qh, &mut self.text, &self.config, ev);
            }
            if let PointerEventKind::Press { button, serial, .. } = ev.kind {
                if button == BTN_LEFT && !self.desktop.is_host(&ev.surface) {
                    self.desktop
                        .select(&self.globals, &mut self.text, &self.config, None);
                }
                // A click anywhere else on our surfaces closes the menus (clicks into other
                // clients are handled by the compositor through the grab).
                self.close_app_menu_outside();
                if self.menu.take().is_some() {
                    log::debug!("menu closed (click outside)");
                }
                if button == BTN_RIGHT {
                    self.open_desktop_menu(&ev.surface, ev.position, serial);
                }
            }
        }
    }
}

/// The panel popup a request opens (on output `id`): a click on the widget whose popup
/// is open only closes it.
fn opener_of(id: u32, request: &jantar_ui::Request) -> Option<(u32, Opener)> {
    match request {
        jantar_ui::Request::Calendar => Some((id, Opener::Calendar)),
        jantar_ui::Request::Volume => Some((id, Opener::Volume)),
        jantar_ui::Request::Bluetooth => Some((id, Opener::Bluetooth)),
        jantar_ui::Request::Disks => Some((id, Opener::Disks)),
        jantar_ui::Request::Clipboard => Some((id, Opener::Clipboard)),
        jantar_ui::Request::Notifications => Some((id, Opener::Notifications)),
        jantar_ui::Request::NetworkMenu { .. } | jantar_ui::Request::Wifi { .. } => {
            Some((id, Opener::Network))
        }
        jantar_ui::Request::BatteryMenu { .. } => Some((id, Opener::Battery)),
        jantar_ui::Request::ClockMenu { .. } => Some((id, Opener::Clock)),
        _ => None,
    }
}

/// Whole wheel steps in `axis`; what is left counts towards the next event
/// (high-resolution wheels send parts of a step, touchpads a few px).
pub fn scroll_steps(rest: &mut (i32, f64), axis: &smithay_client_toolkit::seat::pointer::AxisScroll) -> i32 {
    const PX_PER_STEP: f64 = 30.0;
    if axis.value120 != 0 {
        rest.0 += axis.value120;
        let s = rest.0 / 120;
        rest.0 -= s * 120;
        s
    } else if axis.discrete != 0 {
        axis.discrete
    } else {
        rest.1 += axis.absolute;
        let s = (rest.1 / PX_PER_STEP).trunc();
        rest.1 -= s * PX_PER_STEP;
        s as i32
    }
}

impl PopupHandler for Shell {
    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, popup: &Popup, cfg: PopupConfigure) {
        if let Some(menu) = self.app_menu.as_mut().filter(|m| m.is(popup)) {
            let icons = self.desktop.icons_mut();
            menu.configure(
                &self.globals,
                &mut self.text,
                &self.config.theme,
                icons,
                (cfg.width, cfg.height),
            );
            return;
        }
        if let Some(menu) = self.menu.as_mut().filter(|m| m.is(popup)) {
            if let Some(header) = menu.calendar_header(&self.config.theme) {
                // Where the compositor put it, relative to the panel (for the tests).
                let panel = self.outputs.get(&menu.output).and_then(|e| e.panel.as_ref());
                log::debug!(
                    "calendar placed at {} {} {} {} on a panel {:?}, header at {header}",
                    cfg.position.0,
                    cfg.position.1,
                    cfg.width,
                    cfg.height,
                    panel.map(|p| p.logical_size()),
                );
            } else if menu.is_volume()
                || menu.is_wifi()
                || menu.is_bluetooth()
                || menu.is_notes()
                || menu.is_disks()
                || menu.is_clip()
            {
                let panel = self.outputs.get(&menu.output).and_then(|e| e.panel.as_ref());
                log::debug!(
                    "{} popup placed at {} {} {} {} on a panel {:?}",
                    if menu.is_wifi() {
                        "wifi"
                    } else if menu.is_bluetooth() {
                        "bluetooth"
                    } else if menu.is_notes() {
                        "notifications"
                    } else if menu.is_disks() {
                        "disks"
                    } else if menu.is_clip() {
                        "clipboard"
                    } else {
                        "volume"
                    },
                    cfg.position.0,
                    cfg.position.1,
                    cfg.width,
                    cfg.height,
                    panel.map(|p| p.logical_size()),
                );
            }
            menu.configure(
                &self.globals,
                &mut self.text,
                &self.config.theme,
                (cfg.width, cfg.height),
            );
        }
    }

    fn done(&mut self, _: &Connection, _: &QueueHandle<Self>, popup: &Popup) {
        if self.app_menu.as_ref().is_some_and(|m| m.is(popup)) {
            log::debug!("application menu closed by the compositor");
            self.close_app_menu();
            self.app_menu_closed = Some(Instant::now());
            return;
        }
        if self.menu.as_ref().is_some_and(|m| m.is(popup)) {
            log::debug!("menu closed by the compositor");
            self.menu = None;
        }
    }
}

impl ShmHandler for Shell {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.globals.shm
    }
}

delegate_registry!(Shell);

impl ProvidesRegistryState for Shell {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

smithay_client_toolkit::delegate_dispatch2!(Shell);

/// An output for matching saved monitor entries (no serial number in `wl_output`).
fn output_seen(i: &OutputInfo) -> Seen<'_> {
    Seen {
        name: i.name.as_deref().unwrap_or_default(),
        make: &i.make,
        model: &i.model,
        serial: None,
        description: i.description.as_deref().unwrap_or_default(),
    }
}

/// amber (`jantar-amber`), when it is installed and the default for `mime` is amber or
/// nothing: a file manager the user picked in their `mimeapps.list` wins.
fn amber_for(mime: &str) -> Option<PathBuf> {
    let amber = spawn::find_own("jantar-amber")?;
    let dirs = jantar_xdg::apps::dirs();
    let installed = |id: &str| dirs.iter().any(|d| d.join(id).is_file());
    match jantar_xdg::defaults::default_for(mime, installed) {
        Some(id) if id != "jantar-amber.desktop" => None,
        _ => Some(amber),
    }
}
