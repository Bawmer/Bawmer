//! SecureShield password vault (master spec §3.6).
//!
//! - [`vault`]: the encrypted file (Argon2id KEK, AES-256-GCM data key and
//!   entries), locked / unlocked states, atomic saves.
//! - [`model`]: entries (logins, secure notes) and URL matching for autofill.
//! - [`totp`]: RFC 6238 one-time codes and `otpauth://` URIs.
//! - [`strength`]: zxcvbn estimate and the password generator.
//! - [`audit`]: weak, reused, old and exposed passwords (local list and the
//!   opt-in k-anonymity range API).
//! - [`import`] / [`export`]: browsers, Bitwarden, 1Password, generic CSV.
//!
//! The vault belongs to one user and is handled only by that user's
//! processes; the SYSTEM service never sees it.

pub mod agent;
pub mod audit;
pub mod crypto;
pub mod export;
pub mod import;
pub mod model;
pub mod monitor;
pub mod strength;
pub mod totp;
pub mod vault;

pub use crypto::KdfParams;
pub use model::{Entry, Kind, Summary};
pub use vault::{Locked, Unlocked};

/// Vault errors.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Wrong master password (or a tampered key header).
    #[error("wrong master password")]
    WrongPassword,
    /// An entry failed authentication.
    #[error("entry {0} is damaged or was tampered with")]
    Tampered(String),
    /// Not a vault file / unsupported / malformed.
    #[error("invalid vault file: {0}")]
    Format(String),
    /// The master password is too weak.
    #[error("master password too weak: {0}")]
    WeakMaster(String),
    /// No vault at the path.
    #[error("no vault found")]
    NotFound,
    /// A vault already exists at the path.
    #[error("a vault already exists there")]
    Exists,
    /// No entry with that id.
    #[error("no such entry")]
    NoEntry,
    /// Entry limit reached.
    #[error("the vault is full")]
    Full,
    /// Invalid input.
    #[error("{0}")]
    Invalid(String),
    /// Network failure (exposure check).
    #[error("network: {0}")]
    Network(String),
    /// I/O.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
