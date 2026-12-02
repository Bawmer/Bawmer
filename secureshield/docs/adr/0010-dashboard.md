# ADR-0010 — Dashboard: native egui app, user channel, UAC for admin actions

- Status: Accepted (Phase 3)
- Date: 2026-12-02
- Crate: `ss-ui` → `SecureShield.exe`

## Decision 1 — egui/eframe instead of Tauri (deviation from §4 of the spec)
The spec prefers Tauri. We chose egui (immediate-mode, native, `glow` renderer, AccessKit
for screen readers):

| | Tauri | egui |
|---|---|---|
| Build for Windows from the Linux build host | cargo-xwin + MS SDK download; WebView2 loader linking | plain `x86_64-pc-windows-gnu` cross-build (as `ssctl`/`ssd`) |
| Runs in the dev container for review | no (needs WebView2) | yes, under Xvfb: screenshots of the real app |
| Runtime dependency on Windows | WebView2 Evergreen | none (OpenGL 2+, present on all supported Windows) |
| Binary | ~5 MB plus WebView2 | ~10 MB, self-contained |
| UI fidelity | HTML/CSS (reuses ui-kit.html) | design tokens mapped to egui visuals (test keeps them in sync) |
| Accessibility | browser a11y tree | AccessKit (UIA on Windows) |

The design tokens remain the single source of truth. `theme::tests::tokens_match_design_file`
fails if `design/tokens.json` and the native palette drift apart. If a richer web UI is wanted
later (marketing-grade animation, embedded web content), the IPC contract (`ss-ipc`) is
UI-agnostic and a Tauri front end can replace `ss-ui` without touching the service.

## Decision 2 — privilege model
- The dashboard always runs **unelevated** (autostart via HKLM `Run`, and the installer
  launches it through `explorer.exe`).
- It talks to the service over the **user channel** (`\\.\pipe\SecureShield.User.default`).
  - DACL: SYSTEM and Administrators full access, Authenticated Users read/write.
  - Remote clients rejected; the medium mandatory label keeps low-integrity processes out.
  - The service honours only `Request::allowed_for_user`: status, threats, quarantine,
    history, schedules, update check, quick scan.
- Every action that weakens protection runs `ssctl` through `ShellExecuteExW("runas")`, so
  **Windows shows a UAC prompt each time**:
  - pause and resume;
  - full scan;
  - restore (optionally with allow-listing);
  - delete;
  - quarantine of a reported item.

  Malware running as the user cannot use the dashboard to disable protection silently.
- `ssctl service status` falls back to the user channel in unelevated prompts.

## Decision 3 — tray, notifications, lifecycle
- **Tray** (`tray-icon`): the shield colour follows the protection state. The menu offers:
  open, quick scan, pause (UAC), resume (UAC), exit dashboard. Closing the window minimises
  it; protection keeps running in the service regardless.
- **Notifications** (`notify-rust`): Windows toast or Linux D-Bus, for detections newer than
  the newest one seen at start (no flood of old alerts at sign-in).
- **Single instance per user** via an exclusive lock file. **Polling**: status every 2 s,
  lists every 10 s or immediately when the threat counter changes.

## Consequences
- **Toast source name.** Toasts appear under the generic PowerShell app identity, because
  the NSIS shortcut cannot set an AppUserModelID. A registered AUMID comes with the MSI
  installer (R-27).
- **Data visible to all local users.** On multi-user PCs, any local user can read the
  threat list, including other users' file paths, through the user channel (R-28).
- **Paths CI can't exercise.** Hidden-window/tray and toast paths need an interactive
  desktop session that CI runners lack. They are covered by manual testing; the logic
  around them (state → icon colour, notification de-duplication) is unit-tested.
