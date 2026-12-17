//! # ss-clean — performance & maintenance (master spec §3.7, §3.6 data tools)
//!
//! Everything here runs in the **user's** context (dashboard, `ssctl`): it
//! cleans what belongs to the user, never system folders, and never needs
//! the SYSTEM service.
//!
//! * [`junk`] — temp files, browser caches, thumbnails, crash dumps, the
//!   Recycle Bin / Trash, old installers (suggested, not preselected).
//! * [`startup`] — startup programs with an estimated impact; enable/disable
//!   the way Task Manager does (Windows `StartupApproved`, XDG autostart).
//! * [`files`] — large-file finder, duplicate finder by size → partial hash →
//!   full SHA-256.
//! * [`shred`] — overwrite files with random data before deleting them.
//! * [`browser`] — cookies, history, sessions and cache of closed browsers;
//!   saved passwords, bookmarks and autofill are never touched.
//! * [`sysclean`] — **system cleaning** (Windows temp, update downloads,
//!   system crash dumps, old logs). The one module that runs in the
//!   service with elevated rights; see its own safety rules.
//! * [`system`] — resource monitor, Boost (working-set trim + startup
//!   suggestions), Do-Not-Disturb detection.
//!
//! Safety rules shared by all modules: links (symlinks, junctions) are never
//! followed, deletions stay inside the root they were found under, files
//! changed recently are left alone, and failures (files in use) are counted,
//! not fatal.

pub mod browser;
pub mod files;
pub mod junk;
pub mod shred;
pub mod startup;
pub mod sysclean;
pub mod system;

use std::path::{Path, PathBuf};

/// Errors.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// I/O.
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// The path is not allowed for this operation.
    #[error("refused: {0}")]
    Refused(String),
    /// Not found.
    #[error("not found: {0}")]
    NotFound(String),
    /// A browser is still running.
    #[error("close {0} first")]
    BrowserRunning(String),
    /// SQLite.
    #[error("database: {0}")]
    Db(#[from] rusqlite::Error),
    /// Not available on this system.
    #[error("not supported on this system")]
    Unsupported,
}

/// Result alias.
pub type Result<T> = std::result::Result<T, Error>;

/// Unix seconds now.
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Modification time of a metadata record (Unix seconds).
pub(crate) fn mtime(m: &std::fs::Metadata) -> i64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Human-readable size.
pub fn human(bytes: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let f = bytes as f64;
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KB", f / 1024.0),
        1_048_576..1_073_741_824 => format!("{:.1} MB", f / 1_048_576.0),
        _ => format!("{:.2} GB", f / 1_073_741_824.0),
    }
}

/// The user's home directory.
pub fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

/// Per-user settings folder (`%APPDATA%\\SecureShield`,
/// `$XDG_DATA_HOME/secureshield` or `~/.local/share/secureshield`; the
/// `SS_USER_DIR` variable overrides it). Holds the Do-Not-Disturb setting,
/// the Bank Mode site list and the Secure Browser profile.
pub fn user_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("SS_USER_DIR") {
        return PathBuf::from(p);
    }
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|h| h.join(".local/share")));
    base.unwrap_or_else(std::env::temp_dir)
        .join(if cfg!(windows) {
            "SecureShield"
        } else {
            "secureshield"
        })
}

/// Folders the tools never write to, whatever the user selects: the system
/// and program folders, and the root of a drive.
pub fn protected(path: &Path) -> bool {
    let p = path.to_string_lossy().replace('\\', "/").to_lowercase();
    let p = p.trim_end_matches('/');
    if p.is_empty() || (p.len() == 2 && p.ends_with(':')) {
        return true;
    }
    let roots: &[&str] = if cfg!(windows) {
        &[
            "c:/windows",
            "c:/program files",
            "c:/program files (x86)",
            "c:/programdata",
            "c:/$recycle.bin",
            "c:/system volume information",
            "c:/recovery",
            "c:/boot",
        ]
    } else {
        &[
            "/bin", "/boot", "/dev", "/etc", "/lib", "/lib32", "/lib64", "/opt", "/proc", "/run",
            "/sbin", "/snap", "/srv", "/sys", "/usr", "/var",
        ]
    };
    if let Some(h) = home() {
        if h.to_string_lossy().replace('\\', "/").to_lowercase() == p {
            return true;
        }
    }
    roots
        .iter()
        .any(|r| p == *r || p.starts_with(&format!("{r}/")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_well() {
        assert_eq!(human(10), "10 B");
        assert_eq!(human(2048), "2.0 KB");
        assert_eq!(human(5 * 1_048_576), "5.0 MB");
        assert_eq!(human(3 * 1_073_741_824), "3.00 GB");
    }

    #[test]
    fn system_folders_are_protected() {
        if cfg!(windows) {
            assert!(protected(Path::new(r"C:\Windows\System32\x.dll")));
            assert!(protected(Path::new(r"C:\")));
            assert!(protected(Path::new("C:")));
            assert!(!protected(Path::new(r"C:\Users\me\Downloads\a.zip")));
        } else {
            assert!(protected(Path::new("/etc/passwd")));
            assert!(protected(Path::new("/usr")));
            assert!(protected(Path::new("/")));
            assert!(!protected(Path::new("/tmp/x")));
            assert!(!protected(Path::new("/usrx/file")));
        }
        if let Some(h) = home() {
            assert!(protected(&h), "the home folder itself");
            assert!(!protected(&h.join("Downloads/a.zip")));
        }
        assert!(now() > 1_700_000_000);
        assert!(
            user_dir().ends_with(if cfg!(windows) {
                "SecureShield"
            } else {
                "secureshield"
            }) || std::env::var_os("SS_USER_DIR").is_some()
        );
    }
}
