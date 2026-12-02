# Risk register

Likelihood / impact: L(ow) · M(edium) · H(igh). Reviewed at the end of every phase.

| ID | Risk | L | I | Mitigation | Phase | Status |
|---|---|---|---|---|---|---|
| R-01 | Minifilter/WFP drivers need **EV certificate + Microsoft attestation signing**; without them drivers do not load on retail Windows | H | H | Develop in test-signing VMs; budget EV cert (~€400/yr) + Partner Center account before Phase 12 | 2, 12 | Open |
| R-02 | **Protected Process Light / ELAM** needs Microsoft Virus Initiative membership (requires independent AV-test results) | H | M | Ship self-protection via ACLs, service recovery and driver handle filtering (ObRegisterCallbacks) first; apply for MVI after AV-TEST results | 4, 12 | Open |
| R-03 | Detection quality depends on a **malware intelligence feed**; open rules alone give low detection rates | H | H | Licensed commercial feed or sample-sharing partnerships; until then product must not claim detection rates | 1, 9 | Open |
| R-04 | **False positives** on common software (quarantining system files) | M | H | Clean-file corpus in CI, never auto-quarantine Microsoft-signed system files, restore path always available | 1, 12 | Open |
| R-05 | **Licensing**: ClamAV DB (GPL) and some YARA rule sets (GPL/CC-BY-NC) cannot be bundled in proprietary product | M | H | cargo-deny licence gate for code; manual licence review for every rule feed; prefer MIT/Apache rules | 1 | Open |
| R-06 | HTTPS scanning via local root CA is a known **attack surface** (cert pinning breakage, key theft) | M | H | Per-install CA, private key DPAPI-protected and SYSTEM-only, opt-in, removed on uninstall, DNS-filter fallback | 6 | Open |
| R-07 | **No-logs VPN** claim requires real infrastructure + third-party audit | M | H | RAM-only gateways, no access logs by config, publish config; no "audited" claim until audited | 5, 12 | Open |
| R-08 | Kernel driver bug → **BSOD** on customer machines | M | H | Minimal driver logic, Driver Verifier + static analysis (SDV/CodeQL) in CI, staged rollout | 2 | Open |
| R-09 | Cloud dev environment is Linux: Windows-only components cannot be tested here | H | M | Windows CI runner for build/unit tests; manual VM test plan per phase | all | Open |
| R-10 | **Performance budgets** (idle CPU <1 %, RAM <180 MB, on-access <5 % I/O) | M | M | Verdict cache keyed by file ID + USN, benchmark suite gating CI from Phase 2 | 2, 12 | Open |
| R-11 | **GDPR**: breach monitoring and telemetry process personal data | M | M | Hash-prefix (k-anonymity) breach lookups, opt-in telemetry, DPA & retention table in data model | 7, 9 | Open |
| R-12 | **Trademark / unfair competition**: product must not imitate Avast branding or UI | L | H | Own name, own design tokens/iconography; "Avast-style" is an internal reference only | 0 | Mitigated |
| R-13 | Conflicts with **other AV / VPN drivers** (WFP, filter altitudes) | M | M | Detect installed AV via Windows Security Center API; register with WSC (needs MVI, see R-02) | 4, 5 | Open |
| R-14 | Signature/update channel compromise (**supply chain**) | L | H | Ed25519-signed bundles with key pinning, offline root key, rollback-protection (monotonic version), signed CI artifacts, SBOM | 1, 2 | Partly mitigated (signing, monotonic versions, validate-before-activate done in Phase 1) |
| R-15 | Mobile store policy: Google Play restricts VpnService / accessibility usage, Apple forbids AV scanning | M | M | Follow Play VPN policy declarations; iOS limited to VPN + web filter + breach (stated in-app) | 10, 11 | Open |
| R-16 | YARA-X depends on wasmtime: large binary (~20 MB) and long builds; wasmtime CVEs become ours | M | M | Pin exact version, cargo-deny advisories gate, rules compiled only from signed bundles | 1 | Open |
| R-17 | Quarantine key stored as a plain 0600 file in Phase 1 | M | M | DPAPI (machine scope) wrapping + SYSTEM-only ACL on the vault directory in the Phase 2 service | 2 | Mitigated (Phase 2: DPAPI machine scope, Phase 1 keys migrated, key zeroised) |
| R-18 | Throughput measured on page-cache-warm synthetic corpus with a 6-rule baseline; real disks and large rule sets will be slower | H | M | Benchmark again on NVMe/HDD with a production-size rule set in Phase 2/12; keep the verdict cache | 2, 12 | Open |
| R-19 | Privileged file operations by path are open to junction/symlink TOCTOU (AV privilege-escalation class) — audit P2-1 | H | H | Handle-based quarantine/delete/restore with reparse-point checks before the SYSTEM service ships | 2 | Mitigated (`SecureFile`; restore refuses redirected destinations; Windows junction test in CI) |
| R-20 | `%ProgramData%` default ACL lets Users plant files in the data directory — audit P2-2 | H | H | Protected DACL created by the service; refuse to start if weaker; release builds compile out the dev trust store (done) | 2 | Partly mitigated |
| R-21 | Signature freeze attack (no expiry) — audit P2-3 | M | M | Signed expiry + timestamp metadata, stale-signature UI warning | 2 | Mitigated (expiring signed manifest, replay check, stale status after 7 days) |
| R-22 | Preview release key (`preview-2026-12`) lives outside any HSM; loss means no further signature updates for preview installs, and leak means forged signatures | M | H | Keep offline (2 copies), move to a CI secret / HSM; rotate at the Phase 12 ceremony; future bundles signed by the new key require a new installer | 3, 12 | Open |
| R-23 | Installer is unsigned: SmartScreen warning, and users cannot verify the publisher | H | M | OV/EV code-signing certificate before public distribution (with R-01); publish SHA-256 next to downloads meanwhile | 12 | Open |
| R-24 | Real-time protection is post-write (user mode): a file can execute in the ~1 s before it is scanned | H | H | Kernel minifilter in Phase 2b; until then keep Defender enabled (README) | 2b | Open |
| R-25 | Directory-change buffers can overflow under heavy I/O, so file events may be lost | M | M | Large buffers by `notify`, weekly scheduled scan preset, queue cap with logged drops | 2b | Open |
| R-26 | Update transport tolerates plain HTTP (integrity from signed manifest, but metadata is visible on the network) | L | L | Recommend HTTPS; production update server will be HTTPS-only | 9 | Open |
| R-27 | Toast notifications show the generic PowerShell app identity (no registered AppUserModelID with the NSIS shortcut) | H | L | Register an AUMID on the Start-menu shortcut with the MSI installer | 12 | Open |
| R-28 | User channel exposes the threat list (including other users' file paths) to every local account | M | L | Filter threats to the caller's profile once the service can identify the client (`GetNamedPipeClientProcessId` + token) | 4 | Open |
| R-29 | Tray/hidden-window and toast paths cannot run in CI (no interactive desktop) | M | M | Logic unit-tested; manual test checklist per release; consider a self-hosted interactive runner | 12 | Open |
