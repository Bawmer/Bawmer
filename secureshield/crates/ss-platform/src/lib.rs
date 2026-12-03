//! # ss-platform — the OS boundary
//!
//! Everything that has to talk to the operating system below `std`:
//!
//! * [`keyprotect`] — wrap secrets at rest. Windows: DPAPI, machine scope
//!   (audit P2-5). Unix: no OS key store is assumed; the caller relies on
//!   owner-only permissions.
//! * [`securefile`] — open, read and delete files **by handle**, refusing
//!   symlinks, junctions and redirected parents (audit P2-1). A privileged
//!   service must never delete "the file at this path" after an unprivileged
//!   user has had a chance to swap a directory for a junction.
//! * [`ipc`] — the service's local control channel: a named pipe that only
//!   SYSTEM and Administrators may open (Windows), or an owner-only Unix
//!   socket (audit P2-4).
//! * [`elevate`] — run a command with administrator rights (UAC prompt), so
//!   the unelevated dashboard can perform protection-weakening actions only
//!   with the user's explicit consent.
//! * [`stamp`] — change stamps for the verdict cache built from metadata an
//!   unprivileged user cannot forge (audit A-01). Windows: volume serial +
//!   NTFS file ID + USN. Unix: ctime + device + inode.
//!
//! * [`perf`] — working-set trim, quiet-time state, Recycle Bin, clipboard.
//! * [`privacy`] — camera/microphone use and app permissions (Windows
//!   consent store, Linux `/proc`).
//! * [`tun`] — layer-3 TUN adapters for the VPN (Linux `/dev/net/tun`,
//!   Windows Wintun loaded from an absolute path).
//!
//! This is the only crate where `unsafe` is permitted. Every unsafe block
//! carries a `SAFETY:` comment, enforced by `clippy::undocumented_unsafe_blocks`.

pub mod elevate;
pub mod ipc;
pub mod keyprotect;
pub mod perf;
pub mod privacy;
pub mod securefile;
pub mod stamp;
pub mod term;
pub mod tun;

/// Default data directory: `%ProgramData%\\SecureShield` on Windows,
/// `$XDG_DATA_HOME/secureshield` (or `~/.local/share/secureshield`) elsewhere.
pub fn default_data_dir() -> std::path::PathBuf {
    use std::path::PathBuf;
    #[cfg(windows)]
    {
        std::env::var_os("ProgramData")
            .map_or_else(|| PathBuf::from(r"C:\\ProgramData"), PathBuf::from)
            .join("SecureShield")
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .unwrap_or_else(|| PathBuf::from("/var/lib"))
            .join("secureshield")
    }
}

/// Platform errors.
#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    /// I/O error.
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    /// The path resolved somewhere other than expected (symlink/junction in the chain).
    #[error("path redirected: expected {expected}, resolved to {actual}")]
    Redirected {
        /// Expected location.
        expected: String,
        /// Where the OS actually resolved it.
        actual: String,
    },
    /// The target is a symlink, junction or other reparse point.
    #[error("refusing to operate on a link or reparse point: {0}")]
    Link(String),
    /// Not a regular file.
    #[error("not a regular file: {0}")]
    NotRegular(String),
    /// The file changed identity between open and the requested operation.
    #[error("file was replaced during the operation: {0}")]
    Replaced(String),
    /// Key protection failed.
    #[error("key protection: {0}")]
    Crypto(String),
}

/// Result alias.
pub type Result<T> = std::result::Result<T, PlatformError>;
