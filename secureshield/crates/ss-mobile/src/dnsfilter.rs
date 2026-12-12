//! DNS filtering on the Android VPN interface (ADR-0017).
//!
//! Every app's DNS queries reach the VPN's DNS address. The filter checks the
//! name against the web shield (signed lists, heuristics, user lists): a
//! blocked name gets `0.0.0.0` / `::` straight back into the interface;
//! anything else is forwarded (to the device's normal resolver in
//! *DNS-only* mode, through the WireGuard tunnel in *VPN* mode).

use crate::packet::{build_udp, parse_udp};
use serde::Serialize;
use ss_web::dns::{answers, blocked_answer, parse_query, servfail, Question};
use ss_web::dnscache::{DnsCache, Resolver};
use ss_web::target::Target;
use ss_web::{Action, Shield};
use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const RECENT: usize = 50;
const MAX_INFLIGHT: usize = 64;

/// A blocked (or warned) name, for the app's list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Blocked {
    /// Queried name.
    pub name: String,
    /// Category key (`phishing`, `malware`, ...), if any.
    pub category: Option<String>,
    /// `block` or `warn`.
    pub action: String,
    /// Plain-language reason.
    pub reason: String,
    /// Unix seconds.
    pub time: i64,
}

/// What to do with one packet from the interface.
#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    /// Write this packet back into the interface (blocked answer).
    Reply(Vec<u8>),
    /// A DNS query to forward (the caller answers with [`Filter::reply`]).
    Forward(Query),
    /// Not DNS to our resolver address: route normally.
    Pass,
}

/// A query on its way to the upstream resolver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    /// Raw DNS message.
    pub message: Vec<u8>,
    /// Parsed question.
    pub question: Question,
    /// Who asked (address, port).
    pub client: (IpAddr, u16),
    /// The resolver address it was sent to.
    pub resolver: IpAddr,
}

/// The filter: shield + counters + recent blocks.
pub struct Filter {
    shield: RwLock<Arc<Shield>>,
    queries: AtomicU64,
    blocked: AtomicU64,
    recent: Mutex<VecDeque<Blocked>>,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

impl Filter {
    /// New filter over `shield`.
    pub fn new(shield: Arc<Shield>) -> Self {
        Self {
            shield: RwLock::new(shield),
            queries: AtomicU64::new(0),
            blocked: AtomicU64::new(0),
            recent: Mutex::new(VecDeque::new()),
        }
    }

    /// Swap in new lists / settings.
    pub fn set_shield(&self, shield: Arc<Shield>) {
        if let Ok(mut s) = self.shield.write() {
            *s = shield;
        }
    }

    /// (queries seen, names blocked).
    pub fn counts(&self) -> (u64, u64) {
        (
            self.queries.load(Ordering::Relaxed),
            self.blocked.load(Ordering::Relaxed),
        )
    }

    /// Most recent blocked / warned names, newest first.
    pub fn recent(&self) -> Vec<Blocked> {
        self.recent
            .lock()
            .map(|r| r.iter().rev().cloned().collect())
            .unwrap_or_default()
    }

    /// Decide on a packet read from the interface. `resolvers` are the DNS
    /// addresses handed to Android for this interface.
    pub fn decide(&self, pkt: &[u8], resolvers: &[IpAddr]) -> Decision {
        let Some(u) = parse_udp(pkt) else {
            return Decision::Pass;
        };
        if u.dport != 53 || !resolvers.contains(&u.dst) {
            return Decision::Pass;
        }
        let Some(q) = parse_query(u.payload) else {
            return Decision::Pass;
        };
        self.queries.fetch_add(1, Ordering::Relaxed);
        let shield = self.shield.read().map(|s| s.clone()).ok();
        let verdict = shield
            .as_ref()
            .and_then(|s| Target::parse(&q.name).ok().map(|t| s.check_target(&t)));
        if let Some(v) = verdict.filter(|v| v.action != Action::Allow) {
            let block = v.action == Action::Block;
            if let Ok(mut r) = self.recent.lock() {
                if r.len() >= RECENT {
                    r.pop_front();
                }
                r.push_back(Blocked {
                    name: q.name.clone(),
                    category: v.category.map(|c| c.key().to_owned()),
                    action: if block { "block" } else { "warn" }.into(),
                    reason: v.reason.clone(),
                    time: now(),
                });
            }
            if block {
                self.blocked.fetch_add(1, Ordering::Relaxed);
                let answer = blocked_answer(u.payload, &q);
                return build_udp(u.dst, u.src, 53, u.sport, &answer)
                    .map_or(Decision::Pass, Decision::Reply);
            }
        }
        Decision::Forward(Query {
            message: u.payload.to_vec(),
            question: q,
            client: (u.src, u.sport),
            resolver: u.dst,
        })
    }

    /// The packet answering `q` with `resp` (SERVFAIL if `resp` is `None` or
    /// does not answer the question).
    pub fn reply(q: &Query, resp: Option<&[u8]>) -> Option<Vec<u8>> {
        let msg = match resp {
            Some(r) if answers(r, &q.message, &q.question) => r.to_vec(),
            _ => servfail(&q.message, &q.question),
        };
        build_udp(q.resolver, q.client.0, 53, q.client.1, &msg)
    }
}

/// Forwards queries to upstream resolvers on worker threads (DNS-only mode),
/// with an answer cache and hedged upstreams ([`ss_web::dnscache`]).
pub struct Forwarder {
    resolver: Arc<Resolver>,
    cache: Arc<DnsCache>,
    timeout: Duration,
    inflight: Arc<AtomicUsize>,
}

impl Forwarder {
    /// Forwarder to `upstreams` (fastest first, others as backup).
    pub fn new(upstreams: Vec<SocketAddr>, timeout: Duration) -> Self {
        Self {
            resolver: Arc::new(Resolver::new(upstreams)),
            cache: Arc::new(DnsCache::new()),
            timeout,
            inflight: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Cache (hits, misses).
    pub fn cache_stats(&self) -> (u64, u64) {
        self.cache.stats()
    }

    /// Resolve `q` and hand the answer packet to `out`: at once from the
    /// cache, else in the background. Drops the query (the client retries)
    /// when too many are in flight.
    pub fn forward(&self, q: Query, out: impl FnOnce(Vec<u8>) + Send + 'static) {
        if let Some(hit) = self.cache.get(&q.message, &q.question, true) {
            if let Some(p) = Filter::reply(&q, Some(&hit)) {
                out(p);
            }
            return;
        }
        if self.inflight.fetch_add(1, Ordering::SeqCst) >= MAX_INFLIGHT {
            self.inflight.fetch_sub(1, Ordering::SeqCst);
            return;
        }
        let (resolver, cache) = (self.resolver.clone(), self.cache.clone());
        let timeout = self.timeout;
        let inflight = self.inflight.clone();
        let spawned = std::thread::Builder::new()
            .name("dns-fwd".into())
            .spawn(move || {
                let resp = resolver.exchange_udp(&q.message, &q.question, timeout, None);
                if let Some(r) = &resp {
                    cache.put(&q.message, &q.question, r);
                }
                if let Some(p) = Filter::reply(&q, resp.as_deref()) {
                    out(p);
                }
                inflight.fetch_sub(1, Ordering::SeqCst);
            });
        if spawned.is_err() {
            self.inflight.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

#[cfg(test)]
#[allow(clippy::many_single_char_names)]
mod tests {
    use super::*;
    use ss_sigdb::{WebCategory, WebDomain, WebLists};
    use ss_web::dns::{answer_ips, build_query};
    use ss_web::WebSettings;
    use std::net::UdpSocket;

    pub(crate) fn shield() -> Arc<Shield> {
        let lists = WebLists {
            domains: vec![WebDomain {
                domain: "evil-phish.test".into(),
                category: WebCategory::Phishing,
            }],
            ..WebLists::default()
        };
        Arc::new(Shield::new(&lists, WebSettings::default()))
    }

    fn query_pkt(name: &str, qtype: u16) -> Vec<u8> {
        build_udp(
            "10.111.222.1".parse().unwrap(),
            "10.111.222.2".parse().unwrap(),
            41000,
            53,
            &build_query(0x1234, name, qtype),
        )
        .unwrap()
    }

    #[test]
    fn blocked_names_are_answered_locally_others_forwarded() {
        let f = Filter::new(shield());
        let dns: IpAddr = "10.111.222.2".parse().unwrap();
        let Decision::Reply(r) = f.decide(&query_pkt("login.evil-phish.test", 1), &[dns]) else {
            panic!("expected a local answer");
        };
        assert!(crate::packet::checksums_ok(&r));
        let u = parse_udp(&r).unwrap();
        assert_eq!((u.src, u.sport, u.dport), (dns, 53, 41000));
        assert_eq!(
            answer_ips(u.payload),
            vec!["0.0.0.0".parse::<IpAddr>().unwrap()]
        );
        let blocked = f.recent();
        assert_eq!(blocked[0].name, "login.evil-phish.test");
        assert_eq!(blocked[0].category.as_deref(), Some("phishing"));

        let Decision::Forward(q) = f.decide(&query_pkt("example.org", 28), &[dns]) else {
            panic!("expected forward");
        };
        assert_eq!(q.question.name, "example.org");
        // Not our resolver, or not port 53: routed normally.
        assert_eq!(
            f.decide(&query_pkt("example.org", 1), &["10.9.9.9".parse().unwrap()]),
            Decision::Pass
        );
        assert_eq!(f.counts(), (2, 1));
        // A SERVFAIL comes back when the upstream gives nothing usable.
        let p = Filter::reply(&q, Some(b"garbage")).unwrap();
        assert_eq!(parse_udp(&p).unwrap().payload[3] & 0x0f, 2);
    }

    #[test]
    fn forwarder_relays_to_an_upstream() {
        // A one-shot fake resolver answering with the query echoed + QR bit.
        let up = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = up.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut b = [0u8; 512];
            let (n, from) = up.recv_from(&mut b).unwrap();
            b[2] |= 0x80;
            up.send_to(&b[..n], from).unwrap();
        });
        let f = Filter::new(shield());
        let Decision::Forward(q) = f.decide(
            &query_pkt("example.org", 1),
            &["10.111.222.2".parse().unwrap()],
        ) else {
            panic!()
        };
        let (tx, rx) = std::sync::mpsc::channel();
        Forwarder::new(vec![addr], Duration::from_secs(2)).forward(q, move |p| tx.send(p).unwrap());
        let p = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let u = parse_udp(&p).unwrap();
        assert_eq!(u.payload[2] & 0x80, 0x80);
        assert_eq!(u.payload[3] & 0x0f, 0, "not SERVFAIL");
    }
}
