# ADR-0004 — Local-only MVP backend

- Status: Accepted (answer to clarifying question 3)
- Date: 2026-12-01

## Decision
Until hosting is chosen, every backend service runs locally via `docker compose`:

| Service | MVP implementation |
|---|---|
| API (accounts, licensing, devices) | Rust `ss-api` + PostgreSQL (ADR-0016; was Go) |
| Hash reputation | `ss-api`, bloom filter + Postgres index, seeded from local corpus |
| Signature CDN | static file server (Caddy) serving signed bundles |
| Breach data | local fixture dataset (no real breach data in repo) |
| Billing | Paddle/Stripe **sandbox** webhooks, replayed from fixtures |
| VPN gateways | 3 WireGuard containers on separate Docker networks named `eu-de`, `us-east`, `ap-sg` with injected latency (tc netem) to emulate regions |

The client talks to `https://localhost:8443` with a dev CA pinned only in debug builds.
All service configs are 12-factor so moving to AWS/GCP/DO later is a Terraform task, not
a rewrite.

## Consequences
- Throughput/latency figures for the VPN in MVP are lab numbers, not real-world.
- The no-logs VPN claim cannot be audited until real gateways exist (risk R-07).
