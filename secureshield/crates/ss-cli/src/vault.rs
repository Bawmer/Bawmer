//! `ssctl vault …` — the password manager from the command line.
//!
//! Talks to the running vault agent of this user (the dashboard, or
//! `ssctl vault serve`) when there is one; otherwise opens the vault in this
//! process for the one command (asking for the master password).
//! Master passwords are read from the terminal without echo, or with
//! `--password-stdin` from the first line of standard input.

macro_rules! out {
    ($($t:tt)*) => {
        println!("{}", crate::safe(&format!($($t)*)))
    };
}

use crate::{fmt_ts, CmdResult};
use clap::{Args, Subcommand};
use data_encoding::BASE64;
use ss_platform::ipc::Endpoint;
use ss_platform::term;
use ss_vault::agent::{self, Agent, Config, Request, Response};
use ss_vault::Entry;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use zeroize::Zeroizing;

#[derive(Args)]
pub struct VaultArgs {
    /// Vault file (default: per-user application data, or `SS_VAULT`).
    #[arg(long, global = true, env = "SS_VAULT")]
    vault: Option<PathBuf>,
    /// Read the master password from the first line of stdin.
    #[arg(long, global = true)]
    password_stdin: bool,
    #[command(subcommand)]
    cmd: VaultCmd,
}

#[derive(Args, Default)]
pub struct EntryFields {
    /// Title.
    #[arg(long)]
    title: Option<String>,
    /// User name or e-mail.
    #[arg(long)]
    user: Option<String>,
    /// Website address (repeatable).
    #[arg(long)]
    url: Vec<String>,
    /// Prompt for the password (hidden input).
    #[arg(long, conflicts_with = "generate")]
    password: bool,
    /// Generate a strong password.
    #[arg(long)]
    generate: bool,
    /// TOTP secret (base32 or otpauth:// URI).
    #[arg(long)]
    totp: Option<String>,
    /// Notes.
    #[arg(long)]
    notes: Option<String>,
    /// Folder.
    #[arg(long)]
    folder: Option<String>,
}

#[derive(Subcommand)]
pub enum VaultCmd {
    /// Vault file, lock state and auto-lock.
    Status,
    /// Create a new vault.
    Init,
    /// Unlock the running agent (dashboard or `vault serve`).
    Unlock,
    /// Lock now.
    Lock,
    /// List entries (no secrets).
    List {
        /// Search term.
        query: Option<String>,
    },
    /// Show one entry.
    Show {
        /// Id or unique prefix.
        id: String,
        /// Print the password.
        #[arg(long)]
        reveal: bool,
    },
    /// Add a login (or a secure note with `--note`).
    Add {
        #[command(flatten)]
        f: EntryFields,
        /// Secure note instead of a login (`--notes` is the body).
        #[arg(long)]
        note: bool,
    },
    /// Change fields of an entry.
    Edit {
        /// Id or unique prefix.
        id: String,
        #[command(flatten)]
        f: EntryFields,
    },
    /// Delete an entry.
    Rm {
        /// Id or unique prefix.
        id: String,
    },
    /// Current one-time code of an entry.
    Totp {
        /// Id or unique prefix.
        id: String,
    },
    /// Generate a password or passphrase.
    Generate {
        /// Length.
        #[arg(long, default_value_t = 20)]
        length: usize,
        /// Letters and digits only.
        #[arg(long)]
        no_symbols: bool,
        /// Passphrase with this many words instead.
        #[arg(long, default_value_t = 0)]
        words: usize,
    },
    /// Estimate a password's strength (hidden input).
    Strength,
    /// Weak, reused, old and exposed passwords.
    Audit {
        /// Also check exposure online (k-anonymity: only 5 hex digits of each
        /// SHA-1 hash leave the machine).
        #[arg(long)]
        online: bool,
    },
    /// Import from a browser, Bitwarden, 1Password or CSV export.
    Import {
        /// Export file.
        file: PathBuf,
    },
    /// Export all entries as plaintext CSV or JSON.
    Export {
        /// Output file (created; must not exist).
        file: PathBuf,
        /// `csv` or `json`.
        #[arg(long, default_value = "csv")]
        format: String,
    },
    /// Change the master password.
    Passwd,
    /// Auto-lock after this many idle minutes (running agent).
    AutoLock {
        /// Minutes (1–1440).
        minutes: u64,
    },
    /// Run the vault agent in the foreground (without the dashboard).
    Serve,
}

/// Is Premium (or the trial) active? Asked from the service; the local
/// database as fallback; Free if neither answers.
pub(crate) fn premium(data_dir: &Path) -> bool {
    if let Ok(r) = crate::vpn::call(data_dir, &ss_ipc::Request::Status) {
        if let Some(st) = r.status {
            return st.license.tier != "free";
        }
    }
    ss_store::Store::open(data_dir.join("secureshield.db"))
        .and_then(|s| s.license())
        .is_ok_and(|l| {
            let now = u64::try_from(ss_store::now()).unwrap_or(0);
            l.evaluate(now).0 != ss_core::entitlement::Tier::Free
        })
}

struct Conn {
    remote: Option<Endpoint>,
    local: Option<Agent>,
    password_stdin: bool,
}

impl Conn {
    fn open(a: &VaultArgs, data_dir: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        let ep = Endpoint::vault_for_current_user()?;
        // A running agent answers status; use it unless a different file was asked for.
        if let Ok(r) = agent::call(&ep, &Request::Status) {
            let same = a.vault.as_ref().is_none_or(|v| {
                r.data["path"]
                    .as_str()
                    .is_some_and(|p| Path::new(p) == v.as_path())
            });
            if same {
                return Ok(Self {
                    remote: Some(ep),
                    local: None,
                    password_stdin: a.password_stdin,
                });
            }
        }
        let cfg = Config {
            path: a
                .vault
                .clone()
                .unwrap_or_else(ss_vault::vault::default_path),
            service: Some(Endpoint::user_for_data_dir(data_dir, "default")),
            ..Config::default()
        };
        let ag = Agent::new(cfg);
        ag.set_premium(premium(data_dir));
        Ok(Self {
            remote: None,
            local: Some(ag),
            password_stdin: a.password_stdin,
        })
    }

    fn send(&self, req: Request) -> Result<Response, Box<dyn std::error::Error>> {
        match (&self.remote, &self.local) {
            (Some(ep), _) => Ok(agent::call(ep, &req)?),
            (None, Some(ag)) => Ok(ag.handle(req)),
            _ => Err("no vault agent".into()),
        }
    }

    fn secret(&self, prompt: &str) -> Result<Zeroizing<String>, Box<dyn std::error::Error>> {
        Ok(if self.password_stdin {
            term::read_stdin_line()?
        } else {
            term::read_secret(prompt)?
        })
    }

    /// Unlock first if the vault exists and is locked (so the master
    /// password is asked before any other input).
    fn ensure_unlocked(&self) -> Result<(), Box<dyn std::error::Error>> {
        let st = self.send(Request::Status)?;
        if st.data["exists"].as_bool() == Some(true) && st.data["unlocked"].as_bool() == Some(false)
        {
            let master = self.secret("Master password: ")?;
            let u = self.send(Request::Unlock {
                master: (*master).clone(),
            })?;
            if !u.ok {
                return Err(u
                    .error
                    .clone()
                    .unwrap_or_else(|| "unlock failed".into())
                    .into());
            }
        }
        Ok(())
    }

    /// Send; when the vault is locked, ask for the master password, unlock and retry.
    fn unlocked(&self, req: Request) -> Result<Response, Box<dyn std::error::Error>> {
        let r = self.send(req.clone())?;
        if r.code.as_deref() != Some("locked") {
            return Ok(r);
        }
        let master = self.secret("Master password: ")?;
        let u = self.send(Request::Unlock {
            master: (*master).clone(),
        })?;
        if !u.ok {
            return Ok(u);
        }
        self.send(req)
    }
}

fn fail(r: &Response) -> ExitCode {
    eprintln!("{}", crate::safe(r.error.as_deref().unwrap_or("failed")));
    ExitCode::from(2)
}

fn s<'a>(v: &'a serde_json::Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

fn apply(e: &mut Entry, f: &EntryFields, conn: &Conn) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(t) = &f.title {
        e.title.clone_from(t);
    }
    if let Some(u) = &f.user {
        e.username.clone_from(u);
    }
    if !f.url.is_empty() {
        e.urls.clone_from(&f.url);
    }
    if let Some(t) = &f.totp {
        if !t.is_empty() {
            ss_vault::totp::Totp::parse(t)?;
        }
        e.totp.clone_from(t);
    }
    if let Some(n) = &f.notes {
        e.notes.clone_from(n);
    }
    if let Some(d) = &f.folder {
        e.folder.clone_from(d);
    }
    if f.generate {
        e.password = ss_vault::strength::generate(ss_vault::strength::GenOptions::default());
    } else if f.password {
        let p = conn.secret("Password for the entry: ")?;
        e.password.clone_from(&p);
    }
    Ok(())
}

#[allow(clippy::too_many_lines, clippy::many_single_char_names)]
pub fn vault(data_dir: &Path, a: VaultArgs) -> CmdResult {
    if matches!(a.cmd, VaultCmd::Serve) {
        return serve(&a, data_dir);
    }
    let c = Conn::open(&a, data_dir)?;
    match a.cmd {
        VaultCmd::Serve => unreachable!(),
        VaultCmd::Status => {
            let r = c.send(Request::Status)?;
            let d = &r.data;
            out!("vault       {}", s(d, "path"));
            out!("exists      {}", d["exists"]);
            out!(
                "agent       {}",
                if c.remote.is_some() {
                    "running"
                } else {
                    "not running (one-shot)"
                }
            );
            out!("unlocked    {}", d["unlocked"]);
            out!("entries     {}", d["entries"]);
            out!(
                "auto-lock   {} min",
                d["auto_lock_secs"].as_u64().unwrap_or(0) / 60
            );
            out!(
                "plan        {}",
                if d["premium"].as_bool() == Some(true) {
                    "Premium"
                } else {
                    "Free (read and export only)"
                }
            );
        }
        VaultCmd::Init => {
            let m1 = c.secret("New master password: ")?;
            if !c.password_stdin {
                let m2 = c.secret("Repeat: ")?;
                if *m1 != *m2 {
                    return Err("the passwords do not match".into());
                }
            }
            let r = c.send(Request::Create {
                master: (*m1).clone(),
            })?;
            if !r.ok {
                return Ok(fail(&r));
            }
            out!("Vault created at {}", s(&r.data, "path"));
            println!("Keep the master password safe: it cannot be recovered.");
        }
        VaultCmd::Unlock => {
            if c.remote.is_none() {
                return Err(
                    "no vault agent is running (open the dashboard or run `ssctl vault serve`)"
                        .into(),
                );
            }
            let m = c.secret("Master password: ")?;
            let r = c.send(Request::Unlock {
                master: (*m).clone(),
            })?;
            if !r.ok {
                return Ok(fail(&r));
            }
            println!("Unlocked.");
        }
        VaultCmd::Lock => {
            let _ = c.send(Request::Lock)?;
            println!("Locked.");
        }
        VaultCmd::List { query } => {
            let r = c.unlocked(Request::List {
                query: query.unwrap_or_default(),
            })?;
            if !r.ok {
                return Ok(fail(&r));
            }
            let items = r.data.as_array().cloned().unwrap_or_default();
            for i in &items {
                let kind = if s(i, "kind") == "note" {
                    "note "
                } else {
                    "login"
                };
                let url = i["urls"].get(0).and_then(|u| u.as_str()).unwrap_or("");
                out!(
                    "{}  {kind}  {:<28}  {:<28}  {url}{}",
                    &s(i, "id")[..8.min(s(i, "id").len())],
                    s(i, "title"),
                    s(i, "username"),
                    if i["has_totp"].as_bool() == Some(true) {
                        "  [2FA]"
                    } else {
                        ""
                    }
                );
            }
            println!("{} entries", items.len());
        }
        VaultCmd::Show { id, reveal } => {
            let r = c.unlocked(Request::Get { id })?;
            if !r.ok {
                return Ok(fail(&r));
            }
            let e = &r.data;
            out!("id          {}", s(e, "id"));
            out!("title       {}", s(e, "title"));
            if s(e, "kind") == "login" {
                out!("user        {}", s(e, "username"));
                out!(
                    "password    {}",
                    if reveal {
                        s(e, "password").to_owned()
                    } else {
                        "•••••••• (--reveal)".into()
                    }
                );
                for u in e["urls"].as_array().into_iter().flatten() {
                    out!("url         {}", u.as_str().unwrap_or(""));
                }
                if !s(e, "totp").is_empty() {
                    if let Ok(t) = ss_vault::totp::Totp::parse(s(e, "totp")) {
                        let (code, left) = t.now();
                        out!("totp        {code} ({left} s)");
                    }
                }
            }
            if !s(e, "folder").is_empty() {
                out!("folder      {}", s(e, "folder"));
            }
            if !s(e, "notes").is_empty() {
                out!("notes       {}", s(e, "notes"));
            }
            if let Some(t) = e["updated"].as_i64().filter(|t| *t > 0) {
                out!("changed     {}", fmt_ts(t));
            }
        }
        VaultCmd::Add { f, note } => {
            let title = f.title.clone().ok_or("--title is required")?;
            c.ensure_unlocked()?;
            let mut e = if note {
                Entry::note(&title, "")
            } else {
                Entry::login(&title, "", "", "")
            };
            apply(&mut e, &f, &c)?;
            let generated = f.generate.then(|| e.password.clone());
            let r = c.unlocked(Request::Add { entry: e })?;
            if !r.ok {
                return Ok(fail(&r));
            }
            out!("Added {}", s(&r.data, "id"));
            if let Some(p) = generated {
                out!("Generated password: {p}");
            }
        }
        VaultCmd::Edit { id, f } => {
            let r = c.unlocked(Request::Get { id })?;
            if !r.ok {
                return Ok(fail(&r));
            }
            let mut e: Entry = serde_json::from_value(r.data.clone())?;
            apply(&mut e, &f, &c)?;
            let r = c.send(Request::Update { entry: e })?;
            if !r.ok {
                return Ok(fail(&r));
            }
            println!("Saved.");
        }
        VaultCmd::Rm { id } => {
            let r = c.unlocked(Request::Delete { id })?;
            if !r.ok {
                return Ok(fail(&r));
            }
            println!("Deleted.");
        }
        VaultCmd::Totp { id } => {
            let r = c.unlocked(Request::Totp { id })?;
            if !r.ok {
                return Ok(fail(&r));
            }
            out!("{}  ({} s left)", s(&r.data, "code"), r.data["remaining"]);
        }
        VaultCmd::Generate {
            length,
            no_symbols,
            words,
        } => {
            let r = c.send(Request::Generate {
                length,
                no_symbols,
                words,
            })?;
            out!("{}", s(&r.data, "password"));
        }
        VaultCmd::Strength => {
            let p = c.secret("Password: ")?;
            let r = c.send(Request::Strength {
                password: (*p).clone(),
            })?;
            let d = &r.data;
            out!("score       {}/4", d["score"]);
            out!("crack time  {} (offline, slow hash)", s(d, "crack_time"));
            if let Some(w) = d["warning"].as_str() {
                out!("warning     {w}");
            }
            for sug in d["suggestions"].as_array().into_iter().flatten() {
                out!("tip         {}", sug.as_str().unwrap_or(""));
            }
        }
        VaultCmd::Audit { online } => {
            let r = c.unlocked(Request::Audit { online })?;
            if !r.ok {
                return Ok(fail(&r));
            }
            let d = &r.data;
            out!(
                "health score  {}/100  ({} logins checked)",
                d["score"],
                d["checked"]
            );
            let list = |name: &str, k: &str| {
                let v = d[k].as_array().cloned().unwrap_or_default();
                println!("{name}: {}", v.len());
                for i in v {
                    out!(
                        "  {}  {}  {}",
                        &s(&i, "id")[..8.min(s(&i, "id").len())],
                        s(&i, "title"),
                        s(&i, "detail")
                    );
                }
            };
            list("weak", "weak");
            list("exposed in breaches", "exposed");
            list("older than a year", "old");
            list("saved for http://", "insecure_url");
            let groups = d["reused"].as_array().cloned().unwrap_or_default();
            println!("reused: {} groups", groups.len());
            for g in groups {
                let names: Vec<String> = g
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|i| s(i, "title").to_owned())
                    .collect();
                out!("  {}", names.join(", "));
            }
            if let Some(e) = d["exposure_error"].as_str() {
                out!("exposure check failed: {e}");
            } else if !online {
                println!(
                    "(exposure: SecureShield's local list only; add --online for the full check)"
                );
            }
        }
        VaultCmd::Import { file } => {
            let data = Zeroizing::new(std::fs::read(&file)?);
            let r = c.unlocked(Request::Import {
                data_b64: BASE64.encode(&data),
            })?;
            if !r.ok {
                return Ok(fail(&r));
            }
            let d = &r.data;
            out!(
                "{}: {} added, {} duplicates skipped, {} empty rows",
                s(d, "format"),
                d["added"],
                d["duplicates"],
                d["skipped"]
            );
            out!(
                "Delete the export file now: it holds your passwords in plain text ({}).",
                file.display()
            );
        }
        VaultCmd::Export { file, format } => {
            let r = c.unlocked(Request::Export { format })?;
            if !r.ok {
                return Ok(fail(&r));
            }
            let bytes = Zeroizing::new(BASE64.decode(s(&r.data, "data_b64").as_bytes())?);
            write_new_private(&file, &bytes)?;
            out!(
                "Exported to {} — this file is NOT encrypted; delete it when done.",
                file.display()
            );
        }
        VaultCmd::Passwd => {
            let old = c.secret("Current master password: ")?;
            let new = c.secret("New master password: ")?;
            if !c.password_stdin && *c.secret("Repeat: ")? != *new {
                return Err("the passwords do not match".into());
            }
            let _ = c.send(Request::Unlock {
                master: (*old).clone(),
            })?;
            let r = c.send(Request::ChangeMaster {
                old: (*old).clone(),
                new: (*new).clone(),
            })?;
            if !r.ok {
                return Ok(fail(&r));
            }
            println!("Master password changed.");
        }
        VaultCmd::AutoLock { minutes } => {
            if c.remote.is_none() {
                return Err("no vault agent is running".into());
            }
            let r = c.send(Request::SetAutoLock {
                secs: minutes.clamp(1, 1440) * 60,
            })?;
            if !r.ok {
                return Ok(fail(&r));
            }
            println!("Auto-lock after {} min.", minutes.clamp(1, 1440));
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn write_new_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(path)?;
    f.write_all(data)?;
    f.sync_all()
}

fn serve(a: &VaultArgs, data_dir: &Path) -> CmdResult {
    let cfg = Config {
        path: a
            .vault
            .clone()
            .unwrap_or_else(ss_vault::vault::default_path),
        service: Some(Endpoint::user_for_data_dir(data_dir, "default")),
        ..Config::default()
    };
    let ag = Agent::new(cfg);
    ag.set_premium(premium(data_dir));
    let ep = Endpoint::vault_for_current_user()?;
    ag.serve(&ep)?;
    out!(
        "Vault agent listening on {} (Ctrl+C to stop).",
        ep.0.display()
    );
    let (tx, rx) = std::sync::mpsc::channel();
    ctrlc::set_handler(move || {
        let _ = tx.send(());
    })?;
    let dd = data_dir.to_owned();
    loop {
        if rx.recv_timeout(std::time::Duration::from_secs(60)).is_ok() {
            ag.lock();
            break;
        }
        ag.set_premium(premium(&dd));
    }
    println!("Vault locked; agent stopped.");
    Ok(ExitCode::SUCCESS)
}

/// Vault health from a running, unlocked agent, without asking for the
/// master password: `(score, weak, reused, exposed)`.
pub(crate) fn health_if_unlocked() -> Option<(u8, usize, usize, usize)> {
    let ep = Endpoint::vault_for_current_user().ok()?;
    let r = agent::call(&ep, &Request::Audit { online: false }).ok()?;
    if !r.ok {
        return None;
    }
    let d = &r.data;
    let n = |k: &str| d[k].as_array().map_or(0, Vec::len);
    Some((
        u8::try_from(d["score"].as_u64()?).ok()?,
        n("weak"),
        n("reused"),
        n("exposed"),
    ))
}
