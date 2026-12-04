//! Anti-theft commands, end-to-end authenticated (ADR-0017).
//!
//! `cmd_key = HMAC(sync_key, "antitheft-v1")`, and a command's MAC is
//! `HMAC(cmd_key, "ss-cmd-v1|<device>|<kind>|<nonce>|<issued_at>|<message>")`.
//! The sync key comes from the password and never reaches the server, so
//! only someone who knows the password (the web console derives it in the
//! browser, a signed-in desktop holds it) can make a phone lock or wipe
//! itself. The phone also refuses commands older than a day, from the future,
//! for another device, or seen before (replay).

use crate::{hmac32, state, Client, Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use ss_store::Store;

/// Command kinds.
pub const KINDS: &[&str] = &["lock", "locate", "siren", "wipe"];
/// Commands older than this are refused.
pub const MAX_AGE: i64 = 24 * 3600;
/// Allowed clock skew into the future.
pub const MAX_SKEW: i64 = 600;
/// Sealing kind of a location result (AAD `ss-sync-v1|location`).
pub const LOCATION_KIND: &str = "location";
const NONCE_LOG: &str = "antitheft.nonces";
/// Upper bound on the replay log (the server accepts 30 commands per hour, so
/// a 24-hour window holds far fewer).
const NONCE_CAP: usize = 20_000;

/// Key that authenticates commands.
pub fn command_key(sync_key: &[u8; 32]) -> [u8; 32] {
    hmac32(sync_key, b"antitheft-v1")
}

/// Hex MAC of a command.
pub fn command_mac(
    cmd_key: &[u8; 32],
    device: i64,
    kind: &str,
    nonce: &str,
    issued_at: i64,
    message: &str,
) -> String {
    hex::encode(hmac32(
        cmd_key,
        format!("ss-cmd-v1|{device}|{kind}|{nonce}|{issued_at}|{message}").as_bytes(),
    ))
}

/// A command as delivered to the device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    /// Server id.
    pub id: i64,
    /// `lock`, `locate`, `siren` or `wipe`.
    pub kind: String,
    /// 32 hex chars, random.
    pub nonce: String,
    /// Unix seconds, set by the sender.
    pub issued_at: i64,
    /// Lock-screen message.
    #[serde(default)]
    pub message: String,
    /// Hex MAC.
    pub mac: String,
}

/// Body for `POST /v1/devices/{id}/commands`.
///
/// # Errors
/// Unknown kind.
pub fn sign(
    sync_key: &[u8; 32],
    device: i64,
    kind: &str,
    message: &str,
    now: i64,
) -> Result<Value> {
    if !KINDS.contains(&kind) {
        return Err(Error::Invalid(format!("unknown command {kind}")));
    }
    let mut n = [0u8; 16];
    getrandom::getrandom(&mut n).map_err(|e| Error::Invalid(e.to_string()))?;
    let nonce = hex::encode(n);
    let mac = command_mac(&command_key(sync_key), device, kind, &nonce, now, message);
    Ok(json!({ "kind": kind, "nonce": nonce, "issued_at": now, "message": message, "mac": mac }))
}

/// Why a command was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The MAC does not match (not sent by the account owner).
    BadMac,
    /// Older than [`MAX_AGE`] or too far in the future.
    Stale,
    /// The nonce was seen before.
    Replay,
    /// Not a known command.
    UnknownKind,
}

/// Verify a command for `device`. `seen` holds the nonces already accepted.
///
/// # Errors
/// The reason for refusing it.
pub fn verify(
    sync_key: &[u8; 32],
    device: i64,
    c: &Command,
    now: i64,
    seen: &[String],
) -> std::result::Result<(), Refusal> {
    if !KINDS.contains(&c.kind.as_str()) {
        return Err(Refusal::UnknownKind);
    }
    let want = command_mac(
        &command_key(sync_key),
        device,
        &c.kind,
        &c.nonce,
        c.issued_at,
        &c.message,
    );
    // Constant-time comparison of the two hex strings.
    let ok = want.len() == c.mac.len()
        && want
            .bytes()
            .zip(c.mac.to_ascii_lowercase().bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0;
    if !ok {
        return Err(Refusal::BadMac);
    }
    if c.issued_at > now + MAX_SKEW || now - c.issued_at > MAX_AGE {
        return Err(Refusal::Stale);
    }
    if seen.iter().any(|n| n == &c.nonce) {
        return Err(Refusal::Replay);
    }
    Ok(())
}

impl Client {
    /// Queue a signed command for one of the account's devices.
    ///
    /// # Errors
    /// See [`Client::call`].
    pub fn send_command(&self, device: i64, body: &Value) -> Result<i64> {
        let v = self.call(
            "POST",
            &format!("/v1/devices/{device}/commands"),
            Some(body),
        )?;
        Ok(v["id"].as_i64().unwrap_or(0))
    }

    /// Recent commands of a device (status, sealed results).
    ///
    /// # Errors
    /// See [`Client::call`].
    pub fn list_commands(&self, device: i64) -> Result<Vec<Value>> {
        let v = self.call("GET", &format!("/v1/devices/{device}/commands"), None)?;
        Ok(v["commands"].as_array().cloned().unwrap_or_default())
    }

    /// Commands waiting for this device.
    ///
    /// # Errors
    /// See [`Client::call`].
    pub fn pending_commands(&self) -> Result<Vec<Command>> {
        let v = self.call("GET", "/v1/device/commands", None)?;
        Ok(v["commands"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| serde_json::from_value(c.clone()).ok())
            .collect())
    }

    /// Report the outcome of a command.
    ///
    /// # Errors
    /// See [`Client::call`].
    pub fn report_command(&self, id: i64, status: &str, result: Option<&[u8]>) -> Result<()> {
        let body =
            json!({ "status": status, "result": result.map(|b| data_encoding::BASE64.encode(b)) });
        self.call("POST", &format!("/v1/device/commands/{id}"), Some(&body))
            .map(|_| ())
    }
}

/// Replay log: `(nonce, issued_at)`. Entries are kept for as long as their
/// command could still pass the freshness check, so pruning never reopens a
/// replay window (audit C-03; it used to keep the last 500 by count).
fn seen_nonces(st: &Store, now: i64) -> Vec<(String, i64)> {
    let raw = st.get_setting(NONCE_LOG).ok().flatten().unwrap_or_default();
    serde_json::from_str::<Vec<(String, i64)>>(&raw)
        .or_else(|_| {
            // Log written by 0.10.0 (nonces only): keep them a full window.
            serde_json::from_str::<Vec<String>>(&raw)
                .map(|v| v.into_iter().map(|n| (n, now)).collect())
        })
        .unwrap_or_default()
}

fn prune(seen: &mut Vec<(String, i64)>, now: i64) {
    seen.retain(|(_, at)| *at >= now - MAX_AGE - MAX_SKEW);
    if seen.len() > NONCE_CAP {
        let cut = seen.len() - NONCE_CAP;
        seen.drain(..cut);
    }
}

/// Fetch pending commands, verify each with this device's sync key and return
/// the authentic ones (their nonces are recorded so they never run twice).
/// Refused commands are reported back as `rejected`.
///
/// # Errors
/// Not signed in, sync key unavailable, network.
pub fn poll(st: &Store, now: i64) -> Result<Vec<Command>> {
    let s = state::session(st).ok_or_else(|| Error::State("not signed in".into()))?;
    let key = s
        .sync_key
        .as_ref()
        .ok_or_else(|| Error::State("sync key unavailable: sign in again".into()))?;
    let c = state::client(st)?;
    let mut seen = seen_nonces(st, now);
    let mut ok = Vec::new();
    for cmd in c.pending_commands()? {
        let nonces: Vec<String> = seen.iter().map(|(n, _)| n.clone()).collect();
        match verify(key, s.device_id, &cmd, now, &nonces) {
            Ok(()) => {
                seen.push((cmd.nonce.clone(), cmd.issued_at));
                ok.push(cmd);
            }
            Err(_) => {
                let _ = c.report_command(cmd.id, "rejected", None);
            }
        }
    }
    prune(&mut seen, now);
    st.set_setting(NONCE_LOG, &serde_json::to_string(&seen).unwrap_or_default())?;
    Ok(ok)
}

/// Report a command's outcome; a location is sealed with the sync key.
///
/// # Errors
/// Not signed in, network.
pub fn report(st: &Store, id: i64, status: &str, location: Option<&Value>) -> Result<()> {
    let s = state::session(st).ok_or_else(|| Error::State("not signed in".into()))?;
    let blob = match (location, s.sync_key.as_ref()) {
        (Some(l), Some(k)) => Some(crate::seal(k, LOCATION_KIND, l.to_string().as_bytes())),
        _ => None,
    };
    state::client(st)?.report_command(id, status, blob.as_deref())
}

/// Sign and send a command from a signed-in desktop or phone (it holds the
/// sync key).
///
/// # Errors
/// Not signed in, sync key unavailable, unknown kind, network.
pub fn send(st: &Store, device: i64, kind: &str, message: &str, now: i64) -> Result<i64> {
    let s = state::session(st).ok_or_else(|| Error::State("not signed in".into()))?;
    let key = s
        .sync_key
        .as_ref()
        .ok_or_else(|| Error::State("sync key unavailable: sign in again".into()))?;
    let body = sign(key, device, kind, message, now)?;
    state::client(st)?.send_command(device, &body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(key: &[u8; 32], dev: i64, kind: &str, at: i64) -> Command {
        let mut v = sign(key, dev, kind, "call me", at).unwrap();
        v["id"] = json!(1);
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn commands_verify_only_for_the_right_key_device_time_and_once() {
        let k = [7u8; 32];
        let now = 1_800_000_000;
        let c = cmd(&k, 5, "lock", now);
        assert_eq!(verify(&k, 5, &c, now, &[]), Ok(()));
        assert_eq!(verify(&[8u8; 32], 5, &c, now, &[]), Err(Refusal::BadMac));
        assert_eq!(verify(&k, 6, &c, now, &[]), Err(Refusal::BadMac));
        assert_eq!(
            verify(&k, 5, &c, now + MAX_AGE + 1, &[]),
            Err(Refusal::Stale)
        );
        assert_eq!(
            verify(&k, 5, &c, now - MAX_SKEW - 1, &[]),
            Err(Refusal::Stale)
        );
        assert_eq!(
            verify(&k, 5, &c, now, std::slice::from_ref(&c.nonce)),
            Err(Refusal::Replay)
        );
        let mut tampered = c.clone();
        tampered.kind = "wipe".into();
        assert_eq!(verify(&k, 5, &tampered, now, &[]), Err(Refusal::BadMac));
        let mut msg = c.clone();
        msg.message = "send money".into();
        assert_eq!(verify(&k, 5, &msg, now, &[]), Err(Refusal::BadMac));
        let mut upper = c;
        upper.mac = upper.mac.to_ascii_uppercase();
        assert_eq!(verify(&k, 5, &upper, now, &[]), Ok(()));
        assert!(sign(&k, 5, "explode", "", now).is_err());
    }

    #[test]
    fn mac_matches_the_documented_construction() {
        // Same vector as the web console test (console.js): key = 32 × 0x01.
        let ck = command_key(&[1u8; 32]);
        let mac = command_mac(
            &ck,
            42,
            "locate",
            "00112233445566778899aabbccddeeff",
            1_800_000_000,
            "",
        );
        // Computed independently (Python hmac) and pinned in console_test.mjs.
        assert_eq!(
            mac,
            "9c21c72ca46a1d1885143b4728ca2b0ce49b8fb10dca8f6c29076dd7052f211a"
        );
    }

    /// Writes / checks `ss-api/console/kdf_vector.json`, used by the web
    /// console's crypto test (`node console_test.mjs`). Regenerate with
    /// `SS_WRITE_VECTORS=1 cargo test -p ss-account kdf_vector`.
    #[test]
    fn kdf_vector_for_the_web_console() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../ss-api/console/kdf_vector.json");
        let kdf = crate::Kdf::insecure_for_tests();
        let (email, password) = ("lost@example.com", "correct horse battery");
        let keys = crate::derive_keys(email, password, kdf).unwrap();
        let location = json!({ "lat": 52.520_008, "lon": 13.404_954, "accuracy": 12.5, "time": 1_800_000_000 });
        if std::env::var_os("SS_WRITE_VECTORS").is_some() {
            let sealed = crate::seal(
                &keys.sync_key,
                LOCATION_KIND,
                location.to_string().as_bytes(),
            );
            let v = json!({
                "email": email, "password": password, "m_kib": kdf.m_kib, "t": kdf.t,
                "auth_key": keys.auth_key, "location": location,
                "sealed_location": data_encoding::BASE64.encode(&sealed),
            });
            std::fs::write(&path, serde_json::to_string_pretty(&v).unwrap() + "\n").unwrap();
        }
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["auth_key"], keys.auth_key.as_str());
        let blob = data_encoding::BASE64
            .decode(v["sealed_location"].as_str().unwrap().as_bytes())
            .unwrap();
        let pt = crate::open(&keys.sync_key, LOCATION_KIND, &blob).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&pt).unwrap(), location);
    }

    #[test]
    fn replay_log_keeps_every_nonce_that_could_still_verify() {
        let now = 10_000_000;
        let mut seen: Vec<(String, i64)> = (0..2_000)
            .map(|i| (format!("{i:032x}"), now - 3600))
            .collect();
        seen.push(("old".into(), now - MAX_AGE - MAX_SKEW - 1));
        prune(&mut seen, now);
        assert_eq!(seen.len(), 2_000, "count no longer evicts live nonces");
        assert!(seen.iter().all(|(n, _)| n != "old"));
        let st = Store::open_in_memory().unwrap();
        st.set_setting(NONCE_LOG, r#"["abc"]"#).unwrap();
        assert_eq!(seen_nonces(&st, now), vec![("abc".to_owned(), now)]);
    }
}
