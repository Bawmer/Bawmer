//! Account agent shared by the Windows service and the Android app
//! (master spec §3.10): answers [`AccountAction`]s with [`AccountInfo`],
//! refreshes the signed license (every 6 hours, 30 minutes after a failure)
//! and runs the cloud reputation cache.

use crate::{state, Error, Kdf, LoginOpts};
use ss_core::entitlement::{device_limit, LicenseNotice, LicenseStatus, Tier};
use ss_core::verdict::ThreatLevel;
use ss_ipc::{AccountAction, AccountInfo, DeviceItem, PlanItem, Response};
use ss_store::Store;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// License refresh interval.
pub const REFRESH: Duration = Duration::from_secs(6 * 3600);
/// Retry interval after a failed refresh.
pub const RETRY: Duration = Duration::from_secs(30 * 60);
const CACHE_TTL: Duration = Duration::from_secs(3600);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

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

    /// Whether lookups are enabled.
    pub fn enabled(&self) -> bool {
        lock(&self.server).is_some()
    }

    /// Known-bad hashes among `hashes` (lower-case hex SHA-256). Fails open:
    /// on a network error it returns what the cache knows and the error,
    /// and backs off for 5 minutes.
    pub fn lookup(&self, hashes: &[String]) -> (Vec<(String, ThreatLevel, String)>, Option<Error>) {
        let Some(server) = lock(&self.server).clone() else {
            return (Vec::new(), None);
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
            return (out, None);
        }
        let client = crate::Client::new(&server, None).with_timeout(Duration::from_secs(4));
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
                (out, None)
            }
            Err(e) => {
                *lock(&self.backoff_until) = Some(now + Duration::from_secs(300));
                (out, Some(e))
            }
        }
    }
}

/// Stable key of a tier (`free`, `trial`, `premium`).
pub fn tier_key(t: Tier) -> &'static str {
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

/// Account state machine over one store.
pub struct Agent {
    /// The store holding the session, license and settings.
    pub store: Store,
    kdf: Kdf,
    me: Option<(serde_json::Value, Instant)>,
    plans: Vec<PlanItem>,
    /// When the next license refresh is due.
    pub next_refresh: Instant,
}

impl Agent {
    /// New agent; the first refresh is due after `first_refresh`.
    pub fn new(store: Store, kdf: Kdf, first_refresh: Duration) -> Self {
        Self {
            store,
            kdf,
            me: None,
            plans: Vec::new(),
            next_refresh: Instant::now() + first_refresh,
        }
    }

    /// The server to use for cloud lookups (`None` when off or unset).
    pub fn cloud_server(&self) -> Option<String> {
        state::server(&self.store).filter(|_| state::cloud_enabled(&self.store))
    }
    /// Current account view.
    pub fn info(&self) -> AccountInfo {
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
            LicenseStatus::Lifetime => ("lifetime", None),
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

    /// Fetch `/v1/me` (cached for 60 s unless `force`) and the plans.
    pub fn fetch_me(&mut self, force: bool) {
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

    /// Fetch and verify the license now; schedules the next refresh.
    ///
    /// # Errors
    /// Network, server or token errors (the cached license stays).
    pub fn refresh(&mut self) -> Result<crate::Claims, Error> {
        let now = u64::try_from(ss_store::now()).unwrap_or(0);
        let r = state::refresh_license(&self.store, now);
        self.next_refresh = Instant::now() + if r.is_ok() { REFRESH } else { RETRY };
        r
    }

    /// Refresh if due (signed in) or push the due time out (signed out).
    /// Returns the result when a refresh ran.
    pub fn tick(&mut self) -> Option<Result<crate::Claims, Error>> {
        if Instant::now() < self.next_refresh {
            return None;
        }
        if state::session(&self.store).is_some() {
            Some(self.refresh())
        } else {
            self.next_refresh = Instant::now() + REFRESH;
            None
        }
    }

    /// Carry out an action.
    pub fn act(&mut self, a: AccountAction) -> Response {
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
            AccountAction::DeleteAccount { password } => {
                state::delete_account(st, &password, self.kdf)
                    .map(|()| Some("account deleted".into()))
            }
            AccountAction::StartTrial => state::client(st)
                .and_then(|c| c.start_trial())
                .and_then(|_| self.refresh().map(|_| ()))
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
                        .and_then(|_| self.refresh().map(|_| ()))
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
            AccountAction::Refresh => self.refresh().map(|_| Some("license verified".into())),
            AccountAction::Cloud { on } => state::set_flag(st, state::CLOUD, on).map(|()| None),
            AccountAction::Telemetry { on } => {
                state::set_flag(st, state::TELEMETRY, on).map(|()| None)
            }
        };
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

    /// A telemetry `app_start` event if telemetry is on (install id, day,
    /// events), for the caller to send.
    pub fn telemetry_events(
        &self,
        version: &str,
        os: &str,
        threats: u64,
    ) -> Option<(crate::Client, String, String, Vec<serde_json::Value>)> {
        if !state::telemetry_enabled(&self.store) {
            return None;
        }
        let c = state::anonymous(&self.store).ok()?;
        let today = jiff::Timestamp::now()
            .to_zoned(jiff::tz::TimeZone::UTC)
            .date();
        let month = format!("{:04}-{:02}", today.year(), today.month());
        let id = state::install_id(&self.store, &month).ok()?;
        let now = u64::try_from(ss_store::now()).unwrap_or(0);
        let lic = self
            .store
            .license()
            .unwrap_or_else(|_| ss_core::entitlement::License::free());
        let (tier, _) = lic.evaluate(now);
        let events = vec![serde_json::json!({ "event": "app_start", "props": {
            "version": version, "os": os, "tier": tier_key(tier), "threats": threats,
        }})];
        Some((c, id, today.to_string(), events))
    }
}
