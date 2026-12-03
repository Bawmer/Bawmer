//! The vault file and its locked / unlocked states.
//!
//! File (`vault.ssv`, JSON):
//!
//! ```text
//! { "format": "secureshield-vault", "version": 1, "vault_id": "<hex>",
//!   "kdf": { "m_kib": 65536, "t": 3, "p": 1, "salt": "<b64>" },
//!   "key": { "nonce": "<b64>", "ct": "<b64>" },          // data key, wrapped by the KEK
//!   "entries": [ { "id": "<hex>", "rev": 3, "updated": 1764000000,
//!                  "nonce": "<b64>", "ct": "<b64>" } ] }
//! ```
//!
//! The wrapped key's associated data covers the vault id and KDF
//! parameters (a tampered cost or salt fails to unlock); each entry's covers
//! vault id, entry id and revision.

use crate::crypto::{self, KdfParams, Key};
use crate::model::{Entry, Summary};
use crate::Error;
use data_encoding::BASE64;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

const FORMAT: &str = "secureshield-vault";
const VERSION: u32 = 1;
/// Largest vault file read (a vault with 10 000 entries is ~10 MB).
const MAX_FILE: u64 = 64 * 1024 * 1024;
/// Most entries in one vault.
pub const MAX_ENTRIES: usize = 20_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct KdfHeader {
    #[serde(flatten)]
    params: KdfParams,
    salt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Sealed {
    nonce: String,
    ct: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    id: String,
    rev: u64,
    updated: i64,
    nonce: String,
    ct: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct File {
    format: String,
    version: u32,
    vault_id: String,
    kdf: KdfHeader,
    key: Sealed,
    #[serde(default)]
    entries: Vec<Record>,
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn b64(b: &[u8]) -> String {
    BASE64.encode(b)
}

fn unb64(s: &str) -> Result<Vec<u8>, Error> {
    BASE64
        .decode(s.as_bytes())
        .map_err(|_| Error::Format("bad base64".into()))
}

fn key_aad(vault_id: &str, k: &KdfHeader) -> Vec<u8> {
    format!(
        "ssv1|key|{vault_id}|{}|{}|{}|{}",
        k.params.m_kib, k.params.t, k.params.p, k.salt
    )
    .into_bytes()
}

fn entry_aad(vault_id: &str, id: &str, rev: u64) -> Vec<u8> {
    format!("ssv1|entry|{vault_id}|{id}|{rev}").into_bytes()
}

fn new_id() -> String {
    hex::encode(crypto::random::<16>())
}

fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A vault on disk whose key is not loaded.
#[derive(Debug, Clone)]
pub struct Locked {
    path: PathBuf,
    file: File,
}

/// An unlocked vault: data key and decrypted entries in memory.
pub struct Unlocked {
    path: PathBuf,
    file: File,
    key: Key,
    entries: Vec<Entry>,
    dirty: bool,
}

impl std::fmt::Debug for Unlocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Unlocked")
            .field("path", &self.path)
            .field("entries", &self.entries.len())
            .finish_non_exhaustive()
    }
}

/// Minimum master password length.
pub const MIN_MASTER_LEN: usize = 10;

/// Reject master passwords that are short or trivially guessable.
///
/// # Errors
/// [`Error::WeakMaster`] with the reason.
pub fn check_master(pw: &str) -> Result<(), Error> {
    if pw.chars().count() < MIN_MASTER_LEN {
        return Err(Error::WeakMaster(format!(
            "use at least {MIN_MASTER_LEN} characters"
        )));
    }
    let s = crate::strength::estimate(pw, &[]);
    if s.score < 3 {
        return Err(Error::WeakMaster(s.warning.unwrap_or_else(|| {
            "too easy to guess; add words or characters".into()
        })));
    }
    Ok(())
}

impl Locked {
    /// Create a new, empty vault at `path` (must not exist).
    ///
    /// # Errors
    /// Weak master password, I/O.
    pub fn create(path: &Path, master: &str, params: KdfParams) -> Result<Unlocked, Error> {
        check_master(master)?;
        if path.exists() {
            return Err(Error::Exists);
        }
        let salt = crypto::random::<16>();
        let kdf = KdfHeader {
            params,
            salt: b64(&salt),
        };
        let vault_id = new_id();
        let kek = crypto::derive_kek(master, &salt, params)?;
        let data_key = Zeroizing::new(crypto::random::<32>());
        let (n, ct) = crypto::seal(&kek, data_key.as_ref(), &key_aad(&vault_id, &kdf));
        let file = File {
            format: FORMAT.into(),
            version: VERSION,
            vault_id,
            kdf,
            key: Sealed {
                nonce: b64(&n),
                ct: b64(&ct),
            },
            entries: Vec::new(),
        };
        let mut u = Unlocked {
            path: path.to_owned(),
            file,
            key: data_key,
            entries: Vec::new(),
            dirty: true,
        };
        u.save()?;
        Ok(u)
    }

    /// Read a vault file.
    ///
    /// # Errors
    /// Missing file, bad format.
    pub fn open(path: &Path) -> Result<Self, Error> {
        let meta = std::fs::metadata(path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                Error::NotFound
            } else {
                Error::Io(e)
            }
        })?;
        if meta.len() > MAX_FILE {
            return Err(Error::Format("vault file too large".into()));
        }
        let file: File = serde_json::from_slice(&std::fs::read(path)?)
            .map_err(|e| Error::Format(format!("not a vault file: {e}")))?;
        if file.format != FORMAT || file.version != VERSION {
            return Err(Error::Format("unsupported vault format".into()));
        }
        if file.entries.len() > MAX_ENTRIES {
            return Err(Error::Format("too many entries".into()));
        }
        Ok(Self {
            path: path.to_owned(),
            file,
        })
    }

    /// Number of entries (visible without the password).
    #[must_use]
    pub fn len(&self) -> usize {
        self.file.entries.len()
    }

    /// Whether the vault has no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.file.entries.is_empty()
    }

    /// Unlock with the master password.
    ///
    /// # Errors
    /// [`Error::WrongPassword`], tampered file.
    pub fn unlock(self, master: &str) -> Result<Unlocked, Error> {
        self.unlock_inner(master, false)
    }

    /// Unlock a vault made with [`KdfParams::insecure_for_tests`].
    ///
    /// # Errors
    /// As [`Locked::unlock`].
    #[doc(hidden)]
    pub fn unlock_allow_weak_kdf(self, master: &str) -> Result<Unlocked, Error> {
        self.unlock_inner(master, true)
    }

    fn unlock_inner(self, master: &str, allow_weak: bool) -> Result<Unlocked, Error> {
        let f = &self.file;
        f.kdf.params.check(allow_weak)?;
        let salt = unb64(&f.kdf.salt)?;
        if salt.len() < 16 {
            return Err(Error::Format("salt too short".into()));
        }
        let kek = crypto::derive_kek(master, &salt, f.kdf.params)?;
        let raw = crypto::open(
            &kek,
            &unb64(&f.key.nonce)?,
            &unb64(&f.key.ct)?,
            &key_aad(&f.vault_id, &f.kdf),
        )?;
        let key: Key = Zeroizing::new(
            raw.as_slice()
                .try_into()
                .map_err(|_| Error::Format("bad data key".into()))?,
        );
        let mut entries = Vec::with_capacity(f.entries.len());
        for r in &f.entries {
            if !valid_id(&r.id) {
                return Err(Error::Format("bad entry id".into()));
            }
            let pt = crypto::open(
                &key,
                &unb64(&r.nonce)?,
                &unb64(&r.ct)?,
                &entry_aad(&f.vault_id, &r.id, r.rev),
            )
            .map_err(|_| Error::Tampered(r.id.clone()))?;
            let mut e: Entry =
                serde_json::from_slice(&pt).map_err(|_| Error::Tampered(r.id.clone()))?;
            if e.id != r.id {
                return Err(Error::Tampered(r.id.clone()));
            }
            e.updated = r.updated;
            entries.push(e);
        }
        Ok(Unlocked {
            path: self.path,
            file: self.file,
            key,
            entries,
            dirty: false,
        })
    }
}

impl Unlocked {
    /// Path of the vault file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// All entries.
    #[must_use]
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Summaries, sorted by title.
    #[must_use]
    pub fn list(&self) -> Vec<Summary> {
        let mut v: Vec<Summary> = self.entries.iter().map(Entry::summary).collect();
        v.sort_by_key(|s| s.title.to_lowercase());
        v
    }

    /// One entry by id (or unique id prefix of at least 4 characters).
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&Entry> {
        let id = id.to_ascii_lowercase();
        if let Some(e) = self.entries.iter().find(|e| e.id == id) {
            return Some(e);
        }
        if id.len() < 4 {
            return None;
        }
        let mut it = self.entries.iter().filter(|e| e.id.starts_with(&id));
        match (it.next(), it.next()) {
            (Some(e), None) => Some(e),
            _ => None,
        }
    }

    /// Logins that may be filled into `page_url`.
    #[must_use]
    pub fn find_for_url(&self, page_url: &str) -> Vec<Summary> {
        self.entries
            .iter()
            .filter(|e| e.matches(page_url))
            .map(Entry::summary)
            .collect()
    }

    /// Add an entry; returns its id.
    ///
    /// # Errors
    /// Vault full, empty title.
    pub fn add(&mut self, mut e: Entry) -> Result<String, Error> {
        if self.entries.len() >= MAX_ENTRIES {
            return Err(Error::Full);
        }
        if e.title.trim().is_empty() {
            return Err(Error::Invalid("the title is empty".into()));
        }
        let t = now();
        e.id = new_id();
        e.created = t;
        e.updated = t;
        if !e.password.is_empty() && e.password_changed == 0 {
            e.password_changed = t;
        }
        let id = e.id.clone();
        self.entries.push(e);
        self.dirty = true;
        Ok(id)
    }

    /// Replace an entry (same id).
    ///
    /// # Errors
    /// Unknown id.
    pub fn update(&mut self, mut e: Entry) -> Result<(), Error> {
        let i = self
            .entries
            .iter()
            .position(|x| x.id == e.id)
            .ok_or(Error::NoEntry)?;
        let t = now();
        if e.password != self.entries[i].password {
            e.password_changed = t;
        }
        e.created = self.entries[i].created;
        e.updated = t;
        self.entries[i] = e;
        self.dirty = true;
        Ok(())
    }

    /// Delete an entry.
    ///
    /// # Errors
    /// Unknown id.
    pub fn delete(&mut self, id: &str) -> Result<(), Error> {
        let i = self
            .entries
            .iter()
            .position(|x| x.id == id)
            .ok_or(Error::NoEntry)?;
        self.entries.remove(i);
        self.dirty = true;
        Ok(())
    }

    /// Change the master password (re-wraps the data key; entries untouched).
    ///
    /// # Errors
    /// Weak password, I/O.
    pub fn change_master(&mut self, new_master: &str, params: KdfParams) -> Result<(), Error> {
        check_master(new_master)?;
        let salt = crypto::random::<16>();
        let kdf = KdfHeader {
            params,
            salt: b64(&salt),
        };
        let kek = crypto::derive_kek(new_master, &salt, params)?;
        let (n, ct) = crypto::seal(&kek, self.key.as_ref(), &key_aad(&self.file.vault_id, &kdf));
        self.file.kdf = kdf;
        self.file.key = Sealed {
            nonce: b64(&n),
            ct: b64(&ct),
        };
        self.dirty = true;
        self.save()
    }

    /// Write the vault atomically (temp file + rename), owner-only on Unix.
    ///
    /// # Errors
    /// I/O.
    pub fn save(&mut self) -> Result<(), Error> {
        if !self.dirty {
            return Ok(());
        }
        let old: std::collections::HashMap<String, u64> = self
            .file
            .entries
            .iter()
            .map(|r| (r.id.clone(), r.rev))
            .collect();
        let mut records = Vec::with_capacity(self.entries.len());
        for e in &self.entries {
            let rev = old.get(&e.id).map_or(1, |r| r + 1);
            let pt =
                Zeroizing::new(serde_json::to_vec(e).map_err(|e| Error::Format(e.to_string()))?);
            let (n, ct) = crypto::seal(&self.key, &pt, &entry_aad(&self.file.vault_id, &e.id, rev));
            records.push(Record {
                id: e.id.clone(),
                rev,
                updated: e.updated,
                nonce: b64(&n),
                ct: b64(&ct),
            });
        }
        self.file.entries = records;
        let json =
            serde_json::to_vec_pretty(&self.file).map_err(|e| Error::Format(e.to_string()))?;
        write_private(&self.path, &json)?;
        self.dirty = false;
        Ok(())
    }

    /// Lock: drop key and entries (both are wiped on drop).
    #[must_use]
    pub fn lock(self) -> Locked {
        Locked {
            path: self.path.clone(),
            file: self.file.clone(),
        }
    }
}

/// Atomic owner-only write.
pub(crate) fn write_private(path: &Path, data: &[u8]) -> Result<(), Error> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Default vault location: the user's roaming app data on Windows
/// (`%APPDATA%\SecureShield\vault.ssv`), `$XDG_DATA_HOME/secureshield` or
/// `~/.local/share/secureshield` elsewhere. Per user, never in the
/// service's data directory.
#[must_use]
pub fn default_path() -> PathBuf {
    if let Some(p) = std::env::var_os("SS_VAULT") {
        return PathBuf::from(p);
    }
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    base.unwrap_or_else(std::env::temp_dir)
        .join(if cfg!(windows) {
            "SecureShield"
        } else {
            "secureshield"
        })
        .join("vault.ssv")
}

#[cfg(test)]
#[allow(clippy::many_single_char_names)]
mod tests {
    use super::*;

    const PW: &str = "correct horse battery staple 42";

    fn tmp() -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("v.ssv");
        (d, p)
    }

    #[test]
    fn create_add_save_unlock_roundtrip() {
        let (_d, p) = tmp();
        let mut v = Locked::create(&p, PW, KdfParams::insecure_for_tests()).unwrap();
        let id = v
            .add(Entry::login(
                "Example",
                "me@example.com",
                "s3cret-Pa55",
                "https://example.com",
            ))
            .unwrap();
        v.add(Entry::note("Wifi", "guest / hunter2")).unwrap();
        v.save().unwrap();
        let raw = std::fs::read_to_string(&p).unwrap();
        for leak in ["Example", "me@example.com", "s3cret", "hunter2", "Wifi"] {
            assert!(!raw.contains(leak), "plaintext {leak} in the file");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let l = Locked::open(&p).unwrap();
        assert_eq!(l.len(), 2);
        assert!(matches!(
            l.clone().unlock_allow_weak_kdf("wrong password!!"),
            Err(Error::WrongPassword)
        ));
        let u = l.unlock_allow_weak_kdf(PW).unwrap();
        assert_eq!(u.get(&id).unwrap().password, "s3cret-Pa55");
        assert_eq!(u.get(&id[..6]).unwrap().title, "Example");
        assert_eq!(u.find_for_url("https://login.example.com/").len(), 1);
        assert_eq!(u.list()[0].title, "Example");
    }

    #[test]
    fn weak_kdf_and_weak_master_are_refused() {
        let (_d, p) = tmp();
        assert!(matches!(
            Locked::create(&p, "short", KdfParams::default()),
            Err(Error::WeakMaster(_))
        ));
        assert!(matches!(
            Locked::create(&p, "password1234", KdfParams::default()),
            Err(Error::WeakMaster(_))
        ));
        Locked::create(&p, PW, KdfParams::insecure_for_tests()).unwrap();
        // A real unlock refuses the cheap parameters (tampered header).
        assert!(matches!(
            Locked::open(&p).unwrap().unlock(PW),
            Err(Error::Format(_))
        ));
        assert!(matches!(
            Locked::create(&p, PW, KdfParams::insecure_for_tests()),
            Err(Error::Exists)
        ));
    }

    #[test]
    fn tampering_is_detected() {
        let (_d, p) = tmp();
        let mut v = Locked::create(&p, PW, KdfParams::insecure_for_tests()).unwrap();
        let a = v.add(Entry::login("A", "a", "pa", "a.test")).unwrap();
        let b = v.add(Entry::login("B", "b", "pb", "b.test")).unwrap();
        v.save().unwrap();
        let mut f: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        // Swap the two ciphertexts: AAD binds each to its id.
        let ents = f["entries"].as_array_mut().unwrap();
        let (ca, cb) = (ents[0]["ct"].clone(), ents[1]["ct"].clone());
        let (na, nb) = (ents[0]["nonce"].clone(), ents[1]["nonce"].clone());
        ents[0]["ct"] = cb;
        ents[0]["nonce"] = nb;
        ents[1]["ct"] = ca;
        ents[1]["nonce"] = na;
        std::fs::write(&p, serde_json::to_vec(&f).unwrap()).unwrap();
        let err = Locked::open(&p)
            .unwrap()
            .unlock_allow_weak_kdf(PW)
            .unwrap_err();
        assert!(
            matches!(err, Error::Tampered(ref id) if *id == a || *id == b),
            "{err:?}"
        );
    }

    #[test]
    fn update_delete_and_change_master() {
        let (_d, p) = tmp();
        let mut v = Locked::create(&p, PW, KdfParams::insecure_for_tests()).unwrap();
        let id = v
            .add(Entry::login("A", "a", "old-password-1", "a.test"))
            .unwrap();
        let mut e = v.get(&id).unwrap().clone();
        e.password = "new-password-2".into();
        v.update(e).unwrap();
        v.save().unwrap();
        v.change_master(
            "another long master phrase 7",
            KdfParams::insecure_for_tests(),
        )
        .unwrap();
        let mut u = Locked::open(&p)
            .unwrap()
            .unlock_allow_weak_kdf("another long master phrase 7")
            .unwrap();
        assert_eq!(u.get(&id).unwrap().password, "new-password-2");
        assert!(Locked::open(&p).unwrap().unlock_allow_weak_kdf(PW).is_err());
        u.delete(&id).unwrap();
        assert!(matches!(u.delete(&id), Err(Error::NoEntry)));
        u.save().unwrap();
        assert!(Locked::open(&p).unwrap().is_empty());
    }
}
