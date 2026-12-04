//! Account thread (master spec §3.10): runs the shared [`Agent`] for the
//! dashboard, refreshes the license every 6 hours (offline grace from the
//! last verified token), sends opt-in telemetry once a day and feeds the
//! cloud reputation client used by the scan agents.

use crate::log;
use crate::service::{lock, Shared};
use ss_account::agent::Agent;
use ss_account::Kdf;
use ss_core::verdict::ThreatLevel;
use ss_ipc::{AccountAction, Response};
use ss_store::Store;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

pub use ss_account::agent::Cloud;

/// Commands for the account thread.
pub enum AccountCmd {
    /// An IPC request.
    Call(AccountAction, mpsc::Sender<Response>),
}

/// Scan-agent adapter: logs lookup failures (the lookup itself fails open).
pub struct CloudLayer(pub std::sync::Arc<Cloud>);

impl ss_agent::CloudLookup for CloudLayer {
    fn lookup(&self, hashes: &[String]) -> Vec<(String, ThreatLevel, String)> {
        let (found, err) = self.0.lookup(hashes);
        if let Some(e) = err {
            log::warn(&format!("cloud reputation unavailable: {e}"));
        }
        found
    }
}

fn publish_license(store: &Store, shared: &Shared) {
    let (_, info) = crate::vpn::license_info(store);
    *lock(&shared.license_info) = info;
}

fn log_refresh(r: &Result<ss_account::Claims, ss_account::Error>) {
    match r {
        Ok(c) => log::info(&format!("license verified: {} until {}", c.st, c.until)),
        Err(e) => log::warn(&format!("license check failed: {e}")),
    }
}

fn telemetry(agent: &Agent, shared: &Shared) {
    let threats = shared.threats.load(std::sync::atomic::Ordering::Relaxed);
    if let Some((c, id, day, events)) =
        agent.telemetry_events(env!("CARGO_PKG_VERSION"), std::env::consts::OS, threats)
    {
        if let Err(e) = c.telemetry(&id, &day, &events) {
            log::warn(&format!("telemetry not sent: {e}"));
        }
    }
}

/// The account thread.
pub fn account_thread(
    db: &std::path::Path,
    kdf: Kdf,
    rx: &mpsc::Receiver<AccountCmd>,
    shared: &Shared,
    cloud: &Cloud,
) {
    let store = match Store::open(db) {
        Ok(s) => s,
        Err(e) => {
            log::error(&format!("account: database: {e}"));
            return;
        }
    };
    let mut agent = Agent::new(store, kdf, Duration::from_secs(5));
    let mut next_telemetry = Instant::now() + Duration::from_secs(120);
    cloud.configure(agent.cloud_server());
    let mut tick: u32 = 0;
    while !shared.shutdown.load(std::sync::atomic::Ordering::Relaxed) {
        tick = tick.wrapping_add(1);
        if tick.is_multiple_of(60) {
            // Settings changed with ssctl take effect within a minute.
            cloud.configure(agent.cloud_server());
        }
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(AccountCmd::Call(a, reply)) => {
                let r = agent.act(a);
                publish_license(&agent.store, shared);
                cloud.configure(agent.cloud_server());
                let _ = reply.send(r);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if let Some(r) = agent.tick() {
            log_refresh(&r);
            if r.is_ok() {
                match ss_account::state::refresh_directory(&agent.store) {
                    Ok(true) => {
                        log::info("VPN directory updated");
                        shared
                            .vpn_directory_changed
                            .store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    Ok(false) | Err(ss_account::Error::Api { status: 404, .. }) => {}
                    Err(e) => log::warn(&format!("VPN directory: {e}")),
                }
            }
            publish_license(&agent.store, shared);
            cloud.configure(agent.cloud_server());
        }
        if Instant::now() >= next_telemetry {
            next_telemetry = Instant::now() + Duration::from_secs(24 * 3600);
            telemetry(&agent, shared);
        }
    }
}
