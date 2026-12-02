//! # ss-engine — static scan pipeline
//!
//! Evaluates one object (file or archive member) through the static layers:
//!
//! 1. **Hash signatures** — exact SHA-256 match from the signed bundle.
//! 2. **YARA-X rules** — compiled from the verified bundle; rule metadata
//!    `severity` (`malicious`|`suspicious`|`pup`), `name` and `confidence`
//!    shape the verdict.
//! 3. **Heuristics** — see [`heuristics`].
//! 4. **Archives** — ZIP containers (incl. OOXML, JAR, APK) are unpacked in
//!    memory and every member goes through the same layers, with depth,
//!    entry-count, total-size and compression-ratio limits (zip-bomb guard).
//!
//! Exclusions and the verdict cache (layers 0/1) are applied by the caller
//! (`ss-agent`) because they need the local database. Static-ML and cloud
//! reputation layers arrive in later phases (roadmap: 9).
//!
//! [`Engine`] is immutable and `Sync`; create one [`EngineScanner`] per
//! worker thread.

pub mod heuristics;

use sha2::{Digest, Sha256};
use ss_core::verdict::{DetectionLayer, ThreatLevel, Verdict};
use ss_sigdb::Bundle;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// Engine construction errors.
#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    /// YARA-X rule compilation failed.
    #[error("rule compilation failed: {0}")]
    Compile(String),
    /// A hash signature is not valid hex.
    #[error("bad hash signature {0}")]
    BadHash(String),
}

/// Resource limits for a single top-level scan object.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Files larger than this are hash-checked only (default 256 MiB).
    pub max_file_size: u64,
    /// Maximum archive nesting depth (default 3).
    pub max_archive_depth: u8,
    /// Maximum archive members examined per top-level object (default 10 000).
    pub max_archive_entries: usize,
    /// Maximum total bytes unpacked per top-level object (default 512 MiB).
    pub max_unpacked_total: u64,
    /// Compression ratio above which a member counts as a zip bomb (default 200).
    pub max_compression_ratio: u64,
    /// Per-object YARA timeout (default 10 s).
    pub yara_timeout: Duration,
    /// Wall-time budget for one top-level object including all archive
    /// members (default 60 s); stops many-member archives from stalling a scan.
    pub max_object_time: Duration,
    /// Bytes all workers together may hold in memory for file contents and
    /// unpacked archive members (default 1 GiB). Workers block until budget is
    /// free, so peak memory no longer scales with core count.
    pub max_inflight_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_file_size: 256 * 1024 * 1024,
            max_archive_depth: 3,
            max_archive_entries: 10_000,
            max_unpacked_total: 512 * 1024 * 1024,
            max_compression_ratio: 200,
            yara_timeout: Duration::from_secs(10),
            max_object_time: Duration::from_secs(60),
            max_inflight_bytes: 1024 * 1024 * 1024,
        }
    }
}

/// One detection within a scanned object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// The verdict.
    pub verdict: Verdict,
    /// Path inside an archive (`dir/file.exe` or `a.zip>b.zip>c.exe`); `None` for the object itself.
    pub inner_path: Option<String>,
    /// Extra explanation (heuristic indicator ids).
    pub details: Vec<String>,
}

/// Why (part of) an object was not fully examined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// Larger than `max_file_size`: only the hash was checked.
    TooLarge,
    /// Archive limits reached; remaining members not scanned.
    ArchiveLimit,
    /// Encrypted archive member.
    Encrypted,
    /// YARA timed out.
    Timeout,
}

/// Result of scanning one top-level object.
#[derive(Debug, Clone)]
pub struct ScanOutcome {
    /// SHA-256 of the whole object.
    pub sha256: [u8; 32],
    /// Size in bytes.
    pub size: u64,
    /// Combined verdict over all findings.
    pub verdict: Verdict,
    /// Individual findings.
    pub findings: Vec<Finding>,
    /// Partial-scan notes.
    pub skipped: Vec<SkipReason>,
}

impl ScanOutcome {
    /// Hex SHA-256.
    pub fn sha256_hex(&self) -> String {
        hex::encode(self.sha256)
    }
    /// Whether anything at or above `Pup` was found.
    pub fn is_threat(&self) -> bool {
        self.verdict.level >= ThreatLevel::Pup
    }
}

/// Compiled, immutable detection content.
pub struct Engine {
    rules: yara_x::Rules,
    hashes: HashMap<[u8; 32], (String, ThreatLevel)>,
    sig_version: u64,
    limits: Limits,
    memory: MemoryBudget,
}

/// Counting semaphore over bytes, shared by all scanners of one engine.
#[derive(Debug)]
struct MemoryBudget {
    total: u64,
    used: Mutex<u64>,
    freed: Condvar,
}

struct Reservation<'a> {
    budget: &'a MemoryBudget,
    bytes: u64,
}

impl MemoryBudget {
    fn new(total: u64) -> Self {
        Self {
            total: total.max(1),
            used: Mutex::new(0),
            freed: Condvar::new(),
        }
    }

    /// Block until `bytes` (clamped to the total, so a single request always
    /// fits eventually) are available. Each scan reserves once, up front, and
    /// never nests reservations, so this cannot deadlock.
    fn reserve(&self, bytes: u64) -> Reservation<'_> {
        let bytes = bytes.min(self.total);
        let mut used = self
            .used
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while *used + bytes > self.total {
            used = self
                .freed
                .wait(used)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        *used += bytes;
        Reservation {
            budget: self,
            bytes,
        }
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        let mut used = self
            .budget
            .used
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *used -= self.bytes;
        self.budget.freed.notify_all();
    }
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("sig_version", &self.sig_version)
            .field("hash_sigs", &self.hashes.len())
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

fn compile(src: &str) -> Result<yara_x::Rules, EngineError> {
    let mut c = yara_x::Compiler::new();
    c.add_source(src)
        .map_err(|e| EngineError::Compile(e.to_string()))?;
    Ok(c.build())
}

impl Engine {
    /// Build from a verified bundle.
    ///
    /// # Errors
    /// Rule compile errors or malformed hashes.
    pub fn from_bundle(bundle: &Bundle, limits: Limits) -> Result<Self, EngineError> {
        let rules = compile(&bundle.body.yara_rules)?;
        let mut hashes = HashMap::with_capacity(bundle.body.hashes.len());
        for h in &bundle.body.hashes {
            let raw: [u8; 32] = hex::decode(&h.sha256)
                .ok()
                .and_then(|v| v.try_into().ok())
                .ok_or_else(|| EngineError::BadHash(h.sha256.clone()))?;
            hashes.insert(raw, (h.name.clone(), h.level.into()));
        }
        Ok(Self {
            rules,
            hashes,
            sig_version: bundle.version,
            limits,
            memory: MemoryBudget::new(limits.max_inflight_bytes),
        })
    }

    /// Validator for `SigStore::install`: the bundle must fully load.
    ///
    /// # Errors
    /// Human-readable reason.
    pub fn validate(bundle: &Bundle) -> Result<(), String> {
        Self::from_bundle(bundle, Limits::default())
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Signature bundle version the engine was built from.
    pub fn sig_version(&self) -> u64 {
        self.sig_version
    }

    /// Number of YARA rules and hash signatures.
    pub fn counts(&self) -> (usize, usize) {
        (self.rules.iter().len(), self.hashes.len())
    }

    /// Limits in effect.
    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// A per-thread scanner.
    pub fn scanner(&self) -> EngineScanner<'_> {
        let mut yara = yara_x::Scanner::new(&self.rules);
        yara.set_timeout(self.limits.yara_timeout);
        yara.max_matches_per_pattern(1);
        EngineScanner { engine: self, yara }
    }
}

/// Per-thread scanner (wraps a YARA-X scanner, which is not `Sync`).
pub struct EngineScanner<'e> {
    engine: &'e Engine,
    yara: yara_x::Scanner<'e>,
}

struct Budget {
    entries: usize,
    unpacked: u64,
    started: Instant,
}

impl EngineScanner<'_> {
    /// Scan a file from disk. Files above `max_file_size` are streamed for the
    /// hash check only.
    ///
    /// # Errors
    /// I/O errors (permission denied, file locked, vanished).
    pub fn scan_file(&mut self, path: &Path) -> std::io::Result<ScanOutcome> {
        let mut f = File::open(path)?;
        self.scan_open(&path.to_string_lossy(), &mut f)
    }

    /// Scan an already opened file (e.g. a handle verified by
    /// `ss_platform::securefile::SecureFile`). Reads from the current position,
    /// which must be the start of the file.
    ///
    /// # Errors
    /// I/O errors.
    pub fn scan_open(&mut self, name: &str, f: &mut File) -> std::io::Result<ScanOutcome> {
        let size = f.metadata()?.len();
        let limits = self.engine.limits;
        if size <= limits.max_file_size {
            // Reserve memory before reading: the file itself, plus the unpack
            // budget if it is an archive (sniffed from the first bytes).
            let mut magic = [0u8; 4];
            let n = read_full(f, &mut magic)?;
            let archive = n == 4 && &magic == b"PK\x03\x04";
            let reserve = size
                + if archive {
                    limits.max_unpacked_total
                } else {
                    0
                };
            let _held = self.engine.memory.reserve(reserve);
            let mut data = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
            data.extend_from_slice(&magic[..n]);
            // Never trust the size from metadata: a growing file must not be
            // able to make us read unbounded data (audit 2026-12-01).
            f.by_ref()
                .take(limits.max_file_size + 1 - n as u64)
                .read_to_end(&mut data)?;
            if data.len() as u64 <= limits.max_file_size {
                return Ok(self.scan_bytes(name, &data));
            }
            drop(data);
            f.seek(SeekFrom::Start(0))?;
        }
        // Too large: stream the hash only.
        let mut h = Sha256::new();
        let total = std::io::copy(f, &mut h)?;
        let sha256: [u8; 32] = h.finalize().into();
        let mut out = Self::outcome_from(sha256, total, Vec::new());
        out.skipped.push(SkipReason::TooLarge);
        if let Some(v) = self.hash_verdict(&sha256) {
            out.findings.push(Finding {
                verdict: v,
                inner_path: None,
                details: vec![],
            });
            out.verdict = combine(&out.findings);
        }
        Ok(out)
    }

    /// Scan an in-memory object.
    pub fn scan_bytes(&mut self, name: &str, data: &[u8]) -> ScanOutcome {
        let sha256: [u8; 32] = Sha256::digest(data).into();
        let mut findings = Vec::new();
        let mut skipped = Vec::new();
        let mut budget = Budget {
            entries: 0,
            unpacked: 0,
            started: Instant::now(),
        };
        self.scan_object(
            name,
            None,
            data,
            Some(sha256),
            0,
            &mut budget,
            &mut findings,
            &mut skipped,
        );
        skipped.dedup();
        let mut out = Self::outcome_from(sha256, data.len() as u64, findings);
        out.skipped = skipped;
        out
    }

    fn outcome_from(sha256: [u8; 32], size: u64, findings: Vec<Finding>) -> ScanOutcome {
        ScanOutcome {
            sha256,
            size,
            verdict: combine(&findings),
            findings,
            skipped: Vec::new(),
        }
    }

    fn hash_verdict(&self, sha: &[u8; 32]) -> Option<Verdict> {
        self.engine
            .hashes
            .get(sha)
            .map(|(name, level)| Verdict::new(*level, DetectionLayer::Signature, Some(name), 100))
    }

    #[allow(clippy::too_many_arguments)]
    fn scan_object(
        &mut self,
        name: &str,
        inner: Option<&str>,
        data: &[u8],
        sha: Option<[u8; 32]>,
        depth: u8,
        budget: &mut Budget,
        findings: &mut Vec<Finding>,
        skipped: &mut Vec<SkipReason>,
    ) {
        let sha = sha.unwrap_or_else(|| Sha256::digest(data).into());
        let push = |findings: &mut Vec<Finding>, verdict: Verdict, details: Vec<String>| {
            findings.push(Finding {
                verdict,
                inner_path: inner.map(str::to_owned),
                details,
            });
        };

        // Layer: hash signatures (conclusive — skip the rest of this object).
        if let Some(v) = self.hash_verdict(&sha) {
            push(findings, v, vec![]);
            return;
        }

        // Layer: YARA-X.
        match self.yara.scan(data) {
            Ok(results) => {
                for rule in results.matching_rules() {
                    push(
                        findings,
                        verdict_from_rule(&rule),
                        vec![format!("rule {}", rule.identifier())],
                    );
                }
            }
            Err(yara_x::errors::ScanError::Timeout) => skipped.push(SkipReason::Timeout),
            Err(_) => {}
        }

        // Layer: heuristics.
        let display = inner.map_or_else(|| name.to_owned(), |i| format!("{name}>{i}"));
        let report = heuristics::analyze(&display, data);
        if let Some(v) = report.verdict() {
            push(
                findings,
                v,
                report.indicators.iter().map(|i| i.id.to_owned()).collect(),
            );
        }

        // Containers.
        if data.starts_with(b"PK\x03\x04") {
            if depth >= self.engine.limits.max_archive_depth {
                skipped.push(SkipReason::ArchiveLimit);
            } else {
                self.scan_zip(name, inner, data, depth, budget, findings, skipped);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn scan_zip(
        &mut self,
        name: &str,
        inner: Option<&str>,
        data: &[u8],
        depth: u8,
        budget: &mut Budget,
        findings: &mut Vec<Finding>,
        skipped: &mut Vec<SkipReason>,
    ) {
        let limits = self.engine.limits;
        // Audit P2-6: check the declared entry count and central-directory size
        // from the end-of-central-directory record *before* the zip crate
        // allocates per-entry structures for a hostile directory.
        if let Some((entries, cd_size)) = zip_directory_size(data) {
            if entries > limits.max_archive_entries as u64 || cd_size > MAX_CENTRAL_DIRECTORY {
                skipped.push(SkipReason::ArchiveLimit);
                findings.push(Finding {
                    verdict: Verdict::new(
                        ThreatLevel::Suspicious,
                        DetectionLayer::Heuristic,
                        Some("Heur.ZipOversizedDirectory"),
                        60,
                    ),
                    inner_path: inner.map(str::to_owned),
                    details: vec![format!(
                        "{entries} entries, {cd_size}-byte central directory"
                    )],
                });
                return;
            }
        }
        let Ok(mut zip) = zip::ZipArchive::new(Cursor::new(data)) else {
            return;
        };
        for i in 0..zip.len() {
            if budget.entries >= limits.max_archive_entries {
                skipped.push(SkipReason::ArchiveLimit);
                return;
            }
            if budget.started.elapsed() > limits.max_object_time {
                skipped.push(SkipReason::Timeout);
                return;
            }
            budget.entries += 1;
            let Ok(mut entry) = zip.by_index(i) else {
                continue;
            };
            if entry.is_dir() {
                continue;
            }
            if entry.encrypted() {
                skipped.push(SkipReason::Encrypted);
                continue;
            }
            // zip 9 validates names; an invalid name must not let a member skip
            // scanning, so fall back to the raw bytes for display.
            let member = entry.name().map_or_else(
                |_| String::from_utf8_lossy(entry.name_raw()).into_owned(),
                std::borrow::Cow::into_owned,
            );
            let path = inner.map_or_else(|| member.clone(), |p| format!("{p}>{member}"));
            let declared = entry.size();
            let compressed = entry.compressed_size().max(1);
            if declared > 1024 * 1024 && declared / compressed > limits.max_compression_ratio {
                findings.push(Finding {
                    verdict: Verdict::new(
                        ThreatLevel::Suspicious,
                        DetectionLayer::Heuristic,
                        Some("Heur.ZipBomb"),
                        80,
                    ),
                    inner_path: Some(path),
                    details: vec![format!("ratio {}:1", declared / compressed)],
                });
                skipped.push(SkipReason::ArchiveLimit);
                return;
            }
            let remaining = limits.max_unpacked_total.saturating_sub(budget.unpacked);
            let cap = remaining.min(limits.max_file_size);
            if declared > cap {
                skipped.push(SkipReason::ArchiveLimit);
                continue;
            }
            // Never trust the declared size: read at most cap + 1 bytes.
            let mut buf = Vec::with_capacity(usize::try_from(declared.min(cap)).unwrap_or(0));
            if (&mut entry).take(cap + 1).read_to_end(&mut buf).is_err() {
                continue;
            }
            if buf.len() as u64 > cap {
                skipped.push(SkipReason::ArchiveLimit);
                continue;
            }
            budget.unpacked += buf.len() as u64;
            drop(entry);
            self.scan_object(
                name,
                Some(&path),
                &buf,
                None,
                depth + 1,
                budget,
                findings,
                skipped,
            );
        }
    }
}

/// Largest central directory we hand to the ZIP parser (16 MiB ≈ 200k entries).
const MAX_CENTRAL_DIRECTORY: u64 = 16 * 1024 * 1024;

/// Declared `(entries, central_directory_bytes)` from the (ZIP64) end-of-central-
/// directory record, or `None` if it cannot be found.
fn zip_directory_size(data: &[u8]) -> Option<(u64, u64)> {
    const EOCD: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
    const ZIP64_LOCATOR: [u8; 4] = [0x50, 0x4b, 0x06, 0x07];
    const ZIP64_EOCD: [u8; 4] = [0x50, 0x4b, 0x06, 0x06];
    let u16_at = |o: usize| {
        data.get(o..o + 2)
            .map(|b| u64::from(u16::from_le_bytes([b[0], b[1]])))
    };
    let u32_at = |o: usize| {
        data.get(o..o + 4)
            .map(|b| u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]])))
    };
    let u64_at = |o: usize| {
        data.get(o..o + 8)
            .and_then(|b| b.try_into().ok())
            .map(u64::from_le_bytes)
    };
    // EOCD is 22 bytes plus a comment of at most 65 535 bytes.
    let start = data.len().saturating_sub(22 + 65_535);
    let pos = (start..data.len().saturating_sub(21))
        .rev()
        .find(|&i| data[i..i + 4] == EOCD)?;
    let mut entries = u16_at(pos + 10)?;
    let mut cd_size = u32_at(pos + 12)?;
    if (entries == 0xFFFF || cd_size == 0xFFFF_FFFF)
        && pos >= 20
        && data[pos - 20..pos - 16] == ZIP64_LOCATOR
    {
        let rec = usize::try_from(u64_at(pos - 20 + 8)?).ok()?;
        if data.get(rec..rec + 4)? == ZIP64_EOCD {
            entries = u64_at(rec + 32)?;
            cd_size = u64_at(rec + 40)?;
        }
    }
    Some((entries, cd_size))
}

/// Read until `buf` is full or EOF.
fn read_full(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

fn verdict_from_rule(rule: &yara_x::Rule<'_, '_>) -> Verdict {
    let mut level = ThreatLevel::Malicious;
    let mut name = rule.identifier().to_owned();
    let mut confidence: Option<u8> = None;
    for (key, value) in rule.metadata() {
        match (key, value) {
            ("severity", yara_x::MetaValue::String(s)) => {
                level = match s {
                    "suspicious" => ThreatLevel::Suspicious,
                    "pup" => ThreatLevel::Pup,
                    _ => ThreatLevel::Malicious,
                };
            }
            ("name", yara_x::MetaValue::String(s)) => s.clone_into(&mut name),
            ("confidence", yara_x::MetaValue::Integer(i)) => {
                confidence = Some(u8::try_from(i.clamp(0, 100)).unwrap_or(100));
            }
            _ => {}
        }
    }
    let default_conf = if level == ThreatLevel::Malicious {
        100
    } else {
        75
    };
    Verdict::new(
        level,
        DetectionLayer::Signature,
        Some(&name),
        confidence.unwrap_or(default_conf),
    )
}

fn combine(findings: &[Finding]) -> Verdict {
    findings.iter().map(|f| f.verdict.clone()).fold(
        Verdict::unknown(DetectionLayer::Signature),
        Verdict::combine,
    )
}

/// Build the EICAR anti-malware test string at runtime (never stored as a
/// literal so this source file itself is not flagged by other scanners).
pub fn eicar() -> Vec<u8> {
    let parts = [
        "X5O!P%@AP[4\\PZX54(P^)7CC)7}$",
        "EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$",
        "H+H*",
    ];
    parts.concat().into_bytes()
}

#[cfg(test)]
mod tests;
