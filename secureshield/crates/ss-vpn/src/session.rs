//! A VPN connection through the operating system: TUN adapter, WireGuard
//! data plane and OS network configuration.
//!
//! Order matters for safety: the handshake must complete **before** routes
//! and DNS are changed, so an unreachable gateway never leaves the device
//! without a network. The kill switch is managed separately by the caller
//! because it deliberately outlives a broken tunnel.

use crate::cidr::{tunnel_routes, SplitConfig, SplitMode};
use crate::directory::Gateway;
use crate::keys::{client_address, gateway_address, KeyPair};
use crate::os::{self, DnsState, NetPlan};
use crate::tunnel::{Client, ClientConfig, PacketIo};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Default adapter name.
pub const IFACE: &str = "SecureShield";

/// Connection errors.
#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    /// Directory entry invalid or unresolvable.
    #[error(transparent)]
    Directory(#[from] crate::directory::DirectoryError),
    /// TUN adapter could not be created.
    #[error("network adapter: {0}")]
    Adapter(std::io::Error),
    /// Socket error.
    #[error("network: {0}")]
    Network(std::io::Error),
    /// No handshake within the timeout.
    #[error("the gateway did not answer (no WireGuard handshake within {0} s)")]
    Handshake(u64),
    /// Routes or DNS could not be configured.
    #[error("network configuration: {0}")]
    Configure(std::io::Error),
}

/// Everything needed to connect.
#[derive(Debug, Clone)]
pub struct ConnectRequest {
    /// Gateway.
    pub gateway: Gateway,
    /// Device key.
    pub key: KeyPair,
    /// Split tunnel.
    pub split: SplitConfig,
    /// Adapter name.
    pub iface: String,
    /// Absolute path of `wintun.dll` (Windows).
    pub driver: Option<PathBuf>,
    /// Handshake timeout.
    pub timeout: Duration,
    /// The web shield's DNS filter owns the system resolver (see
    /// [`NetPlan::dns_local`]).
    pub dns_local: bool,
    /// Use the gateway's TLS:443 stealth endpoint (China mode).
    pub stealth: bool,
}

/// What a connection changed (persisted for crash recovery).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Applied {
    /// Network plan.
    pub plan: NetPlan,
    /// DNS state to restore.
    pub dns: DnsState,
}

/// A connected tunnel.
pub struct Session {
    client: Client,
    applied: Applied,
    /// Gateway id.
    pub gateway_id: String,
    /// Our tunnel address.
    pub tunnel_ip: Ipv4Addr,
    /// Gateway tunnel address.
    pub gateway_ip: Ipv4Addr,
    /// Gateway endpoint.
    pub endpoint: SocketAddr,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("gateway", &self.gateway_id)
            .field("tunnel_ip", &self.tunnel_ip)
            .finish_non_exhaustive()
    }
}

/// Whether a split configuration sends all traffic through the tunnel.
pub fn is_full(split: &SplitConfig) -> bool {
    !matches!(split.mode, SplitMode::Include(_))
}

impl Session {
    /// Connect.
    ///
    /// # Errors
    /// See [`SessionError`]. Nothing stays changed on error.
    pub fn connect(req: &ConnectRequest) -> Result<Self, SessionError> {
        let net = req.gateway.net()?;
        let gateway_key = req.gateway.key()?;
        let stealth = if req.stealth {
            Some(req.gateway.stealth.clone().ok_or_else(|| {
                crate::directory::DirectoryError::Invalid(
                    req.gateway.id.clone(),
                    "no stealth endpoint".into(),
                )
            })?)
        } else {
            None
        };
        let endpoint = if stealth.is_some() {
            req.gateway.resolve_stealth()?
        } else {
            req.gateway.resolve()?
        };
        let tun = ss_platform::tun::Tun::create(&req.iface, req.driver.as_deref())
            .map_err(SessionError::Adapter)?;
        let if_index = tun.index().map_err(SessionError::Adapter)?;
        let iface = tun.name().to_owned();
        let tunnel_ip = client_address(req.key.public().as_bytes(), net);
        let gateway_ip = gateway_address(net);
        let client = Client::start(
            &ClientConfig {
                key: req.key.clone(),
                gateway_key,
                endpoint,
                keepalive: Some(25),
                stealth,
            },
            Arc::new(tun) as Arc<dyn PacketIo>,
        )
        .map_err(SessionError::Network)?;
        if !client.wait_for_handshake(req.timeout) {
            client.stop();
            return Err(SessionError::Handshake(req.timeout.as_secs()));
        }
        let ep4 = match endpoint.ip() {
            IpAddr::V4(ip) => ip,
            IpAddr::V6(_) => Ipv4Addr::UNSPECIFIED,
        };
        let plan = NetPlan {
            iface,
            if_index,
            addr: tunnel_ip,
            dns: gateway_ip,
            routes: tunnel_routes(&req.split, ep4, net),
            full: is_full(&req.split),
            dns_local: req.dns_local,
        };
        let dns = match os::apply(&plan) {
            Ok(d) => d,
            Err(e) => {
                os::revert(&plan, &DnsState::Untouched);
                client.stop();
                return Err(SessionError::Configure(e));
            }
        };
        Ok(Self {
            client,
            applied: Applied { plan, dns },
            gateway_id: req.gateway.id.clone(),
            tunnel_ip,
            gateway_ip,
            endpoint,
        })
    }

    /// The WireGuard data plane (counters, handshake age).
    pub fn client(&self) -> &Client {
        &self.client
    }

    /// What was changed (persist it; see [`recover`]).
    pub fn applied(&self) -> &Applied {
        &self.applied
    }

    /// Whether the leak test's DNS check applies: always with a full tunnel;
    /// with an include list only where the OS routes the test domain to the
    /// gateway (Windows NRPT, systemd-resolved).
    pub fn dns_captured(&self) -> bool {
        self.applied.plan.full || cfg!(windows) || self.applied.dns == DnsState::Resolved
    }

    /// Disconnect and restore the network configuration.
    pub fn disconnect(self) {
        os::revert(&self.applied.plan, &self.applied.dns);
        self.client.stop();
    }
}

/// Revert a configuration left behind by a crashed process.
pub fn recover(applied: &Applied) {
    os::revert(&applied.plan, &applied.dns);
}
