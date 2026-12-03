//! VPN gateway directory.
//!
//! Phase 5 is local-only (ADR-0004): the product ships three **demo gateways**
//! whose keys are derived from public seeds, so anyone can run them with
//! `ss-gateway --demo N` (or `docker compose up` in `backend/vpn`). They are
//! demo infrastructure and must never be presented as private. Real gateways
//! with secret keys and a signed directory come with the account backend
//! (Phase 9); administrators can add their own gateways meanwhile.

use crate::cidr::Cidr4;
use crate::keys::{decode_key, KeyPair};
use serde::{Deserialize, Serialize};
use std::net::{SocketAddr, ToSocketAddrs};

/// A VPN gateway.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gateway {
    /// Stable id (`demo-fra`).
    pub id: String,
    /// Display name.
    pub name: String,
    /// ISO country code.
    pub country: String,
    /// City.
    pub city: String,
    /// `host:port` of the WireGuard endpoint.
    pub endpoint: String,
    /// Gateway public key (base64).
    pub public_key: String,
    /// Tunnel network (`100.96.0.0/16`); the gateway is `.1`.
    pub subnet: String,
    /// Requires Premium (Free uses the automatic location only).
    pub premium: bool,
    /// Demo gateway with a published key.
    #[serde(default)]
    pub demo: bool,
}

/// Directory error.
#[derive(Debug, thiserror::Error)]
pub enum DirectoryError {
    /// A field is malformed.
    #[error("gateway {0}: {1}")]
    Invalid(String, String),
}

/// Seed of demo gateway `n` (1-based). Public by design.
pub fn demo_seed(n: u8) -> String {
    format!("secureshield-demo-gateway-{n}")
}

/// Default UDP port of demo gateway `n`.
pub const fn demo_port(n: u8) -> u16 {
    51820 + n as u16
}

/// The three demo gateways, reachable at `host` (default `127.0.0.1`).
pub fn demo_gateways(host: &str) -> Vec<Gateway> {
    [
        (
            1u8,
            "demo-fra",
            "Frankfurt (demo)",
            "DE",
            "Frankfurt",
            false,
        ),
        (2, "demo-ams", "Amsterdam (demo)", "NL", "Amsterdam", true),
        (3, "demo-nyc", "New York (demo)", "US", "New York", true),
    ]
    .into_iter()
    .map(|(n, id, name, country, city, premium)| Gateway {
        id: id.into(),
        name: name.into(),
        country: country.into(),
        city: city.into(),
        endpoint: format!("{host}:{}", demo_port(n)),
        public_key: KeyPair::from_seed(&demo_seed(n)).public_b64(),
        subnet: format!("100.{}.0.0/16", 95 + u32::from(n)),
        premium,
        demo: true,
    })
    .collect()
}

impl Gateway {
    /// Parsed tunnel network.
    ///
    /// # Errors
    /// Malformed subnet.
    pub fn net(&self) -> Result<Cidr4, DirectoryError> {
        let n: Cidr4 = self
            .subnet
            .parse()
            .map_err(|_| DirectoryError::Invalid(self.id.clone(), "subnet".into()))?;
        if n.prefix() > 30 {
            return Err(DirectoryError::Invalid(
                self.id.clone(),
                "subnet too small".into(),
            ));
        }
        Ok(n)
    }

    /// Decoded public key.
    ///
    /// # Errors
    /// Malformed key.
    pub fn key(&self) -> Result<[u8; 32], DirectoryError> {
        decode_key(&self.public_key)
            .map_err(|_| DirectoryError::Invalid(self.id.clone(), "public key".into()))
    }

    /// Resolve the endpoint (IPv4 preferred: the tunnel carries IPv4).
    ///
    /// # Errors
    /// Unresolvable or malformed endpoint.
    pub fn resolve(&self) -> Result<SocketAddr, DirectoryError> {
        let bad =
            || DirectoryError::Invalid(self.id.clone(), format!("endpoint {}", self.endpoint));
        let addrs: Vec<SocketAddr> = self
            .endpoint
            .to_socket_addrs()
            .map_err(|_| bad())?
            .collect();
        addrs
            .iter()
            .find(|a| a.is_ipv4())
            .or_else(|| addrs.first())
            .copied()
            .ok_or_else(bad)
    }

    /// Validate all fields (used before an admin adds a gateway).
    ///
    /// # Errors
    /// The first invalid field.
    pub fn validate(&self) -> Result<(), DirectoryError> {
        let ok_id = !self.id.is_empty()
            && self.id.len() <= 32
            && self
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-');
        if !ok_id {
            return Err(DirectoryError::Invalid(self.id.clone(), "id".into()));
        }
        self.net()?;
        self.key()?;
        let (host, port) = self
            .endpoint
            .rsplit_once(':')
            .ok_or_else(|| DirectoryError::Invalid(self.id.clone(), "endpoint".into()))?;
        if host.is_empty() || port.parse::<u16>().map_or(true, |p| p == 0) {
            return Err(DirectoryError::Invalid(self.id.clone(), "endpoint".into()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_gateways_are_valid_distinct_and_one_is_free() {
        let g = demo_gateways("127.0.0.1");
        assert_eq!(g.len(), 3);
        for gw in &g {
            gw.validate().unwrap();
            assert!(gw.demo);
            assert_eq!(gw.resolve().unwrap().ip().to_string(), "127.0.0.1");
        }
        assert_eq!(g.iter().filter(|x| !x.premium).count(), 1);
        let mut keys: Vec<_> = g.iter().map(|x| x.public_key.clone()).collect();
        keys.dedup();
        assert_eq!(keys.len(), 3);
        assert_eq!(g[1].subnet, "100.97.0.0/16");
        assert_eq!(demo_gateways("gw.example")[2].endpoint, "gw.example:51823");
    }

    #[test]
    fn validation_rejects_bad_fields() {
        let mut g = demo_gateways("127.0.0.1").remove(0);
        g.id = "bad id".into();
        assert!(g.validate().is_err());
        let mut g = demo_gateways("127.0.0.1").remove(0);
        g.endpoint = "nohost".into();
        assert!(g.validate().is_err());
        let mut g = demo_gateways("127.0.0.1").remove(0);
        g.subnet = "10.0.0.0/31".into();
        assert!(g.validate().is_err());
        let mut g = demo_gateways("127.0.0.1").remove(0);
        g.public_key = "AAAA".into();
        assert!(g.validate().is_err());
    }
}
