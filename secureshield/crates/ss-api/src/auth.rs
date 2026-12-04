//! Accounts, sessions, TOTP 2FA, devices, account deletion.
//!
//! Zero-knowledge passwords: the client sends `auth_key` (64 hex chars,
//! `HMAC-SHA256(Argon2id(password, email), "auth")`), never the password.
//! The server stores an Argon2id hash of the auth key.

use crate::{license, ApiError, ApiResult, App};
use axum::extract::{FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::Digest;
use std::sync::Arc;

/// Session lifetime.
pub const SESSION_SECS: i64 = 30 * 86_400;
/// Web-console session lifetime (not renewed).
pub const CONSOLE_SECS: i64 = 3600;
/// What a web-console session may do: read the account, list and send
/// commands for a device, sign out, and delete the account (exact path;
/// re-authenticated with the password-derived key, as on a device; Google
/// Play requires deletion on the web). Everything else (2FA, password,
/// removing devices, licenses, sync) needs a device session.
pub fn console_allowed(method: &axum::http::Method, path: &str) -> bool {
    use axum::http::Method;
    let device_commands = path
        .strip_prefix("/v1/devices/")
        .and_then(|r| r.strip_suffix("/commands"))
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()));
    match *method {
        Method::GET => path == "/v1/me" || device_commands,
        Method::POST => device_commands,
        Method::DELETE => path == "/v1/sessions" || path == "/v1/me",
        _ => false,
    }
}
const LOGIN_FAILS: u32 = 10;
const LOGIN_WINDOW: i64 = 15 * 60;

/// An authenticated request (`Authorization: Bearer <token>`).
#[derive(Debug, Clone)]
pub struct Session {
    /// User id.
    pub user_id: i64,
    /// Device id the session belongs to (0 for a web-console session).
    pub device_id: i64,
    /// Web-console session: no device, limited by [`console_allowed`].
    pub console: bool,
    /// Normalised e-mail.
    pub email: String,
    token_hash: Vec<u8>,
}

fn token_hash(token: &str) -> Vec<u8> {
    sha2::Sha256::digest(token.as_bytes()).to_vec()
}

/// SQL expression for the UTC date of a Unix-seconds parameter.
pub(crate) const UTC_DAY: &str = "(to_timestamp($1::bigint) AT TIME ZONE 'UTC')::date";

impl FromRequestParts<Arc<App>> for Session {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, ApiError> {
        let token = parts
            .headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::trim)
            .filter(|t| t.len() == 64)
            .ok_or_else(ApiError::unauthorized)?;
        let h = token_hash(token);
        let now = app.now();
        let c = app.conn().await?;
        let row = c
            .query_opt(
                "SELECT s.user_id, s.device_id, u.email, s.expires_at, s.console FROM sessions s JOIN users u ON u.id = s.user_id \
                 WHERE s.token_hash = $1 AND s.expires_at > $2",
                &[&h, &now],
            )
            .await?
            .ok_or_else(ApiError::unauthorized)?;
        let console: bool = row.get(4);
        if console {
            let path = parts.uri.path();
            if !console_allowed(&parts.method, path) {
                return Err(ApiError::new(
                    StatusCode::FORBIDDEN,
                    "console_session",
                    "not available in the web console; use the app",
                ));
            }
            return Ok(Self {
                user_id: row.get(0),
                device_id: 0,
                console,
                email: row.get(2),
                token_hash: h,
            });
        }
        let device_id: i64 = row.get::<_, Option<i64>>(1).unwrap_or(0);
        // Sliding expiry: a session in use is renewed once its second half starts.
        if row.get::<_, i64>(3) - now < SESSION_SECS / 2 {
            c.execute(
                "UPDATE sessions SET expires_at = $1 WHERE token_hash = $2",
                &[&(now + SESSION_SECS), &h],
            )
            .await?;
        }
        c.execute(
            &format!("UPDATE devices SET last_seen_day = {UTC_DAY} WHERE id = $2 AND last_seen_day < {UTC_DAY}"),
            &[&now, &device_id],
        )
        .await?;
        Ok(Self {
            user_id: row.get(0),
            device_id,
            console,
            email: row.get(2),
            token_hash: h,
        })
    }
}

/// Client address (rate limiting only; never stored).
#[derive(Debug, Clone)]
pub struct ClientIp(pub String);

impl FromRequestParts<Arc<App>> for ClientIp {
    type Rejection = ApiError;

    #[allow(clippy::unused_async_trait_impl)] // the trait is async; nothing to await here
    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, ApiError> {
        if app.cfg.trust_proxy {
            if let Some(ip) = parts
                .headers
                .get("x-forwarded-for")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(',').next_back())
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                return Ok(Self(ip.to_owned()));
            }
        }
        let ip = parts
            .extensions
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map_or_else(|| "unknown".to_owned(), |c| c.0.ip().to_string());
        Ok(Self(ip))
    }
}

/// Normalised e-mail, or 400.
fn email(e: &str) -> ApiResult<String> {
    ss_sigdb::normalize_email(e)
        .ok_or_else(|| ApiError::bad("invalid_email", "enter a valid e-mail address"))
}

fn auth_key(k: &str) -> ApiResult<String> {
    let k = k.trim().to_ascii_lowercase();
    if k.len() == 64 && k.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(k)
    } else {
        Err(ApiError::bad(
            "invalid_auth_key",
            "auth_key must be 64 hex characters",
        ))
    }
}

fn clean_name(s: &str, max: usize) -> String {
    let s: String = s.chars().filter(|c| !c.is_control()).take(max).collect();
    let s = s.trim();
    if s.is_empty() {
        "device".into()
    } else {
        s.to_owned()
    }
}

async fn hash_key(key: String) -> ApiResult<String> {
    tokio::task::spawn_blocking(move || {
        use argon2::password_hash::{PasswordHasher, SaltString};
        let salt = SaltString::encode_b64(&crate::random::<16>()).map_err(|e| e.to_string())?;
        argon2::Argon2::default()
            .hash_password(key.as_bytes(), &salt)
            .map(|h| h.to_string())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| ApiError::unavailable())?
    .map_err(|e| {
        eprintln!("argon2: {e}");
        ApiError::unavailable()
    })
}

/// A real hash to verify against when the account does not exist, so the
/// response time does not reveal whether an e-mail is registered.
async fn dummy_hash() -> ApiResult<String> {
    static DUMMY: tokio::sync::OnceCell<String> = tokio::sync::OnceCell::const_new();
    DUMMY
        .get_or_try_init(|| hash_key(hex::encode(crate::random::<32>())))
        .await
        .cloned()
}

async fn verify_key(key: String, phc: String) -> bool {
    tokio::task::spawn_blocking(move || {
        use argon2::password_hash::{PasswordHash, PasswordVerifier};
        PasswordHash::new(&phc).is_ok_and(|h| {
            argon2::Argon2::default()
                .verify_password(key.as_bytes(), &h)
                .is_ok()
        })
    })
    .await
    .unwrap_or(false)
}

async fn new_session(
    c: &impl deadpool_postgres::GenericClient,
    uid: i64,
    dev: i64,
    now: i64,
) -> ApiResult<String> {
    let token = hex::encode(crate::random::<32>());
    c.execute(
        "INSERT INTO sessions (token_hash, user_id, device_id, created_at, expires_at) VALUES ($1, $2, $3, $4, $5)",
        &[&token_hash(&token), &uid, &dev, &now, &(now + SESSION_SECS)],
    )
    .await?;
    Ok(token)
}

async fn new_device(
    c: &impl deadpool_postgres::GenericClient,
    uid: i64,
    name: &str,
    platform: &str,
    now: i64,
) -> ApiResult<i64> {
    Ok(c.query_one(
        &format!(
            "INSERT INTO devices (user_id, name, platform, created_at, last_seen_day) \
             VALUES ($2, $3, $4, $1, {UTC_DAY}) RETURNING id"
        ),
        &[&now, &uid, &clean_name(name, 64), &clean_name(platform, 16)],
    )
    .await?
    .get(0))
}

async fn devices(
    c: &impl deadpool_postgres::GenericClient,
    uid: i64,
    current: Option<i64>,
) -> ApiResult<Vec<Value>> {
    Ok(c.query(
        "SELECT id, name, platform, created_at, last_seen_day::text FROM devices WHERE user_id = $1 ORDER BY id",
        &[&uid],
    )
    .await?
    .iter()
    .map(|r| {
        let id: i64 = r.get(0);
        json!({
            "id": id, "name": r.get::<_, String>(1), "platform": r.get::<_, String>(2),
            "created_at": r.get::<_, i64>(3), "last_seen_day": r.get::<_, String>(4),
            "current": Some(id) == current,
        })
    })
    .collect())
}

/// `POST /v1/accounts`.
#[derive(Deserialize)]
pub struct Register {
    email: String,
    auth_key: String,
    #[serde(default)]
    device_name: String,
    #[serde(default)]
    platform: String,
    #[serde(default)]
    locale: Option<String>,
}

/// Create an account and sign in the first device.
///
/// # Errors
/// 400 invalid input, 409 `email_taken`, 429.
pub async fn register(
    State(app): State<Arc<App>>,
    ClientIp(ip): ClientIp,
    Json(r): Json<Register>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let now = app.now();
    if !app.limiter.hit(&format!("register:{ip}"), 20, 3600, now) {
        return Err(ApiError::too_many());
    }
    let email = email(&r.email)?;
    let key = auth_key(&r.auth_key)?;
    let locale = match r.locale.as_deref() {
        Some("de") => "de",
        _ => "en",
    };
    let hash = hash_key(key).await?;
    let mut c = app.conn().await?;
    let tx = c.transaction().await?;
    let Some(row) = tx
        .query_opt(
            "INSERT INTO users (email, auth_hash, locale, created_at) VALUES ($1, $2, $3, $4) \
             ON CONFLICT (email) DO NOTHING RETURNING id",
            &[&email, &hash, &locale, &now],
        )
        .await?
    else {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "email_taken",
            "an account with this e-mail exists; sign in instead",
        ));
    };
    let uid: i64 = row.get(0);
    let dev = new_device(&tx, uid, &r.device_name, &r.platform, now).await?;
    let token = new_session(&tx, uid, dev, now).await?;
    tx.commit().await?;
    app.audit(Some(uid), "register", "").await;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "token": token, "user_id": uid, "device_id": dev })),
    ))
}

/// `POST /v1/sessions`.
#[derive(Deserialize)]
pub struct Login {
    email: String,
    auth_key: String,
    #[serde(default)]
    totp: Option<String>,
    #[serde(default)]
    device_name: String,
    #[serde(default)]
    platform: String,
    /// Re-use this device (a device signing in again).
    #[serde(default)]
    device_id: Option<i64>,
    /// Sign this device out to make room (device limit reached).
    #[serde(default)]
    replace_device: Option<i64>,
}

/// Verify e-mail + auth key (+ TOTP code when enabled), with the login
/// lockout. Returns the user id.
async fn check_credentials(
    app: &App,
    c: &impl deadpool_postgres::GenericClient,
    email: &str,
    auth_key_hex: &str,
    totp: Option<&str>,
    now: i64,
) -> ApiResult<i64> {
    let key = auth_key(auth_key_hex)?;
    let rl = format!("login:{email}");
    if app.limiter.blocked(&rl, LOGIN_FAILS, LOGIN_WINDOW, now) {
        return Err(ApiError::too_many());
    }
    let row = c
        .query_opt(
            "SELECT id, auth_hash, totp_secret, totp_last_step FROM users WHERE email = $1",
            &[&email],
        )
        .await?;
    let phc = match &row {
        Some(r) => r.get(1),
        None => dummy_hash().await?,
    };
    let ok = verify_key(key, phc).await;
    let fail = |code: &'static str, msg: &str| {
        app.limiter.hit(&rl, LOGIN_FAILS, LOGIN_WINDOW, now);
        ApiError::new(StatusCode::UNAUTHORIZED, code, msg)
    };
    let row = match row {
        Some(r) if ok => r,
        _ => return Err(fail("invalid_credentials", "wrong e-mail or password")),
    };
    let uid: i64 = row.get(0);
    if let Some(secret) = row.get::<_, Option<String>>(2) {
        let Some(code) = totp.filter(|t| !t.trim().is_empty()) else {
            // Correct password: not a failure, the client asks for the code.
            return Err(ApiError::new(
                StatusCode::UNAUTHORIZED,
                "totp_required",
                "enter the code from your authenticator app",
            ));
        };
        let Some(step) = crate::totp::verify(&secret, code, now, row.get(3)) else {
            return Err(fail(
                "invalid_totp",
                "the code is wrong or was already used",
            ));
        };
        c.execute(
            "UPDATE users SET totp_last_step = $1 WHERE id = $2",
            &[&step, &uid],
        )
        .await?;
    }
    Ok(uid)
}

/// Web-console sign-in body.
#[derive(Deserialize)]
pub struct ConsoleLogin {
    email: String,
    auth_key: String,
    #[serde(default)]
    totp: Option<String>,
}

/// `POST /v1/console/sessions`: a one-hour session for the web console. It
/// belongs to no device (uses no device slot) and only reaches
/// what [`console_allowed`] permits.
///
/// # Errors
/// As for sign-in.
pub async fn console_login(
    State(app): State<Arc<App>>,
    Json(l): Json<ConsoleLogin>,
) -> ApiResult<Json<Value>> {
    let now = app.now();
    let email = email(&l.email)?;
    let c = app.conn().await?;
    let uid = check_credentials(&app, &c, &email, &l.auth_key, l.totp.as_deref(), now).await?;
    let token = hex::encode(crate::random::<32>());
    c.execute(
        "INSERT INTO sessions (token_hash, user_id, device_id, created_at, expires_at, console) VALUES ($1, $2, NULL, $3, $4, TRUE)",
        &[&token_hash(&token), &uid, &now, &(now + CONSOLE_SECS)],
    )
    .await?;
    app.limiter.reset(&format!("login:{email}"));
    app.audit(Some(uid), "console_login", "").await;
    Ok(Json(
        json!({ "token": token, "user_id": uid, "expires_in": CONSOLE_SECS }),
    ))
}

/// Sign in.
///
/// # Errors
/// 401 `invalid_credentials`, `totp_required`, `invalid_totp`; 409
/// `device_limit` (with the device list); 429.
pub async fn login(State(app): State<Arc<App>>, Json(l): Json<Login>) -> ApiResult<Json<Value>> {
    let now = app.now();
    let email = email(&l.email)?;
    let rl = format!("login:{email}");
    let c = app.conn().await?;
    let uid = check_credentials(&app, &c, &email, &l.auth_key, l.totp.as_deref(), now).await?;
    // Device: re-use, or add within the plan's limit.
    let known = match l.device_id {
        Some(d) => c
            .query_opt(
                "SELECT id FROM devices WHERE id = $1 AND user_id = $2",
                &[&d, &uid],
            )
            .await?
            .map(|r| r.get::<_, i64>(0)),
        None => None,
    };
    let dev = if let Some(d) = known {
        d
    } else {
        let eff = license::effective(&c, uid, now).await?;
        let limit = i64::from(ss_core::entitlement::device_limit(eff.tier()));
        let count: i64 = c
            .query_one("SELECT COUNT(*) FROM devices WHERE user_id = $1", &[&uid])
            .await?
            .get(0);
        if count >= limit {
            let replaced = match l.replace_device {
                Some(r) => {
                    c.execute(
                        "DELETE FROM devices WHERE id = $1 AND user_id = $2",
                        &[&r, &uid],
                    )
                    .await?
                }
                None => 0,
            };
            if replaced == 0 || count > limit {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "device_limit",
                    format!("your plan allows {limit} device(s); remove one to sign in here"),
                )
                .with(json!({ "limit": limit, "devices": devices(&c, uid, None).await? })));
            }
            app.audit(Some(uid), "device_replaced", &replaced.to_string())
                .await;
        }
        new_device(&c, uid, &l.device_name, &l.platform, now).await?
    };
    let token = new_session(&c, uid, dev, now).await?;
    app.limiter.reset(&rl);
    app.audit(Some(uid), "login", "").await;
    Ok(Json(
        json!({ "token": token, "user_id": uid, "device_id": dev }),
    ))
}

/// `DELETE /v1/sessions`: sign out this session.
///
/// # Errors
/// 401.
pub async fn logout(State(app): State<Arc<App>>, s: Session) -> ApiResult<StatusCode> {
    app.conn()
        .await?
        .execute(
            "DELETE FROM sessions WHERE token_hash = $1",
            &[&s.token_hash],
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/me`: profile, devices, license state.
///
/// # Errors
/// 401.
pub async fn me(State(app): State<Arc<App>>, s: Session) -> ApiResult<Json<Value>> {
    let c = app.conn().await?;
    let u = c
        .query_one(
            "SELECT totp_secret IS NOT NULL, locale, created_at, trial_started_at FROM users WHERE id = $1",
            &[&s.user_id],
        )
        .await?;
    let eff = license::effective(&c, s.user_id, app.now()).await?;
    Ok(Json(json!({
        "user_id": s.user_id,
        "email": s.email,
        "totp_enabled": u.get::<_, bool>(0),
        "locale": u.get::<_, String>(1),
        "created_at": u.get::<_, i64>(2),
        "trial_used": u.get::<_, Option<i64>>(3).is_some(),
        "device_id": s.device_id,
        "devices": devices(&c, s.user_id, Some(s.device_id)).await?,
        "device_limit": ss_core::entitlement::device_limit(eff.tier()),
        "license": eff.to_json(),
    })))
}

async fn reauth(app: &App, s: &Session, key: &str) -> ApiResult<()> {
    let key = auth_key(key)?;
    let rl = format!("login:{}", s.email);
    let now = app.now();
    if app.limiter.blocked(&rl, LOGIN_FAILS, LOGIN_WINDOW, now) {
        return Err(ApiError::too_many());
    }
    let phc: String = app
        .conn()
        .await?
        .query_one("SELECT auth_hash FROM users WHERE id = $1", &[&s.user_id])
        .await?
        .get(0);
    if verify_key(key, phc).await {
        Ok(())
    } else {
        app.limiter.hit(&rl, LOGIN_FAILS, LOGIN_WINDOW, now);
        Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid_credentials",
            "wrong password",
        ))
    }
}

/// Body with the current auth key.
#[derive(Deserialize)]
pub struct Reauth {
    auth_key: String,
}

/// `DELETE /v1/me`: delete the account and everything tied to it
/// (devices, sessions, subscriptions records, sync documents). Paid
/// subscriptions must be cancelled first.
///
/// # Errors
/// 401, 409 `active_subscription`.
pub async fn delete_account(
    State(app): State<Arc<App>>,
    s: Session,
    Json(r): Json<Reauth>,
) -> ApiResult<StatusCode> {
    reauth(&app, &s, &r.auth_key).await?;
    let mut c = app.conn().await?;
    let now = app.now();
    let renewing: i64 = c
        .query_one(
            "SELECT COUNT(*) FROM subscriptions WHERE user_id = $1 AND provider <> 'mock' \
             AND status IN ('active', 'trialing', 'past_due') AND NOT cancel_at_period_end AND paid_until > $2",
            &[&s.user_id, &now],
        )
        .await?
        .get(0);
    if renewing > 0 {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "active_subscription",
            "cancel your subscription first so you are not charged again",
        ));
    }
    let tx = c.transaction().await?;
    tx.execute(
        "UPDATE audit_log SET user_id = NULL WHERE user_id = $1",
        &[&s.user_id],
    )
    .await?;
    tx.execute("DELETE FROM users WHERE id = $1", &[&s.user_id])
        .await?;
    tx.commit().await?;
    app.audit(None, "account_deleted", "").await;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /v1/me/password`.
#[derive(Deserialize)]
pub struct ChangePassword {
    auth_key: String,
    new_auth_key: String,
}

/// Change the password (new auth key); signs out every other session. The
/// client re-encrypts its sync documents with the new sync key.
///
/// # Errors
/// 400, 401.
pub async fn change_password(
    State(app): State<Arc<App>>,
    s: Session,
    Json(b): Json<ChangePassword>,
) -> ApiResult<Json<Value>> {
    reauth(&app, &s, &b.auth_key).await?;
    let hash = hash_key(auth_key(&b.new_auth_key)?).await?;
    let c = app.conn().await?;
    c.execute(
        "UPDATE users SET auth_hash = $1 WHERE id = $2",
        &[&hash, &s.user_id],
    )
    .await?;
    let n = c
        .execute(
            "DELETE FROM sessions WHERE user_id = $1 AND token_hash <> $2",
            &[&s.user_id, &s.token_hash],
        )
        .await?;
    app.audit(Some(s.user_id), "password_changed", "").await;
    Ok(Json(json!({ "signed_out_sessions": n })))
}

/// `POST /v1/me/totp/setup`: start enrolment; returns the secret and an
/// `otpauth://` URI for a QR code.
///
/// # Errors
/// 401, 409 when already enabled.
pub async fn totp_setup(State(app): State<Arc<App>>, s: Session) -> ApiResult<Json<Value>> {
    let c = app.conn().await?;
    let secret = crate::totp::new_secret();
    let n = c
        .execute(
            "UPDATE users SET totp_pending = $1 WHERE id = $2 AND totp_secret IS NULL",
            &[&secret, &s.user_id],
        )
        .await?;
    if n == 0 {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "totp_enabled",
            "two-factor sign-in is already on",
        ));
    }
    let label: String = s
        .email
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"@.-_".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    Ok(Json(json!({
        "secret": secret,
        "uri": format!("otpauth://totp/SecureShield:{label}?secret={secret}&issuer=SecureShield&digits=6&period=30"),
    })))
}

/// Body with a TOTP code.
#[derive(Deserialize)]
pub struct Code {
    code: String,
}

/// `POST /v1/me/totp/confirm`: finish enrolment with a first code.
///
/// # Errors
/// 400 `invalid_totp`, 409 nothing pending.
pub async fn totp_confirm(
    State(app): State<Arc<App>>,
    s: Session,
    Json(b): Json<Code>,
) -> ApiResult<StatusCode> {
    let c = app.conn().await?;
    let pending: Option<String> = c
        .query_one(
            "SELECT totp_pending FROM users WHERE id = $1",
            &[&s.user_id],
        )
        .await?
        .get(0);
    let pending = pending.ok_or_else(|| {
        ApiError::new(
            StatusCode::CONFLICT,
            "totp_not_pending",
            "start the setup first",
        )
    })?;
    let step = crate::totp::verify(&pending, &b.code, app.now(), 0).ok_or_else(|| {
        ApiError::bad(
            "invalid_totp",
            "the code is wrong; check the time on your phone",
        )
    })?;
    c.execute(
        "UPDATE users SET totp_secret = totp_pending, totp_pending = NULL, totp_last_step = $1 WHERE id = $2",
        &[&step, &s.user_id],
    )
    .await?;
    app.audit(Some(s.user_id), "totp_enabled", "").await;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /v1/me/totp/disable`: needs a current code.
///
/// # Errors
/// 400 `invalid_totp`, 409 not enabled.
pub async fn totp_disable(
    State(app): State<Arc<App>>,
    s: Session,
    Json(b): Json<Code>,
) -> ApiResult<StatusCode> {
    let c = app.conn().await?;
    let row = c
        .query_one(
            "SELECT totp_secret, totp_last_step FROM users WHERE id = $1",
            &[&s.user_id],
        )
        .await?;
    let secret: String = row.get::<_, Option<String>>(0).ok_or_else(|| {
        ApiError::new(
            StatusCode::CONFLICT,
            "totp_disabled",
            "two-factor sign-in is off",
        )
    })?;
    crate::totp::verify(&secret, &b.code, app.now(), row.get(1))
        .ok_or_else(|| ApiError::bad("invalid_totp", "the code is wrong or was already used"))?;
    c.execute(
        "UPDATE users SET totp_secret = NULL, totp_pending = NULL, totp_last_step = 0 WHERE id = $1",
        &[&s.user_id],
    )
    .await?;
    app.audit(Some(s.user_id), "totp_disabled", "").await;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/devices/{id}`: remove a device (signs it out).
///
/// # Errors
/// 401, 404.
pub async fn remove_device(
    State(app): State<Arc<App>>,
    s: Session,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let n = app
        .conn()
        .await?
        .execute(
            "DELETE FROM devices WHERE id = $1 AND user_id = $2",
            &[&id, &s.user_id],
        )
        .await?;
    if n == 0 {
        return Err(ApiError::not_found());
    }
    app.audit(Some(s.user_id), "device_removed", &id.to_string())
        .await;
    Ok(StatusCode::NO_CONTENT)
}
