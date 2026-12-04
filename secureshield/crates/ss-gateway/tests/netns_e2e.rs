//! End-to-end VPN test through real kernel networking (Linux, root).
//!
//! ```text
//!  ns ssc (client)            ns ssg (gateway)                ns ssi ("internet")
//!  10.200.1.2 c0 ─────────── g0 10.200.1.1   g1 10.200.2.1 ─── i0 10.200.2.2
//!  TUN "SecureShield"         ss-gateway --nat g1             whoami :9999, DNS :53
//! ```
//!
//! Checks: exit address changes, DNS goes through the tunnel (leak test),
//! split include/exclude, and the kill switch blocks traffic when the tunnel
//! is gone. Enable with `SS_NETNS_TESTS=1` (needs `CAP_NET_ADMIN`/`CAP_SYS_ADMIN`).
//! The test re-executes its own binary inside the namespaces
//! (`SS_NETNS_ROLE=client|internet`).

use ss_vpn::cidr::{SplitConfig, SplitMode};
use ss_vpn::directory::demo_gateways;
use ss_vpn::keys::KeyPair;
use ss_vpn::leaktest;
use ss_vpn::os::{self, KillSwitch};
use ss_vpn::packet;
use ss_vpn::session::{ConnectRequest, Session, IFACE};
use std::io::{BufRead, BufReader};
use std::net::{Ipv4Addr, UdpSocket};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

const INTERNET: &str = "10.200.2.2:9999";
const CLIENT_LAN: &str = "10.200.1.2";
const GW_OUTER: &str = "10.200.2.1";

fn sh(args: &[&str]) {
    let st = Command::new(args[0]).args(&args[1..]).status().unwrap();
    assert!(st.success(), "{}", args.join(" "));
}

struct Topology {
    children: Vec<Child>,
}

impl Topology {
    fn new() -> Self {
        let _ = Self::cleanup();
        for ns in ["ssc", "ssg", "ssi"] {
            sh(&["ip", "netns", "add", ns]);
            sh(&["ip", "-n", ns, "link", "set", "lo", "up"]);
        }
        sh(&[
            "ip", "link", "add", "c0", "netns", "ssc", "type", "veth", "peer", "name", "g0",
            "netns", "ssg",
        ]);
        sh(&[
            "ip", "link", "add", "g1", "netns", "ssg", "type", "veth", "peer", "name", "i0",
            "netns", "ssi",
        ]);
        for (ns, dev, addr) in [
            ("ssc", "c0", "10.200.1.2/24"),
            ("ssg", "g0", "10.200.1.1/24"),
            ("ssg", "g1", "10.200.2.1/24"),
            ("ssi", "i0", "10.200.2.2/24"),
        ] {
            sh(&["ip", "-n", ns, "addr", "add", addr, "dev", dev]);
            sh(&["ip", "-n", ns, "link", "set", dev, "up"]);
        }
        sh(&[
            "ip",
            "-n",
            "ssc",
            "route",
            "add",
            "default",
            "via",
            "10.200.1.1",
        ]);
        sh(&[
            "ip",
            "-n",
            "ssi",
            "route",
            "add",
            "10.200.1.0/24",
            "via",
            "10.200.2.1",
        ]);
        sh(&[
            "ip",
            "netns",
            "exec",
            "ssg",
            "sysctl",
            "-qw",
            "net.ipv4.ip_forward=1",
        ]);
        std::fs::create_dir_all("/etc/netns/ssc").unwrap();
        std::fs::write("/etc/netns/ssc/resolv.conf", "nameserver 10.200.2.2\n").unwrap();
        Self {
            children: Vec::new(),
        }
    }

    fn cleanup() -> std::io::Result<()> {
        for ns in ["ssc", "ssg", "ssi"] {
            let _ = Command::new("ip")
                .args(["netns", "del", ns])
                .stderr(Stdio::null())
                .status();
        }
        std::fs::remove_dir_all("/etc/netns/ssc")
    }

    fn spawn(&mut self, ns: &str, cmd: &str, args: &[&str], ready: &str) {
        let mut c = Command::new("ip")
            .args(["netns", "exec", ns, cmd])
            .args(args)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(c.stdout.take().unwrap()).lines();
        loop {
            let l = lines.next().expect("process exited").unwrap();
            eprintln!("[{ns}] {l}");
            if l.contains(ready) {
                break;
            }
        }
        std::thread::spawn(move || lines.for_each(drop));
        self.children.push(c);
    }
}

impl Drop for Topology {
    fn drop(&mut self) {
        for c in &mut self.children {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = Self::cleanup();
    }
}

fn role() -> Option<String> {
    std::env::var("SS_NETNS_ROLE").ok()
}

#[test]
fn vpn_end_to_end_in_network_namespaces() {
    if std::env::var_os("SS_NETNS_TESTS").is_none() || role().is_some() {
        return;
    }
    let me = std::env::current_exe().unwrap();
    let me = me.to_str().unwrap();
    let mut t = Topology::new();
    t.spawn(
        "ssi",
        "env",
        &[
            "SS_NETNS_ROLE=internet",
            me,
            "--exact",
            "role_internet",
            "--nocapture",
            "--test-threads=1",
        ],
        "internet ready",
    );
    t.spawn(
        "ssg",
        env!("CARGO_BIN_EXE_ss-gateway"),
        &[
            "--demo",
            "1",
            "--bind",
            "10.200.1.1",
            "--nat",
            "g1",
            "--upstream-dns",
            "10.200.2.2:53",
        ],
        "ready",
    );
    let st = Command::new("ip")
        .args(["netns", "exec", "ssc", "env", "SS_NETNS_ROLE=client", me])
        .args(["--exact", "role_client", "--nocapture", "--test-threads=1"])
        .status()
        .unwrap();
    assert!(st.success(), "client checks failed");
}

/// "Internet" side: reports the source address it sees; resolves every name
/// to 192.0.2.53.
#[test]
fn role_internet() {
    if role().as_deref() != Some("internet") {
        return;
    }
    let dns = UdpSocket::bind("10.200.2.2:53").unwrap();
    std::thread::spawn(move || {
        let mut b = [0u8; 1500];
        while let Ok((n, from)) = dns.recv_from(&mut b) {
            if let Some(q) = packet::parse_dns_query(&b[..n]) {
                let a = packet::dns_answer(&b[..n], &q, Some(Ipv4Addr::new(192, 0, 2, 53)), 0);
                let _ = dns.send_to(&a, from);
            }
        }
    });
    let s = UdpSocket::bind(INTERNET).unwrap();
    println!("internet ready");
    let mut b = [0u8; 64];
    while let Ok((_, from)) = s.recv_from(&mut b) {
        let _ = s.send_to(from.ip().to_string().as_bytes(), from);
    }
}

/// Source address the internet sees, or `None` if unreachable.
fn exit_ip() -> Option<String> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.set_read_timeout(Some(Duration::from_millis(700))).ok()?;
    let mut b = [0u8; 64];
    for _ in 0..3 {
        if s.send_to(b"?", INTERNET).is_err() {
            continue;
        }
        if let Ok(n) = s.recv(&mut b) {
            return Some(String::from_utf8_lossy(&b[..n]).into_owned());
        }
    }
    None
}

fn connect(split: SplitConfig) -> Session {
    Session::connect(&ConnectRequest {
        gateway: demo_gateways("10.200.1.1").remove(0),
        key: KeyPair::generate().unwrap(),
        split,
        iface: IFACE.into(),
        driver: None,
        timeout: Duration::from_secs(5),
        dns_local: false,
        stealth: false,
    })
    .expect("connect")
}

#[test]
fn role_client() {
    if role().as_deref() != Some("client") {
        return;
    }
    let resolv = std::fs::read_to_string("/etc/resolv.conf").unwrap();
    assert_eq!(exit_ip().as_deref(), Some(CLIENT_LAN), "baseline: direct");

    // Full tunnel.
    let s = connect(SplitConfig {
        mode: SplitMode::All,
        allow_lan: false,
    });
    assert_eq!(
        exit_ip().as_deref(),
        Some(GW_OUTER),
        "exit address is the gateway's"
    );
    let r = leaktest::run(s.gateway_ip, s.tunnel_ip);
    assert!(r.passed(), "leak test: {r:?}");
    assert_eq!(r.outer_ip.as_deref(), Some(CLIENT_LAN));
    // Other names are forwarded by the gateway to its upstream resolver.
    let a: Vec<_> = std::net::ToSocketAddrs::to_socket_addrs(&("example.com", 0))
        .unwrap()
        .collect();
    assert!(
        a.iter().any(|x| x.ip() == Ipv4Addr::new(192, 0, 2, 53)),
        "{a:?}"
    );

    // Kill switch: traffic still flows through the tunnel ...
    let ks = KillSwitch {
        iface: IFACE.into(),
        endpoint: s.endpoint,
        allow_lan: false,
    };
    let saved = os::killswitch_on(&ks).unwrap();
    assert_eq!(
        exit_ip().as_deref(),
        Some(GW_OUTER),
        "tunnel allowed by kill switch"
    );
    // ... and nothing leaves when the tunnel is gone.
    s.disconnect();
    assert_eq!(exit_ip(), None, "kill switch blocks direct traffic");
    os::killswitch_off(&saved).unwrap();
    assert_eq!(
        exit_ip().as_deref(),
        Some(CLIENT_LAN),
        "direct again after kill switch off"
    );
    assert_eq!(
        std::fs::read_to_string("/etc/resolv.conf").unwrap(),
        resolv,
        "DNS restored"
    );

    // Split include: only listed networks use the tunnel.
    let s = connect(SplitConfig {
        mode: SplitMode::Include(vec!["10.200.2.2/32".into()]),
        allow_lan: true,
    });
    assert_eq!(
        exit_ip().as_deref(),
        Some(GW_OUTER),
        "included network via tunnel"
    );
    assert_eq!(
        std::fs::read_to_string("/etc/resolv.conf").unwrap(),
        resolv,
        "include mode keeps DNS"
    );
    s.disconnect();

    // Split exclude: listed networks bypass the tunnel.
    let s = connect(SplitConfig {
        mode: SplitMode::Exclude(vec!["10.200.2.0/24".into()]),
        allow_lan: false,
    });
    assert_eq!(
        exit_ip().as_deref(),
        Some(CLIENT_LAN),
        "excluded network direct"
    );
    assert!(leaktest::run(s.gateway_ip, s.tunnel_ip).tunnel_ok);
    s.disconnect();
    assert_eq!(exit_ip().as_deref(), Some(CLIENT_LAN));
    println!("client checks passed");
}
