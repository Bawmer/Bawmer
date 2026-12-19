//! # ss-agent — scan orchestration and signature lifecycle
//!
//! One [`Agent`] owns the local database, the quarantine vault, the signature
//! store and the compiled engine. `ssctl` uses it directly in Phase 1; the
//! Windows service (`ssd`, Phase 2) hosts the same type and exposes it over
//! authenticated IPC.
//!
//! Scan flow per file (layer order from `ss_core::verdict::DetectionLayer`):
//!
//! ```text
//! walk ─▶ path exclusion ─▶ verdict cache (size+mtime+sig version) ─▶ engine
//!      ─▶ hash exclusion ─▶ action (auto-quarantine Malicious, report others)
//!      ─▶ threat_event + cache insert (non-threats only)
//! ```
//!
//! Files are processed in batches: cache lookups and database writes happen
//! on the calling thread, engine work runs on a rayon pool (one YARA scanner
//! per worker split).

pub mod schedule;
pub mod targets;

use ed25519_dalek::VerifyingKey;
use rayon::prelude::*;
use ss_core::verdict::{ThreatLevel, Verdict};
use ss_engine::{Engine, Limits, ScanOutcome, SkipReason};
use ss_quarantine::{QuarantineRequest, Vault};
use ss_sigdb::{SigDbError, SigStore};
use ss_store::{
    now, CacheEntry, ExclusionKind, QuarantineRow, QuarantineState, ScanKind, ScanStats, Store,
    ThreatAction, ThreatEvent,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Default data directory: `%ProgramData%\SecureShield` on Windows,
/// `$XDG_DATA_HOME/secureshield` (or `~/.local/share/secureshield`) elsewhere.
pub fn default_data_dir() -> PathBuf {
    ss_platform::default_data_dir()
}

/// Signatures older than this are reported as stale (7 days).
pub const STALE_SIGNATURES_SECS: u64 = 7 * 86_400;

/// Update bookkeeping persisted in the settings table.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateStatus {
    /// Configured source (`update.source`).
    pub source: Option<String>,
    /// Last attempt (Unix seconds).
    pub last_check: Option<i64>,
    /// Last successful check (Unix seconds).
    pub last_success: Option<i64>,
    /// Error of the last attempt, if it failed.
    pub last_error: Option<String>,
    /// Highest manifest version accepted (replay protection).
    pub manifest_version: Option<u64>,
}

pub use ss_sigdb::PINNED_RELEASE_KEYS;

const BATCH: usize = 256;

/// Agent errors.
#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    /// Database.
    #[error(transparent)]
    Store(#[from] ss_store::StoreError),
    /// Signatures.
    #[error(transparent)]
    SigDb(#[from] SigDbError),
    /// Engine.
    #[error(transparent)]
    Engine(#[from] ss_engine::EngineError),
    /// Quarantine.
    #[error(transparent)]
    Quarantine(#[from] ss_quarantine::QuarantineError),
    /// I/O.
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    /// Insecure permissions on a security-relevant file.
    #[error("refusing insecure configuration: {0}")]
    Insecure(String),
    /// Signature update.
    #[error(transparent)]
    Update(#[from] ss_update::UpdateError),
    /// Thread pool.
    #[error("thread pool: {0}")]
    Pool(String),
}

/// Result alias.
pub type Result<T> = std::result::Result<T, AgentError>;

/// What to do with detections.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionPolicy {
    /// Quarantine `Malicious` automatically, report the rest (default).
    Auto,
    /// Report only; never touch files.
    ReportOnly,
}

/// Options for one scan.
#[derive(Debug, Clone)]
pub struct ScanOptions {
    /// Kind recorded in history.
    pub kind: ScanKind,
    /// Detection handling.
    pub policy: ActionPolicy,
    /// Use the verdict cache.
    pub use_cache: bool,
    /// Worker threads (`None` = all cores).
    pub threads: Option<usize>,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            kind: ScanKind::Custom,
            policy: ActionPolicy::Auto,
            use_cache: CACHE_TRUSTED_BY_DEFAULT,
            threads: None,
        }
    }
}

/// Live progress for UIs.
#[derive(Debug, Clone)]
pub struct Progress<'a> {
    /// File just finished.
    pub current: &'a Path,
    /// Counters so far.
    pub stats: ScanStats,
}

/// One detection in a report.
#[derive(Debug, Clone)]
pub struct ThreatRecord {
    /// File path.
    pub path: PathBuf,
    /// Path inside an archive.
    pub inner_path: Option<String>,
    /// Hex SHA-256 of the file.
    pub sha256: String,
    /// Verdict.
    pub verdict: Verdict,
    /// Action taken.
    pub action: ThreatAction,
    /// Quarantine id if quarantined.
    pub quarantine_id: Option<String>,
    /// Why remediation failed, if it did.
    pub error: Option<String>,
}

/// Result of a scan.
#[derive(Debug, Clone)]
pub struct ScanReport {
    /// History id.
    pub scan_id: i64,
    /// Counters.
    pub stats: ScanStats,
    /// Files answered from the verdict cache.
    pub cache_hits: u64,
    /// Detections.
    pub threats: Vec<ThreatRecord>,
    /// First 100 files that could not be read.
    pub errors: Vec<(PathBuf, String)>,
    /// Partial-scan notes (too large, archive limits, timeouts).
    pub partial: u64,
    /// Wall time.
    pub duration: Duration,
    /// Whether the scan was cancelled.
    pub cancelled: bool,
    /// Signature version used.
    pub sig_version: u64,
}

/// Paths of everything the agent keeps on disk.
#[derive(Debug, Clone)]
pub struct Layout {
    /// Root data directory.
    pub data_dir: PathBuf,
}

impl Layout {
    /// Database file.
    pub fn db(&self) -> PathBuf {
        self.data_dir.join("secureshield.db")
    }
    /// Signature store directory.
    pub fn sigdb(&self) -> PathBuf {
        self.data_dir.join("signatures")
    }
    /// Quarantine vault directory.
    pub fn vault(&self) -> PathBuf {
        self.data_dir.join("quarantine")
    }
    /// Development trust store.
    pub fn trusted_keys(&self) -> PathBuf {
        self.data_dir.join("trusted_keys.txt")
    }
}

/// Cloud hash reputation (the service implements it over `ss-account`;
/// master spec §3.1 layer 5). Called only for files the local layers did
/// not flag, in batches of at most [`CLOUD_BATCH`] hashes.
pub trait CloudLookup: Send + Sync {
    /// Known hashes among `hashes` (hex SHA-256): `(sha256, level, name)`.
    /// Offline, timeouts and errors return an empty list (fail open: the
    /// local verdict stands).
    fn lookup(&self, hashes: &[String]) -> Vec<(String, ThreatLevel, String)>;
}

/// Most hashes per cloud request.
pub const CLOUD_BATCH: usize = 500;

/// The agent.
pub struct Agent {
    layout: Layout,
    store: Store,
    sigs: SigStore,
    vault: Vault,
    engine: Option<Engine>,
    limits: Limits,
    cloud: Option<std::sync::Arc<dyn CloudLookup>>,
}

/// Raise the verdicts of `outs` with cloud results (suspicious or worse only).
fn apply_cloud(cloud: &dyn CloudLookup, outs: &mut [&mut ScanOutcome]) {
    let want: Vec<String> = outs
        .iter()
        .filter(|o| !o.is_threat())
        .map(|o| o.sha256_hex())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    if want.is_empty() {
        return;
    }
    let mut hits = std::collections::HashMap::new();
    for chunk in want.chunks(CLOUD_BATCH) {
        for (sha, level, name) in cloud.lookup(chunk) {
            if level >= ThreatLevel::Suspicious {
                hits.insert(sha.to_ascii_lowercase(), (level, name));
            }
        }
    }
    for o in outs.iter_mut() {
        if let Some((level, name)) = hits.get(&o.sha256_hex()) {
            let v = Verdict::new(
                *level,
                ss_core::verdict::DetectionLayer::CloudReputation,
                Some(name),
                95,
            );
            o.findings.push(ss_engine::Finding {
                verdict: v.clone(),
                inner_path: None,
                details: vec!["cloud reputation".into()],
            });
            o.verdict = o.verdict.clone().combine(v);
        }
    }
}

impl std::fmt::Debug for Agent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Agent")
            .field("layout", &self.layout)
            .field("engine", &self.engine)
            .finish_non_exhaustive()
    }
}

#[cfg_attr(not(feature = "dev-trust-store"), allow(unused_mut, unused_variables))]
fn trusted_keys(layout: &Layout) -> Result<Vec<VerifyingKey>> {
    let mut keys: Vec<VerifyingKey> = PINNED_RELEASE_KEYS
        .iter()
        .map(|k| ss_sigdb::parse_public_key(k))
        .collect::<std::result::Result<_, _>>()?;
    // CI-only compile-time hook: the Windows installer smoke test signs a bundle
    // with an ephemeral key and builds ssctl with this variable set. Release
    // packaging (installer/windows/build.sh) refuses to run when it is set.
    if let Some(k) = option_env!("SS_TEST_PINNED_KEY") {
        keys.push(ss_sigdb::parse_public_key(k)?);
    }
    // The development trust store lets anyone who can write it make the agent
    // accept their signatures (and thus quarantine arbitrary files). It is a
    // cargo feature so release packaging can compile it out, and on Unix it is
    // refused unless the file and its directory are not writable by others
    // (audit 2026-12-01).
    #[cfg(feature = "dev-trust-store")]
    if layout.trusted_keys().exists() {
        check_not_writable_by_others(&layout.data_dir)?;
        check_not_writable_by_others(&layout.trusted_keys())?;
        keys.extend(ss_sigdb::load_trusted_keys(&layout.trusted_keys())?);
    }
    Ok(keys)
}

/// Unix "StrictModes": refuse security-relevant files that group/other can
/// modify, or that belong to a different owner than the data directory.
#[cfg(all(unix, feature = "dev-trust-store"))]
fn check_not_writable_by_others(p: &Path) -> Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let meta = std::fs::metadata(p)?;
    if meta.permissions().mode() & 0o022 != 0 {
        return Err(AgentError::Insecure(format!(
            "{} is writable by group/other; fix with chmod go-w",
            p.display()
        )));
    }
    if let Some(parent) = p.parent().filter(|d| d.is_dir()) {
        let owner = std::fs::metadata(parent)?.uid();
        if meta.uid() != owner && meta.uid() != 0 {
            return Err(AgentError::Insecure(format!(
                "{} is owned by uid {} but its directory by uid {owner}",
                p.display(),
                meta.uid()
            )));
        }
    }
    Ok(())
}

/// Windows: ACLs are enforced by the Phase 2 service (SYSTEM/Administrators-only
/// DACL on the data directory); nothing portable to check from std here.
#[cfg(all(not(unix), feature = "dev-trust-store"))]
#[allow(clippy::unnecessary_wraps)]
fn check_not_writable_by_others(_p: &Path) -> Result<()> {
    Ok(())
}

/// Whether the verdict cache is enabled by default.
///
/// The cache key is a change stamp from `ss_platform::stamp` (Unix: ctime +
/// device + inode; Windows: file ID + USN), which an unprivileged user cannot
/// forge (audit A-01). Files without a trustworthy stamp (e.g. volumes without
/// a change journal) are never cached, so the cache is safe to enable everywhere.
pub const CACHE_TRUSTED_BY_DEFAULT: bool = true;

/// Roots where files are never quarantined automatically: a bad or malicious
/// signature must not be able to delete operating-system files. Detections
/// there are reported for the user to review (audit 2026-12-01, risk R-04).
pub fn protected_roots() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        let win = std::env::var_os("SystemRoot")
            .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        vec![normalize(&win)]
    }
    #[cfg(not(windows))]
    {
        [
            "/bin",
            "/sbin",
            "/lib",
            "/lib32",
            "/lib64",
            "/usr/bin",
            "/usr/sbin",
            "/usr/lib",
            "/usr/libexec",
            "/boot",
            "/etc",
        ]
        .iter()
        .map(PathBuf::from)
        .collect()
    }
}

/// Scan `path` through a verified handle (audit P2-1): links, junctions and
/// redirected parents are refused instead of followed.
fn scan_secure(sc: &mut ss_engine::EngineScanner<'_>, path: &Path) -> std::io::Result<ScanOutcome> {
    let location = ss_platform::securefile::canonical_location(path)?;
    let mut f =
        ss_platform::securefile::SecureFile::open(&location, ss_platform::securefile::Access::Read)
            .map_err(|e| match e {
                ss_platform::PlatformError::Io(io) => io,
                other => std::io::Error::other(other.to_string()),
            })?;
    sc.scan_open(&path.to_string_lossy(), f.file())
}

/// Normalise a path for exclusion matching and the cache key.
pub fn normalize(p: &Path) -> PathBuf {
    let abs = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    #[cfg(windows)]
    {
        // Strip the \\?\ verbatim prefix and compare case-insensitively.
        let s = abs.to_string_lossy();
        let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
        PathBuf::from(s.to_lowercase())
    }
    #[cfg(not(windows))]
    {
        abs
    }
}

struct Exclusions {
    paths: Vec<PathBuf>,
    hashes: HashSet<String>,
}

impl Exclusions {
    fn excludes_path(&self, p: &Path) -> bool {
        self.paths.iter().any(|e| p.starts_with(e))
    }
}

struct Job {
    path: PathBuf,
    key: String,
    size: u64,
    stamp: Option<String>,
}

impl Agent {
    /// Open the agent in `data_dir` (created if missing).
    ///
    /// # Errors
    /// Store, vault or trust-store errors. A missing or invalid signature
    /// bundle is *not* an error here; [`Agent::scan`] reports it.
    pub fn open(data_dir: impl Into<PathBuf>, limits: Limits) -> Result<Self> {
        let layout = Layout {
            data_dir: data_dir.into(),
        };
        std::fs::create_dir_all(&layout.data_dir)?;
        let store = Store::open(layout.db())?;
        // Enforce the retention periods from docs/data-model.md on every start.
        store.apply_retention(now())?;
        let sigs = SigStore::open(layout.sigdb(), trusted_keys(&layout)?)?;
        let vault = Vault::open(layout.vault())?;
        let engine = match sigs.load_current() {
            Ok(b) => Some(Engine::from_bundle(&b, limits)?),
            Err(SigDbError::NotInstalled) => None,
            Err(e) => {
                store.audit("agent", "signatures.load_failed", &e.to_string())?;
                None
            }
        };
        Ok(Self {
            layout,
            store,
            sigs,
            vault,
            engine,
            limits,
            cloud: None,
        })
    }

    /// Enable (or with `None` disable) the cloud reputation layer.
    pub fn set_cloud(&mut self, cloud: Option<std::sync::Arc<dyn CloudLookup>>) {
        self.cloud = cloud;
    }

    /// On-disk layout.
    pub fn layout(&self) -> &Layout {
        &self.layout
    }
    /// Database access (history, exclusions, quarantine rows).
    pub fn store(&self) -> &Store {
        &self.store
    }
    /// The loaded engine, if a valid bundle is installed.
    pub fn engine(&self) -> Option<&Engine> {
        self.engine.as_ref()
    }

    // ---- signatures --------------------------------------------------------

    /// Verify, validate and activate a signature bundle.
    ///
    /// # Errors
    /// Verification, monotonicity or validation failures (nothing changes).
    pub fn install_signatures(&mut self, bytes: &[u8]) -> Result<u64> {
        let b = self.sigs.install(bytes, Engine::validate)?;
        self.engine = Some(Engine::from_bundle(&b, self.limits)?);
        self.store
            .record_signature(b.version, b.published_at, &b.sha256, "install")?;
        Ok(b.version)
    }

    /// Roll back to the previous bundle.
    ///
    /// # Errors
    /// No previous bundle, or it fails verification/validation.
    pub fn rollback_signatures(&mut self) -> Result<u64> {
        let b = self.sigs.rollback(Engine::validate)?;
        self.engine = Some(Engine::from_bundle(&b, self.limits)?);
        self.store
            .record_signature(b.version, b.published_at, &b.sha256, "rollback")?;
        // Cache keys include the version, but an older version may have cached
        // verdicts from before; clear to be safe.
        self.store.cache_clear()?;
        Ok(b.version)
    }

    // ---- scanning ----------------------------------------------------------

    fn load_exclusions(&self) -> Result<Exclusions> {
        let mut paths = vec![normalize(&self.layout.data_dir)];
        let mut hashes = HashSet::new();
        for e in self.store.exclusions()? {
            match e.kind {
                ExclusionKind::Path => paths.push(normalize(Path::new(&e.value))),
                ExclusionKind::Hash => {
                    hashes.insert(e.value.to_ascii_lowercase());
                }
                ExclusionKind::Process | ExclusionKind::Publisher => {}
            }
        }
        Ok(Exclusions { paths, hashes })
    }

    /// Scan `targets` (files or directories).
    ///
    /// # Errors
    /// [`SigDbError::NotInstalled`] when no signatures are installed (the spec
    /// requires a signature update before the first scan); database errors.
    pub fn scan(
        &mut self,
        targets: &[PathBuf],
        opts: &ScanOptions,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(Progress<'_>),
    ) -> Result<ScanReport> {
        let Some(engine) = self.engine.as_ref() else {
            return Err(SigDbError::NotInstalled.into());
        };
        let start = Instant::now();
        let sig_version = engine.sig_version();
        let excl = self.load_exclusions()?;
        let names: Vec<String> = targets
            .iter()
            .map(|t| t.to_string_lossy().into_owned())
            .collect();
        let scan_id = self
            .store
            .begin_scan(opts.kind, &names, Some(sig_version))?;

        let mut pool_builder = rayon::ThreadPoolBuilder::new();
        if let Some(n) = opts.threads {
            pool_builder = pool_builder.num_threads(n);
        }
        let pool = pool_builder
            .build()
            .map_err(|e| AgentError::Pool(e.to_string()))?;

        let mut report = ScanReport {
            scan_id,
            stats: ScanStats::default(),
            cache_hits: 0,
            threats: Vec::new(),
            errors: Vec::new(),
            partial: 0,
            duration: Duration::ZERO,
            cancelled: false,
            sig_version,
        };
        let mut batch: Vec<Job> = Vec::with_capacity(BATCH);

        'outer: for target in targets {
            let walker = walkdir::WalkDir::new(target)
                .follow_links(false)
                .into_iter()
                .filter_entry(|e| {
                    !excl.excludes_path(&normalize(e.path())) && !targets::is_pseudo_fs(e.path())
                });
            for entry in walker {
                if cancel.load(Ordering::Relaxed) {
                    report.cancelled = true;
                    break 'outer;
                }
                let entry = match entry {
                    Ok(e) => e,
                    Err(e) => {
                        report.stats.files_skipped += 1;
                        if report.errors.len() < 100 {
                            let p = e.path().map(Path::to_path_buf).unwrap_or_default();
                            report.errors.push((p, e.to_string()));
                        }
                        continue;
                    }
                };
                if !entry.file_type().is_file() {
                    continue;
                }
                let Ok(meta) = entry.metadata() else {
                    report.stats.files_skipped += 1;
                    continue;
                };
                let key = normalize(entry.path()).to_string_lossy().into_owned();
                let stamp = if opts.use_cache {
                    ss_platform::stamp::path_stamp(entry.path(), &meta)
                } else {
                    None
                };
                batch.push(Job {
                    path: entry.into_path(),
                    key,
                    size: meta.len(),
                    stamp,
                });
                if batch.len() >= BATCH {
                    self.run_batch(&pool, &mut batch, opts, &excl, &mut report, progress)?;
                }
            }
        }
        if !batch.is_empty() && !report.cancelled {
            self.run_batch(&pool, &mut batch, opts, &excl, &mut report, progress)?;
        }

        report.stats.threats_found = report.threats.len() as u64;
        report.duration = start.elapsed();
        let status = if report.cancelled {
            "cancelled"
        } else {
            "completed"
        };
        self.store.finish_scan(scan_id, report.stats, status)?;
        Ok(report)
    }

    fn run_batch(
        &self,
        pool: &rayon::ThreadPool,
        batch: &mut Vec<Job>,
        opts: &ScanOptions,
        excl: &Exclusions,
        report: &mut ScanReport,
        progress: &mut dyn FnMut(Progress<'_>),
    ) -> Result<()> {
        let engine = self.engine.as_ref().ok_or(SigDbError::NotInstalled)?;
        let sig_version = engine.sig_version();

        // Layer 1: verdict cache (main thread, indexed lookups).
        let mut todo = Vec::with_capacity(batch.len());
        for job in batch.drain(..) {
            if let (true, Some(stamp)) = (opts.use_cache, job.stamp.as_deref()) {
                if let Some(hit) = self
                    .store
                    .cache_get(&job.key, job.size, stamp, sig_version)?
                {
                    if !excl.hashes.contains(&hit.sha256) && hit.level < ThreatLevel::Pup {
                        report.cache_hits += 1;
                        report.stats.files_scanned += 1;
                        progress(Progress {
                            current: &job.path,
                            stats: report.stats,
                        });
                        continue;
                    }
                }
            }
            todo.push(job);
        }

        // Layers 2–4: engine, in parallel.
        let mut results: Vec<(Job, std::io::Result<ScanOutcome>)> = pool.install(|| {
            todo.into_par_iter()
                .map_init(
                    || engine.scanner(),
                    |sc, job| {
                        let r = scan_secure(sc, &job.path);
                        (job, r)
                    },
                )
                .collect()
        });

        // Layer 5: cloud reputation for what the local layers let through.
        if let Some(cloud) = self.cloud.as_deref() {
            let mut pending: Vec<&mut ScanOutcome> = results
                .iter_mut()
                .filter_map(|(_, r)| r.as_mut().ok())
                .collect();
            apply_cloud(cloud, &mut pending);
        }

        let mut cache_rows = Vec::new();
        for (job, res) in results {
            let out = match res {
                Ok(o) => o,
                Err(e) => {
                    report.stats.files_skipped += 1;
                    if report.errors.len() < 100 {
                        report.errors.push((job.path.clone(), e.to_string()));
                    }
                    continue;
                }
            };
            report.stats.files_scanned += 1;
            report.stats.bytes_scanned += out.size;
            if !out.skipped.is_empty() {
                report.partial += 1;
            }
            let sha = out.sha256_hex();
            let excluded_hash = excl.hashes.contains(&sha);
            if out.is_threat() && !excluded_hash {
                let record =
                    self.handle_threat(&job.path, &out, opts.policy, Some(report.scan_id))?;
                report.threats.push(record);
            } else if let (false, Some(stamp)) = (
                out.skipped.contains(&SkipReason::Timeout),
                job.stamp.clone(),
            ) {
                let level = if excluded_hash {
                    ThreatLevel::Clean
                } else {
                    out.verdict.level
                };
                cache_rows.push(CacheEntry {
                    path: job.key.clone(),
                    size: job.size,
                    stamp,
                    sig_version,
                    sha256: sha,
                    level,
                });
            }
            progress(Progress {
                current: &job.path,
                stats: report.stats,
            });
        }
        if opts.use_cache && !cache_rows.is_empty() {
            self.store.cache_put_many(&cache_rows)?;
        }
        Ok(())
    }

    fn handle_threat(
        &self,
        path: &Path,
        out: &ScanOutcome,
        policy: ActionPolicy,
        scan_id: Option<i64>,
    ) -> Result<ThreatRecord> {
        let v = &out.verdict;
        let sha = out.sha256_hex();
        let inner = out
            .findings
            .iter()
            .find(|f| f.verdict == *v)
            .and_then(|f| f.inner_path.clone());
        let name = v.name.clone().unwrap_or_else(|| "Unnamed".into());
        let mut record = ThreatRecord {
            path: path.to_path_buf(),
            inner_path: inner.clone(),
            sha256: sha.clone(),
            verdict: v.clone(),
            action: ThreatAction::Reported,
            quarantine_id: None,
            error: None,
        };
        let protected = {
            let p = normalize(path);
            protected_roots().iter().any(|r| p.starts_with(r))
        };
        if policy == ActionPolicy::Auto && v.level.auto_quarantine() && protected {
            record.error = Some(
                "protected system location — not quarantined automatically; review manually".into(),
            );
        } else if policy == ActionPolicy::Auto && v.level.auto_quarantine() {
            match self.quarantine_file(path, Some(&sha), &name, v) {
                Ok(id) => {
                    record.action = ThreatAction::Quarantined;
                    record.quarantine_id = Some(id);
                }
                Err(e) => {
                    record.action = ThreatAction::Failed;
                    record.error = Some(e.to_string());
                }
            }
        }
        self.store.record_threat(&ThreatEvent {
            id: 0,
            scan_id,
            ts: now(),
            path: path.to_string_lossy().into_owned(),
            inner_path: inner,
            sha256: sha,
            detection_name: name,
            layer: v.layer.to_string(),
            level: v.level.key().into(),
            confidence: v.confidence,
            action: record.action.key().into(),
        })?;
        Ok(record)
    }

    // ---- real-time ---------------------------------------------------------

    /// Scan one file for real-time protection: exclusions, verdict cache,
    /// engine, then the usual action policy. Returns the detection, if any.
    /// The threat event is recorded without a scan id.
    ///
    /// # Errors
    /// [`SigDbError::NotInstalled`], database errors. I/O errors opening the
    /// file (vanished, locked, link) are returned so the caller can retry.
    pub fn scan_file_realtime(
        &self,
        path: &Path,
        policy: ActionPolicy,
    ) -> Result<Option<ThreatRecord>> {
        let engine = self.engine.as_ref().ok_or(SigDbError::NotInstalled)?;
        let excl = self.load_exclusions()?;
        let key_path = normalize(path);
        if excl.excludes_path(&key_path) || targets::is_pseudo_fs(path) {
            return Ok(None);
        }
        let meta = std::fs::symlink_metadata(path)?;
        if !meta.file_type().is_file() {
            return Ok(None);
        }
        let key = key_path.to_string_lossy().into_owned();
        let stamp = ss_platform::stamp::path_stamp(path, &meta);
        let sig_version = engine.sig_version();
        if let Some(st) = stamp.as_deref() {
            if let Some(hit) = self.store.cache_get(&key, meta.len(), st, sig_version)? {
                if !excl.hashes.contains(&hit.sha256) && hit.level < ThreatLevel::Pup {
                    return Ok(None);
                }
            }
        }
        let mut out = scan_secure(&mut engine.scanner(), path)?;
        if let Some(cloud) = self.cloud.as_deref() {
            apply_cloud(cloud, &mut [&mut out]);
        }
        let sha = out.sha256_hex();
        if out.is_threat() && !excl.hashes.contains(&sha) {
            return self.handle_threat(path, &out, policy, None).map(Some);
        }
        if let (Some(stamp), false) = (stamp, out.skipped.contains(&SkipReason::Timeout)) {
            let level = if excl.hashes.contains(&sha) {
                ThreatLevel::Clean
            } else {
                out.verdict.level
            };
            self.store.cache_put_many(&[CacheEntry {
                path: key,
                size: meta.len(),
                stamp,
                sig_version,
                sha256: sha,
                level,
            }])?;
        }
        Ok(None)
    }

    /// Reload signatures from disk (after an update or an install by another
    /// process). Returns the active version.
    ///
    /// # Errors
    /// Verification or compile errors; the previous engine stays active.
    pub fn reload_signatures(&mut self) -> Result<Option<u64>> {
        match self.sigs.load_current() {
            Ok(b) => {
                if self.engine.as_ref().map(Engine::sig_version) != Some(b.version) {
                    self.engine = Some(Engine::from_bundle(&b, self.limits)?);
                }
                Ok(Some(b.version))
            }
            Err(SigDbError::NotInstalled) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    // ---- updates -------------------------------------------------------------

    /// Check `location` (or the configured `update.source`) and install a newer
    /// signature bundle if one is published.
    ///
    /// # Errors
    /// No source configured, or any verification/transport/installation error
    /// (also recorded as `update.last_error`). The active bundle is unchanged on error.
    pub fn update(&mut self, location: Option<&str>) -> Result<ss_update::Outcome> {
        let status = self.update_status()?;
        let Some(loc) = location.map(str::to_owned).or(status.source) else {
            return Err(AgentError::Update(ss_update::UpdateError::Fetch(
                "update source".into(),
                "not configured (ssctl update --set-source <url|dir>)".into(),
            )));
        };
        let now_s = now();
        self.store
            .set_setting("update.last_check", &now_s.to_string())?;
        let source = ss_update::source_from(&loc);
        let res = ss_update::update(
            source.as_ref(),
            &self.sigs,
            status.manifest_version,
            u64::try_from(now_s).unwrap_or(0),
            Engine::validate,
        );
        match res {
            Ok((outcome, manifest_version)) => {
                self.store
                    .set_setting("update.manifest_version", &manifest_version.to_string())?;
                self.store
                    .set_setting("update.last_success", &now_s.to_string())?;
                self.store.set_setting("update.last_error", "null")?;
                if let ss_update::Outcome::Installed { to, .. } = &outcome {
                    let b = self.sigs.load_current()?;
                    self.engine = Some(Engine::from_bundle(&b, self.limits)?);
                    self.store
                        .record_signature(*to, b.published_at, &b.sha256, "install")?;
                }
                Ok(outcome)
            }
            Err(e) => {
                let msg =
                    serde_json::to_string(&e.to_string()).unwrap_or_else(|_| "\"error\"".into());
                self.store.set_setting("update.last_error", &msg)?;
                self.store
                    .audit("updater", "update.failed", &e.to_string())?;
                Err(e.into())
            }
        }
    }

    /// Persist the update source.
    ///
    /// # Errors
    /// Database errors.
    pub fn set_update_source(&self, location: &str) -> Result<()> {
        let v = serde_json::to_string(location).unwrap_or_default();
        self.store.set_setting("update.source", &v)?;
        self.store.audit("user", "update.source", location)?;
        Ok(())
    }

    /// Update bookkeeping.
    ///
    /// # Errors
    /// Database errors.
    pub fn update_status(&self) -> Result<UpdateStatus> {
        let num = |k: &str| -> Result<Option<i64>> {
            Ok(self.store.get_setting(k)?.and_then(|v| v.parse().ok()))
        };
        let text = |k: &str| -> Result<Option<String>> {
            Ok(self
                .store
                .get_setting(k)?
                .and_then(|v| serde_json::from_str::<Option<String>>(&v).ok().flatten()))
        };
        Ok(UpdateStatus {
            source: text("update.source")?,
            last_check: num("update.last_check")?,
            last_success: num("update.last_success")?,
            last_error: text("update.last_error")?,
            manifest_version: num("update.manifest_version")?.and_then(|v| u64::try_from(v).ok()),
        })
    }

    /// Active bundle `(version, published_at)`, if any.
    pub fn signature_info(&self) -> Option<(u64, u64)> {
        self.sigs
            .load_current()
            .ok()
            .map(|b| (b.version, b.published_at))
    }

    /// Whether the active signatures are out of date: none are installed, or
    /// they are older than [`STALE_SIGNATURES_SECS`] and no update check in
    /// that time confirmed them as the latest signed release. (Definitions are
    /// published when they change, with a manifest valid for up to a year, so
    /// the bundle's own age alone does not mean that something newer exists.)
    pub fn signatures_stale(&self) -> bool {
        let now_s = u64::try_from(now()).unwrap_or(0);
        let fresh = |t: u64| now_s.saturating_sub(t) <= STALE_SIGNATURES_SECS;
        let confirmed = self
            .update_status()
            .ok()
            .and_then(|s| s.last_success)
            .and_then(|t| u64::try_from(t).ok())
            .is_some_and(fresh);
        self.signature_info()
            .is_none_or(|(_, published)| !fresh(published) && !confirmed)
    }

    // ---- schedules -----------------------------------------------------------

    /// Run every due schedule (blocking). Returns the reports of the scans run.
    ///
    /// # Errors
    /// Scan or database errors.
    pub fn run_due_schedules(&mut self, cancel: &AtomicBool) -> Result<Vec<ScanReport>> {
        let now = schedule::now_local();
        let due: Vec<_> = self
            .store
            .schedules()?
            .into_iter()
            .filter(|s| schedule::is_due(s, &now))
            .collect();
        let mut reports = Vec::new();
        for s in due {
            let targets = if s.kind == "full" {
                targets::full_scan()
            } else {
                targets::quick_scan()
            };
            self.store
                .mark_schedule_run(s.id, now.timestamp().as_second())?;
            let opts = ScanOptions {
                kind: ScanKind::Scheduled,
                ..ScanOptions::default()
            };
            reports.push(self.scan(&targets, &opts, cancel, &mut |_| {})?);
        }
        Ok(reports)
    }

    /// Signature store (for the updater).
    pub fn sigstore(&self) -> &SigStore {
        &self.sigs
    }

    // ---- quarantine --------------------------------------------------------

    /// Quarantine one file (used by the scan and by "quarantine anyway" in the UI).
    ///
    /// # Errors
    /// Vault or database errors.
    pub fn quarantine_file(
        &self,
        path: &Path,
        expected_sha: Option<&str>,
        name: &str,
        v: &Verdict,
    ) -> Result<String> {
        let meta = self.vault.quarantine(&QuarantineRequest {
            path,
            expected_sha256: expected_sha,
            detection_name: name,
            now: now(),
        })?;
        let row = QuarantineRow {
            id: meta.id.clone(),
            original_path: meta.original_path.clone(),
            sha256: meta.sha256.clone(),
            size: meta.size,
            detection_name: name.into(),
            layer: v.layer.to_string(),
            level: v.level.key().into(),
            quarantined_at: meta.quarantined_at,
            key_id: self.vault.key_id().into(),
            state: QuarantineState::Quarantined.key().into(),
        };
        if let Err(e) = self.store.insert_quarantine(&row) {
            // Keep the file recoverable: put it back if we cannot index it.
            let _ = self.vault.restore(&meta.id, None, &meta.sha256, false);
            return Err(e.into());
        }
        Ok(meta.id)
    }

    /// Scan one file and quarantine it if it is a threat of any level
    /// (user-initiated "quarantine" on a reported item).
    ///
    /// # Errors
    /// I/O, engine or vault errors.
    pub fn quarantine_reported(&self, path: &Path) -> Result<Option<String>> {
        let engine = self.engine.as_ref().ok_or(SigDbError::NotInstalled)?;
        let out = scan_secure(&mut engine.scanner(), path)?;
        if !out.is_threat() {
            return Ok(None);
        }
        let name = out.verdict.name.clone().unwrap_or_else(|| "Unnamed".into());
        self.quarantine_file(path, Some(&out.sha256_hex()), &name, &out.verdict)
            .map(Some)
    }

    /// Restore a quarantined item. With `exclude`, its hash is allow-listed so
    /// it is not detected again.
    ///
    /// # Errors
    /// Not found, destination exists, hash mismatch, I/O.
    pub fn restore(
        &self,
        id: &str,
        dest: Option<&Path>,
        overwrite: bool,
        exclude: bool,
    ) -> Result<PathBuf> {
        let row = self.store.quarantine_item(id)?;
        if row.state != QuarantineState::Quarantined.key() {
            return Err(
                ss_store::StoreError::NotFound(format!("{} is {}", row.id, row.state)).into(),
            );
        }
        let out = self.vault.restore(&row.id, dest, &row.sha256, overwrite)?;
        self.store
            .set_quarantine_state(&row.id, QuarantineState::Restored, "user")?;
        if exclude {
            self.store
                .add_exclusion(ExclusionKind::Hash, &row.sha256, "user")?;
        }
        Ok(out)
    }

    /// Permanently delete a quarantined item.
    ///
    /// # Errors
    /// Not found or I/O.
    pub fn delete_quarantined(&self, id: &str) -> Result<()> {
        let row = self.store.quarantine_item(id)?;
        if row.state != QuarantineState::Quarantined.key() {
            return Err(
                ss_store::StoreError::NotFound(format!("{} is {}", row.id, row.state)).into(),
            );
        }
        self.vault.delete(&row.id)?;
        self.store
            .set_quarantine_state(&row.id, QuarantineState::Deleted, "user")?;
        Ok(())
    }

    /// Vault/database consistency: ids present in only one of the two.
    ///
    /// # Errors
    /// I/O or database errors.
    pub fn quarantine_consistency(&self) -> Result<(Vec<String>, Vec<String>)> {
        let blobs: HashSet<String> = self.vault.blob_ids()?.into_iter().collect();
        let rows: HashSet<String> = self
            .store
            .quarantine_list(false)?
            .into_iter()
            .map(|r| r.id)
            .collect();
        let mut orphan_blobs: Vec<_> = blobs.difference(&rows).cloned().collect();
        let mut missing_blobs: Vec<_> = rows.difference(&blobs).cloned().collect();
        orphan_blobs.sort();
        missing_blobs.sort();
        Ok((orphan_blobs, missing_blobs))
    }
}

#[cfg(test)]
mod tests;
