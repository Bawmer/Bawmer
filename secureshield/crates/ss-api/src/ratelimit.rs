//! Fixed-window in-memory rate limiting (one API instance; a shared store
//! comes with horizontal scaling, ADR-0016).

use std::collections::HashMap;
use std::sync::Mutex;

/// Counters per key.
#[derive(Default)]
pub struct Limiter {
    map: Mutex<HashMap<String, (i64, u32)>>,
}

impl Limiter {
    fn with<R>(&self, f: impl FnOnce(&mut HashMap<String, (i64, u32)>) -> R) -> R {
        let mut g = self
            .map
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if g.len() > 100_000 {
            g.clear(); // bounded memory under a flood
        }
        f(&mut g)
    }

    /// Count a hit; `false` if `limit` hits in the current `window` were already used.
    pub fn hit(&self, key: &str, limit: u32, window: i64, now: i64) -> bool {
        self.with(|m| {
            let e = m.entry(key.to_owned()).or_insert((now, 0));
            if now - e.0 >= window {
                *e = (now, 0);
            }
            if e.1 >= limit {
                return false;
            }
            e.1 += 1;
            true
        })
    }

    /// Whether `key` is over `limit` without counting.
    pub fn blocked(&self, key: &str, limit: u32, window: i64, now: i64) -> bool {
        self.with(|m| {
            m.get(key)
                .is_some_and(|e| now - e.0 < window && e.1 >= limit)
        })
    }

    /// Forget `key` (successful login).
    pub fn reset(&self, key: &str) {
        self.with(|m| {
            m.remove(key);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows() {
        let l = Limiter::default();
        assert!(l.hit("a", 2, 60, 0));
        assert!(l.hit("a", 2, 60, 1));
        assert!(!l.hit("a", 2, 60, 2));
        assert!(l.blocked("a", 2, 60, 30));
        assert!(!l.blocked("a", 2, 60, 61));
        assert!(l.hit("a", 2, 60, 61), "new window");
        l.reset("a");
        assert!(!l.blocked("a", 1, 60, 62));
    }
}
