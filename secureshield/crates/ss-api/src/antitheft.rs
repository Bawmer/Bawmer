//! Anti-theft commands (master spec §3.9; ADR-0017): remote lock, locate,
//! siren and wipe for a lost phone.
//!
//! The server only stores and relays. A command carries
//! `mac = HMAC-SHA256(cmd_key, "ss-cmd-v1|device|kind|nonce|issued_at|message")`
//! where `cmd_key = HMAC(sync_key, "antitheft-v1")` is derived from the
//! password on the sender's side; the phone verifies it with its own copy of
//! the sync key. A leaked database or a compromised server therefore cannot
//! lock or wipe anyone's phone. Results (a location) come back encrypted with
//! the sync key; the server keeps them for 24 hours.

use crate::auth::Session;
use crate::{ApiError, ApiResult, App};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

/// Command kinds.
pub const KINDS: &[&str] = &["lock", "locate", "siren", "wipe"];
/// Largest result blob (bytes, after base64 decoding).
pub const MAX_RESULT: usize = 4096;
const MAX_MESSAGE: usize = 200;
const SKEW: i64 = 600;

/// A command as sent by the console, `ssctl` or the app.
#[derive(Deserialize)]
pub struct NewCommand {
    kind: String,
    nonce: String,
    issued_at: i64,
    #[serde(default)]
    message: String,
    mac: String,
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `POST /v1/devices/{id}/commands`: queue a command for one of the user's
/// devices (console or device session).
///
/// # Errors
/// 400 invalid fields, 404 unknown device, 429.
pub async fn send(
    State(app): State<Arc<App>>,
    s: Session,
    Path(device): Path<i64>,
    Json(cmd): Json<NewCommand>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let now = app.now();
    if !KINDS.contains(&cmd.kind.as_str()) {
        return Err(ApiError::bad(
            "invalid_kind",
            "kind must be lock, locate, siren or wipe",
        ));
    }
    if !is_hex(&cmd.nonce, 32) || !is_hex(&cmd.mac, 64) {
        return Err(ApiError::bad("invalid_command", "nonce or mac malformed"));
    }
    if (cmd.issued_at - now).abs() > SKEW {
        return Err(ApiError::bad(
            "clock_skew",
            "the command time is off by more than 10 minutes",
        ));
    }
    if cmd.message.chars().count() > MAX_MESSAGE || cmd.message.chars().any(char::is_control) {
        return Err(ApiError::bad(
            "invalid_message",
            "message: up to 200 characters, one line",
        ));
    }
    if !app
        .limiter
        .hit(&format!("cmd:{}", s.user_id), 30, 3600, now)
    {
        return Err(ApiError::too_many());
    }
    let c = app.conn().await?;
    if c.query_opt(
        "SELECT 1 FROM devices WHERE id = $1 AND user_id = $2",
        &[&device, &s.user_id],
    )
    .await?
    .is_none()
    {
        return Err(ApiError::not_found());
    }
    let payload = json!({
        "nonce": cmd.nonce.to_ascii_lowercase(),
        "issued_at": cmd.issued_at,
        "message": cmd.message,
        "mac": cmd.mac.to_ascii_lowercase(),
    });
    let id: i64 = c
        .query_one(
            "INSERT INTO device_commands (user_id, device_id, kind, payload, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $5) RETURNING id",
            &[&s.user_id, &device, &cmd.kind, &payload, &now],
        )
        .await?
        .get(0);
    app.audit(
        Some(s.user_id),
        "command_sent",
        &format!("{} → {device}", cmd.kind),
    )
    .await;
    Ok((StatusCode::CREATED, Json(json!({ "id": id }))))
}

fn row_json(r: &tokio_postgres::Row, with_payload: bool) -> Value {
    let result: Option<Vec<u8>> = r.get("result");
    let mut v = json!({
        "id": r.get::<_, i64>("id"),
        "device_id": r.get::<_, i64>("device_id"),
        "kind": r.get::<_, String>("kind"),
        "status": r.get::<_, String>("status"),
        "created_at": r.get::<_, i64>("created_at"),
        "updated_at": r.get::<_, i64>("updated_at"),
        "result": result.map(|b| data_encoding::BASE64.encode(&b)),
    });
    if with_payload {
        let p: Value = r.get("payload");
        for k in ["nonce", "issued_at", "message", "mac"] {
            v[k] = p[k].clone();
        }
    }
    v
}

/// `GET /v1/devices/{id}/commands`: the last 20 commands for a device, with
/// status and (encrypted) results.
///
/// # Errors
/// 404 unknown device.
pub async fn list(
    State(app): State<Arc<App>>,
    s: Session,
    Path(device): Path<i64>,
) -> ApiResult<Json<Value>> {
    let rows = app
        .conn()
        .await?
        .query(
            "SELECT id, device_id, kind, payload, status, result, created_at, updated_at FROM device_commands \
             WHERE device_id = $1 AND user_id = $2 ORDER BY id DESC LIMIT 20",
            &[&device, &s.user_id],
        )
        .await?;
    Ok(Json(json!({
        "commands": rows.iter().map(|r| row_json(r, false)).collect::<Vec<_>>()
    })))
}

/// `GET /v1/device/commands`: pending commands for the calling device; they
/// are marked delivered.
///
/// # Errors
/// 403 for console sessions.
pub async fn pending(State(app): State<Arc<App>>, s: Session) -> ApiResult<Json<Value>> {
    if s.console {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "console_session",
            "device only",
        ));
    }
    let now = app.now();
    let rows = app
        .conn()
        .await?
        .query(
            "UPDATE device_commands SET status = 'delivered', updated_at = $2 \
             WHERE id IN (SELECT id FROM device_commands WHERE device_id = $1 AND status IN ('pending', 'delivered') \
                          ORDER BY id LIMIT 10) \
             RETURNING id, device_id, kind, payload, status, result, created_at, updated_at",
            &[&s.device_id, &now],
        )
        .await?;
    let mut cmds: Vec<Value> = rows.iter().map(|r| row_json(r, true)).collect();
    cmds.sort_by_key(|c| c["id"].as_i64());
    Ok(Json(json!({ "commands": cmds })))
}

/// Result of a command.
#[derive(Deserialize)]
pub struct Report {
    status: String,
    #[serde(default)]
    result: Option<String>,
}

/// `POST /v1/device/commands/{id}`: the device reports `done`, `rejected`
/// (authentication failed) or `failed`, with an optional sealed result.
///
/// # Errors
/// 400, 404, 413.
pub async fn report(
    State(app): State<Arc<App>>,
    s: Session,
    Path(id): Path<i64>,
    Json(r): Json<Report>,
) -> ApiResult<StatusCode> {
    if s.console {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "console_session",
            "device only",
        ));
    }
    if !["done", "rejected", "failed"].contains(&r.status.as_str()) {
        return Err(ApiError::bad(
            "invalid_status",
            "status must be done, rejected or failed",
        ));
    }
    let blob = match &r.result {
        Some(b) => {
            let b = data_encoding::BASE64
                .decode(b.as_bytes())
                .map_err(|_| ApiError::bad("invalid_result", "result must be base64"))?;
            if b.len() > MAX_RESULT {
                return Err(ApiError::new(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "too_large",
                    "result too large",
                ));
            }
            Some(b)
        }
        None => None,
    };
    let n = app
        .conn()
        .await?
        .execute(
            // A finished command stays finished: a later report cannot replace a
            // "done" location or turn a "rejected" forgery into "done".
            "UPDATE device_commands SET status = $1, result = $2, updated_at = $3 \
             WHERE id = $4 AND device_id = $5 AND status IN ('pending', 'delivered')",
            &[&r.status, &blob, &app.now(), &id, &s.device_id],
        )
        .await?;
    if n == 0 {
        return Err(ApiError::not_found());
    }
    Ok(StatusCode::NO_CONTENT)
}
