//! # ss-ipc — service control protocol
//!
//! One request per connection, newline-delimited JSON, at most
//! [`MAX_MESSAGE`] bytes each way. Access control is enforced by the channel
//! itself (`ss_platform::ipc`: SYSTEM/Administrators-only pipe, owner-only
//! socket), so every connected client is privileged.

use serde::{Deserialize, Serialize};
use ss_platform::ipc::{self, Endpoint};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::time::Duration;

/// Largest message accepted in either direction.
pub const MAX_MESSAGE: u64 = 256 * 1024;

/// Requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    /// Service status.
    Status,
    /// Reload signatures from disk (after `ssctl sigdb install`).
    Reload,
    /// Pause real-time protection; it re-arms automatically.
    Pause {
        /// Minutes (1..=1440).
        minutes: u32,
    },
    /// Resume real-time protection now.
    Resume,
    /// Check for signature updates now.
    Update,
    /// Run a scheduled-style scan now.
    ScanNow {
        /// Full instead of quick.
        full: bool,
    },
}

/// Real-time protection state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RealtimeStatus {
    /// Watching at all.
    pub enabled: bool,
    /// Unix seconds until which protection is paused, if paused.
    pub paused_until: Option<i64>,
    /// Watched roots.
    pub watched: Vec<String>,
    /// File events received.
    pub events: u64,
    /// Files scanned.
    pub scanned: u64,
    /// Threats handled.
    pub threats: u64,
    /// Last detection, human readable.
    pub last_threat: Option<String>,
}

/// Full status.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceStatus {
    /// Service version.
    pub version: String,
    /// Process id.
    pub pid: u32,
    /// Seconds since start.
    pub uptime_secs: u64,
    /// Real-time protection.
    pub realtime: RealtimeStatus,
    /// Active signature version.
    pub signature_version: Option<u64>,
    /// Signature publication time.
    pub signature_published_at: Option<u64>,
    /// Signatures older than 7 days.
    pub signatures_stale: bool,
    /// Update source.
    pub update_source: Option<String>,
    /// Last update attempt.
    pub update_last_check: Option<i64>,
    /// Last update error.
    pub update_last_error: Option<String>,
    /// Number of enabled schedules.
    pub schedules: usize,
    /// A scheduled or requested scan is running.
    pub scan_running: bool,
}

/// Responses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    /// Success flag.
    pub ok: bool,
    /// Human-readable message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Status payload for [`Request::Status`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ServiceStatus>,
}

impl Response {
    /// Success with a message.
    pub fn ok(msg: impl Into<String>) -> Self {
        Self {
            ok: true,
            message: Some(msg.into()),
            status: None,
        }
    }
    /// Failure with a message.
    pub fn err(msg: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: Some(msg.into()),
            status: None,
        }
    }
}

/// Read one capped JSON line.
///
/// # Errors
/// I/O, oversize or JSON errors.
pub fn read_message<T: for<'de> Deserialize<'de>>(r: impl Read) -> io::Result<T> {
    let mut line = String::new();
    BufReader::new(r.take(MAX_MESSAGE + 1)).read_line(&mut line)?;
    if line.len() as u64 > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message too large",
        ));
    }
    serde_json::from_str(line.trim_end()).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Write one JSON line.
///
/// # Errors
/// I/O errors.
pub fn write_message<T: Serialize>(mut w: impl Write, msg: &T) -> io::Result<()> {
    let mut s =
        serde_json::to_string(msg).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    s.push('\n');
    w.write_all(s.as_bytes())?;
    w.flush()
}

/// Send `req` to the service and wait for the response.
///
/// # Errors
/// Not running / access denied / protocol errors.
pub fn call(ep: &Endpoint, req: &Request) -> io::Result<Response> {
    let mut s = ipc::connect(ep)?;
    #[cfg(unix)]
    {
        s.set_read_timeout(Some(Duration::from_secs(30)))?;
    }
    #[cfg(not(unix))]
    let _ = Duration::from_secs(30);
    write_message(&mut s, req)?;
    read_message(&mut s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_format_is_stable() {
        assert_eq!(
            serde_json::to_string(&Request::Pause { minutes: 15 }).unwrap(),
            r#"{"cmd":"pause","minutes":15}"#
        );
        assert_eq!(
            serde_json::to_string(&Request::Status).unwrap(),
            r#"{"cmd":"status"}"#
        );
        let r: Request = serde_json::from_str(r#"{"cmd":"scan_now","full":true}"#).unwrap();
        assert_eq!(r, Request::ScanNow { full: true });
        assert!(serde_json::from_str::<Request>(r#"{"cmd":"format_c"}"#).is_err());
    }

    #[test]
    fn oversized_message_rejected() {
        let big = vec![b'a'; usize::try_from(MAX_MESSAGE).unwrap() + 10];
        assert!(read_message::<Request>(&big[..]).is_err());
    }
}
