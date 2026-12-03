//! Operating-system network configuration for a connected tunnel (ADR-0012).
//!
//! Every change is built as a script/command list by a pure function (unit
//! tested on every platform) and executed by a thin runner. The applied
//! [`NetPlan`] is serialisable so a restarted service can revert a plan it
//! did not apply itself (crash recovery).
//!
//! | | Linux | Windows |
//! |---|---|---|
//! | address, routes | `ip` | `New-NetIPAddress`, `New-NetRoute` (`ActiveStore`) |
//! | DNS | `resolvectl` (`~.` or `~secureshield.test`), else `/etc/resolv.conf` | adapter DNS + NRPT rule |
//! | IPv6 | `unreachable ::/1, 8000::/1` (fast fallback to IPv4) | `::/1, 8000::/1` into the tunnel (dropped there) |
//! | kill switch | nftables output chain, policy drop | firewall block rules on every other adapter + default outbound Block |
//!
//! DNS is captured completely (`.`) only in full-tunnel modes; with an
//! include list only `secureshield.test` goes to the gateway, otherwise a
//! responder-only gateway would break all name resolution.

use crate::cidr::{local_networks, subtract, Cidr4};
use crate::gateway::TEST_DOMAIN;
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

/// Tag on every Windows object we create (NRPT comment, firewall group).
pub const TAG: &str = "SecureShield VPN";
/// Linux nftables table of the kill switch.
pub const NFT_TABLE: &str = "secureshield_ks";

/// Network configuration of one connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetPlan {
    /// Adapter name.
    pub iface: String,
    /// Adapter index (Windows commands).
    pub if_index: u32,
    /// Our tunnel address.
    pub addr: Ipv4Addr,
    /// Gateway tunnel address (DNS server).
    pub dns: Ipv4Addr,
    /// IPv4 routes into the tunnel.
    pub routes: Vec<Cidr4>,
    /// Full tunnel: capture all DNS and block IPv6.
    pub full: bool,
    /// The web shield's local DNS filter owns the system resolver (Windows
    /// NRPT `.` → 127.0.0.1) and forwards to [`NetPlan::dns`] itself: do not
    /// add a competing `.` rule (ADR-0013).
    #[serde(default)]
    pub dns_local: bool,
}

/// Kill-switch configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KillSwitch {
    /// Tunnel adapter name (always allowed).
    pub iface: String,
    /// Gateway endpoint (always allowed).
    pub endpoint: SocketAddr,
    /// Keep the local network reachable.
    pub allow_lan: bool,
}

/// One command line.
pub type Cmd = Vec<String>;

fn cmd(parts: &[&str]) -> Cmd {
    parts.iter().map(|s| (*s).to_owned()).collect()
}

fn check_iface(name: &str) -> io::Result<()> {
    if name.is_empty()
        || name.len() > 32
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b' ')
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "adapter name"));
    }
    Ok(())
}

// ---------------------------------------------------------------- Linux

/// `ip` commands that configure the adapter and routes.
pub fn linux_up(plan: &NetPlan) -> Vec<Cmd> {
    let a = plan.addr.to_string();
    let i = plan.iface.as_str();
    let mut v = vec![
        cmd(&["ip", "addr", "replace", &format!("{a}/32"), "dev", i]),
        cmd(&["ip", "link", "set", i, "up", "mtu", "1420"]),
    ];
    for r in &plan.routes {
        v.push(cmd(&[
            "ip",
            "route",
            "replace",
            &r.to_string(),
            "dev",
            i,
            "src",
            &a,
        ]));
    }
    if plan.full {
        for r in ["::/1", "8000::/1"] {
            v.push(cmd(&[
                "ip",
                "-6",
                "route",
                "replace",
                "unreachable",
                r,
                "metric",
                "1",
            ]));
        }
    }
    v
}

/// Commands that undo [`linux_up`] (errors are ignored by the runner: the
/// adapter may already be gone, which removes its routes).
pub fn linux_down(plan: &NetPlan) -> Vec<Cmd> {
    let mut v: Vec<Cmd> = plan
        .routes
        .iter()
        .map(|r| cmd(&["ip", "route", "del", &r.to_string(), "dev", &plan.iface]))
        .collect();
    if plan.full {
        for r in ["::/1", "8000::/1"] {
            v.push(cmd(&[
                "ip",
                "-6",
                "route",
                "del",
                "unreachable",
                r,
                "metric",
                "1",
            ]));
        }
    }
    v
}

/// `resolvectl` commands for the tunnel's DNS.
pub fn linux_resolvectl(plan: &NetPlan) -> Vec<Cmd> {
    let domain = if plan.full {
        "~.".to_owned()
    } else {
        format!("~{TEST_DOMAIN}")
    };
    vec![
        cmd(&["resolvectl", "dns", &plan.iface, &plan.dns.to_string()]),
        cmd(&["resolvectl", "domain", &plan.iface, &domain]),
        cmd(&[
            "resolvectl",
            "default-route",
            &plan.iface,
            if plan.full { "yes" } else { "no" },
        ]),
    ]
}

fn nft_set(nets: &[String]) -> String {
    format!("{{ {} }}", nets.join(", "))
}

/// nftables script of the kill switch (idempotent: replaces the table).
///
/// # Errors
/// Invalid adapter name.
pub fn linux_killswitch(ks: &KillSwitch) -> io::Result<String> {
    check_iface(&ks.iface)?;
    let ep = match ks.endpoint.ip() {
        IpAddr::V4(ip) => format!("ip daddr {ip} udp dport {} accept", ks.endpoint.port()),
        IpAddr::V6(ip) => format!("ip6 daddr {ip} udp dport {} accept", ks.endpoint.port()),
    };
    let lan = if ks.allow_lan {
        let v4: Vec<String> = local_networks().iter().map(ToString::to_string).collect();
        format!(
            "    ip daddr {} accept\n    ip6 daddr {{ fe80::/10, ff00::/8, fc00::/7 }} accept\n",
            nft_set(&v4)
        )
    } else {
        String::new()
    };
    Ok(format!(
        "add table inet {NFT_TABLE}
delete table inet {NFT_TABLE}
table inet {NFT_TABLE} {{
  chain out {{
    type filter hook output priority -10; policy drop;
    oifname \"lo\" accept
    oifname \"{iface}\" accept
    {ep}
    udp sport 68 udp dport 67 accept
    udp sport 546 udp dport 547 accept
    icmpv6 type {{ nd-router-solicit, nd-neighbor-solicit, nd-neighbor-advert }} accept
{lan}    meta l4proto tcp reject with tcp reset
    reject with icmpx type admin-prohibited
  }}
}}
",
        iface = ks.iface
    ))
}

// -------------------------------------------------------------- Windows

/// Quote for a PowerShell single-quoted string literal.
pub fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn ps_list<T: ToString>(v: &[T]) -> String {
    v.iter()
        .map(|x| ps_quote(&x.to_string()))
        .collect::<Vec<_>>()
        .join(",")
}

/// PowerShell that configures address, routes and DNS.
pub fn windows_up(plan: &NetPlan) -> String {
    let i = plan.if_index;
    let mut s = format!(
        "Get-NetIPAddress -InterfaceIndex {i} -AddressFamily IPv4 -EA SilentlyContinue | Remove-NetIPAddress -Confirm:$false -EA SilentlyContinue; \
         Set-NetIPInterface -InterfaceIndex {i} -AddressFamily IPv4 -DadTransmits 0 -EA SilentlyContinue; \
         New-NetIPAddress -InterfaceIndex {i} -IPAddress {a} -PrefixLength 32 -PolicyStore ActiveStore | Out-Null; \
         for ($n = 0; $n -lt 50 -and (Get-NetIPAddress -InterfaceIndex {i} -IPAddress {a} -EA SilentlyContinue).AddressState -ne 'Preferred'; $n++) {{ Start-Sleep -Milliseconds 100 }}; \
         Set-NetIPInterface -InterfaceIndex {i} -InterfaceMetric 1 -NlMtuBytes 1420; \
         foreach ($p in @({routes})) {{ New-NetRoute -InterfaceIndex {i} -DestinationPrefix $p -NextHop 0.0.0.0 -RouteMetric 0 -PolicyStore ActiveStore | Out-Null }}; \
         Set-DnsClientServerAddress -InterfaceIndex {i} -ServerAddresses {dns}; ",
        a = plan.addr,
        routes = ps_list(&plan.routes),
        dns = ps_quote(&plan.dns.to_string()),
    );
    let ns = if plan.full {
        ".".to_owned()
    } else {
        format!(".{TEST_DOMAIN}")
    };
    // With the local filter in charge, it forwards everything to the
    // gateway itself; a `.` rule here would bypass it.
    let _ = write!(
        s,
        "Get-DnsClientNrptRule | Where-Object Comment -eq {tag} | Remove-DnsClientNrptRule -Force; ",
        tag = ps_quote(TAG)
    );
    if !(plan.full && plan.dns_local) {
        let _ = write!(
            s,
            "Add-DnsClientNrptRule -Namespace {ns} -NameServers {dns} -Comment {tag}; ",
            tag = ps_quote(TAG),
            ns = ps_quote(&ns),
            dns = ps_quote(&plan.dns.to_string()),
        );
    }
    if plan.full {
        let _ = write!(
            s,
            "foreach ($p in @('::/1','8000::/1')) {{ New-NetRoute -InterfaceIndex {i} -DestinationPrefix $p -NextHop :: -RouteMetric 0 -PolicyStore ActiveStore -EA SilentlyContinue | Out-Null }}; "
        );
    }
    s.push_str("Clear-DnsClientCache");
    s
}

/// PowerShell that undoes [`windows_up`] (also used by uninstall with
/// `if_index = None`: then only NRPT and the kill switch are cleared).
pub fn windows_down(if_index: Option<u32>) -> String {
    let mut s = format!(
        "Get-DnsClientNrptRule | Where-Object Comment -eq {tag} | Remove-DnsClientNrptRule -Force; ",
        tag = ps_quote(TAG)
    );
    if let Some(i) = if_index {
        let _ = write!(
            s,
            "Get-NetRoute -InterfaceIndex {i} -PolicyStore ActiveStore -EA SilentlyContinue | Remove-NetRoute -Confirm:$false -EA SilentlyContinue; \
             Set-DnsClientServerAddress -InterfaceIndex {i} -ResetServerAddresses -EA SilentlyContinue; "
        );
    }
    s.push_str("Clear-DnsClientCache");
    s
}

/// Remote IPv4 ranges the kill switch blocks on non-tunnel adapters.
pub fn blocked_v4(ks: &KillSwitch) -> Vec<Cidr4> {
    let mut keep = vec![Cidr4::new(Ipv4Addr::BROADCAST, 32)];
    if let IpAddr::V4(ip) = ks.endpoint.ip() {
        keep.push(Cidr4::new(ip, 32));
    }
    if ks.allow_lan {
        keep.extend(local_networks());
    }
    keep.push(Cidr4::new(Ipv4Addr::LOCALHOST, 8));
    subtract(&[Cidr4::ALL], &keep)
}

/// PowerShell that turns the kill switch on. It prints the previous
/// `DefaultOutboundAction` of each profile as JSON (to restore later).
///
/// Block rules override every allow rule in Windows Firewall, so other
/// applications' outbound allow rules cannot bypass them. They are bound to
/// every visible adapter except the tunnel; hidden adapters and adapters added
/// later are covered by the
/// default outbound action `Block` (plus allow rules for the tunnel).
///
/// # Errors
/// Invalid adapter name.
pub fn windows_killswitch_on(ks: &KillSwitch) -> io::Result<String> {
    check_iface(&ks.iface)?;
    let tag = ps_quote(TAG);
    let tun = ps_quote(&ks.iface);
    let v4 = ps_list(&blocked_v4(ks));
    let v6 = if ks.allow_lan {
        // Everything except link-local, multicast and ULA.
        "'::-fbff:ffff:ffff:ffff:ffff:ffff:ffff:ffff','fe00::-fe7f:ffff:ffff:ffff:ffff:ffff:ffff:ffff','fec0::-feff:ffff:ffff:ffff:ffff:ffff:ffff:ffff'".to_owned()
    } else {
        "'::/0'".to_owned()
    };
    let ep_v6 = match ks.endpoint.ip() {
        IpAddr::V6(ip) => format!(
            "New-NetFirewallRule -Group $g -DisplayName ($g+': endpoint') -Direction Outbound -Action Allow -Protocol UDP -RemoteAddress {} -RemotePort {} | Out-Null; ",
            ps_quote(&ip.to_string()),
            ks.endpoint.port()
        ),
        IpAddr::V4(_) => String::new(),
    };
    Ok(format!(
        "$g={tag}; \
         $prev = Get-NetFirewallProfile | ForEach-Object {{ @{{ name=[string]$_.Name; outbound=[string]$_.DefaultOutboundAction }} }}; \
         try {{ \
         Remove-NetFirewallRule -Group $g -EA SilentlyContinue; \
         $others = @(Get-NetIPInterface -ConnectionState Connected | Where-Object {{ $_.InterfaceAlias -ne {tun} -and $_.InterfaceAlias -notlike 'Loopback*' }} | ForEach-Object {{ $_.InterfaceAlias }} | Sort-Object -Unique); \
         $covered = 0; \
         foreach ($a in $others) {{ \
           try {{ \
             $e = [WildcardPattern]::Escape($a); \
             New-NetFirewallRule -Group $g -DisplayName ($g+': block IPv4 outside tunnel ('+$a+')') -Direction Outbound -Action Block -InterfaceAlias $e -RemoteAddress @({v4}) | Out-Null; \
             New-NetFirewallRule -Group $g -DisplayName ($g+': block IPv6 outside tunnel ('+$a+')') -Direction Outbound -Action Block -InterfaceAlias $e -RemoteAddress @({v6}) | Out-Null; \
             $covered++ \
           }} catch {{ Write-Warning ('kill switch: no rule for adapter '+$a+': '+$_) }} }}; \
         if ($others.Count -gt 0 -and $covered -eq 0) {{ throw 'kill switch: no network adapter could be covered' }}; \
         New-NetFirewallRule -Group $g -DisplayName ($g+': tunnel') -Direction Outbound -Action Allow -InterfaceAlias {tun} | Out-Null; \
         New-NetFirewallRule -Group $g -DisplayName ($g+': endpoint') -Direction Outbound -Action Allow -Protocol UDP -RemoteAddress {ep} -RemotePort {port} | Out-Null; \
         {ep_v6}\
         New-NetFirewallRule -Group $g -DisplayName ($g+': DHCP') -Direction Outbound -Action Allow -Protocol UDP -LocalPort 68 -RemotePort 67 | Out-Null; \
         New-NetFirewallRule -Group $g -DisplayName ($g+': DHCPv6') -Direction Outbound -Action Allow -Protocol UDP -LocalPort 546 -RemotePort 547 | Out-Null; \
         Set-NetFirewallProfile -All -Enabled True -DefaultOutboundAction Block \
         }} catch {{ \
           Remove-NetFirewallRule -Group $g -EA SilentlyContinue; \
           foreach ($p in $prev) {{ Set-NetFirewallProfile -Name $p.name -DefaultOutboundAction $p.outbound -EA SilentlyContinue }}; \
           throw }}; \
         $prev | ConvertTo-Json -Compress",
        ep = ps_quote(&ks.endpoint.ip().to_string()),
        port = ks.endpoint.port(),
    ))
}

/// PowerShell that turns the kill switch off and restores the saved
/// outbound defaults (normalised: nothing from storage reaches the command
/// line verbatim). Without saved values `NotConfigured` (Allow) is restored.
pub fn windows_killswitch_off(previous: &[(String, String)]) -> String {
    let mut s = format!(
        "Remove-NetFirewallRule -Group {} -EA SilentlyContinue; ",
        ps_quote(TAG)
    );
    for name in ["Domain", "Private", "Public"] {
        let v = previous
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map_or("NotConfigured", |(_, v)| {
                if v.eq_ignore_ascii_case("Block") {
                    "Block"
                } else if v.eq_ignore_ascii_case("Allow") {
                    "Allow"
                } else {
                    "NotConfigured"
                }
            });
        let _ = write!(
            s,
            "Set-NetFirewallProfile -Name {name} -DefaultOutboundAction {v}; "
        );
    }
    s.truncate(s.trim_end_matches([' ', ';']).len());
    s
}

/// Parse the JSON printed by [`windows_killswitch_on`].
pub fn parse_previous(json: &str) -> Vec<(String, String)> {
    let v: serde_json::Value = serde_json::from_str(json.trim()).unwrap_or_default();
    let items = match v {
        serde_json::Value::Array(a) => a,
        o @ serde_json::Value::Object(_) => vec![o],
        _ => Vec::new(),
    };
    items
        .iter()
        .filter_map(|o| {
            Some((
                o["name"].as_str()?.to_owned(),
                o["outbound"].as_str()?.to_owned(),
            ))
        })
        .collect()
}

// --------------------------------------------------------------- runners

fn run_cmd(c: &Cmd) -> io::Result<()> {
    let out = std::process::Command::new(&c[0]).args(&c[1..]).output()?;
    if out.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{}: {}",
            c.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

/// Run a PowerShell script (Windows); returns stdout.
///
/// # Errors
/// Non-zero exit (stderr in the message).
pub fn powershell(script: &str) -> io::Result<String> {
    let out = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
        ])
        .arg(format!("$ErrorActionPreference='Stop'; {script}"))
        .output()?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(io::Error::other(
            String::from_utf8_lossy(&out.stderr)
                .trim()
                .chars()
                .take(400)
                .collect::<String>(),
        ))
    }
}

fn pipe_to(cmd: &str, args: &[&str], input: &str) -> io::Result<()> {
    use std::io::Write;
    let mut child = std::process::Command::new(cmd)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("stdin"))?
        .write_all(input.as_bytes())?;
    let out = child.wait_with_output()?;
    if out.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{cmd}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

/// How DNS was configured on Linux (to revert it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DnsState {
    /// systemd-resolved per-link settings (vanish with the adapter).
    Resolved,
    /// `/etc/resolv.conf` was replaced; the original is kept here.
    ResolvConf(String),
    /// Nothing changed.
    Untouched,
}

const RESOLV: &str = "/etc/resolv.conf";

/// Whether a resolv.conf hands queries to systemd-resolved (its stub
/// listener). Only then is `resolvectl` the right tool: inside a network
/// namespace with its own resolv.conf it would reconfigure the host's
/// resolver instead.
pub fn uses_resolved(resolv_conf: &str) -> bool {
    resolv_conf.lines().any(|l| {
        let mut w = l.split_whitespace();
        w.next() == Some("nameserver") && matches!(w.next(), Some("127.0.0.53" | "127.0.0.54"))
    })
}

/// Apply a plan.
///
/// # Errors
/// The first failing command (already applied steps stay; call [`revert`]).
pub fn apply(plan: &NetPlan) -> io::Result<DnsState> {
    check_iface(&plan.iface)?;
    if cfg!(windows) {
        powershell(&windows_up(plan))?;
        return Ok(DnsState::Untouched);
    }
    for c in linux_up(plan) {
        // The IPv6 blackhole fails on hosts without IPv6, which is fine.
        if c.get(1).is_some_and(|a| a == "-6") {
            let _ = run_cmd(&c);
        } else {
            run_cmd(&c)?;
        }
    }
    let old = std::fs::read_to_string(RESOLV).unwrap_or_default();
    if uses_resolved(&old) && linux_resolvectl(plan).iter().all(|c| run_cmd(c).is_ok()) {
        return Ok(DnsState::Resolved);
    }
    if !plan.full {
        return Ok(DnsState::Untouched);
    }
    std::fs::write(
        RESOLV,
        format!(
            "# SecureShield VPN (original restored on disconnect)\nnameserver {}\n",
            plan.dns
        ),
    )?;
    Ok(DnsState::ResolvConf(old))
}

/// Revert a plan (best effort; every step runs).
pub fn revert(plan: &NetPlan, dns: &DnsState) {
    if cfg!(windows) {
        let _ = powershell(&windows_down(Some(plan.if_index)));
        return;
    }
    for c in linux_down(plan) {
        let _ = run_cmd(&c);
    }
    if let DnsState::ResolvConf(old) = dns {
        let _ = std::fs::write(RESOLV, old);
    }
}

/// Turn the kill switch on. Returns the state to pass to
/// [`killswitch_off`] (Windows: previous profile defaults, JSON).
///
/// # Errors
/// Command errors.
pub fn killswitch_on(ks: &KillSwitch) -> io::Result<String> {
    if cfg!(windows) {
        let out = powershell(&windows_killswitch_on(ks)?)?;
        Ok(out.lines().last().unwrap_or_default().trim().to_owned())
    } else {
        pipe_to("nft", &["-f", "-"], &linux_killswitch(ks)?)?;
        Ok(String::new())
    }
}

/// Turn the kill switch off.
///
/// # Errors
/// Command errors.
pub fn killswitch_off(saved: &str) -> io::Result<()> {
    if cfg!(windows) {
        powershell(&windows_killswitch_off(&parse_previous(saved)))?;
    } else {
        pipe_to(
            "nft",
            &["-f", "-"],
            &format!("add table inet {NFT_TABLE}\ndelete table inet {NFT_TABLE}\n"),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(full: bool) -> NetPlan {
        NetPlan {
            iface: "ssvpn0".into(),
            if_index: 42,
            addr: Ipv4Addr::new(100, 96, 1, 2),
            dns: Ipv4Addr::new(100, 96, 0, 1),
            routes: vec![
                "0.0.0.0/1".parse().unwrap(),
                "100.96.0.0/16".parse().unwrap(),
            ],
            full,
            dns_local: false,
        }
    }

    fn ks(lan: bool) -> KillSwitch {
        KillSwitch {
            iface: "ssvpn0".into(),
            endpoint: "203.0.113.7:51821".parse().unwrap(),
            allow_lan: lan,
        }
    }

    #[test]
    fn linux_commands() {
        let up = linux_up(&plan(true));
        assert_eq!(up[0].join(" "), "ip addr replace 100.96.1.2/32 dev ssvpn0");
        assert!(up
            .iter()
            .any(|c| c.join(" ") == "ip route replace 0.0.0.0/1 dev ssvpn0 src 100.96.1.2"));
        assert!(up.iter().any(|c| c.join(" ").contains("unreachable ::/1")));
        assert!(!linux_up(&plan(false))
            .iter()
            .any(|c| c.join(" ").contains("::/1")));
        assert_eq!(linux_down(&plan(true)).len(), 4);
        assert_eq!(
            linux_resolvectl(&plan(true))[1].join(" "),
            "resolvectl domain ssvpn0 ~."
        );
        assert!(uses_resolved("# x\nnameserver 127.0.0.53\noptions edns0\n"));
        assert!(!uses_resolved(
            "nameserver 10.200.2.2\n# nameserver 127.0.0.53\n"
        ));
        assert_eq!(
            linux_resolvectl(&plan(true))[1].join(" "),
            "resolvectl domain ssvpn0 ~."
        );
        assert_eq!(
            linux_resolvectl(&plan(false))[1].join(" "),
            "resolvectl domain ssvpn0 ~secureshield.test"
        );
    }

    #[test]
    fn linux_killswitch_rules() {
        let r = linux_killswitch(&ks(false)).unwrap();
        assert!(r.contains("policy drop"));
        assert!(r.contains("oifname \"ssvpn0\" accept"));
        assert!(r.contains("ip daddr 203.0.113.7 udp dport 51821 accept"));
        assert!(!r.contains("192.168.0.0/16"));
        assert!(linux_killswitch(&ks(true))
            .unwrap()
            .contains("192.168.0.0/16"));
        let bad = KillSwitch {
            iface: "x\"; flush ruleset".into(),
            ..ks(false)
        };
        assert!(linux_killswitch(&bad).is_err());
    }

    #[test]
    fn windows_scripts() {
        let up = windows_up(&plan(true));
        assert!(up.contains("-IPAddress 100.96.1.2 -PrefixLength 32"));
        assert!(up.contains("'0.0.0.0/1','100.96.0.0/16'"));
        assert!(up.contains("-Namespace '.' -NameServers '100.96.0.1'"));
        assert!(up.contains("'::/1','8000::/1'"));
        let inc = windows_up(&plan(false));
        assert!(inc.contains("-Namespace '.secureshield.test'"));
        assert!(!inc.contains("8000::/1"));
        let local = windows_up(&NetPlan {
            dns_local: true,
            ..plan(true)
        });
        assert!(
            local.contains("Remove-DnsClientNrptRule") && !local.contains("Add-DnsClientNrptRule")
        );
        let local_inc = windows_up(&NetPlan {
            dns_local: true,
            ..plan(false)
        });
        assert!(local_inc.contains("-Namespace '.secureshield.test'"));
        assert!(windows_down(Some(42)).contains("-InterfaceIndex 42"));
        assert!(!windows_down(None).contains("InterfaceIndex"));
    }

    #[test]
    fn windows_killswitch_blocks_everything_but_endpoint_and_lan() {
        let b = blocked_v4(&ks(false));
        let ep = Ipv4Addr::new(203, 0, 113, 7);
        assert!(b.iter().all(|n| !n.contains(ep)));
        assert!(b.iter().any(|n| n.contains(Ipv4Addr::new(192, 168, 1, 1))));
        assert!(b.iter().any(|n| n.contains(Ipv4Addr::new(8, 8, 8, 8))));
        let lan = blocked_v4(&ks(true));
        assert!(lan
            .iter()
            .all(|n| !n.contains(Ipv4Addr::new(192, 168, 1, 1))));
        let s = windows_killswitch_on(&ks(true)).unwrap();
        assert!(s.contains("-Action Block -InterfaceAlias $e"));
        assert!(s.contains("-DefaultOutboundAction Block"));
        assert!(s.contains("-RemoteAddress '203.0.113.7' -RemotePort 51821"));
        assert!(s.ends_with("ConvertTo-Json -Compress"));
        assert!(windows_killswitch_on(&KillSwitch {
            iface: "a'b".into(),
            ..ks(true)
        })
        .is_err());
    }

    #[test]
    fn killswitch_off_restores_normalised_values() {
        let prev = parse_previous(
            r#"[{"name":"Domain","outbound":"Allow"},{"name":"Private","outbound":"Block"},{"name":"Public","outbound":"evil; rm"}]"#,
        );
        assert_eq!(prev.len(), 3);
        let s = windows_killswitch_off(&prev);
        assert!(s.contains("-Name Domain -DefaultOutboundAction Allow"));
        assert!(s.contains("-Name Private -DefaultOutboundAction Block"));
        assert!(s.contains("-Name Public -DefaultOutboundAction NotConfigured"));
        assert!(!s.contains("evil"));
        assert!(windows_killswitch_off(&[])
            .contains("-Name Public -DefaultOutboundAction NotConfigured"));
        assert_eq!(
            parse_previous(r#"{"name":"Public","outbound":"Allow"}"#).len(),
            1
        );
        assert_eq!(parse_previous("garbage"), vec![]);
    }

    #[test]
    fn plan_roundtrips() {
        let p = plan(true);
        let j = serde_json::to_string(&p).unwrap();
        assert_eq!(serde_json::from_str::<NetPlan>(&j).unwrap(), p);
    }
}
