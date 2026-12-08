# Security audit — 0.11.0 changes (2026-12-08)

Scope: everything after the Phase 10 audit (0.10.1 → 0.11.0): Lifetime licence and billing
webhooks, signed VPN directory, stealth transport and relay, China mode (service, Android),
account deletion (app and web console), backend config, plus `cargo deny` on the full tree.
Method: code review, existing and new tests, `cargo deny check`, clippy (Linux + Windows).

## Findings

| ID | Severity | Area | Finding | Status |
|---|---|---|---|---|
| D-01 | **High** | `ss-api` billing | A Lifetime licence was granted for **any** one-time payment: Stripe `checkout.session.completed` (mode=payment) only checked `payment_status` and the buyer-supplied `client_reference_id`; Paddle trusted `custom_data.plan="lifetime"`, which is set in the buyer's browser. Paying for a cheaper one-time product (or a tampered checkout) gave permanent Premium. | Fixed: the payment must reach the Lifetime price (`SS_API_LIFETIME_PRICE_MINOR`, default 14 999) in the Lifetime currency (`SS_API_LIFETIME_CURRENCY`, default EUR), Paddle status must be `completed`; optional strict match on `SS_API_PADDLE_LIFETIME_PRICE` (`pri_…`) / `SS_API_STRIPE_LIFETIME_PAYMENT_LINK` (`plink_…`). Rejections are written to the audit log. Tests: cheap EUR, wrong currency, cheap Paddle with `plan=lifetime`. |
| D-02 | Medium | `ss-vpn` stealth relay | The connection counter was not released when a connection thread could not be spawned (thread/memory exhaustion); after 1 024 failures the relay refused every client until restart. | Fixed. |
| D-03 | Medium | Dependencies | 14 RustSec advisories in `wasmtime` 48.0.10 (used by YARA-X for rule execution; rules are signed, so reachability is low) and 3 in `serde_json` 1.0.154 (incl. stack overflow on deeply nested untrusted JSON — reachable from webhook and API bodies). CI would have failed `cargo deny` on its next run. | Fixed: `wasmtime` 48.0.11, `serde_json` 1.0.157; `cargo deny check`: advisories, bans, licenses, sources ok. |
| D-04 | Low | `ss-api` billing | Any Stripe `charge.refunded`, including a partial refund, revoked a Lifetime licence. | Fixed: only a full refund (`refunded: true`) revokes. |

## Reviewed, no change needed

- **Stealth upgrade token** is an HMAC over the gateway's *public* key: it is camouflage
  (lets the relay show a decoy to scanners), not access control. The relay only forwards to the
  gateway's own WireGuard port, and WireGuard authenticates both peers, so a valid token gives
  nothing beyond what UDP access already gives. Constant-time verify, ±2 min window.
- **No certificate pin → any certificate accepted** by the client: confidentiality and
  authenticity still come from WireGuard inside; documented in ADR-0018.
- **Relay limits:** 8 KiB head limit, 10 s head deadline, 1 024 connections, 5 min idle, frames
  bounded to 128 KiB. Slow-connection exhaustion (R-85 related) stays a residual risk.
- **Signed directory:** Ed25519 over the exact JSON, pinned keys, version check, rollback guard
  (`issued_at`), each gateway validated, demo flag cleared. No cross-protocol confusion with
  licence tokens (those sign base64url text, which can never parse as the JSON document).
- **China mode fails closed:** kill switch forced on; on transport loss the tunnel is closed
  with the kill switch held and the next candidate is tried; mainland exits never selected.
- **Web-console account deletion:** exact-path allow (`DELETE /v1/me`), requires the
  password-derived key (rate-limited re-auth), bearer token in memory (no cookies → no CSRF).
  Test covers wrong key (401) and success (204, sessions gone).
- **Android account deletion:** password cleared from state after the call; same agent path
  as the desktop CLI.

## Operator action

Set `SS_API_LIFETIME_PRICE_MINOR`/`SS_API_LIFETIME_CURRENCY` if the Lifetime price differs from
EUR 149.99, and preferably `SS_API_STRIPE_LIFETIME_PAYMENT_LINK` / `SS_API_PADDLE_LIFETIME_PRICE`.
Lower-priced Lifetime promotions must lower `SS_API_LIFETIME_PRICE_MINOR`.
