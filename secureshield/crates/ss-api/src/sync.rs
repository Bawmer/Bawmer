//! Storage for end-to-end encrypted sync documents (settings, exclusions,
//! monitored e-mail addresses). The server stores opaque ciphertext with a
//! version number; writers send the version they started from and get 409
//! on a conflict.

use crate::auth::Session;
use crate::{ApiError, ApiResult, App};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use data_encoding::BASE64;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

/// Document kinds.
pub const KINDS: &[&str] = &["settings", "exclusions", "breach_emails"];
/// Largest ciphertext.
pub const MAX_BYTES: usize = 256 * 1024;

fn kind(k: &str) -> ApiResult<&str> {
    KINDS
        .iter()
        .find(|x| **x == k)
        .copied()
        .ok_or_else(ApiError::not_found)
}

/// `GET /v1/sync/{kind}`.
///
/// # Errors
/// 401, 403, 404 (no document yet).
pub async fn get_doc(
    State(app): State<Arc<App>>,
    s: Session,
    Path(k): Path<String>,
) -> ApiResult<Json<Value>> {
    let k = kind(&k)?;
    crate::license::require(&app, &s, ss_core::entitlement::Feature::MultiDevice).await?;
    let row = app
        .conn()
        .await?
        .query_opt(
            "SELECT version, ciphertext, updated_at FROM sync_docs WHERE user_id = $1 AND kind = $2",
            &[&s.user_id, &k],
        )
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(json!({
        "kind": k,
        "version": row.get::<_, i64>(0),
        "ciphertext": BASE64.encode(row.get::<_, &[u8]>(1)),
        "updated_at": row.get::<_, i64>(2),
    })))
}

/// `PUT /v1/sync/{kind}` body.
#[derive(Deserialize)]
pub struct Put {
    /// Version the client started from (0 = new).
    base_version: i64,
    /// Base64 ciphertext.
    ciphertext: String,
}

/// Store a new version.
///
/// # Errors
/// 400, 401, 403, 404 kind, 409 `conflict` (with the current version), 413.
pub async fn put_doc(
    State(app): State<Arc<App>>,
    s: Session,
    Path(k): Path<String>,
    Json(put): Json<Put>,
) -> ApiResult<Json<Value>> {
    let k = kind(&k)?;
    crate::license::require(&app, &s, ss_core::entitlement::Feature::MultiDevice).await?;
    let ct = BASE64
        .decode(put.ciphertext.as_bytes())
        .map_err(|_| ApiError::bad("invalid_ciphertext", "ciphertext is base64"))?;
    if ct.len() > MAX_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "document too large",
        ));
    }
    if put.base_version < 0 {
        return Err(ApiError::bad("invalid_version", "base_version >= 0"));
    }
    let now = app.now();
    let c = app.conn().await?;
    let next = put.base_version + 1;
    let n = if put.base_version == 0 {
        c.execute(
            "INSERT INTO sync_docs (user_id, kind, version, ciphertext, updated_at) VALUES ($1, $2, 1, $3, $4) \
             ON CONFLICT DO NOTHING",
            &[&s.user_id, &k, &ct, &now],
        )
        .await?
    } else {
        c.execute(
            "UPDATE sync_docs SET version = $1, ciphertext = $2, updated_at = $3 \
             WHERE user_id = $4 AND kind = $5 AND version = $6",
            &[&next, &ct, &now, &s.user_id, &k, &put.base_version],
        )
        .await?
    };
    if n == 0 {
        let current: i64 = c
            .query_opt(
                "SELECT version FROM sync_docs WHERE user_id = $1 AND kind = $2",
                &[&s.user_id, &k],
            )
            .await?
            .map_or(0, |r| r.get(0));
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "conflict",
            "changed on another device; merge and retry",
        )
        .with(json!({ "version": current })));
    }
    Ok(Json(
        json!({ "kind": k, "version": next, "updated_at": now }),
    ))
}
