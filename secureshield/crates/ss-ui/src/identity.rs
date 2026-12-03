//! Identity & privacy in the dashboard process: the password vault agent
//! (served on this user's owner-only endpoint, so the browser extension and
//! `ssctl vault` reach the same unlocked vault), the breach monitor, and the
//! camera/microphone watcher. A background thread keeps a snapshot for the
//! pages and raises desktop notifications.

use crate::client::{lock, Client};
use crate::i18n::{t, Lang};
use ss_ipc::{Request, TrackerStatItem};
use ss_platform::ipc::Endpoint;
use ss_platform::privacy::{self, AppAccess, Capability, UsageChange, UsageWatcher};
use ss_vault::agent::{Agent, Config};
use ss_vault::monitor::{month_of, Finding, Monitor, MonthlyReport};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What the identity pages show.
#[derive(Debug, Clone, Default)]
pub struct IdSnapshot {
    /// Vault agent could not be started here (another agent runs).
    pub agent_error: Option<String>,
    /// Watched addresses.
    pub emails: Vec<String>,
    /// All findings.
    pub findings: Vec<Finding>,
    /// Last breach check (Unix seconds, 0 = never).
    pub last_check: i64,
    /// Breach monitoring licensed and data present.
    pub breach_available: bool,
    /// Last error of a breach check.
    pub breach_error: Option<String>,
    /// Camera / microphone and other permissions.
    pub access: Vec<AppAccess>,
    /// Blocked trackers, last 30 days.
    pub trackers: Vec<TrackerStatItem>,
    /// Report of the current month.
    pub report: Option<MonthlyReport>,
    /// Last password health check from the Passwords page:
    /// `(score, weak, reused, exposed)`. Never computed in the background,
    /// which would keep the vault from locking when idle.
    pub vault_health: Option<(u8, usize, usize, usize)>,
}

impl IdSnapshot {
    /// Unhandled findings.
    pub fn open_findings(&self) -> usize {
        self.findings.iter().filter(|f| !f.resolved).count()
    }

    /// Apps using the camera or microphone now.
    pub fn in_use(&self) -> impl Iterator<Item = &AppAccess> {
        self.access.iter().filter(|a| a.in_use)
    }
}

/// Handle shared by the UI and the background thread.
#[derive(Clone)]
pub struct Identity {
    /// The vault agent (also used directly by the Passwords page).
    pub agent: Agent,
    /// Snapshot.
    pub snap: Arc<Mutex<IdSnapshot>>,
    monitor_path: PathBuf,
    client: Client,
    /// Ask the background thread for an immediate refresh / breach check.
    kick: Arc<Mutex<Option<bool>>>,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity").finish_non_exhaustive()
    }
}

fn notify(summary: &str, body: &str) {
    if crate::notify::quiet() {
        return;
    }
    let _ = notify_rust::Notification::new()
        .summary(summary)
        .body(body)
        .appname("SecureShield")
        .show();
}

impl Identity {
    /// Start the agent and the watcher thread.
    pub fn start(client: Client, lang: Lang) -> Self {
        let vault_path =
            std::env::var_os("SS_VAULT").map_or_else(ss_vault::vault::default_path, PathBuf::from);
        let ag = Agent::new(Config {
            path: vault_path,
            service: Some(client.endpoint().clone()),
            ..Config::default()
        });
        let mut snap = IdSnapshot::default();
        match Endpoint::vault_for_current_user().and_then(|ep| ag.serve(&ep)) {
            Ok(()) => {}
            Err(e) => snap.agent_error = Some(e.to_string()),
        }
        let me = Self {
            agent: ag,
            snap: Arc::new(Mutex::new(snap)),
            monitor_path: std::env::var_os("SS_MONITOR")
                .map_or_else(ss_vault::monitor::default_path, PathBuf::from),
            client,
            kick: Arc::new(Mutex::new(None)),
        };
        let bg = me.clone();
        let _ = std::thread::Builder::new()
            .name("identity".into())
            .spawn(move || bg.run(lang));
        me
    }

    /// Refresh soon; `check` also runs a breach check.
    pub fn refresh(&self, check: bool) {
        let mut k = lock(&self.kick);
        *k = Some(k.unwrap_or(false) || check);
    }

    /// Load, change and save the monitor file.
    ///
    /// # Errors
    /// Bad address, file errors.
    pub fn with_monitor<T>(
        &self,
        f: impl FnOnce(&mut Monitor) -> Result<T, ss_vault::Error>,
    ) -> Result<T, ss_vault::Error> {
        let mut m = Monitor::load(&self.monitor_path)?;
        let r = f(&mut m)?;
        m.save()?;
        self.fill_monitor(&m);
        Ok(r)
    }

    fn fill_monitor(&self, m: &Monitor) {
        let mut s = lock(&self.snap);
        s.emails = m.emails().iter().map(|w| w.email.clone()).collect();
        s.findings = m.findings().into_iter().cloned().collect();
        s.last_check = m.last_check().0;
    }

    /// Breach check against the service. Returns new findings.
    fn check(&self, m: &mut Monitor, version: Option<u64>) -> Result<Vec<Finding>, String> {
        let c = self.client.clone();
        let new = m
            .check(version, |keys| {
                let r = c
                    .call(&Request::BreachCheck {
                        keys: keys.to_vec(),
                    })
                    .map_err(|e| ss_vault::Error::Network(e.to_string()))?;
                r.breaches.ok_or_else(|| {
                    ss_vault::Error::Network(r.message.unwrap_or_else(|| "no answer".into()))
                })
            })
            .map_err(|e| e.to_string())?;
        m.save().map_err(|e| e.to_string())?;
        Ok(new)
    }

    fn trackers(&self) -> Vec<TrackerStatItem> {
        self.client
            .call(&Request::TrackerStats { days: 31 })
            .ok()
            .and_then(|r| r.trackers)
            .unwrap_or_default()
    }

    fn vault_health(&self) -> Option<(u8, usize, usize, usize)> {
        if !self.agent.status().unlocked {
            lock(&self.snap).vault_health = None;
            return None;
        }
        lock(&self.snap).vault_health
    }

    fn report(
        &self,
        m: &Monitor,
        month: &str,
        trackers: &[TrackerStatItem],
        access: &[AppAccess],
    ) -> MonthlyReport {
        let mut r = MonthlyReport::from_monitor(m, month);
        if let Some((s, w, re, e)) = self.vault_health() {
            r.vault_score = Some(s);
            r.vault_issues = Some((w, re, e));
        }
        let rows: Vec<_> = trackers
            .iter()
            .filter(|x| x.day.starts_with(month))
            .collect();
        if !trackers.is_empty() || self.client.call(&Request::Status).is_ok() {
            r.trackers_blocked = Some(rows.iter().map(|x| x.count).sum());
        }
        let mut by: std::collections::BTreeMap<&str, u64> = std::collections::BTreeMap::new();
        for x in rows {
            *by.entry(&x.owner).or_default() += x.count;
        }
        let mut top: Vec<(String, u64)> = by.into_iter().map(|(o, n)| (o.to_owned(), n)).collect();
        top.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        top.truncate(5);
        r.top_trackers = top;
        if cfg!(windows) {
            let used = |cap| {
                access
                    .iter()
                    .filter(|a| {
                        a.capability == cap
                            && (a.in_use
                                || a.last_start
                                    .and_then(|t| i64::try_from(t).ok())
                                    .is_some_and(|t| month_of(t) == month))
                    })
                    .count()
            };
            r.camera_apps = Some(used(Capability::Camera));
            r.mic_apps = Some(used(Capability::Microphone));
        }
        r
    }

    fn run(&self, lang: Lang) {
        let mut watcher = UsageWatcher::new();
        let started = Instant::now();
        let mut last_slow = Instant::now()
            .checked_sub(Duration::from_secs(600))
            .unwrap_or_else(Instant::now);
        loop {
            // Tier for the agent, from the service status.
            let status = lock(&self.client.snapshot).status.clone();
            if let Some(st) = &status {
                self.agent.set_premium(st.license.tier != "free");
            }
            // Camera / microphone alerts.
            for c in watcher.poll() {
                if let UsageChange::Started(cap, app) = c {
                    let key = if cap == Capability::Camera {
                        "notif.camera"
                    } else {
                        "notif.mic"
                    };
                    notify(t(lang, key), &app);
                }
            }
            // The first round waits (up to a minute) for the service status,
            // which says whether breach monitoring is licensed.
            let waiting = status.is_none() && started.elapsed() < Duration::from_secs(60);
            let kick = if waiting {
                None
            } else {
                lock(&self.kick).take()
            };
            if !waiting && (kick.is_some() || last_slow.elapsed() >= Duration::from_secs(60)) {
                last_slow = Instant::now();
                self.slow_round(lang, status.as_ref(), kick == Some(true));
            } else {
                let access = privacy::app_access(&Capability::ALL);
                lock(&self.snap).access = access;
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    }

    fn slow_round(&self, lang: Lang, status: Option<&ss_ipc::ServiceStatus>, force: bool) {
        let access = privacy::app_access(&Capability::ALL);
        let trackers = self.trackers();
        let Ok(mut m) = Monitor::load(&self.monitor_path) else {
            return;
        };
        let available = status.is_some_and(|s| s.breach.available);
        let version = status.and_then(|s| s.breach.data_version);
        let mut err = None;
        if available && !m.emails().is_empty() && (force || m.due(version)) {
            match self.check(&mut m, version) {
                Ok(new) if !new.is_empty() => {
                    let names: Vec<_> = new.iter().map(|f| f.breach.name.as_str()).collect();
                    notify(t(lang, "notif.breach"), &names.join(", "));
                }
                Ok(_) => {}
                Err(e) => err = Some(e),
            }
        }
        let now = jiff::Timestamp::now().as_second();
        let month = month_of(now);
        let report = self.report(&m, &month, &trackers, &access);
        // Monthly report: announce last month's once, early in the new month.
        let prev = month_of(now - 86_400 * i64::from(day_of_month(now)));
        if !m.emails().is_empty() && m.last_report() < prev.as_str() {
            let r = self.report(&m, &prev, &trackers, &access);
            notify(
                t(lang, "notif.report"),
                &format!(
                    "{prev}: {} {} · {} {}",
                    r.new_breaches.len(),
                    t(lang, "br.new"),
                    r.trackers_blocked.unwrap_or(0),
                    t(lang, "pv.trackers_blocked")
                ),
            );
            m.set_last_report(&prev);
            let _ = m.save();
        }
        self.fill_monitor(&m);
        let mut s = lock(&self.snap);
        s.breach_available = available;
        s.breach_error = err;
        s.access = access;
        s.trackers = trackers;
        s.report = Some(report);
    }
}

/// Day of month (1–31) of a Unix time, UTC.
fn day_of_month(t: i64) -> u8 {
    let z = t.div_euclid(86_400) + 719_468;
    let doe = z - z.div_euclid(146_097) * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    u8::try_from(doy - (153 * mp + 2) / 5 + 1).unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_of_month() {
        assert_eq!(day_of_month(0), 1); // 1970-01-01
        assert_eq!(day_of_month(1_764_633_600), 2); // 2025-12-02
        assert_eq!(day_of_month(1_764_633_600 - 2 * 86_400), 30); // 2025-11-30
                                                                  // The previous month of any day is the month of (t - day * 1 day).
        let t = 1_764_633_600;
        assert_eq!(month_of(t - 86_400 * i64::from(day_of_month(t))), "2025-11");
    }

    #[test]
    fn snapshot_counts() {
        let mut s = IdSnapshot::default();
        assert_eq!(s.open_findings(), 0);
        s.access.push(AppAccess {
            capability: Capability::Camera,
            app: "zoom".into(),
            allowed: Some(true),
            last_start: None,
            last_stop: None,
            in_use: true,
        });
        assert_eq!(s.in_use().count(), 1);
    }
}
