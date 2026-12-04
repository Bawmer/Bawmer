//! `ssctl account …` — SecureShield account, license and sync.
//!
//! Works on the local store directly (administrator, like `ssctl license`)
//! and tells a running service to pick up the change. Passwords are read
//! from the terminal without echo, or with `--password-stdin` from the first
//! line(s) of standard input; only a derived key leaves this device.

use crate::fmt_ts;
use crate::vpn::notify_license;
use clap::{Args, Subcommand, ValueEnum};
use serde_json::{json, Value};
use ss_account::{state, Kdf, LoginOpts};
use ss_platform::term;
use ss_store::Store;
use std::path::Path;
use std::process::ExitCode;

type CmdResult = Result<ExitCode, Box<dyn std::error::Error>>;

/// Credentials.
#[derive(Args)]
pub struct Creds {
    /// E-mail address.
    #[arg(long)]
    email: String,
    /// Read the password from the first line of stdin.
    #[arg(long)]
    password_stdin: bool,
}

/// On / off.
#[derive(Clone, Copy, ValueEnum)]
pub enum Switch {
    /// On.
    On,
    /// Off.
    Off,
}

/// Plans.
#[derive(Clone, Copy, ValueEnum)]
pub enum Plan {
    /// Monthly.
    Monthly,
    /// Yearly.
    Yearly,
}

/// Sync direction.
#[derive(Clone, Copy, ValueEnum, Default)]
pub enum Direction {
    /// Merge both ways (default).
    #[default]
    Both,
    /// Upload this device's data only.
    Push,
    /// Download only.
    Pull,
}

/// Two-factor sign-in.
#[derive(Subcommand)]
pub enum TotpCmd {
    /// Start: shows the secret and an otpauth:// link for the authenticator app.
    Setup,
    /// Finish with the first code from the app.
    Confirm {
        /// 6-digit code.
        code: String,
    },
    /// Turn off (needs a current code).
    Disable {
        /// 6-digit code.
        code: String,
    },
}

/// `ssctl account`.
#[derive(Subcommand)]
pub enum AccountCmd {
    /// Set the account server (and trusted license keys of a self-hosted one).
    Server {
        /// `https://…` (`http://` only for localhost).
        url: String,
        /// Extra trusted license public key (hex); repeatable.
        #[arg(long = "license-key")]
        license_keys: Vec<String>,
    },
    /// Create an account and sign this device in.
    Register(Creds),
    /// Sign this device in.
    Login {
        #[command(flatten)]
        creds: Creds,
        /// Authenticator code (two-factor sign-in).
        #[arg(long)]
        totp: Option<String>,
        /// Sign this device out of the account to make room (device limit).
        #[arg(long)]
        replace_device: Option<i64>,
    },
    /// Sign this device out (falls back to Free).
    Logout,
    /// Account, plan, devices.
    Status {
        /// JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Fetch and verify the license now.
    Refresh,
    /// Start the 30-day trial.
    Trial,
    /// Plan comparison.
    Plans,
    /// Buy Premium: prints the checkout link (completes at once on a demo server).
    Upgrade {
        /// Plan.
        #[arg(long, value_enum, default_value = "yearly")]
        plan: Plan,
    },
    /// Stop renewal at the end of the paid period.
    Cancel,
    /// Turn renewal back on.
    Resume,
    /// Devices on the account.
    Devices,
    /// Remove a device (signs it out).
    RemoveDevice {
        /// Device id (`ssctl account devices`).
        id: i64,
    },
    /// Two-factor sign-in with an authenticator app.
    #[command(subcommand)]
    Totp(TotpCmd),
    /// Change the account password (re-encrypts synced data).
    Password {
        /// Read old and new password from the first two lines of stdin.
        #[arg(long)]
        password_stdin: bool,
    },
    /// Delete the account and its data on the server.
    Delete {
        /// Read the password from the first line of stdin.
        #[arg(long)]
        password_stdin: bool,
        /// Confirm.
        #[arg(long)]
        yes: bool,
    },
    /// End-to-end encrypted sync of settings, exclusions and monitored e-mail addresses.
    Sync {
        /// Direction.
        #[arg(value_enum, default_value = "both")]
        direction: Direction,
    },
    /// Cloud hash reputation lookups (default on).
    Cloud {
        /// On or off.
        #[arg(value_enum)]
        switch: Switch,
    },
    /// Anonymous usage statistics (default off).
    Telemetry {
        /// On or off.
        #[arg(value_enum)]
        switch: Switch,
    },
}

fn kdf() -> Kdf {
    // Debug builds only: cheap key derivation for the CLI tests.
    if cfg!(debug_assertions) && std::env::var_os("SS_ACCOUNT_TEST_KDF").is_some() {
        Kdf::insecure_for_tests()
    } else {
        Kdf::default()
    }
}

fn password(
    stdin: bool,
    prompt: &str,
) -> Result<zeroize::Zeroizing<String>, Box<dyn std::error::Error>> {
    Ok(if stdin {
        term::read_stdin_line()?
    } else {
        term::read_secret(prompt)?
    })
}

fn store(data_dir: &Path) -> Result<Store, Box<dyn std::error::Error>> {
    Ok(Store::open(data_dir.join("secureshield.db"))?)
}

fn explain(e: &ss_account::Error) -> String {
    use std::fmt::Write as _;
    match e.code() {
        Some("totp_required") => "two-factor sign-in is on: add --totp <code>".into(),
        Some("device_limit") => {
            let mut s = format!("{e}\n");
            if let ss_account::Error::Api { body, .. } = e {
                for d in body["devices"].as_array().into_iter().flatten() {
                    let _ = writeln!(
                        s,
                        "  {:>6}  {:<24} {:<8} last seen {}",
                        d["id"].as_i64().unwrap_or(0),
                        d["name"].as_str().unwrap_or(""),
                        d["platform"].as_str().unwrap_or(""),
                        d["last_seen_day"].as_str().unwrap_or("")
                    );
                }
            }
            s.push_str("sign in again with --replace-device <id>");
            s
        }
        _ => e.to_string(),
    }
}

fn price(cents: u64) -> String {
    format!("{}.{:02}", cents / 100, cents % 100)
}

fn print_license(st: &Store) -> Result<(), Box<dyn std::error::Error>> {
    let now = u64::try_from(ss_store::now()).unwrap_or(0);
    let lic = st.license()?;
    let (tier, notice) = lic.evaluate(now);
    println!("tier      {tier:?}");
    match lic.status {
        ss_core::entitlement::LicenseStatus::Free => {}
        ss_core::entitlement::LicenseStatus::Trial { started_at } => {
            println!(
                "trial     until {}",
                fmt_ts(
                    i64::try_from(started_at + ss_core::entitlement::TRIAL_SECS)
                        .unwrap_or(i64::MAX)
                )
            );
        }
        ss_core::entitlement::LicenseStatus::Premium { paid_until } => {
            println!(
                "premium   until {}",
                fmt_ts(i64::try_from(paid_until).unwrap_or(i64::MAX))
            );
        }
        ss_core::entitlement::LicenseStatus::Lifetime => {
            println!("premium   lifetime (never expires)");
        }
    }
    if notice != ss_core::entitlement::LicenseNotice::None {
        println!("notice    {notice:?}");
    }
    Ok(())
}

fn status(st: &Store, as_json: bool) -> CmdResult {
    let session = state::session(st);
    let me = session
        .as_ref()
        .and_then(|_| state::client(st).ok())
        .and_then(|c| c.me().ok());
    if as_json {
        let now = u64::try_from(ss_store::now()).unwrap_or(0);
        let (tier, _) = st.license()?.evaluate(now);
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "server": state::server(st), "signed_in": session.is_some(),
                "email": session.as_ref().map(|s| s.email.clone()), "tier": format!("{tier:?}").to_lowercase(),
                "from_account": st.license_from_account()?, "last_refresh": state::last_refresh(st),
                "cloud": state::cloud_enabled(st), "telemetry": state::telemetry_enabled(st), "me": me,
            }))?
        );
        return Ok(ExitCode::SUCCESS);
    }
    println!(
        "server    {}",
        state::server(st).unwrap_or_else(|| "(not set: ssctl account server <url>)".into())
    );
    match &session {
        Some(s) => println!("account   {} (device {})", s.email, s.device_id),
        None => println!("account   not signed in"),
    }
    print_license(st)?;
    if let Some(t) = state::last_refresh(st) {
        println!("verified  {}", fmt_ts(i64::try_from(t).unwrap_or(0)));
    }
    if let Some(me) = &me {
        let l = &me["license"];
        if let Some(sub) = l["subscription"].as_object() {
            let renews = !sub
                .get("cancel_at_period_end")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            println!(
                "billing   {} — {}",
                sub.get("provider").and_then(Value::as_str).unwrap_or("?"),
                if renews {
                    "renews automatically"
                } else {
                    "ends at period end"
                }
            );
        } else if l["trial_available"] == true {
            println!("trial     available (ssctl account trial)");
        }
        println!(
            "2-step    {}",
            if me["totp_enabled"] == true {
                "on"
            } else {
                "off"
            }
        );
        println!(
            "devices   {} of {}",
            me["devices"].as_array().map_or(0, Vec::len),
            me["device_limit"]
        );
    }
    println!(
        "cloud     {}",
        if state::cloud_enabled(st) {
            "on"
        } else {
            "off"
        }
    );
    println!(
        "telemetry {}",
        if state::telemetry_enabled(st) {
            "on"
        } else {
            "off"
        }
    );
    Ok(ExitCode::SUCCESS)
}

fn monitor_path() -> std::path::PathBuf {
    std::env::var_os("SS_MONITOR").map_or_else(ss_vault::monitor::default_path, Into::into)
}

fn merge_emails(local: &Value, remote: Option<&Value>) -> Value {
    let mut all: Vec<String> = local["emails"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    for e in remote
        .and_then(|r| r["emails"].as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if !all.iter().any(|a| a == e) {
            all.push(e.to_owned());
        }
    }
    all.sort();
    json!({ "emails": all })
}

/// Merges a local and (optional) remote sync document.
type Merge = fn(&Value, Option<&Value>) -> Value;

fn sync(st: &Store, dir: Direction) -> Result<(), Box<dyn std::error::Error>> {
    let mon_path = monitor_path();
    let mut monitor = ss_vault::monitor::Monitor::load(&mon_path)?;
    let emails =
        json!({ "emails": monitor.emails().iter().map(|w| w.email.clone()).collect::<Vec<_>>() });
    let docs: [(&str, Value, Merge); 3] = [
        ("settings", state::settings_doc(st)?, |l, r| {
            // Remote wins for keys this device has not set.
            let mut m = r.and_then(Value::as_object).cloned().unwrap_or_default();
            m.extend(l.as_object().cloned().unwrap_or_default());
            Value::Object(m)
        }),
        (
            "exclusions",
            state::exclusions_doc(st)?,
            state::merge_exclusions,
        ),
        ("breach_emails", emails, merge_emails),
    ];
    for (kind, local, merge) in docs {
        let doc = match dir {
            Direction::Push => {
                state::sync_pull(st, kind)?; // learn the current version
                state::sync_push(st, kind, &local)?;
                local
            }
            Direction::Pull => {
                let Some(d) = state::sync_pull(st, kind)? else {
                    println!("{kind:<14} nothing synced yet");
                    continue;
                };
                d
            }
            Direction::Both => state::sync_merge(st, kind, &local, merge)?,
        };
        let n = match kind {
            "settings" => state::apply_settings(st, &doc)?,
            "exclusions" => state::apply_exclusions(st, &doc)?,
            _ => {
                let mut n = 0;
                for e in doc["emails"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    if !monitor.emails().iter().any(|w| w.email == e) && monitor.add(e).is_ok() {
                        n += 1;
                    }
                }
                if n > 0 {
                    monitor.save()?;
                }
                n
            }
        };
        println!("{kind:<14} synced ({n} new here)");
    }
    Ok(())
}

fn password_change(st: &Store, stdin: bool) -> Result<(), Box<dyn std::error::Error>> {
    let s = state::session(st).ok_or("not signed in")?;
    let old = password(stdin, "Current password: ")?;
    let new = password(stdin, "New password: ")?;
    if !stdin && *password(false, "Repeat new password: ")? != *new {
        return Err("the passwords do not match".into());
    }
    if new.chars().count() < 10 {
        return Err("use at least 10 characters".into());
    }
    // Read synced documents with the old key first.
    let kinds = ["settings", "exclusions", "breach_emails"];
    let mut docs = Vec::new();
    for k in kinds {
        if let Some(d) = state::sync_pull(st, k)? {
            docs.push((k, d));
        }
    }
    let ok = ss_account::derive_keys(&s.email, &old, kdf())?;
    let nk = ss_account::derive_keys(&s.email, &new, kdf())?;
    state::client(st)?.change_password(&ok, &nk)?;
    // Sign in again with the new password (stores the new sync key).
    state::sign_in(
        st,
        false,
        &s.email,
        &new,
        &LoginOpts {
            device_id: Some(s.device_id),
            ..LoginOpts::default()
        },
        kdf(),
    )
    .map_err(|e| explain(&e))?;
    for (k, d) in docs {
        state::sync_pull(st, k).ok(); // version only; old ciphertext no longer opens
        let _ = state::sync_push(st, k, &d);
    }
    Ok(())
}

/// Run `ssctl account …`.
#[allow(clippy::too_many_lines)] // one match over the subcommands
pub fn account(data_dir: &Path, cmd: AccountCmd) -> CmdResult {
    let st = store(data_dir)?;
    let now = u64::try_from(ss_store::now()).unwrap_or(0);
    let wrap = |r: Result<(), ss_account::Error>| {
        r.map_err(|e| -> Box<dyn std::error::Error> { explain(&e).into() })
    };
    match cmd {
        AccountCmd::Server { url, license_keys } => {
            state::set_server(&st, &url, &license_keys)?;
            println!("Account server set.");
        }
        AccountCmd::Register(c) => {
            let pw = password(c.password_stdin, "Choose a password: ")?;
            if !c.password_stdin && *password(false, "Repeat password: ")? != *pw {
                return Err("the passwords do not match".into());
            }
            if pw.chars().count() < 10 {
                return Err("use at least 10 characters".into());
            }
            wrap(
                state::sign_in(&st, true, &c.email, &pw, &LoginOpts::default(), kdf()).map(|_| ()),
            )?;
            println!("Account created; this device is signed in.");
            print_license(&st)?;
            notify_license(data_dir);
        }
        AccountCmd::Login {
            creds,
            totp,
            replace_device,
        } => {
            let pw = password(creds.password_stdin, "Password: ")?;
            let opts = LoginOpts {
                totp,
                device_id: None,
                replace_device,
            };
            wrap(state::sign_in(&st, false, &creds.email, &pw, &opts, kdf()).map(|_| ()))?;
            println!("Signed in.");
            print_license(&st)?;
            notify_license(data_dir);
        }
        AccountCmd::Logout => {
            wrap(state::sign_out(&st))?;
            println!("Signed out; this device uses the Free plan.");
            notify_license(data_dir);
        }
        AccountCmd::Status { json } => return status(&st, json),
        AccountCmd::Refresh => {
            wrap(state::refresh_license(&st, now).map(|_| ()))?;
            print_license(&st)?;
            notify_license(data_dir);
        }
        AccountCmd::Trial => {
            wrap(state::client(&st).and_then(|c| c.start_trial()).map(|_| ()))?;
            wrap(state::refresh_license(&st, now).map(|_| ()))?;
            println!("Your 30-day trial has started.");
            print_license(&st)?;
            notify_license(data_dir);
        }
        AccountCmd::Plans => {
            let p = state::anonymous(&st)?.plans()?;
            let cur = p["currency"].as_str().unwrap_or("EUR").to_owned();
            println!("{:<9} {:>16} {:>8}  features", "plan", "price", "devices");
            for x in p["plans"].as_array().into_iter().flatten() {
                let per = x["interval"]
                    .as_str()
                    .map_or(String::new(), |i| format!("/{i}"));
                println!(
                    "{:<9} {:>16} {:>8}  {}",
                    x["id"].as_str().unwrap_or(""),
                    format!("{} {cur}{per}", price(x["price"].as_u64().unwrap_or(0))),
                    x["devices"].as_u64().unwrap_or(1),
                    x["features"].as_array().map_or(0, Vec::len)
                );
            }
            println!(
                "trial: {} days of Premium, once per account",
                p["trial_days"]
            );
        }
        AccountCmd::Upgrade { plan } => {
            let plan = match plan {
                Plan::Monthly => "monthly",
                Plan::Yearly => "yearly",
            };
            let c = state::client(&st)?;
            let v = c.checkout(plan).map_err(|e| explain(&e))?;
            if let Some(url) = v["url"].as_str() {
                println!("Open this link to pay; Premium starts as soon as the payment is confirmed:\n{url}");
                println!("Then run: ssctl account refresh");
            } else {
                c.mock_checkout(plan).map_err(|e| explain(&e))?;
                wrap(state::refresh_license(&st, now).map(|_| ()))?;
                println!("Purchase completed (demo server).");
                print_license(&st)?;
                notify_license(data_dir);
            }
        }
        AccountCmd::Cancel | AccountCmd::Resume => {
            let renew = matches!(cmd, AccountCmd::Resume);
            let v = state::client(&st)?
                .set_renewal(renew)
                .map_err(|e| explain(&e))?;
            let until = fmt_ts(v["paid_until"].as_i64().unwrap_or(0));
            if renew {
                println!("Renewal is on again.");
            } else {
                println!("Renewal stopped. Premium stays active until {until}.");
            }
        }
        AccountCmd::Devices => {
            let me = state::client(&st)?.me().map_err(|e| explain(&e))?;
            println!(
                "{:>6}  {:<24} {:<8} {:<10}",
                "id", "name", "platform", "last seen"
            );
            for d in me["devices"].as_array().into_iter().flatten() {
                println!(
                    "{:>6}  {:<24} {:<8} {:<10}{}",
                    d["id"].as_i64().unwrap_or(0),
                    d["name"].as_str().unwrap_or(""),
                    d["platform"].as_str().unwrap_or(""),
                    d["last_seen_day"].as_str().unwrap_or(""),
                    if d["current"] == true {
                        "  (this device)"
                    } else {
                        ""
                    }
                );
            }
            println!(
                "{} of {} devices",
                me["devices"].as_array().map_or(0, Vec::len),
                me["device_limit"]
            );
        }
        AccountCmd::RemoveDevice { id } => {
            state::client(&st)?
                .remove_device(id)
                .map_err(|e| explain(&e))?;
            println!("Device removed.");
        }
        AccountCmd::Totp(t) => {
            let c = state::client(&st)?;
            match t {
                TotpCmd::Setup => {
                    let v = c.totp("setup", None).map_err(|e| explain(&e))?;
                    println!("Add this to your authenticator app, then run: ssctl account totp confirm <code>");
                    println!("secret  {}", v["secret"].as_str().unwrap_or(""));
                    println!("link    {}", v["uri"].as_str().unwrap_or(""));
                }
                TotpCmd::Confirm { code } => {
                    c.totp("confirm", Some(&code)).map_err(|e| explain(&e))?;
                    println!("Two-factor sign-in is on.");
                }
                TotpCmd::Disable { code } => {
                    c.totp("disable", Some(&code)).map_err(|e| explain(&e))?;
                    println!("Two-factor sign-in is off.");
                }
            }
        }
        AccountCmd::Password { password_stdin } => {
            password_change(&st, password_stdin)?;
            println!("Password changed; other devices are signed out.");
        }
        AccountCmd::Delete {
            password_stdin,
            yes,
        } => {
            if !yes {
                return Err(
                    "this deletes the account and its synced data for good; add --yes".into(),
                );
            }
            let s = state::session(&st).ok_or("not signed in")?;
            let pw = password(password_stdin, "Password: ")?;
            let keys = ss_account::derive_keys(&s.email, &pw, kdf())?;
            state::client(&st)?
                .delete_account(&keys)
                .map_err(|e| explain(&e))?;
            let _ = state::sign_out(&st);
            println!("Account deleted.");
            notify_license(data_dir);
        }
        AccountCmd::Sync { direction } => sync(&st, direction)?,
        AccountCmd::Cloud { switch } | AccountCmd::Telemetry { switch } => {
            let key = if matches!(cmd, AccountCmd::Cloud { .. }) {
                state::CLOUD
            } else {
                state::TELEMETRY
            };
            state::set_flag(&st, key, matches!(switch, Switch::On))?;
            println!(
                "{} {}.",
                if key == state::CLOUD {
                    "Cloud reputation"
                } else {
                    "Usage statistics"
                },
                if matches!(switch, Switch::On) {
                    "on"
                } else {
                    "off"
                }
            );
            println!("Applies within a minute (or when the service starts).");
        }
    }
    Ok(ExitCode::SUCCESS)
}
