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

fn vault_cmd(data: &Path, dir: &Path, stdin: &str, args: &[&str]) -> Output {
    use std::io::Write;
    let mut c = Command::new(env!("CARGO_BIN_EXE_ssctl"))
        .arg("--data-dir")
        .arg(data)
        .args(["vault", "--password-stdin"])
        .args(args)
        .env("SS_VAULT", dir.join("v.ssv"))
        .env("SS_VAULT_AGENT", dir.join("no-agent.sock"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("run ssctl");
    c.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    c.wait_with_output().unwrap()
}

#[test]
fn vault_one_shot_workflow() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    let m = "correct horse battery staple 42\n";
    // Free tier: no vault creation.
    ok(&ssctl(&data, &["license", "set", "free"]));
    let free = vault_cmd(&data, d.path(), m, &["init"]);
    assert!(!free.status.success());
    assert!(String::from_utf8_lossy(&free.stderr).contains("Premium"));
    ok(&ssctl(&data, &["license", "set", "trial"]));
    ok(&vault_cmd(&data, d.path(), m, &["init"]));
    let added = ok(&vault_cmd(
        &data,
        d.path(),
        &format!("{m}S3cret-entry-pw!\n"),
        &[
            "add",
            "--title",
            "Mail",
            "--user",
            "me@example.com",
            "--url",
            "https://mail.example.com",
            "--password",
        ],
    ));
    assert!(added.starts_with("Added "), "{added}");
    std::fs::write(
        d.path().join("in.csv"),
        "name,url,username,password\nOld,https://old.test,u,password1\n",
    )
    .unwrap();
    let imp = ok(&vault_cmd(
        &data,
        d.path(),
        m,
        &["import", d.path().join("in.csv").to_str().unwrap()],
    ));
    assert!(imp.contains("1 added"), "{imp}");
    let list = ok(&vault_cmd(&data, d.path(), m, &["list"]));
    assert!(
        list.contains("Mail") && list.contains("Old") && !list.contains("S3cret"),
        "{list}"
    );
    let show = ok(&vault_cmd(
        &data,
        d.path(),
        m,
        &[
            "show",
            "--reveal",
            list.lines()
                .find(|l| l.contains("Mail"))
                .unwrap()
                .split_whitespace()
                .next()
                .unwrap(),
        ],
    ));
    assert!(show.contains("S3cret-entry-pw!"), "{show}");
    let audit = ok(&vault_cmd(&data, d.path(), m, &["audit"]));
    assert!(audit.contains("weak: 1"), "{audit}");
    let bad = vault_cmd(&data, d.path(), "wrong password here\n", &["list"]);
    assert_eq!(bad.status.code(), Some(2));
    // Export works on Free, too (data never held hostage).
    ok(&ssctl(&data, &["license", "set", "free"]));
    let out = d.path().join("out.csv");
    ok(&vault_cmd(
        &data,
        d.path(),
        m,
        &["export", out.to_str().unwrap()],
    ));
    assert!(std::fs::read_to_string(&out)
        .unwrap()
        .contains("S3cret-entry-pw!"));
    assert!(
        !vault_cmd(&data, d.path(), m, &["export", out.to_str().unwrap()])
            .status
            .success(),
        "never overwrites"
    );
    let raw = std::fs::read_to_string(d.path().join("v.ssv")).unwrap();
    assert!(!raw.contains("S3cret") && !raw.contains("Mail"));
}

fn clean_cmd(data: &Path, home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ssctl"))
        .arg("--data-dir")
        .arg(data)
        .args(args)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("SS_USER_DIR", home.join("user"))
        .env("LOCALAPPDATA", home.join("AppData/Local"))
        .env("APPDATA", home.join("AppData/Roaming"))
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_DATA_HOME")
        .output()
        .expect("run ssctl")
}

#[test]
#[allow(clippy::too_many_lines)] // one workflow over the Phase 8 commands
fn clean_and_browser_workflow() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let home = tmp.path().join("home");
    let docs = home.join("docs");
    std::fs::create_dir_all(&docs).unwrap();
    let s = |p: &Path| p.to_string_lossy().into_owned();
    let run = |args: &[&str]| clean_cmd(&data, &home, args);

    std::fs::write(docs.join("a.bin"), vec![3u8; 4096]).unwrap();
    std::fs::write(docs.join("b.bin"), vec![3u8; 4096]).unwrap();
    std::fs::write(docs.join("big.iso"), vec![1u8; 9000]).unwrap();

    // Free features.
    let o = ok(&run(&[
        "clean",
        "large",
        "--path",
        &s(&docs),
        "--min-mb",
        "0",
        "--top",
        "1",
    ]));
    assert!(o.contains("big.iso") && o.contains("1 file(s)"), "{o}");
    assert!(ok(&run(&["clean", "junk"])).contains("can be freed"));
    assert!(ok(&run(&["clean", "startup", "list"])).contains("item(s)"));
    assert!(ok(&run(&["clean", "top", "-n", "3"])).contains("CPU"));
    assert!(ok(&run(&["clean", "dnd"])).contains("do-not-disturb auto"));
    assert!(ok(&run(&["browser", "info"])).contains("profile"));

    let secret = docs.join("secret.txt");
    std::fs::write(&secret, b"pin 1234").unwrap();
    assert!(ok(&run(&["clean", "shred", &s(&secret)])).contains("add --yes"));
    assert!(secret.exists());
    assert!(ok(&run(&["clean", "shred", "--yes", &s(&secret)])).contains("shredded 1 file(s)"));
    assert!(!secret.exists());

    // Premium features are refused on Free (new installs start on the trial).
    ok(&run(&["license", "set", "free"]));
    for args in [
        &["clean", "dupes", "--path", &s(&docs), "--min-kb", "1"][..],
        &["clean", "boost"],
        &["clean", "dnd", "on"],
        &["clean", "browser"],
        &["browser", "bank", "mybank.example"],
    ] {
        let o = run(args);
        assert_eq!(o.status.code(), Some(2), "{args:?}");
        assert!(
            String::from_utf8_lossy(&o.stderr).contains("Premium"),
            "{args:?}"
        );
    }

    ok(&run(&["license", "set", "trial"]));
    let o = ok(&run(&[
        "clean",
        "dupes",
        "--path",
        &s(&docs),
        "--min-kb",
        "1",
    ]));
    assert!(o.contains("1 group(s)"), "{o}");
    let o = ok(&run(&[
        "clean",
        "dupes",
        "--path",
        &s(&docs),
        "--min-kb",
        "1",
        "--apply",
    ]));
    assert!(o.contains("freed 4.0 KB"), "{o}");
    assert_ne!(docs.join("a.bin").exists(), docs.join("b.bin").exists());
    assert!(ok(&run(&["clean", "dnd", "on"])).contains("do-not-disturb on"));
    assert!(ok(&run(&["clean", "boost"])).contains("startup"));

    // Browser data of a (fake, closed) Chromium profile.
    let prof = if cfg!(windows) {
        home.join("AppData/Local/Chromium/User Data/Default")
    } else {
        home.join(".config/chromium/Default")
    };
    std::fs::create_dir_all(prof.join("Sessions")).unwrap();
    std::fs::write(prof.join("Preferences"), "{}").unwrap();
    std::fs::write(prof.join("Sessions/s1"), b"tabs").unwrap();
    std::fs::write(prof.join("Login Data"), b"keep").unwrap();
    let o = ok(&run(&[
        "clean",
        "browser",
        "--browser",
        "chromium",
        "--item",
        "sessions",
    ]));
    assert!(o.contains("Would clear sessions"), "{o}");
    let o = ok(&run(&[
        "clean",
        "browser",
        "--browser",
        "chromium",
        "--item",
        "sessions",
        "--apply",
    ]));
    assert!(o.contains("removed 1 file(s)"), "{o}");
    assert!(!prof.join("Sessions").exists() && prof.join("Login Data").exists());
    assert_eq!(
        run(&["clean", "browser", "--item", "passwords"])
            .status
            .code(),
        Some(2)
    );

    // Bank Mode site list.
    assert!(ok(&run(&[
        "browser",
        "banks",
        "add",
        "https://www.mybank.example/login"
    ]))
    .contains("added mybank.example"));
    assert!(ok(&run(&["browser", "banks", "list"])).contains("1 site(s)"));
    assert!(ok(&run(&["browser", "banks", "remove", "mybank.example"])).contains("removed"));
    assert_eq!(
        run(&["browser", "banks", "remove", "mybank.example"])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        run(&["browser", "secure", "javascript:alert(1)"])
            .status
            .code(),
        Some(2)
    );
}

#[test]
fn account_commands_without_a_server() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    let out = ok(&ssctl(&data, &["account", "status"]));
    assert!(
        out.contains("not signed in") && out.contains("cloud     on"),
        "{out}"
    );
    let o = ssctl(&data, &["account", "server", "http://example.com"]);
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("https://"));
    let o = ssctl(
        &data,
        &[
            "account",
            "server",
            "https://api.example.com",
            "--license-key",
            "zz",
        ],
    );
    assert!(!o.status.success());
    ok(&ssctl(&data, &["account", "cloud", "off"]));
    ok(&ssctl(&data, &["account", "telemetry", "on"]));
    let out = ok(&ssctl(&data, &["account", "status", "--json"]));
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        (
            v["cloud"].as_bool(),
            v["telemetry"].as_bool(),
            v["signed_in"].as_bool()
        ),
        (Some(false), Some(true), Some(false))
    );
    let o = ssctl(&data, &["account", "trial"]);
    assert!(!o.status.success());
    let o = ssctl(&data, &["account", "delete"]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("--yes"));
    ok(&ssctl(&data, &["account", "logout"]));
}
