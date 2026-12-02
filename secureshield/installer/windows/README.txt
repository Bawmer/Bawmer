SecureShield Premium 0.3 (Preview) - Quick start
================================================

This preview contains the SecureShield dashboard app, the SecureShield Protection
service (real-time protection, scheduled scans, signature updates), the scan
engine and the `ssctl` command-line tool. Firewall, VPN, web shield and the
password vault arrive in later releases; the dashboard marks them as such.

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
  ssctl update --set-source <folder or https URL>   automatic updates (every 4 h)
  ssctl update                           check for signature updates now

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

Uninstall
  Settings > Apps > SecureShield Premium (Preview), or the Start-menu entry.
  You are asked whether to keep the quarantine and history (default: keep).
  Silent: "C:\Program Files\SecureShield\uninstall.exe" /S   (keeps data)

Known limitations of this preview
  * Unsigned installer: SmartScreen shows "Windows protected your PC".
    Choose "More info" > "Run anyway".
  * Real-time protection detects files after they are written (user mode). It
    does not block execution yet; that needs the kernel driver (Phase 2b).
  * There is no public update server yet. Updates work from a folder or an
    HTTPS mirror that you set with `ssctl update --set-source`.
  * Detection uses a small demo rule set. It is not a substitute for Microsoft
    Defender, so keep Defender enabled.
