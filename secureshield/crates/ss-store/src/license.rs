//! Locally stored license (Phase 5, local-only MVP; ADR-0004, ADR-0012).
//!
//! Until the account backend exists (Phase 9) the license is a setting that
//! only an administrator can change (the database lives in the
//! administrator-only data directory). It is **not** a copy-protection
//! boundary: whoever is administrator could grant themselves Premium anyway.
//! On the first service start a 30-day trial begins.
//!
//! Stored as the JSON string `"free"`, `"trial:<start>"` or
//! `"premium:<paid_until>"` under the setting [`KEY`].

use crate::{now, Result, Store};
use ss_core::entitlement::{License, LicenseStatus};

/// Setting key.
pub const KEY: &str = "license";

fn encode(s: LicenseStatus) -> String {
    match s {
        LicenseStatus::Free => "\"free\"".into(),
        LicenseStatus::Trial { started_at } => format!("\"trial:{started_at}\""),
        LicenseStatus::Premium { paid_until } => format!("\"premium:{paid_until}\""),
    }
}

/// Parse a stored value; anything malformed is Free.
pub fn decode(json: &str) -> LicenseStatus {
    let v = json.trim().trim_matches('"');
    let num = |s: &str| s.parse::<u64>().ok();
    match v.split_once(':') {
        Some(("trial", t)) => num(t).map_or(LicenseStatus::Free, |started_at| {
            LicenseStatus::Trial { started_at }
        }),
        Some(("premium", t)) => num(t).map_or(LicenseStatus::Free, |paid_until| {
            LicenseStatus::Premium { paid_until }
        }),
        _ => LicenseStatus::Free,
    }
}

fn unix_now() -> u64 {
    u64::try_from(now()).unwrap_or(0)
}

impl Store {
    /// The license; starts the trial if none was ever stored.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn license(&self) -> Result<License> {
        let status = if let Some(v) = self.get_setting(KEY)? {
            decode(&v)
        } else {
            let s = LicenseStatus::Trial {
                started_at: unix_now(),
            };
            self.set_setting(KEY, &encode(s))?;
            s
        };
        // No license server yet: the local record counts as just verified.
        Ok(License {
            status,
            last_verified_at: unix_now(),
        })
    }

    /// Replace the license (administrator).
    ///
    /// # Errors
    /// SQLite errors.
    pub fn set_license(&self, status: LicenseStatus) -> Result<()> {
        self.set_setting(KEY, &encode(status))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ss_core::entitlement::Tier;

    #[test]
    fn trial_starts_once_then_persists() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(d.path().join("db")).unwrap();
        let l = s.license().unwrap();
        let LicenseStatus::Trial { started_at } = l.status else {
            panic!("{l:?}")
        };
        assert_eq!(l.evaluate(unix_now()).0, Tier::Trial);
        assert_eq!(
            s.license().unwrap().status,
            LicenseStatus::Trial { started_at }
        );
        s.set_license(LicenseStatus::Premium {
            paid_until: unix_now() + 3600,
        })
        .unwrap();
        assert_eq!(s.license().unwrap().evaluate(unix_now()).0, Tier::Premium);
        s.set_license(LicenseStatus::Free).unwrap();
        assert_eq!(s.license().unwrap().evaluate(unix_now()).0, Tier::Free);
    }

    #[test]
    fn malformed_values_are_free() {
        for v in ["", "\"premium:x\"", "\"gold:1\"", "42"] {
            assert_eq!(decode(v), LicenseStatus::Free, "{v}");
        }
        assert_eq!(
            decode("\"trial:5\""),
            LicenseStatus::Trial { started_at: 5 }
        );
    }
}
