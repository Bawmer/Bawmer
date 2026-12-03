//! Pure presentation logic: overall state, protection score and module
//! tiles, derived from what the service reports. No UI code here, so it is
//! fully unit-tested.

use ss_ipc::{ServiceStatus, ThreatItem};

/// Overall state shown in the hero card and the tray icon colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Everything on and current.
    Protected,
    /// Something needs the user (stale signatures, unresolved detections).
    Attention,
    /// Real-time protection paused by the user.
    Paused,
    /// No signatures at all.
    NoSignatures,
    /// The service cannot be reached.
    ServiceDown,
}

impl State {
    /// i18n key for the headline.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Protected => "state.protected",
            Self::Attention => "state.attention",
            Self::Paused => "state.paused",
            Self::NoSignatures => "state.nosig",
            Self::ServiceDown => "state.down",
        }
    }
}

/// Why the score is not 100 (shown under the headline).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Issue {
    /// Ransomware incident in progress (id): files must be rolled back or the
    /// alarm resolved.
    Ransomware(i64),
    /// A Windows Firewall profile is switched off.
    FirewallOff,
    /// Real-time protection off (no watched folders).
    RealtimeOff,
    /// Paused until (Unix seconds).
    Paused(i64),
    /// Signatures older than 7 days.
    StaleSignatures,
    /// Detections that were only reported (suspicious/PUP) in the last 7 days.
    Unresolved(usize),
    /// No scan finished in 14 days.
    NoRecentScan,
    /// Last update attempt failed.
    UpdateFailed(String),
    /// The VPN tunnel is down and the kill switch blocks internet access
    /// while it reconnects.
    VpnBlocked,
}

/// Overview derived from service data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overview {
    /// Overall state.
    pub state: State,
    /// 0–100.
    pub score: u8,
    /// Reasons for deductions, most important first.
    pub issues: Vec<Issue>,
}

const WEEK: i64 = 7 * 86_400;

/// Compute the overview.
///
/// Scoring (transparent, no dark patterns: only real conditions deduct):
/// service down or no signatures → 0; active ransomware incident −50;
/// real-time off −40; paused −30; firewall profile off −20;
/// stale signatures −20; unresolved reported detections (not since
/// quarantined) −10 each (max −30);
/// no completed scan in 14 days −10; failed last update −5;
/// VPN kill switch blocking while the tunnel reconnects −10.
pub fn overview(
    status: Option<&ServiceStatus>,
    threats: &[ThreatItem],
    quarantined_paths: &[&str],
    last_scan_end: Option<i64>,
    now: i64,
) -> Overview {
    let Some(st) = status else {
        return Overview {
            state: State::ServiceDown,
            score: 0,
            issues: vec![],
        };
    };
    if st.signature_version.is_none() {
        return Overview {
            state: State::NoSignatures,
            score: 0,
            issues: vec![],
        };
    }
    let mut score: i32 = 100;
    let mut issues = Vec::new();
    if let Some(inc) = &st.shield.incident {
        score -= 50;
        issues.push(Issue::Ransomware(inc.id));
    }
    let paused = st.realtime.paused_until.filter(|&u| u > now);
    if !st.realtime.enabled {
        score -= 40;
        issues.push(Issue::RealtimeOff);
    } else if let Some(u) = paused {
        score -= 30;
        issues.push(Issue::Paused(u));
    }
    if st.firewall.available && st.firewall.profiles.iter().any(|p| !p.enabled) {
        score -= 20;
        issues.push(Issue::FirewallOff);
    }
    if st.signatures_stale {
        score -= 20;
        issues.push(Issue::StaleSignatures);
    }
    // A reported detection is resolved once its file has been quarantined.
    let unresolved = threats
        .iter()
        .filter(|t| {
            t.action == "reported"
                // Ransomware events are handled by the incident (rollback/resolve).
                && !t.name.starts_with("Ransomware.")
                && now - t.ts < WEEK
                && !quarantined_paths.contains(&t.path.as_str())
        })
        .count();
    if unresolved > 0 {
        score -= i32::try_from(unresolved.min(3)).unwrap_or(3) * 10;
        issues.push(Issue::Unresolved(unresolved));
    }
    if last_scan_end.is_none_or(|t| now - t > 2 * WEEK) {
        score -= 10;
        issues.push(Issue::NoRecentScan);
    }
    if let Some(e) = &st.update_last_error {
        score -= 5;
        issues.push(Issue::UpdateFailed(e.clone()));
    }
    if st.vpn.kill_switch_active {
        score -= 10;
        issues.push(Issue::VpnBlocked);
    }
    let state = if st.shield.incident.is_some() {
        State::Attention
    } else if paused.is_some() {
        State::Paused
    } else if issues
        .iter()
        .any(|i| !matches!(i, Issue::NoRecentScan | Issue::UpdateFailed(_)))
    {
        State::Attention
    } else {
        State::Protected
    };
    Overview {
        state,
        score: u8::try_from(score.clamp(0, 100)).unwrap_or(0),
        issues,
    }
}

/// Status of a module tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TileState {
    /// Working.
    On,
    /// Paused by the user.
    Paused,
    /// Off / failing.
    Off,
    /// Needs attention (e.g. stale).
    Warn,
    /// Not built yet: shown honestly instead of a fake toggle.
    Coming,
}

/// One dashboard tile: (title key, state, detail text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tile {
    /// i18n key of the title.
    pub title: &'static str,
    /// State.
    pub state: TileState,
    /// Detail line (already localized by the caller where needed).
    pub detail: String,
    /// Shows a Premium badge.
    pub premium: bool,
}

/// Tiles for the dashboard. Modules that do not exist yet are marked
/// `Coming`: the dashboard never claims protection it does not provide.
pub fn tiles(status: Option<&ServiceStatus>, now: i64) -> Vec<Tile> {
    let rt = match status {
        None => (TileState::Off, String::new()),
        Some(st) if !st.realtime.enabled => (TileState::Off, String::new()),
        Some(st) if st.realtime.paused_until.is_some_and(|u| u > now) => {
            (TileState::Paused, String::new())
        }
        Some(st) => (
            TileState::On,
            format!("{} / {}", st.realtime.scanned, st.realtime.threats),
        ),
    };
    let sig = match status.and_then(|s| s.signature_version.map(|v| (v, s.signatures_stale))) {
        None => (TileState::Off, String::new()),
        Some((v, true)) => (TileState::Warn, format!("v{v}")),
        Some((v, false)) => (TileState::On, format!("v{v}")),
    };
    let shield = match status.map(|s| &s.shield) {
        None => (TileState::Off, String::new()),
        Some(sh) if sh.incident.is_some() => (TileState::Warn, String::new()),
        Some(sh) if !sh.enabled => (TileState::Off, String::new()),
        Some(sh) => (TileState::On, sh.protected_files.to_string()),
    };
    let fw = match status.map(|s| &s.firewall) {
        None => (TileState::Off, String::new()),
        Some(f) if !f.available => (TileState::Off, String::new()),
        Some(f) if f.profiles.iter().any(|p| !p.enabled) => (TileState::Warn, String::new()),
        Some(f) => (
            TileState::On,
            if f.stealth {
                "stealth".into()
            } else {
                String::new()
            },
        ),
    };
    let vpn = match status.map(|s| &s.vpn) {
        Some(v) if v.state == "connected" => {
            (TileState::On, v.gateway_name.clone().unwrap_or_default())
        }
        Some(v) if v.state == "reconnecting" || v.state == "error" => {
            (TileState::Warn, String::new())
        }
        _ => (TileState::Off, String::new()),
    };
    let beh = match status.map(|s| &s.behavior) {
        Some(b) if b.enabled => (TileState::On, b.detections.to_string()),
        _ => (TileState::Off, String::new()),
    };
    let web = match status.map(|s| &s.web) {
        Some(w) if w.enabled && w.error.is_some() => (TileState::Warn, String::new()),
        Some(w) if w.enabled => (TileState::On, w.blocked_24h.to_string()),
        _ => (TileState::Off, String::new()),
    };
    let coming = |title| Tile {
        title,
        state: TileState::Coming,
        detail: String::new(),
        premium: true,
    };
    vec![
        Tile {
            title: "tile.realtime",
            state: rt.0,
            detail: rt.1,
            premium: false,
        },
        Tile {
            title: "tile.signatures",
            state: sig.0,
            detail: sig.1,
            premium: false,
        },
        Tile {
            title: "tile.ransomware",
            state: shield.0,
            detail: shield.1,
            premium: true,
        },
        Tile {
            title: "tile.behavior",
            state: beh.0,
            detail: beh.1,
            premium: false,
        },
        Tile {
            title: "tile.firewall",
            state: fw.0,
            detail: fw.1,
            premium: false,
        },
        Tile {
            title: "tile.vpn",
            state: vpn.0,
            detail: vpn.1,
            premium: false,
        },
        Tile {
            title: "tile.web",
            state: web.0,
            detail: web.1,
            premium: true,
        },
        coming("tile.identity"),
    ]
}

/// The Identity Monitor tile: breach monitoring of the user's addresses.
pub fn identity_tile(available: bool, monitored: usize, open: usize) -> Tile {
    let (state, detail) = match (available, monitored, open) {
        (false, _, _) => (TileState::Coming, String::new()),
        (true, 0, _) => (TileState::Off, String::new()),
        (true, _, 0) => (TileState::On, monitored.to_string()),
        (true, _, n) => (TileState::Warn, n.to_string()),
    };
    Tile {
        title: "tile.identity",
        state,
        detail,
        premium: true,
    }
}

/// New detections since the last poll (for notifications): returns items
/// newer than `seen_ts`, newest first.
pub fn new_threats(threats: &[ThreatItem], seen_ts: i64) -> Vec<&ThreatItem> {
    threats.iter().filter(|t| t.ts > seen_ts).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ss_ipc::RealtimeStatus;

    const NOW: i64 = 1_800_000_000;

    fn healthy() -> ServiceStatus {
        ServiceStatus {
            signature_version: Some(2),
            realtime: RealtimeStatus {
                enabled: true,
                ..RealtimeStatus::default()
            },
            ..ServiceStatus::default()
        }
    }

    fn threat(action: &str, ts: i64) -> ThreatItem {
        ThreatItem {
            ts,
            action: action.into(),
            name: "X".into(),
            level: "suspicious".into(),
            ..ThreatItem::default()
        }
    }

    #[test]
    fn healthy_is_100_and_protected() {
        let o = overview(Some(&healthy()), &[], &[], Some(NOW - 3600), NOW);
        assert_eq!((o.state, o.score), (State::Protected, 100));
        assert_eq!(o.issues, vec![]);
    }

    #[test]
    fn service_down_and_no_signatures_score_zero() {
        assert_eq!(
            overview(None, &[], &[], None, NOW).state,
            State::ServiceDown
        );
        let mut st = healthy();
        st.signature_version = None;
        let o = overview(Some(&st), &[], &[], None, NOW);
        assert_eq!((o.state, o.score), (State::NoSignatures, 0));
    }

    #[test]
    fn deductions() {
        let mut st = healthy();
        st.realtime.paused_until = Some(NOW + 600);
        st.signatures_stale = true;
        let threats = [
            threat("reported", NOW - 100),
            threat("reported", NOW - 200),
            threat("quarantined", NOW - 50),
            threat("reported", NOW - 30 * 86_400),
        ];
        let o = overview(Some(&st), &threats, &[], Some(NOW - 3600), NOW);
        assert_eq!(o.state, State::Paused);
        assert_eq!(o.score, 100 - 30 - 20 - 20);
        assert!(o.issues.contains(&Issue::Unresolved(2)));
    }

    #[test]
    fn quarantined_reported_item_is_resolved() {
        let mut t = threat("reported", NOW - 100);
        t.path = "/tmp/note.txt".into();
        let o = overview(
            Some(&healthy()),
            std::slice::from_ref(&t),
            &[],
            Some(NOW),
            NOW,
        );
        assert_eq!(o.state, State::Attention);
        let o = overview(Some(&healthy()), &[t], &["/tmp/note.txt"], Some(NOW), NOW);
        assert_eq!((o.state, o.score), (State::Protected, 100));
    }

    #[test]
    fn expired_pause_counts_as_on() {
        let mut st = healthy();
        st.realtime.paused_until = Some(NOW - 1);
        assert_eq!(
            overview(Some(&st), &[], &[], Some(NOW), NOW).state,
            State::Protected
        );
    }

    #[test]
    fn no_recent_scan_is_a_mild_deduction_not_attention() {
        let o = overview(Some(&healthy()), &[], &[], None, NOW);
        assert_eq!((o.state, o.score), (State::Protected, 90));
    }

    #[test]
    fn realtime_off_is_attention() {
        let mut st = healthy();
        st.realtime.enabled = false;
        let o = overview(Some(&st), &[], &[], Some(NOW), NOW);
        assert_eq!((o.state, o.score), (State::Attention, 60));
    }

    #[test]
    fn tiles_never_overclaim() {
        let t = tiles(Some(&healthy()), NOW);
        assert_eq!(t[0].state, TileState::On);
        // Modules the service does not report as running are never "On".
        assert!(t[2..7].iter().all(|x| x.state == TileState::Off), "{t:?}");
        assert!(t[7..].iter().all(|x| x.state == TileState::Coming));

        assert!(tiles(None, NOW).iter().all(|x| x.state != TileState::On));
    }

    #[test]
    fn identity_tile_states() {
        assert_eq!(identity_tile(false, 3, 1).state, TileState::Coming);
        assert_eq!(identity_tile(true, 0, 0).state, TileState::Off);
        let t = identity_tile(true, 2, 0);
        assert_eq!((t.state, t.detail.as_str()), (TileState::On, "2"));
        let t = identity_tile(true, 2, 3);
        assert_eq!((t.state, t.detail.as_str()), (TileState::Warn, "3"));
    }

    #[test]
    fn ransomware_incident_dominates() {
        let mut st = healthy();
        st.shield.enabled = true;
        st.shield.incident = Some(ss_ipc::IncidentItem {
            id: 4,
            ..ss_ipc::IncidentItem::default()
        });
        let o = overview(Some(&st), &[], &[], Some(NOW), NOW);
        assert_eq!((o.state, o.score), (State::Attention, 50));
        assert_eq!(o.issues[0], Issue::Ransomware(4));
        let ransom = ThreatItem {
            name: "Ransomware.Behavior".into(),
            ..threat("reported", NOW)
        };
        let o = overview(Some(&st), &[ransom], &[], Some(NOW), NOW);
        assert_eq!(o.issues, vec![Issue::Ransomware(4)], "not double-counted");
        assert_eq!(tiles(Some(&st), NOW)[2].state, TileState::Warn);
    }

    #[test]
    fn firewall_profile_off_is_attention() {
        let mut st = healthy();
        st.firewall.available = true;
        st.firewall.profiles = vec![
            ss_ipc::FwProfile {
                name: "Domain".into(),
                enabled: true,
                ..ss_ipc::FwProfile::default()
            },
            ss_ipc::FwProfile {
                name: "Public".into(),
                enabled: false,
                ..ss_ipc::FwProfile::default()
            },
        ];
        let o = overview(Some(&st), &[], &[], Some(NOW), NOW);
        assert_eq!((o.state, o.score), (State::Attention, 80));
        assert_eq!(tiles(Some(&st), NOW)[4].state, TileState::Warn);
        st.firewall.profiles[1].enabled = true;
        st.firewall.stealth = true;
        let t = tiles(Some(&st), NOW);
        assert_eq!(
            (t[4].state, t[4].detail.as_str()),
            (TileState::On, "stealth")
        );
    }

    #[test]
    fn new_threat_detection() {
        let ts = [threat("quarantined", 10), threat("quarantined", 20)];
        assert_eq!(new_threats(&ts, 15).len(), 1);
        assert_eq!(new_threats(&ts, 20).len(), 0);
    }

    #[test]
    fn vpn_tile_and_kill_switch_issue() {
        let mut st = ServiceStatus {
            signature_version: Some(1),
            ..ServiceStatus::default()
        };
        st.realtime.enabled = true;
        let vpn_tile = |st: &ServiceStatus| {
            tiles(Some(st), 0)
                .into_iter()
                .find(|t| t.title == "tile.vpn")
                .unwrap()
        };
        assert_eq!(vpn_tile(&st).state, TileState::Off);
        st.vpn.state = "connected".into();
        st.vpn.gateway_name = Some("Frankfurt (demo)".into());
        let t = vpn_tile(&st);
        assert_eq!(
            (t.state, t.detail.as_str()),
            (TileState::On, "Frankfurt (demo)")
        );
        assert!(!t.premium, "basic VPN is part of Free");
        st.vpn.state = "reconnecting".into();
        st.vpn.kill_switch_active = true;
        assert_eq!(vpn_tile(&st).state, TileState::Warn);
        let o = overview(Some(&st), &[], &[], Some(0), 1);
        assert!(o.issues.contains(&Issue::VpnBlocked));
        assert_eq!(o.state, State::Attention);
    }

    #[test]
    fn web_tile_follows_the_shield() {
        let mut st = healthy();
        let web_tile = |st: &ServiceStatus| {
            tiles(Some(st), 0)
                .into_iter()
                .find(|t| t.title == "tile.web")
                .unwrap()
        };
        assert_eq!(web_tile(&st).state, TileState::Off);
        st.web.enabled = true;
        st.web.blocked_24h = 7;
        let t = web_tile(&st);
        assert_eq!(
            (t.state, t.detail.as_str(), t.premium),
            (TileState::On, "7", true)
        );
        st.web.error = Some("port 53 in use".into());
        assert_eq!(web_tile(&st).state, TileState::Warn);
    }
}
