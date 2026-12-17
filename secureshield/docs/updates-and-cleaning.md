# Automatic virus-definition updates and system cleaning (0.12.0, updated in 0.12.2)

## Virus definitions are always kept up to date

| | Windows / Linux | Android |
|---|---|---|
| Source | `update.source` if set, else the build's `SS_UPDATE_SOURCE`, else the free public server **https://bawmer.github.io/secureshield-definitions** | same |
| How often | every hour (`ssctl update --set-interval 1-24`), first check 30 s after start | every hour (WorkManager, needs a network) and at app start |
| After a failure | retried after 5, 10, 20, 40 min, then hourly | retried from 5 min with exponential backoff |
| Manual | Dashboard → *Check for updates*, `ssctl update` | Home → *Update now* |
| Safety | manifest, bundles and deltas are verified against the pinned release key; nothing changes on any error | same (native core) |

**Free update server (default since 0.12.2).** The public GitHub repository
`Bawmer/secureshield-definitions` holds the definitions source (`signatures/`).
Its workflow runs every day and on every change: it builds a new bundle, signs
it with the release key (Actions secret `SS_SIGNING_KEY`), publishes it with a
14-day manifest and serves it on GitHub Pages for free. To add definitions, edit
`signatures/` there. If the job stops, clients keep their definitions and show
them as out of date after 14 days.

**Own server (optional).** Publish with `ssctl sigdb publish` into `SS_SIG_DIR`. Caddy
serves the same signed repository at `/sig/` and `/v1/definitions/` (manifest
`no-cache`, bundles immutable); `ss-api` serves it too when run without Caddy
(`SS_API_DEFINITIONS_DIR`). No account is needed to download definitions.

Point clients at it with `ssctl update --set-source https://<server>/v1/definitions`
or build with `SS_UPDATE_SOURCE=…`.

## System cleaning

### Windows / Linux (run by the service, Performance page and `ssctl clean system`)

| Category | Windows | Linux |
|---|---|---|
| System temp folder | `C:\Windows\Temp`, files older than 2 days | `/var/tmp`, older than 30 days |
| Update downloads | `SoftwareDistribution\Download`, older than 10 days | `/var/cache/apt/archives/*.deb`, `/var/cache/dnf` rpms |
| System crash dumps | `Minidump`, `LiveKernelReports`, `MEMORY.DMP` | `/var/crash` |
| Old system logs | `Logs\CBS`, `Logs\DISM`, older than 30 days | rotated logs in `/var/log`, older than 7 days |
| Delivery Optimization | its cache, older than 3 days | – |

Automatic cleaning runs **weekly** by default (Off / Daily / Weekly / Monthly
on the Performance page, `ssctl clean system --auto-days N`; changing it needs
administrator rights).

Because the service runs with full rights, the cleaner is hardened against a
local user trying to redirect it: only fixed system folders, never a path from
a request; a root that is a link or junction is skipped; links are never
followed; in folders that users can write to (`C:\Windows\Temp`, `/var/tmp`,
`/var/crash`) only files directly in the folder are deleted, so a sub-folder
cannot be swapped for a junction between scan and delete; on Unix, sub-folders
are entered only when root-owned and not group/other-writable; every file is
re-checked just before it is deleted.

### Android (Home → *Clean phone*)

SecureShield's own cache always. On Android 8–10, with the optional storage
permission: leftover APK installers, unfinished downloads and temp files in
Download and Bluetooth (older than a day), empty folders there, and thumbnail
caches; photos, videos, documents and music are never matched. Android 11+
allows that only with *All files access*, which SecureShield does not request.
*Free up more space* opens Android's own cleaner for other apps' caches, which no normal app may clear.
