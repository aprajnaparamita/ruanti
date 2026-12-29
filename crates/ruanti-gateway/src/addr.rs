//! Which addresses the gateway may talk to.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, UdpSocket};

/// IPv4 blocks that are not ordinary public hosts (IANA special-purpose registry).
const REFUSED_V4: &[([u8; 4], u32)] = &[
    ([0, 0, 0, 0], 8),        // this network
    ([10, 0, 0, 0], 8),       // private
    ([100, 64, 0, 0], 10),    // carrier-grade NAT, and some clouds' metadata
    ([127, 0, 0, 0], 8),      // loopback
    ([168, 63, 129, 16], 32), // Azure's host agent, a public address reachable only from inside
    ([169, 254, 0, 0], 16),   // link-local, and most clouds' metadata
    ([172, 16, 0, 0], 12),    // private
    ([192, 0, 0, 0], 24),     // protocol assignments, and Oracle's metadata
    ([192, 0, 2, 0], 24),     // documentation
    ([192, 88, 99, 0], 24),   // 6to4 relays
    ([192, 168, 0, 0], 16),   // private
    ([198, 18, 0, 0], 15),    // benchmarks
    ([198, 51, 100, 0], 24),  // documentation
    ([203, 0, 113, 0], 24),   // documentation
    ([224, 0, 0, 0], 4),      // multicast
    ([240, 0, 0, 0], 4),      // reserved, and broadcast
];

/// Blocks inside 2000::/3 that are not ordinary public hosts. Everything outside of 2000::/3 is
/// refused anyway: loopback, link-local, unique local, multicast and NAT64 (64:ff9b::/96), which
/// would otherwise be a way to write down any IPv4 address.
const REFUSED_V6: &[(Ipv6Addr, u32)] = &[
    (Ipv6Addr::new(0x2001, 0, 0, 0, 0, 0, 0, 0), 23), // protocol assignments, Teredo, ORCHID
    (Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 0), 32), // documentation
    (Ipv6Addr::new(0x2002, 0, 0, 0, 0, 0, 0, 0), 16), // 6to4, holds an IPv4 address
    (Ipv6Addr::new(0x3fff, 0, 0, 0, 0, 0, 0, 0), 20), // documentation
];

/// Turns `::ffff:a.b.c.d` into the IPv4 address that the system would really talk to.
pub fn canonical(ip: IpAddr) -> IpAddr {
    ip.to_canonical()
}

/// Whether `ip` is an ordinary host on the public internet.
pub fn is_public(ip: IpAddr) -> bool {
    match canonical(ip) {
        IpAddr::V4(ip) => {
            let bits = ip.to_bits();
            !REFUSED_V4
                .iter()
                .any(|&(net, len)| (bits ^ Ipv4Addr::from(net).to_bits()) >> (32 - len) == 0)
        }
        IpAddr::V6(ip) => {
            let bits = ip.to_bits();
            bits >> 125 == 0b001
                && !REFUSED_V6
                    .iter()
                    .any(|&(net, len)| (bits ^ net.to_bits()) >> (128 - len) == 0)
        }
    }
}

/// Whether the gateway may talk to `ip`. With `allow_private` this includes the local machine and
/// network, but never addresses that stand for more than one host or for none.
pub fn is_allowed(ip: IpAddr, allow_private: bool) -> bool {
    let ip = canonical(ip);
    if !allow_private {
        return is_public(ip);
    }
    let broadcast = ip == IpAddr::V4(Ipv4Addr::BROADCAST);
    !(ip.is_unspecified() || ip.is_multicast() || broadcast)
}

/// Whether `ip` belongs to this machine. The system picks the source address that fits the
/// destination, and for one of its own addresses that is the address itself. Sends nothing.
pub fn is_own(ip: IpAddr) -> bool {
    let any: IpAddr = match ip {
        IpAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        IpAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    let source = UdpSocket::bind((any, 0)).and_then(|socket| {
        socket.connect((ip, 9))?;
        socket.local_addr()
    });
    source.is_ok_and(|source| source.ip() == ip)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn refuses_special_v4() {
        for s in [
            "0.0.0.0",
            "0.1.2.3",
            "0.255.255.255",
            "10.0.0.1",
            "10.255.255.255",
            "100.64.0.0",
            "100.100.100.200",
            "100.127.255.255",
            "127.0.0.1",
            "127.255.255.254",
            "168.63.129.16",
            "169.254.0.1",
            "169.254.169.254",
            "169.254.170.2",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.192",
            "192.0.2.1",
            "192.88.99.1",
            "192.168.0.1",
            "192.168.255.255",
            "198.18.0.1",
            "198.19.255.255",
            "198.51.100.7",
            "203.0.113.9",
            "224.0.0.1",
            "239.255.255.250",
            "240.0.0.1",
            "255.255.255.255",
        ] {
            assert!(!is_public(ip(s)), "{s}");
            assert!(!is_public(ip(&format!("::ffff:{s}"))), "::ffff:{s}");
        }
    }

    #[test]
    fn accepts_the_neighbours_of_special_v4() {
        for s in [
            "1.0.0.0",
            "9.255.255.255",
            "11.0.0.0",
            "100.63.255.255",
            "100.128.0.0",
            "126.255.255.255",
            "128.0.0.0",
            "168.63.129.15",
            "168.63.129.17",
            "169.253.255.255",
            "169.255.0.0",
            "172.15.255.255",
            "172.32.0.0",
            "192.0.1.0",
            "192.0.3.0",
            "192.167.255.255",
            "192.169.0.0",
            "198.17.255.255",
            "198.20.0.0",
            "203.0.112.255",
            "223.255.255.255",
            "8.8.4.4",
        ] {
            assert!(is_public(ip(s)), "{s}");
            assert!(is_public(ip(&format!("::ffff:{s}"))), "::ffff:{s}");
        }
    }

    #[test]
    fn refuses_special_v6() {
        for s in [
            "::",
            "::1",
            "::7f00:1",
            "::a00:1", // unspecified, loopback, old IPv4-compatible
            "64:ff9b::7f00:1",
            "64:ff9b::a9fe:a9fe",
            "64:ff9b::808:808", // NAT64
            "64:ff9b:1::a00:1",
            "100::1",
            "2001::1",
            "2001:10::1",
            "2001:20::1",
            "2001:1ff:ffff::1",
            "2001:db8::1",
            "2002:7f00:1::",
            "2002:a9fe:a9fe::1",
            "3fff::1",
            "3fff:fff::1",
            "4000::1",
            "5f00::1",
            "fc00::1",
            "fd00:ec2::254",
            "fd12:3456::1",
            "fe80::1",
            "febf::1",
            "fec0::1",
            "ff02::1",
            "ff0e::1",
        ] {
            assert!(!is_public(ip(s)), "{s}");
        }
    }

    #[test]
    fn accepts_public_v6() {
        for s in [
            "2001:200::1",
            "2001:db7::1",
            "2001:db9::1",
            "2003::1",
            "2606:4700::1111",
            "2a01:4f8::1",
            "3fff:1000::1",
            "3ffe::1",
        ] {
            assert!(is_public(ip(s)), "{s}");
        }
    }

    #[test]
    fn knows_its_own_addresses() {
        assert!(is_own(ip("127.0.0.1")));
        assert!(!is_own(ip("8.8.8.8")));
    }

    #[test]
    fn allow_private_keeps_out_what_is_not_one_host() {
        for s in [
            "127.0.0.1",
            "192.168.1.2",
            "::1",
            "fe80::1",
            "::ffff:10.0.0.1",
            "8.8.8.8",
        ] {
            assert!(is_allowed(ip(s), true), "{s}");
        }
        for s in [
            "0.0.0.0",
            "::",
            "::ffff:0.0.0.0",
            "224.0.0.1",
            "ff02::1",
            "255.255.255.255",
        ] {
            assert!(!is_allowed(ip(s), true), "{s}");
        }
        assert!(!is_allowed(ip("127.0.0.1"), false));
    }
}
