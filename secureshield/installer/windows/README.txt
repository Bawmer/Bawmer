SecureShield Premium 0.8 (Preview) - Quick start
================================================

This preview contains the SecureShield dashboard app, the SecureShield Protection
service (real-time protection, scheduled scans, signature updates, firewall,
VPN, web and e-mail shield), the password vault, breach monitor and privacy
dashboard, the performance tools, Secure Browser and Bank Mode, the scan
engine, the browser extension and the `ssctl` command-line tool.

Dashboard
---------
Start menu > SecureShield (it also starts at sign-in and sits in the tray).
- Protection score, real-time status, signatures, last scan
- Run a quick scan (no admin rights needed)
- Full scan, pause/resume, restore, delete: Windows asks for administrator
  approval (UAC) each time, so other programs cannot quietly do these through it
- A notification appears when a threat is found
- Light/dark theme and English/German under Settings
Closing the window keeps it in the tray; "Exit dashboard" in the tray menu
closes it. Protection keeps running in the service either way.

Real-time protection
--------------------
The "SecureShield Protection" Windows service starts automatically. It watches
every user's Downloads, Desktop, Documents, Temp and Startup folders, plus
C:\Windows\Temp. New or changed files are scanned within about a second, and
dangerous ones are moved to the quarantine. In this preview, protection
detects a file right after it is written; it does not block the write itself.
Blocking before a program runs needs a kernel driver, which comes later.

Run as administrator
--------------------
SecureShield keeps its database, quarantine and signatures in
C:\ProgramData\SecureShield, which only SYSTEM and Administrators can access.
The Start-menu shortcuts start elevated automatically. In a terminal, use
"Run as administrator".

Start menu > SecureShield
  Quick Scan             scans Downloads, Desktop, Documents, AppData, Temp, Startup
  Protection Status      service, real-time protection, signatures, updates
  Pause Protection (15 min) / Resume Protection
  Quarantine             lists quarantined items
  SecureShield Command Prompt
                         elevated prompt in the install folder

Common commands (ssctl is on the PATH)
  ssctl scan --quick                     quick scan
  ssctl scan --full                      all fixed drives
  ssctl scan C:\Users\me\Downloads       custom scan
  ssctl scan --report-only <path>        report only, never quarantine
  ssctl quarantine list
  ssctl quarantine restore <id>          (add --exclude to stop detecting it)
  ssctl quarantine delete <id>
  ssctl exclude add path C:\Dev\builds
  ssctl history
  ssctl threats --csv > threats.csv
  ssctl status
  ssctl service status                   real-time protection + service state
  ssctl service pause --minutes 15       pauses, then resumes automatically
  ssctl service resume
  ssctl schedule list                    a weekly quick scan (Sun 12:00) is preset
  ssctl schedule add --every daily --at 03:00 --full
  ssctl update --set-source <folder or https URL>   definition source (default: the account server) — checked every hour, retried within minutes after a failure
  ssctl update                           check for signature updates now

Web shield (Premium; included in the trial)
-------------------------------------------
The service filters DNS for the whole PC: known malware, phishing and malware
control server addresses resolve to nothing in every program. Turning the web
shield off in the dashboard (Web page) removes the filter again.
  ssctl web status                       shield, DNS filter, counters
  ssctl web check <url>                  0 = allowed, 2 = warning, 3 = blocked
  ssctl web events                       recent blocks and warnings
  ssctl web category trackers block      categories: malware phishing c2
                                         suspicious trackers ads (block|warn|allow)
  ssctl web allow <domain> / block <domain> / unlist <domain>
  ssctl web dns off                      keep the browser extension, no DNS filter
  ssctl email scan <file.eml> [--quarantine]
                                         attachments and links of a saved e-mail

Browser extension (Chrome, Edge, Firefox) and Thunderbird add-in
  Start menu > SecureShield > Browser extension explains how to add them from
  C:\Program Files\SecureShield\extensions. The extension warns before phishing
  and malware pages, blocks trackers and ads, upgrades to HTTPS, reduces
  fingerprinting and cancels dangerous downloads. It also works without the app
  (basic lists); with the app it uses the full lists and your settings.

Exit codes: 0 = no threats, 1 = threats found, 2 = error.

What gets quarantined automatically
  Only files rated "Dangerous" (confirmed malware). Suspicious and potentially
  unwanted files are reported, and `ssctl quarantine add <path>` quarantines them.
  Files inside C:\Windows are never quarantined automatically; they are reported
  for review. Quarantined files are encrypted and cannot run.

Test it safely
  The EICAR test file is a harmless industry-standard test string. Note that
  Microsoft Defender detects it as well and may remove it before SecureShield
  sees it.

Password vault, breach monitor, privacy (Premium; included in the trial)
--------------------------------------------------------------------------
Dashboard > Passwords: create a vault with a master password. It is encrypted
on this PC (AES-256-GCM, key from Argon2id) and locks itself after 15 minutes
without use. The master password cannot be recovered - write it down.
- Copy user names and passwords (the clipboard is cleared after 30 seconds),
  2FA codes, password generator, health check (weak, reused, old, leaked).
- Import: CSV exports of Chrome, Edge, Firefox, Bitwarden, LastPass,
  1Password, or Bitwarden JSON. Delete the export file afterwards.
- Autofill: with the browser extension installed, the popup lists the logins
  for the site you are on; click one to fill it (the dashboard must be
  running and the vault unlocked). Logins are only filled on their own site.
- The vault file is %APPDATA%\SecureShield\vault.ssv. Back it up, or export.
Dashboard > Breach Monitor: add your e-mail addresses. SecureShield checks
them against known breaches on this PC (this preview ships demo data; try
breached@secureshield.test) and tells you what to do.
Dashboard > Privacy: which apps use the camera or microphone right now (you
get a notification), which apps may use them, which tracker networks the
extension blocked, and the monthly privacy report.
  ssctl vault status | list | audit | import <file>
  ssctl breach add <email> | list
  ssctl privacy usage | permissions | trackers | report

Performance and data tools
--------------------------
Dashboard > Performance (or "Run Cleanup" on the dashboard):
- Junk cleaner: temp files, browser caches, thumbnails, crash dumps; Recycle
  Bin and old installers in Downloads are offered but not preselected.
- Startup programs: switch items off and on. This uses the same setting as
  Task Manager; nothing is deleted. Items for all users need ssctl run as
  administrator. Impact is an estimate from the program size.
- Resource monitor (CPU, memory, disk per app; total network).
- File shredder: overwrites, then deletes. On SSDs and cloud folders copies
  can survive elsewhere on the device; BitLocker is the real protection.
- Premium: Boost (frees unused memory of your apps, suggests startup items to
  switch off; no registry cleaning), duplicate finder, Do-Not-Disturb (silence
  notifications in games, full screen and presentations), browser data
  shredder (cookies, history, open tabs, cache of closed browsers; saved
  passwords, bookmarks and autofill are never touched).
  ssctl clean junk [--apply] | startup list | large | dupes | shred | boost | top

Secure Browser and Bank Mode
----------------------------
Dashboard > Secure Browser opens Edge, Chrome, Brave or Chromium in a
separate window with its own profile: HTTPS forced, third-party cookies and
WebRTC leaks blocked, no sync or saved passwords, the address checked by the
web shield first. Tracker blocking needs the SecureShield extension; current
Google Chrome does not load it automatically - Edge is used first when
installed.
Bank Mode (Premium): a fresh window that is erased when you close it, no
other extensions, the clipboard cleared at the start, at the end and 30 s
after you copy something. Add your bank's site to the list and it always
opens in Bank Mode. Windows does not let SecureShield block screenshots of a
browser window.
  ssctl browser secure [URL] | bank URL | banks add mybank.com

Uninstall
  Settings > Apps > SecureShield Premium (Preview), or the Start-menu entry.
  You are asked whether to keep the quarantine and history (default: keep).
  Silent: "C:\Program Files\SecureShield\uninstall.exe" /S   (keeps data)

Known limitations of this preview
  * Breach data is a small demo set; the live feed comes with the account
    backend. Vault sync between devices comes with it as well.
  * Unsigned installer: SmartScreen shows "Windows protected your PC".
    Choose "More info" > "Run anyway".
  * Real-time protection detects files after they are written (user mode). It
    does not block execution yet; that needs the kernel driver (Phase 2b).
  * There is no public update server yet. Updates work from a folder or an
    HTTPS mirror that you set with `ssctl update --set-source`.
  * HTTPS traffic is not decrypted: the web shield judges addresses (DNS and
    browser extension), not page content. The extension is not in the browser
    stores yet, so it is added in developer mode (see the extension guide).
  * Secure Browser needs Edge, Chrome, Brave or Chromium installed. It cannot
    block screenshots of the browser window, and anti-fingerprinting is
    limited to a clean, separate profile.
  * Detection uses a small demo rule set. It is not a substitute for Microsoft
    Defender, so keep Defender enabled.
