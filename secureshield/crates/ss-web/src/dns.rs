//! Proxy-less web filtering: a local DNS resolver that answers blocked names
//! with `0.0.0.0` / `::` and forwards everything else unchanged to the
//! upstream resolvers. It covers every application (not only browsers) and
//! needs no TLS interception.
//!
//! UDP and TCP are served (clients retry truncated answers over TCP).
//! Upstream answers are relayed byte for byte after checking that their id
//! and question match the query.

use crate::dnscache::{DnsCache, Resolver};
use crate::policy::{Action, Shield, Verdict};
use crate::target::Target;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::thread::JoinHandle;
use std::time::Duration;

/// A parsed DNS question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    /// Transaction id.
    pub id: u16,
    /// Lower-case name without the trailing dot.
    pub name: String,
    /// Query type (1 = A, 28 = AAAA, 65 = HTTPS ...).
    pub qtype: u16,
    /// Byte length of header + question.
    pub end: usize,
}

/// Parse a standard query with exactly one question (no compression in the
/// question, as every resolver sends it).
pub fn parse_query(m: &[u8]) -> Option<Question> {
    if m.len() < 12 {
        return None;
    }
    let flags = u16::from_be_bytes([m[2], m[3]]);
    if flags & 0x8000 != 0 || (flags >> 11) & 0xf != 0 || u16::from_be_bytes([m[4], m[5]]) != 1 {
        return None;
    }
    let (name, end) = read_name(m, 12)?;
    let qtype = u16::from_be_bytes([*m.get(end)?, *m.get(end + 1)?]);
    m.get(end + 3)?;
    Some(Question {
        id: u16::from_be_bytes([m[0], m[1]]),
        name,
        qtype,
        end: end + 4,
    })
}

fn read_name(m: &[u8], mut i: usize) -> Option<(String, usize)> {
    let mut labels: Vec<String> = Vec::new();
    loop {
        let l = usize::from(*m.get(i)?);
        if l == 0 {
            return Some((labels.join("."), i + 1));
        }
        if l > 63 || labels.len() > 64 {
            return None;
        }
        let label = m.get(i + 1..i + 1 + l)?;
        labels.push(String::from_utf8_lossy(label).to_ascii_lowercase());
        i += 1 + l;
    }
}

/// Blocked answer: `0.0.0.0` for A, `::` for AAAA, empty NOERROR for other
/// types (so clients do not fall back to another resolver). TTL 60 s.
pub fn blocked_answer(query: &[u8], q: &Question) -> Vec<u8> {
    let mut r = query[..q.end].to_vec();
    r[2] = 0x80 | (query[2] & 0x01); // QR, RD copied
    r[3] = 0x80; // RA, NOERROR
    r[6..12].copy_from_slice(&[0, 0, 0, 0, 0, 0]);
    let rdata: Option<Vec<u8>> = match q.qtype {
        1 => Some(Ipv4Addr::UNSPECIFIED.octets().to_vec()),
        28 => Some(Ipv6Addr::UNSPECIFIED.octets().to_vec()),
        _ => None,
    };
    if let Some(d) = rdata {
        r[7] = 1;
        r.extend_from_slice(&[0xc0, 0x0c]);
        r.extend_from_slice(&q.qtype.to_be_bytes());
        r.extend_from_slice(&[0, 1, 0, 0, 0, 60]);
        r.extend_from_slice(&u16::try_from(d.len()).unwrap_or(0).to_be_bytes());
        r.extend_from_slice(&d);
    }
    r
}

/// SERVFAIL for `query`.
pub fn servfail(query: &[u8], q: &Question) -> Vec<u8> {
    let mut r = query[..q.end].to_vec();
    r[2] = 0x80 | (query[2] & 0x01);
    r[3] = 0x80 | 2;
    r[6..12].copy_from_slice(&[0, 0, 0, 0, 0, 0]);
    r
}

/// Whether `resp` answers `q` (same id, same question).
pub fn answers(resp: &[u8], query: &[u8], q: &Question) -> bool {
    resp.len() >= q.end
        && resp[..2] == query[..2]
        && resp[2] & 0x80 != 0
        && resp[12..q.end].eq_ignore_ascii_case(&query[12..q.end])
}

/// A filtered or forwarded query (for the event log).
#[derive(Debug, Clone)]
pub struct DnsEvent {
    /// Queried name.
    pub name: String,
    /// The verdict (action `Block` or `Warn`).
    pub verdict: Verdict,
}

/// Callback for blocked / warned names.
pub type OnEvent = Arc<dyn Fn(DnsEvent) + Send + Sync>;

struct Inner {
    shield: RwLock<Arc<Shield>>,
    resolver: Resolver,
    cache: DnsCache,
    timeout: Duration,
    stop: AtomicBool,
    inflight: AtomicUsize,
    tcp_inflight: AtomicUsize,
    handled: AtomicU64,
    on_event: OnEvent,
    local: SocketAddr,
}

const MAX_INFLIGHT: usize = 128;
/// TCP connections served at once. Kept apart from the UDP budget so idle
/// TCP connections (any local process can open them) cannot starve the
/// UDP path every application uses (audit B-06).
const MAX_TCP_INFLIGHT: usize = 16;

impl Inner {
    /// Decide and answer one query (UDP or TCP payload).
    fn handle(&self, query: &[u8], tcp: bool) -> Option<Vec<u8>> {
        self.handled.fetch_add(1, Ordering::Relaxed);
        let q = parse_query(query)?;
        let shield = self.shield.read().ok()?.clone();
        let verdict = Target::parse(&q.name).ok().map(|t| shield.check_target(&t));
        if let Some(v) = verdict.filter(|v| v.action != Action::Allow) {
            let block = v.action == Action::Block;
            (self.on_event)(DnsEvent {
                name: q.name.clone(),
                verdict: v,
            });
            if block {
                return Some(blocked_answer(query, &q));
            }
        }
        // Allowed: answer from the cache, else ask upstream (hedged over UDP).
        if let Some(hit) = self.cache.get(query, &q, !tcp) {
            return Some(hit);
        }
        let resp = if tcp {
            self.resolver
                .upstreams()
                .into_iter()
                .filter(|u| *u != self.local)
                .find_map(|up| {
                    forward_tcp(query, up, self.timeout)
                        .ok()
                        .filter(|r| answers(r, query, &q))
                })
        } else {
            self.resolver
                .exchange_udp(query, &q, self.timeout, Some(self.local))
        };
        match resp {
            Some(r) => {
                self.cache.put(query, &q, &r);
                Some(r)
            }
            None => Some(servfail(query, &q)),
        }
    }
}

/// Forward over UDP to one upstream.
fn forward_udp(query: &[u8], up: SocketAddr, timeout: Duration) -> io::Result<Vec<u8>> {
    let bind: SocketAddr = if up.is_ipv4() {
        (Ipv4Addr::UNSPECIFIED, 0).into()
    } else {
        (Ipv6Addr::UNSPECIFIED, 0).into()
    };
    let s = UdpSocket::bind(bind)?;
    s.connect(up)?;
    s.set_read_timeout(Some(timeout))?;
    s.send(query)?;
    let mut buf = vec![0u8; 4096];
    let n = s.recv(&mut buf)?;
    buf.truncate(n);
    Ok(buf)
}

/// Forward over TCP (length-prefixed) to one upstream.
fn forward_tcp(query: &[u8], up: SocketAddr, timeout: Duration) -> io::Result<Vec<u8>> {
    let mut s = TcpStream::connect_timeout(&up, timeout)?;
    s.set_read_timeout(Some(timeout))?;
    s.set_write_timeout(Some(timeout))?;
    write_frame(&mut s, query)?;
    read_frame(&mut s)
}

fn write_frame(s: &mut impl Write, m: &[u8]) -> io::Result<()> {
    let len = u16::try_from(m.len()).map_err(|_| io::Error::other("message too large"))?;
    let mut out = len.to_be_bytes().to_vec();
    out.extend_from_slice(m);
    s.write_all(&out)
}

fn read_frame(s: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut len = [0u8; 2];
    s.read_exact(&mut len)?;
    let mut m = vec![0u8; usize::from(u16::from_be_bytes(len))];
    s.read_exact(&mut m)?;
    Ok(m)
}

/// UDP and TCP on the same port. With port 0 the UDP port is chosen first;
/// another process may already hold that port for TCP, so try a few times.
fn bind_pair(listen: SocketAddr) -> io::Result<(UdpSocket, TcpListener)> {
    let mut attempt = 0;
    loop {
        let udp = UdpSocket::bind(listen)?;
        let local = udp.local_addr()?;
        match TcpListener::bind(local) {
            Ok(tcp) => return Ok((udp, tcp)),
            Err(e)
                if listen.port() == 0 && attempt < 16 && e.kind() == io::ErrorKind::AddrInUse =>
            {
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// A running DNS filter.
pub struct DnsFilter {
    inner: Arc<Inner>,
    threads: Vec<JoinHandle<()>>,
}

impl std::fmt::Debug for DnsFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DnsFilter")
            .field("local", &self.inner.local)
            .finish_non_exhaustive()
    }
}

impl DnsFilter {
    /// Listen on `listen` (UDP and TCP, same port; port 0 picks one).
    ///
    /// # Errors
    /// Socket errors (port 53 in use, no permission).
    pub fn start(
        listen: SocketAddr,
        upstreams: Vec<SocketAddr>,
        shield: Arc<Shield>,
        on_event: OnEvent,
    ) -> io::Result<Self> {
        let (udp, tcp) = bind_pair(listen)?;
        let local = udp.local_addr()?;
        udp.set_read_timeout(Some(Duration::from_millis(200)))?;
        tcp.set_nonblocking(true)?;
        let inner = Arc::new(Inner {
            shield: RwLock::new(shield),
            resolver: Resolver::new(upstreams),
            cache: DnsCache::new(),
            timeout: Duration::from_secs(3),
            stop: AtomicBool::new(false),
            inflight: AtomicUsize::new(0),
            tcp_inflight: AtomicUsize::new(0),
            handled: AtomicU64::new(0),
            on_event,
            local,
        });
        let mut threads = Vec::new();
        let i = inner.clone();
        let udp = Arc::new(udp);
        threads.push(std::thread::spawn(move || udp_loop(&i, &udp)));
        let i = inner.clone();
        threads.push(std::thread::spawn(move || tcp_loop(&i, &tcp)));
        Ok(Self { inner, threads })
    }

    /// Bound address.
    pub fn local_addr(&self) -> SocketAddr {
        self.inner.local
    }

    /// Replace the rules (new lists or settings).
    pub fn set_shield(&self, shield: Arc<Shield>) {
        if let Ok(mut s) = self.inner.shield.write() {
            *s = shield;
        }
    }

    /// Replace the upstream resolvers (e.g. the VPN gateway while connected).
    pub fn set_upstreams(&self, ups: Vec<SocketAddr>) {
        if self.inner.resolver.upstreams() != ups {
            // Other resolvers may answer differently (VPN, captive portal).
            self.inner.cache.clear();
            self.inner.resolver.set_upstreams(ups);
        }
    }

    /// Cache (hits, misses).
    pub fn cache_stats(&self) -> (u64, u64) {
        self.inner.cache.stats()
    }

    /// Queries received so far (to check that the system really sends its
    /// queries here after the OS rule was added).
    pub fn handled(&self) -> u64 {
        self.inner.handled.load(Ordering::Relaxed)
    }

    /// Current upstream resolvers.
    pub fn upstreams(&self) -> Vec<SocketAddr> {
        self.inner.resolver.upstreams()
    }

    /// Stop and wait for the listener threads.
    pub fn stop(mut self) {
        self.inner.stop.store(true, Ordering::SeqCst);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

impl Drop for DnsFilter {
    fn drop(&mut self) {
        self.inner.stop.store(true, Ordering::SeqCst);
    }
}

fn udp_loop(inner: &Arc<Inner>, sock: &Arc<UdpSocket>) {
    let mut buf = [0u8; 1500];
    while !inner.stop.load(Ordering::Relaxed) {
        let Ok((n, from)) = sock.recv_from(&mut buf) else {
            continue;
        };
        if inner.inflight.load(Ordering::Relaxed) >= MAX_INFLIGHT {
            continue; // overloaded: drop, the client retries
        }
        inner.inflight.fetch_add(1, Ordering::Relaxed);
        let q = buf[..n].to_vec();
        let i = inner.clone();
        let s = sock.clone();
        std::thread::spawn(move || {
            if let Some(r) = i.handle(&q, false) {
                let _ = s.send_to(&r, from);
            }
            i.inflight.fetch_sub(1, Ordering::Relaxed);
        });
    }
}

fn tcp_loop(inner: &Arc<Inner>, l: &TcpListener) {
    while !inner.stop.load(Ordering::Relaxed) {
        match l.accept() {
            Ok((mut s, _)) => {
                if inner.tcp_inflight.load(Ordering::Relaxed) >= MAX_TCP_INFLIGHT {
                    continue; // dropped: the client falls back or retries
                }
                inner.tcp_inflight.fetch_add(1, Ordering::Relaxed);
                let i = inner.clone();
                std::thread::spawn(move || {
                    let _ = s.set_nonblocking(false);
                    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                    let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
                    if let Ok(q) = read_frame(&mut s) {
                        if let Some(r) = i.handle(&q, true) {
                            let _ = write_frame(&mut s, &r);
                        }
                    }
                    i.tcp_inflight.fetch_sub(1, Ordering::Relaxed);
                });
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Name used by [`probe`]: `.invalid` is reserved (RFC 6761), so every
/// working recursive resolver answers it (NXDOMAIN) without contacting a
/// real domain, and it is on no block list.
pub const PROBE_NAME: &str = "secureshield-probe.invalid";

/// Whether the resolver at `addr` answers at all: any response other than
/// SERVFAIL (or none) counts. Used on the filter's own address before the
/// system DNS is pointed at it, and while it is, so a filter whose
/// upstreams are unreachable never takes name resolution down.
pub fn probe(addr: SocketAddr, timeout: Duration) -> bool {
    let id = u16::try_from(std::process::id() & 0xffff).unwrap_or(0x5353) ^ 0x2a2a;
    let query = build_query(id, PROBE_NAME, 1);
    let Ok(resp) = forward_udp(&query, addr, timeout) else {
        return false;
    };
    let Some(q) = parse_query(&query) else {
        return false;
    };
    answers(&resp, &query, &q) && resp[3] & 0x0f != 2
}

/// Build an A/AAAA query (tests, `ssctl web check --dns`).
pub fn build_query(id: u16, name: &str, qtype: u16) -> Vec<u8> {
    let mut m = Vec::new();
    m.extend_from_slice(&id.to_be_bytes());
    m.extend_from_slice(&[0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]);
    for label in name.trim_end_matches('.').split('.') {
        let l = &label.as_bytes()[..label.len().min(63)];
        m.push(u8::try_from(l.len()).unwrap_or(63));
        m.extend_from_slice(l);
    }
    m.push(0);
    m.extend_from_slice(&qtype.to_be_bytes());
    m.extend_from_slice(&[0, 1]);
    m
}

/// Addresses in the answer section of a response (A and AAAA only).
#[allow(clippy::many_single_char_names)] // wire-format offsets
pub fn answer_ips(m: &[u8]) -> Vec<std::net::IpAddr> {
    let mut out = Vec::new();
    let Some(q) = (|| {
        let (_, end) = read_name(m, 12)?;
        Some(end + 4)
    })() else {
        return out;
    };
    if m.len() < 12 {
        return out;
    }
    let an = u16::from_be_bytes([m[6], m[7]]);
    let mut i = q;
    for _ in 0..an {
        // name: pointer or labels
        loop {
            let Some(&l) = m.get(i) else { return out };
            if l & 0xc0 == 0xc0 {
                i += 2;
                break;
            }
            if l == 0 {
                i += 1;
                break;
            }
            i += 1 + usize::from(l);
        }
        let Some(h) = m.get(i..i + 10) else {
            return out;
        };
        let ty = u16::from_be_bytes([h[0], h[1]]);
        let len = usize::from(u16::from_be_bytes([h[8], h[9]]));
        let Some(d) = m.get(i + 10..i + 10 + len) else {
            return out;
        };
        match (ty, len) {
            (1, 4) => out.push(Ipv4Addr::new(d[0], d[1], d[2], d[3]).into()),
            (28, 16) => {
                let mut a = [0u8; 16];
                a.copy_from_slice(d);
                out.push(Ipv6Addr::from(a).into());
            }
            _ => {}
        }
        i += 10 + len;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::WebSettings;
    use ss_sigdb::{WebCategory, WebDomain, WebLists};
    use std::sync::Mutex;

    fn shield() -> Arc<Shield> {
        Arc::new(Shield::new(
            &WebLists {
                domains: vec![
                    WebDomain {
                        domain: "blocked.test".into(),
                        category: WebCategory::Malware,
                    },
                    WebDomain {
                        domain: "shady.test".into(),
                        category: WebCategory::Suspicious,
                    },
                ],
                ..WebLists::default()
            },
            WebSettings::default(),
        ))
    }

    /// Upstream that answers every A query with 192.0.2.53 (UDP + TCP).
    fn fake_upstream() -> (SocketAddr, Arc<AtomicBool>) {
        let (u, t) = bind_pair("127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = u.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        u.set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let st = stop.clone();
        let answer = |q: &[u8]| {
            let pq = parse_query(q).unwrap();
            let mut r = blocked_answer(q, &pq);
            let n = r.len();
            if pq.qtype == 1 {
                r[n - 4..].copy_from_slice(&[192, 0, 2, 53]);
            }
            r
        };
        std::thread::spawn(move || {
            let mut b = [0u8; 1500];
            while !st.load(Ordering::Relaxed) {
                if let Ok((n, from)) = u.recv_from(&mut b) {
                    let _ = u.send_to(&answer(&b[..n]), from);
                }
            }
        });
        std::thread::spawn(move || {
            for s in t.incoming().flatten().take(4) {
                let mut s = s;
                if let Ok(q) = read_frame(&mut s) {
                    let _ = write_frame(&mut s, &answer(&q));
                }
            }
        });
        (addr, stop)
    }

    fn ask(server: SocketAddr, name: &str, qtype: u16) -> Vec<u8> {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.send_to(&build_query(0x1234, name, qtype), server)
            .unwrap();
        let mut b = [0u8; 1500];
        let (n, _) = s.recv_from(&mut b).unwrap();
        b[..n].to_vec()
    }

    #[test]
    fn blocks_listed_names_and_forwards_the_rest() {
        let (up, stop) = fake_upstream();
        let events: Arc<Mutex<Vec<DnsEvent>>> = Arc::default();
        let ev = events.clone();
        let f = DnsFilter::start(
            "127.0.0.1:0".parse().unwrap(),
            vec![up],
            shield(),
            Arc::new(move |e| ev.lock().unwrap().push(e)),
        )
        .unwrap();
        let srv = f.local_addr();
        assert_eq!(
            answer_ips(&ask(srv, "www.blocked.test", 1)),
            [std::net::IpAddr::from(Ipv4Addr::UNSPECIFIED)]
        );
        assert_eq!(
            answer_ips(&ask(srv, "blocked.test", 28)),
            [std::net::IpAddr::from(Ipv6Addr::UNSPECIFIED)]
        );
        let other = ask(srv, "blocked.test", 16);
        assert_eq!(
            u16::from_be_bytes([other[6], other[7]]),
            0,
            "TXT: empty NOERROR"
        );
        assert_eq!(
            answer_ips(&ask(srv, "example.org", 1)),
            [std::net::IpAddr::from(Ipv4Addr::new(192, 0, 2, 53))]
        );
        // warned names are forwarded but reported
        assert_eq!(
            answer_ips(&ask(srv, "shady.test", 1)),
            [std::net::IpAddr::from(Ipv4Addr::new(192, 0, 2, 53))]
        );
        // TCP
        let mut t = TcpStream::connect(srv).unwrap();
        write_frame(&mut t, &build_query(7, "example.org", 1)).unwrap();
        let r = read_frame(&mut t).unwrap();
        assert_eq!(
            answer_ips(&r),
            [std::net::IpAddr::from(Ipv4Addr::new(192, 0, 2, 53))]
        );
        let mut t = TcpStream::connect(srv).unwrap();
        write_frame(&mut t, &build_query(8, "x.blocked.test", 1)).unwrap();
        assert_eq!(
            answer_ips(&read_frame(&mut t).unwrap()),
            [std::net::IpAddr::from(Ipv4Addr::UNSPECIFIED)]
        );
        {
            let e = events.lock().unwrap();
            let names: Vec<(&str, Action)> = e
                .iter()
                .map(|e| (e.name.as_str(), e.verdict.action))
                .collect();
            assert!(names.contains(&("www.blocked.test", Action::Block)));
            assert!(names.contains(&("shady.test", Action::Warn)));
            assert!(!names.iter().any(|(n, _)| *n == "example.org"));
        }
        // rules can be swapped at run time
        f.set_shield(Arc::new(Shield::default()));
        assert_eq!(
            answer_ips(&ask(srv, "blocked.test", 1)),
            [std::net::IpAddr::from(Ipv4Addr::new(192, 0, 2, 53))]
        );
        // no upstream → SERVFAIL; the filter never forwards to itself
        f.set_upstreams(vec![srv]);
        assert_eq!(f.upstreams(), [srv]);
        let r = ask(srv, "example.org", 1);
        assert_eq!(r[3] & 0x0f, 2);
        stop.store(true, Ordering::Relaxed);
        f.stop();
    }

    #[test]
    fn parsing_rejects_garbage_and_checks_answers() {
        assert!(parse_query(&[0; 5]).is_none());
        let q = build_query(1, "a.example", 1);
        let pq = parse_query(&q).unwrap();
        assert_eq!((pq.name.as_str(), pq.qtype), ("a.example", 1));
        let mut resp = q.clone();
        assert!(
            parse_query(&{
                let mut r = q.clone();
                r[2] |= 0x80;
                r
            })
            .is_none(),
            "responses are not queries"
        );
        assert!(!answers(&resp, &q, &pq), "QR not set");
        resp[2] |= 0x80;
        assert!(answers(&resp, &q, &pq));
        resp[0] ^= 1;
        assert!(!answers(&resp, &q, &pq), "id mismatch");
        let mut long = vec![0u8; 12];
        long[5] = 1;
        long.push(64);
        assert!(parse_query(&long).is_none());
        assert_eq!(answer_ips(&[1, 2, 3]), Vec::<std::net::IpAddr>::new());
    }

    #[test]
    fn probe_needs_a_working_upstream() {
        let (up, stop) = fake_upstream();
        let shield = Arc::new(Shield::new(&WebLists::default(), WebSettings::default()));
        let on: OnEvent = Arc::new(|_| {});
        let good = DnsFilter::start(
            "127.0.0.1:0".parse().unwrap(),
            vec![up],
            shield.clone(),
            on.clone(),
        )
        .unwrap();
        let before = good.handled();
        assert!(probe(good.local_addr(), Duration::from_secs(5)));
        assert_eq!(good.handled(), before + 1);
        // No upstream: the filter answers SERVFAIL, so the probe fails.
        let none =
            DnsFilter::start("127.0.0.1:0".parse().unwrap(), Vec::new(), shield, on).unwrap();
        assert!(!probe(none.local_addr(), Duration::from_secs(5)));
        // Nothing listening at all.
        let dead = UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        assert!(!probe(dead, Duration::from_millis(300)));
        stop.store(true, Ordering::SeqCst);
        good.stop();
        none.stop();
    }

    #[test]
    fn idle_tcp_connections_do_not_starve_udp() {
        let (up, stop) = fake_upstream();
        let on: OnEvent = Arc::new(|_| {});
        let f = DnsFilter::start("127.0.0.1:0".parse().unwrap(), vec![up], shield(), on).unwrap();
        let idle: Vec<TcpStream> = (0..(MAX_TCP_INFLIGHT + MAX_INFLIGHT + 8))
            .filter_map(|_| TcpStream::connect(f.local_addr()).ok())
            .collect();
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            probe(f.local_addr(), Duration::from_secs(2)),
            "UDP still answered"
        );
        drop(idle);
        stop.store(true, Ordering::SeqCst);
        f.stop();
    }
}
