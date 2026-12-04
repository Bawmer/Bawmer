# Roadmap

| Phase | Scope | Status |
|---|---|---|
| 0 | Scaffold, ADRs, CI, design tokens/UI kit, risk register, data model | ✅ done |
| 1 | Engine core: `ss-store`, `ss-sigdb`, `ss-engine` (YARA-X + hash sets + heuristics), `ss-quarantine`, `ssctl scan/quarantine`, EICAR detection | ✅ done |
| 2 | Service + user-mode real-time protection, scheduler, signed delta updates + rollback, audit P2 items (handle-based file ops, DPAPI, protected IPC, manifest expiry, ZIP pre-check) | ✅ done |
| 2b | Kernel minifilter (pre-execute blocking), needs a Windows test VM with test signing | open |
| 3 | Dashboard (egui, ADR-0010), tray, notifications, user channel + UAC model, installer integration (NSIS; MSI later) | ✅ done — awaiting sign-off |
| 4 | Ransomware shield (versioning, decoys, rollback), behaviour rules, Windows Firewall management + stealth mode, self-protection via ACL/UAC (ADR-0011; WFP callout and PPL with the driver) | ✅ done — awaiting sign-off |
| 5 | WireGuard VPN (boringtun + Wintun), 3 local demo gateways, kill switch, split tunnel, leak tests (ADR-0012; per-app split tunnel and WFP kill switch with the driver) | ✅ done — awaiting sign-off |
| 6 | Web shield (signed category lists, heuristics, DNS filter for every app), e-mail shield (attachments, links, headers, quarantine, Thunderbird add-in), browser extension for Chrome/Edge/Firefox (ADR-0013; HTTPS interception, mail proxy and Outlook add-in deferred) | ✅ done — awaiting sign-off |
| 7 | Password vault (AES-256-GCM + Argon2id, agent, autofill, TOTP, health, imports), breach monitor (local salted-key index, guidance, monthly report), privacy dashboard (camera/mic use and alerts, app permissions, tracker networks) (ADR-0014; sync and hosted breach feed in Phase 9) | ✅ done — awaiting sign-off |
| 8 | Junk cleaner, startup manager (Task Manager-compatible), large/duplicate finder, resource monitor, Boost (working-set trim, no registry cleaning), Do-Not-Disturb, file and browser-data shredders, Secure Browser (hardened isolated Chromium profile) and Bank Mode (ephemeral profile, clipboard protection) (ADR-0015) | ✅ done — awaiting sign-off |
| 9 | Account backend in Rust (`ss-api`: zero-knowledge sign-in, TOTP, devices, sliding sessions), Ed25519-signed license tokens with 14-day offline grace, 30-day trial, Paddle/Stripe checkout and verified webhooks, cloud hash reputation (bloom filter) as fifth scan layer, k-anonymity breach lookups, opt-in telemetry, E2E-encrypted sync, docker compose with Caddy/TLS and signature CDN (ADR-0016; OAuth, mail verification and Redis deferred) | ✅ done — awaiting sign-off |
| 10 | Android app (Kotlin/Compose over the shared Rust core `ss-mobile` via JNI): installed-app scanner with permission risk and on-install scans, SAF file scan, VpnService web shield (DNS filter) and WireGuard VPN with per-app rules and fail-closed kill switch, phishing link check for SMS/chat notifications, call screening, Wi-Fi security and evil-twin check, anti-theft lock/locate/siren/wipe from the web console with commands only the owner can sign (ADR-0017) | ✅ done — signed off 2026-12-03 |
| 10.1 | 0.11.0: international VPN locations + signed directory, China stealth mode, Lifetime licence, privacy policy, account deletion in app/console (ADR-0018) | ✅ done |
| 11 | macOS + iOS ports | |
| 12 | Hardening, benchmarks, legal docs, release checklist | |
