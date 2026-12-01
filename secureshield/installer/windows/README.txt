SecureShield Premium 0.1 (Preview) - Quick start
================================================

This preview contains the SecureShield scan engine and the `ssctl` command-line
tool. The dashboard app, real-time protection, firewall and VPN arrive in later
releases.

Run as administrator
--------------------
SecureShield keeps its database, quarantine and signatures in
C:\ProgramData\SecureShield, which only SYSTEM and Administrators can access.
The Start-menu shortcuts start elevated automatically. In a terminal, use
"Run as administrator".

Start menu > SecureShield
  Quick Scan             scans Downloads, Desktop, Documents, AppData, Temp, Startup
  Protection Status      signature version, quarantine, last scan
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
  * On-demand scanning only; no real-time protection yet.
  * The verdict cache is off on Windows (security audit A-01), so repeat scans
    re-read every file.
  * Detection uses a small demo rule set. It is not a substitute for Microsoft
    Defender, so keep Defender enabled.
