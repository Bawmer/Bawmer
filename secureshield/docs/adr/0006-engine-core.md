# ADR-0006 — Engine core (Phase 1)

- Status: Accepted
- Date: 2026-12-01
- Crates: `ss-sigdb`, `ss-engine`, `ss-store`, `ss-quarantine`, `ss-agent`, `ss-cli`

## Signature bundles (`ss-sigdb`)
- Format `SSSIGDB1`: fixed 60-byte header (version, published_at, signer key id, payload length),
  zstd-compressed JSON payload (YARA-X source + SHA-256 hash list), Ed25519 signature over
  header+payload. `verify_strict` is used (rejects malleable signatures).
- Signature is checked **before** decompression/parsing; payload capped at 64 MiB compressed /
  512 MiB decompressed.
- Install = verify → monotonic version check → full engine compile (validator) → write temp →
  fsync → rename. `previous.ssdb` is kept for one-step rollback; rollback re-verifies.
- **Deviation from ADR-0005:** bundles carry rule *source*, compiled on the client after
  signature verification. YARA-X's serialized compiled form is tied to the exact crate version,
  which would couple every signature release to engine releases. Source from a verified
  publisher carries the same trust; compile cost is ~ms for the baseline and is paid once per
  update. Revisit when the rule set exceeds ~50k rules.
- Trust anchors: `PINNED_RELEASE_KEYS` in `ss-agent` (empty until the Phase 12 key ceremony)
  plus `<data_dir>/trusted_keys.txt` for development.

## Scan pipeline (`ss-engine`, `ss-agent`)
Order per file: path exclusion → verdict cache → hash signatures (conclusive) → YARA-X →
heuristics → ZIP recursion (members go through the same layers) → hash exclusion → action.
- Verdict cache key: canonical path + size + mtime(ns) + signature version. Only non-threat
  verdicts are cached; threats are always re-evaluated. Cache is cleared on rollback and on any
  exclusion change.
- Heuristics are capped at confidence 89 → never "conclusive", never auto-quarantined
  (false-positive policy, R-04).
- Archive limits: depth 3, 10 000 members, 1 GiB unpacked, ratio > 200:1 on members > 1 MiB
  flags `Heur.ZipBomb`; declared sizes are never trusted (reads are capped).
- Files > 256 MiB: streamed hash check only (`SkipReason::TooLarge`).
- Parallelism: rayon pool, one YARA-X scanner per worker split; DB access stays on the
  calling thread in batches of 256.
- Static-ML and cloud reputation layers are reserved in the pipeline order but not
  implemented in Phase 1 (cloud: Phase 9; ML needs a training corpus — R-03).

## Quarantine (`ss-quarantine`)
- Blob = 48-byte header (magic, format, key id, 19-byte nonce prefix) + STREAM-BE32
  XChaCha20-Poly1305 in 64 KiB chunks, header bound as AAD. Truncation, reordering and bit
  flips are detected. Metadata (original path, hash, detection, Unix mode) is sealed inside.
- Quarantine: hash → compare with scan hash (TOCTOU guard) → encrypt while re-hashing →
  fsync + rename → verify decrypt → delete original. Any failure leaves the original in place.
- Restore: decrypt to temp file next to destination → check hash against DB *and* sealed
  metadata → rename; refuses to overwrite unless asked; optional hash allow-listing.
- Key: random 256-bit `vault.key`, 0600. **Phase 2 wraps it with DPAPI** in the service
  (risk R-17).

## Local database (`ss-store`)
SQLite, WAL, `PRAGMA user_version` migrations, `quick_check` on open with move-aside recovery,
retention job (`apply_retention`) implementing the periods in `docs/data-model.md`.

## Consequences
- YARA-X pulls in wasmtime: release binary ≈ 20 MB and a ~1–2 min cold build (R-16).
- Detection quality is bounded by the baseline rule set until a commercial feed exists (R-03).
