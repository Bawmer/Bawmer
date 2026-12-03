# ADR-0011 — Ransomware shield, behaviour shield and firewall in user mode

- Status: Accepted (Phase 4)
- Date: 2026-12-03
- Crates: `ss-shield`, `ss-behavior`, `ss-firewall`; service threads in `ss-service/src/protect.rs`

## Context
The spec puts a WFP firewall, a ransomware folder shield with rollback, behaviour rules and
self-protection into Phase 4. The kernel pieces (minifilter, WFP callout driver, PPL/ELAM) need
EV signing, Microsoft attestation and MVI membership (R-01, R-02). None of these exist yet, so
Phase 4 ships everything that works without a driver and keeps a clean path to the kernel version.

## Decision 1 — ransomware shield = versioning + detection + rollback (not blocking)
A user-mode service cannot block a write before it happens. Instead:

- **Versioning.** Every change to a file in the protected folders (Documents, Pictures, Desktop,
  Videos, Music, Favorites of every profile) is captured into a content-addressed, zstd-compressed
  store at `%ProgramData%\SecureShield\shield\objects`, with an index in SQLite (`shield_version`).
  - Limits: up to 3 versions per file, files ≤ 32 MiB, 2 GiB in total (oldest evicted first).
  - Existing files are baselined in small background steps.
- **Detection.** Each new version is analysed before it is stored. Content that no longer matches
  its type is suspicious:
  - a document, image or archive that has lost its magic bytes;
  - a text type with entropy above 7 bits per byte.

  Renames like `report.docx → report.docx.lckd` also count. An incident is raised by:
  - 4 distinct suspicious files within 20 seconds; or
  - any write to a hidden decoy file (`.ss-decoy-*.docx`, one per protected folder). A decoy
    that changes while the service is off raises an incident at start.
- **Freeze.** While an incident is active, versioning stops, so encrypted content never replaces
  good versions. The incident records the affected files, the renames and the suspects.
- **Stop.** The behaviour thread terminates the processes that wrote the most since the previous
  poll (≥ 256 KiB, at most 3), but only if they run from user-writable locations. It then
  quarantines their executables.
- **Rollback.** `ssctl shield rollback <id>` (admin; the dashboard asks via UAC):
  - restores the last version captured before the incident;
  - refuses destinations behind junctions or links (same rule as quarantine restore);
  - moves encrypted leftovers to `shield\leftovers\<id>`.

  `resolve` closes a false alarm.

Trade-off: files that ransomware encrypts before their first version is captured cannot be
restored. Baselining and decoys narrow that gap; the minifilter in Phase 2b closes it.

## Decision 2 — behaviour shield = process rules on new processes
`sysinfo` is polled every second. Each new process (and, once at start, every running one) is
matched against a fixed rule set. Rules that kill:

| Rule | Detects |
|---|---|
| BH-001 | Shadow-copy and backup deletion |
| BH-002 | Office spawning a shell |
| BH-003 | Encoded PowerShell from a script host |
| BH-004 | LOLBin download |
| BH-005 | Double-extension or RTLO executable from a user folder (its file is also quarantined) |
| BH-006 | Reverse shell |

BH-101 (encoded PowerShell on its own) only alerts. New autostart (`Run`/`RunOnce`) entries that
point into user-writable folders are reported.

Limits:
- Polling can miss very short-lived processes and only reacts after start. Process-creation
  callbacks need the driver (Phase 2b).
- On Linux, `sysinfo` lists threads as tasks. The monitor ignores thread entries and never
  terminates its own process. This was found when the service test suite killed itself.

## Decision 3 — firewall = manage Windows Firewall, not a WFP callout (deviation)
A WFP callout driver is kernel code under R-01. Windows Firewall already runs on WFP, so
SecureShield manages it through the NetSecurity PowerShell cmdlets (JSON output):

- **Status.** Per-profile state and the current network category. An off profile is an
  Attention issue (−20).
- **App rules.** Allow or block, inbound or outbound, created in rule group `SecureShield` and
  named `SecureShield-<dir>-<action>-<sha12>`.
  - Only these names can be removed, and only absolute `.exe`/`.com` paths are accepted.
  - All arguments are single-quote escaped.
- **Stealth mode** for the Public profile: block inbound and ignore allow rules. The previous
  values are saved and restored.
- **Connections** with the owning process.
- **Uninstall** runs `ssctl firewall reset`.

Per-connection prompts ("allow app X to reach the internet?") need a callout and come with the driver.

## Decision 4 — self-protection without PPL
Phase 4 relies on:
- the protected data-directory DACL (SYSTEM + Administrators);
- service restart-on-failure;
- admin-only (UAC) actions for everything that weakens protection, including rollback, resolve,
  firewall changes and stealth;
- decoys that are hidden and system-flagged.

Protecting the service process from an administrator needs PPL (MVI, R-02) or `ObRegisterCallbacks`
in the driver. This is stated in the risk register (R-30) and not claimed in the UI.

## Consequences
- **Score.** An active ransomware incident is the top issue (−50, Attention) with one-click
  rollback. Ransomware events are not double-counted as reported detections.
- **Uninstall** removes SecureShield firewall rules and only the decoys still recorded with their
  original content.
- **Tests.**
  - Unit and integration tests cover analysis, burst detection, versioning, quota eviction,
    rollback with renames, canaries and decoy removal.
  - The service runs a full simulated attack: detect, freeze, roll back.
  - Windows CI runs firewall rule and stealth checks, kills a `vssadmin delete shadows`
    look-alike, and does a real Documents encryption with rollback through the installed service.
