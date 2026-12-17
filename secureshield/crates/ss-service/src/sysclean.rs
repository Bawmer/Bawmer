//! System-cleaning thread: scans and cleans machine-wide junk
//! ([`ss_clean::sysclean`]) in the background so the control channel never
//! waits for it, and runs the automatic clean (every 7 days by default,
//! `clean.system_auto_days`, 0 = off).

use crate::log;
use crate::service::{lock, Shared};
use ss_clean::sysclean::{self, Category, Roots};
use ss_ipc::{Response, SystemJunkItem};
use ss_store::Store;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

/// Commands for the cleaning thread.
pub enum CleanCmd {
    /// Rescan.
    Scan,
    /// Clean these categories (empty: all).
    Clean(Vec<Category>),
}

const AUTO_KEY: &str = "clean.system_auto_days";
const LAST_KEY: &str = "clean.system_last";
const DEFAULT_AUTO_DAYS: u32 = 7;
/// A scan younger than this is reused.
const FRESH_SECS: i64 = 120;

fn auto_days(store: &Store) -> u32 {
    store
        .get_setting(AUTO_KEY)
        .ok()
        .flatten()
        .and_then(|v| v.parse::<u32>().ok())
        .map_or(DEFAULT_AUTO_DAYS, |d| d.min(90))
}

fn last_run(store: &Store) -> Option<i64> {
    store
        .get_setting(LAST_KEY)
        .ok()
        .flatten()
        .and_then(|v| v.parse().ok())
}

fn publish_scan(shared: &Shared, roots: &Roots) {
    let items = sysclean::scan(roots)
        .into_iter()
        .map(|c| SystemJunkItem {
            category: c.category,
            files: c.files,
            bytes: c.bytes,
        })
        .collect();
    let mut g = lock(&shared.sysclean);
    g.categories = items;
    g.scanned_at = Some(ss_store::now());
}

fn run_clean(shared: &Shared, store: Option<&Store>, roots: &Roots, cats: &[Category], why: &str) {
    let cats: Vec<Category> = if cats.is_empty() {
        Category::ALL.to_vec()
    } else {
        cats.to_vec()
    };
    let r = sysclean::clean(roots, &cats);
    let now = ss_store::now();
    if let Some(s) = store {
        let _ = s.set_setting(LAST_KEY, &now.to_string());
        let _ = s.audit(
            "cleaner",
            "system.clean",
            &format!("{why}: {} files, {} bytes", r.deleted, r.freed),
        );
    }
    log::info(&format!(
        "system cleaning ({why}): {} freed, {} files, {} in use",
        ss_clean::human(r.freed),
        r.deleted,
        r.failed
    ));
    {
        let mut g = lock(&shared.sysclean);
        g.last_run = Some(now);
        g.last_freed = r.freed;
        g.last_deleted = r.deleted;
    }
    publish_scan(shared, roots);
}

/// The cleaning thread. `roots`: the locations to clean (`None`: this
/// machine's system folders; tests pass their own).
pub fn clean_thread(
    db: &std::path::Path,
    roots: Option<&Roots>,
    rx: &mpsc::Receiver<CleanCmd>,
    shared: &Shared,
) {
    let detect = || roots.cloned().unwrap_or_else(Roots::detect);
    let store = Store::open(db).ok();
    {
        let mut g = lock(&shared.sysclean);
        g.auto_days = store.as_ref().map_or(DEFAULT_AUTO_DAYS, auto_days);
        g.last_run = store.as_ref().and_then(last_run);
    }
    while !shared.shutdown.load(std::sync::atomic::Ordering::Relaxed) {
        let cmd = match rx.recv_timeout(Duration::from_secs(60)) {
            Ok(c) => Some(c),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        lock(&shared.sysclean).busy = true;
        match cmd {
            Some(CleanCmd::Scan) => publish_scan(shared, &detect()),
            Some(CleanCmd::Clean(cats)) => {
                run_clean(shared, store.as_ref(), &detect(), &cats, "manual");
            }
            None => {
                if let Some(s) = &store {
                    let days = auto_days(s);
                    lock(&shared.sysclean).auto_days = days;
                    let due = days > 0
                        && last_run(s)
                            .is_none_or(|t| ss_store::now() - t >= i64::from(days) * 86_400);
                    if due {
                        run_clean(shared, Some(s), &detect(), &[], "automatic");
                    }
                }
            }
        }
        lock(&shared.sysclean).busy = false;
    }
}

fn info(shared: &Shared) -> Response {
    Response {
        system_clean: Some(lock(&shared.sysclean).clone()),
        ..Response::ok("system cleaning")
    }
}

/// `SystemCleanStatus`: current state; queues a scan when the last one is old.
pub fn status(tx: &mpsc::Sender<CleanCmd>, shared: &Shared) -> Response {
    let stale = {
        let g = lock(&shared.sysclean);
        !g.busy
            && g.scanned_at
                .is_none_or(|t| ss_store::now() - t >= FRESH_SECS)
    };
    if stale {
        lock(&shared.sysclean).busy = true;
        if tx.send(CleanCmd::Scan).is_err() {
            lock(&shared.sysclean).busy = false;
        }
    }
    info(shared)
}

/// `SystemClean`: queue a clean.
pub fn clean(tx: &mpsc::Sender<CleanCmd>, shared: &Shared, keys: &[String]) -> Response {
    let mut cats = Vec::new();
    for k in keys {
        match Category::from_key(k) {
            Some(c) => cats.push(c),
            None => return Response::err(format!("unknown category: {k}")),
        }
    }
    if lock(&shared.sysclean).busy {
        return Response::err("system cleaning is already running");
    }
    lock(&shared.sysclean).busy = true;
    if tx.send(CleanCmd::Clean(cats)).is_err() {
        lock(&shared.sysclean).busy = false;
        return Response::err("system cleaning is not available");
    }
    Response {
        message: Some("system cleaning started".into()),
        ..info(shared)
    }
}

/// `SystemCleanAuto`: save the interval.
pub fn set_auto(store: &Store, shared: &Shared, days: u32) -> Response {
    if days > 90 {
        return Response::err("days must be 0-90");
    }
    if let Err(e) = store.set_setting(AUTO_KEY, &days.to_string()) {
        return Response::err(e.to_string());
    }
    lock(&shared.sysclean).auto_days = days;
    info(shared)
}
