# SecureShield Premium

All-in-one consumer security suite: antivirus, ransomware shield, firewall, no-logs VPN,
web/email shield, password vault, breach monitor, cleanup — one dashboard, one subscription.

**Release 0.12.4** (security audit of the free update server — see below), **0.12.3** (virus definitions come from a free update server: the public `definitions` branch on GitHub, published with `tools/publish-definitions.sh` — see [docs/updates-and-cleaning.md](docs/updates-and-cleaning.md)), **0.12.1** (security fixes, and the phone cleaner no longer asks for "All files access" — see the audit below), **0.12.0** (virus definitions update automatically every hour on Windows, Linux and Android; system cleaning on the desktop and a phone cleaner — see [docs/updates-and-cleaning.md](docs/updates-and-cleaning.md)), **0.11.2** (faster internet: DNS answer cache, parallel resolvers, China-mode stealth transport up to 16× faster — see [docs/performance.md](docs/performance.md)) and **0.11.1** (security fixes, see audit below) on top of **0.11.0** — 49 international VPN locations published through a signed gateway
directory, **China mode** (WireGuard inside TLS 1.3 on port 443 with automatic fail-over across
Hong Kong, Taiwan, Japan, Korea, Singapore and US/Canada West, full tunnel and kill switch forced),
a one-time **Lifetime** licence, account deletion in the app and web console, and a
[privacy policy](docs/privacy-policy.md) ([ADR-0018](docs/adr/0018-vpn-locations-china-lifetime.md),
operator guide: [`docs/vpn-locations.md`](docs/vpn-locations.md)).

**Phase 10 complete** — Android app ([`apps/android`](apps/android), Kotlin/Compose)
over the same Rust core as the desktop (`ss-mobile`, JNI): installed-app scanner with permission
risk analysis and on-install scans, file scan, a VpnService web shield (DNS filter for every
app) and WireGuard Secure VPN with per-app rules and a fail-closed kill switch, phishing-link
alerts for SMS and chat notifications, call screening, a Wi-Fi security and fake-access-point
check, and anti-theft (lock, locate, siren, wipe) from the web console at `/console`, with
commands only the owner's password can sign ([ADR-0017](docs/adr/0017-android.md)).
Phase 9: account backend (`ss-api`, Rust + PostgreSQL): zero-knowledge
sign-in with TOTP 2FA and a device list, Ed25519-signed license tokens verified offline with a
14-day grace period, 30-day trial, Paddle/Stripe hosted checkout and verified webhooks,
cloud hash reputation as a fifth scan layer, k-anonymity breach lookups, opt-in anonymous
telemetry and end-to-end encrypted sync; dashboard Account page and `ssctl account`
([ADR-0016](docs/adr/0016-account-backend.md), deployment: [`backend/`](backend/docker-compose.yml)).
Phase 8: performance tools (junk cleaner, Task Manager-compatible
startup manager with impact estimate, large/duplicate finder, resource monitor, one-click Boost
without registry cleaning, Do-Not-Disturb), file and browser-data shredders, Secure Browser (a
hardened, isolated Chromium profile: forced HTTPS, third-party cookies and WebRTC leaks blocked,
tracker blocking via the extension) and Bank Mode (ephemeral profile, clipboard protection)
([ADR-0015](docs/adr/0015-performance-secure-browser.md)). Phase 7: password vault (AES-256-GCM, Argon2id, auto-lock, browser
autofill, TOTP, secure notes, password health, imports from browsers/Bitwarden/1Password/LastPass),
breach monitor (salted local address index, guidance, notifications, monthly privacy report) and
privacy dashboard (camera/microphone use with alerts, app permissions, tracker networks), all
local-first ([ADR-0014](docs/adr/0014-identity-privacy.md)). Phase 6: web shield (signed category lists, phishing heuristics, a DNS
filter that blocks for every application, allow/block lists), e-mail shield (attachments, links,
sender spoofing, quarantine, Thunderbird add-in) and a browser extension for Chrome, Edge and
Firefox (warning page, tracker/ad blocking, anti-fingerprinting, HTTPS upgrade, download
protection, works offline), without TLS interception ([ADR-0013](docs/adr/0013-web-email-shield.md)).
Earlier phases: WireGuard VPN with kill switch and split tunnel ([ADR-0012](docs/adr/0012-vpn.md)),
ransomware/behaviour shield and firewall ([ADR-0011](docs/adr/0011-ransomware-behavior-firewall.md)),
dashboard, real-time protection, schedules and signed updates. Kernel minifilter/WFP: Phase 2b.
See [`docs/roadmap.md`](docs/roadmap.md).

Decisions taken: **Windows first** (Android second) · **Free + Premium subscription** with
30-day trial · **local-only MVP backend** (docker compose, mock gateways).

## Dashboard
| Dark, protected | Light, German, attention needed |
|---|---|
| ![Dashboard](docs/screenshots/dashboard-dark.png) | ![Dashboard light DE](docs/screenshots/dashboard-light-de.png) |

| Ransomware attack stopped | Rollback |
|---|---|
| ![Dashboard incident](docs/screenshots/dashboard-incident-dark.png) | ![Shield incident](docs/screenshots/shield-incident-dark.png) |

| Password vault | Breach monitor |
|---|---|
| ![Passwords](docs/screenshots/passwords-light.png) | ![Breach monitor](docs/screenshots/breach-light.png) |

| Performance | Secure Browser and Bank Mode |
|---|---|
| ![Performance](docs/screenshots/performance-light.png) | ![Secure Browser](docs/screenshots/secure-browser-light.png) |

Screenshots of the real app (`ss-ui`) rendering live data from a running `ssd`.

## Windows installer
[`release/SecureShield-Setup-0.9.0-x64.exe`](release/SecureShield-Setup-0.9.0-x64.exe) (preview, Windows 10/11 x64, unsigned):
dashboard (with account & subscription, password vault, breach monitor, privacy, performance tools, Secure Browser/Bank Mode) + protection service (real-time, ransomware shield, behaviour shield, firewall, VPN, web/e-mail shield, cloud reputation, license verification, schedules, updates)
+ CLI + browser extension / Thunderbird add-in with native messaging host + signed signatures v5 (incl. demo breach data),
data locked to Administrators, autostart tray, Start-menu shortcuts and an uninstaller. Silent: `/S`; silent uninstall keeps data.
Build: `SS_SIGNING_KEY=<release key> installer/windows/build.sh` (needs `mingw-w64`, `nsis`,
Node ≥ 20, and the rustup target `x86_64-pc-windows-gnu`). Design: [ADR-0007](docs/adr/0007-windows-installer.md).

## Layout
```
crates/ss-core        shared domain types: verdicts, detection pipeline order, tiers, feature gates, VPN quota
crates/ss-sigdb       signed signature bundles (Ed25519 + zstd), atomic install, rollback
crates/ss-engine      scan pipeline: hash signatures, YARA-X, heuristics, ZIP recursion with bomb guards
crates/ss-store       SQLite: scans, threats, quarantine index, exclusions, signature history, verdict cache
crates/ss-quarantine  encrypted vault (XChaCha20-Poly1305 STREAM), verified restore
crates/ss-platform    OS boundary (only crate with unsafe): DPAPI, handle-based file ops, change stamps, protected IPC
crates/ss-update      signed expiring update manifests, zstd deltas, file/HTTPS sources, publisher
crates/ss-shield      ransomware shield: versioning, content analysis, burst + decoy detection, rollback
crates/ss-behavior    behaviour rules on new processes, ransomware suspect termination, autostart watch
crates/ss-firewall    Windows Firewall management (rules, stealth, connections)
crates/ss-vpn         WireGuard VPN: tunnel (boringtun), split-tunnel routes, OS routes/DNS/kill switch, leak test
crates/ss-web         web/e-mail shield: URL targets (PSL), signed lists, heuristics, policy, DNS filter, mail analysis
crates/ss-clean       performance & data tools: junk, startup manager, large/duplicate files, shredders, Boost, monitor, DND
crates/ss-safebrowse  Secure Browser / Bank Mode: browser discovery, hardened isolated profile, sessions, clipboard guard
crates/ss-webhost     `ss-webhost`: native messaging host between the browser extension, the service and the vault agent
crates/ss-vault       password vault: file format + crypto, agent, TOTP, strength, health audit, import/export, breach monitor state
crates/ss-gateway     `ss-gateway`: demo/self-hosted WireGuard gateway (responder or NAT mode)
crates/ss-api         `ss-api`: account backend (Axum + PostgreSQL): accounts, TOTP, devices, licenses, billing webhooks, reputation, breach ranges, telemetry, sync
crates/ss-account     client for ss-api: zero-knowledge key derivation, license-token verification, E2E sync, anti-theft commands, local account state
crates/ss-mobile      Android core (libss_mobile.so, JNI): engine, web shield + DNS filter, WireGuard over VpnService, account agent
crates/ss-agent       orchestration: scans, real-time single-file path, schedules, updates
crates/ss-ipc         service control protocol
crates/ss-service     `ssd`: Windows service / daemon (real-time protection, schedules, updates)
crates/ss-ui          `SecureShield.exe`: dashboard (egui), tray, notifications
crates/ss-cli         `ssctl` CLI
signatures/           baseline YARA rules, hash list, web lists (demo content, not a production feed)
extension/            browser extension (MV3: Chrome/Edge/Firefox) + Thunderbird add-in, build script, tests
scripts/              demo.sh (end-to-end walkthrough), bench.py (throughput benchmark)
installer/windows/    NSIS installer, build script, icon, shipped README/licence
apps/android/         Android app (Kotlin/Compose), build.sh (cargo-ndk + baseline bundle + Gradle)
backend/              docker compose: ss-api + Postgres + Caddy (TLS, signature CDN); webhook fixtures
backend/vpn/          Dockerfile + compose file for the three demo gateways in NAT mode
design/            design tokens (tokens.json → tokens.css), contrast gate, UI-kit preview
docs/adr/          architecture decision records
docs/              risk register, data model (retention + egress per field), roadmap
```
Planned packages (`platform/windows`, `apps/desktop`, `backend/`, further crates) are listed
in [ADR-0001](docs/adr/0001-architecture.md) and are created in the phase that fills them.

## Build & run
Requires Rust stable (≥ 1.89) and Node 22 (design tooling only).
```bash
cargo test --workspace                  # Rust unit + integration tests (VPN namespace/TUN tests: SS_NETNS_TESTS=1 SS_TUN_TESTS=1 as root;
                                        #  ss-api tests: SS_TEST_DATABASE_URL=postgres://… )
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
                  --web signatures/web.json --breaches signatures/breaches.json --version 1 --key ./dev-keys/signing.key --out baseline.ssdb
ssctl sigdb install baseline.ssdb                    # verify, compile-check, activate
ssctl scan ~/Downloads                               # exit 0 clean, 1 threats, 2 error
ssctl scan --quick | --full | --report-only | --json | --no-cache
ssctl quarantine list | restore <id> [--to P] [--exclude] | delete <id> | add <path>
ssctl exclude add path|hash <value> | list | remove <id>
ssctl history | threats [--csv] | status | sigdb status | sigdb rollback
ssctl features [free|premium] | pipeline
ssctl service status | pause [--minutes N] | resume | reload | update | scan [--full]
ssctl schedule add --every daily|mon..sun --at HH:MM [--full] | list | remove <id>
ssctl update [--source S] | --set-source S | --set-interval HOURS
ssctl sigdb publish --repo DIR --bundle F --key K [--valid-days 14] [--deltas 3]
ssctl shield status | incidents | rollback <id> | resolve <id> | remove-decoys
ssctl firewall status | block|allow <exe> [--in] | remove <name> | stealth on|off | connections | reset
ssctl behavior rules
ssctl vpn status | gateways | connect [ID] | disconnect | leaktest
ssctl vpn killswitch on|off | lan on|off | split all|exclude|include NETS... | reset
ssctl vpn gateway add --id .. --name .. --endpoint .. --key .. --subnet .. | gateway remove ID | demo-host HOST
ssctl web status | check <url> | events | shield|dns|heuristics on|off | reset
ssctl web category <malware|phishing|c2|suspicious|trackers|ads> block|warn|allow
ssctl web allow|block|unlist <domain>
ssctl email scan <file.eml> [--quarantine] | email shield on|off
ssctl license show | set free|trial|premium [--days N]        # offline/dev override; accounts set it from signed tokens
ssctl account server URL [--license-key HEX] | register|login EMAIL [--totp C] [--replace-device ID] | logout | status [--json] | refresh
ssctl account trial | plans | upgrade --plan monthly|yearly | cancel | resume | devices | remove-device ID
ssctl account totp setup|confirm CODE|disable CODE | password | delete --yes | sync [push|pull] | cloud|telemetry on|off
ssctl vault init | unlock | lock | status | list [Q] | show ID [--reveal] | add|edit … [--generate] | rm ID | totp ID
ssctl vault generate | strength | audit [--online] | import FILE | export --format csv|json | passwd | serve
ssctl breach status | add|remove EMAIL | check | list [--all] | resolve ID [--email E]
ssctl privacy usage [--watch] | permissions | trackers [--days N] | report [--month YYYY-MM] [--json]
ssctl clean junk [--apply] [--category KEY] | startup list|disable ID|enable ID | large [--path P] [--min-mb N]
ssctl clean dupes [--apply] [--keep oldest|newest] | shred PATH... [--passes N] --yes | browser [--item KEY] [--apply]
ssctl clean boost | top [--sort cpu|memory|disk] [--watch] | dnd [off|auto|on]
ssctl browser secure [URL] [--ephemeral] | bank URL | banks list|add SITE|remove SITE | info
ss-gateway --demo all [--bind 0.0.0.0] [--upstream-dns 1.1.1.1:53] [--nat eth0]   # 3 demo gateways
ssd run [--data-dir D] [--dns-listen ADDR]           # service in console mode (dev/Linux)
secureshield [--page dashboard|protection|shield|firewall|vpn|web|passwords|breach|privacy|performance|browser|quarantine|history|account|settings] [--theme light|dark] [--lang en|de] [--minimized] | --self-test FILE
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
design-token drift + contrast · VPN end to end as root in network namespaces (`vpn-netns`) ·
browser extension unit + Chromium e2e with native messaging (`extension`) ·
Windows installer e2e incl. VPN with Wintun, kill switch and leak test, web shield DNS filter
(NRPT), native host registration and e-mail scan (`installer-test`) ·
Android: cargo-ndk cross-build, Kotlin unit tests, lint, release APK, web-console crypto
vectors, no `unsafe` blocks in `ss-mobile` (`android`).

### Browser extension
```bash
cd extension && npm test                  # unit tests (node --test)
node build.mjs                            # dist/{chrome,firefox,thunderbird}
npm run e2e                               # Chromium e2e (needs playwright), offline + with ssd/ss-webhost
```
Load `dist/chrome` via chrome://extensions → Developer mode → Load unpacked. The installer
registers the native messaging host for Chrome, Edge, Chromium, Firefox and Thunderbird.

### VPN quick start
```bash
ss-gateway --demo all                     # three demo gateways on 127.0.0.1:51821-51823
ssctl vpn gateways && ssctl vpn connect   # automatic location (Free: demo-fra)
ssctl vpn leaktest                        # exit address + DNS path through the tunnel
docker compose -f backend/vpn/docker-compose.yml up -d   # NAT gateways with real internet access
```
Design and limits: [ADR-0012](docs/adr/0012-vpn.md).

### Account backend
```bash
cd backend && cp .env.example .env && $EDITOR .env    # DB password, domain, Paddle/Stripe secrets
docker compose up --build -d                           # postgres, keygen (once), ss-api, caddy
docker compose logs keygen                             # license public key → pin in the client
ssctl account server https://<domain> && ssctl account register you@example.com
ss-api replay paddle fixtures/paddle_subscription_created.json https://<domain>   # test a webhook
```
Without Docker: `SS_API_DATABASE_URL=postgres://… SS_API_LICENSE_SEED_FILE=seed ss-api serve`
(`ss-api keygen seed` creates the seed once). Design: [ADR-0016](docs/adr/0016-account-backend.md).

### Android
```bash
cargo install cargo-ndk && rustup target add aarch64-linux-android x86_64-linux-android
ANDROID_HOME=/path/to/sdk ./apps/android/build.sh          # → dist/SecureShield-<version>.apk
# release: SS_SIGNING_KEY=… SIG_VERSION=… SS_ANDROID_KEYSTORE=… SS_ANDROID_KEYSTORE_PASSWORD=…
adb install dist/SecureShield-*.apk
```
Anti-theft console: `https://<domain>/console` (sign in with the account password; keys are
derived in the page). Design and limits: [ADR-0017](docs/adr/0017-android.md).

## Security
Latest audit: [`docs/security-audit-2026-12-19-0.12.3.md`](docs/security-audit-2026-12-19-0.12.3.md) — free update server and dependencies, 7 findings (F-01…F-07): 3 fixed, 1 accepted, 3 need action outside the code.
Before: [`docs/security-audit-2026-12-17-0.12.md`](docs/security-audit-2026-12-17-0.12.md) — 0.11.2/0.12 changes, 5 findings fixed (E-01…E-05, incl. DNS cache poisoning) and All files access removed on Android.
Before: [`docs/security-audit-2026-12-08-0.11.md`](docs/security-audit-2026-12-08-0.11.md) — 0.11 changes, 4 findings fixed (D-01…D-04, incl. a High in Lifetime payment verification).
Earlier: [`docs/security-audit-2026-12-01.md`](docs/security-audit-2026-12-01.md) — 16 findings fixed; Phase 2 requirements P2-1…P2-7 fixed, P2-8 open.
Release builds: `cargo build --release -p ss-cli -p ss-service --no-default-features` (compiles out the development trust store).

## Principles
- Protection never drops below Free — an expired license degrades, it never disables AV.
- Local-first: browsing history, DNS, VPN IPs/timestamps, vault plaintext are never collected
  ([data model](docs/data-model.md)).
- No dark patterns: Premium badges only on Premium features.
- No certification or detection-rate claims before independent testing.
