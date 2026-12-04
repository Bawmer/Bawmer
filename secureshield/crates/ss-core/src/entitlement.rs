//! Tiers, feature gates and offline license handling (ADR-0003).
//!
//! Principles:
//! * **Security never drops below Free.** An expired or unverifiable Premium
//!   license degrades to Free, it never disables antivirus protection.
//! * **Offline grace.** A Premium/Trial license verified within the last
//!   [`OFFLINE_GRACE_SECS`] stays fully active without network access.
//! * **No dark patterns.** Gates are only consulted when the user touches a
//!   Premium feature; [`Feature::tier_required`] drives the "Premium" badge.
//!
//! Time is passed in explicitly as Unix seconds so the logic is pure and
//! testable; callers use a trusted monotonic-checked clock (Phase 9).

/// Offline grace period for a verified Premium/Trial license: 14 days.
pub const OFFLINE_GRACE_SECS: u64 = 14 * 24 * 3600;
/// Length of the free trial: 30 days.
pub const TRIAL_SECS: u64 = 30 * 24 * 3600;
/// Free-tier VPN allowance per calendar month: 500 MiB.
pub const FREE_VPN_MONTHLY_BYTES: u64 = 500 * 1024 * 1024;
/// Devices per Premium subscription.
pub const PREMIUM_DEVICE_LIMIT: u8 = 10;
/// Devices on the Free tier.
pub const FREE_DEVICE_LIMIT: u8 = 1;

/// The tier that actually applies right now, after expiry and grace checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tier {
    /// Basic antivirus + limited VPN.
    Free,
    /// All Premium features for the trial period.
    Trial,
    /// All modules, unlimited VPN, multi-device.
    Premium,
}

/// Every gated capability. Anything not listed here is always available.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Feature {
    /// Full / quick / custom scans.
    OnDemandScan,
    /// Real-time (on-access) file protection.
    RealtimeProtection,
    /// Quarantine, restore and exclusions.
    Quarantine,
    /// Signature + engine auto-updates.
    AutoUpdate,
    /// VPN with monthly quota and single automatic location.
    VpnBasic,
    /// Unlimited VPN data.
    VpnUnlimited,
    /// Manual choice of any VPN location.
    VpnAllLocations,
    /// Configurable kill switch (Free gets the default always-on behaviour only).
    VpnKillSwitchConfig,
    /// Per-app / per-domain split tunnelling.
    VpnSplitTunnel,
    /// Ransomware folder shield + rollback.
    RansomwareShield,
    /// Behaviour + exploit protection.
    BehaviorShield,
    /// Stateful firewall with per-app rules.
    Firewall,
    /// Web / phishing / download shield.
    WebShield,
    /// POP3 / IMAP / SMTP attachment scanning.
    EmailShield,
    /// Breach monitoring for e-mail addresses.
    BreachMonitor,
    /// Encrypted password vault.
    PasswordVault,
    /// Junk cleaner, startup manager, large-file finder, file shredder.
    CleanupBasic,
    /// Duplicate finder, Boost, Do-Not-Disturb mode, browser-data shredder.
    Cleanup,
    /// Hardened, isolated browser session.
    SecureBrowser,
    /// Isolated banking browser mode.
    BankMode,
    /// More than one device on the account.
    MultiDevice,
}

impl Feature {
    /// All features, for settings screens and the plan-comparison table.
    pub const ALL: [Self; 21] = [
        Self::OnDemandScan,
        Self::RealtimeProtection,
        Self::Quarantine,
        Self::AutoUpdate,
        Self::VpnBasic,
        Self::VpnUnlimited,
        Self::VpnAllLocations,
        Self::VpnKillSwitchConfig,
        Self::VpnSplitTunnel,
        Self::RansomwareShield,
        Self::BehaviorShield,
        Self::Firewall,
        Self::WebShield,
        Self::EmailShield,
        Self::BreachMonitor,
        Self::PasswordVault,
        Self::CleanupBasic,
        Self::Cleanup,
        Self::SecureBrowser,
        Self::BankMode,
        Self::MultiDevice,
    ];

    /// Lowest tier that unlocks this feature.
    pub const fn tier_required(self) -> Tier {
        match self {
            Self::OnDemandScan
            | Self::RealtimeProtection
            | Self::Quarantine
            | Self::AutoUpdate
            | Self::VpnBasic
            | Self::CleanupBasic
            | Self::SecureBrowser => Tier::Free,
            _ => Tier::Premium,
        }
    }

    /// Stable machine key (used in config, telemetry opt-in events, i18n ids).
    pub const fn key(self) -> &'static str {
        match self {
            Self::OnDemandScan => "av.on_demand",
            Self::RealtimeProtection => "av.realtime",
            Self::Quarantine => "av.quarantine",
            Self::AutoUpdate => "av.auto_update",
            Self::VpnBasic => "vpn.basic",
            Self::VpnUnlimited => "vpn.unlimited",
            Self::VpnAllLocations => "vpn.all_locations",
            Self::VpnKillSwitchConfig => "vpn.kill_switch_config",
            Self::VpnSplitTunnel => "vpn.split_tunnel",
            Self::RansomwareShield => "protect.ransomware",
            Self::BehaviorShield => "protect.behavior",
            Self::Firewall => "protect.firewall",
            Self::WebShield => "protect.web",
            Self::EmailShield => "protect.email",
            Self::BreachMonitor => "privacy.breach",
            Self::PasswordVault => "privacy.vault",
            Self::CleanupBasic => "perf.cleanup_basic",
            Self::Cleanup => "perf.cleanup",
            Self::SecureBrowser => "privacy.secure_browser",
            Self::BankMode => "privacy.bank_mode",
            Self::MultiDevice => "account.multi_device",
        }
    }
}

/// License state as cached locally from the last successful server check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LicenseStatus {
    /// Never purchased, trial never started.
    Free,
    /// Trial started at this Unix time.
    Trial {
        /// Trial start (Unix seconds).
        started_at: u64,
    },
    /// Paid subscription valid until this Unix time.
    Premium {
        /// Paid-through date (Unix seconds).
        paid_until: u64,
    },
    /// One-time purchase: Premium that never expires and keeps working
    /// offline indefinitely (no periodic server check). A refund revokes it
    /// the next time the device reaches the server.
    Lifetime,
}

/// Locally cached license plus when the server last confirmed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct License {
    /// Status as last reported by the server.
    pub status: LicenseStatus,
    /// Unix time of the last successful, signature-verified server check.
    pub last_verified_at: u64,
}

/// Why the effective tier differs from what was paid for (drives UI banners).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LicenseNotice {
    /// Everything fine.
    None,
    /// Running on offline grace; `secs_left` until verification is required.
    OfflineGrace {
        /// Seconds remaining in the grace window.
        secs_left: u64,
    },
    /// Grace exhausted without a server check; dropped to Free.
    VerificationRequired,
    /// Trial ended; dropped to Free.
    TrialEnded,
    /// Subscription lapsed; dropped to Free.
    SubscriptionExpired,
}

impl License {
    /// A fresh Free license.
    pub const fn free() -> Self {
        Self {
            status: LicenseStatus::Free,
            last_verified_at: 0,
        }
    }

    /// Effective tier at `now`, plus a notice for the license banner.
    pub fn evaluate(&self, now: u64) -> (Tier, LicenseNotice) {
        let (tier, valid_until, expired_notice) = match self.status {
            LicenseStatus::Free => return (Tier::Free, LicenseNotice::None),
            LicenseStatus::Trial { started_at } => (
                Tier::Trial,
                started_at.saturating_add(TRIAL_SECS),
                LicenseNotice::TrialEnded,
            ),
            LicenseStatus::Premium { paid_until } => (
                Tier::Premium,
                paid_until,
                LicenseNotice::SubscriptionExpired,
            ),
            LicenseStatus::Lifetime => return (Tier::Premium, LicenseNotice::None),
        };
        if now >= valid_until {
            return (Tier::Free, expired_notice);
        }
        // A clock earlier than the last check means the clock was rolled back;
        // treat as "just verified" rather than granting extra grace.
        let since_check = now.saturating_sub(self.last_verified_at);
        if since_check >= OFFLINE_GRACE_SECS {
            return (Tier::Free, LicenseNotice::VerificationRequired);
        }
        // Show the grace banner only after 24 h without a check.
        let notice = if since_check >= 24 * 3600 {
            LicenseNotice::OfflineGrace {
                secs_left: OFFLINE_GRACE_SECS - since_check,
            }
        } else {
            LicenseNotice::None
        };
        (tier, notice)
    }

    /// Whether `feature` is available at `now`.
    pub fn allows(&self, feature: Feature, now: u64) -> bool {
        tier_allows(self.evaluate(now).0, feature)
    }
}

/// Whether `tier` unlocks `feature`. Trial unlocks everything Premium does.
pub const fn tier_allows(tier: Tier, feature: Feature) -> bool {
    match feature.tier_required() {
        Tier::Free => true,
        Tier::Trial | Tier::Premium => matches!(tier, Tier::Trial | Tier::Premium),
    }
}

/// Result of a VPN data-quota check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VpnQuota {
    /// No limit applies (Trial / Premium).
    Unlimited,
    /// Bytes still available this month.
    Remaining(u64),
    /// Quota used up; tunnel must disconnect (kill switch then blocks or
    /// releases traffic according to user choice).
    Exhausted,
}

/// VPN quota for `tier` given bytes already used this calendar month.
pub const fn vpn_quota(tier: Tier, used_this_month: u64) -> VpnQuota {
    match tier {
        Tier::Trial | Tier::Premium => VpnQuota::Unlimited,
        Tier::Free => {
            if used_this_month >= FREE_VPN_MONTHLY_BYTES {
                VpnQuota::Exhausted
            } else {
                VpnQuota::Remaining(FREE_VPN_MONTHLY_BYTES - used_this_month)
            }
        }
    }
}

/// Device limit for a tier.
pub const fn device_limit(tier: Tier) -> u8 {
    match tier {
        Tier::Free => FREE_DEVICE_LIMIT,
        Tier::Trial | Tier::Premium => PREMIUM_DEVICE_LIMIT,
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn lifetime_never_expires_and_needs_no_check() {
        let l = License {
            status: LicenseStatus::Lifetime,
            last_verified_at: 0,
        };
        for now in [0, OFFLINE_GRACE_SECS * 10, u64::MAX] {
            assert_eq!(l.evaluate(now), (Tier::Premium, LicenseNotice::None));
        }
    }

    use super::*;

    const DAY: u64 = 24 * 3600;
    const T0: u64 = 1_800_000_000;

    #[test]
    fn free_core_av_is_always_available() {
        for f in [
            Feature::OnDemandScan,
            Feature::RealtimeProtection,
            Feature::Quarantine,
        ] {
            assert!(License::free().allows(f, T0), "{}", f.key());
        }
        assert!(!License::free().allows(Feature::Firewall, T0));
        assert!(!License::free().allows(Feature::VpnUnlimited, T0));
    }

    #[test]
    fn trial_unlocks_premium_for_30_days() {
        let lic = License {
            status: LicenseStatus::Trial { started_at: T0 },
            last_verified_at: T0,
        };
        assert_eq!(lic.evaluate(T0 + DAY / 2).0, Tier::Trial);
        assert!(lic.allows(Feature::PasswordVault, T0 + DAY / 2));
        let late = License {
            last_verified_at: T0 + 29 * DAY,
            ..lic
        };
        assert_eq!(
            late.evaluate(T0 + 30 * DAY),
            (Tier::Free, LicenseNotice::TrialEnded)
        );
    }

    #[test]
    fn premium_offline_grace_then_degrades_to_free() {
        let lic = License {
            status: LicenseStatus::Premium {
                paid_until: T0 + 365 * DAY,
            },
            last_verified_at: T0,
        };
        assert_eq!(
            lic.evaluate(T0 + DAY / 2),
            (Tier::Premium, LicenseNotice::None)
        );
        assert_eq!(
            lic.evaluate(T0 + 4 * DAY),
            (
                Tier::Premium,
                LicenseNotice::OfflineGrace {
                    secs_left: 10 * DAY
                }
            )
        );
        assert_eq!(
            lic.evaluate(T0 + 14 * DAY),
            (Tier::Free, LicenseNotice::VerificationRequired)
        );
        // Degraded Premium still has full Free protection.
        assert!(lic.allows(Feature::RealtimeProtection, T0 + 20 * DAY));
        assert!(!lic.allows(Feature::Firewall, T0 + 20 * DAY));
    }

    #[test]
    fn expiry_wins_over_grace() {
        let lic = License {
            status: LicenseStatus::Premium {
                paid_until: T0 + DAY,
            },
            last_verified_at: T0,
        };
        assert_eq!(
            lic.evaluate(T0 + DAY),
            (Tier::Free, LicenseNotice::SubscriptionExpired)
        );
    }

    #[test]
    fn clock_rollback_grants_no_extra_grace() {
        let lic = License {
            status: LicenseStatus::Premium {
                paid_until: T0 + 365 * DAY,
            },
            last_verified_at: T0 + 10 * DAY,
        };
        assert_eq!(lic.evaluate(T0).0, Tier::Premium);
    }

    #[test]
    fn vpn_quota_free_and_premium() {
        assert_eq!(vpn_quota(Tier::Premium, u64::MAX), VpnQuota::Unlimited);
        assert_eq!(
            vpn_quota(Tier::Free, 0),
            VpnQuota::Remaining(FREE_VPN_MONTHLY_BYTES)
        );
        assert_eq!(
            vpn_quota(Tier::Free, FREE_VPN_MONTHLY_BYTES - 1),
            VpnQuota::Remaining(1)
        );
        assert_eq!(
            vpn_quota(Tier::Free, FREE_VPN_MONTHLY_BYTES),
            VpnQuota::Exhausted
        );
    }

    #[test]
    fn feature_keys_are_unique() {
        let mut keys: Vec<_> = Feature::ALL.iter().map(|f| f.key()).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), Feature::ALL.len());
    }

    #[test]
    fn device_limits() {
        assert_eq!(device_limit(Tier::Free), 1);
        assert_eq!(device_limit(Tier::Trial), PREMIUM_DEVICE_LIMIT);
    }
}
