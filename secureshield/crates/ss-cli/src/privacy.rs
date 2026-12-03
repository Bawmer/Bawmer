//! `ssctl privacy …` — camera/microphone use, app permissions, blocked
//! trackers and the monthly privacy report.

macro_rules! out {
    ($($t:tt)*) => {
        println!("{}", crate::safe(&format!($($t)*)))
    };
}

use crate::{fmt_ts, CmdResult};
use clap::Subcommand;
use ss_ipc::{Request, TrackerStatItem};
use ss_platform::privacy::{self, AppAccess, Capability, UsageChange, UsageWatcher};
use ss_vault::monitor::{month_of, Monitor, MonthlyReport};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::ExitCode;

#[derive(Subcommand)]
pub enum PrivacyCmd {
    /// Apps using the camera or microphone right now (and recently).
    Usage {
        /// Keep watching and print each start/stop.
        #[arg(long)]
        watch: bool,
    },
    /// Which apps may use camera, microphone, location, contacts, screen.
    Permissions,
    /// Trackers blocked by the browser extension.
    Trackers {
        /// Days back.
        #[arg(long, default_value_t = 30)]
        days: u32,
    },
    /// Monthly privacy report (breaches, passwords, trackers, camera/mic).
    Report {
        /// `YYYY-MM` (default: this month).
        #[arg(long)]
        month: Option<String>,
        /// JSON output.
        #[arg(long)]
        json: bool,
    },
}

fn when(t: Option<u64>) -> String {
    t.and_then(|t| i64::try_from(t).ok())
        .map_or_else(|| "-".into(), fmt_ts)
}

fn print_access(a: &AppAccess) {
    let allowed = match a.allowed {
        Some(true) => "allowed",
        Some(false) => "denied ",
        None => "       ",
    };
    out!(
        "  {:<10} {allowed}  {}{}",
        a.capability.name(),
        a.app,
        if a.in_use {
            "  [IN USE]".to_owned()
        } else if a.last_start.is_some() {
            format!("  last used {}", when(a.last_start))
        } else {
            String::new()
        }
    );
}

/// Sum per owner, largest first.
pub(crate) fn by_owner(rows: &[TrackerStatItem]) -> Vec<(String, u64)> {
    let mut m: BTreeMap<&str, u64> = BTreeMap::new();
    for r in rows {
        *m.entry(&r.owner).or_default() += r.count;
    }
    let mut v: Vec<(String, u64)> = m.into_iter().map(|(o, n)| (o.to_owned(), n)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v
}

fn tracker_rows(
    data_dir: &Path,
    days: u32,
) -> Result<Vec<TrackerStatItem>, Box<dyn std::error::Error>> {
    let r = crate::vpn::call(data_dir, &Request::TrackerStats { days })?;
    r.trackers
        .ok_or_else(|| r.message.unwrap_or_else(|| "no answer".into()).into())
}

/// Apps whose last use of `cap` started in `month`.
fn used_in(all: &[AppAccess], cap: Capability, month: &str) -> usize {
    all.iter()
        .filter(|a| {
            a.capability == cap
                && (a.in_use
                    || a.last_start
                        .and_then(|t| i64::try_from(t).ok())
                        .is_some_and(|t| month_of(t) == month))
        })
        .count()
}

/// Assemble the report for `month` from everything that answers.
pub(crate) fn build_report(data_dir: &Path, month: &str) -> MonthlyReport {
    let monitor_path =
        std::env::var_os("SS_MONITOR").map_or_else(ss_vault::monitor::default_path, Into::into);
    let mut r = Monitor::load(&monitor_path).map_or_else(
        |_| MonthlyReport {
            month: month.into(),
            ..MonthlyReport::default()
        },
        |m| MonthlyReport::from_monitor(&m, month),
    );
    if let Some((score, weak, reused, exposed)) = crate::vault::health_if_unlocked() {
        r.vault_score = Some(score);
        r.vault_issues = Some((weak, reused, exposed));
    }
    if let Ok(rows) = tracker_rows(data_dir, 400) {
        let rows: Vec<_> = rows
            .into_iter()
            .filter(|x| x.day.starts_with(month))
            .collect();
        r.trackers_blocked = Some(rows.iter().map(|x| x.count).sum());
        r.top_trackers = by_owner(&rows).into_iter().take(5).collect();
    }
    // Only Windows records past use; elsewhere these stay unknown.
    let all = privacy::app_access(&[Capability::Camera, Capability::Microphone]);
    if cfg!(windows) {
        r.camera_apps = Some(used_in(&all, Capability::Camera, month));
        r.mic_apps = Some(used_in(&all, Capability::Microphone, month));
    }
    r
}

fn print_report(r: &MonthlyReport) {
    out!("Privacy report {}", r.month);
    out!("  watched addresses   {}", r.monitored);
    out!("  new breaches        {}", r.new_breaches.len());
    for b in &r.new_breaches {
        out!("    {b}");
    }
    out!("  open breaches       {}", r.open_breaches);
    match (r.vault_score, r.vault_issues) {
        (Some(s), Some((w, re, e))) => {
            out!("  password health     {s}/100 ({w} weak, {re} reused groups, {e} exposed)");
        }
        _ => out!("  password health     unknown (vault locked)"),
    }
    match r.trackers_blocked {
        Some(n) => out!("  trackers blocked    {n}"),
        None => out!("  trackers blocked    unknown (service not running)"),
    }
    for (o, n) in &r.top_trackers {
        out!("    {o:<20} {n}");
    }
    if let (Some(c), Some(mi)) = (r.camera_apps, r.mic_apps) {
        out!("  apps using camera   {c}");
        out!("  apps using mic      {mi}");
    }
}

pub fn privacy(data_dir: &Path, cmd: PrivacyCmd) -> CmdResult {
    match cmd {
        PrivacyCmd::Usage { watch } => {
            let all = privacy::app_access(&[Capability::Camera, Capability::Microphone]);
            let active: Vec<_> = all.iter().filter(|a| a.in_use).collect();
            if active.is_empty() {
                println!("No app is using the camera or microphone.");
            }
            for a in &active {
                print_access(a);
            }
            let recent: Vec<_> = all
                .iter()
                .filter(|a| !a.in_use && a.last_start.is_some())
                .take(10)
                .collect();
            if !recent.is_empty() {
                println!("Recently:");
                for a in recent {
                    print_access(a);
                }
            }
            if watch {
                let mut w = UsageWatcher::new();
                let _ = w.poll();
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    for c in w.poll() {
                        match c {
                            UsageChange::Started(cap, app) => {
                                out!("{} started  {}  {app}", fmt_ts(ss_store::now()), cap.name());
                            }
                            UsageChange::Stopped(cap, app) => {
                                out!("{} stopped  {}  {app}", fmt_ts(ss_store::now()), cap.name());
                            }
                        }
                    }
                }
            }
        }
        PrivacyCmd::Permissions => {
            let all = privacy::app_access(&Capability::ALL);
            for cap in Capability::ALL {
                let apps: Vec<_> = all.iter().filter(|a| a.capability == cap).collect();
                let master = match privacy::capability_enabled(cap) {
                    Some(true) => "on",
                    Some(false) => "off",
                    None => "-",
                };
                let allowed = apps.iter().filter(|a| a.allowed == Some(true)).count();
                out!(
                    "{:<10} access {master:<3}  {} apps allowed, {} known",
                    cap.name(),
                    allowed,
                    apps.len()
                );
                for a in apps {
                    print_access(a);
                }
            }
            if !cfg!(windows) {
                println!(
                    "(This system keeps no app permission settings; only current use is shown.)"
                );
            }
        }
        PrivacyCmd::Trackers { days } => {
            let rows = tracker_rows(data_dir, days.clamp(1, 400))?;
            let total: u64 = rows.iter().map(|r| r.count).sum();
            out!("{total} trackers blocked in the last {days} days");
            for (o, n) in by_owner(&rows) {
                out!("  {o:<24} {n}");
            }
        }
        PrivacyCmd::Report { month, json } => {
            let month = month.unwrap_or_else(|| month_of(ss_store::now()));
            if month.len() != 7 || month.as_bytes()[4] != b'-' {
                return Err("month must look like 2026-12".into());
            }
            let r = build_report(data_dir, &month);
            if json {
                println!("{}", serde_json::to_string_pretty(&r)?);
            } else {
                print_report(&r);
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owners_sum_and_sort() {
        let row = |d: &str, o: &str, c| TrackerStatItem {
            day: d.into(),
            owner: o.into(),
            count: c,
        };
        let v = by_owner(&[
            row("2026-12-01", "Google", 3),
            row("2026-12-02", "Meta", 5),
            row("2026-12-02", "Google", 4),
            row("2026-12-02", "Amazon", 5),
        ]);
        assert_eq!(
            v,
            vec![
                ("Google".into(), 7),
                ("Amazon".into(), 5),
                ("Meta".into(), 5)
            ]
        );
    }

    #[test]
    fn month_usage_counts() {
        let a = |cap, start: Option<u64>, in_use| AppAccess {
            capability: cap,
            app: "x".into(),
            allowed: Some(true),
            last_start: start,
            last_stop: None,
            in_use,
        };
        // 2026-12-02 and 2026-11-02 (UTC).
        let all = [
            a(Capability::Camera, Some(1_764_633_600), false),
            a(Capability::Camera, Some(1_762_041_600), false),
            a(Capability::Camera, None, true),
            a(Capability::Microphone, Some(1_764_633_600), false),
        ];
        assert_eq!(used_in(&all, Capability::Camera, "2025-12"), 2);
        assert_eq!(used_in(&all, Capability::Microphone, "2025-12"), 1);
        assert_eq!(used_in(&all, Capability::Camera, "2025-11"), 2);
    }
}
