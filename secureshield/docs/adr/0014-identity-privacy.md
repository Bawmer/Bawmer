# ADR-0014 — Password vault, breach monitor and privacy dashboard (local-first)

- Status: Accepted (Phase 7)
- Date: 2026-12-03
- Crates: `ss-vault` (vault file, crypto, agent, TOTP, strength, audit, import/export,
  breach monitor state), `ss-platform::privacy` (camera/microphone/permissions),
  `ss-platform::term`; service module `ss-service/src/breach.rs`; `ssctl vault|breach|privacy`;
  dashboard pages Passwords, Breach Monitor, Privacy; extension autofill and tracker report

## Context
Master spec §3.6 asks for:
- a password manager (strong encryption, auto-lock, autofill, password health, TOTP, secure
  notes, imports);
- breach monitoring with alerts, guidance and a monthly report;
- a privacy dashboard (camera/microphone use and alerts, app permissions, trackers).

ADR-0004 keeps the MVP local-only; account, sync and the hosted breach feed come in Phase 9.

## Decision 1 — the vault is the user's, never the service's
The vault file lives in the user's profile (`%APPDATA%\SecureShield\vault.ssv`, `SS_VAULT`
overrides). Only the user's own processes open it. The SYSTEM service never handles vault
data, so a service compromise does not expose passwords. It also means an administrator
cannot read a locked vault without the master password.

## Decision 2 — file format and cryptography
- **KEK**: Argon2id(master password, 16-byte random salt).
  - Default cost: 64 MiB, 3 passes, 1 lane. Files below 19 MiB / 2 passes (the OWASP
    minimum) are refused.
  - The parameters are stored in the header and bound into the key AAD, so an attacker
    cannot lower them.
- **Data key**: 32 random bytes, wrapped by the KEK with AES-256-GCM. Changing the master
  password re-wraps only this key.
- **Entries**: one AES-256-GCM blob per entry, with a 96-bit random nonce.
  - AAD is `ssv1|entry|<vault id>|<entry id>|<revision>`, so blobs cannot be swapped between
    entries or vaults unnoticed.
  - Per-entry blobs keep the file ready for E2E sync (Phase 9). The server will only ever
    see these blobs.
- **Saves**: atomic (write a temp file, fsync, rename) and owner-only.
- **Limits**: master password ≥ 10 characters; 20 000 entries; 64 MiB per file.
- AES-256-GCM replaces the XChaCha20-Poly1305 placeholder in the data model. GCM is
  hardware-accelerated on every target, and random 96-bit nonces stay far below the
  collision bound at our scale (< 2^32 encryptions per key).

## Decision 3 — the vault agent
One process per user holds the unlocked vault: the dashboard, or `ssctl vault serve`
without it. Everything else talks to that process.
- **Endpoint**: `Endpoint::vault_for_current_user()`.
  - Windows: a named pipe whose DACL lists only the user's SID.
  - Unix: a 0600 socket.
  - Clients check the pipe owner before they send a password.
- **Auto-lock**: after 15 minutes without use; locking wipes the keys. The dashboard does
  not touch the idle timer in the background.
- **Throttling**: after 3 failed unlocks, wait 2^n seconds, up to 5 minutes.
- **Responses**: zeroized on drop (`Zeroizing`, wipe of JSON strings).
- **Tier**: creating and editing need Premium or the trial. Reading, copying, autofill,
  deleting and exporting always work: data is never held hostage.
- `ssctl vault` uses a running agent; without one it opens the vault in-process for that
  one command.

## Decision 4 — autofill through the existing native host
The extension never sees the vault list.
- `vault_find` returns titles and user names for the active tab's origin only.
- `vault_fill` releases one login only if its saved address matches the page.
  - The page must be on the saved host or one of its subdomains.
  - An http page never receives a login that was saved for https.
- The content script fills visible fields in the top frame and does not submit.
- The native host relays to the agent only for the pinned extension ID.

## Decision 5 — password health
- **Strength**: zxcvbn.
- **Findings**: weak (score < 3), reused (grouped by SHA-256 of the password), older than a
  year, saved for http.
- **Exposure check**:
  - Offline by default: SHA-1 prefixes from the signed bundle's password list, through the
    service (`PwnedRange`).
  - Optional online: the k-anonymity range API (5-character SHA-1 prefix, padded
    responses).

## Decision 6 — breach monitor without sending addresses anywhere
- **Bundle**: the signature bundle carries a breach catalogue plus address keys
  `sha256("ss-breach-v1|" + normalised address)`. Demo data is in
  `signatures/breaches.json`; the licensed feed comes in Phase 9.
- **Lookup**: the client sends at most 32 keys per request (`BreachCheck`). The service
  answers from the index in memory and stores nothing about the lookup.
- **Monitor file**: watched addresses, findings, "handled" marks and the last report month
  are in the user's `monitor.json`, not in the service database.
- **Re-check**: daily, and whenever the bundle's data version changes. New findings raise a
  notification.
- **Guidance**: each finding gets steps from its exposed fields (change password, reuse,
  2FA, phishing, statements) and the site's well-known change-password URL (RFC 8615).
- **Monthly report**: open/new breaches, password health (if the vault was checked), trackers
  blocked, camera/microphone apps. It is announced once at the start of the next month and is
  also available as `ssctl privacy report [--json]`.

## Decision 7 — privacy dashboard from what the OS already records
- **Windows**: the per-user CapabilityAccessManager consent store (the data behind
  Settings → Privacy).
  - Each app's Allow/Deny and its last use start/stop come from there.
  - Start with stop = 0 means "in use now".
  - Desktop apps are under `NonPackaged`.
  - Reading needs no privileges and installs nothing.
- **Linux**: `/proc/*/fd` links to `/dev/video*` and ALSA capture devices (current user's
  processes only); no permission store.
- **Alerts**: `UsageWatcher` polls every 2 s in the dashboard and notifies when an app starts
  using the camera or microphone. Apps already active when the dashboard starts are not
  announced.
- **Trackers**: the extension counts declarativeNetRequest matches per tracker network.
  - The rule-id→company map is built from the signed `owners` list.
  - It reports daily per-company counts to `tracker_daily` (migration 0006, 400 days).
  - No page addresses are kept.
  - The service accepts only owners on the signed list, plus "Other".

## Consequences
- The extension, `ssctl vault` and the dashboard share one unlocked vault per user and one
  auto-lock timer.
- Any process of the same user can talk to an unlocked agent (R-54). This is the same trust
  model as browser password stores.
- No sync and no recovery: a lost master password means a lost vault. The UI says so when
  the vault is created; export exists for backups.

## Alternatives rejected
- **Vault in the service (SYSTEM)**: one compromise would expose every user's passwords, and
  administrators would have access.
- **Windows Credential Manager / DPAPI-only vault**: no portable format for sync, and it is
  tied to the Windows logon secret.
- **Sending e-mail addresses (or plain SHA-1 hashes) to a lookup service**: avoided by the
  local index of salted keys. The Phase 9 feed keeps the same keys.
- **ETW / driver hooks for camera use**: the consent store gives the same "in use" signal
  without a driver.
