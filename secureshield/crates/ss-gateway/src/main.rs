//! `ss-gateway` — SecureShield demo VPN gateway (ADR-0012).
//!
//! ```text
//! ss-gateway --demo all                       # three demo gateways on 127.0.0.1:51821-51823
//! ss-gateway --demo 1 --bind 0.0.0.0 --nat eth0 --upstream-dns 1.1.1.1:53
//! ss-gateway --key-file gw.key --id home --subnet 100.100.0.0/16 --port 51820
//! ss-gateway --genkey                         # new secret key + public key
//! ss-gateway --print-directory 203.0.113.7    # demo directory JSON for that host
//! ss-gateway --key-file gw.key ... --stealth-port 443 --tls-cert c.pem --tls-key k.pem
//!                                             # plus the China mode TLS relay on :443
//! ```
//!
//! `--stealth-port` adds the TLS relay of China mode ([`ss_vpn::stealth`])
//! in front of the gateways. Without `--tls-cert` a self-signed certificate
//! for `--tls-name` is generated; its SHA-256 pin is printed for the
//! directory entry.
//!
//! Without `--nat` the gateway is a responder only: ICMP echo, DNS for
//! `secureshield.test` and the leak-test service on its `.1` address. With
//! `--nat <interface>` (Linux, root) other traffic leaves through a TUN adapter
//! and is masqueraded on `<interface>` by an nftables table that is removed
//! again on exit.

use clap::Parser;
use ss_vpn::cidr::Cidr4;
use ss_vpn::directory::{demo_gateways, demo_port, demo_seed};
use ss_vpn::gateway::{Gateway, GatewayConfig};
use ss_vpn::keys::{decode_key, encode_key, gateway_address, KeyPair};
use ss_vpn::tunnel::PacketIo;
use std::net::{IpAddr, SocketAddr};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[derive(Parser, Debug)]
#[command(name = "ss-gateway", version, about = "SecureShield demo VPN gateway")]
struct Args {
    /// Demo gateway to run: 1, 2, 3 or `all`.
    #[arg(long)]
    demo: Option<String>,
    /// Listen address.
    #[arg(long, default_value = "127.0.0.1", env = "SS_GW_BIND")]
    bind: IpAddr,
    /// Resolver for names outside secureshield.test (default: SERVFAIL).
    #[arg(long, env = "SS_GW_UPSTREAM_DNS")]
    upstream_dns: Option<SocketAddr>,
    /// Route client traffic to the internet via this interface (Linux, root).
    #[arg(long, env = "SS_GW_NAT")]
    nat: Option<String>,
    /// Custom gateway: file holding the base64 secret key.
    #[arg(long, requires_all = ["id", "subnet", "port"], conflicts_with = "demo")]
    key_file: Option<std::path::PathBuf>,
    /// Custom gateway id.
    #[arg(long)]
    id: Option<String>,
    /// Custom gateway tunnel network.
    #[arg(long)]
    subnet: Option<Cidr4>,
    /// Custom gateway UDP port.
    #[arg(long)]
    port: Option<u16>,
    /// Peer limit per gateway.
    #[arg(long, default_value_t = 256)]
    max_peers: usize,
    /// Print a new key pair and exit.
    #[arg(long, exclusive = true)]
    genkey: bool,
    /// Also serve the China mode TLS relay on this TCP port (normally 443).
    #[arg(long, env = "SS_GW_STEALTH_PORT")]
    stealth_port: Option<u16>,
    /// PEM certificate chain for the relay.
    #[arg(long, requires = "tls_key", env = "SS_GW_TLS_CERT")]
    tls_cert: Option<std::path::PathBuf>,
    /// PEM private key for the relay.
    #[arg(long, requires = "tls_cert", env = "SS_GW_TLS_KEY")]
    tls_key: Option<std::path::PathBuf>,
    /// Name in the self-signed relay certificate.
    #[arg(long, default_value = "localhost", env = "SS_GW_TLS_NAME")]
    tls_name: String,
    /// Print the demo directory for gateways at this host and exit.
    #[arg(long, exclusive = true, value_name = "HOST")]
    print_directory: Option<String>,
}

struct Spec {
    id: String,
    key: KeyPair,
    net: Cidr4,
    port: u16,
}

fn specs(a: &Args) -> Result<Vec<Spec>, String> {
    if let Some(path) = &a.key_file {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let secret = decode_key(text.trim()).map_err(|e| format!("{}: {e}", path.display()))?;
        return Ok(vec![Spec {
            id: a.id.clone().unwrap_or_default(),
            key: KeyPair::from_secret(secret),
            net: a.subnet.unwrap_or(Cidr4::ALL),
            port: a.port.unwrap_or(51820),
        }]);
    }
    let which: Vec<u8> = match a.demo.as_deref() {
        Some("all") => vec![1, 2, 3],
        Some(n @ ("1" | "2" | "3")) => vec![n.parse().unwrap_or(1)],
        Some(other) => return Err(format!("--demo: expected 1, 2, 3 or all, got {other}")),
        None => {
            return Err(
                "nothing to run: use --demo, --key-file, --genkey or --print-directory".into(),
            )
        }
    };
    let dir = demo_gateways("127.0.0.1");
    which
        .into_iter()
        .map(|n| {
            let g = &dir[usize::from(n - 1)];
            Ok(Spec {
                id: g.id.clone(),
                key: KeyPair::from_seed(&demo_seed(n)),
                net: g.net().map_err(|e| e.to_string())?,
                port: demo_port(n),
            })
        })
        .collect()
}

fn run(cmd: &str, args: &[&str]) -> Result<(), String> {
    let st = std::process::Command::new(cmd)
        .args(args)
        .status()
        .map_err(|e| format!("{cmd}: {e}"))?;
    if st.success() {
        Ok(())
    } else {
        Err(format!("{cmd} {} failed ({st})", args.join(" ")))
    }
}

fn nft_table(id: &str) -> String {
    format!(
        "ss_gw_{}",
        id.replace(|c: char| !c.is_ascii_alphanumeric(), "_")
    )
}

/// Egress TUN + forwarding + masquerade for one gateway.
fn setup_nat(spec: &Spec, n: usize, out_if: &str) -> Result<Arc<dyn PacketIo>, String> {
    if !out_if
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_.@".contains(&b))
    {
        return Err(format!("--nat: bad interface name {out_if}"));
    }
    let name = format!("ssgw{n}");
    let tun = ss_platform::tun::Tun::create(&name, None).map_err(|e| format!("TUN {name}: {e}"))?;
    let net = spec.net.to_string();
    run("ip", &["link", "set", &name, "up", "mtu", "1420"])?;
    run("ip", &["route", "replace", &net, "dev", &name])?;
    // Containers set this via sysctls and mount /proc/sys read-only.
    let fwd = "/proc/sys/net/ipv4/ip_forward";
    if std::fs::read_to_string(fwd).map_or(true, |v| v.trim() != "1") {
        std::fs::write(fwd, "1").map_err(|e| format!("ip_forward: {e}"))?;
    }
    let t = nft_table(&spec.id);
    // Replace a table left over from a crash ("add" makes "delete" safe).
    let rules = format!(
        "add table ip {t}
delete table ip {t}
table ip {t} {{
  chain ss_forward {{ type filter hook forward priority 0; policy accept;
    iifname \"{name}\" ip saddr {net} oifname \"{out_if}\" accept
    iifname \"{out_if}\" oifname \"{name}\" ct state established,related accept
    iifname \"{name}\" drop
    oifname \"{name}\" drop
  }}
  chain ss_nat {{ type nat hook postrouting priority 100;
    ip saddr {net} oifname \"{out_if}\" masquerade
  }}
}}"
    );
    let mut child = std::process::Command::new("nft")
        .args(["-f", "-"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("nft: {e}"))?;
    {
        use std::io::Write;
        let mut stdin = child.stdin.take().ok_or("nft stdin")?;
        stdin
            .write_all(rules.as_bytes())
            .map_err(|e| format!("nft: {e}"))?;
    }
    if !child.wait().map_err(|e| format!("nft: {e}"))?.success() {
        return Err("nft: rules rejected".into());
    }
    Ok(Arc::new(tun))
}

type CertKey = (
    Vec<rustls::pki_types::CertificateDer<'static>>,
    rustls::pki_types::PrivateKeyDer<'static>,
);

fn relay_cert(a: &Args) -> Result<CertKey, String> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    if let (Some(c), Some(k)) = (&a.tls_cert, &a.tls_key) {
        let chain = CertificateDer::pem_file_iter(c)
            .map_err(|e| format!("{}: {e}", c.display()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("{}: {e}", c.display()))?;
        let key = PrivateKeyDer::from_pem_file(k).map_err(|e| format!("{}: {e}", k.display()))?;
        return Ok((chain, key));
    }
    let cert = rcgen::generate_simple_self_signed(vec![a.tls_name.clone()])
        .map_err(|e| format!("self-signed certificate: {e}"))?;
    Ok((
        vec![cert.cert.der().clone()],
        PrivateKeyDer::Pkcs8(cert.key_pair.serialize_der().into()),
    ))
}

fn main() -> ExitCode {
    let a = Args::parse();
    if a.genkey {
        match KeyPair::generate() {
            Ok(k) => {
                println!("secret {}", encode_key(&k.secret_bytes()));
                println!("public {}", k.public_b64());
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        }
    }
    if let Some(host) = &a.print_directory {
        match serde_json::to_string_pretty(&demo_gateways(host)) {
            Ok(j) => {
                println!("{j}");
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        }
    }
    match serve(&a) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn serve(a: &Args) -> Result<(), String> {
    let specs = specs(a)?;
    if specs
        .iter()
        .any(|s| s.net.prefix() > 30 || s.net.prefix() < 8)
    {
        return Err("--subnet: prefix must be /8../30".into());
    }
    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = stop.clone();
        ctrlc::set_handler(move || stop.store(true, Ordering::SeqCst))
            .map_err(|e| e.to_string())?;
    }
    let mut running = Vec::new();
    let mut tables = Vec::new();
    let result = (|| {
        for (i, s) in specs.iter().enumerate() {
            let egress = match &a.nat {
                Some(out_if) => {
                    tables.push(nft_table(&s.id));
                    Some(setup_nat(s, i + 1, out_if)?)
                }
                None => None,
            };
            let gw = Gateway::start(
                GatewayConfig {
                    id: s.id.clone(),
                    key: s.key.clone(),
                    listen: SocketAddr::new(a.bind, s.port),
                    net: s.net,
                    upstream_dns: a.upstream_dns,
                    max_peers: a.max_peers,
                },
                egress,
            )
            .map_err(|e| format!("{} on port {}: {e}", s.id, s.port))?;
            println!(
                "{} listening on {} key {} tunnel {} gateway {} mode {}",
                s.id,
                gw.local_addr(),
                s.key.public_b64(),
                s.net,
                gateway_address(s.net),
                if a.nat.is_some() { "nat" } else { "responder" }
            );
            running.push(gw);
        }
        let relay = match a.stealth_port {
            Some(port) => {
                let (chain, key) = relay_cert(a)?;
                let pin = chain
                    .first()
                    .map(|c| ss_vpn::stealth::cert_sha256(c))
                    .unwrap_or_default();
                let targets = running
                    .iter()
                    .zip(&specs)
                    .map(|(gw, s)| {
                        let mut udp = gw.local_addr();
                        if udp.ip().is_unspecified() {
                            udp.set_ip(std::net::Ipv4Addr::LOCALHOST.into());
                        }
                        ss_vpn::stealth::RelayTarget {
                            public_key: *s.key.public().as_bytes(),
                            udp,
                        }
                    })
                    .collect();
                let listener = std::net::TcpListener::bind(SocketAddr::new(a.bind, port))
                    .map_err(|e| format!("stealth port {port}: {e}"))?;
                let r = ss_vpn::stealth::Relay::start(listener, chain, key, targets)
                    .map_err(|e| format!("stealth relay: {e}"))?;
                println!("stealth relay on {} pin {pin}", r.local_addr());
                Some(r)
            }
            None => None,
        };
        println!("ready");
        while !stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(200));
        }
        if let Some(r) = relay {
            r.stop();
        }
        Ok(())
    })();
    for gw in running {
        gw.stop();
    }
    for t in tables {
        let _ = std::process::Command::new("nft")
            .args(["delete", "table", "ip", &t])
            .stderr(std::process::Stdio::null())
            .status();
    }
    result
}
