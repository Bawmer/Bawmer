//! Junk cleaner: files that only take space.
//!
//! Each [`Category`] is a set of roots plus a rule (minimum age, file
//! extensions). A scan walks the roots without following links and sums
//! what the rule matches; a clean walks them again with the same rule and
//! deletes file by file, so nothing that appeared or changed after the scan
//! is removed blindly. Files in use fail quietly and are counted.

use crate::{mtime, now};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Junk categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    /// The user's temp folder (files older than a day).
    Temp,
    /// Browser caches (Chrome, Edge, Brave, Firefox).
    BrowserCache,
    /// Thumbnail caches.
    Thumbnails,
    /// Crash dumps and error reports.
    CrashDumps,
    /// Recycle Bin (Windows) / Trash (Linux).
    RecycleBin,
    /// Installers in Downloads older than 30 days (suggested, not preselected).
    OldInstallers,
}

impl Category {
    /// All categories in display order.
    pub const ALL: [Category; 6] = [
        Category::Temp,
        Category::BrowserCache,
        Category::Thumbnails,
        Category::CrashDumps,
        Category::RecycleBin,
        Category::OldInstallers,
    ];

    /// Stable key.
    pub fn key(self) -> &'static str {
        match self {
            Category::Temp => "temp",
            Category::BrowserCache => "browser_cache",
            Category::Thumbnails => "thumbnails",
            Category::CrashDumps => "crash_dumps",
            Category::RecycleBin => "recycle_bin",
            Category::OldInstallers => "old_installers",
        }
    }

    /// Parse a key.
    pub fn from_key(k: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.key() == k)
    }

    /// Selected by default in a one-click clean.
    pub fn default_selected(self) -> bool {
        !matches!(self, Category::OldInstallers | Category::RecycleBin)
    }
}

/// What a category matches under a root.
#[derive(Debug, Clone)]
pub struct Rule {
    /// Leave files younger than this (seconds) alone.
    pub min_age: i64,
    /// Only these extensions (lower case, without dot); empty = all files.
    pub extensions: Vec<&'static str>,
    /// Only files directly in the root (no recursion).
    pub top_level_only: bool,
    /// Only file names starting with this.
    pub prefix: Option<&'static str>,
}

impl Rule {
    fn all(min_age: i64) -> Self {
        Self {
            min_age,
            extensions: Vec::new(),
            top_level_only: false,
            prefix: None,
        }
    }

    pub(crate) fn matches_entry(
        &self,
        path: &Path,
        m: &std::fs::Metadata,
        now: i64,
        depth: usize,
    ) -> bool {
        self.matches(path, m, now, depth)
    }

    fn matches(&self, path: &Path, m: &std::fs::Metadata, now: i64, depth: usize) -> bool {
        if self.top_level_only && depth != 1 {
            return false;
        }
        if now - mtime(m) < self.min_age {
            return false;
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if let Some(p) = self.prefix {
            if !name.starts_with(p) {
                return false;
            }
        }
        if self.extensions.is_empty() {
            return true;
        }
        path.extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .is_some_and(|e| self.extensions.contains(&e.as_str()))
    }
}

/// Where each category looks.
#[derive(Debug, Clone, Default)]
pub struct Roots {
    /// (category, root, rule).
    pub entries: Vec<(Category, PathBuf, Rule)>,
    /// Use the shell's Recycle Bin API (Windows).
    pub shell_recycle_bin: bool,
}

const DAY: i64 = 86_400;

fn chromium_caches(base: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(base) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name == "Default" || name.starts_with("Profile ") || name == "Guest Profile" {
            for c in [
                "Cache",
                "Code Cache",
                "GPUCache",
                "Service Worker/CacheStorage",
            ] {
                let p = e.path().join(c);
                if p.is_dir() {
                    out.push(p);
                }
            }
        }
    }
}

impl Roots {
    /// The current user's locations on this system.
    pub fn detect() -> Self {
        let mut r = Self::default();
        let Some(home) = crate::home() else {
            return r;
        };
        let mut add = |c: Category, p: PathBuf, rule: Rule| {
            if p.is_dir() {
                r.entries.push((c, p, rule));
            }
        };
        let mut caches = Vec::new();
        let installers = Rule {
            min_age: 30 * DAY,
            extensions: if cfg!(windows) {
                vec!["exe", "msi", "msix", "msixbundle"]
            } else {
                vec!["deb", "rpm", "appimage", "run"]
            },
            top_level_only: true,
            prefix: None,
        };
        if cfg!(windows) {
            let local = std::env::var_os("LOCALAPPDATA")
                .map_or_else(|| home.join("AppData/Local"), PathBuf::from);
            add(Category::Temp, std::env::temp_dir(), Rule::all(DAY));
            for b in [
                "Google/Chrome/User Data",
                "Microsoft/Edge/User Data",
                "BraveSoftware/Brave-Browser/User Data",
            ] {
                chromium_caches(&local.join(b), &mut caches);
            }
            if let Ok(rd) = std::fs::read_dir(local.join("Mozilla/Firefox/Profiles")) {
                for e in rd.flatten() {
                    caches.push(e.path().join("cache2"));
                }
            }
            add(
                Category::Thumbnails,
                local.join("Microsoft/Windows/Explorer"),
                Rule {
                    min_age: 0,
                    extensions: vec!["db"],
                    top_level_only: true,
                    prefix: Some("thumbcache_"),
                },
            );
            add(Category::CrashDumps, local.join("CrashDumps"), Rule::all(0));
            add(
                Category::CrashDumps,
                local.join("Microsoft/Windows/WER/ReportArchive"),
                Rule::all(0),
            );
            add(
                Category::CrashDumps,
                local.join("Microsoft/Windows/WER/ReportQueue"),
                Rule::all(0),
            );
            r.shell_recycle_bin = true;
        } else {
            // Only the user's own temp files: a per-user TMPDIR when set,
            // otherwise nothing (a shared /tmp holds other users' files).
            if let Some(t) = std::env::var_os("TMPDIR").map(PathBuf::from) {
                if t != Path::new("/tmp") && t != Path::new("/var/tmp") {
                    add(Category::Temp, t, Rule::all(DAY));
                }
            }
            let cache = std::env::var_os("XDG_CACHE_HOME")
                .map_or_else(|| home.join(".cache"), PathBuf::from);
            for b in [
                "google-chrome",
                "chromium",
                "BraveSoftware/Brave-Browser",
                "microsoft-edge",
            ] {
                chromium_caches(&cache.join(b), &mut caches);
            }
            if let Ok(rd) = std::fs::read_dir(cache.join("mozilla/firefox")) {
                for e in rd.flatten() {
                    caches.push(e.path().join("cache2"));
                }
            }
            add(Category::Thumbnails, cache.join("thumbnails"), Rule::all(0));
            let data = std::env::var_os("XDG_DATA_HOME")
                .map_or_else(|| home.join(".local/share"), PathBuf::from);
            add(Category::RecycleBin, data.join("Trash/files"), Rule::all(0));
            add(Category::RecycleBin, data.join("Trash/info"), Rule::all(0));
        }
        for c in caches {
            add(Category::BrowserCache, c, Rule::all(0));
        }
        add(Category::OldInstallers, home.join("Downloads"), installers);
        r
    }
}

/// Scan result of one category.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CategoryScan {
    /// Category key.
    pub category: String,
    /// Matching files.
    pub files: u64,
    /// Their size.
    pub bytes: u64,
    /// Selected by default.
    pub selected: bool,
}

/// Result of a clean.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct CleanReport {
    /// Files deleted.
    pub deleted: u64,
    /// Bytes freed.
    pub freed: u64,
    /// Files that could not be deleted (in use, no access).
    pub failed: u64,
}

fn walk(root: &Path, rule: &Rule, now: i64, mut f: impl FnMut(&Path, &std::fs::Metadata)) {
    for e in walkdir::WalkDir::new(root)
        .follow_links(false)
        .min_depth(1)
        .into_iter()
        .filter_map(Result::ok)
    {
        // `DirEntry::metadata` does not follow links: a link is never a
        // regular file here, so link targets are never touched.
        let Ok(m) = e.metadata() else { continue };
        if !m.file_type().is_file() || !e.path().starts_with(root) {
            continue;
        }
        if rule.matches(e.path(), &m, now, e.depth()) {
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
            selected: c.default_selected(),
            ..CategoryScan::default()
        })
        .collect();
    let idx = |c: Category| Category::ALL.iter().position(|x| *x == c).unwrap_or(0);
    for (c, root, rule) in &roots.entries {
        let s = &mut out[idx(*c)];
        walk(root, rule, now, |_, m| {
            s.files += 1;
            s.bytes += m.len();
        });
    }
    if roots.shell_recycle_bin {
        if let Some((n, b)) = ss_platform::perf::recycle_bin_size() {
            let s = &mut out[idx(Category::RecycleBin)];
            s.files += n;
            s.bytes += b;
        }
    }
    out
}

/// Delete what the rules match in the chosen categories, then remove
/// directories left empty below each root (never the root itself).
pub fn clean(roots: &Roots, cats: &[Category]) -> CleanReport {
    let now = now();
    let mut r = CleanReport::default();
    for (c, root, rule) in &roots.entries {
        if !cats.contains(c) {
            continue;
        }
        walk(root, rule, now, |p, m| match std::fs::remove_file(p) {
            Ok(()) => {
                r.deleted += 1;
                r.freed += m.len();
            }
            Err(_) => r.failed += 1,
        });
        if !rule.top_level_only {
            remove_empty_dirs(root);
        }
    }
    if roots.shell_recycle_bin && cats.contains(&Category::RecycleBin) {
        if let Some((n, b)) = ss_platform::perf::recycle_bin_size() {
            if n > 0 && ss_platform::perf::empty_recycle_bin() {
                r.deleted += n;
                r.freed += b;
            }
        }
    }
    r
}

fn remove_empty_dirs(root: &Path) {
    let dirs: Vec<PathBuf> = walkdir::WalkDir::new(root)
        .follow_links(false)
        .min_depth(1)
        .contents_first(true)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_dir())
        .map(|e| e.path().to_path_buf())
        .collect();
    for d in dirs {
        // Fails (as wanted) when the directory is not empty.
        let _ = std::fs::remove_dir(&d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn old(p: &Path) {
        let t = std::time::SystemTime::now() - std::time::Duration::from_secs(40 * 86_400);
        fs::File::options()
            .write(true)
            .open(p)
            .unwrap()
            .set_modified(t)
            .unwrap();
    }

    #[test]
    fn scans_and_cleans_by_rule() {
        let d = tempfile::tempdir().unwrap();
        let temp = d.path().join("temp");
        let dl = d.path().join("dl");
        fs::create_dir_all(temp.join("sub/deeper")).unwrap();
        fs::create_dir_all(dl.join("keep")).unwrap();
        fs::write(temp.join("old.tmp"), vec![0u8; 100]).unwrap();
        old(&temp.join("old.tmp"));
        fs::write(temp.join("sub/deeper/old2.log"), vec![0u8; 50]).unwrap();
        old(&temp.join("sub/deeper/old2.log"));
        fs::write(temp.join("fresh.tmp"), b"x").unwrap(); // younger than a day
        fs::write(dl.join("setup.exe"), vec![0u8; 10]).unwrap();
        old(&dl.join("setup.exe"));
        fs::write(dl.join("photo.jpg"), b"y").unwrap();
        old(&dl.join("photo.jpg"));
        fs::write(dl.join("keep/inner.exe"), b"z").unwrap();
        old(&dl.join("keep/inner.exe"));
        let outside = d.path().join("outside.txt");
        fs::write(&outside, b"never").unwrap();
        old(&outside);
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, temp.join("link.txt")).unwrap();

        let roots = Roots {
            entries: vec![
                (Category::Temp, temp.clone(), Rule::all(DAY)),
                (
                    Category::OldInstallers,
                    dl.clone(),
                    Rule {
                        min_age: 30 * DAY,
                        extensions: vec!["exe", "msi"],
                        top_level_only: true,
                        prefix: None,
                    },
                ),
            ],
            shell_recycle_bin: false,
        };
        let s = scan(&roots);
        let get = |k: &str| s.iter().find(|x| x.category == k).unwrap().clone();
        assert_eq!((get("temp").files, get("temp").bytes), (2, 150));
        assert_eq!(
            (get("old_installers").files, get("old_installers").bytes),
            (1, 10)
        );
        assert!(get("temp").selected && !get("old_installers").selected);

        let r = clean(&roots, &[Category::Temp]);
        assert_eq!((r.deleted, r.freed, r.failed), (2, 150, 0));
        assert!(temp.join("fresh.tmp").exists(), "recent file kept");
        assert!(!temp.join("sub").exists(), "empty folders removed");
        assert!(temp.exists(), "root kept");
        assert!(outside.exists(), "link target untouched");
        assert!(dl.join("setup.exe").exists(), "unselected category kept");

        let r = clean(&roots, &[Category::OldInstallers]);
        assert_eq!(r.deleted, 1);
        assert!(dl.join("photo.jpg").exists() && dl.join("keep/inner.exe").exists());
    }

    #[test]
    fn prefix_rule_and_keys() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("thumbcache_256.db"), b"a").unwrap();
        fs::write(d.path().join("iconcache_256.db"), b"b").unwrap();
        let roots = Roots {
            entries: vec![(
                Category::Thumbnails,
                d.path().to_path_buf(),
                Rule {
                    min_age: 0,
                    extensions: vec!["db"],
                    top_level_only: true,
                    prefix: Some("thumbcache_"),
                },
            )],
            shell_recycle_bin: false,
        };
        let s = scan(&roots);
        assert_eq!(
            s.iter().find(|x| x.category == "thumbnails").unwrap().files,
            1
        );
        for c in Category::ALL {
            assert_eq!(Category::from_key(c.key()), Some(c));
        }
        assert_eq!(Category::from_key("nope"), None);
        // Detection works on any machine (possibly finding nothing).
        let r = Roots::detect();
        assert!(r.entries.iter().all(|(_, p, _)| p.is_dir()));
    }

    #[test]
    fn chromium_profiles_found() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("Default/Cache")).unwrap();
        fs::create_dir_all(d.path().join("Profile 2/Code Cache")).unwrap();
        fs::create_dir_all(d.path().join("Crashpad")).unwrap();
        let mut v = Vec::new();
        chromium_caches(d.path(), &mut v);
        v.sort();
        assert_eq!(v.len(), 2);
    }
}
