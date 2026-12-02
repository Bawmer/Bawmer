//! Minimal service log: `<data_dir>/logs/ssd.log`, rotated at 5 MiB (one backup).
//! Messages never include file contents; paths are logged for detections only.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const MAX_LOG: u64 = 5 * 1024 * 1024;

struct Logger {
    path: PathBuf,
    file: Mutex<Option<File>>,
    console: bool,
}

static LOGGER: OnceLock<Logger> = OnceLock::new();

/// Initialise logging (first call wins).
pub fn init(data_dir: &Path, console: bool) {
    let dir = data_dir.join("logs");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("ssd.log");
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok();
    let _ = LOGGER.set(Logger {
        path,
        file: Mutex::new(file),
        console,
    });
}

/// Write one line at `level`.
pub fn write(level: &str, msg: &str) {
    let line = format!(
        "{} {level:<5} {msg}\n",
        jiff::Timestamp::now()
            .round(jiff::Unit::Second)
            .unwrap_or_else(|_| jiff::Timestamp::now())
    );
    let Some(l) = LOGGER.get() else {
        eprint!("{line}");
        return;
    };
    if l.console {
        eprint!("{line}");
    }
    let mut guard = l
        .file
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if guard
        .as_ref()
        .and_then(|f| f.metadata().ok())
        .is_some_and(|m| m.len() > MAX_LOG)
    {
        *guard = None;
        let _ = std::fs::rename(&l.path, l.path.with_extension("log.1"));
        *guard = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&l.path)
            .ok();
    }
    if let Some(f) = guard.as_mut() {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Info line.
pub fn info(msg: &str) {
    write("INFO", msg);
}
/// Warning line.
pub fn warn(msg: &str) {
    write("WARN", msg);
}
/// Error line.
pub fn error(msg: &str) {
    write("ERROR", msg);
}
