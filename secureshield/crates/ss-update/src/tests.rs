use super::*;
use ss_sigdb::{BundleBody, HashSig, SigLevel};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

const DAY: u64 = 86_400;
const T0: u64 = 1_800_000_000;

fn bundle(key: &SigningKey, version: u64) -> Vec<u8> {
    let mut rules = String::new();
    for i in 0..=version {
        let _ = writeln!(
            rules,
            "rule r{i} {{ strings: $a = \"marker-{i}-{}\" condition: $a }}",
            "x".repeat(40)
        );
    }
    let body = BundleBody {
        yara_rules: rules,
        hashes: vec![HashSig {
            sha256: format!("{version:064x}"),
            name: format!("H{version}"),
            level: SigLevel::Malicious,
        }],
        web: ss_sigdb::WebLists::default(),
        breaches: ss_sigdb::BreachData::default(),
    };
    ss_sigdb::encode(&body, version, T0, key).unwrap()
}

#[allow(clippy::unnecessary_wraps)] // must match the validator signature
fn ok(_: &ss_sigdb::Bundle) -> std::result::Result<(), String> {
    Ok(())
}

struct Fx {
    _tmp: tempfile::TempDir,
    repo: PathBuf,
    store: SigStore,
    key: SigningKey,
}

fn fx() -> Fx {
    let tmp = tempfile::tempdir().unwrap();
    let key = ss_sigdb::generate_key().unwrap();
    let repo = tmp.path().join("repo");
    let store = SigStore::open(tmp.path().join("client"), vec![key.verifying_key()]).unwrap();
    Fx {
        repo,
        store,
        key,
        _tmp: tmp,
    }
}

#[test]
fn full_then_delta_update() {
    let f = fx();
    publish(&f.repo, &bundle(&f.key, 1), &f.key, T0, 14 * DAY, 2).unwrap();
    let src = DirSource(f.repo.clone());
    let (o, mv) = update(&src, &f.store, None, T0 + 1, ok).unwrap();
    assert!(
        matches!(
            o,
            Outcome::Installed {
                from: None,
                to: 1,
                via_delta: false,
                ..
            }
        ),
        "{o:?}"
    );
    assert_eq!(mv, 1);

    publish(&f.repo, &bundle(&f.key, 2), &f.key, T0 + 10, 14 * DAY, 2).unwrap();
    let m3 = publish(&f.repo, &bundle(&f.key, 3), &f.key, T0 + 20, 14 * DAY, 2).unwrap();
    assert_eq!(
        m3.deltas.iter().map(|d| d.from).collect::<Vec<_>>(),
        vec![2, 1]
    );
    let (o, mv) = update(&src, &f.store, Some(mv), T0 + 30, ok).unwrap();
    match o {
        Outcome::Installed {
            from: Some(1),
            to: 3,
            via_delta: true,
            downloaded,
            ..
        } => {
            assert!(
                downloaded < m3.bundle.size,
                "delta ({downloaded} B) smaller than full bundle ({} B)",
                m3.bundle.size
            );
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(mv, 3);
    let (o, _) = update(&src, &f.store, Some(mv), T0 + 40, ok).unwrap();
    assert_eq!(o, Outcome::UpToDate { version: 3 });
}

#[test]
fn expired_manifest_is_refused() {
    let f = fx();
    publish(&f.repo, &bundle(&f.key, 1), &f.key, T0, DAY, 1).unwrap();
    let e = update(&DirSource(f.repo.clone()), &f.store, None, T0 + DAY, ok).unwrap_err();
    assert!(matches!(e, UpdateError::Expired { .. }), "{e}");
    assert_eq!(f.store.current_version(), None);
}

#[test]
fn replayed_older_manifest_is_refused() {
    let f = fx();
    publish(&f.repo, &bundle(&f.key, 1), &f.key, T0, 14 * DAY, 1).unwrap();
    let old = std::fs::read(f.repo.join("manifest.ssm")).unwrap();
    publish(&f.repo, &bundle(&f.key, 2), &f.key, T0 + 1, 14 * DAY, 1).unwrap();
    let (_, seen) = update(&DirSource(f.repo.clone()), &f.store, None, T0 + 2, ok).unwrap();
    std::fs::write(f.repo.join("manifest.ssm"), old).unwrap();
    let e = update(&DirSource(f.repo.clone()), &f.store, Some(seen), T0 + 3, ok).unwrap_err();
    assert!(
        matches!(
            e,
            UpdateError::Replay {
                offered: 1,
                seen: 2
            }
        ),
        "{e}"
    );
}

#[test]
fn tampered_bundle_and_untrusted_manifest_are_refused() {
    let f = fx();
    publish(&f.repo, &bundle(&f.key, 1), &f.key, T0, 14 * DAY, 1).unwrap();
    // Swap the bundle file: hash no longer matches the signed manifest.
    let mut b = std::fs::read(f.repo.join("bundles/1.ssdb")).unwrap();
    let n = b.len();
    b[n - 70] ^= 1;
    std::fs::write(f.repo.join("bundles/1.ssdb"), &b).unwrap();
    assert!(matches!(
        update(&DirSource(f.repo.clone()), &f.store, None, T0, ok),
        Err(UpdateError::HashMismatch(_))
    ));

    let evil = ss_sigdb::generate_key().unwrap();
    let repo2 = f.repo.with_file_name("evil-repo");
    publish(&repo2, &bundle(&evil, 9), &evil, T0, DAY, 1).unwrap();
    assert!(matches!(
        update(&DirSource(repo2), &f.store, None, T0, ok),
        Err(UpdateError::UntrustedKey(_))
    ));
}

#[test]
fn corrupt_delta_falls_back_to_full_bundle() {
    let f = fx();
    publish(&f.repo, &bundle(&f.key, 1), &f.key, T0, 14 * DAY, 1).unwrap();
    let src = DirSource(f.repo.clone());
    update(&src, &f.store, None, T0, ok).unwrap();
    publish(&f.repo, &bundle(&f.key, 2), &f.key, T0, 14 * DAY, 1).unwrap();
    std::fs::write(
        f.repo.join("deltas/1-2.ssdelta"),
        b"SSDELTA1garbage-garbage-garbage-garbage",
    )
    .unwrap();
    let (o, _) = update(&src, &f.store, None, T0, ok).unwrap();
    assert!(
        matches!(
            o,
            Outcome::Installed {
                to: 2,
                via_delta: false,
                ..
            }
        ),
        "{o:?}"
    );
}

#[test]
fn validation_failure_keeps_active_bundle() {
    let f = fx();
    publish(&f.repo, &bundle(&f.key, 1), &f.key, T0, 14 * DAY, 1).unwrap();
    let src = DirSource(f.repo.clone());
    update(&src, &f.store, None, T0, ok).unwrap();
    publish(&f.repo, &bundle(&f.key, 2), &f.key, T0, 14 * DAY, 1).unwrap();
    let e = update(&src, &f.store, None, T0, |_| {
        Err("rules do not compile".into())
    })
    .unwrap_err();
    assert!(matches!(e, UpdateError::SigDb(SigDbError::Invalid(_))));
    assert_eq!(f.store.current_version(), Some(1));
}

#[test]
fn manifest_paths_cannot_escape_the_repository() {
    for bad in [
        "../x",
        "/etc/passwd",
        "a/../../b",
        "C:\\x",
        "",
        "a//b",
        "./a",
    ] {
        assert!(safe_rel(bad).is_err(), "{bad}");
    }
    assert!(safe_rel("bundles/3.ssdb").is_ok());
    let k = ss_sigdb::generate_key().unwrap();
    let m = Manifest {
        manifest_version: 1,
        issued_at: 0,
        expires_at: u64::MAX,
        latest_version: 1,
        bundle: Artifact {
            file: "../../outside.ssdb".into(),
            sha256: String::new(),
            size: 0,
        },
        deltas: vec![],
    };
    let enc = encode_manifest(&m, &k).unwrap();
    assert!(matches!(
        decode_manifest(&enc, &[k.verifying_key()]),
        Err(UpdateError::Malformed(_))
    ));
}

#[test]
fn delta_rejects_wrong_base() {
    let k = ss_sigdb::generate_key().unwrap();
    let (a, b) = (bundle(&k, 1), bundle(&k, 2));
    let d = make_delta(1, 2, &a, &b).unwrap();
    assert_eq!(apply_delta(&d, 1, &a).unwrap(), b);
    assert!(apply_delta(&d, 5, &a).is_err());
}

/// Minimal HTTP/1.1 file server for the HTTP source test.
fn serve(root: PathBuf, stop: Arc<AtomicBool>) -> (String, std::thread::JoinHandle<()>) {
    use std::io::{BufRead, BufReader, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let addr = format!("http://{}", l.local_addr().unwrap());
    let h = std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            let Ok((mut s, _)) = l.accept() else {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            s.set_nonblocking(false).unwrap();
            let mut line = String::new();
            BufReader::new(&s).read_line(&mut line).unwrap();
            let path = line
                .split_whitespace()
                .nth(1)
                .unwrap_or("/")
                .trim_start_matches('/')
                .to_owned();
            match std::fs::read(root.join(&path)) {
                Ok(body) => {
                    write!(
                        s,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                    .unwrap();
                    s.write_all(&body).unwrap();
                }
                Err(_) => write!(
                    s,
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap(),
            }
        }
    });
    (addr, h)
}

#[test]
fn http_source_end_to_end() {
    let f = fx();
    publish(&f.repo, &bundle(&f.key, 1), &f.key, T0, 14 * DAY, 1).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let (url, h) = serve(f.repo.clone(), stop.clone());
    let src = source_from(&url);
    let (o, _) = update(src.as_ref(), &f.store, None, T0, ok).unwrap();
    assert!(matches!(o, Outcome::Installed { to: 1, .. }));
    assert!(src.get("missing.bin", 10).is_err());
    stop.store(true, Ordering::Relaxed);
    h.join().unwrap();
}
