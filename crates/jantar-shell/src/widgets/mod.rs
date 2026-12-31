//! Built-in panel widgets and the registry that creates them from `panel.widgets`.

mod basic;
mod battery;
pub(crate) mod bluetooth;
pub(crate) mod chart;
mod clipboard;
mod clock;
mod desktops;
pub(crate) mod disks;
pub(crate) mod network;
mod notifications;
mod pinned;
mod plugin;
mod screen_keyboard;
mod tasklist;
mod tray;
pub(crate) mod volume;

pub use basic::{launcher_overhang, paint, style};
pub use battery::Bat;
pub use bluetooth::Bt;
pub use desktops::{DeskState, Desks};
pub use network::Net;
pub use plugin::IconTheme;

pub use pinned::PinnedApp;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use jantar_config::Config;
use jantar_ui::Widget;

/// A window as the panel shows it (the window list and the pinned icons' dots).
#[derive(Debug, Clone, PartialEq)]
pub struct Task {
    pub key: u64,
    pub title: String,
    /// Desktop file ID of its program, when found.
    pub app: Option<String>,
    pub icon: Option<PathBuf>,
    /// First letter of the program or title, shown without an icon.
    pub letter: String,
    pub activated: bool,
    pub minimized: bool,
    pub outputs: Vec<u32>,
    /// On the current virtual desktop (or its desktop is not known).
    pub on_current_desktop: bool,
}

/// The windows, shared by the shell (which updates them) and the widgets.
pub type Tasks = Rc<RefCell<Vec<Task>>>;

/// State the shell keeps up to date for the widgets.
#[derive(Default, Clone)]
pub struct Shared {
    pub tasks: Tasks,
    /// The virtual desktops.
    pub desks: Desks,
    pub net: Net,
    pub battery: Bat,
    pub bluetooth: Bt,
    /// The removable disks (UDisks2's file systems).
    pub disks: disks::List,
    /// The notification history and "do not disturb".
    pub notes: crate::notes_popup::Log,
    pub volume: volume::Vol,
    pub tray: tray::Items,
    pub plugins: Rc<RefCell<crate::plugins::Host>>,
    /// The icon theme for plugins' icons, read when one shows an icon.
    pub icons: plugin::IconTheme,
}

/// Create the widgets listed in `panel.widgets`, in order. Unknown names were already
/// reported as config warnings; names planned for later stages are skipped quietly.
/// `pinned` are the pinned programs that are installed, in the configured order; `tasks`
/// `shared` the windows and the network; `output` the panel's output (registry name).
pub fn build(
    config: &Config,
    lang: jantar_config::Lang,
    pinned: &[PinnedApp],
    shared: &Shared,
    output: u32,
) -> Vec<Box<dyn Widget>> {
    let tasks = &shared.tasks;
    // Load, reload or drop the plugins the list names (no-op when nothing changed).
    let _ = shared.plugins.borrow_mut().sync(config, lang);
    let mut out: Vec<Box<dyn Widget>> = Vec::new();
    for name in &config.panel.widgets {
        match name.as_str() {
            "spacer" => out.push(Box::new(basic::Spacer)),
            "launcher" => out.push(Box::new(basic::Launcher::new(&config.panel.widget.launcher))),
            "clock" => out.push(Box::new(clock::Clock::new(&config.panel.widget.clock))),
            "pinned" => out.push(Box::new(pinned::Pinned::new(pinned.to_vec(), tasks.clone()))),
            "tasklist" => out.push(Box::new(tasklist::Tasklist::new(
                tasks.clone(),
                config.panel.widget.tasklist.clone(),
                output,
                config.panel.widget.pinned.apps.clone(),
            ))),
            "network" => out.push(Box::new(network::Network::new(shared.net.clone()))),
            "battery" => out.push(Box::new(battery::Battery::new(
                shared.battery.clone(),
                config.panel.widget.battery.clone(),
            ))),
            "tray" => out.push(Box::new(tray::Tray::new(
                shared.tray.clone(),
                shared.icons.clone(),
            ))),
            "volume" => out.push(Box::new(volume::Volume::new(shared.volume.clone()))),
            "bluetooth" => out.push(Box::new(bluetooth::Bluetooth::new(shared.bluetooth.clone()))),
            "disks" => out.push(Box::new(disks::Disks::new(shared.disks.clone()))),
            "clipboard" => out.push(Box::<clipboard::Clipboard>::default()),
            "screen-keyboard" => out.push(Box::<screen_keyboard::ScreenKeyboard>::default()),
            "notifications" => out.push(Box::new(notifications::Bell::new(shared.notes.clone()))),
            "desktops" => out.push(Box::new(desktops::Desktops::new(shared.desks.clone()))),
            // Kept as an empty place, so the widgets stay at their indices in the list
            // (the edit mode moves and removes them by index).
            name => match shared.plugins.borrow().get(name) {
                Some(p) => out.push(Box::new(plugin::PluginWidget::new(p, shared.icons.clone()))),
                None => out.push(Box::new(basic::Unknown)),
            },
        }
    }
    out
}
