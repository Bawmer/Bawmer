//! # ss-account — client side of the account backend (master spec §3.10)
//!
//! * [`derive_keys`]: the password never leaves the device. Argon2id over
//!   the password (salted with the e-mail address) gives a master key; the
//!   server only receives `auth_key = HMAC(master, "auth")`, and
//!   `sync_key = HMAC(master, "sync")` encrypts synced documents.
//! * [`verify_token`]: license tokens are Ed25519-signed by the server and
//!   checked against keys pinned in this crate ([`PINNED_LICENSE_KEYS`]) or
//!   configured by the administrator for a self-hosted server.
//! * [`seal`] / [`open`]: AES-256-GCM for sync documents, bound to the kind.
//! * [`Client`]: blocking HTTP client for `ss-api`.
//! * [`state`]: account state in the store (session token and sync key
//!   wrapped with DPAPI on Windows) and [`state::refresh_license`].

pub mod agent;
pub mod antitheft;
pub mod state;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use ss_core::entitlement::{License, LicenseStatus};
use zeroize::Zeroizing;

/// Production license public keys (hex). The signing seed is kept offline
/// with the release keys.
pub const PINNED_LICENSE_KEYS: &[&str] =
    &["6f035a837c67c3b52704cbd23c4d2d712e7a66565c35c367a78fd6972f564de9"];

/// Account server baked in at build time (`SS_ACCOUNT_SERVER`), if any.
pub const DEFAULT_SERVER: Option<&str> = option_env!("SS_ACCOUNT_SERVER");

/// Errors.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The server answered with an error.
    #[error("{message}")]
    Api {
        /// HTTP status.
        status: u16,
        /// Stable code (`invalid_credentials`, `totp_required`, `device_limit`, …).
        code: String,
        /// Message for people.
        message: String,
        /// Whole body (device list for `device_limit`, version for `conflict`).
        body: Box<Value>,
    },
    /// Network failure.
    #[error("cannot reach the account server: {0}")]
    Network(String),
    /// Token, key or ciphertext rejected.
    #[error("{0}")]
    Invalid(String),
    /// Not signed in / not configured.
    #[error("{0}")]
    State(String),
    /// Store.
    #[error(transparent)]
    Store(Box<ss_store::StoreError>),
}

impl From<ss_store::StoreError> for Error {
    fn from(e: ss_store::StoreError) -> Self {
        Self::Store(Box::new(e))
    }
}

impl Error {
    /// The API error code, if any.
    pub fn code(&self) -> Option<&str> {
        match self {
            Self::Api { code, .. } => Some(code),
            _ => None,
        }
    }
}

/// Result alias.
pub type Result<T> = std::result::Result<T, Error>;

/// Argon2id cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kdf {
    /// Memory (KiB).
    pub m_kib: u32,
    /// Passes.
    pub t: u32,
}

impl Default for Kdf {
    fn default() -> Self {
        Self {
            m_kib: 64 * 1024,
            t: 3,
        }
    }
}

impl Kdf {
    /// Cheap parameters for tests only.
    pub const fn insecure_for_tests() -> Self {
        Self { m_kib: 64, t: 1 }
    }
}

/// Keys derived from the password.
pub struct Keys {
    /// Sent to the server (64 hex chars).
    pub auth_key: String,
    /// Encrypts sync documents; never sent.
    pub sync_key: Zeroizing<[u8; 32]>,
}

/// Normalised e-mail (trimmed, lower case).
pub fn normalize_email(email: &str) -> String {
    email.trim().to_lowercase()
}

pub(crate) fn hmac32(key: &[u8], label: &[u8]) -> [u8; 32] {
    let mut m = <Hmac<sha2::Sha256> as Mac>::new_from_slice(key).expect("any key length");
    m.update(label);
    m.finalize().into_bytes().into()
}

/// Derive the auth and sync keys.
///
/// # Errors
/// Invalid KDF parameters.
pub fn derive_keys(email: &str, password: &str, kdf: Kdf) -> Result<Keys> {
    let params = argon2::Params::new(kdf.m_kib, kdf.t, 1, Some(32))
        .map_err(|e| Error::Invalid(e.to_string()))?;
    let a = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let mut master = Zeroizing::new([0u8; 32]);
    let salt = format!("secureshield-account|{}", normalize_email(email));
    a.hash_password_into(password.as_bytes(), salt.as_bytes(), master.as_mut())
        .map_err(|e| Error::Invalid(e.to_string()))?;
    Ok(Keys {
        auth_key: hex::encode(hmac32(master.as_ref(), b"auth")),
        sync_key: Zeroizing::new(hmac32(master.as_ref(), b"sync")),
    })
}

/// Signed license claims (see `ss-api` `license.rs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claims {
    /// Format version.
    pub v: u8,
    /// User id.
    pub uid: i64,
    /// Device id.
    pub dev: i64,
    /// `free`, `trial`, `premium` or `lifetime`.
    pub st: String,
    /// Paid until / trial end.
    pub until: i64,
    /// Trial start.
    pub started: i64,
    /// Issued at.
    pub iat: i64,
    /// Expires at.
    pub exp: i64,
    /// Key id.
    pub kid: String,
}

fn u(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

impl Claims {
    /// The license status the token grants.
    pub fn status(&self) -> LicenseStatus {
        match self.st.as_str() {
            "trial" => LicenseStatus::Trial {
                started_at: u(self.started),
            },
            "premium" => LicenseStatus::Premium {
                paid_until: u(self.until),
            },
            "lifetime" => LicenseStatus::Lifetime,
            _ => LicenseStatus::Free,
        }
    }

    /// The cached license: verified at `min(now, iat)` (a clock running
    /// behind the server never adds grace).
    pub fn license(&self, now: u64) -> License {
        License {
            status: self.status(),
            last_verified_at: now.min(u(self.iat)),
        }
    }
}

/// Parse hex public keys.
///
/// # Errors
/// Malformed key.
pub fn parse_keys<S: AsRef<str>>(hex_keys: &[S]) -> Result<Vec<ed25519_dalek::VerifyingKey>> {
    hex_keys
        .iter()
        .map(|k| {
            let b: [u8; 32] = hex::decode(k.as_ref().trim())
                .ok()
                .and_then(|b| b.try_into().ok())
                .ok_or_else(|| Error::Invalid("license key must be 64 hex characters".into()))?;
            ed25519_dalek::VerifyingKey::from_bytes(&b).map_err(|e| Error::Invalid(e.to_string()))
        })
        .collect()
}

/// Verify a token against `keys` and decode its claims.
///
/// # Errors
/// [`Error::Invalid`] for a malformed token or a bad signature.
pub fn verify_token(token: &str, keys: &[ed25519_dalek::VerifyingKey]) -> Result<Claims> {
    use data_encoding::BASE64URL_NOPAD as B64;
    let bad = || Error::Invalid("license token rejected".into());
    let (body, sig) = token.trim().split_once('.').ok_or_else(bad)?;
    let sig = B64.decode(sig.as_bytes()).map_err(|_| bad())?;
    let sig = ed25519_dalek::Signature::from_slice(&sig).map_err(|_| bad())?;
    if !keys
        .iter()
        .any(|k| k.verify_strict(body.as_bytes(), &sig).is_ok())
    {
        return Err(bad());
    }
    let claims: Claims = serde_json::from_slice(&B64.decode(body.as_bytes()).map_err(|_| bad())?)
        .map_err(|_| bad())?;
    if claims.v != 1 {
        return Err(Error::Invalid("unsupported license token version".into()));
    }
    Ok(claims)
}

fn aad(kind: &str) -> Vec<u8> {
    format!("ss-sync-v1|{kind}").into_bytes()
}

/// Encrypt a sync document: `0x01 || nonce(12) || AES-256-GCM(ct+tag)`.
///
/// # Panics
/// Never (fixed key size; the OS RNG is required).
pub fn seal(key: &[u8; 32], kind: &str, plaintext: &[u8]) -> Vec<u8> {
    let mut nonce = [0u8; 12];
    getrandom::getrandom(&mut nonce).expect("OS random number generator");
    let c = aes_gcm::Aes256Gcm::new_from_slice(key).expect("32-byte key");
    let ct = c
        .encrypt(
            aes_gcm::Nonce::from_slice(&nonce),
            Payload {
                msg: plaintext,
                aad: &aad(kind),
            },
        )
        .expect("AES-GCM");
    let mut out = Vec::with_capacity(13 + ct.len());
    out.push(1);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    out
}

/// Decrypt a sync document.
///
/// # Errors
/// Wrong key (password changed elsewhere), wrong kind or tampering.
///
/// # Panics
/// Never (fixed key size).
pub fn open(key: &[u8; 32], kind: &str, blob: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    if blob.len() < 13 + 16 || blob[0] != 1 {
        return Err(Error::Invalid("sync document format".into()));
    }
    let c = aes_gcm::Aes256Gcm::new_from_slice(key).expect("32-byte key");
    c.decrypt(
        aes_gcm::Nonce::from_slice(&blob[1..13]),
        Payload {
            msg: &blob[13..],
            aad: &aad(kind),
        },
    )
    .map(Zeroizing::new)
    .map_err(|_| {
        Error::Invalid(
            "cannot decrypt the synced data (password changed on another device?)".into(),
        )
    })
}

/// Sign-in options.
#[derive(Debug, Clone, Default)]
pub struct LoginOpts {
    /// Authenticator code.
    pub totp: Option<String>,
    /// This device's id from an earlier sign-in.
    pub device_id: Option<i64>,
    /// Sign this device out to make room.
    pub replace_device: Option<i64>,
}

/// Blocking client for `ss-api`.
#[derive(Clone)]
pub struct Client {
    base: String,
    token: Option<String>,
    agent: ureq::Agent,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("base", &self.base)
            .field("signed_in", &self.token.is_some())
            .finish_non_exhaustive()
    }
}

/// Device name and platform for sign-in.
pub fn this_device() -> (String, &'static str) {
    let name = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .or_else(|| {
            std::fs::read_to_string("/etc/hostname")
                .ok()
                .map(|s| s.trim().to_owned())
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "This PC".into());
    (name, std::env::consts::OS)
}

impl Client {
    /// Client for `base` (`https://…`), optionally with a session token.
    pub fn new(base: &str, token: Option<String>) -> Self {
        Self {
            base: base.trim_end_matches('/').to_owned(),
            token,
            agent: ureq::AgentBuilder::new()
                .timeout(std::time::Duration::from_secs(20))
                .build(),
        }
    }

    /// With a shorter timeout (background lookups).
    #[must_use]
    pub fn with_timeout(mut self, t: std::time::Duration) -> Self {
        self.agent = ureq::AgentBuilder::new().timeout(t).build();
        self
    }

    /// Session token.
    pub fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    /// Raw request.
    ///
    /// # Errors
    /// [`Error::Api`] with the server's code, or [`Error::Network`].
    pub fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        let mut r = self.agent.request(method, &format!("{}{path}", self.base));
        if let Some(t) = &self.token {
            r = r.set("Authorization", &format!("Bearer {t}"));
        }
        let res = match body {
            Some(b) => r
                .set("Content-Type", "application/json")
                .send_string(&b.to_string()),
            None => r.call(),
        };
        match res {
            Ok(resp) => {
                let text = resp
                    .into_string()
                    .map_err(|e| Error::Network(e.to_string()))?;
                Ok(if text.trim().is_empty() {
                    Value::Null
                } else {
                    serde_json::from_str(&text).unwrap_or(Value::Null)
                })
            }
            Err(ureq::Error::Status(status, resp)) => {
                let body: Value = resp
                    .into_string()
                    .ok()
                    .and_then(|t| serde_json::from_str(&t).ok())
                    .unwrap_or(Value::Null);
                Err(Error::Api {
                    status,
                    code: body["error"].as_str().unwrap_or("http_error").to_owned(),
                    message: body["message"]
                        .as_str()
                        .map_or_else(|| format!("server error {status}"), str::to_owned),
                    body: Box::new(body),
                })
            }
            Err(e) => Err(Error::Network(e.to_string())),
        }
    }

    fn take_token(&mut self, v: &Value) -> Result<(i64, i64)> {
        let t = v["token"]
            .as_str()
            .ok_or_else(|| Error::Invalid("no session in the answer".into()))?;
        self.token = Some(t.to_owned());
        Ok((
            v["user_id"].as_i64().unwrap_or(0),
            v["device_id"].as_i64().unwrap_or(0),
        ))
    }

    /// Create an account; signs in. Returns (user id, device id).
    ///
    /// # Errors
    /// See [`Client::call`].
    pub fn register(&mut self, email: &str, keys: &Keys, locale: &str) -> Result<(i64, i64)> {
        let (name, platform) = this_device();
        let v = self.call("POST", "/v1/accounts", Some(&json!({
            "email": email, "auth_key": keys.auth_key, "device_name": name, "platform": platform, "locale": locale,
        })))?;
        self.take_token(&v)
    }

    /// Sign in. Returns (user id, device id).
    ///
    /// # Errors
    /// See [`Client::call`] (`totp_required`, `device_limit`, …).
    pub fn login(&mut self, email: &str, keys: &Keys, o: &LoginOpts) -> Result<(i64, i64)> {
        let (name, platform) = this_device();
        let v = self.call("POST", "/v1/sessions", Some(&json!({
            "email": email, "auth_key": keys.auth_key, "device_name": name, "platform": platform,
            "totp": o.totp, "device_id": o.device_id, "replace_device": o.replace_device,
        })))?;
        self.take_token(&v)
    }

    /// Sign out this session.
    ///
    /// # Errors
    /// See [`Client::call`].
    pub fn logout(&mut self) -> Result<()> {
        self.call("DELETE", "/v1/sessions", None)?;
        self.token = None;
        Ok(())
    }

    /// Profile, devices, license.
    ///
    /// # Errors
    /// See [`Client::call`].
    pub fn me(&self) -> Result<Value> {
        self.call("GET", "/v1/me", None)
    }

    /// License with a signed token.
    ///
    /// # Errors
    /// See [`Client::call`].
    pub fn license(&self) -> Result<Value> {
        self.call("GET", "/v1/license", None)
    }

    /// Start the trial.
    ///
    /// # Errors
    /// See [`Client::call`] (`trial_used`).
    pub fn start_trial(&self) -> Result<Value> {
        self.call("POST", "/v1/trial", None)
    }

    /// Plan table.
    ///
    /// # Errors
    /// See [`Client::call`].
    pub fn plans(&self) -> Result<Value> {
        self.call("GET", "/v1/plans", None)
    }

    /// Checkout URL (`url` null + `mock` true on a demo server).
    ///
    /// # Errors
    /// See [`Client::call`].
    pub fn checkout(&self, plan: &str) -> Result<Value> {
        self.call("POST", "/v1/checkout", Some(&json!({ "plan": plan })))
    }

    /// Demo-server purchase.
    ///
    /// # Errors
    /// See [`Client::call`].
    pub fn mock_checkout(&self, plan: &str) -> Result<Value> {
        self.call("POST", "/v1/mock/checkout", Some(&json!({ "plan": plan })))
    }

    /// Stop / restart renewal.
    ///
    /// # Errors
    /// See [`Client::call`].
    pub fn set_renewal(&self, renew: bool) -> Result<Value> {
        self.call(
            "POST",
            if renew {
                "/v1/subscription/resume"
            } else {
                "/v1/subscription/cancel"
            },
            None,
        )
    }

    /// Remove a device.
    ///
    /// # Errors
    /// See [`Client::call`].
    pub fn remove_device(&self, id: i64) -> Result<()> {
        self.call("DELETE", &format!("/v1/devices/{id}"), None)
            .map(|_| ())
    }

    /// TOTP: `setup`, then `confirm`/`disable` with a code.
    ///
    /// # Errors
    /// See [`Client::call`].
    pub fn totp(&self, action: &str, code: Option<&str>) -> Result<Value> {
        let body = code.map(|c| json!({ "code": c }));
        self.call("POST", &format!("/v1/me/totp/{action}"), body.as_ref())
    }

    /// Change the password (auth keys).
    ///
    /// # Errors
    /// See [`Client::call`].
    pub fn change_password(&self, old: &Keys, new: &Keys) -> Result<Value> {
        self.call(
            "POST",
            "/v1/me/password",
            Some(&json!({ "auth_key": old.auth_key, "new_auth_key": new.auth_key })),
        )
    }

    /// Delete the account.
    ///
    /// # Errors
    /// See [`Client::call`] (`active_subscription`).
    pub fn delete_account(&self, keys: &Keys) -> Result<()> {
        self.call(
            "DELETE",
            "/v1/me",
            Some(&json!({ "auth_key": keys.auth_key })),
        )
        .map(|_| ())
    }

    /// Fetch a sync document: (version, ciphertext), `None` if none yet.
    ///
    /// # Errors
    /// See [`Client::call`].
    pub fn sync_get(&self, kind: &str) -> Result<Option<(i64, Vec<u8>)>> {
        match self.call("GET", &format!("/v1/sync/{kind}"), None) {
            Ok(v) => {
                let ct = data_encoding::BASE64
                    .decode(v["ciphertext"].as_str().unwrap_or("").as_bytes())
                    .map_err(|_| Error::Invalid("sync document encoding".into()))?;
                Ok(Some((v["version"].as_i64().unwrap_or(0), ct)))
            }
            Err(Error::Api { status: 404, .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Store a sync document; returns the new version.
    ///
    /// # Errors
    /// See [`Client::call`] (`conflict` with the current version).
    pub fn sync_put(&self, kind: &str, base_version: i64, ciphertext: &[u8]) -> Result<i64> {
        let v = self.call("PUT", &format!("/v1/sync/{kind}"), Some(&json!({
            "base_version": base_version, "ciphertext": data_encoding::BASE64.encode(ciphertext),
        })))?;
        Ok(v["version"].as_i64().unwrap_or(0))
    }

    /// Cloud reputation (anonymous).
    ///
    /// # Errors
    /// See [`Client::call`].
    pub fn reputation(&self, hashes: &[String]) -> Result<Vec<(String, String, String)>> {
        let v = self.call("POST", "/v1/reputation", Some(&json!({ "hashes": hashes })))?;
        Ok(v["results"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| {
                Some((
                    r["sha256"].as_str()?.to_owned(),
                    r["level"].as_str()?.to_owned(),
                    r["name"].as_str()?.to_owned(),
                ))
            })
            .collect())
    }

    /// Telemetry batch (anonymous).
    ///
    /// # Errors
    /// See [`Client::call`].
    pub fn telemetry(&self, install_id: &str, day: &str, events: &[Value]) -> Result<()> {
        self.call(
            "POST",
            "/v1/telemetry",
            Some(&json!({ "install_id": install_id, "day": day, "events": events })),
        )
        .map(|_| ())
    }
}

#[cfg(test)]
mod tests;
