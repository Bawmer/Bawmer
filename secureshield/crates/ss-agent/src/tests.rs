use super::*;
use ss_sigdb::{BundleBody, HashSig};
use std::fs;

const BASELINE: &str = include_str!("../../../signatures/baseline.yar");
const HASHES: &str = include_str!("../../../signatures/hashes.json");

struct Fixture {
    _tmp: tempfile::TempDir,
    data: PathBuf,
    files: PathBuf,
    key: ed25519_dalek::SigningKey,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let files = tmp.path().join("files");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(files.join("sub")).unwrap();
    let key = ss_sigdb::generate_key().unwrap();
    fs::write(
        data.join("trusted_keys.txt"),
        format!("# dev\n{}\n", hex_pk(&key)),
    )
    .unwrap();
    Fixture {
        _tmp: tmp,
        data,
        files,
        key,
    }
}

fn hex_pk(k: &ed25519_dalek::SigningKey) -> String {
    hex::encode(k.verifying_key().as_bytes())
}

fn bundle(f: &Fixture, version: u64, rules: &str) -> Vec<u8> {
    let hashes: Vec<HashSig> = serde_json::from_str(HASHES).unwrap();
    ss_sigdb::encode(
        &BundleBody {
            yara_rules: rules.into(),
            hashes,
            web: ss_sigdb::WebLists::default(),
            breaches: ss_sigdb::BreachData::default(),
        },
        version,
        0,
        &f.key,
    )
    .unwrap()
}

fn agent(f: &Fixture) -> Agent {
    let mut a = Agent::open(&f.data, Limits::default()).unwrap();
    a.install_signatures(&bundle(f, 1, BASELINE)).unwrap();
    a
}

fn scan(a: &mut Agent, target: &Path, opts: &ScanOptions) -> ScanReport {
    a.scan(
        &[target.to_path_buf()],
        opts,
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap()
}

fn zip_with_eicar() -> Vec<u8> {
    use std::io::Write;
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    w.start_file(
        "payload/eicar.com",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    w.write_all(&ss_engine::eicar()).unwrap();
    w.finish().unwrap().into_inner()
}

#[test]
fn scan_requires_signatures() {
    let f = fixture();
    let mut a = Agent::open(&f.data, Limits::default()).unwrap();
    let err = a
        .scan(
            std::slice::from_ref(&f.files),
            &ScanOptions::default(),
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap_err();
    assert!(matches!(err, AgentError::SigDb(SigDbError::NotInstalled)));
}

#[test]
fn end_to_end_detect_quarantine_restore_exclude() {
    let f = fixture();
    let mut a = agent(&f);
    let eicar = f.files.join("sub/eicar.com");
    fs::write(&eicar, ss_engine::eicar()).unwrap();
    fs::write(f.files.join("clean.txt"), b"nothing to see").unwrap();
    fs::write(f.files.join("bundle.zip"), zip_with_eicar()).unwrap();
    fs::write(
        f.files.join("note.txt"),
        b"Your files have been encrypted. Pay bitcoin to decrypt.",
    )
    .unwrap();

    let r = scan(&mut a, &f.files, &ScanOptions::default());
    assert_eq!(r.stats.files_scanned, 4);
    assert_eq!(r.threats.len(), 3, "{:#?}", r.threats);
    let q: Vec<_> = r
        .threats
        .iter()
        .filter(|t| t.action == ThreatAction::Quarantined)
        .collect();
    assert_eq!(q.len(), 2, "EICAR + zip auto-quarantined");
    assert!(!eicar.exists() && !f.files.join("bundle.zip").exists());
    let zip_t = r
        .threats
        .iter()
        .find(|t| t.path.ends_with("bundle.zip"))
        .unwrap();
    assert_eq!(zip_t.inner_path.as_deref(), Some("payload/eicar.com"));
    let note = r
        .threats
        .iter()
        .find(|t| t.path.ends_with("note.txt"))
        .unwrap();
    assert_eq!(
        note.action,
        ThreatAction::Reported,
        "suspicious is never auto-quarantined"
    );
    assert!(f.files.join("note.txt").exists());

    // History.
    assert_eq!(a.store().scans(1).unwrap()[0].stats.threats_found, 3);
    assert_eq!(a.store().threats(0, 10).unwrap().len(), 3);
    assert_eq!(a.store().quarantine_list(false).unwrap().len(), 2);
    assert_eq!(a.quarantine_consistency().unwrap(), (vec![], vec![]));

    // Restore EICAR with allow-listing: next scan must not detect it.
    let id = r
        .threats
        .iter()
        .find(|t| t.path == eicar)
        .unwrap()
        .quarantine_id
        .clone()
        .unwrap();
    let restored = a.restore(&id[..8], None, false, true).unwrap();
    assert_eq!(fs::read(&restored).unwrap(), ss_engine::eicar());
    assert!(
        a.restore(&id, None, false, false).is_err(),
        "already restored"
    );
    let r2 = scan(&mut a, &f.files, &ScanOptions::default());
    assert!(
        r2.threats.iter().all(|t| !t.path.ends_with("eicar.com")),
        "{:#?}",
        r2.threats
    );
    assert!(eicar.exists());

    // Delete the zip permanently.
    let zid = zip_t.quarantine_id.clone().unwrap();
    a.delete_quarantined(&zid).unwrap();
    assert!(a.delete_quarantined(&zid).is_err());
    assert_eq!(a.quarantine_consistency().unwrap(), (vec![], vec![]));
}

#[test]
fn report_only_policy_never_touches_files() {
    let f = fixture();
    let mut a = agent(&f);
    let p = f.files.join("eicar.com");
    fs::write(&p, ss_engine::eicar()).unwrap();
    let opts = ScanOptions {
        policy: ActionPolicy::ReportOnly,
        ..ScanOptions::default()
    };
    let r = scan(&mut a, &f.files, &opts);
    assert_eq!(r.threats[0].action, ThreatAction::Reported);
    assert!(p.exists());
    // User-initiated quarantine of the reported item.
    let id = a.quarantine_reported(&p).unwrap().expect("is a threat");
    assert!(!p.exists());
    assert_eq!(
        a.store().quarantine_item(&id).unwrap().detection_name,
        "EICAR-Test-File"
    );
}

#[test]
fn verdict_cache_skips_unchanged_files_and_respects_new_signatures() {
    let f = fixture();
    let mut a = agent(&f);
    let cached = ScanOptions {
        use_cache: true,
        ..ScanOptions::default()
    };
    for i in 0..20 {
        fs::write(f.files.join(format!("f{i}.txt")), format!("file {i}")).unwrap();
    }
    let r1 = scan(&mut a, &f.files, &cached);
    assert_eq!((r1.stats.files_scanned, r1.cache_hits), (20, 0));
    let r2 = scan(&mut a, &f.files, &cached);
    assert_eq!(r2.cache_hits, 20);

    // A new bundle that detects one of the files must invalidate the cache.
    let rules = format!("{BASELINE}\nrule NewSig {{ meta: severity = \"pup\" strings: $a = \"file 7\" condition: $a }}");
    a.install_signatures(&bundle(&f, 2, &rules)).unwrap();
    let r3 = scan(&mut a, &f.files, &cached);
    assert_eq!(r3.cache_hits, 0);
    assert_eq!(r3.threats.len(), 1);
    assert_eq!(r3.threats[0].verdict.level, ThreatLevel::Pup);

    // Files with threat verdicts are never cached.
    let r4 = scan(&mut a, &f.files, &cached);
    assert_eq!(r4.cache_hits, 19, "the PUP file is never cached");
}

#[cfg(unix)]
#[test]
fn cache_is_not_fooled_by_restored_mtime() {
    // Regression for the audit finding: swap content, keep size, restore mtime.
    let f = fixture();
    let mut a = agent(&f);
    let opts = ScanOptions {
        use_cache: true,
        ..ScanOptions::default()
    };
    let p = f.files.join("x.com");
    fs::write(&p, vec![b'A'; 68]).unwrap();
    assert!(scan(&mut a, &f.files, &opts).threats.is_empty());
    let mtime = fs::metadata(&p).unwrap().modified().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(&p, ss_engine::eicar()).unwrap();
    fs::File::options()
        .write(true)
        .open(&p)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    assert_eq!(fs::metadata(&p).unwrap().len(), 68);
    let r = scan(&mut a, &f.files, &opts);
    assert_eq!(r.cache_hits, 0);
    assert_eq!(r.threats.len(), 1, "swapped file must be rescanned");
}

#[cfg(unix)]
#[test]
fn writable_trust_store_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture();
    let tk = f.data.join("trusted_keys.txt");
    fs::set_permissions(&tk, fs::Permissions::from_mode(0o666)).unwrap();
    assert!(matches!(
        Agent::open(&f.data, Limits::default()),
        Err(AgentError::Insecure(_))
    ));
    fs::set_permissions(&tk, fs::Permissions::from_mode(0o644)).unwrap();
    fs::set_permissions(&f.data, fs::Permissions::from_mode(0o777)).unwrap();
    assert!(matches!(
        Agent::open(&f.data, Limits::default()),
        Err(AgentError::Insecure(_))
    ));
    fs::set_permissions(&f.data, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(Agent::open(&f.data, Limits::default()).is_ok());
}

#[test]
fn protected_roots_cover_the_os() {
    let roots = protected_roots();
    assert_ne!(roots, Vec::<PathBuf>::new());
    #[cfg(unix)]
    assert!(roots.iter().any(|r| r == Path::new("/usr/bin")));
}

#[test]
fn path_exclusions_and_data_dir_are_skipped() {
    let f = fixture();
    let mut a = agent(&f);
    fs::write(f.files.join("sub/eicar.com"), ss_engine::eicar()).unwrap();
    a.store()
        .add_exclusion(
            ExclusionKind::Path,
            &f.files.join("sub").to_string_lossy(),
            "user",
        )
        .unwrap();
    let r = scan(&mut a, &f.files, &ScanOptions::default());
    assert!(r.threats.is_empty());
    // Scanning the data dir itself finds nothing (vault, db excluded).
    let r = scan(&mut a, &f.data, &ScanOptions::default());
    assert_eq!(r.stats.files_scanned, 0);
}

#[test]
fn signature_rollback_and_replay_protection() {
    let f = fixture();
    let mut a = agent(&f);
    assert_eq!(a.install_signatures(&bundle(&f, 5, BASELINE)).unwrap(), 5);
    assert!(
        a.install_signatures(&bundle(&f, 3, BASELINE)).is_err(),
        "older bundle refused"
    );
    assert!(
        a.install_signatures(&bundle(&f, 6, "rule broken {"))
            .is_err(),
        "invalid rules refused"
    );
    assert_eq!(a.engine().unwrap().sig_version(), 5);
    assert_eq!(a.rollback_signatures().unwrap(), 1);
    assert_eq!(a.engine().unwrap().sig_version(), 1);
    let hist = a.store().signature_history(10).unwrap();
    assert!(hist.iter().any(|(v, _, act)| *v == 1 && act == "rollback"));
    // Reopen: state persists.
    drop(a);
    let a = Agent::open(&f.data, Limits::default()).unwrap();
    assert_eq!(a.engine().unwrap().sig_version(), 1);
}

#[test]
fn untrusted_bundle_rejected() {
    let f = fixture();
    let mut a = Agent::open(&f.data, Limits::default()).unwrap();
    let evil = ss_sigdb::generate_key().unwrap();
    let bytes = ss_sigdb::encode(&BundleBody::default(), 99, 0, &evil).unwrap();
    assert!(matches!(
        a.install_signatures(&bytes),
        Err(AgentError::SigDb(SigDbError::UntrustedKey(_)))
    ));
    assert!(a.engine().is_none());
}

#[test]
fn cancellation_records_cancelled_scan() {
    let f = fixture();
    let mut a = agent(&f);
    for i in 0..10 {
        fs::write(f.files.join(format!("f{i}")), b"x").unwrap();
    }
    let r = a
        .scan(
            std::slice::from_ref(&f.files),
            &ScanOptions::default(),
            &AtomicBool::new(true),
            &mut |_| {},
        )
        .unwrap();
    assert!(r.cancelled);
    assert_eq!(a.store().scans(1).unwrap()[0].status, "cancelled");
}

#[test]
fn progress_callback_and_unreadable_files() {
    let f = fixture();
    let mut a = agent(&f);
    fs::write(f.files.join("a.txt"), b"a").unwrap();
    let mut seen = 0;
    let r = a
        .scan(
            &[f.files.clone(), f.files.join("does-not-exist")],
            &ScanOptions::default(),
            &AtomicBool::new(false),
            &mut |_| seen += 1,
        )
        .unwrap();
    assert_eq!(seen, 1);
    assert_eq!(r.stats.files_skipped, 1);
    assert_eq!(r.errors.len(), 1);
}

#[test]
fn update_from_repository_and_realtime_scan() {
    let f = fixture();
    let mut a = agent(&f);
    // Publish v2 (adds a rule) into a local repository and update from it.
    let repo = f.files.parent().unwrap().join("repo");
    let rules = format!("{BASELINE}\nrule RT {{ meta: severity = \"malicious\" strings: $a = \"RT-MALWARE-MARKER\" condition: $a }}");
    let now_s = u64::try_from(ss_store::now()).unwrap();
    let fresh = |v: u64, r: &str| {
        let hashes: Vec<HashSig> = serde_json::from_str(HASHES).unwrap();
        ss_sigdb::encode(
            &BundleBody {
                yara_rules: r.into(),
                hashes,
                web: ss_sigdb::WebLists::default(),
                breaches: ss_sigdb::BreachData::default(),
            },
            v,
            now_s,
            &f.key,
        )
        .unwrap()
    };
    assert!(a.signatures_stale(), "fixture bundle is published at t=0");
    // An old bundle that a recent check confirmed as the latest is current;
    // a confirmation older than the stale limit is not.
    a.store()
        .set_setting("update.last_success", &(now_s - 3_600).to_string())
        .unwrap();
    assert!(!a.signatures_stale(), "confirmed by a check an hour ago");
    a.store()
        .set_setting("update.last_success", &(now_s - 8 * 86_400).to_string())
        .unwrap();
    assert!(a.signatures_stale(), "last confirmed 8 days ago");
    ss_update::publish(&repo, &fresh(1, BASELINE), &f.key, now_s, 86_400, 1).unwrap();
    ss_update::publish(&repo, &fresh(2, &rules), &f.key, now_s, 86_400, 1).unwrap();
    a.set_update_source(&repo.to_string_lossy()).unwrap();
    let out = a.update(None).unwrap();
    // The client's v1 is a different file than the repository's v1 (different
    // timestamp), so the delta's output hash cannot match and the updater falls
    // back to the full bundle; deltas themselves are covered in ss-update.
    assert!(
        matches!(
            out,
            ss_update::Outcome::Installed {
                to: 2,
                via_delta: false,
                ..
            }
        ),
        "{out:?}"
    );
    assert_eq!(a.engine().unwrap().sig_version(), 2);
    let st = a.update_status().unwrap();
    assert_eq!(st.manifest_version, Some(2));
    assert!(st.last_error.is_none() && st.last_success.is_some());
    assert!(matches!(
        a.update(None).unwrap(),
        ss_update::Outcome::UpToDate { version: 2 }
    ));
    assert!(!a.signatures_stale());

    // Real-time single-file path: malicious -> quarantined; clean -> cached.
    let mal = f.files.join("dropper.bin");
    fs::write(&mal, b"xx RT-MALWARE-MARKER xx").unwrap();
    let t = a
        .scan_file_realtime(&mal, ActionPolicy::Auto)
        .unwrap()
        .expect("detected");
    assert_eq!(t.action, ThreatAction::Quarantined);
    assert!(!mal.exists());
    let clean = f.files.join("ok.txt");
    fs::write(&clean, b"fine").unwrap();
    assert!(a
        .scan_file_realtime(&clean, ActionPolicy::Auto)
        .unwrap()
        .is_none());
    assert_eq!(a.store().threats(0, 10).unwrap()[0].scan_id, None);
}

#[test]
fn failed_update_is_recorded_and_harmless() {
    let f = fixture();
    let mut a = agent(&f);
    assert!(a.update(None).is_err(), "no source configured");
    a.set_update_source("/nonexistent/repo").unwrap();
    assert!(a.update(None).is_err());
    let st = a.update_status().unwrap();
    assert!(st.last_error.is_some());
    assert_eq!(a.engine().unwrap().sig_version(), 1);
}

#[cfg(unix)]
#[test]
fn realtime_refuses_symlinks() {
    let f = fixture();
    let a = agent(&f);
    let target = f.files.join("eicar.com");
    fs::write(&target, ss_engine::eicar()).unwrap();
    let link = f.files.join("link.com");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    // A symlink event is ignored (not a regular file); the real file is handled on its own.
    assert!(a
        .scan_file_realtime(&link, ActionPolicy::Auto)
        .unwrap()
        .is_none());
    assert!(target.exists());
}

#[test]
fn realtime_roots_exist() {
    for r in targets::realtime_roots() {
        assert!(r.is_dir());
    }
}

struct FakeCloud {
    bad: String,
    calls: std::sync::Mutex<Vec<usize>>,
}

impl CloudLookup for FakeCloud {
    fn lookup(&self, hashes: &[String]) -> Vec<(String, ThreatLevel, String)> {
        self.calls.lock().unwrap().push(hashes.len());
        hashes
            .iter()
            .filter(|h| **h == self.bad)
            .map(|h| (h.clone(), ThreatLevel::Malicious, "Cloud.Test".into()))
            .chain(std::iter::once((
                "00".repeat(32),
                ThreatLevel::Clean,
                "ignored".into(),
            )))
            .collect()
    }
}

#[test]
fn cloud_layer_flags_files_the_local_layers_pass() {
    use sha2::Digest;
    let f = fixture();
    let mut a = agent(&f);
    let bad = f.files.join("cloudbad.bin");
    fs::write(&bad, b"harmless-looking but known bad in the cloud").unwrap();
    fs::write(f.files.join("ok.txt"), b"fine").unwrap();
    let sha = hex::encode(sha2::Sha256::digest(fs::read(&bad).unwrap()));
    let cloud = std::sync::Arc::new(FakeCloud {
        bad: sha,
        calls: std::sync::Mutex::default(),
    });
    let opts = ScanOptions {
        policy: ActionPolicy::ReportOnly,
        use_cache: false,
        ..ScanOptions::default()
    };
    assert!(
        scan(&mut a, &f.files, &opts).threats.is_empty(),
        "no cloud: nothing found"
    );
    a.set_cloud(Some(cloud.clone()));
    let r = scan(&mut a, &f.files, &opts);
    assert_eq!(r.threats.len(), 1);
    assert_eq!(
        r.threats[0].verdict.layer,
        ss_core::verdict::DetectionLayer::CloudReputation
    );
    assert_eq!(r.threats[0].verdict.name.as_deref(), Some("Cloud.Test"));
    assert_eq!(
        cloud.calls.lock().unwrap().as_slice(),
        [2],
        "one batched call"
    );
    let hit = a
        .scan_file_realtime(&bad, ActionPolicy::ReportOnly)
        .unwrap();
    assert!(hit.is_some());
    assert!(a
        .scan_file_realtime(&f.files.join("ok.txt"), ActionPolicy::ReportOnly)
        .unwrap()
        .is_none());
    a.set_cloud(None);
    assert!(a
        .scan_file_realtime(&bad, ActionPolicy::ReportOnly)
        .unwrap()
        .is_none());
}
