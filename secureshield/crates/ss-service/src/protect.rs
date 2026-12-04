//! Phase 4 protection threads: ransomware shield, behaviour shield, firewall
//! status. See ADR-0011.
//!
//! ```text
//! [shield]   watcher on protected folders ▸ ss-shield (versions, canaries, burst)
//!               └─ incident ─▶ threat event + BehaviorCmd::Suspects
//! [behavior] process poll (1 s) ▸ ss-behavior rules ▸ kill / alert / quarantine exe
//!            autostart (Run keys) diff every 15 s on Windows
//!            Suspects: kill top writers from user-writable folders
//! ```

use crate::log;
use crate::service::Shared;
use notify::event::{ModifyKind, RenameMode};
use notify::{EventKind, RecursiveMode, Watcher};
use ss_agent::Agent;
use ss_core::verdict::{DetectionLayer, ThreatLevel, Verdict};
use ss_store::{Store, ThreatAction, ThreatEvent};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Commands for the behaviour thread.
#[derive(Debug, Clone)]
pub enum BehaviorCmd {
    /// A ransomware incident was raised: find and stop the writers.
    Suspects {
        /// Incident id.
        incident: i64,
    },
}

fn record(store: &Store, name: &str, level: ThreatLevel, action: ThreatAction, path: &str) {
    let _ = store.record_threat(&ThreatEvent {
        id: 0,
        scan_id: None,
        ts: ss_store::now(),
        path: path.to_owned(),
        inner_path: None,
        sha256: String::new(),
        detection_name: name.to_owned(),
        layer: DetectionLayer::Behavior.to_string(),
        level: level.key().to_owned(),
        confidence: 100,
        action: action.key().to_owned(),
    });
}

fn note_threat(shared: &Shared, text: String) {
    shared.threats.fetch_add(1, Ordering::Relaxed);
    *crate::service::lock(&shared.last_threat) = Some(text);
}

// ---------------------------------------------------------------------------
// Ransomware shield
// ---------------------------------------------------------------------------

enum ShieldEvent {
    Change(PathBuf),
    Rename(PathBuf, PathBuf),
    Remove(PathBuf),
}

fn incident_item(store: &Store, id: i64) -> Option<ss_ipc::IncidentItem> {
    let i = store.incident(id).ok()?;
    Some(ss_ipc::IncidentItem {
        id: i.id,
        started_at: i.started_at,
        ended_at: i.ended_at,
        reason: i.reason,
        status: i.status,
        affected: serde_json::from_str(&i.affected_json).unwrap_or_default(),
        suspects: serde_json::from_str(&i.suspects_json).unwrap_or_default(),
    })
}

fn refresh_shield_status(store: &Store, roots: &[PathBuf], shared: &Shared) {
    let st = ss_shield::status(store).unwrap_or_default();
    let incident = st.active_incident.and_then(|id| incident_item(store, id));
    *crate::service::lock(&shared.shield_status) = ss_ipc::ShieldStatus {
        enabled: true,
        roots: roots.iter().map(|r| r.display().to_string()).collect(),
        protected_files: st.protected_files,
        versions: st.versions,
        stored_bytes: st.stored_bytes,
        incident,
    };
}

fn on_incident(
    store: &Store,
    r: &ss_shield::IncidentRaised,
    shared: &Shared,
    beh: &Sender<BehaviorCmd>,
) {
    log::error(&format!("RANSOMWARE INCIDENT {}: {} — backups frozen; run rollback from the dashboard or `ssctl shield rollback {}`", r.id, r.reason, r.id));
    record(
        store,
        "Ransomware.Behavior",
        ThreatLevel::Malicious,
        ThreatAction::Reported,
        &format!("incident {}: {}", r.id, r.reason),
    );
    note_threat(shared, format!("Ransomware activity: {}", r.reason));
    let _ = beh.send(BehaviorCmd::Suspects { incident: r.id });
}

/// Ransomware shield thread.
#[allow(clippy::too_many_lines)] // one event loop; splitting it would scatter the watcher state
pub fn shield_thread(
    data_dir: &Path,
    roots: Vec<PathBuf>,
    debounce: Duration,
    shared: &Arc<Shared>,
    beh: &Sender<BehaviorCmd>,
) {
    let roots: Vec<PathBuf> = roots.into_iter().filter(|r| r.is_dir()).collect();
    let (mut shield, raised) =
        match ss_shield::Shield::open(data_dir, ss_shield::Config::new(roots.clone())) {
            Ok(x) => x,
            Err(e) => {
                log::error(&format!("ransomware shield unavailable: {e}"));
                return;
            }
        };
    let Ok(store) = Store::open(data_dir.join("secureshield.db")) else {
        return;
    };
    if let Some(r) = raised {
        on_incident(&store, &r, shared, beh);
    }
    let (tx, rx) = mpsc::channel::<ShieldEvent>();
    let pending_from: Arc<std::sync::Mutex<Option<(PathBuf, Instant)>>> = Arc::default();
    let pf = pending_from.clone();
    let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(ev) = res else { return };
        match ev.kind {
            EventKind::Modify(ModifyKind::Name(RenameMode::Both)) if ev.paths.len() == 2 => {
                let _ = tx.send(ShieldEvent::Rename(
                    ev.paths[0].clone(),
                    ev.paths[1].clone(),
                ));
            }
            EventKind::Modify(ModifyKind::Name(RenameMode::From)) => {
                if let Some(p) = ev.paths.first() {
                    *crate::service::lock(&pf) = Some((p.clone(), Instant::now()));
                }
            }
            EventKind::Modify(ModifyKind::Name(RenameMode::To)) => {
                if let Some(to) = ev.paths.first() {
                    let from = crate::service::lock(&pf)
                        .take()
                        .filter(|(_, t)| t.elapsed() < Duration::from_secs(2));
                    match from {
                        Some((from, _)) => {
                            let _ = tx.send(ShieldEvent::Rename(from, to.clone()));
                        }
                        None => {
                            let _ = tx.send(ShieldEvent::Change(to.clone()));
                        }
                    }
                }
            }
            EventKind::Create(_) | EventKind::Modify(ModifyKind::Data(_) | ModifyKind::Any) => {
                for p in ev.paths {
                    let _ = tx.send(ShieldEvent::Change(p));
                }
            }
            EventKind::Remove(_) => {
                for p in ev.paths {
                    let _ = tx.send(ShieldEvent::Remove(p));
                }
            }
            _ => {}
        }
    });
    let Ok(mut watcher) = watcher else {
        log::error("ransomware shield: cannot create file watcher");
        return;
    };
    for r in &roots {
        if let Err(e) = watcher.watch(r, RecursiveMode::Recursive) {
            log::warn(&format!("shield cannot watch {}: {e}", r.display()));
        }
    }
    log::info(&format!(
        "ransomware shield protecting {} folder(s)",
        roots.len()
    ));
    refresh_shield_status(&store, &roots, shared);

    let mut pending: HashMap<PathBuf, Instant> = HashMap::new();
    let mut last_baseline = Instant::now();
    let mut last_status = Instant::now();
    let mut last_canary = Instant::now();
    let mut baseline_done = false;
    while !shared.shutdown.load(Ordering::Relaxed) {
        let mut handle = |ev: ShieldEvent,
                          pending: &mut HashMap<PathBuf, Instant>|
         -> Option<ss_shield::IncidentRaised> {
            match ev {
                ShieldEvent::Change(p) => {
                    pending.insert(p, Instant::now() + debounce);
                    None
                }
                ShieldEvent::Rename(f, t) => shield.on_rename(&f, &t).ok().flatten(),
                ShieldEvent::Remove(p) => {
                    pending.remove(&p);
                    shield.on_remove(&p).ok().flatten()
                }
            }
        };
        let mut raised = Vec::new();
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(ev) => {
                raised.extend(handle(ev, &mut pending));
                while let Ok(ev) = rx.try_recv() {
                    raised.extend(handle(ev, &mut pending));
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        let now = Instant::now();
        let due: Vec<PathBuf> = pending
            .iter()
            .filter(|(_, t)| **t <= now)
            .map(|(p, _)| p.clone())
            .collect();
        for p in due {
            pending.remove(&p);
            match shield.on_change(&p) {
                Ok(Some(r)) => raised.push(r),
                Ok(None) => {}
                Err(e) => log::warn(&format!("shield: {}: {e}", p.display())),
            }
        }
        for r in &raised {
            on_incident(&store, r, shared, beh);
        }
        if !raised.is_empty() {
            refresh_shield_status(&store, &roots, shared);
        }
        if !baseline_done && last_baseline.elapsed() >= Duration::from_millis(500) {
            last_baseline = Instant::now();
            match shield.baseline_step(40) {
                Ok(None) => {
                    baseline_done = true;
                    log::info("ransomware shield baseline complete");
                }
                Ok(Some(_)) => {}
                Err(e) => log::warn(&format!("shield baseline: {e}")),
            }
        }
        if last_canary.elapsed() >= Duration::from_secs(30) {
            last_canary = Instant::now();
            if store.active_incident().ok().flatten().is_none() {
                let _ = shield.refresh_canaries();
            }
        }
        if last_status.elapsed() >= Duration::from_secs(3) {
            last_status = Instant::now();
            refresh_shield_status(&store, &roots, shared);
        }
    }
    drop(watcher);
}

// ---------------------------------------------------------------------------
// Behaviour shield
// ---------------------------------------------------------------------------

fn handle_detection(agent: &Agent, store: &Store, shared: &Shared, d: &ss_behavior::Detection) {
    let path = d
        .process
        .exe
        .as_ref()
        .map_or_else(|| d.process.name.clone(), |p| p.display().to_string());
    let action = match (d.rule.action, d.killed) {
        (ss_behavior::Action::Kill, true) => ThreatAction::Blocked,
        (ss_behavior::Action::Kill, false) => ThreatAction::Failed,
        (ss_behavior::Action::Alert, _) => ThreatAction::Reported,
    };
    record(store, d.rule.name, d.rule.level, action, &path);
    let text = format!(
        "{} [{}] {} (pid {}) -> {}",
        d.rule.name,
        d.rule.id,
        path,
        d.process.pid,
        action.key()
    );
    if d.rule.level == ThreatLevel::Malicious {
        log::warn(&format!("behaviour: {text}"));
    } else {
        log::info(&format!("behaviour: {text}"));
    }
    // The masquerading executable itself goes to quarantine once it is stopped.
    if d.rule.id == "BH-005" && d.killed {
        if let Some(exe) = &d.process.exe {
            std::thread::sleep(Duration::from_millis(300));
            let v = Verdict::new(
                d.rule.level,
                DetectionLayer::Behavior,
                Some(d.rule.name),
                100,
            );
            if let Err(e) = agent.quarantine_file(exe, None, d.rule.name, &v) {
                log::warn(&format!(
                    "behaviour: could not quarantine {}: {e}",
                    exe.display()
                ));
            }
        }
    }
    {
        let mut b = crate::service::lock(&shared.behavior_status);
        b.detections += 1;
        b.last = Some(text.clone());
    }
    note_threat(shared, text);
}

fn stop_suspects(
    agent: &Agent,
    store: &Store,
    shared: &Shared,
    monitor: &mut ss_behavior::Monitor,
    incident: i64,
) {
    let _ = monitor.poll(); // fresh write counters
    let suspects = monitor.top_writers(256 * 1024);
    let mut names = Vec::new();
    for (p, bytes) in suspects.into_iter().take(3) {
        let killed = monitor.kill(p.pid);
        let exe = p
            .exe
            .as_ref()
            .map(|e| e.display().to_string())
            .unwrap_or_default();
        names.push(format!(
            "{} (pid {}) {exe} — {} KiB written{}",
            p.name,
            p.pid,
            bytes / 1024,
            if killed { ", stopped" } else { "" }
        ));
        record(
            store,
            "Ransomware.Process",
            ThreatLevel::Malicious,
            if killed {
                ThreatAction::Blocked
            } else {
                ThreatAction::Failed
            },
            &exe,
        );
        if killed {
            if let Some(e) = &p.exe {
                std::thread::sleep(Duration::from_millis(300));
                let v = Verdict::new(
                    ThreatLevel::Malicious,
                    DetectionLayer::Behavior,
                    Some("Ransomware.Process"),
                    100,
                );
                let _ = agent.quarantine_file(e, None, "Ransomware.Process", &v);
            }
        }
        log::error(&format!(
            "ransomware suspect: {}",
            names.last().cloned().unwrap_or_default()
        ));
    }
    if names.is_empty() {
        log::warn("ransomware incident: no suspect process found in user-writable folders");
    }
    if let Ok(inc) = store.incident(incident) {
        let _ = store.update_incident_lists(
            incident,
            &inc.affected_json,
            &inc.renamed_json,
            &serde_json::to_string(&names).unwrap_or_default(),
        );
    }
    let _ = shared;
}

/// Behaviour shield thread.
pub fn behavior_thread(
    agent: &Agent,
    data_dir: &Path,
    rx: &Receiver<BehaviorCmd>,
    shared: &Arc<Shared>,
) {
    let Ok(store) = Store::open(data_dir.join("secureshield.db")) else {
        return;
    };
    let mut monitor = ss_behavior::Monitor::new();
    {
        let mut b = crate::service::lock(&shared.behavior_status);
        b.enabled = true;
        b.rules = u32::try_from(ss_behavior::RULES.len()).unwrap_or(0);
    }
    log::info(&format!(
        "behaviour shield active ({} rules)",
        ss_behavior::RULES.len()
    ));
    for d in monitor.sweep_existing() {
        handle_detection(agent, &store, shared, &d);
    }
    #[cfg(windows)]
    let mut autostart = ss_behavior::persistence::snapshot();
    #[cfg(windows)]
    let mut last_autostart = Instant::now();
    while !shared.shutdown.load(Ordering::Relaxed) {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(BehaviorCmd::Suspects { incident }) => {
                stop_suspects(agent, &store, shared, &mut monitor, incident);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        for d in monitor.poll() {
            handle_detection(agent, &store, shared, &d);
        }
        #[cfg(windows)]
        if last_autostart.elapsed() >= Duration::from_secs(15) {
            last_autostart = Instant::now();
            let now = ss_behavior::persistence::snapshot();
            for (key, cmd) in ss_behavior::persistence::suspicious_additions(&autostart, &now) {
                record(
                    &store,
                    "Behavior.SuspiciousAutostart",
                    ThreatLevel::Suspicious,
                    ThreatAction::Reported,
                    &format!("{key} = {cmd}"),
                );
                note_threat(shared, format!("New autostart from a user folder: {key}"));
                log::warn(&format!("behaviour: new autostart {key} = {cmd}"));
            }
            autostart = now;
        }
    }
}

// ---------------------------------------------------------------------------
// Firewall
// ---------------------------------------------------------------------------

/// Refresh the cached firewall status (PowerShell, ~1 s on Windows).
pub fn refresh_firewall(shared: &Shared) {
    let st = match ss_firewall::status() {
        Ok(st) => ss_ipc::FirewallStatus {
            available: true,
            stealth: st.stealth,
            profiles: st
                .profiles
                .into_iter()
                .map(|p| ss_ipc::FwProfile {
                    name: p.name,
                    enabled: p.enabled,
                    default_inbound: p.default_inbound,
                    allow_inbound_rules: p.allow_inbound_rules,
                })
                .collect(),
            active_categories: st.active_categories,
            rules: st
                .rules
                .into_iter()
                .map(|r| ss_ipc::FwRuleItem {
                    name: r.name,
                    direction: if r.direction == ss_firewall::Direction::In {
                        "in".into()
                    } else {
                        "out".into()
                    },
                    action: if r.action == ss_firewall::RuleAction::Allow {
                        "allow".into()
                    } else {
                        "block".into()
                    },
                    program: r.program,
                    enabled: r.enabled,
                })
                .collect(),
        },
        Err(ss_firewall::FwError::Unsupported) => ss_ipc::FirewallStatus::default(),
        Err(e) => {
            // Degrade to "unavailable" rather than keep showing a stale,
            // healthy-looking status (risk R-35).
            log::warn(&format!("firewall status: {e}"));
            ss_ipc::FirewallStatus::default()
        }
    };
    *crate::service::lock(&shared.firewall_status) = st;
}

/// Connections for the user channel.
pub fn connections() -> Vec<ss_ipc::ConnItem> {
    ss_firewall::connections()
        .unwrap_or_default()
        .into_iter()
        .map(|c| ss_ipc::ConnItem {
            proto: c.proto,
            local: c.local,
            remote: c.remote,
            state: c.state,
            pid: c.pid,
            process: c.process,
        })
        .collect()
}

/// Incidents for the user channel.
pub fn incidents(store: &Store, limit: u32) -> Vec<ss_ipc::IncidentItem> {
    store
        .incidents(limit.clamp(1, 100))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| incident_item(store, i.id))
        .collect()
}
