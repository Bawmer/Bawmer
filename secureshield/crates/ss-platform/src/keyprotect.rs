//! Secret wrapping at rest.
//!
//! Wrapped blobs start with a one-byte scheme tag so stores stay readable when
//! a machine moves between schemes:
//! * `0x00` — unwrapped (Unix, and legacy Phase 1 key files have no tag at all:
//!   exactly 32 bytes).
//! * `0x01` — DPAPI, machine scope (`CRYPTPROTECT_LOCAL_MACHINE`).
//!
//! Machine-scope DPAPI binds the blob to this Windows installation: a copied
//! disk image or backup cannot decrypt it. Any process on the machine *can*
//! decrypt it, so the ACL on the data directory (SYSTEM + Administrators)
//! remains the access control; DPAPI adds protection against offline theft.

use crate::{PlatformError, Result};
use zeroize::Zeroizing;

const TAG_PLAIN: u8 = 0x00;
const TAG_DPAPI_MACHINE: u8 = 0x01;

/// Name of the scheme [`protect`] uses on this platform.
pub const SCHEME: &str = if cfg!(windows) {
    "dpapi-machine"
} else {
    "file-permissions"
};

/// Wrap `secret` with the platform scheme.
///
/// # Errors
/// [`PlatformError::Crypto`] if the OS refuses.
pub fn protect(secret: &[u8]) -> Result<Vec<u8>> {
    #[cfg(windows)]
    {
        let mut out = vec![TAG_DPAPI_MACHINE];
        out.extend_from_slice(&dpapi::protect(secret)?);
        Ok(out)
    }
    #[cfg(not(windows))]
    {
        let mut out = vec![TAG_PLAIN];
        out.extend_from_slice(secret);
        Ok(out)
    }
}

/// Unwrap a blob produced by [`protect`].
///
/// # Errors
/// Unknown tag, a DPAPI blob on a non-Windows system, or OS failure.
pub fn unprotect(blob: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    match blob.split_first() {
        Some((&TAG_PLAIN, rest)) => Ok(Zeroizing::new(rest.to_vec())),
        #[cfg(windows)]
        Some((&TAG_DPAPI_MACHINE, rest)) => dpapi::unprotect(rest),
        #[cfg(not(windows))]
        Some((&TAG_DPAPI_MACHINE, _)) => Err(PlatformError::Crypto(
            "DPAPI blob on a non-Windows system".into(),
        )),
        _ => Err(PlatformError::Crypto("unknown key wrapping scheme".into())),
    }
}

/// Whether `blob` is already wrapped with the scheme this platform prefers.
pub fn is_preferred(blob: &[u8]) -> bool {
    let want = if cfg!(windows) {
        TAG_DPAPI_MACHINE
    } else {
        TAG_PLAIN
    };
    blob.first() == Some(&want)
}

#[cfg(windows)]
mod dpapi {
    use super::{PlatformError, Result, Zeroizing};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_LOCAL_MACHINE,
        CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    fn blob_in(data: &[u8]) -> Result<CRYPT_INTEGER_BLOB> {
        Ok(CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(data.len())
                .map_err(|_| PlatformError::Crypto("secret too large".into()))?,
            pbData: data.as_ptr().cast_mut(),
        })
    }

    /// Copies an OS-allocated blob out and frees it.
    fn take(out: &CRYPT_INTEGER_BLOB) -> Vec<u8> {
        // SAFETY: on success the OS returns `cbData` readable bytes at `pbData`,
        // allocated with LocalAlloc; we copy them and free exactly once.
        unsafe {
            let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData.cast());
            v
        }
    }

    pub fn protect(secret: &[u8]) -> Result<Vec<u8>> {
        let input = blob_in(secret)?;
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: `input` points into `secret`, which outlives the call; all
        // optional pointer arguments are null as documented; `out` is a valid
        // out-parameter.
        let ok = unsafe {
            CryptProtectData(
                &raw const input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_LOCAL_MACHINE | CRYPTPROTECT_UI_FORBIDDEN,
                &raw mut out,
            )
        };
        if ok == 0 {
            return Err(PlatformError::Crypto(format!(
                "CryptProtectData: {}",
                std::io::Error::last_os_error()
            )));
        }
        Ok(take(&out))
    }

    pub fn unprotect(blob: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        let input = blob_in(blob)?;
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: as in `protect`.
        let ok = unsafe {
            CryptUnprotectData(
                &raw const input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &raw mut out,
            )
        };
        if ok == 0 {
            return Err(PlatformError::Crypto(format!(
                "CryptUnprotectData: {}",
                std::io::Error::last_os_error()
            )));
        }
        Ok(Zeroizing::new(take(&out)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let secret = [7u8; 32];
        let blob = protect(&secret).unwrap();
        assert!(is_preferred(&blob));
        assert_eq!(&unprotect(&blob).unwrap()[..], &secret);
        #[cfg(windows)]
        assert!(
            !blob.windows(32).any(|w| w == secret),
            "DPAPI output must not contain the secret"
        );
    }

    #[test]
    fn rejects_unknown_scheme() {
        assert!(unprotect(&[0x7F, 1, 2]).is_err());
        assert!(unprotect(&[]).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn tampered_dpapi_blob_fails() {
        let mut blob = protect(&[1u8; 32]).unwrap();
        let n = blob.len();
        blob[n - 5] ^= 0xFF;
        assert!(unprotect(&blob).is_err());
    }
}
