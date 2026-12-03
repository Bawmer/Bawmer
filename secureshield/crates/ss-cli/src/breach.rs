//! `ssctl breach …` — breach monitoring of the user's e-mail addresses.

macro_rules! out {
    ($($t:tt)*) => {
        println!("{}", crate::safe(&format!($($t)*)))
    };
}

use crate::{fmt_ts, CmdResult};
use clap::Subcommand;
use ss_ipc::Request;
use ss_vault::monitor::{guidance, Finding, Monitor};
use std::path::Path;
use std::process::ExitCode;

#[derive(Subcommand)]
pub enum BreachCmd {
    /// Watched addresses, findings and data state.
    Status,
    /// Watch an e-mail address (checked right away).
    Add {
        /// Address.
        email: String,
    },
    /// Stop watching an address.
    Remove {
        /// Address.
        email: String,
    },
    /// Check all addresses now (exit 1 if new breaches were found).
    Check,
    /// Findings with what to do.
    List {
        /// Include handled ones.
        #[arg(long)]
        all: bool,
    },
    /// Mark a breach as handled.
    Resolve {
        /// Breach id.
        id: String,
        /// Only for this address.
        #[arg(long)]
        email: Option<String>,
    },
}

/// Human text for a guidance step.
pub(crate) fn step_text(step: &str) -> &'static str {
    match step {
        "change_password" => "Change the password for this site.",
        "check_reuse" => {
            "Change it everywhere else you used the same password (ssctl vault audit)."
        }
        "enable_2fa" => "Turn on two-factor authentication for the account.",
        "phishing_watch" => {
            "Expect phishing e-mails, calls or letters that use the leaked details."
        }
        "watch_accounts" => "Watch your bank and card statements.",
        _ => "",
    }
}

fn path() -> std::path::PathBuf {
    std::env::var_os("SS_MONITOR").map_or_else(ss_vault::monitor::default_path, Into::into)
}

/// Run a check against the service. Returns the new findings.
pub(crate) fn run_check(
    data_dir: &Path,
    m: &mut Monitor,
) -> Result<Vec<Finding>, Box<dyn std::error::Error>> {
    let st = crate::vpn::call(data_dir, &Request::Status)?;
    let version = st.status.as_ref().and_then(|s| s.breach.data_version);
    if st.status.as_ref().is_some_and(|s| !s.breach.available) {
        return Err("breach monitoring is a Premium feature (ssctl license show)".into());
    }
    let new = m.check(version, |keys| {
        let r = crate::vpn::call(
            data_dir,
            &Request::BreachCheck {
                keys: keys.to_vec(),
            },
        )
        .map_err(|e| ss_vault::Error::Network(e.to_string()))?;
        r.breaches.ok_or_else(|| {
            ss_vault::Error::Network(r.message.unwrap_or_else(|| "no answer".into()))
        })
    })?;
    m.save()?;
    Ok(new)
}

fn print_finding(f: &Finding) {
    let b = &f.breach;
    out!(
        "{}  {}  ({}, {} accounts) — {}{}",
        b.id,
        b.name,
        b.date,
        b.accounts,
        f.email,
        if f.resolved { "  [handled]" } else { "" }
    );
    out!("    exposed: {}", b.fields.join(", "));
    if !b.description.is_empty() {
        out!("    {}", b.description);
    }
    let g = guidance(b);
    for s in &g.steps {
        out!("    → {}", step_text(s));
    }
    if let Some(u) = g.change_url {
        out!("    change password: {u}");
    }
}

pub fn breach(data_dir: &Path, cmd: BreachCmd) -> CmdResult {
    let p = path();
    let mut m = Monitor::load(&p)?;
    match cmd {
        BreachCmd::Status => {
            out!("monitor file  {}", p.display());
            out!("addresses     {}", m.emails().len());
            for w in m.emails() {
                out!("  {}", w.email);
            }
            let (t, v) = m.last_check();
            out!(
                "last check    {}{}",
                if t > 0 { fmt_ts(t) } else { "never".into() },
                v.map(|v| format!(" (data v{v})")).unwrap_or_default()
            );
            out!("open findings {}", m.open_findings());
        }
        BreachCmd::Add { email } => {
            let e = m.add(&email)?;
            m.save()?;
            out!("Watching {e}.");
            let new = run_check(data_dir, &mut m)?;
            report_new(&new);
            return Ok(if new.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            });
        }
        BreachCmd::Remove { email } => {
            m.remove(&email)?;
            m.save()?;
            println!("Removed.");
        }
        BreachCmd::Check => {
            let new = run_check(data_dir, &mut m)?;
            report_new(&new);
            return Ok(if new.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            });
        }
        BreachCmd::List { all } => {
            let list: Vec<&Finding> = m
                .findings()
                .into_iter()
                .filter(|f| all || !f.resolved)
                .collect();
            if list.is_empty() {
                println!("No breaches found for your addresses.");
            }
            for f in list {
                print_finding(f);
            }
        }
        BreachCmd::Resolve { id, email } => {
            let n = m.resolve(&id, email.as_deref());
            m.save()?;
            println!("{n} finding(s) marked as handled.");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn report_new(new: &[Finding]) {
    if new.is_empty() {
        println!("No new breaches.");
        return;
    }
    println!("{} new breach finding(s):", new.len());
    for f in new {
        print_finding(f);
    }
}
