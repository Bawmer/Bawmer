//! Paddle (default) and Stripe: webhooks, checkout links, cancel/resume.
//!
//! Webhooks are authenticated by HMAC-SHA256 over the timestamp and the raw
//! body (5-minute tolerance) and de-duplicated by event id. An event for an
//! unknown user is answered 409 *without* recording its id, so the provider
//! retries once the checkout link event has arrived.

use crate::auth::Session;
use crate::license::{LIFETIME_STATUS, LIFETIME_UNTIL};
use crate::{ApiError, ApiResult, App};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

/// Timestamp tolerance for webhook signatures.
pub const TOLERANCE_SECS: i64 = 300;

fn hmac_ok(secret: &str, signed: &[u8], hex_sig: &str) -> bool {
    let Ok(sig) = hex::decode(hex_sig.trim()) else {
        return false;
    };
    let Ok(mut mac) = Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(signed);
    mac.verify_slice(&sig).is_ok()
}

/// HMAC-SHA256 hex of `ts` + `sep` + `body` (fixtures and tests).
///
/// # Panics
/// Never (HMAC takes keys of any length).
pub fn sign(secret: &str, ts: i64, sep: char, body: &[u8]) -> String {
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()).expect("any key length");
    mac.update(format!("{ts}{sep}").as_bytes());
    mac.update(body);
    hex::encode(mac.finalize().into_bytes())
}

/// Check a signature header of comma/semicolon-separated `k=v` pairs.
fn verify(
    secret: &str,
    header: &str,
    body: &[u8],
    now: i64,
    ts_key: &str,
    sig_key: &str,
    sep: char,
) -> Result<(), &'static str> {
    let mut ts = None;
    let mut sigs = Vec::new();
    for part in header.split([';', ',']) {
        if let Some((k, v)) = part.trim().split_once('=') {
            if k == ts_key {
                ts = v.parse::<i64>().ok();
            } else if k == sig_key {
                sigs.push(v);
            }
        }
    }
    let ts = ts.ok_or("missing timestamp")?;
    if (now - ts).abs() > TOLERANCE_SECS {
        return Err("timestamp outside tolerance");
    }
    let mut signed = format!("{ts}{sep}").into_bytes();
    signed.extend_from_slice(body);
    if sigs.iter().any(|s| hmac_ok(secret, &signed, s)) {
        Ok(())
    } else {
        Err("bad signature")
    }
}

/// `Paddle-Signature: ts=…;h1=…` over `ts:body`.
///
/// # Errors
/// Why the signature is rejected.
pub fn verify_paddle(
    secret: &str,
    header: &str,
    body: &[u8],
    now: i64,
) -> Result<(), &'static str> {
    verify(secret, header, body, now, "ts", "h1", ':')
}

/// `Stripe-Signature: t=…,v1=…` over `t.body`.
///
/// # Errors
/// Why the signature is rejected.
pub fn verify_stripe(
    secret: &str,
    header: &str,
    body: &[u8],
    now: i64,
) -> Result<(), &'static str> {
    verify(secret, header, body, now, "t", "v1", '.')
}

/// RFC 3339 → Unix seconds.
fn rfc3339(v: &Value) -> Option<i64> {
    v.as_str()?
        .parse::<jiff::Timestamp>()
        .ok()
        .map(jiff::Timestamp::as_second)
}

/// A normalised subscription update.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Update {
    provider: &'static str,
    sub_id: String,
    customer: Option<String>,
    user_id: Option<i64>,
    status: String,
    /// `None` keeps the stored value.
    paid_until: Option<i64>,
    cancel_at_period_end: bool,
    /// Ended now (deleted / cancelled): cap `paid_until` at now.
    ended: bool,
}

fn user_id_of(v: &Value) -> Option<i64> {
    match v {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_i64(),
        _ => None,
    }
}

fn paddle_update(ev: &Value) -> Option<Update> {
    let d = &ev["data"];
    let status = d["status"].as_str()?.to_owned();
    Some(Update {
        provider: "paddle",
        sub_id: d["id"].as_str()?.to_owned(),
        customer: d["customer_id"].as_str().map(str::to_owned),
        user_id: user_id_of(&d["custom_data"]["user_id"]),
        paid_until: rfc3339(&d["current_billing_period"]["ends_at"]),
        cancel_at_period_end: d["scheduled_change"]["action"].as_str() == Some("cancel"),
        ended: matches!(status.as_str(), "canceled" | "paused"),
        status,
    })
}

fn stripe_update(ev: &Value) -> Option<Update> {
    let o = &ev["data"]["object"];
    let deleted = ev["type"].as_str() == Some("customer.subscription.deleted");
    let period_end = o["current_period_end"]
        .as_i64()
        .or_else(|| o["items"]["data"][0]["current_period_end"].as_i64());
    let status = if deleted {
        "canceled".to_owned()
    } else {
        o["status"].as_str()?.to_owned()
    };
    Some(Update {
        provider: "stripe",
        sub_id: o["id"].as_str()?.to_owned(),
        customer: o["customer"].as_str().map(str::to_owned),
        user_id: user_id_of(&o["metadata"]["user_id"]),
        paid_until: period_end,
        cancel_at_period_end: o["cancel_at_period_end"].as_bool().unwrap_or(false),
        ended: deleted || matches!(status.as_str(), "canceled" | "unpaid" | "paused"),
        status,
    })
}

/// Resolve the user for an update: explicit id, else an existing row for
/// the subscription or the customer.
async fn resolve_user(
    c: &impl deadpool_postgres::GenericClient,
    u: &Update,
) -> ApiResult<Option<i64>> {
    if let Some(id) = u.user_id {
        let exists = c
            .query_opt("SELECT 1 FROM users WHERE id = $1", &[&id])
            .await?
            .is_some();
        return Ok(exists.then_some(id));
    }
    let row = c
        .query_opt(
            "SELECT user_id FROM subscriptions WHERE provider = $1 AND (provider_subscription = $2 OR \
             ($3::text IS NOT NULL AND provider_customer = $3)) ORDER BY updated_at DESC LIMIT 1",
            &[&u.provider, &u.sub_id, &u.customer],
        )
        .await?;
    Ok(row.map(|r| r.get(0)))
}

async fn apply(
    c: &impl deadpool_postgres::GenericClient,
    u: &Update,
    uid: i64,
    now: i64,
) -> ApiResult<()> {
    let paid = u.paid_until.unwrap_or(0);
    c.execute(
        "INSERT INTO subscriptions (user_id, provider, provider_subscription, provider_customer, status, paid_until, \
         cancel_at_period_end, updated_at) \
         VALUES ($1, $2, $3, $4, $5, CASE WHEN $8::boolean THEN LEAST($6::bigint, $7::bigint) ELSE $6::bigint END, $9::boolean, $7::bigint) \
         ON CONFLICT (provider, provider_subscription) DO UPDATE SET \
           user_id = EXCLUDED.user_id, \
           provider_customer = COALESCE(EXCLUDED.provider_customer, subscriptions.provider_customer), \
           status = EXCLUDED.status, \
           paid_until = CASE WHEN $8::boolean THEN LEAST(GREATEST($6::bigint, subscriptions.paid_until), $7::bigint) \
                             WHEN $10::boolean THEN $6::bigint ELSE subscriptions.paid_until END, \
           cancel_at_period_end = EXCLUDED.cancel_at_period_end, \
           updated_at = EXCLUDED.updated_at",
        &[&uid, &u.provider, &u.sub_id, &u.customer, &u.status, &paid, &now, &u.ended, &u.cancel_at_period_end, &u.paid_until.is_some()],
    )
    .await?;
    Ok(())
}

/// Record a paid one-time Lifetime purchase (`key` = the provider's
/// payment id, so a refund can find it).
async fn grant_lifetime(
    c: &impl deadpool_postgres::GenericClient,
    provider: &str,
    key: &str,
    customer: Option<&str>,
    uid: i64,
    now: i64,
) -> ApiResult<()> {
    c.execute(
        "INSERT INTO subscriptions (user_id, provider, provider_subscription, provider_customer, status, paid_until, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT (provider, provider_subscription) DO NOTHING",
        &[&uid, &provider, &key, &customer, &LIFETIME_STATUS, &LIFETIME_UNTIL, &now],
    )
    .await?;
    Ok(())
}

/// Grant a Lifetime licence without a payment (`ss-api grant-lifetime`).
///
/// # Errors
/// 404 unknown email, database errors.
pub async fn grant_lifetime_manual(app: &App, email: &str) -> ApiResult<i64> {
    let c = app.conn().await?;
    let uid: i64 = c
        .query_opt(
            "SELECT id FROM users WHERE lower(email) = lower($1)",
            &[&email.trim()],
        )
        .await?
        .ok_or_else(ApiError::not_found)?
        .get(0);
    let now = app.now();
    grant_lifetime(&c, "manual", &format!("manual_{uid}"), None, uid, now).await?;
    app.audit(Some(uid), "lifetime_granted", "manual").await;
    Ok(uid)
}

/// Revoke a refunded Lifetime purchase; returns its user, if any.
async fn refund_lifetime(
    c: &impl deadpool_postgres::GenericClient,
    provider: &str,
    key: &str,
    now: i64,
) -> ApiResult<Option<i64>> {
    Ok(c
        .query_opt(
            "UPDATE subscriptions SET status = 'refunded', paid_until = LEAST(paid_until, $3), updated_at = $3 \
             WHERE provider = $1 AND provider_subscription = $2 AND status = $4 RETURNING user_id",
            &[&provider, &key, &now, &LIFETIME_STATUS],
        )
        .await?
        .map(|r| r.get(0)))
}

enum Outcome {
    Applied(i64),
    Ignored,
}

/// Whether the event was already processed (locks its id for this transaction).
async fn seen(
    tx: &deadpool_postgres::Transaction<'_>,
    provider: &str,
    event_id: &str,
) -> ApiResult<bool> {
    // A concurrent duplicate blocks on the insert below until the first commits.
    Ok(tx
        .query_opt(
            "SELECT 1 FROM webhook_events WHERE provider = $1 AND event_id = $2",
            &[&provider, &event_id],
        )
        .await?
        .is_some())
}

async fn finish(
    app: &App,
    tx: deadpool_postgres::Transaction<'_>,
    provider: &str,
    event_id: &str,
    out: Outcome,
) -> ApiResult<Json<Value>> {
    let n = tx
        .execute(
            "INSERT INTO webhook_events (provider, event_id, received_at) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
            &[&provider, &event_id, &app.now()],
        )
        .await?;
    if n == 0 {
        // Processed concurrently: drop this copy.
        tx.rollback().await?;
        return Ok(Json(json!({ "ok": true, "duplicate": true })));
    }
    tx.commit().await?;
    match out {
        Outcome::Applied(uid) => {
            app.audit(
                Some(uid),
                "subscription_event",
                &format!("{provider}:{event_id}"),
            )
            .await;
            Ok(Json(json!({ "ok": true })))
        }
        Outcome::Ignored => Ok(Json(json!({ "ok": true, "ignored": true }))),
    }
}

fn duplicate() -> Json<Value> {
    Json(json!({ "ok": true, "duplicate": true }))
}

fn unknown_user() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "unknown_user",
        "no account for this subscription yet; retry later",
    )
}

fn signature_error(provider: &str, why: &str) -> ApiError {
    eprintln!("{provider} webhook rejected: {why}");
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "bad_signature",
        "signature check failed",
    )
}

fn parse(body: &[u8]) -> ApiResult<Value> {
    serde_json::from_slice(body).map_err(|_| ApiError::bad("bad_json", "body is not JSON"))
}

/// Lifetime price (minor units) and currency a one-time payment must reach.
fn lifetime_price(app: &App) -> (i64, String) {
    (
        app.cfg
            .lifetime_price_minor
            .unwrap_or(crate::license::LIFETIME_PRICE_MINOR),
        app.cfg
            .lifetime_currency
            .clone()
            .unwrap_or_else(|| "EUR".into())
            .to_ascii_uppercase(),
    )
}

/// Audit D-01: a one-time payment grants Lifetime only if it is for the
/// Lifetime price (and, when configured, the Lifetime price id / payment
/// link). `custom_data` and `client_reference_id` are set in the buyer's
/// browser and prove nothing about what was paid for.
fn paddle_is_lifetime(app: &App, d: &Value) -> bool {
    let (min, cur) = lifetime_price(app);
    let total = d["details"]["totals"]["grand_total"]
        .as_str()
        .and_then(|t| t.parse::<i64>().ok())
        .or_else(|| d["details"]["totals"]["grand_total"].as_i64());
    let currency_ok = d["currency_code"]
        .as_str()
        .is_some_and(|c| c.eq_ignore_ascii_case(&cur));
    let price_ok = app.cfg.paddle_lifetime_price.as_deref().is_none_or(|want| {
        d["items"].as_array().is_some_and(|items| {
            items
                .iter()
                .any(|i| i["price"]["id"].as_str() == Some(want))
        })
    });
    d["status"].as_str() == Some("completed")
        && currency_ok
        && total.is_some_and(|t| t >= min)
        && price_ok
}

/// See [`paddle_is_lifetime`].
fn stripe_is_lifetime(app: &App, o: &Value) -> bool {
    let (min, cur) = lifetime_price(app);
    let link_ok = app
        .cfg
        .stripe_lifetime_payment_link
        .as_deref()
        .is_none_or(|want| o["payment_link"].as_str() == Some(want));
    o["payment_status"].as_str() == Some("paid")
        && o["currency"]
            .as_str()
            .is_some_and(|c| c.eq_ignore_ascii_case(&cur))
        && o["amount_total"].as_i64().is_some_and(|t| t >= min)
        && link_ok
}

/// `POST /v1/webhooks/paddle`.
///
/// # Errors
/// 400 signature/JSON, 409 unknown user (retry), 503 not configured.
pub async fn paddle_webhook(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let secret = app
        .cfg
        .paddle_webhook_secret
        .as_deref()
        .ok_or_else(ApiError::unavailable)?;
    let h = headers
        .get("paddle-signature")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    verify_paddle(secret, h, &body, app.now()).map_err(|w| signature_error("paddle", w))?;
    let ev = parse(&body)?;
    let id = ev["event_id"]
        .as_str()
        .ok_or_else(|| ApiError::bad("bad_event", "no event_id"))?
        .to_owned();
    let kind = ev["event_type"].as_str().unwrap_or("").to_owned();
    let now = app.now();
    let mut c = app.conn().await?;
    let tx = c.transaction().await?;
    if seen(&tx, "paddle", &id).await? {
        return Ok(duplicate());
    }
    let out = if kind.starts_with("subscription.") {
        let u = paddle_update(&ev)
            .ok_or_else(|| ApiError::bad("bad_event", "subscription fields missing"))?;
        let uid = resolve_user(&tx, &u).await?.ok_or_else(unknown_user)?;
        apply(&tx, &u, uid, now).await?;
        Outcome::Applied(uid)
    } else if kind == "transaction.completed"
        && ev["data"]["subscription_id"].is_null()
        && ev["data"]["custom_data"]["plan"].as_str() == Some("lifetime")
    {
        // One-time Lifetime purchase (no subscription behind it).
        let d = &ev["data"];
        let (Some(txn), Some(uid)) = (d["id"].as_str(), user_id_of(&d["custom_data"]["user_id"]))
        else {
            return finish(&app, tx, "paddle", &id, Outcome::Ignored).await;
        };
        if !paddle_is_lifetime(&app, d) {
            app.audit(Some(uid), "lifetime_rejected", &format!("paddle {txn}"))
                .await;
            return finish(&app, tx, "paddle", &id, Outcome::Ignored).await;
        }
        if tx
            .query_opt("SELECT 1 FROM users WHERE id = $1", &[&uid])
            .await?
            .is_none()
        {
            return Err(unknown_user());
        }
        grant_lifetime(&tx, "paddle", txn, d["customer_id"].as_str(), uid, now).await?;
        Outcome::Applied(uid)
    } else if kind.starts_with("adjustment.")
        && ev["data"]["action"].as_str() == Some("refund")
        && ev["data"]["status"].as_str() == Some("approved")
    {
        match ev["data"]["transaction_id"].as_str() {
            Some(txn) => match refund_lifetime(&tx, "paddle", txn, now).await? {
                Some(uid) => Outcome::Applied(uid),
                None => Outcome::Ignored,
            },
            None => Outcome::Ignored,
        }
    } else {
        Outcome::Ignored
    };
    finish(&app, tx, "paddle", &id, out).await
}

/// `POST /v1/webhooks/stripe`.
///
/// # Errors
/// 400 signature/JSON, 409 unknown user (retry), 503 not configured.
pub async fn stripe_webhook(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let secret = app
        .cfg
        .stripe_webhook_secret
        .as_deref()
        .ok_or_else(ApiError::unavailable)?;
    let h = headers
        .get("stripe-signature")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    verify_stripe(secret, h, &body, app.now()).map_err(|w| signature_error("stripe", w))?;
    let ev = parse(&body)?;
    let id = ev["id"]
        .as_str()
        .ok_or_else(|| ApiError::bad("bad_event", "no id"))?
        .to_owned();
    let kind = ev["type"].as_str().unwrap_or("").to_owned();
    let now = app.now();
    let mut c = app.conn().await?;
    let tx = c.transaction().await?;
    if seen(&tx, "stripe", &id).await? {
        return Ok(duplicate());
    }
    let out = match kind.as_str() {
        "checkout.session.completed"
            if ev["data"]["object"]["mode"].as_str() == Some("payment") =>
        {
            // One-time Lifetime purchase from the Lifetime payment link.
            let o = &ev["data"]["object"];
            let (Some(pi), Some(uid)) = (
                o["payment_intent"].as_str(),
                user_id_of(&o["client_reference_id"]),
            ) else {
                return finish(&app, tx, "stripe", &id, Outcome::Ignored).await;
            };
            if !stripe_is_lifetime(&app, o) {
                app.audit(Some(uid), "lifetime_rejected", &format!("stripe {pi}"))
                    .await;
                return finish(&app, tx, "stripe", &id, Outcome::Ignored).await;
            }
            if tx
                .query_opt("SELECT 1 FROM users WHERE id = $1", &[&uid])
                .await?
                .is_none()
            {
                return Err(unknown_user());
            }
            grant_lifetime(&tx, "stripe", pi, o["customer"].as_str(), uid, now).await?;
            Outcome::Applied(uid)
        }
        // Only a full refund revokes Lifetime (partial refunds are goodwill).
        "charge.refunded" if ev["data"]["object"]["refunded"].as_bool() == Some(true) => {
            match ev["data"]["object"]["payment_intent"].as_str() {
                Some(pi) => match refund_lifetime(&tx, "stripe", pi, now).await? {
                    Some(uid) => Outcome::Applied(uid),
                    None => Outcome::Ignored,
                },
                None => Outcome::Ignored,
            }
        }
        "checkout.session.completed" => {
            let o = &ev["data"]["object"];
            let (Some(sub), Some(uid)) = (
                o["subscription"].as_str(),
                user_id_of(&o["client_reference_id"]),
            ) else {
                return finish(&app, tx, "stripe", &id, Outcome::Ignored).await;
            };
            // Link the subscription to the user; the subscription events set the period.
            let u = Update {
                provider: "stripe",
                sub_id: sub.to_owned(),
                customer: o["customer"].as_str().map(str::to_owned),
                user_id: Some(uid),
                status: "incomplete".into(),
                paid_until: None,
                cancel_at_period_end: false,
                ended: false,
            };
            let uid = resolve_user(&tx, &u).await?.ok_or_else(unknown_user)?;
            tx.execute(
                "INSERT INTO subscriptions (user_id, provider, provider_subscription, provider_customer, status, updated_at) \
                 VALUES ($1, 'stripe', $2, $3, 'incomplete', $4) ON CONFLICT (provider, provider_subscription) \
                 DO UPDATE SET user_id = EXCLUDED.user_id, provider_customer = COALESCE(EXCLUDED.provider_customer, subscriptions.provider_customer)",
                &[&uid, &u.sub_id, &u.customer, &now],
            )
            .await?;
            Outcome::Applied(uid)
        }
        "customer.subscription.created"
        | "customer.subscription.updated"
        | "customer.subscription.deleted" => {
            let u = stripe_update(&ev)
                .ok_or_else(|| ApiError::bad("bad_event", "subscription fields missing"))?;
            let uid = resolve_user(&tx, &u).await?.ok_or_else(unknown_user)?;
            apply(&tx, &u, uid, now).await?;
            Outcome::Applied(uid)
        }
        _ => Outcome::Ignored,
    };
    finish(&app, tx, "stripe", &id, out).await
}

/// `POST /v1/checkout` body.
#[derive(Deserialize)]
pub struct Checkout {
    plan: String,
    #[serde(default)]
    provider: Option<String>,
}

fn urlenc(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// A checkout URL for `plan` (`monthly` | `yearly` | `lifetime`).
///
/// # Errors
/// 400 unknown plan, 503 billing not configured.
pub async fn checkout(
    State(app): State<Arc<App>>,
    s: Session,
    Json(b): Json<Checkout>,
) -> ApiResult<Json<Value>> {
    let stripe_link = match b.plan.as_str() {
        "monthly" => &app.cfg.stripe_links.0,
        "yearly" => &app.cfg.stripe_links.1,
        "lifetime" => &app.cfg.stripe_link_lifetime,
        _ => {
            return Err(ApiError::bad(
                "unknown_plan",
                "plan is monthly, yearly or lifetime",
            ))
        }
    };
    if b.plan == "lifetime" {
        let eff = crate::license::effective(&app.conn().await?, s.user_id, app.now()).await?;
        if eff.status == ss_core::entitlement::LicenseStatus::Lifetime {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "already_lifetime",
                "this account already has a Lifetime licence",
            ));
        }
    }
    let uid = s.user_id.to_string();
    let url = match (b.provider.as_deref(), &app.cfg.paddle_checkout, stripe_link) {
        (None | Some("paddle"), Some(t), _) => Some(
            t.replace("{user_id}", &uid)
                .replace("{email}", &urlenc(&s.email))
                .replace("{plan}", &b.plan),
        ),
        (None | Some("stripe"), _, Some(l)) => Some(format!(
            "{l}{}client_reference_id={uid}&prefilled_email={}",
            if l.contains('?') { '&' } else { '?' },
            urlenc(&s.email)
        )),
        _ => None,
    };
    match url {
        Some(url) => Ok(Json(json!({ "url": url }))),
        None if app.cfg.mock_billing => Ok(Json(json!({ "url": null, "mock": true }))),
        None => Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "billing_unconfigured",
            "purchases are not available right now",
        )),
    }
}

/// `POST /v1/mock/checkout`: complete a purchase without a provider (local
/// demo and tests; only with `SS_API_MOCK_BILLING=1`).
///
/// # Errors
/// 404 when disabled, 400 unknown plan.
pub async fn mock_checkout(
    State(app): State<Arc<App>>,
    s: Session,
    Json(b): Json<Checkout>,
) -> ApiResult<Json<Value>> {
    if !app.cfg.mock_billing {
        return Err(ApiError::not_found());
    }
    let now = app.now();
    let (status, until) = match b.plan.as_str() {
        "monthly" => ("active", now + 30 * 86_400),
        "yearly" => ("active", now + 365 * 86_400),
        "lifetime" => (LIFETIME_STATUS, LIFETIME_UNTIL),
        _ => {
            return Err(ApiError::bad(
                "unknown_plan",
                "plan is monthly, yearly or lifetime",
            ))
        }
    };
    let id = format!("mock_{}_{}", s.user_id, hex::encode(crate::random::<6>()));
    app.conn()
        .await?
        .execute(
            "INSERT INTO subscriptions (user_id, provider, provider_subscription, status, paid_until, updated_at) \
             VALUES ($1, 'mock', $2, $3, $4, $5)",
            &[&s.user_id, &id, &status, &until, &now],
        )
        .await?;
    app.audit(Some(s.user_id), "mock_checkout", &b.plan).await;
    Ok(Json(json!({ "ok": true, "subscription": id })))
}

async fn provider_call(app: &App, sub: &crate::license::Sub, cancel: bool) -> ApiResult<()> {
    let (url, auth, body, method): (String, String, Value, &str) = match sub.provider.as_str() {
        "mock" => return Ok(()),
        "paddle" => {
            let key = app
                .cfg
                .paddle_api_key
                .clone()
                .ok_or_else(ApiError::unavailable)?;
            let base = app.cfg.paddle_api_base.trim_end_matches('/');
            if cancel {
                (
                    format!("{base}/subscriptions/{}/cancel", sub.id),
                    key,
                    json!({ "effective_from": "next_billing_period" }),
                    "POST",
                )
            } else {
                (
                    format!("{base}/subscriptions/{}", sub.id),
                    key,
                    json!({ "scheduled_change": null }),
                    "PATCH",
                )
            }
        }
        "stripe" => {
            let key = app
                .cfg
                .stripe_api_key
                .clone()
                .ok_or_else(ApiError::unavailable)?;
            let base = app.cfg.stripe_api_base.trim_end_matches('/');
            (
                format!("{base}/v1/subscriptions/{}", sub.id),
                key,
                json!({ "cancel_at_period_end": cancel }),
                "FORM",
            )
        }
        _ => return Err(ApiError::unavailable()),
    };
    let res = tokio::task::spawn_blocking(move || {
        let agent = ureq::AgentBuilder::new()
            .timeout(std::time::Duration::from_secs(20))
            .build();
        let bearer = format!("Bearer {auth}");
        match method {
            "FORM" => agent.post(&url).set("Authorization", &bearer).send_form(&[(
                "cancel_at_period_end",
                if body["cancel_at_period_end"] == true {
                    "true"
                } else {
                    "false"
                },
            )]),
            m => agent
                .request(m, &url)
                .set("Authorization", &bearer)
                .set("Content-Type", "application/json")
                .send_string(&body.to_string()),
        }
        .map(|_| ())
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| ApiError::unavailable())?;
    res.map_err(|e| {
        eprintln!("billing provider: {e}");
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "provider_error",
            "the payment provider did not accept the change; try again",
        )
    })
}

async fn set_renewal(app: &App, s: &Session, cancel: bool) -> ApiResult<Json<Value>> {
    let now = app.now();
    let eff = crate::license::effective(&app.conn().await?, s.user_id, now).await?;
    let sub = eff
        .sub
        .filter(|x| x.paid_until > now && x.status != LIFETIME_STATUS)
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::CONFLICT,
                "no_subscription",
                "there is no running subscription",
            )
        })?;
    provider_call(app, &sub, cancel).await?;
    app.conn()
        .await?
        .execute(
            "UPDATE subscriptions SET cancel_at_period_end = $1, updated_at = $2 WHERE provider = $3 AND provider_subscription = $4",
            &[&cancel, &now, &sub.provider, &sub.id],
        )
        .await?;
    app.audit(
        Some(s.user_id),
        if cancel {
            "subscription_cancel"
        } else {
            "subscription_resume"
        },
        &sub.provider,
    )
    .await;
    Ok(Json(
        json!({ "ok": true, "paid_until": sub.paid_until, "cancel_at_period_end": cancel }),
    ))
}

/// `POST /v1/subscription/cancel`: stop renewal at the end of the period.
///
/// # Errors
/// 409 none running, 502 provider refused, 503 not configured.
pub async fn cancel(State(app): State<Arc<App>>, s: Session) -> ApiResult<Json<Value>> {
    set_renewal(&app, &s, true).await
}

/// `POST /v1/subscription/resume`: undo a scheduled cancellation.
///
/// # Errors
/// As [`cancel`].
pub async fn resume(State(app): State<Arc<App>>, s: Session) -> ApiResult<Json<Value>> {
    set_renewal(&app, &s, false).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures() {
        let body = br#"{"a":1}"#;
        let h = format!("ts=1000;h1={}", sign("s", 1000, ':', body));
        assert_eq!(verify_paddle("s", &h, body, 1100), Ok(()));
        assert_eq!(
            verify_paddle("s", &h, body, 1400),
            Err("timestamp outside tolerance")
        );
        assert_eq!(verify_paddle("x", &h, body, 1000), Err("bad signature"));
        assert_eq!(verify_paddle("s", &h, b"{}", 1000), Err("bad signature"));
        assert_eq!(
            verify_paddle("s", "h1=00", body, 1000),
            Err("missing timestamp")
        );
        let h = format!("t=1000,v1=00,v1={}", sign("w", 1000, '.', body));
        assert_eq!(
            verify_stripe("w", &h, body, 1000),
            Ok(()),
            "any v1 may match (secret rotation)"
        );
        assert_eq!(
            verify_stripe("w", "t=1000,v1=zz", body, 1000),
            Err("bad signature")
        );
    }

    #[test]
    fn parse_events() {
        let p = json!({"event_type":"subscription.updated","data":{"id":"sub_1","status":"active","customer_id":"ctm_1",
            "custom_data":{"user_id":"7"},"current_billing_period":{"ends_at":"2027-01-01T00:00:00Z"},
            "scheduled_change":{"action":"cancel"}}});
        let u = paddle_update(&p).unwrap();
        assert_eq!(
            (u.user_id, u.paid_until, u.cancel_at_period_end, u.ended),
            (Some(7), Some(1_798_761_600), true, false)
        );
        let s = json!({"type":"customer.subscription.deleted","data":{"object":{"id":"sub_2","status":"active","customer":"cus_1",
            "metadata":{"user_id":3},"items":{"data":[{"current_period_end":5}]}}}});
        let u = stripe_update(&s).unwrap();
        assert_eq!(
            (u.status.as_str(), u.ended, u.paid_until, u.user_id),
            ("canceled", true, Some(5), Some(3))
        );
        assert_eq!(paddle_update(&json!({})), None);
        assert_eq!(urlenc("a+b@x.de"), "a%2Bb%40x.de");
    }
}
