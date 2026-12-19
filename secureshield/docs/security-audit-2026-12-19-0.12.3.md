# Security audit — free update server, 0.12.2 and 0.12.3 (2026-12-19)

Scope: everything after the 0.12.1 audit. This covers the free update server:
- the `definitions` branch of the public bawmer/bawmer repository, served at
  `raw.githubusercontent.com`
- `tools/publish-definitions.sh`
- the default update source in the clients
- the unused `Bawmer/secureshield-definitions` repository
- the privacy-policy change

Because bawmer/bawmer is public, the full git history of both repositories was also searched for
secrets.

Method: code review, searching the git history for the release signing key, the licence seed and
the Android keystore passwords (compared by value, never printed), shellcheck, downloading the live
definitions and verifying them with a fresh install, new tests, the full workspace tests, clippy
(Linux and Windows) and `cargo deny check`.

## Findings

| ID | Severity | Area | Finding | Status |
|---|---|---|---|---|
| F-01 | Medium | Desktop status | The dashboard and `ssctl status` judged "out of date" only by the active bundle's age (7 days). Definitions are now published when they change, so every desktop app would show **Out of date** and lose 20 points of its protection score a week after each publish, even with the newest signed definitions. Users learn to ignore a warning that is always on. | Fixed: definitions are current if the bundle is under 7 days old **or** an update check in the last 7 days confirmed it is the latest signed release. Android already worked this way. Test in `ss-agent`. |
| F-02 | Low | Update client | The HTTP client followed redirects from HTTPS to plain HTTP. Signatures still protect every file, but a plain-HTTP hop would show update traffic and allow serving an old (still valid) manifest. Exploiting it would require GitHub itself to redirect, because an attacker cannot inject a redirect into the first HTTPS connection. | Fixed: an `https://` source never follows a redirect to `http://`. |
| F-03 | Low (accepted) | Freshness | A publish is now valid for 365 days (it was 14 days with daily re-signing), because the key cannot be stored on GitHub from here. Someone with write access to bawmer/bawmer could keep serving the current manifest for up to a year, so clients would get nothing newer until it expires. They cannot serve older definitions (rollback is refused) or forged ones (signatures). | Accepted. Protect the GitHub account with two-factor authentication. Publish whenever `signatures/` changes. |
| F-04 | Low | Availability | The `definitions` branch is not protected, so anyone with write access could delete it or force-push to it. Apps would then keep their current definitions but receive no updates. A pushed change is refused (signature check). | Open, needs a GitHub setting (not possible from this session): Settings → Branches → add a rule for `definitions` that blocks deletion and force-push. |
| F-05 | Low | Key custody | The release signing key exists only in this session's temporary storage and in the copy sent to you on 2026-12-17. If both are lost, no one can publish definitions again, and a new key would need a new app release. The copy also passed through the chat. | Keep the key offline (for example in a password manager). Replace it at the planned production key ceremony. |
| F-07 | Medium | Dependencies | Three new Wasmtime advisories ([RUSTSEC-2026-0691](https://rustsec.org/advisories/RUSTSEC-2026-0691), [-0692](https://rustsec.org/advisories/RUSTSEC-2026-0692), [-0693](https://rustsec.org/advisories/RUSTSEC-2026-0693): a WebAssembly guest can abort the host or corrupt its memory). Wasmtime runs the YARA-X detection rules; those rules are signed, so an attacker would also need the signing key, which keeps the risk low. Four dependency versions had been withdrawn by their authors (`ecdsa`, `owned_ttf_parser`, `serde`, `serde_core`). | Fixed: `wasmtime` 48.0.12, `ecdsa` 0.17.1, `owned_ttf_parser` 0.25.3 (with `ab_glyph` 0.2.33), `serde` 1.0.230. `cargo deny check`: advisories, bans, licenses and sources ok. |
| F-06 | Info | 0.12.2 | 0.12.2 builds look for updates at `bawmer.github.io`, which serves nothing, so they never update. No one else can take over that address: GitHub ties it to the Bawmer account. | Replace 0.12.2 with 0.12.3 or newer. |

## Reviewed, no change needed

- **No secrets in either repository.** The release signing key, licence seed, Android keystore
  passwords and private-key blocks are absent from all branches and all history of bawmer/bawmer
  and secureshield-definitions. Committed `.pem` and licence files are public certificates or
  licence text.
- **Integrity does not depend on the host.** The live files were downloaded from
  `raw.githubusercontent.com` and a fresh install accepted them; one changed byte was refused
  ("hash mismatch"). Rollback is refused (`manifest_version`, bundle version). Downloads are capped
  (manifest 1 MiB, bundles 64 MiB) with timeouts.
- **Publish script.** `set -euo pipefail`. It verifies the result like a fresh install before
  pushing and only pushes the `definitions` branch. Two publishes in the same minute fail safely
  (versions must increase). Shellcheck reports only an informational note (SC2012).
- **Unused repository** `Bawmer/secureshield-definitions` is private, its job now starts only by
  hand, and it holds no secret. It can be deleted.
- **Privacy.** Apps send GitHub only a request with the device's IP address, once an hour; the
  privacy policy says so. Tests do not contact the update server.

## Results

Workspace tests pass (378), including ss-mobile with `dev-trust-store`. Clippy is clean on Linux and
Windows, and `cargo deny check` is ok.
