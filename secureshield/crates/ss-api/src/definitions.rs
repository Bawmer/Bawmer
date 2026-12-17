//! Virus-definition mirror: `GET /v1/definitions/{path}` serves the signed
//! update repository written by `ssctl sigdb publish` (`manifest.ssm`,
//! `bundles/N.ssdb`, `deltas/A-B.ssdelta`) from `SS_API_DEFINITIONS_DIR`.
//!
//! No session is needed: every client, signed in or not, must be able to
//! update. The server is only a mirror — clients verify the manifest and
//! every bundle against the pinned release key, so a tampered file is
//! rejected on the device.

use crate::auth::ClientIp;
use crate::App;
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use std::sync::Arc;

/// Largest file served: what a client accepts (`ss_update::MAX_ARTIFACT`).
const MAX_FILE: u64 = 64 * 1024 * 1024 + 1024;
/// Manifest checks per address and hour (clients check hourly; many devices
/// can share one address behind NAT).
const MANIFEST_PER_HOUR: u32 = 600;
/// Bundle / delta downloads per address and hour.
const FILES_PER_HOUR: u32 = 60;
/// Files read into memory at the same time (bounds memory under load).
static READS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(16);

fn digits(s: &str) -> bool {
    !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit())
}

/// The only names the repository holds; anything else is refused before the
/// file system is touched (no traversal, no other files in the folder).
pub fn allowed(path: &str) -> bool {
    if path == "manifest.ssm" {
        return true;
    }
    if let Some(v) = path
        .strip_prefix("bundles/")
        .and_then(|r| r.strip_suffix(".ssdb"))
    {
        return digits(v);
    }
    if let Some(r) = path
        .strip_prefix("deltas/")
        .and_then(|r| r.strip_suffix(".ssdelta"))
    {
        return r
            .split_once('-')
            .is_some_and(|(a, b)| digits(a) && digits(b));
    }
    false
}

/// `GET /v1/definitions/{*path}`.
pub async fn file(
    State(app): State<Arc<App>>,
    ClientIp(ip): ClientIp,
    Path(path): Path<String>,
) -> Response {
    let Some(dir) = app.cfg.definitions_dir.clone() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !allowed(&path) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let manifest = path == "manifest.ssm";
    let (bucket, limit) = if manifest {
        ("defs-m", MANIFEST_PER_HOUR)
    } else {
        ("defs-f", FILES_PER_HOUR)
    };
    if !app
        .limiter
        .hit(&format!("{bucket}:{ip}"), limit, 3600, app.now())
    {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    let Ok(_permit) = READS.acquire().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let full = std::path::Path::new(&dir).join(&path);
    let body = tokio::task::spawn_blocking(move || {
        let m = std::fs::metadata(&full).ok()?;
        if !m.is_file() || m.len() > MAX_FILE {
            return None;
        }
        std::fs::read(&full).ok()
    })
    .await
    .ok()
    .flatten();
    let Some(body) = body else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // The manifest changes with every release; bundles and deltas never do.
    let cache = if manifest {
        "no-cache"
    } else {
        "public, max-age=31536000, immutable"
    };
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CACHE_CONTROL, cache),
        ],
        body,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::allowed;

    #[test]
    fn only_repository_names_are_served() {
        for ok in ["manifest.ssm", "bundles/42.ssdb", "deltas/41-42.ssdelta"] {
            assert!(allowed(ok), "{ok}");
        }
        for bad in [
            "",
            "../manifest.ssm",
            "bundles/../../etc/passwd",
            "bundles/.ssdb",
            "bundles/4a.ssdb",
            "bundles/42.ssdb/x",
            "deltas/41.ssdelta",
            "deltas/41-.ssdelta",
            "deltas/-42.ssdelta",
            "deltas/41-42-43.ssdelta",
            "keys/signing.key",
            "manifest.ssm.bak",
            "/manifest.ssm",
        ] {
            assert!(!allowed(bad), "{bad}");
        }
    }
}
