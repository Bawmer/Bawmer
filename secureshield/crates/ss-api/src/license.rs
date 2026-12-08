//! Effective license, trial, signed license tokens, plans.
//!
//! Token: `b64url(payload JSON) "." b64url(Ed25519 signature over the first
//! part)`. The client pins the public key, verifies, caches the token and
//! sets `last_verified_at = min(now, iat)`; the 14-day offline grace of
//! [`ss_core::entitlement`] runs from there.

use crate::auth::Session;
use crate::{ApiError, ApiResult, App};
use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use ed25519_dalek::{Signer, SigningKey};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use ss_core::entitlement::{device_limit, Feature, License, LicenseStatus, Tier};
use std::sync::Arc;

/// Token validity: how long a token may be presented as fresh (the client
/// also applies the offline grace from `iat`).
pub const TOKEN_SECS: i64 = 14 * 86_400;

/// License signing key.
pub struct Key {
    signing: SigningKey,
    /// Key id: first 16 hex chars of SHA-256 of the public key.
    pub kid: String,
}

impl Key {
    /// From a 64-hex-char seed.
    ///
    /// # Errors
    /// Malformed seed.
    pub fn from_hex(seed: &str) -> Result<Self, String> {
        let b = hex::decode(seed.trim()).map_err(|_| "license seed: not hex".to_owned())?;
        let arr: [u8; 32] = b
            .try_into()
            .map_err(|_| "license seed: need 32 bytes".to_owned())?;
        let signing = SigningKey::from_bytes(&arr);
        let kid = kid(&signing.verifying_key().to_bytes());
        Ok(Self { signing, kid })
    }

    /// Ed25519 signature over `msg`, hex.
    pub fn sign_hex(&self, msg: &[u8]) -> String {
        hex::encode(self.signing.sign(msg).to_bytes())
    }

    /// Public key, hex.
    pub fn public_hex(&self) -> String {
        hex::encode(self.signing.verifying_key().to_bytes())
    }

    /// Sign `claims` into a token.
    ///
    /// # Panics
    /// Never (claims always serialise).
    pub fn sign(&self, claims: &Claims) -> String {
        use data_encoding::BASE64URL_NOPAD as B64;
        let body = B64.encode(&serde_json::to_vec(claims).expect("claims serialise"));
        let sig = self.signing.sign(body.as_bytes());
        format!("{body}.{}", B64.encode(&sig.to_bytes()))
    }
}

/// Key id of a public key.
pub fn kid(public: &[u8; 32]) -> String {
    use sha2::Digest;
    hex::encode(&sha2::Sha256::digest(public)[..8])
}

/// New random seed, hex (`ss-api keygen`).
pub fn new_seed() -> String {
    hex::encode(crate::random::<32>())
}

/// Signed license claims.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claims {
    /// Format version (1).
    pub v: u8,
    /// User id.
    pub uid: i64,
    /// Device id.
    pub dev: i64,
    /// `free`, `trial`, `premium` or `lifetime`.
    pub st: String,
    /// Premium: paid until; trial: trial end; free: 0.
    pub until: i64,
    /// Trial start (0 if never).
    pub started: i64,
    /// Issued at.
    pub iat: i64,
    /// Expires at.
    pub exp: i64,
    /// Key id.
    pub kid: String,
}

/// `subscriptions.status` of a one-time Lifetime purchase. Such a row has
/// `paid_until = LIFETIME_UNTIL`, so it sorts first and stays "paid".
pub const LIFETIME_STATUS: &str = "lifetime";
/// `paid_until` stored for Lifetime rows (9999-12-31).
pub const LIFETIME_UNTIL: i64 = 253_402_300_799;
/// Lifetime list price in minor units (EUR 149.99).
pub const LIFETIME_PRICE_MINOR: i64 = 14_999;

/// The newest relevant subscription.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sub {
    /// `paddle`, `stripe` or `mock`.
    pub provider: String,
    /// Provider id.
    pub id: String,
    /// Provider status.
    pub status: String,
    /// Paid through.
    pub paid_until: i64,
    /// Ends at period end (cancelled, not renewing).
    pub cancel_at_period_end: bool,
}

/// Account license as the server computes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effective {
    /// Status (shared rules).
    pub status: LicenseStatus,
    /// Subscription shown in the UI.
    pub sub: Option<Sub>,
    /// Trial started at (even if over).
    pub trial_started_at: Option<i64>,
    /// Evaluation time.
    pub now: i64,
}

fn u(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

impl Effective {
    /// Tier now (no offline grace server-side: verified now).
    pub fn tier(&self) -> Tier {
        License {
            status: self.status,
            last_verified_at: u(self.now),
        }
        .evaluate(u(self.now))
        .0
    }

    /// (`st`, `until`) for tokens and JSON.
    fn st_until(&self) -> (&'static str, i64) {
        match self.status {
            LicenseStatus::Free => ("free", 0),
            LicenseStatus::Trial { started_at } => (
                "trial",
                i64::try_from(started_at.saturating_add(ss_core::entitlement::TRIAL_SECS))
                    .unwrap_or(i64::MAX),
            ),
            LicenseStatus::Premium { paid_until } => {
                ("premium", i64::try_from(paid_until).unwrap_or(i64::MAX))
            }
            LicenseStatus::Lifetime => ("lifetime", 0),
        }
    }

    /// JSON for the client.
    pub fn to_json(&self) -> Value {
        let (st, until) = self.st_until();
        json!({
            "status": st,
            "tier": match self.tier() { Tier::Free => "free", Tier::Trial => "trial", Tier::Premium => "premium" },
            "until": until,
            "trial_started_at": self.trial_started_at,
            "trial_available": self.trial_started_at.is_none() && self.sub.is_none(),
            "subscription": self.sub.as_ref().map(|s| json!({
                "provider": s.provider, "status": s.status, "paid_until": s.paid_until,
                "cancel_at_period_end": s.cancel_at_period_end,
            })),
        })
    }

    /// Claims for `dev`.
    pub fn claims(&self, uid: i64, dev: i64, kid: &str) -> Claims {
        let (st, until) = self.st_until();
        Claims {
            v: 1,
            uid,
            dev,
            st: st.into(),
            until,
            started: self.trial_started_at.unwrap_or(0),
            iat: self.now,
            exp: self.now + TOKEN_SECS,
            kid: kid.into(),
        }
    }
}

/// Compute the license: Premium while a (non-incomplete) subscription is
/// paid up, otherwise the trial while it runs, otherwise Free.
///
/// # Errors
/// Database errors.
pub async fn effective(
    c: &impl deadpool_postgres::GenericClient,
    uid: i64,
    now: i64,
) -> ApiResult<Effective> {
    let trial: Option<i64> = c
        .query_opt("SELECT trial_started_at FROM users WHERE id = $1", &[&uid])
        .await?
        .ok_or_else(ApiError::not_found)?
        .get(0);
    let sub = c
        .query_opt(
            "SELECT provider, provider_subscription, status, paid_until, cancel_at_period_end FROM subscriptions \
             WHERE user_id = $1 AND status NOT IN ('incomplete', 'incomplete_expired') \
             ORDER BY paid_until DESC, updated_at DESC LIMIT 1",
            &[&uid],
        )
        .await?
        .map(|r| Sub {
            provider: r.get(0),
            id: r.get(1),
            status: r.get(2),
            paid_until: r.get(3),
            cancel_at_period_end: r.get(4),
        });
    let trial_end = trial.map(|t| t + i64::try_from(ss_core::entitlement::TRIAL_SECS).unwrap_or(0));
    let status = match (&sub, trial) {
        (Some(s), _) if s.status == LIFETIME_STATUS => LicenseStatus::Lifetime,
        (Some(s), _) if s.paid_until > now => LicenseStatus::Premium {
            paid_until: u(s.paid_until),
        },
        (_, Some(t)) if trial_end.is_some_and(|e| e > now) => {
            LicenseStatus::Trial { started_at: u(t) }
        }
        // Expired: report what lapsed so the client shows the right banner.
        (Some(s), _) => LicenseStatus::Premium {
            paid_until: u(s.paid_until),
        },
        (None, Some(t)) => LicenseStatus::Trial { started_at: u(t) },
        (None, None) => LicenseStatus::Free,
    };
    Ok(Effective {
        status,
        sub,
        trial_started_at: trial,
        now,
    })
}

/// 403 unless the account's tier unlocks `feature`.
///
/// # Errors
/// 403 `premium_required`, database errors.
pub async fn require(app: &App, s: &Session, feature: Feature) -> ApiResult<()> {
    let eff = effective(&app.conn().await?, s.user_id, app.now()).await?;
    if ss_core::entitlement::tier_allows(eff.tier(), feature) {
        Ok(())
    } else {
        Err(ApiError::premium())
    }
}

async fn license_response(app: &App, s: &Session) -> ApiResult<Json<Value>> {
    let eff = effective(&app.conn().await?, s.user_id, app.now()).await?;
    let token = app
        .license_key
        .sign(&eff.claims(s.user_id, s.device_id, &app.license_key.kid));
    let mut v = eff.to_json();
    if let Some(o) = v.as_object_mut() {
        o.insert("token".into(), token.into());
        o.insert("device_limit".into(), device_limit(eff.tier()).into());
    }
    Ok(Json(v))
}

/// `GET /v1/license`: current license with a signed token for this device.
///
/// # Errors
/// 401.
pub async fn get_license(State(app): State<Arc<App>>, s: Session) -> ApiResult<Json<Value>> {
    license_response(&app, &s).await
}

/// `GET /v1/vpn/directory`: the VPN gateway list, signed with the license
/// key (clients verify it with the key they already pin). Requires a
/// session, so gateway keys and stealth endpoints are not handed to
/// anonymous scanners.
///
/// # Errors
/// 401, 404 `no_directory` when none is configured, 503 unreadable file.
pub async fn vpn_directory(State(app): State<Arc<App>>, _s: Session) -> ApiResult<Json<Value>> {
    let path = app.cfg.vpn_directory.clone().ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "no_directory",
            "no VPN directory is published",
        )
    })?;
    let (text, issued_at) = tokio::task::spawn_blocking(move || {
        let text = std::fs::read_to_string(&path).ok()?;
        let mtime = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
        Some((text, mtime))
    })
    .await
    .ok()
    .flatten()
    .ok_or_else(ApiError::unavailable)?;
    let gateways: Value = serde_json::from_str(&text).map_err(|_| ApiError::unavailable())?;
    if !gateways.is_array() {
        return Err(ApiError::unavailable());
    }
    let doc = json!({ "v": 1, "issued_at": issued_at, "gateways": gateways }).to_string();
    let sig = app.license_key.sign_hex(doc.as_bytes());
    Ok(Json(json!({ "doc": doc, "sig": sig })))
}

/// `GET /v1/license/key`: public key (clients pin it at build time; this is
/// for operators and tests).
pub async fn public_key(State(app): State<Arc<App>>) -> Json<Value> {
    Json(json!({ "kid": app.license_key.kid, "public_key": app.license_key.public_hex() }))
}

/// `POST /v1/trial`: start the 30-day trial (once per account, not after a
/// subscription).
///
/// # Errors
/// 401, 409 `trial_used`.
pub async fn start_trial(State(app): State<Arc<App>>, s: Session) -> ApiResult<Json<Value>> {
    let now = app.now();
    let n = app
        .conn()
        .await?
        .execute(
            "UPDATE users SET trial_started_at = $1 WHERE id = $2 AND trial_started_at IS NULL \
             AND NOT EXISTS (SELECT 1 FROM subscriptions WHERE user_id = $2)",
            &[&now, &s.user_id],
        )
        .await?;
    if n == 0 {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "trial_used",
            "the free trial was already used on this account",
        ));
    }
    app.audit(Some(s.user_id), "trial_started", "").await;
    license_response(&app, &s).await
}

/// `GET /v1/plans`: plan comparison (prices in EUR cents).
pub async fn plans() -> Json<Value> {
    let features = |tier: Tier| -> Vec<&'static str> {
        Feature::ALL
            .iter()
            .filter(|f| ss_core::entitlement::tier_allows(tier, **f))
            .map(|f| f.key())
            .collect()
    };
    Json(json!({
        "currency": "EUR",
        "trial_days": ss_core::entitlement::TRIAL_SECS / 86_400,
        "plans": [
            { "id": "free", "price": 0, "interval": null, "devices": device_limit(Tier::Free),
              "vpn_monthly_bytes": ss_core::entitlement::FREE_VPN_MONTHLY_BYTES, "features": features(Tier::Free) },
            { "id": "monthly", "price": 699, "interval": "month", "devices": device_limit(Tier::Premium),
              "vpn_monthly_bytes": null, "features": features(Tier::Premium) },
            { "id": "yearly", "price": 5999, "interval": "year", "devices": device_limit(Tier::Premium),
              "vpn_monthly_bytes": null, "features": features(Tier::Premium) },
            { "id": "lifetime", "price": LIFETIME_PRICE_MINOR, "interval": null, "one_time": true, "devices": device_limit(Tier::Premium),
              "vpn_monthly_bytes": null, "features": features(Tier::Premium) },
        ],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_and_token_shape() {
        assert!(Key::from_hex("zz").is_err());
        assert!(Key::from_hex("00").is_err());
        let k = Key::from_hex(&"11".repeat(32)).unwrap();
        assert_eq!(k.kid.len(), 16);
        assert_eq!(k.public_hex().len(), 64);
        assert_eq!(new_seed().len(), 64);
        let eff = Effective {
            status: LicenseStatus::Free,
            sub: None,
            trial_started_at: None,
            now: 100,
        };
        let t = k.sign(&eff.claims(1, 2, &k.kid));
        let (body, sig) = t.split_once('.').unwrap();
        let claims: Claims = serde_json::from_slice(
            &data_encoding::BASE64URL_NOPAD
                .decode(body.as_bytes())
                .unwrap(),
        )
        .unwrap();
        assert_eq!((claims.st.as_str(), claims.exp), ("free", 100 + TOKEN_SECS));
        let sig = ed25519_dalek::Signature::from_slice(
            &data_encoding::BASE64URL_NOPAD
                .decode(sig.as_bytes())
                .unwrap(),
        )
        .unwrap();
        assert!(k
            .signing
            .verifying_key()
            .verify_strict(body.as_bytes(), &sig)
            .is_ok());
        assert_eq!(eff.tier(), Tier::Free);
        assert_eq!(eff.to_json()["trial_available"], true);
    }
}
