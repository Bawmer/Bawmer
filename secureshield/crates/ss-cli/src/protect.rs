//! `ssctl shield …`, `ssctl firewall …` and `ssctl behavior …`.

use crate::{fmt_ts, CmdResult};
use clap::Subcommand;
use ss_firewall::{Direction, RuleAction};
use ss_store::Store;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Subcommand, Clone, Copy)]
pub enum ShieldCmd {
    /// Protected files, stored versions and the active incident.
    Status,
    /// Recent ransomware incidents.
    Incidents {
        /// Number of incidents.
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },
    /// Restore the files of an incident to their last good version (admin).
    Rollback {
        /// Incident id.
        id: i64,
    },
    /// Close an incident as a false alarm without restoring (admin).
    Resolve {
        /// Incident id.
        id: i64,
    },
    /// Delete the hidden decoy files the shield planted (used on uninstall).
    RemoveDecoys,
}

#[derive(Subcommand)]
pub enum FirewallCmd {
    /// Windows Firewall profiles, stealth mode and SecureShield rules.
    Status,
    /// Block a program (outbound, or inbound with --in).
    Block {
        /// Absolute path of the .exe.
        program: PathBuf,
        /// Inbound instead of outbound.
        #[arg(long = "in")]
        inbound: bool,
    },
    /// Allow a program (outbound, or inbound with --in).
    Allow {
        /// Absolute path of the .exe.
        program: PathBuf,
        /// Inbound instead of outbound.
        #[arg(long = "in")]
        inbound: bool,
    },
    /// Remove a SecureShield rule by name.
    Remove {
        /// Rule name (`SecureShield-…`).
        name: String,
    },
    /// Stealth mode on public networks: no unsolicited inbound traffic.
    Stealth {
        /// `on` or `off`.
        state: OnOff,
    },
    /// Active TCP connections with their process.
    Connections,
    /// Remove every SecureShield rule and turn stealth off (used on uninstall).
    Reset,
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum OnOff {
    On,
    Off,
}

#[derive(Subcommand)]
pub enum BehaviorCmd {
    /// Behaviour rules and what each does.
    Rules,
}

fn store(data_dir: &Path) -> Result<Store, Box<dyn std::error::Error>> {
    Ok(Store::open(data_dir.join("secureshield.db"))?)
}

fn count(json: &str) -> usize {
    serde_json::from_str::<Vec<serde_json::Value>>(json).map_or(0, |v| v.len())
}

fn human_bytes(b: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let f = b as f64;
    if b >= 1 << 30 {
        format!("{:.1} GiB", f / f64::from(1u32 << 30))
    } else if b >= 1 << 20 {
        format!("{:.1} MiB", f / f64::from(1u32 << 20))
    } else {
        format!("{:.1} KiB", f / 1024.0)
    }
}

pub fn shield(data_dir: &Path, cmd: ShieldCmd) -> CmdResult {
    let st = store(data_dir)?;
    match cmd {
        ShieldCmd::Status => {
            let s = ss_shield::status(&st)?;
            println!("Protected files : {}", s.protected_files);
            println!(
                "Stored versions : {} ({})",
                s.versions,
                human_bytes(s.stored_bytes)
            );
            match s.active_incident.map(|id| st.incident(id)).transpose()? {
                Some(i) => {
                    println!(
                        "Incident        : #{} ACTIVE since {}",
                        i.id,
                        fmt_ts(i.started_at)
                    );
                    println!("  {}", i.reason);
                    println!("  Run `ssctl shield rollback {}` to restore, or `resolve` if this was you.", i.id);
                    return Ok(ExitCode::from(1));
                }
                None => println!("Incident        : none"),
            }
        }
        ShieldCmd::Incidents { limit } => {
            let list = st.incidents(limit)?;
            if list.is_empty() {
                println!("No incidents.");
            }
            for i in list {
                println!(
                    "#{:<4} {:<12} {}  files {:<4} renames {:<4} {}",
                    i.id,
                    i.status,
                    fmt_ts(i.started_at),
                    count(&i.affected_json),
                    count(&i.renamed_json),
                    i.reason
                );
            }
        }
        ShieldCmd::Rollback { id } => {
            let inc = st.incident(id)?;
            if inc.status == "rolled_back" {
                return Err(format!("incident #{id} was already rolled back").into());
            }
            drop(st);
            let rep = ss_shield::rollback(data_dir, id)?;
            println!(
                "Incident #{id}: {} restored, {} moved aside, {} without a saved version, {} errors.",
                rep.restored.len(),
                rep.moved_aside.len(),
                rep.no_version.len(),
                rep.errors.len()
            );
            for p in &rep.no_version {
                println!("  no version: {p}");
            }
            for e in &rep.errors {
                println!("  error: {e}");
            }
            if !rep.moved_aside.is_empty() {
                println!(
                    "Encrypted copies kept in {}",
                    data_dir
                        .join("shield")
                        .join("leftovers")
                        .join(id.to_string())
                        .display()
                );
            }
            if !rep.errors.is_empty() {
                return Ok(ExitCode::from(1));
            }
        }
        ShieldCmd::RemoveDecoys => {
            drop(st);
            let n = ss_shield::remove_decoys(data_dir)?;
            println!("{n} decoy file(s) removed.");
        }
        ShieldCmd::Resolve { id } => {
            st.incident(id)?;
            drop(st);
            ss_shield::resolve(data_dir, id)?;
            println!("Incident #{id} resolved; file versioning resumes.");
        }
    }
    Ok(ExitCode::SUCCESS)
}

const STEALTH_PREV: &str = "firewall.stealth_prev";

fn program(p: &Path) -> Result<String, Box<dyn std::error::Error>> {
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()?.join(p)
    };
    Ok(abs.to_string_lossy().into_owned())
}

fn dir(inbound: bool) -> Direction {
    if inbound {
        Direction::In
    } else {
        Direction::Out
    }
}

pub fn firewall(data_dir: &Path, cmd: FirewallCmd) -> CmdResult {
    match cmd {
        FirewallCmd::Status => {
            let s = ss_firewall::status()?;
            for p in &s.profiles {
                println!(
                    "{:<8} {:<8} inbound default {:<14} inbound rules {}",
                    p.name,
                    if p.enabled { "on" } else { "OFF" },
                    p.default_inbound,
                    if p.allow_inbound_rules {
                        "honoured"
                    } else {
                        "ignored"
                    }
                );
            }
            println!("Active network : {}", s.active_categories.join(", "));
            println!("Stealth mode   : {}", if s.stealth { "on" } else { "off" });
            println!("SecureShield rules: {}", s.rules.len());
            for r in &s.rules {
                println!(
                    "  {:<40} {:?}/{:?}{} {}",
                    r.name,
                    r.direction,
                    r.action,
                    if r.enabled { "" } else { " (disabled)" },
                    r.program
                );
            }
            if s.profiles.iter().any(|p| !p.enabled) {
                return Ok(ExitCode::from(1));
            }
        }
        FirewallCmd::Block {
            program: p,
            inbound,
        } => {
            let name = ss_firewall::add_rule(&program(&p)?, dir(inbound), RuleAction::Block)?;
            println!("Added {name}");
        }
        FirewallCmd::Allow {
            program: p,
            inbound,
        } => {
            let name = ss_firewall::add_rule(&program(&p)?, dir(inbound), RuleAction::Allow)?;
            println!("Added {name}");
        }
        FirewallCmd::Remove { name } => {
            ss_firewall::remove_rule(&name)?;
            println!("Removed {name}");
        }
        FirewallCmd::Stealth { state: OnOff::On } => {
            let s = ss_firewall::status()?;
            let st = store(data_dir)?;
            if !s.stealth || st.get_setting(STEALTH_PREV)?.is_none() {
                if let Some(p) = s
                    .profiles
                    .iter()
                    .find(|p| p.name.eq_ignore_ascii_case("public"))
                {
                    let prev = serde_json::json!({"inbound": p.default_inbound, "allow": p.allow_inbound_raw, "notify": p.notify_on_listen_raw});
                    if !s.stealth {
                        st.set_setting(STEALTH_PREV, &prev.to_string())?;
                    }
                }
            }
            ss_firewall::set_stealth(true, None)?;
            println!("Stealth mode on: public networks drop all unsolicited inbound traffic.");
        }
        FirewallCmd::Stealth { state: OnOff::Off } => {
            stealth_off(data_dir)?;
            println!("Stealth mode off.");
        }
        FirewallCmd::Connections => connections()?,
        FirewallCmd::Reset => {
            ss_firewall::remove_all()?;
            if ss_firewall::status().is_ok_and(|s| s.stealth) {
                stealth_off(data_dir)?;
            }
            println!("SecureShield firewall rules removed.");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn stealth_off(data_dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    // The database may be gone during uninstall; then Windows defaults apply.
    let prev: Option<serde_json::Value> = store(data_dir)
        .ok()
        .and_then(|st| st.get_setting(STEALTH_PREV).ok().flatten())
        .and_then(|j| serde_json::from_str(&j).ok());
    // `allow` is "True"/"False"/"NotConfigured" (older saves: a bool).
    let saved = prev.as_ref().filter(|v| v.is_object()).map(|v| {
        let inbound = v["inbound"].as_str().unwrap_or("NotConfigured").to_owned();
        let allow = match &v["allow"] {
            serde_json::Value::Bool(b) => if *b { "True" } else { "False" }.to_owned(),
            serde_json::Value::String(t) => t.clone(),
            _ => "NotConfigured".to_owned(),
        };
        // Saves before 0.10.2 have no `notify`: restore the Windows default.
        let notify = v["notify"].as_str().unwrap_or("NotConfigured").to_owned();
        (inbound, allow, notify)
    });
    ss_firewall::set_stealth(
        false,
        saved.as_ref().map(|(i, a, n)| ss_firewall::StealthPrev {
            inbound: i,
            allow: a,
            notify: n,
        }),
    )?;
    if let Ok(st) = store(data_dir) {
        let _ = st.set_setting(STEALTH_PREV, "null");
    }
    Ok(())
}

fn connections() -> Result<(), Box<dyn std::error::Error>> {
    let mut list = ss_firewall::connections()?;
    list.sort_by(|a, b| a.state.cmp(&b.state).then(a.local.cmp(&b.local)));
    println!(
        "{:<6} {:<12} {:<28} {:<28} PROCESS",
        "PROTO", "STATE", "LOCAL", "REMOTE"
    );
    for c in &list {
        println!(
            "{:<6} {:<12} {:<28} {:<28} {} ({})",
            c.proto,
            c.state,
            c.local,
            c.remote,
            c.process.as_deref().unwrap_or("?"),
            c.pid.map_or_else(|| "-".into(), |p| p.to_string())
        );
    }
    println!("{} connections", list.len());
    Ok(())
}

pub fn behavior(cmd: &BehaviorCmd) -> ExitCode {
    match cmd {
        BehaviorCmd::Rules => {
            for r in ss_behavior::RULES {
                println!(
                    "{}  {:<6} {:<42} {}",
                    r.id,
                    match r.action {
                        ss_behavior::Action::Kill => "block",
                        ss_behavior::Action::Alert => "alert",
                    },
                    r.name,
                    r.description
                );
            }
        }
    }
    ExitCode::SUCCESS
}
