//! Wi-Fi for the network popup: the networks NetworkManager sees, connecting (a new
//! network is saved as a NetworkManager connection, its password with it), disconnecting
//! and switching Wi-Fi on and off.
//!
//! A thread runs only while the popup is open: it asks for a scan, reads the networks,
//! then reads them again whenever NetworkManager reports a property change (no polling),
//! and sends the state to the event loop when it differs. Commands come from the popup;
//! the thread ends when the popup's [`Control`] is dropped.
//!
//! A new network whose password turns out wrong is not kept: its connection is deleted,
//! and the popup asks for the password again.

use std::collections::HashMap;

use futures_channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures_util::future::{Either, select};
use futures_util::{FutureExt, StreamExt};
use smithay_client_toolkit::reexports::calloop::channel::Sender;
use zbus::{Connection, MatchRule, MessageStream, OwnedObjectPath, OwnedVariant, Variant, message::Type};

const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const SETTINGS_PATH: &str = "/org/freedesktop/NetworkManager/Settings";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const AP: &str = "org.freedesktop.NetworkManager.AccessPoint";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
/// NM_DEVICE_TYPE_WIFI.
const TYPE_WIFI: u32 = 2;
/// The most networks the popup lists.
const MAX_NETWORKS: usize = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Security {
    Open,
    /// WPA/WPA2 personal (a password).
    Psk,
    /// WPA3 personal only.
    Sae,
    /// 802.1X or WEP: set up in the network settings program, not here.
    Other,
}

impl Security {
    pub fn needs_password(self) -> bool {
        matches!(self, Security::Psk | Security::Sae)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Network {
    pub ssid: String,
    /// Signal, 0-100 (the strongest access point with this name).
    pub strength: u8,
    pub security: Security,
    /// NetworkManager has a connection for it (no password needed).
    pub saved: bool,
    /// The device is on it (connected or connecting).
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Idle,
    /// Connecting to this network.
    Connecting(String),
    /// The last attempt failed; `password`: NetworkManager had no (right) password.
    Failed { ssid: String, password: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WifiState {
    /// Not read yet: the popup says it is looking.
    pub read: bool,
    /// NetworkManager manages a Wi-Fi device.
    pub device: bool,
    pub enabled: bool,
    pub networks: Vec<Network>,
    pub phase: Phase,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Enable(bool),
    Connect { ssid: String, password: Option<String> },
    Disconnect,
}

/// Sends commands to the thread; dropping it ends the thread.
pub struct Control(UnboundedSender<Cmd>);

impl Control {
    pub fn send(&self, cmd: Cmd) {
        let _ = self.0.unbounded_send(cmd);
    }
}

/// Start the thread; states go to `tx`. None when it cannot start.
pub fn start(tx: Sender<WifiState>) -> Option<Control> {
    let (cmds, rx) = unbounded();
    let spawned = std::thread::Builder::new()
        .name("jantar-wifi".into())
        .spawn(move || {
            if let Err(e) = zbus::block_on(run(&tx, rx)) {
                log::info!("wifi: NetworkManager not reachable ({e})");
                let _ = tx.send(WifiState {
                    read: true,
                    ..WifiState::default()
                });
            }
        });
    match spawned {
        Ok(_) => Some(Control(cmds)),
        Err(e) => {
            log::warn!("wifi: cannot start the thread: {e}");
            None
        }
    }
}

/// A connection attempt being watched.
struct Attempt {
    ssid: String,
    /// The active connection NetworkManager made for it.
    active: OwnedObjectPath,
    /// The connection made for a new network (deleted if the attempt fails).
    created: Option<OwnedObjectPath>,
}

async fn run(tx: &Sender<WifiState>, mut rx: UnboundedReceiver<Cmd>) -> zbus::Result<()> {
    let conn = Connection::system().await?;
    let Some(dev) = wifi_device(&conn).await? else {
        log::info!("wifi: NetworkManager has no Wi-Fi device");
        let _ = tx.send(WifiState {
            read: true,
            ..WifiState::default()
        });
        // Wait for the popup to close.
        while rx.next().await.is_some() {}
        return Ok(());
    };
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(NM)
        .interface("org.freedesktop.DBus.Properties")
        .member("PropertiesChanged")
        .build()?;
    let mut changes = MessageStream::for_match_rule(rule, &conn, None).await?;
    scan(&conn, &dev).await;
    let mut saved = saved_networks(&conn).await;
    let mut attempt: Option<Attempt> = None;
    let mut failed: Option<(String, bool)> = None;
    let mut last = None;
    loop {
        let mut state = read(&conn, &dev, &saved).await.unwrap_or_else(|e| {
            log::info!("wifi: cannot read the networks ({e})");
            WifiState {
                read: true,
                ..WifiState::default()
            }
        });
        if let Some(a) = &attempt {
            let ac: zbus::Result<u32> = get(&conn, a.active.as_str(), ACTIVE, "State").await;
            match ac {
                // Activating.
                Ok(0 | 1) => state.phase = Phase::Connecting(a.ssid.clone()),
                Ok(2) => {
                    log::info!("wifi: connected to {}", a.ssid);
                    attempt = None;
                    saved = saved_networks(&conn).await;
                    state = read(&conn, &dev, &saved).await.unwrap_or(state);
                }
                // Deactivating, deactivated, or gone.
                _ => {
                    let reason: (u32, u32) = get(&conn, dev.as_str(), DEVICE, "StateReason")
                        .await
                        .unwrap_or_default();
                    // NO_SECRETS, SUPPLICANT_DISCONNECT: the password.
                    let password = matches!(reason.1, 7 | 8);
                    log::info!("wifi: connecting to {} failed (reason {})", a.ssid, reason.1);
                    if let Some(c) = &a.created {
                        delete(&conn, c).await;
                        saved = saved_networks(&conn).await;
                    }
                    failed = Some((a.ssid.clone(), password));
                    attempt = None;
                    state = read(&conn, &dev, &saved).await.unwrap_or(state);
                }
            }
        }
        if attempt.is_none()
            && let Some((ssid, password)) = &failed
        {
            state.phase = Phase::Failed {
                ssid: ssid.clone(),
                password: *password,
            };
        }
        if last.as_ref() != Some(&state) {
            log::debug!(
                "wifi: {} networks, on {}, {:?}",
                state.networks.len(),
                state.enabled,
                state.phase
            );
            if tx.send(state.clone()).is_err() {
                return Ok(());
            }
            last = Some(state);
        }
        // Wait for a command or a change (then take the rest of the burst too).
        match select(rx.next(), changes.next()).await {
            Either::Left((None, _)) | Either::Right((None, _)) => return Ok(()),
            Either::Left((Some(cmd), _)) => {
                failed = None;
                match command(&conn, &dev, &saved, cmd).await {
                    Ok(Some(a)) => attempt = Some(a),
                    Ok(None) => {}
                    Err((ssid, e)) => {
                        log::warn!("wifi: {e}");
                        if let Some(ssid) = ssid {
                            failed = Some((ssid, false));
                        }
                    }
                }
            }
            Either::Right((Some(_), _)) => {}
        }
        while let Some(Some(_)) = changes.next().now_or_never() {}
    }
}

/// Carry out a command; a connection attempt to watch, if it started one. An error
/// names the network it was about.
async fn command(
    conn: &Connection,
    dev: &OwnedObjectPath,
    saved: &HashMap<String, OwnedObjectPath>,
    cmd: Cmd,
) -> Result<Option<Attempt>, (Option<String>, zbus::Error)> {
    match cmd {
        Cmd::Enable(on) => {
            log::info!("wifi: turning Wi-Fi {}", if on { "on" } else { "off" });
            conn.call_method(
                Some(NM),
                NM_PATH,
                Some("org.freedesktop.DBus.Properties"),
                "Set",
                &(NM, "WirelessEnabled", Variant::from(on)),
            )
            .await
            .map_err(|e| (None, e))?;
            if on {
                scan(conn, dev).await;
            }
            Ok(None)
        }
        Cmd::Disconnect => {
            log::info!("wifi: disconnecting");
            conn.call_method(Some(NM), dev.as_str(), Some(DEVICE), "Disconnect", &())
                .await
                .map_err(|e| (None, e))?;
            Ok(None)
        }
        Cmd::Connect { ssid, password } => {
            let fail = |e| (Some(ssid.clone()), e);
            // A new password for a saved network replaces its connection.
            if let (Some(c), Some(_)) = (saved.get(&ssid), &password) {
                delete(conn, c).await;
            } else if let Some(c) = saved.get(&ssid) {
                log::info!("wifi: connecting to saved {ssid}");
                let reply = conn
                    .call_method(
                        Some(NM),
                        NM_PATH,
                        Some(NM),
                        "ActivateConnection",
                        &(c, dev, OwnedObjectPath::try_from("/").map_err(fail)?),
                    )
                    .await
                    .map_err(fail)?;
                let active: OwnedObjectPath = reply.body().deserialize().map_err(fail)?;
                return Ok(Some(Attempt {
                    ssid,
                    active,
                    created: None,
                }));
            }
            let (ap, security) = best_ap(conn, dev, &ssid).await.map_err(fail)?;
            log::info!("wifi: connecting to new {ssid} ({security:?})");
            let mut wireless: HashMap<&str, Variant> = HashMap::new();
            wireless.insert("ssid", Variant::from(ssid.as_bytes()));
            wireless.insert("mode", Variant::from("infrastructure"));
            let mut connection: HashMap<&str, Variant> = HashMap::new();
            connection.insert("id", Variant::from(ssid.as_str()));
            connection.insert("type", Variant::from("802-11-wireless"));
            let mut settings: HashMap<&str, HashMap<&str, Variant>> = HashMap::new();
            settings.insert("connection", connection);
            settings.insert("802-11-wireless", wireless);
            if security.needs_password() {
                let mut sec: HashMap<&str, Variant> = HashMap::new();
                let mgmt = if security == Security::Sae {
                    "sae"
                } else {
                    "wpa-psk"
                };
                sec.insert("key-mgmt", Variant::from(mgmt));
                sec.insert("psk", Variant::from(password.as_deref().unwrap_or_default()));
                settings.insert("802-11-wireless-security", sec);
            }
            let reply = conn
                .call_method(
                    Some(NM),
                    NM_PATH,
                    Some(NM),
                    "AddAndActivateConnection",
                    &(settings, dev, ap),
                )
                .await
                .map_err(fail)?;
            let (created, active): (OwnedObjectPath, OwnedObjectPath) =
                reply.body().deserialize().map_err(fail)?;
            Ok(Some(Attempt {
                ssid,
                active,
                created: Some(created),
            }))
        }
    }
}

async fn get<T: TryFrom<OwnedVariant>>(
    conn: &Connection,
    path: &str,
    iface: &str,
    name: &str,
) -> zbus::Result<T>
where
    T::Error: Into<zbus::Error>,
{
    let reply = conn
        .call_method(
            Some(NM),
            path,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(iface, name),
        )
        .await?;
    let value: OwnedVariant = reply.body().deserialize()?;
    T::try_from(value).map_err(Into::into)
}

/// NetworkManager's first Wi-Fi device.
async fn wifi_device(conn: &Connection) -> zbus::Result<Option<OwnedObjectPath>> {
    let reply = conn
        .call_method(Some(NM), NM_PATH, Some(NM), "GetDevices", &())
        .await?;
    let devices: Vec<OwnedObjectPath> = reply.body().deserialize()?;
    for d in devices {
        if get::<u32>(conn, d.as_str(), DEVICE, "DeviceType").await.ok() == Some(TYPE_WIFI) {
            return Ok(Some(d));
        }
    }
    Ok(None)
}

/// Ask for a fresh scan (NetworkManager refuses one too soon after the last: fine).
async fn scan(conn: &Connection, dev: &OwnedObjectPath) {
    let options: HashMap<&str, Variant> = HashMap::new();
    if let Err(e) = conn
        .call_method(Some(NM), dev.as_str(), Some(WIRELESS), "RequestScan", &(options,))
        .await
    {
        log::debug!("wifi: no scan now ({e})");
    }
}

async fn delete(conn: &Connection, c: &OwnedObjectPath) {
    let iface = "org.freedesktop.NetworkManager.Settings.Connection";
    if let Err(e) = conn
        .call_method(Some(NM), c.as_str(), Some(iface), "Delete", &())
        .await
    {
        log::warn!("wifi: cannot delete connection {}: {e}", c.as_str());
    }
}

type Settings = HashMap<String, HashMap<String, OwnedVariant>>;

/// The saved Wi-Fi connections by network name.
async fn saved_networks(conn: &Connection) -> HashMap<String, OwnedObjectPath> {
    let mut found = HashMap::new();
    let iface = "org.freedesktop.NetworkManager.Settings";
    let Ok(reply) = conn
        .call_method(Some(NM), SETTINGS_PATH, Some(iface), "ListConnections", &())
        .await
    else {
        return found;
    };
    let Ok(list) = reply.body().deserialize::<Vec<OwnedObjectPath>>() else {
        return found;
    };
    for c in list {
        let Ok(reply) = conn
            .call_method(
                Some(NM),
                c.as_str(),
                Some("org.freedesktop.NetworkManager.Settings.Connection"),
                "GetSettings",
                &(),
            )
            .await
        else {
            continue;
        };
        let Ok(settings) = reply.body().deserialize::<Settings>() else {
            continue;
        };
        if let Some(ssid) = settings
            .get("802-11-wireless")
            .and_then(|w| w.get("ssid"))
            .and_then(|v| v.try_clone().ok())
            .and_then(|v| Vec::<u8>::try_from(v).ok())
        {
            found.insert(String::from_utf8_lossy(&ssid).into_owned(), c);
        }
    }
    found
}

/// One access point as NetworkManager describes it.
struct ApInfo {
    path: OwnedObjectPath,
    ssid: String,
    strength: u8,
    security: Security,
}

async fn access_point(conn: &Connection, path: OwnedObjectPath) -> Option<ApInfo> {
    let p = path.as_str();
    let ssid: Vec<u8> = get(conn, p, AP, "Ssid").await.ok()?;
    let strength: u8 = get(conn, p, AP, "Strength").await.unwrap_or(0);
    let flags: u32 = get(conn, p, AP, "Flags").await.unwrap_or(0);
    let wpa: u32 = get(conn, p, AP, "WpaFlags").await.unwrap_or(0);
    let rsn: u32 = get(conn, p, AP, "RsnFlags").await.unwrap_or(0);
    let ssid = String::from_utf8_lossy(&ssid).into_owned();
    // Hidden networks have no name to show.
    (!ssid.is_empty()).then(|| ApInfo {
        path,
        ssid,
        strength,
        security: security(flags, wpa, rsn),
    })
}

/// NM_802_11_AP_FLAGS_PRIVACY and the key management bits of the WPA/RSN flags.
fn security(flags: u32, wpa: u32, rsn: u32) -> Security {
    const PSK: u32 = 0x100;
    const EAP: u32 = 0x200;
    const SAE: u32 = 0x400;
    let both = wpa | rsn;
    if both & EAP != 0 {
        Security::Other
    } else if both & PSK != 0 {
        Security::Psk
    } else if rsn & SAE != 0 {
        Security::Sae
    } else if flags & 1 != 0 {
        // WEP.
        Security::Other
    } else {
        Security::Open
    }
}

async fn access_points(conn: &Connection, dev: &OwnedObjectPath) -> zbus::Result<Vec<ApInfo>> {
    let paths: Vec<OwnedObjectPath> = get(conn, dev.as_str(), WIRELESS, "AccessPoints").await?;
    let mut aps = Vec::with_capacity(paths.len());
    for p in paths {
        if let Some(ap) = access_point(conn, p).await {
            aps.push(ap);
        }
    }
    Ok(aps)
}

/// The strongest access point of network `ssid`.
async fn best_ap(
    conn: &Connection,
    dev: &OwnedObjectPath,
    ssid: &str,
) -> zbus::Result<(OwnedObjectPath, Security)> {
    access_points(conn, dev)
        .await?
        .into_iter()
        .filter(|a| a.ssid == ssid)
        .max_by_key(|a| a.strength)
        .map(|a| (a.path, a.security))
        .ok_or_else(|| zbus::Error::Failure(format!("network {ssid} is gone")))
}

async fn read(
    conn: &Connection,
    dev: &OwnedObjectPath,
    saved: &HashMap<String, OwnedObjectPath>,
) -> zbus::Result<WifiState> {
    let enabled: bool = get(conn, NM_PATH, NM, "WirelessEnabled").await?;
    let mut state = WifiState {
        read: true,
        device: true,
        enabled,
        ..WifiState::default()
    };
    if !enabled {
        return Ok(state);
    }
    let active: OwnedObjectPath = get(conn, dev.as_str(), WIRELESS, "ActiveAccessPoint")
        .await
        .unwrap_or_else(|_| OwnedObjectPath::try_from("/").expect("valid path"));
    let aps = access_points(conn, dev).await?;
    let active_ssid = aps.iter().find(|a| a.path == active).map(|a| a.ssid.clone());
    state.networks = networks(aps, active_ssid.as_deref(), |s| saved.contains_key(s));
    let dev_state: u32 = get(conn, dev.as_str(), DEVICE, "State").await.unwrap_or(0);
    // Prepare .. secondaries: on its way to the active access point.
    if (40..100).contains(&dev_state)
        && let Some(ssid) = active_ssid
    {
        state.phase = Phase::Connecting(ssid);
    }
    Ok(state)
}

/// One row per network name (its strongest access point): the active one first, then the
/// saved ones, then by signal.
fn networks(aps: Vec<ApInfo>, active: Option<&str>, saved: impl Fn(&str) -> bool) -> Vec<Network> {
    let mut by_name: Vec<Network> = Vec::new();
    for ap in aps {
        match by_name.iter_mut().find(|n| n.ssid == ap.ssid) {
            Some(n) => n.strength = n.strength.max(ap.strength),
            None => by_name.push(Network {
                saved: saved(&ap.ssid),
                active: active == Some(ap.ssid.as_str()),
                ssid: ap.ssid,
                strength: ap.strength,
                security: ap.security,
            }),
        }
    }
    by_name.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then(b.saved.cmp(&a.saved))
            .then(b.strength.cmp(&a.strength))
            .then(a.ssid.cmp(&b.ssid))
    });
    by_name.truncate(MAX_NETWORKS);
    by_name
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ap(ssid: &str, strength: u8) -> ApInfo {
        ApInfo {
            path: OwnedObjectPath::try_from("/ap").expect("a valid path"),
            ssid: ssid.into(),
            strength,
            security: Security::Psk,
        }
    }

    #[test]
    fn security_from_flags() {
        assert_eq!(security(0, 0, 0), Security::Open);
        assert_eq!(security(1, 0, 0x188), Security::Psk);
        assert_eq!(security(1, 0, 0x400), Security::Sae);
        // WPA2/WPA3 transition: the password works with WPA2.
        assert_eq!(security(1, 0, 0x500), Security::Psk);
        assert_eq!(security(1, 0, 0x200), Security::Other);
        assert_eq!(security(1, 0, 0), Security::Other);
    }

    #[test]
    fn one_row_per_name_in_order() {
        let aps = vec![
            ap("Cafe", 80),
            ap("Home", 40),
            ap("Cafe", 90),
            ap("Neighbour", 70),
            ap("Office", 30),
        ];
        let list = networks(aps, Some("Office"), |s| s == "Home");
        let names: Vec<&str> = list.iter().map(|n| n.ssid.as_str()).collect();
        assert_eq!(names, ["Office", "Home", "Cafe", "Neighbour"]);
        assert_eq!(list[2].strength, 90);
        assert!(list[0].active && !list[1].active);
        assert!(list[1].saved);
    }
}
