//! Minimal IPv4/IPv6 + UDP parsing and building, for the DNS filter inside
//! the Android VPN interface. Only what DNS needs: no fragments, no IPv6
//! extension headers (those packets pass through unchanged).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// A UDP datagram inside an IP packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Udp<'a> {
    /// Source address.
    pub src: IpAddr,
    /// Destination address.
    pub dst: IpAddr,
    /// Source port.
    pub sport: u16,
    /// Destination port.
    pub dport: u16,
    /// Payload.
    pub payload: &'a [u8],
}

fn be16(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]))
}

/// Parse a UDP datagram from a raw IP packet; `None` for anything else
/// (TCP, ICMP, fragments, extension headers, truncated packets).
pub fn parse_udp(p: &[u8]) -> Option<Udp<'_>> {
    match p.first()? >> 4 {
        4 => {
            let ihl = usize::from(p[0] & 0x0f) * 4;
            if ihl < 20 || p.len() < ihl + 8 || p[9] != 17 {
                return None;
            }
            // More-fragments flag or a fragment offset: not a whole datagram.
            if be16(p, 6)? & 0x3fff != 0 {
                return None;
            }
            let total = usize::from(be16(p, 2)?);
            if total < ihl + 8 || total > p.len() {
                return None;
            }
            let udp = &p[ihl..total];
            let ulen = usize::from(be16(udp, 4)?);
            if ulen < 8 || ulen > udp.len() {
                return None;
            }
            Some(Udp {
                src: IpAddr::V4(Ipv4Addr::new(p[12], p[13], p[14], p[15])),
                dst: IpAddr::V4(Ipv4Addr::new(p[16], p[17], p[18], p[19])),
                sport: be16(udp, 0)?,
                dport: be16(udp, 2)?,
                payload: &udp[8..ulen],
            })
        }
        6 => {
            if p.len() < 48 || p[6] != 17 {
                return None;
            }
            let plen = usize::from(be16(p, 4)?);
            if 40 + plen > p.len() || plen < 8 {
                return None;
            }
            let udp = &p[40..40 + plen];
            let ulen = usize::from(be16(udp, 4)?);
            if ulen < 8 || ulen > udp.len() {
                return None;
            }
            let a = |o: usize| {
                let mut b = [0u8; 16];
                b.copy_from_slice(&p[o..o + 16]);
                IpAddr::V6(Ipv6Addr::from(b))
            };
            Some(Udp {
                src: a(8),
                dst: a(24),
                sport: be16(udp, 0)?,
                dport: be16(udp, 2)?,
                payload: &udp[8..ulen],
            })
        }
        _ => None,
    }
}

fn fold(mut sum: u32) -> u16 {
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    // `sum` fits in 16 bits after folding.
    !(u16::try_from(sum).unwrap_or(0xffff))
}

fn add_words(sum: &mut u32, b: &[u8]) {
    for c in b.chunks(2) {
        let w = if c.len() == 2 {
            u16::from_be_bytes([c[0], c[1]])
        } else {
            u16::from_be_bytes([c[0], 0])
        };
        *sum += u32::from(w);
    }
}

/// Build an IP packet carrying one UDP datagram (checksums filled in).
/// `None` if the address families differ or the payload is too large.
pub fn build_udp(
    src: IpAddr,
    dst: IpAddr,
    sport: u16,
    dport: u16,
    payload: &[u8],
) -> Option<Vec<u8>> {
    let ulen = u16::try_from(8 + payload.len()).ok()?;
    let mut udp = Vec::with_capacity(usize::from(ulen));
    udp.extend_from_slice(&sport.to_be_bytes());
    udp.extend_from_slice(&dport.to_be_bytes());
    udp.extend_from_slice(&ulen.to_be_bytes());
    udp.extend_from_slice(&[0, 0]);
    udp.extend_from_slice(payload);
    match (src, dst) {
        (IpAddr::V4(s), IpAddr::V4(d)) => {
            let total = u16::try_from(20 + udp.len()).ok()?;
            let mut sum = 0u32;
            add_words(&mut sum, &s.octets());
            add_words(&mut sum, &d.octets());
            sum += 17 + u32::from(ulen);
            add_words(&mut sum, &udp);
            let ck = match fold(sum) {
                0 => 0xffff,
                c => c,
            };
            udp[6..8].copy_from_slice(&ck.to_be_bytes());
            let mut ip = vec![0x45, 0, 0, 0, 0, 0, 0x40, 0, 64, 17, 0, 0];
            ip[2..4].copy_from_slice(&total.to_be_bytes());
            ip.extend_from_slice(&s.octets());
            ip.extend_from_slice(&d.octets());
            let mut hs = 0u32;
            add_words(&mut hs, &ip);
            ip[10..12].copy_from_slice(&fold(hs).to_be_bytes());
            ip.extend_from_slice(&udp);
            Some(ip)
        }
        (IpAddr::V6(s), IpAddr::V6(d)) => {
            let mut sum = 0u32;
            add_words(&mut sum, &s.octets());
            add_words(&mut sum, &d.octets());
            sum += u32::from(ulen) + 17;
            add_words(&mut sum, &udp);
            let ck = match fold(sum) {
                0 => 0xffff,
                c => c,
            };
            udp[6..8].copy_from_slice(&ck.to_be_bytes());
            let mut ip = vec![0x60, 0, 0, 0];
            ip.extend_from_slice(&ulen.to_be_bytes());
            ip.extend_from_slice(&[17, 64]);
            ip.extend_from_slice(&s.octets());
            ip.extend_from_slice(&d.octets());
            ip.extend_from_slice(&udp);
            Some(ip)
        }
        _ => None,
    }
}

/// Verify the checksums of a packet built or received (tests, diagnostics).
pub fn checksums_ok(p: &[u8]) -> bool {
    let Some(u) = parse_udp(p) else {
        return false;
    };
    match (u.src, u.dst) {
        (IpAddr::V4(s), IpAddr::V4(d)) => {
            let ihl = usize::from(p[0] & 0x0f) * 4;
            let mut hs = 0u32;
            add_words(&mut hs, &p[..ihl]);
            let udp = &p[ihl..ihl + 8 + u.payload.len()];
            let mut sum = 0u32;
            add_words(&mut sum, &s.octets());
            add_words(&mut sum, &d.octets());
            sum += 17 + u32::try_from(udp.len()).unwrap_or(0);
            add_words(&mut sum, udp);
            fold(hs) == 0 && fold(sum) == 0
        }
        (IpAddr::V6(s), IpAddr::V6(d)) => {
            let udp = &p[40..40 + 8 + u.payload.len()];
            let mut sum = 0u32;
            add_words(&mut sum, &s.octets());
            add_words(&mut sum, &d.octets());
            sum += 17 + u32::try_from(udp.len()).unwrap_or(0);
            add_words(&mut sum, udp);
            fold(sum) == 0
        }
        _ => false,
    }
}

#[cfg(test)]
#[allow(clippy::many_single_char_names)]
mod tests {
    use super::*;

    #[test]
    fn ipv4_round_trip_with_valid_checksums() {
        let s: IpAddr = "10.111.222.1".parse().unwrap();
        let d: IpAddr = "10.111.222.2".parse().unwrap();
        let p = build_udp(s, d, 40000, 53, b"hello dns").unwrap();
        assert!(checksums_ok(&p));
        let u = parse_udp(&p).unwrap();
        assert_eq!(
            (u.src, u.dst, u.sport, u.dport, u.payload),
            (s, d, 40000, 53, &b"hello dns"[..])
        );
        // Odd payload length, and a corrupted byte breaks the checksum.
        let mut q = build_udp(s, d, 1, 2, b"abc").unwrap();
        assert!(checksums_ok(&q));
        let last = q.len() - 1;
        q[last] ^= 1;
        assert!(!checksums_ok(&q));
    }

    #[test]
    fn known_ipv4_header_checksum() {
        // Classic example header (Wikipedia, "IPv4 header checksum"): 0xb861.
        let mut hs = 0u32;
        add_words(
            &mut hs,
            &[
                0x45, 0, 0, 0x73, 0, 0, 0x40, 0, 0x40, 0x11, 0, 0, 0xc0, 0xa8, 0, 1, 0xc0, 0xa8, 0,
                0xc7,
            ],
        );
        assert_eq!(fold(hs), 0xb861);
    }

    #[test]
    fn ipv6_round_trip() {
        let s: IpAddr = "fd00:5353::1".parse().unwrap();
        let d: IpAddr = "fd00:5353::2".parse().unwrap();
        let p = build_udp(s, d, 5353, 53, &[1, 2, 3, 4, 5]).unwrap();
        assert!(checksums_ok(&p));
        let u = parse_udp(&p).unwrap();
        assert_eq!((u.src, u.dport, u.payload.len()), (s, 53, 5));
        assert!(build_udp(s, "1.2.3.4".parse().unwrap(), 1, 2, b"").is_none());
    }

    #[test]
    fn non_udp_fragments_and_garbage_are_ignored() {
        let s: IpAddr = "10.0.0.1".parse().unwrap();
        let d: IpAddr = "10.0.0.2".parse().unwrap();
        let mut p = build_udp(s, d, 1, 53, b"x").unwrap();
        p[9] = 6; // TCP
        assert!(parse_udp(&p).is_none());
        let mut f = build_udp(s, d, 1, 53, b"x").unwrap();
        f[6] = 0x20; // more fragments
        assert!(parse_udp(&f).is_none());
        for g in [&[][..], &[0x45][..], &[0x60; 30][..], &[0x12; 60][..]] {
            assert!(parse_udp(g).is_none());
        }
        let mut short = build_udp(s, d, 1, 53, b"xyz").unwrap();
        short.truncate(25);
        assert!(parse_udp(&short).is_none());
    }
}
