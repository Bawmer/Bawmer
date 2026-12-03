//! # ss-safebrowse — Secure Browser and Bank Mode (master spec §3.8)
//!
//! SecureShield does not ship its own browser engine. It launches an
//! installed Chromium-based browser (Edge, Chrome, Brave, Chromium) as a
//! **separate process** with an **isolated profile** that is hardened before
//! the first start:
//!
//! * forced HTTPS (`https_only_mode_enabled`, plus `http://` → `https://`
//!   before launch; loopback addresses are exempt),
//! * third-party cookies blocked, Do-Not-Track sent,
//! * WebRTC limited to proxied UDP (no local-IP leak), Privacy Sandbox ad
//!   APIs and `FedCM` off,
//! * no sync, no sign-in, no password saving or autofill,
//! * tracker blocking and the web shield through the SecureShield extension
//!   (`--load-extension`; branded Chrome 137+ ignores the flag — the
//!   extension is then installed the normal way, see the installer README).
//!
//! **Anti-fingerprinting** is what a clean profile gives: no stored
//! identifiers, cookies or history carried over from normal browsing, no
//! local IP via WebRTC. Chromium has no switch that makes canvas or font
//! fingerprints uniform; that limit is documented.
//!
//! **Bank Mode** additionally uses a fresh profile that is deleted when the
//! window closes, allows only the SecureShield extension, clears the
//! clipboard at start and end, and clears clipboard content left untouched
//! for 30 s while the session runs. Screenshot suppression is not possible
//! for another program's windows on Windows (`SetWindowDisplayAffinity` only
//! works on the caller's own windows) and is documented as a limit.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

/// Errors.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// I/O.
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// No supported browser installed.
    #[error(
        "no supported browser found (Edge, Chrome, Brave or Chromium); set SS_BROWSER to its path"
    )]
    NoBrowser,
    /// The address is not a web address.
    #[error("not a web address: {0}")]
    BadUrl(String),
    /// JSON.
    #[error("{0}")]
    Json(#[from] serde_json::Error),
}

/// Result alias.
pub type Result<T> = std::result::Result<T, Error>;

/// Session kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Hardened, isolated profile (kept between sessions unless ephemeral).
    Secure,
    /// Ephemeral profile, only our extension, clipboard protection.
    Bank,
}

/// An installed browser.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BrowserBin {
    /// Display name.
    pub name: String,
    /// Executable.
    pub path: PathBuf,
}

fn candidates() -> Vec<(&'static str, PathBuf)> {
    let mut v = Vec::new();
    if cfg!(windows) {
        let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
        for base in [
            env("ProgramFiles(x86)"),
            env("ProgramFiles"),
            env("LOCALAPPDATA"),
        ]
        .into_iter()
        .flatten()
        {
            v.push(("Edge", base.join(r"Microsoft\Edge\Application\msedge.exe")));
            v.push(("Chrome", base.join(r"Google\Chrome\Application\chrome.exe")));
            v.push((
                "Brave",
                base.join(r"BraveSoftware\Brave-Browser\Application\brave.exe"),
            ));
            v.push(("Chromium", base.join(r"Chromium\Application\chrome.exe")));
        }
    } else {
        let names = [
            ("Chrome", "google-chrome"),
            ("Chrome", "google-chrome-stable"),
            ("Edge", "microsoft-edge"),
            ("Brave", "brave-browser"),
            ("Chromium", "chromium"),
            ("Chromium", "chromium-browser"),
        ];
        let path = std::env::var_os("PATH").unwrap_or_default();
        for (n, exe) in names {
            for d in std::env::split_paths(&path) {
                v.push((n, d.join(exe)));
            }
        }
        // Playwright's Chromium (test and CI machines).
        if let Ok(rd) = std::fs::read_dir("/opt/pw-browsers") {
            let mut dirs: Vec<_> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("chromium-"))
                })
                .collect();
            dirs.sort();
            for d in dirs.into_iter().rev() {
                v.push(("Chromium", d.join("chrome-linux64/chrome")));
                v.push(("Chromium", d.join("chrome-linux/chrome")));
            }
        }
    }
    v
}

/// Find a supported browser: `SS_BROWSER` first, then Edge, Chrome, Brave,
/// Chromium in their standard locations.
pub fn find() -> Option<BrowserBin> {
    if let Some(p) = std::env::var_os("SS_BROWSER").map(PathBuf::from) {
        if p.is_file() {
            return Some(BrowserBin {
                name: "Custom".into(),
                path: p,
            });
        }
    }
    candidates()
        .into_iter()
        .find(|(_, p)| p.is_file())
        .map(|(n, p)| BrowserBin {
            name: n.into(),
            path: p,
        })
}

/// The unpacked SecureShield Chromium extension: `SS_EXTENSION_DIR`, else
/// `extensions/chrome` next to the running program (installed layout).
pub fn extension_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("SS_EXTENSION_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::current_exe()
                .ok()?
                .parent()
                .map(|d| d.join("extensions").join("chrome"))
        })?;
    dir.join("manifest.json").is_file().then_some(dir)
}

/// Host of an `http(s)` URL (lower case, without port or brackets).
pub fn host_of(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let auth = rest.split(['/', '?', '#']).next()?;
    let auth = auth.rsplit('@').next()?;
    let host = if let Some(v6) = auth.strip_prefix('[') {
        v6.split(']').next()?
    } else {
        auth.split(':').next()?
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

fn loopback(host: &str) -> bool {
    host == "localhost" || host == "::1" || host.starts_with("127.")
}

/// Normalize what the user typed into an `https://` URL. `http://` is
/// upgraded (forced HTTPS) except for loopback addresses; other schemes are
/// refused.
///
/// # Errors
/// [`Error::BadUrl`].
pub fn normalize_url(input: &str) -> Result<String> {
    let s = input.trim();
    let bad = || Error::BadUrl(input.to_owned());
    if s.is_empty() || s.chars().any(char::is_whitespace) {
        return Err(bad());
    }
    let lower = s.to_ascii_lowercase();
    let url = if lower.starts_with("https://") {
        format!("https://{}", &s[8..])
    } else if lower.starts_with("http://") {
        let plain = format!("http://{}", &s[7..]);
        let host = host_of(&plain).ok_or_else(bad)?;
        if loopback(&host) {
            plain
        } else {
            format!("https://{}", &s[7..])
        }
    } else if s.contains("://")
        || lower.starts_with("javascript:")
        || lower.starts_with("data:")
        || lower.starts_with("file:")
    {
        return Err(bad());
    } else {
        format!("https://{s}")
    };
    let host = host_of(&url).ok_or_else(bad)?;
    if !host.contains('.') && !loopback(&host) && !host.contains(':') {
        return Err(bad());
    }
    Ok(url)
}

/// The profile's `Default/Preferences`.
pub fn preferences(mode: Mode) -> Value {
    json!({
        "https_only_mode_enabled": true,
        "enable_do_not_track": true,
        "credentials_enable_service": false,
        "credentials_enable_autosignin": false,
        "autofill": { "profile_enabled": false, "credit_card_enabled": false },
        "profile": {
            "cookie_controls_mode": 1,
            "block_third_party_cookies": true,
            "password_manager_enabled": false,
            "default_content_setting_values": {
                "notifications": 2,
                "geolocation": 2,
                "sensors": 2,
                "payment_handler": 2
            },
            "exit_type": "Normal"
        },
        "safebrowsing": { "enabled": true },
        "search": { "suggest_enabled": false },
        "alternate_error_pages": { "enabled": false },
        "signin": { "allowed": false },
        "sync": { "requested": false },
        "translate": { "enabled": false },
        "webrtc": { "ip_handling_policy": "disable_non_proxied_udp", "multiple_routes_enabled": false, "nonproxied_udp_enabled": false },
        "privacy_sandbox": { "m1": { "topics_enabled": false, "fledge_enabled": false, "ad_measurement_enabled": false } },
        "browser": { "has_seen_welcome_page": true, "check_default_browser": false },
        "savefile": { "prompt_for_download": mode == Mode::Bank },
        "secureshield": { "mode": match mode { Mode::Secure => "secure", Mode::Bank => "bank" } }
    })
}

/// The profile's `Local State`: secure DNS upgrades automatically to the
/// system resolver's DNS-over-HTTPS (no third-party resolver is chosen).
pub fn local_state() -> Value {
    json!({
        "dns_over_https": { "mode": "automatic" },
        "browser": { "enabled_labs_experiments": [] }
    })
}

/// Write the hardened profile (existing settings are merged; our keys win).
///
/// # Errors
/// I/O, JSON.
pub fn prepare_profile(dir: &Path, mode: Mode) -> Result<()> {
    std::fs::create_dir_all(dir.join("Default"))?;
    write_merged(&dir.join("Default").join("Preferences"), &preferences(mode))?;
    write_merged(&dir.join("Local State"), &local_state())?;
    Ok(())
}

fn merge(base: &mut Value, over: &Value) {
    match (base, over) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                merge(b.entry(k.clone()).or_insert(Value::Null), v);
            }
        }
        (b, o) => *b = o.clone(),
    }
}

fn write_merged(path: &Path, ours: &Value) -> Result<()> {
    let mut v = std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    merge(&mut v, ours);
    std::fs::write(path, serde_json::to_vec(&v)?)?;
    Ok(())
}

/// Command-line switches for a session.
pub fn args(
    profile: &Path,
    mode: Mode,
    extension: Option<&Path>,
    extra: &[String],
    url: &str,
) -> Vec<OsString> {
    let mut a: Vec<OsString> = vec![
        format!("--user-data-dir={}", profile.display()).into(),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--disable-sync".into(),
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp".into(),
        "--disable-features=PrivacySandboxAdsAPIs,FedCm,InterestFeedContentSuggestions,MediaRouter,AutofillServerCommunication".into(),
    ];
    match (extension, mode) {
        (Some(ext), _) => {
            a.push(format!("--disable-extensions-except={}", ext.display()).into());
            a.push(format!("--load-extension={}", ext.display()).into());
        }
        (None, Mode::Bank) => a.push("--disable-extensions".into()),
        (None, Mode::Secure) => {}
    }
    if mode == Mode::Bank {
        a.push("--new-window".into());
    }
    a.extend(extra.iter().map(OsString::from));
    a.push(url.into());
    a
}

/// Clears clipboard content that has sat unchanged for `idle` while a
/// Bank Mode session runs (so a copied account number or one-time code does
/// not stay around for other programs).
#[derive(Debug, Clone)]
pub struct ClipboardGuard {
    idle: Duration,
    seq: Option<u32>,
    since: Instant,
    cleared_seq: Option<u32>,
}

impl ClipboardGuard {
    /// New guard.
    pub fn new(idle: Duration, now: Instant) -> Self {
        Self {
            idle,
            seq: None,
            since: now,
            cleared_seq: None,
        }
    }

    /// Feed the current clipboard sequence number; `true` = clear now.
    pub fn tick(&mut self, seq: u32, now: Instant) -> bool {
        if self.seq != Some(seq) {
            self.seq = Some(seq);
            self.since = now;
        }
        if self.cleared_seq == Some(seq) {
            return false;
        }
        if now.duration_since(self.since) >= self.idle {
            self.cleared_seq = Some(seq);
            return true;
        }
        false
    }

    /// Our own clear changed the sequence: remember that it is empty.
    pub fn cleared(&mut self, new_seq: u32) {
        self.seq = Some(new_seq);
        self.cleared_seq = Some(new_seq);
    }
}

/// How to launch.
#[derive(Debug, Clone)]
pub struct LaunchOptions {
    /// Session kind.
    pub mode: Mode,
    /// Normalized URL to open.
    pub url: String,
    /// Persistent profile folder (Secure mode); `None` = ephemeral.
    pub profile: Option<PathBuf>,
    /// The unpacked SecureShield extension, if available.
    pub extension: Option<PathBuf>,
    /// Browser; `None` = [`find`].
    pub browser: Option<PathBuf>,
    /// Extra switches (tests: `--headless=new`).
    pub extra_args: Vec<String>,
    /// Clipboard idle time before clearing (Bank Mode).
    pub clipboard_idle: Duration,
}

impl LaunchOptions {
    /// Defaults for a mode and URL.
    pub fn new(mode: Mode, url: String) -> Self {
        Self {
            mode,
            url,
            profile: None,
            extension: None,
            browser: None,
            extra_args: Vec::new(),
            clipboard_idle: Duration::from_secs(30),
        }
    }
}

/// What happened in a session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SessionReport {
    /// Browser exit code.
    pub exit_code: Option<i32>,
    /// Times the clipboard was cleared.
    pub clipboard_clears: u32,
    /// The ephemeral profile was deleted.
    pub profile_removed: bool,
    /// Ephemeral profile used.
    pub ephemeral: bool,
}

/// A running session.
pub struct Session {
    child: Child,
    profile: PathBuf,
    ephemeral: bool,
    mode: Mode,
    guard: ClipboardGuard,
    clears: u32,
}

fn ephemeral_dir(mode: Mode) -> PathBuf {
    let mut b = [0u8; 8];
    if getrandom::getrandom(&mut b).is_err() {
        b = u64::from(std::process::id()).to_le_bytes();
    }
    let kind = if mode == Mode::Bank { "bank" } else { "secure" };
    std::env::temp_dir().join(format!("secureshield-{kind}-{}", hex::encode(b)))
}

fn clear_clipboard(guard: &mut ClipboardGuard, clears: &mut u32) {
    if ss_platform::perf::clear_clipboard() {
        *clears += 1;
        if let Some(s) = ss_platform::perf::clipboard_sequence() {
            guard.cleared(s);
        }
    }
}

impl Session {
    /// Prepare the profile and start the browser.
    ///
    /// # Errors
    /// No browser, I/O.
    pub fn launch(o: &LaunchOptions) -> Result<Self> {
        let browser = match &o.browser {
            Some(p) => p.clone(),
            None => find().ok_or(Error::NoBrowser)?.path,
        };
        let (profile, ephemeral) = match (&o.profile, o.mode) {
            (Some(p), Mode::Secure) => (p.clone(), false),
            _ => (ephemeral_dir(o.mode), true),
        };
        prepare_profile(&profile, o.mode)?;
        let mut guard = ClipboardGuard::new(o.clipboard_idle, Instant::now());
        let mut clears = 0;
        if o.mode == Mode::Bank {
            clear_clipboard(&mut guard, &mut clears);
        }
        let child = Command::new(&browser)
            .args(args(
                &profile,
                o.mode,
                o.extension.as_deref(),
                &o.extra_args,
                &o.url,
            ))
            .spawn();
        let child = match child {
            Ok(c) => c,
            Err(e) => {
                if ephemeral {
                    let _ = std::fs::remove_dir_all(&profile);
                }
                return Err(e.into());
            }
        };
        Ok(Self {
            child,
            profile,
            ephemeral,
            mode: o.mode,
            guard,
            clears,
        })
    }

    /// Profile folder in use.
    pub fn profile(&self) -> &Path {
        &self.profile
    }

    /// Process id of the browser.
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Wait for the browser to exit, protecting the clipboard meanwhile
    /// (Bank Mode), then clean up.
    ///
    /// # Errors
    /// I/O while waiting.
    pub fn wait(mut self) -> Result<SessionReport> {
        let status = loop {
            if let Some(s) = self.child.try_wait()? {
                break s;
            }
            if self.mode == Mode::Bank {
                if let Some(seq) = ss_platform::perf::clipboard_sequence() {
                    if self.guard.tick(seq, Instant::now()) {
                        clear_clipboard(&mut self.guard, &mut self.clears);
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(250));
        };
        if self.mode == Mode::Bank {
            clear_clipboard(&mut self.guard, &mut self.clears);
        }
        let mut removed = false;
        if self.ephemeral {
            // Helper processes may hold files for a moment after exit.
            for _ in 0..20 {
                if std::fs::remove_dir_all(&self.profile).is_ok() || !self.profile.exists() {
                    removed = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }
        Ok(SessionReport {
            exit_code: status.code(),
            clipboard_clears: self.clears,
            profile_removed: removed,
            ephemeral: self.ephemeral,
        })
    }
}

/// Sites that should open in Bank Mode (`banks.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BankList {
    /// Host names (a host matches itself and its subdomains).
    pub hosts: Vec<String>,
}

impl BankList {
    /// Load; missing file = empty list.
    ///
    /// # Errors
    /// I/O other than not-found, JSON.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read(path) {
            Ok(b) => Ok(serde_json::from_slice(&b)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// Save.
    ///
    /// # Errors
    /// I/O.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(path, serde_json::to_vec_pretty(self)?)?;
        Ok(())
    }

    /// Add a site (URL or host). Returns the host added.
    ///
    /// # Errors
    /// [`Error::BadUrl`].
    pub fn add(&mut self, site: &str) -> Result<String> {
        let url = normalize_url(site)?;
        let host = host_of(&url).ok_or_else(|| Error::BadUrl(site.into()))?;
        let host = host.strip_prefix("www.").unwrap_or(&host).to_owned();
        if !self.hosts.contains(&host) {
            self.hosts.push(host.clone());
            self.hosts.sort();
        }
        Ok(host)
    }

    /// Remove a site. Returns whether it was listed.
    pub fn remove(&mut self, site: &str) -> bool {
        let host = normalize_url(site)
            .ok()
            .and_then(|u| host_of(&u))
            .map_or_else(
                || site.to_ascii_lowercase(),
                |h| h.strip_prefix("www.").unwrap_or(&h).to_owned(),
            );
        let before = self.hosts.len();
        self.hosts.retain(|h| *h != host);
        before != self.hosts.len()
    }

    /// The listed site a URL belongs to.
    pub fn matching(&self, url: &str) -> Option<&str> {
        let host = host_of(url)?;
        self.hosts
            .iter()
            .find(|h| host == **h || host.ends_with(&format!(".{h}")))
            .map(String::as_str)
    }
}

#[cfg(test)]
mod tests;
