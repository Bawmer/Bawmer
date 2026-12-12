//! Stealth transport ("China mode"): WireGuard datagrams carried inside a
//! TLS 1.3 connection to TCP port 443 that looks like an ordinary HTTPS
//! WebSocket upgrade.
//!
//! Networks that block or throttle WireGuard (deep packet inspection such
//! as the Great Firewall) see a TLS session to a web server. The gateway
//! side is a relay in front of the normal UDP gateway:
//!
//! ```text
//! client ── TLS:443 ── [stealth relay] ── UDP 127.0.0.1 ── WireGuard gateway
//! ```
//!
//! * **Authentication of the upgrade.** The client sends
//!   `Authorization: Bearer <token>`, `token = HMAC-SHA256(gateway public
//!   key, "ss-stealth-v1|<unix minute>")`, accepted for ±2 minutes. The
//!   gateway key comes from the signed directory, so a censor's active
//!   probe without it gets a plain `nginx` 404 page, as from any web server.
//! * **TLS is camouflage, not the security layer.** WireGuard inside
//!   authenticates the gateway and encrypts the traffic. The TLS
//!   certificate is checked only when the directory pins its SHA-256
//!   (`stealth.pin`); without a pin any certificate is accepted.
//! * **Framing.** `u16 payload length | u16 padding length | payload |
//!   padding`, big-endian. Datagrams under 256 bytes (WireGuard handshakes,
//!   keepalives) get 0–96 random padding bytes so their fixed sizes do not
//!   show through the TLS record lengths.

use hmac::{Hmac, Mac};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{ClientConnection, DigitallySignedStruct, ServerConnection, SignatureScheme};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::tunnel::{lock, RawSock, Transport};

/// Protocol label in the token.
pub const VERSION: &str = "ss-stealth-v1";
/// Default TLS port.
pub const DEFAULT_PORT: u16 = 443;
/// Token validity either side of the current minute.
pub const SKEW_MINUTES: u64 = 2;
/// Largest HTTP request head accepted by the relay.
const MAX_HEAD: usize = 8 * 1024;
/// Relay: concurrent connections.
const MAX_CONNS: usize = 1024;
/// Relay: idle connections are closed after this long.
const IDLE: Duration = Duration::from_secs(300);
/// Path of the upgrade request.
const PATH: &str = "/ws";

/// Stealth endpoint of a gateway (directory entry).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StealthEndpoint {
    /// `host:port` of the TLS listener (normally port 443).
    pub endpoint: String,
    /// TLS server name sent in the handshake (a cover domain); defaults to
    /// the endpoint host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sni: Option<String>,
    /// SHA-256 (hex) of the relay's certificate; checked when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
}

impl StealthEndpoint {
    /// Host part of the endpoint.
    pub fn host(&self) -> &str {
        self.endpoint
            .rsplit_once(':')
            .map_or(self.endpoint.as_str(), |(h, _)| h)
            .trim_start_matches('[')
            .trim_end_matches(']')
    }

    /// Server name for TLS.
    pub fn server_name(&self) -> String {
        self.sni
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.host().to_owned())
    }

    /// Parsed pin.
    pub fn pin_bytes(&self) -> Option<[u8; 32]> {
        self.pin
            .as_deref()
            .and_then(|p| hex_decode(p.trim()))
            .and_then(|b| b.try_into().ok())
    }

    /// Validate the fields.
    ///
    /// # Errors
    /// What is wrong.
    pub fn validate(&self) -> Result<(), String> {
        let (host, port) = self
            .endpoint
            .rsplit_once(':')
            .ok_or_else(|| "stealth endpoint must be host:port".to_owned())?;
        if host.is_empty() || port.parse::<u16>().map_or(true, |p| p == 0) {
            return Err("stealth endpoint must be host:port".into());
        }
        if self.pin.is_some() && self.pin_bytes().is_none() {
            return Err("stealth pin must be 64 hex characters".into());
        }
        Ok(())
    }
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

fn hex(b: &[u8]) -> String {
    use std::fmt::Write as _;
    b.iter()
        .fold(String::with_capacity(b.len() * 2), |mut s, x| {
            let _ = write!(s, "{x:02x}");
            s
        })
}

fn unix_minute() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() / 60)
}

fn mac(gateway_key: &[u8; 32], minute: u64) -> Hmac<Sha256> {
    let mut m = Hmac::<Sha256>::new_from_slice(gateway_key).expect("any key length");
    m.update(format!("{VERSION}|{minute}").as_bytes());
    m
}

/// Upgrade token for `gateway_key` at `minute`.
pub fn token(gateway_key: &[u8; 32], minute: u64) -> String {
    hex(&mac(gateway_key, minute).finalize().into_bytes())
}

/// Whether `tok` is valid for `gateway_key` within ±[`SKEW_MINUTES`] of
/// `minute` (constant-time comparison).
pub fn token_valid(gateway_key: &[u8; 32], tok: &str, minute: u64) -> bool {
    let Some(raw) = hex_decode(tok.trim()) else {
        return false;
    };
    (minute.saturating_sub(SKEW_MINUTES)..=minute + SKEW_MINUTES)
        .any(|m| mac(gateway_key, m).verify_slice(&raw).is_ok())
}

/// SHA-256 of a certificate (for `pin`).
pub fn cert_sha256(der: &[u8]) -> String {
    hex(&Sha256::digest(der))
}

// ---------------------------------------------------------------------------
// Framing
// ---------------------------------------------------------------------------

/// Bytes read from the socket at a time.
const READ_CHUNK: usize = 64 * 1024;
/// Socket buffer size asked for (the OS may cap it).
pub(crate) const SOCK_BUF: usize = 4 * 1024 * 1024;

/// Larger kernel buffers: fewer stalls on fast or long-distance links.
fn tune_tcp(sock: &TcpStream) {
    let s = socket2::SockRef::from(sock);
    let _ = s.set_recv_buffer_size(SOCK_BUF);
    let _ = s.set_send_buffer_size(SOCK_BUF);
}

thread_local! {
    static PAD_RNG: std::cell::Cell<u64> = std::cell::Cell::new({
        let mut b = [0u8; 8];
        let _ = getrandom::getrandom(&mut b);
        u64::from_le_bytes(b) | 1
    });
}

/// Padding length for a datagram (0–96 bytes under 256 bytes). A per-thread
/// xorshift seeded from the OS: the length only blurs packet sizes inside
/// TLS, so it needs no system call per packet.
fn padding_for(len: usize) -> usize {
    if len >= 256 {
        return 0;
    }
    PAD_RNG.with(|r| {
        let mut x = r.get();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        r.set(x);
        usize::try_from(x % 97).unwrap_or(0)
    })
}

/// Encode one datagram as a frame.
///
/// # Errors
/// Datagrams over 65 535 bytes.
pub fn encode_frame(payload: &[u8]) -> io::Result<Vec<u8>> {
    let len = u16::try_from(payload.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "datagram too large"))?;
    let pad = padding_for(payload.len());
    let mut f = Vec::with_capacity(4 + payload.len() + pad);
    f.extend_from_slice(&len.to_be_bytes());
    f.extend_from_slice(&u16::try_from(pad).unwrap_or(0).to_be_bytes());
    f.extend_from_slice(payload);
    // Padding content is encrypted by TLS; zeros are as good as random.
    f.resize(4 + payload.len() + pad, 0);
    Ok(f)
}

/// Take every complete frame out of `buf`.
pub fn drain_frames(buf: &mut Vec<u8>, out: &mut VecDeque<Vec<u8>>) {
    let mut off = 0;
    while buf.len() - off >= 4 {
        let len = usize::from(u16::from_be_bytes([buf[off], buf[off + 1]]));
        let pad = usize::from(u16::from_be_bytes([buf[off + 2], buf[off + 3]]));
        if buf.len() - off < 4 + len + pad {
            break;
        }
        out.push_back(buf[off + 4..off + 4 + len].to_vec());
        off += 4 + len + pad;
    }
    buf.drain(..off);
}

// ---------------------------------------------------------------------------
// TLS plumbing shared by both ends
// ---------------------------------------------------------------------------

/// One TLS connection with a reader that does not hold the lock while it
/// waits on the socket, so sending never waits for receiving.
struct Tls<C> {
    conn: Mutex<C>,
    read_sock: TcpStream,
    write_sock: Mutex<TcpStream>,
    plain: Mutex<(Vec<u8>, VecDeque<Vec<u8>>)>,
    /// Socket read buffer, reused (only the reading thread uses it).
    rbuf: Mutex<Vec<u8>>,
    closed: AtomicBool,
}

trait Conn: Send {
    fn c_read_tls(&mut self, rd: &mut dyn Read) -> io::Result<usize>;
    fn c_process(&mut self) -> io::Result<()>;
    fn c_plaintext(&mut self, out: &mut Vec<u8>) -> io::Result<()>;
    fn c_write_plain(&mut self, data: &[u8]) -> io::Result<()>;
    fn c_wants_write(&self) -> bool;
    fn c_write_tls(&mut self, wr: &mut dyn Write) -> io::Result<usize>;
}

macro_rules! impl_conn {
    ($t:ty) => {
        impl Conn for $t {
            fn c_read_tls(&mut self, rd: &mut dyn Read) -> io::Result<usize> {
                self.read_tls(rd)
            }
            fn c_process(&mut self) -> io::Result<()> {
                self.process_new_packets()
                    .map(|_| ())
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
            }
            fn c_plaintext(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
                let mut chunk = [0u8; 16 * 1024];
                loop {
                    match self.reader().read(&mut chunk) {
                        Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                        Ok(n) => out.extend_from_slice(&chunk[..n]),
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                        Err(e) => return Err(e),
                    }
                }
            }
            fn c_write_plain(&mut self, data: &[u8]) -> io::Result<()> {
                self.writer().write_all(data)
            }
            fn c_wants_write(&self) -> bool {
                self.wants_write()
            }
            fn c_write_tls(&mut self, wr: &mut dyn Write) -> io::Result<usize> {
                self.write_tls(wr)
            }
        }
    };
}
impl_conn!(ClientConnection);
impl_conn!(ServerConnection);

impl<C> Tls<C>
where
    C: Conn,
{
    fn new(conn: C, sock: TcpStream) -> io::Result<Self> {
        sock.set_nodelay(true)?;
        sock.set_read_timeout(Some(Duration::from_millis(100)))?;
        tune_tcp(&sock);
        Ok(Self {
            conn: Mutex::new(conn),
            read_sock: sock.try_clone()?,
            write_sock: Mutex::new(sock),
            plain: Mutex::new((Vec::new(), VecDeque::new())),
            rbuf: Mutex::new(vec![0u8; READ_CHUNK]),
            closed: AtomicBool::new(false),
        })
    }

    fn flush(&self, conn: &mut C) -> io::Result<()> {
        let mut w = lock(&self.write_sock);
        while conn.c_wants_write() {
            conn.c_write_tls(&mut *w)?;
        }
        Ok(())
    }

    /// Send plaintext bytes.
    fn send_plain(&self, data: &[u8]) -> io::Result<()> {
        if self.closed.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let mut c = lock(&self.conn);
        c.c_write_plain(data)?;
        self.flush(&mut c)
    }

    /// Read from the socket once (up to the socket timeout) and move any
    /// decrypted bytes into the plaintext buffer.
    fn pump(&self) -> io::Result<()> {
        let mut buf = lock(&self.rbuf);
        let n = match (&self.read_sock).read(&mut buf) {
            Ok(0) => {
                self.closed.store(true, Ordering::Relaxed);
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            Ok(n) => n,
            Err(e) => return Err(e),
        };
        let mut c = lock(&self.conn);
        let mut p = lock(&self.plain);
        let mut rd = &buf[..n];
        while !rd.is_empty() {
            let r = c
                .c_read_tls(&mut rd)
                .and_then(|_| c.c_process())
                // Drain after every batch: rustls refuses more ciphertext
                // once its plaintext buffer is full, which used to drop the
                // connection under sustained load.
                .and_then(|()| c.c_plaintext(&mut p.0));
            if let Err(e) = r {
                self.closed.store(true, Ordering::Relaxed);
                let _ = self.flush(&mut c);
                return Err(e);
            }
        }
        drop(p);
        self.flush(&mut c)?;
        Ok(())
    }

    /// Next frame, waiting up to one socket timeout.
    fn recv_frame(&self) -> io::Result<Option<Vec<u8>>> {
        {
            let mut p = lock(&self.plain);
            let (buf, q) = &mut *p;
            drain_frames(buf, q);
            if let Some(f) = q.pop_front() {
                return Ok(Some(f));
            }
        }
        match self.pump() {
            Ok(()) => {}
            Err(e) if is_timeout(&e) => return Ok(None),
            Err(e) => return Err(e),
        }
        let mut p = lock(&self.plain);
        let (buf, q) = &mut *p;
        drain_frames(buf, q);
        Ok(q.pop_front())
    }

    /// Plaintext up to and including the end of an HTTP head.
    fn read_head(&self, deadline: Instant) -> io::Result<String> {
        loop {
            {
                let mut p = lock(&self.plain);
                if let Some(i) = find(&p.0, b"\r\n\r\n") {
                    let head: Vec<u8> = p.0.drain(..i + 4).collect();
                    return Ok(String::from_utf8_lossy(&head).into_owned());
                }
                if p.0.len() > MAX_HEAD {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "head too large"));
                }
            }
            if Instant::now() >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match self.pump() {
                Ok(()) => {}
                Err(e) if is_timeout(&e) => {}
                Err(e) => return Err(e),
            }
        }
    }

    fn shutdown(&self) {
        self.closed.store(true, Ordering::Relaxed);
        let _ = lock(&self.write_sock).shutdown(std::net::Shutdown::Both);
    }
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

fn is_timeout(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

/// Accepts the relay's certificate when it matches the pin, or any
/// certificate without one (WireGuard authenticates the gateway).
#[derive(Debug)]
struct PinVerifier {
    pin: Option<[u8; 32]>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for PinVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        match self.pin {
            Some(p) if Sha256::digest(end_entity.as_ref()).as_slice() != p => Err(
                rustls::Error::General("stealth relay certificate does not match the pin".into()),
            ),
            _ => Ok(ServerCertVerified::assertion()),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Client end of a stealth connection; carries WireGuard datagrams.
pub struct StealthClient {
    tls: Tls<ClientConnection>,
    peer: SocketAddr,
}

impl std::fmt::Debug for StealthClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StealthClient")
            .field("peer", &self.peer)
            .finish_non_exhaustive()
    }
}

/// Raw handle of a socket (for `prepare` callbacks such as Android's
/// `VpnService.protect`).
fn raw(s: &socket2::Socket) -> RawSock {
    #[cfg(unix)]
    {
        std::os::fd::AsRawFd::as_raw_fd(s)
    }
    #[cfg(windows)]
    {
        std::os::windows::io::AsRawSocket::as_raw_socket(s)
    }
}

impl StealthClient {
    /// Connect to `addr`, run the TLS handshake and the authenticated
    /// upgrade. `prepare` runs on the socket before it connects.
    ///
    /// # Errors
    /// Network, TLS, or the relay refusing the upgrade.
    pub fn connect(
        addr: SocketAddr,
        ep: &StealthEndpoint,
        gateway_key: &[u8; 32],
        timeout: Duration,
        prepare: impl FnOnce(RawSock) -> io::Result<()>,
    ) -> io::Result<Self> {
        let sock = socket2::Socket::new(
            socket2::Domain::for_address(addr),
            socket2::Type::STREAM,
            Some(socket2::Protocol::TCP),
        )?;
        prepare(raw(&sock))?;
        sock.connect_timeout(&addr.into(), timeout)?;
        let tcp: TcpStream = sock.into();

        let provider = provider();
        let mut cfg = rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(PinVerifier {
                pin: ep.pin_bytes(),
                provider,
            }))
            .with_no_client_auth();
        cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
        let sni = ep.server_name();
        let name = ServerName::try_from(sni.clone())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "bad server name"))?;
        let conn = ClientConnection::new(Arc::new(cfg), name).map_err(io::Error::other)?;
        let tls = Tls::new(conn, tcp)?;

        let mut key = [0u8; 16];
        getrandom::getrandom(&mut key).map_err(|e| io::Error::other(e.to_string()))?;
        let req = format!(
            "GET {PATH} HTTP/1.1\r\nHost: {sni}\r\nUser-Agent: Mozilla/5.0\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Key: {}\r\nSec-WebSocket-Version: 13\r\n\
             Authorization: Bearer {}\r\n\r\n",
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, key),
            token(gateway_key, unix_minute())
        );
        tls.send_plain(req.as_bytes())?;
        let head = tls.read_head(Instant::now() + timeout)?;
        if !head.starts_with("HTTP/1.1 101") {
            tls.shutdown();
            return Err(io::Error::new(
                io::ErrorKind::ConnectionRefused,
                "the stealth relay refused the connection",
            ));
        }
        Ok(Self { tls, peer: addr })
    }

    /// The relay's address.
    pub fn peer(&self) -> SocketAddr {
        self.peer
    }
}

impl Transport for StealthClient {
    fn send(&self, datagram: &[u8]) -> io::Result<()> {
        self.tls.send_plain(&encode_frame(datagram)?)
    }

    fn recv(&self, buf: &mut [u8]) -> io::Result<usize> {
        match self.tls.recv_frame()? {
            Some(f) => {
                let n = f.len().min(buf.len());
                buf[..n].copy_from_slice(&f[..n]);
                Ok(n)
            }
            None => Err(io::ErrorKind::WouldBlock.into()),
        }
    }

    fn close(&self) {
        self.tls.shutdown();
    }
}

// ---------------------------------------------------------------------------
// Relay (gateway side)
// ---------------------------------------------------------------------------

/// A WireGuard gateway behind the relay.
#[derive(Debug, Clone)]
pub struct RelayTarget {
    /// Gateway public key (selects the target by token).
    pub public_key: [u8; 32],
    /// Its UDP address (normally on loopback).
    pub udp: SocketAddr,
}

/// What a probe without a valid token sees.
pub const DECOY: &str = "HTTP/1.1 404 Not Found\r\nServer: nginx\r\nContent-Type: text/html\r\n\
Content-Length: 146\r\nConnection: close\r\n\r\n<html>\r\n<head><title>404 Not Found</title></head>\r\n\
<body>\r\n<center><h1>404 Not Found</h1></center>\r\n<hr><center>nginx</center>\r\n</body>\r\n</html>\r\n";

fn bearer(head: &str) -> Option<&str> {
    let mut lines = head.split("\r\n");
    let first = lines.next()?;
    if !first.starts_with(&format!("GET {PATH} ")) {
        return None;
    }
    lines.find_map(|l| {
        let (k, v) = l.split_once(':')?;
        if k.trim().eq_ignore_ascii_case("authorization") {
            v.trim().strip_prefix("Bearer ").map(str::trim)
        } else {
            None
        }
    })
}

/// Pick the target whose key the request's token matches.
pub fn select<'a>(head: &str, targets: &'a [RelayTarget], minute: u64) -> Option<&'a RelayTarget> {
    let tok = bearer(head)?;
    targets
        .iter()
        .find(|t| token_valid(&t.public_key, tok, minute))
}

fn relay_conn(tls: &Arc<Tls<ServerConnection>>, targets: &[RelayTarget]) -> io::Result<()> {
    let head = tls.read_head(Instant::now() + Duration::from_secs(10))?;
    let Some(t) = select(&head, targets, unix_minute()) else {
        let _ = tls.send_plain(DECOY.as_bytes());
        tls.shutdown();
        return Ok(());
    };
    tls.send_plain(
        b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
    )?;
    let bind: SocketAddr = if t.udp.is_ipv4() {
        "0.0.0.0:0".parse().expect("literal")
    } else {
        "[::]:0".parse().expect("literal")
    };
    let udp = Arc::new(UdpSocket::bind(bind)?);
    crate::tunnel::tune_udp(&udp);
    udp.connect(t.udp)?;
    udp.set_read_timeout(Some(Duration::from_millis(200)))?;
    let last = Arc::new(Mutex::new(Instant::now()));
    // Gateway → client.
    let down = {
        let (tls, udp, last) = (tls.clone(), udp.clone(), last.clone());
        std::thread::Builder::new()
            .name("stealth-down".into())
            .spawn(move || {
                let mut buf = vec![0u8; 65_535];
                while !tls.closed.load(Ordering::Relaxed) {
                    match udp.recv(&mut buf) {
                        Ok(n) => {
                            *lock(&last) = Instant::now();
                            let Ok(f) = encode_frame(&buf[..n]) else {
                                continue;
                            };
                            if tls.send_plain(&f).is_err() {
                                break;
                            }
                        }
                        Err(e)
                            if is_timeout(&e) || e.kind() == io::ErrorKind::ConnectionRefused => {}
                        Err(_) => break,
                    }
                }
                tls.shutdown();
            })?
    };
    // Client → gateway.
    while !tls.closed.load(Ordering::Relaxed) {
        match tls.recv_frame() {
            Ok(Some(f)) => {
                *lock(&last) = Instant::now();
                let _ = udp.send(&f);
            }
            Ok(None) => {
                if lock(&last).elapsed() > IDLE {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    tls.shutdown();
    let _ = down.join();
    Ok(())
}

/// A running stealth relay.
pub struct Relay {
    stop: Arc<AtomicBool>,
    local: SocketAddr,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl std::fmt::Debug for Relay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Relay")
            .field("local", &self.local)
            .finish_non_exhaustive()
    }
}

impl Relay {
    /// Serve on `listener` with the certificate chain and key (DER).
    ///
    /// # Errors
    /// Invalid certificate or key, socket errors.
    pub fn start(
        listener: TcpListener,
        chain: Vec<CertificateDer<'static>>,
        key: PrivateKeyDer<'static>,
        targets: Vec<RelayTarget>,
    ) -> io::Result<Self> {
        let mut cfg = rustls::ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
        let cfg = Arc::new(cfg);
        let local = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let targets = Arc::new(targets);
        let active = Arc::new(AtomicUsize::new(0));
        let thread = {
            let stop = stop.clone();
            std::thread::Builder::new()
                .name("stealth-accept".into())
                .spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        let (sock, _) = match listener.accept() {
                            Ok(s) => s,
                            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                                std::thread::sleep(Duration::from_millis(50));
                                continue;
                            }
                            Err(_) => {
                                std::thread::sleep(Duration::from_millis(200));
                                continue;
                            }
                        };
                        if active.load(Ordering::Relaxed) >= MAX_CONNS {
                            continue;
                        }
                        let _ = sock.set_nonblocking(false);
                        let Ok(conn) = ServerConnection::new(cfg.clone()) else {
                            continue;
                        };
                        let Ok(tls) = Tls::new(conn, sock) else {
                            continue;
                        };
                        let (targets, slot) = (targets.clone(), active.clone());
                        active.fetch_add(1, Ordering::Relaxed);
                        let spawned = std::thread::Builder::new()
                            .name("stealth-conn".into())
                            .spawn(move || {
                                let tls = Arc::new(tls);
                                let _ = relay_conn(&tls, &targets);
                                slot.fetch_sub(1, Ordering::Relaxed);
                            });
                        if spawned.is_err() {
                            // Audit D-02: give the slot back, or failed spawns
                            // would leak it until the relay refuses everyone.
                            active.fetch_sub(1, Ordering::Relaxed);
                            std::thread::sleep(Duration::from_millis(200));
                        }
                    }
                })?
        };
        Ok(Self {
            stop,
            local,
            thread: Some(thread),
        })
    }

    /// Listening address.
    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }

    /// Stop accepting (open connections end on their own).
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_expire_and_are_bound_to_the_gateway() {
        let k = [7u8; 32];
        let t = token(&k, 1000);
        assert!(token_valid(&k, &t, 1000));
        assert!(token_valid(&k, &t, 1002));
        assert!(!token_valid(&k, &t, 1003), "outside the skew");
        assert!(!token_valid(&[8u8; 32], &t, 1000), "other gateway");
        assert!(!token_valid(&k, "zz", 1000));
    }

    #[test]
    fn frames_round_trip_with_padding() {
        let mut buf = Vec::new();
        for n in [0usize, 1, 148, 300, 1420] {
            buf.extend(encode_frame(&vec![u8::try_from(n % 256).unwrap(); n]).unwrap());
        }
        // Split arbitrarily: incomplete frames stay buffered.
        let tail = buf.split_off(buf.len() - 3);
        let mut q = VecDeque::new();
        drain_frames(&mut buf, &mut q);
        assert_eq!(q.len(), 4);
        buf.extend(tail);
        drain_frames(&mut buf, &mut q);
        assert_eq!(
            q.iter().map(Vec::len).collect::<Vec<_>>(),
            vec![0, 1, 148, 300, 1420]
        );
        assert_eq!(buf, Vec::<u8>::new());
        assert!(encode_frame(&vec![0; 70_000]).is_err());
    }

    #[test]
    fn upgrade_request_selects_target_or_nothing() {
        let a = RelayTarget {
            public_key: [1; 32],
            udp: "127.0.0.1:1".parse().unwrap(),
        };
        let b = RelayTarget {
            public_key: [2; 32],
            udp: "127.0.0.1:2".parse().unwrap(),
        };
        let ts = [a, b];
        let head = |tok: &str| {
            format!("GET /ws HTTP/1.1\r\nHost: x\r\nauthorization: Bearer {tok}\r\n\r\n")
        };
        assert_eq!(
            select(&head(&token(&[2; 32], 50)), &ts, 51).map(|t| t.udp.port()),
            Some(2)
        );
        assert!(select(&head("00"), &ts, 50).is_none());
        assert!(select("GET / HTTP/1.1\r\n\r\n", &ts, 50).is_none(), "probe");
    }

    #[test]
    fn endpoint_fields() {
        let e = StealthEndpoint {
            endpoint: "hk.example:443".into(),
            sni: None,
            pin: None,
        };
        e.validate().unwrap();
        assert_eq!(e.server_name(), "hk.example");
        let e = StealthEndpoint {
            endpoint: "[2001:db8::1]:443".into(),
            sni: Some("cdn.example".into()),
            pin: Some("ab".into()),
        };
        assert_eq!(e.host(), "2001:db8::1");
        assert_eq!(e.server_name(), "cdn.example");
        assert!(e.validate().is_err(), "short pin");
    }
}
