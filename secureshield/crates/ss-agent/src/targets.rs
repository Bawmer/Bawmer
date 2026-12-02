//! Scan target sets: quick scan locations, full-scan roots, pseudo filesystems.

use std::path::{Path, PathBuf};

fn env_path(var: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// Locations where malware usually lands or persists. Only existing
/// directories are returned.
pub fn quick_scan() -> Vec<PathBuf> {
    let mut v = Vec::new();
    #[cfg(windows)]
    {
        if let Some(home) = env_path("USERPROFILE") {
            for d in ["Downloads", "Desktop", "Documents"] {
                v.push(home.join(d));
            }
        }
        if let Some(appdata) = env_path("APPDATA") {
            v.push(appdata.join(r"Microsoft\Windows\Start Menu\Programs\Startup"));
            v.push(appdata);
        }
        v.extend(env_path("LOCALAPPDATA").map(|p| p.join("Temp")));
        v.extend(env_path("TEMP"));
        v.extend(
            env_path("ProgramData")
                .map(|p| p.join(r"Microsoft\Windows\Start Menu\Programs\StartUp")),
        );
        v.extend(env_path("PUBLIC"));
    }
    #[cfg(not(windows))]
    {
        if let Some(home) = env_path("HOME") {
            for d in ["Downloads", "Desktop", ".config/autostart", ".local/bin"] {
                v.push(home.join(d));
            }
        }
        v.push(PathBuf::from("/tmp"));
        v.push(PathBuf::from("/var/tmp"));
        v.push(PathBuf::from("/dev/shm"));
    }
    v.retain(|p| p.is_dir());
    v.sort();
    v.dedup();
    // Drop entries already covered by a parent in the list.
    let all = v.clone();
    v.retain(|p| !all.iter().any(|q| q != p && p.starts_with(q)));
    v
}

/// Folders watched by real-time protection: where downloads, attachments and
/// persistence land, for **every** local user profile (the service runs as
/// SYSTEM/root, not as the logged-in user). Only existing directories.
pub fn realtime_roots() -> Vec<PathBuf> {
    let mut v = Vec::new();
    #[cfg(windows)]
    {
        let users = std::env::var_os("SystemDrive")
            .map_or_else(
                || PathBuf::from(r"C:\"),
                |d| PathBuf::from(format!("{}\\", d.to_string_lossy())),
            )
            .join("Users");
        if let Ok(rd) = std::fs::read_dir(&users) {
            for e in rd.flatten() {
                let home = e.path();
                for sub in [
                    "Downloads",
                    "Desktop",
                    "Documents",
                    r"AppData\Local\Temp",
                    r"AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup",
                ] {
                    v.push(home.join(sub));
                }
            }
        }
        v.extend(
            env_path("ProgramData")
                .map(|p| p.join(r"Microsoft\Windows\Start Menu\Programs\StartUp")),
        );
        v.extend(env_path("SystemRoot").map(|p| p.join("Temp")));
    }
    #[cfg(not(windows))]
    {
        for base in ["/home", "/Users"] {
            if let Ok(rd) = std::fs::read_dir(base) {
                for e in rd.flatten() {
                    for sub in ["Downloads", "Desktop", ".config/autostart"] {
                        v.push(e.path().join(sub));
                    }
                }
            }
        }
        if let Some(home) = env_path("HOME") {
            v.push(home.join("Downloads"));
        }
        for d in ["/tmp", "/var/tmp", "/dev/shm"] {
            v.push(PathBuf::from(d));
        }
    }
    v.retain(|p| p.is_dir());
    v.sort();
    v.dedup();
    let all = v.clone();
    v.retain(|p| !all.iter().any(|q| q != p && p.starts_with(q)));
    v
}

/// Roots for a full scan: all fixed drive letters on Windows, `/` elsewhere.
pub fn full_scan() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        (b'A'..=b'Z')
            .map(|c| PathBuf::from(format!("{}:\\", c as char)))
            .filter(|p| p.is_dir())
            .collect()
    }
    #[cfg(not(windows))]
    {
        vec![PathBuf::from("/")]
    }
}

/// Kernel pseudo filesystems that must never be walked.
pub fn is_pseudo_fs(p: &Path) -> bool {
    #[cfg(unix)]
    {
        ["/proc", "/sys", "/dev", "/run"]
            .iter()
            .any(|r| p == Path::new(r))
            && p != Path::new("/dev/shm")
    }
    #[cfg(not(unix))]
    {
        let _ = p;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_targets_exist_and_are_not_nested() {
        let q = quick_scan();
        for p in &q {
            assert!(p.is_dir());
            assert!(!q.iter().any(|o| o != p && p.starts_with(o)));
        }
        assert_ne!(full_scan(), Vec::<PathBuf>::new());
    }

    #[cfg(unix)]
    #[test]
    fn pseudo_fs() {
        assert!(is_pseudo_fs(Path::new("/proc")));
        assert!(!is_pseudo_fs(Path::new("/home")));
        assert!(!is_pseudo_fs(Path::new("/dev/shm")));
    }
}
