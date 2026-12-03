# ADR-0013 — Web shield, e-mail shield and browser extension without TLS interception

- Status: Accepted (Phase 6)
- Date: 2026-12-03
- Crates: `ss-web` (targets, reputation, heuristics, policy, DNS filter, mail analysis),
  `ss-webhost` (native messaging host); service thread `ss-service/src/web.rs`;
  `ssctl web` / `ssctl email`; Web page in the dashboard; `extension/` (Chrome/Edge/Firefox
  extension and Thunderbird add-in)

## Context
Master spec §3.5 asks for:
- URL reputation by category, with a cache and the user's own allow/block lists;
- download protection;
- an e-mail shield (attachments, links, quarantine, mail-client add-in);
- a browser extension for Chrome, Edge and Firefox (phishing warning, tracker/ad blocking,
  anti-fingerprinting, HTTPS upgrade, badge, signed local channel, works offline).

Commercial suites reach HTTPS content by installing a local root CA and intercepting TLS
(R-06). ADR-0004 keeps the MVP local-only, so there is no cloud reputation service yet.

## Decision 1 — no HTTPS interception; DNS filter + extension instead (R-06)
HTTPS scanning through a local root CA is **deferred, possibly for good**:
- the private key of a machine-wide trusted CA is a high-value target;
- interception breaks certificate pinning, client certificates, HSTS preload expectations and
  enterprise inspection chains;
- browsers have been moving away from accepting it (Chrome's warnings for intercepted
  connections, Firefox enterprise roots off by default).

What we do instead:
- **DNS filter** (`ss_web::dns`). It covers every application, not only browsers.
  - The service runs a resolver on 127.0.0.1:53. It answers blocked names with
    `0.0.0.0` / `::` and relays everything else byte for byte to the system's upstream
    resolvers, checking id and question.
  - **Fail open.** Before the system DNS is pointed at the filter, a probe query
    (`*.secureshield-probe.invalid`, RFC 6761) must come back through it. After the rule is
    added, a unique probe name resolved by the Windows DNS client must reach the filter,
    otherwise the rule is removed again. While the rule is active, the probe runs every 30 s;
    two failures in a row hand DNS back to the system (the extension keeps protecting) until
    the upstreams answer again.
  - Upstreams are the active adapters' DNS servers, IPv4 first. Windows' `fec0:0:0:ffff::*`
    placeholders and link-local addresses are skipped.
  - Windows: an NRPT rule for `.` (comment "SecureShield Web") points the DNS client at it.
    The rule is removed on stop, again at service start if a crash left it, by
    `ssctl web reset`, and by the uninstaller.
  - Linux: the filter runs, but `resolv.conf` is not rewritten (desktop Linux is not a release
    target yet).
- **Browser extension.** It sees full URLs, including paths of HTTPS pages, before the request
  is sent. This allows URL-prefix lists, look-alike heuristics and a real warning page instead
  of a DNS failure.

The trade-off: page *content* over HTTPS is not inspected (drive-by script payloads, phishing
kits on otherwise clean hosts). Downloads are still scanned by real-time protection once on
disk (R-24).

## Decision 2 — one verdict engine in the service
- `ss_web::policy::Shield` combines several sources:
  - the signed lists from the signature bundle (`web.json` → `WebLists`; domains with
    subdomains, URL prefixes, protected brands);
  - phishing heuristics: Public Suffix List eTLD+1, punycode/confusables, typos,
    brand-in-subdomain, URL tricks; ≥ 70 points means phishing, ≥ 40 suspicious;
  - the user's settings: per-category action block/warn/allow, allow and block lists,
    heuristics on/off.
- Verdicts are cached (4096 entries, FIFO), and the cache is rebuilt whenever the signatures
  or settings change.
- Every client asks the same engine: the DNS filter, `ssctl web check`, the dashboard, the
  extension (through `ss-webhost`) and the e-mail shield. A user's block list therefore applies
  everywhere at once.
- Categories: malware, phishing, c2, suspicious, trackers, ads.
- Web and e-mail shield are **Premium** features (the trial counts). On Free the service
  reports "not included".

## Decision 3 — extension ↔ app channel: native messaging, not a localhost port
- The extension talks to the app through the browsers' **native messaging** host
  `com.secureshield.webhost` (`ss-webhost.exe`). Its stdio framing is 4-byte length + JSON.
- The installer registers the host in HKLM for Chrome, Edge, Chromium and Mozilla. The host
  manifest admits only our extension IDs:
  - Chrome/Edge: `ninmakhkmlbhlfjkknemgebialkhmibm`, pinned by the public `key` in the manifest.
    The private key is kept out of the repository.
  - Firefox: `webshield@secureshield.test`.
  - Thunderbird: `mailshield@secureshield.test`.
- The host checks the caller origin a second time. This is defence in depth only: any local
  program can start `ss-webhost.exe` with forged arguments. The real boundary is the user
  pipe, which only serves harmless requests. The debug-only override `SS_WEBHOST_ANY_CALLER`
  is compiled out of release builds.
- Clients check the pipe's **owner** before sending anything (SYSTEM, Administrators or the
  caller itself) and connect at identification level. A pipe squatted by another account
  while the service is stopped never receives URLs or e-mails (audit B-02).
- Why not a local port: any web page can reach `localhost`, so a local HTTP API would need its
  own authentication. Native messaging is reachable only by the listed extensions. The browser
  starts the host, and the host connects to the service over the existing **user** pipe.
- The host relays only `hello`, `check`, `report`, `email` and `status`, never admin requests.
  Messages are capped at 36 MiB in and 1 MiB out.
- "Signed local channel" in the spec is met by the browser's origin check plus the
  ACL-protected, owner-verified named pipe. Payload signatures would add nothing, because both ends run on the
  same machine and the pipe is already authenticated.

## Decision 4 — the extension works offline and stays a thin client
- The extension is Manifest V3 everywhere. Firefox 128+ and Thunderbird 128+ use the same
  sources, built by `extension/build.mjs`.
- Every build ships the basic lists and the heuristics. The tracker and ad rules are static
  `declarativeNetRequest` rulesets generated from the same `web.json`.
- Online (app reachable), the service's verdict is used: full lists, the user's categories and
  lists. A navigation the app blocks becomes a session redirect rule. Offline, redirect rules
  are made from the bundled threat lists.
- **Warning page.** It must be web-accessible for redirects, so any site can open or frame
  it. The page takes only the address from its fragment; verdict, category and text come from
  the background. It stays empty inside a frame, and the background accepts "continue" only
  from the top-level warning page (audit B-01).
  - For block categories, "continue" stays disabled until the user ticks "I understand the
    risk".
  - Warnings allow "continue anyway". This adds a per-tab, per-host allow rule that is used
    once.
  - Every block and proceed is reported to the service's event log (`web_event`, 30 days).
- **HTTPS upgrade.**
  - A dynamic `upgradeScheme` rule applies to http:// main frames.
  - If the https:// load fails, the host is added to an exception list (max. 500) and the page
    reloads over http.
- **Downloads.** Downloads from addresses with a block verdict are cancelled. Files that land
  on disk are scanned by real-time protection anyway.
- **Anti-fingerprinting.** A content script in the page world (document_start) adds:
  - invisible per-page noise on canvas and audio readouts;
  - a generic GPU in WebGL's unmasked vendor/renderer;
  - common values for `hardwareConcurrency`/`deviceMemory`.
- **Badge.** It shows the current tab's verdict: empty if clean, "!" for a warning, "✕" for a
  block.

## Decision 5 — e-mail shield = analysis of messages, not a mail proxy
- `ss_web::mail` analyses one RFC 5322 message:
  - attachments, including nested messages, go to the malware engine; risky types and double
    extensions are flagged;
  - links are checked by the web shield; mismatched link text is flagged;
  - headers: display-name spoofing, Reply-To redirection, failed SPF/DKIM/DMARC, look-alike
    sender domains, urgency lures.
- Entry points:
  - `ssctl email scan <file.eml> [--quarantine]`;
  - the dashboard;
  - the **Thunderbird add-in**, which sends the raw message through the native host. It
    shows the verdict and can delete dangerous attachments from the message in Thunderbird.
    The add-in has no quarantine; `ssctl email scan --quarantine` quarantines a saved
    message.
- **Deferred:**
  - a POP3/IMAP/SMTP proxy (practically all mail is TLS today, so a proxy would again need
    interception, see Decision 1);
  - an **Outlook add-in** (Office web add-ins need an HTTPS-hosted manifest and cannot reach a
    local process without a local HTTPS server; it comes with the Phase 9 backend).

## Decision 6 — coordination with the VPN
- When the DNS filter is active and the VPN runs a full tunnel, the VPN does not add its own
  NRPT rule (`NetPlan.dns_local`). The filter then forwards to the gateway's resolver
  (`gateway_ip:53`).
- Name resolution therefore still goes through the tunnel (no DNS leak), and blocking keeps
  working while connected.
- Turning the filter off while connected keeps the resolver running as a pure forwarder until
  the VPN disconnects.

## Consequences
- No root CA, no TLS breakage, and nothing to remove from certificate stores on uninstall.
- Coverage gap: content-level threats on HTTPS hosts that are not listed. Mitigation: URL
  prefixes and heuristics in the extension, real-time scanning of downloads, and the cloud
  reputation service in Phase 9.
- The extension is not in the Chrome Web Store, Edge Add-ons or AMO yet. Users add it in
  developer mode; Firefox and Thunderbird only allow it as a temporary add-on until AMO signs
  it. Store publication is a Phase 12 release task (R-46).
- If the service dies while the NRPT rule is in place, Windows name resolution stops until the
  service restarts (R-44).

## Alternatives considered
- **Local root CA + TLS proxy:** rejected for now (Decision 1).
- **WFP/LSP layered filtering:** needs the Phase 2b driver; it would still only see SNI/IPs.
- **localhost HTTP API for the extension:** rejected (Decision 3).
- **Hosts-file blocking:** no wildcards for subdomains, conflicts with admin tools, and changes
  need a restart of the DNS cache. The NRPT approach can be removed cleanly.
