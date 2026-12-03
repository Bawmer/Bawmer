//! Key derivation and authenticated encryption.
//!
//! - **KEK**: Argon2id(master password, 16-byte random salt), 32 bytes.
//!   Default cost 64 MiB, 3 passes, 1 lane (OWASP 2023 minimum is
//!   19 MiB / 2 passes); the parameters are stored in the vault header.
//! - **Data key**: 32 random bytes, wrapped by the KEK with AES-256-GCM. A
//!   master password change only re-wraps the data key.
//! - **Entries**: AES-256-GCM under the data key, 96-bit random nonces,
//!   associated data binds each ciphertext to its vault, entry id and
//!   revision, so blobs cannot be swapped between entries or rolled back
//!   inside one file unnoticed.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

/// A 256-bit key that is wiped when dropped.
pub type Key = Zeroizing<[u8; 32]>;

/// Argon2id cost parameters (stored in the header).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfParams {
    /// Memory in KiB.
    pub m_kib: u32,
    /// Passes.
    pub t: u32,
    /// Lanes.
    pub p: u32,
}

impl Default for KdfParams {
    fn default() -> Self {
        Self {
            m_kib: 64 * 1024,
            t: 3,
            p: 1,
        }
    }
}

impl KdfParams {
    /// Cheap parameters for tests only.
    #[must_use]
    pub const fn insecure_for_tests() -> Self {
        Self {
            m_kib: 256,
            t: 1,
            p: 1,
        }
    }

    /// Refuse parameters below the floor (a tampered header must not make
    /// brute force cheap) or absurdly high (memory exhaustion on open).
    pub(crate) fn check(&self, allow_weak: bool) -> Result<(), crate::Error> {
        let floor = if allow_weak { 8 } else { 19 * 1024 };
        if self.m_kib < floor || self.m_kib > 4 * 1024 * 1024 || self.t == 0 || self.t > 64 {
            return Err(crate::Error::Format(
                "key derivation parameters out of range".into(),
            ));
        }
        if self.p == 0 || self.p > 16 {
            return Err(crate::Error::Format(
                "key derivation parameters out of range".into(),
            ));
        }
        Ok(())
    }
}

/// Fill `n` bytes from the OS RNG.
///
/// # Panics
/// If the operating system has no randomness source (never on supported
/// platforms); continuing without one would be unsafe.
pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).expect("OS random number generator");
    b
}

/// Derive the key-encryption key from the master password.
///
/// # Errors
/// Invalid parameters.
pub fn derive_kek(password: &str, salt: &[u8], p: KdfParams) -> Result<Key, crate::Error> {
    let params = argon2::Params::new(p.m_kib, p.t, p.p, Some(32))
        .map_err(|e| crate::Error::Format(format!("argon2: {e}")))?;
    let a = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let mut out = Zeroizing::new([0u8; 32]);
    a.hash_password_into(password.as_bytes(), salt, out.as_mut())
        .map_err(|e| crate::Error::Format(format!("argon2: {e}")))?;
    Ok(out)
}

/// Encrypt; returns (nonce, ciphertext with tag).
///
/// # Panics
/// Never for inputs below AES-GCM's 64 GiB limit.
pub fn seal(key: &Key, plaintext: &[u8], aad: &[u8]) -> ([u8; 12], Vec<u8>) {
    let nonce = random::<12>();
    let c = Aes256Gcm::new_from_slice(key.as_ref()).expect("32-byte key");
    let ct = c
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .expect("AES-GCM encryption");
    (nonce, ct)
}

/// Decrypt and authenticate.
///
/// # Errors
/// [`crate::Error::WrongPassword`] for a bad tag (wrong key or tampering).
///
/// # Panics
/// Never: the key is always 32 bytes.
pub fn open(
    key: &Key,
    nonce: &[u8],
    ct: &[u8],
    aad: &[u8],
) -> Result<Zeroizing<Vec<u8>>, crate::Error> {
    if nonce.len() != 12 {
        return Err(crate::Error::Format("bad nonce".into()));
    }
    let c = Aes256Gcm::new_from_slice(key.as_ref()).expect("32-byte key");
    c.decrypt(Nonce::from_slice(nonce), Payload { msg: ct, aad })
        .map(Zeroizing::new)
        .map_err(|_| crate::Error::WrongPassword)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_open_and_tamper() {
        let k = Zeroizing::new(random::<32>());
        let (n, mut ct) = seal(&k, b"secret", b"aad");
        assert_eq!(open(&k, &n, &ct, b"aad").unwrap().as_slice(), b"secret");
        assert!(matches!(
            open(&k, &n, &ct, b"other"),
            Err(crate::Error::WrongPassword)
        ));
        ct[0] ^= 1;
        assert!(open(&k, &n, &ct, b"aad").is_err());
        let other = Zeroizing::new(random::<32>());
        let (n2, ct2) = seal(&k, b"x", b"");
        assert!(open(&other, &n2, &ct2, b"").is_err());
    }

    #[test]
    fn kdf_is_deterministic_and_salted() {
        let p = KdfParams::insecure_for_tests();
        let a = derive_kek("pw", b"0123456789abcdef", p).unwrap();
        let b = derive_kek("pw", b"0123456789abcdef", p).unwrap();
        let c = derive_kek("pw", b"fedcba9876543210", p).unwrap();
        assert_eq!(*a, *b);
        assert_ne!(*a, *c);
        assert!(KdfParams {
            m_kib: 1024,
            ..KdfParams::default()
        }
        .check(false)
        .is_err());
        assert!(KdfParams::default().check(false).is_ok());
    }
}
