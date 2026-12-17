//! The Android app's core: one per process, opened on the app's private
//! data directory.

use crate::dnsfilter::Filter;
use ed25519_dalek::VerifyingKey;
use serde_json::{json, Value};
use ss_account::agent::{Agent, Cloud};
use ss_account::Kdf;
use ss_core::verdict::ThreatLevel;
use ss_engine::{Engine, Limits, ScanOutcome};
use ss_ipc::AccountAction;
use ss_sigdb::SigStore;
use ss_store::Store;
use ss_web::policy::SETTINGS_KEY as WEB_SETTINGS;
use ss_web::{Shield, WebSettings};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::Duration;

/// Core errors.
#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    /// Signatures.
    #[error("signatures: {0}")]
    Sig(#[from] ss_sigdb::SigDbError),
    /// Engine.
    #[error("engine: {0}")]
    Engine(String),
    /// Database.
    #[error(transparent)]
    Store(#[from] ss_store::StoreError),
    /// Account.
    #[error(transparent)]
    Account(#[from] ss_account::Error),
    /// I/O.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// Bad input.
    #[error("{0}")]
    Invalid(String),
}

/// Result alias.
pub type Result<T> = std::result::Result<T, CoreError>;

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Scan engine, web shield, account agent and cloud cache over one store.
pub struct Core {
    data: PathBuf,
    sigs: SigStore,
    engine: RwLock<Option<Arc<Engine>>>,
    shield: RwLock<Arc<Shield>>,
    /// DNS filter shared with the VPN interface.
    pub filter: Arc<Filter>,
    agent: Mutex<Agent>,
    cloud: Cloud,
    db: PathBuf,
    /// One definition update at a time (hourly worker and "Update now"
    /// share the signature store's files).
    update_lock: Mutex<()>,
}

fn trusted(extra: &[String]) -> Result<Vec<VerifyingKey>> {
    let mut keys = ss_sigdb::PINNED_RELEASE_KEYS
        .iter()
        .map(|k| ss_sigdb::parse_public_key(k))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if cfg!(feature = "dev-trust-store") {
        for k in extra {
            keys.push(ss_sigdb::parse_public_key(k)?);
        }
    }
    Ok(keys)
}

fn level_key(l: ThreatLevel) -> &'static str {
    l.key()
}

/// JSON view of a scan outcome.
pub fn outcome_json(name: &str, o: &ScanOutcome) -> Value {
    json!({
        "name": name,
        "sha256": o.sha256_hex(),
        "size": o.size,
        "level": level_key(o.verdict.level),
        "threat": o.is_threat(),
        "detection": o.verdict.name,
        "layer": format!("{:?}", o.verdict.layer),
        "findings": o.findings.iter().map(|f| json!({
            "level": level_key(f.verdict.level),
            "detection": f.verdict.name,
            "inner": f.inner_path,
        })).collect::<Vec<_>>(),
        "partial": !o.skipped.is_empty(),
    })
}

impl Core {
    /// Open the core in `data_dir` (created if needed). `dev_keys` are extra
    /// trusted signature keys, honoured only with the `dev-trust-store`
    /// feature (debug builds, tests).
    ///
    /// # Errors
    /// Database or directory errors. A missing or broken bundle is not an
    /// error: the engine stays empty until one is installed.
    pub fn open(data_dir: &Path, dev_keys: &[String], kdf: Kdf) -> Result<Self> {
        std::fs::create_dir_all(data_dir)?;
        let db = data_dir.join("secureshield.db");
        let store = Store::open(&db)?;
        let sigs = SigStore::open(data_dir.join("signatures"), trusted(dev_keys)?)?;
        let core = Self {
            data: data_dir.to_owned(),
            sigs,
            engine: RwLock::new(None),
            shield: RwLock::new(Arc::new(Shield::default())),
            filter: Arc::new(Filter::new(Arc::new(Shield::default()))),
            agent: Mutex::new(Agent::new(store, kdf, Duration::from_secs(5))),
            cloud: Cloud::default(),
            db,
            update_lock: Mutex::new(()),
        };
        if let Ok(b) = core.sigs.load_current() {
            core.activate(&b)?;
        }
        core.cloud.configure(lock(&core.agent).cloud_server());
        Ok(core)
    }

    /// Data directory.
    pub fn data_dir(&self) -> &Path {
        &self.data
    }

    /// A second connection to the store (VPN thread, workers).
    ///
    /// # Errors
    /// Database errors.
    pub fn store(&self) -> Result<Store> {
        Ok(Store::open(&self.db)?)
    }

    /// Run `f` on the core's own store connection.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn with_store<R>(&self, f: impl FnOnce(&Store) -> R) -> R {
        f(&lock(&self.agent).store)
    }

    fn web_settings(&self) -> WebSettings {
        let a = lock(&self.agent);
        WebSettings::from_json(a.store.get_setting(WEB_SETTINGS).ok().flatten().as_deref())
    }

    fn activate(&self, b: &ss_sigdb::Bundle) -> Result<()> {
        let e = Engine::from_bundle(b, Limits::default())
            .map_err(|e| CoreError::Engine(e.to_string()))?;
        if let Ok(mut g) = self.engine.write() {
            *g = Some(Arc::new(e));
        }
        self.rebuild_shield(Some(&b.body.web));
        Ok(())
    }

    fn rebuild_shield(&self, lists: Option<&ss_sigdb::WebLists>) {
        let lists = match lists {
            Some(l) => l.clone(),
            None => self
                .sigs
                .load_current()
                .map(|b| b.body.web)
                .unwrap_or_default(),
        };
        let shield = Arc::new(Shield::new(&lists, self.web_settings()));
        self.filter.set_shield(shield.clone());
        if let Ok(mut g) = self.shield.write() {
            *g = shield;
        }
    }

    /// Install a signed bundle (verified against the pinned keys, compiled
    /// before it replaces the active one). Returns its version.
    ///
    /// # Errors
    /// Bad signature, older version, rules that do not compile.
    pub fn install_bundle(&self, bytes: &[u8]) -> Result<u64> {
        let _one_at_a_time = lock(&self.update_lock);
        let b = self.sigs.install(bytes, Engine::validate)?;
        self.activate(&b)?;
        Ok(b.version)
    }

    /// Install `bytes` only if newer than the active bundle (first start:
    /// the baseline shipped in the APK). Returns the active version.
    ///
    /// # Errors
    /// As for [`Core::install_bundle`].
    pub fn install_if_newer(&self, bytes: &[u8]) -> Result<Option<u64>> {
        let v = ss_sigdb::peek_version(bytes)?;
        if self.sigs.current_version().is_some_and(|c| c >= v) {
            return Ok(self.sigs.current_version());
        }
        self.install_bundle(bytes).map(Some)
    }

    /// Fetch and install new virus definitions from the definition source
    /// (the account server's signed mirror unless another is configured).
    /// Every file is verified against the pinned release keys; the active
    /// bundle is unchanged on any error. Runs hourly from the app's worker.
    ///
    /// # Errors
    /// No source, network, verification or installation errors (also saved
    /// as `update.last_error`).
    pub fn update_definitions(&self) -> Result<Value> {
        let _one_at_a_time = lock(&self.update_lock);
        let (source, last_seen) = {
            let a = lock(&self.agent);
            let last = a
                .store
                .get_setting("update.manifest_version")
                .ok()
                .flatten()
                .and_then(|v| v.parse::<u64>().ok());
            (ss_account::state::definitions_source(&a.store), last)
        };
        let Some(source) = source else {
            return Err(CoreError::Invalid(
                "no definition source: sign in or set the account server".into(),
            ));
        };
        let now = ss_store::now();
        self.with_store(|s| s.set_setting("update.last_check", &now.to_string()))?;
        // The network fetch runs without holding the agent lock.
        let res = ss_update::update(
            ss_update::source_from(&source).as_ref(),
            &self.sigs,
            last_seen,
            u64::try_from(now).unwrap_or(0),
            Engine::validate,
        );
        match res {
            Ok((outcome, manifest)) => {
                self.with_store(|s| -> Result<()> {
                    s.set_setting("update.manifest_version", &manifest.to_string())?;
                    s.set_setting("update.last_success", &now.to_string())?;
                    s.set_setting("update.last_error", "null")?;
                    Ok(())
                })?;
                Ok(match outcome {
                    ss_update::Outcome::Installed {
                        to,
                        via_delta,
                        downloaded,
                        ..
                    } => {
                        let b = self.sigs.load_current()?;
                        self.activate(&b)?;
                        json!({ "installed": true, "version": to, "delta": via_delta, "bytes": downloaded })
                    }
                    ss_update::Outcome::UpToDate { version } => {
                        json!({ "installed": false, "version": version })
                    }
                })
            }
            Err(e) => {
                let msg = serde_json::to_string(&e.to_string()).unwrap_or_default();
                let _ = self.with_store(|s| s.set_setting("update.last_error", &msg));
                Err(CoreError::Invalid(format!("definition update failed: {e}")))
            }
        }
    }

    /// When definitions were last checked successfully, and the last error.
    fn update_info(&self) -> Value {
        self.with_store(|s| {
            let num = |k: &str| {
                s.get_setting(k)
                    .ok()
                    .flatten()
                    .and_then(|v| v.parse::<i64>().ok())
            };
            let err = s
                .get_setting("update.last_error")
                .ok()
                .flatten()
                .and_then(|v| serde_json::from_str::<Option<String>>(&v).ok().flatten());
            json!({
                "last_check": num("update.last_check"),
                "last_success": num("update.last_success"),
                "last_error": err,
                "published_at": self.sigs.load_current().ok().map(|b| b.published_at),
            })
        })
    }

    fn engine(&self) -> Result<Arc<Engine>> {
        self.engine
            .read()
            .ok()
            .and_then(|g| g.clone())
            .ok_or_else(|| CoreError::Engine("no signatures installed".into()))
    }

    /// Engine and protection status.
    pub fn status(&self) -> Value {
        let e = self.engine.read().ok().and_then(|g| g.clone());
        let info = lock(&self.agent).info();
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "signatures": e.as_ref().map(|e| e.sig_version()),
            "rules": e.as_ref().map(|e| e.counts().0),
            "hashes": e.as_ref().map(|e| e.counts().1),
            "cloud": self.cloud.enabled(),
            "web": self.web_settings(),
            "tier": info.tier,
            "signed_in": info.signed_in,
            "updates": self.update_info(),
        })
    }

    /// Scan a file by path (installed APKs are readable by every app; SAF
    /// documents via `/proc/self/fd/N`). Adds the cloud verdict for files the
    /// local layers pass.
    ///
    /// # Errors
    /// No engine, unreadable file.
    pub fn scan_path(&self, path: &Path, name: &str) -> Result<Value> {
        let engine = self.engine()?;
        let o = engine.scanner().scan_file(path)?;
        Ok(self.with_cloud(name, &o))
    }

    /// Scan bytes (small items: shared text, test files).
    ///
    /// # Errors
    /// No engine.
    pub fn scan_bytes(&self, name: &str, data: &[u8]) -> Result<Value> {
        let engine = self.engine()?;
        let o = engine.scanner().scan_bytes(name, data);
        Ok(self.with_cloud(name, &o))
    }

    fn with_cloud(&self, name: &str, o: &ScanOutcome) -> Value {
        let mut v = outcome_json(name, o);
        if !o.is_threat() {
            let (found, _) = self.cloud.lookup(&[o.sha256_hex()]);
            if let Some((_, level, det)) = found.into_iter().next() {
                if level >= ThreatLevel::Suspicious {
                    v["level"] = json!(level_key(level));
                    v["threat"] = json!(true);
                    v["detection"] = json!(det);
                    v["layer"] = json!("CloudReputation");
                }
            }
        }
        v
    }

    /// Cloud verdicts for many hashes at once (installed-app sweep).
    pub fn cloud_lookup(&self, hashes: &[String]) -> Value {
        let (found, err) = self.cloud.lookup(hashes);
        json!({
            "results": found.iter().map(|(h, l, n)| json!({"sha256": h, "level": level_key(*l), "name": n})).collect::<Vec<_>>(),
            "error": err.map(|e| e.to_string()),
        })
    }

    /// Check a URL or host with the web shield (links in messages, shared
    /// links).
    pub fn check_url(&self, url: &str) -> Value {
        let shield = self.shield.read().map(|s| s.clone()).unwrap_or_default();
        match shield.check(url) {
            Ok(v) => serde_json::to_value(v).unwrap_or(Value::Null),
            Err(e) => json!({ "error": e.to_string() }),
        }
    }

    /// Change web-shield settings (`WebSettings` JSON, merged).
    ///
    /// # Errors
    /// Invalid JSON.
    pub fn set_web_settings(&self, patch: &Value) -> Result<Value> {
        let mut cur = serde_json::to_value(self.web_settings()).unwrap_or_default();
        if let (Some(c), Some(p)) = (cur.as_object_mut(), patch.as_object()) {
            for (k, v) in p {
                c.insert(k.clone(), v.clone());
            }
        }
        let s: WebSettings =
            serde_json::from_value(cur).map_err(|e| CoreError::Invalid(e.to_string()))?;
        lock(&self.agent)
            .store
            .set_setting(WEB_SETTINGS, &serde_json::to_string(&s).unwrap_or_default())?;
        self.rebuild_shield(None);
        Ok(serde_json::to_value(s).unwrap_or_default())
    }

    /// Account action (same protocol as the desktop dashboard).
    pub fn account(&self, action: AccountAction) -> Value {
        let r = lock(&self.agent).act(action);
        self.cloud.configure(lock(&self.agent).cloud_server());
        serde_json::to_value(r).unwrap_or(Value::Null)
    }

    /// Point the account at a server (self-hosted; `https://` only).
    ///
    /// # Errors
    /// Invalid URL or key.
    pub fn set_server(&self, url: &str, license_keys: &[String]) -> Result<()> {
        // Any app on a phone can listen on 127.0.0.1, so the desktop's
        // loopback exception (local development server) does not apply here
        // (audit C-07); debug builds with the dev trust store keep it.
        if !cfg!(feature = "dev-trust-store") && !url.trim().starts_with("https://") {
            return Err(CoreError::Invalid(
                "the account server must use https://".into(),
            ));
        }
        let a = lock(&self.agent);
        ss_account::state::set_server(&a.store, url, license_keys)?;
        self.cloud.configure(a.cloud_server());
        Ok(())
    }

    /// Periodic work (license refresh when due). Returns the refresh outcome
    /// when one ran.
    pub fn tick(&self) -> Option<Value> {
        let r = lock(&self.agent).tick()?;
        self.cloud.configure(lock(&self.agent).cloud_server());
        Some(match r {
            Ok(c) => json!({ "ok": true, "status": c.st, "until": c.until }),
            Err(e) => json!({ "ok": false, "error": e.to_string() }),
        })
    }

    /// Effective tier key (`free`, `trial`, `premium`).
    pub fn tier(&self) -> String {
        lock(&self.agent).info().tier
    }

    /// Verified anti-theft commands waiting for this phone.
    ///
    /// # Errors
    /// Not signed in, network.
    pub fn antitheft_poll(&self) -> Result<Value> {
        let a = lock(&self.agent);
        let cmds = ss_account::antitheft::poll(&a.store, ss_store::now())?;
        Ok(serde_json::to_value(cmds).unwrap_or_default())
    }

    /// Report a command's outcome (a location is encrypted with the sync key).
    ///
    /// # Errors
    /// Not signed in, network.
    pub fn antitheft_report(&self, id: i64, status: &str, location: Option<&Value>) -> Result<()> {
        let a = lock(&self.agent);
        Ok(ss_account::antitheft::report(
            &a.store, id, status, location,
        )?)
    }

    /// VPN locations (Free: the automatic one is available).
    pub fn vpn_gateways(&self) -> Value {
        let a = lock(&self.agent);
        let settings = ss_vpn::settings::VpnSettings::from_json(
            a.store
                .get_setting(ss_vpn::settings::SETTINGS_KEY)
                .ok()
                .flatten()
                .as_deref(),
        );
        drop(a);
        let premium = self.tier() != "free";
        let dir = settings.directory();
        let auto = ss_vpn::settings::auto_gateway(&dir, premium).map(|g| g.id.clone());
        json!(dir
            .iter()
            .map(|g| {
                let loc = g.location.as_deref().and_then(ss_vpn::locations::by_id);
                json!({
                    "id": g.id, "name": g.name, "country": g.country,
                    "city": if g.city.is_empty() { loc.map_or("", |l| l.city) } else { g.city.as_str() },
                    "premium": g.premium, "demo": g.demo,
                    "available": (premium || auto.as_deref() == Some(g.id.as_str()))
                        && (!settings.china_mode || g.stealth.is_some()),
                    "auto": auto.as_deref() == Some(g.id.as_str()),
                    "stealth": g.stealth.is_some(),
                    "mainland_cn": loc.is_some_and(|l| l.mainland_cn),
                })
            })
            .collect::<Vec<_>>())
    }

    /// Whether China mode is on.
    pub fn vpn_china_mode(&self) -> bool {
        let a = lock(&self.agent);
        ss_vpn::settings::VpnSettings::from_json(
            a.store
                .get_setting(ss_vpn::settings::SETTINGS_KEY)
                .ok()
                .flatten()
                .as_deref(),
        )
        .china_mode
    }

    /// Switch China mode (applies on the next connection).
    ///
    /// # Errors
    /// Database.
    pub fn vpn_set_china_mode(&self, on: bool) -> Result<()> {
        let a = lock(&self.agent);
        let mut s = ss_vpn::settings::VpnSettings::from_json(
            a.store
                .get_setting(ss_vpn::settings::SETTINGS_KEY)
                .ok()
                .flatten()
                .as_deref(),
        );
        s.china_mode = on;
        a.store
            .set_setting(ss_vpn::settings::SETTINGS_KEY, &s.to_json())?;
        Ok(())
    }

    /// Set the host of the demo gateways (self-hosted test gateways).
    ///
    /// # Errors
    /// Database.
    pub fn vpn_set_demo_host(&self, host: &str) -> Result<()> {
        let a = lock(&self.agent);
        let mut s = ss_vpn::settings::VpnSettings::from_json(
            a.store
                .get_setting(ss_vpn::settings::SETTINGS_KEY)
                .ok()
                .flatten()
                .as_deref(),
        );
        host.trim().clone_into(&mut s.demo_host);
        a.store
            .set_setting(ss_vpn::settings::SETTINGS_KEY, &s.to_json())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle(key: &ed25519_dalek::SigningKey, version: u64, now: u64) -> Vec<u8> {
        let body = ss_sigdb::BundleBody {
            yara_rules: format!(
                "rule r{version} {{ strings: $a = \"marker-{version}\" condition: $a }}"
            ),
            hashes: Vec::new(),
            web: ss_sigdb::WebLists::default(),
            breaches: ss_sigdb::BreachData::default(),
        };
        ss_sigdb::encode(&body, version, now, key).unwrap()
    }

    fn set_source(c: &Core, s: &str) {
        c.with_store(|st| st.set_setting("update.source", &serde_json::to_string(s).unwrap()))
            .unwrap();
    }

    #[test]
    fn untrusted_definitions_are_refused_and_reported() {
        let d = tempfile::tempdir().unwrap();
        let c = Core::open(&d.path().join("core"), &[], Kdf::insecure_for_tests()).unwrap();
        if ss_account::state::definitions_source(&c.store().unwrap()).is_none() {
            assert!(c
                .update_definitions()
                .unwrap_err()
                .to_string()
                .contains("no definition source"));
        }
        // A repository signed by a key that is not pinned.
        let key = ss_sigdb::generate_key().unwrap();
        let now = u64::try_from(ss_store::now()).unwrap();
        let repo = d.path().join("repo");
        ss_update::publish(&repo, &bundle(&key, 5, now), &key, now, 86_400, 1).unwrap();
        set_source(&c, repo.to_str().unwrap());
        assert!(c.update_definitions().is_err());
        let st = c.status();
        assert!(st["signatures"].is_null(), "nothing installed");
        assert!(st["updates"]["last_error"].as_str().is_some());
        assert!(st["updates"]["last_check"].as_i64().is_some());
        assert!(st["updates"]["last_success"].is_null());
    }

    #[cfg(feature = "dev-trust-store")]
    #[test]
    fn definitions_update_from_the_mirror_and_activate() {
        let d = tempfile::tempdir().unwrap();
        let key = ss_sigdb::generate_key().unwrap();
        let pk = hex::encode(key.verifying_key().as_bytes());
        let c = Core::open(&d.path().join("core"), &[pk], Kdf::insecure_for_tests()).unwrap();
        let now = u64::try_from(ss_store::now()).unwrap();
        let repo = d.path().join("repo");
        ss_update::publish(&repo, &bundle(&key, 1, now), &key, now, 86_400, 1).unwrap();
        set_source(&c, repo.to_str().unwrap());
        assert_eq!(c.update_definitions().unwrap()["version"], 1);
        assert_eq!(c.status()["signatures"], 1);
        assert_eq!(c.update_definitions().unwrap()["installed"], false);
        ss_update::publish(&repo, &bundle(&key, 2, now), &key, now, 86_400, 1).unwrap();
        let r = c.update_definitions().unwrap();
        assert_eq!(
            (r["installed"].clone(), r["version"].clone()),
            (json!(true), json!(2))
        );
        assert_eq!(c.status()["signatures"], 2, "the new rules are active");
        assert!(c.status()["updates"]["last_success"].as_i64().is_some());
    }
}
