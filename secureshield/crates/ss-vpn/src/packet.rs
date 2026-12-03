//! Minimal IPv4/UDP/ICMP/DNS handling for the gateway's own services
//! (ping, leak-test service, DNS) and for tests. Only what is needed; every
//! parser bounds-checks and rejects anything unusual.

use std::net::Ipv4Addr;

/// IP protocol numbers.
pub const ICMP: u8 = 1;
/// UDP.
pub const UDP: u8 = 17;

/// RFC 1071 checksum.
pub fn checksum(data: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    let (pairs, rest) = data.as_chunks::<2>();
    for c in pairs {
        sum += u32::from(u16::from_be_bytes(*c));
    }
    if let [b] = rest {
        sum += u32::from(*b) << 8;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !u16::try_from(sum).unwrap_or(0)
}

/// A parsed IPv4 header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ipv4<'a> {
    /// Source.
    pub src: Ipv4Addr,
    /// Destination.
    pub dst: Ipv4Addr,
    /// Protocol.
    pub proto: u8,
    /// Payload (after the header, trimmed to the total length).
    pub payload: &'a [u8],
}

/// Parse an IPv4 packet (no fragments, no options beyond IHL).
pub fn parse_ipv4(p: &[u8]) -> Option<Ipv4<'_>> {
    if p.len() < 20 || p[0] >> 4 != 4 {
        return None;
    }
    let ihl = usize::from(p[0] & 0x0f) * 4;
    let total = usize::from(u16::from_be_bytes([p[2], p[3]]));
    if ihl < 20 || total < ihl || total > p.len() {
        return None;
    }
    let frag = u16::from_be_bytes([p[6], p[7]]);
    if frag & 0x3fff != 0 {
        return None; // fragments are not handled
    }
    Some(Ipv4 {
        src: Ipv4Addr::new(p[12], p[13], p[14], p[15]),
        dst: Ipv4Addr::new(p[16], p[17], p[18], p[19]),
        proto: p[9],
        payload: &p[ihl..total],
    })
}

/// Build an IPv4 packet.
pub fn ipv4(src: Ipv4Addr, dst: Ipv4Addr, proto: u8, payload: &[u8]) -> Vec<u8> {
    let total = u16::try_from(20 + payload.len()).unwrap_or(u16::MAX);
    let mut h = vec![0u8; 20];
    h[0] = 0x45;
    h[2..4].copy_from_slice(&total.to_be_bytes());
    h[6] = 0x40; // don't fragment
    h[8] = 64;
    h[9] = proto;
    h[12..16].copy_from_slice(&src.octets());
    h[16..20].copy_from_slice(&dst.octets());
    let c = checksum(&h);
    h[10..12].copy_from_slice(&c.to_be_bytes());
    h.extend_from_slice(payload);
    h
}

/// A UDP datagram inside an IPv4 packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Udp<'a> {
    /// Source address.
    pub src: Ipv4Addr,
    /// Source port.
    pub sport: u16,
    /// Destination address.
    pub dst: Ipv4Addr,
    /// Destination port.
    pub dport: u16,
    /// Payload.
    pub data: &'a [u8],
}

/// Parse a UDP/IPv4 packet.
pub fn parse_udp(p: &[u8]) -> Option<Udp<'_>> {
    let ip = parse_ipv4(p)?;
    if ip.proto != UDP || ip.payload.len() < 8 {
        return None;
    }
    let u = ip.payload;
    let len = usize::from(u16::from_be_bytes([u[4], u[5]]));
    if len < 8 || len > u.len() {
        return None;
    }
    Some(Udp {
        src: ip.src,
        sport: u16::from_be_bytes([u[0], u[1]]),
        dst: ip.dst,
        dport: u16::from_be_bytes([u[2], u[3]]),
        data: &u[8..len],
    })
}

/// Build a UDP/IPv4 packet (with checksum).
pub fn udp(src: Ipv4Addr, sport: u16, dst: Ipv4Addr, dport: u16, data: &[u8]) -> Vec<u8> {
    let len = u16::try_from(8 + data.len()).unwrap_or(u16::MAX);
    let mut u = Vec::with_capacity(8 + data.len());
    u.extend_from_slice(&sport.to_be_bytes());
    u.extend_from_slice(&dport.to_be_bytes());
    u.extend_from_slice(&len.to_be_bytes());
    u.extend_from_slice(&[0, 0]);
    u.extend_from_slice(data);
    let mut pseudo = Vec::with_capacity(12 + u.len());
    pseudo.extend_from_slice(&src.octets());
    pseudo.extend_from_slice(&dst.octets());
    pseudo.extend_from_slice(&[0, UDP]);
    pseudo.extend_from_slice(&len.to_be_bytes());
    pseudo.extend_from_slice(&u);
    let c = match checksum(&pseudo) {
        0 => 0xffff,
        c => c,
    };
    u[6..8].copy_from_slice(&c.to_be_bytes());
    ipv4(src, dst, UDP, &u)
}

/// ICMP echo request (for tests and the client's reachability probe).
pub fn icmp_echo(src: Ipv4Addr, dst: Ipv4Addr, id: u16, seq: u16, data: &[u8]) -> Vec<u8> {
    let mut m = vec![8, 0, 0, 0];
    m.extend_from_slice(&id.to_be_bytes());
    m.extend_from_slice(&seq.to_be_bytes());
    m.extend_from_slice(data);
    let c = checksum(&m);
    m[2..4].copy_from_slice(&c.to_be_bytes());
    ipv4(src, dst, ICMP, &m)
}

/// If `p` is an ICMP echo request, the matching reply.
pub fn icmp_echo_reply(p: &[u8]) -> Option<Vec<u8>> {
    let ip = parse_ipv4(p)?;
    let m = ip.payload;
    if ip.proto != ICMP || m.len() < 8 || m[0] != 8 || checksum(m) != 0 {
        return None;
    }
    let mut r = m.to_vec();
    r[0] = 0;
    r[2..4].copy_from_slice(&[0, 0]);
    let c = checksum(&r);
    r[2..4].copy_from_slice(&c.to_be_bytes());
    Some(ipv4(ip.dst, ip.src, ICMP, &r))
}

/// Whether `p` is an ICMP echo reply.
pub fn is_icmp_echo_reply(p: &[u8]) -> bool {
    parse_ipv4(p).is_some_and(|ip| ip.proto == ICMP && ip.payload.first() == Some(&0))
}

/// A DNS question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsQuestion {
    /// Transaction id.
    pub id: u16,
    /// Lower-case name without the trailing dot.
    pub name: String,
    /// Query type (1 = A, 28 = AAAA, 16 = TXT).
    pub qtype: u16,
    /// Byte length of header + question (where answers start).
    pub end: usize,
}

/// Parse a standard query with exactly one question.
pub fn parse_dns_query(m: &[u8]) -> Option<DnsQuestion> {
    if m.len() < 12 {
        return None;
    }
    let flags = u16::from_be_bytes([m[2], m[3]]);
    if flags & 0x8000 != 0 || (flags >> 11) & 0xf != 0 {
        return None; // a response, or not a standard query
    }
    if u16::from_be_bytes([m[4], m[5]]) != 1 {
        return None;
    }
    let mut i = 12;
    let mut labels: Vec<String> = Vec::new();
    loop {
        let l = usize::from(*m.get(i)?);
        if l == 0 {
            i += 1;
            break;
        }
        if l > 63 || labels.len() > 40 {
            return None; // compression or absurd names are not accepted in queries
        }
        let label = m.get(i + 1..i + 1 + l)?;
        labels.push(String::from_utf8_lossy(label).to_ascii_lowercase());
        i += 1 + l;
    }
    let qtype = u16::from_be_bytes([*m.get(i)?, *m.get(i + 1)?]);
    m.get(i + 3)?;
    Some(DnsQuestion {
        id: u16::from_be_bytes([m[0], m[1]]),
        name: labels.join("."),
        qtype,
        end: i + 4,
    })
}

/// Answer `query` (as parsed into `q`): an A record for `a` (only for A
/// queries; other types get an empty NOERROR), or `rcode` when `a` is `None`.
pub fn dns_answer(query: &[u8], q: &DnsQuestion, a: Option<Ipv4Addr>, rcode: u8) -> Vec<u8> {
    let mut r = query[..q.end].to_vec();
    let rd = query[2] & 0x01;
    r[2] = 0x80 | 0x04 | rd; // QR, AA, RD copied
    r[3] = 0x80 | (rcode & 0x0f); // RA
    r[6..12].copy_from_slice(&[0, 0, 0, 0, 0, 0]);
    if let (Some(ip), 1) = (a, q.qtype) {
        r[7] = 1;
        r.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 0, 0, 4]);
        r.extend_from_slice(&ip.octets());
    }
    r
}

/// Build a DNS A query (tests and the leak test).
pub fn dns_query(id: u16, name: &str) -> Vec<u8> {
    let mut m = Vec::new();
    m.extend_from_slice(&id.to_be_bytes());
    m.extend_from_slice(&[0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]);
    for label in name.trim_end_matches('.').split('.') {
        m.push(u8::try_from(label.len()).unwrap_or(63).min(63));
        m.extend_from_slice(&label.as_bytes()[..label.len().min(63)]);
    }
    m.extend_from_slice(&[0, 0, 1, 0, 1]);
    m
}

/// First A record in a DNS response.
pub fn dns_first_a(m: &[u8]) -> Option<Ipv4Addr> {
    if m.len() < 12 || m[2] & 0x80 == 0 {
        return None;
    }
    let an = u16::from_be_bytes([m[6], m[7]]);
    let mut i = 12;
    // skip the question
    loop {
        let l = *m.get(i)?;
        if l == 0 {
            i += 5;
            break;
        }
        if l & 0xc0 == 0xc0 {
            i += 6;
            break;
        }
        i += 1 + usize::from(l);
    }
    for _ in 0..an {
        // name (pointer or labels)
        loop {
            let l = *m.get(i)?;
            if l == 0 {
                i += 1;
                break;
            }
            if l & 0xc0 == 0xc0 {
                i += 2;
                break;
            }
            i += 1 + usize::from(l);
        }
        let t = u16::from_be_bytes([*m.get(i)?, *m.get(i + 1)?]);
        let rdlen = usize::from(u16::from_be_bytes([*m.get(i + 8)?, *m.get(i + 9)?]));
        let rd = m.get(i + 10..i + 10 + rdlen)?;
        if t == 1 && rdlen == 4 {
            return Some(Ipv4Addr::new(rd[0], rd[1], rd[2], rd[3]));
        }
        i += 10 + rdlen;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Ipv4Addr = Ipv4Addr::new(100, 96, 1, 2);
    const B: Ipv4Addr = Ipv4Addr::new(100, 96, 0, 1);

    #[test]
    fn udp_roundtrip_with_valid_checksums() {
        let p = udp(A, 5000, B, 7777, b"whoami");
        let ip = parse_ipv4(&p).unwrap();
        assert_eq!(checksum(&p[..20]), 0, "header checksum");
        let u = parse_udp(&p).unwrap();
        assert_eq!(
            (u.src, u.sport, u.dst, u.dport, u.data),
            (A, 5000, B, 7777, &b"whoami"[..])
        );
        assert_eq!(ip.proto, UDP);
        let mut bad = p.clone();
        bad[2] = 0xff; // total length beyond buffer
        assert!(parse_ipv4(&bad).is_none());
        assert!(parse_udp(&p[..25]).is_none());
    }

    #[test]
    fn icmp_echo_and_reply() {
        let req = icmp_echo(A, B, 7, 1, b"ping");
        let rep = icmp_echo_reply(&req).unwrap();
        let ip = parse_ipv4(&rep).unwrap();
        assert_eq!((ip.src, ip.dst), (B, A));
        assert!(is_icmp_echo_reply(&rep));
        assert_eq!(checksum(ip.payload), 0);
        assert!(icmp_echo_reply(&rep).is_none(), "replies are not answered");
    }

    #[test]
    fn dns_query_answer_roundtrip() {
        let q = dns_query(0x1234, "Leak-ABC.SecureShield.test");
        let pq = parse_dns_query(&q).unwrap();
        assert_eq!(
            (pq.id, pq.name.as_str(), pq.qtype),
            (0x1234, "leak-abc.secureshield.test", 1)
        );
        let ans = dns_answer(&q, &pq, Some(B), 0);
        assert_eq!(dns_first_a(&ans), Some(B));
        let nx = dns_answer(&q, &pq, None, 3);
        assert_eq!(nx[3] & 0x0f, 3);
        assert_eq!(dns_first_a(&nx), None);
        assert!(parse_dns_query(&ans).is_none(), "responses are not queries");
        assert!(parse_dns_query(&q[..14]).is_none());
        let mut evil = q.clone();
        evil[12] = 0xc0; // compression pointer in a query
        assert!(parse_dns_query(&evil).is_none());
    }
}
