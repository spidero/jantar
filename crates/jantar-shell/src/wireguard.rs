//! A WireGuard configuration file (`wg0.conf`, as `wg-quick` and VPN providers write it)
//! made into a NetworkManager connection: the network popup's "Add from file…".
//!
//! The file holds the tunnel's private key. It is read here, sent to NetworkManager
//! over the system bus (which keeps it where only root reads it), and never written or
//! logged by the shell. Lines only `wg-quick` understands (PostUp, Table, SaveConfig…)
//! are left out and named, so the popup can say so.

use std::collections::HashMap;
use std::net::IpAddr;

use zbus::{OwnedVariant, Variant};

/// Larger files are not a WireGuard configuration.
pub const MAX_FILE: u64 = 64 * 1024;
/// Linux interface names are at most 15 bytes.
const IFNAME_MAX: usize = 15;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub public_key: String,
    pub preshared_key: Option<String>,
    pub allowed_ips: Vec<String>,
    pub endpoint: Option<String>,
    pub keepalive: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WgConfig {
    pub private_key: String,
    pub listen_port: Option<u32>,
    pub fwmark: Option<u32>,
    pub mtu: Option<u32>,
    pub addresses: Vec<(IpAddr, u8)>,
    pub dns: Vec<IpAddr>,
    pub dns_search: Vec<String>,
    pub peers: Vec<Peer>,
    /// Keys left out (only wg-quick knows them), in the file's order.
    pub ignored: Vec<String>,
}

/// Why a file is not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WgError {
    /// No [Interface] with a private key.
    NoKey,
    /// No [Peer] with a public key.
    NoPeer,
    /// A line that is not `key = value` or has a wrong value (its number, from 1).
    BadLine(usize),
}

impl std::fmt::Display for WgError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WgError::NoKey => write!(f, "no [Interface] with a PrivateKey"),
            WgError::NoPeer => write!(f, "no [Peer] with a PublicKey"),
            WgError::BadLine(n) => write!(f, "line {n} is not understood"),
        }
    }
}

/// A WireGuard key: 32 bytes in base64 (44 characters, the last '=').
fn is_key(s: &str) -> bool {
    s.len() == 44
        && s.ends_with('=')
        && s[..43]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/')
}

/// "10.0.0.2/32" → (10.0.0.2, 32); without a prefix, the whole address.
fn address(s: &str) -> Option<(IpAddr, u8)> {
    let (ip, prefix) = match s.split_once('/') {
        Some((ip, p)) => (ip.parse::<IpAddr>().ok()?, Some(p.parse::<u8>().ok()?)),
        None => (s.parse::<IpAddr>().ok()?, None),
    };
    let max = if ip.is_ipv4() { 32 } else { 128 };
    let prefix = prefix.unwrap_or(max);
    (prefix <= max).then_some((ip, prefix))
}

fn list(value: &str) -> impl Iterator<Item = &str> {
    value.split(',').map(str::trim).filter(|v| !v.is_empty())
}

/// Read a configuration file's text.
pub fn parse(text: &str) -> Result<WgConfig, WgError> {
    #[derive(PartialEq)]
    enum Section {
        None,
        Interface,
        Peer,
    }
    let mut c = WgConfig::default();
    let mut section = Section::None;
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            section = match line.to_ascii_lowercase().as_str() {
                "[interface]" => Section::Interface,
                "[peer]" => {
                    c.peers.push(Peer {
                        public_key: String::new(),
                        preshared_key: None,
                        allowed_ips: Vec::new(),
                        endpoint: None,
                        keepalive: None,
                    });
                    Section::Peer
                }
                _ => return Err(WgError::BadLine(n)),
            };
            continue;
        }
        let (key, value) = line.split_once('=').ok_or(WgError::BadLine(n))?;
        // Keys in any case; the left-out ones are named as the file spells them.
        let (spelled, value) = (key.trim(), value.trim());
        let key = spelled.to_ascii_lowercase();
        let bad = || WgError::BadLine(n);
        let number = |v: &str| v.parse::<u32>().map_err(|_| bad());
        match (&section, key.as_str()) {
            (Section::Interface, "privatekey") if is_key(value) => c.private_key = value.to_owned(),
            (Section::Interface, "listenport") => c.listen_port = Some(number(value)?),
            (Section::Interface, "mtu") => c.mtu = Some(number(value)?),
            (Section::Interface, "fwmark") if value == "off" => {}
            (Section::Interface, "fwmark") => {
                let v = match value.strip_prefix("0x") {
                    Some(hex) => u32::from_str_radix(hex, 16).map_err(|_| bad())?,
                    None => number(value)?,
                };
                c.fwmark = Some(v);
            }
            (Section::Interface, "address") => {
                for a in list(value) {
                    c.addresses.push(address(a).ok_or_else(bad)?);
                }
            }
            (Section::Interface, "dns") => {
                for d in list(value) {
                    match d.parse::<IpAddr>() {
                        Ok(ip) => c.dns.push(ip),
                        // A name: a search domain (as wg-quick takes it).
                        Err(_) => c.dns_search.push(d.to_owned()),
                    }
                }
            }
            (Section::Interface, "privatekey") => return Err(bad()),
            (Section::Interface, _) => c.ignored.push(spelled.to_owned()),
            (Section::Peer, k) => {
                let p = c.peers.last_mut().ok_or_else(bad)?;
                match k {
                    "publickey" if is_key(value) => p.public_key = value.to_owned(),
                    "presharedkey" if is_key(value) => p.preshared_key = Some(value.to_owned()),
                    "allowedips" => {
                        for a in list(value) {
                            let (ip, prefix) = address(a).ok_or_else(bad)?;
                            p.allowed_ips.push(format!("{ip}/{prefix}"));
                        }
                    }
                    "endpoint" if !value.is_empty() => p.endpoint = Some(value.to_owned()),
                    "persistentkeepalive" if value == "off" => {}
                    "persistentkeepalive" => p.keepalive = Some(number(value)?),
                    _ => return Err(bad()),
                }
            }
            (Section::None, _) => return Err(bad()),
        }
    }
    if c.private_key.is_empty() {
        return Err(WgError::NoKey);
    }
    c.peers.retain(|p| !p.public_key.is_empty());
    if c.peers.is_empty() {
        return Err(WgError::NoPeer);
    }
    // NetworkManager takes DNS servers only for a family the tunnel has an address of:
    // the others are left out (and named).
    let families: Vec<bool> = c.addresses.iter().map(|(a, _)| a.is_ipv6()).collect();
    let (kept, dropped): (Vec<IpAddr>, Vec<IpAddr>) =
        c.dns.iter().partition(|d| families.contains(&d.is_ipv6()));
    c.dns = kept;
    c.ignored.extend(dropped.iter().map(|d| format!("DNS {d}")));
    Ok(c)
}

/// The interface name for a file called `stem` (`wg0.conf` → `wg0`): what Linux allows.
pub fn interface_name(stem: &str) -> String {
    let name: String = stem
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(IFNAME_MAX)
        .collect();
    if name.is_empty() || name == "." || name == ".." {
        "wg0".to_owned()
    } else {
        name
    }
}

/// `name`, or with a number when `taken` has it: two connections on one interface could not
/// both be on.
pub fn free_interface(name: &str, taken: &[String]) -> String {
    let mut free = name.to_owned();
    let mut n = 2;
    while taken.contains(&free) {
        let number = format!("-{n}");
        // (Only ASCII: see `interface_name`.)
        free = format!("{}{number}", &name[..name.len().min(IFNAME_MAX - number.len())]);
        n += 1;
    }
    free
}

type Section = HashMap<&'static str, OwnedVariant>;

fn owned<'a>(v: impl Into<Variant<'a>>) -> OwnedVariant {
    OwnedVariant::try_from(v.into()).expect("plain values have no file descriptors")
}

/// The connection NetworkManager gets: named `id`, on interface `ifname`, connecting by
/// itself only with `auto`.
pub fn settings(c: &WgConfig, id: &str, ifname: &str, auto: bool) -> HashMap<&'static str, Section> {
    let mut connection = Section::new();
    connection.insert("id", owned(id));
    connection.insert("type", owned("wireguard"));
    connection.insert("interface-name", owned(ifname));
    connection.insert("autoconnect", owned(auto));
    let mut wg = Section::new();
    wg.insert("private-key", owned(c.private_key.as_str()));
    // Kept by NetworkManager (system-owned), not asked of an agent.
    wg.insert("private-key-flags", owned(0u32));
    if let Some(p) = c.listen_port {
        wg.insert("listen-port", owned(p));
    }
    if let Some(m) = c.fwmark {
        wg.insert("fwmark", owned(m));
    }
    if let Some(m) = c.mtu {
        wg.insert("mtu", owned(m));
    }
    let peers: Vec<HashMap<String, OwnedVariant>> = c
        .peers
        .iter()
        .map(|p| {
            let mut d = HashMap::new();
            d.insert("public-key".to_owned(), owned(p.public_key.as_str()));
            d.insert("allowed-ips".to_owned(), owned(p.allowed_ips.clone()));
            if let Some(e) = &p.endpoint {
                d.insert("endpoint".to_owned(), owned(e.as_str()));
            }
            if let Some(k) = p.keepalive {
                d.insert("persistent-keepalive".to_owned(), owned(k));
            }
            if let Some(psk) = &p.preshared_key {
                d.insert("preshared-key".to_owned(), owned(psk.as_str()));
                d.insert("preshared-key-flags".to_owned(), owned(0u32));
            }
            d
        })
        .collect();
    wg.insert("peers", owned(peers));
    let mut out = HashMap::new();
    out.insert("connection", connection);
    out.insert("wireguard", wg);
    for v6 in [false, true] {
        let mut ip = Section::new();
        let addresses: Vec<HashMap<String, OwnedVariant>> = c
            .addresses
            .iter()
            .filter(|(a, _)| a.is_ipv6() == v6)
            .map(|(a, p)| {
                let mut d = HashMap::new();
                d.insert("address".to_owned(), owned(a.to_string()));
                d.insert("prefix".to_owned(), owned(u32::from(*p)));
                d
            })
            .collect();
        let has_addresses = !addresses.is_empty();
        // Traffic of this family the peers take (e.g. "::/0" in a full tunnel).
        let routed = c
            .peers
            .iter()
            .flat_map(|p| &p.allowed_ips)
            .any(|a| a.contains(':') == v6);
        let method = match (has_addresses, v6 && routed) {
            (true, _) => "manual",
            // No IPv6 address, but IPv6 goes to the peer: keep IPv6 on the tunnel so
            // its routes are there (as wg-quick does) and none of it leaks outside.
            (false, true) => "link-local",
            (false, false) => "disabled",
        };
        ip.insert("method", owned(method));
        if has_addresses {
            ip.insert("address-data", owned(addresses));
        }
        if v6 {
            let dns: Vec<Vec<u8>> = c
                .dns
                .iter()
                .filter_map(|d| match d {
                    IpAddr::V6(a) => Some(a.octets().to_vec()),
                    IpAddr::V4(_) => None,
                })
                .collect();
            if !dns.is_empty() && has_addresses {
                ip.insert("dns", owned(dns));
            }
        } else {
            // NetworkManager takes IPv4 servers as numbers in network byte order.
            let dns: Vec<u32> = c
                .dns
                .iter()
                .filter_map(|d| match d {
                    IpAddr::V4(a) => Some(u32::from_ne_bytes(a.octets())),
                    IpAddr::V6(_) => None,
                })
                .collect();
            if !dns.is_empty() && has_addresses {
                ip.insert("dns", owned(dns));
            }
        }
        let family_dns = has_addresses && c.dns.iter().any(|d| d.is_ipv6() == v6);
        let mut search = if has_addresses {
            c.dns_search.clone()
        } else {
            Vec::new()
        };
        if family_dns {
            // The tunnel's servers come before the other links' (as NetworkManager's own
            // import does); a full tunnel sends every lookup to them.
            ip.insert("dns-priority", owned(-50i32));
            let full = c
                .peers
                .iter()
                .flat_map(|p| &p.allowed_ips)
                .any(|a| a == "0.0.0.0/0" || a == "::/0");
            if full {
                search.push("~".to_owned());
            }
        }
        if !search.is_empty() {
            ip.insert("dns-search", owned(search));
        }
        out.insert(if v6 { "ipv6" } else { "ipv4" }, ip);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made-up keys of the right shape (not real ones).
    const KEY_A: &str = "aGVsbG8gd29ybGQgdGhpcyBpcyBhIHRlc3Qga2V5ITE=";
    const KEY_B: &str = "c2Vjb25kIHRlc3Qga2V5IGZvciB0aGUgcGVlciBoZXI=";
    const KEY_C: &str = "dGhpcmQga2V5OiBhIHByZXNoYXJlZCBvbmUgaGVyZSA=";

    fn file() -> String {
        format!(
            "# provider's file\n[Interface]\nPrivateKey = {KEY_A}\nAddress = 10.8.0.2/24, fd00:8::2/64\n\
             DNS = 10.8.0.1, fd00:8::1, vpn.example\nListenPort = 51820\nMTU = 1420\nFwMark = 0x10\n\
             PostUp = iptables -A FORWARD\nTable = off\n\n[Peer]\nPublicKey = {KEY_B}\nPresharedKey = {KEY_C}\n\
             AllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = vpn.example.org:51820\nPersistentKeepalive = 25\n"
        )
    }

    #[test]
    fn reads_a_file() {
        let c = parse(&file()).expect("a configuration");
        assert_eq!(c.private_key, KEY_A);
        assert_eq!(c.listen_port, Some(51820));
        assert_eq!(c.mtu, Some(1420));
        assert_eq!(c.fwmark, Some(16));
        assert_eq!(
            c.addresses,
            vec![
                ("10.8.0.2".parse().expect("ip"), 24),
                ("fd00:8::2".parse().expect("ip"), 64)
            ]
        );
        assert_eq!(c.dns.len(), 2);
        assert_eq!(c.dns_search, vec!["vpn.example"]);
        assert_eq!(c.ignored, vec!["PostUp", "Table"]);
        assert_eq!(
            c.peers,
            vec![Peer {
                public_key: KEY_B.into(),
                preshared_key: Some(KEY_C.into()),
                allowed_ips: vec!["0.0.0.0/0".into(), "::/0".into()],
                endpoint: Some("vpn.example.org:51820".into()),
                keepalive: Some(25),
            }]
        );
    }

    #[test]
    fn refuses_what_is_not_one() {
        assert_eq!(parse(""), Err(WgError::NoKey));
        assert_eq!(
            parse("[Interface]\nPrivateKey = short\n"),
            Err(WgError::BadLine(2))
        );
        let no_peer = format!("[Interface]\nPrivateKey = {KEY_A}\n");
        assert_eq!(parse(&no_peer), Err(WgError::NoPeer));
        assert_eq!(parse("hello world\n"), Err(WgError::BadLine(1)));
        let bad_ip = format!("[Interface]\nPrivateKey = {KEY_A}\nAddress = 10.0.0.300/24\n");
        assert_eq!(parse(&bad_ip), Err(WgError::BadLine(3)));
        let unknown_peer_key =
            format!("[Interface]\nPrivateKey = {KEY_A}\n[Peer]\nPublicKey = {KEY_B}\nFoo = 1\n");
        assert_eq!(parse(&unknown_peer_key), Err(WgError::BadLine(5)));
    }

    #[test]
    fn interface_names() {
        assert_eq!(interface_name("wg0"), "wg0");
        assert_eq!(interface_name("mullvad-se4 (Stockholm)"), "mullvad-se4Stoc");
        assert_eq!(interface_name("żółw"), "w");
        assert_eq!(interface_name("ąę"), "wg0");
    }

    #[test]
    fn two_connections_get_two_interfaces() {
        let taken = ["wg0", "wg0-2", "mullvad-se4Stoc"].map(String::from);
        assert_eq!(free_interface("office", &taken), "office");
        assert_eq!(free_interface("wg0", &taken), "wg0-3");
        assert_eq!(free_interface("mullvad-se4Stoc", &taken), "mullvad-se4St-2");
    }

    #[test]
    fn networkmanager_settings() {
        let c = parse(&file()).expect("a configuration");
        let s = settings(&c, "office", "office", false);
        let get = |sec: &str, key: &str| s[sec].get(key).map(|v| format!("{v:?}"));
        assert_eq!(s["connection"]["type"], owned("wireguard"));
        assert_eq!(s["connection"]["autoconnect"], owned(false));
        assert_eq!(s["connection"]["interface-name"], owned("office"));
        assert_eq!(s["wireguard"]["listen-port"], owned(51820u32));
        assert_eq!(s["ipv4"]["method"], owned("manual"));
        assert_eq!(s["ipv6"]["method"], owned("manual"));
        // 10.8.0.1 in network byte order.
        assert_eq!(s["ipv4"]["dns"], owned(vec![u32::from_ne_bytes([10, 8, 0, 1])]));
        assert!(get("ipv4", "address-data").is_some_and(|v| v.contains("10.8.0.2")));
        assert!(get("wireguard", "peers").is_some_and(|v| v.contains("vpn.example.org:51820")));
        // The tunnel's DNS first; every lookup through it in a full tunnel.
        assert_eq!(s["ipv4"]["dns-priority"], owned(-50i32));
        assert_eq!(
            s["ipv4"]["dns-search"],
            owned(vec!["vpn.example".to_owned(), "~".to_owned()])
        );
        // No IPv6 address but "::/0" to the peer: IPv6 stays on the tunnel (no leak).
        let mut v4 = c.clone();
        v4.addresses.retain(|(a, _)| a.is_ipv4());
        let s = settings(&v4, "x", "x", true);
        assert_eq!(s["ipv6"]["method"], owned("link-local"));
        assert_eq!(s["connection"]["autoconnect"], owned(true));
        // No IPv6 at all: off.
        v4.peers[0].allowed_ips.retain(|a| !a.contains(':'));
        let s = settings(&v4, "x", "x", true);
        assert_eq!(s["ipv6"]["method"], owned("disabled"));
        assert!(!s["ipv6"].contains_key("dns"));
    }

    #[test]
    fn dns_of_a_family_without_address_is_left_out() {
        let text = format!(
            "[Interface]\nPrivateKey = {KEY_A}\nAddress = 10.8.0.2/24\nDNS = 10.8.0.1, fd00::1\n\
             [Peer]\nPublicKey = {KEY_B}\nAllowedIPs = 10.8.0.0/24\n"
        );
        let c = parse(&text).expect("a configuration");
        assert_eq!(c.dns, vec!["10.8.0.1".parse::<IpAddr>().expect("ip")]);
        assert_eq!(c.ignored, vec!["DNS fd00::1"]);
        let s = settings(&c, "x", "x", false);
        assert!(!s["ipv6"].contains_key("dns"));
        // A split tunnel: its servers first, but not for every lookup.
        assert_eq!(s["ipv4"]["dns-priority"], owned(-50i32));
        assert!(!s["ipv4"].contains_key("dns-search"));
    }
}
