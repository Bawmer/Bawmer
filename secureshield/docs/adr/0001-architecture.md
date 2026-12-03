# ADR-0001 — Overall architecture

- Status: Accepted (Phase 0)
- Date: 2026-12-01

## Context
SecureShield Premium bundles AV, ransomware/behaviour protection, firewall, VPN, web/email
shield, vault, breach monitor and cleanup under one subscription. Target order: Windows,
then Android, then macOS/iOS (ADR-0002). Backend starts local-only (ADR-0004).

## Decision
Three strictly separated layers, each a top-level package:

| Layer | Path | Language | Privilege |
|---|---|---|---|
| Engine (scan pipeline, rules, crypto, reputation cache, entitlements) | `crates/` | Rust (no `unsafe` outside FFI crates) | runs inside the service |
| Platform agents (minifilter, WFP callout, service, tray) | `platform/windows/` (Phase 2–4) | C (driver), Rust (service) | kernel / SYSTEM / user |
| Clients (desktop UI, browser extension, Android) | `crates/ss-ui` (Phase 3), `apps/` later | Rust/egui (ADR-0010), TypeScript, Kotlin | user |
| Backend (API, licensing, reputation, signatures CDN, VPN control plane) | `crates/ss-api`, `backend/` (Phase 5/9) | Rust (ADR-0016; was Go) | server |

Planned crates:

| Crate | Phase | Responsibility |
|---|---|---|
| `ss-core` | 0 ✅ | Verdicts, detection-layer order, tiers, feature gates, VPN quota |
| `ss-cli` (`ssctl`) | 0 ✅ | Service-level CLI |
| `ss-store` | 1 ✅ | SQLite schema + migrations (`docs/data-model.md`) |
| `ss-sigdb` | 1 ✅ | Signed, versioned signature bundles (Ed25519, zstd) |
| `ss-engine` | 1 ✅ | Scan pipeline: exclusions → cache → YARA-X → heuristics → ML → cloud |
| `ss-quarantine` | 1 ✅ | Encrypted quarantine store (XChaCha20-Poly1305), restore with hash re-check |
| `ss-agent` | 1 ✅ | Scan orchestration (walk, exclusions, cache, actions, history); hosted by the service in Phase 2 |
| `ss-update` | 2 ✅ | Signed expiring manifests, zstd deltas, file/HTTPS sources, publisher |
| `ss-platform` | 2 ✅ | Only crate with `unsafe`: DPAPI, handle-based file ops, change stamps, protected IPC |
| `ss-service` (`ssd`) | 2 ✅ | Windows service / daemon: real-time protection, schedules, updates |
| `ss-ipc` | 2 ✅ | Control protocol over the protected pipe/socket; user channel added in Phase 3 |
| `ss-ui` (`SecureShield.exe`) | 3 ✅ | Dashboard (egui), tray, notifications; unelevated, UAC for admin actions (ADR-0010) |
| `ss-vpn` | 5 | WireGuard (boringtun/wireguard-nt) management, kill switch, split tunnel |

### Process model (Windows)
```
 [minifilter.sys] --FltSendMessage--> [ssd.exe  (SYSTEM service, Rust)] <--named pipe, ACL+token--> [SecureShield.exe (Tauri UI, user)]
 [WFP callout.sys] --------------------^      |  ss-engine / ss-store / ss-vpn
                                              +--HTTPS (pinned)--> backend (local docker-compose in MVP)
```
- The UI never holds privilege; every action is a request to the service, which re-checks
  entitlements (`ss-core::entitlement`) and policy.
- The driver does no parsing; it forwards file events and enforces the service's verdict
  with a timeout fail-open for reads / fail-closed for known-bad hashes (Phase 2 ADR).

## Consequences
- One Rust core reused by the service, the UI (via Tauri), Android (JNI) and backend tests.
- Kernel code minimal → smaller attack surface and smaller WHQL review scope.
- FFI boundaries are the only places `unsafe` is allowed; they get dedicated fuzzing.

## Spec deviations (documented)
- Spec text says "Ed25516"; we use **Ed25519** (the actual algorithm).
- YARA engine = **YARA-X** (pure Rust, memory-safe) rather than libyara — ADR-0005.
