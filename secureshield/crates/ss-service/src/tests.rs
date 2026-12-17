use super::service::{self, Config};
use ss_ipc::{Request, Response};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const BASELINE: &str = include_str!("../../../signatures/baseline.yar");
const HASHES: &str = include_str!("../../../signatures/hashes.json");
const WEB: &str = include_str!("../../../signatures/web.json");
const BREACHES: &str = include_str!("../../../signatures/breaches.json");

fn hex_key(b: &[u8]) -> String {
    use std::fmt::Write as _;
    b.iter().fold(String::new(), |mut acc, x| {
        let _ = write!(acc, "{x:02x}");
        acc
    })
}

fn eicar() -> Vec<u8> {
    ss_engine::eicar()
}

struct Fx {
    _tmp: tempfile::TempDir,
    data: PathBuf,
    watched: PathBuf,
    docs: PathBuf,
}

/// Data dir with trusted dev key + installed baseline signatures.
fn fixture(name: &str) -> (Fx, Config) {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let watched = tmp.path().join("watched");
    let docs = tmp.path().join("Documents");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&watched).unwrap();
    std::fs::create_dir_all(&docs).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let key = ss_sigdb::generate_key().unwrap();
    let pk = hex_key(key.verifying_key().as_bytes());
    std::fs::write(data.join("trusted_keys.txt"), format!("{pk}\n")).unwrap();
    let hashes: Vec<ss_sigdb::HashSig> = serde_json::from_str(HASHES).unwrap();
    let now = u64::try_from(ss_store::now()).unwrap();
    let bundle = ss_sigdb::encode(
        &ss_sigdb::BundleBody {
            yara_rules: BASELINE.into(),
            hashes,
            web: serde_json::from_str(WEB).unwrap(),
            breaches: serde_json::from_str::<ss_sigdb::BreachSource>(BREACHES)
                .unwrap()
                .compile(),
        },
        1,
        now,
        &key,
    )
    .unwrap();
    let mut agent = ss_agent::Agent::open(&data, ss_engine::Limits::default()).unwrap();
    agent.install_signatures(&bundle).unwrap();
    drop(agent);
    let mut cfg = Config::new(data.clone());
    cfg.instance = format!("{name}{}", std::process::id());
    cfg.debounce = Duration::from_millis(100);
    cfg.first_update_delay = Duration::from_secs(3600);
    cfg.watch_roots = Some(vec![watched.clone()]);
    cfg.shield_roots = Some(vec![docs.clone()]);
    cfg.firewall_refresh = Duration::ZERO;
    // Never clean the real system folders of the machine running the tests.
    cfg.system_clean_roots = Some(ss_clean::sysclean::Roots::default());
    // Only the dedicated behaviour test runs a monitor: in a parallel run,
    // every service would otherwise kill the other tests' lookalike processes.
    cfg.behavior = false;
    cfg.dns = crate::web::DnsConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        upstreams: Some(Vec::new()),
        apply_os: false,
    };
    (
        Fx {
            _tmp: tmp,
            data,
            watched,
            docs,
        },
        cfg,
    )
}

fn wait_until(timeout: Duration, mut f: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

fn call(h: &service::Handle, req: &Request) -> Response {
    ss_ipc::call(h.endpoint(), req).unwrap()
}

fn quarantined(data: &Path) -> usize {
    ss_store::Store::open(data.join("secureshield.db"))
        .unwrap()
        .quarantine_list(false)
        .unwrap()
        .len()
}

#[test]
fn realtime_detects_and_quarantines_new_files() {
    let (fx, cfg) = fixture("rt");
    let h = service::start(&cfg).unwrap();
    assert!(wait_until(Duration::from_secs(5), || !h
        .shared()
        .status()
        .realtime
        .watched
        .is_empty()));

    let bad = fx.watched.join("invoice.pdf.exe");
    std::fs::write(&bad, eicar()).unwrap();
    std::fs::write(fx.watched.join("notes.txt"), b"harmless").unwrap();
    assert!(
        wait_until(Duration::from_secs(15), || !bad.exists()),
        "EICAR not removed by real-time protection"
    );
    assert!(fx.watched.join("notes.txt").exists());
    assert!(wait_until(Duration::from_secs(5), || quarantined(&fx.data) == 1));
    let st = call(&h, &Request::Status).status.unwrap();
    assert_eq!(st.realtime.threats, 1);
    assert!(st.realtime.last_threat.unwrap().contains("EICAR-Test-File"));
    assert_eq!(st.signature_version, Some(1));
    assert!(!st.signatures_stale);
    h.shutdown();
}

#[test]
fn pause_resume_and_control_channel() {
    let (fx, cfg) = fixture("ctl");
    let h = service::start(&cfg).unwrap();
    assert!(wait_until(Duration::from_secs(5), || !h
        .shared()
        .status()
        .realtime
        .watched
        .is_empty()));

    assert!(
        !call(&h, &Request::Pause { minutes: 0 }).ok,
        "range checked"
    );
    let r = call(&h, &Request::Pause { minutes: 5 });
    assert!(r.ok, "{r:?}");
    assert!(call(&h, &Request::Status)
        .status
        .unwrap()
        .realtime
        .paused_until
        .is_some());
    let during = fx.watched.join("during-pause.com");
    std::fs::write(&during, eicar()).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(during.exists(), "paused: not scanned");

    assert!(call(&h, &Request::Resume).ok);
    assert!(call(&h, &Request::Status)
        .status
        .unwrap()
        .realtime
        .paused_until
        .is_none());
    let after = fx.watched.join("after-resume.com");
    std::fs::write(&after, eicar()).unwrap();
    assert!(
        wait_until(Duration::from_secs(15), || !after.exists()),
        "resumed: scanned"
    );

    assert!(call(&h, &Request::Reload).ok);
    assert!(
        call(&h, &Request::Update).ok,
        "queued even without a source (no-op)"
    );
    let r = call(&h, &Request::ScanNow { full: false });
    assert!(r.ok, "{r:?}");

    // Garbage on the channel gets an error response, not a crash.
    {
        use std::io::{Read, Write};
        let mut s = ss_platform::ipc::connect(h.endpoint()).unwrap();
        s.write_all(b"{\"cmd\":\"format_disk\"}\n").unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        assert!(out.contains("\"ok\":false"), "{out}");
    }
    assert!(call(&h, &Request::Status).ok, "still serving");
    h.shutdown();
}

#[test]
fn second_instance_on_same_endpoint_is_refused() {
    let (_fx, cfg) = fixture("dup");
    let h = service::start(&cfg).unwrap();
    let second = service::start(&cfg);
    assert!(
        second.is_err(),
        "control channel must not be shared/squatted"
    );
    h.shutdown();
}

#[cfg(unix)]
#[test]
fn refuses_world_writable_data_dir() {
    use std::os::unix::fs::PermissionsExt;
    let (fx, cfg) = fixture("perm");
    std::fs::set_permissions(&fx.data, std::fs::Permissions::from_mode(0o777)).unwrap();
    let e = service::start(&cfg).unwrap_err();
    assert!(e.contains("writable"), "{e}");
}

#[test]
fn user_channel_serves_data_but_refuses_admin_actions() {
    let (fx, cfg) = fixture("usr");
    let h = service::start(&cfg).unwrap();
    assert!(wait_until(Duration::from_secs(5), || !h
        .shared()
        .status()
        .realtime
        .watched
        .is_empty()));
    let bad = fx.watched.join("x.com");
    std::fs::write(&bad, eicar()).unwrap();
    assert!(wait_until(Duration::from_secs(15), || !bad.exists()));

    let user = |r: &Request| ss_ipc::call(h.user_endpoint(), r).unwrap();
    assert!(user(&Request::Status).status.is_some());
    // The file disappears when it is moved to quarantine; the threat row is
    // written right after, so wait for it.
    let mut threats = Vec::new();
    assert!(wait_until(Duration::from_secs(5), || {
        threats = user(&Request::Threats { limit: 10 }).threats.unwrap();
        !threats.is_empty()
    }));
    assert_eq!(threats[0].name, "EICAR-Test-File");
    assert_eq!(threats[0].action, "quarantined");
    assert!(wait_until(Duration::from_secs(5), || user(
        &Request::Quarantine
    )
    .quarantine
    .unwrap()
    .len()
        == 1));
    assert!(user(&Request::History { limit: 5 }).history.is_some());
    assert!(user(&Request::Schedules).schedules.is_some());
    for admin_only in [
        Request::Pause { minutes: 5 },
        Request::Resume,
        Request::Reload,
        Request::ScanNow { full: true },
    ] {
        let r = user(&admin_only);
        assert!(!r.ok, "{admin_only:?} must be refused on the user channel");
        assert!(r.message.unwrap().contains("administrator"));
    }
    assert!(
        h.shared().status().realtime.paused_until.is_none(),
        "pause was not applied"
    );
    // The admin channel still serves data requests too.
    assert!(call(&h, &Request::Quarantine).quarantine.is_some());
    h.shutdown();
}

fn random_bytes(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x.to_le_bytes()[0]
        })
        .collect()
}

#[test]
fn ransomware_attack_is_detected_frozen_and_rolled_back() {
    let (fx, cfg) = fixture("rw");
    let h = service::start(&cfg).unwrap();
    let mut originals = Vec::new();
    for i in 0..6u64 {
        let p = fx.docs.join(format!("contract-{i}.docx"));
        let content = [b"PK\x03\x04".as_slice(), &random_bytes(4000, 10 + i)].concat();
        std::fs::write(&p, &content).unwrap();
        originals.push((p, content));
    }
    // Wait until every original has been versioned.
    assert!(
        wait_until(Duration::from_secs(15), || h
            .shared()
            .status()
            .shield
            .protected_files
            >= 6),
        "{:?}",
        h.shared().status().shield
    );

    // Attack: overwrite with random bytes.
    for (i, (p, _)) in originals.iter().enumerate() {
        std::fs::write(p, random_bytes(4000, 900 + i as u64)).unwrap();
    }
    assert!(
        wait_until(Duration::from_secs(15), || h
            .shared()
            .status()
            .shield
            .incident
            .is_some()),
        "incident raised"
    );
    let st = call(&h, &Request::Status).status.unwrap();
    let inc = st.shield.incident.unwrap();
    assert!(inc.reason.contains("no longer match"), "{}", inc.reason);
    assert!(st.realtime.last_threat.unwrap().contains("Ransomware"));
    let listed = ss_ipc::call(h.user_endpoint(), &Request::Incidents { limit: 5 })
        .unwrap()
        .incidents
        .unwrap();
    assert_eq!(listed[0].status, "active");

    let rep = ss_shield::rollback(&fx.data, inc.id).unwrap();
    assert!(rep.errors.is_empty(), "{:?}", rep.errors);
    for (p, content) in &originals {
        assert_eq!(
            &std::fs::read(p).unwrap(),
            content,
            "{} restored",
            p.display()
        );
    }
    assert!(
        wait_until(Duration::from_secs(6), || h
            .shared()
            .status()
            .shield
            .incident
            .is_none()),
        "unfrozen after rollback"
    );
    h.shutdown();
}

#[cfg(unix)]
#[test]
fn behavior_shield_stops_a_shadow_copy_deletion_lookalike() {
    let (fx, mut cfg) = fixture("beh");
    cfg.behavior = true;
    let h = service::start(&cfg).unwrap();
    assert!(wait_until(Duration::from_secs(5), || h
        .shared()
        .status()
        .behavior
        .enabled));
    let mut child = std::process::Command::new("sh")
        .args(["-c", "sleep 30 # vssadmin delete shadows /all"])
        .spawn()
        .unwrap();
    assert!(
        wait_until(Duration::from_secs(10), || child
            .try_wait()
            .unwrap()
            .is_some()),
        "process terminated"
    );
    let st = h.shared().status();
    assert!(st.behavior.detections >= 1);
    assert!(st.behavior.last.unwrap().contains("BH-001"));
    let threats = ss_store::Store::open(fx.data.join("secureshield.db"))
        .unwrap()
        .threats(0, 10)
        .unwrap();
    assert!(threats
        .iter()
        .any(|t| t.detection_name == "Behavior.ShadowCopyDeletion" && t.action == "blocked"));
    h.shutdown();
}

fn set_setting(data: &Path, key: &str, json: &str) {
    ss_store::Store::open(data.join("secureshield.db"))
        .unwrap()
        .set_setting(key, json)
        .unwrap();
}

#[test]
fn vpn_locations_follow_the_license() {
    let (fx, mut cfg) = fixture("vpnlic");
    cfg.vpn_timeout = Duration::from_millis(500);
    let h = service::start(&cfg).unwrap();
    let r = call(&h, &Request::VpnGateways);
    let gws = r.gateways.unwrap();
    assert_eq!(gws.len(), 3);
    assert!(
        gws.iter().all(|g| g.available),
        "trial unlocks all locations"
    );
    assert_eq!(h.shared().status().license.tier, "trial");

    ss_store::Store::open(fx.data.join("secureshield.db"))
        .unwrap()
        .set_license(ss_core::entitlement::LicenseStatus::Free)
        .unwrap();
    assert!(call(&h, &Request::VpnReload).ok);
    let gws = call(&h, &Request::VpnGateways).gateways.unwrap();
    let avail: Vec<_> = gws
        .iter()
        .filter(|g| g.available)
        .map(|g| g.id.as_str())
        .collect();
    assert_eq!(avail, ["demo-fra"], "Free: automatic location only");
    let r = call(
        &h,
        &Request::VpnConnect {
            gateway: Some("demo-nyc".into()),
        },
    );
    assert!(!r.ok && r.message.unwrap().contains("Premium"));
    let st = h.shared().status();
    assert_eq!(st.license.tier, "free");
    assert_eq!(
        st.vpn.quota_left,
        Some(ss_core::entitlement::FREE_VPN_MONTHLY_BYTES)
    );
    assert_eq!(st.vpn.split_mode, "all");
    // The user channel may connect / disconnect, but not change settings.
    let user = ss_ipc::call(h.user_endpoint(), &Request::VpnReload).unwrap();
    assert!(!user.ok);
    let user = ss_ipc::call(h.user_endpoint(), &Request::VpnDisconnect).unwrap();
    assert!(user.ok, "{user:?}");
    h.shutdown();
}

#[test]
fn vpn_connect_failure_is_reported_and_leaves_no_kill_switch() {
    let (fx, mut cfg) = fixture("vpnfail");
    cfg.vpn_timeout = Duration::from_millis(500);
    cfg.vpn_iface = "sstestfail".into();
    // A gateway nobody listens on.
    let dead = ss_vpn::directory::Gateway {
        id: "dead".into(),
        name: "Nowhere".into(),
        country: "XX".into(),
        city: "-".into(),
        endpoint: "127.0.0.1:9".into(),
        public_key: ss_vpn::keys::KeyPair::from_seed("dead").public_b64(),
        subnet: "100.99.0.0/16".into(),
        premium: false,
        demo: false,
        location: None,
        stealth: None,
    };
    let settings = ss_vpn::settings::VpnSettings {
        gateways: vec![dead],
        ..Default::default()
    };
    set_setting(
        &fx.data,
        ss_vpn::settings::SETTINGS_KEY,
        &settings.to_json(),
    );
    let h = service::start(&cfg).unwrap();
    let r = call(
        &h,
        &Request::VpnConnect {
            gateway: Some("dead".into()),
        },
    );
    assert!(!r.ok, "{r:?}");
    let vpn = h.shared().status().vpn;
    assert_eq!(vpn.state, "error");
    assert!(!vpn.kill_switch_active);
    assert!(vpn.error.is_some());
    assert!(
        !call(&h, &Request::VpnLeakTest).ok,
        "no leak test without a tunnel"
    );
    h.shutdown();
}

/// Full connect through a real TUN adapter (Linux, `CAP_NET_ADMIN`; run with
/// `SS_TUN_TESTS=1`). Include mode, so the host's routes stay untouched.
#[test]
fn vpn_connects_through_a_tun_adapter() {
    if std::env::var_os("SS_TUN_TESTS").is_none() || !cfg!(target_os = "linux") {
        return;
    }
    let key = ss_vpn::keys::KeyPair::from_seed("service-test-gateway");
    let gw = ss_vpn::gateway::Gateway::start(
        ss_vpn::gateway::GatewayConfig {
            id: "local".into(),
            key: key.clone(),
            listen: "127.0.0.1:0".parse().unwrap(),
            net: "100.99.0.0/16".parse().unwrap(),
            upstream_dns: None,
            max_peers: 4,
        },
        None,
    )
    .unwrap();
    let (fx, mut cfg) = fixture("vpntun");
    cfg.vpn_iface = "sstesttun".into();
    let settings = ss_vpn::settings::VpnSettings {
        gateways: vec![ss_vpn::directory::Gateway {
            id: "local".into(),
            name: "Local".into(),
            country: "XX".into(),
            city: "-".into(),
            endpoint: gw.local_addr().to_string(),
            public_key: key.public_b64(),
            subnet: "100.99.0.0/16".into(),
            premium: true,
            demo: false,
            location: None,
            stealth: None,
        }],
        split: ss_vpn::cidr::SplitConfig {
            mode: ss_vpn::cidr::SplitMode::Include(vec!["100.99.0.0/16".into()]),
            allow_lan: true,
        },
        kill_switch: false,
        ..Default::default()
    };
    set_setting(
        &fx.data,
        ss_vpn::settings::SETTINGS_KEY,
        &settings.to_json(),
    );
    let h = service::start(&cfg).unwrap();
    let r = call(
        &h,
        &Request::VpnConnect {
            gateway: Some("local".into()),
        },
    );
    assert!(r.ok, "{r:?}");
    let leak = call(&h, &Request::VpnLeakTest).leak.unwrap();
    assert!(leak.tunnel_ok, "{leak:?}");
    assert_eq!(leak.gateway.as_deref(), Some("local"));
    let vpn = h.shared().status().vpn;
    assert_eq!(vpn.state, "connected");
    assert_eq!(vpn.split_mode, "include");
    // Traffic counters reach the status on the VPN thread's next refresh.
    assert!(
        wait_until(Duration::from_secs(5), || {
            let v = h.shared().status().vpn;
            v.rx > 0 && v.tx > 0
        }),
        "{vpn:?}"
    );
    assert!(call(&h, &Request::VpnDisconnect).ok);
    assert_eq!(h.shared().status().vpn.state, "disconnected");
    let usage = ss_store::Store::open(fx.data.join("secureshield.db"))
        .unwrap()
        .get_setting(ss_vpn::settings::USAGE_KEY)
        .unwrap();
    assert!(
        usage.is_some_and(|u| !u.contains("\"bytes\":0")),
        "usage counted"
    );
    h.shutdown();
}

fn dns_ask(server: std::net::SocketAddr, name: &str) -> Vec<std::net::IpAddr> {
    let sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    sock.send_to(&ss_web::dns::build_query(0x4242, name, 1), server)
        .unwrap();
    let mut buf = [0u8; 1500];
    let n = sock.recv(&mut buf).unwrap();
    ss_web::dns::answer_ips(&buf[..n])
}

fn mail_with_eicar() -> String {
    use base64::Engine as _;
    let att = base64::engine::general_purpose::STANDARD.encode(eicar());
    format!(
        "From: \"PayPal Service\" <service@paypa1-secure.example>\r\n\
         To: you@example.org\r\nSubject: Your account is suspended\r\n\
         MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
         --b\r\nContent-Type: text/plain\r\n\r\nOpen http://malware.secureshield.test/x now\r\n\
         --b\r\nContent-Type: application/octet-stream; name=\"invoice.pdf.exe\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n{att}\r\n--b--\r\n"
    )
}

#[test]
#[allow(clippy::too_many_lines)] // one end-to-end scenario
fn web_shield_checks_filters_dns_and_scans_mail() {
    use base64::Engine as _;
    let (fx, cfg) = fixture("web");
    let h = service::start(&cfg).unwrap();
    assert!(wait_until(Duration::from_secs(10), || h
        .shared()
        .status()
        .web
        .dns_active));
    let st = h.shared().status().web;
    assert!(
        st.available && st.enabled && st.email,
        "trial has the web shield"
    );
    assert!(st.domains > 10 && st.brands > 10, "{st:?}");
    assert!(st.block.contains(&"malware".to_owned()));

    let v = call(
        &h,
        &Request::WebCheck {
            url: "http://malware.secureshield.test/a.exe".into(),
        },
    )
    .web
    .unwrap();
    assert_eq!(
        (v.action.as_str(), v.category.as_deref()),
        ("block", Some("malware"))
    );
    assert_eq!(v.source, "list");
    let clean = call(
        &h,
        &Request::WebCheck {
            url: "https://example.org/".into(),
        },
    );
    assert_eq!(clean.web.unwrap().action, "allow");
    assert!(
        !call(
            &h,
            &Request::WebCheck {
                url: "mailto:x@y".into()
            }
        )
        .ok
    );

    // DNS filter: blocked names resolve to 0.0.0.0 and are logged.
    let addr: std::net::SocketAddr = st.dns_listen.unwrap().parse().unwrap();
    assert_eq!(
        dns_ask(addr, "www.phishing.secureshield.test"),
        vec![std::net::IpAddr::from([0, 0, 0, 0])]
    );
    assert!(wait_until(Duration::from_secs(5), || {
        call(&h, &Request::WebEvents { limit: 50 })
            .web_events
            .unwrap()
            .iter()
            .any(|e| e.source == "dns" && e.host == "www.phishing.secureshield.test")
    }));
    assert!(wait_until(Duration::from_secs(40), || h
        .shared()
        .status()
        .web
        .blocked_24h
        >= 1));

    // Browser reports: category from our own verdict, bad actions refused.
    let bad = call(
        &h,
        &Request::WebReport {
            url: "http://c2.secureshield.test/".into(),
            action: "delete".into(),
        },
    );
    assert!(!bad.ok);
    assert!(
        call(
            &h,
            &Request::WebReport {
                url: "http://c2.secureshield.test/".into(),
                action: "proceed".into(),
            },
        )
        .ok
    );
    assert!(wait_until(Duration::from_secs(5), || {
        call(&h, &Request::WebEvents { limit: 50 })
            .web_events
            .unwrap()
            .iter()
            .any(|e| e.source == "browser" && e.category.as_deref() == Some("c2"))
    }));

    // E-mail: the user channel may scan; the EICAR attachment is malicious.
    let raw = base64::engine::general_purpose::STANDARD.encode(mail_with_eicar());
    let r = ss_ipc::call(h.user_endpoint(), &Request::EmailScan { raw_b64: raw }).unwrap();
    assert!(r.ok, "{:?}", r.message);
    let m = r.mail.unwrap();
    assert_eq!(m.verdict, "malicious");
    assert!(m.attachments.iter().any(|a| a.threat.is_some()), "{m:?}");
    assert!(m.links.iter().any(|l| l.action == "block"));
    let r = ss_ipc::call(h.user_endpoint(), &Request::WebReload).unwrap();
    assert!(!r.ok, "reload is admin-only");
    assert!(
        !call(
            &h,
            &Request::EmailScan {
                raw_b64: "!!".into()
            }
        )
        .ok
    );

    // Turning the shield off stops the filter.
    set_setting(
        &fx.data,
        ss_web::policy::SETTINGS_KEY,
        &ss_web::WebSettings {
            enabled: false,
            ..ss_web::WebSettings::default()
        }
        .to_json(),
    );
    assert!(call(&h, &Request::WebReload).ok);
    let st = h.shared().status().web;
    assert!(!st.enabled && !st.dns_active, "{st:?}");
    let v = call(
        &h,
        &Request::WebCheck {
            url: "malware.secureshield.test".into(),
        },
    );
    assert_eq!(v.web.unwrap().source, "disabled");

    // Free: no web or e-mail shield.
    set_setting(&fx.data, ss_web::policy::SETTINGS_KEY, "{}");
    ss_store::Store::open(fx.data.join("secureshield.db"))
        .unwrap()
        .set_license(ss_core::entitlement::LicenseStatus::Free)
        .unwrap();
    assert!(call(&h, &Request::WebReload).ok);
    let st = h.shared().status().web;
    assert!(!st.available && !st.dns_active);
    let r = call(
        &h,
        &Request::EmailScan {
            raw_b64: base64::engine::general_purpose::STANDARD.encode(mail_with_eicar()),
        },
    );
    assert!(!r.ok && r.message.unwrap().contains("Premium"));
    h.shutdown();
}

/// With unreachable upstreams the filter runs, but the system DNS is never
/// pointed at it (fail open), and the status says why.
#[test]
fn dns_filter_fails_open_without_working_upstreams() {
    let (_fx, mut cfg) = fixture("web-failopen");
    cfg.dns.apply_os = true;
    let h = service::start(&cfg).unwrap();
    assert!(wait_until(Duration::from_secs(30), || h
        .shared()
        .status()
        .web
        .error
        .is_some_and(|e| e.contains("did not answer"))));
    let st = h.shared().status().web;
    assert!(st.dns_active, "the filter itself keeps running: {st:?}");
    assert!(
        !h.shared()
            .web_dns_os
            .load(std::sync::atomic::Ordering::SeqCst),
        "system DNS must stay unchanged"
    );
    h.shutdown();
}

#[test]
fn breach_lookups_and_password_ranges() {
    let (_fx, cfg) = fixture("breach");
    let h = service::start(&cfg).unwrap();
    assert!(wait_until(Duration::from_secs(10), || h
        .shared()
        .status()
        .breach
        .catalog
        == 3));
    let st = h.shared().status().breach;
    assert!(
        st.available && st.passwords > 10 && st.data_version.is_some(),
        "{st:?}"
    );
    let alice = ss_sigdb::email_key("Alice@Example.com").unwrap();
    let nobody = ss_sigdb::email_key("nobody@example.net").unwrap();
    let r = call(
        &h,
        &Request::BreachCheck {
            keys: vec![alice.clone(), nobody],
        },
    );
    let hits = r.breaches.unwrap();
    assert_eq!(hits.len(), 2);
    assert!(hits.iter().all(|b| b.key == alice));
    assert!(hits
        .iter()
        .any(|b| b.name == "ShopMart" && b.fields.contains(&"password".to_owned())));
    assert!(
        !call(
            &h,
            &Request::BreachCheck {
                keys: vec!["alice@example.com".into()]
            }
        )
        .ok
    );
    assert!(
        !call(
            &h,
            &Request::BreachCheck {
                keys: vec![alice; 40]
            }
        )
        .ok
    );
    // "password" = 5BAA61E4C9B93F3F0682250B6CF8331B7EE68FD8
    let p = call(
        &h,
        &Request::PwnedRange {
            prefix: "5baa6".into(),
        },
    )
    .pwned
    .unwrap();
    assert!(p
        .iter()
        .any(|l| l.starts_with("1E4C9B93F3F0682250B6CF8331B7EE68FD8:")));
    assert!(
        !call(
            &h,
            &Request::PwnedRange {
                prefix: "xyz".into()
            }
        )
        .ok
    );
    h.shutdown();
}

/// Minimal stand-in for the account server: answers a few routes and
/// records request paths.
fn fake_account_server(bad_sha: String) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let log2 = log.clone();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut line = String::new();
            if r.read_line(&mut line).is_err() {
                continue;
            }
            let path = line.split_whitespace().nth(1).unwrap_or("").to_owned();
            let mut len = 0;
            loop {
                let mut h = String::new();
                if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                    break;
                }
                if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0; len];
            let _ = r.read_exact(&mut body);
            log2.lock().unwrap().push(path.clone());
            let (code, json) = match path.as_str() {
                "/v1/reputation" => {
                    let hit = String::from_utf8_lossy(&body).contains(&bad_sha);
                    let results = if hit {
                        format!("[{{\"sha256\":\"{bad_sha}\",\"level\":\"malicious\",\"name\":\"Cloud.Fake\"}}]")
                    } else {
                        "[]".into()
                    };
                    (200, format!("{{\"results\":{results},\"checked\":1}}"))
                }
                "/v1/plans" => (200, r#"{"currency":"EUR","plans":[{"id":"free","price":0,"devices":1},{"id":"yearly","price":5999,"devices":10}]}"#.into()),
                "/v1/sessions" => (401, r#"{"error":"totp_required","message":"enter the code from your authenticator app"}"#.into()),
                _ => (404, r#"{"error":"not_found","message":"not found"}"#.into()),
            };
            let mut s = s;
            let _ = write!(s, "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}", json.len());
        }
    });
    (base, log)
}

#[test]
fn account_actions_and_cloud_reputation() {
    use sha2::Digest;
    use ss_ipc::AccountAction;
    let (fx, mut cfg) = fixture("acct");
    cfg.account_kdf = ss_account::Kdf::insecure_for_tests();
    let content = b"looks harmless, known bad in the cloud".to_vec();
    let sha = hex::encode(sha2::Sha256::digest(&content));
    let (base, log) = fake_account_server(sha);
    let h = service::start(&cfg).unwrap();
    let acct = |a: AccountAction| {
        ss_ipc::call(h.user_endpoint(), &Request::Account { action: a }).unwrap()
    };

    // Not configured: status works, sign-in explains.
    let r = acct(AccountAction::Status);
    let info = r.account.unwrap();
    assert!(r.ok && info.server.is_none() && !info.signed_in);
    assert!(info.cloud && !info.telemetry);
    let r = acct(AccountAction::SignIn {
        email: "a@b.de".into(),
        password: "pw".into(),
        register: false,
        totp: None,
        replace_device: None,
    });
    assert!(!r.ok && r.message.unwrap().contains("no account server"));

    // Configured: plans load, server error codes come through.
    let st = ss_store::Store::open(fx.data.join("secureshield.db")).unwrap();
    ss_account::state::set_server(&st, &base, &[]).unwrap();
    let r = acct(AccountAction::SignIn {
        email: "a@b.de".into(),
        password: "pw".into(),
        register: false,
        totp: None,
        replace_device: None,
    });
    assert_eq!(r.account.unwrap().error.as_deref(), Some("totp_required"));
    let info = acct(AccountAction::Status).account.unwrap();
    assert_eq!(info.server.as_deref(), Some(base.as_str()));
    assert_eq!(info.plans.len(), 2);
    assert!(
        acct(AccountAction::Telemetry { on: true })
            .account
            .unwrap()
            .telemetry
    );
    assert!(!acct(AccountAction::StartTrial).ok, "not signed in");

    // Cloud layer: the account thread pointed the scanners at the server.
    assert!(wait_until(Duration::from_secs(5), || !h
        .shared()
        .status()
        .realtime
        .watched
        .is_empty()));
    let bad = fx.watched.join("cloud.bin");
    std::fs::write(&bad, &content).unwrap();
    assert!(
        wait_until(Duration::from_secs(15), || !bad.exists()),
        "cloud hit not quarantined"
    );
    assert!(log.lock().unwrap().iter().any(|p| p == "/v1/reputation"));
    // Switched off: no more lookups.
    assert!(
        !acct(AccountAction::Cloud { on: false })
            .account
            .unwrap()
            .cloud
    );
    let n = log
        .lock()
        .unwrap()
        .iter()
        .filter(|p| *p == "/v1/reputation")
        .count();
    std::fs::write(fx.watched.join("other.bin"), b"something else").unwrap();
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(
        log.lock()
            .unwrap()
            .iter()
            .filter(|p| *p == "/v1/reputation")
            .count(),
        n
    );
    assert!(acct(AccountAction::SignOut).ok);
    h.shutdown();
}

#[test]
fn failed_definition_checks_are_retried_soon() {
    let hour = Duration::from_secs(3600);
    let mins: Vec<u64> = (1..=6)
        .map(|n| service::retry_delay(n, hour).as_secs() / 60)
        .collect();
    assert_eq!(mins, [5, 10, 20, 40, 60, 60]);
    assert_eq!(
        service::retry_delay(1, Duration::from_secs(120)),
        Duration::from_secs(120),
        "never later than the normal check"
    );
}

#[test]
fn system_cleaning_runs_in_the_background() {
    use ss_clean::junk::Rule;
    use ss_clean::sysclean::{Category, Roots};
    let (fx, mut cfg) = fixture("sysclean");
    let junk = fx.data.parent().unwrap().join("systemp");
    std::fs::create_dir_all(&junk).unwrap();
    let old = junk.join("old.tmp");
    std::fs::write(&old, vec![0u8; 300]).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&old)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(5 * 86_400))
        .unwrap();
    std::fs::write(junk.join("fresh.tmp"), b"x").unwrap();
    let mut roots = Roots::default();
    roots.add(
        Category::SystemTemp,
        junk.clone(),
        Rule {
            min_age: 86_400,
            extensions: Vec::new(),
            top_level_only: false,
            prefix: None,
        },
        true,
    );
    cfg.system_clean_roots = Some(roots);
    let h = service::start(&cfg).unwrap();
    let info = |h: &service::Handle| call(h, &Request::SystemCleanStatus).system_clean.unwrap();
    assert!(wait_until(Duration::from_secs(10), || {
        let i = info(&h);
        !i.busy && i.scanned_at.is_some()
    }));
    let i = info(&h);
    assert_eq!(i.auto_days, 7, "weekly by default");
    let t = i
        .categories
        .iter()
        .find(|c| c.category == "system_temp")
        .unwrap();
    assert_eq!((t.files, t.bytes), (1, 300));
    let bad = call(
        &h,
        &Request::SystemClean {
            categories: vec!["windows".into()],
        },
    );
    assert!(!bad.ok);
    assert!(
        call(
            &h,
            &Request::SystemClean {
                categories: Vec::new()
            }
        )
        .ok
    );
    assert!(wait_until(Duration::from_secs(10), || {
        let i = info(&h);
        !i.busy && i.last_run.is_some()
    }));
    let i = info(&h);
    assert_eq!((i.last_deleted, i.last_freed), (1, 300));
    assert!(!old.exists() && junk.join("fresh.tmp").exists());
    assert!(!call(&h, &Request::SystemCleanAuto { days: 91 }).ok);
    let off = call(&h, &Request::SystemCleanAuto { days: 0 });
    assert_eq!(off.system_clean.unwrap().auto_days, 0);
    h.shutdown();
}
