# Data model (v1)

Implemented locally in Phase 1: `crates/ss-store/migrations/0001_init.sql` (retention job: `Store::apply_retention`).

Schemas become SQLite migrations in `ss-store` (Phase 1, local) and PostgreSQL migrations in
`backend/` (Phase 9). Every field states **retention** and whether it **leaves the device**.

Legend for *Leaves device*: **No** · **Server** (sent to our backend, TLS) · **E2E** (leaves only
end-to-end encrypted; server cannot read) · **Opt-in** (only with telemetry consent).

## Local (client, SQLite)

| Entity | Key fields | Retention | Leaves device |
|---|---|---|---|
| **Setting** | key, value_json, updated_at. Keys in use: `update.source`, `update.interval_hours`, `update.last_check`, `update.last_success`, `update.last_error`, `update.manifest_version` | until changed | E2E (sync, Premium) |
| **Exclusion** | id, kind (path/hash/process/publisher), value, created_at, created_by | until removed | E2E (sync) |
| **ScanTask** | id, kind (quick/full/custom/scheduled), targets, started_at, finished_at, files_scanned, threats_found, status | 90 days | No |
| **Schedule** | id, kind (quick/full), cadence (daily/weekly), weekday, hour, minute (local time), enabled, created_at, last_run (migration 0003) | until removed | E2E (sync) |
| **ThreatEvent** | id, ts, path, sha256, detection_name, layer, level, confidence, action (blocked/quarantined/allowed/ignored), process_path | 180 days | sha256 + detection_name: Opt-in |
| **QuarantineItem** | id, original_path, sha256, size, detection_name, layer, quarantined_at, blob_ref, key_id | until restored/deleted; auto-purge after 30 days (configurable, scheduler in Phase 2) | No (file sample upload: explicit per-file consent only) |
| **SignatureVersion** | version (monotonic u64), published_at, sha256, applied_at, previous_version | last 2 kept for rollback | No |
| **RuleVersion / ModelVersion** | id, kind, version, sha256, applied_at | last 2 kept | No |
| **VerdictCache** | path, size, mtime_ns, sig_version, sha256, level (non-threats only). Phase 2 switches the key to NTFS file ID + USN | invalidated on sigdb change, rollback, exclusion change | No |
| **VpnSession** | id, location_id, protocol, started_at, ended_at, bytes_up, bytes_down | 30 days (local stats only) | bytes total only, for Free quota: Server (no timestamps/IPs) |
| **WebEvent** | id, ts, source (dns/browser/email), host, url (≤ 1000 chars), category, action (block/warn/proceed), reason (migration 0005; deduplicated 60 s, ≤ 120/min) | 30 days | No (aggregate block counts for cloud reputation: Opt-in, Phase 9) |
| **VaultEntry** | In the user's `vault.ssv`, not in SQLite (ADR-0014): id, rev, updated, nonce, ct (AES-256-GCM under the data key; AAD binds vault id, entry id, revision). Header: vault_id, Argon2id params + salt, wrapped data key | until deleted | E2E (sync, Phase 9) |
| **BreachWatch** | In the user's `monitor.json`: watched addresses (normalised), findings (breach id, name, date, exposed fields, first_seen, resolved), last check + data version, last report month | until removed | No (lookups send salted address keys to the local service only) |
| **TrackerDaily** | `tracker_daily` (migration 0006): day, owner (company on the signed list or "Other"), count | 400 days | No |
| **UserPrefs (performance/browser)** | Files in the user folder (`%APPDATA%\SecureShield`): `dnd.json` (mode off/auto/on), `banks.json` (Bank Mode hosts), `SecureBrowser/` (isolated Chromium profile); Bank Mode profiles are temporary and deleted on exit (ADR-0015) | until changed / session end | No |
| **AuditLog** | id, ts, actor (user/service/policy), action, target | 1 year | No |
| **License (cache)** | status, paid_until / started_at, last_verified_at, signed_token | until replaced | — (comes from server) |

## Server (backend, PostgreSQL)

| Entity | Key fields | Retention |
|---|---|---|
| **User** | id, email (unique), password_hash (Argon2id), totp_secret_enc, created_at, locale | account lifetime; delete within 30 days of request |
| **Device** | id, user_id, platform, name, public_key, last_seen_day (date, not timestamp) | until removed; 180 days inactivity → purge |
| **Subscription** | id, user_id, provider (paddle/stripe), provider_ref, status, tier, paid_until, trial_started_at | account lifetime + 10 years for invoices (German HGB/AO) |
| **VpnLocation** | id, country, city, flags (streaming/p2p), gateway_pool | static |
| **VpnAccountKey** | device_id, wg_public_key, issued_at, expires_at (≤24 h) | deleted on expiry |
| **VpnUsage** | device_id, month, bytes_total | 2 months (Free quota only) |
| **BreachSubscription** | id, user_id, address key (same salted SHA-256 as the bundle), verified_at — Phase 9; in the MVP the watch list stays on the device | until removed |
| **BreachRecord** | id, source_name, breach_date, exposed_fields[], address keys `sha256("ss-breach-v1\|" + normalised address)`; shipped to clients in the signed bundle (`BundleBody.breaches`) | per source licence |
| **ReputationHash** | sha256, level, first_seen, last_seen, source | indefinite (no personal data) |
| **SignatureBundle** | version, url, sha256, signature, published_at | indefinite |
| **TelemetryEvent** | random install_id (rotated monthly), event, props_json, day | 90 days, opt-in only |

## Never collected
Browsing history, DNS queries, VPN source IPs, VPN connection timestamps, traffic contents,
vault plaintext, master password, file contents (except explicit per-file sample submission).
