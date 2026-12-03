//! Secure file shredder.
//!
//! Each file is overwritten `passes` times with random data (flushed to disk
//! after every pass), truncated, renamed to a random name (so the old name
//! is not left in the directory entry) and deleted.
//!
//! Limits, shown to the user: on SSDs (wear levelling), copy-on-write or
//! journaling file systems, cloud-synced folders and volumes with snapshots
//! or shadow copies, old copies of the data can survive elsewhere on the
//! device. Full-disk encryption is the real protection there.

use serde::Serialize;
use std::fs::OpenOptions;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// Result of a shred run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ShredReport {
    /// Files destroyed.
    pub files: u64,
    /// Bytes overwritten (per pass counted once).
    pub bytes: u64,
    /// Paths that could not be shredded, with the reason.
    pub failed: Vec<(PathBuf, String)>,
}

fn random_name() -> String {
    let mut b = [0u8; 12];
    if getrandom::getrandom(&mut b).is_err() {
        // Fall back to the clock; uniqueness matters, secrecy does not.
        b[..8].copy_from_slice(&crate::now().to_le_bytes());
    }
    hex::encode(b)
}

/// Overwrite, truncate, rename and delete one regular file.
///
/// # Errors
/// Symlinks, non-files, protected paths, I/O.
pub fn shred_file(path: &Path, passes: u32) -> crate::Result<u64> {
    if crate::protected(path) {
        return Err(crate::Error::Refused(path.display().to_string()));
    }
    let m = std::fs::symlink_metadata(path)?;
    if !m.file_type().is_file() {
        return Err(crate::Error::Refused(format!(
            "{} is not a regular file",
            path.display()
        )));
    }
    let len = m.len();
    {
        let mut f = OpenOptions::new().write(true).open(path)?;
        let mut buf = vec![0u8; 64 * 1024];
        for _ in 0..passes.max(1) {
            f.seek(SeekFrom::Start(0))?;
            let mut left = len;
            while left > 0 {
                let n = usize::try_from(left.min(buf.len() as u64)).unwrap_or(buf.len());
                getrandom::getrandom(&mut buf[..n])
                    .map_err(|e| std::io::Error::other(e.to_string()))?;
                f.write_all(&buf[..n])?;
                left -= n as u64;
            }
            f.sync_all()?;
        }
        f.set_len(0)?;
        f.sync_all()?;
    }
    let target = path.with_file_name(random_name());
    let doomed = if std::fs::rename(path, &target).is_ok() {
        target
    } else {
        path.to_path_buf()
    };
    std::fs::remove_file(doomed)?;
    Ok(len)
}

/// Shred files and folders (folders recursively; links inside them are
/// removed, never followed).
pub fn shred(paths: &[PathBuf], passes: u32) -> ShredReport {
    let mut r = ShredReport::default();
    for p in paths {
        shred_one(p, passes, &mut r);
    }
    r
}

fn shred_one(p: &Path, passes: u32, r: &mut ShredReport) {
    if crate::protected(p) {
        r.failed
            .push((p.to_path_buf(), "protected location".into()));
        return;
    }
    let m = match std::fs::symlink_metadata(p) {
        Ok(m) => m,
        Err(e) => {
            r.failed.push((p.to_path_buf(), e.to_string()));
            return;
        }
    };
    let ft = m.file_type();
    if ft.is_symlink() {
        // Remove the link itself; the target is someone else's file.
        if let Err(e) = std::fs::remove_file(p).or_else(|_| std::fs::remove_dir(p)) {
            r.failed.push((p.to_path_buf(), e.to_string()));
        }
    } else if ft.is_dir() {
        match std::fs::read_dir(p) {
            Ok(rd) => {
                for e in rd.flatten() {
                    shred_one(&e.path(), passes, r);
                }
                if let Err(e) = std::fs::remove_dir(p) {
                    r.failed.push((p.to_path_buf(), e.to_string()));
                }
            }
            Err(e) => r.failed.push((p.to_path_buf(), e.to_string())),
        }
    } else {
        match shred_file(p, passes) {
            Ok(n) => {
                r.files += 1;
                r.bytes += n;
            }
            Err(e) => r.failed.push((p.to_path_buf(), e.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn shreds_files_and_folders() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        fs::write(p.join("secret.txt"), b"top secret data").unwrap();
        fs::create_dir_all(p.join("dir/sub")).unwrap();
        fs::write(p.join("dir/a.bin"), vec![7u8; 100_000]).unwrap();
        fs::write(p.join("dir/sub/b"), b"").unwrap();
        let keep = p.join("keep.txt");
        fs::write(&keep, b"not mine to shred").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&keep, p.join("dir/link")).unwrap();

        let r = shred(&[p.join("secret.txt"), p.join("dir"), p.join("missing")], 2);
        assert_eq!(r.files, 3);
        assert_eq!(r.bytes, 15 + 100_000);
        assert_eq!(r.failed.len(), 1, "{:?}", r.failed);
        assert!(!p.join("secret.txt").exists() && !p.join("dir").exists());
        assert_eq!(
            fs::read(&keep).unwrap(),
            b"not mine to shred",
            "link target untouched"
        );
        let left: Vec<_> = fs::read_dir(p)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(left, ["keep.txt"], "no renamed leftovers");
    }

    #[test]
    fn refuses_protected_and_non_files() {
        let d = tempfile::tempdir().unwrap();
        assert!(shred_file(d.path(), 1).is_err());
        let r = shred(
            &[PathBuf::from(if cfg!(windows) {
                r"C:\Windows"
            } else {
                "/etc"
            })],
            1,
        );
        assert_eq!(r.files, 0);
        assert_eq!(r.failed.len(), 1);
    }
}
