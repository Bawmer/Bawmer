//! End-to-end tests against a real PostgreSQL (`SS_TEST_DATABASE_URL`,
//! skipped when unset). Each test gets its own schema and server.
#![allow(clippy::too_many_lines, clippy::many_single_char_names)] // scenario tests

use serde_json::{json, Value};
use std::sync::Arc;

struct Server {
    base: String,
    app: Arc<ss_api::App>,
    rt: tokio::runtime::Runtime,
}

const SEED: &str = "4242424242424242424242424242424242424242424242424242424242424242";
const PADDLE: &str = "pdl_test_secret";
const STRIPE: &str = "whsec_test";

fn start(name: &str, tweak: impl FnOnce(&mut ss_api::Config)) -> Option<Server> {
    let Ok(url) = std::env::var("SS_TEST_DATABASE_URL") else {
        eprintln!("SS_TEST_DATABASE_URL not set; skipping");
        return None;
    };
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let schema = format!("t_{name}_{}", std::process::id());
    let sep = if url.contains('?') { '&' } else { '?' };
    let mut cfg = ss_api::Config {
        database_url: format!("{url}{sep}options=-c%20search_path%3D{schema}"),
        listen: "127.0.0.1:0".into(),
        license_seed_hex: SEED.into(),
        paddle_webhook_secret: Some(PADDLE.into()),
        stripe_webhook_secret: Some(STRIPE.into()),
        mock_billing: true,
        ..Default::default()
    };
    tweak(&mut cfg);
    let (app, base) = rt.block_on(async {
        let (client, conn) = tokio_postgres::connect(&url, tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(conn);
        client
            .batch_execute(&format!(
                "DROP SCHEMA IF EXISTS {schema} CASCADE; CREATE SCHEMA {schema}"
            ))
            .await
            .unwrap();
        let app = ss_api::App::new(cfg).unwrap();
        assert_eq!(ss_api::db::migrate(&app).await.unwrap(), 2);
        assert_eq!(ss_api::db::migrate(&app).await.unwrap(), 2, "idempotent");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let svc = ss_api::router(app.clone())
            .into_make_service_with_connect_info::<std::net::SocketAddr>();
        tokio::spawn(async move { axum::serve(listener, svc).await.unwrap() });
        (app, base)
    });
    Some(Server { base, app, rt })
}

impl Server {
    fn call(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (u16, Value) {
        let mut r = ureq::request(method, &format!("{}{path}", self.base));
        if let Some(t) = token {
            r = r.set("Authorization", &format!("Bearer {t}"));
        }
        let res = match body {
            Some(b) => r
                .set("Content-Type", "application/json")
                .send_string(&b.to_string()),
            None => r.call(),
        };
        let resp = match res {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r,
            Err(e) => panic!("{e}"),
        };
        let code = resp.status();
        let text = resp.into_string().unwrap_or_default();
        (code, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    fn webhook(&self, provider: &str, body: &Value, ts_shift: i64) -> (u16, Value) {
        let raw = body.to_string();
        let ts = self.app.now() + ts_shift;
        let (header, value) = if provider == "paddle" {
            (
                "Paddle-Signature",
                format!(
                    "ts={ts};h1={}",
                    ss_api::billing::sign(PADDLE, ts, ':', raw.as_bytes())
                ),
            )
        } else {
            (
                "Stripe-Signature",
                format!(
                    "t={ts},v1={}",
                    ss_api::billing::sign(STRIPE, ts, '.', raw.as_bytes())
                ),
            )
        };
        let res = ureq::post(&format!("{}/v1/webhooks/{provider}", self.base))
            .set(header, &value)
            .set("Content-Type", "application/json")
            .send_string(&raw);
        let resp = match res {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r,
            Err(e) => panic!("{e}"),
        };
        let code = resp.status();
        (
            code,
            serde_json::from_str(&resp.into_string().unwrap_or_default()).unwrap_or(Value::Null),
        )
    }

    fn sql(&self, q: &str) {
        let app = self.app.clone();
        let q = q.to_owned();
        self.rt
            .block_on(async move { app.conn().await.unwrap().batch_execute(&q).await.unwrap() });
    }

    fn register(&self, email: &str, key: &str) -> (String, i64) {
        let (c, v) = self.call(
            "POST",
            "/v1/accounts",
            None,
            Some(json!({
                "email": email, "auth_key": key, "device_name": "PC-1", "platform": "windows"
            })),
        );
        assert_eq!(c, 201, "{v}");
        (
            v["token"].as_str().unwrap().to_owned(),
            v["user_id"].as_i64().unwrap(),
        )
    }
}

fn key(c: char) -> String {
    c.to_string().repeat(64)
}

#[test]
fn accounts_sessions_totp_devices() {
    let Some(s) = start("acct", |_| {}) else {
        return;
    };
    assert_eq!(s.call("GET", "/healthz", None, None).1["ok"], true);
    let (tok, uid) = s.register(" Alice@Example.COM ", &key('a'));
    assert_eq!(
        s.call(
            "POST",
            "/v1/accounts",
            None,
            Some(json!({"email":"alice@example.com","auth_key":key('b')}))
        )
        .1["error"],
        "email_taken"
    );
    assert_eq!(
        s.call(
            "POST",
            "/v1/accounts",
            None,
            Some(json!({"email":"nope","auth_key":key('b')}))
        )
        .1["error"],
        "invalid_email"
    );
    assert_eq!(
        s.call(
            "POST",
            "/v1/accounts",
            None,
            Some(json!({"email":"x@y.de","auth_key":"12"}))
        )
        .1["error"],
        "invalid_auth_key"
    );
    let (c, me) = s.call("GET", "/v1/me", Some(&tok), None);
    assert_eq!(c, 200);
    assert_eq!(
        (me["email"].as_str(), me["user_id"].as_i64()),
        (Some("alice@example.com"), Some(uid))
    );
    assert_eq!(me["license"]["status"], "free");
    assert_eq!(me["device_limit"], 1);
    assert_eq!(me["devices"][0]["current"], true);
    assert_eq!(s.call("GET", "/v1/me", None, None).0, 401);
    assert_eq!(s.call("GET", "/v1/me", Some(&"0".repeat(64)), None).0, 401);

    // Login: wrong key, then Free device limit, replace, re-use.
    let login = |extra: Value| {
        let mut b = json!({"email":"alice@example.com","auth_key":key('a'),"device_name":"Laptop","platform":"windows"});
        b.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        s.call("POST", "/v1/sessions", None, Some(b))
    };
    assert_eq!(
        login(json!({"auth_key": key('9')})).1["error"],
        "invalid_credentials"
    );
    assert_eq!(
        s.call(
            "POST",
            "/v1/sessions",
            None,
            Some(json!({"email":"ghost@example.com","auth_key":key('a')}))
        )
        .1["error"],
        "invalid_credentials"
    );
    let dev1 = me["device_id"].as_i64().unwrap();
    let (c, v) = login(json!({}));
    assert_eq!((c, v["error"].as_str()), (409, Some("device_limit")), "{v}");
    assert_eq!(v["devices"].as_array().unwrap().len(), 1);
    let (c, v) = login(json!({"device_id": dev1}));
    assert_eq!(c, 200, "same device signs in again: {v}");
    let (c, v) = login(json!({"replace_device": dev1}));
    assert_eq!(c, 200, "{v}");
    let tok2 = v["token"].as_str().unwrap().to_owned();
    assert_eq!(
        s.call("GET", "/v1/me", Some(&tok), None).0,
        401,
        "replaced device is signed out"
    );

    // TOTP enrolment, login with code, replay rejected, disable.
    let (_, setup) = s.call("POST", "/v1/me/totp/setup", Some(&tok2), None);
    let secret = setup["secret"].as_str().unwrap().to_owned();
    assert!(
        setup["uri"]
            .as_str()
            .unwrap()
            .contains("alice%40example.com")
            || setup["uri"].as_str().unwrap().contains("alice@example.com")
    );
    assert_eq!(
        s.call(
            "POST",
            "/v1/me/totp/confirm",
            Some(&tok2),
            Some(json!({"code":"000000"}))
        )
        .1["error"],
        "invalid_totp"
    );
    let code = ss_api::totp::code_at(&secret, s.app.now()).unwrap();
    assert_eq!(
        s.call(
            "POST",
            "/v1/me/totp/confirm",
            Some(&tok2),
            Some(json!({"code": code}))
        )
        .0,
        204
    );
    assert_eq!(
        s.call("POST", "/v1/me/totp/setup", Some(&tok2), None).1["error"],
        "totp_enabled"
    );
    let dev2 = s.call("GET", "/v1/me", Some(&tok2), None).1["device_id"]
        .as_i64()
        .unwrap();
    assert_eq!(
        login(json!({"device_id": dev2})).1["error"],
        "totp_required"
    );
    assert_eq!(
        login(json!({"device_id": dev2, "totp": code})).1["error"],
        "invalid_totp",
        "a code works once"
    );
    s.app.advance_clock(60);
    let code = ss_api::totp::code_at(&secret, s.app.now()).unwrap();
    let (c, v) = login(json!({"device_id": dev2, "totp": code}));
    assert_eq!(c, 200, "{v}");
    let tok3 = v["token"].as_str().unwrap().to_owned();
    s.app.advance_clock(60);
    let code = ss_api::totp::code_at(&secret, s.app.now()).unwrap();
    assert_eq!(
        s.call(
            "POST",
            "/v1/me/totp/disable",
            Some(&tok3),
            Some(json!({"code": code}))
        )
        .0,
        204
    );
    assert_eq!(
        s.call(
            "POST",
            "/v1/me/totp/disable",
            Some(&tok3),
            Some(json!({"code": code}))
        )
        .1["error"],
        "totp_disabled"
    );

    // Password change signs out other sessions.
    let (c, v) = s.call(
        "POST",
        "/v1/me/password",
        Some(&tok3),
        Some(json!({"auth_key": key('a'), "new_auth_key": key('c')})),
    );
    assert_eq!(
        (c, v["signed_out_sessions"].as_u64()),
        (200, Some(1)),
        "{v}"
    );
    assert_eq!(s.call("GET", "/v1/me", Some(&tok2), None).0, 401);
    assert_eq!(
        s.call(
            "POST",
            "/v1/me/password",
            Some(&tok3),
            Some(json!({"auth_key": key('a'), "new_auth_key": key('d')}))
        )
        .1["error"],
        "invalid_credentials"
    );
    assert_eq!(
        login(json!({"device_id": dev2, "auth_key": key('c')})).0,
        200
    );

    // Remove device; logout; delete account.
    assert_eq!(
        s.call("DELETE", "/v1/devices/999999", Some(&tok3), None).0,
        404
    );
    assert_eq!(s.call("DELETE", "/v1/sessions", Some(&tok3), None).0, 204);
    assert_eq!(s.call("GET", "/v1/me", Some(&tok3), None).0, 401);
    let (_, v) = login(json!({"device_id": dev2, "auth_key": key('c')}));
    let tok4 = v["token"].as_str().unwrap().to_owned();
    assert_eq!(
        s.call(
            "DELETE",
            "/v1/me",
            Some(&tok4),
            Some(json!({"auth_key": key('a')}))
        )
        .1["error"],
        "invalid_credentials"
    );
    assert_eq!(
        s.call(
            "DELETE",
            "/v1/me",
            Some(&tok4),
            Some(json!({"auth_key": key('c')}))
        )
        .0,
        204
    );
    assert_eq!(
        login(json!({"auth_key": key('c')})).1["error"],
        "invalid_credentials"
    );
    assert_eq!(
        s.call("DELETE", &format!("/v1/devices/{dev2}"), Some(&tok4), None)
            .0,
        401
    );
}

#[test]
fn login_rate_limit() {
    let Some(s) = start("rl", |_| {}) else { return };
    s.register("bob@example.com", &key('a'));
    for _ in 0..10 {
        assert_eq!(
            s.call(
                "POST",
                "/v1/sessions",
                None,
                Some(json!({"email":"bob@example.com","auth_key":key('b')}))
            )
            .0,
            401
        );
    }
    let (c, v) = s.call(
        "POST",
        "/v1/sessions",
        None,
        Some(json!({"email":"bob@example.com","auth_key":key('a')})),
    );
    assert_eq!((c, v["error"].as_str()), (429, Some("rate_limited")));
    s.app.advance_clock(15 * 60);
    assert_eq!(
        s.call(
            "POST",
            "/v1/sessions",
            None,
            Some(json!({"email":"bob@example.com","auth_key":key('a'),"replace_device":1}))
        )
        .0,
        200
    );
}

#[test]
fn trial_license_token_and_mock_purchase() {
    let Some(s) = start("lic", |_| {}) else {
        return;
    };
    let (tok, uid) = s.register("carol@example.com", &key('a'));
    let (_, plans) = s.call("GET", "/v1/plans", None, None);
    assert_eq!(plans["plans"].as_array().unwrap().len(), 4);
    assert_eq!(plans["trial_days"], 30);
    let (_, pk) = s.call("GET", "/v1/license/key", None, None);
    let public: [u8; 32] = hex::decode(pk["public_key"].as_str().unwrap())
        .unwrap()
        .try_into()
        .unwrap();
    let vk = ed25519_dalek::VerifyingKey::from_bytes(&public).unwrap();
    let verify = |token: &str| -> Value {
        let (body, sig) = token.split_once('.').unwrap();
        let sig = ed25519_dalek::Signature::from_slice(
            &data_encoding::BASE64URL_NOPAD
                .decode(sig.as_bytes())
                .unwrap(),
        )
        .unwrap();
        vk.verify_strict(body.as_bytes(), &sig).unwrap();
        serde_json::from_slice(
            &data_encoding::BASE64URL_NOPAD
                .decode(body.as_bytes())
                .unwrap(),
        )
        .unwrap()
    };
    let (_, lic) = s.call("GET", "/v1/license", Some(&tok), None);
    let claims = verify(lic["token"].as_str().unwrap());
    assert_eq!(
        (
            claims["st"].as_str(),
            claims["uid"].as_i64(),
            claims["kid"].as_str()
        ),
        (Some("free"), Some(uid), pk["kid"].as_str())
    );
    assert_eq!(lic["trial_available"], true);
    assert_eq!(s.call("GET", "/v1/breach/range", Some(&tok), None).0, 405);
    assert_eq!(
        s.call(
            "POST",
            "/v1/breach/range",
            Some(&tok),
            Some(json!({"prefix":"abcde"}))
        )
        .1["error"],
        "premium_required"
    );

    let (c, lic) = s.call("POST", "/v1/trial", Some(&tok), None);
    assert_eq!((c, lic["tier"].as_str()), (200, Some("trial")), "{lic}");
    assert_eq!(lic["device_limit"], 10);
    let claims = verify(lic["token"].as_str().unwrap());
    assert_eq!(
        claims["until"].as_i64().unwrap() - claims["started"].as_i64().unwrap(),
        30 * 86_400
    );
    assert_eq!(
        s.call("POST", "/v1/trial", Some(&tok), None).1["error"],
        "trial_used"
    );
    s.app.advance_clock(31 * 86_400);
    assert_eq!(
        s.call("GET", "/v1/license", Some(&tok), None).0,
        401,
        "unused session expired"
    );
    let dev = verify(lic["token"].as_str().unwrap())["dev"]
        .as_i64()
        .unwrap();
    let (_, v) = s.call(
        "POST",
        "/v1/sessions",
        None,
        Some(json!({"email":"carol@example.com","auth_key":key('a'),"device_id":dev})),
    );
    let tok = v["token"].as_str().unwrap().to_owned();
    let (_, lic) = s.call("GET", "/v1/license", Some(&tok), None);
    assert_eq!(
        (lic["status"].as_str(), lic["tier"].as_str()),
        (Some("trial"), Some("free")),
        "trial over: {lic}"
    );

    // Checkout without providers: mock flag only; then the mock purchase.
    assert_eq!(
        s.call(
            "POST",
            "/v1/checkout",
            Some(&tok),
            Some(json!({"plan":"weekly"}))
        )
        .1["error"],
        "unknown_plan"
    );
    assert_eq!(
        s.call(
            "POST",
            "/v1/checkout",
            Some(&tok),
            Some(json!({"plan":"yearly"}))
        )
        .1["mock"],
        true
    );
    assert_eq!(
        s.call("POST", "/v1/subscription/cancel", Some(&tok), None)
            .1["error"],
        "no_subscription"
    );
    assert_eq!(
        s.call(
            "POST",
            "/v1/mock/checkout",
            Some(&tok),
            Some(json!({"plan":"yearly"}))
        )
        .0,
        200
    );
    let (_, lic) = s.call("GET", "/v1/license", Some(&tok), None);
    assert_eq!(lic["tier"], "premium");
    assert_eq!(lic["subscription"]["provider"], "mock");
    let (c, v) = s.call("POST", "/v1/subscription/cancel", Some(&tok), None);
    assert_eq!((c, v["cancel_at_period_end"].as_bool()), (200, Some(true)));
    assert_eq!(
        s.call("GET", "/v1/license", Some(&tok), None).1["subscription"]["cancel_at_period_end"],
        true
    );
    assert_eq!(
        s.call("POST", "/v1/subscription/resume", Some(&tok), None)
            .1["cancel_at_period_end"],
        false
    );
    // Mock subscriptions do not block deletion.
    assert_eq!(
        s.call(
            "DELETE",
            "/v1/me",
            Some(&tok),
            Some(json!({"auth_key": key('a')}))
        )
        .0,
        204
    );
}

#[test]
fn mock_checkout_disabled_and_billing_unconfigured() {
    let Some(s) = start("nomock", |c| c.mock_billing = false) else {
        return;
    };
    let (tok, _) = s.register("dan@example.com", &key('a'));
    assert_eq!(
        s.call(
            "POST",
            "/v1/mock/checkout",
            Some(&tok),
            Some(json!({"plan":"yearly"}))
        )
        .0,
        404
    );
    assert_eq!(
        s.call(
            "POST",
            "/v1/checkout",
            Some(&tok),
            Some(json!({"plan":"yearly"}))
        )
        .1["error"],
        "billing_unconfigured"
    );
}

/// A stand-in for the Paddle/Stripe REST APIs: records requests.
fn provider_stub(rt: &tokio::runtime::Runtime) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let l2 = log.clone();
    let base = rt.block_on(async move {
        let app = axum::Router::new().fallback(move |req: axum::extract::Request| {
            let l = l2.clone();
            async move {
                let line = format!(
                    "{} {} {}",
                    req.method(),
                    req.uri().path(),
                    req.headers()
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                );
                let body = axum::body::to_bytes(req.into_body(), 1 << 16)
                    .await
                    .unwrap();
                l.lock()
                    .unwrap()
                    .push(format!("{line} {}", String::from_utf8_lossy(&body)));
                axum::Json(json!({"data": {}}))
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        base
    });
    (base, log)
}

#[test]
fn paddle_and_stripe_webhooks() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (stub, log) = provider_stub(&rt);
    let Some(s) = start("billing", |c| {
        c.paddle_api_key = Some("pdl_key".into());
        c.stripe_api_key = Some("sk_test".into());
        c.paddle_api_base = stub.clone();
        c.stripe_api_base = stub.clone();
        c.paddle_checkout =
            Some("https://pay.example/checkout?uid={user_id}&email={email}&plan={plan}".into());
        c.stripe_links = (
            Some("https://buy.stripe.example/m".into()),
            Some("https://buy.stripe.example/y?x=1".into()),
        );
    }) else {
        return;
    };
    let (tok, uid) = s.register("erin+x@example.com", &key('a'));
    let (_, v) = s.call(
        "POST",
        "/v1/checkout",
        Some(&tok),
        Some(json!({"plan":"monthly"})),
    );
    assert_eq!(
        v["url"],
        format!("https://pay.example/checkout?uid={uid}&email=erin%2Bx%40example.com&plan=monthly")
    );
    let (_, v) = s.call(
        "POST",
        "/v1/checkout",
        Some(&tok),
        Some(json!({"plan":"yearly","provider":"stripe"})),
    );
    assert_eq!(v["url"], format!("https://buy.stripe.example/y?x=1&client_reference_id={uid}&prefilled_email=erin%2Bx%40example.com"));

    let fixture = |name: &str| -> Value {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../backend/fixtures")
            .join(name);
        let t = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        serde_json::from_str(&t.replace("\"__USER_ID__\"", &format!("\"{uid}\""))).unwrap()
    };
    // Paddle: bad signature, stale timestamp, then created; duplicate ignored.
    let created = fixture("paddle_subscription_created.json");
    let (c, _) = s.webhook("paddle", &created, -600);
    assert_eq!(c, 400, "stale timestamp");
    let res = ureq::post(&format!("{}/v1/webhooks/paddle", s.base))
        .set("Paddle-Signature", "ts=1;h1=00")
        .send_string("{}");
    assert!(matches!(res, Err(ureq::Error::Status(400, _))));
    let (c, v) = s.webhook("paddle", &created, 0);
    assert_eq!(c, 200, "{v}");
    assert_eq!(s.webhook("paddle", &created, 0).1["duplicate"], true);
    let (_, lic) = s.call("GET", "/v1/license", Some(&tok), None);
    assert_eq!(
        (
            lic["tier"].as_str(),
            lic["subscription"]["provider"].as_str()
        ),
        (Some("premium"), Some("paddle")),
        "{lic}"
    );
    assert_eq!(lic["until"], 4_102_444_800_i64);
    assert_eq!(
        s.call("POST", "/v1/trial", Some(&tok), None).1["error"],
        "trial_used",
        "no trial after buying"
    );
    // Renewing paid subscription blocks deletion.
    assert_eq!(
        s.call(
            "DELETE",
            "/v1/me",
            Some(&tok),
            Some(json!({"auth_key": key('a')}))
        )
        .1["error"],
        "active_subscription"
    );

    // Cancel/resume go to the provider API.
    assert_eq!(
        s.call("POST", "/v1/subscription/cancel", Some(&tok), None)
            .0,
        200
    );
    assert_eq!(
        s.call("POST", "/v1/subscription/resume", Some(&tok), None)
            .0,
        200
    );
    {
        let l = log.lock().unwrap();
        assert!(
            l[0].starts_with("POST /subscriptions/sub_01test/cancel Bearer pdl_key"),
            "{l:?}"
        );
        assert!(l[0].contains("next_billing_period"));
        assert!(
            l[1].starts_with("PATCH /subscriptions/sub_01test Bearer pdl_key"),
            "{l:?}"
        );
    }
    // Scheduled cancel arrives by webhook; then the cancellation itself ends access now.
    let mut upd = fixture("paddle_subscription_updated_cancel.json");
    assert_eq!(s.webhook("paddle", &upd, 0).0, 200);
    assert_eq!(
        s.call("GET", "/v1/license", Some(&tok), None).1["subscription"]["cancel_at_period_end"],
        true
    );
    upd["event_id"] = json!("evt_cancelled");
    upd["event_type"] = json!("subscription.canceled");
    upd["data"]["status"] = json!("canceled");
    upd["data"]["current_billing_period"] = Value::Null;
    assert_eq!(s.webhook("paddle", &upd, 0).0, 200);
    let (_, lic) = s.call("GET", "/v1/license", Some(&tok), None);
    assert_eq!(lic["tier"], "free", "{lic}");
    // Non-subscription events are acknowledged and ignored.
    assert_eq!(
        s.webhook(
            "paddle",
            &json!({"event_id":"evt_tx","event_type":"transaction.completed","data":{}}),
            0
        )
        .1["ignored"],
        true
    );
    // Unknown user: 409 and not recorded, so a retry can succeed later.
    let mut orphan = fixture("paddle_subscription_created.json");
    orphan["event_id"] = json!("evt_orphan");
    orphan["data"]["id"] = json!("sub_orphan");
    orphan["data"]["custom_data"]["user_id"] = json!("999999");
    assert_eq!(s.webhook("paddle", &orphan, 0).1["error"], "unknown_user");
    assert_eq!(s.webhook("paddle", &orphan, 0).1["error"], "unknown_user");

    // Stripe: checkout links the subscription; subscription events set the period.
    let (tok2, _uid2) = s.register("frank@example.com", &key('b'));
    let me2 = s.call("GET", "/v1/me", Some(&tok2), None).1;
    let uid2 = me2["user_id"].as_i64().unwrap();
    let mut done = fixture("stripe_checkout_completed.json");
    done["data"]["object"]["client_reference_id"] = json!(uid2.to_string());
    assert_eq!(s.webhook("stripe", &done, 0).0, 200);
    assert_eq!(
        s.call("GET", "/v1/license", Some(&tok2), None).1["tier"],
        "free",
        "incomplete until the subscription event"
    );
    let upd = fixture("stripe_subscription_updated.json");
    let (c, v) = s.webhook("stripe", &upd, 0);
    assert_eq!(c, 200, "{v}");
    let (_, lic) = s.call("GET", "/v1/license", Some(&tok2), None);
    assert_eq!(
        (lic["tier"].as_str(), lic["until"].as_i64()),
        (Some("premium"), Some(4_102_444_800)),
        "{lic}"
    );
    assert_eq!(
        s.call("POST", "/v1/subscription/cancel", Some(&tok2), None)
            .0,
        200
    );
    assert!(
        log.lock().unwrap()[2].starts_with(
            "POST /v1/subscriptions/sub_stripe1 Bearer sk_test cancel_at_period_end=true"
        ),
        "{:?}",
        log.lock().unwrap()
    );
    let mut del = upd.clone();
    del["id"] = json!("evt_stripe_del");
    del["type"] = json!("customer.subscription.deleted");
    assert_eq!(s.webhook("stripe", &del, 0).0, 200);
    assert_eq!(
        s.call("GET", "/v1/license", Some(&tok2), None).1["tier"],
        "free"
    );
    assert_eq!(
        s.webhook(
            "stripe",
            &json!({"id":"evt_x","type":"invoice.paid","data":{"object":{}}}),
            0
        )
        .1["ignored"],
        true
    );
}

#[test]
fn reputation_breach_telemetry_sync() {
    let Some(s) = start("cloud", |_| {}) else {
        return;
    };
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../signatures");
    let app = s.app.clone();
    let (n, (b, k)) = s.rt.block_on(async {
        let n = ss_api::reputation::seed_hashes(
            &app,
            &std::fs::read_to_string(root.join("hashes.json")).unwrap(),
            "test",
        )
        .await
        .unwrap();
        let bk = ss_api::reputation::seed_breaches(
            &app,
            &std::fs::read_to_string(root.join("breaches.json")).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(
            ss_api::reputation::refresh_bloom(&app).await.unwrap(),
            usize::try_from(n).unwrap()
        );
        (n, bk)
    });
    assert!(n >= 1 && b >= 1 && k >= 1, "{n} {b} {k}");
    let eicar = "275a021bbfb6489e54d471899f7db9d1663fc695ec2fe2a2c4538aabf651fd0f";
    let (c, v) = s.call(
        "POST",
        "/v1/reputation",
        None,
        Some(json!({"hashes": [eicar, "00".repeat(32)]})),
    );
    assert_eq!(c, 200, "{v}");
    assert_eq!(v["results"].as_array().unwrap().len(), 1);
    assert_eq!(
        (v["results"][0]["level"].as_str(), v["checked"].as_u64()),
        (Some("malicious"), Some(2))
    );
    assert_eq!(
        s.call(
            "POST",
            "/v1/reputation",
            None,
            Some(json!({"hashes": ["xyz"]}))
        )
        .1["error"],
        "invalid_hash"
    );
    assert_eq!(
        s.call(
            "POST",
            "/v1/reputation",
            None,
            Some(json!({"hashes": vec![eicar; 501]}))
        )
        .1["error"],
        "too_many_hashes"
    );

    // Breach range (trial unlocks it): the demo data's first exposure key.
    let (tok, _) = s.register("gina@example.com", &key('a'));
    s.call("POST", "/v1/trial", Some(&tok), None);
    let src: ss_sigdb::BreachSource =
        serde_json::from_str(&std::fs::read_to_string(root.join("breaches.json")).unwrap())
            .unwrap();
    let data = src.compile();
    let first = &data.exposures[0];
    let (c, v) = s.call(
        "POST",
        "/v1/breach/range",
        Some(&tok),
        Some(json!({"prefix": &first.key[..5]})),
    );
    assert_eq!(c, 200, "{v}");
    let hit = v["exposures"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["key"] == first.key.as_str())
        .expect("own key in range");
    assert_eq!(
        hit["breaches"].as_array().unwrap().len(),
        first.breaches.len()
    );
    assert!(v["exposures"]
        .as_array()
        .unwrap()
        .iter()
        .all(|e| e["key"].as_str().unwrap().starts_with(&first.key[..5])));
    assert!(v["breaches"][&first.breaches[0]]["name"].is_string());
    assert_eq!(
        s.call(
            "POST",
            "/v1/breach/range",
            Some(&tok),
            Some(json!({"prefix": "fffff"}))
        )
        .0,
        200
    );
    assert_eq!(
        s.call(
            "POST",
            "/v1/breach/range",
            Some(&tok),
            Some(json!({"prefix": "xyz"}))
        )
        .1["error"],
        "invalid_prefix"
    );

    // Telemetry: validation, queue, worker, retention.
    let today = jiff::Timestamp::from_second(s.app.now())
        .unwrap()
        .to_zoned(jiff::tz::TimeZone::UTC)
        .date()
        .to_string();
    let batch = |day: &str, event: &str| json!({"install_id": "ab".repeat(16), "day": day, "events": [{"event": event, "props": {"layer": "ml", "ms": 3}}]});
    assert_eq!(
        s.call(
            "POST",
            "/v1/telemetry",
            None,
            Some(batch(&today, "app_start"))
        )
        .0,
        202
    );
    assert_eq!(
        s.call("POST", "/v1/telemetry", None, Some(batch(&today, "keylog")))
            .1["error"],
        "invalid_event"
    );
    assert_eq!(
        s.call(
            "POST",
            "/v1/telemetry",
            None,
            Some(batch("2001-01-01", "app_start"))
        )
        .1["error"],
        "invalid_day"
    );
    assert_eq!(
        s.call(
            "POST",
            "/v1/telemetry",
            None,
            Some(json!({"install_id":"x","day":today,"events":[]}))
        )
        .1["error"],
        "invalid_install_id"
    );
    let app = s.app.clone();
    let written =
        s.rt.block_on(async { ss_api::telemetry::drain(&app, 100).await.unwrap() });
    assert_eq!(written, 1);
    assert_eq!(
        s.rt.block_on(async { ss_api::telemetry::drain(&app, 100).await.unwrap() }),
        0
    );
    s.app.advance_clock(91 * 86_400);
    let purged =
        s.rt.block_on(async { ss_api::db::purge(&app).await.unwrap() });
    assert!(
        purged >= 1,
        "old telemetry and the expired session are purged"
    );
    s.app.advance_clock(-91 * 86_400);
    s.sql("SELECT 1");

    // Sync: needs Premium/trial; optimistic concurrency.
    let (tok, _) = s.register("hank@example.com", &key('a'));
    let ct = data_encoding::BASE64.encode(b"opaque-1");
    assert_eq!(
        s.call(
            "PUT",
            "/v1/sync/settings",
            Some(&tok),
            Some(json!({"base_version":0,"ciphertext":ct}))
        )
        .1["error"],
        "premium_required"
    );
    s.call("POST", "/v1/trial", Some(&tok), None);
    assert_eq!(s.call("GET", "/v1/sync/settings", Some(&tok), None).0, 404);
    assert_eq!(s.call("GET", "/v1/sync/passwords", Some(&tok), None).0, 404);
    assert_eq!(
        s.call(
            "PUT",
            "/v1/sync/settings",
            Some(&tok),
            Some(json!({"base_version":0,"ciphertext":ct}))
        )
        .1["version"],
        1
    );
    let (c, v) = s.call(
        "PUT",
        "/v1/sync/settings",
        Some(&tok),
        Some(json!({"base_version":0,"ciphertext":ct})),
    );
    assert_eq!(
        (c, v["error"].as_str(), v["version"].as_i64()),
        (409, Some("conflict"), Some(1))
    );
    let ct2 = data_encoding::BASE64.encode(b"opaque-2");
    assert_eq!(
        s.call(
            "PUT",
            "/v1/sync/settings",
            Some(&tok),
            Some(json!({"base_version":1,"ciphertext":ct2}))
        )
        .1["version"],
        2
    );
    let (_, v) = s.call("GET", "/v1/sync/settings", Some(&tok), None);
    assert_eq!(
        (v["version"].as_i64(), v["ciphertext"].as_str()),
        (Some(2), Some(ct2.as_str()))
    );
    assert_eq!(
        s.call(
            "PUT",
            "/v1/sync/settings",
            Some(&tok),
            Some(json!({"base_version":1,"ciphertext":ct}))
        )
        .0,
        409
    );
    assert_eq!(
        s.call(
            "PUT",
            "/v1/sync/exclusions",
            Some(&tok),
            Some(json!({"base_version":0,"ciphertext":"!!"}))
        )
        .1["error"],
        "invalid_ciphertext"
    );
    let big = data_encoding::BASE64.encode(&vec![0u8; 300 * 1024]);
    assert_eq!(
        s.call(
            "PUT",
            "/v1/sync/exclusions",
            Some(&tok),
            Some(json!({"base_version":0,"ciphertext":big}))
        )
        .0,
        413
    );

    // Devices unused for 180 days are purged, and their sessions with them.
    s.app.advance_clock(181 * 86_400);
    s.rt.block_on(async { ss_api::db::purge(&app).await.unwrap() });
    let left: i64 = s.rt.block_on(async {
        app.conn()
            .await
            .unwrap()
            .query_one("SELECT count(*) FROM devices", &[])
            .await
            .unwrap()
            .get(0)
    });
    assert_eq!(left, 0);
    s.app.advance_clock(-181 * 86_400);
    assert_eq!(s.call("GET", "/v1/me", Some(&tok), None).0, 401);
}

#[test]
fn client_round_trip_with_ss_account() {
    use ss_account::{state, Kdf, LoginOpts};
    let Some(s) = start("client", |_| {}) else {
        return;
    };
    let (_, pk) = s.call("GET", "/v1/license/key", None, None);
    let server_key = pk["public_key"].as_str().unwrap().to_owned();
    let d1 = tempfile::tempdir().unwrap();
    let d2 = tempfile::tempdir().unwrap();
    let pc1 = ss_store::Store::open(d1.path().join("db")).unwrap();
    let pc2 = ss_store::Store::open(d2.path().join("db")).unwrap();
    let kdf = Kdf::insecure_for_tests();
    // Without the server's key configured the token is rejected.
    state::set_server(&pc1, &s.base, &[]).unwrap();
    let err = state::sign_in(
        &pc1,
        true,
        "ivy@example.com",
        "correct horse",
        &LoginOpts::default(),
        kdf,
    )
    .unwrap_err();
    assert!(err.to_string().contains("rejected"), "{err}");
    state::set_server(&pc1, &s.base, std::slice::from_ref(&server_key)).unwrap();
    let claims = state::refresh_license(&pc1, u64::try_from(s.app.now()).unwrap()).unwrap();
    assert_eq!(claims.st, "free");
    assert!(pc1.license_from_account().unwrap());
    assert_eq!(
        pc1.license().unwrap().status,
        ss_core::entitlement::LicenseStatus::Free
    );

    // Trial through the client; the cached license follows.
    state::client(&pc1).unwrap().start_trial().unwrap();
    let c = state::refresh_license(&pc1, u64::try_from(s.app.now()).unwrap()).unwrap();
    assert_eq!(c.st, "trial");
    let lic = pc1.license().unwrap();
    assert_eq!(
        lic.evaluate(u64::try_from(s.app.now()).unwrap()).0,
        ss_core::entitlement::Tier::Trial
    );

    // Second PC: wrong password, then sign in (trial allows 10 devices).
    state::set_server(&pc2, &s.base, std::slice::from_ref(&server_key)).unwrap();
    let e = state::sign_in(
        &pc2,
        false,
        "ivy@example.com",
        "wrong",
        &LoginOpts::default(),
        kdf,
    )
    .unwrap_err();
    assert_eq!(e.code(), Some("invalid_credentials"));
    state::sign_in(
        &pc2,
        false,
        "IVY@example.com",
        "correct horse",
        &LoginOpts::default(),
        kdf,
    )
    .unwrap();

    // E2E sync: settings and exclusions travel encrypted; merges on conflict.
    pc1.set_setting("web.config", "{\"block_ads\":true}")
        .unwrap();
    assert_eq!(
        state::sync_push(&pc1, "settings", &state::settings_doc(&pc1).unwrap()).unwrap(),
        1
    );
    let doc = state::sync_pull(&pc2, "settings").unwrap().unwrap();
    state::apply_settings(&pc2, &doc).unwrap();
    assert_eq!(
        pc2.get_setting("web.config").unwrap().as_deref(),
        Some("{\"block_ads\":true}")
    );
    pc1.add_exclusion(ss_store::ExclusionKind::Path, "/srv/a", "t")
        .unwrap();
    pc2.add_exclusion(ss_store::ExclusionKind::Path, "/srv/b", "t")
        .unwrap();
    state::sync_merge(
        &pc1,
        "exclusions",
        &state::exclusions_doc(&pc1).unwrap(),
        state::merge_exclusions,
    )
    .unwrap();
    // pc2 has never seen the document: its push conflicts, the merge recovers.
    let merged = state::sync_merge(
        &pc2,
        "exclusions",
        &state::exclusions_doc(&pc2).unwrap(),
        state::merge_exclusions,
    )
    .unwrap();
    assert_eq!(merged["exclusions"].as_array().unwrap().len(), 2);
    let back = state::sync_pull(&pc1, "exclusions").unwrap().unwrap();
    assert_eq!(state::apply_exclusions(&pc1, &back).unwrap(), 1);
    // The server only ever saw ciphertext.
    let app = s.app.clone();
    let raw: Vec<u8> = s.rt.block_on(async move {
        app.conn()
            .await
            .unwrap()
            .query_one(
                "SELECT ciphertext FROM sync_docs WHERE kind = 'settings'",
                &[],
            )
            .await
            .unwrap()
            .get(0)
    });
    assert!(!String::from_utf8_lossy(&raw).contains("block_ads"));

    // Cloud reputation through the client.
    assert_eq!(
        state::anonymous(&pc1)
            .unwrap()
            .reputation(&["00".repeat(32)])
            .unwrap(),
        Vec::new()
    );
    state::anonymous(&pc1)
        .unwrap()
        .telemetry(
            &"cd".repeat(16),
            &jiff::Timestamp::from_second(s.app.now())
                .unwrap()
                .to_zoned(jiff::tz::TimeZone::UTC)
                .date()
                .to_string(),
            &[json!({"event":"app_start","props":{}})],
        )
        .unwrap();

    // pc1 removes pc2; pc2's next refresh signs it out and drops to Free.
    let dev2 = state::session(&pc2).unwrap().device_id;
    state::client(&pc1).unwrap().remove_device(dev2).unwrap();
    let e = state::refresh_license(&pc2, u64::try_from(s.app.now()).unwrap()).unwrap_err();
    assert!(e.to_string().contains("signed out"), "{e}");
    assert!(state::session(&pc2).is_none());
    assert!(!pc2.license_from_account().unwrap());
    // Signing in again re-uses the remembered device only while it exists.
    state::sign_out(&pc1).unwrap();
    assert!(state::session(&pc1).is_none());
    state::sign_in(
        &pc1,
        false,
        "ivy@example.com",
        "correct horse",
        &LoginOpts::default(),
        kdf,
    )
    .unwrap();
    assert_eq!(
        s.call(
            "GET",
            "/v1/me",
            Some(&state::session(&pc1).unwrap().token),
            None
        )
        .1["devices"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn antitheft_console_commands_are_end_to_end_authenticated() {
    use ss_account::{antitheft, state, Kdf, LoginOpts};
    let Some(s) = start("antitheft", |_| {}) else {
        return;
    };
    let (_, pk) = s.call("GET", "/v1/license/key", None, None);
    let server_key = pk["public_key"].as_str().unwrap().to_owned();
    let kdf = Kdf::insecure_for_tests();
    let dir = tempfile::tempdir().unwrap();
    let phone = ss_store::Store::open(dir.path().join("db")).unwrap();
    state::set_server(&phone, &s.base, std::slice::from_ref(&server_key)).unwrap();
    state::sign_in(
        &phone,
        true,
        "jo@example.com",
        "lost my phone",
        &LoginOpts::default(),
        kdf,
    )
    .unwrap();
    let sess = state::session(&phone).unwrap();
    let dev = sess.device_id;

    // Web console: keys derived from the password; the session uses no device slot.
    let keys = ss_account::derive_keys("jo@example.com", "lost my phone", kdf).unwrap();
    let (code, v) = s.call(
        "POST",
        "/v1/console/sessions",
        None,
        Some(json!({"email":"jo@example.com","auth_key":"0".repeat(64)})),
    );
    assert_eq!(
        (code, v["error"].as_str()),
        (401, Some("invalid_credentials"))
    );
    let (code, v) = s.call(
        "POST",
        "/v1/console/sessions",
        None,
        Some(json!({"email":"jo@example.com","auth_key":keys.auth_key})),
    );
    assert_eq!(code, 200, "{v}");
    let console = v["token"].as_str().unwrap().to_owned();
    let (_, me) = s.call("GET", "/v1/me", Some(&console), None);
    assert_eq!(
        me["devices"].as_array().unwrap().len(),
        1,
        "no device added"
    );
    // Console sessions cannot reach device or account-changing endpoints.
    for (m, p) in [
        ("GET", "/v1/license"),
        ("POST", "/v1/me/password"),
        ("GET", "/v1/sync/settings"),
        ("GET", "/v1/device/commands"),
        // Audit C-01: prefixes used to let these through.
        ("POST", "/v1/me/totp/disable"),
        ("POST", "/v1/me/totp/setup"),
        ("DELETE", "/v1/devices/1"),
    ] {
        assert_eq!(s.call(m, p, Some(&console), Some(json!({}))).0, 403, "{p}");
    }

    // Static console page with a strict CSP.
    let r = ureq::get(&format!("{}/console", s.base)).call().unwrap();
    assert!(r
        .header("content-security-policy")
        .unwrap()
        .contains("default-src 'none'"));
    assert!(r.into_string().unwrap().contains("Find my device"));
    let js = ureq::get(&format!("{}/console/argon2.umd.min.js", s.base))
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    assert_eq!(js, ss_api::console::ARGON2_JS);
    assert_eq!(
        match ureq::get(&format!("{}/console/nope.js", s.base)).call() {
            Err(ureq::Error::Status(c, _)) => c,
            _ => 0,
        },
        404
    );

    // A signed locate command from the console reaches the phone and verifies.
    let now = s.app.now();
    let body = antitheft::sign(&keys.sync_key, dev, "locate", "", now).unwrap();
    let (code, v) = s.call(
        "POST",
        &format!("/v1/devices/{dev}/commands"),
        Some(&console),
        Some(body.clone()),
    );
    assert_eq!(code, 201, "{v}");
    let id = v["id"].as_i64().unwrap();
    // A command forged without the password (e.g. by someone with database access).
    let forged = antitheft::sign(&[9u8; 32], dev, "wipe", "", now).unwrap();
    let (_, f) = s.call(
        "POST",
        &format!("/v1/devices/{dev}/commands"),
        Some(&console),
        Some(forged),
    );
    let forged_id = f["id"].as_i64().unwrap();
    // Validation.
    let mut bad = body.clone();
    bad["kind"] = json!("explode");
    assert_eq!(
        s.call(
            "POST",
            &format!("/v1/devices/{dev}/commands"),
            Some(&console),
            Some(bad)
        )
        .0,
        400
    );
    let mut skew = body.clone();
    skew["issued_at"] = json!(now - 3600);
    assert_eq!(
        s.call(
            "POST",
            &format!("/v1/devices/{dev}/commands"),
            Some(&console),
            Some(skew)
        )
        .1["error"],
        "clock_skew"
    );
    assert_eq!(
        s.call(
            "POST",
            "/v1/devices/999999/commands",
            Some(&console),
            Some(body.clone())
        )
        .0,
        404
    );

    let cmds = antitheft::poll(&phone, now).unwrap();
    assert_eq!(cmds.len(), 1, "only the authentic command runs");
    assert_eq!((cmds[0].id, cmds[0].kind.as_str()), (id, "locate"));
    let loc = json!({"lat": 48.1, "lon": 11.5, "accuracy": 20.0, "time": now});
    antitheft::report(&phone, id, "done", Some(&loc)).unwrap();

    // The console sees the forged one rejected and can decrypt the location;
    // the server only stores ciphertext.
    let (_, list) = s.call(
        "GET",
        &format!("/v1/devices/{dev}/commands"),
        Some(&console),
        None,
    );
    let list = list["commands"].as_array().unwrap();
    let get = |i: i64| list.iter().find(|c| c["id"] == i).unwrap().clone();
    assert_eq!(get(forged_id)["status"], "rejected");
    let done = get(id);
    assert_eq!(done["status"], "done");
    let blob = data_encoding::BASE64
        .decode(done["result"].as_str().unwrap().as_bytes())
        .unwrap();
    assert!(!String::from_utf8_lossy(&blob).contains("48.1"));
    let pt = ss_account::open(&keys.sync_key, antitheft::LOCATION_KIND, &blob).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&pt).unwrap(), loc);

    // Replay: the same command queued again is refused by the phone.
    s.call(
        "POST",
        &format!("/v1/devices/{dev}/commands"),
        Some(&console),
        Some(body),
    );
    assert_eq!(antitheft::poll(&phone, now).unwrap(), Vec::new());
    // A signed-in device (holds the sync key) can send commands too.
    let sid = antitheft::send(&phone, dev, "siren", "", now).unwrap();
    let got = antitheft::poll(&phone, now).unwrap();
    assert_eq!(got.iter().map(|c| c.id).collect::<Vec<_>>(), vec![sid]);

    // Console sign-out ends the console session only.
    assert_eq!(
        s.call("DELETE", "/v1/sessions", Some(&console), None).0,
        204
    );
    assert_eq!(s.call("GET", "/v1/me", Some(&console), None).0, 401);
    assert!(state::client(&phone).unwrap().me().is_ok());

    // Results are cleared after a day (console sessions expire after an hour).
    s.app.advance_clock(2 * 86_400);
    let app = s.app.clone();
    s.rt.block_on(async { ss_api::db::purge(&app).await.unwrap() });
    s.app.advance_clock(-2 * 86_400);
    let list = state::client(&phone).unwrap().list_commands(dev).unwrap();
    assert_ne!(list.len(), 0);
    assert!(list.iter().all(|c| c["result"].is_null()));

    // Account deletion from the web console needs the password-derived key.
    let (code, v) = s.call(
        "POST",
        "/v1/console/sessions",
        None,
        Some(json!({"email":"jo@example.com","auth_key":keys.auth_key})),
    );
    assert_eq!(code, 200, "{v}");
    let console = v["token"].as_str().unwrap().to_owned();
    assert_eq!(
        s.call(
            "DELETE",
            "/v1/me",
            Some(&console),
            Some(json!({"auth_key":"0".repeat(64)}))
        )
        .0,
        401
    );
    assert_eq!(
        s.call(
            "DELETE",
            "/v1/me",
            Some(&console),
            Some(json!({"auth_key":keys.auth_key}))
        )
        .0,
        204
    );
    assert_eq!(s.call("GET", "/v1/me", Some(&console), None).0, 401);
    assert!(state::client(&phone).unwrap().me().is_err());
}

#[test]
fn lifetime_plan_purchase_and_refund() {
    let Some(s) = start("lifetime", |_| {}) else {
        return;
    };
    let (tok, _uid) = s.register("lia@example.com", &key('a'));
    let (_, plans) = s.call("GET", "/v1/plans", None, None);
    let lt = plans["plans"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "lifetime")
        .cloned()
        .unwrap();
    assert_eq!(
        (lt["one_time"].as_bool(), lt["interval"].is_null()),
        (Some(true), true)
    );

    // Mock purchase: lifetime status, token st=lifetime, no renewal to cancel.
    assert_eq!(
        s.call(
            "POST",
            "/v1/mock/checkout",
            Some(&tok),
            Some(json!({"plan":"lifetime"}))
        )
        .0,
        200
    );
    let (_, lic) = s.call("GET", "/v1/license", Some(&tok), None);
    assert_eq!(
        (lic["status"].as_str(), lic["tier"].as_str()),
        (Some("lifetime"), Some("premium"))
    );
    let body = lic["token"]
        .as_str()
        .unwrap()
        .split('.')
        .next()
        .unwrap()
        .to_owned();
    let claims: Value = serde_json::from_slice(
        &data_encoding::BASE64URL_NOPAD
            .decode(body.as_bytes())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(claims["st"], "lifetime");
    assert_eq!(
        s.call("POST", "/v1/subscription/cancel", Some(&tok), None)
            .1["error"],
        "no_subscription",
        "nothing renews"
    );
    assert_eq!(
        s.call(
            "POST",
            "/v1/checkout",
            Some(&tok),
            Some(json!({"plan":"lifetime"}))
        )
        .1["error"],
        "already_lifetime"
    );

    // Stripe one-time payment grants it; a refund revokes it.
    let (tok2, uid2) = s.register("lou@example.com", &key('b'));
    // Audit D-01: a cheaper one-time payment with our client_reference_id
    // (or the wrong currency) does not grant Lifetime.
    for (n, amount, cur) in [(0, 499, "eur"), (1, 14_999, "usd")] {
        let cheap = json!({"id":format!("evt_cheap{n}"),"type":"checkout.session.completed","data":{"object":{
            "mode":"payment","payment_status":"paid","payment_intent":format!("pi_cheap{n}"),
            "amount_total":amount,"currency":cur,
            "client_reference_id": uid2.to_string(),"customer":"cus_9"}}});
        assert_eq!(s.webhook("stripe", &cheap, 0).0, 200);
        assert_eq!(
            s.call("GET", "/v1/license", Some(&tok2), None).1["tier"],
            "free",
            "{amount} {cur}"
        );
    }
    let paid = json!({"id":"evt_lt1","type":"checkout.session.completed","data":{"object":{
        "mode":"payment","payment_status":"paid","payment_intent":"pi_123",
        "amount_total":14_999,"currency":"eur",
        "client_reference_id": uid2.to_string(),"customer":"cus_9"}}});
    assert_eq!(s.webhook("stripe", &paid, 0).0, 200);
    assert_eq!(
        s.call("GET", "/v1/license", Some(&tok2), None).1["status"],
        "lifetime"
    );
    // A partial refund keeps the licence; a full refund revokes it.
    let partial = json!({"id":"evt_lt2p","type":"charge.refunded","data":{"object":{"payment_intent":"pi_123","refunded":false}}});
    assert_eq!(s.webhook("stripe", &partial, 0).0, 200);
    assert_eq!(
        s.call("GET", "/v1/license", Some(&tok2), None).1["status"],
        "lifetime"
    );
    let refund = json!({"id":"evt_lt2","type":"charge.refunded","data":{"object":{"payment_intent":"pi_123","refunded":true}}});
    assert_eq!(s.webhook("stripe", &refund, 0).0, 200);
    assert_eq!(
        s.call("GET", "/v1/license", Some(&tok2), None).1["tier"],
        "free"
    );

    // Paddle one-time transaction, then an approved refund adjustment.
    let (tok3, uid3) = s.register("lee@example.com", &key('c'));
    // custom_data is set in the browser: a cheap transaction claiming
    // plan=lifetime is ignored.
    let cheap = json!({"event_id":"evt_p0","event_type":"transaction.completed","data":{
        "id":"txn_0","status":"completed","subscription_id":null,"customer_id":"ctm_1","currency_code":"EUR",
        "details":{"totals":{"grand_total":"499"}},
        "custom_data":{"user_id": uid3.to_string(),"plan":"lifetime"}}});
    assert_eq!(s.webhook("paddle", &cheap, 0).0, 200);
    assert_eq!(
        s.call("GET", "/v1/license", Some(&tok3), None).1["tier"],
        "free"
    );
    let txn = json!({"event_id":"evt_p1","event_type":"transaction.completed","data":{
        "id":"txn_1","status":"completed","subscription_id":null,"customer_id":"ctm_1","currency_code":"EUR",
        "details":{"totals":{"grand_total":"14999"}},
        "custom_data":{"user_id": uid3.to_string(),"plan":"lifetime"}}});
    assert_eq!(s.webhook("paddle", &txn, 0).0, 200);
    assert_eq!(
        s.call("GET", "/v1/license", Some(&tok3), None).1["status"],
        "lifetime"
    );
    let adj = json!({"event_id":"evt_p2","event_type":"adjustment.updated","data":{
        "action":"refund","status":"approved","transaction_id":"txn_1"}});
    assert_eq!(s.webhook("paddle", &adj, 0).0, 200);
    assert_eq!(
        s.call("GET", "/v1/license", Some(&tok3), None).1["tier"],
        "free"
    );
    // The mock lifetime row is untouched by the Paddle refund.
    assert_eq!(
        s.call("GET", "/v1/license", Some(&tok), None).1["status"],
        "lifetime"
    );
}

#[test]
fn signed_vpn_directory() {
    let dir = std::env::temp_dir().join(format!("ss-vpn-dir-{}.json", std::process::id()));
    std::fs::write(
        &dir,
        r#"[{"id":"hk-1","name":"Hong Kong","country":"HK","city":"Hong Kong","endpoint":"hk.example:51820",
             "public_key":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=","subnet":"100.120.0.0/16","premium":true,
             "location":"hk-hkg","stealth":{"endpoint":"hk.example:443"}}]"#,
    )
    .unwrap();
    let path = dir.to_string_lossy().into_owned();
    let Some(s) = start("vpndir", move |c| c.vpn_directory = Some(path.clone())) else {
        return;
    };
    let (tok, _) = s.register("vic@example.com", &key('a'));
    assert_eq!(
        s.call("GET", "/v1/vpn/directory", None, None).0,
        401,
        "needs a session"
    );
    let (c, v) = s.call("GET", "/v1/vpn/directory", Some(&tok), None);
    assert_eq!(c, 200);
    let doc = v["doc"].as_str().unwrap();
    let (_, pk) = s.call("GET", "/v1/license/key", None, None);
    let public: [u8; 32] = hex::decode(pk["public_key"].as_str().unwrap())
        .unwrap()
        .try_into()
        .unwrap();
    let sig: [u8; 64] = hex::decode(v["sig"].as_str().unwrap())
        .unwrap()
        .try_into()
        .unwrap();
    ed25519_dalek::VerifyingKey::from_bytes(&public)
        .unwrap()
        .verify_strict(doc.as_bytes(), &ed25519_dalek::Signature::from_bytes(&sig))
        .unwrap();
    let d: Value = serde_json::from_str(doc).unwrap();
    assert_eq!(
        (d["v"].as_i64(), d["gateways"][0]["location"].as_str()),
        (Some(1), Some("hk-hkg"))
    );
    let _ = std::fs::remove_file(&dir);
}

#[test]
fn vpn_directory_absent() {
    let Some(s) = start("vpnnodir", |_| {}) else {
        return;
    };
    let (tok, _) = s.register("val@example.com", &key('a'));
    assert_eq!(
        s.call("GET", "/v1/vpn/directory", Some(&tok), None).1["error"],
        "no_directory"
    );
}

#[test]
fn definitions_mirror_serves_a_verified_update() {
    use std::time::{SystemTime, UNIX_EPOCH};
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let key = ss_sigdb::generate_key().unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let body = ss_sigdb::BundleBody {
        yara_rules: "rule r { strings: $a = \"marker-xyz\" condition: $a }".into(),
        hashes: Vec::new(),
        web: ss_sigdb::WebLists::default(),
        breaches: ss_sigdb::BreachData::default(),
    };
    let b = ss_sigdb::encode(&body, 7, now, &key).unwrap();
    ss_update::publish(&repo, &b, &key, now, 14 * 86_400, 2).unwrap();
    std::fs::write(repo.join("secret.txt"), b"not served").unwrap();
    let dir = repo.to_string_lossy().into_owned();
    let Some(s) = start("defs", move |c| c.definitions_dir = Some(dir.clone())) else {
        return;
    };
    // A device with no account updates through the mirror.
    let client =
        ss_sigdb::SigStore::open(tmp.path().join("client"), vec![key.verifying_key()]).unwrap();
    let src = ss_update::HttpSource::new(&format!("{}/v1/definitions", s.base));
    let (out, _) = ss_update::update(&src, &client, None, now, |_| Ok(())).unwrap();
    assert!(matches!(out, ss_update::Outcome::Installed { to: 7, .. }));
    let (out, _) = ss_update::update(&src, &client, None, now, |_| Ok(())).unwrap();
    assert_eq!(out, ss_update::Outcome::UpToDate { version: 7 });
    for bad in [
        "/v1/definitions/secret.txt",
        "/v1/definitions/../repo/secret.txt",
        "/v1/definitions/bundles/8.ssdb",
    ] {
        assert_eq!(s.call("GET", bad, None, None).0, 404, "{bad}");
    } // One address cannot pull bundles without limit (memory / bandwidth).
    let codes: Vec<u16> = (0..70)
        .map(|_| {
            s.call("GET", "/v1/definitions/bundles/7.ssdb", None, None)
                .0
        })
        .collect();
    assert!(codes.iter().take(55).all(|c| *c == 200), "{codes:?}");
    assert_eq!(*codes.last().unwrap(), 429);
}

#[test]
fn definitions_mirror_absent() {
    let Some(s) = start("nodefs", |_| {}) else {
        return;
    };
    assert_eq!(
        s.call("GET", "/v1/definitions/manifest.ssm", None, None).0,
        404
    );
}
