//! Bluetooth (BlueZ over D-Bus) for the panel's Bluetooth widget and its popup: the
//! adapter's state, the devices it knows or finds, pairing, connecting, disconnecting,
//! forgetting, and switching the adapter on and off.
//!
//! A thread runs while a panel shows the widget. It reads BlueZ's objects again whenever
//! BlueZ sends a signal (no polling) and sends the state to the event loop when it
//! differs. It never starts bluetoothd: while BlueZ is not on the bus it waits for it to
//! appear. Devices are searched for only while the popup asks for it (`Cmd::Scan`).
//!
//! Pairing registers no agent: devices that pair without a code (headphones, speakers,
//! mice, most game pads) pair here; the rest need a code shown or typed, and pairing
//! them fails with a message pointing to the Bluetooth settings program.

use std::collections::HashMap;

use futures_channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures_util::future::{Either, select};
use futures_util::{FutureExt, StreamExt};
use smithay_client_toolkit::reexports::calloop::channel::Sender;
use zbus::{Connection, MatchRule, MessageStream, OwnedObjectPath, OwnedVariant, Variant, message::Type};

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const BATTERY: &str = "org.bluez.Battery1";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// The most devices the popup lists.
const MAX_DEVICES: usize = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// BlueZ's object for it.
    pub path: String,
    pub name: String,
    /// BlueZ's icon name (audio-headset, input-mouse, phone…).
    pub icon: String,
    pub paired: bool,
    pub connected: bool,
    /// Its battery, when it reports one.
    pub battery: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Idle,
    /// Connecting to (or pairing with) this device.
    Connecting(String),
    /// The last attempt with this device failed; `pairing`: it was pairing.
    Failed { path: String, pairing: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BtState {
    /// Read at least once (until then the popup says it is looking).
    pub read: bool,
    /// BlueZ has an adapter: the widget shows only then.
    pub adapter: bool,
    pub powered: bool,
    /// Connected and paired devices first, then the ones found by the search.
    pub devices: Vec<Device>,
    pub phase: Phase,
}

impl BtState {
    /// Some device is connected (the widget shows it).
    pub fn connected(&self) -> bool {
        self.devices.iter().any(|d| d.connected)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Power(bool),
    /// Search for devices (while the popup is open) or stop.
    Scan(bool),
    /// Connect (pairing first when it is not paired).
    Connect(String),
    Disconnect(String),
    /// Unpair and forget it.
    Forget(String),
}

/// Sends commands to the thread; dropping every copy ends it.
#[derive(Clone)]
pub struct Control(UnboundedSender<Cmd>);

impl Control {
    pub fn send(&self, cmd: Cmd) {
        let _ = self.0.unbounded_send(cmd);
    }
}

/// Start the thread; states go to `tx`.
pub fn start(tx: Sender<BtState>) -> Option<Control> {
    let (cmds, rx) = unbounded();
    let spawned = std::thread::Builder::new()
        .name("jantar-bluetooth".into())
        .spawn(move || {
            if let Err(e) = zbus::block_on(run(&tx, rx)) {
                log::info!("bluetooth: the system bus is not reachable ({e})");
            }
        });
    match spawned {
        Ok(_) => Some(Control(cmds)),
        Err(e) => {
            log::warn!("bluetooth: cannot start the thread: {e}");
            None
        }
    }
}

type Props = HashMap<String, OwnedVariant>;
type Objects = HashMap<OwnedObjectPath, HashMap<String, Props>>;

async fn run(tx: &Sender<BtState>, mut rx: UnboundedReceiver<Cmd>) -> zbus::Result<()> {
    let conn = Connection::system().await?;
    let signals = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(BLUEZ)
        .build()?;
    let owner = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender("org.freedesktop.DBus")
        .interface("org.freedesktop.DBus")
        .member("NameOwnerChanged")
        .arg(0, BLUEZ)
        .build()?;
    let mut events = futures_util::stream::select(
        MessageStream::for_match_rule(signals, &conn, None).await?,
        MessageStream::for_match_rule(owner, &conn, None).await?,
    );
    // The popup wants a search, and whether one was asked for (on `adapter`).
    let mut scan = false;
    let mut searching = false;
    let mut phase = Phase::Idle;
    let mut last: Option<BtState> = None;
    let mut adapter: Option<String> = None;
    loop {
        let (state, path) = read(&conn).await;
        let state = BtState {
            phase: phase.clone(),
            ..state
        };
        // Search while the popup is open and the adapter is on (it may be switched on,
        // or appear, while the popup is open).
        let want = scan && state.powered;
        if path != adapter {
            adapter = path;
            searching = false;
        }
        if want != searching {
            discover(&conn, adapter.as_deref(), want).await;
            searching = want;
        }
        if last.as_ref() != Some(&state) {
            log::debug!(
                "bluetooth: adapter {} powered {} devices {} phase {:?}",
                state.adapter,
                state.powered,
                state.devices.len(),
                state.phase
            );
            if tx.send(state.clone()).is_err() {
                return Ok(());
            }
            last = Some(state);
        }
        match select(rx.next(), events.next()).await {
            Either::Left((None, _)) | Either::Right((None, _)) => return Ok(()),
            Either::Right((Some(_), _)) => {
                // A burst of signals (a search reports signal strengths often): read once.
                while let Some(Some(_)) = events.next().now_or_never() {}
            }
            Either::Left((Some(cmd), _)) => {
                log::info!("bluetooth: {cmd:?}");
                if let Cmd::Scan(on) = cmd {
                    scan = on;
                    continue;
                }
                let Some(at) = adapter.as_deref() else { continue };
                match cmd {
                    Cmd::Power(on) => set(&conn, at, ADAPTER, "Powered", on).await,
                    Cmd::Scan(_) => {}
                    Cmd::Connect(path) => {
                        phase = Phase::Connecting(path.clone());
                        if let Some(state) = last.as_mut() {
                            state.phase = phase.clone();
                            let _ = tx.send(state.clone());
                        }
                        let paired = last
                            .as_ref()
                            .and_then(|s| s.devices.iter().find(|d| d.path == path))
                            .is_some_and(|d| d.paired);
                        phase = match connect(&conn, &path, paired).await {
                            Ok(()) => Phase::Idle,
                            Err(pairing) => Phase::Failed { path, pairing },
                        };
                    }
                    Cmd::Disconnect(path) => {
                        phase = Phase::Idle;
                        if let Err(e) = call(&conn, &path, DEVICE, "Disconnect").await {
                            log::info!("bluetooth: disconnecting {path}: {e}");
                        }
                    }
                    Cmd::Forget(path) => {
                        phase = Phase::Idle;
                        let device = OwnedObjectPath::try_from(path.as_str())?;
                        if let Err(e) = conn
                            .call_method(Some(BLUEZ), at, Some(ADAPTER), "RemoveDevice", &(device,))
                            .await
                        {
                            log::info!("bluetooth: forgetting {path}: {e}");
                        }
                    }
                }
            }
        }
    }
}

/// Pair (when needed), trust and connect; Err(pairing) when it fails.
async fn connect(conn: &Connection, path: &str, paired: bool) -> Result<(), bool> {
    if !paired {
        if let Err(e) = call(conn, path, DEVICE, "Pair").await {
            // Paired meanwhile (e.g. by the device itself) is fine.
            if !matches!(&e, zbus::Error::MethodError(n, ..) if n.as_str().ends_with("AlreadyExists")) {
                log::info!("bluetooth: pairing with {path} failed: {e}");
                return Err(true);
            }
        }
        log::info!("bluetooth: paired with {path}");
        // Trusted: it may connect by itself later (headphones switched on).
        set(conn, path, DEVICE, "Trusted", true).await;
    }
    match call(conn, path, DEVICE, "Connect").await {
        Ok(()) => {
            log::info!("bluetooth: connected to {path}");
            Ok(())
        }
        Err(e) => {
            log::info!("bluetooth: connecting to {path} failed: {e}");
            Err(false)
        }
    }
}

async fn call(conn: &Connection, path: &str, iface: &str, method: &str) -> zbus::Result<()> {
    conn.call_method(Some(BLUEZ), path, Some(iface), method, &())
        .await
        .map(drop)
}

async fn set(conn: &Connection, path: &str, iface: &str, name: &str, value: bool) {
    if let Err(e) = conn
        .call_method(
            Some(BLUEZ),
            path,
            Some(PROPERTIES),
            "Set",
            &(iface, name, Variant::from(value)),
        )
        .await
    {
        log::info!("bluetooth: setting {name} on {path}: {e}");
    }
}

/// Start or stop the search for devices.
async fn discover(conn: &Connection, adapter: Option<&str>, on: bool) {
    let Some(at) = adapter else { return };
    let method = if on { "StartDiscovery" } else { "StopDiscovery" };
    if let Err(e) = call(conn, at, ADAPTER, method).await {
        // "Already in progress", "No discovery started": nothing to do.
        log::debug!("bluetooth: {method}: {e}");
    }
}

/// BlueZ's state and its adapter's object (none while BlueZ is not running: it is
/// never started from here).
async fn read(conn: &Connection) -> (BtState, Option<String>) {
    let none = BtState {
        read: true,
        ..BtState::default()
    };
    let running: bool = match conn
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "NameHasOwner",
            &(BLUEZ,),
        )
        .await
    {
        Ok(reply) => reply.body().deserialize().unwrap_or(false),
        Err(_) => false,
    };
    if !running {
        return (none, None);
    }
    let objects: Objects = match conn
        .call_method(
            Some(BLUEZ),
            "/",
            Some("org.freedesktop.DBus.ObjectManager"),
            "GetManagedObjects",
            &(),
        )
        .await
        .and_then(|r| r.body().deserialize())
    {
        Ok(o) => o,
        Err(e) => {
            log::info!("bluetooth: cannot read BlueZ ({e})");
            return (none, None);
        }
    };
    state(&objects)
}

fn prop<T: TryFrom<OwnedVariant>>(props: Option<&Props>, name: &str) -> Option<T> {
    props?
        .get(name)?
        .try_clone()
        .ok()
        .and_then(|v| T::try_from(v).ok())
}

/// The first adapter and its devices worth listing: paired ones, and found ones that
/// have a name (nameless ones are only addresses, nothing a person recognises).
fn state(objects: &Objects) -> (BtState, Option<String>) {
    let mut adapters: Vec<(&OwnedObjectPath, &Props)> = objects
        .iter()
        .filter_map(|(path, ifaces)| Some((path, ifaces.get(ADAPTER)?)))
        .collect();
    adapters.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
    let Some((adapter, props)) = adapters.first() else {
        return (
            BtState {
                read: true,
                ..BtState::default()
            },
            None,
        );
    };
    let mut devices: Vec<(Device, i16)> = objects
        .iter()
        .filter_map(|(path, ifaces)| {
            let d = ifaces.get(DEVICE)?;
            let on: OwnedObjectPath = prop(Some(d), "Adapter")?;
            if on.as_str() != adapter.as_str() {
                return None;
            }
            let paired = prop::<bool>(Some(d), "Paired").unwrap_or(false);
            let name = prop::<String>(Some(d), "Name")
                .or_else(|| paired.then(|| prop::<String>(Some(d), "Alias")).flatten())?;
            let name = name.trim().to_string();
            if name.is_empty() {
                return None;
            }
            let device = Device {
                path: path.to_string(),
                name,
                icon: prop(Some(d), "Icon").unwrap_or_default(),
                paired,
                connected: prop(Some(d), "Connected").unwrap_or(false),
                battery: prop::<u8>(ifaces.get(BATTERY), "Percentage"),
            };
            Some((device, prop::<i16>(Some(d), "RSSI").unwrap_or(i16::MIN)))
        })
        .collect();
    // Connected, then paired (by name), then found (the nearest first).
    devices.sort_by(|(a, ra), (b, rb)| {
        b.connected
            .cmp(&a.connected)
            .then(b.paired.cmp(&a.paired))
            .then_with(|| {
                if a.paired {
                    a.name.to_lowercase().cmp(&b.name.to_lowercase())
                } else {
                    rb.cmp(ra).then_with(|| a.name.cmp(&b.name))
                }
            })
    });
    devices.truncate(MAX_DEVICES);
    (
        BtState {
            read: true,
            adapter: true,
            powered: prop(Some(props), "Powered").unwrap_or(false),
            devices: devices.into_iter().map(|(d, _)| d).collect(),
            phase: Phase::Idle,
        },
        Some(adapter.to_string()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v<T: Into<Variant<'static>>>(x: T) -> OwnedVariant {
        OwnedVariant::try_from(x.into()).expect("a plain value")
    }

    fn path(p: &str) -> OwnedObjectPath {
        OwnedObjectPath::try_from(p).expect("a valid path")
    }

    fn device(name: Option<&str>, paired: bool, connected: bool, rssi: i16) -> HashMap<String, Props> {
        let mut d = Props::new();
        d.insert(
            "Adapter".into(),
            v(zbus::ObjectPath::try_from("/org/bluez/hci0").expect("a valid path")),
        );
        if let Some(n) = name {
            d.insert("Name".into(), v(n.to_string()));
        }
        d.insert("Alias".into(), v("AA-BB"));
        d.insert("Paired".into(), v(paired));
        d.insert("Connected".into(), v(connected));
        d.insert("RSSI".into(), v(rssi));
        HashMap::from([(DEVICE.to_string(), d)])
    }

    #[test]
    fn order_and_names() {
        let mut adapter = Props::new();
        adapter.insert("Powered".into(), v(true));
        let objects: Objects = HashMap::from([
            (
                path("/org/bluez/hci0"),
                HashMap::from([(ADAPTER.to_string(), adapter)]),
            ),
            (
                path("/org/bluez/hci0/dev_1"),
                device(Some("Speaker"), false, false, -80),
            ),
            (
                path("/org/bluez/hci0/dev_2"),
                device(Some("mouse"), true, false, -50),
            ),
            (
                path("/org/bluez/hci0/dev_3"),
                device(Some("Headphones"), true, true, -60),
            ),
            (path("/org/bluez/hci0/dev_4"), device(None, false, false, -30)),
            (
                path("/org/bluez/hci0/dev_5"),
                device(Some("Phone"), false, false, -40),
            ),
            (
                path("/org/bluez/hci0/dev_6"),
                device(Some("Keyboard"), true, false, -90),
            ),
        ]);
        let (st, at) = state(&objects);
        assert_eq!(at.as_deref(), Some("/org/bluez/hci0"));
        assert!(st.adapter && st.powered && st.connected());
        let names: Vec<&str> = st.devices.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["Headphones", "Keyboard", "mouse", "Phone", "Speaker"]);
    }

    #[test]
    fn no_adapter() {
        let (st, at) = state(&Objects::new());
        assert!(st.read && !st.adapter);
        assert!(at.is_none());
    }
}
