# ADR-0003 — Free + Premium subscription and entitlements

- Status: Accepted (answer to clarifying question 2)
- Date: 2026-12-01
- Implemented in: `crates/ss-core/src/entitlement.rs`

## Decision
| | Free | Trial (30 days) | Premium |
|---|---|---|---|
| On-demand + real-time AV, quarantine, auto-updates | ✅ | ✅ | ✅ |
| VPN | 500 MiB/month, auto location, default kill switch | unlimited | unlimited, all locations, kill-switch config, split tunnel |
| Ransomware, behaviour, firewall, web/email shield | – | ✅ | ✅ |
| Vault, breach monitor, cleanup, bank mode | – | ✅ | ✅ |
| Devices | 1 | 10 | 10 |

Rules:
1. **Protection never drops below Free.** Expired/unverified Premium → Free, never "off".
2. **Offline grace 14 days** after the last signature-verified server check.
3. Clock rollback grants no extra grace (elapsed time saturates at 0).
4. Premium badges appear only on Premium features; no nag on launch, no pre-ticked upsells.
5. Server is authoritative; the client cache is a signed JWT-like token (Phase 9) — the
   gate logic is shared so client and server agree.

Billing provider: **Paddle** as merchant of record by default (handles EU VAT); Stripe
adapter behind the same interface. Both arrive in Phase 9 with mock webhooks locally.
