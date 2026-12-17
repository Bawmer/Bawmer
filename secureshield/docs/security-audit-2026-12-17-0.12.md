# Security audit — 0.11.2 and 0.12.0 changes (2026-12-17)

Scope: everything after the 0.11 audit. This covers the DNS answer cache and parallel
resolvers (0.11.2), the definitions mirror `GET /v1/definitions/*` and its Caddy route,
automatic definition updates on the desktop and Android, system cleaning (service, IPC,
`ssctl`, UI) and the Android phone cleaner (0.12.0).
Method: code review, new tests for each fix, the full workspace tests, clippy (Linux and
Windows), `cargo deny check`, and Android unit tests and lint.

## Change requested with the audit: no "All files access"

0.12.0 asked Android 11+ users for **All files access** (`MANAGE_EXTERNAL_STORAGE`) so the
phone cleaner could read the Download folder. That permission gives an app every file on
shared storage, and Google Play allows it only for a few kinds of app. **It is removed in
0.12.1**: the manifest no longer declares it. The changes on Android are:

- On Android 11+ the cleaner clears SecureShield's own cache. It links to Android's built-in
  storage cleaner for other apps' files.
- On Android 8–10 it can still look for junk in shared storage. This needs the ordinary
  storage permission, which the user grants in a pop-up. That permission is declared with
  `maxSdkVersion 29`, so Android 11+ never asks for it.
- The privacy policy (Markdown and both HTML copies), `docs/google-play.md` and
  `docs/updates-and-cleaning.md` are updated.

## Findings

| ID | Severity | Area | Finding | Status |
|---|---|---|---|---|
| E-01 | **Medium** | `ss-web` DNS cache | Upstream queries were sent with the client's own DNS ID. That ID is often predictable (a fixed or sequential one), so someone off the network path only had to guess the source port to spoof an answer. Before 0.11.2 a spoofed answer reached one lookup. With the answer cache, it is stored and served to every app until its TTL runs out (cache poisoning). | Fixed: each upstream query gets a random 16-bit ID from the OS random source, and the answer must carry the same ID. The client's ID is put back on the answer it receives, both for normal answers and for the fallback resolver. Test: `upstream_sees_a_random_id_and_the_client_gets_its_own_back`. |
| E-02 | Medium | `ss-api` definitions mirror | `/v1/definitions/*` needs no login and serves files of up to tens of MiB. Nothing limited how often one address could download them, or how many reads ran at once, so a few clients could use up the server's bandwidth and file handles. | Fixed: limits per IP address of 600 manifest requests and 60 bundle or delta downloads per hour (then 429), at most 16 reads at once, and files over 64 MiB are refused. Test: the 61st bundle download from one address gets 429. |
| E-03 | Low | `ss-mobile` updates | The hourly background update and an "Update now" tap could install definitions at the same moment. Both write the same temporary file (`incoming.ssdb.tmp`), so one install could rename the other's half-written file into place. The signature check after the rename rejects such a file, but definitions could fail to load until the next update. | Fixed: one lock covers `update_definitions` and `install_bundle`, so installs run one at a time. |
| E-04 | Low | Android cleaner | "Clean" deleted the files found by the last scan without looking at them again. A file downloaded since the scan under the same name (for example a new `.apk` that replaced an old one) would be deleted. | Fixed: just before each delete, the file's size and modification time must still match the scan, otherwise it is kept. An empty folder is deleted only if it is still empty. |
| E-05 | Low | Service IPC | The automatic system-cleaning schedule (`SystemCleanAuto`) could be changed by any local user over the unprivileged channel. This is a machine-wide administrator setting. | Fixed: it is now refused on the user channel. The dashboard changes it through the administrator path (UAC, `ssctl clean system --auto-days N`). Test in `ss-ipc`. |

## Reviewed, no change needed

- **System cleaning paths.** Only fixed system folders are cleaned, and only files older than
  each category's age limit. Folders that users can write to (`C:\Windows\Temp`, `/var/tmp`,
  `/var/crash`) are cleaned at the top level only. On Unix, a sub-folder is entered only if
  root owns it and no one else can write to it. Links and reparse points are never followed.
  Each file is checked again (no link, same size, same modification time) just before it is
  deleted. So a local user cannot redirect a delete to another file by swapping in a link.
  Running a scan or a clean from the user channel therefore stays allowed: it only removes
  old system junk.
- **Definitions mirror files.** Only the repository's own names are served
  (`manifest.ssm`, `bundles/N.ssdb`, `deltas/A-B.ssdelta`), checked against a strict pattern,
  so path traversal is impossible. Clients verify every file against pinned Ed25519 keys and
  refuse an older version, so a tampered mirror or a man-in-the-middle cannot install
  definitions.
- **Update source setting.** `update.source` can be changed only by an administrator. Even a
  wrong source cannot install unsigned definitions: they are rejected.
- **Retry backoff.** Failed checks are retried after 5, 10, 20 and 40 minutes, never more
  often than that, so a server that is down is not flooded with requests.
- **Parallel resolvers (0.11.2).** Each answer must come from the resolver it was sent to,
  carry the query's ID and match the question. Cache entries are limited in number and in TTL.

## Test fixes made during the audit

- `ss-vpn` `stealth_transport_survives_sustained_load` failed in this container: 18 947 of
  20 000 packets arrived. The packets were lost at the test's own receiving socket, which
  used the kernel's small default buffer; the transport under test was fine. The test socket
  now uses the same 4 MiB buffer as the product. The test was not made easier.
- The `ss-mobile` JNI test now skips its plain-http assertion when built with the test-only
  `dev-trust-store` feature, which allows plain http to localhost on purpose.

## Results

Workspace tests pass, including ss-mobile with `dev-trust-store`. Clippy is clean on Linux
and Windows, and `cargo deny check` reports advisories, bans, licenses and sources ok.
Android unit tests and lint pass. The released APK no longer declares
`MANAGE_EXTERNAL_STORAGE` (checked with `aapt2 dump badging`).
