//! VPN settings shared by the service and `ssctl` (stored as JSON in the
//! settings table under [`SETTINGS_KEY`] and [`USAGE_KEY`]).

use crate::cidr::{SplitConfig, SplitMode};
use crate::directory::{demo_gateways, Gateway};
use serde::{Deserialize, Serialize};

/// Setting key of [`VpnSettings`].
pub const SETTINGS_KEY: &str = "vpn.config";
/// Setting key of [`Usage`].
pub const USAGE_KEY: &str = "vpn.usage";
/// Setting key of the crash-recovery state.
pub const STATE_KEY: &str = "vpn.state";
/// Setting key of the protected device key.
pub const DEVICE_KEY: &str = "vpn.key";

/// User-changeable VPN settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VpnSettings {
    /// Host of the three demo gateways.
    pub demo_host: String,
    /// Gateways added by an administrator.
    pub gateways: Vec<Gateway>,
    /// Split tunnel (Premium for anything but "all").
    pub split: SplitConfig,
    /// Block traffic outside the tunnel while the VPN should be connected
    /// (changing it requires Premium; on by default for everyone).
    pub kill_switch: bool,
}

impl Default for VpnSettings {
    fn default() -> Self {
        Self {
            demo_host: "127.0.0.1".into(),
            gateways: Vec::new(),
            split: SplitConfig::default(),
            kill_switch: true,
        }
    }
}

impl VpnSettings {
    /// Parse stored JSON; malformed or missing values give the defaults.
    pub fn from_json(json: Option<&str>) -> Self {
        json.and_then(|j| serde_json::from_str(j).ok())
            .unwrap_or_default()
    }

    /// Serialise for storage.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".into())
    }

    /// All gateways: the demo gateways, then administrator-added ones.
    pub fn directory(&self) -> Vec<Gateway> {
        let mut v = demo_gateways(&self.demo_host);
        v.extend(
            self.gateways
                .iter()
                .filter(|g| g.validate().is_ok())
                .cloned(),
        );
        v
    }

    /// The effective split configuration for a tier: Free always uses the
    /// full tunnel.
    pub fn effective_split(&self, premium: bool) -> SplitConfig {
        if premium {
            self.split.clone()
        } else {
            SplitConfig {
                mode: SplitMode::All,
                allow_lan: self.split.allow_lan,
            }
        }
    }
}

/// The automatic location: the first gateway the tier may use (Free: the
/// first non-Premium gateway).
pub fn auto_gateway(dir: &[Gateway], premium: bool) -> Option<&Gateway> {
    dir.iter().find(|g| premium || !g.premium)
}

/// Data used in the current calendar month (UTC).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    /// `YYYY-MM`.
    pub month: String,
    /// Bytes in both directions.
    pub bytes: u64,
}

impl Usage {
    /// Parse stored JSON.
    pub fn from_json(json: Option<&str>) -> Self {
        json.and_then(|j| serde_json::from_str(j).ok())
            .unwrap_or_default()
    }

    /// Serialise for storage.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".into())
    }

    /// Bytes used in the month containing `now` (resets on a new month).
    pub fn used(&self, now: i64) -> u64 {
        if self.month == month_of(now) {
            self.bytes
        } else {
            0
        }
    }

    /// Add `bytes` at time `now`.
    pub fn add(&mut self, bytes: u64, now: i64) {
        let m = month_of(now);
        if self.month != m {
            self.month = m;
            self.bytes = 0;
        }
        self.bytes = self.bytes.saturating_add(bytes);
    }
}

/// `YYYY-MM` (UTC) of a Unix time.
pub fn month_of(unix: i64) -> String {
    // Civil-from-days (H. Hinnant), proleptic Gregorian calendar.
    let z = unix.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months() {
        assert_eq!(month_of(0), "1970-01");
        assert_eq!(month_of(951_782_400), "2000-02"); // 2000-02-29
        assert_eq!(month_of(1_798_675_200), "2026-12"); // 2026-12-31
        assert_eq!(month_of(1_798_761_599), "2026-12"); // last second of 2026
        assert_eq!(month_of(1_798_761_600), "2027-01");
    }

    #[test]
    fn usage_resets_monthly() {
        let mut u = Usage::default();
        u.add(100, 1_798_675_200);
        u.add(50, 1_798_675_300);
        assert_eq!(u.used(1_798_675_400), 150);
        assert_eq!(u.used(1_798_761_600), 0);
        u.add(7, 1_798_761_600);
        assert_eq!((u.month.as_str(), u.bytes), ("2027-01", 7));
        assert_eq!(Usage::from_json(Some(&u.to_json())), u);
    }

    #[test]
    fn settings_defaults_and_tiers() {
        let s = VpnSettings::from_json(Some("not json"));
        assert!(s.kill_switch);
        assert_eq!(s.directory().len(), 3);
        let dir = s.directory();
        assert_eq!(auto_gateway(&dir, false).unwrap().id, "demo-fra");
        let mut s = VpnSettings {
            split: SplitConfig {
                mode: SplitMode::Include(vec!["1.1.1.1".into()]),
                allow_lan: false,
            },
            ..VpnSettings::default()
        };
        assert_eq!(s.effective_split(false).mode, SplitMode::All);
        assert!(!s.effective_split(false).allow_lan);
        assert_eq!(s.effective_split(true), s.split);
        let mut bad = demo_gateways("x")[0].clone();
        bad.id = "bad id!".into();
        s.gateways.push(bad);
        assert_eq!(
            s.directory().len(),
            3,
            "invalid custom gateways are ignored"
        );
        assert_eq!(VpnSettings::from_json(Some(&s.to_json())), s);
    }
}
