//! Breach monitor, client side.
//!
//! The watched addresses and what was found stay in the user's profile
//! (`monitor.json` next to the vault, owner-only). Checks send only
//! address keys (`ss_sigdb::email_key`) to the service, which answers from
//! the signed breach catalogue and keeps no record.

use crate::Error;
use serde::{Deserialize, Serialize};
use ss_ipc::BreachHitItem;
use std::path::{Path, PathBuf};

/// Most watched addresses.
pub const MAX_EMAILS: usize = 32;

/// A watched address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watched {
    /// Normalised address.
    pub email: String,
    /// Added (Unix seconds).
    pub added: i64,
}

/// A breach found for a watched address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    /// Address.
    pub email: String,
    /// Breach details.
    pub breach: BreachHitItem,
    /// When this was first found (Unix seconds).
    pub first_seen: i64,
    /// The user marked it as handled.
    #[serde(default)]
    pub resolved: bool,
}

/// What to do about a finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Guidance {
    /// Steps: `change_password`, `check_reuse`, `enable_2fa`,
    /// `phishing_watch`, `watch_accounts`.
    pub steps: Vec<&'static str>,
    /// Well-known change-password address of the site (RFC 8615 /
    /// W3C "change-password-url").
    pub change_url: Option<String>,
}

/// Guidance for a breach.
#[must_use]
pub fn guidance(b: &BreachHitItem) -> Guidance {
    let has = |f: &str| b.fields.iter().any(|x| x.eq_ignore_ascii_case(f));
    let mut steps = Vec::new();
    if has("password") {
        steps.push("change_password");
        steps.push("check_reuse");
    }
    steps.push("enable_2fa");
    if has("phone") || has("address") || has("name") || has("email") {
        steps.push("phishing_watch");
    }
    if has("credit_card") || has("bank_account") || has("payment") {
        steps.push("watch_accounts");
    }
    let domain = crate::model::host_of(&b.domain);
    Guidance {
        steps,
        change_url: domain.map(|d| format!("https://{d}/.well-known/change-password")),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    emails: Vec<Watched>,
    #[serde(default)]
    findings: Vec<Finding>,
    #[serde(default)]
    last_check: i64,
    #[serde(default)]
    data_version: Option<u64>,
    #[serde(default)]
    last_report: String,
}

/// The monitor state of one user.
#[derive(Debug, Clone)]
pub struct Monitor {
    path: PathBuf,
    f: File,
}

/// Default location: next to the vault.
#[must_use]
pub fn default_path() -> PathBuf {
    crate::vault::default_path().with_file_name("monitor.json")
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

impl Monitor {
    /// Load (an absent file is an empty monitor).
    ///
    /// # Errors
    /// Unreadable or malformed file.
    pub fn load(path: &Path) -> Result<Self, Error> {
        let f = match std::fs::read(path) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| Error::Format(e.to_string()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => File::default(),
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            path: path.to_owned(),
            f,
        })
    }

    /// Save (owner-only, atomic).
    ///
    /// # Errors
    /// I/O.
    pub fn save(&self) -> Result<(), Error> {
        let json = serde_json::to_vec_pretty(&self.f).map_err(|e| Error::Format(e.to_string()))?;
        crate::vault::write_private(&self.path, &json)
    }

    /// Watched addresses.
    #[must_use]
    pub fn emails(&self) -> &[Watched] {
        &self.f.emails
    }

    /// All findings, newest first.
    #[must_use]
    pub fn findings(&self) -> Vec<&Finding> {
        let mut v: Vec<&Finding> = self.f.findings.iter().collect();
        v.sort_by_key(|f| std::cmp::Reverse((f.first_seen, f.breach.date.clone())));
        v
    }

    /// Findings not marked as handled.
    #[must_use]
    pub fn open_findings(&self) -> usize {
        self.f.findings.iter().filter(|f| !f.resolved).count()
    }

    /// Last check (Unix seconds, 0 = never) and the data version it used.
    #[must_use]
    pub fn last_check(&self) -> (i64, Option<u64>) {
        (self.f.last_check, self.f.data_version)
    }

    /// Watch an address.
    ///
    /// # Errors
    /// Not an address, limit reached.
    pub fn add(&mut self, email: &str) -> Result<String, Error> {
        let e = ss_sigdb::normalize_email(email)
            .ok_or_else(|| Error::Invalid("not an e-mail address".into()))?;
        if self.f.emails.iter().any(|w| w.email == e) {
            return Ok(e);
        }
        if self.f.emails.len() >= MAX_EMAILS {
            return Err(Error::Invalid(format!("at most {MAX_EMAILS} addresses")));
        }
        self.f.emails.push(Watched {
            email: e.clone(),
            added: now(),
        });
        self.f.data_version = None; // check the new address next time
        Ok(e)
    }

    /// Stop watching an address (its findings are removed too).
    ///
    /// # Errors
    /// Not watched.
    pub fn remove(&mut self, email: &str) -> Result<(), Error> {
        let e = ss_sigdb::normalize_email(email).unwrap_or_default();
        let before = self.f.emails.len();
        self.f.emails.retain(|w| w.email != e);
        if self.f.emails.len() == before {
            return Err(Error::Invalid("that address is not monitored".into()));
        }
        self.f.findings.retain(|f| f.email != e);
        Ok(())
    }

    /// Mark a breach as handled for an address (or for all, `email` = None).
    pub fn resolve(&mut self, breach_id: &str, email: Option<&str>) -> usize {
        let e = email.and_then(ss_sigdb::normalize_email);
        let mut n = 0;
        for f in &mut self.f.findings {
            if f.breach.id == breach_id && e.as_ref().is_none_or(|e| *e == f.email) && !f.resolved {
                f.resolved = true;
                n += 1;
            }
        }
        n
    }

    /// Whether a check is due: data changed, never checked, or older than a day.
    #[must_use]
    pub fn due(&self, data_version: Option<u64>) -> bool {
        !self.f.emails.is_empty()
            && (self.f.data_version != data_version || now() - self.f.last_check > 86_400)
    }

    /// Check all addresses with `lookup` (keys → hits). Returns the new findings.
    ///
    /// # Errors
    /// The lookup failed.
    pub fn check(
        &mut self,
        data_version: Option<u64>,
        mut lookup: impl FnMut(&[String]) -> Result<Vec<BreachHitItem>, Error>,
    ) -> Result<Vec<Finding>, Error> {
        let keys: Vec<(String, String)> = self
            .f
            .emails
            .iter()
            .filter_map(|w| ss_sigdb::email_key(&w.email).map(|k| (k, w.email.clone())))
            .collect();
        let mut new = Vec::new();
        let t = now();
        for chunk in keys.chunks(ss_ipc::MAX_BREACH_KEYS) {
            let ks: Vec<String> = chunk.iter().map(|(k, _)| k.clone()).collect();
            for hit in lookup(&ks)? {
                let Some((_, email)) = chunk.iter().find(|(k, _)| *k == hit.key) else {
                    continue;
                };
                if self
                    .f
                    .findings
                    .iter()
                    .any(|f| f.email == *email && f.breach.id == hit.id)
                {
                    continue;
                }
                let f = Finding {
                    email: email.clone(),
                    breach: hit,
                    first_seen: t,
                    resolved: false,
                };
                self.f.findings.push(f.clone());
                new.push(f);
            }
        }
        self.f.last_check = t;
        self.f.data_version = data_version;
        Ok(new)
    }

    /// The month (`YYYY-MM`) of the last monthly report shown.
    #[must_use]
    pub fn last_report(&self) -> &str {
        &self.f.last_report
    }

    /// Remember that the report for `month` was shown.
    pub fn set_last_report(&mut self, month: &str) {
        self.f.last_report = month.into();
    }
}

/// Monthly privacy report (spec §3.6). Parts the caller has no data for
/// stay `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonthlyReport {
    /// `YYYY-MM`.
    pub month: String,
    /// Watched addresses.
    pub monitored: usize,
    /// Breaches found during the month.
    pub new_breaches: Vec<String>,
    /// Findings not yet handled.
    pub open_breaches: usize,
    /// Vault health score (0–100) if the vault was unlocked.
    pub vault_score: Option<u8>,
    /// Weak / reused / exposed passwords.
    pub vault_issues: Option<(usize, usize, usize)>,
    /// Trackers blocked by the browser extension during the month.
    pub trackers_blocked: Option<u64>,
    /// Top tracker networks (owner, count).
    pub top_trackers: Vec<(String, u64)>,
    /// Apps that used the camera / microphone during the month.
    pub camera_apps: Option<usize>,
    /// Apps that used the microphone during the month.
    pub mic_apps: Option<usize>,
}

/// `YYYY-MM` of a Unix time (UTC).
#[must_use]
pub fn month_of(t: i64) -> String {
    // Civil-from-days (H. Hinnant).
    let z = t.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}")
}

impl MonthlyReport {
    /// Start a report for `month` from the monitor.
    #[must_use]
    pub fn from_monitor(m: &Monitor, month: &str) -> Self {
        Self {
            month: month.into(),
            monitored: m.emails().len(),
            new_breaches: m
                .f
                .findings
                .iter()
                .filter(|f| month_of(f.first_seen) == month)
                .map(|f| format!("{} ({})", f.breach.name, f.email))
                .collect(),
            open_breaches: m.open_findings(),
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(key: &str, id: &str, fields: &[&str]) -> BreachHitItem {
        BreachHitItem {
            key: key.into(),
            id: id.into(),
            name: id.to_uppercase(),
            domain: "shop.example".into(),
            fields: fields.iter().map(|s| (*s).to_owned()).collect(),
            ..BreachHitItem::default()
        }
    }

    #[test]
    fn add_check_resolve_persist() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("monitor.json");
        let mut m = Monitor::load(&p).unwrap();
        assert!(!m.due(Some(1)), "nothing to check");
        assert!(m.add("not an address").is_err());
        assert_eq!(m.add(" Alice@Example.com ").unwrap(), "alice@example.com");
        m.add("bob@example.org").unwrap();
        assert!(m.due(Some(1)));
        let alice = ss_sigdb::email_key("alice@example.com").unwrap();
        let mut sent = Vec::new();
        let new = m
            .check(Some(1), |ks| {
                sent.extend(ks.to_vec());
                Ok(vec![
                    hit(&alice, "b1", &["email", "password"]),
                    hit("ff", "b2", &[]),
                ])
            })
            .unwrap();
        assert_eq!(new.len(), 1);
        assert!(
            sent.iter().all(|k| k.len() == 64),
            "only keys leave the process"
        );
        assert!(!m.due(Some(1)));
        assert!(m.due(Some(2)), "new data version");
        let again = m
            .check(Some(2), |_| Ok(vec![hit(&alice, "b1", &["password"])]))
            .unwrap();
        assert!(again.is_empty(), "known findings are not new");
        assert_eq!(m.open_findings(), 1);
        assert_eq!(m.resolve("b1", None), 1);
        assert_eq!(m.open_findings(), 0);
        m.save().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let mut m2 = Monitor::load(&p).unwrap();
        assert_eq!((m2.emails().len(), m2.findings().len()), (2, 1));
        let r = MonthlyReport::from_monitor(&m2, &month_of(now()));
        assert_eq!(r.new_breaches, vec!["B1 (alice@example.com)".to_owned()]);
        m2.remove("ALICE@example.com").unwrap();
        assert_eq!(m2.findings().len(), 0);
        assert!(m2.remove("alice@example.com").is_err());
    }

    #[test]
    fn guidance_and_months() {
        let g = guidance(&hit("k", "b", &["email", "password", "phone"]));
        assert_eq!(
            g.steps,
            vec![
                "change_password",
                "check_reuse",
                "enable_2fa",
                "phishing_watch"
            ]
        );
        assert_eq!(
            g.change_url.as_deref(),
            Some("https://shop.example/.well-known/change-password")
        );
        assert_eq!(
            guidance(&hit("k", "b", &["username"])).steps,
            vec!["enable_2fa"]
        );
        assert_eq!(month_of(0), "1970-01");
        assert_eq!(month_of(1_767_225_600), "2026-01"); // 2026-01-01
        assert_eq!(month_of(1_764_547_199), "2025-11"); // 2025-11-30 23:59:59
    }
}
