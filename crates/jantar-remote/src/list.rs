//! The list of allowed computers, as typed in the settings: addresses and networks
//! (`192.168.1.64, 10.100.0.0/24, fd00::/8`), separated by commas or spaces.

use std::fmt;
use std::net::IpAddr;

/// The longest list.
pub const MOST: usize = 64;

/// A network; one computer is a network with the whole address as its prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Net {
    pub address: IpAddr,
    pub prefix: u8,
}

impl Net {
    pub fn contains(&self, address: IpAddr) -> bool {
        fn same(a: &[u8], b: &[u8], prefix: u8) -> bool {
            let (whole, rest) = (usize::from(prefix / 8), prefix % 8);
            a[..whole] == b[..whole] && (rest == 0 || (a[whole] ^ b[whole]) >> (8 - rest) == 0)
        }
        // On a socket for both families an IPv4 computer has a mapped IPv6 address.
        match (self.address, address.to_canonical()) {
            (IpAddr::V4(a), IpAddr::V4(b)) => same(&a.octets(), &b.octets(), self.prefix),
            (IpAddr::V6(a), IpAddr::V6(b)) => same(&a.octets(), &b.octets(), self.prefix),
            _ => false,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Empty,
    TooLong,
    Wrong(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "the list of allowed computers is empty"),
            Self::TooLong => write!(f, "more than {MOST} entries in the list of allowed computers"),
            Self::Wrong(s) => write!(f, "not an address or a network: {s}"),
        }
    }
}

/// One wrong entry makes the whole list wrong: nothing is guessed or skipped.
pub fn parse(text: &str) -> Result<Vec<Net>, Error> {
    let nets = text
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .map(|s| net(s).ok_or_else(|| Error::Wrong(s.to_owned())))
        .collect::<Result<Vec<_>, _>>()?;
    match nets.len() {
        0 => Err(Error::Empty),
        n if n > MOST => Err(Error::TooLong),
        _ => Ok(nets),
    }
}

fn net(s: &str) -> Option<Net> {
    let (address, prefix) = match s.split_once('/') {
        Some((a, p)) => (a, Some(p)),
        None => (s, None),
    };
    // An IPv4 address written as IPv6 is that IPv4 address (as the gate sees its computer).
    let written: IpAddr = address.parse().ok()?;
    let address = written.to_canonical();
    let whole = if address.is_ipv4() { 32 } else { 128 };
    let prefix = match prefix {
        None => whole,
        // (No prefix on the mapped form: which of the two it counts in is a guess.)
        Some(_) if address != written => return None,
        Some(p) if p.bytes().all(|b| b.is_ascii_digit()) => p.parse().ok()?,
        Some(_) => return None,
    };
    // "/0" is everybody: for that the list is turned off, not written so. The same for
    // 0.0.0.0, which people write for "any address".
    (prefix > 0 && prefix <= whole && !(address.is_unspecified() && prefix == whole))
        .then_some(Net { address, prefix })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(address: &str, prefix: u8) -> Net {
        Net {
            address: address.parse().expect("address"),
            prefix,
        }
    }

    #[test]
    fn addresses_and_networks() {
        assert_eq!(
            parse(" 192.168.1.64, 10.100.0.0/24;fd00::/8\t::1,"),
            Ok(vec![
                n("192.168.1.64", 32),
                n("10.100.0.0", 24),
                n("fd00::", 8),
                n("::1", 128)
            ])
        );
        assert_eq!(parse("::ffff:10.0.0.1"), Ok(vec![n("10.0.0.1", 32)]));
    }

    #[test]
    fn who_is_in() {
        for (list, address, expected) in [
            ("192.168.1.64", "192.168.1.64", true),
            ("192.168.1.64", "192.168.1.65", false),
            ("192.168.1.64", "::ffff:192.168.1.64", true),
            ("10.100.0.7/24", "10.100.0.200", true),
            ("10.100.0.0/24", "10.100.1.0", false),
            ("10.0.0.8/29", "10.0.0.15", true),
            ("10.0.0.8/29", "10.0.0.16", false),
            ("128.0.0.0/1", "127.0.0.1", false),
            ("fd00::/8", "fdff::1", true),
            ("fd00::/8", "fe00::1", false),
            ("2001:db8::1", "2001:db8::1", true),
            ("2001:db8::1", "2001:db8::2", false),
            ("::1", "127.0.0.1", false),
            ("0.0.0.0/1", "::1", false),
        ] {
            let nets = parse(list).expect("list");
            let address = address.parse().expect("address");
            assert_eq!(nets[0].contains(address), expected, "{address} in {list}");
        }
    }

    #[test]
    fn wrong_lists_are_refused_whole() {
        assert_eq!(parse(""), Err(Error::Empty));
        assert_eq!(parse(" , "), Err(Error::Empty));
        for bad in [
            "laptop",
            "192.168.1",
            "192.168.1.300",
            "10.0.0.0/33",
            "10.0.0.0/",
            "10.0.0.0/+8",
            "0.0.0.0/0",
            "::/0",
            "0.0.0.0",
            "::",
            "fe80::1%eth0",
            "::ffff:10.0.0.0/104",
        ] {
            assert_eq!(
                parse(&format!("10.0.0.1, {bad}")),
                Err(Error::Wrong(bad.to_owned()))
            );
        }
        assert_eq!(parse(&"10.0.0.1 ".repeat(MOST + 1)), Err(Error::TooLong));
    }
}
