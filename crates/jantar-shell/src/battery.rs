//! The battery for the `battery` widget: UPower's display device (all batteries as one)
//! and the power profile (power-profiles-daemon), both from the system D-Bus.
//!
//! A thread of its own runs the connection (as the network watcher does): it reads the
//! state once, then again when UPower or the profiles daemon report a property change —
//! no polling — and sends it to the event loop when it differs.

use futures_util::{FutureExt, StreamExt};
use smithay_client_toolkit::reexports::calloop::channel::Sender;
use zbus::{Connection, MatchRule, MessageStream, OwnedVariant, message::Type};

const UPOWER: &str = "org.freedesktop.UPower";
const DISPLAY: &str = "/org/freedesktop/UPower/devices/DisplayDevice";
const DEVICE: &str = "org.freedesktop.UPower.Device";
/// power-profiles-daemon: the new name first, then the old one.
const PROFILES: [(&str, &str); 2] = [
    (
        "org.freedesktop.UPower.PowerProfiles",
        "/org/freedesktop/UPower/PowerProfiles",
    ),
    ("net.hadess.PowerProfiles", "/net/hadess/PowerProfiles"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Charge {
    #[default]
    Discharging,
    Charging,
    Full,
    /// On the charger but not charging (a charge limit, or waiting).
    NotCharging,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BatState {
    /// False: no battery (a desktop computer), or UPower is missing; the widget hides.
    pub present: bool,
    /// 0-100.
    pub percent: u8,
    pub charge: Charge,
    /// Seconds until empty (discharging) or full (charging); 0 when not known.
    pub seconds: u64,
    /// The active power profile ("power-saver", "balanced", "performance") and the ones
    /// offered; empty without power-profiles-daemon.
    pub profile: String,
    pub profiles: Vec<String>,
}

impl BatState {
    /// Running low: shown in the accent colour, and a notification at the thresholds.
    pub fn low(&self, threshold: u8) -> bool {
        self.present && self.charge == Charge::Discharging && self.percent <= threshold
    }
}

/// Start the watcher thread; states go to `tx`.
pub fn watch(tx: Sender<BatState>) {
    let spawned = std::thread::Builder::new()
        .name("jantar-battery".into())
        .spawn(move || {
            if let Err(e) = zbus::block_on(run(&tx)) {
                log::info!("battery: no system D-Bus ({e})");
                let _ = tx.send(BatState::default());
            }
        });
    if let Err(e) = spawned {
        log::warn!("battery: cannot start the watcher thread: {e}");
    }
}

async fn run(tx: &Sender<BatState>) -> zbus::Result<()> {
    let conn = Connection::system().await?;
    // Only UPower's and the profile daemon's signals: property changes, and their names
    // changing owner (a daemon starting, stopping or restarting).
    let names = std::iter::once(UPOWER).chain(PROFILES.iter().map(|(n, _)| *n));
    let mut streams = Vec::new();
    for name in names {
        let changes = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender(name)
            .interface("org.freedesktop.DBus.Properties")
            .member("PropertiesChanged")
            .build()?;
        let owner = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender("org.freedesktop.DBus")
            .interface("org.freedesktop.DBus")
            .member("NameOwnerChanged")
            .arg(0, name)
            .build()?;
        streams.push(MessageStream::for_match_rule(changes, &conn, None).await?);
        streams.push(MessageStream::for_match_rule(owner, &conn, None).await?);
    }
    let mut events = futures_util::stream::select_all(streams);
    let mut last = None;
    loop {
        let state = read(&conn).await;
        if last.as_ref() != Some(&state) {
            log::debug!("battery: {state:?}");
            if tx.send(state.clone()).is_err() {
                return Ok(());
            }
            last = Some(state);
        }
        // Wait for a change, then take the rest of the burst too (one read for all).
        if events.next().await.is_none() {
            return Ok(());
        }
        while let Some(Some(_)) = events.next().now_or_never() {}
    }
}

async fn get<T: TryFrom<OwnedVariant>>(
    conn: &Connection,
    dest: &str,
    path: &str,
    iface: &str,
    name: &str,
) -> zbus::Result<T>
where
    T::Error: Into<zbus::Error>,
{
    let reply = conn
        .call_method(
            Some(dest),
            path,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(iface, name),
        )
        .await?;
    let value: OwnedVariant = reply.body().deserialize()?;
    T::try_from(value).map_err(Into::into)
}

async fn read(conn: &Connection) -> BatState {
    let mut state = BatState::default();
    // Type 2: a battery (UPower reports "unknown" for the display device without one).
    let kind: u32 = get(conn, UPOWER, DISPLAY, DEVICE, "Type").await.unwrap_or(0);
    let present: bool = get(conn, UPOWER, DISPLAY, DEVICE, "IsPresent")
        .await
        .unwrap_or(false);
    if kind == 2 && present {
        let percent: f64 = get(conn, UPOWER, DISPLAY, DEVICE, "Percentage")
            .await
            .unwrap_or(0.0);
        let upower_state: u32 = get(conn, UPOWER, DISPLAY, DEVICE, "State").await.unwrap_or(0);
        state.present = true;
        state.percent = percent.round().clamp(0.0, 100.0) as u8;
        state.charge = charge(upower_state);
        let time = match state.charge {
            Charge::Charging => "TimeToFull",
            _ => "TimeToEmpty",
        };
        let seconds: i64 = get(conn, UPOWER, DISPLAY, DEVICE, time).await.unwrap_or(0);
        state.seconds = seconds.max(0) as u64;
    }
    for (name, path) in PROFILES {
        let Ok(active) = get::<String>(conn, name, path, name, "ActiveProfile").await else {
            continue;
        };
        state.profile = active;
        let profiles: Vec<std::collections::HashMap<String, OwnedVariant>> =
            get(conn, name, path, name, "Profiles").await.unwrap_or_default();
        state.profiles = profiles
            .iter()
            .filter_map(|p| {
                p.get("Profile")
                    .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
            })
            .collect();
        break;
    }
    state
}

/// UPower's device state number.
fn charge(state: u32) -> Charge {
    match state {
        1 | 5 => Charge::Charging,
        4 => Charge::Full,
        // Pending discharge: on the charger, not charging (a charge threshold).
        6 => Charge::NotCharging,
        _ => Charge::Discharging,
    }
}

/// "1 h 25 min", "40 min" (rounded to minutes).
pub fn duration(seconds: u64) -> String {
    let minutes = (seconds + 30) / 60;
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// Which warning (if any) a change of state calls for: the lowest threshold just crossed.
/// `warned` is the threshold last warned about (reset on the charger).
pub fn warning(state: &BatState, thresholds: &[u8], warned: &mut Option<u8>) -> Option<u8> {
    if !state.present || state.charge != Charge::Discharging {
        *warned = None;
        return None;
    }
    let crossed = thresholds.iter().copied().filter(|&t| state.percent <= t).min()?;
    if warned.is_some_and(|w| w <= crossed) {
        return None;
    }
    *warned = Some(crossed);
    Some(crossed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_well() {
        assert_eq!(duration(40 * 60), "40 min");
        assert_eq!(duration(3600), "1 h");
        assert_eq!(duration(5100), "1 h 25 min");
    }

    #[test]
    fn warnings_come_once_per_threshold() {
        let mut s = BatState {
            present: true,
            percent: 30,
            ..BatState::default()
        };
        let mut warned = None;
        let t = [10, 5];
        assert_eq!(warning(&s, &t, &mut warned), None);
        s.percent = 10;
        assert_eq!(warning(&s, &t, &mut warned), Some(10));
        s.percent = 9;
        assert_eq!(warning(&s, &t, &mut warned), None);
        s.percent = 5;
        assert_eq!(warning(&s, &t, &mut warned), Some(5));
        // On the charger and back: warned again when it gets low again.
        s.charge = Charge::Charging;
        assert_eq!(warning(&s, &t, &mut warned), None);
        s.charge = Charge::Discharging;
        assert_eq!(warning(&s, &t, &mut warned), Some(5));
    }
}
