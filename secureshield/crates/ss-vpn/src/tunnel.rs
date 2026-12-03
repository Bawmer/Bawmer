//! WireGuard client data plane: UDP socket ↔ boringtun ↔ packet device.

use crate::keys::KeyPair;
use boringtun::noise::{Tunn, TunnResult};
use boringtun::x25519::PublicKey;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Largest IP packet handled.
pub const MTU: usize = 1420;
const BUF: usize = 65_536;

/// A packet device: the OS TUN adapter, or an in-memory pipe in tests.
pub trait PacketIo: Send + Sync {
    /// Next outbound packet from the OS, or `None` after `timeout`.
    ///
    /// # Errors
    /// Device errors (the tunnel stops).
    fn recv(&self, buf: &mut [u8], timeout: Duration) -> io::Result<Option<usize>>;
    /// Deliver an inbound packet to the OS.
    ///
    /// # Errors
    /// Device errors (the packet is dropped).
    fn send(&self, pkt: &[u8]) -> io::Result<()>;
}

/// Client settings.
#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// This device's key.
    pub key: KeyPair,
    /// Gateway public key.
    pub gateway_key: [u8; 32],
    /// Gateway endpoint.
    pub endpoint: SocketAddr,
    /// Keepalive interval (seconds) to hold NAT mappings open.
    pub keepalive: Option<u16>,
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    rx: AtomicU64,
    tx: AtomicU64,
    error: Mutex<Option<String>>,
}

/// A running tunnel.
pub struct Client {
    shared: Arc<Shared>,
    tunn: Arc<Mutex<Tunn>>,
    threads: Vec<JoinHandle<()>>,
    local: SocketAddr,
    started: Instant,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("local", &self.local)
            .finish_non_exhaustive()
    }
}

fn is_timeout(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

fn net_loop(
    sock: &UdpSocket,
    tunn: &Mutex<Tunn>,
    shared: &Shared,
    io: &dyn PacketIo,
    ep_ip: IpAddr,
) {
    let mut buf = vec![0u8; BUF];
    let mut out = vec![0u8; BUF];
    let mut tick = Instant::now();
    while !shared.stop.load(Ordering::Relaxed) {
        match sock.recv(&mut buf) {
            Ok(n) => {
                let mut t = lock(tunn);
                let mut flush = false;
                match t.decapsulate(Some(ep_ip), &buf[..n], &mut out) {
                    TunnResult::WriteToNetwork(p) => {
                        let _ = sock.send(p);
                        flush = true;
                    }
                    TunnResult::WriteToTunnelV4(p, _) | TunnResult::WriteToTunnelV6(p, _) => {
                        shared.rx.fetch_add(p.len() as u64, Ordering::Relaxed);
                        let _ = io.send(p);
                    }
                    TunnResult::Done | TunnResult::Err(_) => {}
                }
                while flush {
                    match t.decapsulate(None, &[], &mut out) {
                        TunnResult::WriteToNetwork(p) => {
                            let _ = sock.send(p);
                        }
                        _ => flush = false,
                    }
                }
            }
            // ICMP port unreachable surfaces as ConnectionRefused on connected sockets.
            Err(e) if is_timeout(&e) || e.kind() == io::ErrorKind::ConnectionRefused => {}
            Err(e) => {
                *lock(&shared.error) = Some(format!("network: {e}"));
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        if tick.elapsed() >= Duration::from_millis(250) {
            tick = Instant::now();
            // An expired session re-initiates on the next packet or timer.
            if let TunnResult::WriteToNetwork(p) = lock(tunn).update_timers(&mut out) {
                let _ = sock.send(p);
            }
        }
    }
}

fn dev_loop(sock: &UdpSocket, tunn: &Mutex<Tunn>, shared: &Shared, io: &dyn PacketIo) {
    let mut buf = vec![0u8; BUF];
    let mut out = vec![0u8; BUF];
    while !shared.stop.load(Ordering::Relaxed) {
        match io.recv(&mut buf, Duration::from_millis(100)) {
            Ok(Some(n)) if n > 0 => {
                shared.tx.fetch_add(n as u64, Ordering::Relaxed);
                if let TunnResult::WriteToNetwork(p) = lock(tunn).encapsulate(&buf[..n], &mut out) {
                    let _ = sock.send(p);
                }
            }
            Ok(_) => {}
            Err(e) => {
                *lock(&shared.error) = Some(format!("adapter: {e}"));
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

impl Client {
    /// Bind a socket, send the first handshake and start the data plane.
    ///
    /// # Errors
    /// Socket errors.
    pub fn start(cfg: &ClientConfig, io: Arc<dyn PacketIo>) -> io::Result<Self> {
        Self::start_with(cfg, io, |_| Ok(()))
    }

    /// Like [`Client::start`], but runs `prepare` on the bound socket before
    /// any packet is sent. Android uses it to exclude the socket from the
    /// VPN (`VpnService.protect`), so the tunnel does not route into itself.
    ///
    /// # Errors
    /// Socket errors, or the error returned by `prepare`.
    pub fn start_with(
        cfg: &ClientConfig,
        io: Arc<dyn PacketIo>,
        prepare: impl FnOnce(&UdpSocket) -> io::Result<()>,
    ) -> io::Result<Self> {
        let bind: SocketAddr = if cfg.endpoint.is_ipv4() {
            (Ipv4Addr::UNSPECIFIED, 0).into()
        } else {
            (Ipv6Addr::UNSPECIFIED, 0).into()
        };
        let sock = UdpSocket::bind(bind)?;
        prepare(&sock)?;
        sock.connect(cfg.endpoint)?;
        sock.set_read_timeout(Some(Duration::from_millis(100)))?;
        let local = sock.local_addr()?;
        let sock = Arc::new(sock);
        let mut idx = [0u8; 4];
        getrandom::getrandom(&mut idx).map_err(|e| io::Error::other(e.to_string()))?;
        let tunn = Tunn::new(
            cfg.key.static_secret(),
            PublicKey::from(cfg.gateway_key),
            None,
            cfg.keepalive,
            u32::from_le_bytes(idx) >> 8,
            None,
        );
        let tunn = Arc::new(Mutex::new(tunn));
        let shared = Arc::new(Shared::default());
        {
            let mut out = vec![0u8; 256];
            if let TunnResult::WriteToNetwork(p) =
                lock(&tunn).format_handshake_initiation(&mut out, false)
            {
                let _ = sock.send(p);
            }
        }
        let ep_ip = cfg.endpoint.ip();
        let net = {
            let (sock, tunn, shared, io) = (sock.clone(), tunn.clone(), shared.clone(), io.clone());
            std::thread::Builder::new()
                .name("vpn-net".into())
                .spawn(move || net_loop(&sock, &tunn, &shared, &*io, ep_ip))?
        };
        let dev = {
            let (tunn, shared) = (tunn.clone(), shared.clone());
            std::thread::Builder::new()
                .name("vpn-dev".into())
                .spawn(move || dev_loop(&sock, &tunn, &shared, &*io))?
        };
        Ok(Self {
            shared,
            tunn,
            threads: vec![net, dev],
            local,
            started: Instant::now(),
        })
    }

    /// Time since the last completed handshake.
    pub fn last_handshake(&self) -> Option<Duration> {
        lock(&self.tunn).stats().0
    }

    /// Wait until a handshake has completed.
    pub fn wait_for_handshake(&self, timeout: Duration) -> bool {
        let t0 = Instant::now();
        while t0.elapsed() < timeout {
            if self.last_handshake().is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    /// Bytes received from the tunnel (inner packets).
    pub fn rx_bytes(&self) -> u64 {
        self.shared.rx.load(Ordering::Relaxed)
    }

    /// Bytes sent into the tunnel (inner packets).
    pub fn tx_bytes(&self) -> u64 {
        self.shared.tx.load(Ordering::Relaxed)
    }

    /// Local UDP address (the kill switch allows exactly this flow).
    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }

    /// Uptime.
    pub fn uptime(&self) -> Duration {
        self.started.elapsed()
    }

    /// Last device or network error, if any.
    pub fn last_error(&self) -> Option<String> {
        lock(&self.shared.error).clone()
    }

    /// Stop the data plane and wait for its threads.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl PacketIo for ss_platform::tun::Tun {
    fn recv(&self, buf: &mut [u8], timeout: Duration) -> io::Result<Option<usize>> {
        ss_platform::tun::Tun::recv(self, buf, timeout)
    }

    fn send(&self, pkt: &[u8]) -> io::Result<()> {
        ss_platform::tun::Tun::send(self, pkt)
    }
}

/// In-memory packet device: the test side reads what the tunnel delivers and
/// injects packets as if the OS had sent them.
#[derive(Default)]
pub struct MemoryIo {
    to_tunnel: Mutex<std::collections::VecDeque<Vec<u8>>>,
    from_tunnel: Mutex<std::collections::VecDeque<Vec<u8>>>,
    cv: std::sync::Condvar,
}

impl MemoryIo {
    /// New device.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Inject an outbound packet (as if an application sent it).
    pub fn inject(&self, pkt: Vec<u8>) {
        lock(&self.to_tunnel).push_back(pkt);
        self.cv.notify_all();
    }

    /// Wait for an inbound packet matching `pred`.
    pub fn wait_for(&self, timeout: Duration, pred: impl Fn(&[u8]) -> bool) -> Option<Vec<u8>> {
        let t0 = Instant::now();
        loop {
            {
                let mut q = lock(&self.from_tunnel);
                if let Some(i) = q.iter().position(|p| pred(p)) {
                    return q.remove(i);
                }
            }
            if t0.elapsed() > timeout {
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl PacketIo for MemoryIo {
    fn recv(&self, buf: &mut [u8], timeout: Duration) -> io::Result<Option<usize>> {
        let q = lock(&self.to_tunnel);
        let (mut q, _) = self
            .cv
            .wait_timeout_while(q, timeout, |q| q.is_empty())
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(q.pop_front().map(|p| {
            let n = p.len().min(buf.len());
            buf[..n].copy_from_slice(&p[..n]);
            n
        }))
    }

    fn send(&self, pkt: &[u8]) -> io::Result<()> {
        lock(&self.from_tunnel).push_back(pkt.to_vec());
        Ok(())
    }
}
