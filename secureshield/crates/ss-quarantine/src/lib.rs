//! # ss-quarantine — encrypted quarantine vault
//!
//! Quarantined files are stored as `<id>.ssq` blobs that cannot execute and
//! cannot be read without the vault key:
//!
//! ```text
//! header (48 bytes, authenticated as AAD on every chunk)
//!   0  8  magic  b"SSQBLOB1"
//!   8  1  format version (1)
//!   9  8  key id  (first 8 bytes of SHA-256(key))
//!  17 19  STREAM nonce prefix
//!  36 12  reserved (zero)
//! body: STREAM-BE32 / XChaCha20-Poly1305, 64 KiB plaintext chunks
//!   plaintext = u32 LE meta_len || meta JSON || original file bytes
//! ```
//!
//! The metadata (original path, hash, detection, mode) lives *inside* the
//! ciphertext so a vault can be re-indexed from blobs alone if the database
//! is lost, without leaking file names to anyone reading the disk.
//!
//! Key storage: Phase 1 keeps a random 256-bit key in `vault.key`
//! (owner-only permissions on Unix; the vault directory is SYSTEM-only on
//! Windows). Phase 2 wraps it with DPAPI (machine scope) in the service.
//!
//! Durability: the blob is written to a temp file, fsynced and renamed
//! **before** the original is deleted. If the original cannot be removed the
//! blob is discarded and an error returned, so state never diverges.

use chacha20poly1305::aead::stream::{DecryptorBE32, EncryptorBE32};
use chacha20poly1305::aead::{KeyInit, Payload};
use chacha20poly1305::XChaCha20Poly1305;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ss_platform::keyprotect;
use ss_platform::securefile::{self, Access, SecureFile};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"SSQBLOB1";
const FORMAT: u8 = 1;
const HEADER_LEN: usize = 48;
const NONCE_LEN: usize = 19;
const CHUNK: usize = 64 * 1024;
const TAG: usize = 16;
const MAX_META: usize = 64 * 1024;

/// Vault errors.
#[derive(Debug, thiserror::Error)]
pub enum QuarantineError {
    /// I/O error.
    #[error("io: {0}")]
    Io(#[from] io::Error),
    /// Decryption/authentication failure (tampered blob or wrong key).
    #[error("blob {0} failed authentication (tampered or wrong key)")]
    Auth(String),
    /// Blob header malformed.
    #[error("blob {0} is malformed: {1}")]
    Malformed(String, &'static str),
    /// Blob encrypted with a different key.
    #[error("blob {id} uses key {blob_key}, vault key is {vault_key}")]
    WrongKey {
        /// Item id.
        id: String,
        /// Key id in blob.
        blob_key: String,
        /// Vault key id.
        vault_key: String,
    },
    /// File changed between scan and quarantine (TOCTOU guard).
    #[error(
        "file changed since it was scanned (expected {expected}, found {found}); not quarantined"
    )]
    FileChanged {
        /// Expected hash.
        expected: String,
        /// Actual hash.
        found: String,
    },
    /// Restored content does not match the recorded hash.
    #[error(
        "restored content hash mismatch (expected {expected}, found {found}); restore aborted"
    )]
    HashMismatch {
        /// Expected hash.
        expected: String,
        /// Actual hash.
        found: String,
    },
    /// Original file could not be deleted (e.g. locked).
    #[error("could not remove original file: {0}")]
    RemoveFailed(io::Error),
    /// Destination exists and overwrite was not requested.
    #[error("destination {0} already exists")]
    DestinationExists(PathBuf),
    /// The restore destination goes through a symlink or junction.
    #[error("refusing to restore through a link or junction: {0}")]
    Redirected(PathBuf),
    /// Unsafe file (link, junction, redirected parent) or OS-level failure.
    #[error(transparent)]
    Platform(#[from] ss_platform::PlatformError),
    /// The vault key could not be (un)wrapped.
    #[error("vault key protection: {0}")]
    KeyProtection(String),
    /// Item not found in the vault.
    #[error("quarantine blob {0} not found")]
    NotFound(String),
    /// Metadata JSON.
    #[error("metadata: {0}")]
    Json(#[from] serde_json::Error),
    /// RNG failure.
    #[error("random number generator unavailable")]
    Rng,
}

/// Result alias.
pub type Result<T> = std::result::Result<T, QuarantineError>;

/// Metadata sealed inside each blob.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlobMeta {
    /// Item id.
    pub id: String,
    /// Original absolute path.
    pub original_path: String,
    /// Hex SHA-256 of the file content.
    pub sha256: String,
    /// File size.
    pub size: u64,
    /// Detection name.
    pub detection_name: String,
    /// Unix seconds.
    pub quarantined_at: i64,
    /// Unix permission bits (restored on Unix).
    pub mode: Option<u32>,
}

/// What the caller knows about the detection when quarantining.
#[derive(Debug, Clone)]
pub struct QuarantineRequest<'a> {
    /// File to quarantine.
    pub path: &'a Path,
    /// Hash from the scan; quarantine aborts if the file no longer matches.
    pub expected_sha256: Option<&'a str>,
    /// Detection name.
    pub detection_name: &'a str,
    /// Unix seconds.
    pub now: i64,
}

/// The vault: a directory of blobs plus a key.
pub struct Vault {
    dir: PathBuf,
    /// Wiped from memory on drop (audit P2-7).
    key: Zeroizing<[u8; 32]>,
    key_id: String,
}

impl std::fmt::Debug for Vault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vault")
            .field("dir", &self.dir)
            .field("key_id", &self.key_id)
            .finish_non_exhaustive()
    }
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).map_err(|_| QuarantineError::Rng)?;
    Ok(b)
}

fn key_id_of(key: &[u8; 32]) -> [u8; 8] {
    let d = Sha256::digest(key);
    let mut id = [0u8; 8];
    id.copy_from_slice(&d[..8]);
    id
}

#[cfg(unix)]
fn restrict(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}
#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)] // signature shared with the Unix variant
fn restrict(_path: &Path, _mode: u32) -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
#[allow(clippy::unnecessary_wraps)] // signature shared with the non-Unix variant
fn mode_of(meta: &fs::Metadata) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    Some(meta.permissions().mode() & 0o7777)
}
#[cfg(not(unix))]
fn mode_of(_meta: &fs::Metadata) -> Option<u32> {
    None
}

/// Read until `buf` is full or EOF; returns bytes read.
/// Load the vault key, unwrapping it with the platform key protection
/// (DPAPI on Windows, audit P2-5). Phase 1 key files (32 raw bytes) and keys
/// wrapped with a non-preferred scheme are rewrapped in place, atomically.
fn load_or_create_key(key_path: &Path) -> Result<Zeroizing<[u8; 32]>> {
    let to_key = |v: &[u8]| -> Result<Zeroizing<[u8; 32]>> {
        let arr: [u8; 32] = v
            .try_into()
            .map_err(|_| QuarantineError::Malformed("vault.key".into(), "key must be 32 bytes"))?;
        Ok(Zeroizing::new(arr))
    };
    let write_wrapped = |key: &[u8; 32], create_new: bool| -> Result<()> {
        let blob =
            keyprotect::protect(key).map_err(|e| QuarantineError::KeyProtection(e.to_string()))?;
        let tmp = key_path.with_extension("key.tmp");
        let target = if create_new { key_path } else { tmp.as_path() };
        if !create_new {
            let _ = fs::remove_file(&tmp);
        }
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(target)?;
        restrict(target, 0o600)?;
        f.write_all(&blob)?;
        f.sync_all()?;
        drop(f);
        if !create_new {
            fs::rename(&tmp, key_path)?;
        }
        Ok(())
    };
    match fs::read(key_path) {
        Ok(raw) => {
            restrict(key_path, 0o600)?;
            let raw = Zeroizing::new(raw);
            if raw.len() == 32 {
                // Phase 1 format: raw key. Rewrap.
                let key = to_key(&raw)?;
                write_wrapped(&key, false)?;
                return Ok(key);
            }
            let plain = keyprotect::unprotect(&raw)
                .map_err(|e| QuarantineError::KeyProtection(e.to_string()))?;
            let key = to_key(&plain)?;
            if !keyprotect::is_preferred(&raw) {
                write_wrapped(&key, false)?;
            }
            Ok(key)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let key = Zeroizing::new(random::<32>()?);
            write_wrapped(&key, true)?;
            Ok(key)
        }
        Err(e) => Err(e.into()),
    }
}

fn read_full(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

impl Vault {
    /// Open the vault in `dir`, creating directory and key on first use.
    ///
    /// # Errors
    /// I/O or RNG errors.
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        restrict(&dir, 0o700)?;
        let key_path = dir.join("vault.key");
        let key = load_or_create_key(&key_path)?;
        let key_id = hex::encode(key_id_of(&key));
        Ok(Self { dir, key, key_id })
    }

    /// Hex id of the vault key (stored with each quarantine row).
    pub fn key_id(&self) -> &str {
        &self.key_id
    }

    /// Path of the blob for `id`.
    pub fn blob_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.ssq"))
    }

    /// Validated blob path. Ids are always 32 lower-case hex characters; anything
    /// else (e.g. `../../x` from a tampered database) is rejected so no operation
    /// can reach outside the vault directory (audit 2026-12-01).
    fn checked_blob(&self, id: &str) -> Result<PathBuf> {
        let ok = id.len() == 32
            && id
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c));
        if ok {
            Ok(self.blob_path(id))
        } else {
            Err(QuarantineError::Malformed(id.into(), "invalid item id"))
        }
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new((&*self.key).into())
    }

    /// Encrypt `path` into the vault, verify, then delete the original.
    ///
    /// # Errors
    /// [`QuarantineError::FileChanged`] if the content no longer matches
    /// `expected_sha256`, [`QuarantineError::RemoveFailed`] if the original
    /// cannot be deleted (the blob is then discarded), I/O errors.
    pub fn quarantine(&self, req: &QuarantineRequest<'_>) -> Result<BlobMeta> {
        // Audit P2-1: open once, by verified handle (no symlink, no junction in
        // the parent chain), read and delete through that handle only.
        let location = securefile::canonical_location(req.path)?;
        let mut src = SecureFile::open(&location, Access::ReadDelete)?;
        let src_meta = src.file().metadata()?;
        // Pass 1: hash, so the metadata can be sealed in front of the content.
        let mut h = Sha256::new();
        io::copy(src.file(), &mut h)?;
        let sha256 = hex::encode(h.finalize());
        if let Some(exp) = req.expected_sha256 {
            if !exp.eq_ignore_ascii_case(&sha256) {
                return Err(QuarantineError::FileChanged {
                    expected: exp.into(),
                    found: sha256,
                });
            }
        }
        let id = hex::encode(random::<16>()?);
        let meta = BlobMeta {
            id: id.clone(),
            original_path: req.path.to_string_lossy().into_owned(),
            sha256: sha256.clone(),
            size: src_meta.len(),
            detection_name: req.detection_name.into(),
            quarantined_at: req.now,
            mode: mode_of(&src_meta),
        };

        // Pass 2: encrypt while re-hashing the same handle; abort if the content
        // changed meanwhile.
        src.file().seek(SeekFrom::Start(0))?;
        let tmp = self.dir.join(format!("{id}.tmp"));
        let result = self.write_blob(&tmp, &meta, src.file());
        match result {
            Ok(second_hash) if second_hash == sha256 => {}
            Ok(found) => {
                let _ = fs::remove_file(&tmp);
                return Err(QuarantineError::FileChanged {
                    expected: sha256,
                    found,
                });
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                return Err(e);
            }
        }
        let blob = self.blob_path(&id);
        fs::rename(&tmp, &blob)?;
        sync_dir(&self.dir);

        // Prove the blob decrypts before destroying the original.
        if let Err(e) = self.verify(&id) {
            let _ = fs::remove_file(&blob);
            return Err(e);
        }
        if let Err(e) = src.delete() {
            let _ = fs::remove_file(&blob);
            return Err(QuarantineError::RemoveFailed(io::Error::other(
                e.to_string(),
            )));
        }
        Ok(meta)
    }

    fn header(&self, nonce: &[u8; NONCE_LEN]) -> [u8; HEADER_LEN] {
        let mut h = [0u8; HEADER_LEN];
        h[..8].copy_from_slice(MAGIC);
        h[8] = FORMAT;
        h[9..17].copy_from_slice(&key_id_of(&self.key));
        h[17..36].copy_from_slice(nonce);
        h
    }

    /// Writes the blob; returns the SHA-256 of the content actually encrypted.
    fn write_blob(&self, tmp: &Path, meta: &BlobMeta, src: &mut File) -> Result<String> {
        let nonce = random::<NONCE_LEN>()?;
        let header = self.header(&nonce);
        let mut out = OpenOptions::new().write(true).create_new(true).open(tmp)?;
        restrict(tmp, 0o600)?;
        out.write_all(&header)?;

        let meta_json = serde_json::to_vec(meta)?;
        let meta_len = u32::try_from(meta_json.len())
            .map_err(|_| QuarantineError::Malformed(meta.id.clone(), "meta too large"))?;
        let mut prefix = meta_len.to_le_bytes().to_vec();
        prefix.extend_from_slice(&meta_json);
        let mut plain = prefix.chain(src);

        let mut enc = EncryptorBE32::from_aead(self.cipher(), (&nonce).into());
        let mut hasher = Sha256::new();
        let mut skip = 4 + meta_json.len(); // bytes of the stream that are not file content
        let mut cur = vec![0u8; CHUNK];
        let mut next = vec![0u8; CHUNK];
        let mut n = read_full(&mut plain, &mut cur)?;
        loop {
            let m = read_full(&mut plain, &mut next)?;
            let content_start = skip.min(n);
            hasher.update(&cur[content_start..n]);
            skip -= content_start;
            let payload = Payload {
                msg: &cur[..n],
                aad: &header,
            };
            if m == 0 {
                let ct = enc
                    .encrypt_last(payload)
                    .map_err(|_| QuarantineError::Auth(meta.id.clone()))?;
                out.write_all(&ct)?;
                break;
            }
            let ct = enc
                .encrypt_next(payload)
                .map_err(|_| QuarantineError::Auth(meta.id.clone()))?;
            out.write_all(&ct)?;
            std::mem::swap(&mut cur, &mut next);
            n = m;
        }
        out.sync_all()?;
        Ok(hex::encode(hasher.finalize()))
    }

    /// Decrypt blob `id`, streaming content to `sink`. Returns the metadata
    /// and the SHA-256 of the content written.
    fn decrypt_into(&self, id: &str, sink: &mut dyn Write) -> Result<(BlobMeta, String)> {
        let path = self.checked_blob(id)?;
        let mut f = match File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(QuarantineError::NotFound(id.into()))
            }
            Err(e) => return Err(e.into()),
        };
        let mut header = [0u8; HEADER_LEN];
        if read_full(&mut f, &mut header)? != HEADER_LEN
            || &header[..8] != MAGIC
            || header[8] != FORMAT
        {
            return Err(QuarantineError::Malformed(id.into(), "bad header"));
        }
        if header[9..17] != key_id_of(&self.key) {
            return Err(QuarantineError::WrongKey {
                id: id.into(),
                blob_key: hex::encode(&header[9..17]),
                vault_key: self.key_id.clone(),
            });
        }
        let mut nonce = [0u8; NONCE_LEN];
        nonce.copy_from_slice(&header[17..36]);
        let mut dec = DecryptorBE32::from_aead(self.cipher(), (&nonce).into());
        let auth = || QuarantineError::Auth(id.into());

        let mut meta_buf: Vec<u8> = Vec::new();
        let mut meta: Option<BlobMeta> = None;
        let mut hasher = Sha256::new();
        let mut cur = vec![0u8; CHUNK + TAG];
        let mut next = vec![0u8; CHUNK + TAG];
        let mut n = read_full(&mut f, &mut cur)?;
        loop {
            let m = read_full(&mut f, &mut next)?;
            let payload = Payload {
                msg: &cur[..n],
                aad: &header,
            };
            let plain = if m == 0 {
                // `dec` is consumed by decrypt_last, so handle the final chunk and stop.
                let p = dec.decrypt_last(payload).map_err(|_| auth())?;
                Self::consume(&p, &mut meta_buf, &mut meta, &mut hasher, sink, id)?;
                break;
            } else {
                dec.decrypt_next(payload).map_err(|_| auth())?
            };
            Self::consume(&plain, &mut meta_buf, &mut meta, &mut hasher, sink, id)?;
            std::mem::swap(&mut cur, &mut next);
            n = m;
        }
        let meta = meta.ok_or_else(|| QuarantineError::Malformed(id.into(), "missing metadata"))?;
        Ok((meta, hex::encode(hasher.finalize())))
    }

    fn consume(
        mut plain: &[u8],
        meta_buf: &mut Vec<u8>,
        meta: &mut Option<BlobMeta>,
        hasher: &mut Sha256,
        sink: &mut dyn Write,
        id: &str,
    ) -> Result<()> {
        if meta.is_none() {
            // Accumulate u32 length + JSON, which may span chunks.
            let need_len = 4usize.saturating_sub(meta_buf.len()).min(plain.len());
            meta_buf.extend_from_slice(&plain[..need_len]);
            plain = &plain[need_len..];
            if meta_buf.len() < 4 {
                return Ok(());
            }
            let len =
                u32::from_le_bytes([meta_buf[0], meta_buf[1], meta_buf[2], meta_buf[3]]) as usize;
            if len > MAX_META {
                return Err(QuarantineError::Malformed(id.into(), "metadata too large"));
            }
            let want = (4 + len - meta_buf.len()).min(plain.len());
            meta_buf.extend_from_slice(&plain[..want]);
            plain = &plain[want..];
            if meta_buf.len() < 4 + len {
                return Ok(());
            }
            *meta = Some(serde_json::from_slice(&meta_buf[4..])?);
        }
        hasher.update(plain);
        sink.write_all(plain)?;
        Ok(())
    }

    /// Authenticate the whole blob and return its sealed metadata.
    ///
    /// # Errors
    /// Authentication, format or I/O errors.
    pub fn verify(&self, id: &str) -> Result<BlobMeta> {
        let (meta, sha) = self.decrypt_into(id, &mut io::sink())?;
        if sha != meta.sha256 {
            return Err(QuarantineError::HashMismatch {
                expected: meta.sha256,
                found: sha,
            });
        }
        Ok(meta)
    }

    /// Restore item `id` to `dest` (default: its original path). The content
    /// is decrypted to a temp file next to the destination, its hash checked
    /// against `expected_sha256` (from the database) *and* the sealed
    /// metadata, then renamed into place. The blob is removed afterwards.
    ///
    /// # Errors
    /// [`QuarantineError::DestinationExists`], hash mismatch, authentication or I/O errors.
    pub fn restore(
        &self,
        id: &str,
        dest: Option<&Path>,
        expected_sha256: &str,
        overwrite: bool,
    ) -> Result<PathBuf> {
        let sealed = self.verify(id)?;
        let dest = dest.map_or_else(|| PathBuf::from(&sealed.original_path), Path::to_path_buf);
        if dest.exists() && !overwrite {
            return Err(QuarantineError::DestinationExists(dest));
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
            // Never write through a symlink or junction in the destination chain.
            if !securefile::is_unredirected_dir(parent)? {
                return Err(QuarantineError::Redirected(parent.to_path_buf()));
            }
        }
        if fs::symlink_metadata(&dest).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(QuarantineError::Redirected(dest));
        }
        let tmp = dest.with_file_name(format!(".{id}.restore.tmp"));
        let res = (|| -> Result<BlobMeta> {
            let mut out = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
            let (meta, sha) = self.decrypt_into(id, &mut out)?;
            out.sync_all()?;
            for expected in [expected_sha256, meta.sha256.as_str()] {
                if !expected.eq_ignore_ascii_case(&sha) {
                    return Err(QuarantineError::HashMismatch {
                        expected: expected.into(),
                        found: sha,
                    });
                }
            }
            Ok(meta)
        })();
        let meta = match res {
            Ok(m) => m,
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                return Err(e);
            }
        };
        if let Some(mode) = meta.mode {
            restrict(&tmp, mode)?;
        }
        fs::rename(&tmp, &dest)?;
        fs::remove_file(self.blob_path(id))?;
        Ok(dest)
    }

    /// Permanently delete item `id`.
    ///
    /// # Errors
    /// [`QuarantineError::NotFound`] or I/O errors.
    pub fn delete(&self, id: &str) -> Result<()> {
        match fs::remove_file(self.checked_blob(id)?) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                Err(QuarantineError::NotFound(id.into()))
            }
            Err(e) => Err(e.into()),
        }
    }

    /// Ids of all blobs on disk (for re-indexing / consistency checks).
    ///
    /// # Errors
    /// I/O errors.
    pub fn blob_ids(&self) -> Result<Vec<String>> {
        let mut ids: Vec<String> = fs::read_dir(&self.dir)?
            .filter_map(std::result::Result::ok)
            .filter_map(|e| {
                e.file_name()
                    .to_str()
                    .and_then(|n| n.strip_suffix(".ssq"))
                    .map(str::to_owned)
            })
            .collect();
        ids.sort();
        Ok(ids)
    }
}

#[cfg(unix)]
fn sync_dir(dir: &Path) {
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
}
#[cfg(not(unix))]
fn sync_dir(_dir: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, Vault) {
        let d = tempfile::tempdir().unwrap();
        let v = Vault::open(d.path().join("vault")).unwrap();
        (d, v)
    }

    fn sha(data: &[u8]) -> String {
        hex::encode(Sha256::digest(data))
    }

    fn req<'a>(p: &'a Path, sha: Option<&'a str>) -> QuarantineRequest<'a> {
        QuarantineRequest {
            path: p,
            expected_sha256: sha,
            detection_name: "Test",
            now: 1,
        }
    }

    #[test]
    fn roundtrip_sizes_including_chunk_boundaries() {
        let (d, v) = setup();
        for size in [
            0usize,
            1,
            CHUNK - 1,
            CHUNK,
            CHUNK + 1,
            3 * CHUNK,
            3 * CHUNK + 17,
        ] {
            let data: Vec<u8> = (0..size).map(|i| u8::try_from(i % 251).unwrap()).collect();
            let p = d.path().join(format!("f{size}.bin"));
            fs::write(&p, &data).unwrap();
            let h = sha(&data);
            let meta = v.quarantine(&req(&p, Some(&h))).unwrap();
            assert!(!p.exists(), "original removed");
            assert_eq!(meta.size, size as u64);
            // Ciphertext must not contain the plaintext.
            if size >= 64 {
                let blob = fs::read(v.blob_path(&meta.id)).unwrap();
                assert!(!blob.windows(64).any(|w| w == &data[..64]));
            }
            assert_eq!(v.verify(&meta.id).unwrap(), meta);
            let out = v.restore(&meta.id, None, &h, false).unwrap();
            assert_eq!(fs::read(out).unwrap(), data, "size {size}");
            assert!(!v.blob_path(&meta.id).exists());
        }
    }

    #[test]
    fn toctou_guard() {
        let (d, v) = setup();
        let p = d.path().join("x");
        fs::write(&p, b"new content").unwrap();
        let err = v
            .quarantine(&req(&p, Some(&sha(b"old content"))))
            .unwrap_err();
        assert!(matches!(err, QuarantineError::FileChanged { .. }));
        assert!(p.exists(), "untouched");
        assert_eq!(v.blob_ids().unwrap(), Vec::<String>::new());
    }

    #[test]
    fn tampering_is_detected() {
        let (d, v) = setup();
        let p = d.path().join("x");
        let data = vec![7u8; CHUNK * 2];
        fs::write(&p, &data).unwrap();
        let meta = v.quarantine(&req(&p, None)).unwrap();
        let bp = v.blob_path(&meta.id);
        let orig = fs::read(&bp).unwrap();
        for at in [
            20usize,
            HEADER_LEN + 5,
            HEADER_LEN + CHUNK + TAG + 3,
            orig.len() - 1,
        ] {
            let mut t = orig.clone();
            t[at] ^= 1;
            fs::write(&bp, &t).unwrap();
            assert!(v.verify(&meta.id).is_err(), "flip at {at}");
        }
        // Truncation (dropping the last chunk) must also fail.
        fs::write(&bp, &orig[..HEADER_LEN + CHUNK + TAG]).unwrap();
        assert!(v.verify(&meta.id).is_err(), "truncated");
        fs::write(&bp, &orig).unwrap();
        assert!(v.verify(&meta.id).is_ok());
    }

    #[test]
    fn restore_safety() {
        let (d, v) = setup();
        let p = d.path().join("doc.txt");
        fs::write(&p, b"hello").unwrap();
        let meta = v.quarantine(&req(&p, None)).unwrap();
        fs::write(&p, b"a new file took its place").unwrap();
        assert!(matches!(
            v.restore(&meta.id, None, &meta.sha256, false),
            Err(QuarantineError::DestinationExists(_))
        ));
        assert!(matches!(
            v.restore(&meta.id, None, &sha(b"other"), true),
            Err(QuarantineError::HashMismatch { .. })
        ));
        assert_eq!(
            fs::read(&p).unwrap(),
            b"a new file took its place",
            "failed restore leaves dest alone"
        );
        let alt = d.path().join("restored/doc.txt");
        assert_eq!(
            v.restore(&meta.id, Some(&alt), &meta.sha256, false)
                .unwrap(),
            alt
        );
        assert_eq!(fs::read(alt).unwrap(), b"hello");
    }

    #[test]
    fn wrong_key_and_delete() {
        let (d, v) = setup();
        let p = d.path().join("x");
        fs::write(&p, b"abc").unwrap();
        let meta = v.quarantine(&req(&p, None)).unwrap();
        let other = Vault::open(d.path().join("other")).unwrap();
        fs::copy(v.blob_path(&meta.id), other.blob_path(&meta.id)).unwrap();
        assert!(matches!(
            other.verify(&meta.id),
            Err(QuarantineError::WrongKey { .. })
        ));
        v.delete(&meta.id).unwrap();
        assert!(matches!(
            v.delete(&meta.id),
            Err(QuarantineError::NotFound(_))
        ));
    }

    #[test]
    fn ids_cannot_escape_the_vault() {
        let (d, v) = setup();
        fs::write(d.path().join("victim.ssq"), b"x").unwrap();
        for bad in [
            "../victim",
            "..",
            "",
            "ABCDEF0123456789ABCDEF0123456789",
            "a/b",
        ] {
            assert!(
                matches!(v.delete(bad), Err(QuarantineError::Malformed(..))),
                "{bad}"
            );
            assert!(v.verify(bad).is_err());
        }
        assert!(d.path().join("victim.ssq").exists());
    }

    #[test]
    fn phase1_raw_key_is_migrated_and_old_blobs_still_open() {
        let d = tempfile::tempdir().unwrap();
        let vdir = d.path().join("v");
        fs::create_dir_all(&vdir).unwrap();
        fs::write(vdir.join("vault.key"), [9u8; 32]).unwrap(); // Phase 1 format
        let v = Vault::open(&vdir).unwrap();
        let p = d.path().join("f");
        fs::write(&p, b"data").unwrap();
        let meta = v.quarantine(&req(&p, None)).unwrap();
        let raw = fs::read(vdir.join("vault.key")).unwrap();
        assert_ne!(raw.len(), 32, "key file rewrapped");
        assert!(ss_platform::keyprotect::is_preferred(&raw));
        drop(v);
        let v2 = Vault::open(&vdir).unwrap();
        assert_eq!(v2.verify(&meta.id).unwrap().sha256, meta.sha256);
    }

    #[cfg(unix)]
    #[test]
    fn refuses_links_on_quarantine_and_restore() {
        let (d, v) = setup();
        let victim = d.path().join("victim.txt");
        fs::write(&victim, b"precious").unwrap();
        let link = d.path().join("evil.com");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        assert!(matches!(
            v.quarantine(&req(&link, None)),
            Err(QuarantineError::Platform(_))
        ));
        assert_eq!(fs::read(&victim).unwrap(), b"precious");

        let p = d.path().join("q.bin");
        fs::write(&p, b"x").unwrap();
        let meta = v.quarantine(&req(&p, None)).unwrap();
        let real = d.path().join("realdir");
        fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, d.path().join("dirlink")).unwrap();
        let r = v.restore(
            &meta.id,
            Some(&d.path().join("dirlink").join("q.bin")),
            &meta.sha256,
            false,
        );
        assert!(matches!(r, Err(QuarantineError::Redirected(_))), "{r:?}");
        assert!(!real.join("q.bin").exists());
    }

    #[test]
    fn key_persists_across_opens() {
        let d = tempfile::tempdir().unwrap();
        let a = Vault::open(d.path()).unwrap();
        let b = Vault::open(d.path()).unwrap();
        assert_eq!(a.key_id(), b.key_id());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(d.path().join("vault.key"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[cfg(unix)]
    #[test]
    fn restores_unix_mode() {
        use std::os::unix::fs::PermissionsExt;
        let (d, v) = setup();
        let p = d.path().join("run.sh");
        fs::write(&p, b"#!/bin/sh\n").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o750)).unwrap();
        let meta = v.quarantine(&req(&p, None)).unwrap();
        let blob_mode = fs::metadata(v.blob_path(&meta.id))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(blob_mode & 0o111, 0, "blob is never executable");
        let out = v.restore(&meta.id, None, &meta.sha256, false).unwrap();
        assert_eq!(
            fs::metadata(out).unwrap().permissions().mode() & 0o777,
            0o750
        );
    }
}
