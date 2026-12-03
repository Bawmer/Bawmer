use super::*;
use ed25519_dalek::Signer;

fn token(sk: &ed25519_dalek::SigningKey, claims: &Value) -> String {
    use data_encoding::BASE64URL_NOPAD as B64;
    let body = B64.encode(claims.to_string().as_bytes());
    format!(
        "{body}.{}",
        B64.encode(&sk.sign(body.as_bytes()).to_bytes())
    )
}

#[test]
fn keys_are_deterministic_and_separate() {
    let a = derive_keys(" Bob@Example.com", "pw", Kdf::insecure_for_tests()).unwrap();
    let b = derive_keys("bob@example.com", "pw", Kdf::insecure_for_tests()).unwrap();
    let c = derive_keys("bob@example.com", "pw2", Kdf::insecure_for_tests()).unwrap();
    assert_eq!(a.auth_key, b.auth_key);
    assert_ne!(a.auth_key, c.auth_key);
    assert_eq!(a.auth_key.len(), 64);
    assert_ne!(
        hex::encode(a.sync_key.as_ref()),
        a.auth_key,
        "sync key is not the auth key"
    );
    assert!(derive_keys("x", "y", Kdf { m_kib: 1, t: 0 }).is_err());
    assert_eq!(Kdf::default().m_kib, 65_536);
}

#[test]
fn seal_open_bound_to_kind() {
    let k = [7u8; 32];
    let ct = seal(&k, "settings", b"{\"a\":1}");
    assert_eq!(open(&k, "settings", &ct).unwrap().as_slice(), b"{\"a\":1}");
    assert!(open(&k, "exclusions", &ct).is_err());
    assert!(open(&[8u8; 32], "settings", &ct).is_err());
    assert!(open(&k, "settings", &ct[..10]).is_err());
}

#[test]
fn tokens() {
    let sk = ed25519_dalek::SigningKey::from_bytes(&[3u8; 32]);
    let keys = parse_keys(&[hex::encode(sk.verifying_key().to_bytes())]).unwrap();
    let claims = json!({"v":1,"uid":1,"dev":2,"st":"premium","until":5000,"started":0,"iat":1000,"exp":2000,"kid":"x"});
    let c = verify_token(&token(&sk, &claims), &keys).unwrap();
    assert_eq!(c.status(), LicenseStatus::Premium { paid_until: 5000 });
    assert_eq!(
        c.license(900).last_verified_at,
        900,
        "clock behind: no extra grace"
    );
    assert_eq!(c.license(3000).last_verified_at, 1000);
    let other = ed25519_dalek::SigningKey::from_bytes(&[4u8; 32]);
    assert!(verify_token(&token(&other, &claims), &keys).is_err());
    assert!(verify_token("garbage", &keys).is_err());
    let mut v2 = claims.clone();
    v2["v"] = json!(2);
    assert!(verify_token(&token(&sk, &v2), &keys).is_err());
    let trial = json!({"v":1,"uid":1,"dev":2,"st":"trial","until":0,"started":77,"iat":1,"exp":2,"kid":"x"});
    assert_eq!(
        verify_token(&token(&sk, &trial), &keys).unwrap().status(),
        LicenseStatus::Trial { started_at: 77 }
    );
    assert!(parse_keys(&["00"]).is_err());
    assert_eq!(parse_keys(PINNED_LICENSE_KEYS).unwrap().len(), 1);
}

#[test]
fn state_without_server() {
    let d = tempfile::tempdir().unwrap();
    let st = ss_store::Store::open(d.path().join("db")).unwrap();
    if DEFAULT_SERVER.is_none() {
        assert!(state::server(&st).is_none());
        assert!(matches!(state::client(&st), Err(Error::State(_))));
        assert!(state::anonymous(&st).is_err());
    }
    assert!(
        state::set_server(&st, "http://evil.example", &[]).is_err(),
        "plain http only for localhost"
    );
    assert!(state::set_server(&st, "https://api.example", &["zz".into()]).is_err());
    state::set_server(&st, "https://api.example/", &[]).unwrap();
    assert_eq!(state::server(&st).as_deref(), Some("https://api.example"));
    assert!(state::session(&st).is_none());
    assert!(matches!(state::client(&st), Err(Error::State(_))));
    assert!(state::cloud_enabled(&st));
    assert!(!state::telemetry_enabled(&st));
    state::set_flag(&st, state::TELEMETRY, true).unwrap();
    assert!(state::telemetry_enabled(&st));
    let id = state::install_id(&st, "2026-12").unwrap();
    assert_eq!(state::install_id(&st, "2026-12").unwrap(), id);
    assert_ne!(
        state::install_id(&st, "2027-01").unwrap(),
        id,
        "rotated monthly"
    );
    assert_eq!(state::trusted_keys(&st).len(), 1);
    // Settings and exclusions documents.
    st.set_setting("web.config", "{\"x\":1}").unwrap();
    st.set_setting("vpn.key", "\"secret\"").unwrap();
    let doc = state::settings_doc(&st).unwrap();
    assert!(doc.get("vpn.key").is_none(), "device secrets never sync");
    let d2 = tempfile::tempdir().unwrap();
    let st2 = ss_store::Store::open(d2.path().join("db")).unwrap();
    assert_eq!(state::apply_settings(&st2, &doc).unwrap(), 1);
    assert_eq!(
        st2.get_setting("web.config").unwrap().as_deref(),
        Some("{\"x\":1}")
    );
    st.add_exclusion(ss_store::ExclusionKind::Hash, &"ab".repeat(32), "t")
        .unwrap();
    let ex = state::exclusions_doc(&st).unwrap();
    let merged = state::merge_exclusions(
        &ex,
        Some(&json!({"exclusions":[{"kind":"path","value":"/tmp/x"}]})),
    );
    assert_eq!(merged["exclusions"].as_array().unwrap().len(), 2);
    assert_eq!(state::apply_exclusions(&st2, &merged).unwrap(), 2);
    assert_eq!(
        state::apply_exclusions(&st2, &merged).unwrap(),
        0,
        "idempotent"
    );
    assert!(state::sign_out(&st).is_ok());
    assert!(Error::State("x".into()).code().is_none());
    let (name, os) = this_device();
    assert!(!name.is_empty() && !os.is_empty());
}
