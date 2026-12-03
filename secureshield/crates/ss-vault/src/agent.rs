//! Vault agent: keeps one user's vault unlocked in memory for a limited
//! time and serves the user's own clients (dashboard, `ssctl vault`, the
//! browser extension through `ss-webhost`).
//!
//! - Endpoint: [`Endpoint::vault_for_current_user`], owner-only
//!   ([`Audience::Owner`]): a pipe whose DACL lists only the user's SID, or
//!   a 0600 socket. Clients verify the pipe owner before sending anything.
//! - One JSON request per connection, newline-terminated, capped at
//!   [`MAX_REQUEST`]; answers are capped at [`MAX_RESPONSE`].
//! - Auto-lock after [`Config::auto_lock`] without use (default 15 min);
//!   locking drops the data key and all decrypted entries.
//! - Failed unlocks are throttled (after 3 failures, 2^n seconds up to 5
//!   minutes) on top of the Argon2id cost.
//! - Browser requests use [`Request::Find`] / [`Request::Fill`], which only
//!   release a login whose saved address matches the page.
//! - Tier: creating and changing entries needs Premium (or the trial);
//!   reading, copying, autofill, deleting and exporting always work, so
//!   data is never held hostage.

use crate::audit::{self, LocalList, RangeApi};
use crate::model::{Entry, Summary};
use crate::strength::{self, GenOptions};
use crate::vault::{Locked, Unlocked};
use crate::{Error, KdfParams};
use data_encoding::BASE64;
use serde::{Deserialize, Serialize};
use ss_platform::ipc::{self, Audience, Endpoint};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// Largest request (an import file as base64).
pub const MAX_REQUEST: u64 = 48 * 1024 * 1024;
/// Largest response (an export).
pub const MAX_RESPONSE: u64 = 48 * 1024 * 1024;
/// Default idle time before the vault locks.
pub const DEFAULT_AUTO_LOCK: Duration = Duration::from_secs(15 * 60);

/// Requests (`{"op": "...", ...}`).
#[derive(Debug, Clone, Serialize, Deserialize, Zeroize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// State (works locked).
    Status,
    /// Create a new vault.
    Create {
        /// Master password.
        master: String,
    },
    /// Unlock.
    Unlock {
        /// Master password.
        master: String,
    },
    /// Lock now.
    Lock,
    /// Summaries (optionally filtered by a search term).
    List {
        /// Case-insensitive search in title, user name, URLs, folder.
        #[serde(default)]
        query: String,
    },
    /// One entry with secrets.
    Get {
        /// Id or unique prefix.
        id: String,
    },
    /// Autofill candidates for a page.
    Find {
        /// Page address.
        url: String,
    },
    /// Credentials of one login for a page (refused if it does not match).
    Fill {
        /// Entry id.
        id: String,
        /// Page address.
        url: String,
    },
    /// Add an entry.
    Add {
        /// The entry (id ignored).
        entry: Entry,
    },
    /// Replace an entry.
    Update {
        /// The entry.
        entry: Entry,
    },
    /// Delete an entry.
    Delete {
        /// Id.
        id: String,
    },
    /// Current TOTP code of an entry.
    Totp {
        /// Id.
        id: String,
    },
    /// Generate a password (works locked).
    Generate {
        /// Length.
        #[serde(default = "default_len")]
        length: usize,
        /// Leave out symbols.
        #[serde(default)]
        no_symbols: bool,
        /// Passphrase of this many words instead.
        #[serde(default)]
        words: usize,
    },
    /// Strength of a password (works locked).
    Strength {
        /// Password.
        password: String,
    },
    /// Password health report.
    Audit {
        /// Also query the k-anonymity range API.
        #[serde(default)]
        online: bool,
    },
    /// Import an export file (format detected).
    Import {
        /// File content, base64.
        data_b64: String,
    },
    /// Export all entries as plaintext.
    Export {
        /// `csv` or `json`.
        format: String,
    },
    /// Change the master password.
    ChangeMaster {
        /// Current password.
        old: String,
        /// New password.
        new: String,
    },
    /// Set the auto-lock time.
    SetAutoLock {
        /// Seconds (60–86 400).
        secs: u64,
    },
    /// Ask the dashboard to come to the front (from the extension when the
    /// vault is locked).
    Show,
}

fn default_len() -> usize {
    20
}

use zeroize::Zeroize;

/// Response: `{"ok":true,"data":…}` or `{"ok":false,"error":"…","code":"…"}`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Response {
    /// Success.
    pub ok: bool,
    /// Error text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Machine-readable error (`locked`, `no_vault`, `wrong_password`,
    /// `premium`, `throttled`, `not_found`, `mismatch`, `invalid`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Payload.
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub data: serde_json::Value,
}

impl Response {
    fn ok(data: impl Serialize) -> Self {
        Self {
            ok: true,
            error: None,
            code: None,
            data: serde_json::to_value(data).unwrap_or_default(),
        }
    }
    fn err(code: &str, msg: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(msg.into()),
            code: Some(code.into()),
            data: serde_json::Value::Null,
        }
    }
}

impl Drop for Response {
    fn drop(&mut self) {
        wipe_value(&mut self.data);
    }
}

/// Overwrite every string in a JSON value (responses carry passwords).
fn wipe_value(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::String(s) => s.zeroize(),
        serde_json::Value::Array(a) => a.iter_mut().for_each(wipe_value),
        serde_json::Value::Object(o) => o.values_mut().for_each(wipe_value),
        _ => {}
    }
}

impl From<Error> for Response {
    fn from(e: Error) -> Self {
        let code = match &e {
            Error::WrongPassword => "wrong_password",
            Error::NotFound => "no_vault",
            Error::NoEntry => "not_found",
            Error::Network(_) => "network",
            _ => "invalid",
        };
        Self::err(code, e.to_string())
    }
}

/// Status payload.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    /// A vault file exists.
    pub exists: bool,
    /// Unlocked now.
    pub unlocked: bool,
    /// Number of entries.
    pub entries: usize,
    /// Vault file.
    pub path: String,
    /// Auto-lock setting (seconds).
    pub auto_lock_secs: u64,
    /// Seconds until auto-lock (0 when locked).
    pub locks_in_secs: u64,
    /// Premium features available.
    pub premium: bool,
}

/// Agent configuration.
#[derive(Debug, Clone)]
pub struct Config {
    /// Vault file.
    pub path: PathBuf,
    /// Idle time before locking.
    pub auto_lock: Duration,
    /// KDF parameters for new vaults / master changes.
    pub kdf: KdfParams,
    /// Offline breach hash list (`HASH[:count]` lines), if present.
    pub pwned_list: Option<PathBuf>,
    /// The service's user endpoint (offline exposure check against the
    /// signature bundle's list).
    pub service: Option<Endpoint>,
    /// Range API base URL.
    pub range_api: String,
    /// Allow cheap KDF parameters (tests only).
    pub allow_weak_kdf: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            path: crate::vault::default_path(),
            auto_lock: DEFAULT_AUTO_LOCK,
            kdf: KdfParams::default(),
            pwned_list: None,
            service: None,
            range_api: audit::RANGE_API.into(),
            allow_weak_kdf: false,
        }
    }
}

struct State {
    vault: Option<Unlocked>,
    last_use: Instant,
    auto_lock: Duration,
    failures: u32,
    retry_at: Option<Instant>,
}

/// The agent. Cheap to clone; all clones share one state.
#[derive(Clone)]
pub struct Agent {
    cfg: Arc<Config>,
    state: Arc<Mutex<State>>,
    premium: Arc<AtomicBool>,
    show: Arc<AtomicBool>,
}

impl std::fmt::Debug for Agent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Agent")
            .field("path", &self.cfg.path)
            .finish_non_exhaustive()
    }
}

fn contains_ci(hay: &str, needle: &str) -> bool {
    hay.to_lowercase().contains(needle)
}

impl Agent {
    /// New agent (locked).
    #[must_use]
    pub fn new(cfg: Config) -> Self {
        let auto_lock = cfg.auto_lock;
        Self {
            cfg: Arc::new(cfg),
            state: Arc::new(Mutex::new(State {
                vault: None,
                last_use: Instant::now(),
                auto_lock,
                failures: 0,
                retry_at: None,
            })),
            premium: Arc::new(AtomicBool::new(false)),
            show: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Update the tier (from the service status).
    pub fn set_premium(&self, on: bool) {
        self.premium.store(on, Ordering::Relaxed);
    }

    /// Whether a client asked the dashboard to come to the front (clears it).
    pub fn take_show_request(&self) -> bool {
        self.show.swap(false, Ordering::Relaxed)
    }

    fn lock_state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Lock if idle for longer than the auto-lock time. Returns whether it
    /// locked now.
    pub fn tick(&self) -> bool {
        let mut st = self.lock_state();
        if st.vault.is_some() && st.last_use.elapsed() >= st.auto_lock {
            st.vault = None;
            return true;
        }
        false
    }

    /// Lock now (screen lock, sleep, user action).
    pub fn lock(&self) {
        self.lock_state().vault = None;
    }

    /// Current status.
    #[must_use]
    pub fn status(&self) -> Status {
        let st = self.lock_state();
        self.status_of(&st)
    }

    fn status_of(&self, st: &State) -> Status {
        let entries = match &st.vault {
            Some(v) => v.entries().len(),
            None => Locked::open(&self.cfg.path).map_or(0, |l| l.len()),
        };
        Status {
            exists: self.cfg.path.exists(),
            unlocked: st.vault.is_some(),
            entries,
            path: self.cfg.path.display().to_string(),
            auto_lock_secs: st.auto_lock.as_secs(),
            locks_in_secs: if st.vault.is_some() {
                st.auto_lock.saturating_sub(st.last_use.elapsed()).as_secs()
            } else {
                0
            },
            premium: self.premium.load(Ordering::Relaxed),
        }
    }

    /// Handle one request.
    #[must_use]
    #[allow(clippy::too_many_lines)]
    pub fn handle(&self, req: Request) -> Response {
        let mut st = self.lock_state();
        // Auto-lock first, so a request after the deadline never sees data.
        if st.vault.is_some() && st.last_use.elapsed() >= st.auto_lock {
            st.vault = None;
        }
        let premium = self.premium.load(Ordering::Relaxed);
        match req {
            Request::Status => Response::ok(self.status_of(&st)),
            Request::Show => {
                self.show.store(true, Ordering::Relaxed);
                Response::ok(())
            }
            Request::Generate {
                length,
                no_symbols,
                words,
            } => {
                let pw = Zeroizing::new(if words > 0 {
                    strength::passphrase(words)
                } else {
                    strength::generate(GenOptions {
                        length,
                        symbols: !no_symbols,
                        ..GenOptions::default()
                    })
                });
                Response::ok(
                    serde_json::json!({ "password": *pw, "strength": strength::estimate(&pw, &[]) }),
                )
            }
            Request::Strength { password } => {
                let r = Response::ok(strength::estimate(&password, &[]));
                drop(Zeroizing::new(password));
                r
            }
            Request::Create { master } => {
                let master = Zeroizing::new(master);
                if !premium {
                    return Response::err("premium", "the password manager is a Premium feature");
                }
                match Locked::create(&self.cfg.path, &master, self.cfg.kdf) {
                    Ok(v) => {
                        st.vault = Some(v);
                        st.last_use = Instant::now();
                        Response::ok(self.status_of(&st))
                    }
                    Err(e) => e.into(),
                }
            }
            Request::Unlock { master } => {
                let master = Zeroizing::new(master);
                if let Some(t) = st.retry_at {
                    if Instant::now() < t {
                        let s = t.saturating_duration_since(Instant::now()).as_secs() + 1;
                        return Response::err(
                            "throttled",
                            format!("too many wrong passwords; try again in {s} s"),
                        );
                    }
                }
                if st.vault.is_some() {
                    st.last_use = Instant::now();
                    return Response::ok(self.status_of(&st));
                }
                let locked = match Locked::open(&self.cfg.path) {
                    Ok(l) => l,
                    Err(e) => return e.into(),
                };
                let r = if self.cfg.allow_weak_kdf {
                    locked.unlock_allow_weak_kdf(&master)
                } else {
                    locked.unlock(&master)
                };
                match r {
                    Ok(v) => {
                        st.vault = Some(v);
                        st.failures = 0;
                        st.retry_at = None;
                        st.last_use = Instant::now();
                        Response::ok(self.status_of(&st))
                    }
                    Err(e) => {
                        if matches!(e, Error::WrongPassword) {
                            st.failures += 1;
                            if st.failures >= 3 {
                                let secs = 2u64.saturating_pow(st.failures - 2).min(300);
                                st.retry_at = Some(Instant::now() + Duration::from_secs(secs));
                            }
                        }
                        e.into()
                    }
                }
            }
            Request::Lock => {
                st.vault = None;
                Response::ok(self.status_of(&st))
            }
            Request::SetAutoLock { secs } => {
                st.auto_lock = Duration::from_secs(secs.clamp(60, 86_400));
                Response::ok(self.status_of(&st))
            }
            other => {
                let Some(v) = st.vault.as_mut() else {
                    let code = if self.cfg.path.exists() {
                        "locked"
                    } else {
                        "no_vault"
                    };
                    return Response::err(
                        code,
                        if code == "locked" {
                            "the vault is locked"
                        } else {
                            "no vault yet"
                        },
                    );
                };
                let r = Self::unlocked_op(v, other, premium, &self.cfg);
                st.last_use = Instant::now();
                r
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn unlocked_op(v: &mut Unlocked, req: Request, premium: bool, cfg: &Config) -> Response {
        let need_premium = || {
            Response::err("premium", "adding and editing entries needs Premium; your entries stay readable and exportable")
        };
        match req {
            Request::List { query } => {
                let q = query.trim().to_lowercase();
                let items: Vec<Summary> = v
                    .list()
                    .into_iter()
                    .filter(|s| {
                        q.is_empty()
                            || contains_ci(&s.title, &q)
                            || contains_ci(&s.username, &q)
                            || contains_ci(&s.folder, &q)
                            || s.urls.iter().any(|u| contains_ci(u, &q))
                    })
                    .collect();
                Response::ok(items)
            }
            Request::Get { id } => match v.get(&id) {
                Some(e) => Response::ok(e),
                None => Error::NoEntry.into(),
            },
            Request::Find { url } => Response::ok(v.find_for_url(&url)),
            Request::Fill { id, url } => match v.get(&id) {
                Some(e) if e.matches(&url) => {
                    let totp = crate::totp::Totp::parse(&e.totp).ok().map(|t| t.now().0);
                    Response::ok(serde_json::json!({
                        "username": e.username, "password": e.password, "totp": totp
                    }))
                }
                Some(_) => Response::err("mismatch", "this login is not saved for this site"),
                None => Error::NoEntry.into(),
            },
            Request::Totp { id } => match v.get(&id).map(|e| crate::totp::Totp::parse(&e.totp)) {
                Some(Ok(t)) => {
                    let (code, left) = t.now();
                    Response::ok(serde_json::json!({ "code": code, "remaining": left }))
                }
                Some(Err(e)) => e.into(),
                None => Error::NoEntry.into(),
            },
            Request::Add { entry } => {
                if !premium {
                    return need_premium();
                }
                match v.add(entry).and_then(|id| v.save().map(|()| id)) {
                    Ok(id) => Response::ok(serde_json::json!({ "id": id })),
                    Err(e) => e.into(),
                }
            }
            Request::Update { entry } => {
                if !premium {
                    return need_premium();
                }
                match v.update(entry).and_then(|()| v.save()) {
                    Ok(()) => Response::ok(()),
                    Err(e) => e.into(),
                }
            }
            Request::Delete { id } => {
                let full = v.get(&id).map(|e| e.id.clone());
                match full
                    .ok_or(Error::NoEntry)
                    .and_then(|id| v.delete(&id))
                    .and_then(|()| v.save())
                {
                    Ok(()) => Response::ok(()),
                    Err(e) => e.into(),
                }
            }
            Request::Audit { online } => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
                let report = if online {
                    let mut api = RangeApi::new(&cfg.range_api);
                    audit::audit(v.entries(), Some(&mut api), now)
                } else if let Some(mut list) = cfg
                    .pwned_list
                    .as_ref()
                    .and_then(|p| std::fs::read_to_string(p).ok())
                    .map(|t| LocalList::parse(&t))
                {
                    audit::audit(v.entries(), Some(&mut list), now)
                } else if let Some(ep) = &cfg.service {
                    let mut src = audit::ServiceRange::new(ep.clone());
                    audit::audit(v.entries(), Some(&mut src), now)
                } else {
                    audit::audit(v.entries(), None, now)
                };
                Response::ok(report)
            }
            Request::Import { data_b64 } => {
                if !premium {
                    return need_premium();
                }
                let data = match BASE64.decode(data_b64.as_bytes()) {
                    Ok(d) => Zeroizing::new(d),
                    Err(_) => return Response::err("invalid", "bad base64"),
                };
                drop(Zeroizing::new(data_b64));
                match crate::import::parse(&data) {
                    Ok(imp) => {
                        let (format, skipped) = (imp.format, imp.skipped);
                        match crate::import::merge(v, imp.entries)
                            .and_then(|r| v.save().map(|()| r))
                        {
                            Ok((added, dup)) => Response::ok(serde_json::json!({
                                "format": format, "added": added, "duplicates": dup, "skipped": skipped
                            })),
                            Err(e) => e.into(),
                        }
                    }
                    Err(e) => e.into(),
                }
            }
            Request::Export { format } => {
                let out = match format.as_str() {
                    "csv" => crate::export::csv(v.entries()),
                    "json" => crate::export::json(v.entries()),
                    _ => return Response::err("invalid", "format must be csv or json"),
                };
                match out {
                    Ok(bytes) => {
                        Response::ok(serde_json::json!({ "data_b64": BASE64.encode(&bytes) }))
                    }
                    Err(e) => e.into(),
                }
            }
            Request::ChangeMaster { old, new } => {
                let (old, new) = (Zeroizing::new(old), Zeroizing::new(new));
                // Re-verify the current password against the file.
                let check = Locked::open(v.path()).and_then(|l| {
                    if cfg.allow_weak_kdf {
                        l.unlock_allow_weak_kdf(&old)
                    } else {
                        l.unlock(&old)
                    }
                });
                match check {
                    Ok(_) => match v.change_master(&new, cfg.kdf) {
                        Ok(()) => Response::ok(()),
                        Err(e) => e.into(),
                    },
                    Err(e) => e.into(),
                }
            }
            _ => Response::err("invalid", "unsupported request"),
        }
    }

    /// Serve the agent endpoint until the process exits; also runs the
    /// auto-lock timer. Returns once listening (threads run in the
    /// background).
    ///
    /// # Errors
    /// The endpoint cannot be bound (another agent of this user runs, or a
    /// squatter holds the name).
    pub fn serve(&self, ep: &Endpoint) -> std::io::Result<()> {
        let mut srv = ipc::Server::bind_for(ep, Audience::Owner)?;
        let ticker = self.clone();
        std::thread::Builder::new()
            .name("vault-autolock".into())
            .spawn(move || loop {
                std::thread::sleep(Duration::from_secs(1));
                ticker.tick();
            })?;
        let me = self.clone();
        std::thread::Builder::new()
            .name("vault-agent".into())
            .spawn(move || loop {
                let Ok(mut s) = srv.accept() else {
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                };
                let _deadline = ipc::IoDeadline::new(Duration::from_secs(10));
                #[cfg(unix)]
                {
                    let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
                    let _ = s.set_write_timeout(Some(Duration::from_secs(10)));
                }
                let resp = match read_line(&mut s, MAX_REQUEST) {
                    Ok(line) => match serde_json::from_slice::<Request>(&line) {
                        Ok(req) => me.handle(req),
                        Err(_) => Response::err("invalid", "bad request"),
                    },
                    Err(_) => continue,
                };
                let _ = write_json(&mut s, &resp);
            })?;
        Ok(())
    }
}

fn read_line(r: impl Read, max: u64) -> std::io::Result<Zeroizing<Vec<u8>>> {
    let mut buf = Zeroizing::new(Vec::new());
    BufReader::new(r.take(max + 1)).read_until(b'\n', &mut buf)?;
    if buf.len() as u64 > max {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "message too large",
        ));
    }
    Ok(buf)
}

fn write_json<T: Serialize>(mut w: impl Write, v: &T) -> std::io::Result<()> {
    let mut s = Zeroizing::new(
        serde_json::to_vec(v)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?,
    );
    s.push(b'\n');
    w.write_all(&s)?;
    w.flush()
}

/// Send one request to the agent at `ep`.
///
/// # Errors
/// Agent not running, pipe owned by another account, protocol errors.
pub fn call(ep: &Endpoint, req: &Request) -> std::io::Result<Response> {
    let mut s = ipc::connect(ep)?;
    #[cfg(unix)]
    s.set_read_timeout(Some(Duration::from_secs(60)))?;
    write_json(&mut s, req)?;
    let line = read_line(&mut s, MAX_RESPONSE)?;
    serde_json::from_slice(&line)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
#[allow(clippy::many_single_char_names)]
mod tests {
    use super::*;

    const PW: &str = "correct horse battery staple 42";

    fn agent(dir: &std::path::Path) -> Agent {
        Agent::new(Config {
            path: dir.join("v.ssv"),
            kdf: KdfParams::insecure_for_tests(),
            allow_weak_kdf: true,
            ..Config::default()
        })
    }

    fn data(r: &Response) -> &serde_json::Value {
        assert!(r.ok, "{:?}", r.error);
        &r.data
    }

    #[test]
    fn lifecycle_tier_and_fill_rules() {
        let d = tempfile::tempdir().unwrap();
        let a = agent(d.path());
        assert_eq!(
            a.handle(Request::List {
                query: String::new()
            })
            .code
            .as_deref(),
            Some("no_vault")
        );
        assert_eq!(
            a.handle(Request::Create { master: PW.into() })
                .code
                .as_deref(),
            Some("premium")
        );
        a.set_premium(true);
        data(&a.handle(Request::Create { master: PW.into() }));
        let r = a.handle(Request::Add {
            entry: Entry::login("Ex", "me", "pw-1-Secret!", "https://example.com"),
        });
        let id = data(&r)["id"].as_str().unwrap().to_owned();
        let found = a.handle(Request::Find {
            url: "https://www.example.com/login".into(),
        });
        assert_eq!(data(&found).as_array().unwrap().len(), 1);
        assert!(
            !found.data.to_string().contains("pw-1"),
            "find never returns secrets"
        );
        let f = a.handle(Request::Fill {
            id: id.clone(),
            url: "https://example.com/".into(),
        });
        assert_eq!(data(&f)["password"], "pw-1-Secret!");
        let evil = a.handle(Request::Fill {
            id: id.clone(),
            url: "https://example.com.evil.test/".into(),
        });
        assert_eq!(evil.code.as_deref(), Some("mismatch"));
        // Free tier: read, delete and export still work; adding does not.
        a.set_premium(false);
        assert_eq!(
            a.handle(Request::Add {
                entry: Entry::note("n", "b")
            })
            .code
            .as_deref(),
            Some("premium")
        );
        let ex = a.handle(Request::Export {
            format: "csv".into(),
        });
        let csv = BASE64
            .decode(data(&ex)["data_b64"].as_str().unwrap().as_bytes())
            .unwrap();
        assert!(String::from_utf8(csv).unwrap().contains("pw-1-Secret!"));
        let _ = a.handle(Request::Lock);
        assert_eq!(
            a.handle(Request::Get { id: id.clone() }).code.as_deref(),
            Some("locked")
        );
        assert!(!a.status().unlocked);
        data(&a.handle(Request::Unlock { master: PW.into() }));
        data(&a.handle(Request::Delete { id: id[..8].into() }));
        assert_eq!(a.status().entries, 0);
    }

    #[test]
    fn auto_lock_and_throttling() {
        let d = tempfile::tempdir().unwrap();
        let a = agent(d.path());
        a.set_premium(true);
        data(&a.handle(Request::Create { master: PW.into() }));
        a.lock_state().auto_lock = Duration::from_millis(30);
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(
            a.handle(Request::List {
                query: String::new()
            })
            .code
            .as_deref(),
            Some("locked")
        );
        for _ in 0..3 {
            assert_eq!(
                a.handle(Request::Unlock {
                    master: "nope nope nope".into()
                })
                .code
                .as_deref(),
                Some("wrong_password")
            );
        }
        assert_eq!(
            a.handle(Request::Unlock { master: PW.into() })
                .code
                .as_deref(),
            Some("throttled")
        );
        a.lock_state().retry_at = None;
        data(&a.handle(Request::Unlock { master: PW.into() }));
        let s = a.status();
        assert!(s.unlocked);
        assert!(a.tick() || !a.status().unlocked || s.locks_in_secs == 0);
    }

    #[test]
    fn import_audit_totp_change_master_over_the_socket() {
        let d = tempfile::tempdir().unwrap();
        let a = agent(d.path());
        a.set_premium(true);
        #[cfg(unix)]
        let ep = Endpoint(d.path().join("agent.sock"));
        #[cfg(windows)]
        let ep = Endpoint(PathBuf::from(format!(
            r"\\.\pipe\SecureShield.VaultTest.{}",
            std::process::id()
        )));
        a.serve(&ep).unwrap();
        let c = |r: Request| call(&ep, &r).unwrap();
        data(&c(Request::Create { master: PW.into() }));
        let csv = "name,url,username,password\nA,https://a.test,u,password1\nB,https://b.test,u,password1\n";
        let r = c(Request::Import {
            data_b64: BASE64.encode(csv.as_bytes()),
        });
        assert_eq!(data(&r)["added"], 2);
        let mut e = Entry::login("T", "u", "Zq8!vN3#pW6@", "https://t.test");
        e.totp = "JBSWY3DPEHPK3PXP".into();
        let id = data(&c(Request::Add { entry: e }))["id"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(
            data(&c(Request::Totp { id }))["code"]
                .as_str()
                .unwrap()
                .len(),
            6
        );
        let rep = c(Request::Audit { online: false });
        assert_eq!(data(&rep)["reused"].as_array().unwrap().len(), 1);
        assert_eq!(data(&rep)["weak"].as_array().unwrap().len(), 2);
        assert_eq!(
            c(Request::ChangeMaster {
                old: "wrong one!!".into(),
                new: "another long phrase 99".into()
            })
            .code
            .as_deref(),
            Some("wrong_password")
        );
        data(&c(Request::ChangeMaster {
            old: PW.into(),
            new: "another long phrase 99 x".into(),
        }));
        let _ = c(Request::Lock);
        data(&c(Request::Unlock {
            master: "another long phrase 99 x".into(),
        }));
        assert_eq!(
            data(&c(Request::List {
                query: "b.test".into()
            }))
            .as_array()
            .unwrap()
            .len(),
            1
        );
        let g = c(Request::Generate {
            length: 24,
            no_symbols: true,
            words: 0,
        });
        assert_eq!(data(&g)["password"].as_str().unwrap().len(), 24);
        assert!(c(Request::Show).ok);
        assert!(a.take_show_request());
    }
}
