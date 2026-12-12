//! Throughput of the China-mode stealth transport on loopback:
//! client -> TLS relay -> UDP sink, full-size and small (ACK-sized) packets.
//!
//! `cargo run --release -p ss-vpn --example bench_stealth`

#![allow(clippy::cast_precision_loss)]

use ss_vpn::stealth::{cert_sha256, Relay, RelayTarget, StealthClient, StealthEndpoint};
use ss_vpn::tunnel::Transport;
use std::net::{TcpListener, UdpSocket};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn run(size: usize, secs: f64) -> (f64, f64) {
    let sink = UdpSocket::bind("127.0.0.1:0").unwrap();
    sink.set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    let got = Arc::new(AtomicU64::new(0));
    {
        let (sink, got) = (sink.try_clone().unwrap(), got.clone());
        std::thread::spawn(move || {
            let mut b = [0u8; 2048];
            while let Ok(n) = sink.recv(&mut b) {
                got.fetch_add(n as u64, Ordering::Relaxed);
            }
        });
    }
    let key = [7u8; 32];
    let cert = rcgen::generate_simple_self_signed(vec!["cdn.example".into()]).unwrap();
    let der = cert.cert.der().clone();
    let pin = cert_sha256(&der);
    let relay = Relay::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        vec![der],
        rustls::pki_types::PrivateKeyDer::Pkcs8(cert.key_pair.serialize_der().into()),
        vec![RelayTarget {
            public_key: key,
            udp: sink.local_addr().unwrap(),
        }],
    )
    .unwrap();
    let ep = StealthEndpoint {
        endpoint: relay.local_addr().to_string(),
        sni: Some("cdn.example".into()),
        pin: Some(pin),
    };
    let c = StealthClient::connect(
        relay.local_addr(),
        &ep,
        &key,
        Duration::from_secs(5),
        |_| Ok(()),
    )
    .unwrap();
    let pkt = vec![0xAB; size];
    let t0 = Instant::now();
    let mut sent = 0u64;
    while t0.elapsed().as_secs_f64() < secs {
        for _ in 0..64 {
            c.send(&pkt).unwrap();
            sent += 1;
        }
    }
    let el = t0.elapsed().as_secs_f64();
    std::thread::sleep(Duration::from_millis(500));
    let delivered = got.load(Ordering::Relaxed) as f64 / size as f64;
    let _ = sent;
    (delivered / el, delivered * size as f64 * 8.0 / el / 1e6)
}

/// Gateway -> relay -> client (download direction).
fn run_down(size: usize, secs: f64) -> f64 {
    let gw = UdpSocket::bind("127.0.0.1:0").unwrap();
    let key = [9u8; 32];
    let cert = rcgen::generate_simple_self_signed(vec!["cdn.example".into()]).unwrap();
    let der = cert.cert.der().clone();
    let relay = Relay::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        vec![der],
        rustls::pki_types::PrivateKeyDer::Pkcs8(cert.key_pair.serialize_der().into()),
        vec![RelayTarget {
            public_key: key,
            udp: gw.local_addr().unwrap(),
        }],
    )
    .unwrap();
    let ep = StealthEndpoint {
        endpoint: relay.local_addr().to_string(),
        sni: Some("cdn.example".into()),
        pin: None,
    };
    let c = StealthClient::connect(
        relay.local_addr(),
        &ep,
        &key,
        Duration::from_secs(5),
        |_| Ok(()),
    )
    .unwrap();
    c.send(b"hello").unwrap();
    let mut b = [0u8; 64];
    let (_, relay_udp) = gw.recv_from(&mut b).unwrap();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let stop = stop.clone();
        let pkt = vec![0xCD; size];
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                for _ in 0..32 {
                    let _ = gw.send_to(&pkt, relay_udp);
                }
                // Pace a little so the relay's UDP socket is not the limit.
                std::thread::yield_now();
            }
        });
    }
    let mut buf = vec![0u8; 65_536];
    let t0 = Instant::now();
    let mut got = 0u64;
    while t0.elapsed().as_secs_f64() < secs {
        if let Ok(n) = c.recv(&mut buf) {
            got += n as u64;
        }
    }
    stop.store(true, Ordering::Relaxed);
    got as f64 * 8.0 / t0.elapsed().as_secs_f64() / 1e6
}

fn main() {
    let mut best: f64 = 0.0;
    for _ in 0..3 {
        best = best.max(run_down(1400, 2.0));
    }
    println!(" down 1400 B packets: {best:>8.1} Mbit/s");
    for size in [1400usize, 60] {
        let mut best = (0.0, 0.0);
        for _ in 0..3 {
            let r = run(size, 2.0);
            if r.0 > best.0 {
                best = r;
            }
        }
        println!(
            "{size:>5} B packets: {:>9.0} pkt/s  {:>8.1} Mbit/s",
            best.0, best.1
        );
    }
}
