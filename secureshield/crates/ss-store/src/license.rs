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
/// When the license server last confirmed [`KEY`] (Unix seconds). Present
/// only for licenses that came from a verified server token (Phase 9);
/// without it the local record counts as just verified.
pub const VERIFIED_KEY: &str = "license.verified_at";

fn encode(s: LicenseStatus) -> String {
    match s {
        LicenseStatus::Free => "\"free\"".into(),
        LicenseStatus::Trial { started_at } => format!("\"trial:{started_at}\""),
        LicenseStatus::Premium { paid_until } => format!("\"premium:{paid_until}\""),
        LicenseStatus::Lifetime => "\"lifetime\"".into(),
    }
}

/// Parse a stored value; anything malformed is Free.
pub fn decode(json: &str) -> LicenseStatus {
    let v = json.trim().trim_matches('"');
    let num = |s: &str| s.parse::<u64>().ok();
    if v == "lifetime" {
        return LicenseStatus::Lifetime;
    }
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
        // Account licenses carry the time of the last verified server check
        // (offline grace runs from there); local records count as just verified.
        let last_verified_at = self
            .get_setting(VERIFIED_KEY)?
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or_else(unix_now);
        Ok(License {
            status,
            last_verified_at,
        })
    }

    /// Replace the license with a local record (administrator; no account).
    ///
    /// # Errors
    /// SQLite errors.
    pub fn set_license(&self, status: LicenseStatus) -> Result<()> {
        self.delete_setting(VERIFIED_KEY)?;
        self.set_setting(KEY, &encode(status))
    }

    /// Store a license confirmed by the server at `verified_at`.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn set_verified_license(&self, status: LicenseStatus, verified_at: u64) -> Result<()> {
        self.set_setting(KEY, &encode(status))?;
        self.set_setting(VERIFIED_KEY, &verified_at.to_string())
    }

    /// Whether the license came from an account (server-verified).
    ///
    /// # Errors
    /// SQLite errors.
    pub fn license_from_account(&self) -> Result<bool> {
        Ok(self.get_setting(VERIFIED_KEY)?.is_some())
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
        s.set_verified_license(
            LicenseStatus::Premium {
                paid_until: u64::MAX,
            },
            7,
        )
        .unwrap();
        assert!(s.license_from_account().unwrap());
        assert_eq!(s.license().unwrap().last_verified_at, 7);
        assert_eq!(
            s.license().unwrap().evaluate(unix_now()).0,
            Tier::Free,
            "grace from day 7 is long over"
        );
        s.set_license(LicenseStatus::Free).unwrap();
        assert!(!s.license_from_account().unwrap());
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
