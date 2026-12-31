//! Context menus: an xdg_popup on one of our layer surfaces that draws a `jantar_ui::Menu`
//! (or the clock's calendar, which is placed and closed the same way).
//!
//! The popup grabs the pointer, so the compositor closes it (popup_done) on a click into
//! another client; clicks on our own surfaces are handled by the shell.

use jantar_config::{Edge, Theme};
use jantar_ui::{Item, Menu, Text};
use smithay_client_toolkit::{
    reexports::{
        client::{
            QueueHandle,
            protocol::{wl_seat::WlSeat, wl_shm::Format, wl_surface::WlSurface},
        },
        protocols::{
            wp::fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1,
            xdg::shell::client::xdg_positioner::{Anchor, ConstraintAdjustment, Gravity},
        },
    },
    shell::{
        wlr_layer::LayerSurface,
        xdg::{XdgPositioner, popup::Popup},
    },
    shm::slot::SlotPool,
};
use tiny_skia::Pixmap;

use crate::bt_popup::{self, BtPopup};
use crate::calendar::Calendar;
use crate::clip_popup::{self, ClipPopup};
use crate::disks_popup::{self, DisksPopup};
use crate::notes_popup::{self, NotesPopup};
use crate::render::{self};
use crate::scale::SurfaceScale;
use crate::shell::{Globals, Shell};
use crate::volume::VolState;
use crate::volume_popup::{Press, VolumePopup};
use crate::wifi::WifiState;
use crate::wifi_popup::{self, WifiPopup};

/// What a menu item does.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Start the settings program found when the menu opened, on this page.
    Settings(std::path::PathBuf, &'static str),
    /// The wallpaper page, with this monitor's own picture chosen.
    MonitorWallpaper(std::path::PathBuf, String),
    /// Open a desktop item.
    Open(crate::desktop::Open),
    /// Ask before emptying the trash (a second menu at this place).
    EmptyTrashAsk(crate::desktop::Spot),
    EmptyTrash,
    /// Ask before moving these desktop files to the trash (a second menu at this place).
    TrashAsk(Vec<std::path::PathBuf>, crate::desktop::Spot),
    Trash(Vec<std::path::PathBuf>),
    /// Rename desktop icon .0 in place.
    Rename(usize),
    /// A file's properties window (jantar-settings --file), where the program that opens
    /// its type can be changed.
    Properties(std::path::PathBuf, std::path::PathBuf),
    /// A new folder on the desktop, at this place on the wallpaper.
    NewFolder(crate::desktop::Spot),
    /// Start the application with this desktop file ID.
    Launch(String),
    /// Add it to / remove it from `[panel.widget.pinned] apps`.
    Pin(String),
    Unpin(String),
    /// The panel's edit mode on or off.
    EditPanel(bool),
    /// Desktop tile .0 gets this size.
    TileSize(usize, jantar_config::TileSize),
    /// Take desktop tile .0 away.
    TileRemove(usize),
    /// One more tile of the plugin of tile `usize` (a plugin with `multiple`).
    TileAnother(usize),
    /// Entry (key) of the plugin's own menu for tile `usize`.
    TileMenu(usize, String),
    /// Append a built-in widget to the panel.
    AddWidget(String),
    /// Start a program (no arguments).
    Run(std::path::PathBuf),
    /// Switch the power profile (power-profiles-daemon).
    PowerProfile(String),
    /// A row of a tray item's menu: the item's key and the row's id.
    Tray(String, i32),
    /// Do something with another program's window (the window list).
    Window(u64, crate::toplevels::Action),
}

/// The surface a menu belongs to.
#[derive(Clone, Copy)]
pub enum Parent<'a> {
    /// A wallpaper or a panel.
    Layer(&'a LayerSurface),
    /// Another popup (the application menu).
    Popup(&'a Popup),
}

/// The panel widget a popup was opened from (a second click there only closes it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opener {
    Calendar,
    Volume,
    Network,
    Battery,
    Clock,
    Bluetooth,
    Disks,
    Clipboard,
    Notifications,
}

/// What the popup shows.
enum Body {
    Menu {
        menu: Menu,
        /// Parallel to the menu items; None for separators and disabled items.
        actions: Vec<Option<Action>>,
    },
    Calendar(Calendar),
    Volume(VolumePopup),
    Wifi(WifiPopup),
    Bluetooth(BtPopup),
    Disks(DisksPopup),
    Clip(ClipPopup),
    Notes(NotesPopup),
}

pub struct ContextMenu {
    popup: Popup,
    body: Body,
    /// Registry id of the output whose surface is the parent.
    pub output: u32,
    pub opener: Option<Opener>,
    /// Logical size: requested, then as configured.
    size: (u32, u32),
    scale: SurfaceScale,
    pool: Option<SlotPool>,
    format: Format,
    configured: bool,
}

/// Where to open a menu and on whose behalf.
pub struct Placement<'a> {
    pub parent: Parent<'a>,
    pub output: u32,
    /// Pointer position on the parent (logical px).
    pub at: (f64, f64),
    pub seat: &'a WlSeat,
    /// Serial of the button press that opens the menu (needed for the grab).
    pub serial: u32,
    pub scale120: u32,
}

impl ContextMenu {
    /// Create the popup; it is drawn on its first configure. None when the compositor has
    /// no xdg_wm_base or the popup cannot be created.
    pub fn open(
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        text: &mut Text,
        theme: &Theme,
        place: Placement,
        entries: Vec<(Item, Option<Action>)>,
    ) -> Option<Self> {
        let (items, actions): (Vec<Item>, Vec<Option<Action>>) = entries.into_iter().unzip();
        let menu = Menu::new(items);
        let size = menu.size(text, theme);
        Self::create(globals, qh, place, None, Body::Menu { menu, actions }, size)
    }

    /// The calendar, in a popup like a menu's, centred on the panel widget `beside`
    /// (logical rect on the panel) on the screen side of a panel at `edge`.
    pub fn open_calendar(
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        text: &mut Text,
        theme: &Theme,
        place: Placement,
        beside: ((f64, f64, f64, f64), Edge),
        calendar: Calendar,
    ) -> Option<Self> {
        let mut calendar = calendar;
        let size = calendar.size(text, theme);
        Self::create(globals, qh, place, Some(beside), Body::Calendar(calendar), size)
    }

    /// The volume popup, placed like the calendar.
    pub fn open_volume(
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        place: Placement,
        beside: ((f64, f64, f64, f64), Edge),
        popup: VolumePopup,
    ) -> Option<Self> {
        let size = popup.size();
        Self::create(globals, qh, place, Some(beside), Body::Volume(popup), size)
    }

    /// The Wi-Fi popup, placed like the calendar.
    pub fn open_wifi(
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        place: Placement,
        beside: ((f64, f64, f64, f64), Edge),
        popup: WifiPopup,
    ) -> Option<Self> {
        let size = popup.size();
        Self::create(globals, qh, place, Some(beside), Body::Wifi(popup), size)
    }

    /// The Bluetooth popup, placed like the calendar.
    pub fn open_bluetooth(
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        place: Placement,
        beside: ((f64, f64, f64, f64), Edge),
        popup: BtPopup,
    ) -> Option<Self> {
        let size = popup.size();
        Self::create(globals, qh, place, Some(beside), Body::Bluetooth(popup), size)
    }

    /// The removable disks popup, placed like the calendar.
    pub fn open_disks(
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        place: Placement,
        beside: ((f64, f64, f64, f64), Edge),
        popup: DisksPopup,
    ) -> Option<Self> {
        let size = popup.size();
        Self::create(globals, qh, place, Some(beside), Body::Disks(popup), size)
    }

    /// The clipboard history popup, placed like the calendar.
    pub fn open_clip(
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        place: Placement,
        beside: ((f64, f64, f64, f64), Edge),
        popup: ClipPopup,
    ) -> Option<Self> {
        let size = popup.size();
        Self::create(globals, qh, place, Some(beside), Body::Clip(popup), size)
    }

    /// The notification history, placed like the calendar.
    pub fn open_notes(
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        place: Placement,
        beside: ((f64, f64, f64, f64), Edge),
        popup: NotesPopup,
    ) -> Option<Self> {
        let size = popup.size();
        Self::create(globals, qh, place, Some(beside), Body::Notes(popup), size)
    }

    fn create(
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        place: Placement,
        beside: Option<((f64, f64, f64, f64), Edge)>,
        body: Body,
        size: (u32, u32),
    ) -> Option<Self> {
        let xdg = globals.xdg_shell.as_ref()?;

        let positioner = XdgPositioner::new(xdg)
            .map_err(|e| log::warn!("cannot create popup positioner: {e}"))
            .ok()?;
        positioner.set_size(size.0 as i32, size.1 as i32);
        if let Some(((x, y, w, h), edge)) = beside {
            positioner.set_anchor_rect(x as i32, y as i32, (w as i32).max(1), (h as i32).max(1));
            let side = match edge {
                Edge::Bottom => (Anchor::Top, Gravity::Top),
                Edge::Top => (Anchor::Bottom, Gravity::Bottom),
                Edge::Left => (Anchor::Right, Gravity::Right),
                Edge::Right => (Anchor::Left, Gravity::Left),
            };
            positioner.set_anchor(side.0);
            positioner.set_gravity(side.1);
        } else {
            // Top-left corner at the pointer; flipped or slid to stay on the output.
            positioner.set_anchor_rect(place.at.0 as i32, place.at.1 as i32, 1, 1);
            positioner.set_anchor(Anchor::TopLeft);
            positioner.set_gravity(Gravity::BottomRight);
        }
        positioner.set_constraint_adjustment(
            ConstraintAdjustment::FlipX
                | ConstraintAdjustment::FlipY
                | ConstraintAdjustment::SlideX
                | ConstraintAdjustment::SlideY,
        );

        let surface = globals.compositor.create_surface(qh);
        let scale = SurfaceScale::new(globals, qh, &surface, place.scale120);
        let parent = match place.parent {
            Parent::Popup(p) => Some(p.xdg_surface()),
            Parent::Layer(_) => None,
        };
        let popup = Popup::from_surface(parent, &positioner, qh, surface, xdg)
            .map_err(|e| log::warn!("cannot create popup: {e}"))
            .ok()?;
        if let Parent::Layer(layer) = place.parent {
            layer.get_popup(popup.xdg_popup());
        }
        popup.xdg_popup().grab(place.seat, place.serial);
        popup.wl_surface().commit();
        Some(Self {
            popup,
            body,
            output: place.output,
            opener: None,
            size,
            scale,
            pool: None,
            format: render::pick_format(&globals.shm),
            configured: false,
        })
    }

    pub fn is(&self, popup: &Popup) -> bool {
        &self.popup == popup
    }

    pub fn surface(&self) -> &WlSurface {
        self.popup.wl_surface()
    }

    pub fn is_fractional(&self, obj: &WpFractionalScaleV1) -> bool {
        self.scale.is(obj)
    }

    pub fn set_scale120(&mut self, globals: &Globals, text: &mut Text, theme: &Theme, scale120: u32) {
        if self.scale.set(scale120) && self.configured {
            self.draw(globals, text, theme);
        }
    }

    pub fn configure(&mut self, globals: &Globals, text: &mut Text, theme: &Theme, size: (i32, i32)) {
        if size.0 > 0 && size.1 > 0 {
            self.size = (size.0 as u32, size.1 as u32);
        }
        self.configured = true;
        self.draw(globals, text, theme);
    }

    /// The middle of the calendar's header row (logical y in the popup).
    pub fn calendar_header(&self, theme: &Theme) -> Option<u32> {
        matches!(self.body, Body::Calendar(_)).then(|| Calendar::header_middle(theme))
    }

    pub fn is_calendar(&self) -> bool {
        matches!(self.body, Body::Calendar(_))
    }

    /// The pointer moved to `pos` on the menu (None = it left); redraws on a change.
    pub fn hover(&mut self, globals: &Globals, text: &mut Text, theme: &Theme, pos: Option<(f64, f64)>) {
        let width = self.size.0;
        let changed = match &mut self.body {
            Body::Menu { menu, .. } => {
                let index = pos.and_then(|(x, y)| menu.item_at(theme, width, x, y));
                menu.set_hovered(index)
            }
            Body::Calendar(c) => {
                let spot = pos.and_then(|(x, y)| c.spot_at(theme, x, y));
                c.hover(spot)
            }
            Body::Volume(v) => {
                let spot = pos.and_then(|(x, y)| v.spot_at(x, y));
                v.hover(spot)
            }
            Body::Wifi(w) => {
                let spot = pos.and_then(|(x, y)| w.spot_at(x, y));
                w.hover(spot)
            }
            Body::Bluetooth(b) => {
                let spot = pos.and_then(|(x, y)| b.spot_at(x, y));
                b.hover(spot)
            }
            Body::Disks(d) => {
                let spot = pos.and_then(|(x, y)| d.spot_at(x, y));
                d.hover(spot)
            }
            Body::Clip(c) => {
                let spot = pos.and_then(|(x, y)| c.spot_at(x, y));
                c.hover(spot)
            }
            Body::Notes(n) => {
                let spot = pos.and_then(|(x, y)| n.spot_at(x, y));
                n.hover(spot)
            }
        };
        if changed && self.configured {
            self.draw(globals, text, theme);
        }
    }

    /// The action of the enabled item at `pos`, if any.
    pub fn action_at(&self, theme: &Theme, pos: (f64, f64)) -> Option<Action> {
        let Body::Menu { menu, actions } = &self.body else {
            return None;
        };
        let i = menu.item_at(theme, self.size.0, pos.0, pos.1)?;
        actions.get(i).cloned().flatten()
    }

    pub fn is_volume(&self) -> bool {
        matches!(self.body, Body::Volume(_))
    }

    /// The pointer moved to logical `x` with a slider of the volume popup held: what to
    /// set, if it changed (the popup shows it at once, the server follows).
    pub fn volume_drag(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        theme: &Theme,
        x: f64,
    ) -> Option<Press> {
        let Body::Volume(v) = &mut self.body else {
            return None;
        };
        let press = v.drag(x)?;
        if self.configured {
            self.draw(globals, text, theme);
        }
        Some(press)
    }

    /// Whether logical `y` is on the volume popup's brightness row.
    pub fn on_brightness(&self, y: f64) -> bool {
        matches!(&self.body, Body::Volume(v) if v.on_brightness(y))
    }

    /// The backlight's level, for an open volume popup (a popup opened without the
    /// row keeps its size).
    pub fn set_brightness(&mut self, globals: &Globals, text: &mut Text, theme: &Theme, level: u32) {
        let Body::Volume(v) = &mut self.body else { return };
        if v.has_brightness() && v.set_brightness(level) && self.configured {
            self.draw(globals, text, theme);
        }
    }

    /// A press on the volume popup at `pos`.
    pub fn volume_press(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        theme: &Theme,
        pos: (f64, f64),
    ) -> Option<Press> {
        let Body::Volume(v) = &mut self.body else {
            return None;
        };
        let press = v.press(pos.0, pos.1);
        if press.is_some() && self.configured {
            self.draw(globals, text, theme);
        }
        press
    }

    /// The button was released over the volume popup: the slider stops following.
    pub fn volume_release(&mut self, globals: &Globals, text: &mut Text, theme: &Theme) {
        let Body::Volume(v) = &mut self.body else { return };
        if v.release() && self.configured {
            self.draw(globals, text, theme);
        }
    }

    /// The sound server's state, for an open volume popup.
    pub fn set_volume_state(&mut self, globals: &Globals, text: &mut Text, theme: &Theme, state: VolState) {
        let Body::Volume(v) = &mut self.body else { return };
        if v.set_state(state) && self.configured {
            self.draw(globals, text, theme);
        }
    }

    pub fn is_wifi(&self) -> bool {
        matches!(self.body, Body::Wifi(_))
    }

    /// Change the Wi-Fi popup with `f` (true: it shows something else now) and redraw it
    /// then; what `f` answers besides. None when this is no Wi-Fi popup.
    pub fn wifi<R>(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        theme: &Theme,
        f: impl FnOnce(&mut WifiPopup) -> (bool, R),
    ) -> Option<R> {
        let Body::Wifi(w) = &mut self.body else {
            return None;
        };
        let (changed, answer) = f(w);
        if changed && self.configured {
            self.draw(globals, text, theme);
        }
        Some(answer)
    }

    /// NetworkManager's Wi-Fi state, for an open Wi-Fi popup.
    pub fn set_wifi_state(&mut self, globals: &Globals, text: &mut Text, theme: &Theme, state: WifiState) {
        self.wifi(globals, text, theme, |w| (w.set_state(state), ()));
    }

    /// A press on the Wi-Fi popup at `pos`.
    pub fn wifi_press(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        theme: &Theme,
        pos: (f64, f64),
    ) -> Option<wifi_popup::Press> {
        self.wifi(globals, text, theme, |w| {
            let press = w.press(pos.0, pos.1);
            (press == Some(wifi_popup::Press::Redraw), press)
        })
        .flatten()
    }

    pub fn is_notes(&self) -> bool {
        matches!(self.body, Body::Notes(_))
    }

    /// Change the notification history's popup with `f` (true: it shows something else
    /// now) and redraw it then; what `f` answers besides. None for another popup.
    pub fn notes<R>(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        theme: &Theme,
        f: impl FnOnce(&mut NotesPopup) -> (bool, R),
    ) -> Option<R> {
        let Body::Notes(n) = &mut self.body else {
            return None;
        };
        let (changed, answer) = f(n);
        if changed && self.configured {
            self.draw(globals, text, theme);
        }
        Some(answer)
    }

    /// A press on the notification history at `pos`.
    pub fn notes_press(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        theme: &Theme,
        pos: (f64, f64),
    ) -> Option<notes_popup::Press> {
        self.notes(globals, text, theme, |n| n.press(pos.0, pos.1))
            .flatten()
    }

    pub fn is_bluetooth(&self) -> bool {
        matches!(self.body, Body::Bluetooth(_))
    }

    /// Change the Bluetooth popup with `f` (true: it shows something else now) and redraw
    /// it then; what `f` answers besides. None when this is no Bluetooth popup.
    pub fn bluetooth<R>(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        theme: &Theme,
        f: impl FnOnce(&mut BtPopup) -> (bool, R),
    ) -> Option<R> {
        let Body::Bluetooth(b) = &mut self.body else {
            return None;
        };
        let (changed, answer) = f(b);
        if changed && self.configured {
            self.draw(globals, text, theme);
        }
        Some(answer)
    }

    /// A press on the Bluetooth popup at `pos`.
    pub fn bluetooth_press(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        theme: &Theme,
        pos: (f64, f64),
    ) -> Option<bt_popup::Press> {
        self.bluetooth(globals, text, theme, |b| (false, b.press(pos.0, pos.1)))
            .flatten()
    }

    pub fn is_disks(&self) -> bool {
        matches!(self.body, Body::Disks(_))
    }

    /// Change the disks popup with `f` (true: it shows something else now) and redraw it
    /// then; what `f` answers besides. None when this is no disks popup.
    pub fn disks<R>(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        theme: &Theme,
        f: impl FnOnce(&mut DisksPopup) -> (bool, R),
    ) -> Option<R> {
        let Body::Disks(d) = &mut self.body else {
            return None;
        };
        let (changed, answer) = f(d);
        if changed && self.configured {
            self.draw(globals, text, theme);
        }
        Some(answer)
    }

    /// A press on the disks popup at `pos`.
    pub fn disks_press(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        theme: &Theme,
        pos: (f64, f64),
    ) -> Option<disks_popup::Press> {
        self.disks(globals, text, theme, |d| d.press(pos.0, pos.1))
            .flatten()
    }

    pub fn is_clip(&self) -> bool {
        matches!(self.body, Body::Clip(_))
    }

    /// The clipboard history changed to `history`: a clipboard popup shows it.
    pub fn clip_set(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        theme: &Theme,
        history: &[crate::clipboard::Entry],
    ) {
        let Body::Clip(c) = &mut self.body else { return };
        if c.set(history) && self.configured {
            self.draw(globals, text, theme);
        }
    }

    /// A press on the clipboard popup at `pos`.
    pub fn clip_press(&self, pos: (f64, f64)) -> Option<clip_popup::Press> {
        let Body::Clip(c) = &self.body else { return None };
        c.press(pos.0, pos.1)
    }

    /// A press on the calendar at `pos` (arrows, the month's name).
    pub fn calendar_click(&mut self, globals: &Globals, text: &mut Text, theme: &Theme, pos: (f64, f64)) {
        let Body::Calendar(c) = &mut self.body else { return };
        let changed = c.spot_at(theme, pos.0, pos.1).is_some_and(|s| c.click(s));
        log::debug!("calendar: {}", c.shown());
        if changed && self.configured {
            self.draw(globals, text, theme);
        }
    }

    /// The wheel over the calendar: months forward (down) or back (up).
    pub fn calendar_scroll(&mut self, globals: &Globals, text: &mut Text, theme: &Theme, months: i32) {
        let Body::Calendar(c) = &mut self.body else { return };
        let changed = c.shift(months);
        log::debug!("calendar: {}", c.shown());
        if changed && self.configured {
            self.draw(globals, text, theme);
        }
    }

    fn draw(&mut self, globals: &Globals, text: &mut Text, theme: &Theme) {
        let (lw, lh) = self.size;
        let Some(mut pm) = Pixmap::new(self.scale.device(lw), self.scale.device(lh)) else {
            return;
        };
        let scale = pm.width() as f32 / lw.max(1) as f32;
        match &self.body {
            Body::Menu { menu, .. } => menu.draw(text, theme, &mut pm, scale),
            Body::Calendar(c) => c.draw(text, theme, &mut pm, scale),
            Body::Volume(v) => v.draw(text, theme, &mut pm, scale),
            Body::Wifi(w) => w.draw(text, theme, &mut pm, scale),
            Body::Bluetooth(b) => b.draw(text, theme, &mut pm, scale),
            Body::Disks(d) => d.draw(text, theme, &mut pm, scale),
            Body::Clip(c) => c.draw(text, theme, &mut pm, scale),
            Body::Notes(n) => n.draw(text, theme, &mut pm, scale),
        }

        let len = pm.data().len();
        if self.pool.as_ref().is_none_or(|p| p.len() < len) {
            match SlotPool::new(len, &globals.shm) {
                Ok(p) => self.pool = Some(p),
                Err(e) => {
                    log::error!("cannot create menu buffer pool: {e}");
                    return;
                }
            }
        }
        let Some(pool) = self.pool.as_mut() else { return };
        let target = self.scale.target((lw, lh));
        render::present(pool, self.format, self.popup.wl_surface(), &pm, target, &[]);
    }
}
