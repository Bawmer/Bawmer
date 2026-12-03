//! Desktop notifications for new detections (Windows toast, Linux D-Bus).

use crate::i18n::{t, Lang};
use ss_ipc::ThreatItem;
use std::sync::atomic::{AtomicI64, Ordering};

/// Remembers the newest detection already announced.
#[derive(Debug, Default)]
pub struct Notifier {
    seen: AtomicI64,
    primed: std::sync::atomic::AtomicBool,
}

impl Notifier {
    /// Announce detections newer than the last call. The first call only
    /// records the current newest item (no flood of old alerts at login).
    /// Returns how many were announced.
    pub fn check(&self, threats: &[ThreatItem], lang: Lang, show: bool) -> usize {
        let newest = threats.iter().map(|t| t.ts).max().unwrap_or(0);
        if !self.primed.swap(true, Ordering::SeqCst) {
            self.seen.store(newest, Ordering::SeqCst);
            return 0;
        }
        let seen = self.seen.load(Ordering::SeqCst);
        let fresh = crate::model::new_threats(threats, seen);
        if fresh.is_empty() {
            return 0;
        }
        self.seen.store(newest, Ordering::SeqCst);
        if show && !quiet() {
            let first = fresh[0];
            let body = format!(
                "{} — {}{}",
                first.name,
                first.path,
                if fresh.len() > 1 {
                    format!(" (+{})", fresh.len() - 1)
                } else {
                    String::new()
                }
            );
            let _ = notify_rust::Notification::new()
                .summary(t(lang, "notif.threat"))
                .body(&body)
                .appname("SecureShield")
                .show();
        }
        fresh.len()
    }
}

/// Do-Not-Disturb is silencing notifications now (game / full-screen /
/// presentation, or switched on). Detections are still handled and shown in
/// the dashboard.
pub fn quiet() -> bool {
    ss_clean::system::DndMode::load(&ss_clean::system::DndMode::path()).silenced()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn th(ts: i64) -> ThreatItem {
        ThreatItem {
            ts,
            name: "X".into(),
            ..ThreatItem::default()
        }
    }

    #[test]
    fn primes_then_announces_only_new() {
        let n = Notifier::default();
        assert_eq!(
            n.check(&[th(10), th(5)], Lang::En, false),
            0,
            "no alerts for old items at start"
        );
        assert_eq!(n.check(&[th(10), th(5)], Lang::En, false), 0);
        assert_eq!(n.check(&[th(20), th(15), th(10)], Lang::En, false), 2);
        assert_eq!(n.check(&[th(20)], Lang::En, false), 0);
    }
}
