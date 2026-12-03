//! Password health: weak, reused, old and exposed passwords.
//!
//! Exposure is checked against
//! - a **local list** of SHA-1 hashes (`HASH[:count]` per line, e.g. a
//!   subset shipped with the signatures or a full download), offline; and,
//!   only when the user turns it on,
//! - the **k-anonymity range API** (`GET <base>/range/<first 5 hex of SHA-1>`
//!   with `Add-Padding: true`): only five hex digits of the hash leave the
//!   machine, never the password or its full hash.

use crate::model::{Entry, Kind};
use crate::Error;
use serde::Serialize;
use sha1::{Digest, Sha1};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Default range API.
pub const RANGE_API: &str = "https://api.pwnedpasswords.com";
/// Passwords unchanged for longer than this are reported as old (1 year).
pub const OLD_AFTER_SECS: i64 = 365 * 24 * 3600;

/// Upper-case hex SHA-1 of a password.
#[must_use]
pub fn sha1_hex(pw: &str) -> String {
    hex::encode_upper(Sha1::digest(pw.as_bytes()))
}

/// Where breach counts come from.
pub trait ExposureSource {
    /// How often the password with this SHA-1 (upper hex) appeared in
    /// breaches (0 = not found).
    ///
    /// # Errors
    /// Network or lookup failure.
    fn count(&mut self, sha1_upper: &str) -> Result<u64, Error>;
}

/// Offline hash list.
#[derive(Debug, Default, Clone)]
pub struct LocalList {
    map: HashMap<[u8; 20], u64>,
}

impl LocalList {
    /// Parse `HASH[:count]` lines; malformed lines are skipped.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let mut map = HashMap::new();
        for line in text.lines() {
            let (h, c) = line.trim().split_once(':').unwrap_or((line.trim(), "1"));
            let mut k = [0u8; 20];
            if hex::decode_to_slice(h, &mut k).is_ok() {
                map.insert(k, c.trim().parse().unwrap_or(1).max(1));
            }
        }
        Self { map }
    }

    /// Number of hashes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Whether the list is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

impl ExposureSource for LocalList {
    fn count(&mut self, sha1_upper: &str) -> Result<u64, Error> {
        let mut k = [0u8; 20];
        hex::decode_to_slice(sha1_upper, &mut k).map_err(|_| Error::Invalid("bad hash".into()))?;
        Ok(self.map.get(&k).copied().unwrap_or(0))
    }
}

/// k-anonymity range client; caches each prefix for the client's lifetime.
#[derive(Debug)]
pub struct RangeApi {
    base: String,
    agent: ureq::Agent,
    cache: HashMap<String, HashMap<String, u64>>,
}

impl RangeApi {
    /// Client for `base` (normally [`RANGE_API`]).
    #[must_use]
    pub fn new(base: &str) -> Self {
        Self {
            base: base.trim_end_matches('/').to_owned(),
            agent: ureq::AgentBuilder::new()
                .timeout(std::time::Duration::from_secs(15))
                .user_agent("SecureShield-Vault")
                .build(),
            cache: HashMap::new(),
        }
    }
}

impl ExposureSource for RangeApi {
    fn count(&mut self, sha1_upper: &str) -> Result<u64, Error> {
        if sha1_upper.len() != 40 {
            return Err(Error::Invalid("bad hash".into()));
        }
        let (prefix, suffix) = sha1_upper.split_at(5);
        if !self.cache.contains_key(prefix) {
            let body = self
                .agent
                .get(&format!("{}/range/{prefix}", self.base))
                .set("Add-Padding", "true")
                .call()
                .map_err(|e| Error::Network(e.to_string()))?
                .into_string()
                .map_err(|e| Error::Network(e.to_string()))?;
            let mut m = HashMap::new();
            for line in body.lines().take(100_000) {
                if let Some((s, c)) = line.trim().split_once(':') {
                    let c: u64 = c.trim().parse().unwrap_or(0);
                    if c > 0 {
                        m.insert(s.to_ascii_uppercase(), c);
                    }
                }
            }
            self.cache.insert(prefix.to_owned(), m);
        }
        Ok(self.cache[prefix].get(suffix).copied().unwrap_or(0))
    }
}

/// The SecureShield service's local list (signature bundle), asked the
/// same k-anonymous way over the user channel.
#[derive(Debug)]
pub struct ServiceRange {
    ep: ss_platform::ipc::Endpoint,
    cache: HashMap<String, HashMap<String, u64>>,
}

impl ServiceRange {
    /// Client for the service's user endpoint.
    #[must_use]
    pub fn new(ep: ss_platform::ipc::Endpoint) -> Self {
        Self {
            ep,
            cache: HashMap::new(),
        }
    }
}

impl ExposureSource for ServiceRange {
    fn count(&mut self, sha1_upper: &str) -> Result<u64, Error> {
        if sha1_upper.len() != 40 {
            return Err(Error::Invalid("bad hash".into()));
        }
        let (prefix, suffix) = sha1_upper.split_at(5);
        if !self.cache.contains_key(prefix) {
            let r = ss_ipc::call(
                &self.ep,
                &ss_ipc::Request::PwnedRange {
                    prefix: prefix.into(),
                },
            )
            .map_err(|e| Error::Network(format!("SecureShield service: {e}")))?;
            let lines = r
                .pwned
                .ok_or_else(|| Error::Network(r.message.unwrap_or_else(|| "no answer".into())))?;
            let m = lines
                .iter()
                .filter_map(|l| l.split_once(':'))
                .map(|(s, c)| (s.to_ascii_uppercase(), c.parse().unwrap_or(1)))
                .collect();
            self.cache.insert(prefix.to_owned(), m);
        }
        Ok(self.cache[prefix].get(suffix).copied().unwrap_or(0))
    }
}

/// One finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Item {
    /// Entry id.
    pub id: String,
    /// Entry title.
    pub title: String,
    /// Detail (score, breach count, age in days, other entries).
    pub detail: String,
}

/// Audit result.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    /// Logins with a password.
    pub checked: usize,
    /// zxcvbn score below 3.
    pub weak: Vec<Item>,
    /// Groups of entries sharing one password.
    pub reused: Vec<Vec<Item>>,
    /// Found in breach data.
    pub exposed: Vec<Item>,
    /// Older than a year.
    pub old: Vec<Item>,
    /// Saved for plain http.
    pub insecure_url: Vec<Item>,
    /// Exposure check could not run (reason).
    pub exposure_error: Option<String>,
    /// 0–100: share of logins without any finding.
    pub score: u8,
}

fn item(e: &Entry, detail: String) -> Item {
    Item {
        id: e.id.clone(),
        title: e.title.clone(),
        detail,
    }
}

/// Audit all logins. `exposure` is optional (offline audit without it).
#[must_use]
pub fn audit(entries: &[Entry], exposure: Option<&mut dyn ExposureSource>, now: i64) -> Report {
    let logins: Vec<&Entry> = entries
        .iter()
        .filter(|e| e.kind == Kind::Login && !e.password.is_empty())
        .collect();
    let mut r = Report {
        checked: logins.len(),
        ..Report::default()
    };
    let mut flagged: HashSet<&str> = HashSet::new();
    let mut by_pw: BTreeMap<String, Vec<&Entry>> = BTreeMap::new();
    for e in &logins {
        let host = e.hosts().into_iter().next().unwrap_or_default();
        let ctx: Vec<&str> = [e.username.as_str(), e.title.as_str(), host.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect();
        let s = crate::strength::estimate(&e.password, &ctx);
        if s.score < 3 {
            r.weak.push(item(e, format!("strength {}/4", s.score)));
            flagged.insert(&e.id);
        }
        if e.password_changed > 0 && now - e.password_changed > OLD_AFTER_SECS {
            r.old.push(item(
                e,
                format!("{} days", (now - e.password_changed) / 86_400),
            ));
            flagged.insert(&e.id);
        }
        if e.urls
            .iter()
            .any(|u| u.trim().to_ascii_lowercase().starts_with("http://"))
        {
            r.insecure_url.push(item(e, "saved for http://".into()));
        }
        by_pw.entry(sha1_hex(&e.password)).or_default().push(e);
    }
    for group in by_pw.values().filter(|g| g.len() > 1) {
        let n = group.len();
        r.reused.push(
            group
                .iter()
                .map(|e| item(e, format!("used by {n} entries")))
                .collect(),
        );
        flagged.extend(group.iter().map(|e| e.id.as_str()));
    }
    if let Some(src) = exposure {
        for (hash, group) in &by_pw {
            match src.count(hash) {
                Ok(0) => {}
                Ok(c) => {
                    for e in group {
                        r.exposed
                            .push(item(e, format!("seen {c} times in breaches")));
                        flagged.insert(&e.id);
                    }
                }
                Err(err) => {
                    r.exposure_error = Some(err.to_string());
                    break;
                }
            }
        }
    }
    r.score = if logins.is_empty() {
        100
    } else {
        u8::try_from((logins.len() - flagged.len()) * 100 / logins.len()).unwrap_or(0)
    };
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn e(id: &str, pw: &str, url: &str) -> Entry {
        let mut x = Entry::login(id, "user", pw, url);
        x.id = id.into();
        x
    }

    /// Minimal range API: answers one prefix, records the request path and headers.
    fn mock(body: String) -> (String, std::thread::JoinHandle<String>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let h = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            req
        });
        (format!("http://{addr}"), h)
    }

    #[test]
    fn finds_weak_reused_old_insecure_and_locally_exposed() {
        let now = 2_000_000_000;
        let mut old = e("d", "Vq7#nR2!pL9@wX4$", "https://d.test");
        old.password_changed = now - 400 * 86_400;
        let entries = vec![
            e("a", "password1", "https://a.test"),
            e("b", "Tr0ub4dour&3-horse-Staple", "https://b.test"),
            e("c", "Tr0ub4dour&3-horse-Staple", "http://c.test"),
            old,
            e("f", "kX9$mQ2@zP7!rT4#", "https://f.test"),
            Entry::note("n", "body"),
        ];
        let mut list = LocalList::parse(&format!(
            "{}:42\nnot-a-hash\n",
            sha1_hex("kX9$mQ2@zP7!rT4#")
        ));
        assert_eq!(list.len(), 1);
        let r = audit(&entries, Some(&mut list), now);
        assert_eq!(r.checked, 5);
        assert_eq!(
            r.weak.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            ["a"]
        );
        assert_eq!(r.reused.len(), 1);
        assert_eq!(r.reused[0].len(), 2);
        assert_eq!(r.old[0].id, "d");
        assert_eq!(r.insecure_url[0].id, "c");
        assert_eq!(r.exposed.len(), 1);
        assert_eq!(r.exposed[0].id, "f");
        assert!(r.exposed[0].detail.contains("42"));
        assert_eq!(r.score, 0);
        assert_eq!(audit(&[], None, now).score, 100);
    }

    #[test]
    fn range_api_sends_only_the_prefix() {
        let pw = "hunter2-but-longer";
        let h = sha1_hex(pw);
        let body = format!("0000000000000000000000000000000000A:0\r\n{}:1234\r\nFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF:3\r\n", &h[5..]);
        let (base, srv) = mock(body);
        let mut api = RangeApi::new(&base);
        assert_eq!(api.count(&h).unwrap(), 1234);
        // Second lookup with the same prefix is served from the cache.
        let other = format!("{}{}", &h[..5], "F".repeat(35));
        assert_eq!(api.count(&other).unwrap(), 3);
        let req = srv.join().unwrap();
        assert!(
            req.starts_with(&format!("GET /range/{} ", &h[..5])),
            "{req}"
        );
        assert!(req.to_ascii_lowercase().contains("add-padding: true"));
        assert!(!req.contains(&h[5..]), "suffix leaked");
        assert!(!req.contains(pw));
        // Unreachable server: the audit reports the failure instead of "safe".
        let mut dead = RangeApi::new("http://127.0.0.1:9");
        let r = audit(&[e("x", pw, "")], Some(&mut dead), 0);
        assert!(r.exposure_error.is_some());
    }
}
