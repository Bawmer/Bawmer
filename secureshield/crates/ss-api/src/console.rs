//! Static files of the web console (`/console`): find, lock, ring or wipe a
//! lost phone from any browser (ADR-0017). Keys are derived in the browser;
//! the page is served with a strict Content-Security-Policy.

use axum::extract::Path;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

const INDEX: &str = include_str!("../console/index.html");
const JS: &str = include_str!("../console/console.js");
const CSS: &str = include_str!("../console/console.css");
/// hash-wasm 4.12.0 (MIT), Argon2 build; SHA-256 pinned in the tests.
pub const ARGON2_JS: &str = include_str!("../console/argon2.umd.min.js");

/// No inline script, no third-party origins; WebAssembly for Argon2 only.
pub const CSP: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; \
                       connect-src 'self'; img-src 'self'; form-action 'none'; frame-ancestors 'none'; base-uri 'none'";

fn respond(body: &'static str, ctype: &'static str) -> Response {
    let mut r = (StatusCode::OK, body).into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ctype));
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    r
}

/// `GET /console`.
#[allow(clippy::unused_async)] // axum handlers are async
pub async fn page() -> Response {
    respond(INDEX, "text/html; charset=utf-8")
}

/// `GET /console/{file}`.
#[allow(clippy::unused_async)] // axum handlers are async
pub async fn asset(Path(file): Path<String>) -> Response {
    match file.as_str() {
        "console.js" => respond(JS, "text/javascript; charset=utf-8"),
        "console.css" => respond(CSS, "text/css; charset=utf-8"),
        "argon2.umd.min.js" => respond(ARGON2_JS, "text/javascript; charset=utf-8"),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}
