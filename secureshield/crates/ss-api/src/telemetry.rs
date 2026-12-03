//! Opt-in anonymous telemetry: validated, queued, moved to the events table
//! by a worker, kept 90 days. No IP addresses or account ids are stored;
//! the install id is random and rotated monthly by the client.

use crate::auth::ClientIp;
use crate::{ApiError, ApiResult, App};
use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

/// Accepted event names.
pub const EVENTS: &[&str] = &[
    "app_start",
    "scan_completed",
    "threat_blocked",
    "vpn_connected",
    "feature_used",
    "update_installed",
    "license_changed",
    "crash",
];
/// Most events per request.
pub const MAX_EVENTS: usize = 50;

/// `POST /v1/telemetry` body.
#[derive(Deserialize)]
pub struct Batch {
    install_id: String,
    day: String,
    events: Vec<Event>,
}

/// One event.
#[derive(Deserialize)]
pub struct Event {
    event: String,
    #[serde(default)]
    props: serde_json::Map<String, Value>,
}

fn valid_props(p: &serde_json::Map<String, Value>) -> bool {
    p.len() <= 8
        && p.iter().all(|(k, v)| {
            k.len() <= 32
                && k.bytes()
                    .all(|b| b.is_ascii_lowercase() || b == b'_' || b.is_ascii_digit())
                && match v {
                    Value::Bool(_) | Value::Number(_) | Value::Null => true,
                    Value::String(s) => s.len() <= 64,
                    _ => false,
                }
        })
}

/// Validate and queue a batch.
///
/// # Errors
/// 400 invalid, 429.
pub async fn ingest(
    State(app): State<Arc<App>>,
    ClientIp(ip): ClientIp,
    Json(b): Json<Batch>,
) -> ApiResult<StatusCode> {
    let now = app.now();
    if !app.limiter.hit(&format!("tel:{ip}"), 60, 3600, now) {
        return Err(ApiError::too_many());
    }
    if b.install_id.len() != 32 || !b.install_id.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(ApiError::bad(
            "invalid_install_id",
            "install_id is 32 hex characters",
        ));
    }
    let day: jiff::civil::Date = b
        .day
        .parse()
        .map_err(|_| ApiError::bad("invalid_day", "day is YYYY-MM-DD"))?;
    let today = jiff::Timestamp::from_second(now)
        .map_err(|_| ApiError::unavailable())?
        .to_zoned(jiff::tz::TimeZone::UTC)
        .date();
    let diff = (today - day).get_days().abs();
    if diff > 2 {
        return Err(ApiError::bad("invalid_day", "day is too far from today"));
    }
    if b.events.is_empty() || b.events.len() > MAX_EVENTS {
        return Err(ApiError::bad(
            "invalid_events",
            format!("1 to {MAX_EVENTS} events"),
        ));
    }
    for e in &b.events {
        if !EVENTS.contains(&e.event.as_str()) || !valid_props(&e.props) {
            return Err(ApiError::bad(
                "invalid_event",
                format!("event {:?} or its properties are not accepted", e.event),
            ));
        }
    }
    let payload = json!({
        "install_id": b.install_id.to_ascii_lowercase(),
        "day": day.to_string(),
        "events": b.events.iter().map(|e| json!({ "event": e.event, "props": e.props })).collect::<Vec<_>>(),
    });
    app.conn()
        .await?
        .execute(
            "INSERT INTO telemetry_queue (received_at, payload) VALUES ($1, $2)",
            &[&now, &payload],
        )
        .await?;
    Ok(StatusCode::ACCEPTED)
}

/// Move up to `n` queued batches into `telemetry_events` (safe to run on
/// several workers: rows are claimed with `SKIP LOCKED`). Returns events written.
///
/// # Errors
/// Database errors.
pub async fn drain(app: &Arc<App>, n: i64) -> ApiResult<u64> {
    let mut c = app.conn().await?;
    let tx = c.transaction().await?;
    let rows = tx
        .query(
            "DELETE FROM telemetry_queue WHERE id IN \
             (SELECT id FROM telemetry_queue ORDER BY id LIMIT $1 FOR UPDATE SKIP LOCKED) RETURNING payload",
            &[&n],
        )
        .await?;
    let mut written = 0;
    for r in &rows {
        let p: Value = r.get(0);
        let (Some(install), Some(day)) = (p["install_id"].as_str(), p["day"].as_str()) else {
            continue;
        };
        for e in p["events"].as_array().into_iter().flatten() {
            written += tx
                .execute(
                    "INSERT INTO telemetry_events (day, install_id, event, props) VALUES ($1::text::date, $2, $3, $4)",
                    &[&day, &install, &e["event"].as_str().unwrap_or(""), &e["props"]],
                )
                .await?;
        }
    }
    tx.commit().await?;
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn props() {
        let ok: serde_json::Map<String, Value> =
            serde_json::from_str(r#"{"layer":"ml","ms":12,"ok":true}"#).unwrap();
        assert!(valid_props(&ok));
        let nested: serde_json::Map<String, Value> =
            serde_json::from_str(r#"{"a":{"b":1}}"#).unwrap();
        assert!(!valid_props(&nested));
        let upper: serde_json::Map<String, Value> =
            serde_json::from_str(r#"{"Path":"x"}"#).unwrap();
        assert!(!valid_props(&upper));
        let long: serde_json::Map<String, Value> =
            serde_json::from_value(json!({ "s": "x".repeat(65) })).unwrap();
        assert!(!valid_props(&long));
    }
}
