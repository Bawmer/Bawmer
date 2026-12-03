//! `ssctl web …` and `ssctl email …`.

/// `println!` for untrusted text (e-mail subjects and senders, attachment
/// names, URLs reported by any local user): control characters and bidi
/// overrides are escaped so they cannot rewrite the terminal (audit B-03).
macro_rules! out {
    ($($t:tt)*) => {
        println!("{}", crate::safe(&format!($($t)*)))
    };
}

use crate::protect::OnOff;
use crate::vpn::{call, finish};
use crate::{fmt_ts, CmdResult};
use clap::Subcommand;
use ss_ipc::{Request, Response};
use ss_store::Store;
use ss_web::policy::{normalise_user_domain, SETTINGS_KEY};
use ss_web::{Action, WebCategory, WebSettings};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Exit code of `web check` for a warning.
pub const EXIT_WARN: u8 = 2;
/// Exit code of `web check` for a block.
pub const EXIT_BLOCK: u8 = 3;

#[derive(Subcommand)]
pub enum WebCmd {
    /// Web shield state, lists, DNS filter and blocks in the last 24 hours.
    Status,
    /// Verdict for a URL or host (exit 0 allow, 2 warn, 3 block).
    Check {
        /// URL or host name.
        url: String,
    },
    /// Recent web and e-mail shield events.
    Events {
        /// Number of events.
        #[arg(long, default_value_t = 30)]
        limit: u32,
    },
    /// Turn the web shield on or off.
    Shield {
        /// `on` or `off`.
        state: OnOff,
    },
    /// Local DNS filter (blocks for every application, also without the extension).
    Dns {
        /// `on` or `off`.
        state: OnOff,
    },
    /// Phishing heuristics for addresses not on any list.
    Heuristics {
        /// `on` or `off`.
        state: OnOff,
    },
    /// What to do with a category.
    Category {
        /// malware, phishing, c2, trackers, ads or suspicious.
        category: String,
        /// `block`, `warn` or `allow`.
        action: ActionArg,
    },
    /// Always allow a domain (with subdomains).
    Allow {
        /// Domain.
        domain: String,
    },
    /// Always block a domain (with subdomains).
    Block {
        /// Domain.
        domain: String,
    },
    /// Remove a domain from your allow and block lists.
    Unlist {
        /// Domain.
        domain: String,
    },
    /// Remove the system DNS rule of the filter (uninstall; Windows).
    Reset,
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum ActionArg {
    Block,
    Warn,
    Allow,
}

#[derive(Subcommand)]
pub enum EmailCmd {
    /// Analyse a saved message (.eml): attachments, links, sender, headers.
    Scan {
        /// The .eml file.
        file: PathBuf,
        /// Move the message to quarantine if it is malicious or phishing (administrator).
        #[arg(long)]
        quarantine: bool,
    },
    /// Turn the e-mail shield on or off.
    Shield {
        /// `on` or `off`.
        state: OnOff,
    },
}

fn store(data_dir: &Path) -> Result<Store, Box<dyn std::error::Error>> {
    Ok(Store::open(data_dir.join("secureshield.db"))?)
}

fn settings(st: &Store) -> WebSettings {
    WebSettings::from_json(st.get_setting(SETTINGS_KEY).ok().flatten().as_deref())
}

/// Change the settings, then tell a running service.
fn change(data_dir: &Path, f: impl FnOnce(&mut WebSettings)) -> CmdResult {
    let st = store(data_dir)?;
    let mut s = settings(&st);
    f(&mut s);
    st.set_setting(SETTINGS_KEY, &s.to_json())?;
    if let Ok(r) = ss_ipc::call(
        &ss_platform::ipc::Endpoint::for_data_dir(data_dir, "default"),
        &Request::WebReload,
    ) {
        Ok(finish(&r))
    } else {
        out!("Saved (applies when the service starts).");
        Ok(ExitCode::SUCCESS)
    }
}

fn on(s: OnOff) -> bool {
    matches!(s, OnOff::On)
}

fn print_status(r: &Response) {
    let Some(st) = &r.status else { return };
    let w = &st.web;
    let yn = |b: bool| if b { "on" } else { "off" };
    if !w.available {
        out!(
            "web shield  not included in your plan ({}); Premium or trial needed",
            st.license.tier
        );
    }
    out!("web shield  {}", yn(w.enabled));
    out!(
        "DNS filter  {}{}",
        yn(w.dns_filter),
        match (&w.dns_listen, w.dns_active) {
            (Some(l), true) => format!(" — listening on {l}, upstream {}", w.upstreams.join(", ")),
            _ => String::new(),
        }
    );
    out!("e-mail      {}", yn(w.email));
    out!(
        "lists       {} domains, {} URLs, {} protected brands",
        w.domains,
        w.urls,
        w.brands
    );
    out!("block       {}", w.block.join(", "));
    out!("warn        {}", w.warn.join(", "));
    if !w.allow_domains.is_empty() {
        out!("allowed     {}", w.allow_domains.join(", "));
    }
    if !w.block_domains.is_empty() {
        out!("blocked     {}", w.block_domains.join(", "));
    }
    out!("blocked 24h {}", w.blocked_24h);
    if let Some(e) = &w.error {
        out!("problem     {e}");
    }
}

pub fn web(data_dir: &Path, cmd: WebCmd) -> CmdResult {
    match cmd {
        WebCmd::Status => {
            let r = call(data_dir, &Request::Status)?;
            print_status(&r);
            Ok(if r.ok { ExitCode::SUCCESS } else { finish(&r) })
        }
        WebCmd::Check { url } => {
            let r = call(data_dir, &Request::WebCheck { url })?;
            let Some(v) = &r.web else {
                return Ok(finish(&r));
            };
            out!(
                "{:<6} {}{} — {}",
                v.action.to_uppercase(),
                v.host,
                v.category
                    .as_deref()
                    .map(|c| format!(" [{c}]"))
                    .unwrap_or_default(),
                v.reason
            );
            Ok(match v.action.as_str() {
                "block" => ExitCode::from(EXIT_BLOCK),
                "warn" => ExitCode::from(EXIT_WARN),
                _ => ExitCode::SUCCESS,
            })
        }
        WebCmd::Events { limit } => {
            let r = call(data_dir, &Request::WebEvents { limit })?;
            for e in r.web_events.as_deref().unwrap_or_default() {
                out!(
                    "{}  {:<7} {:<7} {:<10} {}  {}",
                    fmt_ts(e.ts),
                    e.source,
                    e.action,
                    e.category.as_deref().unwrap_or("-"),
                    e.url.as_deref().unwrap_or(&e.host),
                    e.reason
                );
            }
            Ok(if r.ok { ExitCode::SUCCESS } else { finish(&r) })
        }
        WebCmd::Shield { state } => change(data_dir, |s| s.enabled = on(state)),
        WebCmd::Dns { state } => change(data_dir, |s| s.dns_filter = on(state)),
        WebCmd::Heuristics { state } => change(data_dir, |s| s.heuristics = on(state)),
        WebCmd::Category { category, action } => {
            let c = WebCategory::from_key(&category.to_ascii_lowercase()).ok_or_else(|| {
                format!(
                    "unknown category {category} (malware, phishing, c2, trackers, ads, suspicious)"
                )
            })?;
            let a = match action {
                ActionArg::Block => Action::Block,
                ActionArg::Warn => Action::Warn,
                ActionArg::Allow => Action::Allow,
            };
            change(data_dir, |s| s.set_action(c, a))
        }
        WebCmd::Allow { domain } => {
            let d = normalise_user_domain(&domain)?;
            change(data_dir, |s| {
                s.block_domains.retain(|x| x != &d);
                if !s.allow_domains.contains(&d) {
                    s.allow_domains.push(d);
                }
            })
        }
        WebCmd::Block { domain } => {
            let d = normalise_user_domain(&domain)?;
            change(data_dir, |s| {
                s.allow_domains.retain(|x| x != &d);
                if !s.block_domains.contains(&d) {
                    s.block_domains.push(d);
                }
            })
        }
        WebCmd::Unlist { domain } => {
            let d = normalise_user_domain(&domain)?;
            change(data_dir, |s| {
                s.allow_domains.retain(|x| x != &d);
                s.block_domains.retain(|x| x != &d);
            })
        }
        WebCmd::Reset => {
            if cfg!(windows) {
                ss_vpn::os::powershell(&nrpt_remove_script())?;
                out!("DNS filter rule removed");
            } else {
                out!("nothing to reset on this system");
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}

/// Same rule tag as the service (`SecureShield Web`).
fn nrpt_remove_script() -> String {
    "Get-DnsClientNrptRule | Where-Object Comment -eq 'SecureShield Web' | Remove-DnsClientNrptRule -Force; Clear-DnsClientCache".into()
}

/// Read a message as the calling user and send it to the service.
pub fn email(data_dir: &Path, cmd: EmailCmd) -> CmdResult {
    use base64::Engine as _;
    match cmd {
        EmailCmd::Shield { state } => change(data_dir, |s| s.email = on(state)),
        EmailCmd::Scan { file, quarantine } => {
            let meta = std::fs::metadata(&file)?;
            if meta.len() > ss_ipc::MAX_EMAIL as u64 {
                return Err("the message is larger than 25 MiB".into());
            }
            let raw = std::fs::read(&file)?;
            let r = call(
                data_dir,
                &Request::EmailScan {
                    raw_b64: base64::engine::general_purpose::STANDARD.encode(&raw),
                },
            )?;
            let Some(m) = &r.mail else {
                return Ok(finish(&r));
            };
            out!(
                "verdict     {} (score {})",
                m.verdict.to_uppercase(),
                m.score
            );
            out!("from        {}", m.from);
            out!("subject     {}", m.subject);
            for i in &m.indicators {
                out!("indicator   {i}");
            }
            for a in &m.attachments {
                out!(
                    "attachment  {} ({} B){}{}",
                    a.name,
                    a.size,
                    a.threat
                        .as_deref()
                        .map(|t| format!(" — THREAT {t}"))
                        .unwrap_or_default(),
                    a.risky
                        .as_deref()
                        .map(|t| format!(" — risky: {t}"))
                        .unwrap_or_default()
                );
            }
            for l in m.links.iter().filter(|l| l.action != "allow") {
                out!(
                    "link        {} {} — {}",
                    l.action.to_uppercase(),
                    l.url.as_deref().unwrap_or(&l.host),
                    l.reason
                );
            }
            out!("links       {} checked", m.links_checked);
            let bad = matches!(m.verdict.as_str(), "malicious" | "phishing");
            if bad && quarantine {
                let agent = ss_agent::Agent::open(data_dir, ss_engine::Limits::default())?;
                let level = if m.verdict == "malicious" {
                    ss_core::verdict::ThreatLevel::Malicious
                } else {
                    ss_core::verdict::ThreatLevel::Suspicious
                };
                let name = m
                    .attachments
                    .iter()
                    .find_map(|a| a.threat.clone())
                    .unwrap_or_else(|| format!("Email.{}", m.verdict));
                let v = ss_core::verdict::Verdict::new(
                    level,
                    ss_core::verdict::DetectionLayer::Heuristic,
                    Some(&name),
                    90,
                );
                let id = agent.quarantine_file(&file, None, &name, &v)?;
                out!("quarantined {} (id {id})", file.display());
            }
            Ok(match m.verdict.as_str() {
                "clean" => ExitCode::SUCCESS,
                "suspicious" => ExitCode::from(EXIT_WARN),
                _ => ExitCode::from(EXIT_BLOCK),
            })
        }
    }
}
