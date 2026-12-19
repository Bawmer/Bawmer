//! # ss-update — signature updates
//!
//! An update **repository** (a directory, or the same tree served over HTTPS)
//! holds:
//!
//! ```text
//! manifest.ssm              signed manifest (below)
//! bundles/<version>.ssdb    full signed signature bundles
//! deltas/<from>-<to>.ssdelta zstd patches: compress(new, dictionary = old)
//! ```
//!
//! **Manifest** (`SSMANIF1`): `magic(8) | key_id(32) | len u32 LE | JSON | Ed25519 sig(64)`
//! over everything before the signature. The JSON carries a monotonic
//! `manifest_version`, `issued_at` and `expires_at`. The client:
//!
//! * verifies the signature against the same pinned keys as bundles;
//! * refuses a manifest older than the last one it accepted (replay);
//! * refuses an **expired** manifest (audit P2-3, freeze attack): a network
//!   attacker who replays an old but validly signed manifest cannot keep
//!   clients on stale signatures past the expiry, and the status shows stale;
//! * downloads the delta from its current version if listed (falls back to the
//!   full bundle), checks the result's SHA-256 against the manifest, and
//!   installs through `SigStore::install`, which verifies the bundle signature,
//!   enforces version monotonicity and compiles the rules before activation.
//!
//! Deltas are unsigned; they only need to reproduce bytes whose hash the
//! signed manifest names.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ss_sigdb::{SigDbError, SigStore};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

const MANIFEST_MAGIC: &[u8; 8] = b"SSMANIF1";
const DELTA_MAGIC: &[u8; 8] = b"SSDELTA1";
/// Largest manifest accepted.
pub const MAX_MANIFEST: u64 = 1024 * 1024;
/// Largest bundle or delta download accepted (64 MiB, the bundle payload cap).
pub const MAX_ARTIFACT: u64 = 64 * 1024 * 1024 + 1024;

/// Update errors.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    /// Malformed manifest or delta.
    #[error("malformed {0}")]
    Malformed(&'static str),
    /// Signature problems.
    #[error("manifest signed by untrusted key {0}")]
    UntrustedKey(String),
    /// Bad signature.
    #[error("manifest signature invalid")]
    BadSignature,
    /// Manifest expired.
    #[error("update manifest expired at {expired_at} (now {now}); signatures may be stale")]
    Expired {
        /// Expiry (Unix seconds).
        expired_at: u64,
        /// Current time.
        now: u64,
    },
    /// Manifest older than one already seen.
    #[error("manifest version {offered} is older than the last accepted {seen}")]
    Replay {
        /// Offered.
        offered: u64,
        /// Seen.
        seen: u64,
    },
    /// Downloaded artifact does not match the manifest.
    #[error("{0} hash mismatch")]
    HashMismatch(String),
    /// Source / transport.
    #[error("fetch {0}: {1}")]
    Fetch(String, String),
    /// Bundle installation.
    #[error(transparent)]
    SigDb(#[from] SigDbError),
    /// JSON.
    #[error("manifest json: {0}")]
    Json(#[from] serde_json::Error),
    /// I/O.
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

/// Result alias.
pub type Result<T> = std::result::Result<T, UpdateError>;

/// A downloadable file listed in the manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artifact {
    /// Path relative to the repository root.
    pub file: String,
    /// Lower-case hex SHA-256 of the file (for deltas: of the *resulting* bundle).
    pub sha256: String,
    /// Size in bytes.
    pub size: u64,
}

/// A delta from an older bundle version to `latest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delta {
    /// Base version.
    pub from: u64,
    /// Patch file.
    pub patch: Artifact,
}

/// Signed manifest body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// Monotonic manifest counter.
    pub manifest_version: u64,
    /// Unix seconds.
    pub issued_at: u64,
    /// Unix seconds after which clients refuse this manifest.
    pub expires_at: u64,
    /// Latest bundle version.
    pub latest_version: u64,
    /// The full latest bundle.
    pub bundle: Artifact,
    /// Deltas to the latest bundle from recent versions.
    pub deltas: Vec<Delta>,
}

// ---------------------------------------------------------------------------
// Manifest encoding
// ---------------------------------------------------------------------------

/// Sign and encode a manifest.
///
/// # Errors
/// JSON errors.
pub fn encode_manifest(m: &Manifest, key: &SigningKey) -> Result<Vec<u8>> {
    let json = serde_json::to_vec(m)?;
    let mut out = Vec::with_capacity(json.len() + 108);
    out.extend_from_slice(MANIFEST_MAGIC);
    out.extend_from_slice(&Sha256::digest(key.verifying_key().as_bytes()));
    out.extend_from_slice(
        &u32::try_from(json.len())
            .map_err(|_| UpdateError::Malformed("manifest"))?
            .to_le_bytes(),
    );
    out.extend_from_slice(&json);
    let sig = key.sign(&out);
    out.extend_from_slice(&sig.to_bytes());
    Ok(out)
}

/// Verify and decode a manifest (signature only; freshness is checked by [`check_fresh`]).
///
/// # Errors
/// Untrusted key, bad signature, malformed data.
pub fn decode_manifest(bytes: &[u8], trusted: &[VerifyingKey]) -> Result<Manifest> {
    if bytes.len() < 8 + 32 + 4 + 64 || &bytes[..8] != MANIFEST_MAGIC {
        return Err(UpdateError::Malformed("manifest"));
    }
    let len = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]) as usize;
    if bytes.len() != 44 + len + 64 {
        return Err(UpdateError::Malformed("manifest length"));
    }
    let kid = &bytes[8..40];
    let key = trusted
        .iter()
        .find(|k| Sha256::digest(k.as_bytes()).as_slice() == kid)
        .ok_or_else(|| UpdateError::UntrustedKey(hex::encode(kid)))?;
    let (signed, sig) = bytes.split_at(44 + len);
    let sig = Signature::from_slice(sig).map_err(|_| UpdateError::BadSignature)?;
    key.verify_strict(signed, &sig)
        .map_err(|_| UpdateError::BadSignature)?;
    let m: Manifest = serde_json::from_slice(&bytes[44..44 + len])?;
    for a in std::iter::once(&m.bundle).chain(m.deltas.iter().map(|d| &d.patch)) {
        safe_rel(&a.file)?;
    }
    Ok(m)
}

/// Freshness and replay checks.
///
/// # Errors
/// [`UpdateError::Expired`] or [`UpdateError::Replay`].
pub fn check_fresh(m: &Manifest, now: u64, last_seen: Option<u64>) -> Result<()> {
    if now >= m.expires_at {
        return Err(UpdateError::Expired {
            expired_at: m.expires_at,
            now,
        });
    }
    if let Some(seen) = last_seen {
        if m.manifest_version < seen {
            return Err(UpdateError::Replay {
                offered: m.manifest_version,
                seen,
            });
        }
    }
    Ok(())
}

/// Repository paths must be plain relative paths (no `..`, no absolute, no `\`).
fn safe_rel(rel: &str) -> Result<&str> {
    let ok = !rel.is_empty()
        && !rel.starts_with('/')
        && !rel.contains('\\')
        && !rel.contains(':')
        && rel
            .split('/')
            .all(|c| !c.is_empty() && c != "." && c != "..");
    if ok {
        Ok(rel)
    } else {
        Err(UpdateError::Malformed("artifact path"))
    }
}

// ---------------------------------------------------------------------------
// Deltas
// ---------------------------------------------------------------------------

/// Create a delta: `new` compressed with `old` as the zstd dictionary.
///
/// # Errors
/// zstd errors.
pub fn make_delta(from: u64, to: u64, old: &[u8], new: &[u8]) -> Result<Vec<u8>> {
    let mut c = zstd::bulk::Compressor::with_dictionary(19, old)?;
    let body = c.compress(new)?;
    let mut out = Vec::with_capacity(body.len() + 32);
    out.extend_from_slice(DELTA_MAGIC);
    out.extend_from_slice(&from.to_le_bytes());
    out.extend_from_slice(&to.to_le_bytes());
    out.extend_from_slice(&u64::try_from(new.len()).unwrap_or(u64::MAX).to_le_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

/// Apply a delta to `old`, returning the new bundle bytes.
///
/// # Errors
/// Malformed delta, wrong base version, size limits.
pub fn apply_delta(delta: &[u8], old_version: u64, old: &[u8]) -> Result<Vec<u8>> {
    if delta.len() < 32 || &delta[..8] != DELTA_MAGIC {
        return Err(UpdateError::Malformed("delta"));
    }
    let rd = |o: usize| u64::from_le_bytes(delta[o..o + 8].try_into().unwrap_or([0; 8]));
    if rd(8) != old_version {
        return Err(UpdateError::Malformed("delta base version"));
    }
    let size = rd(24);
    if size > MAX_ARTIFACT {
        return Err(UpdateError::Malformed("delta output size"));
    }
    let mut d = zstd::bulk::Decompressor::with_dictionary(old)?;
    let out = d.decompress(
        &delta[32..],
        usize::try_from(size).map_err(|_| UpdateError::Malformed("delta"))?,
    )?;
    if out.len() as u64 != size {
        return Err(UpdateError::Malformed("delta output length"));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Sources
// ---------------------------------------------------------------------------

/// Where updates come from.
pub trait Source: Send + Sync {
    /// Fetch `rel` (already validated as a safe relative path), at most `max` bytes.
    ///
    /// # Errors
    /// Transport errors.
    fn get(&self, rel: &str, max: u64) -> Result<Vec<u8>>;
    /// Human-readable location.
    fn describe(&self) -> String;
}

/// A local directory (also used for USB/offline updates).
#[derive(Debug, Clone)]
pub struct DirSource(pub PathBuf);

impl Source for DirSource {
    fn get(&self, rel: &str, max: u64) -> Result<Vec<u8>> {
        let p = self.0.join(safe_rel(rel)?);
        let f = std::fs::File::open(&p)
            .map_err(|e| UpdateError::Fetch(p.display().to_string(), e.to_string()))?;
        read_capped(f, max, rel)
    }
    fn describe(&self) -> String {
        self.0.display().to_string()
    }
}

/// An HTTP(S) base URL. Integrity comes from the signed manifest, so plain
/// HTTP is tolerated for local mirrors; HTTPS is recommended.
#[derive(Debug, Clone)]
pub struct HttpSource {
    base: String,
    agent: ureq::Agent,
}

impl HttpSource {
    /// New source for `base` (e.g. `https://updates.example.com/stable`).
    pub fn new(base: &str) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout(Duration::from_secs(120))
            .user_agent(concat!("SecureShield-Updater/", env!("CARGO_PKG_VERSION")))
            .redirects(3)
            // An https source never follows a redirect to plain http.
            .https_only(base.starts_with("https://"))
            .build();
        Self {
            base: base.trim_end_matches('/').to_owned(),
            agent,
        }
    }
}

impl Source for HttpSource {
    fn get(&self, rel: &str, max: u64) -> Result<Vec<u8>> {
        let url = format!("{}/{}", self.base, safe_rel(rel)?);
        let resp = self
            .agent
            .get(&url)
            .call()
            .map_err(|e| UpdateError::Fetch(url.clone(), e.to_string()))?;
        read_capped(resp.into_reader(), max, rel)
    }
    fn describe(&self) -> String {
        self.base.clone()
    }
}

/// Build a source from a configured location: `file:///path`, a plain path,
/// or an `http(s)://` URL.
pub fn source_from(location: &str) -> Box<dyn Source> {
    if location.starts_with("http://") || location.starts_with("https://") {
        Box::new(HttpSource::new(location))
    } else {
        let p = location.strip_prefix("file://").unwrap_or(location);
        Box::new(DirSource(PathBuf::from(p)))
    }
}

fn read_capped(r: impl Read, max: u64, what: &str) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    r.take(max + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > max {
        return Err(UpdateError::Fetch(
            what.into(),
            format!("larger than {max} bytes"),
        ));
    }
    Ok(buf)
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

/// What an update run did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Already on the latest version.
    UpToDate {
        /// Active version.
        version: u64,
    },
    /// A new bundle was installed.
    Installed {
        /// Previous version (if any).
        from: Option<u64>,
        /// New version.
        to: u64,
        /// Installed from a delta (vs the full bundle).
        via_delta: bool,
        /// Bytes downloaded (excluding the manifest).
        downloaded: u64,
        /// Accepted manifest version (persist it as `last_seen`).
        manifest_version: u64,
    },
}

/// Check `source` and install the latest bundle into `store` if newer.
/// `validate` must fully load the bundle (engine compile check).
///
/// Returns the outcome and the accepted manifest version.
///
/// # Errors
/// Any verification, freshness, transport or installation error. On error the
/// active bundle is unchanged.
pub fn update<F>(
    source: &dyn Source,
    store: &SigStore,
    last_seen: Option<u64>,
    now: u64,
    validate: F,
) -> Result<(Outcome, u64)>
where
    F: Fn(&ss_sigdb::Bundle) -> std::result::Result<(), String>,
{
    let raw = source.get("manifest.ssm", MAX_MANIFEST)?;
    let m = decode_manifest(&raw, store.trusted_keys())?;
    check_fresh(&m, now, last_seen)?;
    let current = store.current_version();
    if current.is_some_and(|v| v >= m.latest_version) {
        return Ok((
            Outcome::UpToDate {
                version: current.unwrap_or(0),
            },
            m.manifest_version,
        ));
    }

    // Try a delta from the active version first.
    let mut downloaded = 0u64;
    let mut new_bytes: Option<Vec<u8>> = None;
    let mut via_delta = false;
    if let (Some(cur), Some(d)) = (
        current,
        current.and_then(|c| m.deltas.iter().find(|d| d.from == c)),
    ) {
        if let Ok(patch) = source.get(&d.patch.file, MAX_ARTIFACT) {
            downloaded += patch.len() as u64;
            if let Ok(base) = store.current_bytes() {
                if let Ok(out) = apply_delta(&patch, cur, &base) {
                    if hex::encode(Sha256::digest(&out)) == d.patch.sha256 {
                        new_bytes = Some(out);
                        via_delta = true;
                    }
                }
            }
        }
    }
    let bytes = if let Some(b) = new_bytes {
        b
    } else {
        let b = source.get(&m.bundle.file, MAX_ARTIFACT)?;
        downloaded += b.len() as u64;
        if hex::encode(Sha256::digest(&b)) != m.bundle.sha256 {
            return Err(UpdateError::HashMismatch(m.bundle.file.clone()));
        }
        b
    };
    let installed = store.install(&bytes, validate)?;
    if installed.version != m.latest_version {
        return Err(UpdateError::Malformed(
            "bundle version differs from manifest",
        ));
    }
    Ok((
        Outcome::Installed {
            from: current,
            to: installed.version,
            via_delta,
            downloaded,
            manifest_version: m.manifest_version,
        },
        m.manifest_version,
    ))
}

// ---------------------------------------------------------------------------
// Publisher
// ---------------------------------------------------------------------------

/// Publish `bundle` into repository `repo`: store it, write deltas from up to
/// `keep_deltas` previous bundles found in the repository, and write a new
/// signed manifest valid for `valid_for` seconds.
///
/// # Errors
/// The bundle must verify against `key`; I/O errors.
pub fn publish(
    repo: &Path,
    bundle: &[u8],
    key: &SigningKey,
    now: u64,
    valid_for: u64,
    keep_deltas: usize,
) -> Result<Manifest> {
    let b = ss_sigdb::decode_verified(bundle, &[key.verifying_key()])?;
    std::fs::create_dir_all(repo.join("bundles"))?;
    std::fs::create_dir_all(repo.join("deltas"))?;

    let prev_manifest = std::fs::read(repo.join("manifest.ssm"))
        .ok()
        .and_then(|raw| decode_manifest(&raw, &[key.verifying_key()]).ok());
    if let Some(p) = &prev_manifest {
        if b.version <= p.latest_version {
            return Err(UpdateError::SigDb(SigDbError::NotNewer {
                offered: b.version,
                installed: p.latest_version,
            }));
        }
    }
    let bundle_rel = format!("bundles/{}.ssdb", b.version);
    std::fs::write(repo.join(&bundle_rel), bundle)?;

    let mut olds: Vec<u64> = std::fs::read_dir(repo.join("bundles"))?
        .filter_map(std::result::Result::ok)
        .filter_map(|e| {
            e.file_name()
                .to_str()
                .and_then(|n| n.strip_suffix(".ssdb"))
                .and_then(|v| v.parse().ok())
        })
        .filter(|&v| v < b.version)
        .collect();
    olds.sort_unstable_by(|a, b| b.cmp(a));
    let sha_new = hex::encode(Sha256::digest(bundle));
    let mut deltas = Vec::new();
    for from in olds.into_iter().take(keep_deltas) {
        let old = std::fs::read(repo.join(format!("bundles/{from}.ssdb")))?;
        let patch = make_delta(from, b.version, &old, bundle)?;
        let rel = format!("deltas/{from}-{}.ssdelta", b.version);
        std::fs::write(repo.join(&rel), &patch)?;
        deltas.push(Delta {
            from,
            patch: Artifact {
                file: rel,
                sha256: sha_new.clone(),
                size: patch.len() as u64,
            },
        });
    }
    let m = Manifest {
        manifest_version: prev_manifest.map_or(1, |p| p.manifest_version + 1),
        issued_at: now,
        expires_at: now + valid_for,
        latest_version: b.version,
        bundle: Artifact {
            file: bundle_rel,
            sha256: sha_new,
            size: bundle.len() as u64,
        },
        deltas,
    };
    let enc = encode_manifest(&m, key)?;
    let tmp = repo.join("manifest.ssm.tmp");
    std::fs::write(&tmp, &enc)?;
    std::fs::rename(&tmp, repo.join("manifest.ssm"))?;
    Ok(m)
}

#[cfg(test)]
mod tests;
