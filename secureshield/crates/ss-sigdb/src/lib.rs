//! # ss-sigdb — signed signature bundles
//!
//! A bundle carries everything the static detection layers need: YARA-X rule
//! source and exact SHA-256 hash signatures. Wire format (`.ssdb`):
//!
//! ```text
//! offset size  field
//! 0      8     magic  b"SSSIGDB1"
//! 8      8     version (u64 LE, strictly monotonic)
//! 16     8     published_at (u64 LE, Unix seconds)
//! 24     32    key_id = SHA-256(signing public key)
//! 56     4     payload length N (u32 LE)
//! 60     N     payload = zstd(JSON BundleBody)
//! 60+N   64    Ed25519 signature over bytes [0, 60+N)
//! ```
//!
//! Security properties:
//! * **Authenticity** — the signature is checked against a pinned set of
//!   trusted keys *before* the payload is decompressed or parsed.
//! * **Rollback protection** — [`SigStore::install`] rejects versions that are
//!   not newer than the installed one; [`SigStore::rollback`] is an explicit,
//!   audited operation that only restores the immediately previous bundle.
//! * **Atomicity** — new bundles are written to a temp file, fsynced and then
//!   renamed into place; a validator (YARA-X compile check) runs before the
//!   swap, so a broken bundle never becomes active.
//! * **Bounded parsing** — payload and decompressed sizes are capped.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ss_core::verdict::ThreatLevel;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 8] = b"SSSIGDB1";
const HEADER_LEN: usize = 60;
const SIG_LEN: usize = 64;
/// Maximum compressed payload accepted (64 MiB).
pub const MAX_PAYLOAD: usize = 64 * 1024 * 1024;
/// Maximum decompressed payload accepted (512 MiB).
pub const MAX_DECOMPRESSED: u64 = 512 * 1024 * 1024;

/// Errors from building, verifying or installing bundles.
#[derive(Debug, thiserror::Error)]
pub enum SigDbError {
    /// Wrong magic, truncated data or bad lengths.
    #[error("malformed bundle: {0}")]
    Malformed(&'static str),
    /// Signed by a key that is not in the trust store.
    #[error("bundle signed by untrusted key {0}")]
    UntrustedKey(String),
    /// Signature does not verify.
    #[error("bundle signature invalid")]
    BadSignature,
    /// Not newer than the installed bundle.
    #[error("bundle version {offered} is not newer than installed {installed}")]
    NotNewer {
        /// Offered version.
        offered: u64,
        /// Installed version.
        installed: u64,
    },
    /// The validator (rule compilation) rejected the bundle.
    #[error("bundle failed validation: {0}")]
    Invalid(String),
    /// This version was rolled back as bad and may not be installed again.
    #[error("bundle version {0} was rolled back as bad and cannot be reinstalled")]
    Revoked(u64),
    /// No previous bundle to roll back to.
    #[error("no previous bundle available for rollback")]
    NoPrevious,
    /// No bundle installed yet.
    #[error("no signature bundle installed — run `ssctl sigdb install <file>`")]
    NotInstalled,
    /// Key file problems.
    #[error("key error: {0}")]
    Key(String),
    /// Payload JSON error.
    #[error("payload: {0}")]
    Json(#[from] serde_json::Error),
    /// I/O error.
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

/// Result alias.
pub type Result<T> = std::result::Result<T, SigDbError>;

/// An exact-match hash signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HashSig {
    /// Lower-case hex SHA-256.
    pub sha256: String,
    /// Detection name.
    pub name: String,
    /// Severity (`malicious`, `suspicious`, `pup`).
    pub level: SigLevel,
}

/// Severity stored in bundles (subset of [`ThreatLevel`] that a signature may assert).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SigLevel {
    /// Confirmed malware.
    Malicious,
    /// Suspicious.
    Suspicious,
    /// Potentially unwanted.
    Pup,
}

impl From<SigLevel> for ThreatLevel {
    fn from(l: SigLevel) -> Self {
        match l {
            SigLevel::Malicious => ThreatLevel::Malicious,
            SigLevel::Suspicious => ThreatLevel::Suspicious,
            SigLevel::Pup => ThreatLevel::Pup,
        }
    }
}

/// Signed content of a bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct BundleBody {
    /// YARA-X rule source (one or more files concatenated, namespaces allowed).
    pub yara_rules: String,
    /// Exact hash signatures.
    pub hashes: Vec<HashSig>,
    /// Web shield reputation lists (absent in bundles before Phase 6).
    #[serde(default)]
    pub web: WebLists,
    /// Breach catalogue, exposed e-mail keys and exposed password hashes
    /// (absent in bundles before Phase 7).
    #[serde(default)]
    pub breaches: BreachData,
}

/// Web reputation category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WebCategory {
    /// Malware distribution.
    Malware,
    /// Phishing / fake sites.
    Phishing,
    /// Command-and-control servers.
    C2,
    /// Cross-site trackers.
    Trackers,
    /// Advertising.
    Ads,
    /// Suspicious (low reputation, scams, heuristics).
    Suspicious,
}

impl WebCategory {
    /// All categories.
    pub const ALL: [Self; 6] = [
        Self::Malware,
        Self::Phishing,
        Self::C2,
        Self::Trackers,
        Self::Ads,
        Self::Suspicious,
    ];

    /// Stable key (`malware`, `phishing`, ...).
    pub const fn key(self) -> &'static str {
        match self {
            Self::Malware => "malware",
            Self::Phishing => "phishing",
            Self::C2 => "c2",
            Self::Trackers => "trackers",
            Self::Ads => "ads",
            Self::Suspicious => "suspicious",
        }
    }

    /// Parse a key.
    pub fn from_key(k: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.key() == k)
    }
}

/// A listed domain (matches the domain and all its subdomains).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebDomain {
    /// Lower-case ASCII (punycode) domain.
    pub domain: String,
    /// Category.
    pub category: WebCategory,
}

/// A listed URL prefix (`host/path...`, scheme-less, lower-case host).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebUrl {
    /// Prefix.
    pub prefix: String,
    /// Category.
    pub category: WebCategory,
}

/// A brand protected by the look-alike heuristics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebBrand {
    /// Brand label as it appears in domains (`paypal`).
    pub name: String,
    /// Registrable domains that legitimately belong to the brand.
    pub domains: Vec<String>,
}

/// Web shield lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct WebLists {
    /// Domains.
    pub domains: Vec<WebDomain>,
    /// URL prefixes.
    pub urls: Vec<WebUrl>,
    /// Protected brands.
    pub brands: Vec<WebBrand>,
    /// Companies behind tracker and ad domains (privacy report).
    pub owners: Vec<TrackerOwner>,
}

/// The company behind a set of tracker / ad domains.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TrackerOwner {
    /// Company / network name.
    pub owner: String,
    /// Domains (with subdomains).
    pub domains: Vec<String>,
}

/// One known data breach.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Breach {
    /// Stable id (`examplecorp-2024`).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Site the accounts belong to (for "change password" guidance).
    pub domain: String,
    /// Date of the breach (`YYYY-MM-DD`).
    pub date: String,
    /// When it became known / was added (`YYYY-MM-DD`).
    pub added: String,
    /// Exposed data classes (`email`, `password`, `name`, `phone`, …).
    pub fields: Vec<String>,
    /// Number of affected accounts.
    pub accounts: u64,
    /// Short description.
    pub description: String,
}

/// E-mail addresses found in breaches, as [`email_key`]s.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Exposure {
    /// [`email_key`] of the address.
    pub key: String,
    /// Breach ids.
    pub breaches: Vec<String>,
}

/// Breach monitoring data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BreachData {
    /// Catalogue.
    pub breaches: Vec<Breach>,
    /// Exposed addresses.
    pub exposures: Vec<Exposure>,
    /// Exposed passwords: upper-case SHA-1 hex, optionally `:count`.
    pub pwned: Vec<String>,
}

/// Lower-case, trimmed e-mail address; `None` if it does not look like one.
pub fn normalize_email(email: &str) -> Option<String> {
    let e = email.trim().to_lowercase();
    let (local, domain) = e.rsplit_once('@')?;
    (!local.is_empty()
        && domain.contains('.')
        && e.len() <= 254
        && !e.chars().any(|c| c.is_whitespace() || c.is_control()))
    .then_some(e)
}

/// Lookup key of an e-mail address: hex SHA-256 of
/// `"ss-breach-v1|" + normalised address`. Only keys are shipped and sent to
/// the service, never addresses (a key is not secret against someone who
/// guesses the address, but it is no plain list either).
pub fn email_key(email: &str) -> Option<String> {
    use sha2::Digest;
    let e = normalize_email(email)?;
    Some(hex::encode(sha2::Sha256::digest(
        format!("ss-breach-v1|{e}").as_bytes(),
    )))
}

/// Publisher-side source of [`BreachData`] (`signatures/breaches.json`):
/// plain addresses and passwords, turned into keys and hashes by
/// [`BreachSource::compile`] when the bundle is built.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BreachSource {
    /// Catalogue.
    pub breaches: Vec<Breach>,
    /// Exposed addresses in plain text.
    pub exposures: Vec<SourceExposure>,
    /// Exposed passwords: plain text, or `sha1:<hex>[:count]`.
    pub passwords: Vec<String>,
}

/// One exposed address in a [`BreachSource`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SourceExposure {
    /// Address.
    pub email: String,
    /// Breach ids.
    pub breaches: Vec<String>,
}

impl BreachSource {
    /// Hash addresses and passwords; drops invalid addresses and unknown
    /// breach ids.
    pub fn compile(&self) -> BreachData {
        use sha1::Digest;
        let known: std::collections::HashSet<&str> =
            self.breaches.iter().map(|b| b.id.as_str()).collect();
        let mut by_key: std::collections::BTreeMap<String, Vec<String>> =
            std::collections::BTreeMap::new();
        for e in &self.exposures {
            if let Some(k) = email_key(&e.email) {
                let v = by_key.entry(k).or_default();
                for b in &e.breaches {
                    if known.contains(b.as_str()) && !v.contains(b) {
                        v.push(b.clone());
                    }
                }
            }
        }
        BreachData {
            breaches: self.breaches.clone(),
            exposures: by_key
                .into_iter()
                .filter(|(_, b)| !b.is_empty())
                .map(|(key, breaches)| Exposure { key, breaches })
                .collect(),
            pwned: self
                .passwords
                .iter()
                .map(|p| match p.strip_prefix("sha1:") {
                    Some(h) => h.to_ascii_uppercase(),
                    None => hex::encode_upper(sha1::Sha1::digest(p.as_bytes())),
                })
                .collect(),
        }
    }
}

/// Fast lookups over [`BreachData`].
#[derive(Debug, Clone, Default)]
pub struct BreachIndex {
    breaches: std::collections::HashMap<String, Breach>,
    exposures: std::collections::HashMap<String, Vec<String>>,
    pwned: std::collections::HashMap<String, Vec<(String, u64)>>,
}

impl BreachIndex {
    /// Build the index.
    pub fn new(data: &BreachData) -> Self {
        let mut pwned: std::collections::HashMap<String, Vec<(String, u64)>> =
            std::collections::HashMap::new();
        for line in &data.pwned {
            let (hash, count) = line.split_once(':').unwrap_or((line, "1"));
            let hash = hash.trim().to_ascii_uppercase();
            if hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                let (prefix, suffix) = hash.split_at(5);
                pwned
                    .entry(prefix.to_owned())
                    .or_default()
                    .push((suffix.to_owned(), count.trim().parse().unwrap_or(1).max(1)));
            }
        }
        Self {
            breaches: data
                .breaches
                .iter()
                .map(|b| (b.id.clone(), b.clone()))
                .collect(),
            exposures: data
                .exposures
                .iter()
                .map(|e| (e.key.to_ascii_lowercase(), e.breaches.clone()))
                .collect(),
            pwned,
        }
    }

    /// Number of breaches in the catalogue.
    pub fn catalog_len(&self) -> usize {
        self.breaches.len()
    }

    /// Breaches an address key appears in.
    pub fn lookup(&self, key: &str) -> Vec<&Breach> {
        self.exposures
            .get(&key.to_ascii_lowercase())
            .into_iter()
            .flatten()
            .filter_map(|id| self.breaches.get(id))
            .collect()
    }

    /// k-anonymity range: `SUFFIX:count` lines for a 5-hex-digit SHA-1 prefix.
    pub fn pwned_range(&self, prefix: &str) -> Vec<String> {
        self.pwned
            .get(&prefix.to_ascii_uppercase())
            .into_iter()
            .flatten()
            .map(|(s, c)| format!("{s}:{c}"))
            .collect()
    }
}

/// A verified bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundle {
    /// Monotonic version.
    pub version: u64,
    /// Publication time (Unix seconds).
    pub published_at: u64,
    /// Hex key id of the signer.
    pub key_id: String,
    /// Hex SHA-256 of the whole encoded bundle.
    pub sha256: String,
    /// Content.
    pub body: BundleBody,
}

/// Release signing keys pinned into the binary (hex Ed25519 public keys).
/// Only these are trusted by release builds (desktop `--no-default-features`,
/// Android release); development keys come from `<data_dir>/trusted_keys.txt`.
///
/// `preview-2026-12`: signs the baseline bundle shipped with the 0.1 preview
/// installer. The secret key is held offline by the publisher, never in this
/// repository. It is replaced at the production key ceremony (Phase 12).
pub const PINNED_RELEASE_KEYS: &[&str] = &[
    // preview-2026-12
    "6f0decc02f8ed20735268bcb962a463a006f373276bf7c8ad7b11705e92e2d3e",
];

/// Hex SHA-256 of a public key; identifies trusted keys.
pub fn key_id(key: &VerifyingKey) -> String {
    hex::encode(Sha256::digest(key.as_bytes()))
}

/// Encode and sign a bundle.
///
/// # Errors
/// Fails if the payload cannot be serialised or exceeds [`MAX_PAYLOAD`].
pub fn encode(
    body: &BundleBody,
    version: u64,
    published_at: u64,
    key: &SigningKey,
) -> Result<Vec<u8>> {
    let json = serde_json::to_vec(body)?;
    let payload = zstd::bulk::compress(&json, 19)?;
    if payload.len() > MAX_PAYLOAD {
        return Err(SigDbError::Malformed("payload too large"));
    }
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len() + SIG_LEN);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&published_at.to_le_bytes());
    out.extend_from_slice(&Sha256::digest(key.verifying_key().as_bytes()));
    let len =
        u32::try_from(payload.len()).map_err(|_| SigDbError::Malformed("payload too large"))?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&payload);
    let sig = key.sign(&out);
    out.extend_from_slice(&sig.to_bytes());
    Ok(out)
}

fn read_u64(b: &[u8], at: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(a)
}

/// Parse only the header (no verification) — for status displays.
///
/// # Errors
/// Fails on malformed headers.
pub fn peek_version(bytes: &[u8]) -> Result<u64> {
    if bytes.len() < HEADER_LEN + SIG_LEN || &bytes[..8] != MAGIC {
        return Err(SigDbError::Malformed("bad magic or truncated"));
    }
    Ok(read_u64(bytes, 8))
}

/// Verify against `trusted` keys and decode.
///
/// # Errors
/// Untrusted key, bad signature, malformed or oversized payload.
pub fn decode_verified(bytes: &[u8], trusted: &[VerifyingKey]) -> Result<Bundle> {
    if bytes.len() < HEADER_LEN + SIG_LEN || &bytes[..8] != MAGIC {
        return Err(SigDbError::Malformed("bad magic or truncated"));
    }
    let mut len4 = [0u8; 4];
    len4.copy_from_slice(&bytes[56..60]);
    let n = u32::from_le_bytes(len4) as usize;
    if n > MAX_PAYLOAD || bytes.len() != HEADER_LEN + n + SIG_LEN {
        return Err(SigDbError::Malformed("length mismatch"));
    }
    let kid = &bytes[24..56];
    let key = trusted
        .iter()
        .find(|k| Sha256::digest(k.as_bytes()).as_slice() == kid)
        .ok_or_else(|| SigDbError::UntrustedKey(hex::encode(kid)))?;
    let (signed, sig) = bytes.split_at(HEADER_LEN + n);
    let sig = Signature::from_slice(sig).map_err(|_| SigDbError::BadSignature)?;
    key.verify_strict(signed, &sig)
        .map_err(|_| SigDbError::BadSignature)?;

    // Only now touch the payload.
    let mut json = Vec::new();
    zstd::stream::read::Decoder::new(&bytes[HEADER_LEN..HEADER_LEN + n])?
        .take(MAX_DECOMPRESSED + 1)
        .read_to_end(&mut json)?;
    if json.len() as u64 > MAX_DECOMPRESSED {
        return Err(SigDbError::Malformed("decompressed payload too large"));
    }
    let body: BundleBody = serde_json::from_slice(&json)?;
    for h in &body.hashes {
        if h.sha256.len() != 64
            || !h
                .sha256
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            return Err(SigDbError::Malformed(
                "hash signature is not lower-case hex SHA-256",
            ));
        }
    }
    Ok(Bundle {
        version: read_u64(bytes, 8),
        published_at: read_u64(bytes, 16),
        key_id: hex::encode(kid),
        sha256: hex::encode(Sha256::digest(bytes)),
        body,
    })
}

// ---------------------------------------------------------------------------
// Keys
// ---------------------------------------------------------------------------

/// Generate a new signing key from the OS CSPRNG.
///
/// # Errors
/// Fails if the OS RNG is unavailable.
pub fn generate_key() -> Result<SigningKey> {
    let mut seed = [0u8; 32];
    getrandom::getrandom(&mut seed).map_err(|e| SigDbError::Key(e.to_string()))?;
    Ok(SigningKey::from_bytes(&seed))
}

/// Parse a hex-encoded 32-byte public key.
///
/// # Errors
/// Fails on bad hex or invalid points.
pub fn parse_public_key(hex_str: &str) -> Result<VerifyingKey> {
    let raw = hex::decode(hex_str.trim()).map_err(|e| SigDbError::Key(e.to_string()))?;
    let arr: [u8; 32] = raw
        .try_into()
        .map_err(|_| SigDbError::Key("public key must be 32 bytes".into()))?;
    VerifyingKey::from_bytes(&arr).map_err(|e| SigDbError::Key(e.to_string()))
}

/// Parse a hex-encoded 32-byte secret key seed.
///
/// # Errors
/// Fails on bad hex or length.
pub fn parse_secret_key(hex_str: &str) -> Result<SigningKey> {
    let raw = hex::decode(hex_str.trim()).map_err(|e| SigDbError::Key(e.to_string()))?;
    let arr: [u8; 32] = raw
        .try_into()
        .map_err(|_| SigDbError::Key("secret key must be 32 bytes".into()))?;
    Ok(SigningKey::from_bytes(&arr))
}

/// Read a trust store file: one hex public key per line, `#` comments allowed.
///
/// # Errors
/// I/O or key parse errors.
pub fn load_trusted_keys(path: &Path) -> Result<Vec<VerifyingKey>> {
    fs::read_to_string(path)?
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(parse_public_key)
        .collect()
}

// ---------------------------------------------------------------------------
// On-disk store with atomic install + rollback
// ---------------------------------------------------------------------------

/// Directory holding `current.ssdb` and `previous.ssdb`.
#[derive(Debug, Clone)]
pub struct SigStore {
    dir: PathBuf,
    trusted: Vec<VerifyingKey>,
}

impl SigStore {
    /// Open (creating the directory) with a set of trusted keys.
    ///
    /// # Errors
    /// I/O errors.
    pub fn open(dir: impl Into<PathBuf>, trusted: Vec<VerifyingKey>) -> Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        Ok(Self { dir, trusted })
    }

    fn current_path(&self) -> PathBuf {
        self.dir.join("current.ssdb")
    }
    fn previous_path(&self) -> PathBuf {
        self.dir.join("previous.ssdb")
    }
    fn revoked_path(&self) -> PathBuf {
        self.dir.join("revoked_versions.txt")
    }

    /// Versions rolled back as bad.
    ///
    /// # Errors
    /// I/O errors other than "not found".
    pub fn revoked(&self) -> Result<Vec<u64>> {
        match fs::read_to_string(self.revoked_path()) {
            Ok(s) => Ok(s.lines().filter_map(|l| l.trim().parse().ok()).collect()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e.into()),
        }
    }

    /// Load and verify the active bundle.
    ///
    /// # Errors
    /// [`SigDbError::NotInstalled`] if none, or verification errors.
    pub fn load_current(&self) -> Result<Bundle> {
        match fs::read(self.current_path()) {
            Ok(b) => decode_verified(&b, &self.trusted),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(SigDbError::NotInstalled),
            Err(e) => Err(e.into()),
        }
    }

    /// Raw bytes of the active bundle (verified), e.g. as the base for a delta.
    ///
    /// # Errors
    /// [`SigDbError::NotInstalled`], verification or I/O errors.
    pub fn current_bytes(&self) -> Result<Vec<u8>> {
        match fs::read(self.current_path()) {
            Ok(b) => {
                decode_verified(&b, &self.trusted)?;
                Ok(b)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(SigDbError::NotInstalled),
            Err(e) => Err(e.into()),
        }
    }

    /// Trusted signing keys of this store.
    pub fn trusted_keys(&self) -> &[VerifyingKey] {
        &self.trusted
    }

    /// Version of the active bundle, if any (verified).
    pub fn current_version(&self) -> Option<u64> {
        self.load_current().ok().map(|b| b.version)
    }

    /// Verify, validate and atomically activate `bytes`. The old bundle becomes
    /// `previous.ssdb`. `validate` must fully exercise the bundle (e.g. compile
    /// its YARA rules); if it fails nothing changes.
    ///
    /// # Errors
    /// Verification, monotonicity, validation or I/O errors.
    pub fn install<F>(&self, bytes: &[u8], validate: F) -> Result<Bundle>
    where
        F: FnOnce(&Bundle) -> std::result::Result<(), String>,
    {
        let bundle = decode_verified(bytes, &self.trusted)?;
        if let Some(installed) = self.current_version() {
            if bundle.version <= installed {
                return Err(SigDbError::NotNewer {
                    offered: bundle.version,
                    installed,
                });
            }
        }
        if self.revoked()?.contains(&bundle.version) {
            return Err(SigDbError::Revoked(bundle.version));
        }
        validate(&bundle).map_err(SigDbError::Invalid)?;

        // create_new: never follow a pre-planted symlink at the temp path.
        let tmp = self.dir.join("incoming.ssdb.tmp");
        match fs::remove_file(&tmp) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        {
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)?;
            f.write_all(bytes)?;
            f.sync_all()?;
        }
        if self.current_path().exists() {
            fs::rename(self.current_path(), self.previous_path())?;
        }
        fs::rename(&tmp, self.current_path())?;
        sync_dir(&self.dir);
        Ok(bundle)
    }

    /// Swap `previous.ssdb` back in (after it is re-verified and validated).
    ///
    /// # Errors
    /// [`SigDbError::NoPrevious`], verification or validation errors.
    pub fn rollback<F>(&self, validate: F) -> Result<Bundle>
    where
        F: FnOnce(&Bundle) -> std::result::Result<(), String>,
    {
        let prev = match fs::read(self.previous_path()) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(SigDbError::NoPrevious)
            }
            Err(e) => return Err(e.into()),
        };
        let bundle = decode_verified(&prev, &self.trusted)?;
        validate(&bundle).map_err(SigDbError::Invalid)?;
        let bad = self.dir.join("rolled-back.ssdb");
        if let Some(bad_version) = self.current_version() {
            // Remember the bad version so a replay of it is refused later.
            let mut f = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.revoked_path())?;
            writeln!(f, "{bad_version}")?;
            f.sync_all()?;
        }
        if self.current_path().exists() {
            fs::rename(self.current_path(), &bad)?;
        }
        fs::rename(self.previous_path(), self.current_path())?;
        sync_dir(&self.dir);
        Ok(bundle)
    }
}

#[cfg(unix)]
fn sync_dir(dir: &Path) {
    if let Ok(d) = fs::File::open(dir) {
        let _ = d.sync_all();
    }
}
#[cfg(not(unix))]
fn sync_dir(_dir: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breach_index_and_email_keys() {
        assert_eq!(
            normalize_email("  Alice@Example.COM "),
            Some("alice@example.com".into())
        );
        assert_eq!(normalize_email("no-at-sign"), None);
        assert_eq!(normalize_email("a@localhost"), None);
        assert_eq!(
            email_key("ALICE@example.com"),
            email_key("alice@example.com")
        );
        let d = BreachData {
            breaches: vec![Breach {
                id: "b1".into(),
                name: "B1".into(),
                ..Breach::default()
            }],
            exposures: vec![Exposure {
                key: email_key("alice@example.com").unwrap(),
                breaches: vec!["b1".into(), "gone".into()],
            }],
            pwned: vec![
                "5BAA61E4C9B93F3F0682250B6CF8331B7EE68FD8:3861493".into(),
                "bad".into(),
            ],
        };
        let i = BreachIndex::new(&d);
        assert_eq!(i.lookup(&email_key("alice@example.com").unwrap()).len(), 1);
        assert_eq!(i.lookup(&email_key("bob@example.com").unwrap()).len(), 0);
        assert_eq!(
            i.pwned_range("5baa6"),
            vec!["1E4C9B93F3F0682250B6CF8331B7EE68FD8:3861493".to_owned()]
        );
        assert_eq!(i.pwned_range("00000").len(), 0);
    }

    fn body(rule: &str) -> BundleBody {
        BundleBody {
            yara_rules: rule.into(),
            hashes: vec![HashSig {
                sha256: "ab".repeat(32),
                name: "Test.Hash".into(),
                level: SigLevel::Malicious,
            }],
            web: WebLists::default(),
            breaches: BreachData::default(),
        }
    }

    #[test]
    fn roundtrip_and_tamper_detection() {
        let k = generate_key().unwrap();
        let bytes = encode(&body("rule a { condition: true }"), 7, 1000, &k).unwrap();
        let b = decode_verified(&bytes, &[k.verifying_key()]).unwrap();
        assert_eq!((b.version, b.published_at), (7, 1000));
        assert_eq!(b.body.hashes.len(), 1);
        assert_eq!(peek_version(&bytes).unwrap(), 7);

        for i in [9, 20, 40, 70, bytes.len() - 1] {
            let mut t = bytes.clone();
            t[i] ^= 1;
            assert!(
                decode_verified(&t, &[k.verifying_key()]).is_err(),
                "flip at {i} accepted"
            );
        }
        assert!(decode_verified(&bytes[..bytes.len() - 1], &[k.verifying_key()]).is_err());
    }

    #[test]
    fn untrusted_key_rejected() {
        let k = generate_key().unwrap();
        let other = generate_key().unwrap();
        let bytes = encode(&body(""), 1, 0, &k).unwrap();
        assert!(matches!(
            decode_verified(&bytes, &[other.verifying_key()]),
            Err(SigDbError::UntrustedKey(_))
        ));
    }

    #[test]
    fn rejects_bad_hash_entries() {
        let k = generate_key().unwrap();
        let mut b = body("");
        b.hashes[0].sha256 = "XYZ".into();
        let bytes = encode(&b, 1, 0, &k).unwrap();
        assert!(matches!(
            decode_verified(&bytes, &[k.verifying_key()]),
            Err(SigDbError::Malformed(_))
        ));
    }

    #[test]
    fn install_is_monotonic_validated_and_rollbackable() {
        let dir = tempfile::tempdir().unwrap();
        let k = generate_key().unwrap();
        let store = SigStore::open(dir.path(), vec![k.verifying_key()]).unwrap();
        assert!(matches!(
            store.load_current(),
            Err(SigDbError::NotInstalled)
        ));

        let v1 = encode(&body("v1"), 1, 0, &k).unwrap();
        let v2 = encode(&body("v2"), 2, 0, &k).unwrap();
        let v3_bad = encode(&body("v3"), 3, 0, &k).unwrap();
        store.install(&v1, |_| Ok(())).unwrap();
        store.install(&v2, |_| Ok(())).unwrap();
        assert_eq!(store.current_version(), Some(2));

        // Replay of an older bundle is refused.
        assert!(matches!(
            store.install(&v1, |_| Ok(())),
            Err(SigDbError::NotNewer {
                offered: 1,
                installed: 2
            })
        ));
        // Failed validation leaves the active bundle untouched.
        assert!(matches!(
            store.install(&v3_bad, |_| Err("syntax".into())),
            Err(SigDbError::Invalid(_))
        ));
        assert_eq!(store.current_version(), Some(2));

        let rb = store.rollback(|_| Ok(())).unwrap();
        assert_eq!(rb.version, 1);
        assert_eq!(store.current_version(), Some(1));
        // The rolled-back bundle cannot be replayed.
        assert!(matches!(
            store.install(&v2, |_| Ok(())),
            Err(SigDbError::Revoked(2))
        ));
        assert_eq!(store.revoked().unwrap(), vec![2]);

        // A symlink planted at the temp path is replaced, not followed.
        #[cfg(unix)]
        {
            let victim = dir.path().join("victim");
            fs::write(&victim, b"keep").unwrap();
            std::os::unix::fs::symlink(&victim, dir.path().join("incoming.ssdb.tmp")).unwrap();
            store.install(&v3_bad, |_| Ok(())).unwrap();
            assert_eq!(fs::read(&victim).unwrap(), b"keep");
            store.rollback(|_| Ok(())).unwrap();
        }
        assert!(matches!(
            store.rollback(|_| Ok(())),
            Err(SigDbError::NoPrevious)
        ));
    }

    #[test]
    fn key_parsing() {
        let k = generate_key().unwrap();
        let pk = parse_public_key(&hex::encode(k.verifying_key().as_bytes())).unwrap();
        assert_eq!(pk, k.verifying_key());
        let sk = parse_secret_key(&hex::encode(k.to_bytes())).unwrap();
        assert_eq!(sk.verifying_key(), pk);
        assert!(parse_public_key("abcd").is_err());
    }
}
