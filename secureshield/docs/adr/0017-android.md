# ADR-0017 — Android app: shared Rust core over JNI, VpnService shield, anti-theft

- Status: Accepted (Phase 10)
- Date: 2026-12-03
- Crates and code: `ss-mobile` (cdylib `libss_mobile.so`), `apps/android` (Kotlin, Jetpack Compose),
  `ss-account::antitheft`, `ss-api` (`device_commands`, console sessions, `/console`)

## Context
Master spec §3.9 (P1, Android) asks for:
- an installed-app scanner with permission and risk analysis, and scanning on install;
- a local VPN service with a kill switch and per-app rules;
- a phishing filter for SMS and calls;
- a Wi-Fi security check (encryption, rogue access points);
- anti-theft from the web account console: remote lock, locate, siren and wipe.

Mobile cold start must stay under 2 s.

## Decision 1 — One Rust core, JSON over JNI
The scan engine (signatures, YARA-X rules, heuristics, archive limits), signature-bundle
verification against the pinned release keys, the web shield, the WireGuard client, the account
agent and anti-theft verification are the same crates the desktop uses. `ss-mobile` adds only:
- `core.rs`: one `Core` per process over the app's private data directory;
- `dnsfilter.rs` and `packet.rs`: DNS filtering of raw IPv4/IPv6 UDP packets on the interface;
- `vpn.rs`: interface planning and the two engines;
- `jni.rs`: the exports.

The JNI surface is a handful of functions (`open`, `call(name, json)`, `installBundle`,
`scanBytes`, `vpnStart`, `version`). Every call returns `{"ok":…,"value"|"error":…}` and catches
panics. The core is a process-wide `OnceLock`: no raw pointers cross the boundary, so Kotlin
cannot hand back a stale or forged handle.

**`unsafe` exception.** `#[no_mangle]` exports count as unsafe code under the workspace
`unsafe_code = "deny"` lint. `jni.rs` therefore carries a module-level `allow(unsafe_code)`
for the exports only. It contains no `unsafe` blocks, and CI fails if `unsafe {` appears
anywhere in `ss-mobile`. Adopting the interface descriptor uses `ss_platform::tun::FdDevice`,
which keeps the existing rule that `unsafe` lives only in `ss-platform`, with SAFETY comments.

The engine opens on a background thread from `Application.onCreate`, and the first frame never
waits for it; screens show "Starting…" until it is ready. This keeps cold start within the
budget (see R-80 for measurement).

## Decision 2 — One VpnService, two modes
`ShieldVpnService` asks the core for a plan (`vpnPlan`), builds the interface with it, then
passes the detached descriptor to `vpnStart`.

**Web shield (DNS-only), every tier.**
- Only the virtual resolver `10.111.222.1/32` is routed into the interface, so other traffic
  never touches it.
- Each query is checked against the web shield: signed lists, heuristics and the user's lists.
  A blocked name is answered with `0.0.0.0` or `::`.
- Allowed queries are forwarded to the network's own resolvers, which Kotlin reads from
  `LinkProperties`.
- The app excludes itself (`addDisallowedApplication`), so forwarding sockets cannot loop back
  into the interface.

**Secure VPN (WireGuard).**
- The same `ss-vpn` client as the desktop, routing `0.0.0.0/0`.
- The client's tunnel address is derived from its key, as on the desktop.
- DNS goes to the gateway (`.1`) and is filtered before it enters the tunnel.
- The UDP socket is passed to `VpnService.protect()` through the new
  `Client::start_with(…, prepare)` hook, before the first handshake.
- Free tier: automatic location only, plus the 500 MB monthly allowance (`vpn.usage`, shared
  logic with the desktop). When the allowance runs out, the service falls back to the web shield.

**Per-app rules.** Packages the user excludes are passed to `addDisallowedApplication`.

**Kill switch.** If the tunnel fails, the interface stays up and traffic goes nowhere (fail
closed). Android's own *Always-on VPN* plus *Block connections without VPN* settings cover
reboots and the time the app is killed (`SUPPORTS_ALWAYS_ON`). An app cannot enforce that by
itself, so the UI links to the setting.

**IPv6.** Neither mode routes IPv6 into the interface (R-79).

## Decision 3 — Scanning without special privileges
**Installed apps.**
- `QUERY_ALL_PACKAGES`, a permitted core use for antivirus apps.
- APKs are world-readable, so the engine reads `sourceDir` directly.
- Clean hashes go to the cloud reputation service in one batched lookup.

**Permission risk.** `PermissionRisk` scores granted permissions and declared privileged services
(accessibility, device admin, notification listener). It adds weight for:
- banking-trojan combinations (SMS plus overlay or accessibility);
- stalkerware combinations (microphone, background location and messages);
- side-loading.

System apps are scored down.

**On-install scanning.** Since Android 8, package broadcasts cannot be declared in the manifest.
Two mechanisms cover this:
- while protection runs, the VPN service registers a receiver and scans each new or updated
  package at once;
- an hourly WorkManager job scans `getChangedPackages(seq)`, so nothing is missed while the app
  is closed.

**Files.** The Storage Access Framework (SAF) gives the app a descriptor; the engine reads
`/proc/self/fd/N`, so no storage permission is needed.

## Decision 4 — SMS and call filter without SMS permissions
**Messages.**
- A `NotificationListenerService` reads the text of notifications from the default SMS app and
  common messengers.
- `LinkExtractor` finds links, including bare `host/path` forms, and the web shield checks each
  one. Dangerous links raise a high-priority alert.
- This avoids `READ_SMS`/`RECEIVE_SMS`, which Play restricts to default SMS apps, and covers chat
  apps too.

**Calls.** A `CallScreeningService` (call-screening role) applies `CallRules`:
- contacts are always allowed;
- block lists and prefixes, and optionally hidden numbers, are rejected;
- optionally, unknown callers are silenced.

## Decision 5 — Wi-Fi check
`WifiCheck` is pure logic and unit-tested. It classifies the connected network's security:
- from `WifiInfo.currentSecurityType` on Android 12 and later;
- from scan capabilities on older versions.

It also flags rogue access points: a network with the same SSID but a different BSSID and a
different, especially weaker, security is reported as a possible evil twin. This needs location
permission for scan results. Captive portals and unencrypted DNS are reported as well.

## Decision 6 — Anti-theft: commands only the owner can make
Commands are created in the browser by the web console (`/console`, served by `ss-api` under a
strict CSP):
- The console derives the account keys in the page using the same Argon2id parameters, with the
  pinned hash-wasm build.
- It signs in with a **console session**: no device, 1-hour lifetime, limited to `/v1/me`,
  `/v1/devices/…` and `/v1/sessions`, and never able to change the password.
- It sends the command with
  `mac = HMAC(HMAC(sync_key, "antitheft-v1"), "ss-cmd-v1|dev|kind|nonce|issued_at|message")`.

The server stores commands (`device_commands`, 30 per hour per user) and **cannot forge them**:
`sync_key` never leaves the clients. The phone polls `GET /v1/device/commands` with WorkManager
every 15 minutes; there is no push service, so no Google Play services dependency. The core then
checks:
- the MAC, in constant time;
- freshness: at most 24 h old and 10 minutes of clock skew;
- replay, against a nonce log of 500 entries.

Rejected commands are reported back as `rejected`.

**Effects.**
- Lock: `DevicePolicyManager.lockNow`, with the owner's message shown as a notification.
- Wipe: `wipeData`.
- Siren: a 30-second alarm-stream tone at full volume.
- Locate: `getCurrentLocation`, falling back to the last known fix. The result is sealed with
  `sync_key` (AES-GCM, AAD `ss-sync-v1|location`), so only the owner's console can read it; the
  server deletes results after 24 h and commands after 7 days.

Lock and wipe need device admin, which the user grants explicitly in the Protect tab.

## Consequences
- The engine, the DNS verdicts and the WireGuard data plane are host-tested in `ss-mobile`. That
  includes a socketpair stand-in for the interface: block, forward, status, quota.
- The Kotlin logic (risk, Wi-Fi, links, call rules, command parsing) is JVM-tested.
- No emulator test runs in CI or here, because there is no KVM (R-80). Lint and the release
  build run in CI.
- Release APKs are signed with an upload keystore kept outside the repository
  (`SS_ANDROID_KEYSTORE`, like the signature key). CI builds an unsigned APK.
- iOS (Phase 11) reuses `ss-mobile` through a C ABI. The JSON `call` dispatcher is the shared
  surface.
