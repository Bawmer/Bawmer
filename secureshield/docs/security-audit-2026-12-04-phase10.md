# Security audit — Phase 10: Android app, anti-theft, portable build (2026-12-04)

**Scope.** At commit `8a1b7c4` and earlier on the branch (release 0.10.0 plus the portable zip):
- `ss-mobile` (JNI surface, core, DNS filter, packet parser, VPN planning and engines);
- the Android app (`apps/android`: manifest and exported components, VpnService, scanners,
  notification listener, call screening, anti-theft worker, account screen);
- the anti-theft backend (`ss-api`: `device_commands`, console sessions, `/console` assets and
  CSP) and the command crypto in `ss-account::antitheft`;
- the Windows portable scripts (`installer/windows/portable`).

**Method.** Manual review along the trust boundaries, with a regression test for every code fix:
- a stolen console token vs the account;
- the account server (or a database leak) vs the phone;
- other apps on the phone vs SecureShield;
- the network vs the VPN;
- the user's folder vs the elevated portable engine.

**Threat model.**
- The server stores and relays but must not be able to control phones.
- Other apps on the phone are untrusted.
- Console sessions live in a browser tab.
- The portable engine runs elevated from wherever the user unpacked it.

## Fixed in this audit

| # | Severity | Finding | Fix | Regression test |
|---|---|---|---|---|
| C-01 | **Medium** | **Console sessions reached account-changing endpoints.** The console allowlist matched path *prefixes* (`/v1/me`, `/v1/devices/`), so a one-hour console token could also delete the account (`DELETE /v1/me`), turn 2FA off or set up new 2FA (`/v1/me/totp/*`), and remove the lost phone from the account (`DELETE /v1/devices/{id}`). That last one silently stops anti-theft. Only `/v1/me/password` was excluded explicitly. A token stolen from the browser, or a mistaken click, was enough. ADR-0017 promised the console could not change the account. | Exact method and path allowlist (`console_allowed`):<br>• `GET /v1/me`<br>• `GET`/`POST /v1/devices/{id}/commands`<br>• `DELETE /v1/sessions`<br>Everything else returns 403 `console_session`. | `antitheft_console_commands_are_end_to_end_authenticated`: account deletion, 2FA setup/disable and device removal now return 403 |
| C-02 | **Medium** | **IPv6 leaked around the Secure VPN.** WireGuard mode routed only `0.0.0.0/0` into the interface. On IPv6 networks, apps reached IPv6 hosts directly, outside the tunnel and around the DNS filter, with the user's real address. | IPv6 is routed into the interface (`::/0`, ULA address `fd00:5ec:5ec::2/128`) and dropped there, so apps fall back to IPv4 through the tunnel. The tunnel still carries IPv4 only. | `filtered_io_drops_ipv6_and_answers_blocked_dns`; plan test checks `::/0` |
| C-03 | Low | **Replay window from count-based pruning.** The phone kept the last 500 command nonces, but a command stays valid for 24 h. If the owner sent more than 500 commands in a day, a malicious server could replay an evicted one (for example a *wipe*) while it was still fresh. | The log stores `(nonce, issued_at)` and drops an entry only once its command could no longer pass the freshness check (24 h plus 10 min skew). There is a 20 000-entry cap; the server allows 30 commands per hour. The 0.10.0 log format is migrated. | `replay_log_keeps_every_nonce_that_could_still_verify` |
| C-04 | Low | **Command injection in the portable start/stop scripts.** The script path was put inside a single-quoted PowerShell string for elevation, so a folder name containing `'` could inject PowerShell. That code then ran *elevated* after the user accepted the UAC prompt. | The path is passed in an environment variable (`$env:SS_SELF`), never in the command text. | Reviewed (cmd scripts; no Windows runner for the portable flow yet) |
| C-05 | Low | **Account server status not final.** A phone could report again on a finished command: replace a `done` location, or turn a `rejected` forgery into `done`. | Reports only update `pending` or `delivered` commands. | API suite (existing anti-theft flow) |
| C-06 | Low | **Loopback account server on Android.** The desktop allows `http://127.0.0.1` for local development. On a phone any app can listen there and pose as the account server for a user talked into setting it. | Release builds of `ss-mobile` accept only `https://` servers; the dev trust-store feature keeps the exception. | `envelope_dispatch_and_errors` |

## Reviewed, no change needed
- **Command authenticity.** MAC over device, kind, nonce, time and message with a key derived
  from the sync key, compared in constant time on the phone. The server cannot forge commands
  (`device_commands` holds only MACs); the integration test checks a forged command is rejected
  and reported.
- **Exported Android components.** Each is either protected or harmless:
  - The VPN, call screening, notification listener and device admin are each protected by their
    system `BIND_*` permission.
  - The boot receiver is not exported.
  - Package broadcasts are protected broadcasts, so other apps cannot fake an install.
  - The share target only fills the link checker.
- **App data.** Backup is off and data extraction is excluded. Debug signature keys are
  compiled out of release builds (`dev-trust-store` off). Bundles are verified against the
  pinned key, with downgrades refused.
- **JNI boundary.** JSON only, no pointers, panics caught, no `unsafe` blocks (checked in CI).
- **DNS filter on the interface.** Packets from local apps are parsed with bounds checks and
  checksum validation. Upstream answers must match the query's ID and question, and at most 64
  queries are in flight.
- **Console page.**
  - CSP: `default-src 'none'`, scripts from self plus `wasm-unsafe-eval` only,
    `frame-ancestors 'none'`.
  - No `innerHTML`.
  - Token and keys stay in memory only.
  - The Argon2 build is pinned by SHA-256.
  - Login uses the account lockout (10 failures per 15 min).

## Accepted
| # | Item | Reason |
|---|---|---|
| C-A1 | Every signed-in device holds the sync key and can therefore sign anti-theft commands. | Inherent to end-to-end keys. Removing a device revokes its sessions, so it can no longer queue commands; changing the password rotates the key. |
| C-A2 | The portable engine runs elevated from a user-writable folder, so another program running as the user can swap `ssd.exe` or `wintun.dll` before the next start. | Inherent to portable elevated tools. `README-PORTABLE.txt` now says to keep the folder admin-writable only; the installer (Program Files) is the recommended path. |
| C-A3 | In VPN mode, apps that use their own resolvers or DoH bypass the DNS filter (their traffic still goes through the tunnel). | Same as the desktop. The web shield covers the system resolver; tracked as R-79. |
| C-A4 | The notification listener sees the text of messaging-app notifications. | Processed on the phone only. Only extracted links are checked, against the local web shield; nothing is stored. |
