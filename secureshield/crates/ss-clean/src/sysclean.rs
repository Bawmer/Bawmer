//! System cleaning: machine-wide junk that only an administrator may remove
//! (Windows temp folder, Windows Update downloads, system crash dumps, old
//! system logs, Delivery Optimization cache; on Linux `/var/tmp`,
//! `/var/crash`, downloaded packages and rotated logs).
//!
//! Unlike the rest of this crate it runs in the **service** (SYSTEM / root),
//! so it is written against a local user who tries to make the service
//! delete something else:
//!
//! * only fixed, well-known roots are cleaned — never a path from a request;
//! * a root that is itself a link (symlink, junction) is skipped;
//! * links are never followed, and deleting a link (or a hard link) removes
//!   only that name, never what it points to;
//! * in roots that ordinary users can write to (`C:\Windows\Temp`,
//!   `/var/tmp`, `/var/crash`) only files **directly in the root** are
//!   deleted: a user could otherwise swap a sub-folder for a junction
//!   between the scan and the delete;
//! * on Unix, sub-folders are entered only when owned by root and not
//!   writable by group or others;
//! * age limits leave anything recent alone, and files in use fail quietly.

use crate::junk::{CleanReport, Rule};
use crate::{mtime, now};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// System junk categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    /// System temp folder (`C:\Windows\Temp`, `/var/tmp`).
    SystemTemp,
    /// Finished Windows Update downloads / downloaded packages (apt, dnf).
    UpdateCache,
    /// System crash dumps and error reports.
    SystemDumps,
    /// Old system log files (CBS, DISM, rotated logs).
    OldLogs,
    /// Delivery Optimization peer cache (Windows).
    DeliveryOptimization,
}

impl Category {
    /// All categories in display order.
    pub const ALL: [Category; 5] = [
        Category::SystemTemp,
        Category::UpdateCache,
        Category::SystemDumps,
        Category::OldLogs,
        Category::DeliveryOptimization,
    ];

    /// Stable key.
    pub fn key(self) -> &'static str {
        match self {
            Category::SystemTemp => "system_temp",
            Category::UpdateCache => "update_cache",
            Category::SystemDumps => "system_dumps",
            Category::OldLogs => "old_logs",
            Category::DeliveryOptimization => "delivery_optimization",
        }
    }

    /// Parse a key.
    pub fn from_key(k: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.key() == k)
    }
}

/// One root to clean.
#[derive(Debug, Clone)]
pub struct Root {
    /// Category.
    pub category: Category,
    /// Folder.
    pub path: PathBuf,
    /// What is matched.
    pub rule: Rule,
    /// Ordinary users can create files here: only top-level files go.
    pub user_writable: bool,
}

/// Where system cleaning looks.
#[derive(Debug, Clone, Default)]
pub struct Roots {
    /// Roots that exist on this machine.
    pub entries: Vec<Root>,
}

const DAY: i64 = 86_400;

fn rule(min_age: i64, extensions: Vec<&'static str>, top: bool) -> Rule {
    Rule {
        min_age,
        extensions,
        top_level_only: top,
        prefix: None,
    }
}

impl Roots {
    /// Add a root (skipped unless it is a real folder, not a link).
    pub fn add(&mut self, category: Category, path: PathBuf, rule: Rule, user_writable: bool) {
        // A root that is itself a link or junction is never cleaned.
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_dir()) {
            self.entries.push(Root {
                category,
                path,
                rule,
                user_writable,
            });
        }
    }

    /// The machine-wide locations on this system.
    pub fn detect() -> Self {
        let mut r = Self::default();
        if cfg!(windows) {
            let win = std::env::var_os("SystemRoot")
                .or_else(|| std::env::var_os("windir"))
                .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
            r.add(
                Category::SystemTemp,
                win.join("Temp"),
                rule(2 * DAY, vec![], false),
                true,
            );
            r.add(
                Category::UpdateCache,
                win.join(r"SoftwareDistribution\Download"),
                rule(10 * DAY, vec![], false),
                false,
            );
            r.add(
                Category::SystemDumps,
                win.join("Minidump"),
                rule(0, vec!["dmp"], true),
                false,
            );
            r.add(
                Category::SystemDumps,
                win.join("LiveKernelReports"),
                rule(0, vec!["dmp"], false),
                false,
            );
            r.add(
                Category::SystemDumps,
                win.clone(),
                Rule {
                    min_age: 0,
                    extensions: vec!["dmp"],
                    top_level_only: true,
                    prefix: Some("memory"),
                },
                false,
            );
            r.add(
                Category::OldLogs,
                win.join(r"Logs\CBS"),
                rule(30 * DAY, vec!["log", "cab"], true),
                false,
            );
            r.add(
                Category::OldLogs,
                win.join(r"Logs\DISM"),
                rule(30 * DAY, vec!["log"], true),
                false,
            );
            r.add(
                Category::DeliveryOptimization,
                win.join(
                    r"ServiceProfiles\NetworkService\AppData\Local\Microsoft\Windows\DeliveryOptimization\Cache",
                ),
                rule(3 * DAY, vec![], false),
                false,
            );
        } else {
            r.add(
                Category::SystemTemp,
                "/var/tmp".into(),
                rule(30 * DAY, vec![], true),
                true,
            );
            r.add(
                Category::SystemDumps,
                "/var/crash".into(),
                rule(0, vec![], true),
                true,
            );
            r.add(
                Category::UpdateCache,
                "/var/cache/apt/archives".into(),
                rule(0, vec!["deb"], true),
                false,
            );
            r.add(
                Category::UpdateCache,
                "/var/cache/dnf".into(),
                rule(7 * DAY, vec!["rpm"], false),
                false,
            );
            r.add(
                Category::OldLogs,
                "/var/log".into(),
                rule(7 * DAY, vec!["gz", "xz", "bz2", "zst", "old", "1"], false),
                false,
            );
        }
        r
    }
}

/// Scan result of one category.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct CategoryScan {
    /// Category key.
    pub category: String,
    /// Matching files.
    pub files: u64,
    /// Their size.
    pub bytes: u64,
}

/// Whether a sub-folder may be entered with elevated rights.
fn trusted_dir(m: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        m.uid() == 0 && m.mode() & 0o022 == 0
    }
    #[cfg(not(unix))]
    {
        let _ = m;
        true
    }
}

fn walk(root: &Root, now: i64, mut f: impl FnMut(&Path, &std::fs::Metadata)) {
    let max_depth = if root.user_writable || root.rule.top_level_only {
        1
    } else {
        usize::MAX
    };
    let it = walkdir::WalkDir::new(&root.path)
        .follow_links(false)
        .min_depth(1)
        .max_depth(max_depth)
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0 || !e.file_type().is_dir() || e.metadata().is_ok_and(|m| trusted_dir(&m))
        });
    for e in it.filter_map(Result::ok) {
        // Does not follow links: a link is never a regular file here.
        let Ok(m) = e.metadata() else { continue };
        if !m.file_type().is_file() || !e.path().starts_with(&root.path) {
            continue;
        }
        if root.rule.matches_entry(e.path(), &m, now, e.depth()) {
            f(e.path(), &m);
        }
    }
}

/// Scan every category.
pub fn scan(roots: &Roots) -> Vec<CategoryScan> {
    let now = now();
    let mut out: Vec<CategoryScan> = Category::ALL
        .iter()
        .map(|c| CategoryScan {
            category: c.key().into(),
            ..CategoryScan::default()
        })
        .collect();
    for root in &roots.entries {
        let i = Category::ALL
            .iter()
            .position(|c| *c == root.category)
            .unwrap_or(0);
        let s = &mut out[i];
        walk(root, now, |_, m| {
            s.files += 1;
            s.bytes += m.len();
        });
    }
    out
}

/// Delete what the rules match in the chosen categories.
pub fn clean(roots: &Roots, cats: &[Category]) -> CleanReport {
    let now = now();
    let mut r = CleanReport::default();
    for root in roots.entries.iter().filter(|x| cats.contains(&x.category)) {
        walk(root, now, |p, m| {
            // Re-check right before deleting: still a plain file, not a link.
            let still = std::fs::symlink_metadata(p).is_ok_and(|n| {
                n.file_type().is_file() && n.len() == m.len() && mtime(&n) == mtime(m)
            });
            match still.then(|| std::fs::remove_file(p)) {
                Some(Ok(())) => {
                    r.deleted += 1;
                    r.freed += m.len();
                }
                _ => r.failed += 1,
            }
        });
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn age(p: &Path, days: u64) {
        let t = std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86_400);
        fs::File::options()
            .write(true)
            .open(p)
            .unwrap()
            .set_modified(t)
            .unwrap();
    }

    #[test]
    fn user_writable_roots_only_lose_top_level_files() {
        let d = tempfile::tempdir().unwrap();
        let tmp = d.path().join("tmp");
        fs::create_dir_all(tmp.join("sub")).unwrap();
        fs::write(tmp.join("old.bin"), vec![0u8; 100]).unwrap();
        age(&tmp.join("old.bin"), 40);
        fs::write(tmp.join("new.bin"), b"x").unwrap();
        fs::write(tmp.join("sub/deep.bin"), vec![0u8; 7]).unwrap();
        age(&tmp.join("sub/deep.bin"), 40);
        let victim = d.path().join("victim.txt");
        fs::write(&victim, b"keep").unwrap();
        age(&victim, 40);
        #[cfg(unix)]
        std::os::unix::fs::symlink(&victim, tmp.join("link.txt")).unwrap();

        let mut roots = Roots::default();
        roots.add(
            Category::SystemTemp,
            tmp.clone(),
            rule(30 * DAY, vec![], false),
            true,
        );
        let s = scan(&roots);
        assert_eq!((s[0].files, s[0].bytes), (1, 100), "{s:?}");
        let r = clean(&roots, &[Category::SystemTemp]);
        assert_eq!((r.deleted, r.freed), (1, 100));
        assert!(tmp.join("new.bin").exists(), "recent file kept");
        assert!(
            tmp.join("sub/deep.bin").exists(),
            "sub-folders of a user-writable root kept"
        );
        assert!(victim.exists(), "link target untouched");
    }

    #[test]
    fn admin_roots_recurse_by_rule_and_skip_linked_roots() {
        let d = tempfile::tempdir().unwrap();
        let logs = d.path().join("log");
        fs::create_dir_all(logs.join("apt")).unwrap();
        for (n, days) in [
            ("syslog.1", 10),
            ("syslog", 10),
            ("apt/history.log.2.gz", 10),
            ("auth.log.1", 1),
        ] {
            fs::write(logs.join(n), b"12345").unwrap();
            age(&logs.join(n), days);
        }
        let mut roots = Roots::default();
        roots.add(
            Category::OldLogs,
            logs.clone(),
            rule(7 * DAY, vec!["gz", "1"], false),
            false,
        );
        let s = scan(&roots);
        let got = s.iter().find(|c| c.category == "old_logs").unwrap();
        // Sub-folders are entered only when root-owned and not group/other
        // writable: in a test run as a normal user only the top level counts.
        #[cfg(unix)]
        let expect = if is_root() { 2 } else { 1 };
        #[cfg(not(unix))]
        let expect = 2;
        assert_eq!(got.files, expect);
        clean(&roots, &[Category::OldLogs]);
        assert!(logs.join("syslog").exists() && logs.join("auth.log.1").exists());
        assert!(!logs.join("syslog.1").exists());

        #[cfg(unix)]
        {
            let link = d.path().join("linked");
            std::os::unix::fs::symlink(&logs, &link).unwrap();
            let mut r = Roots::default();
            r.add(Category::OldLogs, link, rule(0, vec![], false), false);
            assert!(r.entries.is_empty(), "a linked root is never cleaned");
        }
        for c in Category::ALL {
            assert_eq!(Category::from_key(c.key()), Some(c));
        }
        assert!(Roots::detect().entries.iter().all(|r| r.path.is_dir()));
    }

    #[cfg(unix)]
    fn is_root() -> bool {
        use std::os::unix::fs::MetadataExt;
        fs::metadata("/proc/self").is_ok_and(|m| m.uid() == 0)
    }
}
