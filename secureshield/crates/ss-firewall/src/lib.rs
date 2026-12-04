//! # ss-firewall — firewall management and connection monitor
//!
//! **Windows.** SecureShield manages rules in Windows Defender Firewall (WFP
//! underneath) instead of replacing it. Replacing the system firewall and
//! registering with Windows Security Center requires Microsoft Virus
//! Initiative membership (risk R-02). All rules live in the rule **group
//! `SecureShield`**, so they are easy to audit and are removed on uninstall.
//! Commands go through the `NetSecurity` PowerShell module with `ConvertTo-Json`
//! output, which is locale-independent (`netsh` prints localized text).
//!
//! * per-application allow/block rules, inbound or outbound
//! * **stealth mode** for public networks: block all unsolicited inbound
//!   traffic on the Public profile, including apps with allow rules
//!   (`AllowInboundRules False`); previous settings are restored when it is
//!   switched off
//! * profile and network-category status
//! * active TCP connections with owning process
//!
//! **Linux.** Connection monitor via `/proc/net/tcp{,6}`; rule management is
//! reported as unsupported (the Linux desktop client is priority 3).

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Firewall errors.
#[derive(Debug, thiserror::Error)]
pub enum FwError {
    /// Not available on this platform.
    #[error("not supported on this operating system")]
    Unsupported,
    /// The PowerShell command failed.
    #[error("firewall command failed: {0}")]
    Command(String),
    /// Unexpected output.
    #[error("unexpected firewall output: {0}")]
    Parse(String),
    /// Invalid input.
    #[error("invalid input: {0}")]
    Invalid(String),
    /// I/O.
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

/// Result alias.
pub type Result<T> = std::result::Result<T, FwError>;

/// Traffic direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// Inbound.
    In,
    /// Outbound.
    Out,
}

/// Rule action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleAction {
    /// Allow.
    Allow,
    /// Block.
    Block,
}

/// A SecureShield firewall rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    /// Unique rule name (`SecureShield-…`).
    pub name: String,
    /// Direction.
    pub direction: Direction,
    /// Action.
    pub action: RuleAction,
    /// Program path.
    pub program: String,
    /// Enabled flag.
    pub enabled: bool,
}

/// One firewall profile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// `Domain`, `Private` or `Public`.
    pub name: String,
    /// Firewall on for this profile.
    pub enabled: bool,
    /// Default inbound action (`Block`, `Allow`, `NotConfigured`).
    pub default_inbound: String,
    /// Whether inbound allow rules apply (false = stealth / shields up).
    pub allow_inbound_rules: bool,
    /// `AllowInboundRules` as configured: `True`, `False` or `NotConfigured`
    /// (restored exactly when stealth mode is switched off).
    #[serde(default)]
    pub allow_inbound_raw: String,
    /// `NotifyOnListen` as configured: `True`, `False` or `NotConfigured`
    /// (stealth mode turns it off; restored when switched off).
    #[serde(default)]
    pub notify_on_listen_raw: String,
}

/// Firewall state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    /// Profiles.
    pub profiles: Vec<Profile>,
    /// Network categories of connected interfaces (`Public`, `Private`, `DomainAuthenticated`).
    pub active_categories: Vec<String>,
    /// Stealth mode on the Public profile.
    pub stealth: bool,
    /// SecureShield rules.
    pub rules: Vec<Rule>,
}

/// An active connection.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connection {
    /// `tcp` / `tcp6`.
    pub proto: String,
    /// Local `addr:port`.
    pub local: String,
    /// Remote `addr:port`.
    pub remote: String,
    /// State (`Established`, `Listen`, …).
    pub state: String,
    /// Owning process id.
    pub pid: Option<u32>,
    /// Owning process name.
    pub process: Option<String>,
}

/// Stable rule name for `(program, direction, action)`.
pub fn rule_name(program: &str, dir: Direction, action: RuleAction) -> String {
    let h = hex::encode(Sha256::digest(program.to_ascii_lowercase().as_bytes()));
    let d = if dir == Direction::In { "in" } else { "out" };
    let a = if action == RuleAction::Allow {
        "allow"
    } else {
        "block"
    };
    format!("SecureShield-{d}-{a}-{}", &h[..12])
}

/// Characters PowerShell treats as a single quote: ASCII `'` and the
/// typographic quotes U+2018..U+201B. All of them end a single-quoted
/// literal, so each one must be doubled.
const PS_SINGLE_QUOTES: [char; 5] = ['\'', '\u{2018}', '\u{2019}', '\u{201A}', '\u{201B}'];

/// The other action.
pub fn opposite_action(a: RuleAction) -> RuleAction {
    match a {
        RuleAction::Allow => RuleAction::Block,
        RuleAction::Block => RuleAction::Allow,
    }
}

/// Quote for a PowerShell single-quoted string literal.
pub fn ps_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        if PS_SINGLE_QUOTES.contains(&c) {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
    out
}

fn validate_program(p: &str) -> Result<()> {
    if p.is_empty()
        || p.contains(['\n', '\r', '\0', '`'])
        || p.chars().any(|c| PS_SINGLE_QUOTES[1..].contains(&c))
    {
        return Err(FwError::Invalid("program path".into()));
    }
    let ext_ok = std::path::Path::new(p)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exe") || e.eq_ignore_ascii_case("com"));
    if !ext_ok || !(p.contains(":\\") || p.starts_with("\\\\")) {
        return Err(FwError::Invalid(
            "program must be an absolute path to an .exe".into(),
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn powershell(script: &str) -> Result<String> {
    let out = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command"])
        .arg(format!("$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[Text.Encoding]::UTF8; {script}"))
        .output()?;
    if !out.status.success() {
        return Err(FwError::Command(
            String::from_utf8_lossy(&out.stderr)
                .trim()
                .chars()
                .take(400)
                .collect(),
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Parse PowerShell JSON that may be a single object or an array.
#[cfg_attr(not(windows), allow(dead_code))]
fn json_list(s: &str) -> Result<Vec<serde_json::Value>> {
    let t = s.trim();
    if t.is_empty() {
        return Ok(Vec::new());
    }
    match serde_json::from_str::<serde_json::Value>(t).map_err(|e| FwError::Parse(e.to_string()))? {
        serde_json::Value::Array(v) => Ok(v),
        v => Ok(vec![v]),
    }
}

fn s(v: &serde_json::Value, k: &str) -> String {
    match &v[k] {
        serde_json::Value::String(x) => x.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

/// Parse the status script's JSON (also used by tests with captured output).
///
/// # Errors
/// Malformed JSON.
pub fn parse_status(json: &str) -> Result<Status> {
    let v: serde_json::Value =
        serde_json::from_str(json.trim()).map_err(|e| FwError::Parse(e.to_string()))?;
    let as_list = |x: &serde_json::Value| match x {
        serde_json::Value::Array(a) => a.clone(),
        serde_json::Value::Null => vec![],
        o => vec![o.clone()],
    };
    // Enum values may serialize as numbers (Windows PowerShell 5.1) or strings.
    let gp = |x: &serde_json::Value, k: &str| -> bool {
        match &x[k] {
            serde_json::Value::Bool(b) => *b,
            serde_json::Value::Number(n) => n.as_i64() == Some(1),
            serde_json::Value::String(t) => t.eq_ignore_ascii_case("true"),
            _ => false,
        }
    };
    let action_name = |x: &serde_json::Value, k: &str| -> String {
        match &x[k] {
            serde_json::Value::Number(n) => match n.as_i64() {
                Some(2) => "Allow".into(),
                Some(4) => "Block".into(),
                _ => "NotConfigured".into(),
            },
            serde_json::Value::String(t) => t.clone(),
            _ => "NotConfigured".into(),
        }
    };
    // GpoBoolean: 0 False, 1 True, 2 NotConfigured.
    let gpo = |x: &serde_json::Value, k: &str| -> String {
        match &x[k] {
            serde_json::Value::Number(n) => match n.as_i64() {
                Some(0) => "False".into(),
                Some(1) => "True".into(),
                _ => "NotConfigured".into(),
            },
            serde_json::Value::Bool(b) => if *b { "True" } else { "False" }.into(),
            serde_json::Value::String(t) if t.eq_ignore_ascii_case("true") => "True".into(),
            serde_json::Value::String(t) if t.eq_ignore_ascii_case("false") => "False".into(),
            _ => "NotConfigured".into(),
        }
    };
    let profiles: Vec<Profile> = as_list(&v["profiles"])
        .iter()
        .map(|p| Profile {
            name: s(p, "Name"),
            enabled: gp(p, "Enabled"),
            default_inbound: action_name(p, "DefaultInboundAction"),
            allow_inbound_rules: gpo(p, "AllowInboundRules") != "False",
            allow_inbound_raw: gpo(p, "AllowInboundRules"),
            notify_on_listen_raw: gpo(p, "NotifyOnListen"),
        })
        .collect();
    let stealth = profiles
        .iter()
        // `NotConfigured` inbound means the Windows default, which is Block.
        .any(|p| p.name == "Public" && !p.allow_inbound_rules && p.default_inbound != "Allow");
    let rules = as_list(&v["rules"])
        .iter()
        .map(|r| Rule {
            name: s(r, "Name"),
            direction: if s(r, "Direction") == "1"
                || s(r, "Direction").eq_ignore_ascii_case("inbound")
            {
                Direction::In
            } else {
                Direction::Out
            },
            action: if s(r, "Action") == "2" || s(r, "Action").eq_ignore_ascii_case("allow") {
                RuleAction::Allow
            } else {
                RuleAction::Block
            },
            program: s(r, "Program"),
            enabled: gp(r, "Enabled")
                || s(r, "Enabled").eq_ignore_ascii_case("true")
                || s(r, "Enabled") == "1",
        })
        .collect();
    let active_categories = as_list(&v["categories"])
        .iter()
        .map(|c| match &c["NetworkCategory"] {
            serde_json::Value::Number(n) => match n.as_i64() {
                Some(0) => "Public".into(),
                Some(1) => "Private".into(),
                Some(2) => "DomainAuthenticated".into(),
                _ => "Unknown".into(),
            },
            serde_json::Value::String(t) => t.clone(),
            _ => "Unknown".into(),
        })
        .collect();
    Ok(Status {
        profiles,
        active_categories,
        stealth,
        rules,
    })
}

/// Current firewall state.
///
/// # Errors
/// [`FwError::Unsupported`] off Windows; command or parse errors.
pub fn status() -> Result<Status> {
    #[cfg(windows)]
    {
        let script = "$p = Get-NetFirewallProfile | Select-Object Name,Enabled,DefaultInboundAction,AllowInboundRules,NotifyOnListen; \
            $r = @(Get-NetFirewallRule -Group 'SecureShield' -ErrorAction SilentlyContinue | ForEach-Object { \
                 $app = ($_ | Get-NetFirewallApplicationFilter).Program; \
                 [pscustomobject]@{Name=$_.Name; Direction=$_.Direction; Action=$_.Action; Enabled=$_.Enabled; Program=$app} }); \
            $c = @(Get-NetConnectionProfile -ErrorAction SilentlyContinue | Select-Object NetworkCategory); \
            [pscustomobject]@{profiles=$p; rules=$r; categories=$c} | ConvertTo-Json -Depth 4 -Compress";
        parse_status(&powershell(script)?)
    }
    #[cfg(not(windows))]
    {
        Err(FwError::Unsupported)
    }
}

/// Add (or replace) a rule for `program`.
///
/// # Errors
/// Invalid path, unsupported platform, command errors.
pub fn add_rule(program: &str, dir: Direction, action: RuleAction) -> Result<String> {
    validate_program(program)?;
    let name = rule_name(program, dir, action);
    #[cfg(windows)]
    {
        let d = if dir == Direction::In {
            "Inbound"
        } else {
            "Outbound"
        };
        let a = if action == RuleAction::Allow {
            "Allow"
        } else {
            "Block"
        };
        let display = format!(
            "SecureShield: {a} {d} {}",
            std::path::Path::new(program)
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default()
        );
        // Block rules beat allow rules in Windows Firewall, so the rule with
        // the opposite action for the same program and direction goes too:
        // otherwise "allow" after "block" would silently have no effect.
        let opposite = rule_name(program, dir, opposite_action(action));
        let script = format!(
            "Remove-NetFirewallRule -Name {n},{o} -ErrorAction SilentlyContinue; \
             New-NetFirewallRule -Name {n} -DisplayName {dn} -Group 'SecureShield' -Direction {d} -Action {a} -Program {p} -Profile Any -Enabled True | Out-Null",
            n = ps_quote(&name),
            o = ps_quote(&opposite),
            dn = ps_quote(&display),
            p = ps_quote(program),
        );
        powershell(&script)?;
        Ok(name)
    }
    #[cfg(not(windows))]
    {
        let _ = (name, dir, action);
        Err(FwError::Unsupported)
    }
}

/// Remove a SecureShield rule by name.
///
/// # Errors
/// Names outside the SecureShield namespace are refused.
pub fn remove_rule(name: &str) -> Result<()> {
    if !name.starts_with("SecureShield-")
        || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return Err(FwError::Invalid(
            "only SecureShield rules can be removed".into(),
        ));
    }
    #[cfg(windows)]
    {
        powershell(&format!("Remove-NetFirewallRule -Name {}", ps_quote(name)))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        Err(FwError::Unsupported)
    }
}

/// Remove every SecureShield rule (uninstall).
///
/// # Errors
/// Command errors.
pub fn remove_all() -> Result<()> {
    #[cfg(windows)]
    {
        powershell("Remove-NetFirewallRule -Group 'SecureShield' -ErrorAction SilentlyContinue")?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        Err(FwError::Unsupported)
    }
}

/// Public-profile settings saved before stealth mode, restored afterwards.
/// Each value is `Allow`/`Block`/`NotConfigured` (inbound) or
/// `True`/`False`/`NotConfigured` (the others).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StealthPrev<'a> {
    /// `DefaultInboundAction`.
    pub inbound: &'a str,
    /// `AllowInboundRules`.
    pub allow: &'a str,
    /// `NotifyOnListen`.
    pub notify: &'a str,
}

/// PowerShell that restores the Public profile after stealth mode. Values
/// are normalised to the three accepted spellings, so nothing from the
/// database reaches the command line verbatim. Without saved values the
/// Windows defaults (`NotConfigured`) are restored.
pub fn stealth_off_script(previous: Option<StealthPrev<'_>>) -> String {
    let p = previous.unwrap_or(StealthPrev {
        inbound: "NotConfigured",
        allow: "NotConfigured",
        notify: "NotConfigured",
    });
    let norm = |v: &str, yes: &'static str, no: &'static str| {
        if v.eq_ignore_ascii_case(yes) {
            yes
        } else if v.eq_ignore_ascii_case(no) {
            no
        } else {
            "NotConfigured"
        }
    };
    format!(
        "Set-NetFirewallProfile -Name Public -DefaultInboundAction {} -AllowInboundRules {} -NotifyOnListen {}",
        norm(p.inbound, "Allow", "Block"),
        norm(p.allow, "True", "False"),
        norm(p.notify, "True", "False")
    )
}

/// Switch stealth mode on the Public profile. `previous` holds the settings
/// to restore when switching off.
///
/// # Errors
/// Unsupported platform, command errors.
pub fn set_stealth(on: bool, previous: Option<StealthPrev<'_>>) -> Result<()> {
    #[cfg(windows)]
    {
        let script = if on {
            "Set-NetFirewallProfile -Name Public -Enabled True -DefaultInboundAction Block -AllowInboundRules False -NotifyOnListen False".to_owned()
        } else {
            stealth_off_script(previous)
        };
        powershell(&script)?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (on, previous);
        Err(FwError::Unsupported)
    }
}

/// Active TCP connections with owning process.
///
/// # Errors
/// Command / I/O errors.
pub fn connections() -> Result<Vec<Connection>> {
    #[cfg(windows)]
    {
        let script = "$names=@{}; Get-Process | ForEach-Object { $names[$_.Id]=$_.ProcessName }; \
            @(Get-NetTCPConnection -State Established,Listen -ErrorAction SilentlyContinue | ForEach-Object { \
              [pscustomobject]@{L=\"$($_.LocalAddress):$($_.LocalPort)\"; R=\"$($_.RemoteAddress):$($_.RemotePort)\"; S=\"$($_.State)\"; P=$_.OwningProcess; N=$names[[int]$_.OwningProcess]} }) \
            | ConvertTo-Json -Compress";
        Ok(json_list(&powershell(script)?)?
            .iter()
            .map(|c| Connection {
                proto: if s(c, "L").contains('[') || s(c, "L").matches(':').count() > 1 {
                    "tcp6".into()
                } else {
                    "tcp".into()
                },
                local: s(c, "L"),
                remote: s(c, "R"),
                state: s(c, "S"),
                pid: c["P"].as_u64().and_then(|p| u32::try_from(p).ok()),
                process: c["N"].as_str().map(str::to_owned),
            })
            .collect())
    }
    #[cfg(target_os = "linux")]
    {
        linux::connections()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Err(FwError::Unsupported)
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{Connection, Result};
    use std::collections::HashMap;

    fn addr_v4(hex: &str) -> Option<String> {
        let (a, p) = hex.split_once(':')?;
        let n = u32::from_str_radix(a, 16).ok()?;
        let port = u16::from_str_radix(p, 16).ok()?;
        let b = n.to_le_bytes();
        Some(format!("{}.{}.{}.{}:{port}", b[0], b[1], b[2], b[3]))
    }

    fn addr_v6(hex: &str) -> Option<String> {
        let (a, p) = hex.split_once(':')?;
        if a.len() != 32 {
            return None;
        }
        let port = u16::from_str_radix(p, 16).ok()?;
        let mut bytes = [0u8; 16];
        for (i, chunk) in (0..4).map(|i| &a[i * 8..i * 8 + 8]).enumerate() {
            let w = u32::from_str_radix(chunk, 16).ok()?.to_le_bytes();
            bytes[i * 4..i * 4 + 4].copy_from_slice(&w);
        }
        Some(format!("[{}]:{port}", std::net::Ipv6Addr::from(bytes)))
    }

    fn state(code: &str) -> &'static str {
        match code {
            "01" => "Established",
            "0A" => "Listen",
            _ => "",
        }
    }

    /// inode → (pid, process name), from /proc/*/fd (needs root for other users).
    fn socket_owners() -> HashMap<u64, (u32, String)> {
        let mut m = HashMap::new();
        let Ok(procs) = std::fs::read_dir("/proc") else {
            return m;
        };
        for p in procs.flatten() {
            let Ok(pid) = p.file_name().to_string_lossy().parse::<u32>() else {
                continue;
            };
            let name = std::fs::read_to_string(p.path().join("comm"))
                .unwrap_or_default()
                .trim()
                .to_owned();
            let Ok(fds) = std::fs::read_dir(p.path().join("fd")) else {
                continue;
            };
            for fd in fds.flatten() {
                if let Ok(link) = std::fs::read_link(fd.path()) {
                    let l = link.to_string_lossy();
                    if let Some(inode) =
                        l.strip_prefix("socket:[").and_then(|x| x.strip_suffix(']'))
                    {
                        if let Ok(i) = inode.parse() {
                            m.insert(i, (pid, name.clone()));
                        }
                    }
                }
            }
        }
        m
    }

    pub fn parse(table: &str, v6: bool, owners: &HashMap<u64, (u32, String)>) -> Vec<Connection> {
        table
            .lines()
            .skip(1)
            .filter_map(|l| {
                let f: Vec<&str> = l.split_whitespace().collect();
                let st = state(f.get(3)?);
                if st.is_empty() {
                    return None;
                }
                let conv = if v6 { addr_v6 } else { addr_v4 };
                let inode: u64 = f.get(9)?.parse().ok()?;
                let owner = owners.get(&inode);
                Some(Connection {
                    proto: if v6 { "tcp6".into() } else { "tcp".into() },
                    local: conv(f.get(1)?)?,
                    remote: conv(f.get(2)?)?,
                    state: st.into(),
                    pid: owner.map(|o| o.0),
                    process: owner.map(|o| o.1.clone()),
                })
            })
            .collect()
    }

    pub fn connections() -> Result<Vec<Connection>> {
        let owners = socket_owners();
        let mut v = parse(&std::fs::read_to_string("/proc/net/tcp")?, false, &owners);
        if let Ok(t6) = std::fs::read_to_string("/proc/net/tcp6") {
            v.extend(parse(&t6, true, &owners));
        }
        Ok(v)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn parses_proc_net_tcp() {
            let t = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 12345 1\n   1: 0100007F:1F90 0100007F:D431 01 00000000:00000000 00:00000000 00000000     0        0 12346 1\n   2: 0100007F:1F90 0100007F:D432 06 00000000:00000000 00:00000000 00000000     0        0 0 1\n";
            let mut owners = HashMap::new();
            owners.insert(12345, (42, "ssd".to_owned()));
            let v = parse(t, false, &owners);
            assert_eq!(v.len(), 2, "TIME_WAIT skipped");
            assert_eq!(v[0].local, "127.0.0.1:8080");
            assert_eq!(v[0].state, "Listen");
            assert_eq!(v[0].process.as_deref(), Some("ssd"));
            assert_eq!(v[1].remote, "127.0.0.1:54321");
        }

        #[test]
        fn live_table_is_readable() {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = l.local_addr().unwrap().port();
            let v = connections().unwrap();
            assert!(
                v.iter()
                    .any(|c| c.state == "Listen" && c.local.ends_with(&format!(":{port}"))),
                "own listener visible"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stealth_off_restores_exact_tristate() {
        assert_eq!(
            stealth_off_script(Some(StealthPrev { inbound: "notconfigured", allow: "NotConfigured", notify: "notconfigured" })),
            "Set-NetFirewallProfile -Name Public -DefaultInboundAction NotConfigured -AllowInboundRules NotConfigured -NotifyOnListen NotConfigured"
        );
        assert!(stealth_off_script(Some(StealthPrev {
            inbound: "block",
            allow: "true",
            notify: "TRUE"
        }))
        .ends_with("Block -AllowInboundRules True -NotifyOnListen True"));
        assert!(
            stealth_off_script(Some(StealthPrev {
                inbound: "Allow; rm x",
                allow: "1",
                notify: "$(x)"
            }))
            .ends_with(
                "NotConfigured -AllowInboundRules NotConfigured -NotifyOnListen NotConfigured"
            ),
            "never verbatim"
        );
        assert!(stealth_off_script(None).contains("NotConfigured"));
        let st = parse_status(r#"{"profiles":[{"Name":"Public","Enabled":1,"DefaultInboundAction":0,"AllowInboundRules":2}],"rules":[],"categories":[]}"#).unwrap();
        assert_eq!(st.profiles[0].allow_inbound_raw, "NotConfigured");
        assert!(st.profiles[0].allow_inbound_rules && !st.stealth);
        // Stealth with the inbound default left at NotConfigured (= Block).
        let st = parse_status(r#"{"profiles":[{"Name":"Public","Enabled":1,"DefaultInboundAction":0,"AllowInboundRules":0,"NotifyOnListen":1}],"rules":[],"categories":[]}"#).unwrap();
        assert!(st.stealth);
        assert_eq!(st.profiles[0].notify_on_listen_raw, "True");
    }

    #[test]
    fn rule_names_are_stable_and_namespaced() {
        let a = rule_name(r"C:\Apps\Tool.exe", Direction::Out, RuleAction::Block);
        assert_eq!(
            a,
            rule_name(r"c:\apps\tool.exe", Direction::Out, RuleAction::Block),
            "case-insensitive paths"
        );
        assert!(a.starts_with("SecureShield-out-block-"));
        assert_ne!(
            a,
            rule_name(r"C:\Apps\Tool.exe", Direction::In, RuleAction::Block)
        );
    }

    #[test]
    fn input_validation() {
        assert!(validate_program(r"C:\Apps\Tool.exe").is_ok());
        assert!(validate_program("tool.exe").is_err(), "relative");
        assert!(
            validate_program(r"C:\Apps\Tool.exe'; Remove-NetFirewallRule -All; '").is_err(),
            "not an .exe path"
        );
        assert!(validate_program("C:\\a.exe\n").is_err());
        assert_eq!(ps_quote("it's"), "'it''s'");
        // PowerShell also ends a single-quoted string at typographic quotes.
        assert_eq!(ps_quote("a\u{2019}b"), "'a\u{2019}\u{2019}b'");
        assert!(
            validate_program("C:\\x\u{2019}; calc; \u{2018}.exe").is_err(),
            "typographic quotes refused"
        );
        assert_eq!(
            opposite_action(RuleAction::Allow),
            RuleAction::Block,
            "allow replaces block"
        );
        assert!(
            remove_rule("CoreNet-DHCP-In").is_err(),
            "foreign rules untouchable"
        );
        assert!(remove_rule("SecureShield-x; rm").is_err());
    }

    #[test]
    fn parses_powershell_status_json() {
        // Shape produced by Windows PowerShell 5.1 (enums as numbers).
        let j = r#"{"profiles":[{"Name":"Domain","Enabled":1,"DefaultInboundAction":4,"AllowInboundRules":1},
                                {"Name":"Public","Enabled":1,"DefaultInboundAction":4,"AllowInboundRules":0}],
                    "rules":[{"Name":"SecureShield-out-block-abc","Direction":2,"Action":4,"Enabled":1,"Program":"C:\\t.exe"}],
                    "categories":{"NetworkCategory":0}}"#;
        let st = parse_status(j).unwrap();
        assert!(st.stealth);
        assert_eq!(st.rules[0].direction, Direction::Out);
        assert_eq!(st.rules[0].action, RuleAction::Block);
        assert!(st.rules[0].enabled);
        assert_eq!(st.active_categories, vec!["Public".to_owned()]);
        assert_eq!(st.profiles[0].default_inbound, "Block");
    }
}
