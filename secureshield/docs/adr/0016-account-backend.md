# ADR-0016 — Account backend, licensing, billing, cloud reputation and telemetry

- Status: Accepted (Phase 9)
- Date: 2026-12-03
- Supersedes: the "Go service" lines of ADR-0001 and ADR-0004 (backend language)
- Crates: `ss-api` (server: Axum + PostgreSQL), `ss-account` (client library),
  `ss-service::account` (license refresh, cloud layer, telemetry), `ssctl account`, dashboard
  Account page; deployment in `backend/docker-compose.yml` (API, Postgres, Caddy)

## Context
Master spec §3.10 asks for:
- e-mail/password accounts with TOTP 2FA;
- a device list (Premium: 5–10 devices);
- subscription management: plans, a 30-day trial, cancel/renew;
- a local license cache with server verification and a 14-day offline grace period;
- end-to-end encrypted sync of settings, exclusions and monitored e-mails.

§4 adds: an API on PostgreSQL, a signature CDN, Stripe/Paddle billing, breach ingestion, a hash
reputation service (bloom filter + index) and opt-in anonymous telemetry.

Until now the tier was a local setting (R-38), the breach feed shipped as salted keys in the
bundle (R-55) and the agent had no cloud layer (R-47).

## Decision 1 — Rust for the backend, not Go
ADR-0001 and ADR-0004 named Go. We chose Rust (Axum, tokio-postgres) for these reasons:
- **Shared code.** The token format, license claims, breach keys (`ss-sigdb::BreachSource`) and
  key derivation are the same crates the client uses, so they cannot drift apart. The API's
  integration test drives the real `ss-account` client against the real server.
- **One toolchain.** The same lints (clippy pedantic, `unsafe` forbidden), `cargo deny`,
  coverage gate and SBOM apply to the server.
- **Small footprint.** One binary on a `debian:slim` image, no runtime.

Cost: a smaller hiring pool than Go for backend work, and slower compiles. Accepted.

## Decision 2 — zero-knowledge sign-in
The password never leaves the device. The client derives:
- `master = Argon2id(password, salt = "secureshield-account|" + email)`, with 64 MiB, t=3;
- `auth_key = HMAC(master, "auth")`, which is sent to the server;
- `sync_key = HMAC(master, "sync")`, which never leaves the device.

The server stores only Argon2id(auth_key). A database leak therefore does not reveal what is
needed to decrypt sync data.

Sessions are random 32-byte bearer tokens, stored as SHA-256 hashes. They last 30 days and
renew (sliding) once fewer than 15 days remain. On the client, the token and `sync_key` are
wrapped with DPAPI (`keyprotect`).

Accepted cost: no server-side password reset. A forgotten password means a new account; the
subscription is moved by support.

## Decision 3 — signed license tokens, verified offline
`GET /v1/license` returns `b64url(claims).b64url(Ed25519 signature)`. The claims are:
- user, device and status;
- `until` and `started`;
- `iat`, and `exp` = iat + 14 days;
- `kid`.

The client accepts a token only if:
- it verifies against a key pinned in the binary (`PINNED_LICENSE_KEYS`) or set by an
  administrator;
- its user and device match the session.

The client stores the status with `verified_at = min(now, iat)`. The existing store logic then
applies:
- full Premium for 14 days after the last verification;
- a grace banner ("n days left") during those 14 days;
- `verification_required` and Free once they run out.

The service refreshes every 6 hours, retrying every 30 minutes after a failure. A 401 signs the
device out and drops it to Free.

The production signing seed is kept offline with the release key. Only the public key is in the
code. `ss-api keygen <file>` creates a seed exactly once; it never overwrites an existing one.

## Decision 4 — billing through hosted checkout and verified webhooks
The client never handles card data:
- `POST /v1/checkout` returns a Paddle checkout URL or a Stripe Payment Link, carrying the user
  id; the dashboard opens it in the browser;
- webhooks set the subscription state.

Webhook handling:
- Paddle signatures (`ts=…;h1=HMAC(ts:body)`) and Stripe signatures (`t=…,v1=HMAC(t.body)`) are
  verified with a 5-minute tolerance and constant-time comparison.
- Events are de-duplicated by provider event id: a replay changes nothing.
- An event for an unknown user is answered 409 and not recorded, so the provider retries it.

Cancel and resume call the provider API at the period end (Paddle `scheduled_change`, Stripe
`cancel_at_period_end`). Deleting an account is refused while a paid subscription still renews.

`SS_API_MOCK_BILLING=1` enables a fake checkout for demos and tests. It is off by default and
returns 404 when off. Without provider configuration, checkout answers 503
`billing_unconfigured`.

Plans:

| Plan | Price | Devices |
|---|---|---|
| Free | — | 1 |
| Monthly | €6.99 | 10 |
| Yearly | €59.99 | 10 |

The 30-day trial can be started once per account, and not after any subscription.

## Decision 5 — cloud reputation is a fifth scan layer that fails open
After the local layers (hashes, YARA-X, heuristics), the agent sends files that came out
Clean or unknown to `POST /v1/reputation`:
- SHA-256 hashes only, in batches of up to 500;
- never file names, paths or contents.

On the server:
- a bloom filter (k=7, 10 bits per entry) rebuilt from `reputation_hashes` answers most misses
  without touching the database;
- hits are confirmed in the indexed table.

On the client:
- results are cached for 1 hour, both positive and negative;
- after a failure, lookups back off for 5 minutes;
- a failure never blocks a scan;
- the switch is on by default and can be turned off in the dashboard or with
  `ssctl account cloud off`.

## Decision 6 — breach lookups by k-anonymity range
`POST /v1/breach/range` takes the first 5 hex characters (20 bits) of the salted address key and
returns every key in that range, with its breach records. Matching happens on the device: the
server never learns which address is watched.

The API side requires Premium (Feature::BreachMonitor) and is rate-limited to 300/h. Breach
sources are ingested with `ss-api seed <dir>`, using the same compiler as the signed bundle.
The bundle path stays for offline use.

## Decision 7 — telemetry is opt-in, coarse and anonymous
Telemetry is off by default. When enabled:
- the install id is random and rotates monthly;
- events come from an allowlist (`app_start`, `scan_completed`, `threat_blocked`, …);
- properties are checked against per-event rules: small integers and enumerated strings only.

Server handling:
- ingest goes into a queue table, drained with `SKIP LOCKED` into `telemetry_events` (by day);
- events are deleted after 90 days.

No IP address is stored. Rate limits use the address only in memory.

## Decision 8 — end-to-end encrypted sync with optimistic concurrency
Three kinds of documents are synced:
- `settings`: web, VPN, update interval and cloud switch;
- `exclusions`;
- `breach_emails`.

Each is sealed on the device with AES-256-GCM under `sync_key`, using
AAD `ss-sync-v1|<kind>` (so documents cannot be swapped between kinds). The server stores
ciphertext and a version number:
- a PUT carries `base_version`;
- a stale write gets 409 with the current version, and the client merges and retries.

Sync is limited to 256 KiB per document and requires Premium (Feature::MultiDevice).

## Decision 9 — deployment
`backend/docker-compose.yml` runs four services:
- **postgres** (16);
- **keygen**: a one-shot that creates the seed in a volume;
- **ss-api**: unprivileged user, read-only key volume, not published;
- **Caddy**: TLS via Let's Encrypt or its internal CA, reverse proxy for `/v1/*`, and static
  `/sig/*` for signed signature bundles (the "signature CDN"). Clients still verify bundle
  signatures, so a compromised CDN cannot push content.

Other runtime details:
- migrations run at start;
- a background purge removes expired sessions, devices inactive for 180 days, webhook records
  older than 30 days, telemetry older than 90 days and audit entries older than 1 year;
- rate limits are in-process (see R-71).

Redis (named in §4) is not used. Postgres plus in-process limits cover one API instance; Redis
comes with horizontal scaling.

## Consequences
- The tier is no longer a local setting. An administrator can still edit the local license
  cache, but only within the 14-day verification window (R-38 → R-74).
- The dashboard Account page covers:
  - sign-in and registration, a 2FA code step, and device-limit replacement;
  - plan, renewal, trial and upgrade;
  - devices;
  - plan comparison;
  - grace and expiry banners;
  - cloud and telemetry switches.
- `ssctl account` covers everything, including TOTP setup, password change, account deletion and
  sync.
- Deferred:
  - OAuth (Google/Apple) sign-in;
  - e-mail verification and password-reset e-mails (needs a mail provider);
  - Redis and multi-instance rate limits;
  - an admin console;
  - invoice/VAT handling, which Paddle covers as merchant of record.
