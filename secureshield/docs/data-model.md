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

## Server (backend, PostgreSQL — `crates/ss-api/migrations`, ADR-0016)

| Table | Key fields | Retention |
|---|---|---|
| **users** | id, email (normalised, unique), auth_hash (Argon2id of the client-derived auth key — never the password), totp_secret / totp_pending (base32), totp_last_step, locale, created_at, trial_started_at | until the user deletes the account (`DELETE /v1/me` from a device, the Android app or the web console, immediate; refused while a paid subscription renews) |
| **devices** | id, user_id, name, platform, created_at, last_seen_day (a date, never a timestamp) | until removed; purged after 180 days without use |
| **sessions** | token_hash (SHA-256 of the bearer token), user_id, device_id (NULL for web-console sessions), console (bool), created_at, expires_at | 30 days, sliding; console sessions 1 hour, limited to `/v1/me`, `/v1/devices/…`, `/v1/sessions`; purged on expiry, logout, password change (others) or device removal |
| **device_commands** | id, user_id, device_id, kind (lock/locate/siren/wipe), payload (nonce, issued_at, message ≤ 200 chars, MAC by the owner's sync-derived key — the server cannot forge commands), status (pending/delivered/done/rejected/failed), result (location sealed with the sync key, ≤ 4 KiB), created_at, updated_at | results cleared after 24 h, commands deleted after 7 days (ADR-0017) |
| **subscriptions** | user_id, provider (paddle/stripe/mock), provider_subscription, provider_customer, status, paid_until, cancel_at_period_end, updated_at | account lifetime (invoices stay with the merchant of record, Paddle/Stripe) |
| **webhook_events** | provider, event_id (replay guard), received_at | 30 days |
| **reputation_hashes** | sha256, level (clean/suspicious/malicious), name, source, updated_at | indefinite (no personal data) |
| **breach_records** | id, data (source name, date, exposed fields, guidance) | per source licence |
| **breach_keys** | key = `sha256("ss-breach-v1\|" + normalised address)`, breach_id; served only by 20-bit range (k-anonymity) | per source licence |
| **telemetry_queue → telemetry_events** | random install_id (rotated monthly), event (allowlist), props (validated), day | queue drained continuously; events 90 days; opt-in only, no IP stored |
| **sync_docs** | user_id, kind (settings / exclusions / breach_emails), version, ciphertext (AES-256-GCM under a key the server never sees), updated_at | until replaced or the account is deleted |
| **audit_log** | ts, user_id (NULL after account deletion), action, detail | 1 year |

VPN locations are a static catalogue (`ss-vpn::locations`); the published gateway list is a JSON
file signed on request (`/v1/vpn/directory`, no personal data). Not yet built (later phases): **VpnAccountKey / VpnUsage** (hosted VPN control
plane: keys ≤ 24 h, monthly byte counts for the Free quota only, kept 2 months) and
**SignatureBundle** metadata (bundles are static files on the CDN today).

## Never collected
Browsing history, DNS queries, VPN source IPs, VPN connection timestamps, traffic contents,
vault plaintext, master password, file contents (except explicit per-file sample submission).
