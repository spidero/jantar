//! Restoring the saved monitor layout (`[[display]]` in `jantar.toml`): labwc does not
//! remember where monitors stand, so the shell puts them back at start, when a monitor
//! is plugged in or out, and when the saved layout changes.
//!
//! The work runs on a short-lived thread with its own Wayland connection (a few
//! roundtrips), so the shell's event loop never waits. Requests made while it runs are
//! merged into one more pass with the latest layout.

use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use jantar_config::{Config, DisplayLayout, Profile, assign, layout_for};
use jantar_displays::{Display, Displays, Outcome, Setting, pending, saved};
use smithay_client_toolkit::reexports::calloop::ping::Ping;

/// Let a burst of output events (several monitors at once) settle first.
const SETTLE: Duration = Duration::from_millis(300);

/// What is saved about monitors (the rest of the configuration is not needed here).
struct Layouts {
    profiles: Vec<Profile>,
    loose: Vec<DisplayLayout>,
}

struct Queue {
    running: bool,
    /// The layouts for the next pass, if one was requested.
    next: Option<Layouts>,
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue {
    running: false,
    next: None,
});

/// The saved layout chosen for the connected monitors by the last pass (it knows the
/// monitors that are off too, which `wl_output` does not show).
static ACTIVE: Mutex<Option<Vec<DisplayLayout>>> = Mutex::new(None);
/// Wakes the shell's event loop when [`ACTIVE`] changes (the panel may move).
static WAKER: OnceLock<Ping> = OnceLock::new();

/// Called once at start: `ping` wakes the shell when the chosen layout changes.
pub fn set_waker(ping: Ping) {
    let _ = WAKER.set(ping);
}

/// The saved layout for the connected monitors, once a pass has chosen it.
pub fn active() -> Option<Vec<DisplayLayout>> {
    ACTIVE.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Put the monitors where the saved layout for the connected set says (its profile, else
/// the loose list); no-op when nothing is saved or they are so already.
pub fn restore(config: &Config) {
    if !config.has_layouts() {
        // Nothing saved (any more): no main monitor from a stale layout.
        choose_none();
        return;
    }
    let mut q = QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
    q.next = Some(Layouts {
        profiles: config.profiles.clone(),
        loose: config.displays.clone(),
    });
    if q.running {
        return;
    }
    q.running = true;
    drop(q);
    let spawned = std::thread::Builder::new()
        .name("jantar-displays".into())
        .spawn(|| {
            loop {
                std::thread::sleep(SETTLE);
                let next = {
                    let mut q = QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
                    match q.next.take() {
                        Some(n) => n,
                        None => {
                            q.running = false;
                            return;
                        }
                    }
                };
                apply(&next);
            }
        });
    if let Err(e) = spawned {
        log::warn!("cannot start the display layout thread: {e}");
        QUEUE.lock().unwrap_or_else(PoisonError::into_inner).running = false;
    }
}

fn apply(saved: &Layouts) {
    let result = Displays::connect().and_then(|mut displays| {
        let list = displays.list();
        let seen: Vec<_> = list.iter().map(saved::seen).collect();
        let (profile, layout) = layout_for(&saved.profiles, &saved.loose, &seen);
        if let Some(p) = profile {
            log::debug!("display profile: {}", p.name);
        }
        choose(layout);
        if pending::active() {
            log::info!("display layout: a change waits for confirmation in the settings, not restored");
            return Ok(None);
        }
        let changes = changes(&list, layout);
        if changes.is_empty() {
            return Ok(None);
        }
        let names: Vec<&str> = changes.iter().map(|s| s.name.as_str()).collect();
        log::info!("display layout: restoring {}", names.join(", "));
        displays.configure(&changes, true).map(Some)
    });
    match result {
        Ok(None | Some(Outcome::Succeeded)) => {}
        Ok(Some(other)) => log::warn!("display layout not restored: {other:?}"),
        Err(e) => log::warn!("display layout not restored: {e}"),
    }
}

/// Remember the chosen layout; wake the shell when it differs from the last one.
fn choose(layout: &[DisplayLayout]) {
    let mut active = ACTIVE.lock().unwrap_or_else(PoisonError::into_inner);
    if active.as_deref() != Some(layout) {
        *active = Some(layout.to_vec());
        drop(active);
        if let Some(ping) = WAKER.get() {
            ping.ping();
        }
    }
}

fn choose_none() {
    let old = ACTIVE.lock().unwrap_or_else(PoisonError::into_inner).take();
    if old.is_some()
        && let Some(ping) = WAKER.get()
    {
        ping.ping();
    }
}

/// Monitors whose saved state (place, mode, scale, rotation, on/off) differs from what
/// they show now, set as saved. Nothing when that would turn every monitor off.
///
/// A monitor that is off is left off: labwc turns on every monitor it finds, so one that
/// is off was turned off on purpose (the settings, `wlr-randr`), maybe just now, before
/// the user confirmed it; turning it back on here would fight that.
fn changes(list: &[Display], saved: &[DisplayLayout]) -> Vec<Setting> {
    let seen: Vec<_> = list.iter().map(saved::seen).collect();
    let wanted: Vec<(&Display, Setting)> = list
        .iter()
        .zip(assign(saved, &seen))
        .filter(|(d, _)| d.enabled)
        .filter_map(|(d, entry)| Some((d, saved::wanted(d, &saved[entry?]))))
        .collect();
    let stays_on = |d: &Display| {
        wanted
            .iter()
            .find(|(w, _)| w.name == d.name)
            .map_or(d.enabled, |(_, s)| s.enabled)
    };
    if !list.iter().any(stays_on) {
        log::warn!("display layout: it would turn every monitor off, not restored");
        return Vec::new();
    }
    wanted
        .into_iter()
        .filter(|(d, s)| saved::differs(d, s))
        .map(|(_, s)| s)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jantar_displays::{Mode, Transform};

    fn display(name: &str, serial: &str, x: i32) -> Display {
        let mode = Mode {
            width: 1920,
            height: 1080,
            refresh: 60_000,
            preferred: true,
        };
        Display {
            name: name.into(),
            description: String::new(),
            make: "BNQ".into(),
            model: "BenQ".into(),
            serial: serial.into(),
            physical_mm: (0, 0),
            enabled: true,
            modes: vec![mode],
            current_mode: Some(mode),
            position: (x, 0),
            transform: Transform::Normal,
            scale: 1.0,
            adaptive_sync: None,
        }
    }

    fn saved(serial: &str, x: i32) -> DisplayLayout {
        // Mode and rotation as the monitor has them, so only the position decides.
        DisplayLayout {
            make: "BNQ".into(),
            model: "BenQ".into(),
            serial: serial.into(),
            position: [x, 0],
            mode: "1920x1080@60".into(),
            ..DisplayLayout::default()
        }
    }

    #[test]
    fn only_monitors_out_of_place_move() {
        let list = [display("DP-1", "A", 0), display("DVI-D-1", "B", 1920)];
        // Swapped: both move.
        let c = changes(&list, &[saved("A", 1920), saved("B", 0)]);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].position, Some((1920, 0)));
        // As saved: nothing to do (no loop after our own change).
        assert!(changes(&list, &[saved("A", 0), saved("B", 1920)]).is_empty());
        // Unknown monitors are left alone.
        assert!(changes(&list, &[saved("C", 500)]).is_empty());
        // Never all off.
        let off = |serial, x| DisplayLayout {
            enabled: false,
            ..saved(serial, x)
        };
        assert!(changes(&list, &[off("A", 0), off("B", 1920)]).is_empty());
        assert_eq!(changes(&list, &[off("A", 0), saved("B", 1920)]).len(), 1);
        // A monitor that is off stays off, even when saved as on.
        let mut b_off = list.clone();
        b_off[1].enabled = false;
        b_off[1].current_mode = None;
        assert!(changes(&b_off, &[saved("A", 0), saved("B", 1920)]).is_empty());
    }
}
