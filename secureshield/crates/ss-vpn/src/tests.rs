//! In-process end-to-end tests: a real WireGuard handshake between the client
//! and the gateway over loopback UDP, with in-memory packet devices.

use crate::cidr::Cidr4;
use crate::directory::{demo_gateways, demo_seed};
use crate::gateway::{Gateway, GatewayConfig, LEAKTEST_PORT};
use crate::keys::{client_address, gateway_address, KeyPair};
use crate::packet;
use crate::tunnel::{Client, ClientConfig, MemoryIo, PacketIo};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::Duration;

const T: Duration = Duration::from_secs(5);

fn net() -> Cidr4 {
    "100.96.0.0/16".parse().unwrap()
}

fn gateway(upstream: Option<SocketAddr>, egress: Option<Arc<dyn PacketIo>>) -> (Gateway, KeyPair) {
    let key = KeyPair::from_seed(&demo_seed(1));
    let gw = Gateway::start(
        GatewayConfig {
            id: "demo-fra".into(),
            key: key.clone(),
            listen: "127.0.0.1:0".parse().unwrap(),
            net: net(),
            upstream_dns: upstream,
            max_peers: 16,
        },
        egress,
    )
    .unwrap();
    (gw, key)
}

fn client(gw: &Gateway, gw_key: &KeyPair) -> (Client, Arc<MemoryIo>, Ipv4Addr) {
    let me = KeyPair::generate().unwrap();
    let ip = client_address(me.public().as_bytes(), net());
    let io = MemoryIo::new();
    let c = Client::start(
        &ClientConfig {
            key: me,
            gateway_key: *gw_key.public().as_bytes(),
            endpoint: gw.local_addr(),
            keepalive: Some(25),
            stealth: None,
        },
        io.clone(),
    )
    .unwrap();
    assert!(c.wait_for_handshake(T), "handshake");
    (c, io, ip)
}

fn udp_reply(io: &MemoryIo, port: u16) -> Option<Vec<u8>> {
    io.wait_for(T, |p| packet::parse_udp(p).is_some_and(|u| u.dport == port))
        .map(|p| packet::parse_udp(&p).unwrap().data.to_vec())
}

#[test]
fn handshake_ping_and_leaktest_service() {
    let (gw, key) = gateway(None, None);
    let (c, io, me) = client(&gw, &key);
    let g = gateway_address(net());
    io.inject(packet::icmp_echo(me, g, 1, 1, b"hello"));
    assert!(
        io.wait_for(T, packet::is_icmp_echo_reply).is_some(),
        "ping through the tunnel"
    );
    io.inject(packet::udp(me, 40000, g, LEAKTEST_PORT, b"whoami"));
    let ans = String::from_utf8(udp_reply(&io, 40000).unwrap()).unwrap();
    assert!(ans.contains("gw=demo-fra"), "{ans}");
    assert!(ans.contains(&format!("tun={me}")), "{ans}");
    assert!(ans.contains("ip=127.0.0.1"), "{ans}");
    assert!(c.rx_bytes() > 0 && c.tx_bytes() > 0);
    assert_eq!(gw.peers(), 1);
    c.stop();
}

#[test]
fn dns_test_domain_is_answered_and_remembered_others_forwarded() {
    // Fake upstream resolver answering everything with 192.0.2.53.
    let up = UdpSocket::bind("127.0.0.1:0").unwrap();
    let up_addr = up.local_addr().unwrap();
    std::thread::spawn(move || {
        let mut buf = [0u8; 1500];
        while let Ok((n, from)) = up.recv_from(&mut buf) {
            if let Some(q) = packet::parse_dns_query(&buf[..n]) {
                let a = packet::dns_answer(&buf[..n], &q, Some(Ipv4Addr::new(192, 0, 2, 53)), 0);
                let _ = up.send_to(&a, from);
            }
        }
    });
    let (gw, key) = gateway(Some(up_addr), None);
    let (_c, io, me) = client(&gw, &key);
    let g = gateway_address(net());
    let name = "leak-abc123.secureshield.test";
    io.inject(packet::udp(me, 5353, g, 53, &packet::dns_query(7, name)));
    assert_eq!(packet::dns_first_a(&udp_reply(&io, 5353).unwrap()), Some(g));
    io.inject(packet::udp(
        me,
        40001,
        g,
        LEAKTEST_PORT,
        format!("dns? {name}").as_bytes(),
    ));
    assert_eq!(udp_reply(&io, 40001).unwrap(), b"seen");
    io.inject(packet::udp(
        me,
        40002,
        g,
        LEAKTEST_PORT,
        b"dns? never-asked.secureshield.test",
    ));
    assert_eq!(udp_reply(&io, 40002).unwrap(), b"unseen");
    io.inject(packet::udp(
        me,
        5354,
        g,
        53,
        &packet::dns_query(8, "example.com"),
    ));
    assert_eq!(
        packet::dns_first_a(&udp_reply(&io, 5354).unwrap()),
        Some(Ipv4Addr::new(192, 0, 2, 53)),
        "forwarded to the upstream resolver"
    );
}

#[test]
fn without_upstream_other_names_fail_closed() {
    let (gw, key) = gateway(None, None);
    let (_c, io, me) = client(&gw, &key);
    io.inject(packet::udp(
        me,
        5355,
        gateway_address(net()),
        53,
        &packet::dns_query(9, "example.com"),
    ));
    let ans = udp_reply(&io, 5355).unwrap();
    assert_eq!(ans[3] & 0x0f, 2, "SERVFAIL");
}

#[test]
fn spoofed_source_addresses_are_dropped_and_clients_are_isolated_by_address() {
    let egress = MemoryIo::new();
    let (gw, key) = gateway(None, Some(egress.clone() as Arc<dyn PacketIo>));
    let (_a, dev_a, ip_a) = client(&gw, &key);
    let (_b, dev_b, ip_b) = client(&gw, &key);
    assert_ne!(ip_a, ip_b);
    assert_eq!(gw.peers(), 2);
    let internet = Ipv4Addr::new(198, 51, 100, 9);
    // A sends with B's address: dropped, never reaches egress.
    dev_a.inject(packet::udp(ip_b, 1111, internet, 80, b"spoof"));
    // A sends correctly: reaches egress.
    dev_a.inject(packet::udp(ip_a, 2222, internet, 80, b"real"));
    let out = egress
        .wait_for(T, |p| packet::parse_udp(p).is_some())
        .expect("egress got a packet");
    let u = packet::parse_udp(&out).unwrap();
    assert_eq!((u.src, u.data), (ip_a, &b"real"[..]));
    assert!(
        egress
            .wait_for(Duration::from_millis(300), |_| true)
            .is_none(),
        "spoofed packet dropped"
    );
    // Return traffic from the internet goes to the right client only.
    egress
        .send(&packet::udp(internet, 80, ip_b, 3333, b"for-b"))
        .unwrap();
    // `send` on MemoryIo queues "from tunnel"; the gateway reads egress via recv,
    // so inject on the egress side instead:
    egress.inject(packet::udp(internet, 80, ip_b, 3333, b"for-b"));
    assert_eq!(udp_reply(&dev_b, 3333).unwrap(), b"for-b");
    assert!(dev_a
        .wait_for(Duration::from_millis(300), |p| packet::parse_udp(p)
            .is_some_and(|u| u.dport == 3333))
        .is_none());
}

#[test]
fn wrong_gateway_key_never_completes_a_handshake() {
    let (gw, _key) = gateway(None, None);
    let io = MemoryIo::new();
    let c = Client::start(
        &ClientConfig {
            key: KeyPair::generate().unwrap(),
            gateway_key: *KeyPair::from_seed("someone-else").public().as_bytes(),
            endpoint: gw.local_addr(),
            keepalive: None,
            stealth: None,
        },
        io,
    )
    .unwrap();
    assert!(!c.wait_for_handshake(Duration::from_millis(800)));
    assert_eq!(gw.peers(), 0);
}

#[test]
fn demo_directory_matches_demo_gateway_keys() {
    let d = demo_gateways("127.0.0.1");
    assert_eq!(
        d[0].public_key,
        KeyPair::from_seed(&demo_seed(1)).public_b64()
    );
    assert_eq!(d[0].net().unwrap(), net());
}

fn relay_for(gw: &Gateway, key: &KeyPair) -> (crate::stealth::Relay, String) {
    let cert = rcgen::generate_simple_self_signed(vec!["cdn.example".into()]).unwrap();
    let der = cert.cert.der().clone();
    let pin = crate::stealth::cert_sha256(&der);
    let relay = crate::stealth::Relay::start(
        std::net::TcpListener::bind("127.0.0.1:0").unwrap(),
        vec![der],
        rustls::pki_types::PrivateKeyDer::Pkcs8(cert.key_pair.serialize_der().into()),
        vec![crate::stealth::RelayTarget {
            public_key: *key.public().as_bytes(),
            udp: gw.local_addr(),
        }],
    )
    .unwrap();
    (relay, pin)
}

#[test]
fn stealth_transport_carries_wireguard_and_probes_get_a_decoy() {
    let (gw, key) = gateway(None, None);
    let (relay, pin) = relay_for(&gw, &key);
    let ep = crate::stealth::StealthEndpoint {
        endpoint: relay.local_addr().to_string(),
        sni: Some("cdn.example".into()),
        pin: Some(pin),
    };
    let me = KeyPair::generate().unwrap();
    let ip = client_address(me.public().as_bytes(), net());
    let io = MemoryIo::new();
    let c = Client::start(
        &ClientConfig {
            key: me,
            gateway_key: *key.public().as_bytes(),
            endpoint: relay.local_addr(),
            keepalive: Some(25),
            stealth: Some(ep.clone()),
        },
        io.clone(),
    )
    .unwrap();
    assert!(c.wait_for_handshake(T), "handshake over TLS");
    io.inject(packet::icmp_echo(
        ip,
        gateway_address(net()),
        1,
        1,
        b"hello",
    ));
    assert!(
        io.wait_for(T, packet::is_icmp_echo_reply).is_some(),
        "ping over TLS"
    );
    c.stop();

    // A wrong pin is refused before anything is sent.
    let mut bad = ep.clone();
    bad.pin = Some("00".repeat(32));
    assert!(crate::stealth::StealthClient::connect(
        relay.local_addr(),
        &bad,
        key.public().as_bytes(),
        T,
        |_| Ok(())
    )
    .is_err());

    // Without the gateway key (an active probe), the relay answers like nginx.
    let other = KeyPair::generate().unwrap();
    let err = crate::stealth::StealthClient::connect(
        relay.local_addr(),
        &ep,
        other.public().as_bytes(),
        T,
        |_| Ok(()),
    )
    .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::ConnectionRefused);
    relay.stop();
}

#[test]
fn stealth_transport_survives_sustained_load() {
    // Regression: the relay used to read a full socket buffer of TLS records
    // before draining plaintext; rustls then refused more ciphertext and the
    // connection dropped under load.
    let sink = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    sink.set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    // A real gateway reads with a large buffer too; the default one drops
    // a burst of 20 000 datagrams on loopback before this thread reads them.
    let _ = socket2::SockRef::from(&sink).set_recv_buffer_size(crate::stealth::SOCK_BUF);
    let key = [3u8; 32];
    let cert = rcgen::generate_simple_self_signed(vec!["cdn.example".into()]).unwrap();
    let der = cert.cert.der().clone();
    let relay = crate::stealth::Relay::start(
        std::net::TcpListener::bind("127.0.0.1:0").unwrap(),
        vec![der],
        rustls::pki_types::PrivateKeyDer::Pkcs8(cert.key_pair.serialize_der().into()),
        vec![crate::stealth::RelayTarget {
            public_key: key,
            udp: sink.local_addr().unwrap(),
        }],
    )
    .unwrap();
    let ep = crate::stealth::StealthEndpoint {
        endpoint: relay.local_addr().to_string(),
        sni: None,
        pin: None,
    };
    let c = crate::stealth::StealthClient::connect(
        relay.local_addr(),
        &ep,
        &key,
        Duration::from_secs(5),
        |_| Ok(()),
    )
    .unwrap();
    let counter = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    {
        let (sink, counter) = (sink.try_clone().unwrap(), counter.clone());
        std::thread::spawn(move || {
            let mut b = [0u8; 2048];
            while sink.recv(&mut b).is_ok() {
                counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        });
    }
    let pkt = [0x5Au8; 1400];
    for i in 0..20_000 {
        crate::tunnel::Transport::send(&c, &pkt).unwrap_or_else(|e| panic!("send {i}: {e}"));
    }
    let t0 = std::time::Instant::now();
    while counter.load(std::sync::atomic::Ordering::Relaxed) < 19_000
        && t0.elapsed() < Duration::from_secs(10)
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    let got = counter.load(std::sync::atomic::Ordering::Relaxed);
    assert!(got >= 19_000, "only {got} of 20000 packets arrived");
}
