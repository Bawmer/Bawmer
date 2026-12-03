//! Leak tests run on the client through the operating system's own network
//! stack (so they test the real routes, DNS settings and kill switch):
//!
//! * **Exit address** — the gateway's leak-test service reports the address
//!   the tunnel arrived from and the tunnel address it carried.
//! * **DNS** — a unique name under [`TEST_DOMAIN`] is resolved with the
//!   system resolver; the gateway confirms it saw that query inside the tunnel.
//!   A query that leaked to another resolver never reaches the gateway.

use crate::gateway::{LEAKTEST_PORT, TEST_DOMAIN};
use std::io;
use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::Duration;

/// Leak-test result.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LeakReport {
    /// The gateway answered through the tunnel.
    pub tunnel_ok: bool,
    /// Gateway id that answered.
    pub gateway: Option<String>,
    /// Tunnel address the gateway saw.
    pub tunnel_ip: Option<String>,
    /// Address the encrypted packets arrived from (this device's public
    /// address as seen by the gateway).
    #[serde(default)]
    pub outer_ip: Option<String>,
    /// The system resolver's query reached the gateway through the tunnel
    /// (also `true` when the check does not apply, see `dns_checked`).
    pub dns_ok: bool,
    /// The DNS check ran. It is skipped with an include list where the OS
    /// has no per-domain DNS routing: DNS then deliberately stays outside.
    #[serde(default)]
    pub dns_checked: bool,
    /// What went wrong, if anything.
    pub problems: Vec<String>,
}

impl LeakReport {
    /// No leak found.
    pub fn passed(&self) -> bool {
        self.tunnel_ok && self.dns_ok && self.problems.is_empty()
    }
}

fn ask(gw: Ipv4Addr, msg: &str) -> io::Result<String> {
    let s = UdpSocket::bind("0.0.0.0:0")?;
    s.set_read_timeout(Some(Duration::from_millis(1500)))?;
    let to = SocketAddr::from((gw, LEAKTEST_PORT));
    let mut buf = [0u8; 512];
    for _ in 0..3 {
        s.send_to(msg.as_bytes(), to)?;
        if let Ok((n, from)) = s.recv_from(&mut buf) {
            if from == to {
                return Ok(String::from_utf8_lossy(&buf[..n]).into_owned());
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "no answer from the gateway",
    ))
}

fn field(s: &str, k: &str) -> Option<String> {
    s.split_whitespace()
        .find_map(|kv| kv.strip_prefix(&format!("{k}=")).map(str::to_owned))
}

/// Run both checks against the gateway at tunnel address `gw`; `expect_ip`
/// is this client's tunnel address.
pub fn run(gw: Ipv4Addr, expect_ip: Ipv4Addr) -> LeakReport {
    run_with(gw, expect_ip, true)
}

/// Like [`run`]; `check_dns = false` skips the DNS check.
pub fn run_with(gw: Ipv4Addr, expect_ip: Ipv4Addr, check_dns: bool) -> LeakReport {
    let mut r = LeakReport {
        tunnel_ok: false,
        gateway: None,
        tunnel_ip: None,
        outer_ip: None,
        dns_ok: !check_dns,
        dns_checked: check_dns,
        problems: Vec::new(),
    };
    match ask(gw, "whoami") {
        Ok(ans) => {
            r.gateway = field(&ans, "gw");
            r.tunnel_ip = field(&ans, "tun");
            r.outer_ip = field(&ans, "ip");
            r.tunnel_ok = r.tunnel_ip.as_deref() == Some(&expect_ip.to_string());
            if !r.tunnel_ok {
                r.problems.push(format!(
                    "gateway saw tunnel address {:?}, expected {expect_ip}",
                    r.tunnel_ip
                ));
            }
        }
        Err(e) => r
            .problems
            .push(format!("gateway not reachable through the tunnel: {e}")),
    }
    if !check_dns {
        return r;
    }
    let mut nonce = [0u8; 6];
    let _ = getrandom::getrandom(&mut nonce);
    let name = format!("leak-{}.{TEST_DOMAIN}", crate::keys::hex(&nonce));
    match (name.as_str(), 0u16).to_socket_addrs() {
        Ok(addrs) => {
            let addrs: Vec<_> = addrs.collect();
            if !addrs.iter().any(|a| a.ip() == std::net::IpAddr::V4(gw)) {
                r.problems.push(format!(
                    "DNS answer {addrs:?} did not come from the VPN resolver"
                ));
            }
        }
        Err(e) => r.problems.push(format!("system resolver failed: {e}")),
    }
    match ask(gw, &format!("dns? {name}")) {
        Ok(a) if a == "seen" => r.dns_ok = true,
        Ok(_) => r
            .problems
            .push("DNS query did not go through the tunnel (DNS leak)".into()),
        Err(e) => r.problems.push(format!("DNS check failed: {e}")),
    }
    r
}
