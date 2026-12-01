# SecureShield Premium

All-in-one consumer security suite: antivirus, ransomware shield, firewall, no-logs VPN,
web/email shield, password vault, breach monitor, cleanup — one dashboard, one subscription.

**Status: Phase 0 complete** (scaffold, ADRs, CI, design system, risk register). See
[`docs/roadmap.md`](docs/roadmap.md).

Decisions taken: **Windows first** (Android second) · **Free + Premium subscription** with
30-day trial · **local-only MVP backend** (docker compose, mock gateways).

## Layout
```
crates/ss-core     shared domain types: verdicts, detection pipeline order, tiers, feature gates, VPN quota
crates/ss-cli      `ssctl` service CLI
design/            design tokens (tokens.json → tokens.css), contrast gate, UI-kit preview
docs/adr/          architecture decision records
docs/              risk register, data model (retention + egress per field), roadmap
```
Planned packages (`platform/windows`, `apps/desktop`, `backend/`, further crates) are listed
in [ADR-0001](docs/adr/0001-architecture.md) and are created in the phase that fills them.

## Build & run
Requires Rust stable (≥ 1.80) and Node 22 (design tooling only).
```bash
cargo test --workspace                  # unit tests
cargo clippy --workspace --all-targets -- -D warnings
cargo run --bin ssctl -- features       # Free vs Premium plan table
cargo run --bin ssctl -- features free  # what Free includes
cargo run --bin ssctl -- pipeline       # detection layer order
node design/build-tokens.mjs            # regenerate tokens.css
node design/check-contrast.mjs          # WCAG AA gate
open design/ui-kit.html                 # dashboard / component preview
```

## CI (`.github/workflows/secureshield.yml`)
fmt · clippy `-D warnings` · tests on Ubuntu + Windows · release build artifacts ·
cargo-deny (licences, advisories, sources) · CycloneDX SBOM · design-token drift + contrast.

## Principles
- Protection never drops below Free — an expired license degrades, it never disables AV.
- Local-first: browsing history, DNS, VPN IPs/timestamps, vault plaintext are never collected
  ([data model](docs/data-model.md)).
- No dark patterns: Premium badges only on Premium features.
- No certification or detection-rate claims before independent testing.
