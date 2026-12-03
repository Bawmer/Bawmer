#![allow(clippy::many_single_char_names)]
use super::*;
use std::fs;

fn random(n: usize, seed: u64) -> Vec<u8> {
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

struct Fx {
    _tmp: tempfile::TempDir,
    data: PathBuf,
    docs: PathBuf,
}

fn fx() -> Fx {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let docs = tmp.path().join("Documents");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&docs).unwrap();
    Fx {
        _tmp: tmp,
        data,
        docs,
    }
}

fn docx(seed: u64) -> Vec<u8> {
    [b"PK\x03\x04".as_slice(), &random(3000, seed)].concat()
}

fn open(f: &Fx) -> Shield {
    let (s, raised) = Shield::open(&f.data, Config::new(vec![f.docs.clone()])).unwrap();
    assert!(raised.is_none());
    s
}

/// Writes the originals and lets the shield capture them.
fn originals(f: &Fx, s: &mut Shield, n: u64) -> Vec<(PathBuf, Vec<u8>)> {
    let mut v = Vec::new();
    for i in 0..n {
        let p = f.docs.join(format!("report-{i}.docx"));
        let content = docx(100 + i);
        fs::write(&p, &content).unwrap();
        s.on_change(&p).unwrap();
        v.push((p, content));
    }
    let txt = f.docs.join("notes.txt");
    let notes = "Quarterly planning notes.\n".repeat(40).into_bytes();
    fs::write(&txt, &notes).unwrap();
    s.on_change(&txt).unwrap();
    v.push((txt, notes));
    v
}

#[test]
fn canary_is_planted_hidden_and_tracked() {
    let f = fx();
    let s = open(&f);
    let canaries: Vec<_> = fs::read_dir(&f.docs)
        .unwrap()
        .flatten()
        .filter(|e| is_canary(&e.path()))
        .collect();
    assert_eq!(canaries.len(), 1);
    assert!(
        canaries[0].file_name().to_string_lossy().starts_with('.'),
        "hidden on Unix"
    );
    // Reopening keeps the same decoy (no duplicates).
    drop(s);
    let _s2 = open(&f);
    assert_eq!(
        fs::read_dir(&f.docs)
            .unwrap()
            .flatten()
            .filter(|e| is_canary(&e.path()))
            .count(),
        1
    );
}

#[test]
fn mass_encryption_raises_incident_and_rollback_restores_everything() {
    let f = fx();
    let mut s = open(&f);
    let files = originals(&f, &mut s, 6);
    assert_eq!(status(&s.store).unwrap().protected_files, 7);

    // Ransomware rewrites files in place with random bytes.
    let mut raised = None;
    for (i, (p, _)) in files.iter().enumerate() {
        fs::write(p, random(3000, 999 + i as u64)).unwrap();
        if let Some(r) = s.on_change(p).unwrap() {
            raised = Some(r);
        }
    }
    let r = raised.expect("incident raised");
    assert!(r.reason.contains("no longer match"), "{}", r.reason);
    let st = status(&s.store).unwrap();
    assert_eq!(st.active_incident, Some(r.id));
    assert_eq!(st.versions, 7, "encrypted content was never captured");

    let rep = rollback(&f.data, r.id).unwrap();
    assert_eq!(rep.errors, Vec::<String>::new());
    assert_eq!(rep.restored.len(), files.len());
    for (p, content) in &files {
        assert_eq!(&fs::read(p).unwrap(), content, "{} restored", p.display());
    }
    assert_eq!(s.store.incident(r.id).unwrap().status, "rolled_back");
    assert!(status(&s.store).unwrap().active_incident.is_none());
}

#[test]
fn encrypt_and_rename_is_recovered_and_leftovers_moved_aside() {
    let f = fx();
    let mut s = open(&f);
    let files = originals(&f, &mut s, 5);
    let mut raised = None;
    for (p, _) in files.iter().take(5) {
        let locked = PathBuf::from(format!("{}.lckd", p.display()));
        fs::write(&locked, random(3000, 7)).unwrap();
        fs::remove_file(p).unwrap();
        if let Some(r) = s.on_rename(p, &locked).unwrap() {
            raised = Some(r);
        }
    }
    let r = raised.expect("incident from suspicious renames");
    let rep = rollback(&f.data, r.id).unwrap();
    for (p, content) in files.iter().take(5) {
        assert_eq!(&fs::read(p).unwrap(), content, "original recreated");
        assert!(
            !PathBuf::from(format!("{}.lckd", p.display())).exists(),
            "encrypted copy moved aside"
        );
    }
    assert!(rep.moved_aside.len() >= 4);
    assert!(f
        .data
        .join("shield/leftovers")
        .join(r.id.to_string())
        .is_dir());
}

#[test]
fn touching_a_canary_raises_immediately_and_freezes_capture() {
    let f = fx();
    let mut s = open(&f);
    let files = originals(&f, &mut s, 2);
    let canary = fs::read_dir(&f.docs)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| is_canary(p))
        .unwrap();
    fs::write(&canary, random(4000, 5)).unwrap();
    let r = s
        .on_change(&canary)
        .unwrap()
        .expect("decoy triggers at once");
    assert!(r.reason.contains("decoy"));
    // During the incident a legitimate-looking write is tracked, not captured.
    let (p, _) = &files[0];
    fs::write(p, docx(4242)).unwrap();
    assert!(s.on_change(p).unwrap().is_none());
    assert_eq!(status(&s.store).unwrap().versions, 3, "frozen");
    let affected: Vec<String> =
        serde_json::from_str(&s.store.incident(r.id).unwrap().affected_json).unwrap();
    assert!(affected.iter().any(|a| a == &p.to_string_lossy()));
    // False alarm path: resolve unfreezes, and decoys are re-planted.
    resolve(&f.data, r.id).unwrap();
    s.refresh_canaries().unwrap();
    assert!(s.on_change(p).unwrap().is_none());
    assert_eq!(status(&s.store).unwrap().versions, 4, "capturing again");
}

#[test]
fn canary_changed_while_off_is_detected_at_start() {
    let f = fx();
    let s = open(&f);
    drop(s);
    let canary = fs::read_dir(&f.docs)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| is_canary(p))
        .unwrap();
    fs::remove_file(&canary).unwrap();
    let (_s, raised) = Shield::open(&f.data, Config::new(vec![f.docs.clone()])).unwrap();
    assert!(raised
        .expect("raised at start")
        .reason
        .contains("protection was off"));
}

#[test]
fn normal_editing_keeps_three_versions_and_no_false_alarm() {
    let f = fx();
    let mut s = open(&f);
    let p = f.docs.join("thesis.docx");
    for i in 0..10 {
        fs::write(&p, docx(i)).unwrap();
        assert!(s.on_change(&p).unwrap().is_none());
    }
    // Ordinary save-as renames do not count.
    let tmp = f.docs.join("draft.tmp");
    fs::write(&tmp, docx(77)).unwrap();
    fs::rename(&tmp, f.docs.join("final.docx")).unwrap();
    assert!(s
        .on_rename(&tmp, &f.docs.join("final.docx"))
        .unwrap()
        .is_none());
    let st = status(&s.store).unwrap();
    assert_eq!(st.versions, 3 + 1);
    assert!(st.active_incident.is_none());
}

#[test]
fn baseline_captures_existing_files_in_steps() {
    let f = fx();
    for i in 0..25 {
        fs::write(
            f.docs.join(format!("old-{i}.txt")),
            format!("existing document {i}\n").repeat(10),
        )
        .unwrap();
    }
    let mut s = open(&f);
    let mut steps = 0;
    while s.baseline_step(10).unwrap().is_some() {
        steps += 1;
        assert!(steps < 20);
    }
    assert!(steps >= 3, "ran incrementally");
    assert_eq!(
        status(&s.store).unwrap().protected_files,
        25,
        "canary excluded"
    );
}

#[test]
fn quota_evicts_old_versions_and_their_blobs() {
    let f = fx();
    let mut cfg = Config::new(vec![f.docs.clone()]);
    cfg.quota = 8000; // ~2.6 versions of 3 KiB
    let (mut s, _) = Shield::open(&f.data, cfg).unwrap();
    let p = f.docs.join("big.docx");
    for i in 0..5 {
        fs::write(&p, docx(i)).unwrap();
        s.on_change(&p).unwrap();
    }
    let st = status(&s.store).unwrap();
    assert!(st.stored_bytes <= 8000, "{st:?}");
    let blob_files = walkdir::WalkDir::new(f.data.join("shield/objects"))
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .count();
    assert_eq!(
        blob_files as u64, st.versions,
        "evicted blobs deleted from disk"
    );
}

#[test]
fn uninstall_removes_only_untouched_decoys() {
    let f = fx();
    let docs2 = f.docs.parent().unwrap().join("Pictures");
    fs::create_dir_all(&docs2).unwrap();
    let (s, _) = Shield::open(&f.data, Config::new(vec![f.docs.clone(), docs2.clone()])).unwrap();
    drop(s);
    let decoy = |d: &Path| {
        fs::read_dir(d)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| is_canary(p))
    };
    let (d1, d2) = (decoy(&f.docs).unwrap(), decoy(&docs2).unwrap());
    // The user replaced one decoy's content: it is no longer ours to delete.
    fs::write(&d2, b"user data").unwrap();
    // A look-alike name we never recorded is ignored too.
    let stranger = f.docs.join(".ss-decoy-abcd.docx");
    fs::write(&stranger, b"x").unwrap();
    assert_eq!(remove_decoys(&f.data).unwrap(), 1);
    assert!(!d1.exists());
    assert!(d2.exists() && stranger.exists());
    assert_eq!(remove_decoys(&f.data).unwrap(), 0, "list cleared");
}
