//! Restoring the saved monitor layout (`[[display]]` in `jantar.toml`): labwc does not
//! remember where monitors stand, so the shell puts them back at start, when a monitor
//! is plugged in or out, and when the saved layout changes.
//!
//! The work runs on a short-lived thread with its own Wayland connection (a few
//! roundtrips), so the shell's event loop never waits. Requests made while it runs are
//! merged into one more pass with the latest layout.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use jantar_config::DisplayLayout;
use jantar_displays::{Display, Displays, Outcome, Setting};

/// Let a burst of output events (several monitors at once) settle first.
const SETTLE: Duration = Duration::from_millis(300);

struct Queue {
    running: bool,
    /// The layout for the next pass, if one was requested.
    next: Option<Vec<DisplayLayout>>,
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue {
    running: false,
    next: None,
});

/// Put the monitors where `saved` says (no-op when it is empty or already so).
pub fn restore(saved: &[DisplayLayout]) {
    if saved.is_empty() {
        return;
    }
    let mut q = QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
    q.next = Some(saved.to_vec());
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

fn apply(saved: &[DisplayLayout]) {
    let result = Displays::connect().and_then(|mut displays| {
        let changes = changes(&displays.list(), saved);
        if changes.is_empty() {
            return Ok(None);
        }
        let names: Vec<&str> = changes.iter().map(|s| s.name.as_str()).collect();
        log::info!("display layout: moving {}", names.join(", "));
        displays.configure(&changes, true).map(Some)
    });
    match result {
        Ok(None | Some(Outcome::Succeeded)) => {}
        Ok(Some(other)) => log::warn!("display layout not restored: {other:?}"),
        Err(e) => log::warn!("display layout not restored: {e}"),
    }
}

/// Monitors that are on and stand elsewhere than saved, with their saved position.
fn changes(list: &[Display], saved: &[DisplayLayout]) -> Vec<Setting> {
    list.iter()
        .filter(|d| d.enabled)
        .filter_map(|d| {
            let s = saved
                .iter()
                .find(|s| s.matches(&d.name, &d.make, &d.model, &d.serial))?;
            let at = (s.position[0], s.position[1]);
            (d.position != at).then(|| Setting {
                position: Some(at),
                ..Setting::current(d)
            })
        })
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
        DisplayLayout {
            make: "BNQ".into(),
            model: "BenQ".into(),
            serial: serial.into(),
            position: [x, 0],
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
    }
}
