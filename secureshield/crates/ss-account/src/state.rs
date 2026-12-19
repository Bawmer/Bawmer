//! Account state in the local store (administrator-only data directory).
//!
//! Settings:
//! * `account.server` — server URL (`ssctl account server`); falls back to
//!   [`crate::DEFAULT_SERVER`].
//! * `account.license_keys` — extra trusted license keys (self-hosted server).
//! * `account.session` — e-mail, ids, the session token and the sync key,
//!   the last two wrapped with `ss_platform::keyprotect` (DPAPI on Windows).
//! * `account.sync_versions` — last seen server version per document kind.
//! * `cloud.reputation` (default on), `telemetry.enabled` (default off),
//!   `telemetry.install_id` (random, rotated monthly).

use crate::{Client, Error, Kdf, LoginOpts, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use ss_core::entitlement::LicenseStatus;
use ss_store::Store;
use zeroize::Zeroizing;

const SERVER: &str = "account.server";
const KEYS: &str = "account.license_keys";
const SESSION: &str = "account.session";
const VERSIONS: &str = "account.sync_versions";
const LAST: &str = "account.last_refresh";
/// Cloud reputation switch (default on).
pub const CLOUD: &str = "cloud.reputation";
/// Telemetry consent (default off).
pub const TELEMETRY: &str = "telemetry.enabled";
const INSTALL_ID: &str = "telemetry.install_id";

/// Settings synced between devices (the rest is device-specific).
pub const SYNCED_SETTINGS: &[&str] = &["web.config", "vpn.config", "update.interval_hours", CLOUD];

fn get_json<T: for<'de> Deserialize<'de>>(store: &Store, key: &str) -> Result<Option<T>> {
    Ok(store
        .get_setting(key)?
        .and_then(|v| serde_json::from_str(&v).ok()))
}

fn set_json<T: Serialize>(store: &Store, key: &str, v: &T) -> Result<()> {
    store.set_setting(
        key,
        &serde_json::to_string(v).map_err(|e| Error::Invalid(e.to_string()))?,
    )?;
    Ok(())
}

fn flag(store: &Store, key: &str, default: bool) -> bool {
    get_json::<bool>(store, key)
        .ok()
        .flatten()
        .unwrap_or(default)
}

/// Whether cloud reputation lookups are on.
pub fn cloud_enabled(store: &Store) -> bool {
    flag(store, CLOUD, true)
}

/// Whether anonymous telemetry is on (opt-in).
pub fn telemetry_enabled(store: &Store) -> bool {
    flag(store, TELEMETRY, false)
}

/// Switch cloud reputation or telemetry.
///
/// # Errors
/// Store errors.
pub fn set_flag(store: &Store, key: &str, on: bool) -> Result<()> {
    set_json(store, key, &on)
}

/// Server URL.
pub fn server(store: &Store) -> Option<String> {
    get_json::<String>(store, SERVER)
        .ok()
        .flatten()
        .or_else(|| crate::DEFAULT_SERVER.map(str::to_owned))
}

/// Configure the server (and extra trusted license keys for a self-hosted one).
///
/// # Errors
/// Invalid URL or key, store errors.
pub fn set_server(store: &Store, url: &str, license_keys: &[String]) -> Result<()> {
    let url = url.trim().trim_end_matches('/');
    let local = url.starts_with("http://127.0.0.1")
        || url.starts_with("http://localhost")
        || url.starts_with("http://[::1]");
    if !(url.starts_with("https://") || local) {
        return Err(Error::Invalid(
            "the server must use https:// (http:// only for localhost)".into(),
        ));
    }
    crate::parse_keys(license_keys)?;
    set_json(store, SERVER, &url)?;
    set_json(store, KEYS, &license_keys)
}

/// Keys license tokens may be signed with.
pub fn trusted_keys(store: &Store) -> Vec<ed25519_dalek::VerifyingKey> {
    let mut keys = crate::parse_keys(crate::PINNED_LICENSE_KEYS).unwrap_or_default();
    let extra: Vec<String> = get_json(store, KEYS).ok().flatten().unwrap_or_default();
    keys.extend(crate::parse_keys(&extra).unwrap_or_default());
    keys
}

#[derive(Serialize, Deserialize)]
struct Stored {
    email: String,
    user_id: i64,
    device_id: i64,
    token: String,
    sync_key: Option<String>,
}

/// The signed-in session.
pub struct Session {
    /// E-mail.
    pub email: String,
    /// User id.
    pub user_id: i64,
    /// Device id.
    pub device_id: i64,
    /// Bearer token.
    pub token: Zeroizing<String>,
    /// Sync key (absent if it could not be unwrapped).
    pub sync_key: Option<Zeroizing<[u8; 32]>>,
}

fn wrap(secret: &[u8]) -> Result<String> {
    ss_platform::keyprotect::protect(secret)
        .map(hex::encode)
        .map_err(|e| Error::State(e.to_string()))
}

fn unwrap_secret(hex_blob: &str) -> Option<Zeroizing<Vec<u8>>> {
    ss_platform::keyprotect::unprotect(&hex::decode(hex_blob).ok()?).ok()
}

/// The session, if signed in.
pub fn session(store: &Store) -> Option<Session> {
    let s: Stored = get_json(store, SESSION).ok().flatten()?;
    let token = String::from_utf8(unwrap_secret(&s.token)?.to_vec()).ok()?;
    let sync_key = s
        .sync_key
        .as_deref()
        .and_then(unwrap_secret)
        .and_then(|k| <[u8; 32]>::try_from(k.as_slice()).ok())
        .map(Zeroizing::new);
    Some(Session {
        email: s.email,
        user_id: s.user_id,
        device_id: s.device_id,
        token: Zeroizing::new(token),
        sync_key,
    })
}

fn save_session(store: &Store, s: &Session) -> Result<()> {
    let stored = Stored {
        email: s.email.clone(),
        user_id: s.user_id,
        device_id: s.device_id,
        token: wrap(s.token.as_bytes())?,
        sync_key: s.sync_key.as_ref().map(|k| wrap(k.as_ref())).transpose()?,
    };
    set_json(store, SESSION, &stored)
}

/// Device id from the last session (re-used when signing in again).
fn last_device(store: &Store, email: &str) -> Option<i64> {
    let s: Stored = get_json(store, SESSION).ok().flatten()?;
    (s.email == email).then_some(s.device_id)
}

fn require_server(store: &Store) -> Result<String> {
    server(store).ok_or_else(|| {
        Error::State("no account server configured (ssctl account server <url>)".into())
    })
}

/// Authenticated client.
///
/// # Errors
/// Not configured / not signed in.
pub fn client(store: &Store) -> Result<Client> {
    let base = require_server(store)?;
    let s = session(store).ok_or_else(|| Error::State("not signed in".into()))?;
    Ok(Client::new(&base, Some(s.token.to_string())))
}

/// Anonymous client (reputation, telemetry, plans).
///
/// # Errors
/// Not configured.
pub fn anonymous(store: &Store) -> Result<Client> {
    Ok(Client::new(&require_server(store)?, None))
}

/// Create an account (`register`) or sign in, then fetch the license.
///
/// # Errors
/// Server errors (`email_taken`, `invalid_credentials`, `totp_required`,
/// `device_limit` with the device list), network, store.
pub fn sign_in(
    store: &Store,
    register: bool,
    email: &str,
    password: &str,
    opts: &LoginOpts,
    kdf: Kdf,
) -> Result<crate::Claims> {
    let email = crate::normalize_email(email);
    let mut c = Client::new(&require_server(store)?, None);
    let keys = crate::derive_keys(&email, password, kdf)?;
    let (user_id, device_id) = if register {
        c.register(&email, &keys, "en")?
    } else {
        let mut o = opts.clone();
        if o.device_id.is_none() {
            o.device_id = last_device(store, &email);
        }
        c.login(&email, &keys, &o)?
    };
    let s = Session {
        email,
        user_id,
        device_id,
        token: Zeroizing::new(c.token().unwrap_or_default().to_owned()),
        sync_key: Some(keys.sync_key),
    };
    save_session(store, &s)?;
    store.delete_setting(VERSIONS)?;
    refresh_license(store, now())
}

/// Delete the account on the server, then forget it on this device.
///
/// # Errors
/// Not signed in, wrong password, a renewing subscription (409) or the
/// server's error.
pub fn delete_account(store: &Store, password: &str, kdf: Kdf) -> Result<()> {
    let s = session(store).ok_or_else(|| Error::State("not signed in".into()))?;
    let keys = crate::derive_keys(&s.email, password, kdf)?;
    client(store)?.delete_account(&keys)?;
    forget(store)
}

/// Sign out: ends the server session (best effort) and drops the account
/// license (this device falls back to Free).
///
/// # Errors
/// Store errors.
pub fn sign_out(store: &Store) -> Result<()> {
    if let Ok(mut c) = client(store) {
        let _ = c.logout();
    }
    forget(store)
}

fn forget(store: &Store) -> Result<()> {
    store.delete_setting(SESSION)?;
    store.delete_setting(VERSIONS)?;
    store.delete_setting(LAST)?;
    store.set_license(LicenseStatus::Free)?;
    Ok(())
}

fn now() -> u64 {
    u64::try_from(ss_store::now()).unwrap_or(0)
}

/// Fetch, verify and cache the license. A session the server no longer
/// knows (device removed, account deleted, password changed elsewhere)
/// signs this device out.
///
/// # Errors
/// Network (the cached license and its offline grace stay), invalid token.
pub fn refresh_license(store: &Store, now: u64) -> Result<crate::Claims> {
    let c = client(store)?;
    let s = session(store).ok_or_else(|| Error::State("not signed in".into()))?;
    let v = match c.license() {
        Ok(v) => v,
        Err(Error::Api { status: 401, .. }) => {
            forget(store)?;
            return Err(Error::State(
                "signed out by the server (device removed or password changed)".into(),
            ));
        }
        Err(e) => return Err(e),
    };
    let claims = crate::verify_token(v["token"].as_str().unwrap_or(""), &trusted_keys(store))?;
    if claims.uid != s.user_id || claims.dev != s.device_id {
        return Err(Error::Invalid(
            "license token is for another account or device".into(),
        ));
    }
    let lic = claims.license(now);
    store.set_verified_license(lic.status, lic.last_verified_at)?;
    set_json(store, LAST, &now)?;
    Ok(claims)
}

/// Fetch the signed VPN directory, verify it with the pinned license keys
/// and install it into the VPN settings. Returns whether it changed.
///
/// # Errors
/// Network, server (`no_directory` when none is published) or signature.
pub fn refresh_directory(store: &Store) -> Result<bool> {
    let c = client(store)?;
    let v = c.call("GET", "/v1/vpn/directory", None)?;
    let signed: ss_vpn::directory::SignedDirectory =
        serde_json::from_value(v).map_err(|_| Error::Invalid("VPN directory response".into()))?;
    let keys: Vec<[u8; 32]> = trusted_keys(store)
        .iter()
        .map(ed25519_dalek::VerifyingKey::to_bytes)
        .collect();
    let doc = signed
        .verify(&keys)
        .map_err(|e| Error::Invalid(e.to_string()))?;
    let key = ss_vpn::settings::SETTINGS_KEY;
    let mut s = ss_vpn::settings::VpnSettings::from_json(store.get_setting(key)?.as_deref());
    let before = (s.signed.clone(), s.signed_issued_at);
    if !s.install_signed(doc) || before == (s.signed.clone(), s.signed_issued_at) {
        return Ok(false);
    }
    store.set_setting(key, &s.to_json())?;
    Ok(true)
}

/// When the license was last refreshed (Unix seconds).
pub fn last_refresh(store: &Store) -> Option<u64> {
    get_json(store, LAST).ok().flatten()
}

fn versions(store: &Store) -> serde_json::Map<String, Value> {
    get_json(store, VERSIONS).ok().flatten().unwrap_or_default()
}

/// Download and decrypt a document; `None` if there is none yet.
///
/// # Errors
/// Server, network, decryption.
pub fn sync_pull(store: &Store, kind: &str) -> Result<Option<Value>> {
    let c = client(store)?;
    let s = session(store).ok_or_else(|| Error::State("not signed in".into()))?;
    let key = s
        .sync_key
        .ok_or_else(|| Error::State("sign in again to unlock sync".into()))?;
    let Some((version, ct)) = c.sync_get(kind)? else {
        return Ok(None);
    };
    let plain = crate::open(&key, kind, &ct)?;
    let mut v = versions(store);
    v.insert(kind.into(), version.into());
    set_json(store, VERSIONS, &v)?;
    serde_json::from_slice(&plain)
        .map(Some)
        .map_err(|e| Error::Invalid(e.to_string()))
}

/// Encrypt and upload a document over the last version seen.
///
/// # Errors
/// `conflict` when another device wrote first: pull, merge, push again.
pub fn sync_push(store: &Store, kind: &str, doc: &Value) -> Result<i64> {
    let c = client(store)?;
    let s = session(store).ok_or_else(|| Error::State("not signed in".into()))?;
    let key = s
        .sync_key
        .ok_or_else(|| Error::State("sign in again to unlock sync".into()))?;
    let mut v = versions(store);
    let base = v.get(kind).and_then(Value::as_i64).unwrap_or(0);
    let ct = crate::seal(&key, kind, doc.to_string().as_bytes());
    let version = c.sync_put(kind, base, &ct)?;
    v.insert(kind.into(), version.into());
    set_json(store, VERSIONS, &v)?;
    Ok(version)
}

/// Pull, merge with `merge(local, remote)`, push; retries once on a conflict.
///
/// # Errors
/// As [`sync_push`].
pub fn sync_merge(
    store: &Store,
    kind: &str,
    local: &Value,
    merge: impl Fn(&Value, Option<&Value>) -> Value,
) -> Result<Value> {
    for _ in 0..2 {
        let remote = sync_pull(store, kind)?;
        let merged = merge(local, remote.as_ref());
        match sync_push(store, kind, &merged) {
            Ok(_) => return Ok(merged),
            Err(e) if e.code() == Some("conflict") => {}
            Err(e) => return Err(e),
        }
    }
    Err(Error::State(
        "the document keeps changing on another device; try again".into(),
    ))
}

/// The synced settings of this device.
///
/// # Errors
/// Store errors.
pub fn settings_doc(store: &Store) -> Result<Value> {
    let mut m = serde_json::Map::new();
    for k in SYNCED_SETTINGS {
        if let Some(v) = store.get_setting(k)? {
            m.insert((*k).into(), serde_json::from_str(&v).unwrap_or(Value::Null));
        }
    }
    Ok(Value::Object(m))
}

/// Apply synced settings (allow-listed keys only).
///
/// # Errors
/// Store errors.
pub fn apply_settings(store: &Store, doc: &Value) -> Result<usize> {
    let mut n = 0;
    for k in SYNCED_SETTINGS {
        if let Some(v) = doc.get(*k).filter(|v| !v.is_null()) {
            store.set_setting(k, &v.to_string())?;
            n += 1;
        }
    }
    Ok(n)
}

/// Exclusions as a document.
///
/// # Errors
/// Store errors.
pub fn exclusions_doc(store: &Store) -> Result<Value> {
    let mut v: Vec<Value> = store
        .exclusions()?
        .into_iter()
        .map(|e| json!({ "kind": e.kind.key(), "value": e.value }))
        .collect();
    v.sort_by_key(Value::to_string);
    Ok(json!({ "exclusions": v }))
}

/// Union of two exclusion documents.
pub fn merge_exclusions(local: &Value, remote: Option<&Value>) -> Value {
    let mut all: Vec<Value> = local["exclusions"].as_array().cloned().unwrap_or_default();
    for e in remote
        .and_then(|r| r["exclusions"].as_array())
        .into_iter()
        .flatten()
    {
        if !all.contains(e) {
            all.push(e.clone());
        }
    }
    all.sort_by_key(Value::to_string);
    json!({ "exclusions": all })
}

/// Add exclusions from a document that are missing here.
///
/// # Errors
/// Store errors.
pub fn apply_exclusions(store: &Store, doc: &Value) -> Result<usize> {
    let have = exclusions_doc(store)?;
    let have = have["exclusions"].as_array().cloned().unwrap_or_default();
    let mut n = 0;
    for e in doc["exclusions"].as_array().into_iter().flatten() {
        if have.contains(e) {
            continue;
        }
        let (Some(kind), Some(value)) = (
            e["kind"]
                .as_str()
                .and_then(ss_store::ExclusionKind::from_key),
            e["value"].as_str(),
        ) else {
            continue;
        };
        store.add_exclusion(kind, value, "sync")?;
        n += 1;
    }
    Ok(n)
}

/// Random install id for telemetry, rotated each calendar month.
///
/// # Errors
/// Store errors.
pub fn install_id(store: &Store, month: &str) -> Result<String> {
    let cur: Option<(String, String)> = get_json(store, INSTALL_ID)?;
    if let Some((m, id)) = cur.filter(|(m, _)| m == month) {
        let _ = m;
        return Ok(id);
    }
    let mut b = [0u8; 16];
    getrandom::getrandom(&mut b).map_err(|e| Error::State(e.to_string()))?;
    let id = hex::encode(b);
    set_json(store, INSTALL_ID, &(month, &id))?;
    Ok(id)
}

/// The free public update server: the `definitions` branch of the public
/// `bawmer/bawmer` repository, served by GitHub (see
/// `tools/publish-definitions.sh`). Every file is verified against the pinned
/// release key, so the host is not trusted.
pub const PUBLIC_UPDATE_SOURCE: &str =
    "https://raw.githubusercontent.com/bawmer/bawmer/definitions";

/// Update location: `SS_UPDATE_SOURCE` at build time, else the public server.
pub const DEFAULT_UPDATE_SOURCE: Option<&str> = match option_env!("SS_UPDATE_SOURCE") {
    Some(s) => Some(s),
    None => Some(PUBLIC_UPDATE_SOURCE),
};

/// Where virus definitions come from, so that updates run without any
/// setup: the configured `update.source`, else the build's default, else
/// the account server's mirror (`/v1/definitions`).
pub fn definitions_source(store: &Store) -> Option<String> {
    store
        .get_setting("update.source")
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_str::<Option<String>>(&v).ok().flatten())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| DEFAULT_UPDATE_SOURCE.map(str::to_owned))
        .or_else(|| server(store).map(|s| format!("{}/v1/definitions", s.trim_end_matches('/'))))
}
