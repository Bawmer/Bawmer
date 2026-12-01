# SecureShield Premium

All-in-one consumer security suite: antivirus, ransomware shield, firewall, no-logs VPN,
web/email shield, password vault, breach monitor, cleanup — one dashboard, one subscription.

**Status: Phase 1 complete** — engine core: signed signature bundles, YARA-X + hash +
heuristic scanning with archive recursion, encrypted quarantine, SQLite history, `ssctl`.
See [`docs/roadmap.md`](docs/roadmap.md).

Decisions taken: **Windows first** (Android second) · **Free + Premium subscription** with
30-day trial · **local-only MVP backend** (docker compose, mock gateways).

## Windows installer
[`release/SecureShield-Setup-0.1.0-x64.exe`](release/SecureShield-Setup-0.1.0-x64.exe) (preview, ~6 MB, Windows 10/11 x64, unsigned):
CLI engine + signed baseline signatures, data locked to Administrators, PATH, Start-menu
shortcuts and an uninstaller. Silent: `/S`; silent uninstall keeps data.
Build: `SS_SIGNING_KEY=<release key> installer/windows/build.sh` (needs `mingw-w64`, `nsis`,
and the rustup target `x86_64-pc-windows-gnu`). Design: [ADR-0007](docs/adr/0007-windows-installer.md).

## Layout
```
crates/ss-core        shared domain types: verdicts, detection pipeline order, tiers, feature gates, VPN quota
crates/ss-sigdb       signed signature bundles (Ed25519 + zstd), atomic install, rollback
crates/ss-engine      scan pipeline: hash signatures, YARA-X, heuristics, ZIP recursion with bomb guards
crates/ss-store       SQLite: scans, threats, quarantine index, exclusions, signature history, verdict cache
crates/ss-quarantine  encrypted vault (XChaCha20-Poly1305 STREAM), verified restore
crates/ss-agent       orchestration shared by ssctl and the Phase 2 Windows service
crates/ss-cli         `ssctl` CLI
signatures/           baseline YARA rules + hash list (demo content, not a production feed)
scripts/              demo.sh (end-to-end walkthrough), bench.py (throughput benchmark)
installer/windows/    NSIS installer, build script, icon, shipped README/licence
design/            design tokens (tokens.json → tokens.css), contrast gate, UI-kit preview
docs/adr/          architecture decision records
docs/              risk register, data model (retention + egress per field), roadmap
```
Planned packages (`platform/windows`, `apps/desktop`, `backend/`, further crates) are listed
in [ADR-0001](docs/adr/0001-architecture.md) and are created in the phase that fills them.

## Build & run
Requires Rust stable (≥ 1.89) and Node 22 (design tooling only).
```bash
cargo test --workspace                  # 83 unit + integration tests
cargo clippy --workspace --all-targets -- -D warnings
./scripts/demo.sh                       # keygen → sign → install → scan EICAR → quarantine → restore
python3 scripts/bench.py                # 20k-file / ~1 GB throughput benchmark
```

### Using `ssctl`
```bash
export SS_DATA_DIR=~/.local/share/secureshield      # default; Windows: %ProgramData%\SecureShield
ssctl sigdb keygen --out ./dev-keys                  # publisher side (keep signing.key offline)
ssctl sigdb trust ./dev-keys/signing.pub
ssctl sigdb build --rules signatures/baseline.yar --hashes signatures/hashes.json \
                  --version 1 --key ./dev-keys/signing.key --out baseline.ssdb
ssctl sigdb install baseline.ssdb                    # verify, compile-check, activate
ssctl scan ~/Downloads                               # exit 0 clean, 1 threats, 2 error
ssctl scan --quick | --full | --report-only | --json | --no-cache
ssctl quarantine list | restore <id> [--to P] [--exclude] | delete <id> | add <path>
ssctl exclude add path|hash <value> | list | remove <id>
ssctl history | threats [--csv] | status | sigdb status | sigdb rollback
ssctl features [free|premium] | pipeline
```

### Design tooling
```bash
node design/build-tokens.mjs            # regenerate tokens.css
node design/check-contrast.mjs          # WCAG AA gate
open design/ui-kit.html                 # dashboard / component preview
```

## CI (`.github/workflows/secureshield.yml`)
fmt · clippy `-D warnings` · tests on Ubuntu + Windows · release build artifacts ·
cargo-deny (licences, advisories, sources) · CycloneDX SBOM · line coverage (cargo-llvm-cov) ·
design-token drift + contrast.

## Security
Latest audit: [`docs/security-audit-2026-12-01.md`](docs/security-audit-2026-12-01.md) — 16 findings fixed, 8 Phase 2 design requirements open.
Release builds: `cargo build --release --no-default-features` (compiles out the development trust store).

## Principles
- Protection never drops below Free — an expired license degrades, it never disables AV.
- Local-first: browsing history, DNS, VPN IPs/timestamps, vault plaintext are never collected
  ([data model](docs/data-model.md)).
- No dark patterns: Premium badges only on Premium features.
- No certification or detection-rate claims before independent testing.
