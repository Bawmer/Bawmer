# Security audit — Phase 6: web shield, e-mail shield, browser extension (2026-12-03)

**Scope.** The audit covers the following, at commit `ee0ce72` (release 0.6.0):
- `ss-web` (targets, reputation, heuristics, policy, DNS filter, mail analysis);
- `ss-webhost` (native messaging host);
- the service's web thread and the IPC requests added in Phase 6 (`web_check`, `web_report`,
  `email_scan`, `web_events`, `web_reload`);
- `ssctl web` / `ssctl email`;
- the extension (`extension/`: background, warning page, popup, lists, rules, anti-fingerprinting)
  and the Thunderbird add-in;
- the installer changes (native host registration, NRPT clean-up) and the CI jobs.

**Method.** Manual code review along the trust boundaries, then a regression test for every fix
(the "Reproduced" column says how each finding was established):
- web pages vs the extension;
- the extension vs `ss-webhost`;
- `ss-webhost` vs the service;
- any local user vs the user pipe;
- the network vs the DNS filter;
- e-mail senders vs the mail parser and the terminal.

**Threat model.**
- The service runs as SYSTEM.
- The user pipe is open to every authenticated local user.
- The extension runs in the user's browser next to arbitrary web pages.
- E-mails and web pages are attacker-controlled.

## Fixed in this audit

| # | Severity | Finding | Reproduced | Fix | Regression test |
|---|---|---|---|---|---|
| B-01 | **Medium** | **Forged and framed warning pages.** `warning.html` has to be web-accessible (request-rule redirects need that), and it took the verdict, category and reason text from its URL fragment. Any site could:<br>• open it with `a=warn&r=Call +1 …&u=…` and show its own text on a SecureShield-branded page (support scam);<br>• downgrade a block to a one-click warning;<br>• frame it and clickjack "continue anyway".<br>The background accepted `proceed` from any frame. | Confirmed in code (fragment fields rendered; page web-accessible to `<all_urls>`) | • The page takes only the address from the fragment. Verdict, category and text come from the background (`explain`).<br>• A clean address just loads.<br>• The page stays empty in a frame.<br>• The background accepts `proceed`/`leave` only from the top-level warning page (`frameId 0`), and for block verdicts only with the explicit confirmation. | e2e `offline: …` (forged hash, proceed without confirmation refused, framed page empty) |
| B-02 | **Medium** | **User pipe: squatting and stalling** (Windows).<br>(a) While the service is stopped (boot, update, crash restart), any local user can create `\\.\pipe\SecureShield.User.default`. `ss-webhost`, the dashboard and `ssctl` would then send that user every visited URL and every e-mail displayed in Thunderbird, and accept fake "allow" verdicts. Clients connected at the default impersonation level.<br>(b) Synchronous pipes have no timeouts, so a client that connects and never sends blocked the serial user-channel loop for everyone. The extension then fell back to offline mode and the dashboard went blank. Both issues existed since Phase 3; Phase 6 made them matter (continuous URL and mail traffic). | Confirmed in code (no owner check; no pipe timeouts) | (a) `ipc::connect` opens the pipe at identification level (`SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION`) and verifies the pipe **owner**, which cannot be forged without privileges. It must be SYSTEM, BUILTIN\Administrators, or the caller itself (development service in a console). Otherwise the client refuses to talk.<br>(b) New `ipc::IoDeadline`: `CancelSynchronousIo` after 10 s for the read and for the write of each request. Unix sockets got a write timeout as well. | `silent_client_hits_the_io_deadline` (Windows); `roundtrip` covers the owner check (Windows CI: test user, installer test: SYSTEM service from admin and basic users) |
| B-03 | **Medium** | **Terminal escape injection from e-mails and reports** (regression of A-07). `ssctl email scan` printed subject, sender, indicators and attachment names raw. `ssctl web events` printed URLs that any local user can submit through `web_report`. A crafted e-mail could erase lines and print "verdict CLEAN". | Confirmed in code (raw `println!`) | Every line in `ssctl web` / `ssctl email` goes through `safe()`, which escapes control characters and bidi overrides. | `terminal_output_is_sanitised` (helper), all output via the `out!` macro |
| B-04 | Low | **Unbounded event log.** Any local user can cause web events: DNS lookups of blocked names with random subdomains (no dedupe hit), or `web_report` through the user pipe. At the 120/min cap with 1000-character URLs, that is about 6 GB per month in `%ProgramData%` before the 30-day retention runs. | Reasoned | `web_event` is also capped by rows (10 000 newest, about 10 MB), trimmed every 64 inserts. | `web_events_roundtrip` (flood of 10 300 rows) |
| B-05 | Low | **Detection bypass by nesting.** E-mails forwarded as attachments were followed only 3 levels deep. A deeper message was handed to the engine as raw MIME, with base64 still encoded, so an attachment 4 levels down was never decoded or scanned. | Reasoned | Followed 8 levels deep. Deeper nesting adds a "suspicious" indicator, so the verdict is never clean. | `nested_messages_are_followed_and_deep_nesting_is_flagged` |
| B-06 | Low | **DNS filter starvation.** TCP connections shared the 128-request budget with UDP and were held for 5 s, so a local process holding idle TCP connections made the filter drop every UDP query. With the NRPT rule active, that meant no name resolution for any program until the fail-open health check (up to 60 s) removed the rule. | Reasoned | TCP has its own budget (16 connections), with 2 s read/write timeouts. UDP is unaffected. | `idle_tcp_connections_do_not_starve_udp` |
| B-07 | Low | **Download protection race.** If a small download finished before the verdict arrived, `cancel` failed and `erase` only removed the list entry, so the file stayed on disk. | Reasoned | A completed blocked download is deleted (`downloads.removeFile`) before the entry is erased. Real-time protection still scans whatever lands on disk. | e2e download case |
| B-08 | Info | **Documentation.** ADR-0013 said the Thunderbird add-in moves attachments to the quarantine; it deletes them from the message. It also presented the host's caller check as a boundary; any local program can start the host with forged arguments, so the user pipe is the real boundary. | — | ADR-0013 and the extension guide corrected. | — |

## Accepted / open (risk register)

| # | Issue | Why accepted / plan |
|---|---|---|
| B-09 | `ssctl web status` and the dashboard show the allow/block lists to every local user (user channel). | Low sensitivity, and needed for the dashboard of non-admin users. Filtering per caller comes with client identification (R-28). |
| B-10 | The HTTPS-upgrade fallback stores a permanent per-host http exception. An active network attacker who breaks port 443 once can pin a host to http in the extension. | The browser's own HSTS still applies, and an exception only skips our upgrade, never a browser-enforced one. Expire exceptions after 30 days in Phase 12 (R-52). |
| B-11 | The user pipe is still served by one thread. A 25 MiB e-mail scan delays other clients for its duration. | Bounded by B-02's deadline and the 25 MiB cap. Per-connection workers come with the IPC rework in Phase 12 (R-53). |
| B-12 | A local process can saturate the DNS filter until the fail-open check hands DNS back to the system. This disables DNS-level filtering for local attackers. | By design: availability wins over filtering. Local users can use other resolvers or DoH anyway, and the extension still protects the browser. |

## Reviewed, no issue found
- **NRPT scripts:** built from fixed text and an `Ipv4Addr`. No user input reaches PowerShell.
- **Native messaging framing:** the length is checked against `MAX_IN` (36 MiB) before allocation. Answers over 1 MiB are replaced by an error. Unknown message types are refused by serde, and only five request types map to service requests.
- **`email_scan` payload:**
  - the base64 length is checked before decoding (25 MiB), and empty input is rejected;
  - `mail-parser` runs inside the engine's memory and time budgets for attachments;
  - the feature gate (Premium/trial and the shield switch) is enforced in the service, not the client.
- **`web_report`:** the action is limited to block/warn/proceed. The category comes from the service's own verdict, not from the reporter.
- **DNS filter:**
  - binds 127.0.0.1 only;
  - upstream answers must match id and question;
  - never forwards to itself;
  - blocked answers echo only the parsed question;
  - fail-open checks before and after the NRPT rule.
- **Extension pages:**
  - CSP `script-src 'self'; object-src 'none'`;
  - all page output uses `textContent`;
  - `runtime.onMessage` answers only the extension's own pages;
  - no `externally_connectable`, so web pages cannot message the background;
  - the anti-fingerprinting script runs in the page world without extension APIs.
- **Thunderbird:** notification text is plain text. Attachment removal is limited to parts the service flagged.
- **Installer:**
  - native host keys in HKLM (admin-only) point to manifests in `Program Files` (admin-only);
  - each manifest allows only our three extension IDs;
  - uninstall removes the keys, the manifests and the NRPT rule.
- **Secrets:** the Chrome extension private key is not in the repository (only the public key in the manifest). `.gitignore` covers keys, databases and `dist/`.
- **Supply chain:** `cargo deny check` is clean. The extension has no npm runtime dependencies, and Playwright is a pinned, CI-only test tool.

## Verification
- Rust: 245 tests pass, clippy `-D warnings` is clean on Linux and `x86_64-pc-windows-gnu`, and `cargo deny` is clean.
- Extension: 12 unit tests and the 2 Chromium e2e suites pass, with the new forged/framed-page checks.
- Windows-only fixes (B-02) are exercised by the Windows CI test job and the installer end-to-end test.
