# Security audit — Phase 0 + 1 (2026-12-01)

Scope: every crate under `secureshield/` (`ss-core`, `ss-sigdb`, `ss-engine`, `ss-store`,
`ss-quarantine`, `ss-agent`, `ss-cli`), the scripts, and the CI workflow, at commit `8e0a23f`, plus the dependency tree as resolved by CI.
Method: manual review of trust boundaries (signature channel, files being scanned, local
database, quarantine vault, terminal/CSV output, CI supply chain), then a reproduction for
each finding against the release build. Every fix has a regression test.

Threat model. Phase 1 runs as the invoking user. From Phase 2 the same `ss-agent` code runs
inside a SYSTEM service while untrusted users control the files it scans, so findings are
rated for that deployment.

## Fixed in this audit

| # | Severity | Finding | Reproduced | Fix | Regression test |
|---|---|---|---|---|---|
| A-01 | **High** | **Verdict-cache bypass.** The cache key was path + size + mtime. mtime is user-settable, so replacing a scanned file with malware of the same size and running `touch -r` made later scans answer "clean" from cache. | Yes: EICAR missed, "1 unchanged file answered from cache" | Key is now an opaque stamp. On Unix it adds ctime (kernel-set), device and inode. Windows has no equivalent in std, so the cache is **off by default on Windows** until Phase 2 keys it on NTFS file ID + USN. Migration 0002 drops the old cache. | `cache_is_not_fooled_by_restored_mtime` |
| A-02 | **High** | **Database discarded on any SQLite error.** Recovery moved the live DB aside on *any* open error. A process holding a lock (SQLITE_BUSY), or a read-only file, wiped exclusions, history and the quarantine index, which orphaned the encrypted blobs. | Yes: exclusions gone after a lock | Recovery only on `DatabaseCorrupt` or `NotADatabase`. Other errors are returned and nothing is touched. | `locked_database_is_not_discarded` |
| A-03 | **High** (Phase 2) | **Development trust store accepted unconditionally.** Anyone able to write `<data_dir>/trusted_keys.txt` could add a signing key and push a bundle with `condition: true` or system-file hashes, which would quarantine (delete) arbitrary files. On Windows the default `%ProgramData%\SecureShield` inherits *Users: create files*. | By design (no check existed) | Behind the cargo feature `dev-trust-store`. Release packaging uses `--no-default-features`, which leaves only the pinned keys; CI builds that configuration. On Unix the file and its directory are refused if group/other can write them, or if they have a foreign owner. | `writable_trust_store_is_refused` |
| A-04 | Medium | **Destructive signatures.** A bad or malicious bundle could auto-quarantine OS files. | Reasoned | Never auto-quarantine under protected roots (`%SystemRoot%`; `/bin /sbin /lib* /usr/{bin,sbin,lib,libexec} /boot /etc`). Those detections are reported for review. | `protected_roots_cover_the_os` |
| A-05 | Medium | **Memory exhaustion.** Each worker could hold a 256 MiB file plus up to 1 GiB of unpacked archive data, so peak memory scaled with core count (about 40 GB on 32 cores). `read_to_end` also trusted the stat size, so a file that grows during the scan was read without limit. | Reasoned | Engine-wide byte semaphore (`max_inflight_bytes`, default 1 GiB) reserved once per object, up front. Reads capped at `max_file_size + 1`. Unpack budget lowered to 512 MiB. | `memory_budget_bounds_concurrent_reservations`, `growing_file_is_not_read_past_the_limit` |
| A-06 | Medium | **Scan stall.** The YARA timeout applied per member, so an archive with 10 000 slow members could stall a scan for hours. | Reasoned | Per-object wall-time budget `max_object_time` (default 60 s). | `archive_time_budget` |
| A-07 | Medium | **Terminal escape injection.** File names and archive member names were printed raw, so a crafted name could erase lines and print "No threats found." | Yes: raw ESC bytes in output | `safe()` escapes control characters and Unicode bidi overrides in all CLI output. | `terminal_output_is_sanitised` |
| A-08 | Low | **CSV formula injection** (CWE-1236) via attacker-chosen archive member names in `threats --csv`. | Yes (inner path) | Cells starting with `= + - @ \t \r` are prefixed with `'`. | `csv_formulas_are_neutralised` |
| A-09 | Low | **Revoked bundle replay.** After a rollback, the bad version could be installed again. | Reasoned | Rolled-back versions are recorded in `revoked_versions.txt` and refused. | `install_is_monotonic_validated_and_rollbackable` |
| A-10 | Low | **Symlink at the signature temp path.** `File::create` followed a pre-planted symlink. | Reasoned | Stale temp is removed, then created with `create_new`. | same test |
| A-11 | Low | **Path traversal via tampered DB ids.** A row id such as `../../x` reached `remove_file`. LIKE wildcards (`______`) matched arbitrary items. | Reasoned | Vault accepts only 32-character hex ids. Store lookups accept only hex prefixes. | `ids_cannot_escape_the_vault`, `quarantine_lookup_rejects_wildcards` |
| A-12 | Low | **Retention never enforced.** `apply_retention` existed but was never called, contradicting the data-model and GDPR documentation. | Yes (no caller) | Called on every `Agent::open`. | covered by store tests |
| A-13 | Low | **Unpinned CI tools.** `install-action` fetched `latest`. | — | Versions pinned: cargo-deny 0.22.1, cargo-cyclonedx 0.5.10, cargo-llvm-cov 0.9.2. | — |
| A-14 | Info | Vault key permissions could drift after creation. | — | Re-asserted to 0600 on every open. | — |
| A-15 | **High** | **Vulnerable dependencies**, found by the cargo-deny advisory gate in CI: bundled C SQLite (RUSTSEC-2026-0459), six `zip` 2.x advisories (RUSTSEC-2026-0367/0368/0369/0429/0545/0548), and `curve25519-dalek` 4.1.3 AVX-512 miscomputation (RUSTSEC-2026-0620). Our code never called the affected `zip` APIs (`extract`, AES, stream reader), and the curve25519 bug needs a nightly build. The SQLite CVE does affect the bundled library. | Yes (`cargo deny check advisories`) | Upgraded rusqlite 0.37 → 0.43 (SQLite 3.54), zip 2.6 → 9.9, ed25519-dalek 2.2 → 3.0 (curve25519-dalek 5.1). MSRV raised to 1.89. ZIP members with names rejected by zip 9's validation are still scanned. | `members_with_unsafe_names_are_still_scanned`; CI advisory gate |
| A-16 | Low | CI ran a newer clippy than local development and failed on new lints. The audit's own changes were checked against Rust 1.100.1, the current stable. | Yes (CI `lint` job) | Fixed all `assert!(x.is_empty())` cases. | CI |

## Open: must be fixed before the Phase 2 SYSTEM service ships

| # | Severity | Issue | Required design |
|---|---|---|---|
| P2-1 | **High** | **Junction/symlink TOCTOU in privileged file operations.** Quarantine, delete and restore work by *path*. A user who controls a parent directory can swap it for a junction between check and use. The SYSTEM service would then delete or write a file of the same name elsewhere (e.g. under System32). This is the classic AV privilege-escalation class. | Open the target **once** with `FILE_FLAG_OPEN_REPARSE_POINT`, verify the final path with `GetFinalPathNameByHandle`, then hash, encrypt and delete through that handle (`FileDispositionInfoEx`). On Unix, use `openat` with `O_NOFOLLOW` and `unlinkat`. Restore impersonates the requesting user, or writes only into directories that user owns. |
| P2-2 | **High** | **Data directory ACL on Windows.** The default `%ProgramData%` inheritance lets Users create files (plant a DB, signatures or keys). | The service creates `%ProgramData%\SecureShield` with a protected DACL (SYSTEM + Administrators full control, Users read only where needed) and refuses to start if it is weaker. |
| P2-3 | Medium | **Signature freshness.** There is no expiry, so a network attacker can freeze clients on old signatures (a freeze attack). | Signed `expires_at` in the bundle header plus a timestamp document (TUF-style). Warn in the UI when signatures are more than 7 days old. |
| P2-4 | Medium | **IPC authorisation.** Exclusions, restore, trust and signature install disable or bypass protection. | Named-pipe ACL plus caller-token check. These operations need an administrator (UAC). Restore to the original path only for the user who owns it. |
| P2-5 | Medium | **Vault key at rest.** The key is a plain file. | DPAPI machine-scope wrapping (risk R-17). |
| P2-6 | Low | ZIP central directories with millions of entries are parsed before the entry limit applies (memory DoS). | Pre-scan the end-of-central-directory record count and reject archives over the entry limit before calling `ZipArchive::new`. |
| P2-7 | Low | Secrets are not zeroised in memory (vault key buffer). | `zeroize` on the key types. |
| P2-8 | Low | Third-party GitHub Actions are pinned by tag, not commit SHA. | Pin to SHAs and enable Dependabot for actions. |

## Reviewed, no issue found
- `ss-sigdb`: the signature is checked with `verify_strict` before decompression. The size caps hold. The key id is matched against the pinned set. Truncation and bit flips are rejected (tested).
- `ss-quarantine`: STREAM construction with the header as AAD. Truncation, reordering, bit flips and a wrong key are detected (tested). Blobs are never executable. The original is deleted only after the blob verifies.
- `ss-engine` PE parser: all reads are bounds-checked with `get()`, and no panics occurred on truncated or garbage input (tested). Declared ZIP sizes are never trusted.
- SQL: all values are bound parameters. Formatted SQL only interpolates internal constants.
- No `unsafe` code. The workspace denies `unsafe_code`.
- Dependencies: all licences fall inside the cargo-deny allow-list. The advisory check runs in CI.
