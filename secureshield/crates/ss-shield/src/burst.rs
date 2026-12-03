//! Sliding-window burst detector for suspicious writes and renames.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Sliding window of suspicious events.
#[derive(Debug, Clone)]
pub struct Burst {
    window: Duration,
    threshold: usize,
    events: VecDeque<(Instant, PathBuf, Option<PathBuf>)>,
}

impl Burst {
    /// Detector raising at `threshold` events within `window`.
    pub fn new(window: Duration, threshold: usize) -> Self {
        Self {
            window,
            threshold: threshold.max(1),
            events: VecDeque::new(),
        }
    }

    fn expire(&mut self, now: Instant) {
        while self
            .events
            .front()
            .is_some_and(|(t, _, _)| now.duration_since(*t) > self.window)
        {
            self.events.pop_front();
        }
    }

    fn distinct(&self) -> usize {
        let mut v: Vec<&PathBuf> = self.events.iter().map(|(_, p, _)| p).collect();
        v.sort();
        v.dedup();
        v.len()
    }

    /// A suspicious write to `path`; returns `true` when the burst threshold is reached.
    pub fn push(&mut self, now: Instant, path: &Path) -> bool {
        self.expire(now);
        self.events.push_back((now, path.to_path_buf(), None));
        self.distinct() >= self.threshold
    }

    /// A suspicious rename; returns `true` when the threshold is reached.
    pub fn push_rename(&mut self, now: Instant, from: &Path, to: &Path) -> bool {
        self.expire(now);
        self.events
            .push_back((now, from.to_path_buf(), Some(to.to_path_buf())));
        self.distinct() >= self.threshold
    }

    /// Files in the current window.
    pub fn paths(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = self.events.iter().map(|(_, p, _)| p.clone()).collect();
        v.sort();
        v.dedup();
        v
    }

    /// Renames in the current window.
    pub fn renames(&self) -> Vec<(PathBuf, PathBuf)> {
        self.events
            .iter()
            .filter_map(|(_, f, t)| t.clone().map(|t| (f.clone(), t)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triggers_on_distinct_files_within_window() {
        let t0 = Instant::now();
        let mut b = Burst::new(Duration::from_secs(10), 3);
        assert!(!b.push(t0, Path::new("/a")));
        assert!(!b.push(t0, Path::new("/a")), "same file twice counts once");
        assert!(!b.push(t0 + Duration::from_secs(1), Path::new("/b")));
        assert!(b.push(t0 + Duration::from_secs(2), Path::new("/c")));
        assert_eq!(b.paths().len(), 3);
    }

    #[test]
    fn old_events_expire() {
        let t0 = Instant::now();
        let mut b = Burst::new(Duration::from_secs(5), 2);
        assert!(!b.push(t0, Path::new("/a")));
        assert!(
            !b.push(t0 + Duration::from_secs(10), Path::new("/b")),
            "first event expired"
        );
        assert!(b.push_rename(
            t0 + Duration::from_secs(11),
            Path::new("/c.docx"),
            Path::new("/c.docx.x")
        ));
        assert_eq!(b.renames().len(), 1);
    }
}
