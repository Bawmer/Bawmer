# ADR-0018 — International VPN locations, China stealth mode, Lifetime licence

- Status: Accepted (release 0.11.0)
- Date: 2026-12-04
- Code: `ss-vpn::{locations, stealth, directory}`, `ss-gateway --stealth-port`,
  `ss-api` (`/v1/vpn/directory`, Lifetime plan), `ss-service::vpn` (China mode, fail-over),
  `ss-mobile::vpn`, desktop/Android VPN pages. Operator guide: `docs/vpn-locations.md`.

## Context
Users asked for VPN exits worldwide, for a mode that works **inside mainland China** (where the
Great Firewall blocks WireGuard/UDP and most VPN protocols), for exits **in** China, and for a
licence that does not expire.

## Decision 1 — Location catalogue + signed directory
A static catalogue of 49 locations (5 regions) gives ids, names, a China-route rank and a
`mainland_cn` flag. Which locations exist at runtime is decided by the **gateway directory**, which
the account server signs with the licence key (Ed25519) and clients verify with the keys they
already pin. The directory is versioned by `issued_at`; older lists are ignored (no rollback).
The demo gateways and admin-added gateways are merged in; ids stay unique.
*Why:* adding a server is an operator change (edit a JSON file), not a client release, and a
compromised network or API host still cannot inject gateways.

## Decision 2 — Stealth transport: WireGuard inside TLS 1.3 on 443
The client opens TCP 443, completes a TLS 1.3 handshake (rustls; SNI = cover host name; optional
certificate pin), then sends an HTTP/1.1 `Upgrade: websocket` request whose bearer token is
`HMAC-SHA256(gateway public key, "ss-stealth-v1|" + unix minute)` (±2 min). WireGuard datagrams
are framed `len | padlen | payload | padding`; packets under 256 bytes get 0–96 random padding
bytes to blur the handshake's size signature. The relay on the gateway forwards to the local
WireGuard UDP port. Probes without a valid token get a plain nginx-style 404.
*Alternatives:* plain WireGuard on 443/UDP (blocked by protocol fingerprint), OpenVPN-over-TLS
(fingerprinted), Shadowsocks/V2Ray/Trojan (extra protocol stacks to maintain and audit; Trojan is
the closest design and the frame format leaves room to switch). WireGuard's own encryption still
protects the payload end to end; TLS adds camouflage, not secrecy.

## Decision 3 — China mode
One switch (desktop, Android, `ssctl vpn china on`). While on: only stealth-capable gateways, in
China-route order (HK, TW, JP, KR, SG, US West, CA West, JP-Osaka, Macau); **mainland exits never
used**; split tunnel off and kill switch forced; on connect failure or transport loss the service
moves to the next candidate. Android probes TCP 443 (4 s) and picks the first that answers.

## Decision 4 — Mainland-China exits are catalogue-only
`cn-sha`, `cn-bjs`, `cn-szx` exist in the catalogue but are not published. Operating them legally
requires an MIIT-licensed partner; they are switched on by adding gateways to the directory once
that is in place.

## Decision 5 — Lifetime licence
A one-time Premium purchase (EUR 149.99) stored as status `lifetime` with `paid_until` =
9999-12-31. Tokens carry `st="lifetime"`; clients evaluate it as Premium **without expiry and
without the 14-day re-verification requirement**. Stripe (`checkout.session.completed`,
mode=payment) and Paddle (`transaction.completed` without a subscription, `plan=lifetime`) grant
it; refunds revoke it. Operators can grant one with `ss-api grant-lifetime <email>`.

## Consequences
- TCP-over-TCP: slower than UDP on lossy links (R-84).
- Active probing/fingerprinting can still find relays (R-85).
- A refunded Lifetime licence stays active on an offline device until it next goes online (R-87).
- Account deletion is now possible from the Android app and the web console (Play policy).
