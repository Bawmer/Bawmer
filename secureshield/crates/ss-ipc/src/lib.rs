//! # ss-ipc — service control protocol
//!
//! One request per connection, newline-delimited JSON, at most
//! [`MAX_MESSAGE`] bytes each way ([`MAX_REQUEST`] for requests, which may
//! carry an e-mail message). Access control is enforced by the channel
//! itself (`ss_platform::ipc`: SYSTEM/Administrators-only pipe, owner-only
//! socket), so every connected client is privileged.

use serde::{Deserialize, Serialize};
use ss_platform::ipc::{self, Endpoint};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::time::Duration;

/// Largest message accepted in either direction.
pub const MAX_MESSAGE: u64 = 256 * 1024;

/// Largest request the service accepts: a 25 MiB e-mail as base64 plus JSON.
pub const MAX_REQUEST: u64 = 36 * 1024 * 1024;

/// Largest raw e-mail accepted by [`Request::EmailScan`].
pub const MAX_EMAIL: usize = 25 * 1024 * 1024;

/// Requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    /// Service status.
    Status,
    /// Reload signatures from disk (after `ssctl sigdb install`).
    Reload,
    /// Pause real-time protection; it re-arms automatically.
    Pause {
        /// Minutes (1..=1440).
        minutes: u32,
    },
    /// Resume real-time protection now.
    Resume,
    /// Check for signature updates now.
    Update,
    /// Run a scheduled-style scan now.
    ScanNow {
        /// Full instead of quick.
        full: bool,
    },
    /// Recent detections.
    Threats {
        /// Maximum rows (≤ 500).
        limit: u32,
    },
    /// Items currently in quarantine.
    Quarantine,
    /// Recent scans.
    History {
        /// Maximum rows (≤ 500).
        limit: u32,
    },
    /// Scheduled scans with their next run.
    Schedules,
    /// Ransomware incidents.
    Incidents {
        /// Maximum rows (≤ 100).
        limit: u32,
    },
    /// Active network connections.
    Connections,
    /// VPN locations.
    VpnGateways,
    /// Connect the VPN (`None`: automatic location).
    VpnConnect {
        /// Gateway id.
        #[serde(default)]
        gateway: Option<String>,
    },
    /// Disconnect the VPN (releases the kill switch).
    VpnDisconnect,
    /// Run the leak test through the connected tunnel.
    VpnLeakTest,
    /// Re-read VPN and license settings (after `ssctl vpn …` / `ssctl license …`).
    VpnReload,
    /// Web shield verdict for a URL or host (browser extension, `ssctl web check`).
    WebCheck {
        /// URL or host.
        url: String,
    },
    /// Recent web / e-mail shield events.
    WebEvents {
        /// Maximum rows (≤ 500).
        limit: u32,
    },
    /// The browser extension reports a page it blocked or warned about.
    WebReport {
        /// URL (truncated to 1000 characters).
        url: String,
        /// `block` or `warn`, or `proceed` when the user went on anyway.
        action: String,
    },
    /// Analyse one e-mail message (raw RFC 5322, base64; ≤ 25 MiB).
    EmailScan {
        /// Base64 of the raw message.
        raw_b64: String,
    },
    /// Re-read web shield settings (after `ssctl web …`).
    WebReload,
    /// Which breaches these address keys (`ss_sigdb::email_key`) appear in.
    /// The service keeps no record of the keys asked for.
    BreachCheck {
        /// Up to [`MAX_BREACH_KEYS`] keys (64 hex digits each).
        keys: Vec<String>,
    },
    /// Exposed-password hash suffixes for a 5-hex-digit SHA-1 prefix
    /// (k-anonymity, as the online range API).
    PwnedRange {
        /// First 5 hex digits of the SHA-1.
        prefix: String,
    },
    /// Blocked tracker requests since the last report (browser extension).
    TrackerReport {
        /// Day (`YYYY-MM-DD`, UTC): today or yesterday.
        day: String,
        /// Counts per tracker network (names from the signed web lists).
        counts: Vec<TrackerCount>,
    },
    /// Blocked trackers per day and network.
    TrackerStats {
        /// Days back (1–400).
        days: u32,
    },
    /// Account and subscription ([`AccountAction`]).
    Account {
        /// What to do.
        action: AccountAction,
    },
    /// System cleaning: last scan, last run and whether it is busy. Starts a
    /// new scan in the background when the last one is older than 2 minutes.
    SystemCleanStatus,
    /// Clean system junk in the background (`categories` empty: all).
    SystemClean {
        /// Category keys (`system_temp`, `update_cache`, `system_dumps`,
        /// `old_logs`, `delivery_optimization`).
        #[serde(default)]
        categories: Vec<String>,
    },
    /// Automatic system cleaning every `days` days (0: off, at most 90).
    SystemCleanAuto {
        /// Interval in days.
        days: u32,
    },
}

/// One system-junk category.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemJunkItem {
    /// Category key.
    pub category: String,
    /// Files found.
    pub files: u64,
    /// Their size in bytes.
    pub bytes: u64,
}

/// System cleaning state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemCleanInfo {
    /// Last scan per category.
    pub categories: Vec<SystemJunkItem>,
    /// When it was scanned (Unix seconds).
    pub scanned_at: Option<i64>,
    /// A scan or clean is running.
    pub busy: bool,
    /// Last clean (manual or automatic).
    pub last_run: Option<i64>,
    /// Bytes freed by the last clean.
    pub last_freed: u64,
    /// Files deleted by the last clean.
    pub last_deleted: u64,
    /// Automatic cleaning interval in days (0: off).
    pub auto_days: u32,
}

/// Account actions (handled by the service, which holds the session).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum AccountAction {
    /// Current state (refreshes devices and plan from the server when signed in).
    Status,
    /// Sign in or create an account. The password stays on this device:
    /// only a derived key goes to the server.
    SignIn {
        /// E-mail.
        email: String,
        /// Password.
        password: String,
        /// Create a new account.
        #[serde(default)]
        register: bool,
        /// Authenticator code.
        #[serde(default)]
        totp: Option<String>,
        /// Sign this device out to make room (device limit).
        #[serde(default)]
        replace_device: Option<i64>,
    },
    /// Sign out (the device falls back to Free).
    SignOut,
    /// Start the 30-day trial.
    StartTrial,
    /// Checkout link for `monthly` / `yearly` (completes at once on a demo server).
    Checkout {
        /// Plan id.
        plan: String,
    },
    /// Stop (false) or restart (true) renewal.
    Renewal {
        /// Renew at period end.
        renew: bool,
    },
    /// Remove a device from the account.
    RemoveDevice {
        /// Device id.
        id: i64,
    },
    /// Fetch and verify the license now.
    Refresh,
    /// Cloud reputation lookups on/off.
    Cloud {
        /// On.
        on: bool,
    },
    /// Anonymous usage statistics on/off (opt-in).
    Telemetry {
        /// On.
        on: bool,
    },
    /// Delete the account and its server data for good (needs the password).
    DeleteAccount {
        /// Password (derives the key that proves it; never sent).
        password: String,
    },
}

/// A device on the account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceItem {
    /// Id.
    pub id: i64,
    /// Name.
    pub name: String,
    /// `windows`, `linux`, `macos`, …
    pub platform: String,
    /// Last seen (`YYYY-MM-DD`).
    pub last_seen_day: String,
    /// This device.
    pub current: bool,
}

/// A plan in the comparison table.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanItem {
    /// `free`, `monthly`, `yearly`.
    pub id: String,
    /// Price in cents.
    pub price: u32,
    /// Currency.
    pub currency: String,
    /// Devices.
    pub devices: u32,
}

/// Account state for the dashboard and `ssctl account status`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)] // independent flags on the wire
pub struct AccountInfo {
    /// Server URL (`None`: accounts not configured).
    pub server: Option<String>,
    /// Signed in.
    pub signed_in: bool,
    /// E-mail.
    pub email: Option<String>,
    /// `free`, `trial` or `premium` (what the account has).
    pub plan: String,
    /// Effective tier now (`free` when expired or grace exhausted).
    pub tier: String,
    /// Trial / paid-period end.
    pub until: Option<i64>,
    /// Trial can still be started.
    pub trial_available: bool,
    /// Subscription renews (`None`: no subscription).
    pub renews: Option<bool>,
    /// Payment provider.
    pub provider: Option<String>,
    /// Devices.
    pub devices: Vec<DeviceItem>,
    /// Device limit of the plan.
    pub device_limit: u32,
    /// Two-factor sign-in on.
    pub totp_enabled: bool,
    /// Last successful license check.
    pub last_refresh: Option<i64>,
    /// Days of offline grace left (shown after 24 h without a check).
    pub grace_days_left: Option<u32>,
    /// Banner notice (`verification_required`, `trial_ended`, `subscription_expired`).
    pub notice: Option<String>,
    /// Cloud reputation on.
    pub cloud: bool,
    /// Telemetry on.
    pub telemetry: bool,
    /// Checkout link to open in the browser.
    pub checkout_url: Option<String>,
    /// Plans.
    pub plans: Vec<PlanItem>,
    /// Error code of the last action (`totp_required`, `device_limit`, …).
    pub error: Option<String>,
}

/// Blocked requests of one tracker network.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackerCount {
    /// Network / company.
    pub owner: String,
    /// Requests.
    pub count: u64,
}

/// One row of [`Request::TrackerStats`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackerStatItem {
    /// `YYYY-MM-DD`.
    pub day: String,
    /// Network / company.
    pub owner: String,
    /// Blocked requests.
    pub count: u64,
}

/// Most keys in one [`Request::BreachCheck`].
pub const MAX_BREACH_KEYS: usize = 32;

impl Request {
    /// Whether an unelevated user may send this on the user channel. Anything
    /// that weakens protection (pause, reload of tampered files, …) or changes
    /// state beyond starting a quick scan or an update check is admin-only.
    pub fn allowed_for_user(&self) -> bool {
        matches!(
            self,
            Self::Status
                | Self::Threats { .. }
                | Self::Quarantine
                | Self::History { .. }
                | Self::Schedules
                | Self::Incidents { .. }
                | Self::Connections
                | Self::VpnGateways
                | Self::VpnConnect { .. }
                | Self::VpnDisconnect
                | Self::VpnLeakTest
                | Self::WebCheck { .. }
                | Self::WebEvents { .. }
                | Self::WebReport { .. }
                | Self::EmailScan { .. }
                | Self::BreachCheck { .. }
                | Self::PwnedRange { .. }
                | Self::TrackerReport { .. }
                | Self::TrackerStats { .. }
                | Self::Update
                | Self::ScanNow { full: false }
                | Self::Account { .. }
                | Self::SystemCleanStatus
                | Self::SystemClean { .. }
        )
    }
}

/// A ransomware incident.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncidentItem {
    /// Id.
    pub id: i64,
    /// Start (Unix seconds).
    pub started_at: i64,
    /// End.
    pub ended_at: Option<i64>,
    /// Reason.
    pub reason: String,
    /// `active`, `rolled_back`, `resolved`.
    pub status: String,
    /// Files affected.
    pub affected: Vec<String>,
    /// Suspect processes (`name (pid) path`).
    pub suspects: Vec<String>,
}

/// Ransomware shield state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShieldStatus {
    /// Shield running.
    pub enabled: bool,
    /// Protected folders.
    pub roots: Vec<String>,
    /// Files with a stored version.
    pub protected_files: u64,
    /// Stored versions.
    pub versions: u64,
    /// Bytes stored (uncompressed).
    pub stored_bytes: u64,
    /// The active incident.
    pub incident: Option<IncidentItem>,
}

/// Behaviour shield state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BehaviorStatus {
    /// Running.
    pub enabled: bool,
    /// Number of rules.
    pub rules: u32,
    /// Detections since start.
    pub detections: u64,
    /// Last detection.
    pub last: Option<String>,
}

/// A firewall profile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FwProfile {
    /// `Domain` / `Private` / `Public`.
    pub name: String,
    /// On.
    pub enabled: bool,
    /// Default inbound action.
    pub default_inbound: String,
    /// Inbound allow rules apply.
    pub allow_inbound_rules: bool,
}

/// A SecureShield firewall rule.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FwRuleItem {
    /// Rule name.
    pub name: String,
    /// `in` / `out`.
    pub direction: String,
    /// `allow` / `block`.
    pub action: String,
    /// Program.
    pub program: String,
    /// Enabled.
    pub enabled: bool,
}

/// Firewall state (Windows).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirewallStatus {
    /// Management available on this OS.
    pub available: bool,
    /// Stealth mode on the Public profile.
    pub stealth: bool,
    /// Profiles.
    pub profiles: Vec<FwProfile>,
    /// Categories of connected networks.
    pub active_categories: Vec<String>,
    /// SecureShield rules.
    pub rules: Vec<FwRuleItem>,
}

/// An active connection.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnItem {
    /// `tcp` / `tcp6`.
    pub proto: String,
    /// Local address.
    pub local: String,
    /// Remote address.
    pub remote: String,
    /// State.
    pub state: String,
    /// Process id.
    pub pid: Option<u32>,
    /// Process name.
    pub process: Option<String>,
}

/// A VPN location.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayItem {
    /// Id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// ISO country code.
    pub country: String,
    /// `host:port`.
    pub endpoint: String,
    /// Requires Premium.
    pub premium: bool,
    /// Demo gateway (published key).
    pub demo: bool,
    /// Usable with the current license.
    pub available: bool,
    /// City.
    #[serde(default)]
    pub city: String,
    /// Location id (`hk-hkg`).
    #[serde(default)]
    pub location: Option<String>,
    /// Has a TLS:443 stealth endpoint (usable in China mode).
    #[serde(default)]
    pub stealth: bool,
    /// The exit is in mainland China.
    #[serde(default)]
    pub mainland_cn: bool,
}

/// VPN state.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VpnStatus {
    /// `disconnected`, `connecting`, `connected`, `reconnecting`, `error`.
    pub state: String,
    /// Connected gateway id.
    pub gateway: Option<String>,
    /// Its display name.
    pub gateway_name: Option<String>,
    /// Our tunnel address.
    pub tunnel_ip: Option<String>,
    /// Gateway endpoint.
    pub endpoint: Option<String>,
    /// Connected since (Unix seconds).
    pub since: Option<i64>,
    /// Seconds since the last WireGuard handshake.
    pub handshake_age: Option<u64>,
    /// Bytes received / sent in this session.
    pub rx: u64,
    /// Bytes sent.
    pub tx: u64,
    /// Kill switch enabled in settings.
    pub kill_switch: bool,
    /// Kill switch currently blocking non-tunnel traffic.
    pub kill_switch_active: bool,
    /// `all`, `exclude` or `include`.
    pub split_mode: String,
    /// Networks of the split mode.
    pub split_networks: Vec<String>,
    /// Local network outside the tunnel.
    pub allow_lan: bool,
    /// Data used this month (all sessions).
    pub used_month: u64,
    /// Remaining this month (`None`: unlimited).
    pub quota_left: Option<u64>,
    /// Last error.
    pub error: Option<String>,
    /// China mode on.
    #[serde(default)]
    pub china_mode: bool,
    /// The connection uses the stealth transport.
    #[serde(default)]
    pub stealth: bool,
}

/// License as the service sees it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LicenseInfo {
    /// `free`, `trial` or `premium`.
    pub tier: String,
    /// Trial / subscription end (Unix seconds).
    pub valid_until: Option<i64>,
    /// Why the tier dropped (`trial_ended`, `subscription_expired`, …).
    pub notice: Option<String>,
}

/// Leak-test result.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)] // independent check results on the wire
pub struct LeakItem {
    /// Passed.
    pub passed: bool,
    /// Gateway answered through the tunnel with our tunnel address.
    pub tunnel_ok: bool,
    /// DNS went through the tunnel.
    pub dns_ok: bool,
    /// The DNS check applied (see `ss_vpn::leaktest::LeakReport`).
    #[serde(default)]
    pub dns_checked: bool,
    /// Gateway id that answered.
    pub gateway: Option<String>,
    /// Our address as seen by the gateway.
    pub outer_ip: Option<String>,
    /// Problems found.
    pub problems: Vec<String>,
}

/// One detection.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreatItem {
    /// Unix seconds.
    pub ts: i64,
    /// File path.
    pub path: String,
    /// Path inside an archive.
    pub inner_path: Option<String>,
    /// Detection name.
    pub name: String,
    /// Level key (`malicious`, `suspicious`, `pup`).
    pub level: String,
    /// Action key (`quarantined`, `reported`, …).
    pub action: String,
}

/// One quarantined item.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuarantineItem {
    /// Item id.
    pub id: String,
    /// Original location.
    pub original_path: String,
    /// Detection name.
    pub name: String,
    /// Level key.
    pub level: String,
    /// Size in bytes.
    pub size: u64,
    /// Unix seconds.
    pub quarantined_at: i64,
}

/// One scan.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanItem {
    /// Scan id.
    pub id: i64,
    /// Kind key.
    pub kind: String,
    /// Start (Unix seconds).
    pub started_at: i64,
    /// End.
    pub finished_at: Option<i64>,
    /// Files scanned.
    pub files: u64,
    /// Threats found.
    pub threats: u64,
    /// Status key.
    pub status: String,
}

/// One schedule.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleItem {
    /// Schedule id.
    pub id: i64,
    /// `quick` / `full`.
    pub kind: String,
    /// `daily` or weekday (`mon` … `sun`).
    pub every: String,
    /// Local `HH:MM`.
    pub at: String,
    /// Next run (Unix seconds).
    pub next_run: Option<i64>,
    /// Last run (Unix seconds).
    pub last_run: Option<i64>,
}

/// Real-time protection state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RealtimeStatus {
    /// Watching at all.
    pub enabled: bool,
    /// Unix seconds until which protection is paused, if paused.
    pub paused_until: Option<i64>,
    /// Watched roots.
    pub watched: Vec<String>,
    /// File events received.
    pub events: u64,
    /// Files scanned.
    pub scanned: u64,
    /// Threats handled.
    pub threats: u64,
    /// Last detection, human readable.
    pub last_threat: Option<String>,
}

/// Full status.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceStatus {
    /// Service version.
    pub version: String,
    /// Process id.
    pub pid: u32,
    /// Seconds since start.
    pub uptime_secs: u64,
    /// Real-time protection.
    pub realtime: RealtimeStatus,
    /// Active signature version.
    pub signature_version: Option<u64>,
    /// Signature publication time.
    pub signature_published_at: Option<u64>,
    /// Signatures older than 7 days.
    pub signatures_stale: bool,
    /// Update source.
    pub update_source: Option<String>,
    /// Last update attempt.
    pub update_last_check: Option<i64>,
    /// Last update error.
    pub update_last_error: Option<String>,
    /// Number of enabled schedules.
    pub schedules: usize,
    /// A scheduled or requested scan is running.
    pub scan_running: bool,
    /// Ransomware shield.
    #[serde(default)]
    pub shield: ShieldStatus,
    /// Behaviour shield.
    #[serde(default)]
    pub behavior: BehaviorStatus,
    /// Firewall.
    #[serde(default)]
    pub firewall: FirewallStatus,
    /// VPN.
    #[serde(default)]
    pub vpn: VpnStatus,
    /// License.
    #[serde(default)]
    pub license: LicenseInfo,
    /// Web / e-mail shield.
    #[serde(default)]
    pub web: WebStatus,
    /// Breach monitor data.
    #[serde(default)]
    pub breach: BreachStatus,
}

/// Breach monitor data in the service.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BreachStatus {
    /// Included in the licence tier.
    pub available: bool,
    /// Breaches in the catalogue.
    pub catalog: usize,
    /// Exposed passwords in the local list.
    pub passwords: usize,
    /// Signature version the data came from (clients re-check when it changes).
    pub data_version: Option<u64>,
}

/// One breach an address appears in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BreachHitItem {
    /// The address key asked for.
    pub key: String,
    /// Breach id.
    pub id: String,
    /// Name.
    pub name: String,
    /// Site.
    pub domain: String,
    /// Breach date (`YYYY-MM-DD`).
    pub date: String,
    /// Date added (`YYYY-MM-DD`).
    pub added: String,
    /// Exposed data classes.
    pub fields: Vec<String>,
    /// Affected accounts.
    pub accounts: u64,
    /// Description.
    pub description: String,
}

/// Responses.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    /// Success flag.
    pub ok: bool,
    /// Human-readable message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Status payload for [`Request::Status`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ServiceStatus>,
    /// Payload for [`Request::Threats`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threats: Option<Vec<ThreatItem>>,
    /// Payload for [`Request::Quarantine`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quarantine: Option<Vec<QuarantineItem>>,
    /// Payload for [`Request::History`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<Vec<ScanItem>>,
    /// Payload for [`Request::Schedules`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedules: Option<Vec<ScheduleItem>>,
    /// Payload for [`Request::Incidents`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incidents: Option<Vec<IncidentItem>>,
    /// Payload for [`Request::Connections`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connections: Option<Vec<ConnItem>>,
    /// Payload for [`Request::VpnGateways`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateways: Option<Vec<GatewayItem>>,
    /// Payload for [`Request::VpnLeakTest`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leak: Option<LeakItem>,
    /// Payload for [`Request::WebCheck`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web: Option<WebVerdictItem>,
    /// Payload for [`Request::WebEvents`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_events: Option<Vec<WebEventItem>>,
    /// Payload for [`Request::EmailScan`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mail: Option<MailItem>,
    /// Payload for [`Request::BreachCheck`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub breaches: Option<Vec<BreachHitItem>>,
    /// Payload for [`Request::PwnedRange`] (`SUFFIX:count`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pwned: Option<Vec<String>>,
    /// Payload for [`Request::TrackerStats`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trackers: Option<Vec<TrackerStatItem>>,
    /// Payload for [`Request::Account`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountInfo>,
    /// Payload for the system-cleaning requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_clean: Option<SystemCleanInfo>,
}

/// Web shield verdict.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebVerdictItem {
    /// `allow`, `warn` or `block`.
    pub action: String,
    /// Category key, if any.
    pub category: Option<String>,
    /// `list`, `heuristic`, `user_allow`, `user_block`, `clean`, `disabled`.
    pub source: String,
    /// Explanation.
    pub reason: String,
    /// Normalised host.
    pub host: String,
    /// Registrable domain.
    pub domain: String,
    /// Heuristic score.
    pub score: u32,
}

/// Web shield event.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebEventItem {
    /// Unix seconds.
    pub ts: i64,
    /// `dns`, `browser`, `email`, `check`.
    pub source: String,
    /// Host.
    pub host: String,
    /// URL (browser events).
    pub url: Option<String>,
    /// Category key.
    pub category: Option<String>,
    /// Action.
    pub action: String,
    /// Explanation.
    pub reason: String,
}

/// E-mail analysis.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailItem {
    /// `clean`, `suspicious`, `phishing`, `malicious`.
    pub verdict: String,
    /// Indicator score.
    pub score: u32,
    /// Subject.
    pub subject: String,
    /// Sender.
    pub from: String,
    /// Indicators.
    pub indicators: Vec<String>,
    /// Attachments.
    pub attachments: Vec<MailAttachmentItem>,
    /// Links that are not clean.
    pub links: Vec<WebEventItem>,
    /// Links checked.
    pub links_checked: usize,
}

/// One attachment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailAttachmentItem {
    /// File name.
    pub name: String,
    /// Size.
    pub size: u64,
    /// SHA-256.
    pub sha256: String,
    /// Detection name.
    pub threat: Option<String>,
    /// Risky type.
    pub risky: Option<String>,
}

/// Web / e-mail shield status.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)] // independent switches on the wire
pub struct WebStatus {
    /// The licence includes the web shield.
    pub available: bool,
    /// Web shield on (setting and licence).
    pub enabled: bool,
    /// DNS filter setting.
    pub dns_filter: bool,
    /// DNS filter running and wired into the OS resolver.
    pub dns_active: bool,
    /// Listen address of the DNS filter.
    pub dns_listen: Option<String>,
    /// Upstream resolvers.
    pub upstreams: Vec<String>,
    /// E-mail shield on.
    pub email: bool,
    /// Listed domains.
    pub domains: usize,
    /// Listed URL prefixes.
    pub urls: usize,
    /// Protected brands.
    pub brands: usize,
    /// Blocked in the last 24 hours.
    pub blocked_24h: u64,
    /// Categories blocked.
    pub block: Vec<String>,
    /// Categories warned.
    pub warn: Vec<String>,
    /// Allowed domains.
    pub allow_domains: Vec<String>,
    /// Blocked domains.
    pub block_domains: Vec<String>,
    /// Last error (e.g. port 53 in use).
    pub error: Option<String>,
}

impl Response {
    /// Success with a message.
    pub fn ok(msg: impl Into<String>) -> Self {
        Self {
            ok: true,
            message: Some(msg.into()),
            ..Self::default()
        }
    }
    /// Failure with a message.
    pub fn err(msg: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: Some(msg.into()),
            ..Self::default()
        }
    }
}

/// Read one capped JSON line.
///
/// # Errors
/// I/O, oversize or JSON errors.
pub fn read_message<T: for<'de> Deserialize<'de>>(r: impl Read) -> io::Result<T> {
    read_limited(r, MAX_MESSAGE)
}

/// Read one request (capped at [`MAX_REQUEST`]).
///
/// # Errors
/// I/O, oversize or JSON errors.
pub fn read_request(r: impl Read) -> io::Result<Request> {
    read_limited(r, MAX_REQUEST)
}

fn read_limited<T: for<'de> Deserialize<'de>>(r: impl Read, max: u64) -> io::Result<T> {
    let mut line = String::new();
    BufReader::new(r.take(max + 1)).read_line(&mut line)?;
    if line.len() as u64 > max {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message too large",
        ));
    }
    serde_json::from_str(line.trim_end()).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Write one JSON line.
///
/// # Errors
/// I/O errors.
pub fn write_message<T: Serialize>(mut w: impl Write, msg: &T) -> io::Result<()> {
    let mut s =
        serde_json::to_string(msg).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    s.push('\n');
    w.write_all(s.as_bytes())?;
    w.flush()
}

/// Send `req` to the service and wait for the response.
///
/// # Errors
/// Not running / access denied / protocol errors.
pub fn call(ep: &Endpoint, req: &Request) -> io::Result<Response> {
    let mut s = ipc::connect(ep)?;
    #[cfg(unix)]
    {
        s.set_read_timeout(Some(Duration::from_secs(30)))?;
    }
    #[cfg(not(unix))]
    let _ = Duration::from_secs(30);
    write_message(&mut s, req)?;
    read_message(&mut s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_format_is_stable() {
        assert_eq!(
            serde_json::to_string(&Request::Pause { minutes: 15 }).unwrap(),
            r#"{"cmd":"pause","minutes":15}"#
        );
        assert_eq!(
            serde_json::to_string(&Request::Status).unwrap(),
            r#"{"cmd":"status"}"#
        );
        let r: Request = serde_json::from_str(r#"{"cmd":"scan_now","full":true}"#).unwrap();
        assert_eq!(r, Request::ScanNow { full: true });
        assert!(serde_json::from_str::<Request>(r#"{"cmd":"format_c"}"#).is_err());
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"cmd":"vpn_connect"}"#).unwrap(),
            Request::VpnConnect { gateway: None }
        );
    }

    #[test]
    fn user_allow_list() {
        assert!(Request::Status.allowed_for_user());
        assert!(Request::SystemClean { categories: vec![] }.allowed_for_user());
        assert!(!Request::SystemCleanAuto { days: 0 }.allowed_for_user());
        assert!(Request::ScanNow { full: false }.allowed_for_user());
        assert!(Request::Threats { limit: 10 }.allowed_for_user());
        assert!(Request::VpnConnect { gateway: None }.allowed_for_user());
        assert!(Request::VpnDisconnect.allowed_for_user());
        assert!(Request::WebCheck { url: "x".into() }.allowed_for_user());
        assert!(Request::BreachCheck { keys: vec![] }.allowed_for_user());
        assert!(Request::PwnedRange {
            prefix: "ABCDE".into()
        }
        .allowed_for_user());
        assert!(Request::EmailScan {
            raw_b64: String::new()
        }
        .allowed_for_user());
        for admin_only in [
            Request::Pause { minutes: 5 },
            Request::Resume,
            Request::Reload,
            Request::ScanNow { full: true },
            Request::VpnReload,
            Request::WebReload,
        ] {
            assert!(!admin_only.allowed_for_user(), "{admin_only:?}");
        }
    }

    #[test]
    fn oversized_message_rejected() {
        let big = vec![b'a'; usize::try_from(MAX_MESSAGE).unwrap() + 10];
        assert!(read_message::<Request>(&big[..]).is_err());
        let mail = format!(
            "{{\"cmd\":\"email_scan\",\"raw_b64\":\"{}\"}}\n",
            "QUFB".repeat(100_000)
        );
        assert!(matches!(
            read_request(mail.as_bytes()),
            Ok(Request::EmailScan { .. })
        ));
    }
}
