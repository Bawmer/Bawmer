//! `ssctl clean …` — junk cleaner, startup manager, large and duplicate
//! files, shredder, browser data, Boost, resource monitor, Do-Not-Disturb.
//! `ssctl browser …` — Secure Browser and Bank Mode.
//!
//! Everything here runs as the calling user. Commands that delete show what
//! they would do unless `--apply` (or `--yes` for the shredder) is given.

macro_rules! out {
    ($($t:tt)*) => {
        println!("{}", crate::safe(&format!($($t)*)))
    };
}

use crate::CmdResult;
use clap::{Subcommand, ValueEnum};
use ss_clean::browser::{self, Browser, Item as BrowserItem};
use ss_clean::junk::{self, Category, Roots};
use ss_clean::system::{DndMode, ResourceMonitor, SortBy};
use ss_clean::{files, human, shred, startup};
use ss_safebrowse::{BankList, LaunchOptions, Mode, Session};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Subcommand)]
pub enum CleanCmd {
    /// System cleaning (run by the service): Windows temp folder, update
    /// downloads, system crash dumps, old system logs.
    System {
        /// Clean now (default: only show what would be freed).
        #[arg(long)]
        apply: bool,
        /// Categories to clean (default: all).
        #[arg(long = "category", value_name = "KEY")]
        categories: Vec<String>,
        /// Automatic cleaning every N days (0: off).
        #[arg(long, value_name = "DAYS")]
        auto_days: Option<u32>,
    },
    /// Temp files, browser caches, thumbnails, crash dumps, Recycle Bin.
    Junk {
        /// Delete (default: only show what would be freed).
        #[arg(long)]
        apply: bool,
        /// Categories to clean (default: the preselected ones).
        #[arg(long = "category", value_name = "KEY")]
        categories: Vec<String>,
    },
    /// Startup programs with their estimated impact.
    #[command(subcommand)]
    Startup(StartupCmd),
    /// The largest files.
    Large {
        /// Folders to search (default: your home folder).
        #[arg(long = "path")]
        paths: Vec<PathBuf>,
        /// Minimum size in MB.
        #[arg(long, default_value_t = 100)]
        min_mb: u64,
        /// How many to list.
        #[arg(long, default_value_t = 20)]
        top: usize,
    },
    /// Identical files (Premium).
    Dupes {
        /// Folders to search (default: your home folder).
        #[arg(long = "path")]
        paths: Vec<PathBuf>,
        /// Minimum size in KB.
        #[arg(long, default_value_t = 1024)]
        min_kb: u64,
        /// Delete the extra copies.
        #[arg(long)]
        apply: bool,
        /// Which copy to keep.
        #[arg(long, value_enum, default_value_t = Keep::Oldest)]
        keep: Keep,
    },
    /// Overwrite files or folders with random data, then delete them.
    Shred {
        /// Files or folders.
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        /// Overwrite passes (1–7).
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=7))]
        passes: u32,
        /// Really shred (cannot be undone).
        #[arg(long)]
        yes: bool,
    },
    /// Cookies, history, sessions and cache of closed browsers (Premium).
    Browser {
        /// Browsers (default: all found).
        #[arg(long = "browser", value_name = "KEY")]
        browsers: Vec<String>,
        /// What to clear: cache, cookies, history, sessions (default: all).
        #[arg(long = "item", value_name = "KEY")]
        items: Vec<String>,
        /// Clear (default: only list profiles).
        #[arg(long)]
        apply: bool,
    },
    /// Free memory of your apps and list startup items worth disabling (Premium).
    Boost,
    /// Resource monitor.
    Top {
        /// Sort by.
        #[arg(long, value_enum, default_value_t = SortArg::Cpu)]
        sort: SortArg,
        /// Processes to show.
        #[arg(short, long, default_value_t = 10)]
        n: usize,
        /// Refresh every 2 s until Ctrl+C.
        #[arg(long)]
        watch: bool,
    },
    /// Do-Not-Disturb / game mode: off, auto (full-screen apps), on (Premium).
    Dnd {
        /// New mode; without it, show the current one.
        mode: Option<DndArg>,
    },
}

#[derive(Subcommand)]
pub enum StartupCmd {
    /// List startup items.
    List,
    /// Stop an item from starting at sign-in.
    Disable {
        /// Item id or name (from `list`).
        id: String,
    },
    /// Let an item start again.
    Enable {
        /// Item id or name.
        id: String,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Keep {
    Oldest,
    Newest,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum SortArg {
    Cpu,
    Memory,
    Disk,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum DndArg {
    Off,
    Auto,
    On,
}

#[derive(Subcommand)]
pub enum BrowserCmd {
    /// Open a hardened, isolated browser window.
    Secure {
        /// Address to open (default: a blank start page).
        url: Option<String>,
        /// Use a throw-away profile (nothing is kept).
        #[arg(long)]
        ephemeral: bool,
    },
    /// Open a site in Bank Mode (Premium).
    Bank {
        /// Address, or a site from the Bank Mode list.
        url: String,
    },
    /// Sites that always open in Bank Mode.
    #[command(subcommand)]
    Banks(BanksCmd),
    /// Which browser and extension Secure Browser uses.
    Info,
}

#[derive(Subcommand)]
pub enum BanksCmd {
    /// List sites.
    List,
    /// Add a site.
    Add {
        /// Address or host name.
        site: String,
    },
    /// Remove a site.
    Remove {
        /// Address or host name.
        site: String,
    },
}

fn require_premium(data_dir: &Path, what: &str) -> Result<(), Box<dyn std::error::Error>> {
    if crate::vault::premium(data_dir) {
        Ok(())
    } else {
        Err(format!("{what} is part of Premium (ssctl features premium)").into())
    }
}

fn default_paths(p: Vec<PathBuf>) -> Vec<PathBuf> {
    if p.is_empty() {
        ss_clean::home().into_iter().collect()
    } else {
        p
    }
}

pub fn clean(data_dir: &Path, cmd: CleanCmd) -> CmdResult {
    match cmd {
        CleanCmd::Junk { apply, categories } => junk_cmd(apply, &categories),
        CleanCmd::System {
            apply,
            categories,
            auto_days,
        } => system_cmd(data_dir, apply, categories, auto_days),
        CleanCmd::Startup(c) => startup_cmd(c),
        CleanCmd::Large { paths, min_mb, top } => Ok(large_cmd(paths, min_mb, top)),
        CleanCmd::Dupes {
            paths,
            min_kb,
            apply,
            keep,
        } => {
            require_premium(data_dir, "The duplicate finder")?;
            dupes_cmd(&default_paths(paths), min_kb * 1024, apply, keep)
        }
        CleanCmd::Shred { paths, passes, yes } => {
            if !yes {
                out!("Would shred (cannot be undone; add --yes):");
                for p in &paths {
                    out!("  {}", p.display());
                }
                return Ok(ExitCode::SUCCESS);
            }
            let r = shred::shred(&paths, passes);
            out!("shredded {} file(s), {}", r.files, human(r.bytes));
            for (p, e) in &r.failed {
                out!("  failed {}: {e}", p.display());
            }
            out!("Note: on SSDs and cloud-synced folders copies may survive elsewhere on the device.");
            Ok(if r.failed.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            })
        }
        CleanCmd::Browser {
            browsers,
            items,
            apply,
        } => {
            require_premium(data_dir, "The browser data shredder")?;
            browser_cmd(&browsers, &items, apply)
        }
        CleanCmd::Boost => {
            require_premium(data_dir, "Boost")?;
            let r = ss_clean::system::boost();
            match r.trimmed {
                Some(n) => out!(
                    "Freed {} of memory from {n} app(s) (it returns as the apps need it).",
                    human(r.freed_bytes)
                ),
                None => out!("Memory trimming is not available on this system."),
            }
            if r.suggestions.is_empty() {
                out!("No high-impact startup items.");
            } else {
                out!("Startup items worth disabling (ssctl clean startup disable ID):");
                for i in &r.suggestions {
                    out!("  {:<7} {:<32} {}", i.impact.key(), i.id, i.name);
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        CleanCmd::Top { sort, n, watch } => top_cmd(sort, n, watch),
        CleanCmd::Dnd { mode } => {
            let path = DndMode::path();
            if let Some(m) = mode {
                require_premium(data_dir, "Do-Not-Disturb")?;
                let m = match m {
                    DndArg::Off => DndMode::Off,
                    DndArg::Auto => DndMode::Auto,
                    DndArg::On => DndMode::On,
                };
                m.save(&path)?;
            }
            let m = DndMode::load(&path);
            out!(
                "do-not-disturb {}{}",
                m.key(),
                if m.silenced() {
                    " (notifications silenced now)"
                } else {
                    ""
                }
            );
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn junk_cmd(apply: bool, keys: &[String]) -> CmdResult {
    let selected: Vec<Category> = if keys.is_empty() {
        Category::ALL
            .into_iter()
            .filter(|c| c.default_selected())
            .collect()
    } else {
        keys.iter()
            .map(|k| {
                Category::from_key(k).ok_or_else(|| {
                    let all: Vec<_> = Category::ALL.iter().map(|c| c.key()).collect();
                    format!("unknown category {k} (one of {})", all.join(", "))
                })
            })
            .collect::<Result<_, _>>()?
    };
    let roots = Roots::detect();
    let scan = junk::scan(&roots);
    let mut total = 0;
    for c in &scan {
        let on = Category::from_key(&c.category).is_some_and(|k| selected.contains(&k));
        if on {
            total += c.bytes;
        }
        out!(
            "{} {:<15} {:>10}  {} file(s)",
            if on { "[x]" } else { "[ ]" },
            c.category,
            human(c.bytes),
            c.files
        );
    }
    if !apply {
        out!("{} can be freed (add --apply to clean)", human(total));
        return Ok(ExitCode::SUCCESS);
    }
    let r = junk::clean(&roots, &selected);
    out!(
        "freed {} ({} file(s)); {} in use or protected, skipped",
        human(r.freed),
        r.deleted,
        r.failed
    );
    Ok(ExitCode::SUCCESS)
}

fn startup_cmd(c: StartupCmd) -> CmdResult {
    match c {
        StartupCmd::List => {
            let v = startup::list();
            for i in &v {
                out!(
                    "{:<8} {:<7} {:<32} {}",
                    if i.enabled { "on" } else { "off" },
                    i.impact.key(),
                    i.id,
                    i.command
                );
            }
            out!(
                "{} item(s); impact is estimated from the program size",
                v.len()
            );
            Ok(ExitCode::SUCCESS)
        }
        StartupCmd::Disable { id } => toggle(&id, false),
        StartupCmd::Enable { id } => toggle(&id, true),
    }
}

fn toggle(id: &str, on: bool) -> CmdResult {
    match startup::set_enabled(id, on) {
        Ok(i) => {
            out!("{} {}", if on { "enabled" } else { "disabled" }, i.name);
            Ok(ExitCode::SUCCESS)
        }
        Err(ss_clean::Error::Io(e)) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            Err("this item is for all users; run ssctl as administrator to change it".into())
        }
        Err(e) => Err(e.into()),
    }
}

fn dupes_cmd(paths: &[PathBuf], min: u64, apply: bool, keep: Keep) -> CmdResult {
    let groups = files::duplicates(paths, min);
    let mut wasted = 0;
    let mut freed = 0;
    for g in &groups {
        wasted += g.wasted();
        out!(
            "{} x{}  ({} each)",
            &g.hash[..12],
            g.files.len(),
            human(g.bytes)
        );
        let keep_path = match keep {
            Keep::Oldest => g.files.first(),
            Keep::Newest => g.files.last(),
        }
        .map(|f| f.path.clone())
        .unwrap_or_default();
        for f in &g.files {
            out!(
                "  {} {}",
                if f.path == keep_path { "keep" } else { "    " },
                f.path.display()
            );
        }
        if apply {
            freed += files::remove_copies(g, &keep_path)?;
        }
    }
    if apply {
        out!("freed {}", human(freed));
    } else {
        out!(
            "{} group(s), {} reclaimable (add --apply)",
            groups.len(),
            human(wasted)
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn browser_cmd(browsers: &[String], items: &[String], apply: bool) -> CmdResult {
    let which: Vec<Browser> = browsers
        .iter()
        .map(|k| Browser::from_key(k).ok_or_else(|| format!("unknown browser {k}")))
        .collect::<Result<_, _>>()?;
    let items: Vec<BrowserItem> = if items.is_empty() {
        BrowserItem::ALL.to_vec()
    } else {
        items
            .iter()
            .map(|k| {
                BrowserItem::from_key(k)
                    .ok_or_else(|| format!("unknown item {k} (cache, cookies, history, sessions)"))
            })
            .collect::<Result<_, _>>()?
    };
    let profiles: Vec<_> = browser::profiles()
        .into_iter()
        .filter(|p| which.is_empty() || which.contains(&p.browser))
        .collect();
    for p in &profiles {
        out!("{:<9} {:<24} {}", p.browser.name(), p.name, p.dir.display());
    }
    if profiles.is_empty() {
        out!("No browser profiles found.");
        return Ok(ExitCode::SUCCESS);
    }
    if !apply {
        let keys: Vec<_> = items.iter().map(|i| i.key()).collect();
        out!(
            "Would clear {} (add --apply). Passwords, bookmarks and autofill are never touched.",
            keys.join(", ")
        );
        return Ok(ExitCode::SUCCESS);
    }
    let r = browser::clear(&profiles, &items)?;
    out!(
        "removed {} file(s), {}; {} history entries",
        r.files,
        human(r.bytes),
        r.history_rows
    );
    Ok(ExitCode::SUCCESS)
}

fn top_cmd(sort: SortArg, n: usize, watch: bool) -> CmdResult {
    let by = match sort {
        SortArg::Cpu => SortBy::Cpu,
        SortArg::Memory => SortBy::Memory,
        SortArg::Disk => SortBy::Disk,
    };
    let mut m = ResourceMonitor::new();
    std::thread::sleep(std::time::Duration::from_millis(500));
    loop {
        let s = m.sample(n, by);
        out!(
            "CPU {:>5.1}%   memory {} / {}   network ↓{}/s ↑{}/s",
            s.cpu,
            human(s.mem_used),
            human(s.mem_total),
            human(s.net_rx),
            human(s.net_tx)
        );
        out!(
            "{:>7}  {:>6}  {:>10}  {:>10}  name",
            "pid",
            "cpu%",
            "memory",
            "disk/s"
        );
        for p in &s.top {
            out!(
                "{:>7}  {:>6.1}  {:>10}  {:>10}  {}",
                p.pid,
                p.cpu,
                human(p.memory),
                human(p.disk),
                p.name
            );
        }
        if !watch {
            return Ok(ExitCode::SUCCESS);
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
        out!("");
    }
}

fn banks_path() -> PathBuf {
    ss_clean::user_dir().join("banks.json")
}

/// Ask the running service's web shield about a URL. `Err` = blocked.
fn web_check(data_dir: &Path, url: &str) -> Result<(), String> {
    let Ok(r) = crate::vpn::call(data_dir, &ss_ipc::Request::WebCheck { url: url.into() }) else {
        out!("(service not running: address not checked)");
        return Ok(());
    };
    match r.web {
        Some(v) if v.action == "block" => Err(format!("{} is blocked: {}", v.host, v.reason)),
        Some(v) if v.action == "warn" => {
            out!("Warning: {} — {}", v.host, v.reason);
            Ok(())
        }
        _ => Ok(()),
    }
}

fn run_session(o: &LaunchOptions) -> CmdResult {
    let s = Session::launch(o)?;
    out!(
        "{} started (pid {}){}",
        if o.mode == Mode::Bank {
            "Bank Mode"
        } else {
            "Secure Browser"
        },
        s.pid(),
        if o.extension.is_none() {
            "; SecureShield extension not found, tracker blocking off"
        } else {
            ""
        }
    );
    let r = s.wait()?;
    if r.ephemeral {
        out!(
            "session ended; profile {}",
            if r.profile_removed {
                "deleted"
            } else {
                "could not be deleted"
            }
        );
    }
    if o.mode == Mode::Bank {
        out!("clipboard cleared {} time(s)", r.clipboard_clears);
    }
    Ok(ExitCode::SUCCESS)
}

pub fn browser(data_dir: &Path, cmd: BrowserCmd) -> CmdResult {
    match cmd {
        BrowserCmd::Secure { url, ephemeral } => {
            let url =
                ss_safebrowse::normalize_url(url.as_deref().unwrap_or("https://duckduckgo.com"))?;
            web_check(data_dir, &url).map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
            let banks = BankList::load(&banks_path()).unwrap_or_default();
            let bank = banks.matching(&url).map(str::to_owned);
            let mut o = LaunchOptions::new(Mode::Secure, url);
            if let Some(site) = bank {
                if crate::vault::premium(data_dir) {
                    out!("{site} is on your Bank Mode list: opening in Bank Mode.");
                    o.mode = Mode::Bank;
                } else {
                    out!("{site} is on your Bank Mode list; Bank Mode is part of Premium.");
                }
            }
            if !ephemeral && o.mode == Mode::Secure {
                o.profile = Some(ss_clean::user_dir().join("SecureBrowser"));
            }
            o.extension = ss_safebrowse::extension_dir();
            run_session(&o)
        }
        BrowserCmd::Bank { url } => {
            require_premium(data_dir, "Bank Mode")?;
            let url = ss_safebrowse::normalize_url(&url)?;
            web_check(data_dir, &url).map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
            let mut o = LaunchOptions::new(Mode::Bank, url);
            o.extension = ss_safebrowse::extension_dir();
            run_session(&o)
        }
        BrowserCmd::Banks(c) => {
            let path = banks_path();
            let mut b = BankList::load(&path)?;
            match c {
                BanksCmd::List => {}
                BanksCmd::Add { site } => {
                    let h = b.add(&site)?;
                    b.save(&path)?;
                    out!("added {h}");
                }
                BanksCmd::Remove { site } => {
                    if !b.remove(&site) {
                        return Err(format!("{site} is not on the list").into());
                    }
                    b.save(&path)?;
                    out!("removed {site}");
                }
            }
            for h in &b.hosts {
                out!("  {h}");
            }
            out!("{} site(s) open in Bank Mode", b.hosts.len());
            Ok(ExitCode::SUCCESS)
        }
        BrowserCmd::Info => {
            match ss_safebrowse::find() {
                Some(b) => out!("browser    {} ({})", b.name, b.path.display()),
                None => out!("browser    none found (install Edge, Chrome, Brave or Chromium, or set SS_BROWSER)"),
            }
            match ss_safebrowse::extension_dir() {
                Some(e) => out!("extension  {}", e.display()),
                None => {
                    out!(
                        "extension  not found (tracker blocking needs the SecureShield extension)"
                    );
                }
            }
            out!(
                "profile    {}",
                ss_clean::user_dir().join("SecureBrowser").display()
            );
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn service_call(data_dir: &Path, req: &ss_ipc::Request) -> Result<ss_ipc::Response, String> {
    let r = match ss_ipc::call(&crate::endpoint(data_dir), req) {
        Err(_) if req.allowed_for_user() => ss_ipc::call(
            &ss_platform::ipc::Endpoint::user_for_data_dir(data_dir, "default"),
            req,
        ),
        other => other,
    }
    .map_err(|e| format!("cannot reach the SecureShield service ({e}). Is it running?"))?;
    if r.ok {
        Ok(r)
    } else {
        Err(r.message.unwrap_or_else(|| "the service refused".into()))
    }
}

fn system_cmd(
    data_dir: &Path,
    apply: bool,
    categories: Vec<String>,
    auto_days: Option<u32>,
) -> CmdResult {
    use ss_ipc::Request;
    if let Some(days) = auto_days {
        service_call(data_dir, &Request::SystemCleanAuto { days })?;
        if days == 0 {
            out!("Automatic system cleaning: off");
        } else {
            out!("Automatic system cleaning: every {days} day(s)");
        }
        if !apply {
            return Ok(ExitCode::SUCCESS);
        }
    }
    // The service marks itself busy before it answers a clean request, so
    // "not busy" afterwards means the clean has finished.
    let wait_idle = || -> Result<ss_ipc::SystemCleanInfo, String> {
        let start = std::time::Instant::now();
        loop {
            let i = service_call(data_dir, &Request::SystemCleanStatus)?
                .system_clean
                .unwrap_or_default();
            let done = !i.busy && i.scanned_at.is_some();
            if done {
                return Ok(i);
            }
            if start.elapsed() > std::time::Duration::from_secs(600) {
                return Err("system cleaning did not finish in 10 minutes".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
    };
    let before = wait_idle()?;
    if apply {
        service_call(data_dir, &Request::SystemClean { categories })?;
        let after = wait_idle()?;
        out!(
            "Freed {} ({} files).",
            human(after.last_freed),
            after.last_deleted
        );
        return Ok(ExitCode::SUCCESS);
    }
    let mut total = 0;
    for c in &before.categories {
        out!(
            "{:<24} {:>10}  {} files",
            c.category,
            human(c.bytes),
            c.files
        );
        total += c.bytes;
    }
    out!("Total: {}. Run with --apply to clean.", human(total));
    if let Some(t) = before.last_run {
        out!("Last cleaned: {}", crate::fmt_ts(t));
    }
    out!(
        "Automatic cleaning: {}",
        if before.auto_days == 0 {
            "off".to_owned()
        } else {
            format!("every {} day(s)", before.auto_days)
        }
    );
    Ok(ExitCode::SUCCESS)
}

fn large_cmd(paths: Vec<PathBuf>, min_mb: u64, top: usize) -> ExitCode {
    let v = files::large(&default_paths(paths), min_mb * 1_048_576, top);
    for f in &v {
        out!(
            "{:>10}  {}  {}",
            human(f.bytes),
            crate::fmt_ts(f.modified),
            f.path.display()
        );
    }
    out!("{} file(s)", v.len());
    ExitCode::SUCCESS
}
