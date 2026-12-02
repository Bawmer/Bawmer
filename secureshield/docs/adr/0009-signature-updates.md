# ADR-0009 — Signature updates

- Status: Accepted (Phase 2)
- Date: 2026-12-02
- Crate: `ss-update`; CLI `ssctl update`, `ssctl sigdb publish`; the service checks every 4 h (1–168 configurable)

## Repository format
```
manifest.ssm                SSMANIF1 | key_id | len | JSON | Ed25519 signature
bundles/<v>.ssdb            full signed bundles
deltas/<from>-<to>.ssdelta  zstd(new, dictionary = old)
```
The manifest JSON contains `manifest_version` (monotonic), `issued_at`, `expires_at`,
`latest_version`, the full bundle `{file, sha256, size}`, and deltas from recent versions.
It is signed with the same pinned keys as bundles.

## Client rules
1. Verify the manifest signature before parsing it. Artifact paths must be plain relative
   paths.
2. **Freshness (audit P2-3):** refuse expired manifests (default validity 14 days). Refuse
   a `manifest_version` lower than the last accepted one (replay).
3. Prefer the delta from the active version. Accept its output only if its SHA-256 equals
   the manifest's; otherwise fall back to the full bundle.
4. Install through `SigStore::install`: bundle signature, version monotonicity, revoked
   versions, full engine compile, atomic swap. Any failure leaves the active bundle in place.
5. Record `update.last_check / last_success / last_error / manifest_version` in settings.
   The service notifies the real-time engine to reload.

## Transport
- `DirSource` (local folder, USB, network share) and `HttpSource` (`ureq` + rustls, 15 s
  connect / 120 s total timeouts, 3 redirects, 64 MiB cap).
- Plain HTTP is tolerated for local mirrors, because integrity comes from the signed
  manifest. HTTPS is recommended.
- There is no hosted update server yet (local-only MVP, ADR-0004).

## Measured
Unit tests show a delta between consecutive test bundles is smaller than the full bundle.
Production-size deltas will be measured once a real rule feed exists.
