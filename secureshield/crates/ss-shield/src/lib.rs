//! # ss-shield — ransomware shield (user mode)
//!
//! Without a kernel driver a write cannot be blocked before it happens, so the
//! shield is built for **detection and recovery**:
//!
//! 1. **Versions.** Every change to a file in a protected folder (Documents,
//!    Pictures, Desktop, Videos, Music, Favorites) is captured into a
//!    content-addressed, zstd-compressed store under `<data_dir>/shield`. The
//!    last good versions are kept (3 per file, quota-bounded).
//! 2. **Content checks.** A write that turns a file into something that no
//!    longer matches its type (a `.docx` that is not a ZIP, a `.pdf` without
//!    `%PDF`, a `.txt` with near-random bytes) is *suspicious* and is **not**
//!    captured, so encrypted content never replaces a good version.
//! 3. **Canaries.** Hidden decoy files in every protected folder. Nobody has a
//!    reason to touch them; any change raises an incident immediately.
//! 4. **Burst detection.** Several suspicious writes or renames to unknown
//!    extensions within a short window raise an incident.
//! 5. **Incident.** All version capture freezes, the incident records every
//!    file touched afterwards, and the caller (service) terminates suspect
//!    processes and notifies the user.
//! 6. **Rollback.** [`rollback`] restores every affected file to its last
//!    version captured *before* the incident, recreates renamed originals and
//!    moves the encrypted leftovers aside.

pub mod analyze;
pub mod burst;

use sha2::{Digest, Sha256};
use ss_store::Store;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Shield errors.
#[derive(Debug, thiserror::Error)]
pub enum ShieldError {
    /// Database.
    #[error(transparent)]
    Store(#[from] ss_store::StoreError),
    /// I/O.
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    /// JSON.
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
}

/// Result alias.
pub type Result<T> = std::result::Result<T, ShieldError>;

/// Configuration.
#[derive(Debug, Clone)]
pub struct Config {
    /// Protected folders.
    pub roots: Vec<PathBuf>,
    /// Larger files are not versioned (default 32 MiB).
    pub max_file: u64,
    /// Blob quota (default 2 GiB).
    pub quota: u64,
    /// Versions kept per file.
    pub keep: u32,
    /// Burst window.
    pub window: Duration,
    /// Suspicious events in the window that raise an incident.
    pub threshold: usize,
}

impl Config {
    /// Defaults for `roots`.
    pub fn new(roots: Vec<PathBuf>) -> Self {
        Self {
            roots,
            max_file: 32 * 1024 * 1024,
            quota: 2 * 1024 * 1024 * 1024,
            keep: 3,
            window: Duration::from_secs(20),
            threshold: 4,
        }
    }
}

/// Default protected folders: user document folders of every local profile.
pub fn default_roots() -> Vec<PathBuf> {
    let mut v = Vec::new();
    let homes: Vec<PathBuf> = if cfg!(windows) {
        let users = std::env::var_os("SystemDrive")
            .map_or_else(
                || PathBuf::from("C:\\"),
                |d| PathBuf::from(format!("{}\\", d.to_string_lossy())),
            )
            .join("Users");
        std::fs::read_dir(users)
            .map(|rd| rd.flatten().map(|e| e.path()).collect())
            .unwrap_or_default()
    } else {
        ["/home", "/Users"]
            .iter()
            .flat_map(|b| {
                std::fs::read_dir(b)
                    .map(|rd| rd.flatten().map(|e| e.path()).collect::<Vec<_>>())
                    .unwrap_or_default()
            })
            .collect()
    };
    for h in homes {
        for sub in [
            "Documents",
            "Pictures",
            "Desktop",
            "Videos",
            "Music",
            "Favorites",
        ] {
            v.push(h.join(sub));
        }
    }
    v.retain(|p| p.is_dir());
    v
}

/// Why an incident was raised (passed to the service for alerting).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncidentRaised {
    /// Incident id.
    pub id: i64,
    /// Human-readable reason.
    pub reason: String,
}

const CANARY_PREFIX: &str = ".ss-decoy-";

/// Whether `path` is one of our decoy files.
pub fn is_canary(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with(CANARY_PREFIX))
}

fn now() -> i64 {
    ss_store::now()
}

fn sha_hex(b: &[u8]) -> String {
    hex::encode(Sha256::digest(b))
}

/// Content-addressed blob store.
#[derive(Debug, Clone)]
pub struct Blobs {
    dir: PathBuf,
}

impl Blobs {
    /// Store rooted at `<data_dir>/shield/objects`.
    pub fn new(data_dir: &Path) -> Self {
        Self {
            dir: data_dir.join("shield").join("objects"),
        }
    }

    fn path(&self, sha: &str) -> PathBuf {
        self.dir.join(&sha[..2.min(sha.len())]).join(sha)
    }

    /// Store `data` (zstd) under its hash; no-op if present.
    ///
    /// # Errors
    /// I/O errors.
    pub fn put(&self, sha: &str, data: &[u8]) -> Result<()> {
        let p = self.path(sha);
        if p.exists() {
            return Ok(());
        }
        std::fs::create_dir_all(p.parent().unwrap_or(&self.dir))?;
        let tmp = p.with_extension("tmp");
        std::fs::write(&tmp, zstd::bulk::compress(data, 3)?)?;
        std::fs::rename(tmp, p)?;
        Ok(())
    }

    /// Read a blob and verify its hash.
    ///
    /// # Errors
    /// Missing, corrupt or I/O errors.
    pub fn get(&self, sha: &str, max: u64) -> Result<Vec<u8>> {
        let raw = std::fs::read(self.path(sha))?;
        let data = zstd::bulk::decompress(&raw, usize::try_from(max).unwrap_or(usize::MAX))?;
        if sha_hex(&data) != sha {
            return Err(ShieldError::Io(std::io::Error::other(format!(
                "blob {sha} corrupt"
            ))));
        }
        Ok(data)
    }

    /// Delete a blob.
    pub fn remove(&self, sha: &str) {
        let _ = std::fs::remove_file(self.path(sha));
    }
}

/// The running shield (owned by the service's shield thread).
pub struct Shield {
    cfg: Config,
    store: Store,
    blobs: Blobs,
    canaries: BTreeMap<PathBuf, String>,
    burst: burst::Burst,
    baseline: Option<walkdir::IntoIter>,
    baseline_roots: Vec<PathBuf>,
}

impl std::fmt::Debug for Shield {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shield")
            .field("roots", &self.cfg.roots)
            .finish_non_exhaustive()
    }
}

fn read_capped(path: &Path, max: u64) -> std::io::Result<Option<Vec<u8>>> {
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() > max {
        return Ok(None);
    }
    let mut buf = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    std::fs::File::open(path)?
        .take(max + 1)
        .read_to_end(&mut buf)?;
    Ok((buf.len() as u64 <= max).then_some(buf))
}

fn skip_name(path: &Path) -> bool {
    let n = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    n.starts_with("~$")
        || n.starts_with(".~lock")
        || n == "desktop.ini"
        || n == "thumbs.db"
        || [".tmp", ".part", ".crdownload", ".partial", ".swp"]
            .iter()
            .any(|e| n.ends_with(e))
}

impl Shield {
    /// Open the shield on `data_dir` (shares the agent database) and plant or
    /// verify canaries. A canary that changed while the service was not
    /// running raises an incident right away.
    ///
    /// # Errors
    /// Database or I/O errors.
    pub fn open(data_dir: &Path, cfg: Config) -> Result<(Self, Option<IncidentRaised>)> {
        let store = Store::open(data_dir.join("secureshield.db"))?;
        let blobs = Blobs::new(data_dir);
        std::fs::create_dir_all(data_dir.join("shield").join("objects"))?;
        let known: BTreeMap<PathBuf, String> = store
            .get_setting("shield.canaries")?
            .and_then(|j| serde_json::from_str::<BTreeMap<String, String>>(&j).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|(k, v)| (PathBuf::from(k), v))
            .collect();
        let mut s = Self {
            burst: burst::Burst::new(cfg.window, cfg.threshold),
            baseline_roots: cfg.roots.clone(),
            cfg,
            store,
            blobs,
            canaries: BTreeMap::new(),
            baseline: None,
        };
        let mut raised = None;
        for (path, sha) in &known {
            if !s.cfg.roots.iter().any(|r| path.starts_with(r)) {
                continue;
            }
            let ok = std::fs::read(path).is_ok_and(|b| sha_hex(&b) == *sha);
            if ok {
                s.canaries.insert(path.clone(), sha.clone());
            } else if raised.is_none() && s.store.active_incident()?.is_none() {
                raised = Some(s.raise(
                    &format!(
                        "decoy file changed or removed while protection was off: {}",
                        path.display()
                    ),
                    std::slice::from_ref(path),
                )?);
            }
        }
        s.plant_missing_canaries()?;
        Ok((s, raised))
    }

    /// Protected folders.
    pub fn roots(&self) -> &[PathBuf] {
        &self.cfg.roots
    }

    fn plant_missing_canaries(&mut self) -> Result<()> {
        let roots = self.cfg.roots.clone();
        for root in roots {
            if self
                .canaries
                .keys()
                .any(|c| c.parent() == Some(root.as_path()))
            {
                continue;
            }
            let mut rnd = [0u8; 4096 + 8];
            getrandom::getrandom(&mut rnd).map_err(|e| std::io::Error::other(e.to_string()))?;
            let name = format!("{CANARY_PREFIX}{}.docx", hex::encode(&rnd[..4]));
            let path = root.join(name);
            let mut content = b"PK\x03\x04".to_vec();
            content.extend_from_slice(&rnd[8..]);
            if std::fs::write(&path, &content).is_err() {
                continue; // folder not writable: skip, no canary there
            }
            #[cfg(windows)]
            {
                let _ = std::process::Command::new("attrib")
                    .args(["+h", "+s"])
                    .arg(&path)
                    .status();
            }
            self.canaries.insert(path, sha_hex(&content));
        }
        self.save_canaries()
    }

    fn save_canaries(&self) -> Result<()> {
        let m: BTreeMap<String, String> = self
            .canaries
            .iter()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.clone()))
            .collect();
        self.store
            .set_setting("shield.canaries", &serde_json::to_string(&m)?)?;
        Ok(())
    }

    fn protected(&self, path: &Path) -> bool {
        self.cfg.roots.iter().any(|r| path.starts_with(r))
    }

    fn key(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    fn raise(&mut self, reason: &str, affected: &[PathBuf]) -> Result<IncidentRaised> {
        let list: Vec<String> = affected.iter().map(|p| Self::key(p)).collect();
        // Suspicious content is never captured, so every version captured up to
        // now is a good one: the incident starts at the moment it is raised.
        let id = self
            .store
            .create_incident(reason, now(), &serde_json::to_string(&list)?)?;
        Ok(IncidentRaised {
            id,
            reason: reason.into(),
        })
    }

    fn add_to_incident(&self, id: i64, path: &Path, renamed: Option<(&Path, &Path)>) -> Result<()> {
        let inc = self.store.incident(id)?;
        let mut affected: BTreeSet<String> =
            serde_json::from_str(&inc.affected_json).unwrap_or_default();
        let mut ren: Vec<(String, String)> =
            serde_json::from_str(&inc.renamed_json).unwrap_or_default();
        affected.insert(Self::key(path));
        if let Some((from, to)) = renamed {
            affected.insert(Self::key(from));
            ren.push((Self::key(from), Self::key(to)));
        }
        self.store.update_incident_lists(
            id,
            &serde_json::to_string(&affected)?,
            &serde_json::to_string(&ren)?,
            &inc.suspects_json,
        )?;
        Ok(())
    }

    /// Record suspect processes (JSON array, written by the service).
    ///
    /// # Errors
    /// Database errors.
    pub fn set_suspects(&self, id: i64, suspects_json: &str) -> Result<()> {
        let inc = self.store.incident(id)?;
        self.store.update_incident_lists(
            id,
            &inc.affected_json,
            &inc.renamed_json,
            suspects_json,
        )?;
        Ok(())
    }

    fn capture(&self, path: &Path, data: &[u8]) -> Result<bool> {
        let sha = sha_hex(data);
        let key = Self::key(path);
        if self
            .store
            .latest_version(&key, i64::MAX)?
            .is_some_and(|v| v.sha256 == sha)
        {
            return Ok(false);
        }
        self.blobs.put(&sha, data)?;
        self.store
            .add_version(&key, &sha, data.len() as u64, now())?;
        for orphan in self.store.prune_versions(self.cfg.keep, self.cfg.quota)? {
            self.blobs.remove(&orphan);
        }
        Ok(true)
    }

    /// A file was created or modified.
    ///
    /// # Errors
    /// Database or I/O errors (unreadable files are ignored).
    pub fn on_change(&mut self, path: &Path) -> Result<Option<IncidentRaised>> {
        if !self.protected(path) {
            return Ok(None);
        }
        let active = self.store.active_incident()?;
        if let Some(sha) = self.canaries.get(path) {
            let same = std::fs::read(path).is_ok_and(|b| sha_hex(&b) == *sha);
            if same {
                return Ok(None);
            }
            return self.incident_or_add(
                active.map(|i| i.id),
                "a decoy file was modified",
                path,
                None,
            );
        }
        if skip_name(path) {
            return Ok(None);
        }
        let Ok(Some(data)) = read_capped(path, self.cfg.max_file) else {
            return Ok(None);
        };
        if let Some(inc) = active {
            // Frozen: never capture during an incident, just track the file.
            self.add_to_incident(inc.id, path, None)?;
            return Ok(None);
        }
        let verdict = analyze::analyze(path, &data);
        if verdict.suspicious {
            if self.burst.push(Instant::now(), path) {
                let affected = self.burst.paths();
                return Ok(Some(self.raise(
                    &format!(
                        "{} files rewritten with content that no longer matches their type",
                        affected.len()
                    ),
                    &affected,
                )?));
            }
            return Ok(None);
        }
        self.capture(path, &data)?;
        Ok(None)
    }

    fn incident_or_add(
        &mut self,
        active: Option<i64>,
        reason: &str,
        path: &Path,
        renamed: Option<(&Path, &Path)>,
    ) -> Result<Option<IncidentRaised>> {
        if let Some(id) = active {
            self.add_to_incident(id, path, renamed)?;
            return Ok(None);
        }
        let r = self.raise(reason, &[path.to_path_buf()])?;
        if let Some((from, to)) = renamed {
            self.add_to_incident(r.id, to, Some((from, to)))?;
        }
        Ok(Some(r))
    }

    /// A file was renamed `from` → `to`.
    ///
    /// # Errors
    /// Database or I/O errors.
    pub fn on_rename(&mut self, from: &Path, to: &Path) -> Result<Option<IncidentRaised>> {
        if !self.protected(from) && !self.protected(to) {
            return Ok(None);
        }
        let active = self.store.active_incident()?.map(|i| i.id);
        if self.canaries.contains_key(from) {
            return self.incident_or_add(
                active,
                "a decoy file was renamed",
                from,
                Some((from, to)),
            );
        }
        if let Some(id) = active {
            self.add_to_incident(id, to, Some((from, to)))?;
            return Ok(None);
        }
        if analyze::suspicious_rename(from, to) {
            if self.burst.push_rename(Instant::now(), from, to) {
                let r = self.raise(
                    "files renamed to an unknown extension in quick succession",
                    &self.burst.paths(),
                )?;
                for (f, t) in self.burst.renames() {
                    self.add_to_incident(r.id, &t, Some((&f, &t)))?;
                }
                return Ok(Some(r));
            }
        } else if let Ok(Some(data)) = read_capped(to, self.cfg.max_file) {
            if !analyze::analyze(to, &data).suspicious && !skip_name(to) {
                self.capture(to, &data)?;
            }
        }
        Ok(None)
    }

    /// A file was removed.
    ///
    /// # Errors
    /// Database errors.
    pub fn on_remove(&mut self, path: &Path) -> Result<Option<IncidentRaised>> {
        if !self.protected(path) {
            return Ok(None);
        }
        let active = self.store.active_incident()?.map(|i| i.id);
        if self.canaries.contains_key(path) {
            return self.incident_or_add(active, "a decoy file was deleted", path, None);
        }
        if let Some(id) = active {
            self.add_to_incident(id, path, None)?;
        }
        Ok(None)
    }

    /// Capture up to `budget` not-yet-versioned files from the protected
    /// folders (initial baseline, run in small steps). Returns files captured;
    /// `None` when the baseline is complete.
    ///
    /// # Errors
    /// Database errors.
    pub fn baseline_step(&mut self, budget: usize) -> Result<Option<usize>> {
        if self.store.active_incident()?.is_some() {
            return Ok(Some(0));
        }
        let mut done = 0;
        while done < budget {
            if self.baseline.is_none() {
                let Some(root) = self.baseline_roots.pop() else {
                    return Ok((done > 0).then_some(done));
                };
                self.baseline = Some(walkdir::WalkDir::new(root).follow_links(false).into_iter());
            }
            let next = self.baseline.as_mut().and_then(Iterator::next);
            match next {
                None => self.baseline = None,
                Some(Ok(e))
                    if e.file_type().is_file() && !is_canary(e.path()) && !skip_name(e.path()) =>
                {
                    let key = Self::key(e.path());
                    if self.store.latest_version(&key, i64::MAX)?.is_none() {
                        if let Ok(Some(data)) = read_capped(e.path(), self.cfg.max_file) {
                            if !analyze::analyze(e.path(), &data).suspicious {
                                self.capture(e.path(), &data)?;
                            }
                        }
                    }
                    done += 1;
                }
                Some(_) => {}
            }
        }
        Ok(Some(done))
    }

    /// Re-plant decoys removed by a rollback or by the user.
    ///
    /// # Errors
    /// Database or I/O errors.
    pub fn refresh_canaries(&mut self) -> Result<()> {
        self.canaries
            .retain(|p, sha| std::fs::read(p).is_ok_and(|b| sha_hex(&b) == *sha));
        self.plant_missing_canaries()
    }
}

/// Shield status for the dashboard.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    /// Files with at least one version.
    pub protected_files: u64,
    /// Stored versions.
    pub versions: u64,
    /// Bytes of stored content (before compression).
    pub stored_bytes: u64,
    /// Active incident id.
    pub active_incident: Option<i64>,
}

/// Current status.
///
/// # Errors
/// Database errors.
pub fn status(store: &Store) -> Result<Status> {
    let (versions, _blobs, bytes, files) = store.version_stats()?;
    Ok(Status {
        protected_files: files,
        versions,
        stored_bytes: bytes,
        active_incident: store.active_incident()?.map(|i| i.id),
    })
}

/// Outcome of a rollback.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RollbackReport {
    /// Files restored to their pre-incident version.
    pub restored: Vec<String>,
    /// Affected files with no earlier version.
    pub no_version: Vec<String>,
    /// Encrypted leftovers moved aside (from renames).
    pub moved_aside: Vec<String>,
    /// Errors (path: message).
    pub errors: Vec<String>,
}

fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        if !ss_platform::securefile::is_unredirected_dir(parent)? {
            return Err(std::io::Error::other(
                "destination folder goes through a link or junction",
            ));
        }
    }
    let tmp = path.with_file_name(format!(".ss-restore-{}.tmp", std::process::id()));
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}

/// Restore every file affected by incident `id` to its last version captured
/// before the incident, recreate renamed originals and move encrypted leftovers
/// to `<data_dir>/shield/leftovers/<id>/`. Marks the incident `rolled_back`.
///
/// # Errors
/// Database errors; per-file problems are collected in the report.
pub fn rollback(data_dir: &Path, id: i64) -> Result<RollbackReport> {
    let store = Store::open(data_dir.join("secureshield.db"))?;
    let blobs = Blobs::new(data_dir);
    let inc = store.incident(id)?;
    let affected: BTreeSet<String> = serde_json::from_str(&inc.affected_json).unwrap_or_default();
    let renamed: Vec<(String, String)> =
        serde_json::from_str(&inc.renamed_json).unwrap_or_default();
    let mut rep = RollbackReport::default();
    for path in &affected {
        let p = Path::new(path);
        if is_canary(p) {
            continue; // decoys are re-planted by the service
        }
        match store.latest_version(path, inc.started_at)? {
            Some(v) => match blobs
                .get(&v.sha256, v.size + 1)
                .and_then(|d| write_atomic(p, &d).map_err(ShieldError::from))
            {
                Ok(()) => rep.restored.push(path.clone()),
                Err(e) => rep.errors.push(format!("{path}: {e}")),
            },
            None => rep.no_version.push(path.clone()),
        }
    }
    let leftovers = data_dir
        .join("shield")
        .join("leftovers")
        .join(id.to_string());
    for (from, to) in &renamed {
        let (f, t) = (Path::new(from), Path::new(to));
        if f == t || is_canary(t) || !t.exists() {
            continue;
        }
        if affected.contains(to) && store.latest_version(to, inc.started_at)?.is_some() {
            continue; // `to` was itself a protected original that got restored
        }
        let _ = std::fs::create_dir_all(&leftovers);
        let dest = leftovers.join(t.file_name().unwrap_or_default());
        let moved = std::fs::rename(t, &dest)
            .or_else(|_| std::fs::copy(t, &dest).and_then(|_| std::fs::remove_file(t)));
        match moved {
            Ok(()) => rep.moved_aside.push(to.clone()),
            Err(e) => rep.errors.push(format!("{to}: {e}")),
        }
    }
    store.finish_incident(id, "rolled_back", now())?;
    Ok(rep)
}

/// Close an incident without rollback (false alarm). Capturing resumes.
///
/// # Errors
/// Database errors.
pub fn resolve(data_dir: &Path, id: i64) -> Result<()> {
    let store = Store::open(data_dir.join("secureshield.db"))?;
    store.finish_incident(id, "resolved", now())?;
    Ok(())
}

/// Delete the hidden decoy files this shield planted (uninstall). Only files
/// that are still recorded, carry the decoy name and still hold the content
/// that was written are removed: anything else is left alone. Returns the
/// number removed.
///
/// # Errors
/// Database errors.
pub fn remove_decoys(data_dir: &Path) -> Result<usize> {
    let store = Store::open(data_dir.join("secureshield.db"))?;
    let known: BTreeMap<String, String> = store
        .get_setting("shield.canaries")?
        .and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default();
    let mut removed = 0;
    for (path, sha) in &known {
        let p = Path::new(path);
        if is_canary(p)
            && std::fs::read(p).is_ok_and(|d| sha_hex(&d) == *sha)
            && std::fs::remove_file(p).is_ok()
        {
            removed += 1;
        }
    }
    store.set_setting("shield.canaries", "{}")?;
    Ok(removed)
}

#[cfg(test)]
mod tests;
