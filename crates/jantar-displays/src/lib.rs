//! Monitors and their layout through wlr-output-management (`zwlr_output_manager_v1`,
//! supported by labwc, sway and other wlroots compositors).
//!
//! [`Displays`] keeps its own event queue, so it works on a connection of its own (as in
//! jantar-settings) or on a second queue of a connection the caller already has (the
//! shell, later, to restore a saved layout).
//!
//! The protocol requires every configuration to mention every head; heads the caller does
//! not change are sent with their current state.

pub mod layout;
pub mod pending;
pub mod saved;

use std::collections::HashMap;

use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
    backend::ObjectId,
    event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::wl_registry::{self, WlRegistry},
};
use wayland_protocols_wlr::output_management::v1::client::{
    zwlr_output_configuration_head_v1::{self, ZwlrOutputConfigurationHeadV1},
    zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1},
    zwlr_output_head_v1::{self, AdaptiveSyncState, ZwlrOutputHeadV1},
    zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
    zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
};

pub use wayland_client::protocol::wl_output::Transform;

/// A video mode of a monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mode {
    pub width: i32,
    pub height: i32,
    /// Refresh rate in mHz; 0 when unknown.
    pub refresh: i32,
    pub preferred: bool,
}

impl Mode {
    /// `1920x1080@60`, `1920x1080@59.94` (refresh left out when unknown).
    pub fn label(&self) -> String {
        let size = format!("{}x{}", self.width, self.height);
        match self.refresh {
            0 => size,
            // Within 5 mHz of a whole number: show it without decimals.
            r if (r + 5) % 1000 <= 10 => format!("{size}@{}", (r + 500) / 1000),
            r => format!("{size}@{:.2}", f64::from(r) / 1000.0),
        }
    }
}

/// One monitor (a "head") as the compositor describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct Display {
    /// Connector name, e.g. `DP-1`.
    pub name: String,
    pub description: String,
    pub make: String,
    pub model: String,
    pub serial: String,
    /// Physical size in millimetres; (0, 0) when unknown.
    pub physical_mm: (i32, i32),
    pub enabled: bool,
    pub modes: Vec<Mode>,
    pub current_mode: Option<Mode>,
    /// Position in the global (logical) space.
    pub position: (i32, i32),
    pub transform: Transform,
    pub scale: f64,
    /// None when the compositor does not report it (protocol version < 4).
    pub adaptive_sync: Option<bool>,
}

impl Display {
    /// Size in the global space: the mode divided by the scale, swapped when rotated.
    pub fn logical_size(&self) -> Option<(i32, i32)> {
        let m = self.current_mode.filter(|_| self.enabled)?;
        let scale = if self.scale > 0.0 { self.scale } else { 1.0 };
        let (w, h) = (
            (f64::from(m.width) / scale).round() as i32,
            (f64::from(m.height) / scale).round() as i32,
        );
        Some(if rotated(self.transform) { (h, w) } else { (w, h) })
    }
}

fn rotated(t: Transform) -> bool {
    matches!(
        t,
        Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270
    )
}

/// The wanted state of one monitor; `None` fields keep the current value.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Setting {
    pub name: String,
    pub enabled: bool,
    /// Width, height and refresh in mHz (0 = any refresh of that size).
    pub mode: Option<(i32, i32, i32)>,
    pub position: Option<(i32, i32)>,
    pub transform: Option<Transform>,
    pub scale: Option<f64>,
}

impl Setting {
    /// Size in the global space for the mode, scale and rotation set here; None when off
    /// or without a mode.
    pub fn logical_size(&self) -> Option<(i32, i32)> {
        let (w, h, _) = self.mode.filter(|_| self.enabled)?;
        let scale = self.scale.filter(|s| *s > 0.0).unwrap_or(1.0);
        let (w, h) = (
            (f64::from(w) / scale).round() as i32,
            (f64::from(h) / scale).round() as i32,
        );
        Some(if self.transform.is_some_and(rotated) {
            (h, w)
        } else {
            (w, h)
        })
    }

    /// The monitor as it is now.
    pub fn current(d: &Display) -> Self {
        Self {
            name: d.name.clone(),
            enabled: d.enabled,
            mode: d.current_mode.map(|m| (m.width, m.height, m.refresh)),
            position: Some(d.position),
            transform: Some(d.transform),
            scale: Some(d.scale),
        }
    }
}

/// The compositor's answer to a configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Succeeded,
    /// The compositor cannot use the configuration (nothing changed).
    Failed,
    /// The layout changed meanwhile (e.g. a monitor was plugged in); read it and retry.
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Connect(String),
    /// The compositor has no `zwlr_output_manager_v1`.
    Unsupported,
    UnknownDisplay(String),
    Wayland(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Connect(e) => write!(f, "cannot connect to the compositor: {e}"),
            Error::Unsupported => write!(f, "the compositor does not support wlr-output-management"),
            Error::UnknownDisplay(name) => write!(f, "no display named {name}"),
            Error::Wayland(e) => write!(f, "Wayland: {e}"),
        }
    }
}

impl std::error::Error for Error {}

fn wayland(e: impl std::fmt::Display) -> Error {
    Error::Wayland(e.to_string())
}

/// The monitors of one compositor, kept up to date by [`Displays::refresh`].
pub struct Displays {
    queue: EventQueue<State>,
    state: State,
}

impl Displays {
    /// Connect to the compositor of `WAYLAND_DISPLAY` and read the current layout.
    pub fn connect() -> Result<Self, Error> {
        let conn = Connection::connect_to_env().map_err(|e| Error::Connect(e.to_string()))?;
        Self::on(&conn)
    }

    /// Use `conn` (with a queue of our own) and read the current layout.
    pub fn on(conn: &Connection) -> Result<Self, Error> {
        let (globals, mut queue) = registry_queue_init::<State>(conn).map_err(wayland)?;
        let qh = queue.handle();
        let manager: ZwlrOutputManagerV1 = globals.bind(&qh, 1..=4, ()).map_err(|_| Error::Unsupported)?;
        let mut state = State {
            manager,
            serial: None,
            heads: Vec::new(),
            modes: HashMap::new(),
            outcome: None,
        };
        // The first `done` ends the initial description.
        while state.serial.is_none() {
            queue.blocking_dispatch(&mut state).map_err(wayland)?;
        }
        Ok(Self { queue, state })
    }

    /// Process pending events (changes made by others since the last call).
    pub fn refresh(&mut self) -> Result<(), Error> {
        self.queue.roundtrip(&mut self.state).map_err(wayland)?;
        Ok(())
    }

    /// The monitors, in the order the compositor announced them.
    pub fn list(&self) -> Vec<Display> {
        self.state.heads.iter().map(|h| self.state.display(h)).collect()
    }

    /// Test (`apply = false`) or apply a layout. Monitors missing from `settings` keep
    /// their current state.
    pub fn configure(&mut self, settings: &[Setting], apply: bool) -> Result<Outcome, Error> {
        self.refresh()?;
        if let Some(s) = settings
            .iter()
            .find(|s| !self.state.heads.iter().any(|h| h.info.name == s.name))
        {
            return Err(Error::UnknownDisplay(s.name.clone()));
        }
        let qh = self.queue.handle();
        let serial = self.state.serial.unwrap_or_default();
        let config = self.state.manager.create_configuration(serial, &qh, ());
        for head in &self.state.heads {
            let current = Setting::current(&self.state.display(head));
            let wanted = settings
                .iter()
                .find(|s| s.name == head.info.name)
                .unwrap_or(&current);
            if !wanted.enabled {
                config.disable_head(&head.head);
                continue;
            }
            let ch = config.enable_head(&head.head, &qh, ());
            // A head being turned on has no current mode: use its preferred one.
            let mode = wanted.mode.or_else(|| {
                let modes = &self.state.display(head).modes;
                let m = modes.iter().find(|m| m.preferred).or(modes.first())?;
                Some((m.width, m.height, m.refresh))
            });
            if let Some((w, h, refresh)) = mode {
                match self.state.find_mode(head, w, h, refresh) {
                    Some(mode) => ch.set_mode(mode),
                    None => ch.set_custom_mode(w, h, refresh),
                }
            }
            if let Some((x, y)) = wanted.position {
                ch.set_position(x, y);
            }
            if let Some(t) = wanted.transform {
                ch.set_transform(t);
            }
            if let Some(s) = wanted.scale.filter(|s| *s > 0.0) {
                ch.set_scale(s);
            }
        }
        if apply {
            config.apply();
        } else {
            config.test();
        }
        self.state.outcome = None;
        let outcome = loop {
            if let Some(o) = self.state.outcome.take() {
                break o;
            }
            self.queue.blocking_dispatch(&mut self.state).map_err(wayland)?;
        };
        config.destroy();
        // Pick up the new state (the compositor sends it before `succeeded`, or right after).
        self.refresh()?;
        Ok(outcome)
    }
}

impl Drop for Displays {
    fn drop(&mut self) {
        // Stop the events (they would go on arriving for a queue nobody reads, on a
        // connection that may outlive this object).
        self.state.manager.stop();
        let _ = self.queue.flush();
    }
}

struct Head {
    head: ZwlrOutputHeadV1,
    info: Display,
    modes: Vec<ObjectId>,
    current: Option<ObjectId>,
}

struct State {
    manager: ZwlrOutputManagerV1,
    /// Serial of the last `done`; None until the first one.
    serial: Option<u32>,
    heads: Vec<Head>,
    modes: HashMap<ObjectId, (ZwlrOutputModeV1, Mode)>,
    outcome: Option<Outcome>,
}

impl State {
    fn head(&mut self, obj: &ZwlrOutputHeadV1) -> Option<&mut Head> {
        self.heads.iter_mut().find(|h| h.head == *obj)
    }

    fn display(&self, head: &Head) -> Display {
        let mode = |id: &ObjectId| self.modes.get(id).map(|(_, m)| *m);
        Display {
            modes: head.modes.iter().filter_map(mode).collect(),
            current_mode: head.current.as_ref().and_then(mode),
            ..head.info.clone()
        }
    }

    /// The head's mode of that size, with the refresh closest to `refresh` (0 = highest).
    fn find_mode(&self, head: &Head, w: i32, h: i32, refresh: i32) -> Option<&ZwlrOutputModeV1> {
        head.modes
            .iter()
            .filter_map(|id| self.modes.get(id))
            .filter(|(_, m)| m.width == w && m.height == h)
            .min_by_key(|(_, m)| match refresh {
                0 => i64::from(-m.refresh),
                r => i64::from((m.refresh - r).abs()),
            })
            .map(|(obj, _)| obj)
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrOutputManagerV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwlrOutputManagerV1,
        event: zwlr_output_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_output_manager_v1::Event::Head { head } => state.heads.push(Head {
                head,
                info: Display {
                    name: String::new(),
                    description: String::new(),
                    make: String::new(),
                    model: String::new(),
                    serial: String::new(),
                    physical_mm: (0, 0),
                    enabled: false,
                    modes: Vec::new(),
                    current_mode: None,
                    position: (0, 0),
                    transform: Transform::Normal,
                    scale: 1.0,
                    adaptive_sync: None,
                },
                modes: Vec::new(),
                current: None,
            }),
            zwlr_output_manager_v1::Event::Done { serial } => state.serial = Some(serial),
            zwlr_output_manager_v1::Event::Finished => {}
            _ => {}
        }
    }

    event_created_child!(State, ZwlrOutputManagerV1, [
        zwlr_output_manager_v1::EVT_HEAD_OPCODE => (ZwlrOutputHeadV1, ()),
    ]);
}

impl Dispatch<ZwlrOutputHeadV1, ()> for State {
    fn event(
        state: &mut Self,
        obj: &ZwlrOutputHeadV1,
        event: zwlr_output_head_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_output_head_v1::Event as E;
        if let E::Finished = event {
            if obj.version() >= 3 {
                obj.release();
            }
            state.heads.retain(|h| h.head != *obj);
            return;
        }
        if let E::Mode { mode } = &event {
            state.modes.insert(mode.id(), (mode.clone(), Mode::default()));
        }
        let Some(head) = state.head(obj) else { return };
        let info = &mut head.info;
        match event {
            E::Name { name } => info.name = name,
            E::Description { description } => info.description = description,
            E::PhysicalSize { width, height } => info.physical_mm = (width, height),
            E::Mode { mode } => head.modes.push(mode.id()),
            E::Enabled { enabled } => {
                info.enabled = enabled != 0;
                // A disabled head has no current mode (none is sent); turned on again,
                // it gets its preferred mode unless the caller asks for another.
                if !info.enabled {
                    head.current = None;
                }
            }
            E::CurrentMode { mode } => head.current = Some(mode.id()),
            E::Position { x, y } => info.position = (x, y),
            E::Transform {
                transform: WEnum::Value(t),
            } => info.transform = t,
            E::Scale { scale } => info.scale = scale,
            E::Make { make } => info.make = make,
            E::Model { model } => info.model = model,
            E::SerialNumber { serial_number } => info.serial = serial_number,
            E::AdaptiveSync {
                state: WEnum::Value(s),
            } => {
                info.adaptive_sync = Some(s == AdaptiveSyncState::Enabled);
            }
            _ => {}
        }
    }

    event_created_child!(State, ZwlrOutputHeadV1, [
        zwlr_output_head_v1::EVT_MODE_OPCODE => (ZwlrOutputModeV1, ()),
    ]);
}

impl Dispatch<ZwlrOutputModeV1, ()> for State {
    fn event(
        state: &mut Self,
        obj: &ZwlrOutputModeV1,
        event: zwlr_output_mode_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_output_mode_v1::Event as E;
        if let E::Finished = event {
            if obj.version() >= 3 {
                obj.release();
            }
            let id = obj.id();
            state.modes.remove(&id);
            for head in &mut state.heads {
                head.modes.retain(|m| *m != id);
                head.current = head.current.take().filter(|m| *m != id);
            }
            return;
        }
        let Some((_, mode)) = state.modes.get_mut(&obj.id()) else {
            return;
        };
        match event {
            E::Size { width, height } => (mode.width, mode.height) = (width, height),
            E::Refresh { refresh } => mode.refresh = refresh,
            E::Preferred => mode.preferred = true,
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputConfigurationV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwlrOutputConfigurationV1,
        event: zwlr_output_configuration_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.outcome = match event {
            zwlr_output_configuration_v1::Event::Succeeded => Some(Outcome::Succeeded),
            zwlr_output_configuration_v1::Event::Failed => Some(Outcome::Failed),
            zwlr_output_configuration_v1::Event::Cancelled => Some(Outcome::Cancelled),
            _ => state.outcome,
        };
    }
}

impl Dispatch<ZwlrOutputConfigurationHeadV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZwlrOutputConfigurationHeadV1,
        _: zwlr_output_configuration_head_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(mode: Mode, scale: f64, transform: Transform) -> Display {
        Display {
            name: "DP-1".into(),
            description: String::new(),
            make: String::new(),
            model: String::new(),
            serial: String::new(),
            physical_mm: (0, 0),
            enabled: true,
            modes: vec![mode],
            current_mode: Some(mode),
            position: (0, 0),
            transform,
            scale,
            adaptive_sync: None,
        }
    }

    #[test]
    fn logical_sizes() {
        let m = Mode {
            width: 3840,
            height: 2160,
            refresh: 60_000,
            preferred: true,
        };
        assert_eq!(
            display(m, 1.5, Transform::Normal).logical_size(),
            Some((2560, 1440))
        );
        assert_eq!(display(m, 2.0, Transform::_90).logical_size(), Some((1080, 1920)));
        let mut off = display(m, 1.0, Transform::Normal);
        off.enabled = false;
        assert_eq!(off.logical_size(), None);
    }

    #[test]
    fn mode_labels() {
        let m = |refresh| Mode {
            width: 1920,
            height: 1080,
            refresh,
            preferred: false,
        };
        assert_eq!(m(59_940).label(), "1920x1080@59.94");
        assert_eq!(m(60_000).label(), "1920x1080@60");
        assert_eq!(m(59_998).label(), "1920x1080@60");
        assert_eq!(m(144_000).label(), "1920x1080@144");
        assert_eq!(m(0).label(), "1920x1080");
    }
}
