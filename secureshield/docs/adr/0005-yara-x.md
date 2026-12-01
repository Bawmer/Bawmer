# ADR-0005 — YARA-X as the signature rule engine

- Status: Accepted (Phase 0, implemented in Phase 1)
- Date: 2026-12-01

## Options
1. **libyara** (C) via `yara` crate — mature, but C parser in-process inside a SYSTEM service.
2. **YARA-X** (`yara-x` crate, Rust, by VirusTotal) — memory-safe, compatible with the vast
   majority of YARA rules, compiled rule sets serialisable.
3. Own matcher only — no ecosystem.

## Decision
YARA-X (pinned exact version), plus our own SHA-256 hash sets for exact-match signatures.
Compiled rules are shipped inside our signed bundle format (`ss-sigdb`), never compiled from
untrusted text on the client.

ClamAV signatures: the ClamAV DB is GPL-licensed data; we **do not** embed or convert it
into the proprietary product without legal review (risk R-05). The baseline feed uses
permissively licensed YARA rule sets plus EICAR/test signatures we author.
