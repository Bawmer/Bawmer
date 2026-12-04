//! VPN gateway directory.
//!
//! Gateways come from three places: the public demo gateways, the signed
//! directory of the account backend ([`SignedDirectory`], with locations
//! world-wide and optional stealth endpoints for China mode), and gateways
//! an administrator adds.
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
    /// Location id from [`crate::locations`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    /// TLS:443 stealth endpoint (China mode).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stealth: Option<crate::stealth::StealthEndpoint>,
}

/// The gateway directory as published by the account backend: JSON of the
/// gateway list, signed with the license key the clients already pin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedDirectory {
    /// JSON of [`DirectoryDoc`].
    pub doc: String,
    /// Ed25519 signature over `doc` (hex).
    pub sig: String,
}

/// Signed directory content.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DirectoryDoc {
    /// Format version (1).
    pub v: u8,
    /// Issued at (Unix seconds); older directories never replace newer ones.
    pub issued_at: i64,
    /// Gateways.
    pub gateways: Vec<Gateway>,
}

impl SignedDirectory {
    /// Verify against any of `keys` and return the valid gateways (demo
    /// flags are cleared: a signed entry is never a demo gateway).
    ///
    /// # Errors
    /// Bad signature or JSON.
    pub fn verify(&self, keys: &[[u8; 32]]) -> Result<DirectoryDoc, DirectoryError> {
        let bad = |w: &str| DirectoryError::Invalid("directory".into(), w.into());
        let sig: [u8; 64] = hex_bytes(&self.sig)
            .and_then(|b| b.try_into().ok())
            .ok_or_else(|| bad("signature"))?;
        let ok = keys
            .iter()
            .any(|k| ring_verify(k, self.doc.as_bytes(), &sig));
        if !ok {
            return Err(bad("signature"));
        }
        let mut d: DirectoryDoc = serde_json::from_str(&self.doc).map_err(|_| bad("json"))?;
        if d.v != 1 {
            return Err(bad("version"));
        }
        d.gateways.retain(|g| g.validate().is_ok());
        for g in &mut d.gateways {
            g.demo = false;
        }
        Ok(d)
    }
}

fn hex_bytes(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

fn ring_verify(public: &[u8; 32], msg: &[u8], sig: &[u8; 64]) -> bool {
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public)
        .verify(msg, sig)
        .is_ok()
}

/// Gateways to try in China mode, best first: those with a stealth
/// endpoint, ordered by the location's China route rank (Hong Kong,
/// Taiwan, Japan, …), then the other stealth gateways.
pub fn china_candidates(dir: &[Gateway], premium: bool) -> Vec<Gateway> {
    let rank = |g: &Gateway| {
        g.location
            .as_deref()
            .and_then(crate::locations::by_id)
            .map_or(u8::MAX, |l| {
                if l.china_route == 0 {
                    u8::MAX - 1
                } else {
                    l.china_route
                }
            })
    };
    let mut v: Vec<Gateway> = dir
        .iter()
        .filter(|g| g.stealth.is_some() && (premium || !g.premium))
        .filter(|g| {
            // A mainland exit is no way out of the Great Firewall.
            !g.location
                .as_deref()
                .and_then(crate::locations::by_id)
                .is_some_and(|l| l.mainland_cn)
        })
        .cloned()
        .collect();
    v.sort_by_key(rank);
    v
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
        location: Some(
            match n {
                1 => "de-fra",
                2 => "nl-ams",
                _ => "us-nyc",
            }
            .into(),
        ),
        stealth: None,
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

    /// Resolve the stealth endpoint (IPv4 preferred).
    ///
    /// # Errors
    /// No stealth endpoint, or unresolvable.
    pub fn resolve_stealth(&self) -> Result<SocketAddr, DirectoryError> {
        let s = self.stealth.as_ref().ok_or_else(|| {
            DirectoryError::Invalid(self.id.clone(), "no stealth endpoint".into())
        })?;
        let bad = || DirectoryError::Invalid(self.id.clone(), format!("stealth {}", s.endpoint));
        let addrs: Vec<SocketAddr> = s.endpoint.to_socket_addrs().map_err(|_| bad())?.collect();
        addrs
            .iter()
            .find(|a| a.is_ipv4())
            .or_else(|| addrs.first())
            .copied()
            .ok_or_else(bad)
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
        if let Some(s) = &self.stealth {
            s.validate()
                .map_err(|e| DirectoryError::Invalid(self.id.clone(), e))?;
        }
        if let Some(l) = &self.location {
            if crate::locations::by_id(l).is_none() {
                return Err(DirectoryError::Invalid(self.id.clone(), "location".into()));
            }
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
    fn signed_directory_verifies_and_china_order() {
        use ring::signature::KeyPair as _;
        let kp = ring::signature::Ed25519KeyPair::from_seed_unchecked(&[9u8; 32]).unwrap();
        let public: [u8; 32] = kp.public_key().as_ref().try_into().unwrap();
        let mk = |id: &str, loc: &str, stealth: bool| {
            let mut g = demo_gateways("gw.example").remove(1);
            g.id = id.into();
            g.location = Some(loc.into());
            g.stealth = stealth.then(|| crate::stealth::StealthEndpoint {
                endpoint: format!("{id}.example:443"),
                sni: None,
                pin: None,
            });
            g
        };
        let gws = vec![
            mk("jp", "jp-tyo", true),
            mk("de", "de-fra", true),
            mk("hk", "hk-hkg", true),
            mk("cn", "cn-sha", true),
            mk("us", "us-nyc", false),
        ];
        let doc = serde_json::to_string(&DirectoryDoc {
            v: 1,
            issued_at: 5,
            gateways: gws,
        })
        .unwrap();
        let sig = hex_encode(kp.sign(doc.as_bytes()).as_ref());
        let sd = SignedDirectory {
            doc: doc.clone(),
            sig,
        };
        let d = sd.verify(&[public]).unwrap();
        assert_eq!(d.gateways.len(), 5);
        assert!(
            d.gateways.iter().all(|g| !g.demo),
            "signed entries are never demo"
        );
        assert!(sd.verify(&[[1u8; 32]]).is_err(), "other key");
        let mut tampered = sd.clone();
        tampered.doc = doc.replace("jp-tyo", "kr-sel");
        assert!(tampered.verify(&[public]).is_err());

        let order: Vec<_> = china_candidates(&d.gateways, true)
            .into_iter()
            .map(|g| g.id)
            .collect();
        assert_eq!(
            order,
            ["hk", "jp", "de"],
            "China routes first, no mainland exit, stealth only"
        );
        assert!(
            china_candidates(&d.gateways, false).is_empty(),
            "all Premium"
        );
    }

    fn hex_encode(b: &[u8]) -> String {
        use std::fmt::Write as _;
        b.iter().fold(String::new(), |mut s, x| {
            let _ = write!(s, "{x:02x}");
            s
        })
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
