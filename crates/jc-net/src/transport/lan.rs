//! Which addresses count as the local network (R-NET-001).
//!
//! The transport opens connections to, and accepts them from, local addresses only: the
//! private, link-local and loopback ranges, plus any subnet of one of this PC's own network
//! interfaces, which the caller hands in as [`Network`]s since jc-net doesn't read them.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// One IP network: an address and a prefix length, such as `192.168.1.0/24`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Network {
    addr: IpAddr,
    prefix: u8,
}

impl Network {
    /// The network `addr/prefix`, or `None` if `prefix` is longer than the address (32 bits
    /// for IPv4, 128 for IPv6) or is 0.
    ///
    /// A `/0` network matches every address, so an interface whose route is the whole
    /// internet, such as a default route or a full-tunnel VPN, would make everything count as
    /// local; it is refused rather than passed to [`is_local`] (R-NET-001).
    #[must_use]
    pub const fn new(addr: IpAddr, prefix: u8) -> Option<Self> {
        let bits = match addr {
            IpAddr::V4(_) => 32,
            IpAddr::V6(_) => 128,
        };
        if prefix == 0 || prefix > bits {
            None
        } else {
            Some(Self { addr, prefix })
        }
    }

    /// Whether `ip` is in this network. An IPv4 address never matches an IPv6 network, or
    /// the other way round; [`is_local`] maps IPv4-mapped IPv6 addresses back to IPv4 first.
    #[must_use]
    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.addr, ip) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                let mask = u32::MAX
                    .checked_shl(32 - u32::from(self.prefix))
                    .unwrap_or(0);
                u32::from(net) & mask == u32::from(ip) & mask
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(self.prefix))
                    .unwrap_or(0);
                u128::from(net) & mask == u128::from(ip) & mask
            }
            _ => false,
        }
    }
}

/// The ranges R-NET-001 always counts as local.
const FIXED: [(IpAddr, u8); 8] = [
    (IpAddr::V4(Ipv4Addr::new(10, 0, 0, 0)), 8),
    (IpAddr::V4(Ipv4Addr::new(172, 16, 0, 0)), 12),
    (IpAddr::V4(Ipv4Addr::new(192, 168, 0, 0)), 16),
    (IpAddr::V4(Ipv4Addr::new(169, 254, 0, 0)), 16),
    (IpAddr::V4(Ipv4Addr::new(127, 0, 0, 0)), 8),
    (IpAddr::V6(Ipv6Addr::new(0xfc00, 0, 0, 0, 0, 0, 0, 0)), 7),
    (IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0)), 10),
    (IpAddr::V6(Ipv6Addr::LOCALHOST), 128),
];

/// Whether `ip` is on the local network: in one of R-NET-001's fixed ranges, or in one of
/// `interfaces`, the subnets of this PC's own network interfaces.
#[must_use]
pub fn is_local(ip: IpAddr, interfaces: &[Network]) -> bool {
    let ip = ip.to_canonical();
    FIXED
        .iter()
        .map(|&(addr, prefix)| Network { addr, prefix })
        .chain(interfaces.iter().copied())
        .any(|net| net.contains(ip))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn the_fixed_ranges_are_local() {
        for local in [
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.20",
            "169.254.7.7",
            "127.0.0.1",
            "fd12:3456::1",
            "fe80::1",
            "::1",
            "::ffff:192.168.0.5",
        ] {
            assert!(is_local(ip(local), &[]), "{local}");
        }
    }

    #[test]
    fn the_internet_is_not() {
        for remote in [
            "8.8.8.8",
            "172.32.0.1",
            "11.0.0.1",
            "2001:4860::8888",
            "::ffff:8.8.8.8",
            "::",
            "0.0.0.0",
        ] {
            assert!(!is_local(ip(remote), &[]), "{remote}");
        }
    }

    #[test]
    fn an_interface_subnet_is_local() {
        let lan = Network::new(ip("203.0.113.0"), 24).unwrap();
        assert!(is_local(ip("203.0.113.77"), &[lan]));
        assert!(!is_local(ip("203.0.114.1"), &[lan]));
        let v6 = Network::new(ip("2001:db8:1::"), 48).unwrap();
        assert!(is_local(ip("2001:db8:1:2::3"), &[v6]));
        assert!(!is_local(ip("2001:db8:2::1"), &[v6]));
    }

    #[test]
    fn prefix_bounds() {
        assert!(Network::new(ip("10.0.0.0"), 33).is_none());
        assert!(Network::new(ip("::"), 129).is_none());
        assert!(
            Network::new(ip("0.0.0.0"), 0).is_none(),
            "a /0 network is refused"
        );
        assert!(
            Network::new(ip("::"), 0).is_none(),
            "a /0 network is refused"
        );
        let widest = Network::new(ip("0.0.0.0"), 1).unwrap();
        assert!(widest.contains(ip("8.8.8.8")));
        let one = Network::new(ip("10.0.0.1"), 32).unwrap();
        assert!(one.contains(ip("10.0.0.1")));
        assert!(!one.contains(ip("10.0.0.2")));
        assert!(!one.contains(ip("::1")));
    }
}
