//! DNS filter latency: repeated lookups with a 30 ms upstream, and a dead
//! primary resolver with a working secondary.
//!
//! `cargo run --release -p ss-web --example bench_dns`

#![allow(clippy::cast_precision_loss, clippy::many_single_char_names)]

use ss_web::dns::{build_query, DnsFilter};
use ss_web::Shield;
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn upstream(delay: Duration) -> SocketAddr {
    let s = UdpSocket::bind("127.0.0.1:0").unwrap();
    let a = s.local_addr().unwrap();
    std::thread::spawn(move || {
        let mut b = [0u8; 1500];
        while let Ok((n, from)) = s.recv_from(&mut b) {
            let q = b[..n].to_vec();
            let s2 = s.try_clone().unwrap();
            std::thread::spawn(move || {
                std::thread::sleep(delay);
                let qe = ss_web::dns::parse_query(&q).unwrap().end;
                let mut r = q[..qe].to_vec();
                r[2] = 0x81;
                r[3] = 0x80;
                r[6..12].copy_from_slice(&[0, 1, 0, 0, 0, 0]);
                r.extend_from_slice(&[0xC0, 12, 0, 1, 0, 1, 0, 0, 1, 44, 0, 4, 93, 184, 216, 34]);
                let _ = s2.send_to(&r, from);
            });
        }
    });
    a
}

fn ask(server: SocketAddr, name: &str) -> Duration {
    let c = UdpSocket::bind("127.0.0.1:0").unwrap();
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let t = Instant::now();
    c.send_to(&build_query(1, name, 1), server).unwrap();
    let mut b = [0u8; 1500];
    c.recv(&mut b).unwrap();
    t.elapsed()
}

fn main() {
    let shield = Arc::new(Shield::new(
        &ss_web::WebLists::default(),
        ss_web::WebSettings::default(),
    ));
    let ev: ss_web::dns::OnEvent = Arc::new(|_| {});

    // 1. A page load: 20 names, each asked 5 times (browser, OS, prefetch...).
    let up = upstream(Duration::from_millis(30));
    let f = DnsFilter::start(
        "127.0.0.1:0".parse().unwrap(),
        vec![up],
        shield.clone(),
        ev.clone(),
    )
    .unwrap();
    let mut total = Duration::ZERO;
    for round in 0..5 {
        for i in 0..20 {
            total += ask(f.local_addr(), &format!("site{i}.example"));
        }
        let _ = round;
    }
    println!(
        "100 lookups (20 names x5), 30 ms upstream: total {:>6.0} ms, avg {:>6.2} ms",
        total.as_secs_f64() * 1e3,
        total.as_secs_f64() * 1e3 / 100.0
    );

    // 2. Primary resolver dead, secondary fine: 10 different names.
    let dead = UdpSocket::bind("127.0.0.1:0").unwrap();
    let good = upstream(Duration::from_millis(10));
    let f2 = DnsFilter::start(
        "127.0.0.1:0".parse().unwrap(),
        vec![dead.local_addr().unwrap(), good],
        shield,
        ev,
    )
    .unwrap();
    let mut total = Duration::ZERO;
    for i in 0..10 {
        total += ask(f2.local_addr(), &format!("other{i}.example"));
    }
    println!(
        "10 lookups, dead primary resolver:          total {:>6.0} ms, avg {:>6.1} ms",
        total.as_secs_f64() * 1e3,
        total.as_secs_f64() * 1e3 / 10.0
    );
}
