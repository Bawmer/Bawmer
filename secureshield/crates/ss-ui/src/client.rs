//! Talks to the service: a poller thread refreshes a shared snapshot over the
//! **user channel**, and actions run on worker threads. Protection-weakening
//! actions (pause, restore, delete, full scan) run `ssctl` elevated, so Windows
//! shows the UAC prompt: the unelevated UI itself never holds admin rights.

use ss_ipc::{
    ConnItem, GatewayItem, IncidentItem, LeakItem, QuarantineItem, Request, Response, ScanItem,
    ScheduleItem, ServiceStatus, ThreatItem, WebEventItem, WebVerdictItem,
};
use ss_platform::ipc::Endpoint;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Latest data from the service.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    /// `None` while the service is unreachable.
    pub status: Option<ServiceStatus>,
    /// Last connection error.
    pub error: Option<String>,
    /// Recent detections (newest first).
    pub threats: Vec<ThreatItem>,
    /// Quarantine contents.
    pub quarantine: Vec<QuarantineItem>,
    /// Recent scans.
    pub history: Vec<ScanItem>,
    /// Schedules.
    pub schedules: Vec<ScheduleItem>,
    /// Ransomware incidents (newest first).
    pub incidents: Vec<IncidentItem>,
    /// Network connections (only while the firewall page is open).
    pub connections: Vec<ConnItem>,
    /// VPN locations.
    pub gateways: Vec<GatewayItem>,
    /// Last leak-test result.
    pub leak: Option<LeakItem>,
    /// Recent web / e-mail shield events.
    pub web_events: Vec<WebEventItem>,
    /// Result of the last "check a website".
    pub web_check: Option<WebVerdictItem>,
    /// A VPN action (connect, leak test) is running.
    pub vpn_busy: bool,
    /// Number of completed polls (tests / first-paint).
    pub polls: u64,
}

impl Snapshot {
    /// Original paths of quarantined items.
    pub fn quarantined_paths(&self) -> Vec<&str> {
        self.quarantine
            .iter()
            .map(|q| q.original_path.as_str())
            .collect()
    }

    /// End time of the most recent finished scan.
    pub fn last_scan_end(&self) -> Option<i64> {
        self.history.iter().filter_map(|s| s.finished_at).max()
    }
}

/// Result line shown in the UI after an action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// Success flag.
    pub ok: bool,
    /// Text.
    pub text: String,
}

/// Connection to the service.
#[derive(Clone)]
pub struct Client {
    endpoint: Endpoint,
    ssctl: PathBuf,
    data_dir: PathBuf,
    /// Shared snapshot.
    pub snapshot: Arc<Mutex<Snapshot>>,
    /// Last action result.
    pub notice: Arc<Mutex<Option<Notice>>>,
    /// The firewall page is visible: also poll connections.
    pub want_connections: Arc<AtomicBool>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("endpoint", &self.endpoint)
            .finish_non_exhaustive()
    }
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Client {
    /// Client for the installed service (`SS_DATA_DIR` overrides the data dir).
    pub fn new() -> Self {
        let data_dir = std::env::var_os("SS_DATA_DIR")
            .map_or_else(ss_platform::default_data_dir, PathBuf::from);
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
            .unwrap_or_default();
        let ssctl = exe_dir.join(if cfg!(windows) { "ssctl.exe" } else { "ssctl" });
        Self {
            endpoint: Endpoint::user_for_data_dir(&data_dir, "default"),
            ssctl,
            data_dir,
            snapshot: Arc::new(Mutex::new(Snapshot::default())),
            notice: Arc::new(Mutex::new(None)),
            want_connections: Arc::new(AtomicBool::new(false)),
        }
    }

    /// The service's user endpoint.
    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// One request on the user channel.
    ///
    /// # Errors
    /// Not running / protocol errors.
    pub fn call(&self, req: &Request) -> std::io::Result<Response> {
        ss_ipc::call(&self.endpoint, req)
    }

    /// Refresh everything once.
    pub fn poll_once(&self, full: bool) {
        let status = self.call(&Request::Status);
        let mut snap = lock(&self.snapshot).clone();
        match status {
            Ok(r) if r.ok => {
                snap.status = r.status;
                snap.error = None;
            }
            Ok(r) => {
                snap.status = None;
                snap.error = r.message;
            }
            Err(e) => {
                snap.status = None;
                snap.error = Some(e.to_string());
            }
        }
        if full && snap.status.is_some() {
            if let Ok(r) = self.call(&Request::Threats { limit: 100 }) {
                snap.threats = r.threats.unwrap_or_default();
            }
            if let Ok(r) = self.call(&Request::Quarantine) {
                snap.quarantine = r.quarantine.unwrap_or_default();
            }
            if let Ok(r) = self.call(&Request::History { limit: 50 }) {
                snap.history = r.history.unwrap_or_default();
            }
            if let Ok(r) = self.call(&Request::Schedules) {
                snap.schedules = r.schedules.unwrap_or_default();
            }
            if let Ok(r) = self.call(&Request::Incidents { limit: 20 }) {
                snap.incidents = r.incidents.unwrap_or_default();
            }
            if let Ok(r) = self.call(&Request::WebEvents { limit: 20 }) {
                snap.web_events = r.web_events.unwrap_or_default();
            }
            if let Ok(r) = self.call(&Request::VpnGateways) {
                snap.gateways = r.gateways.unwrap_or_default();
            }
            if self.want_connections.load(Ordering::Relaxed) {
                if let Ok(r) = self.call(&Request::Connections) {
                    snap.connections = r.connections.unwrap_or_default();
                }
            }
        }
        snap.polls += 1;
        *lock(&self.snapshot) = snap;
    }

    /// Poll forever: status every 2 s, lists every 10 s (and right after a
    /// threat count change). `on_update` is called after each poll.
    pub fn spawn_poller(&self, on_update: impl Fn(&Snapshot) + Send + 'static) {
        let c = self.clone();
        std::thread::Builder::new()
            .name("ui-poller".into())
            .spawn(move || {
                let mut last_full = Instant::now()
                    .checked_sub(Duration::from_secs(60))
                    .unwrap_or_else(Instant::now);
                let mut last_threats = u64::MAX;
                let mut last_incident = None;
                loop {
                    let threats_now = lock(&c.snapshot)
                        .status
                        .as_ref()
                        .map_or(0, |s| s.realtime.threats);
                    let incident_now = lock(&c.snapshot)
                        .status
                        .as_ref()
                        .and_then(|s| s.shield.incident.as_ref().map(|i| i.id));
                    let full = last_full.elapsed() >= Duration::from_secs(10)
                        || threats_now != last_threats
                        || incident_now != last_incident;
                    c.poll_once(full);
                    if full {
                        last_full = Instant::now();
                        let snap = lock(&c.snapshot);
                        last_threats = snap.status.as_ref().map_or(0, |s| s.realtime.threats);
                        last_incident = snap
                            .status
                            .as_ref()
                            .and_then(|s| s.shield.incident.as_ref().map(|i| i.id));
                    }
                    on_update(&lock(&c.snapshot));
                    std::thread::sleep(Duration::from_secs(2));
                }
            })
            .expect("spawn poller");
    }

    fn set_notice(&self, ok: bool, text: String) {
        *lock(&self.notice) = Some(Notice { ok, text });
    }

    /// Quick scan through the user channel (no elevation needed).
    pub fn quick_scan(&self) {
        let c = self.clone();
        std::thread::spawn(move || match c.call(&Request::ScanNow { full: false }) {
            Ok(r) => c.set_notice(r.ok, r.message.unwrap_or_default()),
            Err(e) => c.set_notice(false, e.to_string()),
        });
    }

    /// Update check through the user channel.
    pub fn update_now(&self) {
        let c = self.clone();
        std::thread::spawn(move || match c.call(&Request::Update) {
            Ok(r) => c.set_notice(r.ok, r.message.unwrap_or_default()),
            Err(e) => c.set_notice(false, e.to_string()),
        });
    }

    fn set_busy(&self, busy: bool) {
        lock(&self.snapshot).vpn_busy = busy;
    }

    /// A VPN request on the user channel in the background (connect can
    /// take up to the handshake timeout), then refresh the status.
    fn vpn(&self, req: Request) {
        let c = self.clone();
        self.set_busy(true);
        std::thread::spawn(move || {
            let r = c.call(&req);
            match r {
                Ok(r) => {
                    if let Some(l) = r.leak.clone() {
                        lock(&c.snapshot).leak = Some(l);
                    }
                    c.set_notice(r.ok, r.message.unwrap_or_default());
                }
                Err(e) => c.set_notice(false, e.to_string()),
            }
            c.poll_once(false);
            c.set_busy(false);
        });
    }

    /// Connect the VPN (`None`: automatic location).
    pub fn vpn_connect(&self, gateway: Option<String>) {
        lock(&self.snapshot).leak = None;
        self.vpn(Request::VpnConnect { gateway });
    }

    /// Disconnect the VPN.
    pub fn vpn_disconnect(&self) {
        lock(&self.snapshot).leak = None;
        self.vpn(Request::VpnDisconnect);
    }

    /// Run the leak test.
    pub fn vpn_leaktest(&self) {
        self.vpn(Request::VpnLeakTest);
    }

    /// Check a URL or host with the web shield.
    pub fn web_check(&self, url: String) {
        let c = self.clone();
        lock(&self.snapshot).web_check = None;
        std::thread::spawn(move || match c.call(&Request::WebCheck { url }) {
            Ok(r) if r.ok => lock(&c.snapshot).web_check = r.web,
            Ok(r) => c.set_notice(false, r.message.unwrap_or_default()),
            Err(e) => c.set_notice(false, e.to_string()),
        });
    }

    /// Run `ssctl args…` elevated (UAC) in the background, then refresh.
    pub fn admin(&self, args: Vec<String>, done_text: String, declined_text: String) {
        let c = self.clone();
        std::thread::spawn(move || {
            let mut full = vec![
                "--data-dir".to_owned(),
                c.data_dir.to_string_lossy().into_owned(),
            ];
            full.extend(args);
            let refs: Vec<&str> = full.iter().map(String::as_str).collect();
            match ss_platform::elevate::run_elevated(&c.ssctl, &refs) {
                Ok(0) => c.set_notice(true, done_text),
                Ok(code) => c.set_notice(false, format!("ssctl exit code {code}")),
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                    c.set_notice(false, declined_text);
                }
                Err(e) => c.set_notice(false, e.to_string()),
            }
            c.poll_once(true);
        });
    }
}
