//! Userspace WireGuard gateway (demo infrastructure, ADR-0012).
//!
//! * Accepts any client key (open demo gateway); the client's tunnel address
//!   is derived from its key ([`crate::keys::client_address`]).
//! * Answers on its own tunnel address (`.1`): ICMP echo, DNS (UDP 53) and the
//!   leak-test service (UDP 7777).
//! * Everything else goes to the optional egress device (a TUN adapter with
//!   NAT on Linux) or is dropped (responder-only mode).
//! * Anti-spoofing: inner packets must carry the peer's own tunnel address.

use crate::cidr::Cidr4;
use crate::keys::{client_address, gateway_address, KeyPair};
use crate::packet::{self, DnsQuestion};
use crate::tunnel::{lock, PacketIo};
use boringtun::noise::handshake::parse_handshake_anon;
use boringtun::noise::rate_limiter::RateLimiter;
use boringtun::noise::{Packet, Tunn, TunnResult};
use boringtun::x25519::PublicKey;
use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Leak-test service port on the gateway address.
pub const LEAKTEST_PORT: u16 = 7777;
/// Domain answered by the gateway itself (leak tests).
pub const TEST_DOMAIN: &str = "secureshield.test";
const BUF: usize = 65_536;
const MAX_SEEN: usize = 4096;

/// Gateway settings.
#[derive(Debug, Clone)]
pub struct GatewayConfig {
    /// Id reported by the leak-test service.
    pub id: String,
    /// Gateway key.
    pub key: KeyPair,
    /// UDP listen address.
    pub listen: SocketAddr,
    /// Tunnel network.
    pub net: Cidr4,
    /// Resolver for names outside [`TEST_DOMAIN`] (none: SERVFAIL).
    pub upstream_dns: Option<SocketAddr>,
    /// Peer limit.
    pub max_peers: usize,
}

struct Peer {
    tunn: Tunn,
    endpoint: Option<SocketAddr>,
    ip: Ipv4Addr,
}

#[derive(Default)]
struct State {
    peers: HashMap<[u8; 32], Peer>,
    by_idx: HashMap<u32, [u8; 32]>,
    by_ip: HashMap<Ipv4Addr, [u8; 32]>,
    next_idx: u32,
    seen_dns: VecDeque<String>,
}

struct Ctx {
    cfg: GatewayConfig,
    gw_ip: Ipv4Addr,
    sock: UdpSocket,
    state: Mutex<State>,
    limiter: Arc<RateLimiter>,
    egress: Option<Arc<dyn PacketIo>>,
    stop: AtomicBool,
}

/// A running gateway.
pub struct Gateway {
    ctx: Arc<Ctx>,
    threads: Vec<JoinHandle<()>>,
    local: SocketAddr,
}

impl std::fmt::Debug for Gateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Gateway")
            .field("local", &self.local)
            .finish_non_exhaustive()
    }
}

impl Ctx {
    /// Encapsulate `pkt` for the peer owning `dst` and send it.
    fn to_peer(&self, st: &mut State, dst: Ipv4Addr, pkt: &[u8]) {
        let Some(key) = st.by_ip.get(&dst).copied() else {
            return;
        };
        let Some(peer) = st.peers.get_mut(&key) else {
            return;
        };
        let Some(ep) = peer.endpoint else {
            return;
        };
        let mut out = vec![0u8; pkt.len() + 64];
        if let TunnResult::WriteToNetwork(p) = peer.tunn.encapsulate(pkt, &mut out) {
            let _ = self.sock.send_to(p, ep);
        }
    }

    fn handle_datagram(self: &Arc<Self>, src: SocketAddr, data: &[u8]) {
        let mut cookie = [0u8; 64];
        let parsed = match self
            .limiter
            .verify_packet(Some(src.ip()), data, &mut cookie)
        {
            Ok(p) => p,
            Err(TunnResult::WriteToNetwork(c)) => {
                let _ = self.sock.send_to(c, src);
                return;
            }
            Err(_) => return,
        };
        let mut st = lock(&self.state);
        let key = match parsed {
            Packet::HandshakeInit(ref h) => {
                let Ok(half) =
                    parse_handshake_anon(&self.cfg.key.static_secret(), &self.cfg.key.public(), h)
                else {
                    return;
                };
                let key = half.peer_static_public;
                if !st.peers.contains_key(&key) {
                    let ip = client_address(&key, self.cfg.net);
                    if st.peers.len() >= self.cfg.max_peers || st.by_ip.contains_key(&ip) {
                        return; // full, or an address collision: refuse
                    }
                    st.next_idx = st.next_idx.wrapping_add(1) & 0x00ff_ffff;
                    let idx = st.next_idx;
                    let tunn = Tunn::new(
                        self.cfg.key.static_secret(),
                        PublicKey::from(key),
                        None,
                        None,
                        idx,
                        Some(self.limiter.clone()),
                    );
                    st.peers.insert(
                        key,
                        Peer {
                            tunn,
                            endpoint: None,
                            ip,
                        },
                    );
                    st.by_idx.insert(idx, key);
                    st.by_ip.insert(ip, key);
                }
                key
            }
            Packet::HandshakeResponse(ref p) => match st.by_idx.get(&(p.receiver_idx >> 8)) {
                Some(k) => *k,
                None => return,
            },
            Packet::PacketCookieReply(ref p) => match st.by_idx.get(&(p.receiver_idx >> 8)) {
                Some(k) => *k,
                None => return,
            },
            Packet::PacketData(ref p) => match st.by_idx.get(&(p.receiver_idx >> 8)) {
                Some(k) => *k,
                None => return,
            },
        };
        let mut out = vec![0u8; BUF];
        let mut inner: Option<Vec<u8>> = None;
        let peer_ip;
        {
            let Some(peer) = st.peers.get_mut(&key) else {
                return;
            };
            peer_ip = peer.ip;
            let mut flush = false;
            match peer.tunn.decapsulate(Some(src.ip()), data, &mut out) {
                TunnResult::WriteToNetwork(p) => {
                    peer.endpoint = Some(src);
                    let _ = self.sock.send_to(p, src);
                    flush = true;
                }
                TunnResult::WriteToTunnelV4(p, from) => {
                    peer.endpoint = Some(src);
                    if from == peer.ip {
                        inner = Some(p.to_vec());
                    }
                }
                TunnResult::WriteToTunnelV6(..) | TunnResult::Done | TunnResult::Err(_) => {}
            }
            while flush {
                match peer.tunn.decapsulate(None, &[], &mut out) {
                    TunnResult::WriteToNetwork(p) => {
                        let _ = self.sock.send_to(p, src);
                    }
                    _ => flush = false,
                }
            }
        }
        if let Some(pkt) = inner {
            self.route_inner(&mut st, src, peer_ip, &pkt);
        }
    }

    /// An inner packet from a peer: answer it ourselves or send it to egress.
    fn route_inner(
        self: &Arc<Self>,
        st: &mut State,
        outer: SocketAddr,
        peer_ip: Ipv4Addr,
        pkt: &[u8],
    ) {
        let Some(ip) = packet::parse_ipv4(pkt) else {
            return;
        };
        if ip.dst != self.gw_ip {
            if let Some(e) = &self.egress {
                let _ = e.send(pkt);
            }
            return;
        }
        if let Some(reply) = packet::icmp_echo_reply(pkt) {
            self.to_peer(st, peer_ip, &reply);
            return;
        }
        let Some(u) = packet::parse_udp(pkt) else {
            return;
        };
        match u.dport {
            LEAKTEST_PORT => {
                let req = String::from_utf8_lossy(u.data);
                let answer = if let Some(name) = req.strip_prefix("dns? ") {
                    let name = name.trim().to_ascii_lowercase();
                    if st.seen_dns.contains(&name) {
                        "seen".to_owned()
                    } else {
                        "unseen".to_owned()
                    }
                } else {
                    format!("ip={} gw={} tun={}", outer.ip(), self.cfg.id, peer_ip)
                };
                let r = packet::udp(self.gw_ip, LEAKTEST_PORT, u.src, u.sport, answer.as_bytes());
                self.to_peer(st, peer_ip, &r);
            }
            53 => {
                let Some(q) = packet::parse_dns_query(u.data) else {
                    return;
                };
                if q.name == TEST_DOMAIN || q.name.ends_with(&format!(".{TEST_DOMAIN}")) {
                    if st.seen_dns.len() >= MAX_SEEN {
                        st.seen_dns.pop_front();
                    }
                    st.seen_dns.push_back(q.name.clone());
                    let ans = packet::dns_answer(u.data, &q, Some(self.gw_ip), 0);
                    let r = packet::udp(self.gw_ip, 53, u.src, u.sport, &ans);
                    self.to_peer(st, peer_ip, &r);
                } else {
                    self.forward_dns(u.data.to_vec(), q, u.src, u.sport, peer_ip);
                }
            }
            _ => {}
        }
    }

    fn forward_dns(
        self: &Arc<Self>,
        query: Vec<u8>,
        q: DnsQuestion,
        src: Ipv4Addr,
        sport: u16,
        peer_ip: Ipv4Addr,
    ) {
        let ctx = self.clone();
        std::thread::spawn(move || {
            let answer = ctx.cfg.upstream_dns.and_then(|up| {
                let s = UdpSocket::bind(if up.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).ok()?;
                s.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
                s.send_to(&query, up).ok()?;
                let mut buf = vec![0u8; 4096];
                let (n, _) = s.recv_from(&mut buf).ok()?;
                (n >= 12 && buf[..2] == query[..2]).then(|| buf[..n].to_vec())
            });
            let answer = answer.unwrap_or_else(|| packet::dns_answer(&query, &q, None, 2));
            let r = packet::udp(ctx.gw_ip, 53, src, sport, &answer);
            let mut st = lock(&ctx.state);
            ctx.to_peer(&mut st, peer_ip, &r);
        });
    }
}

impl Gateway {
    /// Start listening.
    ///
    /// # Errors
    /// Socket errors.
    pub fn start(cfg: GatewayConfig, egress: Option<Arc<dyn PacketIo>>) -> io::Result<Self> {
        let sock = UdpSocket::bind(cfg.listen)?;
        crate::tunnel::tune_udp(&sock);
        sock.set_read_timeout(Some(Duration::from_millis(100)))?;
        let local = sock.local_addr()?;
        let ctx = Arc::new(Ctx {
            gw_ip: gateway_address(cfg.net),
            limiter: Arc::new(RateLimiter::new(&cfg.key.public(), 100)),
            cfg,
            sock,
            state: Mutex::new(State::default()),
            egress: egress.clone(),
            stop: AtomicBool::new(false),
        });
        let mut threads = Vec::new();
        {
            let ctx = ctx.clone();
            threads.push(
                std::thread::Builder::new()
                    .name("gw-net".into())
                    .spawn(move || {
                        let mut buf = vec![0u8; BUF];
                        let mut tick = Instant::now();
                        let mut out = vec![0u8; BUF];
                        while !ctx.stop.load(Ordering::Relaxed) {
                            if let Ok((n, src)) = ctx.sock.recv_from(&mut buf) {
                                ctx.handle_datagram(src, &buf[..n]);
                            }
                            if tick.elapsed() >= Duration::from_millis(250) {
                                tick = Instant::now();
                                ctx.limiter.reset_count();
                                let mut st = lock(&ctx.state);
                                for p in st.peers.values_mut() {
                                    if let (TunnResult::WriteToNetwork(pkt), Some(ep)) =
                                        (p.tunn.update_timers(&mut out), p.endpoint)
                                    {
                                        let _ = ctx.sock.send_to(pkt, ep);
                                    }
                                }
                            }
                        }
                    })?,
            );
        }
        if let Some(e) = egress {
            let ctx = ctx.clone();
            threads.push(std::thread::Builder::new().name("gw-egress".into()).spawn(
                move || {
                    let mut buf = vec![0u8; BUF];
                    while !ctx.stop.load(Ordering::Relaxed) {
                        if let Ok(Some(n)) = e.recv(&mut buf, Duration::from_millis(100)) {
                            if let Some(ip) = packet::parse_ipv4(&buf[..n]) {
                                let mut st = lock(&ctx.state);
                                ctx.to_peer(&mut st, ip.dst, &buf[..n]);
                            }
                        }
                    }
                },
            )?);
        }
        Ok(Self {
            ctx,
            threads,
            local,
        })
    }

    /// Bound address.
    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }

    /// Connected peers.
    pub fn peers(&self) -> usize {
        lock(&self.ctx.state).peers.len()
    }

    /// Stop.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.ctx.stop.store(true, Ordering::Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        self.shutdown();
    }
}
