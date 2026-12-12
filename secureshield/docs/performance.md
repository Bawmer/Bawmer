# Network performance (0.11.2)

Goal: make browsing through SecureShield faster without slowing any path down.
All numbers were measured on loopback with the bundled benchmarks, with the old
code (0.11.1) and the new code on the same machine.

| Path | 0.11.1 | 0.11.2 |
|---|---|---|
| DNS filter, 100 lookups (20 names × 5), 30 ms upstream | 30.5 ms average | **6.2 ms** average |
| DNS filter, primary resolver down, secondary up | 3067 ms average | **39 ms** average |
| China mode (stealth TLS/443), download | 106 Mbit/s | **1707 Mbit/s** |
| China mode, upload, 1400-byte packets | connection dropped (BrokenPipe) under load | **3055 Mbit/s** (272 k packets/s) |
| China mode, upload, 60-byte packets (ACKs) | connection dropped | **404 k packets/s** |

## What changed

- **DNS answer cache** (`ss-web::dnscache`, desktop service and Android): answers are kept
  for their TTL (at most 1 h; NXDOMAIN/NODATA at most 5 min from the SOA). The cache is
  consulted only *after* the block decision, so filtering is unchanged. Failures,
  truncated answers and TTL 0 are never cached; TTLs count down; the query ID and the
  exact question bytes are restored; answers too large for the client's UDP size are
  fetched again. The cache is cleared when the resolvers change. 8192 entries max.
- **Hedged resolvers**: the fastest resolver is asked first; if it has not answered
  after 3× its smoothed RTT (100–500 ms), the next one is asked in parallel, and the
  first good answer wins. SERVFAIL/REFUSED moves on at once. A dead primary costs
  tens of milliseconds instead of a 3-second timeout.
- **Stealth transport fix**: decrypted data is now drained after every TLS read, so
  rustls never stalls with a full buffer (this was the cause of dropped connections
  under sustained upload). The read buffer is reused, padding is cheaper (zero-filled,
  thread-local RNG for its length) and TCP_NODELAY is set.
- **Socket buffers**: VPN UDP sockets, the gateway and the stealth relay ask for
  4 MiB send/receive buffers (best effort), which avoids packet drops on bursts.

## Reproduce

```
cargo run --release -p ss-web --example bench_dns
cargo run --release -p ss-vpn --example bench_stealth
```

Regression test: `stealth_transport_survives_sustained_load` (ss-vpn) sends 20 000
full-size packets through the relay and requires ≥ 95 % delivered.
