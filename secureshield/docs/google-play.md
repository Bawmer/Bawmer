# Google Play release

## Signing

| Key | Where | Used for |
|---|---|---|
| Upload key (`upload`, RSA 4096, SHA-256 `7A:63:E0:D0:…:86:60:54`) | outside the repository; public cert in `release/play-upload-certificate.pem` | signs the `.aab` uploaded to Play |
| App signing key | held by Google (Play App Signing) | signs the APKs Play delivers |
| Sideload key (`release.jks`, cert `1b868a3d…1b15ac`) | outside the repository | signs the direct-download `.apk` |

The Play build and the downloaded APK have **different signatures**: a phone
with the downloaded APK installed must uninstall it once before installing
from Play.

Build: `SS_ANDROID_UPLOAD_KEYSTORE=… SS_ANDROID_UPLOAD_KEYSTORE_PASSWORD=… ./apps/android/build.sh`
→ `dist/SecureShield-<ver>.aab`. If the upload key is lost, ask Google for an
upload key reset in Play Console (App integrity) and register a new
certificate.

## Play Console declarations this app needs

| Item | Why the app needs it |
|---|---|
| `QUERY_ALL_PACKAGES` | antivirus: scans every installed app for malware and risky permissions |
| `MANAGE_EXTERNAL_STORAGE` (All files access) | antivirus + cleanup: finds and removes leftover APK installers, unfinished downloads, temp files and thumbnail caches in shared storage; optional, asked for only when the user taps "Allow file access" in *Clean phone*. Declare it under **Permitted uses → Anti-virus / file cleanup**. If Play rejects it, remove the permission from `AndroidManifest.xml`: the cleaner then cleans only its own cache and opens Android's *Free up space* |
| `ACCESS_BACKGROUND_LOCATION` | anti-theft: reports the location of a lost phone when the owner asks (short video of the flow required) |
| `FOREGROUND_SERVICE_SPECIAL_USE` | the always-on VPN / web shield service |
| `VpnService` | local DNS web filter and the SecureShield VPN; no traffic is sold or shared |
| `READ_CONTACTS` | call filter: never blocks a caller in the contacts |
| Data safety form | location (anti-theft, end-to-end encrypted with the sync key), app list (scanned on the device), account email |
| Privacy policy URL | `https://<account-domain>/privacy` (served by Caddy from `backend/legal/privacy-policy.html`; source `docs/privacy-policy.md` — fill in the placeholders first) |
| Account deletion URL | `https://<account-domain>/console` → Delete account (also in the app: Account → Delete account) |

Target API 36 meets Play's current target-API rule; the 64-bit native
libraries are 16 KB page-aligned.
