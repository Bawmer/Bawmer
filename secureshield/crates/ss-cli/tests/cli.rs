//! End-to-end tests of the `ssctl` binary: keygen → trust → build → install →
//! scan (EICAR) → quarantine → restore → history, with exit codes.

use std::path::Path;
use std::process::{Command, Output};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

fn ssctl(data: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ssctl"))
        .arg("--data-dir")
        .arg(data)
        .args(args)
        .output()
        .expect("run ssctl")
}

fn ok(o: &Output) -> String {
    assert!(
        o.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn eicar() -> Vec<u8> {
    [
        "X5O!P%@AP[4\\PZX54(P^)7CC)7}$",
        "EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$",
        "H+H*",
    ]
    .concat()
    .into_bytes()
}

#[test]
#[allow(clippy::too_many_lines)] // one end-to-end workflow, kept in order
fn full_cli_workflow() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let keys = tmp.path().join("keys");
    let files = tmp.path().join("files");
    std::fs::create_dir_all(&files).unwrap();
    let s = |p: &Path| p.to_string_lossy().into_owned();

    // Scanning before signatures exist is an error (exit 2).
    let o = ssctl(&data, &["scan", &s(&files)]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("no signature bundle installed"));

    ok(&ssctl(&data, &["sigdb", "keygen", "--out", &s(&keys)]));
    ok(&ssctl(
        &data,
        &["sigdb", "trust", &s(&keys.join("signing.pub"))],
    ));
    let bundle = tmp.path().join("baseline.ssdb");
    ok(&ssctl(
        &data,
        &[
            "sigdb",
            "build",
            "--rules",
            &format!("{ROOT}/signatures/baseline.yar"),
            "--hashes",
            &format!("{ROOT}/signatures/hashes.json"),
            "--version",
            "1",
            "--key",
            &s(&keys.join("signing.key")),
            "--out",
            &s(&bundle),
        ],
    ));
    assert!(ok(&ssctl(&data, &["sigdb", "install", &s(&bundle)])).contains("v1 active"));
    // Replay of the same version is refused.
    assert_eq!(
        ssctl(&data, &["sigdb", "install", &s(&bundle)])
            .status
            .code(),
        Some(2)
    );

    // Clean scan → exit 0.
    std::fs::write(files.join("clean.txt"), b"hello").unwrap();
    assert!(ok(&ssctl(&data, &["scan", &s(&files)])).contains("No threats found"));

    // EICAR → exit 1, quarantined.
    let e = files.join("eicar.com");
    std::fs::write(&e, eicar()).unwrap();
    let o = ssctl(&data, &["scan", "--json", &s(&files)]);
    assert_eq!(o.status.code(), Some(1));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["threats"][0]["name"], "EICAR-Test-File");
    assert_eq!(v["threats"][0]["action"], "quarantined");
    assert!(!e.exists());
    let id = v["threats"][0]["quarantine_id"]
        .as_str()
        .unwrap()
        .to_owned();

    assert!(ok(&ssctl(&data, &["quarantine", "list"])).contains("EICAR-Test-File"));
    assert!(ok(&ssctl(&data, &["status"])).contains("quarantine    1 item(s)"));
    ok(&ssctl(
        &data,
        &["quarantine", "restore", &id[..10], "--exclude"],
    ));
    assert_eq!(std::fs::read(&e).unwrap(), eicar());
    assert_eq!(
        ssctl(&data, &["scan", &s(&files)]).status.code(),
        Some(0),
        "allow-listed after restore"
    );

    let csv = ok(&ssctl(&data, &["threats", "--csv"]));
    assert!(csv.starts_with("time,path,") && csv.contains("EICAR-Test-File"));
    let hist = ok(&ssctl(&data, &["history"]));
    assert_eq!(hist.lines().count(), 1 + 3);
    assert!(ok(&ssctl(&data, &["exclude", "list"])).contains("hash"));

    // Publisher: build v2, publish v1+v2 into a repository; client updates from it.
    let repo = tmp.path().join("repo");
    let bundle2 = tmp.path().join("v2.ssdb");
    ok(&ssctl(
        &data,
        &[
            "sigdb",
            "build",
            "--rules",
            &format!("{ROOT}/signatures/baseline.yar"),
            "--hashes",
            &format!("{ROOT}/signatures/hashes.json"),
            "--version",
            "2",
            "--key",
            &s(&keys.join("signing.key")),
            "--out",
            &s(&bundle2),
        ],
    ));
    ok(&ssctl(
        &data,
        &[
            "sigdb",
            "publish",
            "--repo",
            &s(&repo),
            "--bundle",
            &s(&bundle),
            "--key",
            &s(&keys.join("signing.key")),
        ],
    ));
    assert!(ok(&ssctl(
        &data,
        &[
            "sigdb",
            "publish",
            "--repo",
            &s(&repo),
            "--bundle",
            &s(&bundle2),
            "--key",
            &s(&keys.join("signing.key"))
        ]
    ))
    .contains("1 delta"));
    ok(&ssctl(
        &data,
        &["update", "--set-source", &s(&repo), "--set-interval", "6"],
    ));
    let up = ok(&ssctl(&data, &["update"]));
    assert!(up.contains("v1 -> v2") && up.contains("delta"), "{up}");
    assert!(ok(&ssctl(&data, &["update"])).contains("up to date (v2)"));
    assert_eq!(
        ssctl(&data, &["update", "--set-interval", "0"])
            .status
            .code(),
        Some(2)
    );

    // Schedules.
    assert!(ok(&ssctl(
        &data,
        &["schedule", "add", "--every", "wed", "--at", "09:30"]
    ))
    .contains("every wed at 09:30"));
    ok(&ssctl(
        &data,
        &[
            "schedule", "add", "--every", "daily", "--at", "23:05", "--full",
        ],
    ));
    let list = ok(&ssctl(&data, &["schedule", "list"]));
    assert!(
        list.contains("quick wed   09:30") && list.contains("full  daily 23:05"),
        "{list}"
    );
    assert_eq!(
        ssctl(
            &data,
            &["schedule", "add", "--every", "someday", "--at", "09:30"]
        )
        .status
        .code(),
        Some(2)
    );
    assert_eq!(
        ssctl(
            &data,
            &["schedule", "add", "--every", "mon", "--at", "25:00"]
        )
        .status
        .code(),
        Some(2)
    );
    ok(&ssctl(&data, &["schedule", "remove", "1"]));
    assert_eq!(ok(&ssctl(&data, &["schedule", "list"])).lines().count(), 1);

    // No service running: a clear error, exit 2.
    let o = ssctl(&data, &["service", "status"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("cannot reach the SecureShield service"));
}
