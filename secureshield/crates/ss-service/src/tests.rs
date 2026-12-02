use super::service::{self, Config};
use ss_ipc::{Request, Response};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const BASELINE: &str = include_str!("../../../signatures/baseline.yar");
const HASHES: &str = include_str!("../../../signatures/hashes.json");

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
}

/// Data dir with trusted dev key + installed baseline signatures.
fn fixture(name: &str) -> (Fx, Config) {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let watched = tmp.path().join("watched");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&watched).unwrap();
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
    (
        Fx {
            _tmp: tmp,
            data,
            watched,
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
    let threats = user(&Request::Threats { limit: 10 }).threats.unwrap();
    assert_eq!(threats[0].name, "EICAR-Test-File");
    assert_eq!(threats[0].action, "quarantined");
    let q = user(&Request::Quarantine).quarantine.unwrap();
    assert_eq!(q.len(), 1);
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
