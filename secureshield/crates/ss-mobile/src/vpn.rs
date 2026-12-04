//! The Android VPN interface (ADR-0017).
//!
//! Kotlin's `VpnService` asks [`plan`] for the interface settings, builds the
//! interface with them, then hands its file descriptor to [`Vpn::start`].
//!
//! * **DNS-only** (web shield without VPN, every tier): only a virtual DNS
//!   address is routed into the interface. Queries are filtered and forwarded
//!   to the network's normal resolvers from this app, which is excluded from
//!   its own interface, so nothing loops.
//! * **WireGuard** (Secure VPN): all IPv4 traffic goes through the tunnel;
//!   DNS to the gateway is filtered before it enters the tunnel. The UDP
//!   socket is `protect()`ed so it bypasses the interface.
//!
//! When the tunnel fails the interface stays up and traffic goes nowhere
//! (fail closed); Android's *Block connections without VPN* setting extends
//! that to the time the app is not running.

use crate::core::{lock, Core, CoreError, Result};
use crate::dnsfilter::{Decision, Filter, Forwarder};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use ss_core::entitlement::FREE_VPN_MONTHLY_BYTES;
use ss_platform::tun::FdDevice;
use ss_store::Store;
use ss_vpn::keys::{client_address, gateway_address, KeyPair};
use ss_vpn::settings::{auto_gateway, Usage, VpnSettings, DEVICE_KEY, SETTINGS_KEY, USAGE_KEY};
use ss_vpn::tunnel::{Client, ClientConfig, PacketIo};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Virtual DNS address of the DNS-only interface.
pub const DNS_ONLY_RESOLVER: Ipv4Addr = Ipv4Addr::new(10, 111, 222, 1);
/// Interface address in DNS-only mode.
pub const DNS_ONLY_ADDRESS: Ipv4Addr = Ipv4Addr::new(10, 111, 222, 2);
/// Interface IPv6 address in WireGuard mode: IPv6 is routed into the
/// interface only to be dropped there (the tunnel carries IPv4), so apps fall
/// back to IPv4 instead of leaking around the VPN (audit C-02).
pub const BLACKHOLE_V6: &str = "fd00:5ec:5ec::2";
/// Interface MTU (WireGuard overhead on a 1500-byte path).
pub const MTU: u16 = 1420;

/// Interface mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Filter DNS only.
    Dns,
    /// Full WireGuard tunnel.
    Wireguard,
}

/// What Kotlin asks for.
#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    /// Mode.
    pub mode: Mode,
    /// Gateway id (`None`: automatic location).
    #[serde(default)]
    pub gateway: Option<String>,
    /// The network's resolvers (DNS-only forwarding), e.g. `"192.168.1.1"`.
    #[serde(default)]
    pub upstreams: Vec<String>,
}

/// Interface settings for `VpnService.Builder`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Plan {
    /// Mode.
    pub mode: Mode,
    /// Interface address.
    pub address: String,
    /// Its prefix length.
    pub prefix: u8,
    /// IPv6 interface address (`/128`), WireGuard mode only.
    pub address6: Option<String>,
    /// Routes (`a.b.c.d/n`).
    pub routes: Vec<String>,
    /// DNS servers handed to Android.
    pub dns: Vec<String>,
    /// MTU.
    pub mtu: u16,
    /// Gateway id (WireGuard).
    pub gateway: Option<String>,
    /// Gateway display name (WireGuard).
    pub gateway_name: Option<String>,
}

/// A plan plus what starting needs.
#[derive(Debug, Clone)]
pub struct Prepared {
    /// Interface settings.
    pub plan: Plan,
    tunnel: Option<ClientConfig>,
    upstreams: Vec<SocketAddr>,
}

fn device_key(store: &Store) -> Result<KeyPair> {
    if let Ok(Some(v)) = store.get_setting(DEVICE_KEY) {
        let secret = serde_json::from_str::<String>(&v)
            .ok()
            .and_then(|h| hex::decode(h).ok())
            .and_then(|b| ss_platform::keyprotect::unprotect(&b).ok())
            .and_then(|s| <[u8; 32]>::try_from(s.as_slice()).ok());
        if let Some(s) = secret {
            return Ok(KeyPair::from_secret(s));
        }
    }
    let k = KeyPair::generate().map_err(|e| CoreError::Invalid(e.to_string()))?;
    let blob = ss_platform::keyprotect::protect(&k.secret_bytes())
        .map_err(|e| CoreError::Invalid(e.to_string()))?;
    store.set_setting(DEVICE_KEY, &format!("\"{}\"", hex::encode(blob)))?;
    Ok(k)
}

/// Bytes used this month.
pub fn usage(store: &Store) -> u64 {
    Usage::from_json(store.get_setting(USAGE_KEY).ok().flatten().as_deref()).used(ss_store::now())
}

fn add_usage(store: &Store, bytes: u64) {
    if bytes == 0 {
        return;
    }
    let mut u = Usage::from_json(store.get_setting(USAGE_KEY).ok().flatten().as_deref());
    u.add(bytes, ss_store::now());
    let _ = store.set_setting(USAGE_KEY, &u.to_json());
}

fn parse_upstreams(list: &[String]) -> Vec<SocketAddr> {
    let mut v: Vec<SocketAddr> = list
        .iter()
        .filter_map(|s| s.trim().parse::<IpAddr>().ok())
        .filter(|ip| *ip != IpAddr::V4(DNS_ONLY_RESOLVER) && !ip.is_unspecified())
        .map(|ip| SocketAddr::new(ip, 53))
        .collect();
    v.dedup();
    if v.is_empty() {
        // The network gave none (or only our own address): public fallback.
        v = vec![
            SocketAddr::new(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)), 53),
            SocketAddr::new(IpAddr::V4(Ipv4Addr::new(9, 9, 9, 9)), 53),
        ];
    }
    v
}

/// Work out the interface for `req`: checks the tier (Free: automatic
/// location and the monthly allowance only), resolves the gateway endpoint
/// (before the interface exists, so normal DNS still works).
///
/// # Errors
/// Unknown or unavailable gateway, allowance used up, unresolvable endpoint.
pub fn plan(core: &Core, req: &Request) -> Result<Prepared> {
    let upstreams = parse_upstreams(&req.upstreams);
    if req.mode == Mode::Dns {
        return Ok(Prepared {
            plan: Plan {
                mode: Mode::Dns,
                address: DNS_ONLY_ADDRESS.to_string(),
                prefix: 32,
                address6: None,
                routes: vec![format!("{DNS_ONLY_RESOLVER}/32")],
                dns: vec![DNS_ONLY_RESOLVER.to_string()],
                mtu: MTU,
                gateway: None,
                gateway_name: None,
            },
            tunnel: None,
            upstreams,
        });
    }
    let premium = core.tier() != "free";
    let (settings, used, key) = core.with_store(|s| {
        let st = VpnSettings::from_json(s.get_setting(SETTINGS_KEY).ok().flatten().as_deref());
        (st, usage(s), device_key(s))
    });
    let key = key?;
    if !premium && used >= FREE_VPN_MONTHLY_BYTES {
        return Err(CoreError::Invalid("quota_exhausted".into()));
    }
    let dir = settings.directory();
    let bad = |e: ss_vpn::directory::DirectoryError| CoreError::Invalid(e.to_string());
    let (gw, stealth) = if settings.china_mode {
        // China mode: the first candidate whose TLS:443 endpoint accepts a
        // connection (probed before the interface exists).
        let list = match &req.gateway {
            Some(id) => dir
                .iter()
                .filter(|g| &g.id == id && g.stealth.is_some())
                .cloned()
                .collect(),
            None => ss_vpn::directory::china_candidates(&dir, premium),
        };
        let gw = list
            .into_iter()
            .find(|g| {
                g.resolve_stealth().is_ok_and(|a| {
                    std::net::TcpStream::connect_timeout(&a, Duration::from_secs(4)).is_ok()
                })
            })
            .ok_or_else(|| CoreError::Invalid("china_mode_unavailable".into()))?;
        let ep = gw.stealth.clone();
        (gw, ep)
    } else {
        let auto = auto_gateway(&dir, premium).cloned();
        let gw = match &req.gateway {
            None => auto,
            Some(id) => dir.iter().find(|g| &g.id == id).cloned(),
        }
        .ok_or_else(|| CoreError::Invalid("no such location".into()))?;
        (gw, None)
    };
    if gw.premium && !premium {
        return Err(CoreError::Invalid("premium_location".into()));
    }
    let net = gw.net().map_err(bad)?;
    let endpoint = if stealth.is_some() {
        gw.resolve_stealth().map_err(bad)?
    } else {
        gw.resolve().map_err(bad)?
    };
    let gw_ip = gateway_address(net);
    let me = client_address(&key.public().to_bytes(), net);
    Ok(Prepared {
        plan: Plan {
            mode: Mode::Wireguard,
            address: me.to_string(),
            prefix: net.prefix(),
            address6: Some(BLACKHOLE_V6.into()),
            routes: vec!["0.0.0.0/0".into(), "::/0".into()],
            dns: vec![gw_ip.to_string()],
            mtu: MTU,
            gateway: Some(gw.id.clone()),
            gateway_name: Some(gw.name.clone()),
        },
        tunnel: Some(ClientConfig {
            key,
            gateway_key: gw.key().map_err(bad)?,
            endpoint,
            keepalive: Some(25),
            stealth,
        }),
        upstreams,
    })
}

fn is_ipv6(pkt: &[u8]) -> bool {
    pkt.first().is_some_and(|b| b >> 4 == 6)
}

/// The interface with DNS filtering in front of the tunnel.
struct FilteredIo {
    dev: Arc<FdDevice>,
    filter: Arc<Filter>,
    resolvers: Vec<IpAddr>,
}

impl PacketIo for FilteredIo {
    fn recv(&self, buf: &mut [u8], timeout: Duration) -> io::Result<Option<usize>> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let Some(n) = self.dev.recv(buf, left)? else {
                return Ok(None);
            };
            if is_ipv6(&buf[..n]) {
                // Never reaches the network: see BLACKHOLE_V6.
                if left.is_zero() {
                    return Ok(None);
                }
                continue;
            }
            match self.filter.decide(&buf[..n], &self.resolvers) {
                Decision::Reply(p) => {
                    let _ = self.dev.send(&p);
                }
                // Allowed queries go to the gateway's resolver unchanged.
                Decision::Forward(_) | Decision::Pass => return Ok(Some(n)),
            }
            if left.is_zero() {
                return Ok(None);
            }
        }
    }

    fn send(&self, pkt: &[u8]) -> io::Result<()> {
        self.dev.send(pkt)
    }
}

enum Engine {
    Dns {
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    },
    Tunnel(Client),
}

/// A running interface.
pub struct Vpn {
    plan: Plan,
    engine: Engine,
    started: Instant,
    counted: Mutex<u64>,
    error: Arc<Mutex<Option<String>>>,
}

impl std::fmt::Debug for Vpn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vpn")
            .field("plan", &self.plan)
            .finish_non_exhaustive()
    }
}

fn dns_loop(
    dev: &Arc<FdDevice>,
    filter: &Filter,
    fwd: &Forwarder,
    stop: &AtomicBool,
    error: &Mutex<Option<String>>,
) {
    let resolvers = [IpAddr::V4(DNS_ONLY_RESOLVER)];
    let mut buf = vec![0u8; 65_535];
    while !stop.load(Ordering::Relaxed) {
        match dev.recv(&mut buf, Duration::from_millis(200)) {
            Ok(Some(n)) => match filter.decide(&buf[..n], &resolvers) {
                Decision::Reply(p) => {
                    let _ = dev.send(&p);
                }
                Decision::Forward(q) => {
                    let d = dev.clone();
                    fwd.forward(q, move |p| {
                        let _ = d.send(&p);
                    });
                }
                Decision::Pass => {}
            },
            Ok(None) => {}
            Err(e) => {
                *lock(error) = Some(format!("interface: {e}"));
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

impl Vpn {
    /// Start on the interface `fd` (ownership passes to the VPN; Kotlin
    /// detaches it). `protect` excludes a socket from the interface
    /// (`VpnService.protect`) and is called once, on this thread.
    ///
    /// # Errors
    /// Bad descriptor, socket errors, `protect` refused.
    pub fn start(
        core: &Core,
        prepared: Prepared,
        fd: i32,
        protect: impl FnOnce(i32) -> bool,
    ) -> Result<Self> {
        let dev = Arc::new(FdDevice::adopt(fd)?);
        let error = Arc::new(Mutex::new(None));
        let engine = match prepared.tunnel {
            None => {
                let stop = Arc::new(AtomicBool::new(false));
                let (d, f, s, e) = (dev, core.filter.clone(), stop.clone(), error.clone());
                let fwd = Forwarder::new(prepared.upstreams, Duration::from_secs(4));
                let thread = std::thread::Builder::new()
                    .name("vpn-dns".into())
                    .spawn(move || dns_loop(&d, &f, &fwd, &s, &e))?;
                Engine::Dns {
                    stop,
                    thread: Some(thread),
                }
            }
            Some(cfg) => {
                let resolvers = prepared
                    .plan
                    .dns
                    .iter()
                    .filter_map(|d| d.parse().ok())
                    .collect();
                let io = Arc::new(FilteredIo {
                    dev,
                    filter: core.filter.clone(),
                    resolvers,
                });
                let client = Client::start_with(&cfg, io, |fd| {
                    if protect(fd) {
                        Ok(())
                    } else {
                        Err(io::Error::other("VpnService.protect refused the socket"))
                    }
                })?;
                Engine::Tunnel(client)
            }
        };
        Ok(Self {
            plan: prepared.plan,
            engine,
            started: Instant::now(),
            counted: Mutex::new(0),
            error,
        })
    }

    /// Interface settings in use.
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    fn bytes(&self) -> (u64, u64) {
        match &self.engine {
            Engine::Tunnel(c) => (c.rx_bytes(), c.tx_bytes()),
            Engine::Dns { .. } => (0, 0),
        }
    }

    /// Record traffic since the last call in the monthly usage; returns
    /// `true` when a Free allowance has just run out (the caller stops).
    pub fn account(&self, store: &Store, free: bool) -> bool {
        let (rx, tx) = self.bytes();
        let total = rx.saturating_add(tx);
        let mut c = lock(&self.counted);
        add_usage(store, total.saturating_sub(*c));
        *c = total;
        free && matches!(self.engine, Engine::Tunnel(_)) && usage(store) >= FREE_VPN_MONTHLY_BYTES
    }

    /// Status for the app.
    pub fn status(&self, filter: &Filter) -> Value {
        let (rx, tx) = self.bytes();
        let (handshake, err) = match &self.engine {
            Engine::Tunnel(c) => (
                c.last_handshake().map(|d| d.as_secs()),
                c.last_error().or_else(|| lock(&self.error).clone()),
            ),
            Engine::Dns { .. } => (None, lock(&self.error).clone()),
        };
        let (queries, blocked) = filter.counts();
        json!({
            "running": true,
            "plan": self.plan,
            "uptime": self.started.elapsed().as_secs(),
            "rx": rx,
            "tx": tx,
            "handshake_age": handshake,
            "error": err,
            "dns_queries": queries,
            "dns_blocked": blocked,
            "recent_blocked": filter.recent(),
        })
    }

    /// Stop and release the interface.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        match &mut self.engine {
            Engine::Dns { stop, thread } => {
                stop.store(true, Ordering::Relaxed);
                if let Some(t) = thread.take() {
                    let _ = t.join();
                }
            }
            Engine::Tunnel(_) => {}
        }
    }
}

impl Drop for Vpn {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
#[allow(clippy::many_single_char_names)]
mod tests {
    use super::*;
    use crate::packet::{build_udp, parse_udp};
    use std::os::fd::IntoRawFd;
    use std::os::unix::net::UnixDatagram;

    fn core(dir: &std::path::Path) -> Core {
        Core::open(dir, &[], ss_account::Kdf::insecure_for_tests()).unwrap()
    }

    #[test]
    fn dns_plan_and_upstreams() {
        let d = tempfile::tempdir().unwrap();
        let c = core(d.path());
        let p = plan(
            &c,
            &Request {
                mode: Mode::Dns,
                gateway: None,
                upstreams: vec!["10.111.222.1".into(), "bogus".into()],
            },
        )
        .unwrap();
        assert_eq!(p.plan.routes, vec!["10.111.222.1/32"]);
        assert_eq!(p.upstreams.len(), 2, "fallback resolvers");
        assert!(p.tunnel.is_none());
        assert_eq!(
            parse_upstreams(&["192.168.1.1".into(), "192.168.1.1".into()]),
            vec!["192.168.1.1:53".parse().unwrap()]
        );
    }

    #[test]
    fn wireguard_plan_respects_tier_and_keeps_device_key() {
        let d = tempfile::tempdir().unwrap();
        let c = core(d.path());
        c.vpn_set_demo_host("127.0.0.1").unwrap();
        let req = Request {
            mode: Mode::Wireguard,
            gateway: None,
            upstreams: vec![],
        };
        let a = plan(&c, &req).unwrap();
        let b = plan(&c, &req).unwrap();
        assert_eq!(a.plan.address, b.plan.address, "stable device key");
        assert_eq!(a.plan.routes, vec!["0.0.0.0/0", "::/0"]);
        assert_eq!(a.plan.address6.as_deref(), Some(BLACKHOLE_V6));
        assert!(a.plan.dns[0].ends_with(".1"));
        // A fresh install runs the trial: every location, no allowance.
        assert_ne!(c.tier(), "free");
        let ams = plan(
            &c,
            &Request {
                gateway: Some("demo-ams".into()),
                ..req.clone()
            },
        )
        .unwrap();
        assert_eq!(ams.plan.gateway.as_deref(), Some("demo-ams"));
        c.with_store(|s| add_usage(s, FREE_VPN_MONTHLY_BYTES));
        assert!(plan(&c, &req).is_ok(), "no allowance outside Free");
        assert!(c.with_store(usage) >= FREE_VPN_MONTHLY_BYTES);
        assert!(plan(
            &c,
            &Request {
                gateway: Some("nope".into()),
                ..req
            }
        )
        .is_err());
    }

    #[test]
    fn dns_only_interface_answers_and_forwards() {
        let d = tempfile::tempdir().unwrap();
        let c = core(d.path());
        c.set_web_settings(&json!({"block_domains": ["blocked.test"]}))
            .unwrap();
        // A fake upstream resolver on loopback answering every query.
        let up = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let up_addr = up.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut b = [0u8; 1500];
            while let Ok((n, from)) = up.recv_from(&mut b) {
                let mut r = b[..n].to_vec();
                r[2] |= 0x80; // QR
                let _ = up.send_to(&r, from);
            }
        });
        let (os_side, vpn_side) = UnixDatagram::pair().unwrap();
        os_side
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut prepared = plan(
            &c,
            &Request {
                mode: Mode::Dns,
                gateway: None,
                upstreams: vec![],
            },
        )
        .unwrap();
        prepared.upstreams = vec![up_addr];
        let vpn = Vpn::start(&c, prepared, vpn_side.into_raw_fd(), |_| true).unwrap();
        let query = |name: &str| {
            let mut m = vec![0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
            for l in name.split('.') {
                m.push(u8::try_from(l.len()).unwrap());
                m.extend_from_slice(l.as_bytes());
            }
            m.extend_from_slice(&[0, 0, 1, 0, 1]);
            build_udp(
                IpAddr::V4(DNS_ONLY_ADDRESS),
                IpAddr::V4(DNS_ONLY_RESOLVER),
                40000,
                53,
                &m,
            )
            .unwrap()
        };
        let mut buf = [0u8; 1500];
        os_side.send(&query("www.blocked.test")).unwrap();
        let n = os_side.recv(&mut buf).unwrap();
        let u = parse_udp(&buf[..n]).unwrap();
        assert_eq!((u.sport, u.dport), (53, 40000));
        assert!(
            u.payload.windows(4).any(|w| w == [0, 0, 0, 0]),
            "0.0.0.0 answer"
        );
        os_side.send(&query("example.org")).unwrap();
        let n = os_side.recv(&mut buf).unwrap();
        let u = parse_udp(&buf[..n]).unwrap();
        assert_eq!(&u.payload[..2], &[0x12, 0x34]);
        let st = vpn.status(&c.filter);
        assert_eq!(st["dns_blocked"], 1);
        assert_eq!(st["plan"]["mode"], "dns");
        assert!(!vpn.account(&c.store().unwrap(), true));
        vpn.stop();
    }

    #[test]
    fn filtered_io_drops_ipv6_and_answers_blocked_dns() {
        let d = tempfile::tempdir().unwrap();
        let c = core(d.path());
        c.set_web_settings(&json!({"block_domains": ["blocked.test"]}))
            .unwrap();
        let (os_side, vpn_side) = UnixDatagram::pair().unwrap();
        os_side
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let gw: IpAddr = "100.96.0.1".parse().unwrap();
        let me: IpAddr = "100.96.0.7".parse().unwrap();
        let io = FilteredIo {
            dev: Arc::new(FdDevice::adopt(vpn_side.into_raw_fd()).unwrap()),
            filter: c.filter.clone(),
            resolvers: vec![gw],
        };
        let v6 = build_udp(
            "fd00:5ec:5ec::2".parse().unwrap(),
            "2001:db8::1".parse().unwrap(),
            1000,
            443,
            b"x",
        )
        .unwrap();
        let mut q = vec![0x55, 0x66, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for l in ["www", "blocked", "test"] {
            q.push(u8::try_from(l.len()).unwrap());
            q.extend_from_slice(l.as_bytes());
        }
        q.extend_from_slice(&[0, 0, 1, 0, 1]);
        let dns = build_udp(me, gw, 40001, 53, &q).unwrap();
        let other = build_udp(me, "192.0.2.9".parse().unwrap(), 1000, 443, b"y").unwrap();
        for p in [&v6, &dns, &other] {
            os_side.send(p).unwrap();
        }
        let mut buf = [0u8; 1500];
        // Only the ordinary IPv4 packet goes on to the tunnel.
        let n = io.recv(&mut buf, Duration::from_secs(2)).unwrap().unwrap();
        assert_eq!(&buf[..n], other.as_slice());
        assert!(io
            .recv(&mut buf, Duration::from_millis(100))
            .unwrap()
            .is_none());
        // The blocked lookup was answered straight back into the interface.
        let n = os_side.recv(&mut buf).unwrap();
        let u = parse_udp(&buf[..n]).unwrap();
        assert_eq!(
            (u.sport, u.dport, &u.payload[..2]),
            (53, 40001, &[0x55u8, 0x66][..])
        );
        io.send(b"in").unwrap();
        assert_eq!(os_side.recv(&mut buf).unwrap(), 2);
    }
}
