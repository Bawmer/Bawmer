//! # ss-api — SecureShield account backend (master spec §3.10, §4; ADR-0016)
//!
//! An HTTP/JSON service over PostgreSQL:
//!
//! * [`auth`] — accounts, sessions, TOTP 2FA, devices, account deletion.
//!   The client never sends the password: it derives a key with Argon2id
//!   and sends only an *auth key* derived from it; the server stores an
//!   Argon2id hash of that. The same client key derives the E2E sync key,
//!   which the server never sees.
//! * [`license`] — effective tier (shared [`ss_core::entitlement`] rules),
//!   trial start, Ed25519-signed license tokens, plan table.
//! * [`billing`] — Paddle (default) and Stripe webhooks with signature,
//!   timestamp and replay checks; checkout links; cancel/resume.
//! * [`reputation`] — cloud hash reputation (Bloom filter in front of an
//!   indexed table) and k-anonymous breach lookups.
//! * [`telemetry`] — opt-in anonymous events through a queue table and a
//!   worker; 90-day retention.
//! * [`sync`] — storage of E2E-encrypted documents with optimistic
//!   concurrency.
//!
//! TLS terminates in front of the service (Caddy in `backend/docker-compose.yml`).

pub mod antitheft;
pub mod auth;
pub mod billing;
pub mod console;
pub mod db;
pub mod definitions;
pub mod license;
pub mod ratelimit;
pub mod reputation;
pub mod sync;
pub mod telemetry;
pub mod totp;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

/// Service configuration (12-factor: environment variables, see [`Config::from_env`]).
#[derive(Debug, Clone, Default)]
pub struct Config {
    /// `postgres://…` URL.
    pub database_url: String,
    /// Listen address.
    pub listen: String,
    /// Hex Ed25519 seed for license tokens.
    pub license_seed_hex: String,
    /// Paddle webhook secret.
    pub paddle_webhook_secret: Option<String>,
    /// Stripe webhook signing secret (`whsec_…`).
    pub stripe_webhook_secret: Option<String>,
    /// Paddle API key (cancel/resume).
    pub paddle_api_key: Option<String>,
    /// Stripe secret key (cancel/resume).
    pub stripe_api_key: Option<String>,
    /// Paddle API base URL.
    pub paddle_api_base: String,
    /// Stripe API base URL.
    pub stripe_api_base: String,
    /// Paddle checkout URL template (`{user_id}`, `{email}`, `{plan}`).
    pub paddle_checkout: Option<String>,
    /// Stripe payment links per plan: (monthly, yearly).
    pub stripe_links: (Option<String>, Option<String>),
    /// JSON file with the VPN gateway list served (signed) at
    /// `/v1/vpn/directory`.
    pub vpn_directory: Option<String>,
    /// Folder with the signed virus-definition repository (`ssctl sigdb
    /// publish`), mirrored at `/v1/definitions/…` for automatic updates.
    pub definitions_dir: Option<String>,
    /// Stripe payment link for the one-time Lifetime plan.
    pub stripe_link_lifetime: Option<String>,
    /// Stripe payment link id (`plink_…`) a Lifetime payment must come from.
    pub stripe_lifetime_payment_link: Option<String>,
    /// Paddle price id (`pri_…`) a Lifetime transaction must contain.
    pub paddle_lifetime_price: Option<String>,
    /// Minimum Lifetime payment in minor units (default 14 999).
    pub lifetime_price_minor: Option<i64>,
    /// Lifetime currency, ISO 4217 (default `EUR`).
    pub lifetime_currency: Option<String>,
    /// Allow the mock checkout (local demo, tests).
    pub mock_billing: bool,
    /// Take the client address from `X-Forwarded-For` (behind the proxy).
    pub trust_proxy: bool,
}

fn env(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.is_empty())
}

impl Config {
    /// From `SS_API_*` environment variables.
    ///
    /// # Errors
    /// Missing database URL or license key.
    pub fn from_env() -> Result<Self, String> {
        let seed = match (env("SS_API_LICENSE_SEED"), env("SS_API_LICENSE_SEED_FILE")) {
            (Some(s), _) => s,
            (None, Some(f)) => std::fs::read_to_string(&f)
                .map_err(|e| format!("{f}: {e}"))?
                .trim()
                .to_owned(),
            (None, None) => return Err("SS_API_LICENSE_SEED_FILE is not set".into()),
        };
        Ok(Self {
            database_url: env("SS_API_DATABASE_URL").ok_or("SS_API_DATABASE_URL is not set")?,
            listen: env("SS_API_LISTEN").unwrap_or_else(|| "127.0.0.1:8080".into()),
            license_seed_hex: seed,
            paddle_webhook_secret: env("SS_API_PADDLE_WEBHOOK_SECRET"),
            stripe_webhook_secret: env("SS_API_STRIPE_WEBHOOK_SECRET"),
            paddle_api_key: env("SS_API_PADDLE_API_KEY"),
            stripe_api_key: env("SS_API_STRIPE_API_KEY"),
            paddle_api_base: env("SS_API_PADDLE_API_BASE")
                .unwrap_or_else(|| "https://api.paddle.com".into()),
            stripe_api_base: env("SS_API_STRIPE_API_BASE")
                .unwrap_or_else(|| "https://api.stripe.com".into()),
            paddle_checkout: env("SS_API_PADDLE_CHECKOUT_URL"),
            stripe_links: (
                env("SS_API_STRIPE_LINK_MONTHLY"),
                env("SS_API_STRIPE_LINK_YEARLY"),
            ),
            stripe_link_lifetime: env("SS_API_STRIPE_LINK_LIFETIME"),
            stripe_lifetime_payment_link: env("SS_API_STRIPE_LIFETIME_PAYMENT_LINK"),
            paddle_lifetime_price: env("SS_API_PADDLE_LIFETIME_PRICE"),
            lifetime_price_minor: env("SS_API_LIFETIME_PRICE_MINOR")
                .map(|v| {
                    v.parse()
                        .map_err(|_| "SS_API_LIFETIME_PRICE_MINOR must be a number")
                })
                .transpose()?,
            lifetime_currency: env("SS_API_LIFETIME_CURRENCY"),
            vpn_directory: env("SS_API_VPN_DIRECTORY"),
            definitions_dir: env("SS_API_DEFINITIONS_DIR"),
            mock_billing: env("SS_API_MOCK_BILLING").is_some_and(|v| v == "1"),
            trust_proxy: env("SS_API_TRUST_PROXY").is_some_and(|v| v == "1"),
        })
    }
}

/// Shared state.
pub struct App {
    /// Configuration.
    pub cfg: Config,
    /// Database pool.
    pub db: deadpool_postgres::Pool,
    /// License signing key.
    pub license_key: license::Key,
    /// Rate limiter.
    pub limiter: ratelimit::Limiter,
    /// Bloom filter of known hashes.
    pub bloom: std::sync::RwLock<Arc<reputation::Bloom>>,
    /// Test clock offset (seconds).
    clock_offset: AtomicI64,
}

impl App {
    /// Build the state (connects lazily).
    ///
    /// # Errors
    /// Bad database URL or license key.
    pub fn new(cfg: Config) -> Result<Arc<Self>, String> {
        let db = db::pool(&cfg.database_url)?;
        let license_key = license::Key::from_hex(&cfg.license_seed_hex)?;
        Ok(Arc::new(Self {
            cfg,
            db,
            license_key,
            limiter: ratelimit::Limiter::default(),
            bloom: std::sync::RwLock::new(Arc::new(reputation::Bloom::new(1))),
            clock_offset: AtomicI64::new(0),
        }))
    }

    /// Unix seconds now.
    pub fn now(&self) -> i64 {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
        t + self.clock_offset.load(Ordering::Relaxed)
    }

    /// Move the clock (tests and local demos only).
    pub fn advance_clock(&self, secs: i64) {
        self.clock_offset.fetch_add(secs, Ordering::Relaxed);
    }

    /// A pooled connection.
    ///
    /// # Errors
    /// Pool exhausted or database down.
    pub async fn conn(&self) -> Result<deadpool_postgres::Object, ApiError> {
        self.db.get().await.map_err(|e| {
            eprintln!("db pool: {e}");
            ApiError::unavailable()
        })
    }

    /// Record an audit event (failures are logged, not fatal).
    pub async fn audit(&self, user: Option<i64>, action: &str, detail: &str) {
        if let Ok(c) = self.conn().await {
            if let Err(e) = c
                .execute(
                    "INSERT INTO audit_log (ts, user_id, action, detail) VALUES ($1, $2, $3, $4)",
                    &[&self.now(), &user, &action, &detail],
                )
                .await
            {
                eprintln!("audit: {e}");
            }
        }
    }
}

/// API error: HTTP status, stable code and a human message.
#[derive(Debug)]
pub struct ApiError {
    /// HTTP status.
    pub status: StatusCode,
    /// Stable machine-readable code.
    pub code: &'static str,
    /// Message.
    pub message: String,
    /// Extra JSON fields.
    pub extra: Option<serde_json::Value>,
}

impl ApiError {
    /// New error.
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            extra: None,
        }
    }

    /// 400.
    pub fn bad(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, code, message)
    }

    /// 401 without a valid session.
    pub fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "unauthorized", "sign in first")
    }

    /// 403 for a Premium feature.
    pub fn premium() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "premium_required",
            "this needs Premium or the trial",
        )
    }

    /// 404.
    pub fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", "not found")
    }

    /// 429.
    pub fn too_many() -> Self {
        Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "too many attempts; try again later",
        )
    }

    /// 503.
    pub fn unavailable() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "service temporarily unavailable",
        )
    }

    /// Attach extra fields.
    #[must_use]
    pub fn with(mut self, extra: serde_json::Value) -> Self {
        self.extra = Some(extra);
        self
    }
}

impl From<tokio_postgres::Error> for ApiError {
    fn from(e: tokio_postgres::Error) -> Self {
        match e.as_db_error() {
            Some(d) => eprintln!("db: {} ({})", d.message(), d.code().code()),
            None => eprintln!("db: {e}"),
        }
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "internal error",
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut body = serde_json::json!({ "error": self.code, "message": self.message });
        if let (Some(serde_json::Value::Object(extra)), Some(obj)) =
            (self.extra, body.as_object_mut())
        {
            obj.extend(extra);
        }
        (self.status, Json(body)).into_response()
    }
}

/// Handler result.
pub type ApiResult<T> = Result<T, ApiError>;

/// The router with every endpoint.
pub fn router(app: Arc<App>) -> axum::Router {
    use axum::routing::{delete, get, post};
    axum::Router::new()
        .route("/healthz", get(health))
        .route("/v1/accounts", post(auth::register))
        .route("/v1/sessions", post(auth::login).delete(auth::logout))
        .route("/v1/me", get(auth::me).delete(auth::delete_account))
        .route("/v1/me/password", post(auth::change_password))
        .route("/v1/me/totp/setup", post(auth::totp_setup))
        .route("/v1/me/totp/confirm", post(auth::totp_confirm))
        .route("/v1/me/totp/disable", post(auth::totp_disable))
        .route("/v1/devices/{id}", delete(auth::remove_device))
        .route(
            "/v1/devices/{id}/commands",
            get(antitheft::list).post(antitheft::send),
        )
        .route("/v1/device/commands", get(antitheft::pending))
        .route("/v1/device/commands/{id}", post(antitheft::report))
        .route("/v1/console/sessions", post(auth::console_login))
        .route("/console", get(console::page))
        .route("/console/{file}", get(console::asset))
        .route("/v1/license", get(license::get_license))
        .route("/v1/vpn/directory", get(license::vpn_directory))
        .route("/v1/definitions/{*path}", get(definitions::file))
        .route("/v1/license/key", get(license::public_key))
        .route("/v1/trial", post(license::start_trial))
        .route("/v1/plans", get(license::plans))
        .route("/v1/checkout", post(billing::checkout))
        .route("/v1/subscription/cancel", post(billing::cancel))
        .route("/v1/subscription/resume", post(billing::resume))
        .route("/v1/mock/checkout", post(billing::mock_checkout))
        .route("/v1/webhooks/paddle", post(billing::paddle_webhook))
        .route("/v1/webhooks/stripe", post(billing::stripe_webhook))
        .route("/v1/reputation", post(reputation::lookup))
        .route("/v1/breach/range", post(reputation::breach_range))
        .route("/v1/telemetry", post(telemetry::ingest))
        .route("/v1/sync/{kind}", get(sync::get_doc).put(sync::put_doc))
        .layer(axum::extract::DefaultBodyLimit::max(512 * 1024))
        .with_state(app)
}

async fn health(
    axum::extract::State(app): axum::extract::State<Arc<App>>,
) -> ApiResult<Json<serde_json::Value>> {
    let c = app.conn().await?;
    c.query_one("SELECT 1", &[]).await?;
    Ok(Json(
        serde_json::json!({ "ok": true, "version": env!("CARGO_PKG_VERSION") }),
    ))
}

/// Background jobs: telemetry worker, Bloom refresh, retention purges.
pub fn spawn_background(app: &Arc<App>) {
    let a = app.clone();
    tokio::spawn(async move {
        let mut tick: u64 = 0;
        loop {
            if tick.is_multiple_of(30) {
                if let Err(e) = reputation::refresh_bloom(&a).await {
                    eprintln!("bloom refresh: {}", e.message);
                }
            }
            if let Err(e) = telemetry::drain(&a, 500).await {
                eprintln!("telemetry worker: {}", e.message);
            }
            if tick.is_multiple_of(360) {
                if let Err(e) = db::purge(&a).await {
                    eprintln!("purge: {}", e.message);
                }
            }
            tick += 1;
            tokio::time::sleep(std::time::Duration::from_secs(10)).await;
        }
    });
}

/// Serve until Ctrl+C / SIGTERM.
///
/// # Errors
/// Bind failure.
pub async fn serve(app: Arc<App>) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(&app.cfg.listen).await?;
    eprintln!("ss-api listening on {}", listener.local_addr()?);
    spawn_background(&app);
    axum::serve(
        listener,
        router(app).into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
}

/// Random bytes.
///
/// # Panics
/// If the OS random number generator fails (no safe way to continue).
pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).expect("OS random number generator");
    b
}
