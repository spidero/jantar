//! The network state for the `network` widget: from NetworkManager (system D-Bus) when it
//! manages the connection, otherwise from the kernel (the default route; changes come
//! as rtnetlink events), e.g. with systemd-networkd or netplan.
//!
//! A thread of its own runs the D-Bus connection (zbus without a blocking API: its
//! `block_on`). It reads the state once, then again whenever NetworkManager reports a
//! property change — no polling — and sends it to the event loop when it differs. When
//! NetworkManager goes away (restart, not started yet) the thread waits for its name to
//! come back.
//!
//! The kernel fallback has limits: a VPN whose default route is in a policy-routing table
//! (wg-quick, Tailscale exit nodes) shows as the physical interface.

use futures_util::{FutureExt, StreamExt};
use smithay_client_toolkit::reexports::calloop::channel::Sender;
use zbus::{Connection, MatchRule, MessageStream, message::Type};
use zbus::{OwnedObjectPath, OwnedVariant};

const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Link {
    /// Not known: NetworkManager is missing, off or not reachable (its state then gives
    /// way to the kernel's); before the first reading the widget hides.
    #[default]
    Unavailable,
    Disconnected,
    Connecting,
    /// Connected, but not to the internet (local or site only).
    Limited,
    Connected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Other,
    Wired,
    Wifi,
    Vpn,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NetState {
    pub link: Link,
    pub kind: Kind,
    /// The connection's name (Wi-Fi network, "Wired connection 1").
    pub name: String,
    /// Wi-Fi signal, 0-100.
    pub strength: Option<u8>,
}

/// Start the watcher thread; states go to `tx`.
pub fn watch(tx: Sender<NetState>) {
    let spawned = std::thread::Builder::new()
        .name("jantar-network".into())
        .spawn(move || {
            if let Err(e) = zbus::block_on(run(&tx)) {
                log::info!("network: no system D-Bus ({e})");
                let _ = tx.send(NetState::default());
            }
        });
    if let Err(e) = spawned {
        log::warn!("network: cannot start the watcher thread: {e}");
    }
}

/// Returns only when the shell is gone (or the bus connection ends); NetworkManager
/// errors make it wait for NetworkManager to (re)appear.
async fn run(tx: &Sender<NetState>) -> zbus::Result<()> {
    let conn = Connection::system().await?;
    // Changes of NetworkManager's objects (manager, connections, devices, access points).
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(NM)
        .interface("org.freedesktop.DBus.Properties")
        .member("PropertiesChanged")
        .build()?;
    let mut changes = MessageStream::for_match_rule(rule, &conn, None).await?;
    // NetworkManager starting, stopping or restarting.
    let owner = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender("org.freedesktop.DBus")
        .interface("org.freedesktop.DBus")
        .member("NameOwnerChanged")
        .arg(0, NM)
        .build()?;
    let mut owners = MessageStream::for_match_rule(owner, &conn, None).await?;
    let mut last = None;
    loop {
        // The signals keep being taken while the state is read: zbus stops reading the
        // socket (replies included) once a stream's queue is full, e.g. during a Wi-Fi
        // scan with many access points.
        let mut changed = false;
        let state = {
            let reading = read(&conn);
            futures_util::pin_mut!(reading);
            loop {
                match futures_util::future::select(reading.as_mut(), changes.next()).await {
                    futures_util::future::Either::Left((r, _)) => break r,
                    futures_util::future::Either::Right((Some(_), _)) => changed = true,
                    futures_util::future::Either::Right((None, _)) => return Ok(()),
                }
            }
        };
        let state = match state {
            Ok(s) => s,
            Err(e) => {
                log::info!("network: NetworkManager not available ({e})");
                NetState::default()
            }
        };
        let ok = state.link != Link::Unavailable;
        if last.as_ref() != Some(&state) {
            log::debug!("network: {state:?}");
            if tx.send(state.clone()).is_err() {
                return Ok(());
            }
            last = Some(state);
        }
        if changed {
            continue;
        }
        if ok {
            // Wait for a change, then take the rest of the burst too (one read for all).
            if changes.next().await.is_none() {
                return Ok(());
            }
            while let Some(Some(_)) = changes.next().now_or_never() {}
        } else {
            // NetworkManager is missing or off: wait until its name changes owner, or
            // (networking switched back on) its properties change.
            match futures_util::future::select(owners.next(), changes.next()).await {
                futures_util::future::Either::Left((None, _))
                | futures_util::future::Either::Right((None, _)) => {
                    return Ok(());
                }
                _ => {}
            }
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

async fn read(conn: &Connection) -> zbus::Result<NetState> {
    let nm_state: u32 = get(conn, NM_PATH, NM, "State").await?;
    let link = match nm_state {
        // Unknown, asleep (networking off in NetworkManager): the kernel's state counts.
        0 | 10 => Link::Unavailable,
        70 => Link::Connected,
        50 | 60 => Link::Limited,
        40 => Link::Connecting,
        _ => Link::Disconnected,
    };
    let mut state = NetState {
        link,
        ..NetState::default()
    };
    let primary: OwnedObjectPath = get(conn, NM_PATH, NM, "PrimaryConnection").await?;
    if primary.as_str() == "/" {
        return Ok(state);
    }
    let active = "org.freedesktop.NetworkManager.Connection.Active";
    let kind: String = get(conn, primary.as_str(), active, "Type")
        .await
        .unwrap_or_default();
    state.name = get(conn, primary.as_str(), active, "Id")
        .await
        .unwrap_or_default();
    state.kind = match kind.as_str() {
        "802-11-wireless" => Kind::Wifi,
        "802-3-ethernet" => Kind::Wired,
        "vpn" | "wireguard" => Kind::Vpn,
        _ => Kind::Other,
    };
    if state.kind == Kind::Wifi {
        let devices: Vec<OwnedObjectPath> = get(conn, primary.as_str(), active, "Devices")
            .await
            .unwrap_or_default();
        if let Some(dev) = devices.first() {
            let ap: zbus::Result<OwnedObjectPath> = get(
                conn,
                dev.as_str(),
                "org.freedesktop.NetworkManager.Device.Wireless",
                "ActiveAccessPoint",
            )
            .await;
            if let Ok(ap) = ap
                && ap.as_str() != "/"
            {
                state.strength = get(
                    conn,
                    ap.as_str(),
                    "org.freedesktop.NetworkManager.AccessPoint",
                    "Strength",
                )
                .await
                .ok();
            }
        }
    }
    Ok(state)
}

/// The state to show: NetworkManager's while it has or makes a connection, otherwise the
/// kernel's (another program manages the network, or NetworkManager is off).
pub fn merge(nm: &NetState, kernel: impl FnOnce() -> NetState) -> NetState {
    if nm.in_charge() { nm.clone() } else { kernel() }
}

impl NetState {
    /// NetworkManager has or makes a connection (the kernel's view is not needed).
    pub fn in_charge(&self) -> bool {
        matches!(self.link, Link::Connected | Link::Limited | Link::Connecting)
    }
}

/// A netlink socket that becomes readable when links or routes change.
pub fn route_socket() -> std::io::Result<std::os::fd::OwnedFd> {
    use rustix::net::{AddressFamily, SocketFlags, SocketType, bind, netlink, socket_with};
    // RTMGRP_LINK | RTMGRP_IPV4_ROUTE | RTMGRP_IPV6_ROUTE
    const GROUPS: u32 = 0x1 | 0x40 | 0x400;
    let fd = socket_with(
        AddressFamily::NETLINK,
        SocketType::RAW,
        SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
        None, // NETLINK_ROUTE
    )?;
    bind(&fd, &netlink::SocketAddrNetlink::new(0, GROUPS))?;
    Ok(fd)
}

/// Read and drop the pending netlink messages (only "something changed" matters).
pub fn drain(fd: impl std::os::fd::AsFd) {
    let mut buf = [0u8; 8192];
    while let Ok((n, _)) = rustix::net::recv(&fd, &mut buf[..], rustix::net::RecvFlags::empty()) {
        if n == 0 {
            break;
        }
    }
}

/// The computer has a Wi-Fi interface.
pub fn has_wifi() -> bool {
    std::fs::read_dir("/sys/class/net").is_ok_and(|dir| {
        dir.flatten()
            .any(|e| e.path().join("wireless").exists() || e.path().join("phy80211").exists())
    })
}

/// The kernel's view: connected when there is a default route; its interface tells the
/// kind (wireless, a tunnel, else wired) and, for Wi-Fi, the signal.
pub fn kernel_state() -> NetState {
    let iface = default_route_v4().or_else(default_route_v6);
    let Some(iface) = iface else {
        return NetState {
            link: Link::Disconnected,
            ..NetState::default()
        };
    };
    let sys = std::path::Path::new("/sys/class/net").join(&iface);
    let kind = if sys.join("wireless").exists() || sys.join("phy80211").exists() {
        Kind::Wifi
    } else if !sys.join("device").exists()
        && ["tun", "wg", "tap", "ppp", "tailscale"]
            .iter()
            .any(|p| iface.starts_with(p))
    {
        Kind::Vpn
    } else {
        Kind::Wired
    };
    let strength = (kind == Kind::Wifi).then(|| wifi_quality(&iface)).flatten();
    NetState {
        link: Link::Connected,
        kind,
        name: iface,
        strength,
    }
}

/// The interface of the IPv4 default route (`/proc/net/route`: destination 0, flags up).
fn default_route_v4() -> Option<String> {
    let text = std::fs::read_to_string("/proc/net/route").ok()?;
    parse_route_v4(&text)
}

fn parse_route_v4(text: &str) -> Option<String> {
    text.lines().skip(1).find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        let flags = u32::from_str_radix(f.get(3)?, 16).ok()?;
        (f.get(1) == Some(&"00000000") && f.get(7) == Some(&"00000000") && flags & 1 != 0)
            .then(|| f[0].to_string())
    })
}

/// The interface of the IPv6 default route (`/proc/net/ipv6_route`: ::/0, not `lo`).
fn default_route_v6() -> Option<String> {
    let text = std::fs::read_to_string("/proc/net/ipv6_route").ok()?;
    text.lines().find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        let iface = f.get(9)?;
        (f.first() == Some(&"00000000000000000000000000000000") && f.get(1) == Some(&"00") && *iface != "lo")
            .then(|| iface.to_string())
    })
}

/// Link quality of `iface` in percent (`/proc/net/wireless`, quality out of 70).
fn wifi_quality(iface: &str) -> Option<u8> {
    let text = std::fs::read_to_string("/proc/net/wireless").ok()?;
    let line = text
        .lines()
        .find(|l| l.trim_start().starts_with(&format!("{iface}:")))?;
    let q: f32 = line
        .split_whitespace()
        .nth(2)?
        .trim_end_matches('.')
        .parse()
        .ok()?;
    Some((q / 70.0 * 100.0).clamp(0.0, 100.0) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_route_is_found() {
        let text = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\n\
                    wg0\t0000640A\t00000000\t0001\t0\t0\t0\t00FFFFFF\n\
                    enp37s0\t00000000\t0101A8C0\t0003\t0\t0\t0\t00000000\n";
        assert_eq!(parse_route_v4(text).as_deref(), Some("enp37s0"));
        assert_eq!(parse_route_v4("Iface\n"), None);
    }

    #[test]
    fn network_manager_counts_only_while_it_connects() {
        let nm = NetState {
            link: Link::Disconnected,
            ..NetState::default()
        };
        let kernel = NetState {
            link: Link::Connected,
            kind: Kind::Wired,
            name: "eth0".into(),
            strength: None,
        };
        assert_eq!(merge(&nm, || kernel.clone()), kernel);
        let nm = NetState {
            link: Link::Connected,
            kind: Kind::Wifi,
            name: "Home".into(),
            strength: Some(70),
        };
        assert_eq!(merge(&nm, || unreachable!()), nm);
    }
}
