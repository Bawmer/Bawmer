use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

#[test]
fn urls_are_forced_to_https() {
    assert_eq!(normalize_url("example.com").unwrap(), "https://example.com");
    assert_eq!(
        normalize_url("http://bank.example/login?x=1").unwrap(),
        "https://bank.example/login?x=1"
    );
    assert_eq!(normalize_url(" https://a.b/ ").unwrap(), "https://a.b/");
    assert_eq!(
        normalize_url("http://127.0.0.1:8080/x").unwrap(),
        "http://127.0.0.1:8080/x",
        "loopback stays"
    );
    assert_eq!(
        normalize_url("HTTP://localhost/").unwrap(),
        "http://localhost/"
    );
    for bad in [
        "",
        "javascript:alert(1)",
        "file:///etc/passwd",
        "data:text/html,x",
        "ftp://x.y",
        "two words.com",
        "intranet",
    ] {
        assert!(normalize_url(bad).is_err(), "{bad}");
    }
    assert_eq!(
        host_of("https://User@Sub.Bank.Example:443/p").as_deref(),
        Some("sub.bank.example")
    );
    assert_eq!(host_of("https://[::1]:8/").as_deref(), Some("::1"));
    assert_eq!(host_of("ftp://x"), None);
}

#[test]
fn profile_is_hardened_and_merged() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("Default")).unwrap();
    std::fs::write(
        d.path().join("Default/Preferences"),
        r#"{"bookmark_bar":{"show":true},"https_only_mode_enabled":false}"#,
    )
    .unwrap();
    prepare_profile(d.path(), Mode::Bank).unwrap();
    let p: Value =
        serde_json::from_slice(&std::fs::read(d.path().join("Default/Preferences")).unwrap())
            .unwrap();
    assert_eq!(p["https_only_mode_enabled"], true, "ours wins");
    assert_eq!(p["bookmark_bar"]["show"], true, "theirs kept");
    assert_eq!(p["profile"]["block_third_party_cookies"], true);
    assert_eq!(p["credentials_enable_service"], false);
    assert_eq!(p["webrtc"]["ip_handling_policy"], "disable_non_proxied_udp");
    assert_eq!(p["secureshield"]["mode"], "bank");
    let ls: Value =
        serde_json::from_slice(&std::fs::read(d.path().join("Local State")).unwrap()).unwrap();
    assert_eq!(ls["dns_over_https"]["mode"], "automatic");
}

#[test]
fn switches() {
    let a = args(
        Path::new("/p"),
        Mode::Bank,
        None,
        &["--x".into()],
        "https://a.b",
    );
    let s: Vec<String> = a.iter().map(|o| o.to_string_lossy().into_owned()).collect();
    assert_eq!(s[0], "--user-data-dir=/p");
    assert!(s.contains(&"--disable-extensions".into()) && s.contains(&"--new-window".into()));
    assert_eq!(
        s[s.len() - 2..],
        ["--x".to_owned(), "https://a.b".to_owned()]
    );
    let a = args(
        Path::new("/p"),
        Mode::Secure,
        Some(Path::new("/ext")),
        &[],
        "https://a.b",
    );
    let s: Vec<String> = a.iter().map(|o| o.to_string_lossy().into_owned()).collect();
    assert!(s.contains(&"--load-extension=/ext".into()));
    assert!(!s.contains(&"--disable-extensions".into()) && !s.contains(&"--new-window".into()));
}

#[test]
fn clipboard_guard_clears_idle_content_once() {
    let t0 = Instant::now();
    let s = Duration::from_secs(1);
    let mut g = ClipboardGuard::new(Duration::from_secs(30), t0);
    assert!(!g.tick(5, t0));
    assert!(!g.tick(5, t0 + 29 * s));
    assert!(g.tick(5, t0 + 30 * s), "idle 30 s");
    g.cleared(6);
    assert!(
        !g.tick(6, t0 + 90 * s),
        "our own clear is not cleared again"
    );
    assert!(!g.tick(7, t0 + 91 * s), "new copy restarts the timer");
    assert!(!g.tick(7, t0 + 120 * s));
    assert!(g.tick(7, t0 + 121 * s));
    assert!(!g.tick(7, t0 + 200 * s), "once per content");
}

#[test]
fn bank_list() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("cfg/banks.json");
    let mut b = BankList::load(&path).unwrap();
    assert_eq!(b.hosts, Vec::<String>::new());
    assert_eq!(
        b.add("https://www.mybank.example/login").unwrap(),
        "mybank.example"
    );
    assert_eq!(b.add("mybank.example").unwrap(), "mybank.example");
    b.add("pay.example").unwrap();
    assert!(b.add("not a site").is_err());
    b.save(&path).unwrap();
    let mut b = BankList::load(&path).unwrap();
    assert_eq!(b.hosts, ["mybank.example", "pay.example"]);
    assert_eq!(
        b.matching("https://online.mybank.example/x"),
        Some("mybank.example")
    );
    assert_eq!(b.matching("https://notmybank.example/"), None);
    assert!(b.remove("www.mybank.example"));
    assert!(!b.remove("mybank.example"));
    std::fs::write(&path, "nope").unwrap();
    assert!(BankList::load(&path).is_err());
}

/// One-request-per-connection HTTP server that records request paths.
fn server() -> (String, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}/", l.local_addr().unwrap().port());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = seen.clone();
    std::thread::spawn(move || {
        for mut c in l.incoming().flatten() {
            let mut buf = [0u8; 4096];
            let n = c.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            if let Some(line) = req.lines().next() {
                s2.lock().unwrap().push(line.to_owned());
            }
            let body = "<html><body><h1>secureshield-ok</h1></body></html>";
            let _ = write!(
                c,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (url, seen)
}

/// Launches the real browser headless when one is installed (CI has
/// Playwright's Chromium): the profile must survive the browser rewriting
/// it, the page must load, and a Bank Mode profile must be gone afterwards.
#[test]
fn real_browser_sessions() {
    let Some(browser) = find() else {
        eprintln!("no browser installed; skipping");
        return;
    };
    let (url, seen) = server();
    let d = tempfile::tempdir().unwrap();
    let mut extra = vec![
        "--headless=new".to_owned(),
        format!("--screenshot={}", d.path().join("s.png").display()),
    ];
    if cfg!(unix) {
        extra.push("--no-sandbox".into());
    }

    let mut o = LaunchOptions::new(Mode::Secure, normalize_url(&url).unwrap());
    o.profile = Some(d.path().join("secure"));
    o.browser = Some(browser.path.clone());
    o.extra_args.clone_from(&extra);
    let r = Session::launch(&o).unwrap().wait().unwrap();
    assert!(!r.ephemeral && !r.profile_removed);
    let prefs: Value = serde_json::from_slice(
        &std::fs::read(d.path().join("secure/Default/Preferences")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        prefs["https_only_mode_enabled"], true,
        "kept after the browser rewrote it"
    );
    assert_eq!(prefs["profile"]["block_third_party_cookies"], true);
    assert!(
        seen.lock().unwrap().iter().any(|l| l.starts_with("GET / ")),
        "{:?}",
        seen.lock().unwrap()
    );

    o.mode = Mode::Bank;
    let s = Session::launch(&o).unwrap();
    let prof = s.profile().to_path_buf();
    assert!(prof.starts_with(std::env::temp_dir()) && prof.exists());
    assert!(s.pid() > 0);
    let r = s.wait().unwrap();
    assert!(r.ephemeral && r.profile_removed);
    assert!(!prof.exists(), "bank profile deleted");
}

#[test]
fn extension_lookup() {
    // Test binaries have no installed extension next to them.
    if std::env::var_os("SS_EXTENSION_DIR").is_none() {
        assert_eq!(extension_dir(), None);
    }
}

#[test]
fn launch_errors_clean_up() {
    let mut o = LaunchOptions::new(Mode::Bank, "https://a.example".into());
    o.browser = Some(PathBuf::from("/definitely/not/a/browser"));
    assert!(Session::launch(&o).is_err());
}
