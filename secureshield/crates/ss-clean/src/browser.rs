//! Browser private-data shredder.
//!
//! Clears cache, cookies, history and saved sessions of Chromium-based
//! browsers (Chrome, Edge, Brave, Chromium) and Firefox, for every profile.
//! Saved passwords (`Login Data`, `logins.json`, `key4.db`), bookmarks,
//! autofill (`Web Data`, `formhistory.sqlite`) and extensions are **never**
//! touched: the code only knows the paths it clears.
//!
//! A browser that is running holds these files open and rewrites them on
//! exit, so clearing is refused until it is closed.

use serde::Serialize;
use std::path::{Path, PathBuf};

/// Supported browsers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Browser {
    /// Google Chrome.
    Chrome,
    /// Microsoft Edge.
    Edge,
    /// Brave.
    Brave,
    /// Chromium.
    Chromium,
    /// Mozilla Firefox.
    Firefox,
}

impl Browser {
    /// All browsers.
    pub const ALL: [Browser; 5] = [
        Browser::Chrome,
        Browser::Edge,
        Browser::Brave,
        Browser::Chromium,
        Browser::Firefox,
    ];

    /// Display name.
    pub fn name(self) -> &'static str {
        match self {
            Browser::Chrome => "Chrome",
            Browser::Edge => "Edge",
            Browser::Brave => "Brave",
            Browser::Chromium => "Chromium",
            Browser::Firefox => "Firefox",
        }
    }

    /// Stable key.
    pub fn key(self) -> &'static str {
        match self {
            Browser::Chrome => "chrome",
            Browser::Edge => "edge",
            Browser::Brave => "brave",
            Browser::Chromium => "chromium",
            Browser::Firefox => "firefox",
        }
    }

    /// Parse a key.
    pub fn from_key(k: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.key() == k)
    }

    /// Process names (lower case, without `.exe`).
    pub fn processes(self) -> &'static [&'static str] {
        match self {
            Browser::Chrome => &["chrome", "google-chrome"],
            Browser::Edge => &["msedge", "microsoft-edge"],
            Browser::Brave => &["brave", "brave-browser"],
            Browser::Chromium => &["chromium", "chromium-browser"],
            Browser::Firefox => &["firefox", "firefox-bin"],
        }
    }

    fn chromium_based(self) -> bool {
        self != Browser::Firefox
    }
}

/// What to clear.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Item {
    /// Cached pages, scripts, images.
    Cache,
    /// Cookies (signs you out of websites).
    Cookies,
    /// Browsing history and search terms.
    History,
    /// Open tabs and last session.
    Sessions,
}

impl Item {
    /// All items.
    pub const ALL: [Item; 4] = [Item::Cache, Item::Cookies, Item::History, Item::Sessions];

    /// Stable key.
    pub fn key(self) -> &'static str {
        match self {
            Item::Cache => "cache",
            Item::Cookies => "cookies",
            Item::History => "history",
            Item::Sessions => "sessions",
        }
    }

    /// Parse a key.
    pub fn from_key(k: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|i| i.key() == k)
    }
}

/// One browser profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Profile {
    /// Browser.
    pub browser: Browser,
    /// Profile folder name (`Default`, `Profile 1`, `abcd.default-release`).
    pub name: String,
    /// Profile folder.
    pub dir: PathBuf,
    /// Cache folder root for this profile (may equal `dir`).
    pub cache_dir: PathBuf,
}

/// Result of a clear.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ClearReport {
    /// Files removed.
    pub files: u64,
    /// Bytes removed.
    pub bytes: u64,
    /// History rows deleted.
    pub history_rows: u64,
}

/// Profiles under a Chromium "User Data" folder; caches mirrored under
/// `cache_root` when given (Linux keeps them in `~/.cache`).
pub fn chromium_profiles(
    browser: Browser,
    user_data: &Path,
    cache_root: Option<&Path>,
) -> Vec<Profile> {
    let Ok(rd) = std::fs::read_dir(user_data) else {
        return Vec::new();
    };
    let mut v: Vec<Profile> = rd
        .flatten()
        .filter(|e| e.path().join("Preferences").is_file())
        .map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            Profile {
                browser,
                cache_dir: cache_root.map_or_else(|| e.path(), |c| c.join(&name)),
                dir: e.path(),
                name,
            }
        })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// Firefox profiles under a `Profiles` folder (those with `prefs.js`).
pub fn firefox_profiles(profiles: &Path, cache_root: Option<&Path>) -> Vec<Profile> {
    chromium_like_scan(profiles, "prefs.js")
        .into_iter()
        .map(|(name, dir)| Profile {
            browser: Browser::Firefox,
            cache_dir: cache_root.map_or_else(|| dir.clone(), |c| c.join(&name)),
            dir,
            name,
        })
        .collect()
}

fn chromium_like_scan(root: &Path, marker: &str) -> Vec<(String, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut v: Vec<_> = rd
        .flatten()
        .filter(|e| e.path().join(marker).is_file())
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect();
    v.sort();
    v
}

/// All profiles of installed browsers for the current user.
pub fn profiles() -> Vec<Profile> {
    let Some(home) = crate::home() else {
        return Vec::new();
    };
    let mut v = Vec::new();
    if cfg!(windows) {
        let local = std::env::var_os("LOCALAPPDATA")
            .map_or_else(|| home.join(r"AppData\Local"), PathBuf::from);
        let roaming = std::env::var_os("APPDATA")
            .map_or_else(|| home.join(r"AppData\Roaming"), PathBuf::from);
        for (b, rel) in [
            (Browser::Chrome, r"Google\Chrome\User Data"),
            (Browser::Edge, r"Microsoft\Edge\User Data"),
            (Browser::Brave, r"BraveSoftware\Brave-Browser\User Data"),
            (Browser::Chromium, r"Chromium\User Data"),
        ] {
            v.extend(chromium_profiles(b, &local.join(rel), None));
        }
        let rel = r"Mozilla\Firefox\Profiles";
        v.extend(firefox_profiles(&roaming.join(rel), Some(&local.join(rel))));
    } else {
        let config = home.join(".config");
        let cache = home.join(".cache");
        for (b, rel) in [
            (Browser::Chrome, "google-chrome"),
            (Browser::Edge, "microsoft-edge"),
            (Browser::Brave, "BraveSoftware/Brave-Browser"),
            (Browser::Chromium, "chromium"),
        ] {
            v.extend(chromium_profiles(
                b,
                &config.join(rel),
                Some(&cache.join(rel)),
            ));
        }
        v.extend(firefox_profiles(
            &home.join(".mozilla/firefox"),
            Some(&cache.join("mozilla/firefox")),
        ));
    }
    v
}

/// Browsers among `which` that are running now.
pub fn running(which: &[Browser]) -> Vec<Browser> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    let mut sys = System::new();
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    let names: std::collections::HashSet<String> = sys
        .processes()
        .values()
        .map(|p| {
            let n = p.name().to_string_lossy().to_lowercase();
            n.strip_suffix(".exe").map(str::to_owned).unwrap_or(n)
        })
        .collect();
    which
        .iter()
        .copied()
        .filter(|b| b.processes().iter().any(|p| names.contains(*p)))
        .collect()
}

/// Paths (relative to the profile or cache folder) an item removes.
fn paths(p: &Profile, item: Item) -> Vec<PathBuf> {
    let d = &p.dir;
    let c = &p.cache_dir;
    let rel = |base: &Path, names: &[&str]| names.iter().map(|n| base.join(n)).collect::<Vec<_>>();
    match (p.browser.chromium_based(), item) {
        (true, Item::Cache) => {
            let mut v = rel(
                c,
                &[
                    "Cache",
                    "Code Cache",
                    "GPUCache",
                    "Service Worker/CacheStorage",
                ],
            );
            if c != d {
                v.extend(rel(d, &["Cache", "Code Cache", "GPUCache"]));
            }
            v
        }
        (true, Item::Cookies) => rel(
            d,
            &[
                "Network/Cookies",
                "Network/Cookies-journal",
                "Cookies",
                "Cookies-journal",
            ],
        ),
        (true, Item::History) => rel(
            d,
            &[
                "History-journal",
                "Visited Links",
                "Top Sites",
                "Top Sites-journal",
                "Shortcuts",
                "Shortcuts-journal",
            ],
        ),
        (true, Item::Sessions) => rel(
            d,
            &[
                "Sessions",
                "Current Session",
                "Current Tabs",
                "Last Session",
                "Last Tabs",
            ],
        ),
        (false, Item::Cache) => {
            let mut v = rel(c, &["cache2", "startupCache", "thumbnails"]);
            if c != d {
                v.extend(rel(d, &["cache2"]));
            }
            v
        }
        (false, Item::Cookies) => rel(
            d,
            &["cookies.sqlite", "cookies.sqlite-wal", "cookies.sqlite-shm"],
        ),
        (false, Item::History) => Vec::new(),
        (false, Item::Sessions) => rel(
            d,
            &[
                "sessionstore.jsonlz4",
                "sessionstore-backups",
                "sessionCheckpoints.json",
            ],
        ),
    }
}

/// Delete the rows of an SQLite history database; missing tables are
/// skipped. Returns rows deleted.
fn clear_history_db(db: &Path, statements: &[&str]) -> crate::Result<u64> {
    if !db.is_file() {
        return Ok(0);
    }
    let conn = rusqlite::Connection::open(db)?;
    conn.busy_timeout(std::time::Duration::from_secs(2))?;
    let mut rows = 0;
    for s in statements {
        match conn.execute(s, []) {
            Ok(n) => rows += n as u64,
            Err(rusqlite::Error::SqliteFailure(_, Some(msg))) if msg.contains("no such table") => {}
            Err(e) => return Err(e.into()),
        }
    }
    // Rewrite the file so deleted rows do not linger in free pages.
    conn.execute_batch("VACUUM;")?;
    Ok(rows)
}

const CHROMIUM_HISTORY: &[&str] = &[
    "DELETE FROM keyword_search_terms",
    "DELETE FROM visits",
    "DELETE FROM visit_source",
    "DELETE FROM urls",
    "DELETE FROM segments",
    "DELETE FROM segment_usage",
    "DELETE FROM downloads",
    "DELETE FROM downloads_url_chains",
];

/// Firefox: visits go; places stay only when bookmarked.
const FIREFOX_HISTORY: &[&str] = &[
    "DELETE FROM moz_historyvisits",
    "DELETE FROM moz_inputhistory",
    "DELETE FROM moz_places WHERE id NOT IN (SELECT fk FROM moz_bookmarks WHERE fk IS NOT NULL)",
];

fn remove(path: &Path, r: &mut ClearReport) -> crate::Result<()> {
    let Ok(m) = std::fs::symlink_metadata(path) else {
        return Ok(());
    };
    if m.is_dir() {
        for e in walkdir::WalkDir::new(path)
            .follow_links(false)
            .into_iter()
            .flatten()
        {
            if let Ok(fm) = e.metadata() {
                if fm.is_file() {
                    r.files += 1;
                    r.bytes += fm.len();
                }
            }
        }
        std::fs::remove_dir_all(path)?;
    } else {
        r.files += 1;
        r.bytes += m.len();
        std::fs::remove_file(path)?;
    }
    Ok(())
}

/// Clear items from one profile without checking whether the browser runs.
///
/// # Errors
/// I/O or SQLite errors.
pub fn clear_profile(p: &Profile, items: &[Item]) -> crate::Result<ClearReport> {
    let mut r = ClearReport::default();
    for &item in items {
        if item == Item::History {
            r.history_rows += if p.browser.chromium_based() {
                clear_history_db(&p.dir.join("History"), CHROMIUM_HISTORY)?
            } else {
                clear_history_db(&p.dir.join("places.sqlite"), FIREFOX_HISTORY)?
            };
        }
        for path in paths(p, item) {
            remove(&path, &mut r)?;
        }
    }
    Ok(r)
}

/// Clear items from the given profiles; refuses while any of their browsers
/// is running.
///
/// # Errors
/// [`crate::Error::BrowserRunning`], I/O or SQLite errors.
pub fn clear(profiles: &[Profile], items: &[Item]) -> crate::Result<ClearReport> {
    let mut which: Vec<Browser> = profiles.iter().map(|p| p.browser).collect();
    which.sort();
    which.dedup();
    if let Some(b) = running(&which).first() {
        return Err(crate::Error::BrowserRunning(b.name().into()));
    }
    let mut total = ClearReport::default();
    for p in profiles {
        let r = clear_profile(p, items)?;
        total.files += r.files;
        total.bytes += r.bytes;
        total.history_rows += r.history_rows;
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn sqlite(path: &Path, sql: &str) {
        let c = rusqlite::Connection::open(path).unwrap();
        c.execute_batch(sql).unwrap();
    }

    fn count(path: &Path, table: &str) -> i64 {
        let c = rusqlite::Connection::open(path).unwrap();
        c.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn keys_round_trip() {
        for b in Browser::ALL {
            assert_eq!(Browser::from_key(b.key()), Some(b));
            assert!(!b.name().is_empty() && !b.processes().is_empty());
        }
        for i in Item::ALL {
            assert_eq!(Item::from_key(i.key()), Some(i));
        }
        assert_eq!(Item::from_key("passwords"), None);
        let _ = profiles();
        assert_eq!(running(&[]), Vec::<Browser>::new());
    }

    #[test]
    fn clears_chromium_profile_but_keeps_passwords() {
        let d = tempfile::tempdir().unwrap();
        let ud = d.path().join("User Data");
        let prof = ud.join("Default");
        fs::create_dir_all(prof.join("Cache/Cache_Data")).unwrap();
        fs::create_dir_all(prof.join("Network")).unwrap();
        fs::create_dir_all(prof.join("Sessions")).unwrap();
        fs::create_dir_all(ud.join("NotAProfile")).unwrap();
        fs::write(prof.join("Preferences"), "{}").unwrap();
        fs::write(prof.join("Cache/Cache_Data/f_0001"), vec![0u8; 500]).unwrap();
        fs::write(prof.join("Network/Cookies"), vec![0u8; 100]).unwrap();
        fs::write(prof.join("Sessions/Session_1"), b"tabs").unwrap();
        for keep in ["Login Data", "Bookmarks", "Web Data"] {
            fs::write(prof.join(keep), b"keep me").unwrap();
        }
        sqlite(
            &prof.join("History"),
            "CREATE TABLE urls(id INTEGER PRIMARY KEY, url TEXT);
             CREATE TABLE visits(id INTEGER PRIMARY KEY, url INTEGER);
             CREATE TABLE keyword_search_terms(term TEXT);
             INSERT INTO urls VALUES (1,'https://a'),(2,'https://b');
             INSERT INTO visits VALUES (1,1),(2,2),(3,2);
             INSERT INTO keyword_search_terms VALUES ('secret search');",
        );

        let ps = chromium_profiles(Browser::Chrome, &ud, None);
        assert_eq!(ps.len(), 1);
        assert_eq!(ps[0].name, "Default");
        let r = clear(&ps, &Item::ALL).unwrap();
        assert_eq!(r.history_rows, 6);
        assert_eq!(r.files, 3);
        assert_eq!(r.bytes, 604);
        assert_eq!(count(&prof.join("History"), "urls"), 0);
        assert!(!prof.join("Cache").exists() && !prof.join("Network/Cookies").exists());
        assert!(!prof.join("Sessions").exists());
        for keep in ["Login Data", "Bookmarks", "Web Data", "Preferences"] {
            assert!(prof.join(keep).exists(), "{keep} must survive");
        }
        // Running again is a no-op.
        assert_eq!(clear(&ps, &Item::ALL).unwrap().files, 0);
    }

    #[test]
    fn clears_firefox_history_but_keeps_bookmarked_places() {
        let d = tempfile::tempdir().unwrap();
        let profs = d.path().join("Profiles");
        let cache = d.path().join("cache");
        let prof = profs.join("abc.default-release");
        fs::create_dir_all(&prof).unwrap();
        fs::create_dir_all(cache.join("abc.default-release/cache2/entries")).unwrap();
        fs::write(
            cache.join("abc.default-release/cache2/entries/x"),
            vec![0u8; 10],
        )
        .unwrap();
        fs::write(prof.join("prefs.js"), "").unwrap();
        fs::write(prof.join("cookies.sqlite"), vec![0u8; 20]).unwrap();
        fs::write(prof.join("sessionstore.jsonlz4"), vec![0u8; 5]).unwrap();
        fs::write(prof.join("logins.json"), b"keep").unwrap();
        fs::write(prof.join("key4.db"), b"keep").unwrap();
        sqlite(
            &prof.join("places.sqlite"),
            "CREATE TABLE moz_places(id INTEGER PRIMARY KEY, url TEXT);
             CREATE TABLE moz_historyvisits(id INTEGER PRIMARY KEY, place_id INTEGER);
             CREATE TABLE moz_bookmarks(id INTEGER PRIMARY KEY, fk INTEGER);
             INSERT INTO moz_places VALUES (1,'https://bookmarked'),(2,'https://visited');
             INSERT INTO moz_historyvisits VALUES (1,1),(2,2);
             INSERT INTO moz_bookmarks VALUES (1,1),(2,NULL);",
        );
        let ps = firefox_profiles(&profs, Some(&cache));
        assert_eq!(ps.len(), 1);
        let r = clear_profile(&ps[0], &Item::ALL).unwrap();
        assert_eq!(r.history_rows, 3);
        assert_eq!((r.files, r.bytes), (3, 35));
        assert_eq!(count(&prof.join("places.sqlite"), "moz_places"), 1);
        assert!(prof.join("logins.json").exists() && prof.join("key4.db").exists());
        assert!(!cache.join("abc.default-release/cache2").exists());
    }
}
