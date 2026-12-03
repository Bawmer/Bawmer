//! Startup programs.
//!
//! * Windows: the `Run` keys (current user, machine, 32-bit machine) and the
//!   Startup folders. Enabling/disabling writes the same
//!   `Explorer\StartupApproved` values Task Manager writes (first byte even =
//!   enabled, odd = disabled), so both tools agree and nothing is deleted.
//!   Machine-wide items need administrator rights to change.
//! * Linux: XDG autostart `.desktop` files. Disabling writes an override in
//!   `~/.config/autostart` with `Hidden=true`.
//!
//! Impact is an **estimate** from the size of the program file (Windows
//! measures real start-up cost only while booting).

use serde::Serialize;
use std::path::{Path, PathBuf};

/// Where an item is registered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Location {
    /// `HKCU\…\Run`.
    RunUser,
    /// `HKLM\…\Run`.
    RunMachine,
    /// `HKLM\…\WOW6432Node\…\Run`.
    RunMachine32,
    /// The user's Startup folder.
    FolderUser,
    /// The common Startup folder.
    FolderCommon,
    /// `~/.config/autostart`.
    AutostartUser,
    /// `/etc/xdg/autostart`.
    AutostartSystem,
}

impl Location {
    /// Changing it needs administrator rights.
    pub fn needs_admin(self) -> bool {
        matches!(
            self,
            Location::RunMachine | Location::RunMachine32 | Location::FolderCommon
        )
    }
}

/// Estimated start-up impact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Impact {
    /// Program file not found.
    Unknown,
    /// Under 5 MB.
    Low,
    /// 5–40 MB.
    Medium,
    /// Over 40 MB.
    High,
}

impl Impact {
    /// From the program file size.
    pub fn from_size(bytes: Option<u64>) -> Self {
        match bytes {
            None => Impact::Unknown,
            Some(b) if b > 40 * 1_048_576 => Impact::High,
            Some(b) if b > 5 * 1_048_576 => Impact::Medium,
            Some(_) => Impact::Low,
        }
    }

    /// Stable key.
    pub fn key(self) -> &'static str {
        match self {
            Impact::Unknown => "unknown",
            Impact::Low => "low",
            Impact::Medium => "medium",
            Impact::High => "high",
        }
    }
}

/// One startup item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Item {
    /// Stable id: `<location>:<name>`.
    pub id: String,
    /// Display name (value name, file name or `Name=`).
    pub name: String,
    /// Command line or file.
    pub command: String,
    /// The program, if it could be resolved.
    pub program: Option<PathBuf>,
    /// Registration.
    pub location: Location,
    /// Starts at sign-in.
    pub enabled: bool,
    /// Estimate.
    pub impact: Impact,
}

/// The program path in a command line: quoted path, or up to `.exe`, or up
/// to the first space. Environment variables like `%ProgramFiles%` are expanded.
pub fn program_of(command: &str) -> Option<PathBuf> {
    let c = command.trim();
    let raw = if let Some(rest) = c.strip_prefix('"') {
        rest.split('"').next()?.to_owned()
    } else if let Some(i) = c.to_lowercase().find(".exe") {
        c[..i + 4].to_owned()
    } else {
        c.split_whitespace().next()?.to_owned()
    };
    if raw.is_empty() {
        return None;
    }
    Some(PathBuf::from(expand_env(&raw)))
}

/// Expand `%VAR%` references (Windows style).
pub fn expand_env(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        if let Some(j) = after.find('%') {
            let name = &after[..j];
            match std::env::var(name) {
                Ok(v) if !name.is_empty() => out.push_str(&v),
                _ => {
                    out.push('%');
                    out.push_str(name);
                    out.push('%');
                }
            }
            rest = &after[j + 1..];
        } else {
            out.push('%');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn impact_of(program: Option<&Path>) -> Impact {
    Impact::from_size(
        program
            .and_then(|p| std::fs::metadata(p).ok())
            .map(|m| m.len()),
    )
}

/// Location key used in ids.
fn loc_key(l: Location) -> &'static str {
    match l {
        Location::RunUser => "run_user",
        Location::RunMachine => "run_machine",
        Location::RunMachine32 => "run_machine32",
        Location::FolderUser => "folder_user",
        Location::FolderCommon => "folder_common",
        Location::AutostartUser => "autostart_user",
        Location::AutostartSystem => "autostart_system",
    }
}

/// Is a `StartupApproved` value "enabled"? Missing = enabled.
pub fn approved_enabled(value: Option<&[u8]>) -> bool {
    value.and_then(|v| v.first()).is_none_or(|b| b % 2 == 0)
}

/// The 12-byte `StartupApproved` value for a state.
pub fn approved_value(enabled: bool, filetime: u64) -> Vec<u8> {
    let mut v = vec![if enabled { 2 } else { 3 }, 0, 0, 0];
    v.extend_from_slice(&if enabled { 0 } else { filetime }.to_le_bytes());
    v
}

/// List startup items.
pub fn list() -> Vec<Item> {
    let mut v = sys::list();
    v.sort_by(|a, b| {
        (
            !a.enabled,
            std::cmp::Reverse(a.impact),
            a.name.to_lowercase(),
        )
            .cmp(&(
                !b.enabled,
                std::cmp::Reverse(b.impact),
                b.name.to_lowercase(),
            ))
    });
    v
}

/// Enable or disable an item by id.
///
/// # Errors
/// Unknown id, access denied (machine items without admin rights), I/O.
pub fn set_enabled(id: &str, enabled: bool) -> crate::Result<Item> {
    let item = sys::list()
        .into_iter()
        .find(|i| i.id == id || i.id.ends_with(&format!(":{id}")) || i.name == id)
        .ok_or_else(|| crate::Error::NotFound(id.into()))?;
    sys::set_enabled(&item, enabled)?;
    Ok(Item { enabled, ..item })
}

// ---------------------------------------------------------------- Linux ---

/// Parsed `.desktop` file (only what autostart needs).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Desktop {
    /// `Name=`.
    pub name: String,
    /// `Exec=`.
    pub exec: String,
    /// `Hidden=true` or `X-GNOME-Autostart-enabled=false`.
    pub disabled: bool,
}

/// Parse the `[Desktop Entry]` group.
pub fn parse_desktop(text: &str) -> Desktop {
    let mut d = Desktop::default();
    let mut in_entry = false;
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            in_entry = l == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some((k, v)) = l.split_once('=') {
            match k.trim() {
                "Name" => v.trim().clone_into(&mut d.name),
                "Exec" => v.trim().clone_into(&mut d.exec),
                "Hidden" if v.trim().eq_ignore_ascii_case("true") => d.disabled = true,
                "X-GNOME-Autostart-enabled" if v.trim().eq_ignore_ascii_case("false") => {
                    d.disabled = true;
                }
                _ => {}
            }
        }
    }
    d
}

/// Set `Hidden=` in a `.desktop` text (added to `[Desktop Entry]` if missing).
pub fn set_hidden(text: &str, hidden: bool) -> String {
    let mut out = Vec::new();
    let mut in_entry = false;
    let mut done = false;
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            if in_entry && !done {
                out.push(format!("Hidden={hidden}"));
                done = true;
            }
            in_entry = l == "[Desktop Entry]";
        } else if in_entry
            && (l.starts_with("Hidden=") || l.starts_with("X-GNOME-Autostart-enabled="))
        {
            if !done {
                out.push(format!("Hidden={hidden}"));
                done = true;
            }
            continue;
        }
        out.push(line.to_owned());
    }
    if !done {
        if !in_entry {
            out.push("[Desktop Entry]".into());
        }
        out.push(format!("Hidden={hidden}"));
    }
    out.join("\n") + "\n"
}

/// Autostart items from a user and a system directory (user files override
/// system files of the same name).
pub fn list_autostart(user_dir: &Path, system_dir: &Path) -> Vec<Item> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for (dir, loc) in [
        (user_dir, Location::AutostartUser),
        (system_dir, Location::AutostartSystem),
    ] {
        let Ok(rd) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut files: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        files.sort();
        for p in files {
            if p.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            let file = p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            if !seen.insert(file.clone()) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&p) else {
                continue;
            };
            let d = parse_desktop(&text);
            let program = program_of(&d.exec).map(|p| resolve_path(&p));
            out.push(Item {
                id: format!("{}:{file}", loc_key(loc)),
                name: if d.name.is_empty() {
                    file.clone()
                } else {
                    d.name
                },
                command: d.exec,
                impact: impact_of(program.as_deref()),
                program,
                location: loc,
                enabled: !d.disabled,
            });
        }
    }
    out
}

/// Disable/enable an autostart item: write an override in the user dir.
///
/// # Errors
/// I/O.
pub fn set_autostart(
    item: &Item,
    user_dir: &Path,
    system_dir: &Path,
    enabled: bool,
) -> crate::Result<()> {
    let file = item
        .id
        .split_once(':')
        .map(|(_, f)| f.to_owned())
        .ok_or_else(|| crate::Error::NotFound(item.id.clone()))?;
    if file.contains('/') || file.contains("..") {
        return Err(crate::Error::Refused(file));
    }
    let user = user_dir.join(&file);
    let base = std::fs::read_to_string(&user)
        .or_else(|_| std::fs::read_to_string(system_dir.join(&file)))?;
    std::fs::create_dir_all(user_dir)?;
    std::fs::write(&user, set_hidden(&base, !enabled))?;
    Ok(())
}

/// Look a bare program name up on `PATH`.
fn resolve_path(p: &Path) -> PathBuf {
    if p.is_absolute() || p.components().count() > 1 {
        return p.to_path_buf();
    }
    std::env::var_os("PATH")
        .and_then(|path| {
            std::env::split_paths(&path)
                .map(|d| d.join(p))
                .find(|c| c.is_file())
        })
        .unwrap_or_else(|| p.to_path_buf())
}

#[cfg(not(windows))]
mod sys {
    use super::{list_autostart, set_autostart, Item};
    use std::path::PathBuf;

    fn dirs() -> (PathBuf, PathBuf) {
        let home = crate::home().unwrap_or_default();
        let cfg =
            std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
        (cfg.join("autostart"), PathBuf::from("/etc/xdg/autostart"))
    }

    pub fn list() -> Vec<Item> {
        let (u, s) = dirs();
        list_autostart(&u, &s)
    }

    pub fn set_enabled(item: &Item, enabled: bool) -> crate::Result<()> {
        let (u, s) = dirs();
        set_autostart(item, &u, &s, enabled)
    }
}

#[cfg(windows)]
mod sys {
    use super::{approved_enabled, approved_value, impact_of, loc_key, program_of, Item, Location};
    use std::path::PathBuf;
    use winreg::enums::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, REG_BINARY,
    };
    use winreg::{RegKey, RegValue};

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const RUN32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
    const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

    fn hive(l: Location) -> RegKey {
        match l {
            Location::RunUser | Location::FolderUser => RegKey::predef(HKEY_CURRENT_USER),
            _ => RegKey::predef(HKEY_LOCAL_MACHINE),
        }
    }

    fn approved_sub(l: Location) -> &'static str {
        match l {
            Location::RunMachine32 => "Run32",
            Location::FolderUser | Location::FolderCommon => "StartupFolder",
            _ => "Run",
        }
    }

    fn approved(l: Location, name: &str) -> bool {
        let v = hive(l)
            .open_subkey_with_flags(format!(r"{APPROVED}\{}", approved_sub(l)), KEY_READ)
            .ok()
            .and_then(|k| k.get_raw_value(name).ok())
            .map(|v| v.bytes);
        approved_enabled(v.as_deref())
    }

    fn folders() -> Vec<(Location, PathBuf)> {
        let mut v = Vec::new();
        if let Some(a) = std::env::var_os("APPDATA") {
            v.push((
                Location::FolderUser,
                PathBuf::from(a).join(r"Microsoft\Windows\Start Menu\Programs\Startup"),
            ));
        }
        if let Some(p) = std::env::var_os("ProgramData") {
            v.push((
                Location::FolderCommon,
                PathBuf::from(p).join(r"Microsoft\Windows\Start Menu\Programs\StartUp"),
            ));
        }
        v
    }

    pub fn list() -> Vec<Item> {
        let mut out = Vec::new();
        for (loc, path) in [
            (Location::RunUser, RUN),
            (Location::RunMachine, RUN),
            (Location::RunMachine32, RUN32),
        ] {
            let Ok(k) = hive(loc).open_subkey_with_flags(path, KEY_READ) else {
                continue;
            };
            for (name, _) in k.enum_values().flatten() {
                let Ok(cmd) = k.get_value::<String, _>(&name) else {
                    continue;
                };
                let program = program_of(&cmd);
                out.push(Item {
                    id: format!("{}:{name}", loc_key(loc)),
                    enabled: approved(loc, &name),
                    impact: impact_of(program.as_deref()),
                    program,
                    command: cmd,
                    name,
                    location: loc,
                });
            }
        }
        for (loc, dir) in folders() {
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in rd.flatten() {
                let file = e.file_name().to_string_lossy().into_owned();
                if file.eq_ignore_ascii_case("desktop.ini") {
                    continue;
                }
                let p = e.path();
                // Shortcut targets are not resolved; the .lnk size says nothing.
                let is_lnk = p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk"));
                out.push(Item {
                    id: format!("{}:{file}", loc_key(loc)),
                    enabled: approved(loc, &file),
                    impact: if is_lnk {
                        super::Impact::Unknown
                    } else {
                        impact_of(Some(&p))
                    },
                    program: Some(p.clone()),
                    command: p.display().to_string(),
                    name: file,
                    location: loc,
                });
            }
        }
        out
    }

    pub fn set_enabled(item: &Item, enabled: bool) -> crate::Result<()> {
        let name = item
            .id
            .split_once(':')
            .map(|(_, n)| n.to_owned())
            .ok_or_else(|| crate::Error::NotFound(item.id.clone()))?;
        let (k, _) = hive(item.location).create_subkey_with_flags(
            format!(r"{APPROVED}\{}", approved_sub(item.location)),
            KEY_SET_VALUE,
        )?;
        let ft = u64::try_from(crate::now()).unwrap_or(0) * 10_000_000 + 116_444_736_000_000_000;
        k.set_raw_value(
            &name,
            &RegValue {
                bytes: approved_value(enabled, ft),
                vtype: REG_BINARY,
            },
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn programs_from_command_lines() {
        assert_eq!(
            program_of(r#""C:\Program Files\App\app.exe" --tray"#),
            Some(PathBuf::from(r"C:\Program Files\App\app.exe"))
        );
        assert_eq!(
            program_of(r"C:\Tools\sync.EXE -min"),
            Some(PathBuf::from(r"C:\Tools\sync.EXE"))
        );
        assert_eq!(
            program_of("/usr/bin/foo --x"),
            Some(PathBuf::from("/usr/bin/foo"))
        );
        assert_eq!(program_of("   "), None);
        std::env::set_var("SS_TEST_DIR", "D:/x");
        assert_eq!(expand_env("%SS_TEST_DIR%/a.exe"), "D:/x/a.exe");
        assert_eq!(expand_env("%NOPE_NOT_SET%/a"), "%NOPE_NOT_SET%/a");
        assert_eq!(expand_env("50% off"), "50% off");
    }

    #[test]
    fn approved_values_match_task_manager() {
        assert!(approved_enabled(None));
        assert!(approved_enabled(Some(&[2, 0, 0, 0])));
        assert!(approved_enabled(Some(&[6])));
        assert!(!approved_enabled(Some(&[3, 0, 0, 0])));
        assert!(!approved_enabled(Some(&[7])));
        let v = approved_value(false, 0x0102_0304_0506_0708);
        assert_eq!(v.len(), 12);
        assert_eq!(v[0], 3);
        assert_eq!(&v[4..], &0x0102_0304_0506_0708u64.to_le_bytes());
        assert_eq!(
            approved_value(true, 99),
            vec![2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
    }

    #[test]
    fn impact_estimates() {
        assert_eq!(Impact::from_size(None), Impact::Unknown);
        assert_eq!(Impact::from_size(Some(1_000)), Impact::Low);
        assert_eq!(Impact::from_size(Some(10 * 1_048_576)), Impact::Medium);
        assert_eq!(Impact::from_size(Some(100 * 1_048_576)), Impact::High);
        assert_eq!(Impact::High.key(), "high");
        assert!(Location::RunMachine.needs_admin() && !Location::RunUser.needs_admin());
    }

    #[test]
    fn desktop_files_parse_and_toggle() {
        let t = "[Desktop Entry]\nName=Sync\nExec=/usr/bin/sync-app --bg\nX-GNOME-Autostart-enabled=true\n[Desktop Action x]\nName=Other\n";
        let d = parse_desktop(t);
        assert_eq!(
            (d.name.as_str(), d.exec.as_str(), d.disabled),
            ("Sync", "/usr/bin/sync-app --bg", false)
        );
        let off = set_hidden(t, true);
        assert!(parse_desktop(&off).disabled);
        assert!(!off.contains("X-GNOME-Autostart-enabled"));
        assert!(off.contains("[Desktop Action x]\nName=Other"));
        let on = set_hidden(&off, false);
        assert!(!parse_desktop(&on).disabled);
        assert_eq!(on.matches("Hidden=").count(), 1);
        assert!(parse_desktop(&set_hidden("", true)).disabled);
    }

    #[test]
    fn autostart_override_in_user_dir() {
        let d = tempfile::tempdir().unwrap();
        let (u, s) = (d.path().join("user"), d.path().join("system"));
        fs::create_dir_all(&s).unwrap();
        fs::write(
            s.join("tray.desktop"),
            "[Desktop Entry]\nName=Tray\nExec=sh -c true\n",
        )
        .unwrap();
        fs::write(s.join("notes.txt"), "x").unwrap();
        let items = list_autostart(&u, &s);
        assert_eq!(items.len(), 1);
        assert!(items[0].enabled);
        assert_eq!(items[0].location, Location::AutostartSystem);
        set_autostart(&items[0], &u, &s, false).unwrap();
        let items = list_autostart(&u, &s);
        assert_eq!(items.len(), 1, "user override replaces the system entry");
        assert!(!items[0].enabled);
        assert_eq!(items[0].location, Location::AutostartUser);
        set_autostart(&items[0], &u, &s, true).unwrap();
        assert!(list_autostart(&u, &s)[0].enabled);
        // The real list works here too.
        let _ = list();
        assert!(set_enabled("definitely-not-an-item", false).is_err());
    }
}
