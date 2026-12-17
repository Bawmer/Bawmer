//! Faster name resolution for the DNS filter: a TTL-respecting answer cache
//! and a hedged forwarder.
//!
//! * **Cache:** answers are kept for their own TTL (capped at one hour;
//!   negative answers at five minutes) and served with the TTLs counted down,
//!   the query's id and the query's exact question bytes (0x20 case kept).
//!   Truncated, failed or oversized answers are never cached, and an answer
//!   larger than the client accepts over UDP is fetched again.
//! * **Hedging:** the query goes to the upstream that answered fastest last
//!   time; if it has not answered within about three round trips, the next
//!   upstream is asked as well and the first valid answer wins. A dead or
//!   slow primary resolver then costs ~100–500 ms once instead of the full
//!   timeout on every lookup. SERVFAIL/REFUSED moves on to the next upstream
//!   at once and is only returned when nobody answers better.
//!
//! Nothing here changes what is filtered: blocking happens before the cache
//! is consulted.

use crate::dns::{answers, Question};
use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Longest time an answer is cached.
pub const MAX_TTL: u32 = 3600;
/// Longest time a negative answer (NXDOMAIN / no data) is cached.
pub const MAX_NEGATIVE_TTL: u32 = 300;
/// Entries kept.
pub const CAPACITY: usize = 8192;
const OPT: u16 = 41;
const SOA: u16 = 6;

/// One parsed resource record position.
struct Rr {
    rtype: u16,
    ttl_at: usize,
    ttl: u32,
    rdata_at: usize,
    rdlen: usize,
}

fn skip_name(m: &[u8], mut i: usize) -> Option<usize> {
    for _ in 0..128 {
        let l = *m.get(i)?;
        match l {
            0 => return Some(i + 1),
            l if l & 0xC0 == 0xC0 => {
                m.get(i + 1)?;
                return Some(i + 2);
            }
            l if l & 0xC0 == 0 => i += 1 + usize::from(l),
            _ => return None,
        }
    }
    None
}

fn u16_at(m: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*m.get(i)?, *m.get(i + 1)?]))
}

/// Records after the question (answer, authority, additional), or `None`
/// for a malformed message.
fn records(m: &[u8], question_end: usize) -> Option<(Vec<Rr>, usize, usize)> {
    let an = usize::from(u16_at(m, 6)?);
    let ns = usize::from(u16_at(m, 8)?);
    let ar = usize::from(u16_at(m, 10)?);
    if an + ns + ar > 512 {
        return None;
    }
    let mut out = Vec::with_capacity(an + ns + ar);
    let mut i = question_end;
    for _ in 0..an + ns + ar {
        i = skip_name(m, i)?;
        let rtype = u16_at(m, i)?;
        let ttl_at = i + 4;
        let ttl = u32::from_be_bytes(m.get(ttl_at..ttl_at + 4)?.try_into().ok()?);
        let rdlen = usize::from(u16_at(m, i + 8)?);
        let rdata_at = i + 10;
        m.get(rdata_at..rdata_at + rdlen)?;
        out.push(Rr {
            rtype,
            ttl_at,
            ttl,
            rdata_at,
            rdlen,
        });
        i = rdata_at + rdlen;
    }
    Some((out, an, ns))
}

/// EDNS facts of a query: (has OPT, DO bit, UDP payload size it accepts).
fn edns(query: &[u8], q: &Question) -> (bool, bool, usize) {
    let Some((rrs, _, _)) = records(query, q.end) else {
        return (false, false, 512);
    };
    rrs.iter()
        .find(|r| r.rtype == OPT)
        .map_or((false, false, 512), |r| {
            // OPT: CLASS = payload size, TTL = ext-rcode | version | DO + flags.
            let size = u16_at(query, r.ttl_at - 2)
                .map_or(512, usize::from)
                .max(512);
            let do_bit = query.get(r.ttl_at + 2).is_some_and(|b| b & 0x80 != 0);
            (true, do_bit, size)
        })
}

fn key(query: &[u8], q: &Question) -> Option<Vec<u8>> {
    let mut k = query.get(12..q.end)?.to_ascii_lowercase();
    let (opt, do_bit, _) = edns(query, q);
    // RD and CD change the answer; so do EDNS and DNSSEC records.
    k.push(query[2] & 0x01);
    k.push(query[3] & 0x10);
    k.push(u8::from(opt) | (u8::from(do_bit) << 1));
    Some(k)
}

/// Seconds an answer may be cached, or `None` when it must not be.
fn cache_ttl(resp: &[u8], q: &Question) -> Option<(u32, Vec<usize>)> {
    if resp.len() < q.end || resp.len() > 4096 || resp[2] & 0x02 != 0 {
        return None; // truncated or oversized
    }
    let rcode = resp[3] & 0x0f;
    if rcode != 0 && rcode != 3 {
        return None; // SERVFAIL, REFUSED, ...
    }
    let (rrs, an, ns) = records(resp, q.end)?;
    let ttl_offsets: Vec<usize> = rrs
        .iter()
        .filter(|r| r.rtype != OPT)
        .map(|r| r.ttl_at)
        .collect();
    let ttl = if an > 0 {
        let min = rrs[..an].iter().map(|r| r.ttl).min()?;
        min.min(MAX_TTL)
    } else {
        // Negative answer: SOA in the authority section (RFC 2308).
        let soa = rrs[an..an + ns].iter().find(|r| r.rtype == SOA)?;
        let minimum = resp
            .get(soa.rdata_at + soa.rdlen - 4..soa.rdata_at + soa.rdlen)
            .and_then(|b| b.try_into().ok())
            .map_or(0, u32::from_be_bytes);
        soa.ttl.min(minimum).min(MAX_NEGATIVE_TTL)
    };
    (ttl > 0).then_some((ttl, ttl_offsets))
}

struct Entry {
    resp: Vec<u8>,
    ttl_offsets: Vec<usize>,
    stored: Instant,
    ttl: u32,
}

type Store = (HashMap<Vec<u8>, Entry>, VecDeque<Vec<u8>>);

/// Answer cache (thread-safe, bounded).
#[derive(Default)]
pub struct DnsCache {
    inner: Mutex<Store>,
    hits: AtomicU64,
    misses: AtomicU64,
}

impl std::fmt::Debug for DnsCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DnsCache")
            .field("hits", &self.hits.load(Ordering::Relaxed))
            .field("misses", &self.misses.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl DnsCache {
    /// Empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// (hits, misses).
    pub fn stats(&self) -> (u64, u64) {
        (
            self.hits.load(Ordering::Relaxed),
            self.misses.load(Ordering::Relaxed),
        )
    }

    /// Cached answer for `query`, ready to send (`udp`: the client's UDP
    /// size limit applies).
    pub fn get(&self, query: &[u8], q: &Question, udp: bool) -> Option<Vec<u8>> {
        let r = self.lookup(query, q, udp);
        if r.is_some() {
            self.hits.fetch_add(1, Ordering::Relaxed);
        } else {
            self.misses.fetch_add(1, Ordering::Relaxed);
        }
        r
    }

    fn lookup(&self, query: &[u8], question: &Question, udp: bool) -> Option<Vec<u8>> {
        let cache_key = key(query, question)?;
        let mut store = self.inner.lock().ok()?;
        let entry = store.0.get(&cache_key)?;
        let age = u32::try_from(entry.stored.elapsed().as_secs()).unwrap_or(u32::MAX);
        if age >= entry.ttl {
            store.0.remove(&cache_key);
            return None;
        }
        if udp && entry.resp.len() > edns(query, question).2 {
            return None; // the client cannot take it over UDP: ask upstream
        }
        let mut answer = entry.resp.clone();
        let offsets = entry.ttl_offsets.clone();
        drop(store);
        answer[..2].copy_from_slice(&query[..2]);
        answer[12..question.end].copy_from_slice(&query[12..question.end]);
        // Count the TTLs down (never below 1 while cached).
        for &at in &offsets {
            let ttl = u32::from_be_bytes(answer[at..at + 4].try_into().ok()?);
            answer[at..at + 4].copy_from_slice(&ttl.saturating_sub(age).max(1).to_be_bytes());
        }
        Some(answer)
    }

    /// Remember `resp` (an upstream answer to `query`) if it may be cached.
    pub fn put(&self, query: &[u8], q: &Question, resp: &[u8]) {
        let (Some(k), Some((ttl, ttl_offsets))) = (key(query, q), cache_ttl(resp, q)) else {
            return;
        };
        let Ok(mut g) = self.inner.lock() else {
            return;
        };
        let (map, order) = &mut *g;
        if !map.contains_key(&k) {
            while map.len() >= CAPACITY {
                match order.pop_front() {
                    Some(old) => {
                        map.remove(&old);
                    }
                    None => break,
                }
            }
            order.push_back(k.clone());
        }
        map.insert(
            k,
            Entry {
                resp: resp.to_vec(),
                ttl_offsets,
                stored: Instant::now(),
                ttl,
            },
        );
    }

    /// Drop everything (block lists changed, network changed).
    pub fn clear(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.0.clear();
            g.1.clear();
        }
    }
}

/// Upstream resolvers with hedged forwarding.
#[derive(Debug)]
pub struct Resolver {
    upstreams: Mutex<Vec<SocketAddr>>,
    preferred: AtomicUsize,
    /// Smoothed round trip of the preferred upstream (µs).
    srtt_us: AtomicU64,
}

impl Resolver {
    /// Resolver over `upstreams` (in priority order).
    pub fn new(upstreams: Vec<SocketAddr>) -> Self {
        Self {
            upstreams: Mutex::new(upstreams),
            preferred: AtomicUsize::new(0),
            srtt_us: AtomicU64::new(80_000),
        }
    }

    /// Current upstreams.
    pub fn upstreams(&self) -> Vec<SocketAddr> {
        self.upstreams.lock().map(|u| u.clone()).unwrap_or_default()
    }

    /// Replace the upstreams.
    pub fn set_upstreams(&self, ups: Vec<SocketAddr>) {
        if let Ok(mut u) = self.upstreams.lock() {
            if *u != ups {
                *u = ups;
                self.preferred.store(0, Ordering::Relaxed);
            }
        }
    }

    /// How long to wait for one upstream before also asking the next.
    pub fn hedge_delay(&self) -> Duration {
        let srtt = self.srtt_us.load(Ordering::Relaxed);
        Duration::from_micros((srtt * 3 + 20_000).clamp(100_000, 500_000))
    }

    /// Forward `query` over UDP; the first valid answer wins. `skip` is our
    /// own address (never forward to ourselves).
    pub fn exchange_udp(
        &self,
        query: &[u8],
        q: &Question,
        timeout: Duration,
        skip: Option<SocketAddr>,
    ) -> Option<Vec<u8>> {
        let ups: Vec<SocketAddr> = self
            .upstreams()
            .into_iter()
            .filter(|u| Some(*u) != skip)
            .collect();
        if ups.is_empty() {
            return None;
        }
        let start = self.preferred.load(Ordering::Relaxed) % ups.len();
        let order: Vec<SocketAddr> = ups[start..].iter().chain(&ups[..start]).copied().collect();
        // Our own random query ID upstream (with the random source port of a
        // fresh socket): an off-path attacker cannot reuse the client's ID to
        // spoof an answer, which the cache would otherwise keep for its TTL.
        let client_id = [query[0], query[1]];
        let mut id = [0u8; 2];
        getrandom::getrandom(&mut id).ok()?;
        let mut upstream_query = query.to_vec();
        upstream_query[..2].copy_from_slice(&id);
        let query = &upstream_query[..];
        let sock = Sockets::new(&order).ok()?;
        let t0 = Instant::now();
        let deadline = t0 + timeout;
        let hedge = self.hedge_delay();
        let mut sent = 0usize;
        let mut next_send = t0;
        let mut fallback: Option<Vec<u8>> = None;
        let mut failed = 0usize;
        let mut buf = vec![0u8; 4096];
        loop {
            let now = Instant::now();
            if sent < order.len() && now >= next_send {
                if sock.send_to(query, order[sent]).is_ok() {
                    next_send = now + hedge;
                } else {
                    failed += 1;
                    next_send = now;
                }
                sent += 1;
                continue;
            }
            if failed >= order.len() || now >= deadline {
                return fallback;
            }
            let until = if sent < order.len() {
                next_send.min(deadline)
            } else {
                deadline
            };
            match sock.recv_from(&mut buf, until.saturating_duration_since(now)) {
                Ok(Some((n, from))) => {
                    let Some(pos) = order[..sent].iter().position(|u| same_addr(*u, from)) else {
                        continue; // not from an upstream we asked
                    };
                    let resp = &buf[..n];
                    if !answers(resp, query, q) {
                        continue;
                    }
                    let rcode = resp[3] & 0x0f;
                    if rcode == 2 || rcode == 5 {
                        // SERVFAIL / REFUSED: try the next one right away.
                        fallback.get_or_insert_with(|| with_id(resp, client_id));
                        failed += 1;
                        next_send = Instant::now();
                        continue;
                    }
                    let idx = (start + pos) % ups.len();
                    if pos == 0 {
                        let rtt = u64::try_from(t0.elapsed().as_micros()).unwrap_or(u64::MAX);
                        let old = self.srtt_us.load(Ordering::Relaxed);
                        self.srtt_us.store((old * 7 + rtt) / 8, Ordering::Relaxed);
                    } else {
                        // Another upstream was faster: prefer it from now on.
                        self.preferred.store(idx, Ordering::Relaxed);
                        let rtt = u64::try_from(t0.elapsed().as_micros()).unwrap_or(u64::MAX);
                        self.srtt_us.store(rtt, Ordering::Relaxed);
                    }
                    return Some(with_id(resp, client_id));
                }
                Ok(None) => {}
                Err(_) => {
                    if sent >= order.len() {
                        return fallback;
                    }
                    next_send = Instant::now();
                }
            }
        }
    }
}

/// The upstream answer with the client's query ID put back.
fn with_id(resp: &[u8], id: [u8; 2]) -> Vec<u8> {
    let mut r = resp.to_vec();
    r[..2].copy_from_slice(&id);
    r
}

fn canonical(a: SocketAddr) -> (IpAddr, u16) {
    (a.ip().to_canonical(), a.port())
}

fn same_addr(a: SocketAddr, b: SocketAddr) -> bool {
    canonical(a) == canonical(b)
}

/// One socket per address family in use.
struct Sockets {
    v4: Option<UdpSocket>,
    v6: Option<UdpSocket>,
}

impl Sockets {
    fn new(ups: &[SocketAddr]) -> io::Result<Self> {
        let bind = |a: SocketAddr| -> io::Result<UdpSocket> { UdpSocket::bind(a) };
        let v4 = if ups.iter().any(SocketAddr::is_ipv4) {
            Some(bind((Ipv4Addr::UNSPECIFIED, 0).into())?)
        } else {
            None
        };
        let v6 = if ups.iter().any(SocketAddr::is_ipv6) {
            bind((Ipv6Addr::UNSPECIFIED, 0).into()).ok()
        } else {
            None
        };
        // Two families: poll both without blocking. One (the usual case):
        // block in the kernel with a timeout, no polling.
        if v4.is_some() && v6.is_some() {
            for s in [&v4, &v6].into_iter().flatten() {
                s.set_nonblocking(true)?;
            }
        }
        Ok(Self { v4, v6 })
    }

    fn send_to(&self, m: &[u8], to: SocketAddr) -> io::Result<()> {
        let s = if to.is_ipv4() { &self.v4 } else { &self.v6 };
        s.as_ref()
            .ok_or_else(|| io::Error::from(io::ErrorKind::AddrNotAvailable))?
            .send_to(m, to)
            .map(|_| ())
    }

    /// Wait up to `wait` for a datagram on either socket.
    fn recv_from(&self, buf: &mut [u8], wait: Duration) -> io::Result<Option<(usize, SocketAddr)>> {
        if let (Some(s), None) | (None, Some(s)) = (&self.v4, &self.v6) {
            if wait.is_zero() {
                return Ok(None);
            }
            s.set_read_timeout(Some(wait))?;
            return match s.recv_from(buf) {
                Ok(r) => Ok(Some(r)),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::ConnectionReset
                            | io::ErrorKind::ConnectionRefused
                    ) =>
                {
                    Ok(None)
                }
                Err(e) => Err(e),
            };
        }
        let end = Instant::now() + wait;
        loop {
            for s in [&self.v4, &self.v6].into_iter().flatten() {
                match s.recv_from(buf) {
                    Ok(r) => return Ok(Some(r)),
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::WouldBlock
                                | io::ErrorKind::TimedOut
                                | io::ErrorKind::ConnectionReset
                                | io::ErrorKind::ConnectionRefused
                        ) => {}
                    Err(e) => return Err(e),
                }
            }
            let now = Instant::now();
            if now >= end {
                return Ok(None);
            }
            // Short sleeps keep latency low without a poll dependency.
            std::thread::sleep((end - now).min(Duration::from_millis(1)));
        }
    }
}

#[cfg(test)]
#[allow(clippy::many_single_char_names)]
mod tests {
    use super::*;
    use crate::dns::{build_query, parse_query};

    /// A response to `query` with one A record (ttl) or NXDOMAIN with SOA.
    fn response(query: &[u8], ttl: u32, nx: bool) -> Vec<u8> {
        let q = parse_query(query).unwrap();
        let mut r = query[..q.end].to_vec();
        r[2] = 0x81;
        r[3] = if nx { 0x83 } else { 0x80 };
        r[10] = 0;
        r[11] = 0;
        if nx {
            r[6..10].copy_from_slice(&[0, 0, 0, 1]);
            r.extend_from_slice(&[0xC0, 12, 0, 6, 0, 1]);
            r.extend_from_slice(&ttl.to_be_bytes());
            let rdata = [&[0u8, 0][..], &[0u8; 16][..], &60u32.to_be_bytes()[..]].concat();
            r.extend_from_slice(&u16::try_from(rdata.len()).unwrap().to_be_bytes());
            r.extend_from_slice(&rdata);
        } else {
            r[6..10].copy_from_slice(&[0, 1, 0, 0]);
            r.extend_from_slice(&[0xC0, 12, 0, 1, 0, 1]);
            r.extend_from_slice(&ttl.to_be_bytes());
            r.extend_from_slice(&[0, 4, 93, 184, 216, 34]);
        }
        r
    }

    #[test]
    fn caches_by_ttl_keeps_case_and_id_and_counts_down() {
        let c = DnsCache::new();
        let q1 = build_query(0x1111, "Example.COM", 1);
        let p1 = parse_query(&q1).unwrap();
        assert!(c.get(&q1, &p1, true).is_none());
        c.put(&q1, &p1, &response(&q1, 300, false));
        let q2 = build_query(0x2222, "eXample.com", 1);
        let p2 = parse_query(&q2).unwrap();
        let hit = c.get(&q2, &p2, true).expect("hit");
        assert_eq!(&hit[..2], &[0x22, 0x22], "query id");
        assert_eq!(&hit[12..p2.end], &q2[12..p2.end], "question as asked");
        assert!(answers(&hit, &q2, &p2));
        let ttl = u32::from_be_bytes(hit[hit.len() - 10..hit.len() - 6].try_into().unwrap());
        assert!(ttl <= 300 && ttl > 290, "{ttl}");
        // Other type, other key.
        let q3 = build_query(3, "example.com", 28);
        assert!(c.get(&q3, &parse_query(&q3).unwrap(), true).is_none());
        assert_eq!(c.stats(), (1, 2));
    }

    #[test]
    fn never_caches_failures_truncation_or_zero_ttl_and_caps_negative() {
        let c = DnsCache::new();
        let q = build_query(1, "a.test", 1);
        let p = parse_query(&q).unwrap();
        let mut fail = response(&q, 300, false);
        fail[3] = 0x82; // SERVFAIL
        c.put(&q, &p, &fail);
        let mut tc = response(&q, 300, false);
        tc[2] |= 0x02;
        c.put(&q, &p, &tc);
        c.put(&q, &p, &response(&q, 0, false));
        assert!(c.get(&q, &p, true).is_none());
        let nx = response(&q, 86_400, true);
        assert_eq!(cache_ttl(&nx, &p).map(|t| t.0), Some(60), "SOA minimum");
        c.put(&q, &p, &nx);
        let hit = c.get(&q, &p, true).unwrap();
        assert_eq!(hit[3] & 0x0f, 3);
        let big = response(&q, 999_999, false);
        assert_eq!(cache_ttl(&big, &p).map(|t| t.0), Some(MAX_TTL));
    }

    #[test]
    fn oversized_udp_answers_are_refetched() {
        let c = DnsCache::new();
        let q = build_query(1, "big.test", 16);
        let p = parse_query(&q).unwrap();
        let mut r = response(&q, 300, false);
        // Pad the answer's rdata to 600 bytes (> 512 for a client without EDNS).
        let n = r.len();
        r[n - 6..n - 4].copy_from_slice(&600u16.to_be_bytes());
        r.truncate(n - 4);
        r.extend_from_slice(&[0u8; 600]);
        c.put(&q, &p, &r);
        assert!(c.get(&q, &p, true).is_none(), "too big for UDP");
        assert!(c.get(&q, &p, false).is_some(), "fine over TCP");
    }

    #[test]
    fn capacity_is_bounded() {
        let c = DnsCache::new();
        for i in 0..CAPACITY + 50 {
            let q = build_query(1, &format!("h{i}.test"), 1);
            let p = parse_query(&q).unwrap();
            c.put(&q, &p, &response(&q, 300, false));
        }
        let g = c.inner.lock().unwrap();
        assert_eq!(g.0.len(), CAPACITY);
        assert_eq!(g.1.len(), CAPACITY);
    }

    fn fake(delay: Duration, rcode: u8) -> SocketAddr {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        let a = s.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut b = [0u8; 1500];
            while let Ok((n, from)) = s.recv_from(&mut b) {
                std::thread::sleep(delay);
                let mut r = response(&b[..n], 60, false);
                r[3] = (r[3] & 0xf0) | rcode;
                let _ = s.send_to(&r, from);
            }
        });
        a
    }

    #[test]
    fn upstream_sees_a_random_id_and_the_client_gets_its_own_back() {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        let up = s.local_addr().unwrap();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        std::thread::spawn(move || {
            let mut b = [0u8; 1500];
            while let Ok((n, from)) = s.recv_from(&mut b) {
                seen2.lock().unwrap().push([b[0], b[1]]);
                let _ = s.send_to(&response(&b[..n], 60, false), from);
            }
        });
        let r = Resolver::new(vec![up]);
        let q = build_query(0x1234, "example.com", 1);
        let p = parse_query(&q).unwrap();
        let mut ids = Vec::new();
        for _ in 0..4 {
            let a = r
                .exchange_udp(&q, &p, Duration::from_secs(2), None)
                .unwrap();
            assert_eq!(&a[..2], &[0x12, 0x34], "client's id restored");
            ids.push(seen.lock().unwrap().last().copied().unwrap());
        }
        assert!(ids.iter().any(|i| *i != [0x12, 0x34]), "{ids:?}");
        ids.dedup();
        assert!(ids.len() > 1, "fresh id per query: {ids:?}");
    }

    #[test]
    fn hedging_skips_a_dead_upstream_and_then_prefers_the_live_one() {
        // A "dead" upstream: bound, never answers.
        let dead = UdpSocket::bind("127.0.0.1:0").unwrap();
        let live = fake(Duration::ZERO, 0);
        let r = Resolver::new(vec![dead.local_addr().unwrap(), live]);
        let q = build_query(7, "example.com", 1);
        let p = parse_query(&q).unwrap();
        let t = Instant::now();
        assert!(r
            .exchange_udp(&q, &p, Duration::from_secs(3), None)
            .is_some());
        assert!(
            t.elapsed() < Duration::from_millis(900),
            "{:?}",
            t.elapsed()
        );
        // Second lookup goes straight to the live one.
        let t = Instant::now();
        assert!(r
            .exchange_udp(&q, &p, Duration::from_secs(3), None)
            .is_some());
        assert!(
            t.elapsed() < Duration::from_millis(100),
            "{:?}",
            t.elapsed()
        );
    }

    #[test]
    fn servfail_moves_on_and_is_only_the_last_resort() {
        let bad = fake(Duration::ZERO, 2);
        let good = fake(Duration::from_millis(5), 0);
        let r = Resolver::new(vec![bad, good]);
        let q = build_query(9, "example.com", 1);
        let p = parse_query(&q).unwrap();
        let resp = r
            .exchange_udp(&q, &p, Duration::from_secs(2), None)
            .unwrap();
        assert_eq!(resp[3] & 0x0f, 0);
        let only_bad = Resolver::new(vec![fake(Duration::ZERO, 2)]);
        let resp = only_bad
            .exchange_udp(&q, &p, Duration::from_secs(1), None)
            .unwrap();
        assert_eq!(resp[3] & 0x0f, 2);
        assert!(Resolver::new(vec![])
            .exchange_udp(&q, &p, Duration::from_millis(50), None)
            .is_none());
    }
}
