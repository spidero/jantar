//! Wi-Fi and VPN for the network popup: the networks NetworkManager sees, connecting (a
//! new network is saved as a NetworkManager connection, its password with it),
//! disconnecting and switching Wi-Fi on and off; NetworkManager's VPN connections
//! (WireGuard and its VPN plugins), turned on and off, connecting by themselves or not,
//! removed, and a WireGuard file added ([`import_wireguard`]).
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
const SETTINGS: &str = "org.freedesktop.NetworkManager.Settings";
const SETTINGS_CONN: &str = "org.freedesktop.NetworkManager.Settings.Connection";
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VpnLink {
    Off,
    Connecting,
    On,
}

/// A VPN connection of NetworkManager.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vpn {
    /// Its settings object.
    pub path: String,
    pub name: String,
    pub wireguard: bool,
    /// Connects by itself (NetworkManager's autoconnect).
    pub auto: bool,
    pub link: VpnLink,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WifiState {
    /// Not read yet: the popup says it is looking.
    pub read: bool,
    /// NetworkManager answers (the VPN list is its).
    pub nm: bool,
    /// NetworkManager manages a Wi-Fi device.
    pub device: bool,
    pub enabled: bool,
    pub networks: Vec<Network>,
    pub phase: Phase,
    pub vpns: Vec<Vpn>,
    /// The VPN whose last start failed.
    pub vpn_failed: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Enable(bool),
    Connect { ssid: String, password: Option<String> },
    Disconnect,
    VpnUp(String),
    VpnDown(String),
    VpnAuto(String, bool),
    VpnRemove(String),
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
    let dev = wifi_device(&conn).await?;
    if dev.is_none() {
        log::info!("wifi: NetworkManager has no Wi-Fi device");
    }
    // NetworkManager's signals: properties changed, and connections updated or removed
    // (their settings, read once, are read again then).
    let rule = MatchRule::builder().msg_type(Type::Signal).sender(NM).build()?;
    let mut changes = Changes {
        stream: MessageStream::for_match_rule(rule, &conn, None).await?,
        any: false,
        connections: Vec::new(),
    };
    if let Some(dev) = &dev {
        changes.during(scan(&conn, dev)).await;
    }
    let mut saved = changes.during(saved_networks(&conn)).await;
    let mut attempt: Option<Attempt> = None;
    let mut failed: Option<(String, bool)> = None;
    let mut known = VpnCache::new();
    let mut vpn_attempt: Option<(String, OwnedObjectPath)> = None;
    let mut vpn_failed: Option<String> = None;
    let mut last = None;
    loop {
        changes.settle(&mut known);
        let state = changes.during(read(&conn, dev.as_ref(), &saved)).await;
        let mut state = state.unwrap_or_else(|e| {
            log::info!("wifi: cannot read the networks ({e})");
            WifiState {
                read: true,
                ..WifiState::default()
            }
        });
        state.nm = true;
        state.vpns = changes.during(vpns(&conn, &mut known)).await;
        if let Some((path, active)) = &vpn_attempt {
            let ac: zbus::Result<u32> = changes.during(get(&conn, active.as_str(), ACTIVE, "State")).await;
            match ac {
                Ok(0 | 1) => {}
                Ok(2) => {
                    log::info!("vpn: {path} connected");
                    vpn_attempt = None;
                }
                _ => {
                    log::info!("vpn: {path} did not connect");
                    vpn_failed = Some(path.clone());
                    vpn_attempt = None;
                }
            }
        }
        state.vpn_failed = vpn_failed.clone();
        if let Some(a) = &attempt {
            let ac: zbus::Result<u32> = changes
                .during(get(&conn, a.active.as_str(), ACTIVE, "State"))
                .await;
            match ac {
                // Activating.
                Ok(0 | 1) => state.phase = Phase::Connecting(a.ssid.clone()),
                Ok(2) => {
                    log::info!("wifi: connected to {}", a.ssid);
                    attempt = None;
                    saved = changes.during(saved_networks(&conn)).await;
                    state = changes
                        .during(read(&conn, dev.as_ref(), &saved))
                        .await
                        .map(|s| keep_vpn(s, &state))
                        .unwrap_or(state);
                }
                // Deactivating, deactivated, or gone.
                _ => {
                    let reason: (u32, u32) = match &dev {
                        Some(dev) => changes
                            .during(get(&conn, dev.as_str(), DEVICE, "StateReason"))
                            .await
                            .unwrap_or_default(),
                        None => (0, 0),
                    };
                    // NO_SECRETS, SUPPLICANT_DISCONNECT: the password.
                    let password = matches!(reason.1, 7 | 8);
                    log::info!("wifi: connecting to {} failed (reason {})", a.ssid, reason.1);
                    if let Some(c) = &a.created {
                        changes.during(delete(&conn, c)).await;
                        saved = changes.during(saved_networks(&conn)).await;
                    }
                    failed = Some((a.ssid.clone(), password));
                    attempt = None;
                    state = changes
                        .during(read(&conn, dev.as_ref(), &saved))
                        .await
                        .map(|s| keep_vpn(s, &state))
                        .unwrap_or(state);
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
                "wifi: {} networks, on {}, {:?}; vpn: {:?}",
                state.networks.len(),
                state.enabled,
                state.phase,
                state
                    .vpns
                    .iter()
                    .map(|v| (v.name.as_str(), v.link, v.auto))
                    .collect::<Vec<_>>()
            );
            if tx.send(state.clone()).is_err() {
                return Ok(());
            }
            last = Some(state);
        }
        // Something changed meanwhile: read again, unless a command waits.
        let cmd = if changes.any {
            match rx.next().now_or_never() {
                Some(cmd) => cmd,
                None => continue,
            }
        } else {
            match select(rx.next(), changes.stream.next()).await {
                Either::Left((cmd, _)) => cmd,
                Either::Right((None, _)) => return Ok(()),
                Either::Right((Some(msg), _)) => {
                    changes.note(msg);
                    continue;
                }
            }
        };
        let Some(cmd) = cmd else { return Ok(()) };
        if is_vpn(&cmd) {
            vpn_failed = None;
            // Stopped while connecting: a cancel, not a failure.
            if let Cmd::VpnDown(path) | Cmd::VpnRemove(path) = &cmd
                && vpn_attempt.as_ref().is_some_and(|(p, _)| p == path)
            {
                vpn_attempt = None;
            }
            match changes.during(vpn_command(&conn, &mut known, cmd)).await {
                Ok(Some(started)) => vpn_attempt = Some(started),
                Ok(None) => {}
                Err((path, e)) => {
                    log::warn!("vpn: {e}");
                    vpn_failed = path;
                }
            }
        } else {
            failed = None;
            let Some(dev) = &dev else { continue };
            match changes.during(command(&conn, dev, &saved, cmd)).await {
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
        // Handled by vpn_command.
        Cmd::VpnUp(_) | Cmd::VpnDown(_) | Cmd::VpnAuto(..) | Cmd::VpnRemove(_) => Ok(None),
    }
}

/// NetworkManager's signals, and what came while something else was awaited.
struct Changes {
    stream: MessageStream,
    any: bool,
    /// Connections whose settings changed, or which went away: to be read again.
    connections: Vec<String>,
}

impl Changes {
    /// Await `work` and keep taking the signals meanwhile: zbus stops reading the socket
    /// (replies included) once a stream's queue is full, e.g. during a scan with many access
    /// points.
    async fn during<T>(&mut self, work: impl Future<Output = T>) -> T {
        futures_util::pin_mut!(work);
        loop {
            match select(work.as_mut(), self.stream.next()).await {
                Either::Left((done, _)) => return done,
                Either::Right((Some(msg), _)) => self.note(msg),
                Either::Right((None, _)) => return work.await,
            }
        }
    }

    fn note(&mut self, msg: zbus::Result<zbus::Message>) {
        self.any = true;
        let Ok(msg) = msg else { return };
        let header = msg.header();
        if header.interface().is_some_and(|i| i.as_str() == SETTINGS_CONN)
            && let Some(path) = header.path()
        {
            self.connections.push(path.to_string());
        }
    }

    /// Everything is about to be read again: what came until now is dealt with.
    fn settle(&mut self, known: &mut VpnCache) {
        while let Some(Some(msg)) = self.stream.next().now_or_never() {
            self.note(msg);
        }
        self.any = false;
        for path in self.connections.drain(..) {
            known.remove(&path);
        }
    }
}

fn is_vpn(cmd: &Cmd) -> bool {
    matches!(
        cmd,
        Cmd::VpnUp(_) | Cmd::VpnDown(_) | Cmd::VpnAuto(..) | Cmd::VpnRemove(_)
    )
}

/// A re-read Wi-Fi state with the VPN part of the one before it.
fn keep_vpn(mut fresh: WifiState, before: &WifiState) -> WifiState {
    fresh.nm = before.nm;
    fresh.vpns.clone_from(&before.vpns);
    fresh.vpn_failed.clone_from(&before.vpn_failed);
    fresh
}

/// What the settings of each connection say, by its path: (name, WireGuard, connects by
/// itself) for a VPN, None for any other (not asked again).
type VpnCache = HashMap<String, Option<(String, bool, bool)>>;

/// The VPN connections, by name, with their state now.
async fn vpns(conn: &Connection, known: &mut VpnCache) -> Vec<Vpn> {
    let Ok(reply) = conn
        .call_method(Some(NM), SETTINGS_PATH, Some(SETTINGS), "ListConnections", &())
        .await
    else {
        return Vec::new();
    };
    let Ok(list) = reply.body().deserialize::<Vec<OwnedObjectPath>>() else {
        return Vec::new();
    };
    known.retain(|p, _| list.iter().any(|c| c.as_str() == p));
    for c in &list {
        if known.contains_key(c.as_str()) {
            continue;
        }
        let Some(settings) = connection_settings(conn, c.as_str()).await else {
            continue;
        };
        known.insert(c.to_string(), vpn_of(&settings));
    }
    // Active connections: their settings object and state.
    let mut links: HashMap<String, VpnLink> = HashMap::new();
    let active: Vec<OwnedObjectPath> = get(conn, NM_PATH, NM, "ActiveConnections")
        .await
        .unwrap_or_default();
    for a in active {
        let Ok(c) = get::<OwnedObjectPath>(conn, a.as_str(), ACTIVE, "Connection").await else {
            continue;
        };
        let state: u32 = get(conn, a.as_str(), ACTIVE, "State").await.unwrap_or(0);
        let link = match state {
            1 => VpnLink::Connecting,
            2 => VpnLink::On,
            _ => VpnLink::Off,
        };
        links.insert(c.to_string(), link);
    }
    let mut out: Vec<Vpn> = known
        .iter()
        .filter_map(|(path, v)| {
            let (name, wireguard, auto) = v.as_ref()?;
            Some(Vpn {
                path: path.clone(),
                name: name.clone(),
                wireguard: *wireguard,
                auto: *auto,
                link: links.get(path).copied().unwrap_or(VpnLink::Off),
            })
        })
        .collect();
    out.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.path.cmp(&b.path))
    });
    out
}

async fn connection_settings(conn: &Connection, path: &str) -> Option<Settings> {
    let reply = conn
        .call_method(Some(NM), path, Some(SETTINGS_CONN), "GetSettings", &())
        .await
        .ok()?;
    reply.body().deserialize::<Settings>().ok()
}

/// A connection's settings: (name, WireGuard, connects by itself) when it is a VPN.
fn vpn_of(settings: &Settings) -> Option<(String, bool, bool)> {
    let c = settings.get("connection")?;
    let text = |k: &str| {
        c.get(k)
            .and_then(|v| v.try_clone().ok())
            .and_then(|v| String::try_from(v).ok())
    };
    let kind = text("type")?;
    if kind != "wireguard" && kind != "vpn" {
        return None;
    }
    // Missing: NetworkManager's default, on.
    let auto = c
        .get("autoconnect")
        .and_then(|v| v.try_clone().ok())
        .and_then(|v| bool::try_from(v).ok())
        .unwrap_or(true);
    Some((text("id").unwrap_or_default(), kind == "wireguard", auto))
}

/// Carry out a VPN command; (its path, the active connection) when it started one. An
/// error names the VPN it was about.
async fn vpn_command(
    conn: &Connection,
    known: &mut VpnCache,
    cmd: Cmd,
) -> Result<Option<(String, OwnedObjectPath)>, (Option<String>, zbus::Error)> {
    let root = || OwnedObjectPath::try_from("/").expect("a valid path");
    match cmd {
        Cmd::VpnUp(path) => {
            log::info!("vpn: starting {path}");
            let fail = |e| (Some(path.clone()), e);
            let c = OwnedObjectPath::try_from(path.as_str()).map_err(fail)?;
            let reply = conn
                .call_method(
                    Some(NM),
                    NM_PATH,
                    Some(NM),
                    "ActivateConnection",
                    &(c, root(), root()),
                )
                .await
                .map_err(fail)?;
            let active: OwnedObjectPath = reply.body().deserialize().map_err(fail)?;
            Ok(Some((path, active)))
        }
        Cmd::VpnDown(path) => {
            log::info!("vpn: stopping {path}");
            let active: Vec<OwnedObjectPath> = get(conn, NM_PATH, NM, "ActiveConnections")
                .await
                .unwrap_or_default();
            for a in active {
                let c: Option<OwnedObjectPath> = get(conn, a.as_str(), ACTIVE, "Connection").await.ok();
                if c.is_some_and(|c| c.as_str() == path) {
                    conn.call_method(Some(NM), NM_PATH, Some(NM), "DeactivateConnection", &(a,))
                        .await
                        .map_err(|e| (Some(path.clone()), e))?;
                }
            }
            Ok(None)
        }
        Cmd::VpnAuto(path, on) => {
            log::info!("vpn: {path} connects by itself: {on}");
            let fail = |e| (Some(path.clone()), e);
            let mut settings = connection_settings(conn, &path)
                .await
                .ok_or_else(|| fail(zbus::Error::Failure("no settings".into())))?;
            // Update replaces the whole connection; settings without secrets keep the
            // ones NetworkManager has (the WireGuard key), so they never pass through here.
            if let Some(c) = settings.get_mut("connection") {
                c.insert("autoconnect".into(), OwnedVariant::from(on));
            }
            conn.call_method(
                Some(NM),
                path.as_str(),
                Some(SETTINGS_CONN),
                "Update",
                &(settings,),
            )
            .await
            .map_err(fail)?;
            known.remove(&path);
            Ok(None)
        }
        Cmd::VpnRemove(path) => {
            log::info!("vpn: removing {path}");
            conn.call_method(Some(NM), path.as_str(), Some(SETTINGS_CONN), "Delete", &())
                .await
                .map_err(|e| (Some(path.clone()), e))?;
            known.remove(&path);
            Ok(None)
        }
        other => Err((
            None,
            zbus::Error::Failure(format!("not a VPN command: {other:?}")),
        )),
    }
}

/// Why a WireGuard file was not added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportError {
    /// It cannot be read, or is too large to be one.
    Read(String),
    NotWireguard(crate::wireguard::WgError),
    /// NetworkManager is missing or refused it.
    NetworkManager(String),
}

/// Add the WireGuard configuration in `file` as a NetworkManager connection named after
/// the file, connecting by itself only with `auto`; its name. Blocks (run it in a thread).
pub fn import_wireguard(file: &std::path::Path, auto: bool) -> Result<(String, Vec<String>), ImportError> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(file)
        .and_then(|f| f.take(crate::wireguard::MAX_FILE + 1).read_to_string(&mut text))
        .map_err(|e| ImportError::Read(e.to_string()))?;
    if text.len() as u64 > crate::wireguard::MAX_FILE {
        return Err(ImportError::Read("too large".into()));
    }
    let config = crate::wireguard::parse(&text).map_err(ImportError::NotWireguard)?;
    drop(text);
    let stem = file
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ifname = crate::wireguard::interface_name(&stem);
    zbus::block_on(async {
        let conn = Connection::system()
            .await
            .map_err(|e| ImportError::NetworkManager(e.to_string()))?;
        // A second file of the same name gets a number.
        let mut known = VpnCache::new();
        let names: Vec<String> = vpns(&conn, &mut known)
            .await
            .into_iter()
            .map(|v| v.name)
            .collect();
        let base = if stem.trim().is_empty() {
            ifname.clone()
        } else {
            stem.trim().to_owned()
        };
        let mut id = base.clone();
        let mut n = 2;
        while names.contains(&id) {
            id = format!("{base} ({n})");
            n += 1;
        }
        let ifname = crate::wireguard::free_interface(&ifname, &interfaces(&conn).await);
        let settings = crate::wireguard::settings(&config, &id, &ifname, auto);
        conn.call_method(
            Some(NM),
            SETTINGS_PATH,
            Some(SETTINGS),
            "AddConnection",
            &(settings,),
        )
        .await
        .map_err(|e| ImportError::NetworkManager(e.to_string()))?;
        log::info!("vpn: WireGuard connection {id} added (interface {ifname}, by itself: {auto})");
        Ok((id, config.ignored.clone()))
    })
}

/// The interface names in use: the computer's now, and those of NetworkManager's connections.
async fn interfaces(conn: &Connection) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir("/sys/class/net")
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect();
    let Ok(reply) = conn
        .call_method(Some(NM), SETTINGS_PATH, Some(SETTINGS), "ListConnections", &())
        .await
    else {
        return names;
    };
    for c in reply
        .body()
        .deserialize::<Vec<OwnedObjectPath>>()
        .unwrap_or_default()
    {
        let name = connection_settings(conn, c.as_str())
            .await
            .and_then(|mut s| s.get_mut("connection")?.remove("interface-name"))
            .and_then(|v| String::try_from(v).ok());
        names.extend(name);
    }
    names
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
    dev: Option<&OwnedObjectPath>,
    saved: &HashMap<String, OwnedObjectPath>,
) -> zbus::Result<WifiState> {
    let Some(dev) = dev else {
        return Ok(WifiState {
            read: true,
            ..WifiState::default()
        });
    };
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

    /// Against the computer's own NetworkManager: a WireGuard file added, set to connect
    /// by itself (NetworkManager keeps the key it was not sent), then removed.
    #[test]
    #[ignore = "adds a connection to this computer's NetworkManager (then removes it)"]
    fn real_networkmanager() {
        // The key from WireGuard's documentation: made up, not a secret.
        let dir = std::env::temp_dir().join(format!("jantar-wg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a temporary folder");
        let file = dir.join("jantar-test.conf");
        let key = "yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=";
        std::fs::write(
            &file,
            format!(
                "[Interface]\nPrivateKey = {key}\nAddress = 10.99.0.2/32\nDNS = 10.99.0.1, fd00:99::1\n\n\
                 [Peer]\nPublicKey = xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=\n\
                 AllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = 192.0.2.1:51820\n"
            ),
        )
        .expect("the file written");
        // A full tunnel with only an IPv4 address: the IPv6 server is left out.
        let (name, left_out) = import_wireguard(&file, false).expect("added");
        assert_eq!(left_out, vec!["DNS fd00:99::1"]);
        std::fs::remove_dir_all(&dir).expect("the folder removed");
        zbus::block_on(async {
            let conn = Connection::system().await.expect("the system bus");
            let mut known = VpnCache::new();
            let v = vpns(&conn, &mut known)
                .await
                .into_iter()
                .find(|v| v.name == name)
                .expect("listed");
            assert!(v.wireguard && !v.auto && v.link == VpnLink::Off);
            let changed = vpn_command(&conn, &mut known, Cmd::VpnAuto(v.path.clone(), true)).await;
            let secrets = conn
                .call_method(
                    Some(NM),
                    v.path.as_str(),
                    Some(SETTINGS_CONN),
                    "GetSecrets",
                    &("wireguard",),
                )
                .await
                .ok()
                .and_then(|r| r.body().deserialize::<Settings>().ok());
            let settings = connection_settings(&conn, &v.path).await.expect("its settings");
            let _ = conn
                .call_method(Some(NM), v.path.as_str(), Some(SETTINGS_CONN), "Delete", &())
                .await;
            assert!(changed.is_ok());
            assert_eq!(vpn_of(&settings), Some((name.clone(), true, true)));
            // IPv6 stays on the tunnel; its DNS server comes first, for every lookup.
            let method = format!("{:?}", settings["ipv6"]["method"]);
            assert!(method.contains("link-local"), "{method}");
            assert_eq!(
                format!("{:?}", settings["ipv4"]["dns-priority"]),
                format!("{:?}", OwnedVariant::from(-50i32))
            );
            assert!(format!("{:?}", settings["ipv4"]["dns-search"]).contains('~'));
            let peers = format!("{:?}", settings["wireguard"]["peers"]);
            assert!(peers.contains("192.0.2.1:51820"), "{peers}");
            let kept = secrets
                .and_then(|s| s.get("wireguard")?.get("private-key")?.try_clone().ok())
                .and_then(|v| String::try_from(v).ok());
            assert!(kept.as_deref() == Some(key), "the key was not kept");
        });
    }
}
