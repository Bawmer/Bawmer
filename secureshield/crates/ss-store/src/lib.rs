//! # ss-store — local SQLite database
//!
//! * Schema is versioned with `PRAGMA user_version`; migrations in
//!   `migrations/NNNN_*.sql` are applied in order inside a transaction.
//! * WAL mode so the UI/CLI can read while the service writes.
//! * Corruption recovery: if `PRAGMA quick_check` fails on open, the file is
//!   moved aside (`*.corrupt-<ts>`) and a fresh database is created — scan
//!   history is expendable, protection must keep working. Quarantine blobs
//!   are self-describing so they can be re-indexed (Phase 2).

pub mod license;

use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use ss_core::verdict::{DetectionLayer, ThreatLevel};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_init.sql"),
    include_str!("../migrations/0002_cache_stamp.sql"),
    include_str!("../migrations/0003_schedules.sql"),
    include_str!("../migrations/0004_shield.sql"),
    include_str!("../migrations/0005_web.sql"),
    include_str!("../migrations/0006_privacy.sql"),
];

/// A web / e-mail shield event.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WebEventRow {
    /// Row id (ignored on insert).
    pub id: i64,
    /// Unix time.
    pub ts: i64,
    /// `dns`, `browser`, `email` or `check`.
    pub source: String,
    /// Host.
    pub host: String,
    /// Full URL (browser events).
    pub url: Option<String>,
    /// Category key.
    pub category: Option<String>,
    /// `block`, `warn` or `allow`.
    pub action: String,
    /// Explanation.
    pub reason: String,
}

/// Store errors.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// SQLite error.
    #[error("database: {0}")]
    Sql(#[from] rusqlite::Error),
    /// I/O error.
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    /// Record not found.
    #[error("not found: {0}")]
    NotFound(String),
}

/// Result alias.
pub type Result<T> = std::result::Result<T, StoreError>;

/// Current Unix time in seconds.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Exclusion kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExclusionKind {
    /// File or folder path (prefix match on path components).
    Path,
    /// SHA-256 of a file.
    Hash,
    /// Process image path (real-time protection, Phase 2).
    Process,
    /// Code-signing publisher (Phase 2).
    Publisher,
}

impl ExclusionKind {
    /// Database key.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Path => "path",
            Self::Hash => "hash",
            Self::Process => "process",
            Self::Publisher => "publisher",
        }
    }
    /// Parse a database key.
    pub fn from_key(s: &str) -> Option<Self> {
        [Self::Path, Self::Hash, Self::Process, Self::Publisher]
            .into_iter()
            .find(|k| k.key() == s)
    }
}

/// An exclusion row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exclusion {
    /// Row id.
    pub id: i64,
    /// Kind.
    pub kind: ExclusionKind,
    /// Value (normalised path or lower-case hash).
    pub value: String,
    /// Creation time.
    pub created_at: i64,
}

/// Scan kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanKind {
    /// Common malware locations.
    Quick,
    /// All fixed drives.
    Full,
    /// User-chosen paths.
    Custom,
    /// Triggered by the scheduler.
    Scheduled,
}

impl ScanKind {
    /// Database key.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Quick => "quick",
            Self::Full => "full",
            Self::Custom => "custom",
            Self::Scheduled => "scheduled",
        }
    }
}

/// Counters written when a scan ends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScanStats {
    /// Files fully or partially examined.
    pub files_scanned: u64,
    /// Bytes read.
    pub bytes_scanned: u64,
    /// Files that could not be opened.
    pub files_skipped: u64,
    /// Threat events recorded.
    pub threats_found: u64,
}

/// A scan history row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanRecord {
    /// Row id.
    pub id: i64,
    /// Kind key.
    pub kind: String,
    /// Start.
    pub started_at: i64,
    /// End.
    pub finished_at: Option<i64>,
    /// Counters.
    pub stats: ScanStats,
    /// Status key.
    pub status: String,
    /// Signature version used.
    pub sig_version: Option<i64>,
}

/// What happened to a detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreatAction {
    /// Moved to quarantine.
    Quarantined,
    /// Reported only (user decides).
    Reported,
    /// User allowed it.
    Allowed,
    /// User ignored it once.
    Ignored,
    /// Remediation failed (e.g. file locked).
    Failed,
    /// The offending process was terminated (behaviour shield).
    Blocked,
}

impl ThreatAction {
    /// Database key.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Quarantined => "quarantined",
            Self::Reported => "reported",
            Self::Allowed => "allowed",
            Self::Ignored => "ignored",
            Self::Failed => "failed",
            Self::Blocked => "blocked",
        }
    }
}

/// A threat event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreatEvent {
    /// Row id (0 when inserting).
    pub id: i64,
    /// Owning scan.
    pub scan_id: Option<i64>,
    /// Time.
    pub ts: i64,
    /// File path.
    pub path: String,
    /// Path inside archive.
    pub inner_path: Option<String>,
    /// Hex SHA-256 of the file.
    pub sha256: String,
    /// Detection name.
    pub detection_name: String,
    /// Layer key.
    pub layer: String,
    /// Level key.
    pub level: String,
    /// Confidence.
    pub confidence: u8,
    /// Action key.
    pub action: String,
}

/// Quarantine state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuarantineState {
    /// In the vault.
    Quarantined,
    /// Restored to disk.
    Restored,
    /// Permanently deleted.
    Deleted,
}

impl QuarantineState {
    /// Database key.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Quarantined => "quarantined",
            Self::Restored => "restored",
            Self::Deleted => "deleted",
        }
    }
}

/// A quarantine row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuarantineRow {
    /// Random hex id (also the blob file name).
    pub id: String,
    /// Where the file was.
    pub original_path: String,
    /// Hex SHA-256 of the plaintext.
    pub sha256: String,
    /// Plaintext size.
    pub size: u64,
    /// Detection name.
    pub detection_name: String,
    /// Layer key.
    pub layer: String,
    /// Level key.
    pub level: String,
    /// Time quarantined.
    pub quarantined_at: i64,
    /// Encryption key id.
    pub key_id: String,
    /// State key.
    pub state: String,
}

/// Cached verdict for an unchanged file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheEntry {
    /// Canonical path.
    pub path: String,
    /// Size at scan time.
    pub size: u64,
    /// Opaque change stamp built by the caller from file metadata that an
    /// unprivileged user cannot set (see `ss-agent`); any difference is a miss.
    pub stamp: String,
    /// Signature version used.
    pub sig_version: u64,
    /// Hex SHA-256.
    pub sha256: String,
    /// Level.
    pub level: ThreatLevel,
}

/// A scheduled scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleRow {
    /// Row id.
    pub id: i64,
    /// `quick` or `full`.
    pub kind: String,
    /// `daily` or `weekly`.
    pub cadence: String,
    /// 0 = Monday … 6 = Sunday (weekly only).
    pub weekday: Option<u8>,
    /// Local hour.
    pub hour: u8,
    /// Local minute.
    pub minute: u8,
    /// Enabled flag.
    pub enabled: bool,
    /// Creation time (Unix seconds).
    pub created_at: i64,
    /// Last run (Unix seconds).
    pub last_run: Option<i64>,
}

/// A stored file version (ransomware shield).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionRow {
    /// Protected file path.
    pub path: String,
    /// Content hash (blob name).
    pub sha256: String,
    /// Size in bytes.
    pub size: u64,
    /// Capture time (Unix seconds).
    pub captured_at: i64,
}

/// A ransomware incident.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncidentRow {
    /// Id.
    pub id: i64,
    /// Start (Unix seconds).
    pub started_at: i64,
    /// End.
    pub ended_at: Option<i64>,
    /// Why it was raised.
    pub reason: String,
    /// `active`, `rolled_back` or `resolved`.
    pub status: String,
    /// Files changed during the incident (JSON array of paths).
    pub affected_json: String,
    /// Renames during the incident (JSON array of `[from, to]`).
    pub renamed_json: String,
    /// Suspect processes (JSON array).
    pub suspects_json: String,
}

/// Most web/e-mail shield events kept (newest first), besides the 30-day
/// retention: about 10 MB at most.
pub const MAX_WEB_EVENTS: i64 = 10_000;

/// The database handle.
#[derive(Debug)]
pub struct Store {
    conn: Connection,
    path: PathBuf,
}

fn to_i64(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}
fn to_u64(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

impl Store {
    /// Open (or create, migrate, recover) the database at `path`.
    ///
    /// # Errors
    /// SQLite or I/O errors that recovery cannot handle.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        match Self::open_inner(&path) {
            Ok(s) => Ok(s),
            // Security fix (audit 2026-12-01): only genuine corruption may trigger
            // the move-aside. Previously *any* SQLite error (e.g. SQLITE_BUSY because
            // another process holds a lock, or SQLITE_READONLY) discarded the live
            // database, wiping exclusions and the quarantine index.
            Err(StoreError::Sql(e)) if path.exists() && is_corruption(&e) => {
                // Move the damaged file aside and start fresh.
                let aside = path.with_extension(format!("corrupt-{}", now()));
                std::fs::rename(&path, &aside)?;
                for ext in ["db-wal", "db-shm"] {
                    let _ = std::fs::remove_file(path.with_extension(ext));
                }
                let s = Self::open_inner(&path)?;
                s.audit("store", "recovered", &format!("{} ({e})", aside.display()))?;
                Ok(s)
            }
            Err(e) => Err(e),
        }
    }

    /// In-memory database (tests).
    ///
    /// # Errors
    /// SQLite errors.
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let s = Self {
            conn,
            path: PathBuf::from(":memory:"),
        };
        s.migrate()?;
        Ok(s)
    }

    fn open_inner(path: &Path) -> Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let check: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
        if check != "ok" {
            return Err(StoreError::Sql(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT),
                Some(check),
            )));
        }
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let s = Self {
            conn,
            path: path.to_path_buf(),
        };
        s.migrate()?;
        Ok(s)
    }

    fn migrate(&self) -> Result<()> {
        let current = self.schema_version()?;
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(current) {
            let tx = self.conn.unchecked_transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(
                None,
                "user_version",
                i64::try_from(i + 1).unwrap_or(i64::MAX),
            )?;
            tx.commit()?;
        }
        Ok(())
    }

    /// Schema version.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn schema_version(&self) -> Result<usize> {
        let v: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))?;
        Ok(usize::try_from(v).unwrap_or(0))
    }

    /// Database file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    // ---- audit -------------------------------------------------------------

    /// Append an audit-log entry.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn audit(&self, actor: &str, action: &str, target: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO audit_log (ts, actor, action, target) VALUES (?1, ?2, ?3, ?4)",
            params![now(), actor, action, target],
        )?;
        Ok(())
    }

    /// Most recent audit entries: (ts, actor, action, target).
    ///
    /// # Errors
    /// SQLite errors.
    pub fn audit_tail(&self, limit: u32) -> Result<Vec<(i64, String, String, String)>> {
        let mut st = self
            .conn
            .prepare("SELECT ts, actor, action, target FROM audit_log ORDER BY id DESC LIMIT ?1")?;
        let rows = st.query_map([limit], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---- exclusions --------------------------------------------------------

    /// Add an exclusion (idempotent). Returns the row id.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn add_exclusion(&self, kind: ExclusionKind, value: &str, by: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO exclusion (kind, value, created_at, created_by) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(kind, value) DO NOTHING",
            params![kind.key(), value, now(), by],
        )?;
        let id = self.conn.query_row(
            "SELECT id FROM exclusion WHERE kind = ?1 AND value = ?2",
            params![kind.key(), value],
            |r| r.get(0),
        )?;
        self.audit(by, "exclusion.add", &format!("{}:{value}", kind.key()))?;
        Ok(id)
    }

    /// Remove an exclusion by id.
    ///
    /// # Errors
    /// [`StoreError::NotFound`] or SQLite errors.
    pub fn remove_exclusion(&self, id: i64, by: &str) -> Result<()> {
        let n = self
            .conn
            .execute("DELETE FROM exclusion WHERE id = ?1", [id])?;
        if n == 0 {
            return Err(StoreError::NotFound(format!("exclusion {id}")));
        }
        self.audit(by, "exclusion.remove", &id.to_string())
    }

    /// All exclusions.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn exclusions(&self) -> Result<Vec<Exclusion>> {
        let mut st = self
            .conn
            .prepare("SELECT id, kind, value, created_at FROM exclusion ORDER BY id")?;
        let rows = st.query_map([], |r| {
            let kind: String = r.get(1)?;
            Ok(Exclusion {
                id: r.get(0)?,
                kind: ExclusionKind::from_key(&kind).unwrap_or(ExclusionKind::Path),
                value: r.get(2)?,
                created_at: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---- scans -------------------------------------------------------------

    /// Record the start of a scan; returns its id.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn begin_scan(
        &self,
        kind: ScanKind,
        targets: &[String],
        sig_version: Option<u64>,
    ) -> Result<i64> {
        let targets_json = format!(
            "[{}]",
            targets
                .iter()
                .map(|t| json_string(t))
                .collect::<Vec<_>>()
                .join(",")
        );
        self.conn.execute(
            "INSERT INTO scan_task (kind, targets, started_at, sig_version, status) VALUES (?1, ?2, ?3, ?4, 'running')",
            params![kind.key(), targets_json, now(), sig_version.map(to_i64)],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Record the end of a scan.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn finish_scan(&self, id: i64, stats: ScanStats, outcome: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE scan_task SET finished_at = ?2, files_scanned = ?3, bytes_scanned = ?4, files_skipped = ?5,
             threats_found = ?6, status = ?7 WHERE id = ?1",
            params![
                id,
                now(),
                to_i64(stats.files_scanned),
                to_i64(stats.bytes_scanned),
                to_i64(stats.files_skipped),
                to_i64(stats.threats_found),
                outcome
            ],
        )?;
        Ok(())
    }

    /// Recent scans, newest first.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn scans(&self, limit: u32) -> Result<Vec<ScanRecord>> {
        let mut st = self.conn.prepare(
            "SELECT id, kind, started_at, finished_at, files_scanned, bytes_scanned, files_skipped, threats_found,
                    status, sig_version FROM scan_task ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = st.query_map([limit], |r| {
            Ok(ScanRecord {
                id: r.get(0)?,
                kind: r.get(1)?,
                started_at: r.get(2)?,
                finished_at: r.get(3)?,
                stats: ScanStats {
                    files_scanned: to_u64(r.get(4)?),
                    bytes_scanned: to_u64(r.get(5)?),
                    files_skipped: to_u64(r.get(6)?),
                    threats_found: to_u64(r.get(7)?),
                },
                status: r.get(8)?,
                sig_version: r.get(9)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---- threat events -----------------------------------------------------

    /// Record a threat event; returns its id.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn record_threat(&self, e: &ThreatEvent) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO threat_event (scan_id, ts, path, inner_path, sha256, detection_name, layer, level, confidence, action)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                e.scan_id, e.ts, e.path, e.inner_path, e.sha256, e.detection_name, e.layer, e.level, e.confidence, e.action
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Threat events, newest first; `since` filters by timestamp.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn threats(&self, since: i64, limit: u32) -> Result<Vec<ThreatEvent>> {
        let mut st = self.conn.prepare(
            "SELECT id, scan_id, ts, path, inner_path, sha256, detection_name, layer, level, confidence, action
             FROM threat_event WHERE ts >= ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = st.query_map(params![since, limit], |r| {
            Ok(ThreatEvent {
                id: r.get(0)?,
                scan_id: r.get(1)?,
                ts: r.get(2)?,
                path: r.get(3)?,
                inner_path: r.get(4)?,
                sha256: r.get(5)?,
                detection_name: r.get(6)?,
                layer: r.get(7)?,
                level: r.get(8)?,
                confidence: r.get(9)?,
                action: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Delete history older than the retention periods in `docs/data-model.md`
    /// (scans 90 days, threat events 180 days, audit 1 year). Returns rows removed.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn apply_retention(&self, now_ts: i64) -> Result<usize> {
        const DAY: i64 = 86_400;
        let mut n = self.conn.execute(
            "DELETE FROM threat_event WHERE ts < ?1",
            [now_ts - 180 * DAY],
        )?;
        n += self.conn.execute(
            "DELETE FROM scan_task WHERE started_at < ?1 AND status != 'running'",
            [now_ts - 90 * DAY],
        )?;
        n += self
            .conn
            .execute("DELETE FROM audit_log WHERE ts < ?1", [now_ts - 365 * DAY])?;
        n += self
            .conn
            .execute("DELETE FROM web_event WHERE ts < ?1", [now_ts - 30 * DAY])?;
        Ok(n)
    }

    // ---- web shield ----------------------------------------------------------

    /// Record a web / e-mail shield event. Text fields are truncated.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn add_web_event(&self, e: &WebEventRow) -> Result<i64> {
        let cut = |s: &str, n: usize| s.chars().take(n).collect::<String>();
        self.conn.execute(
            "INSERT INTO web_event (ts, source, host, url, category, action, reason) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                e.ts,
                cut(&e.source, 16),
                cut(&e.host, 253),
                e.url.as_deref().map(|u| cut(u, 1000)),
                e.category.as_deref().map(|c| cut(c, 32)),
                cut(&e.action, 16),
                cut(&e.reason, 500)
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        // Any local user can cause events (DNS lookups of blocked names,
        // reports through the user channel), so the table is capped by
        // rows, not only by age (audit B-04).
        if id % 64 == 0 {
            self.conn.execute(
                "DELETE FROM web_event WHERE id <= ?1 - ?2",
                rusqlite::params![id, MAX_WEB_EVENTS],
            )?;
        }
        Ok(id)
    }

    /// Add blocked-tracker counts for a day (deltas; summed per owner).
    /// Days older than 400 days are dropped.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn add_tracker_counts(&self, day: &str, counts: &[(String, u64)]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for (owner, n) in counts {
            tx.execute(
                "INSERT INTO tracker_daily (day, owner, count) VALUES (?1, ?2, ?3)
                 ON CONFLICT(day, owner) DO UPDATE SET count = MIN(count + excluded.count, 1000000000)",
                rusqlite::params![day, owner.chars().take(64).collect::<String>(), to_i64(*n).min(1_000_000)],
            )?;
        }
        tx.execute(
            "DELETE FROM tracker_daily WHERE day < date('now', '-400 days')",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Tracker counts from `since_day` (inclusive), as (day, owner, count).
    ///
    /// # Errors
    /// SQLite errors.
    pub fn tracker_counts(&self, since_day: &str) -> Result<Vec<(String, String, u64)>> {
        let mut st = self
            .conn
            .prepare("SELECT day, owner, count FROM tracker_daily WHERE day >= ?1 ORDER BY day, count DESC LIMIT 20000")?;
        let rows = st.query_map([since_day], |r| {
            Ok((r.get(0)?, r.get(1)?, to_u64(r.get(2)?)))
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Most recent web events.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn web_events(&self, limit: u32) -> Result<Vec<WebEventRow>> {
        let mut st = self.conn.prepare(
            "SELECT id, ts, source, host, url, category, action, reason FROM web_event ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = st.query_map([limit.min(500)], |r| {
            Ok(WebEventRow {
                id: r.get(0)?,
                ts: r.get(1)?,
                source: r.get(2)?,
                host: r.get(3)?,
                url: r.get(4)?,
                category: r.get(5)?,
                action: r.get(6)?,
                reason: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Number of blocked web events since `ts`.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn web_blocked_since(&self, ts: i64) -> Result<u64> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM web_event WHERE ts >= ?1 AND action = 'block'",
            [ts],
            |r| r.get(0),
        )?;
        Ok(u64::try_from(n).unwrap_or(0))
    }

    // ---- quarantine --------------------------------------------------------

    /// Insert a quarantine row.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn insert_quarantine(&self, q: &QuarantineRow) -> Result<()> {
        self.conn.execute(
            "INSERT INTO quarantine_item (id, original_path, sha256, size, detection_name, layer, level, quarantined_at,
             key_id, state, state_changed_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'quarantined', ?8)",
            params![
                q.id, q.original_path, q.sha256, to_i64(q.size), q.detection_name, q.layer, q.level, q.quarantined_at, q.key_id
            ],
        )?;
        self.audit(
            "service",
            "quarantine.add",
            &format!("{} {}", q.id, q.original_path),
        )
    }

    /// Look up a quarantine item by id or unique id prefix (≥ 6 chars).
    ///
    /// # Errors
    /// [`StoreError::NotFound`] (also for ambiguous prefixes) or SQLite errors.
    pub fn quarantine_item(&self, id_or_prefix: &str) -> Result<QuarantineRow> {
        // Ids are lower-case hex. Rejecting anything else also stops LIKE wildcards
        // (`%`, `_`) from matching arbitrary items (audit 2026-12-01).
        if id_or_prefix.is_empty()
            || id_or_prefix.len() > 32
            || !id_or_prefix
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        {
            return Err(StoreError::NotFound(format!(
                "invalid quarantine id {id_or_prefix:?} (expected hex)"
            )));
        }
        let mut rows = self.query_quarantine(
            "WHERE id = ?1 OR (length(?1) >= 6 AND id LIKE ?1 || '%') LIMIT 2",
            id_or_prefix,
        )?;
        match rows.len() {
            1 => Ok(rows.remove(0)),
            0 => Err(StoreError::NotFound(format!(
                "quarantine item {id_or_prefix}"
            ))),
            _ => Err(StoreError::NotFound(format!(
                "ambiguous id prefix {id_or_prefix}"
            ))),
        }
    }

    /// Items currently in quarantine (or all, with `include_history`).
    ///
    /// # Errors
    /// SQLite errors.
    pub fn quarantine_list(&self, include_history: bool) -> Result<Vec<QuarantineRow>> {
        if include_history {
            self.query_quarantine("WHERE ?1 = ?1 ORDER BY quarantined_at DESC", "")
        } else {
            self.query_quarantine(
                "WHERE state = ?1 ORDER BY quarantined_at DESC",
                "quarantined",
            )
        }
    }

    fn query_quarantine(&self, where_clause: &str, arg: &str) -> Result<Vec<QuarantineRow>> {
        let sql = format!(
            "SELECT id, original_path, sha256, size, detection_name, layer, level, quarantined_at, key_id, state
             FROM quarantine_item {where_clause}"
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([arg], |r| {
            Ok(QuarantineRow {
                id: r.get(0)?,
                original_path: r.get(1)?,
                sha256: r.get(2)?,
                size: to_u64(r.get(3)?),
                detection_name: r.get(4)?,
                layer: r.get(5)?,
                level: r.get(6)?,
                quarantined_at: r.get(7)?,
                key_id: r.get(8)?,
                state: r.get(9)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Change the state of a quarantine item.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn set_quarantine_state(&self, id: &str, state: QuarantineState, by: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE quarantine_item SET state = ?2, state_changed_at = ?3 WHERE id = ?1",
            params![id, state.key(), now()],
        )?;
        self.audit(by, &format!("quarantine.{}", state.key()), id)
    }

    // ---- signatures --------------------------------------------------------

    /// Record a signature install/rollback.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn record_signature(
        &self,
        version: u64,
        published_at: u64,
        sha256: &str,
        action: &str,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO signature_version (version, published_at, sha256, applied_at, action) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(version) DO UPDATE SET applied_at = excluded.applied_at, action = excluded.action",
            params![to_i64(version), to_i64(published_at), sha256, now(), action],
        )?;
        self.audit(
            "updater",
            &format!("signatures.{action}"),
            &version.to_string(),
        )
    }

    /// Signature history, newest application first: `(version, applied_at, action)`.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn signature_history(&self, limit: u32) -> Result<Vec<(u64, i64, String)>> {
        let mut st = self.conn.prepare("SELECT version, applied_at, action FROM signature_version ORDER BY applied_at DESC, version DESC LIMIT ?1")?;
        let rows = st.query_map([limit], |r| Ok((to_u64(r.get(0)?), r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---- settings ----------------------------------------------------------

    /// Read a setting (raw JSON value).
    ///
    /// # Errors
    /// SQLite errors.
    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT value_json FROM setting WHERE key = ?1",
                [key],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Write a setting (raw JSON value).
    ///
    /// # Errors
    /// SQLite errors.
    pub fn set_setting(&self, key: &str, value_json: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO setting (key, value_json, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![key, value_json, now()],
        )?;
        Ok(())
    }

    /// Remove a setting (no error if missing).
    ///
    /// # Errors
    /// SQLite errors.
    pub fn delete_setting(&self, key: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM setting WHERE key = ?1", [key])?;
        Ok(())
    }

    // ---- schedules ---------------------------------------------------------

    /// Add a schedule; returns its id.
    ///
    /// # Errors
    /// SQLite errors (including CHECK violations for invalid values).
    pub fn add_schedule(
        &self,
        kind: &str,
        cadence: &str,
        weekday: Option<u8>,
        hour: u8,
        minute: u8,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO schedule (kind, cadence, weekday, hour, minute, enabled, created_at) VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6)",
            params![kind, cadence, weekday, hour, minute, now()],
        )?;
        let id = self.conn.last_insert_rowid();
        self.audit(
            "user",
            "schedule.add",
            &format!("{id} {kind} {cadence} {hour:02}:{minute:02}"),
        )?;
        Ok(id)
    }

    /// Remove a schedule.
    ///
    /// # Errors
    /// [`StoreError::NotFound`] or SQLite errors.
    pub fn remove_schedule(&self, id: i64) -> Result<()> {
        if self
            .conn
            .execute("DELETE FROM schedule WHERE id = ?1", [id])?
            == 0
        {
            return Err(StoreError::NotFound(format!("schedule {id}")));
        }
        self.audit("user", "schedule.remove", &id.to_string())
    }

    /// All schedules.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn schedules(&self) -> Result<Vec<ScheduleRow>> {
        let mut st = self.conn.prepare(
            "SELECT id, kind, cadence, weekday, hour, minute, enabled, created_at, last_run FROM schedule ORDER BY id",
        )?;
        let rows = st.query_map([], |r| {
            Ok(ScheduleRow {
                id: r.get(0)?,
                kind: r.get(1)?,
                cadence: r.get(2)?,
                weekday: r.get(3)?,
                hour: r.get(4)?,
                minute: r.get(5)?,
                enabled: r.get::<_, i64>(6)? != 0,
                created_at: r.get(7)?,
                last_run: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Record that a schedule ran.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn mark_schedule_run(&self, id: i64, at: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE schedule SET last_run = ?2 WHERE id = ?1",
            params![id, at],
        )?;
        Ok(())
    }

    // ---- ransomware shield ---------------------------------------------------

    /// Record a captured version.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn add_version(&self, path: &str, sha256: &str, size: u64, at: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO shield_version (path, sha256, size, captured_at) VALUES (?1, ?2, ?3, ?4)",
            params![path, sha256, to_i64(size), at],
        )?;
        Ok(())
    }

    /// Newest version of `path` captured at or before `before`.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn latest_version(&self, path: &str, before: i64) -> Result<Option<VersionRow>> {
        Ok(self
            .conn
            .query_row(
                "SELECT path, sha256, size, captured_at FROM shield_version WHERE path = ?1 AND captured_at <= ?2
                 ORDER BY captured_at DESC, id DESC LIMIT 1",
                params![path, before],
                |r| Ok(VersionRow { path: r.get(0)?, sha256: r.get(1)?, size: to_u64(r.get(2)?), captured_at: r.get(3)? }),
            )
            .optional()?)
    }

    /// `(versions, distinct blobs, blob bytes, protected files)`.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn version_stats(&self) -> Result<(u64, u64, u64, u64)> {
        Ok(self.conn.query_row(
            "SELECT (SELECT COUNT(*) FROM shield_version),
                    (SELECT COUNT(DISTINCT sha256) FROM shield_version),
                    (SELECT COALESCE(SUM(size), 0) FROM (SELECT sha256, MAX(size) AS size FROM shield_version GROUP BY sha256)),
                    (SELECT COUNT(DISTINCT path) FROM shield_version)",
            [],
            |r| Ok((to_u64(r.get(0)?), to_u64(r.get(1)?), to_u64(r.get(2)?), to_u64(r.get(3)?))),
        )?)
    }

    /// Keep at most `keep` versions per path; then, while blob bytes exceed
    /// `quota`, drop the oldest non-latest versions (and finally the oldest
    /// latest ones). Returns blob hashes no longer referenced (delete them).
    ///
    /// # Errors
    /// SQLite errors.
    pub fn prune_versions(&self, keep: u32, quota: u64) -> Result<Vec<String>> {
        let distinct = |c: &Connection| -> Result<std::collections::BTreeSet<String>> {
            let mut st = c.prepare("SELECT DISTINCT sha256 FROM shield_version")?;
            let rows = st.query_map([], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        };
        let before = distinct(&self.conn)?;
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM shield_version WHERE id IN (
               SELECT id FROM (SELECT id, ROW_NUMBER() OVER (PARTITION BY path ORDER BY captured_at DESC, id DESC) AS rn
                               FROM shield_version) WHERE rn > ?1)",
            [keep],
        )?;
        loop {
            let bytes: i64 = tx.query_row(
                "SELECT COALESCE(SUM(size), 0) FROM (SELECT sha256, MAX(size) AS size FROM shield_version GROUP BY sha256)",
                [],
                |r| r.get(0),
            )?;
            if to_u64(bytes) <= quota {
                break;
            }
            // Oldest version that is not the newest of its path; else the oldest overall.
            let victim: Option<i64> = tx
                .query_row(
                    "SELECT id FROM (SELECT id, captured_at, ROW_NUMBER() OVER (PARTITION BY path ORDER BY captured_at DESC, id DESC) AS rn
                                     FROM shield_version) ORDER BY (rn = 1), captured_at ASC LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .optional()?;
            match victim {
                Some(id) => {
                    tx.execute("DELETE FROM shield_version WHERE id = ?1", [id])?;
                }
                None => break,
            }
        }
        tx.commit()?;
        let after = distinct(&self.conn)?;
        Ok(before.difference(&after).cloned().collect())
    }

    /// Whether any version still references blob `sha256`.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn blob_referenced(&self, sha256: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM shield_version WHERE sha256 = ?1)",
            [sha256],
            |r| r.get(0),
        )?)
    }

    /// Open a new incident.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn create_incident(&self, reason: &str, at: i64, affected_json: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO shield_incident (started_at, reason, status, affected_json) VALUES (?1, ?2, 'active', ?3)",
            params![at, reason, affected_json],
        )?;
        let id = self.conn.last_insert_rowid();
        self.audit("shield", "incident.open", &format!("{id} {reason}"))?;
        Ok(id)
    }

    /// The active incident, if any.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn active_incident(&self) -> Result<Option<IncidentRow>> {
        Ok(self
            .incidents_where("WHERE status = 'active' ORDER BY id DESC LIMIT 1")?
            .into_iter()
            .next())
    }

    /// Recent incidents, newest first.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn incidents(&self, limit: u32) -> Result<Vec<IncidentRow>> {
        self.incidents_where(&format!("ORDER BY id DESC LIMIT {}", limit.min(500)))
    }

    /// Incident by id.
    ///
    /// # Errors
    /// [`StoreError::NotFound`] or SQLite errors.
    pub fn incident(&self, id: i64) -> Result<IncidentRow> {
        self.incidents_where(&format!("WHERE id = {id}"))?
            .into_iter()
            .next()
            .ok_or_else(|| StoreError::NotFound(format!("incident {id}")))
    }

    fn incidents_where(&self, tail: &str) -> Result<Vec<IncidentRow>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT id, started_at, ended_at, reason, status, affected_json, renamed_json, suspects_json FROM shield_incident {tail}"
        ))?;
        let rows = st.query_map([], |r| {
            Ok(IncidentRow {
                id: r.get(0)?,
                started_at: r.get(1)?,
                ended_at: r.get(2)?,
                reason: r.get(3)?,
                status: r.get(4)?,
                affected_json: r.get(5)?,
                renamed_json: r.get(6)?,
                suspects_json: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Replace the JSON lists of an incident.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn update_incident_lists(
        &self,
        id: i64,
        affected: &str,
        renamed: &str,
        suspects: &str,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE shield_incident SET affected_json = ?2, renamed_json = ?3, suspects_json = ?4 WHERE id = ?1",
            params![id, affected, renamed, suspects],
        )?;
        Ok(())
    }

    /// Close an incident (`rolled_back` or `resolved`).
    ///
    /// # Errors
    /// SQLite errors.
    pub fn finish_incident(&self, id: i64, status: &str, at: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE shield_incident SET status = ?2, ended_at = ?3 WHERE id = ?1",
            params![id, status, at],
        )?;
        self.audit("user", &format!("incident.{status}"), &id.to_string())
    }

    // ---- verdict cache -----------------------------------------------------

    /// Cached level for `path` if size, change stamp and signature version still match.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn cache_get(
        &self,
        path: &str,
        size: u64,
        stamp: &str,
        sig_version: u64,
    ) -> Result<Option<CacheEntry>> {
        let row = self
            .conn
            .query_row(
                "SELECT sha256, level FROM verdict_cache WHERE path = ?1 AND size = ?2 AND stamp = ?3 AND sig_version = ?4",
                params![path, to_i64(size), stamp, to_i64(sig_version)],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        Ok(row.and_then(|(sha256, level)| {
            ThreatLevel::from_key(&level).map(|level| CacheEntry {
                path: path.to_owned(),
                size,
                stamp: stamp.to_owned(),
                sig_version,
                sha256,
                level,
            })
        }))
    }

    /// Store many cache entries in one transaction. Only non-threat levels
    /// should be cached (threats are always re-evaluated).
    ///
    /// # Errors
    /// SQLite errors.
    pub fn cache_put_many(&self, entries: &[CacheEntry]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut st = tx.prepare_cached(
                "INSERT INTO verdict_cache (path, size, stamp, sig_version, sha256, level) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(path) DO UPDATE SET size = excluded.size, stamp = excluded.stamp,
                   sig_version = excluded.sig_version, sha256 = excluded.sha256, level = excluded.level",
            )?;
            for e in entries {
                st.execute(params![
                    e.path,
                    to_i64(e.size),
                    e.stamp,
                    to_i64(e.sig_version),
                    e.sha256,
                    e.level.key()
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Drop every cache entry (e.g. after rollback or exclusion changes).
    ///
    /// # Errors
    /// SQLite errors.
    pub fn cache_clear(&self) -> Result<usize> {
        Ok(self.conn.execute("DELETE FROM verdict_cache", [])?)
    }
}

/// Whether an error means the file is damaged (as opposed to busy, locked,
/// read-only or out of space, which must never cause data to be discarded).
fn is_corruption(e: &rusqlite::Error) -> bool {
    matches!(
        e.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
    )
}

/// Minimal JSON string escaping for the targets column.
fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Convert a layer to its database key (re-export convenience).
pub fn layer_key(l: DetectionLayer) -> String {
    l.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_counts_add_up() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(d.path().join("t.db")).unwrap();
        s.add_tracker_counts("2026-12-01", &[("Google".into(), 3), ("Meta".into(), 1)])
            .unwrap();
        s.add_tracker_counts("2026-12-01", &[("Google".into(), 2)])
            .unwrap();
        s.add_tracker_counts("2026-12-02", &[("Google".into(), u64::MAX)])
            .unwrap();
        s.add_tracker_counts("2001-01-01", &[("Old".into(), 1)])
            .unwrap();
        let rows = s.tracker_counts("2026-01-01").unwrap();
        assert_eq!(rows[0], ("2026-12-01".into(), "Google".into(), 5));
        assert_eq!(rows[1], ("2026-12-01".into(), "Meta".into(), 1));
        assert_eq!(rows[2].2, 1_000_000, "capped");
        assert!(s
            .tracker_counts("2000-01-01")
            .unwrap()
            .iter()
            .all(|r| r.0 != "2001-01-01"));
    }

    #[test]
    fn migrates_to_latest() {
        let s = Store::open_in_memory().unwrap();
        assert_eq!(s.schema_version().unwrap(), MIGRATIONS.len());
        web_events_roundtrip(&s);
    }

    #[test]
    fn exclusions_crud_and_audit() {
        let s = Store::open_in_memory().unwrap();
        let a = s
            .add_exclusion(ExclusionKind::Path, "/home/u/dev", "user")
            .unwrap();
        let b = s
            .add_exclusion(ExclusionKind::Path, "/home/u/dev", "user")
            .unwrap();
        assert_eq!(a, b, "idempotent");
        s.add_exclusion(ExclusionKind::Hash, &"a".repeat(64), "user")
            .unwrap();
        assert_eq!(s.exclusions().unwrap().len(), 2);
        s.remove_exclusion(a, "user").unwrap();
        assert!(matches!(
            s.remove_exclusion(a, "user"),
            Err(StoreError::NotFound(_))
        ));
        assert_eq!(s.exclusions().unwrap().len(), 1);
        assert!(s
            .audit_tail(10)
            .unwrap()
            .iter()
            .any(|(_, _, act, _)| act == "exclusion.remove"));
    }

    #[test]
    fn scan_lifecycle_and_threats() {
        let s = Store::open_in_memory().unwrap();
        let id = s
            .begin_scan(ScanKind::Custom, &["C:\\Users\\a \"b\"".into()], Some(3))
            .unwrap();
        let ev = ThreatEvent {
            id: 0,
            scan_id: Some(id),
            ts: now(),
            path: "/tmp/eicar.com".into(),
            inner_path: None,
            sha256: "00".repeat(32),
            detection_name: "EICAR-Test-File".into(),
            layer: "signature".into(),
            level: "malicious".into(),
            confidence: 100,
            action: ThreatAction::Quarantined.key().into(),
        };
        s.record_threat(&ev).unwrap();
        let stats = ScanStats {
            files_scanned: 10,
            bytes_scanned: 1000,
            files_skipped: 1,
            threats_found: 1,
        };
        s.finish_scan(id, stats, "completed").unwrap();
        let scans = s.scans(5).unwrap();
        assert_eq!(scans[0].stats, stats);
        assert_eq!(scans[0].sig_version, Some(3));
        assert_eq!(
            s.threats(0, 10).unwrap()[0].detection_name,
            "EICAR-Test-File"
        );
    }

    #[test]
    fn retention_removes_old_rows() {
        let s = Store::open_in_memory().unwrap();
        let old = ThreatEvent {
            id: 0,
            scan_id: None,
            ts: 1000,
            path: "p".into(),
            inner_path: None,
            sha256: "x".into(),
            detection_name: "d".into(),
            layer: "signature".into(),
            level: "malicious".into(),
            confidence: 1,
            action: "reported".into(),
        };
        s.record_threat(&old).unwrap();
        s.record_threat(&ThreatEvent { ts: now(), ..old }).unwrap();
        assert!(s.apply_retention(now()).unwrap() >= 1);
        assert_eq!(s.threats(0, 10).unwrap().len(), 1);
    }

    #[test]
    fn quarantine_rows_and_prefix_lookup() {
        let s = Store::open_in_memory().unwrap();
        let mut q = QuarantineRow {
            id: "abcdef0123456789".into(),
            original_path: "/x".into(),
            sha256: "s".into(),
            size: 5,
            detection_name: "d".into(),
            layer: "signature".into(),
            level: "malicious".into(),
            quarantined_at: now(),
            key_id: "k".into(),
            state: "quarantined".into(),
        };
        s.insert_quarantine(&q).unwrap();
        q.id = "abcdef9999999999".into();
        s.insert_quarantine(&q).unwrap();
        assert_eq!(
            s.quarantine_item("abcdef0123456789").unwrap().id,
            "abcdef0123456789"
        );
        assert!(s.quarantine_item("abcdef").is_err(), "ambiguous");
        assert_eq!(s.quarantine_item("abcdef01").unwrap().size, 5);
        assert!(s.quarantine_item("abc").is_err(), "prefix too short");
        s.set_quarantine_state("abcdef9999999999", QuarantineState::Restored, "user")
            .unwrap();
        assert_eq!(s.quarantine_list(false).unwrap().len(), 1);
        assert_eq!(s.quarantine_list(true).unwrap().len(), 2);
    }

    #[test]
    fn verdict_cache_invalidation() {
        let s = Store::open_in_memory().unwrap();
        let e = CacheEntry {
            path: "/a".into(),
            size: 1,
            stamp: "2".into(),
            sig_version: 3,
            sha256: "h".into(),
            level: ThreatLevel::Unknown,
        };
        s.cache_put_many(std::slice::from_ref(&e)).unwrap();
        assert_eq!(s.cache_get("/a", 1, "2", 3).unwrap(), Some(e.clone()));
        assert_eq!(
            s.cache_get("/a", 1, "2", 4).unwrap(),
            None,
            "new signatures"
        );
        assert_eq!(s.cache_get("/a", 1, "9", 3).unwrap(), None, "modified");
        s.cache_put_many(&[CacheEntry {
            stamp: "9".into(),
            ..e
        }])
        .unwrap();
        assert!(s.cache_get("/a", 1, "9", 3).unwrap().is_some());
        assert_eq!(s.cache_clear().unwrap(), 1);
    }

    #[test]
    fn signature_history_and_file_db_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("ss.db");
        {
            let s = Store::open(&p).unwrap();
            s.record_signature(1, 10, "aa", "install").unwrap();
            s.record_signature(2, 20, "bb", "install").unwrap();
            assert_eq!(s.signature_history(5).unwrap().len(), 2);
        }
        // Corrupt the file: recovery moves it aside and starts fresh.
        std::fs::write(
            &p,
            b"this is not a sqlite database at all, just garbage bytes......",
        )
        .unwrap();
        let s = Store::open(&p).unwrap();
        assert_eq!(s.schema_version().unwrap(), MIGRATIONS.len());
        assert!(s
            .audit_tail(5)
            .unwrap()
            .iter()
            .any(|(_, _, a, _)| a == "recovered"));
        assert!(std::fs::read_dir(dir.path()).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("corrupt")));
    }

    #[test]
    fn locked_database_is_not_discarded() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("ss.db");
        Store::open(&p)
            .unwrap()
            .add_exclusion(ExclusionKind::Path, "/keep", "user")
            .unwrap();
        let locker = Connection::open(&p).unwrap();
        locker
            .execute_batch("PRAGMA locking_mode=EXCLUSIVE; BEGIN EXCLUSIVE; SELECT 1;")
            .unwrap();
        // Opening while another process holds an exclusive lock must fail, not "recover".
        let conn = Connection::open(&p).unwrap();
        conn.busy_timeout(std::time::Duration::from_millis(50))
            .unwrap();
        drop(conn);
        let res = Store::open_inner(&p);
        assert!(res.is_err());
        assert!(!is_corruption(match &res {
            Err(StoreError::Sql(e)) => e,
            _ => panic!("expected sql error"),
        }));
        drop(locker);
        let s = Store::open(&p).unwrap();
        assert_eq!(s.exclusions().unwrap().len(), 1, "data survived");
        assert!(!std::fs::read_dir(dir.path()).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("corrupt")));
    }

    #[test]
    fn quarantine_lookup_rejects_wildcards() {
        let s = Store::open_in_memory().unwrap();
        let q = QuarantineRow {
            id: "abcdef0123456789".into(),
            original_path: "/x".into(),
            sha256: "s".into(),
            size: 5,
            detection_name: "d".into(),
            layer: "signature".into(),
            level: "malicious".into(),
            quarantined_at: now(),
            key_id: "k".into(),
            state: "quarantined".into(),
        };
        s.insert_quarantine(&q).unwrap();
        for bad in ["______", "%%%%%%", "abcdef%", "ABCDEF", "../../x"] {
            assert!(s.quarantine_item(bad).is_err(), "{bad} matched");
        }
        assert!(s.quarantine_item("abcdef").is_ok());
    }

    #[test]
    fn settings_and_schedules() {
        let s = Store::open_in_memory().unwrap();
        assert_eq!(s.get_setting("update.source").unwrap(), None);
        s.set_setting("update.source", "\"file:///srv\"").unwrap();
        s.set_setting("update.source", "\"https://x\"").unwrap();
        assert_eq!(
            s.get_setting("update.source").unwrap().as_deref(),
            Some("\"https://x\"")
        );
        let id = s.add_schedule("quick", "weekly", Some(2), 9, 30).unwrap();
        assert!(
            s.add_schedule("quick", "hourly", None, 9, 30).is_err(),
            "CHECK constraint"
        );
        assert!(
            s.add_schedule("full", "daily", None, 24, 0).is_err(),
            "hour range"
        );
        s.mark_schedule_run(id, 123).unwrap();
        let rows = s.schedules().unwrap();
        assert_eq!(
            (rows[0].weekday, rows[0].hour, rows[0].last_run),
            (Some(2), 9, Some(123))
        );
        s.remove_schedule(id).unwrap();
        assert!(s.remove_schedule(id).is_err());
    }

    #[test]
    fn shield_versions_prune_and_incidents() {
        let s = Store::open_in_memory().unwrap();
        for (i, sha) in ["a", "b", "c", "d"].iter().enumerate() {
            s.add_version("/doc.txt", sha, 100, 10 + i64::try_from(i).unwrap())
                .unwrap();
        }
        s.add_version("/other.txt", "z", 50, 5).unwrap();
        assert_eq!(
            s.latest_version("/doc.txt", 11).unwrap().unwrap().sha256,
            "b"
        );
        let gone = s.prune_versions(3, u64::MAX).unwrap();
        assert_eq!(gone, vec!["a".to_owned()], "keep 3 per path");
        // Quota: 3x100 + 50 = 350 bytes > 260 -> the oldest non-latest version goes.
        let gone = s.prune_versions(3, 260).unwrap();
        assert_eq!(gone, vec!["b".to_owned()]);
        assert!(s.blob_referenced("d").unwrap() && s.blob_referenced("z").unwrap());
        let (versions, blobs, bytes, files) = s.version_stats().unwrap();
        assert_eq!((versions, blobs, bytes, files), (3, 3, 250, 2));

        let id = s
            .create_incident("canary modified", 100, "[\"/doc.txt\"]")
            .unwrap();
        assert_eq!(s.active_incident().unwrap().unwrap().id, id);
        s.update_incident_lists(id, "[\"/doc.txt\",\"/b\"]", "[]", "[]")
            .unwrap();
        s.finish_incident(id, "rolled_back", 200).unwrap();
        assert!(s.active_incident().unwrap().is_none());
        assert_eq!(s.incident(id).unwrap().status, "rolled_back");
        assert_eq!(s.incidents(5).unwrap().len(), 1);
    }

    #[test]
    fn blocked_action_is_accepted() {
        let s = Store::open_in_memory().unwrap();
        let ev = ThreatEvent {
            id: 0,
            scan_id: None,
            ts: 1,
            path: "p".into(),
            inner_path: None,
            sha256: String::new(),
            detection_name: "Behavior.X".into(),
            layer: "behavior".into(),
            level: "malicious".into(),
            confidence: 100,
            action: ThreatAction::Blocked.key().into(),
        };
        s.record_threat(&ev).unwrap();
    }

    #[test]
    fn json_escaping() {
        assert_eq!(json_string("a\"b\\c\n"), "\"a\\\"b\\\\c\\u000a\"");
    }

    fn web_events_roundtrip(s: &Store) {
        let e = WebEventRow {
            ts: 1000,
            source: "dns".into(),
            host: "x".repeat(300),
            url: None,
            category: Some("malware".into()),
            action: "block".into(),
            reason: "r".into(),
            ..WebEventRow::default()
        };
        s.add_web_event(&e).unwrap();
        s.add_web_event(&WebEventRow {
            ts: 2000,
            action: "warn".into(),
            ..e.clone()
        })
        .unwrap();
        let rows = s.web_events(10).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].ts, rows[1].host.len()), (2000, 253));
        assert_eq!(s.web_blocked_since(0).unwrap(), 1);
        assert_eq!(s.web_blocked_since(1500).unwrap(), 0);
        assert_eq!(s.apply_retention(1000 + 31 * 86_400).unwrap(), 2);
        assert_eq!(s.web_events(10).unwrap(), Vec::new());
        // Row cap: flooding cannot grow the table past MAX_WEB_EVENTS (+ one batch).
        let n = usize::try_from(MAX_WEB_EVENTS).unwrap() + 300;
        let tx = s.conn.unchecked_transaction().unwrap();
        for i in 0..n {
            s.add_web_event(&WebEventRow {
                ts: 5000 + i64::try_from(i).unwrap(),
                ..e.clone()
            })
            .unwrap();
        }
        tx.commit().unwrap();
        let count: i64 = s
            .conn
            .query_row("SELECT COUNT(*) FROM web_event", [], |r| r.get(0))
            .unwrap();
        assert!(count <= MAX_WEB_EVENTS + 64, "{count}");
        assert_eq!(
            s.web_events(1).unwrap()[0].ts,
            5000 + i64::try_from(n - 1).unwrap()
        );
    }
}
