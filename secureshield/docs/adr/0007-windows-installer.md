# ADR-0007 — Windows x64 installer (preview)

- Status: Accepted
- Date: 2026-12-01
- Files: `installer/windows/` (NSIS script, build script, icon, docs), CI jobs `installer-build` + `installer-test`

## Decision
- **NSIS 3, cross-built on Linux.** `ssctl.exe` is cross-compiled for `x86_64-pc-windows-gnu`
  (imports only system DLLs). The installer is a single self-extracting `.exe`, so the same
  container that builds the engine can produce and verify it. An MSI (WiX, built on a Windows
  runner) follows once there is a service and a driver to install (Phase 2/3), because MSI is
  what enterprise deployment tools expect.
- **Release configuration only.** Built with `--no-default-features`: the development trust
  store is compiled out (audit A-03), and only `PINNED_RELEASE_KEYS` are trusted.
- **Signatures ship inside.** The baseline bundle is signed with the `preview-2026-12` key and
  verified against the pinned key *before* packaging. Setup then activates it, so the first
  scan never runs without signatures.
- **Locked data directory** (audit P2-2): `%ProgramData%\SecureShield` gets owner
  Administrators and an ACL of SYSTEM + Administrators only, with no inheritance. A
  pre-existing directory without the installer's HKLM marker is moved aside as
  `SecureShield.untrusted-*`, so a planted DB or keys are never used.
- **Elevation.** Every operation requires admin rights (the data is admin-only). Start-menu
  shortcuts carry the "Run as administrator" flag.
- **Uninstall keeps data by default** (quarantined files stay restorable). The interactive
  uninstaller asks; silent uninstall keeps it.

## CI
`installer-build` builds the installer with an ephemeral key, pinned only into that build via
the compile-time `SS_TEST_PINNED_KEY` (the release script refuses it). `installer-test` runs on
`windows-2022` and checks:
- silent install;
- files, ACL, PATH, elevated shortcuts and the Settings > Apps entry;
- scan, quarantine, restore and exclude on a real Windows filesystem;
- uninstall, then reinstall reusing the data, then uninstall again;
- a planted data directory being moved aside.

## Open
- **Code signing** (EV/OV certificate). Until then SmartScreen warns (risk R-01).
- The preview secret key is held offline by the publisher. It is rotated at the Phase 12 key
  ceremony (risk R-22).
