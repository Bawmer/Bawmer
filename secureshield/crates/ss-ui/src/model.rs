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
/// service down or no signatures → 0; real-time off −40; paused −30;
/// stale signatures −20; unresolved reported detections (not since
/// quarantined) −10 each (max −30);
/// no completed scan in 14 days −10; failed last update −5.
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
    let paused = st.realtime.paused_until.filter(|&u| u > now);
    if !st.realtime.enabled {
        score -= 40;
        issues.push(Issue::RealtimeOff);
    } else if let Some(u) = paused {
        score -= 30;
        issues.push(Issue::Paused(u));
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
    let state = if paused.is_some() {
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
        coming("tile.ransomware"),
        coming("tile.firewall"),
        coming("tile.vpn"),
        coming("tile.web"),
        coming("tile.identity"),
    ]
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
        assert!(t
            .iter()
            .filter(|x| x.premium)
            .all(|x| x.state == TileState::Coming));
        assert_eq!(tiles(None, NOW)[0].state, TileState::Off);
    }

    #[test]
    fn new_threat_detection() {
        let ts = [threat("quarantined", 10), threat("quarantined", 20)];
        assert_eq!(new_threats(&ts, 15).len(), 1);
        assert_eq!(new_threats(&ts, 20).len(), 0);
    }
}
