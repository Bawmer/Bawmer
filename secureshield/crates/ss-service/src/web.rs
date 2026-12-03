//! The web and e-mail shield thread (ADR-0013).
//!
//! * Builds the [`Shield`] from the signed bundle's web lists and the user's
//!   settings (`web.config`) and publishes it for the control channel, which
//!   answers `web_check` without a round trip to this thread.
//! * Runs the local DNS filter. On Windows the system resolver is pointed at
//!   it with an NRPT rule for `.` (tag [`NRPT_TAG`]), removed again on stop
//!   and on the next start after a crash. On Linux the filter only listens;
//!   nothing in the OS is changed.
//! * While the VPN owns DNS in full-tunnel mode, the filter forwards to the
//!   gateway instead of the adapter DNS servers (no leak, one `.` rule).
//! * Writes web/e-mail events (deduplicated, rate limited) and analyses
//!   e-mail messages sent by `ssctl email scan` and the mail add-in.
//!
//! Web shield and e-mail shield are Premium features (trial included); on
//! Free the shield is built disabled and the filter is not started.

use crate::log;
use crate::service::{lock, Shared};
use ss_agent::Agent;
use ss_core::entitlement::{tier_allows, Feature};
use ss_engine::Limits;
use ss_ipc::{MailAttachmentItem, MailItem, Response, WebEventItem, WebStatus, WebVerdictItem};
use ss_store::{Store, WebEventRow};
use ss_web::dns::{probe, DnsEvent, DnsFilter, OnEvent};
use ss_web::policy::SETTINGS_KEY;
use ss_web::{mail, Action, Shield, Verdict, WebLists, WebSettings};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Comment on the Windows NRPT rule of the DNS filter.
pub const NRPT_TAG: &str = "SecureShield Web";
/// Same event (source, host, action) at most once per this many seconds.
const DEDUPE_SECS: i64 = 60;
/// At most this many events are written per minute.
const RATE_PER_MIN: u32 = 120;
/// How often upstreams and counters are refreshed.
const REFRESH: Duration = Duration::from_secs(30);

/// Commands from the control channel.
pub enum WebCmd {
    /// Analyse one raw message.
    Email(Vec<u8>, mpsc::Sender<Response>),
    /// Re-read settings, licence and lists.
    Reload(mpsc::Sender<Response>),
}

/// DNS filter configuration.
#[derive(Debug, Clone)]
pub struct DnsConfig {
    /// Listen address (`127.0.0.1:53` in production).
    pub listen: SocketAddr,
    /// Fixed upstreams (tests); `None` = the system's DNS servers.
    pub upstreams: Option<Vec<SocketAddr>>,
    /// Point the system resolver at the filter (Windows NRPT).
    pub apply_os: bool,
}

/// PowerShell that sends every name to the local filter.
pub fn nrpt_apply_script(listen: Ipv4Addr) -> String {
    format!(
        "Get-DnsClientNrptRule | Where-Object Comment -eq '{NRPT_TAG}' | Remove-DnsClientNrptRule -Force; \
         Add-DnsClientNrptRule -Namespace '.' -NameServers '{listen}' -Comment '{NRPT_TAG}'; \
         Clear-DnsClientCache"
    )
}

/// PowerShell that removes the rule again (also run by the uninstaller).
pub fn nrpt_remove_script() -> String {
    format!(
        "Get-DnsClientNrptRule | Where-Object Comment -eq '{NRPT_TAG}' | Remove-DnsClientNrptRule -Force; \
         Clear-DnsClientCache"
    )
}

/// PowerShell that lists the DNS servers of connected adapters.
/// DNS servers of the connected interfaces. Errors on single interfaces
/// (virtual adapters without an IP stack) must not hide the others, so
/// every cmdlet runs with `SilentlyContinue`; WMI is the fallback.
const WINDOWS_SERVERS: &str = "$up = @(Get-NetAdapter -ErrorAction SilentlyContinue | \
     Where-Object Status -eq 'Up' | ForEach-Object { $_.ifIndex }); \
     $s = @(Get-DnsClientServerAddress -ErrorAction SilentlyContinue | \
     Where-Object { $up -contains $_.InterfaceIndex } | ForEach-Object { $_.ServerAddresses }); \
     if ($s.Count -eq 0) { $s = @(Get-CimInstance Win32_NetworkAdapterConfiguration \
     -Filter 'IPEnabled=TRUE' -ErrorAction SilentlyContinue | ForEach-Object { $_.DNSServerSearchOrder }) }; \
     $s | Where-Object { $_ } | ForEach-Object { \"$_\" }";

/// `nameserver` lines of a resolv.conf.
pub fn parse_resolv_conf(text: &str) -> Vec<IpAddr> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            (it.next() == Some("nameserver"))
                .then(|| it.next())
                .flatten()
                .and_then(|a| a.split('%').next())
                .and_then(|a| a.parse().ok())
        })
        .collect()
}

/// Usable upstreams: no loopback (that would be us or a stub), port 53.
pub fn upstreams_from(ips: impl IntoIterator<Item = IpAddr>) -> Vec<SocketAddr> {
    let mut out: Vec<SocketAddr> = Vec::new();
    for ip in ips {
        let a = SocketAddr::new(ip, 53);
        if usable_upstream(ip) && !out.contains(&a) {
            out.push(a);
        }
    }
    // IPv4 first: many networks list IPv6 resolvers they cannot reach.
    out.sort_by_key(SocketAddr::is_ipv6);
    out.truncate(4);
    out
}

/// Not loopback (that would be us), not unspecified, and not the IPv6
/// placeholders Windows lists for adapters without IPv6 DNS
/// (`fec0:0:0:ffff::1..3`, site-local) or link-local addresses (no scope).
fn usable_upstream(ip: IpAddr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() {
        return false;
    }
    match ip {
        IpAddr::V4(_) => true,
        IpAddr::V6(v6) => {
            let top = v6.segments()[0] & 0xffc0;
            top != 0xfec0 && top != 0xfe80
        }
    }
}

/// How long [`ss_web::dns::probe`] waits for the filter to answer.
const PROBE_TIMEOUT: Duration = Duration::from_secs(8);
/// Failed health checks in a row before the system DNS rule is removed.
const PROBE_FAILURES: u32 = 2;

fn system_upstreams() -> Vec<SocketAddr> {
    if cfg!(windows) {
        let out = ss_vpn::os::powershell(WINDOWS_SERVERS).unwrap_or_else(|e| {
            log::warn(&format!("could not read the DNS servers: {e}"));
            String::new()
        });
        let ups = upstreams_from(out.lines().filter_map(|l| l.trim().parse().ok()));
        if ups.is_empty() {
            log::warn(&format!(
                "no usable DNS servers found (got {:?})",
                out.trim()
            ));
        }
        return ups;
    }
    // systemd-resolved keeps the real servers here; resolv.conf has the stub.
    for f in ["/run/systemd/resolve/resolv.conf", "/etc/resolv.conf"] {
        let ups = upstreams_from(parse_resolv_conf(
            &std::fs::read_to_string(f).unwrap_or_default(),
        ));
        if !ups.is_empty() {
            return ups;
        }
    }
    Vec::new()
}

/// After the NRPT rule was added: resolve a unique `.invalid` name through
/// the Windows DNS client and check that the query reached the filter.
/// The rule can take a moment to apply, so try a few times.
fn system_uses_filter(f: &DnsFilter) -> bool {
    for attempt in 0..4u32 {
        let before = f.handled();
        let name = format!("x{}-{attempt}.{}", ss_store::now(), ss_web::dns::PROBE_NAME);
        let _ = ss_vpn::os::powershell(&format!(
            "Clear-DnsClientCache; Resolve-DnsName -DnsOnly -QuickTimeout -Type A '{name}' -ErrorAction SilentlyContinue | Out-Null"
        ));
        if f.handled() > before {
            return true;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    false
}

fn fmt_addrs(a: &[SocketAddr]) -> String {
    if a.is_empty() {
        return "none found".into();
    }
    a.iter()
        .map(|s| s.ip().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Wire form of a verdict.
pub fn verdict_item(v: &Verdict) -> WebVerdictItem {
    WebVerdictItem {
        action: action_key(v.action).into(),
        category: v.category.map(|c| c.key().to_owned()),
        source: serde_json::to_value(v.source)
            .ok()
            .and_then(|s| s.as_str().map(str::to_owned))
            .unwrap_or_default(),
        reason: v.reason.clone(),
        host: v.host.clone(),
        domain: v.domain.clone(),
        score: v.score,
    }
}

fn action_key(a: Action) -> &'static str {
    match a {
        Action::Allow => "allow",
        Action::Warn => "warn",
        Action::Block => "block",
    }
}

fn event_item(r: WebEventRow) -> WebEventItem {
    WebEventItem {
        ts: r.ts,
        source: r.source,
        host: r.host,
        url: r.url,
        category: r.category,
        action: r.action,
        reason: r.reason,
    }
}

/// Event row for a verdict.
pub fn event_row(source: &str, url: Option<&str>, v: &Verdict, action: &str) -> WebEventRow {
    WebEventRow {
        ts: ss_store::now(),
        source: source.into(),
        host: v.host.clone(),
        url: url.map(|u| u.chars().take(1000).collect()),
        category: v.category.map(|c| c.key().to_owned()),
        action: action.into(),
        reason: v.reason.clone(),
        ..WebEventRow::default()
    }
}

/// Answer `web_events` from the database.
pub fn events_response(store: &Store, limit: u32) -> Response {
    match store.web_events(limit.clamp(1, 500)) {
        Ok(rows) => Response {
            ok: true,
            web_events: Some(rows.into_iter().map(event_item).collect()),
            ..Response::default()
        },
        Err(e) => Response::err(format!("database: {e}")),
    }
}

/// Answer `web_check` from the published shield.
pub fn check(shared: &Shared, url: &str) -> Response {
    let shield = lock(&shared.web_shield).clone();
    match shield.check(url) {
        Ok(v) => Response {
            ok: true,
            message: Some(v.reason.clone()),
            web: Some(verdict_item(&v)),
            ..Response::default()
        },
        Err(e) => Response::err(e.to_string()),
    }
}

/// Record what the browser extension did (`block`, `warn`, `proceed`). The
/// category comes from our own verdict, never from the client.
pub fn report(
    shared: &Shared,
    events: &mpsc::SyncSender<WebEventRow>,
    url: &str,
    action: &str,
) -> Response {
    if !matches!(action, "block" | "warn" | "proceed") {
        return Response::err("action must be block, warn or proceed");
    }
    let shield = lock(&shared.web_shield).clone();
    match shield.check(url) {
        Ok(v) => {
            let _ = events.try_send(event_row("browser", Some(url), &v, action));
            Response::ok("recorded")
        }
        Err(e) => Response::err(e.to_string()),
    }
}

/// Decode and size-check an `email_scan` payload.
///
/// # Errors
/// Bad base64 or too large.
pub fn decode_email(b64: &str) -> Result<Vec<u8>, String> {
    use base64::Engine as _;
    if b64.len() > ss_ipc::MAX_EMAIL / 3 * 4 + 8 {
        return Err("the message is larger than 25 MiB".into());
    }
    let raw = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .map_err(|_| "the message is not valid base64".to_owned())?;
    if raw.is_empty() {
        return Err("the message is empty".into());
    }
    Ok(raw)
}

struct Web {
    agent: Agent,
    dns: DnsConfig,
    settings: WebSettings,
    shield_allowed: bool,
    email_allowed: bool,
    counts: (usize, usize, usize),
    filter: Option<DnsFilter>,
    os_applied: bool,
    probe_failures: u32,
    system: Vec<SocketAddr>,
    vpn: Option<Ipv4Addr>,
    error: Option<String>,
    blocked_24h: u64,
    events: mpsc::SyncSender<WebEventRow>,
    seen: HashMap<String, i64>,
    window: (i64, u32),
}

impl Web {
    fn store(&self) -> &Store {
        self.agent.store()
    }

    fn lists(&self) -> WebLists {
        match self.agent.sigstore().load_current() {
            Ok(b) => b.body.web,
            Err(_) => WebLists::default(),
        }
    }

    /// Re-read licence, settings and lists; publish a new shield.
    fn reload(&mut self, shared: &Shared) {
        let (tier, _) = crate::vpn::license_info(self.store());
        self.shield_allowed = tier_allows(tier, Feature::WebShield);
        self.email_allowed = tier_allows(tier, Feature::EmailShield);
        self.settings = WebSettings::from_json(
            self.store()
                .get_setting(SETTINGS_KEY)
                .ok()
                .flatten()
                .as_deref(),
        );
        let lists = self.lists();
        let mut effective = self.settings.clone();
        effective.enabled &= self.shield_allowed;
        let shield = Arc::new(Shield::new(&lists, effective));
        let (d, u) = shield.reputation().len();
        self.counts = (d, u, lists.brands.len());
        if let Some(f) = &self.filter {
            f.set_shield(shield.clone());
        }
        *lock(&shared.web_shield) = shield;
        self.sync_filter(shared);
    }

    fn want_filter(&self) -> bool {
        self.shield_allowed && self.settings.enabled && self.settings.dns_filter
    }

    fn upstreams(&self) -> Vec<SocketAddr> {
        if let Some(g) = self.vpn {
            return vec![SocketAddr::new(IpAddr::V4(g), 53)];
        }
        self.dns
            .upstreams
            .clone()
            .unwrap_or_else(|| self.system.clone())
    }

    /// Start/stop the filter and the OS rule to match the settings. While
    /// the VPN forwards through us, the filter keeps running (as a plain
    /// forwarder if the user turned it off) until the tunnel goes away.
    fn sync_filter(&mut self, shared: &Shared) {
        let keep = self.os_applied && self.vpn.is_some();
        if self.want_filter() || keep {
            if self.filter.is_none() {
                let tx = self.events.clone();
                let on_event: OnEvent = Arc::new(move |e: DnsEvent| {
                    if e.verdict.action == Action::Block {
                        let _ = tx.try_send(event_row("dns", None, &e.verdict, "block"));
                    }
                });
                let shield = lock(&shared.web_shield).clone();
                match DnsFilter::start(self.dns.listen, self.upstreams(), shield, on_event) {
                    Ok(f) => {
                        log::info(&format!("DNS filter listening on {}", f.local_addr()));
                        self.filter = Some(f);
                        self.error = None;
                    }
                    Err(e) => {
                        let msg = format!(
                            "the DNS filter could not listen on {}: {e}",
                            self.dns.listen
                        );
                        log::warn(&msg);
                        self.error = Some(msg);
                    }
                }
            }
            if self.dns.apply_os && !self.os_applied {
                if let Some(f) = &self.filter {
                    // Fail open: never point the system at a filter that
                    // cannot forward (no or unreachable upstream resolvers).
                    if f.upstreams().is_empty() || !probe(f.local_addr(), PROBE_TIMEOUT) {
                        let msg = format!(
                            "the DNS servers of this network ({}) did not answer; system DNS left unchanged, retrying",
                            fmt_addrs(&f.upstreams())
                        );
                        log::warn(&msg);
                        self.error = Some(msg);
                        shared.web_dns_os.store(false, Ordering::SeqCst);
                        return;
                    }
                    let ip = match f.local_addr().ip() {
                        IpAddr::V4(v4) => v4,
                        IpAddr::V6(_) => Ipv4Addr::LOCALHOST,
                    };
                    match ss_vpn::os::powershell(&nrpt_apply_script(ip)) {
                        Ok(_) if !system_uses_filter(f) => {
                            let _ = ss_vpn::os::powershell(&nrpt_remove_script());
                            let msg = "Windows did not send its DNS queries to the filter; system DNS left unchanged".to_owned();
                            log::warn(&msg);
                            self.error = Some(msg);
                        }
                        Ok(_) => {
                            self.os_applied = true;
                            self.probe_failures = 0;
                            self.error = None;
                            log::info("system DNS now goes through the web shield filter");
                        }
                        Err(e) => {
                            let msg =
                                format!("the system DNS could not be pointed at the filter: {e}");
                            log::warn(&msg);
                            self.error = Some(msg);
                        }
                    }
                }
            }
        } else {
            self.stop_filter();
        }
        shared.web_dns_os.store(self.os_applied, Ordering::SeqCst);
    }

    fn stop_filter(&mut self) {
        if self.os_applied {
            if let Err(e) = ss_vpn::os::powershell(&nrpt_remove_script()) {
                log::warn(&format!("could not remove the DNS filter rule: {e}"));
            }
            self.os_applied = false;
            log::info("system DNS restored");
        }
        if let Some(f) = self.filter.take() {
            f.stop();
        }
    }

    fn refresh(&mut self, shared: &Shared) {
        if self.dns.upstreams.is_none() {
            self.system = system_upstreams();
        }
        if let Some(f) = &self.filter {
            let ups = self.upstreams();
            if f.upstreams() != ups {
                f.set_upstreams(ups);
            }
        }
        self.health_check(shared);
        if self.dns.apply_os && !self.os_applied && self.want_filter() {
            self.sync_filter(shared); // retry after an unreachable network
        }
        self.blocked_24h = self
            .store()
            .web_blocked_since(ss_store::now() - 86_400)
            .unwrap_or(self.blocked_24h);
        self.publish(shared);
    }

    /// While the system DNS goes through the filter (and not through the
    /// VPN, which has its own kill switch), check that it still resolves;
    /// after [`PROBE_FAILURES`] failures in a row, give the system its DNS
    /// back and keep only the extension-level protection until it recovers.
    fn health_check(&mut self, shared: &Shared) {
        let Some(f) = &self.filter else { return };
        if !self.os_applied || self.vpn.is_some() {
            self.probe_failures = 0;
            return;
        }
        if probe(f.local_addr(), PROBE_TIMEOUT) {
            self.probe_failures = 0;
            return;
        }
        self.probe_failures += 1;
        if self.probe_failures >= PROBE_FAILURES {
            let msg = format!(
                "the DNS servers of this network ({}) stopped answering; system DNS restored until they do",
                fmt_addrs(&f.upstreams())
            );
            log::warn(&msg);
            if let Err(e) = ss_vpn::os::powershell(&nrpt_remove_script()) {
                log::warn(&format!("could not remove the DNS filter rule: {e}"));
            }
            self.os_applied = false;
            self.probe_failures = 0;
            self.error = Some(msg);
            shared.web_dns_os.store(false, Ordering::SeqCst);
        }
    }

    fn publish(&self, shared: &Shared) {
        let keys = |s: &std::collections::BTreeSet<ss_web::WebCategory>| {
            s.iter().map(|c| c.key().to_owned()).collect::<Vec<_>>()
        };
        *lock(&shared.web_status) = WebStatus {
            available: self.shield_allowed,
            enabled: self.shield_allowed && self.settings.enabled,
            dns_filter: self.settings.dns_filter,
            dns_active: self.filter.is_some(),
            dns_listen: self.filter.as_ref().map(|f| f.local_addr().to_string()),
            upstreams: self
                .filter
                .as_ref()
                .map(|f| f.upstreams().iter().map(ToString::to_string).collect())
                .unwrap_or_default(),
            email: self.email_allowed && self.settings.email,
            domains: self.counts.0,
            urls: self.counts.1,
            brands: self.counts.2,
            blocked_24h: self.blocked_24h,
            block: keys(&self.settings.block),
            warn: keys(&self.settings.warn),
            allow_domains: self.settings.allow_domains.clone(),
            block_domains: self.settings.block_domains.clone(),
            error: self.error.clone(),
        };
    }

    /// Write queued events with dedupe and a per-minute cap.
    fn write_event(&mut self, e: &WebEventRow) {
        let now = e.ts;
        let key = format!("{}|{}|{}", e.source, e.host, e.action);
        if self.seen.get(&key).is_some_and(|t| now - t < DEDUPE_SECS) {
            return;
        }
        if now / 60 != self.window.0 {
            self.window = (now / 60, 0);
        }
        if self.window.1 >= RATE_PER_MIN {
            return;
        }
        self.window.1 += 1;
        if self.seen.len() > 4096 {
            self.seen.retain(|_, t| now - *t < DEDUPE_SECS);
        }
        self.seen.insert(key, now);
        if e.action == "block" {
            self.blocked_24h += 1;
        }
        if let Err(err) = self.store().add_web_event(e) {
            log::warn(&format!("web event not stored: {err}"));
        }
    }

    fn email(&mut self, raw: &[u8], shared: &Shared) -> Response {
        if !self.email_allowed {
            return Response::err("the e-mail shield is a Premium feature");
        }
        if !self.settings.email {
            return Response::err("the e-mail shield is turned off");
        }
        let shield = lock(&shared.web_shield).clone();
        let analysed = {
            let mut scanner = self.agent.engine().map(ss_engine::Engine::scanner);
            let scan = |name: &str, data: &[u8]| {
                let o = scanner.as_mut()?.scan_bytes(name, data);
                o.is_threat()
                    .then(|| o.verdict.name.clone().unwrap_or_else(|| "threat".into()))
            };
            mail::analyse(raw, &shield, scan)
        };
        let rep = match analysed {
            Ok(r) => r,
            Err(e) => return Response::err(e.to_string()),
        };
        let verdict = serde_json::to_value(rep.verdict)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        let item = MailItem {
            verdict: verdict.clone(),
            score: rep.score,
            subject: rep.subject.clone(),
            from: rep.from.clone(),
            indicators: rep.indicators.clone(),
            attachments: rep
                .attachments
                .iter()
                .map(|a| MailAttachmentItem {
                    name: a.name.clone(),
                    size: a.size,
                    sha256: a.sha256.clone(),
                    threat: a.threat.clone(),
                    risky: a.risky.clone(),
                })
                .collect(),
            links: rep
                .links
                .iter()
                .map(|l| WebEventItem {
                    ts: 0,
                    source: "email".into(),
                    host: ss_web::target::Target::parse(&l.url)
                        .map(|t| t.host)
                        .unwrap_or_default(),
                    url: Some(l.url.clone()),
                    category: l.category.map(|c| c.key().to_owned()),
                    action: action_key(l.action).into(),
                    reason: l.reason.clone(),
                })
                .collect(),
            links_checked: rep.links_checked,
        };
        if rep.verdict != mail::MailVerdict::Clean {
            let host = rep
                .from
                .rsplit('@')
                .next()
                .unwrap_or_default()
                .trim_end_matches('>')
                .to_owned();
            self.write_event(&WebEventRow {
                ts: ss_store::now(),
                source: "email".into(),
                host,
                url: Some(rep.subject.chars().take(200).collect()),
                category: Some(verdict.clone()),
                action: if rep.verdict == mail::MailVerdict::Suspicious {
                    "warn".into()
                } else {
                    "block".into()
                },
                reason: rep.indicators.first().cloned().unwrap_or_default(),
                ..WebEventRow::default()
            });
        }
        Response {
            ok: true,
            message: Some(format!("e-mail verdict: {verdict}")),
            mail: Some(item),
            ..Response::default()
        }
    }
}

/// Thread body.
pub fn web_thread(
    data_dir: &Path,
    dns: DnsConfig,
    rx: &mpsc::Receiver<WebCmd>,
    events_tx: mpsc::SyncSender<WebEventRow>,
    events_rx: &mpsc::Receiver<WebEventRow>,
    shared: &Shared,
) {
    let agent = match Agent::open(PathBuf::from(data_dir), Limits::default()) {
        Ok(a) => a,
        Err(e) => {
            log::warn(&format!("web shield unavailable: {e}"));
            lock(&shared.web_status).error = Some(format!("unavailable: {e}"));
            return;
        }
    };
    if dns.apply_os {
        // A rule left behind by a crash would point DNS at a dead port.
        let _ = ss_vpn::os::powershell(&nrpt_remove_script());
    }
    let mut w = Web {
        agent,
        dns,
        settings: WebSettings::default(),
        shield_allowed: false,
        email_allowed: false,
        counts: (0, 0, 0),
        filter: None,
        os_applied: false,
        probe_failures: 0,
        system: Vec::new(),
        vpn: None,
        error: None,
        blocked_24h: 0,
        events: events_tx,
        seen: HashMap::new(),
        window: (0, 0),
    };
    if w.dns.upstreams.is_none() {
        w.system = system_upstreams();
    }
    let mut seen_gen = shared.sig_gen.load(Ordering::Relaxed);
    w.reload(shared);
    w.refresh(shared);
    let mut next_refresh = Instant::now() + REFRESH;
    while !shared.shutdown.load(Ordering::Relaxed) {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(WebCmd::Email(raw, reply)) => {
                let _ = w.agent.reload_signatures();
                let r = w.email(&raw, shared);
                let _ = reply.send(r);
            }
            Ok(WebCmd::Reload(reply)) => {
                w.reload(shared);
                w.publish(shared);
                let _ = reply.send(Response::ok("web shield settings reloaded"));
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        for e in events_rx.try_iter().take(1000).collect::<Vec<_>>() {
            w.write_event(&e);
        }
        let gen = shared.sig_gen.load(Ordering::Relaxed);
        if gen != seen_gen {
            seen_gen = gen;
            let _ = w.agent.reload_signatures();
            w.reload(shared);
        }
        let vpn = *lock(&shared.vpn_dns);
        if vpn != w.vpn {
            w.vpn = vpn;
            log::info(&match vpn {
                Some(g) => format!("DNS filter forwards through the VPN ({g})"),
                None => "DNS filter forwards to the network's DNS servers".into(),
            });
            w.sync_filter(shared);
            w.refresh(shared);
        }
        if Instant::now() >= next_refresh {
            next_refresh = Instant::now() + REFRESH;
            w.refresh(shared);
        } else {
            w.publish(shared);
        }
    }
    w.stop_filter();
    shared.web_dns_os.store(false, Ordering::SeqCst);
    w.publish(shared);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolv_conf_and_upstreams() {
        let ips = parse_resolv_conf(
            "# x\nnameserver 127.0.0.53\nnameserver 192.0.2.1\nnameserver fe80::1%eth0\noptions edns0\nnameserver bogus\n",
        );
        assert_eq!(ips.len(), 3);
        let ups = upstreams_from(ips);
        // fe80:: (link-local, scope lost) is not usable as an upstream.
        assert_eq!(ups, vec!["192.0.2.1:53".parse::<SocketAddr>().unwrap()]);
        // Windows placeholders (fec0:0:0:ffff::1..3) are dropped, IPv4 first.
        let win = [
            "fec0:0:0:ffff::1",
            "2001:db8::53",
            "fec0:0:0:ffff::2",
            "168.63.129.16",
            "168.63.129.16",
        ]
        .map(|s| s.parse::<IpAddr>().unwrap());
        assert_eq!(
            upstreams_from(win),
            vec![
                "168.63.129.16:53".parse::<SocketAddr>().unwrap(),
                "[2001:db8::53]:53".parse().unwrap()
            ]
        );
        assert_eq!(fmt_addrs(&[]), "none found");
    }

    #[test]
    fn nrpt_scripts_are_tagged() {
        let a = nrpt_apply_script(Ipv4Addr::LOCALHOST);
        assert!(a.contains("-Namespace '.' -NameServers '127.0.0.1' -Comment 'SecureShield Web'"));
        assert!(nrpt_remove_script().contains("Where-Object Comment -eq 'SecureShield Web'"));
        assert!(!nrpt_remove_script().contains("Add-"));
    }

    #[test]
    fn email_payload_is_checked() {
        assert_eq!(decode_email("aGk=").unwrap(), b"hi");
        assert!(decode_email("***").is_err());
        assert!(decode_email("").is_err());
        let big = "A".repeat(ss_ipc::MAX_EMAIL / 3 * 4 + 100);
        assert!(decode_email(&big).unwrap_err().contains("25 MiB"));
    }
}
