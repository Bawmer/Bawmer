//! `ssctl` — SecureShield service CLI.
//!
//! Exit codes: `0` success / no threats, `1` threats found (scan), `2` error.
//! Data directory: `--data-dir`, else `SS_DATA_DIR`, else
//! `%ProgramData%\SecureShield` (Windows) / `$XDG_DATA_HOME/secureshield`.

mod account;
mod breach;
mod clean;
mod privacy;
mod protect;
mod vault;
mod vpn;
mod web;

use clap::{Args, Parser, Subcommand, ValueEnum};
use ss_agent::{ActionPolicy, Agent, ScanOptions, ScanReport};
use ss_core::entitlement::{tier_allows, Feature, Tier, FREE_VPN_MONTHLY_BYTES};
use ss_core::verdict::DetectionLayer;
use ss_engine::Limits;
use ss_sigdb::{BundleBody, HashSig};
use ss_store::{ExclusionKind, ScanKind};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Parser)]
#[command(name = "ssctl", version, about = "SecureShield Premium service CLI")]
struct Cli {
    /// Data directory (database, quarantine, signatures).
    #[arg(long, global = true, env = "SS_DATA_DIR")]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Product and core-contract version.
    Version,
    /// Protection status: signatures, quarantine, last scan.
    Status,
    /// Free vs Premium plan table.
    Features {
        /// Only list what this tier includes / adds.
        tier: Option<TierArg>,
    },
    /// Detection layer evaluation order.
    Pipeline,
    /// Scan files and folders.
    Scan(ScanArgs),
    /// Manage quarantined items.
    #[command(subcommand)]
    Quarantine(QuarantineCmd),
    /// Manage exclusions (allow-list).
    #[command(subcommand)]
    Exclude(ExcludeCmd),
    /// Signature bundles: keys, build, install, rollback.
    #[command(subcommand)]
    Sigdb(SigdbCmd),
    /// Scan history.
    History {
        /// Number of scans to show.
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },
    /// Control the running service (real-time protection, schedules, updates).
    #[command(subcommand)]
    Service(ServiceCmd),
    /// Check for and install signature updates now (without the service).
    Update {
        /// Update source for this run (directory, file:// or https:// URL).
        #[arg(long)]
        source: Option<String>,
        /// Save this source for the service's automatic updates and exit.
        #[arg(long, value_name = "SOURCE")]
        set_source: Option<String>,
        /// Automatic update interval in hours (1-24, default 1), saved for the service.
        #[arg(long, value_name = "HOURS")]
        set_interval: Option<u64>,
    },
    /// Scheduled scans (run by the service).
    #[command(subcommand)]
    Schedule(ScheduleCmd),
    /// Ransomware shield: status, incidents, rollback.
    #[command(subcommand)]
    Shield(protect::ShieldCmd),
    /// Windows Firewall: status, app rules, stealth mode, connections.
    #[command(subcommand)]
    Firewall(protect::FirewallCmd),
    /// Behaviour shield rules.
    #[command(subcommand)]
    Behavior(protect::BehaviorCmd),
    /// VPN: connect, locations, kill switch, split tunnel, leak test.
    #[command(subcommand)]
    Vpn(vpn::VpnCmd),
    /// Local license (Free / Trial / Premium).
    #[command(subcommand)]
    License(vpn::LicenseCmd),
    /// Account: sign in, trial, upgrade, devices, two-step sign-in, sync.
    #[command(subcommand)]
    Account(account::AccountCmd),
    /// Web shield: check addresses, categories, allow/block lists, DNS filter.
    #[command(subcommand)]
    Web(web::WebCmd),
    /// E-mail shield: analyse messages, on/off.
    #[command(subcommand)]
    Email(web::EmailCmd),
    /// Password manager: entries, TOTP, generator, health audit, import/export.
    Vault(vault::VaultArgs),
    /// Breach monitoring of your e-mail addresses.
    #[command(subcommand)]
    Breach(breach::BreachCmd),
    /// Camera/microphone use, app permissions, trackers, monthly report.
    #[command(subcommand)]
    Privacy(privacy::PrivacyCmd),
    /// Junk cleaner, startup manager, large/duplicate files, shredder, Boost, monitor, DND.
    #[command(subcommand)]
    Clean(clean::CleanCmd),
    /// Secure Browser and Bank Mode.
    #[command(subcommand)]
    Browser(clean::BrowserCmd),
    /// Detection history.
    Threats {
        /// Number of events to show.
        #[arg(long, default_value_t = 50)]
        limit: u32,
        /// Output CSV instead of a table.
        #[arg(long)]
        csv: bool,
    },
}

#[derive(Subcommand)]
enum ServiceCmd {
    /// Service and real-time protection status.
    Status,
    /// Pause real-time protection; it resumes automatically.
    Pause {
        /// Minutes (1-1440).
        #[arg(long, default_value_t = 15)]
        minutes: u32,
    },
    /// Resume real-time protection now.
    Resume,
    /// Make the service reload signatures from disk.
    Reload,
    /// Ask the service to check for updates now.
    Update,
    /// Ask the service to run a scan now (in the background).
    Scan {
        /// Full scan instead of quick.
        #[arg(long)]
        full: bool,
    },
}

#[derive(Subcommand)]
enum ScheduleCmd {
    /// Add a scheduled scan.
    Add {
        /// `daily`, or a weekday for weekly scans (`mon` … `sun`).
        #[arg(long)]
        every: String,
        /// Local time, HH:MM.
        #[arg(long)]
        at: String,
        /// Full scan instead of quick.
        #[arg(long)]
        full: bool,
    },
    /// List schedules with their next run.
    List,
    /// Remove a schedule.
    Remove {
        /// Schedule id.
        id: i64,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum TierArg {
    Free,
    Premium,
}

#[derive(Args)]
#[allow(clippy::struct_excessive_bools)] // CLI flags
struct ScanArgs {
    /// Files or folders (custom scan).
    paths: Vec<PathBuf>,
    /// Scan common malware locations.
    #[arg(long, conflicts_with_all = ["full", "paths"])]
    quick: bool,
    /// Scan all fixed drives.
    #[arg(long, conflicts_with = "paths")]
    full: bool,
    /// Report only; do not quarantine.
    #[arg(long)]
    report_only: bool,
    /// Ignore the verdict cache.
    #[arg(long)]
    no_cache: bool,
    /// Worker threads (default: all cores).
    #[arg(long)]
    threads: Option<usize>,
    /// Machine-readable output.
    #[arg(long)]
    json: bool,
}

#[derive(Subcommand)]
enum QuarantineCmd {
    /// List quarantined items.
    List {
        /// Include restored and deleted items.
        #[arg(long)]
        all: bool,
    },
    /// Restore an item (id or unique prefix ≥ 6 chars).
    Restore {
        /// Item id.
        id: String,
        /// Restore to this path instead of the original location.
        #[arg(long)]
        to: Option<PathBuf>,
        /// Overwrite an existing file at the destination.
        #[arg(long)]
        overwrite: bool,
        /// Also allow-list the file's hash so it is not detected again.
        #[arg(long)]
        exclude: bool,
    },
    /// Permanently delete an item.
    Delete {
        /// Item id.
        id: String,
    },
    /// Quarantine a reported (non-auto-quarantined) file.
    Add {
        /// File path.
        path: PathBuf,
    },
}

#[derive(Subcommand)]
enum ExcludeCmd {
    /// Add an exclusion.
    Add {
        /// Kind of exclusion.
        kind: ExclKindArg,
        /// Path, or lower-case hex SHA-256.
        value: String,
    },
    /// List exclusions.
    List,
    /// Remove an exclusion by id.
    Remove {
        /// Exclusion id.
        id: i64,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum ExclKindArg {
    Path,
    Hash,
}

#[derive(Subcommand)]
enum SigdbCmd {
    /// Generate an Ed25519 signing key pair (development / publisher side).
    Keygen {
        /// Directory for `signing.key` (secret) and `signing.pub`.
        #[arg(long)]
        out: PathBuf,
    },
    /// Trust a publisher public key (hex) on this machine.
    Trust {
        /// Hex public key, or path to a `.pub` file.
        key: String,
    },
    /// Build and sign a bundle.
    Build {
        /// YARA rule files.
        #[arg(long = "rules", required = true)]
        rules: Vec<PathBuf>,
        /// JSON hash-signature list.
        #[arg(long)]
        hashes: Option<PathBuf>,
        /// JSON web shield lists (domains, URL prefixes, protected brands).
        #[arg(long)]
        web: Option<PathBuf>,
        /// JSON breach source (catalogue, exposed addresses, exposed passwords).
        #[arg(long)]
        breaches: Option<PathBuf>,
        /// Bundle version (must increase with every release).
        #[arg(long)]
        version: u64,
        /// Secret key file from `keygen`.
        #[arg(long)]
        key: PathBuf,
        /// Output `.ssdb` file.
        #[arg(long)]
        out: PathBuf,
    },
    /// Verify and activate a bundle.
    Install {
        /// `.ssdb` file.
        file: PathBuf,
    },
    /// Return to the previous bundle.
    Rollback,
    /// Installed version and history.
    Status,
    /// Publish a bundle into an update repository (publisher side): writes the
    /// bundle, deltas from recent versions and a signed, expiring manifest.
    Publish {
        /// Repository directory (serve it over HTTPS, or use it as a file source).
        #[arg(long)]
        repo: PathBuf,
        /// Signed bundle from `sigdb build`.
        #[arg(long)]
        bundle: PathBuf,
        /// Secret key file.
        #[arg(long)]
        key: PathBuf,
        /// Days until clients refuse the manifest as stale.
        #[arg(long, default_value_t = 14)]
        valid_days: u64,
        /// Deltas to generate from previous versions.
        #[arg(long, default_value_t = 3)]
        deltas: usize,
    },
}

type CmdResult = Result<ExitCode, Box<dyn std::error::Error>>;

fn main() -> ExitCode {
    let cli = Cli::parse();
    let data_dir = cli
        .data_dir
        .clone()
        .unwrap_or_else(ss_agent::default_data_dir);
    match run(cli.cmd, &data_dir) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}

fn open(data_dir: &Path) -> Result<Agent, Box<dyn std::error::Error>> {
    Ok(Agent::open(data_dir, Limits::default())?)
}

fn run(cmd: Cmd, data_dir: &Path) -> CmdResult {
    match cmd {
        Cmd::Version => {
            println!("{} {}", ss_core::PRODUCT_NAME, ss_core::VERSION);
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Features { tier } => Ok(features(tier)),
        Cmd::Pipeline => {
            for (i, layer) in DetectionLayer::PIPELINE.iter().enumerate() {
                println!("{}. {layer}", i + 1);
            }
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Status => status(&open(data_dir)?),
        Cmd::Scan(a) => scan(&mut open(data_dir)?, &a),
        Cmd::Quarantine(q) => quarantine(&open(data_dir)?, q),
        Cmd::Exclude(e) => exclude(&open(data_dir)?, e),
        Cmd::Sigdb(s) => sigdb(data_dir, s),
        Cmd::History { limit } => history(&open(data_dir)?, limit),
        Cmd::Threats { limit, csv } => threats(&open(data_dir)?, limit, csv),
        Cmd::Service(c) => service(data_dir, c),
        Cmd::Update {
            source,
            set_source,
            set_interval,
        } => update(
            data_dir,
            source.as_deref(),
            set_source.as_deref(),
            set_interval,
        ),
        Cmd::Schedule(c) => schedule(&open(data_dir)?, c),
        Cmd::Shield(c) => {
            open(data_dir)?; // creates / migrates the database
            protect::shield(data_dir, c)
        }
        Cmd::Firewall(c) => protect::firewall(data_dir, c),
        Cmd::Behavior(c) => Ok(protect::behavior(&c)),
        Cmd::Vpn(c) => {
            open(data_dir)?; // creates / migrates the database
            vpn::vpn(data_dir, c)
        }
        Cmd::License(c) => {
            open(data_dir)?;
            vpn::license(data_dir, &c)
        }
        Cmd::Account(c) => {
            open(data_dir)?;
            account::account(data_dir, c)
        }
        Cmd::Web(c) => {
            if !matches!(
                c,
                web::WebCmd::Check { .. } | web::WebCmd::Status | web::WebCmd::Events { .. }
            ) {
                open(data_dir)?;
            }
            web::web(data_dir, c)
        }
        Cmd::Email(c) => web::email(data_dir, c),
        Cmd::Vault(a) => vault::vault(data_dir, a),
        Cmd::Breach(c) => breach::breach(data_dir, c),
        Cmd::Privacy(c) => privacy::privacy(data_dir, c),
        Cmd::Clean(c) => clean::clean(data_dir, c),
        Cmd::Browser(c) => clean::browser(data_dir, c),
    }
}

pub(crate) fn endpoint(data_dir: &Path) -> ss_platform::ipc::Endpoint {
    ss_platform::ipc::Endpoint::for_data_dir(data_dir, "default")
}

/// Tell a running service to reload signatures; silent if none is running.
fn notify_service_reload(data_dir: &Path) {
    if ss_ipc::call(&endpoint(data_dir), &ss_ipc::Request::Reload).is_ok() {
        println!("Running service notified to reload signatures.");
    }
}

fn fmt_opt_ts(ts: Option<i64>) -> String {
    ts.map_or_else(|| "never".into(), fmt_ts)
}

#[allow(clippy::needless_pass_by_value)] // consumes the parsed subcommand
fn service(data_dir: &Path, cmd: ServiceCmd) -> CmdResult {
    use ss_ipc::Request;
    let req = match cmd {
        ServiceCmd::Status => Request::Status,
        ServiceCmd::Pause { minutes } => Request::Pause { minutes },
        ServiceCmd::Resume => Request::Resume,
        ServiceCmd::Reload => Request::Reload,
        ServiceCmd::Update => Request::Update,
        ServiceCmd::Scan { full } => Request::ScanNow { full },
    };
    // Unelevated prompts cannot open the admin channel; read-only requests fall
    // back to the user channel.
    let admin = ss_ipc::call(&endpoint(data_dir), &req);
    let admin = match admin {
        Err(_) if req.allowed_for_user() => ss_ipc::call(
            &ss_platform::ipc::Endpoint::user_for_data_dir(data_dir, "default"),
            &req,
        ),
        other => other,
    };
    let resp = admin.map_err(|e| {
        format!("cannot reach the SecureShield service ({e}). Is it running, and is this an elevated (administrator) prompt?")
    })?;
    if let Some(st) = resp.status {
        let rt = &st.realtime;
        let state = if !rt.enabled {
            "OFF".to_owned()
        } else if let Some(until) = rt.paused_until {
            format!("PAUSED until {}", fmt_ts(until))
        } else {
            "on".to_owned()
        };
        println!(
            "service       v{} (pid {}, up {} s)",
            st.version, st.pid, st.uptime_secs
        );
        println!(
            "real-time     {state} — {} folder(s), {} events, {} scanned, {} threats",
            rt.watched.len(),
            rt.events,
            rt.scanned,
            rt.threats
        );
        if let Some(t) = &rt.last_threat {
            println!("last threat   {}", safe(t));
        }
        match st.signature_version {
            Some(v) => println!(
                "signatures    v{v}, published {}{}",
                fmt_opt_ts(
                    st.signature_published_at
                        .and_then(|p| i64::try_from(p).ok())
                ),
                if st.signatures_stale {
                    "  — STALE (not confirmed current in the last 7 days)"
                } else {
                    ""
                }
            ),
            None => println!("signatures    NOT INSTALLED"),
        }
        println!(
            "updates       source {}; last check {}{}",
            st.update_source
                .as_deref()
                .map_or_else(|| "not configured".into(), safe),
            fmt_opt_ts(st.update_last_check),
            st.update_last_error
                .as_deref()
                .map(|e| format!("; last error: {}", safe(e)))
                .unwrap_or_default()
        );
        println!(
            "schedules     {} enabled{}",
            st.schedules,
            if st.scan_running {
                "; a scan is running"
            } else {
                ""
            }
        );
        for w in &rt.watched {
            println!("  watching    {}", safe(w));
        }
    } else if let Some(m) = &resp.message {
        println!("{}", safe(m));
    }
    Ok(if resp.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    })
}

fn update(
    data_dir: &Path,
    source: Option<&str>,
    set_source: Option<&str>,
    set_interval: Option<u64>,
) -> CmdResult {
    let mut a = open(data_dir)?;
    if set_source.is_some() || set_interval.is_some() {
        if let Some(src) = set_source {
            a.set_update_source(src)?;
            println!("Update source saved: {}", safe(src));
        }
        if let Some(h) = set_interval {
            if !(1..=24).contains(&h) {
                return Err("interval must be 1-24 hours".into());
            }
            a.store()
                .set_setting("update.interval_hours", &h.to_string())?;
            println!("Automatic update interval: every {h} h");
        }
        return Ok(ExitCode::SUCCESS);
    }
    let source = source
        .map(str::to_owned)
        .or_else(|| ss_account::state::definitions_source(a.store()));
    match a.update(source.as_deref())? {
        ss_update::Outcome::UpToDate { version } => {
            println!("Signatures are up to date (v{version}).");
        }
        ss_update::Outcome::Installed {
            from,
            to,
            via_delta,
            downloaded,
            ..
        } => {
            println!(
                "Updated signatures v{} -> v{to} ({downloaded} bytes, {}).",
                from.map_or_else(|| "-".into(), |v| v.to_string()),
                if via_delta { "delta" } else { "full bundle" }
            );
            notify_service_reload(data_dir);
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn schedule(a: &Agent, cmd: ScheduleCmd) -> CmdResult {
    const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
    match cmd {
        ScheduleCmd::Add { every, at, full } => {
            let (h, m) = at
                .split_once(':')
                .and_then(|(h, m)| Some((h.parse::<u8>().ok()?, m.parse::<u8>().ok()?)))
                .filter(|(h, m)| *h < 24 && *m < 60)
                .ok_or("--at must be HH:MM (24-hour, local time)")?;
            let every = every.to_ascii_lowercase();
            let (cadence, weekday) = if every == "daily" {
                ("daily", None)
            } else {
                let idx = DAYS
                    .iter()
                    .position(|d| every.starts_with(d))
                    .ok_or("--every must be daily or mon..sun")?;
                ("weekly", Some(u8::try_from(idx).unwrap_or(0)))
            };
            let id = a.store().add_schedule(
                if full { "full" } else { "quick" },
                cadence,
                weekday,
                h,
                m,
            )?;
            println!(
                "Schedule {id} added: {} scan {} at {h:02}:{m:02} (local time).",
                if full { "full" } else { "quick" },
                weekday.map_or("daily".into(), |w| format!(
                    "every {}",
                    DAYS[usize::from(w)]
                ))
            );
        }
        ScheduleCmd::List => {
            let now = ss_agent::schedule::now_local();
            let rows = a.store().schedules()?;
            if rows.is_empty() {
                println!("No schedules. Add one: ssctl schedule add --every mon --at 09:00");
            }
            for r in rows {
                let when = r.weekday.map_or_else(
                    || "daily".to_owned(),
                    |w| DAYS[usize::from(w).min(6)].to_owned(),
                );
                let next = ss_agent::schedule::next_occurrence(&r, &now)
                    .map(|t| {
                        t.to_zoned(now.time_zone().clone())
                            .strftime("%Y-%m-%d %H:%M %Z")
                            .to_string()
                    })
                    .unwrap_or_default();
                println!(
                    "{:>3}  {:<5} {:<5} {:02}:{:02}  next {next}  last {}",
                    r.id,
                    r.kind,
                    when,
                    r.hour,
                    r.minute,
                    fmt_opt_ts(r.last_run)
                );
            }
        }
        ScheduleCmd::Remove { id } => {
            a.store().remove_schedule(id)?;
            println!("Schedule {id} removed.");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn features(filter: Option<TierArg>) -> ExitCode {
    println!("{:<28} {:^6} {:^8}", "feature", "free", "premium");
    for f in Feature::ALL {
        let free = tier_allows(Tier::Free, f);
        match filter {
            Some(TierArg::Free) if !free => continue,
            Some(TierArg::Premium) if free => continue,
            _ => {}
        }
        let mark = |b: bool| if b { "yes" } else { "-" };
        println!("{:<28} {:^6} {:^8}", f.key(), mark(free), mark(true));
    }
    println!(
        "\nFree VPN allowance: {} MiB / month",
        FREE_VPN_MONTHLY_BYTES / (1024 * 1024)
    );
    ExitCode::SUCCESS
}

pub(crate) fn fmt_ts(ts: i64) -> String {
    // UTC, ISO-8601 without external crates (civil-from-days, Howard Hinnant).
    let days = ts.div_euclid(86_400);
    let secs = ts.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}Z",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

fn status(a: &Agent) -> CmdResult {
    println!("data dir      {}", a.layout().data_dir.display());
    match a.engine() {
        Some(e) => {
            let (rules, hashes) = e.counts();
            println!(
                "signatures    v{}  ({rules} rules, {hashes} hash signatures)",
                e.sig_version()
            );
        }
        None => println!("signatures    NOT INSTALLED — run `ssctl sigdb install <bundle.ssdb>`"),
    }
    println!("schema        v{}", a.store().schema_version()?);
    println!(
        "quarantine    {} item(s)",
        a.store().quarantine_list(false)?.len()
    );
    let (orphans, missing) = a.quarantine_consistency()?;
    if !orphans.is_empty() || !missing.is_empty() {
        println!(
            "              WARNING: {} orphan blob(s), {} missing blob(s)",
            orphans.len(),
            missing.len()
        );
    }
    match a.store().scans(1)?.first() {
        Some(s) => println!(
            "last scan     {} ({}, {} files, {} threats, {})",
            fmt_ts(s.started_at),
            s.kind,
            s.stats.files_scanned,
            s.stats.threats_found,
            s.status
        ),
        None => println!("last scan     never"),
    }
    Ok(ExitCode::SUCCESS)
}

fn scan(a: &mut Agent, args: &ScanArgs) -> CmdResult {
    let (kind, targets) = if args.quick {
        (ScanKind::Quick, ss_agent::targets::quick_scan())
    } else if args.full {
        (ScanKind::Full, ss_agent::targets::full_scan())
    } else if args.paths.is_empty() {
        return Err("give paths to scan, or --quick / --full".into());
    } else {
        (ScanKind::Custom, args.paths.clone())
    };
    let opts = ScanOptions {
        kind,
        policy: if args.report_only {
            ActionPolicy::ReportOnly
        } else {
            ActionPolicy::Auto
        },
        // The cache stays off where it cannot be trusted (Windows until Phase 2).
        use_cache: !args.no_cache && ss_agent::CACHE_TRUSTED_BY_DEFAULT,
        threads: args.threads,
    };
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let c = Arc::clone(&cancel);
        let _ = ctrlc::set_handler(move || c.store(true, Ordering::Relaxed));
    }
    let tty = std::io::stderr().is_terminal() && !args.json;
    let mut last = Instant::now();
    let mut progress = |p: ss_agent::Progress<'_>| {
        if tty && last.elapsed().as_millis() >= 150 {
            last = Instant::now();
            let path = safe(&p.current.to_string_lossy());
            let tail: String = path
                .chars()
                .rev()
                .take(60)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            eprint!("\r\x1b[2K{} files … {tail}", p.stats.files_scanned);
            let _ = std::io::stderr().flush();
        }
    };
    let report = a.scan(&targets, &opts, &cancel, &mut progress)?;
    if tty {
        eprint!("\r\x1b[2K");
    }
    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report_json(&report, &targets))?
        );
    } else {
        print_report(&report, &targets);
    }
    Ok(if report.threats.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

fn report_json(r: &ScanReport, targets: &[PathBuf]) -> serde_json::Value {
    serde_json::json!({
        "scan_id": r.scan_id,
        "targets": targets,
        "signature_version": r.sig_version,
        "files_scanned": r.stats.files_scanned,
        "bytes_scanned": r.stats.bytes_scanned,
        "files_skipped": r.stats.files_skipped,
        "cache_hits": r.cache_hits,
        "partial": r.partial,
        "duration_ms": u64::try_from(r.duration.as_millis()).unwrap_or(u64::MAX),
        "cancelled": r.cancelled,
        "threats": r.threats.iter().map(|t| serde_json::json!({
            "path": t.path,
            "inner_path": t.inner_path,
            "sha256": t.sha256,
            "name": t.verdict.name,
            "level": t.verdict.level.key(),
            "layer": t.verdict.layer.to_string(),
            "confidence": t.verdict.confidence,
            "action": t.action.key(),
            "quarantine_id": t.quarantine_id,
            "error": t.error,
        })).collect::<Vec<_>>(),
        "errors": r.errors.iter().map(|(p, e)| serde_json::json!({"path": p, "error": e})).collect::<Vec<_>>(),
    })
}

#[allow(clippy::cast_precision_loss)] // display-only arithmetic
fn print_report(r: &ScanReport, targets: &[PathBuf]) {
    let mib = r.stats.bytes_scanned as f64 / (1024.0 * 1024.0);
    let secs = r.duration.as_secs_f64().max(1e-3);
    println!(
        "Scanned {} file(s), {mib:.1} MiB in {secs:.2}s ({:.0} files/s) — signatures v{}{}",
        r.stats.files_scanned,
        r.stats.files_scanned as f64 / secs,
        r.sig_version,
        if r.cancelled { " — CANCELLED" } else { "" }
    );
    if r.cache_hits > 0 {
        println!("  {} unchanged file(s) answered from cache", r.cache_hits);
    }
    if r.stats.files_skipped > 0 {
        println!(
            "  {} file(s) could not be read (e.g. locked or no permission)",
            r.stats.files_skipped
        );
    }
    if targets.is_empty() {
        println!("  no existing targets");
    }
    if r.threats.is_empty() {
        println!("\nNo threats found.");
        return;
    }
    println!("\n{} threat(s):", r.threats.len());
    for t in &r.threats {
        let what = t.inner_path.as_ref().map_or_else(
            || safe(&t.path.to_string_lossy()),
            |i| format!("{} > {}", safe(&t.path.to_string_lossy()), safe(i)),
        );
        println!(
            "  [{}] {} — {}",
            t.verdict.level.label(),
            safe(t.verdict.name.as_deref().unwrap_or("?")),
            what
        );
        let action = match (&t.quarantine_id, &t.error) {
            (Some(id), _) => format!("moved to quarantine (id {})", &id[..12]),
            (None, Some(e)) => format!("could NOT be quarantined: {}", safe(e)),
            (None, None) => "reported — run `ssctl quarantine add <path>` to quarantine".into(),
        };
        println!(
            "      {action}; layer {}, confidence {}%",
            t.verdict.layer, t.verdict.confidence
        );
    }
}

fn quarantine(a: &Agent, cmd: QuarantineCmd) -> CmdResult {
    match cmd {
        QuarantineCmd::List { all } => {
            let rows = a.store().quarantine_list(all)?;
            if rows.is_empty() {
                println!("Quarantine is empty.");
            }
            for r in rows {
                println!(
                    "{}  {}  {:<11} {:<24} {} ({} bytes){}",
                    &r.id[..12],
                    fmt_ts(r.quarantined_at),
                    r.level,
                    safe(&r.detection_name),
                    safe(&r.original_path),
                    r.size,
                    if r.state == "quarantined" {
                        String::new()
                    } else {
                        format!(" [{}]", r.state)
                    }
                );
            }
        }
        QuarantineCmd::Restore {
            id,
            to,
            overwrite,
            exclude,
        } => {
            let p = a.restore(&id, to.as_deref(), overwrite, exclude)?;
            println!(
                "Restored to {}{}",
                p.display(),
                if exclude {
                    " and added its hash to exclusions"
                } else {
                    ""
                }
            );
        }
        QuarantineCmd::Delete { id } => {
            a.delete_quarantined(&id)?;
            println!("Deleted permanently.");
        }
        QuarantineCmd::Add { path } => match a.quarantine_reported(&path)? {
            Some(id) => println!("Moved to quarantine (id {}).", &id[..12]),
            None => println!(
                "{} is not detected as a threat; not quarantined.",
                path.display()
            ),
        },
    }
    Ok(ExitCode::SUCCESS)
}

fn exclude(a: &Agent, cmd: ExcludeCmd) -> CmdResult {
    match cmd {
        ExcludeCmd::Add { kind, value } => {
            let (k, v) = match kind {
                ExclKindArg::Path => (
                    ExclusionKind::Path,
                    ss_agent::normalize(Path::new(&value))
                        .to_string_lossy()
                        .into_owned(),
                ),
                ExclKindArg::Hash => {
                    let v = value.to_ascii_lowercase();
                    if v.len() != 64 || !v.bytes().all(|c| c.is_ascii_hexdigit()) {
                        return Err("hash must be 64 hex characters (SHA-256)".into());
                    }
                    (ExclusionKind::Hash, v)
                }
            };
            let id = a.store().add_exclusion(k, &v, "user")?;
            a.store().cache_clear()?;
            println!("Exclusion {id} added: {} {v}", k.key());
        }
        ExcludeCmd::List => {
            for e in a.store().exclusions()? {
                println!(
                    "{:>4}  {:<5} {}  (added {})",
                    e.id,
                    e.kind.key(),
                    safe(&e.value),
                    fmt_ts(e.created_at)
                );
            }
        }
        ExcludeCmd::Remove { id } => {
            a.store().remove_exclusion(id, "user")?;
            a.store().cache_clear()?;
            println!("Exclusion {id} removed.");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn write_secret(path: &Path, contents: &str) -> std::io::Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)?.write_all(contents.as_bytes())
}

#[allow(clippy::too_many_lines)] // flat dispatcher over the sigdb subcommands
fn sigdb(data_dir: &Path, cmd: SigdbCmd) -> CmdResult {
    match cmd {
        SigdbCmd::Keygen { out } => {
            std::fs::create_dir_all(&out)?;
            let k = ss_sigdb::generate_key()?;
            let pk = hex::encode(k.verifying_key().as_bytes());
            write_secret(
                &out.join("signing.key"),
                &format!("{}\n", hex::encode(k.to_bytes())),
            )?;
            std::fs::write(out.join("signing.pub"), format!("{pk}\n"))?;
            println!(
                "Secret key: {}  (keep offline; never commit)",
                out.join("signing.key").display()
            );
            println!("Public key: {pk}");
            println!("Key id:     {}", ss_sigdb::key_id(&k.verifying_key()));
        }
        SigdbCmd::Trust { key } => {
            let hex_key = if Path::new(&key).is_file() {
                std::fs::read_to_string(&key)?.trim().to_owned()
            } else {
                key
            };
            let pk = ss_sigdb::parse_public_key(&hex_key)?;
            std::fs::create_dir_all(data_dir)?;
            let path = data_dir.join("trusted_keys.txt");
            let existing = std::fs::read_to_string(&path).unwrap_or_default();
            let line = hex::encode(pk.as_bytes());
            if existing.lines().any(|l| l.trim() == line) {
                println!("Key already trusted.");
            } else {
                let mut f = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)?;
                writeln!(f, "{line}")?;
                println!("Trusted key id {}", ss_sigdb::key_id(&pk));
            }
        }
        SigdbCmd::Build {
            rules,
            hashes,
            web,
            breaches,
            version,
            key,
            out,
        } => {
            let mut yara_rules = String::new();
            for r in &rules {
                yara_rules.push_str(&std::fs::read_to_string(r)?);
                yara_rules.push('\n');
            }
            let hashes: Vec<HashSig> = match hashes {
                Some(p) => serde_json::from_str(&std::fs::read_to_string(p)?)?,
                None => Vec::new(),
            };
            let web: ss_sigdb::WebLists = match web {
                Some(p) => serde_json::from_str(&std::fs::read_to_string(p)?)?,
                None => ss_sigdb::WebLists::default(),
            };
            let breaches = match breaches {
                Some(p) => {
                    serde_json::from_str::<ss_sigdb::BreachSource>(&std::fs::read_to_string(p)?)?
                        .compile()
                }
                None => ss_sigdb::BreachData::default(),
            };
            let body = BundleBody {
                yara_rules,
                hashes,
                web,
                breaches,
            };
            let probe = ss_sigdb::Bundle {
                version,
                published_at: 0,
                key_id: String::new(),
                sha256: String::new(),
                body,
            };
            ss_engine::Engine::validate(&probe)?;
            let sk = ss_sigdb::parse_secret_key(&std::fs::read_to_string(key)?)?;
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let bytes = ss_sigdb::encode(&probe.body, version, now, &sk)?;
            std::fs::write(&out, &bytes)?;
            println!(
                "Built {} — version {version}, {} hash signature(s), {} bytes",
                out.display(),
                probe.body.hashes.len(),
                bytes.len()
            );
        }
        SigdbCmd::Install { file } => {
            let mut a = open(data_dir)?;
            let v = a.install_signatures(&std::fs::read(file)?)?;
            let (rules, hashes) = a.engine().map_or((0, 0), ss_engine::Engine::counts);
            println!("Signatures v{v} active ({rules} rules, {hashes} hash signatures).");
            notify_service_reload(data_dir);
        }
        SigdbCmd::Rollback => {
            let mut a = open(data_dir)?;
            println!("Rolled back to signatures v{}.", a.rollback_signatures()?);
            notify_service_reload(data_dir);
        }
        SigdbCmd::Publish {
            repo,
            bundle,
            key,
            valid_days,
            deltas,
        } => publish(&repo, &bundle, &key, valid_days, deltas)?,
        SigdbCmd::Status => {
            let a = open(data_dir)?;
            match a.engine() {
                Some(e) => println!("Active: v{}", e.sig_version()),
                None => println!("Active: none"),
            }
            for (v, ts, action) in a.store().signature_history(20)? {
                println!("  v{v:<6} {action:<9} {}", fmt_ts(ts));
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn publish(
    repo: &Path,
    bundle: &Path,
    key: &Path,
    valid_days: u64,
    deltas: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    let sk = ss_sigdb::parse_secret_key(&std::fs::read_to_string(key)?)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let m = ss_update::publish(
        repo,
        &std::fs::read(bundle)?,
        &sk,
        now,
        valid_days * 86_400,
        deltas,
    )?;
    println!(
        "Published v{} (manifest {}, {} delta(s)); clients refuse it after {}.",
        m.latest_version,
        m.manifest_version,
        m.deltas.len(),
        fmt_ts(i64::try_from(m.expires_at).unwrap_or(i64::MAX))
    );
    Ok(())
}

fn history(a: &Agent, limit: u32) -> CmdResult {
    println!(
        "{:>5}  {:<21} {:<8} {:>9} {:>8} {:>7}  status",
        "id", "started", "kind", "files", "skipped", "threats"
    );
    for s in a.store().scans(limit)? {
        println!(
            "{:>5}  {:<21} {:<8} {:>9} {:>8} {:>7}  {}",
            s.id,
            fmt_ts(s.started_at),
            s.kind,
            s.stats.files_scanned,
            s.stats.files_skipped,
            s.stats.threats_found,
            s.status
        );
    }
    Ok(ExitCode::SUCCESS)
}

/// CSV field quoting plus spreadsheet formula neutralisation (CWE-1236):
/// archive member names are attacker-controlled, and a cell starting with
/// `=`, `+`, `-`, `@`, tab or CR is executed as a formula by Excel/Calc.
fn csv_field(s: &str) -> String {
    let s = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{s}")
    } else {
        s.to_owned()
    };
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

/// Make an untrusted string (file names, archive member names, detection
/// names) safe for a terminal: control characters (ANSI escape sequences,
/// carriage returns) and Unicode bidi overrides are shown as `\u{..}` escapes
/// so a crafted file name cannot rewrite or hide scan output.
pub(crate) fn safe(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let bidi = matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}');
        if c.is_control() || bidi {
            out.push_str(&c.escape_unicode().to_string());
        } else {
            out.push(c);
        }
    }
    out
}

fn threats(a: &Agent, limit: u32, csv: bool) -> CmdResult {
    let rows = a.store().threats(0, limit)?;
    if csv {
        println!("time,path,inner_path,sha256,detection,level,layer,confidence,action");
        for t in rows {
            println!(
                "{},{},{},{},{},{},{},{},{}",
                fmt_ts(t.ts),
                csv_field(&t.path),
                csv_field(t.inner_path.as_deref().unwrap_or("")),
                t.sha256,
                csv_field(&t.detection_name),
                t.level,
                t.layer,
                t.confidence,
                t.action
            );
        }
    } else {
        for t in rows {
            println!(
                "{}  {:<11} {:<24} {:<12} {}",
                fmt_ts(t.ts),
                t.level,
                safe(&t.detection_name),
                t.action,
                safe(&t.path)
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps() {
        assert_eq!(fmt_ts(0), "1970-01-01 00:00:00Z");
        assert_eq!(fmt_ts(1_764_576_000), "2025-12-01 08:00:00Z");
        assert_eq!(fmt_ts(951_782_400), "2000-02-29 00:00:00Z");
    }

    #[test]
    fn csv_escaping() {
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_field("plain"), "plain");
    }

    #[test]
    fn csv_formulas_are_neutralised() {
        assert_eq!(csv_field("=HYPERLINK(\"x\")"), "\"'=HYPERLINK(\"\"x\"\")\"");
        assert_eq!(csv_field("@SUM(1)"), "'@SUM(1)");
        assert_eq!(csv_field("-2+3"), "'-2+3");
        assert_eq!(csv_field("/tmp/a"), "/tmp/a");
    }

    #[test]
    fn terminal_output_is_sanitised() {
        let s = safe("a\u{1b}[2K\rNo threats\u{202E}exe.pdf");
        assert!(!s.contains('\u{1b}') && !s.contains('\r') && !s.contains('\u{202E}'));
        assert!(s.contains("\\u{1b}") && s.contains("\\u{202e}"));
        assert_eq!(safe("plain/path ü.txt"), "plain/path ü.txt");
    }

    #[test]
    fn cli_parses() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }
}
