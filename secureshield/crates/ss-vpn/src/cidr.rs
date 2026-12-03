//! IPv4 networks and split-tunnel route computation.

use std::fmt;
use std::net::Ipv4Addr;
use std::str::FromStr;

/// An IPv4 network (`a.b.c.d/len`), always normalised (host bits cleared).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Cidr4 {
    addr: u32,
    len: u8,
}

const fn mask(len: u8) -> u32 {
    if len == 0 {
        0
    } else {
        u32::MAX << (32 - len)
    }
}

impl Cidr4 {
    /// Network `addr/len` (host bits are cleared; `len` is capped at 32).
    pub fn new(addr: Ipv4Addr, len: u8) -> Self {
        let len = len.min(32);
        Self {
            addr: u32::from(addr) & mask(len),
            len,
        }
    }

    /// The whole IPv4 space.
    pub const ALL: Self = Self { addr: 0, len: 0 };

    /// Network address.
    pub fn addr(self) -> Ipv4Addr {
        Ipv4Addr::from(self.addr)
    }

    /// Prefix length.
    pub const fn prefix(self) -> u8 {
        self.len
    }

    /// Dotted netmask (`255.255.0.0`).
    pub fn netmask(self) -> Ipv4Addr {
        Ipv4Addr::from(mask(self.len))
    }

    /// Whether `ip` is inside.
    pub fn contains(self, ip: Ipv4Addr) -> bool {
        u32::from(ip) & mask(self.len) == self.addr
    }

    /// Whether `other` lies completely inside `self`.
    pub fn covers(self, other: Self) -> bool {
        other.len >= self.len && other.addr & mask(self.len) == self.addr
    }

    fn overlaps(self, other: Self) -> bool {
        self.covers(other) || other.covers(self)
    }

    fn halves(self) -> (Self, Self) {
        let len = self.len + 1;
        (
            Self {
                addr: self.addr,
                len,
            },
            Self {
                addr: self.addr | (1 << (32 - len)),
                len,
            },
        )
    }
}

impl fmt::Display for Cidr4 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.addr(), self.len)
    }
}

/// Parse error for [`Cidr4`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("not an IPv4 network: {0}")]
pub struct CidrError(pub String);

impl FromStr for Cidr4 {
    type Err = CidrError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        let (ip, len) = match s.split_once('/') {
            Some((ip, len)) => (ip, len.parse::<u8>().map_err(|_| CidrError(s.into()))?),
            None => (s, 32),
        };
        if len > 32 {
            return Err(CidrError(s.into()));
        }
        let ip: Ipv4Addr = ip.parse().map_err(|_| CidrError(s.into()))?;
        Ok(Self::new(ip, len))
    }
}

impl serde::Serialize for Cidr4 {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for Cidr4 {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

/// `base` minus every network in `remove`, as a minimal list of networks.
pub fn subtract(base: &[Cidr4], remove: &[Cidr4]) -> Vec<Cidr4> {
    fn go(n: Cidr4, remove: &[Cidr4], out: &mut Vec<Cidr4>) {
        let hits: Vec<Cidr4> = remove.iter().copied().filter(|r| r.overlaps(n)).collect();
        if hits.is_empty() {
            out.push(n);
        } else if hits.iter().any(|r| r.covers(n)) {
            // fully removed
        } else {
            let (a, b) = n.halves();
            go(a, &hits, out);
            go(b, &hits, out);
        }
    }
    let mut out = Vec::new();
    for &n in base {
        go(n, remove, &mut out);
    }
    out.sort();
    out.dedup();
    out
}

/// Private, link-local, multicast and broadcast ranges ("local network").
pub fn local_networks() -> Vec<Cidr4> {
    [
        (Ipv4Addr::new(10, 0, 0, 0), 8),
        (Ipv4Addr::new(172, 16, 0, 0), 12),
        (Ipv4Addr::new(192, 168, 0, 0), 16),
        (Ipv4Addr::new(169, 254, 0, 0), 16),
        (Ipv4Addr::new(224, 0, 0, 0), 4),
        (Ipv4Addr::BROADCAST, 32),
    ]
    .into_iter()
    .map(|(a, l)| Cidr4::new(a, l))
    .collect()
}

/// Which traffic uses the tunnel.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
#[serde(rename_all = "lowercase", tag = "mode", content = "networks")]
pub enum SplitMode {
    /// Everything (default).
    #[default]
    All,
    /// Everything except these networks.
    Exclude(Vec<String>),
    /// Only these networks.
    Include(Vec<String>),
}

/// Split-tunnel settings.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SplitConfig {
    /// Mode.
    pub mode: SplitMode,
    /// Keep the local network (printers, NAS, router) outside the tunnel.
    pub allow_lan: bool,
}

impl Default for SplitConfig {
    fn default() -> Self {
        Self {
            mode: SplitMode::All,
            allow_lan: true,
        }
    }
}

impl SplitConfig {
    /// Validate every network string.
    ///
    /// # Errors
    /// The first network that does not parse.
    pub fn validate(&self) -> Result<(), CidrError> {
        match &self.mode {
            SplitMode::All => Ok(()),
            SplitMode::Exclude(v) | SplitMode::Include(v) => {
                v.iter().try_for_each(|s| s.parse::<Cidr4>().map(|_| ()))
            }
        }
    }
}

fn parse_all(v: &[String]) -> Vec<Cidr4> {
    v.iter().filter_map(|s| s.parse().ok()).collect()
}

/// IPv4 routes that go into the tunnel.
///
/// * The gateway endpoint is always excluded (otherwise the encrypted
///   packets would loop into the tunnel).
/// * The gateway's own tunnel network is always included (DNS and the leak
///   test service live there).
pub fn tunnel_routes(cfg: &SplitConfig, endpoint: Ipv4Addr, tunnel_net: Cidr4) -> Vec<Cidr4> {
    let endpoint = Cidr4::new(endpoint, 32);
    let mut routes = match &cfg.mode {
        SplitMode::All | SplitMode::Exclude(_) => {
            let mut remove = vec![endpoint];
            if let SplitMode::Exclude(v) = &cfg.mode {
                remove.extend(parse_all(v));
            }
            if cfg.allow_lan {
                remove.extend(local_networks());
            }
            subtract(&[Cidr4::ALL], &remove)
        }
        SplitMode::Include(v) => subtract(&parse_all(v), &[endpoint]),
    };
    if !routes.iter().any(|r| r.covers(tunnel_net)) {
        routes.push(tunnel_net);
        routes.sort();
    }
    routes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(s: &str) -> Cidr4 {
        s.parse().unwrap()
    }

    fn total(v: &[Cidr4]) -> u64 {
        v.iter().map(|n| 1u64 << (32 - u32::from(n.prefix()))).sum()
    }

    #[test]
    fn parse_and_normalise() {
        assert_eq!(c("192.168.1.77/24").to_string(), "192.168.1.0/24");
        assert_eq!(c("8.8.8.8").prefix(), 32);
        assert!("1.2.3.4/33".parse::<Cidr4>().is_err());
        assert!("nope".parse::<Cidr4>().is_err());
        assert_eq!(c("10.0.0.0/8").netmask(), Ipv4Addr::new(255, 0, 0, 0));
        assert!(c("100.96.0.0/16").contains(Ipv4Addr::new(100, 96, 9, 9)));
        assert!(!c("100.96.0.0/16").contains(Ipv4Addr::new(100, 97, 0, 1)));
    }

    #[test]
    fn subtraction_is_exact() {
        let r = subtract(&[Cidr4::ALL], &[c("1.2.3.4/32")]);
        assert_eq!(r.len(), 32, "one hole in the full space needs 32 networks");
        assert_eq!(total(&r), (1u64 << 32) - 1);
        assert!(r.iter().all(|n| !n.contains(Ipv4Addr::new(1, 2, 3, 4))));
        assert_eq!(subtract(&[c("10.0.0.0/8")], &[c("0.0.0.0/0")]), vec![]);
        assert_eq!(
            subtract(&[c("10.0.0.0/8")], &[c("11.0.0.0/8")]),
            vec![c("10.0.0.0/8")]
        );
        let r = subtract(&[Cidr4::ALL], &local_networks());
        assert!(r
            .iter()
            .all(|n| local_networks().iter().all(|l| !l.overlaps(*n))));
        assert_eq!(total(&r) + total(&local_networks()), 1u64 << 32);
    }

    #[test]
    fn routes_never_capture_the_endpoint_and_always_carry_the_tunnel_net() {
        let ep = Ipv4Addr::new(203, 0, 113, 7);
        let tn = c("100.96.0.0/16");
        for cfg in [
            SplitConfig::default(),
            SplitConfig {
                mode: SplitMode::All,
                allow_lan: false,
            },
            SplitConfig {
                mode: SplitMode::Exclude(vec!["8.8.8.0/24".into()]),
                allow_lan: true,
            },
            SplitConfig {
                mode: SplitMode::Include(vec!["203.0.113.0/24".into(), "1.1.1.1".into()]),
                allow_lan: true,
            },
        ] {
            let r = tunnel_routes(&cfg, ep, tn);
            assert!(r.iter().all(|n| !n.contains(ep)), "{cfg:?}");
            assert!(r.iter().any(|n| n.covers(tn)), "{cfg:?}");
        }
        let lan = tunnel_routes(&SplitConfig::default(), ep, tn);
        assert!(lan
            .iter()
            .all(|n| !n.contains(Ipv4Addr::new(192, 168, 1, 1))));
        let excl = tunnel_routes(
            &SplitConfig {
                mode: SplitMode::Exclude(vec!["8.8.8.0/24".into()]),
                allow_lan: false,
            },
            ep,
            tn,
        );
        assert!(excl.iter().all(|n| !n.contains(Ipv4Addr::new(8, 8, 8, 8))));
        assert!(excl.iter().any(|n| n.contains(Ipv4Addr::new(9, 9, 9, 9))));
        let inc = tunnel_routes(
            &SplitConfig {
                mode: SplitMode::Include(vec!["1.1.1.1".into()]),
                allow_lan: true,
            },
            ep,
            tn,
        );
        assert_eq!(inc, vec![c("1.1.1.1/32"), tn]);
    }

    #[test]
    fn split_config_serialises_readably_and_validates() {
        let cfg = SplitConfig {
            mode: SplitMode::Exclude(vec!["8.8.8.0/24".into()]),
            allow_lan: true,
        };
        let j = serde_json::to_string(&cfg).unwrap();
        assert_eq!(
            j,
            r#"{"mode":{"mode":"exclude","networks":["8.8.8.0/24"]},"allow_lan":true}"#
        );
        assert_eq!(serde_json::from_str::<SplitConfig>(&j).unwrap(), cfg);
        assert!(cfg.validate().is_ok());
        let bad = SplitConfig {
            mode: SplitMode::Include(vec!["x".into()]),
            allow_lan: false,
        };
        assert!(bad.validate().is_err());
    }
}
