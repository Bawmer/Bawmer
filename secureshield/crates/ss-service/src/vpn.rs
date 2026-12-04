//! The VPN thread: owns the connection, the kill switch, quota accounting
//! and automatic reconnection (ADR-0012).
//!
//! * The kill switch is switched on after the first successful connect and
//!   stays on until the user disconnects: when the tunnel dies, the routes
//!   go away and the kill switch blocks everything outside the tunnel while
//!   the thread reconnects every [`RETRY`].
//! * Free tier: automatic location, full tunnel, 500 MiB per month; when the
//!   quota runs out the VPN disconnects (and releases the kill switch).
//! * Crash recovery: what was changed is stored under `vpn.state` before the
//!   change and reverted on the next start.

use crate::log;
use crate::service::{lock, Shared};
use serde::{Deserialize, Serialize};
use ss_core::entitlement::{
    tier_allows, vpn_quota, Feature, LicenseNotice, LicenseStatus, Tier, VpnQuota,
};
use ss_ipc::{GatewayItem, LeakItem, LicenseInfo, Response, VpnStatus};
use ss_store::Store;
use ss_vpn::cidr::SplitMode;
use ss_vpn::directory::Gateway;
use ss_vpn::keys::KeyPair;
use ss_vpn::os::{self, KillSwitch};
use ss_vpn::session::{self, Applied, ConnectRequest, Session};
use ss_vpn::settings::{
    auto_gateway, Usage, VpnSettings, DEVICE_KEY, SETTINGS_KEY, STATE_KEY, USAGE_KEY,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

/// Reconnect interval while the tunnel is down.
const RETRY: Duration = Duration::from_secs(10);
/// A tunnel without a handshake for this long is dead (WireGuard rekeys
/// every 2 minutes and gives up after 3).
const DEAD_AFTER: Duration = Duration::from_secs(180);

/// Commands from the control channel.
pub enum VpnCmd {
    /// Connect (`None`: automatic location).
    Connect(Option<String>, mpsc::Sender<Response>),
    /// Disconnect.
    Disconnect(mpsc::Sender<Response>),
    /// Leak test.
    LeakTest(mpsc::Sender<Response>),
    /// Gateways.
    Gateways(mpsc::Sender<Response>),
    /// Re-read settings and license.
    Reload(mpsc::Sender<Response>),
}

/// Crash-recovery record.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct State {
    applied: Option<Applied>,
    /// Kill switch on; previous firewall defaults (Windows JSON).
    kill_switch: Option<String>,
}

struct Vpn {
    store: Store,
    settings: VpnSettings,
    tier: Tier,
    key: KeyPair,
    driver: Option<PathBuf>,
    timeout: Duration,
    iface: String,
    session: Option<Session>,
    since: Option<i64>,
    /// Gateway the user wants to be connected to.
    desired: Option<Gateway>,
    state: State,
    counted: u64,
    retry_at: Instant,
    error: Option<String>,
    /// China mode chose the location (failover may move it).
    china_auto: bool,
    /// The web shield's DNS filter owns the system resolver.
    dns_local: bool,
}

pub(crate) fn license_info(store: &Store) -> (Tier, LicenseInfo) {
    let Ok(l) = store.license() else {
        return (
            Tier::Free,
            LicenseInfo {
                tier: "free".into(),
                ..LicenseInfo::default()
            },
        );
    };
    let now = u64::try_from(ss_store::now()).unwrap_or(0);
    let (tier, notice) = l.evaluate(now);
    let valid_until = match l.status {
        LicenseStatus::Free | LicenseStatus::Lifetime => None,
        LicenseStatus::Trial { started_at } => {
            Some(started_at.saturating_add(ss_core::entitlement::TRIAL_SECS))
        }
        LicenseStatus::Premium { paid_until } => Some(paid_until),
    };
    let info = LicenseInfo {
        tier: match tier {
            Tier::Free => "free",
            Tier::Trial => "trial",
            Tier::Premium => "premium",
        }
        .into(),
        valid_until: valid_until.and_then(|v| i64::try_from(v).ok()),
        notice: match notice {
            LicenseNotice::None | LicenseNotice::OfflineGrace { .. } => None,
            LicenseNotice::VerificationRequired => Some("verification_required".into()),
            LicenseNotice::TrialEnded => Some("trial_ended".into()),
            LicenseNotice::SubscriptionExpired => Some("subscription_expired".into()),
        },
    };
    (tier, info)
}

/// The device key, created on first use and stored wrapped (DPAPI on Windows).
fn device_key(store: &Store) -> Result<KeyPair, String> {
    if let Ok(Some(v)) = store.get_setting(DEVICE_KEY) {
        let blob = serde_json::from_str::<String>(&v)
            .ok()
            .and_then(|h| hex::decode(h).ok())
            .unwrap_or_default();
        if let Ok(secret) = ss_platform::keyprotect::unprotect(&blob) {
            if let Ok(arr) = <[u8; 32]>::try_from(secret.as_slice()) {
                return Ok(KeyPair::from_secret(arr));
            }
        }
        log::warn("VPN device key unreadable; generating a new one");
    }
    let k = KeyPair::generate().map_err(|e| e.to_string())?;
    let blob = ss_platform::keyprotect::protect(&k.secret_bytes()).map_err(|e| e.to_string())?;
    store
        .set_setting(DEVICE_KEY, &format!("\"{}\"", hex::encode(blob)))
        .map_err(|e| e.to_string())?;
    Ok(k)
}

fn driver_path() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::current_exe()
            .ok()?
            .parent()
            .map(|d| d.join("wintun.dll"))
    } else {
        None
    }
}

/// Undo what a crashed instance left behind.
fn recover(store: &Store) {
    let Some(st) = store
        .get_setting(STATE_KEY)
        .ok()
        .flatten()
        .and_then(|j| serde_json::from_str::<State>(&j).ok())
    else {
        return;
    };
    if let Some(a) = &st.applied {
        log::warn("reverting VPN network settings left by an earlier run");
        session::recover(a);
    }
    if let Some(saved) = &st.kill_switch {
        log::warn("releasing a VPN kill switch left by an earlier run");
        if let Err(e) = os::killswitch_off(saved) {
            log::warn(&format!("kill switch release: {e}"));
        }
    }
    let _ = store.set_setting(STATE_KEY, "{}");
}

impl Vpn {
    fn premium(&self) -> bool {
        matches!(self.tier, Tier::Trial | Tier::Premium)
    }

    /// Configuring the kill switch is Premium; Free keeps the default (on).
    fn kill_switch(&self) -> bool {
        self.settings.kill_switch
            || self.settings.china_mode
            || !tier_allows(self.tier, Feature::VpnKillSwitchConfig)
    }

    fn save_state(&self) {
        if let Ok(j) = serde_json::to_string(&self.state) {
            let _ = self.store.set_setting(STATE_KEY, &j);
        }
    }

    fn reload(&mut self, shared: &Shared) {
        self.settings = VpnSettings::from_json(
            self.store
                .get_setting(SETTINGS_KEY)
                .ok()
                .flatten()
                .as_deref(),
        );
        let (tier, info) = license_info(&self.store);
        self.tier = tier;
        *lock(&shared.license_info) = info;
    }

    fn usage(&self) -> Usage {
        Usage::from_json(self.store.get_setting(USAGE_KEY).ok().flatten().as_deref())
    }

    fn gateways(&self) -> Vec<GatewayItem> {
        let premium = self.premium();
        let auto = auto_gateway(&self.settings.directory(), premium).map(|g| g.id.clone());
        self.settings
            .directory()
            .into_iter()
            .map(|g| {
                let loc = g.location.as_deref().and_then(ss_vpn::locations::by_id);
                GatewayItem {
                    available: (tier_allows(self.tier, Feature::VpnAllLocations)
                        || auto.as_deref() == Some(&g.id))
                        && (!self.settings.china_mode || g.stealth.is_some()),
                    stealth: g.stealth.is_some(),
                    mainland_cn: loc.is_some_and(|l| l.mainland_cn),
                    city: if g.city.is_empty() {
                        loc.map(|l| l.city.to_owned()).unwrap_or_default()
                    } else {
                        g.city.clone()
                    },
                    location: g.location,
                    id: g.id,
                    name: g.name,
                    country: g.country,
                    endpoint: g.endpoint,
                    premium: g.premium,
                    demo: g.demo,
                }
            })
            .collect()
    }

    fn pick(&self, id: Option<&str>) -> Result<Gateway, String> {
        let dir = self.settings.directory();
        let premium = self.premium();
        match id {
            None => auto_gateway(&dir, premium)
                .cloned()
                .ok_or_else(|| "no VPN location available".into()),
            Some(id) => {
                let g = dir
                    .iter()
                    .find(|g| g.id == id)
                    .ok_or_else(|| format!("unknown VPN location {id}"))?;
                let auto = auto_gateway(&dir, premium).map(|a| a.id.as_str());
                if !tier_allows(self.tier, Feature::VpnAllLocations) && auto != Some(id) {
                    return Err(
                        "choosing a location needs Premium; Free uses the automatic location"
                            .into(),
                    );
                }
                Ok(g.clone())
            }
        }
    }

    fn quota_exhausted(&self) -> bool {
        matches!(
            vpn_quota(self.tier, self.usage().used(ss_store::now())),
            VpnQuota::Exhausted
        )
    }

    fn open(&mut self, g: &Gateway) -> Result<(), String> {
        if self.quota_exhausted() {
            return Err("the free VPN data allowance for this month is used up".into());
        }
        let req = ConnectRequest {
            gateway: g.clone(),
            key: self.key.clone(),
            split: self.settings.effective_split(self.premium()),
            iface: self.iface.clone(),
            driver: self.driver.clone(),
            timeout: self.timeout,
            dns_local: self.dns_local,
            stealth: self.settings.china_mode,
        };
        let s = Session::connect(&req).map_err(|e| e.to_string())?;
        self.state.applied = Some(s.applied().clone());
        self.save_state();
        if self.kill_switch() && self.state.kill_switch.is_none() {
            let ks = KillSwitch {
                iface: s.applied().plan.iface.clone(),
                endpoint: s.endpoint,
                allow_lan: self.settings.split.allow_lan,
            };
            match os::killswitch_on(&ks) {
                Ok(saved) => {
                    self.state.kill_switch = Some(saved);
                    self.save_state();
                }
                Err(e) => {
                    // Fail closed: no tunnel without the kill switch the user asked for.
                    log::warn(&format!("kill switch could not be enabled: {e}"));
                    s.disconnect();
                    self.state.applied = None;
                    self.save_state();
                    return Err(format!("the kill switch could not be enabled: {e}"));
                }
            }
        }
        log::info(&format!("VPN connected to {} as {}", g.id, s.tunnel_ip));
        self.since = Some(ss_store::now());
        self.counted = 0;
        self.session = Some(s);
        self.error = None;
        Ok(())
    }

    /// Where the local DNS filter must forward while the tunnel owns DNS.
    fn local_dns_upstream(&self) -> Option<std::net::Ipv4Addr> {
        self.session
            .as_ref()
            .filter(|s| s.applied().plan.full && s.applied().plan.dns_local)
            .map(|s| s.gateway_ip)
    }

    /// Close the tunnel; the kill switch stays unless `release`.
    fn close(&mut self, release: bool) {
        if let Some(s) = self.session.take() {
            self.account(&s);
            s.disconnect();
            self.state.applied = None;
        }
        self.since = None;
        if release {
            self.desired = None;
            if let Some(saved) = self.state.kill_switch.take() {
                if let Err(e) = os::killswitch_off(&saved) {
                    log::warn(&format!("kill switch release: {e}"));
                }
            }
        }
        self.save_state();
    }

    fn account(&mut self, s: &Session) {
        let total = s.client().rx_bytes() + s.client().tx_bytes();
        let delta = total.saturating_sub(self.counted);
        if delta > 0 {
            self.counted = total;
            let mut u = self.usage();
            u.add(delta, ss_store::now());
            let _ = self.store.set_setting(USAGE_KEY, &u.to_json());
        }
    }

    /// China mode: candidate gateways, best first.
    fn china_list(&self, id: Option<&str>) -> Result<Vec<Gateway>, String> {
        let dir = self.settings.directory();
        if let Some(id) = id {
            let g = self.pick(Some(id))?;
            if g.stealth.is_none() {
                return Err(format!(
                    "{} has no China mode endpoint; choose another location or let China mode pick",
                    g.name
                ));
            }
            return Ok(vec![g]);
        }
        let v = ss_vpn::directory::china_candidates(&dir, self.premium());
        if v.is_empty() {
            return Err(if self.premium() {
                "no VPN location supports China mode yet".into()
            } else {
                "China mode uses Premium locations (Hong Kong, Japan, …)".into()
            });
        }
        Ok(v)
    }

    /// China mode: try each candidate until one connects.
    fn connect_china(&mut self, id: Option<&str>) -> Response {
        let list = match self.china_list(id) {
            Ok(v) => v,
            Err(e) => return Response::err(e),
        };
        if self.session.is_some() {
            self.close(false);
        }
        let mut last_err = String::new();
        for g in &list {
            self.desired = Some(g.clone());
            match self.open(g) {
                Ok(()) => {
                    self.china_auto = id.is_none();
                    return Response::ok(format!("connected to {} (China mode)", g.name));
                }
                Err(e) => {
                    log::warn(&format!("China mode: {} failed: {e}", g.id));
                    last_err = e;
                }
            }
        }
        self.close(true);
        let e = format!("no China mode location answered (last error: {last_err})");
        self.error = Some(e.clone());
        Response::err(e)
    }

    fn connect(&mut self, id: Option<&str>) -> Response {
        if self.settings.china_mode {
            return self.connect_china(id);
        }
        let g = match self.pick(id) {
            Ok(g) => g,
            Err(e) => return Response::err(e),
        };
        if self.session.is_some() {
            self.close(false);
        }
        self.desired = Some(g.clone());
        match self.open(&g) {
            Ok(()) => Response::ok(format!("connected to {}", g.name)),
            Err(e) => {
                // Not connected yet: nothing to protect, so do not hold the
                // network hostage with a kill switch for a failed first attempt.
                self.close(true);
                self.error = Some(e.clone());
                Response::err(e)
            }
        }
    }

    fn tick(&mut self) {
        if let Some(s) = self.session.take() {
            self.account(&s);
            let dead = (s
                .client()
                .last_handshake()
                .is_none_or(|age| age > DEAD_AFTER)
                && s.client().uptime() > DEAD_AFTER)
                || s.client().transport_closed();
            self.session = Some(s);
            if self.quota_exhausted() {
                log::warn("free VPN allowance used up: disconnecting");
                self.close(true);
                self.error = Some("the free VPN data allowance for this month is used up".into());
            } else if dead {
                log::warn("VPN tunnel lost: reconnecting (kill switch holds)");
                self.close(false);
                self.retry_at = Instant::now();
            }
        } else if let Some(g) = self.desired.clone() {
            if Instant::now() >= self.retry_at {
                self.retry_at = Instant::now() + RETRY;
                if let Err(e) = self.open(&g) {
                    self.error = Some(e);
                    // China mode on an automatic location: move on to the
                    // next candidate (the kill switch keeps holding).
                    if self.settings.china_mode && self.china_auto {
                        if let Ok(list) = self.china_list(None) {
                            let i = list.iter().position(|x| x.id == g.id).map_or(0, |i| i + 1);
                            if let Some(next) = list.get(i % list.len().max(1)) {
                                log::warn(&format!("China mode: switching to {}", next.id));
                                self.desired = Some(next.clone());
                            }
                        }
                    }
                }
            }
        }
    }

    fn status(&self) -> VpnStatus {
        let (mode, nets) = match &self.settings.effective_split(self.premium()).mode {
            SplitMode::All => ("all", Vec::new()),
            SplitMode::Exclude(v) => ("exclude", v.clone()),
            SplitMode::Include(v) => ("include", v.clone()),
        };
        let now = ss_store::now();
        let used = self.usage().used(now);
        let state = if self.session.is_some() {
            "connected"
        } else if self.desired.is_some() {
            "reconnecting"
        } else if self.error.is_some() {
            "error"
        } else {
            "disconnected"
        };
        let s = self.session.as_ref();
        VpnStatus {
            state: state.into(),
            gateway: self.desired.as_ref().map(|g| g.id.clone()),
            gateway_name: self.desired.as_ref().map(|g| g.name.clone()),
            tunnel_ip: s.map(|s| s.tunnel_ip.to_string()),
            endpoint: s.map(|s| s.endpoint.to_string()),
            since: self.since,
            handshake_age: s
                .and_then(|s| s.client().last_handshake())
                .map(|d| d.as_secs()),
            rx: s.map_or(0, |s| s.client().rx_bytes()),
            tx: s.map_or(0, |s| s.client().tx_bytes()),
            kill_switch: self.kill_switch(),
            kill_switch_active: self.state.kill_switch.is_some() && self.session.is_none(),
            split_mode: mode.into(),
            split_networks: nets,
            allow_lan: self.settings.split.allow_lan,
            used_month: used,
            quota_left: match vpn_quota(self.tier, used) {
                VpnQuota::Unlimited => None,
                VpnQuota::Remaining(n) => Some(n),
                VpnQuota::Exhausted => Some(0),
            },
            error: self.error.clone(),
            china_mode: self.settings.china_mode,
            stealth: s.is_some() && self.settings.china_mode,
        }
    }

    fn leak_test(&self) -> Response {
        let Some(s) = &self.session else {
            return Response::err("the VPN is not connected");
        };
        let r = ss_vpn::leaktest::run_with(s.gateway_ip, s.tunnel_ip, s.dns_captured());
        Response {
            ok: true,
            message: Some(if r.passed() {
                "no leaks found".into()
            } else {
                "leaks found".into()
            }),
            leak: Some(LeakItem {
                passed: r.passed(),
                tunnel_ok: r.tunnel_ok,
                dns_ok: r.dns_ok,
                dns_checked: r.dns_checked,
                gateway: r.gateway,
                outer_ip: r.outer_ip,
                problems: r.problems,
            }),
            ..Response::default()
        }
    }

    /// Apply changed settings to a running connection.
    fn apply_reload(&mut self, shared: &Shared) -> Response {
        let before = (self.settings.clone(), self.tier);
        self.reload(shared);
        let Some(g) = self.desired.clone() else {
            return Response::ok("VPN settings reloaded");
        };
        let changed = before.0.split != self.settings.split
            || before.0.kill_switch != self.settings.kill_switch
            || before.0.china_mode != self.settings.china_mode
            || before.1 != self.tier;
        if !changed {
            return Response::ok("VPN settings reloaded");
        }
        // Reconnect with the new routes / kill switch (re-picked for the tier;
        // China mode picks its own location unless one with an endpoint was set).
        let id = self.pick(Some(&g.id)).map_or(None, |g| Some(g.id));
        let id = if self.settings.china_mode && (self.china_auto || g.stealth.is_none()) {
            None
        } else {
            id
        };
        self.close(true);
        let r = self.connect(id.as_deref());
        if r.ok {
            Response::ok("VPN settings applied (reconnected)")
        } else {
            r
        }
    }
}

/// Run the VPN thread until shutdown.
pub fn vpn_thread(
    data_dir: &Path,
    timeout: Duration,
    iface: String,
    rx: &mpsc::Receiver<VpnCmd>,
    shared: &Shared,
) {
    let store = match Store::open(data_dir.join("secureshield.db")) {
        Ok(s) => s,
        Err(e) => {
            log::warn(&format!("VPN unavailable: database: {e}"));
            return;
        }
    };
    recover(&store);
    let key = match device_key(&store) {
        Ok(k) => k,
        Err(e) => {
            log::warn(&format!("VPN unavailable: device key: {e}"));
            return;
        }
    };
    let mut v = Vpn {
        store,
        settings: VpnSettings::default(),
        tier: Tier::Free,
        key,
        driver: driver_path(),
        timeout,
        iface,
        session: None,
        since: None,
        desired: None,
        state: State::default(),
        counted: 0,
        retry_at: Instant::now(),
        china_auto: false,
        error: None,
        dns_local: false,
    };
    v.reload(shared);
    *lock(&shared.vpn_status) = v.status();
    while !shared.shutdown.load(Ordering::Relaxed) {
        v.dns_local = shared.web_dns_os.load(Ordering::Relaxed);
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(VpnCmd::Connect(id, reply)) => {
                let r = v.connect(id.as_deref());
                *lock(&shared.vpn_status) = v.status();
                let _ = reply.send(r);
            }
            Ok(VpnCmd::Disconnect(reply)) => {
                let was = v.desired.is_some();
                v.close(true);
                v.error = None;
                *lock(&shared.vpn_status) = v.status();
                let _ = reply.send(Response::ok(if was {
                    "VPN disconnected"
                } else {
                    "VPN was not connected"
                }));
            }
            Ok(VpnCmd::LeakTest(reply)) => {
                let _ = reply.send(v.leak_test());
            }
            Ok(VpnCmd::Gateways(reply)) => {
                let _ = reply.send(Response {
                    ok: true,
                    gateways: Some(v.gateways()),
                    ..Response::default()
                });
            }
            Ok(VpnCmd::Reload(reply)) => {
                let r = v.apply_reload(shared);
                *lock(&shared.vpn_status) = v.status();
                let _ = reply.send(r);
            }
            Err(RecvTimeoutError::Timeout) => {
                if shared.vpn_directory_changed.swap(false, Ordering::Relaxed) {
                    let _ = v.apply_reload(shared);
                }
                v.tick();
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
        *lock(&shared.vpn_status) = v.status();
        *lock(&shared.vpn_dns) = v.local_dns_upstream();
    }
    v.close(true);
    *lock(&shared.vpn_status) = v.status();
    *lock(&shared.vpn_dns) = None;
}
