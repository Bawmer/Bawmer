//! `ssctl vpn …` and `ssctl license …`.

use crate::{fmt_ts, CmdResult};
use clap::Subcommand;
use ss_core::entitlement::{Feature, LicenseStatus};
use ss_ipc::{Request, Response};
use ss_store::Store;
use ss_vpn::cidr::{SplitConfig, SplitMode};
use ss_vpn::directory::Gateway;
use ss_vpn::settings::{VpnSettings, SETTINGS_KEY, STATE_KEY};
use std::path::Path;
use std::process::ExitCode;

// Parsed once from argv; boxing would only add noise.
#[allow(clippy::large_enum_variant)]
#[derive(Subcommand)]
pub enum VpnCmd {
    /// Connection state, data used, kill switch and split tunnel.
    Status,
    /// VPN locations.
    Gateways,
    /// Connect (automatic location unless an id is given; Premium for any).
    Connect {
        /// Gateway id (`ssctl vpn gateways`).
        id: Option<String>,
    },
    /// Disconnect (also releases the kill switch).
    Disconnect,
    /// Check exit address and DNS through the tunnel.
    Leaktest,
    /// Kill switch: block traffic outside the tunnel while connected (Premium to change).
    Killswitch {
        /// `on` or `off`.
        state: crate::protect::OnOff,
    },
    /// Split tunnel (Premium): `all`, `exclude <networks>`, `include <networks>`.
    Split {
        /// `all`, `exclude` or `include`.
        mode: SplitArg,
        /// IPv4 networks (`192.0.2.0/24`, `1.1.1.1`).
        networks: Vec<String>,
    },
    /// Keep the local network (printers, NAS) outside the tunnel.
    Lan {
        /// `on` or `off`.
        state: crate::protect::OnOff,
    },
    /// China mode: TLS:443 stealth transport, automatic failover across
    /// Hong Kong / Taiwan / Japan / … and full tunnel with kill switch.
    China {
        /// `on` or `off`.
        state: crate::protect::OnOff,
    },
    /// Every VPN location in the catalogue (countries, cities, China routes).
    Locations,
    /// Administrator-added gateways.
    #[command(subcommand)]
    Gateway(GatewayCmd),
    /// Host that runs the three demo gateways (`ss-gateway --demo all`).
    DemoHost {
        /// Hostname or IP address.
        host: String,
    },
    /// Undo every VPN network change and release the kill switch (uninstall).
    Reset,
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum SplitArg {
    All,
    Exclude,
    Include,
}

#[allow(clippy::large_enum_variant)]
#[derive(Subcommand)]
pub enum GatewayCmd {
    /// Add a gateway.
    Add {
        /// Id (letters, digits, `-`).
        #[arg(long)]
        id: String,
        /// Display name.
        #[arg(long)]
        name: String,
        /// `host:port`.
        #[arg(long)]
        endpoint: String,
        /// Public key (base64).
        #[arg(long)]
        key: String,
        /// Tunnel network (`100.100.0.0/16`).
        #[arg(long)]
        subnet: String,
        /// ISO country code.
        #[arg(long, default_value = "--")]
        country: String,
        /// Premium only.
        #[arg(long)]
        premium: bool,
        /// Location id (`ssctl vpn locations`).
        #[arg(long)]
        location: Option<String>,
        /// China mode TLS endpoint (`host:443`).
        #[arg(long)]
        stealth_endpoint: Option<String>,
        /// TLS server name for the stealth endpoint.
        #[arg(long, requires = "stealth_endpoint")]
        stealth_sni: Option<String>,
        /// SHA-256 pin of the relay certificate (printed by ss-gateway).
        #[arg(long, requires = "stealth_endpoint")]
        stealth_pin: Option<String>,
    },
    /// Remove a gateway.
    Remove {
        /// Id.
        id: String,
    },
}

#[derive(Subcommand)]
pub enum LicenseCmd {
    /// Tier, end date and notices.
    Show,
    /// Set the local license (administrator; replaced by the account backend in Phase 9).
    Set {
        /// `free`, `trial` or `premium`.
        tier: TierSet,
        /// Days until it ends (trial: from now; premium: paid-through).
        #[arg(long, default_value_t = 30)]
        days: u64,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum TierSet {
    Free,
    Trial,
    Premium,
}

fn store(data_dir: &Path) -> Result<Store, Box<dyn std::error::Error>> {
    Ok(Store::open(data_dir.join("secureshield.db"))?)
}

fn endpoint(data_dir: &Path) -> ss_platform::ipc::Endpoint {
    ss_platform::ipc::Endpoint::for_data_dir(data_dir, "default")
}

/// Call the service; user-level requests fall back to the user channel.
pub(crate) fn call(data_dir: &Path, req: &Request) -> Result<Response, Box<dyn std::error::Error>> {
    let r = match ss_ipc::call(&endpoint(data_dir), req) {
        Err(_) if req.allowed_for_user() => ss_ipc::call(
            &ss_platform::ipc::Endpoint::user_for_data_dir(data_dir, "default"),
            req,
        ),
        other => other,
    };
    Ok(r.map_err(|e| format!("cannot reach the SecureShield service ({e}). Is it running?"))?)
}

pub(crate) fn finish(r: &Response) -> ExitCode {
    if let Some(m) = &r.message {
        if r.ok {
            println!("{m}");
        } else {
            eprintln!("{m}");
        }
    }
    if r.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

/// Tell a running service that the license changed.
pub(crate) fn notify_license(data_dir: &Path) {
    notify(data_dir);
}

/// Tell a running service about changed settings; silent if none runs.
fn notify(data_dir: &Path) {
    match ss_ipc::call(&endpoint(data_dir), &Request::VpnReload) {
        Ok(r) => {
            if let Some(m) = r.message {
                println!("Service: {m}");
            }
        }
        Err(_) => println!("Saved (applies when the service starts)."),
    }
}

fn mib(b: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let f = b as f64 / f64::from(1u32 << 20);
    format!("{f:.1} MiB")
}

fn settings(st: &Store) -> VpnSettings {
    VpnSettings::from_json(st.get_setting(SETTINGS_KEY).ok().flatten().as_deref())
}

fn save(st: &Store, s: &VpnSettings) -> Result<(), Box<dyn std::error::Error>> {
    st.set_setting(SETTINGS_KEY, &s.to_json())?;
    Ok(())
}

fn require(st: &Store, f: Feature, what: &str) -> Result<(), Box<dyn std::error::Error>> {
    let now = u64::try_from(ss_store::now()).unwrap_or(0);
    if st.license()?.allows(f, now) {
        Ok(())
    } else {
        Err(format!("{what} needs Premium (ssctl license show)").into())
    }
}

fn print_status(r: &Response) {
    let Some(st) = &r.status else { return };
    let v = &st.vpn;
    println!(
        "license     {}{}",
        st.license.tier,
        st.license
            .valid_until
            .map(|t| format!(" until {}", fmt_ts(t)))
            .unwrap_or_default()
    );
    println!("state       {}", v.state);
    if v.china_mode {
        println!(
            "china mode  on{}",
            if v.stealth {
                " (TLS:443 transport)"
            } else {
                ""
            }
        );
    }
    if let Some(g) = &v.gateway_name {
        println!("location    {g}");
    }
    if let (Some(ip), Some(ep)) = (&v.tunnel_ip, &v.endpoint) {
        println!("tunnel      {ip} via {ep}");
    }
    if let Some(t) = v.since {
        println!("since       {}", fmt_ts(t));
    }
    if let Some(a) = v.handshake_age {
        println!("handshake   {a} s ago");
    }
    println!("session     {} in / {} out", mib(v.rx), mib(v.tx));
    match v.quota_left {
        Some(left) => println!(
            "this month  {} used, {} left (Free)",
            mib(v.used_month),
            mib(left)
        ),
        None => println!("this month  {} used (unlimited)", mib(v.used_month)),
    }
    println!(
        "kill switch {}{}",
        if v.kill_switch { "on" } else { "off" },
        if v.kill_switch_active {
            " — BLOCKING (tunnel down, reconnecting)"
        } else {
            ""
        }
    );
    let nets = if v.split_networks.is_empty() {
        String::new()
    } else {
        format!(" {}", v.split_networks.join(", "))
    };
    println!(
        "split       {}{nets}; local network {}",
        v.split_mode,
        if v.allow_lan {
            "outside the tunnel"
        } else {
            "through the tunnel"
        }
    );
    if let Some(e) = &v.error {
        println!("last error  {e}");
    }
}

pub fn vpn(data_dir: &Path, cmd: VpnCmd) -> CmdResult {
    match cmd {
        VpnCmd::Status => {
            let r = call(data_dir, &Request::Status)?;
            print_status(&r);
            Ok(if r.ok { ExitCode::SUCCESS } else { finish(&r) })
        }
        VpnCmd::Gateways => {
            let r = call(data_dir, &Request::VpnGateways)?;
            for g in r.gateways.as_deref().unwrap_or_default() {
                println!(
                    "{:<12} {:<22} {:<3} {:<16} {:<24} {}{}{}",
                    g.id,
                    g.name,
                    g.country,
                    g.city,
                    g.endpoint,
                    if g.available {
                        "available"
                    } else {
                        "unavailable"
                    },
                    if g.demo { " (demo)" } else { "" },
                    if g.stealth { " [China mode]" } else { "" }
                );
            }
            Ok(finish(&r))
        }
        VpnCmd::Connect { id } => Ok(finish(&call(
            data_dir,
            &Request::VpnConnect { gateway: id },
        )?)),
        VpnCmd::Disconnect => Ok(finish(&call(data_dir, &Request::VpnDisconnect)?)),
        VpnCmd::Leaktest => {
            let r = call(data_dir, &Request::VpnLeakTest)?;
            if let Some(l) = &r.leak {
                println!("tunnel      {}", if l.tunnel_ok { "ok" } else { "FAILED" });
                println!(
                    "DNS         {}",
                    if !l.dns_checked {
                        "not checked (include list: DNS stays outside the tunnel)"
                    } else if l.dns_ok {
                        "through the tunnel"
                    } else {
                        "LEAK"
                    }
                );
                if let Some(g) = &l.gateway {
                    println!("gateway     {g}");
                }
                if let Some(ip) = &l.outer_ip {
                    println!("seen from   {ip} (your address towards the gateway)");
                }
                for p in &l.problems {
                    println!("problem     {p}");
                }
                if !l.passed {
                    return Ok(ExitCode::from(1));
                }
            }
            Ok(finish(&r))
        }
        VpnCmd::Reset => reset(data_dir),
        other => configure(data_dir, other),
    }
}

/// Settings commands (administrator): write the store, then tell the service.
#[allow(clippy::too_many_lines)] // one flat match over the settings commands
fn configure(data_dir: &Path, cmd: VpnCmd) -> CmdResult {
    match cmd {
        VpnCmd::Killswitch { state } => {
            let st = store(data_dir)?;
            require(
                &st,
                Feature::VpnKillSwitchConfig,
                "changing the kill switch",
            )?;
            let mut s = settings(&st);
            s.kill_switch = matches!(state, crate::protect::OnOff::On);
            save(&st, &s)?;
            notify(data_dir);
            Ok(ExitCode::SUCCESS)
        }
        VpnCmd::Split { mode, networks } => {
            let st = store(data_dir)?;
            let mut s = settings(&st);
            let split = SplitConfig {
                mode: match mode {
                    SplitArg::All => SplitMode::All,
                    SplitArg::Exclude => SplitMode::Exclude(networks),
                    SplitArg::Include => SplitMode::Include(networks),
                },
                allow_lan: s.split.allow_lan,
            };
            split.validate()?;
            if !matches!(split.mode, SplitMode::All) {
                require(&st, Feature::VpnSplitTunnel, "split tunnelling")?;
            }
            if let SplitMode::Exclude(v) | SplitMode::Include(v) = &split.mode {
                if v.is_empty() {
                    return Err("give at least one network".into());
                }
            }
            s.split = split;
            save(&st, &s)?;
            notify(data_dir);
            Ok(ExitCode::SUCCESS)
        }
        VpnCmd::China { state } => {
            let st = store(data_dir)?;
            let mut s = settings(&st);
            s.china_mode = matches!(state, crate::protect::OnOff::On);
            save(&st, &s)?;
            notify(data_dir);
            println!(
                "China mode {}",
                if s.china_mode {
                    "on: TLS:443 transport, automatic location, full tunnel, kill switch"
                } else {
                    "off"
                }
            );
            Ok(ExitCode::SUCCESS)
        }
        VpnCmd::Locations => {
            for l in ss_vpn::locations::LOCATIONS {
                println!(
                    "{:<7} {:<2} {:<22} {:<18} {}{}{}",
                    l.id,
                    l.country,
                    l.country_name,
                    l.city,
                    if l.premium { "Premium" } else { "Free" },
                    if l.china_route > 0 {
                        format!("  China route #{}", l.china_route)
                    } else {
                        String::new()
                    },
                    if l.mainland_cn {
                        "  mainland China exit"
                    } else {
                        ""
                    }
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        VpnCmd::Lan { state } => {
            let st = store(data_dir)?;
            let mut s = settings(&st);
            s.split.allow_lan = matches!(state, crate::protect::OnOff::On);
            save(&st, &s)?;
            notify(data_dir);
            Ok(ExitCode::SUCCESS)
        }
        VpnCmd::Gateway(c) => gateway(data_dir, c),
        VpnCmd::DemoHost { host } => {
            if host.is_empty() || host.contains([':', '/', ' ']) {
                return Err("give a hostname or IPv4 address without port".into());
            }
            let st = store(data_dir)?;
            let mut s = settings(&st);
            s.demo_host = host;
            save(&st, &s)?;
            notify(data_dir);
            Ok(ExitCode::SUCCESS)
        }
        VpnCmd::Status
        | VpnCmd::Gateways
        | VpnCmd::Connect { .. }
        | VpnCmd::Disconnect
        | VpnCmd::Leaktest
        | VpnCmd::Reset => unreachable!("handled by vpn()"),
    }
}

fn gateway(data_dir: &Path, cmd: GatewayCmd) -> CmdResult {
    match cmd {
        GatewayCmd::Add {
            id,
            name,
            endpoint,
            key,
            subnet,
            country,
            premium,
            location,
            stealth_endpoint,
            stealth_sni,
            stealth_pin,
        } => {
            let st = store(data_dir)?;
            let mut s = settings(&st);
            let g = Gateway {
                city: String::new(),
                id,
                name,
                country,
                endpoint,
                public_key: key,
                subnet,
                premium,
                demo: false,
                location,
                stealth: stealth_endpoint.map(|endpoint| ss_vpn::stealth::StealthEndpoint {
                    endpoint,
                    sni: stealth_sni,
                    pin: stealth_pin,
                }),
            };
            g.validate()?;
            if s.directory().iter().any(|x| x.id == g.id) {
                return Err(format!("a gateway with id {} exists", g.id).into());
            }
            println!("Added {}", g.id);
            s.gateways.push(g);
            save(&st, &s)?;
            notify(data_dir);
            Ok(ExitCode::SUCCESS)
        }
        GatewayCmd::Remove { id } => {
            let st = store(data_dir)?;
            let mut s = settings(&st);
            let before = s.gateways.len();
            s.gateways.retain(|g| g.id != id);
            if s.gateways.len() == before {
                return Err(format!("no administrator-added gateway {id}").into());
            }
            save(&st, &s)?;
            notify(data_dir);
            println!("Removed {id}");
            Ok(ExitCode::SUCCESS)
        }
    }
}

/// Uninstall / emergency: disconnect via the service if it runs, then undo
/// whatever is recorded and remove every VPN firewall and NRPT rule.
fn reset(data_dir: &Path) -> CmdResult {
    if let Ok(r) = ss_ipc::call(&endpoint(data_dir), &Request::VpnDisconnect) {
        println!("Service: {}", r.message.unwrap_or_default());
    }
    if let Ok(st) = store(data_dir) {
        if let Some(j) = st.get_setting(STATE_KEY).ok().flatten() {
            let v: serde_json::Value = serde_json::from_str(&j).unwrap_or_default();
            if let Ok(a) = serde_json::from_value::<ss_vpn::session::Applied>(v["applied"].clone())
            {
                ss_vpn::session::recover(&a);
                println!("Reverted routes and DNS of an unfinished connection.");
            }
            if let Some(saved) = v["kill_switch"].as_str() {
                ss_vpn::os::killswitch_off(saved)?;
                println!("Kill switch released.");
            }
            st.set_setting(STATE_KEY, "{}")?;
        }
    }
    if cfg!(windows) {
        // Leftover rules only; never touch the profile defaults here.
        ss_vpn::os::powershell(&format!(
            "Remove-NetFirewallRule -Group {} -EA SilentlyContinue; {}",
            ss_vpn::os::ps_quote(ss_vpn::os::TAG),
            ss_vpn::os::windows_down(None)
        ))?;
    }
    println!("VPN network settings reset.");
    Ok(ExitCode::SUCCESS)
}

pub fn license(data_dir: &Path, cmd: &LicenseCmd) -> CmdResult {
    let st = store(data_dir)?;
    let now = ss_store::now();
    match cmd {
        LicenseCmd::Show => {
            let l = st.license()?;
            let (tier, notice) = l.evaluate(u64::try_from(now).unwrap_or(0));
            println!("tier     {tier:?}");
            match l.status {
                LicenseStatus::Free => {}
                LicenseStatus::Trial { started_at } => println!(
                    "trial    until {}",
                    fmt_ts(
                        i64::try_from(started_at + ss_core::entitlement::TRIAL_SECS)
                            .unwrap_or(i64::MAX)
                    )
                ),
                LicenseStatus::Premium { paid_until } => println!(
                    "premium  until {}",
                    fmt_ts(i64::try_from(paid_until).unwrap_or(i64::MAX))
                ),
                LicenseStatus::Lifetime => println!("premium  lifetime (never expires)"),
            }
            if notice != ss_core::entitlement::LicenseNotice::None {
                println!("notice   {notice:?}");
            }
        }
        LicenseCmd::Set { tier, days } => {
            let now = u64::try_from(now).unwrap_or(0);
            let secs = days.saturating_mul(86_400);
            let status = match tier {
                TierSet::Free => LicenseStatus::Free,
                // A trial of N days that ends N days from now.
                TierSet::Trial => LicenseStatus::Trial {
                    started_at: (now + secs).saturating_sub(ss_core::entitlement::TRIAL_SECS),
                },
                TierSet::Premium => LicenseStatus::Premium {
                    paid_until: now + secs,
                },
            };
            st.set_license(status)?;
            println!("License set.");
            notify(data_dir);
        }
    }
    Ok(ExitCode::SUCCESS)
}
