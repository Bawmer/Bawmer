# ADR-0015 — Performance tools, data shredders and Secure Browser / Bank Mode

- Status: Accepted (Phase 8)
- Date: 2026-12-03
- Crates: `ss-clean` (junk, startup, files, shred, browser data, system), `ss-safebrowse`
  (browser discovery, hardened profile, sessions, Bank Mode, bank list), `ss-platform::perf`
  (working-set trim, quiet time, Recycle Bin, clipboard); `ssctl clean|browser`; dashboard pages
  Performance and Secure Browser, "Run Cleanup" quick action, Do-Not-Disturb

## Context
Master spec §3.7 asks for performance and maintenance tools:
- startup manager with impact rating;
- junk/cache cleaner;
- large-file and duplicate finder;
- resource monitor;
- game / Do-Not-Disturb mode;
- one-click Boost **without registry cleaning**.

§3.6 asks for data tools: a secure file shredder and a browser private-data shredder.

§3.8 asks for a Secure Browsing Mode:
- anti-tracker, anti-fingerprint and forced HTTPS;
- Bank Mode, isolated in a separate process, with clipboard protection and screenshot
  suppression "where possible".

## Decision 1 — everything runs as the user, never in the SYSTEM service
The tools only touch the user's own files, the user's startup entries and the user's own
processes. A SYSTEM-side cleaner could be tricked into deleting another user's files through
links or path races. Machine-wide startup items (HKLM, common Startup folder) need an elevated
`ssctl`; the dashboard says so instead of asking for elevation.

## Decision 2 — conservative deletion rules
- Links (symlinks, junctions) are never followed.
- A deletion stays inside the root its file was found under.
- `protected()` refuses system folders, program folders, drive roots and the home folder itself.
- Junk rules have a minimum age (temp: 1 day; installers: 30 days), so files in use or just
  written are skipped.
- A clean walks the roots again rather than replaying the scan list.
- Failures (files in use) are counted, not fatal.
- Old installers and the Recycle Bin are suggested, not preselected.
- Duplicate removal re-hashes every copy before deleting it and always keeps one.

## Decision 3 — startup manager uses Task Manager's own switch
Disabling writes the same `Explorer\StartupApproved` value Task Manager writes (first byte odd =
disabled, plus the FILETIME). Nothing is deleted, and both tools show the same state. Linux uses
an XDG override with `Hidden=true`.

Impact is **estimated** from the program's size (Low < 5 MB, Medium < 40 MB, High). Windows
measures real start-up cost only during boot, and those counters are not readable without
admin rights. The UI labels it as an estimate.

## Decision 4 — Boost is a working-set trim plus suggestions
`SetProcessWorkingSetSize(-1, -1)` on the user's own processes over 50 MB pages out memory
they are not using. It comes back on demand; nothing is closed. Boost also lists enabled
startup items of medium/high impact. There is no registry cleaner: it brings no measurable
gain and carries real risk.

## Decision 5 — shredder: overwrite + fsync + truncate + rename + delete
The shredder:
1. overwrites the file with random data (1–7 passes), with fsync after each pass;
2. truncates it to zero;
3. renames it to a random name, so the old name leaves the directory entry;
4. deletes it.

The UI and CLI state the limit: on SSDs (wear levelling), CoW/journaling file systems, cloud
folders and shadow copies, old blocks can survive. Full-disk encryption is the real answer
(R-63).

## Decision 6 — browser data shredder clears by allow-list
The shredder knows only the paths it clears:
- caches;
- cookies (`Network/Cookies`, `cookies.sqlite`);
- sessions;
- history rows. Chromium: `History` tables. Firefox: `moz_historyvisits` plus places that are
  not bookmarked. A `VACUUM` follows, so deleted rows do not linger in free pages.

Passwords (`Login Data`, `logins.json`, `key4.db`), bookmarks, autofill and extensions are
never on the list. Clearing is refused while the browser runs, because it would rewrite the
files on exit.

## Decision 7 — Secure Browser = installed Chromium + hardened isolated profile
SecureShield does not ship a browser engine (size, patch cadence). It launches Edge, Chrome,
Brave or Chromium (`SS_BROWSER` overrides) as a **separate process**, with its own
`--user-data-dir`. Before the first start it writes these settings:
- `https_only_mode_enabled`; `http://` is also upgraded before launch, except loopback;
- third-party cookies blocked and Do-Not-Track on;
- WebRTC `disable_non_proxied_udp` (no local-IP leak);
- Privacy Sandbox ad APIs and FedCM off;
- no sync, sign-in, password saving or autofill;
- DNS-over-HTTPS `automatic`, which upgrades the system resolver without choosing a third party.

Our keys are merged into an existing profile and win. A CI test launches Playwright's Chromium
headless and checks that the settings survive the browser rewriting the file.

Tracker blocking and the web shield come from the SecureShield extension via
`--load-extension`. Branded Chrome 137+ ignores that flag; there the extension must be installed
normally (R-62). Before launch the URL is checked by the service's web shield, and a blocked
site is not opened.

**Anti-fingerprinting** is what an isolated profile can honestly give:
- no identifiers carried over from normal browsing;
- no WebRTC local IP;
- no third-party cookies.

Chromium has no switch for uniform canvas or font fingerprints, so the limit is documented
(R-61).

## Decision 8 — Bank Mode
Bank Mode adds the following:
- a fresh profile in the temp folder, deleted when the window closes (with retries while
  helper processes exit);
- only the SecureShield extension (`--disable-extensions-except`, or `--disable-extensions`);
- clipboard clearing at start and at the end, and of content left unchanged for 30 s while the
  session runs (Windows clipboard sequence number);
- sites on the user's list (`banks.json`) that are opened in Secure Browser switch to Bank Mode
  automatically.

**Screenshot suppression is not possible.** `SetWindowDisplayAffinity` only works on windows of
the calling process, and SecureShield does not render the bank page itself. This is documented
in the UI and in R-60. A built-in browser (WebView2 in our own process) could add it later.

## Decision 9 — Do-Not-Disturb silences notifications, not protection
The modes are Off, Auto and On; Auto is the default. Auto silences notifications while
`SHQueryUserNotificationState` reports a full-screen app, Direct3D exclusive mode or
presentation mode. Protection keeps running, and detections still appear in the dashboard. The
setting is stored in the user folder (`dnd.json`).

## Decision 10 — Free and Premium
- **Free:** junk cleaner, startup manager, large files, file shredder, resource monitor, Secure
  Browser (`CleanupBasic`, `SecureBrowser`).
- **Premium:** duplicates, Boost, Do-Not-Disturb, browser data shredder (`Cleanup`) and Bank
  Mode (`BankMode`).

The license tier is checked the same way the vault does: the service's status, else the local
license.

## Consequences
- Per-app network use is not shown: it needs a kernel component (ETW/WFP counters) (R-64).
- Resource monitor CPU values need two samples; the first view shows 0 %.
- Secure Browser depends on an installed Chromium browser; without one the page says so.
