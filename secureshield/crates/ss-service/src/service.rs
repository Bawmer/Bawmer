//! The service core: threads, shared state and the control channel.
//!
//! ```text
//!  file events ──▶ [realtime]  debounce ▸ verified open ▸ scan ▸ quarantine     (Agent #1)
//!  IPC client  ──▶ [ipc]       status / pause / resume / reload / update / scan
//!                       │ commands
//!                       ▼
//!                 [maintenance] schedules (30 s) ▸ updates (interval) ▸ snapshot (Agent #2)
//! ```
//!
//! Two `Agent`s (two database connections, one compiled rule set each) let a
//! long scheduled scan run without blocking real-time protection. A signature
//! change made by one is propagated to the other through `sig_gen`.
//!
//! Real-time protection is **post-write detection** in user mode: files are
//! scanned shortly after they are written and malicious ones quarantined. It
//! does not block the write itself; pre-execution blocking needs the kernel
//! minifilter (Phase 2b, ADR-0008).

use crate::log;
use notify::{EventKind, RecursiveMode, Watcher};
use ss_agent::{ActionPolicy, Agent, AgentError};
use ss_engine::Limits;
use ss_ipc::{
    QuarantineItem, RealtimeStatus, Request, Response, ScanItem, ScheduleItem, ServiceStatus,
    ThreatItem,
};
use ss_platform::ipc::{Audience, Endpoint, Server};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Service configuration.
#[derive(Debug, Clone)]
pub struct Config {
    /// Data directory.
    pub data_dir: PathBuf,
    /// Instance name (pipe name suffix on Windows).
    pub instance: String,
    /// Quiet time after the last event before a file is scanned.
    pub debounce: Duration,
    /// System-cleaning locations (`None`: this machine's system folders).
    pub system_clean_roots: Option<ss_clean::sysclean::Roots>,
    /// Delay before the first update check after start.
    pub first_update_delay: Duration,
    /// How often schedules are evaluated.
    pub schedule_poll: Duration,
    /// Override of the watched roots (tests); `None` = `targets::realtime_roots()`.
    pub watch_roots: Option<Vec<PathBuf>>,
    /// Override of the ransomware-shield folders; `None` = `ss_shield::default_roots()`.
    pub shield_roots: Option<Vec<PathBuf>>,
    /// Run the behaviour shield (process rules).
    pub behavior: bool,
    /// How often the firewall status is refreshed.
    pub firewall_refresh: Duration,
    /// Run the VPN thread.
    pub vpn: bool,
    /// WireGuard handshake timeout when connecting.
    pub vpn_timeout: Duration,
    /// VPN adapter name.
    pub vpn_iface: String,
    /// Run the web / e-mail shield thread.
    pub web: bool,
    /// Local DNS filter.
    pub dns: crate::web::DnsConfig,
    /// Password key derivation cost for account sign-in.
    pub account_kdf: ss_account::Kdf,
}

impl Config {
    /// Production defaults for `data_dir`.
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            instance: "default".into(),
            debounce: Duration::from_millis(750),
            first_update_delay: Duration::from_secs(30),
            system_clean_roots: None,
            schedule_poll: Duration::from_secs(30),
            watch_roots: None,
            shield_roots: None,
            behavior: true,
            firewall_refresh: Duration::from_secs(60),
            vpn: true,
            vpn_timeout: Duration::from_secs(10),
            vpn_iface: ss_vpn::session::IFACE.into(),
            web: true,
            dns: crate::web::DnsConfig {
                listen: std::net::SocketAddr::from(([127, 0, 0, 1], 53)),
                upstreams: None,
                apply_os: cfg!(windows),
            },
            account_kdf: ss_account::Kdf::default(),
        }
    }
}

#[derive(Debug, Default, Clone)]
struct Snapshot {
    signature_version: Option<u64>,
    signature_published_at: Option<u64>,
    signatures_stale: bool,
    update_source: Option<String>,
    update_last_check: Option<i64>,
    update_last_error: Option<String>,
    schedules: usize,
}

/// State shared by all threads.
#[derive(Debug)]
pub struct Shared {
    pub(crate) shutdown: AtomicBool,
    paused_until: AtomicI64,
    events: AtomicU64,
    scanned: AtomicU64,
    pub(crate) threats: AtomicU64,
    dropped: AtomicU64,
    pub(crate) sig_gen: AtomicU64,
    scan_running: AtomicBool,
    scan_cancel: AtomicBool,
    pub(crate) last_threat: Mutex<Option<String>>,
    watched: Mutex<Vec<String>>,
    snapshot: Mutex<Snapshot>,
    started: Instant,
    pub(crate) shield_status: Mutex<ss_ipc::ShieldStatus>,
    pub(crate) behavior_status: Mutex<ss_ipc::BehaviorStatus>,
    pub(crate) firewall_status: Mutex<ss_ipc::FirewallStatus>,
    pub(crate) vpn_status: Mutex<ss_ipc::VpnStatus>,
    pub(crate) license_info: Mutex<ss_ipc::LicenseInfo>,
    /// The account thread installed a new signed VPN directory.
    pub(crate) vpn_directory_changed: AtomicBool,
    pub(crate) web_status: Mutex<ss_ipc::WebStatus>,
    /// Current web shield (answers `web_check` on the control channel).
    pub(crate) web_shield: Mutex<Arc<ss_web::Shield>>,
    /// The DNS filter owns the system resolver (VPN must not add a `.` rule).
    pub(crate) web_dns_os: AtomicBool,
    /// Gateway the DNS filter forwards to while the VPN owns DNS.
    pub(crate) vpn_dns: Mutex<Option<std::net::Ipv4Addr>>,
    /// Breach catalogue and exposed keys / passwords from the signatures.
    pub(crate) breach_index: Mutex<Arc<ss_sigdb::BreachIndex>>,
    pub(crate) breach_status: Mutex<ss_ipc::BreachStatus>,
    /// Tracker network names from the signed web lists (+ "Other").
    pub(crate) tracker_owners: Mutex<std::collections::HashSet<String>>,
    /// System cleaning state (cleaning thread).
    pub(crate) sysclean: Mutex<ss_ipc::SystemCleanInfo>,
}

impl Shared {
    fn new() -> Self {
        Self {
            shutdown: AtomicBool::new(false),
            paused_until: AtomicI64::new(0),
            events: AtomicU64::new(0),
            scanned: AtomicU64::new(0),
            threats: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            sig_gen: AtomicU64::new(0),
            scan_running: AtomicBool::new(false),
            scan_cancel: AtomicBool::new(false),
            last_threat: Mutex::new(None),
            watched: Mutex::new(Vec::new()),
            snapshot: Mutex::new(Snapshot::default()),
            started: Instant::now(),
            shield_status: Mutex::new(ss_ipc::ShieldStatus::default()),
            behavior_status: Mutex::new(ss_ipc::BehaviorStatus::default()),
            firewall_status: Mutex::new(ss_ipc::FirewallStatus::default()),
            vpn_status: Mutex::new(ss_ipc::VpnStatus {
                state: "disconnected".into(),
                ..ss_ipc::VpnStatus::default()
            }),
            license_info: Mutex::new(ss_ipc::LicenseInfo::default()),
            vpn_directory_changed: AtomicBool::new(false),
            web_status: Mutex::new(ss_ipc::WebStatus::default()),
            web_shield: Mutex::new(Arc::new(ss_web::Shield::new(
                &ss_web::WebLists::default(),
                ss_web::WebSettings {
                    enabled: false,
                    ..ss_web::WebSettings::default()
                },
            ))),
            web_dns_os: AtomicBool::new(false),
            vpn_dns: Mutex::new(None),
            breach_index: Mutex::new(Arc::new(ss_sigdb::BreachIndex::default())),
            breach_status: Mutex::new(ss_ipc::BreachStatus::default()),
            tracker_owners: Mutex::new(std::collections::HashSet::new()),
            sysclean: Mutex::new(ss_ipc::SystemCleanInfo::default()),
        }
    }

    fn paused(&self) -> bool {
        ss_store::now() < self.paused_until.load(Ordering::Relaxed)
    }

    /// Current status (also used by tests).
    pub fn status(&self) -> ServiceStatus {
        let snap = lock(&self.snapshot).clone();
        // Take each lock once, in its own statement: two guards on the same
        // mutex inside one expression would deadlock.
        let watched = lock(&self.watched).clone();
        let last_threat = lock(&self.last_threat).clone();
        let shield = lock(&self.shield_status).clone();
        let behavior = lock(&self.behavior_status).clone();
        let firewall = lock(&self.firewall_status).clone();
        let vpn = lock(&self.vpn_status).clone();
        let license = lock(&self.license_info).clone();
        let web = lock(&self.web_status).clone();
        let breach = lock(&self.breach_status).clone();
        let paused = self.paused_until.load(Ordering::Relaxed);
        ServiceStatus {
            version: env!("CARGO_PKG_VERSION").into(),
            pid: std::process::id(),
            uptime_secs: self.started.elapsed().as_secs(),
            realtime: RealtimeStatus {
                enabled: !watched.is_empty(),
                paused_until: (paused > ss_store::now()).then_some(paused),
                watched,
                events: self.events.load(Ordering::Relaxed),
                scanned: self.scanned.load(Ordering::Relaxed),
                threats: self.threats.load(Ordering::Relaxed),
                last_threat,
            },
            signature_version: snap.signature_version,
            signature_published_at: snap.signature_published_at,
            signatures_stale: snap.signatures_stale,
            update_source: snap.update_source,
            update_last_check: snap.update_last_check,
            update_last_error: snap.update_last_error,
            schedules: snap.schedules,
            scan_running: self.scan_running.load(Ordering::Relaxed),
            shield,
            behavior,
            firewall,
            vpn,
            license,
            web,
            breach,
        }
    }
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Command channels of the worker threads.
struct Cmds {
    maint: mpsc::Sender<MaintCmd>,
    vpn: mpsc::Sender<crate::vpn::VpnCmd>,
    web: mpsc::Sender<crate::web::WebCmd>,
    web_events: mpsc::SyncSender<ss_store::WebEventRow>,
    account: mpsc::Sender<crate::account::AccountCmd>,
    clean: mpsc::Sender<crate::sysclean::CleanCmd>,
}

enum MaintCmd {
    Update,
    Reload,
    Scan { full: bool },
}

/// A running service.
pub struct Handle {
    shared: Arc<Shared>,
    endpoint: Endpoint,
    user_endpoint: Endpoint,
    threads: Vec<JoinHandle<()>>,
}

impl std::fmt::Debug for Handle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Handle")
            .field("endpoint", &self.endpoint)
            .finish_non_exhaustive()
    }
}

impl Handle {
    /// Shared state.
    #[cfg(test)]
    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// The user-level endpoint.
    #[cfg(test)]
    pub fn user_endpoint(&self) -> &Endpoint {
        &self.user_endpoint
    }

    /// The control endpoint.
    #[cfg(test)]
    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// Stop all threads and wait for them.
    pub fn shutdown(self) {
        self.shared.shutdown.store(true, Ordering::SeqCst);
        self.shared.scan_cancel.store(true, Ordering::SeqCst);
        // Unblock both IPC accept loops.
        let _ = ss_platform::ipc::connect(&self.endpoint);
        let _ = ss_platform::ipc::connect(&self.user_endpoint);
        for t in self.threads {
            let _ = t.join();
        }
        log::info("service stopped");
    }
}

/// Start the service.
///
/// # Errors
/// Data directory, database, signature or control-channel errors (e.g. the
/// pipe name is already taken by another process).
#[allow(clippy::too_many_lines)] // linear thread start-up; splitting it hides the order
pub fn start(cfg: &Config) -> Result<Handle, String> {
    check_data_dir(&cfg.data_dir)?;
    let mut rt_agent =
        Agent::open(&cfg.data_dir, Limits::default()).map_err(|e| format!("open agent: {e}"))?;
    let mut maint_agent =
        Agent::open(&cfg.data_dir, Limits::default()).map_err(|e| format!("open agent: {e}"))?;
    // Cloud reputation (layer 5): one client for both scanning agents; the
    // account thread points it at the configured server.
    let cloud = Arc::new(crate::account::Cloud::default());
    let layer = Arc::new(crate::account::CloudLayer(cloud.clone()));
    rt_agent.set_cloud(Some(layer.clone()));
    maint_agent.set_cloud(Some(layer));
    let behavior_agent =
        Agent::open(&cfg.data_dir, Limits::default()).map_err(|e| format!("open agent: {e}"))?;
    let endpoint = Endpoint::for_data_dir(&cfg.data_dir, &cfg.instance);
    let server = Server::bind(&endpoint)
        .map_err(|e| format!("control channel {}: {e}", endpoint.0.display()))?;
    let user_endpoint = Endpoint::user_for_data_dir(&cfg.data_dir, &cfg.instance);
    let user_server = Server::bind_for(&user_endpoint, Audience::User)
        .map_err(|e| format!("user channel {}: {e}", user_endpoint.0.display()))?;
    let db_path = cfg.data_dir.join("secureshield.db");
    let shared = Arc::new(Shared::new());
    let (cmd_tx, cmd_rx) = mpsc::channel::<MaintCmd>();
    let (vpn_tx, vpn_rx) = mpsc::channel::<crate::vpn::VpnCmd>();
    let (web_tx, web_rx) = mpsc::channel::<crate::web::WebCmd>();
    let (ev_tx, ev_rx) = mpsc::sync_channel::<ss_store::WebEventRow>(1024);
    let (acct_tx, acct_rx) = mpsc::channel::<crate::account::AccountCmd>();
    let (clean_tx, clean_rx) = mpsc::channel::<crate::sysclean::CleanCmd>();

    if rt_agent.engine().is_none() {
        log::warn(
            "no signatures installed: real-time protection idle until signatures are installed",
        );
    }
    let roots = cfg
        .watch_roots
        .clone()
        .unwrap_or_else(ss_agent::targets::realtime_roots);

    let mut threads = Vec::new();
    let (beh_tx, beh_rx) = mpsc::channel::<crate::protect::BehaviorCmd>();
    {
        let shared = shared.clone();
        let data_dir = cfg.data_dir.clone();
        let shield_roots = cfg
            .shield_roots
            .clone()
            .unwrap_or_else(ss_shield::default_roots);
        let debounce = cfg.debounce;
        let tx = beh_tx.clone();
        threads.push(spawn("shield", move || {
            crate::protect::shield_thread(&data_dir, shield_roots, debounce, &shared, &tx);
        }));
    }
    if cfg.behavior {
        let shared = shared.clone();
        let data_dir = cfg.data_dir.clone();
        threads.push(spawn("behavior", move || {
            crate::protect::behavior_thread(&behavior_agent, &data_dir, &beh_rx, &shared);
        }));
    } else {
        drop((behavior_agent, beh_rx));
    }
    drop(beh_tx);
    {
        let shared = shared.clone();
        let debounce = cfg.debounce;
        threads.push(spawn("realtime", move || {
            realtime(rt_agent, &roots, debounce, &shared);
        }));
    }
    {
        let shared = shared.clone();
        let cfg = cfg.clone();
        threads.push(spawn("maintenance", move || {
            maintenance(maint_agent, &cfg, &cmd_rx, &shared);
        }));
    }
    if cfg.vpn {
        let shared = shared.clone();
        let data_dir = cfg.data_dir.clone();
        let (timeout, iface) = (cfg.vpn_timeout, cfg.vpn_iface.clone());
        threads.push(spawn("vpn", move || {
            crate::vpn::vpn_thread(&data_dir, timeout, iface, &vpn_rx, &shared);
        }));
    } else {
        drop(vpn_rx);
    }
    if cfg.web {
        let shared = shared.clone();
        let data_dir = cfg.data_dir.clone();
        let dns = cfg.dns.clone();
        let tx = ev_tx.clone();
        threads.push(spawn("web", move || {
            crate::web::web_thread(&data_dir, dns, &web_rx, tx, &ev_rx, &shared);
        }));
    } else {
        drop((web_rx, ev_rx));
    }
    {
        let shared = shared.clone();
        let db = db_path.clone();
        let roots = cfg.system_clean_roots.clone();
        threads.push(spawn("clean", move || {
            crate::sysclean::clean_thread(&db, roots.as_ref(), &clean_rx, &shared);
        }));
    }
    {
        let shared = shared.clone();
        let db = db_path.clone();
        let kdf = cfg.account_kdf;
        threads.push(spawn("account", move || {
            crate::account::account_thread(&db, kdf, &acct_rx, &shared, &cloud);
        }));
    }
    {
        let shared = shared.clone();
        let cmds = Cmds {
            maint: cmd_tx.clone(),
            vpn: vpn_tx.clone(),
            web: web_tx.clone(),
            web_events: ev_tx.clone(),
            account: acct_tx.clone(),
            clean: clean_tx.clone(),
        };
        let db = db_path.clone();
        threads.push(spawn("ipc", move || {
            ipc_loop(server, false, &db, &cmds, &shared);
        }));
    }
    {
        let shared = shared.clone();
        let cmds = Cmds {
            maint: cmd_tx,
            vpn: vpn_tx,
            web: web_tx,
            web_events: ev_tx,
            account: acct_tx,
            clean: clean_tx,
        };
        threads.push(spawn("ipc-user", move || {
            ipc_loop(user_server, true, &db_path, &cmds, &shared);
        }));
    }
    log::info(&format!(
        "service started (pid {}, control {})",
        std::process::id(),
        endpoint.0.display()
    ));
    Ok(Handle {
        shared,
        endpoint,
        user_endpoint,
        threads,
    })
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name(format!("ssd-{name}"))
        .spawn(f)
        .expect("spawn service thread")
}

/// Unix: the data directory must not be writable by group/other (the service
/// runs as root). Windows: the installer applies a SYSTEM/Administrators DACL.
fn check_data_dir(dir: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir)
            .map_err(|e| e.to_string())?
            .permissions()
            .mode();
        if mode & 0o022 != 0 {
            return Err(format!(
                "{} is writable by group/other (mode {:o}); refusing to start",
                dir.display(),
                mode & 0o777
            ));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Real-time protection
// ---------------------------------------------------------------------------

/// Upper bound on files waiting to be scanned. A user flooding a watched
/// folder cannot grow the service's memory without limit; overflowing events
/// are dropped (and logged), and scheduled scans still cover those files.
const MAX_PENDING: usize = 100_000;

fn enqueue(
    pending: &mut HashMap<PathBuf, Pending>,
    p: PathBuf,
    debounce: Duration,
    shared: &Shared,
) {
    shared.events.fetch_add(1, Ordering::Relaxed);
    if pending.len() >= MAX_PENDING && !pending.contains_key(&p) {
        if shared
            .dropped
            .fetch_add(1, Ordering::Relaxed)
            .is_multiple_of(10_000)
        {
            log::warn("real-time queue full; dropping events (scheduled scans will cover them)");
        }
        return;
    }
    pending.insert(
        p,
        Pending {
            due: Instant::now() + debounce,
            tries: 0,
        },
    );
}

struct Pending {
    due: Instant,
    tries: u32,
}

fn interesting(kind: EventKind) -> bool {
    use notify::event::{AccessKind, AccessMode, ModifyKind};
    matches!(
        kind,
        EventKind::Create(_)
            | EventKind::Modify(ModifyKind::Data(_) | ModifyKind::Name(_) | ModifyKind::Any)
            | EventKind::Access(AccessKind::Close(AccessMode::Write))
    )
}

fn realtime(mut agent: Agent, roots: &[PathBuf], debounce: Duration, shared: &Shared) {
    let (tx, rx) = mpsc::channel::<PathBuf>();
    let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res {
            if interesting(ev.kind) {
                for p in ev.paths {
                    let _ = tx.send(p);
                }
            }
        }
    });
    let mut watcher = match watcher {
        Ok(w) => w,
        Err(e) => {
            log::error(&format!("real-time protection unavailable: {e}"));
            return;
        }
    };
    let mut active = Vec::new();
    for r in roots {
        match watcher.watch(r, RecursiveMode::Recursive) {
            Ok(()) => active.push(r.display().to_string()),
            Err(e) => log::warn(&format!("cannot watch {}: {e}", r.display())),
        }
    }
    log::info(&format!(
        "real-time protection watching {} folder(s)",
        active.len()
    ));
    *lock(&shared.watched) = active;

    let mut pending: HashMap<PathBuf, Pending> = HashMap::new();
    let mut seen_gen = shared.sig_gen.load(Ordering::Relaxed);
    while !shared.shutdown.load(Ordering::Relaxed) {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(p) => {
                enqueue(&mut pending, p, debounce, shared);
                while let Ok(p) = rx.try_recv() {
                    enqueue(&mut pending, p, debounce, shared);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        let gen = shared.sig_gen.load(Ordering::Relaxed);
        if gen != seen_gen {
            seen_gen = gen;
            match agent.reload_signatures() {
                Ok(v) => log::info(&format!(
                    "real-time engine reloaded signatures v{}",
                    v.unwrap_or(0)
                )),
                Err(e) => log::error(&format!(
                    "real-time reload failed (previous signatures stay active): {e}"
                )),
            }
        }
        if shared.paused() {
            pending.clear(); // events during a pause are not scanned
            continue;
        }
        if agent.engine().is_none() {
            // Signatures may have been installed by ssctl since start.
            let _ = agent.reload_signatures();
            if agent.engine().is_none() {
                pending.clear();
                continue;
            }
        }
        process_due(&agent, &mut pending, shared);
    }
    drop(watcher);
}

/// Scan every pending file whose debounce period has elapsed.
fn process_due(agent: &Agent, pending: &mut HashMap<PathBuf, Pending>, shared: &Shared) {
    let now = Instant::now();
    let due: Vec<PathBuf> = pending
        .iter()
        .filter(|(_, v)| v.due <= now)
        .map(|(k, _)| k.clone())
        .collect();
    for path in due {
        let Some(entry) = pending.remove(&path) else {
            continue;
        };
        match agent.scan_file_realtime(&path, ActionPolicy::Auto) {
            Ok(Some(t)) => {
                shared.scanned.fetch_add(1, Ordering::Relaxed);
                shared.threats.fetch_add(1, Ordering::Relaxed);
                let what = format!(
                    "{} [{}] {} -> {}",
                    t.verdict.name.as_deref().unwrap_or("?"),
                    t.verdict.level.key(),
                    path.display(),
                    t.action.key()
                );
                log::warn(&format!("real-time: {what}"));
                *lock(&shared.last_threat) = Some(what);
            }
            Ok(None) => {
                shared.scanned.fetch_add(1, Ordering::Relaxed);
            }
            Err(AgentError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(AgentError::Io(e)) if entry.tries < 20 => {
                // Still being written / locked: try again shortly.
                let _ = e;
                pending.insert(
                    path,
                    Pending {
                        due: Instant::now() + Duration::from_secs(2),
                        tries: entry.tries + 1,
                    },
                );
            }
            Err(e) => log::warn(&format!(
                "real-time: could not scan {}: {e}",
                path.display()
            )),
        }
    }
}

// ---------------------------------------------------------------------------
// Maintenance: schedules, updates, status snapshot
// ---------------------------------------------------------------------------

fn refresh_snapshot(agent: &Agent, shared: &Shared) {
    crate::breach::refresh(agent, shared);
    let us = agent.update_status().unwrap_or_default();
    let info = agent.signature_info();
    let schedules = agent
        .store()
        .schedules()
        .map_or(0, |v| v.iter().filter(|s| s.enabled).count());
    *lock(&shared.snapshot) = Snapshot {
        signature_version: info.map(|i| i.0),
        signature_published_at: info.map(|i| i.1),
        signatures_stale: agent.signatures_stale(),
        update_source: us
            .source
            .or_else(|| ss_account::state::definitions_source(agent.store())),
        update_last_check: us.last_check,
        update_last_error: us.last_error,
        schedules,
    };
}

/// Hours between definition checks: 1 by default, never more than a day.
fn update_interval(agent: &Agent) -> Duration {
    let hours = agent
        .store()
        .get_setting("update.interval_hours")
        .ok()
        .flatten()
        .and_then(|v| v.parse::<u64>().ok())
        .map_or(1, |h| h.clamp(1, 24));
    Duration::from_secs(hours * 3600)
}

/// Wait before the next try after a failed check: 5, 10, 20, 40 … minutes,
/// never longer than the normal interval.
pub(crate) fn retry_delay(failures: u32, interval: Duration) -> Duration {
    let mins = 5u64 << failures.saturating_sub(1).min(6);
    Duration::from_secs(mins * 60).min(interval)
}

/// Check for new definitions. `true` when the check succeeded (installed or
/// already up to date).
fn do_update(agent: &mut Agent, shared: &Shared) -> bool {
    let Some(source) = ss_account::state::definitions_source(agent.store()) else {
        log::warn("no definition source: set a server or `ssctl update --set-source`");
        return false;
    };
    match agent.update(Some(&source)) {
        Ok(ss_update::Outcome::Installed {
            from,
            to,
            via_delta,
            downloaded,
            ..
        }) => {
            shared.sig_gen.fetch_add(1, Ordering::SeqCst);
            log::info(&format!(
                "signatures updated v{} -> v{to} ({} B, {})",
                from.unwrap_or(0),
                downloaded,
                if via_delta { "delta" } else { "full" }
            ));
            true
        }
        Ok(ss_update::Outcome::UpToDate { version }) => {
            log::info(&format!("signatures up to date (v{version})"));
            true
        }
        Err(e) => {
            log::warn(&format!("signature update failed: {e}"));
            false
        }
    }
}

fn run_scan(agent: &mut Agent, shared: &Shared, full: Option<bool>) {
    shared.scan_running.store(true, Ordering::SeqCst);
    shared.scan_cancel.store(false, Ordering::SeqCst);
    let result = match full {
        None => agent
            .run_due_schedules(&shared.scan_cancel)
            .map(|v| v.into_iter().collect::<Vec<_>>()),
        Some(full) => {
            let targets = if full {
                ss_agent::targets::full_scan()
            } else {
                ss_agent::targets::quick_scan()
            };
            let opts = ss_agent::ScanOptions {
                kind: ss_store::ScanKind::Scheduled,
                ..ss_agent::ScanOptions::default()
            };
            agent
                .scan(&targets, &opts, &shared.scan_cancel, &mut |_| {})
                .map(|r| vec![r])
        }
    };
    match result {
        Ok(reports) => {
            for r in reports {
                log::info(&format!(
                    "scan {} finished: {} files, {} threats{}",
                    r.scan_id,
                    r.stats.files_scanned,
                    r.threats.len(),
                    if r.cancelled { " (cancelled)" } else { "" }
                ));
            }
        }
        Err(e) => log::warn(&format!("scan failed: {e}")),
    }
    shared.scan_running.store(false, Ordering::SeqCst);
}

fn maintenance(mut agent: Agent, cfg: &Config, rx: &mpsc::Receiver<MaintCmd>, shared: &Shared) {
    let mut next_update = Instant::now() + cfg.first_update_delay;
    let mut failures = 0u32;
    let mut next_schedule = Instant::now();
    let mut next_firewall = Instant::now();
    let mut seen_gen = shared.sig_gen.load(Ordering::Relaxed);
    refresh_snapshot(&agent, shared);
    while !shared.shutdown.load(Ordering::Relaxed) {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(MaintCmd::Update) => {
                if do_update(&mut agent, shared) {
                    failures = 0;
                    next_update = Instant::now() + update_interval(&agent);
                }
            }
            Ok(MaintCmd::Reload) => match agent.reload_signatures() {
                Ok(v) => {
                    shared.sig_gen.fetch_add(1, Ordering::SeqCst);
                    log::info(&format!("signatures reloaded (v{})", v.unwrap_or(0)));
                }
                Err(e) => log::error(&format!("reload failed: {e}")),
            },
            Ok(MaintCmd::Scan { full }) => run_scan(&mut agent, shared, Some(full)),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        let gen = shared.sig_gen.load(Ordering::Relaxed);
        if gen != seen_gen {
            seen_gen = gen;
            let _ = agent.reload_signatures();
        }
        if Instant::now() >= next_schedule {
            next_schedule = Instant::now() + cfg.schedule_poll;
            if agent.engine().is_some() {
                run_scan(&mut agent, shared, None);
            }
        }
        if Instant::now() >= next_update {
            let interval = update_interval(&agent);
            if do_update(&mut agent, shared) {
                failures = 0;
                next_update = Instant::now() + interval;
            } else {
                failures += 1;
                next_update = Instant::now() + retry_delay(failures, interval);
            }
        }
        if !cfg.firewall_refresh.is_zero() && Instant::now() >= next_firewall {
            next_firewall = Instant::now() + cfg.firewall_refresh;
            crate::protect::refresh_firewall(shared);
        }
        refresh_snapshot(&agent, shared);
    }
}

// ---------------------------------------------------------------------------
// Control channel
// ---------------------------------------------------------------------------

/// Ask the VPN thread and wait for its answer.
fn vpn_call(
    tx: &mpsc::Sender<crate::vpn::VpnCmd>,
    make: impl FnOnce(mpsc::Sender<Response>) -> crate::vpn::VpnCmd,
) -> Response {
    let (reply, rx) = mpsc::channel();
    if tx.send(make(reply)).is_err() {
        return Response::err("the VPN is not available");
    }
    rx.recv_timeout(Duration::from_secs(25))
        .unwrap_or_else(|_| Response::err("the VPN did not answer in time"))
}

/// Ask the web thread and wait for its answer.
fn web_call(
    tx: &mpsc::Sender<crate::web::WebCmd>,
    make: impl FnOnce(mpsc::Sender<Response>) -> crate::web::WebCmd,
) -> Response {
    let (reply, rx) = mpsc::channel();
    if tx.send(make(reply)).is_err() {
        return Response::err("the web shield is not available");
    }
    rx.recv_timeout(Duration::from_secs(60))
        .unwrap_or_else(|_| Response::err("the web shield did not answer in time"))
}

fn account_call(action: &ss_ipc::AccountAction, cmds: &Cmds) -> Response {
    let (reply, rx) = mpsc::channel();
    if cmds
        .account
        .send(crate::account::AccountCmd::Call(action.clone(), reply))
        .is_err()
    {
        return Response::err("accounts are not available");
    }
    let r = rx
        .recv_timeout(Duration::from_secs(28))
        .unwrap_or_else(|_| Response::err("the account server did not answer in time"));
    // Tier may have changed: let the VPN thread (and through it the shared
    // license info) pick it up.
    let (vr, _vrx) = mpsc::channel();
    let _ = cmds.vpn.send(crate::vpn::VpnCmd::Reload(vr));
    r
}

fn handle(req: &Request, cmds: &Cmds, shared: &Shared) -> Response {
    use crate::vpn::VpnCmd;
    use crate::web::WebCmd;
    let tx = &cmds.maint;
    match req {
        Request::VpnGateways => return vpn_call(&cmds.vpn, VpnCmd::Gateways),
        Request::VpnConnect { gateway } => {
            let g = gateway.clone();
            return vpn_call(&cmds.vpn, move |r| VpnCmd::Connect(g, r));
        }
        Request::VpnDisconnect => return vpn_call(&cmds.vpn, VpnCmd::Disconnect),
        Request::VpnLeakTest => return vpn_call(&cmds.vpn, VpnCmd::LeakTest),
        Request::VpnReload => return vpn_call(&cmds.vpn, VpnCmd::Reload),
        Request::WebCheck { url } => return crate::web::check(shared, url),
        Request::WebReport { url, action } => {
            return crate::web::report(shared, &cmds.web_events, url, action)
        }
        Request::EmailScan { raw_b64 } => {
            return match crate::web::decode_email(raw_b64) {
                Ok(raw) => web_call(&cmds.web, move |r| WebCmd::Email(raw, r)),
                Err(e) => Response::err(e),
            }
        }
        Request::WebReload => return web_call(&cmds.web, WebCmd::Reload),
        Request::BreachCheck { keys } => return crate::breach::check(shared, keys),
        Request::PwnedRange { prefix } => return crate::breach::pwned_range(shared, prefix),
        Request::Account { action } => return account_call(action, cmds),
        Request::SystemCleanStatus => return crate::sysclean::status(&cmds.clean, shared),
        Request::SystemClean { categories } => {
            return crate::sysclean::clean(&cmds.clean, shared, categories)
        }
        _ => {}
    }
    match *req {
        Request::Status => Response {
            ok: true,
            status: Some(shared.status()),
            ..Response::default()
        },
        Request::Threats { .. }
        | Request::Quarantine
        | Request::History { .. }
        | Request::Schedules
        | Request::Incidents { .. }
        | Request::Connections
        | Request::WebEvents { .. }
        | Request::TrackerReport { .. }
        | Request::TrackerStats { .. } => {
            Response::err("internal: data request routed to the command handler")
        }
        Request::VpnGateways
        | Request::VpnConnect { .. }
        | Request::VpnDisconnect
        | Request::VpnLeakTest
        | Request::VpnReload
        | Request::WebCheck { .. }
        | Request::WebReport { .. }
        | Request::EmailScan { .. }
        | Request::WebReload
        | Request::BreachCheck { .. }
        | Request::PwnedRange { .. }
        | Request::Account { .. }
        | Request::SystemCleanStatus
        | Request::SystemClean { .. }
        | Request::SystemCleanAuto { .. } => Response::err("internal: request not routed"),
        Request::Pause { minutes } => {
            if !(1..=1440).contains(&minutes) {
                return Response::err("minutes must be between 1 and 1440");
            }
            let until = ss_store::now() + i64::from(minutes) * 60;
            shared.paused_until.store(until, Ordering::SeqCst);
            log::warn(&format!("real-time protection paused for {minutes} min"));
            Response::ok(format!(
                "real-time protection paused for {minutes} minute(s); it resumes automatically"
            ))
        }
        Request::Resume => {
            shared.paused_until.store(0, Ordering::SeqCst);
            log::info("real-time protection resumed");
            Response::ok("real-time protection resumed")
        }
        Request::Reload => send(tx, MaintCmd::Reload, "signature reload queued"),
        Request::Update => send(tx, MaintCmd::Update, "update check queued"),
        Request::ScanNow { full } => {
            if shared.scan_running.load(Ordering::SeqCst) {
                Response::err("a scan is already running")
            } else {
                send(
                    tx,
                    MaintCmd::Scan { full },
                    if full {
                        "full scan queued"
                    } else {
                        "quick scan queued"
                    },
                )
            }
        }
    }
}

fn send(tx: &mpsc::Sender<MaintCmd>, cmd: MaintCmd, msg: &str) -> Response {
    if tx.send(cmd).is_ok() {
        Response::ok(msg)
    } else {
        Response::err("service is shutting down")
    }
}

/// Answer read-only data requests from the database.
fn data(req: &Request, store: Option<&ss_store::Store>, shared: &Shared) -> Option<Response> {
    let lim = |n: u32| n.clamp(1, 500);
    let Some(store) = store else {
        return Some(Response::err("database unavailable"));
    };
    let r = match *req {
        Request::Threats { limit } => store.threats(0, lim(limit)).map(|rows| Response {
            ok: true,
            threats: Some(
                rows.into_iter()
                    .map(|t| ThreatItem {
                        ts: t.ts,
                        path: t.path,
                        inner_path: t.inner_path,
                        name: t.detection_name,
                        level: t.level,
                        action: t.action,
                    })
                    .collect(),
            ),
            ..Response::default()
        }),
        Request::Quarantine => store.quarantine_list(false).map(|rows| Response {
            ok: true,
            quarantine: Some(
                rows.into_iter()
                    .map(|q| QuarantineItem {
                        id: q.id,
                        original_path: q.original_path,
                        name: q.detection_name,
                        level: q.level,
                        size: q.size,
                        quarantined_at: q.quarantined_at,
                    })
                    .collect(),
            ),
            ..Response::default()
        }),
        Request::History { limit } => store.scans(lim(limit)).map(|rows| Response {
            ok: true,
            history: Some(
                rows.into_iter()
                    .map(|r| ScanItem {
                        id: r.id,
                        kind: r.kind,
                        started_at: r.started_at,
                        finished_at: r.finished_at,
                        files: r.stats.files_scanned,
                        threats: r.stats.threats_found,
                        status: r.status,
                    })
                    .collect(),
            ),
            ..Response::default()
        }),
        Request::Schedules => store.schedules().map(|rows| {
            const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
            let now = ss_agent::schedule::now_local();
            Response {
                ok: true,
                schedules: Some(
                    rows.into_iter()
                        .filter(|r| r.enabled)
                        .map(|r| ScheduleItem {
                            id: r.id,
                            next_run: ss_agent::schedule::next_occurrence(&r, &now)
                                .map(jiff::Timestamp::as_second),
                            kind: r.kind,
                            every: r.weekday.map_or_else(
                                || "daily".to_owned(),
                                |w| DAYS[usize::from(w).min(6)].to_owned(),
                            ),
                            at: format!("{:02}:{:02}", r.hour, r.minute),
                            last_run: r.last_run,
                        })
                        .collect(),
                ),
                ..Response::default()
            }
        }),
        Request::Incidents { limit } => Ok(Response {
            ok: true,
            incidents: Some(crate::protect::incidents(store, limit)),
            ..Response::default()
        }),
        Request::Connections => Ok(Response {
            ok: true,
            connections: Some(crate::protect::connections()),
            ..Response::default()
        }),
        Request::WebEvents { limit } => Ok(crate::web::events_response(store, limit)),
        Request::SystemCleanAuto { days } => Ok(crate::sysclean::set_auto(store, shared, days)),
        Request::TrackerStats { days } => crate::breach::tracker_stats(store, days),
        Request::TrackerReport {
            ref day,
            ref counts,
        } => crate::breach::tracker_report(store, shared, day, counts),
        _ => return None,
    };
    Some(r.unwrap_or_else(|e| Response::err(format!("database: {e}"))))
}

/// Serve one channel. On the user channel (`user = true`) only requests in
/// [`Request::allowed_for_user`] are honoured.
fn ipc_loop(mut server: Server, user: bool, db: &std::path::Path, cmds: &Cmds, shared: &Shared) {
    let store = ss_store::Store::open(db).ok();
    while !shared.shutdown.load(Ordering::Relaxed) {
        let mut stream = match server.accept() {
            Ok(s) => s,
            Err(e) => {
                if !shared.shutdown.load(Ordering::Relaxed) {
                    log::warn(&format!("control channel accept failed: {e}"));
                    std::thread::sleep(Duration::from_millis(200));
                }
                continue;
            }
        };
        if shared.shutdown.load(Ordering::Relaxed) {
            break;
        }
        #[cfg(unix)]
        {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
        }
        // Windows pipes have no timeouts: bound the read (a 36 MiB e-mail
        // takes well under a second locally).
        let read = {
            let _deadline = ss_platform::ipc::IoDeadline::new(Duration::from_secs(10));
            ss_ipc::read_request(&mut stream)
        };
        let resp = match read {
            Ok(req) if user && !req.allowed_for_user() => Response::err(
                "this action needs administrator rights (use the admin channel / UAC)",
            ),
            Ok(req) => {
                data(&req, store.as_ref(), shared).unwrap_or_else(|| handle(&req, cmds, shared))
            }
            Err(e) => Response::err(format!("bad request: {e}")),
        };
        let _deadline = ss_platform::ipc::IoDeadline::new(Duration::from_secs(10));
        let _ = ss_ipc::write_message(&mut stream, &resp);
    }
}
