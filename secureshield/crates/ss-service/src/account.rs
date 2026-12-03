//! Account thread (master spec §3.10): sign-in on behalf of the dashboard,
//! license refresh every 6 hours (offline grace from the last verified
//! token), opt-in telemetry once a day, and the cloud reputation client used
//! by the scan agents.

use crate::log;
use crate::service::{lock, Shared};
use ss_account::{state, Error, Kdf, LoginOpts};
use ss_core::entitlement::{device_limit, LicenseNotice, LicenseStatus, Tier};
use ss_core::verdict::ThreatLevel;
use ss_ipc::{AccountAction, AccountInfo, DeviceItem, PlanItem, Response};
use ss_store::Store;
use std::collections::HashMap;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Commands for the account thread.
pub enum AccountCmd {
    /// An IPC request.
    Call(AccountAction, mpsc::Sender<Response>),
}

const REFRESH: Duration = Duration::from_secs(6 * 3600);
const RETRY: Duration = Duration::from_secs(30 * 60);
const CACHE_TTL: Duration = Duration::from_secs(3600);

/// Cached verdict (`None` = clean) and when it was fetched.
type CacheEntry = (Option<(ThreatLevel, String)>, Instant);

/// Cloud reputation client with a result cache (positive and negative) and
/// a back-off after failures. Disabled while no server is set or the user
/// switched it off.
#[derive(Default)]
pub struct Cloud {
    server: Mutex<Option<String>>,
    cache: Mutex<HashMap<String, CacheEntry>>,
    backoff_until: Mutex<Option<Instant>>,
}

impl Cloud {
    /// Point at `server` (`None` disables lookups).
    pub fn configure(&self, server: Option<String>) {
        *lock(&self.server) = server;
    }
}

impl ss_agent::CloudLookup for Cloud {
    fn lookup(&self, hashes: &[String]) -> Vec<(String, ThreatLevel, String)> {
        let Some(server) = lock(&self.server).clone() else {
            return Vec::new();
        };
        let now = Instant::now();
        let mut out = Vec::new();
        let mut ask = Vec::new();
        {
            let cache = lock(&self.cache);
            for h in hashes {
                match cache.get(h) {
                    Some((hit, t)) if now.duration_since(*t) < CACHE_TTL => {
                        if let Some((l, n)) = hit {
                            out.push((h.clone(), *l, n.clone()));
                        }
                    }
                    _ => ask.push(h.clone()),
                }
            }
        }
        if ask.is_empty() || lock(&self.backoff_until).is_some_and(|t| now < t) {
            return out;
        }
        let client = ss_account::Client::new(&server, None).with_timeout(Duration::from_secs(4));
        match client.reputation(&ask) {
            Ok(found) => {
                let mut cache = lock(&self.cache);
                if cache.len() > 50_000 {
                    cache.clear();
                }
                let mut known: HashMap<String, (ThreatLevel, String)> = HashMap::new();
                for (sha, level, name) in found {
                    if let Some(l) = ThreatLevel::from_key(&level) {
                        known.insert(sha.to_ascii_lowercase(), (l, name));
                    }
                }
                for h in ask {
                    let hit = known.remove(&h);
                    if let Some((l, n)) = &hit {
                        out.push((h.clone(), *l, n.clone()));
                    }
                    cache.insert(h, (hit, now));
                }
            }
            Err(e) => {
                log::warn(&format!("cloud reputation unavailable: {e}"));
                *lock(&self.backoff_until) = Some(now + Duration::from_secs(300));
            }
        }
        out
    }
}

struct Thread<'a> {
    store: Store,
    kdf: Kdf,
    shared: &'a Shared,
    cloud: &'a Cloud,
    me: Option<(serde_json::Value, Instant)>,
    plans: Vec<PlanItem>,
    next_refresh: Instant,
    next_telemetry: Instant,
}

fn tier_key(t: Tier) -> &'static str {
    match t {
        Tier::Free => "free",
        Tier::Trial => "trial",
        Tier::Premium => "premium",
    }
}

fn err_response(e: &Error, mut info: AccountInfo) -> Response {
    info.error = Some(e.code().unwrap_or("error").to_owned());
    if let Error::Api { body, .. } = e {
        if let Some(devs) = body["devices"].as_array() {
            info.devices = devs.iter().map(device).collect();
        }
    }
    Response {
        ok: false,
        message: Some(e.to_string()),
        account: Some(info),
        ..Response::default()
    }
}

fn device(d: &serde_json::Value) -> DeviceItem {
    DeviceItem {
        id: d["id"].as_i64().unwrap_or(0),
        name: d["name"].as_str().unwrap_or("").to_owned(),
        platform: d["platform"].as_str().unwrap_or("").to_owned(),
        last_seen_day: d["last_seen_day"].as_str().unwrap_or("").to_owned(),
        current: d["current"].as_bool().unwrap_or(false),
    }
}

impl Thread<'_> {
    fn info(&self) -> AccountInfo {
        let st = &self.store;
        let now = u64::try_from(ss_store::now()).unwrap_or(0);
        let lic = st
            .license()
            .unwrap_or_else(|_| ss_core::entitlement::License::free());
        let (tier, notice) = lic.evaluate(now);
        let (plan, until) = match lic.status {
            LicenseStatus::Free => ("free", None),
            LicenseStatus::Trial { started_at } => {
                ("trial", Some(started_at + ss_core::entitlement::TRIAL_SECS))
            }
            LicenseStatus::Premium { paid_until } => ("premium", Some(paid_until)),
        };
        let session = state::session(st);
        let mut info = AccountInfo {
            server: state::server(st),
            signed_in: session.is_some(),
            email: session.as_ref().map(|s| s.email.clone()),
            plan: plan.into(),
            tier: tier_key(tier).into(),
            until: until.and_then(|u| i64::try_from(u).ok()),
            trial_available: false,
            device_limit: u32::from(device_limit(tier)),
            last_refresh: state::last_refresh(st).and_then(|v| i64::try_from(v).ok()),
            grace_days_left: match notice {
                LicenseNotice::OfflineGrace { secs_left } => {
                    u32::try_from(secs_left.div_ceil(86_400)).ok()
                }
                _ => None,
            },
            notice: match notice {
                LicenseNotice::VerificationRequired => Some("verification_required".into()),
                LicenseNotice::TrialEnded => Some("trial_ended".into()),
                LicenseNotice::SubscriptionExpired => Some("subscription_expired".into()),
                _ => None,
            },
            cloud: state::cloud_enabled(st),
            telemetry: state::telemetry_enabled(st),
            plans: self.plans.clone(),
            ..AccountInfo::default()
        };
        if let (true, Some((me, _))) = (info.signed_in, &self.me) {
            info.devices = me["devices"]
                .as_array()
                .into_iter()
                .flatten()
                .map(device)
                .collect();
            info.totp_enabled = me["totp_enabled"].as_bool().unwrap_or(false);
            let l = &me["license"];
            info.trial_available = l["trial_available"].as_bool().unwrap_or(false);
            if let Some(sub) = l["subscription"].as_object() {
                info.renews = sub
                    .get("cancel_at_period_end")
                    .and_then(serde_json::Value::as_bool)
                    .map(|c| !c);
                info.provider = sub
                    .get("provider")
                    .and_then(|p| p.as_str())
                    .map(str::to_owned);
            }
        }
        info
    }

    fn fetch_me(&mut self, force: bool) {
        if !force
            && self
                .me
                .as_ref()
                .is_some_and(|(_, t)| t.elapsed() < Duration::from_secs(60))
        {
            return;
        }
        self.me = state::client(&self.store)
            .and_then(|c| c.me())
            .ok()
            .map(|v| (v, Instant::now()));
        if self.plans.is_empty() {
            if let Ok(p) = state::anonymous(&self.store).and_then(|c| c.plans()) {
                self.plans = p["plans"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|x| PlanItem {
                        id: x["id"].as_str().unwrap_or("").into(),
                        price: x["price"]
                            .as_u64()
                            .and_then(|v| u32::try_from(v).ok())
                            .unwrap_or(0),
                        currency: p["currency"].as_str().unwrap_or("EUR").into(),
                        devices: x["devices"]
                            .as_u64()
                            .and_then(|v| u32::try_from(v).ok())
                            .unwrap_or(1),
                    })
                    .collect();
            }
        }
    }

    fn refresh(&mut self) -> Result<(), Error> {
        let now = u64::try_from(ss_store::now()).unwrap_or(0);
        let r = state::refresh_license(&self.store, now);
        self.next_refresh = Instant::now() + if r.is_ok() { REFRESH } else { RETRY };
        match &r {
            Ok(c) => log::info(&format!("license verified: {} until {}", c.st, c.until)),
            Err(e) => log::warn(&format!("license check failed: {e}")),
        }
        self.publish_license();
        r.map(|_| ())
    }

    fn publish_license(&self) {
        let (_, info) = crate::vpn::license_info(&self.store);
        *lock(&self.shared.license_info) = info;
    }

    fn act(&mut self, a: AccountAction) -> Response {
        let st = &self.store;
        let r: Result<Option<String>, Error> = match a {
            AccountAction::Status => {
                self.fetch_me(false);
                Ok(None)
            }
            AccountAction::SignIn {
                email,
                password,
                register,
                totp,
                replace_device,
            } => {
                let opts = LoginOpts {
                    totp: totp.filter(|t| !t.trim().is_empty()),
                    device_id: None,
                    replace_device,
                };
                state::sign_in(st, register, &email, &password, &opts, self.kdf).map(|_| {
                    self.next_refresh = Instant::now() + REFRESH;
                    Some(if register {
                        "account created; you are signed in".into()
                    } else {
                        "signed in".into()
                    })
                })
            }
            AccountAction::SignOut => state::sign_out(st).map(|()| Some("signed out".into())),
            AccountAction::StartTrial => state::client(st)
                .and_then(|c| c.start_trial())
                .and_then(|_| self.refresh())
                .map(|()| Some("your 30-day trial has started".into())),
            AccountAction::Checkout { plan } => {
                match state::client(st).and_then(|c| c.checkout(&plan).map(|v| (c, v))) {
                    Ok((_, v)) if v["url"].is_string() => {
                        let mut info = self.info();
                        info.checkout_url = v["url"].as_str().map(str::to_owned);
                        return Response {
                            ok: true,
                            message: Some("continue in your browser".into()),
                            account: Some(info),
                            ..Response::default()
                        };
                    }
                    Ok((c, _)) => c
                        .mock_checkout(&plan)
                        .and_then(|_| self.refresh())
                        .map(|()| Some("purchase completed (demo server)".into())),
                    Err(e) => Err(e),
                }
            }
            AccountAction::Renewal { renew } => state::client(st)
                .and_then(|c| c.set_renewal(renew))
                .map(|_| {
                    Some(if renew {
                        "renewal turned back on".into()
                    } else {
                        "renewal stopped; Premium stays until the paid period ends".into()
                    })
                }),
            AccountAction::RemoveDevice { id } => state::client(st)
                .and_then(|c| c.remove_device(id))
                .map(|()| Some("device removed".into())),
            AccountAction::Refresh => self.refresh().map(|()| Some("license verified".into())),
            AccountAction::Cloud { on } => state::set_flag(st, state::CLOUD, on).map(|()| None),
            AccountAction::Telemetry { on } => {
                state::set_flag(st, state::TELEMETRY, on).map(|()| None)
            }
        };
        self.publish_license();
        self.configure_cloud();
        match r {
            Ok(msg) => {
                if self.store.license_from_account().unwrap_or(false)
                    || state::session(&self.store).is_some()
                {
                    self.fetch_me(true);
                } else {
                    self.me = None;
                }
                Response {
                    ok: true,
                    message: msg,
                    account: Some(self.info()),
                    ..Response::default()
                }
            }
            Err(e) => err_response(&e, self.info()),
        }
    }

    fn configure_cloud(&self) {
        self.cloud
            .configure(state::server(&self.store).filter(|_| state::cloud_enabled(&self.store)));
    }

    fn telemetry(&mut self) {
        self.next_telemetry = Instant::now() + Duration::from_secs(24 * 3600);
        if !state::telemetry_enabled(&self.store) {
            return;
        }
        let Ok(c) = state::anonymous(&self.store) else {
            return;
        };
        let today = jiff::Timestamp::now()
            .to_zoned(jiff::tz::TimeZone::UTC)
            .date();
        let month = format!("{:04}-{:02}", today.year(), today.month());
        let Ok(id) = state::install_id(&self.store, &month) else {
            return;
        };
        let (tier, _) = crate::vpn::license_info(&self.store);
        let events = [serde_json::json!({ "event": "app_start", "props": {
            "version": env!("CARGO_PKG_VERSION"), "os": std::env::consts::OS, "tier": tier_key(tier),
            "threats": self.shared.threats.load(std::sync::atomic::Ordering::Relaxed),
        }})];
        if let Err(e) = c.telemetry(&id, &today.to_string(), &events) {
            log::warn(&format!("telemetry not sent: {e}"));
        }
    }
}

/// The account thread.
pub fn account_thread(
    db: &std::path::Path,
    kdf: Kdf,
    rx: &mpsc::Receiver<AccountCmd>,
    shared: &Shared,
    cloud: &Cloud,
) {
    let store = match Store::open(db) {
        Ok(s) => s,
        Err(e) => {
            log::error(&format!("account: database: {e}"));
            return;
        }
    };
    let mut t = Thread {
        store,
        kdf,
        shared,
        cloud,
        me: None,
        plans: Vec::new(),
        next_refresh: Instant::now() + Duration::from_secs(5),
        next_telemetry: Instant::now() + Duration::from_secs(120),
    };
    t.configure_cloud();
    let mut tick: u32 = 0;
    while !shared.shutdown.load(std::sync::atomic::Ordering::Relaxed) {
        tick = tick.wrapping_add(1);
        if tick.is_multiple_of(60) {
            // Settings changed with ssctl take effect within a minute.
            t.configure_cloud();
        }
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(AccountCmd::Call(a, reply)) => {
                let r = t.act(a);
                let _ = reply.send(r);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if Instant::now() >= t.next_refresh {
            if state::session(&t.store).is_some() {
                let _ = t.refresh();
            } else {
                t.next_refresh = Instant::now() + REFRESH;
            }
            t.configure_cloud();
        }
        if Instant::now() >= t.next_telemetry {
            t.telemetry();
        }
    }
}
