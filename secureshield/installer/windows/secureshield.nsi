; SecureShield Premium — Windows x64 installer (NSIS 3, Modern UI 2)
;
; Build:   installer/windows/build.sh   (cross-compiles ssctl.exe, signs the
;          baseline bundle, then runs makensis with the defines below)
; Install: SecureShield-Setup-<ver>-x64.exe            (interactive)
;          SecureShield-Setup-<ver>-x64.exe /S          (silent)
;          SecureShield-Setup-<ver>-x64.exe /S /D=C:\Path\To\Dir
;
; What it does
;   * Program files  -> %ProgramFiles%\SecureShield (ssctl.exe, signed baseline signatures, docs)
;   * Data directory -> %ProgramData%\SecureShield, locked to SYSTEM + Administrators
;     (security audit P2-2: the default ProgramData ACL lets Users create files there).
;     A pre-existing data directory that this installer did not create (no marker
;     under HKLM\Software\SecureShield) is moved aside, because a non-admin could
;     have planted a database (exclusions) or keys in it. Data kept by a previous
;     uninstall is reused.
;   * Installs and starts the "SecureShield" Windows service (ssd.exe, LocalSystem,
;     automatic start, restart on failure): real-time protection, scheduled scans,
;     signature updates. Upgrades stop it first; uninstall stops and deletes it.
;   * Installs the dashboard (SecureShield.exe, runs unelevated) with autostart at
;     sign-in (minimized to the tray); admin actions in it trigger UAC.
;   * Activates the bundled signatures (`ssctl sigdb install`) — a scan never runs without them.
;   * Adds the program directory to the machine PATH; Start-menu shortcuts run elevated.
;   * Web shield: native messaging host (ss-webhost.exe) registered for Chrome, Edge,
;     Chromium, Firefox and Thunderbird; the extension / add-in builds are copied to
;     <InstallDir>\extensions. The service's DNS filter adds an NRPT rule that it
;     removes on stop; uninstall removes it again in any case (`ssctl web reset`).
;   * Registers in Settings > Apps with an uninstaller that can keep or remove data.

Unicode true
ManifestDPIAware true
RequestExecutionLevel admin
SetCompressor /SOLID lzma

!ifndef VERSION
  !error "pass -DVERSION=x.y.z"
!endif
!ifndef STAGE
  !error "pass -DSTAGE=<dir with ssctl.exe, baseline.ssdb, docs>"
!endif
!ifndef OUTFILE
  !define OUTFILE "SecureShield-Setup-${VERSION}-x64.exe"
!endif

!define PRODUCT     "SecureShield Premium"
!define PUBLISHER   "SecureShield"
!define REGKEY      "Software\Microsoft\Windows\CurrentVersion\Uninstall\SecureShield"
!define STATEKEY    "Software\SecureShield"   ; HKLM, admin-writable only

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"
!include "WinVer.nsh"
!include "FileFunc.nsh"

Name "${PRODUCT} ${VERSION} (Preview)"
OutFile "${OUTFILE}"
InstallDir "$PROGRAMFILES64\SecureShield"
InstallDirRegKey HKLM "${REGKEY}" "InstallLocation"
BrandingText "${PRODUCT} ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName"     "${PRODUCT}"
VIAddVersionKey "CompanyName"     "${PUBLISHER}"
VIAddVersionKey "FileDescription" "${PRODUCT} Setup"
VIAddVersionKey "FileVersion"     "${VERSION}"
VIAddVersionKey "ProductVersion"  "${VERSION}"
VIAddVersionKey "LegalCopyright"  "(c) 2026 ${PUBLISHER}"

!define MUI_ICON   "secureshield.ico"
!define MUI_UNICON "secureshield.ico"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "Open SecureShield"
!define MUI_FINISHPAGE_RUN_FUNCTION LaunchDashboard
!define MUI_FINISHPAGE_SHOWREADME "$INSTDIR\README.txt"
!define MUI_FINISHPAGE_SHOWREADME_TEXT "Open the quick-start guide"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${STAGE}\LICENSE.txt"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "German"

Var DataDir
Var Fresh

!define SVC "SecureShield"

; Stop the service if it exists and wait (max 30 s) until it has stopped.
!macro StopService
  nsExec::ExecToLog `powershell.exe -NoProfile -NonInteractive -Command "$$s = Get-Service ${SVC} -ErrorAction SilentlyContinue; if ($$s -and $$s.Status -ne 'Stopped') { Stop-Service ${SVC} -Force; $$s.WaitForStatus('Stopped', '00:00:30') }"`
  Pop $0
!macroend

; Set the "Run as administrator" flag on a .lnk (LinkFlags bit 0x2000 at offset 0x14).
!macro RunAsAdminLink LNK
  Push $0
  Push $1
  FileOpen $0 "${LNK}" a
  FileSeek $0 0x15 SET
  FileReadByte $0 $1
  IntOp $1 $1 | 0x20
  FileSeek $0 0x15 SET
  FileWriteByte $0 $1
  FileClose $0
  Pop $1
  Pop $0
!macroend

!macro Shortcut NAME ARGS
  CreateShortcut "$SMPROGRAMS\SecureShield\${NAME}.lnk" "$SYSDIR\cmd.exe" \
    '/k ""$INSTDIR\ssctl.exe" ${ARGS}"' "$INSTDIR\secureshield.ico" 0
  !insertmacro RunAsAdminLink "$SMPROGRAMS\SecureShield\${NAME}.lnk"
!macroend

; Start the dashboard as the signed-in user, not elevated like the installer.
Function LaunchDashboard
  Exec '"$WINDIR\explorer.exe" "$INSTDIR\SecureShield.exe"'
FunctionEnd

; Close running dashboards (all sessions) so their files can be replaced.
!macro StopDashboards
  nsExec::ExecToLog 'taskkill.exe /F /T /IM SecureShield.exe'
  Pop $0
!macroend

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "${PRODUCT} requires 64-bit Windows." /SD IDOK
    Abort
  ${EndIf}
  ${IfNot} ${AtLeastWin10}
    MessageBox MB_ICONSTOP "${PRODUCT} requires Windows 10 or later." /SD IDOK
    Abort
  ${EndIf}
  SetRegView 64
  SetShellVarContext all
  StrCpy $DataDir "$APPDATA\SecureShield"   ; = %ProgramData%\SecureShield in 'all' context
FunctionEnd

Function un.onInit
  SetRegView 64
  SetShellVarContext all
  StrCpy $DataDir "$APPDATA\SecureShield"
FunctionEnd

; Register the native messaging host for one browser family (HKLM, 64-bit view;
; Chrome and Firefox read both views).
!macro NativeHost BASE MANIFEST
  WriteRegStr HKLM "${BASE}\NativeMessagingHosts\com.secureshield.webhost" "" "$INSTDIR\${MANIFEST}"
!macroend

Section "SecureShield" SecMain
  SectionIn RO

  ; ---- data directory: fresh + locked down --------------------------------
  ; ---- stop a running service and dashboards before replacing files ------
  !insertmacro StopService
  !insertmacro StopDashboards

  ClearErrors
  ReadRegDWORD $0 HKLM "${STATEKEY}" "DataDirCreated"
  StrCpy $Fresh "0"
  ${If} $0 != 1
    StrCpy $Fresh "1"
  ${EndIf}
  ${If} $0 != 1
  ${AndIf} ${FileExists} "$DataDir\*.*"
    ; First install but the directory already exists: it may have been planted.
    ${GetTime} "" "L" $1 $2 $3 $4 $5 $6 $7
    Rename "$DataDir" "$DataDir.untrusted-$3$2$1-$5$6$7"
    ${If} ${FileExists} "$DataDir\*.*"
      MessageBox MB_ICONSTOP "$DataDir already exists and could not be moved aside. Remove it and run Setup again." /SD IDOK
      Abort
    ${EndIf}
    DetailPrint "Moved pre-existing data directory aside (not created by this installer)."
  ${EndIf}
  CreateDirectory "$DataDir"
  ; SYSTEM (S-1-5-18) + Administrators (S-1-5-32-544) only, no inheritance from ProgramData.
  nsExec::ExecToLog 'icacls "$DataDir" /setowner *S-1-5-32-544 /T /C /Q'
  Pop $0
  nsExec::ExecToLog 'icacls "$DataDir" /inheritance:r /grant:r *S-1-5-18:(OI)(CI)F *S-1-5-32-544:(OI)(CI)F /Q'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_ICONSTOP "Could not secure $DataDir (icacls exit $0). Installation aborted." /SD IDOK
    Abort
  ${EndIf}
  nsExec::ExecToLog 'icacls "$DataDir\*" /reset /T /C /Q'
  Pop $0
  WriteRegDWORD HKLM "${STATEKEY}" "DataDirCreated" 1

  ; ---- program files -------------------------------------------------------
  SetOutPath "$INSTDIR"
  File "${STAGE}\ssctl.exe"
  File "${STAGE}\ssd.exe"
  File "${STAGE}\SecureShield.exe"
  File "${STAGE}\wintun.dll"
  File "${STAGE}\wintun-LICENSE.txt"
  File "${STAGE}\ss-webhost.exe"
  File "${STAGE}\webhost-chrome.json"
  File "${STAGE}\webhost-mozilla.json"
  File "${STAGE}\README.txt"
  File "${STAGE}\LICENSE.txt"
  File "${STAGE}\THIRD-PARTY-NOTICES.txt"
  File "secureshield.ico"
  SetOutPath "$INSTDIR\licenses"
  File "${STAGE}\licenses\*.txt"
  SetOutPath "$INSTDIR\signatures"
  File "${STAGE}\baseline.ssdb"
  RMDir /r "$INSTDIR\extensions"
  SetOutPath "$INSTDIR\extensions"
  File /r "${STAGE}\extensions\*.*"
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; ---- activate signatures (verified against the key pinned in ssctl.exe) -
  nsExec::ExecToLog '"$INSTDIR\ssctl.exe" --data-dir "$DataDir" sigdb install "$INSTDIR\signatures\baseline.ssdb"'
  Pop $0
  ${If} $0 != 0
    ; Non-zero is expected on upgrades when a same-or-newer bundle is active.
    nsExec::ExecToStack '"$INSTDIR\ssctl.exe" --data-dir "$DataDir" sigdb status'
    Pop $0
    Pop $1
    StrCpy $2 $1 12
    ${If} $2 == "Active: none"
      MessageBox MB_ICONSTOP "The bundled signatures could not be activated. Installation aborted." /SD IDOK
      Abort
    ${EndIf}
  ${EndIf}

  ; ---- default schedule (first install only): weekly quick scan -----------
  ${If} $Fresh == "1"
    nsExec::ExecToLog '"$INSTDIR\ssctl.exe" --data-dir "$DataDir" schedule add --every sun --at 12:00'
    Pop $0
  ${EndIf}

  ; ---- Windows service -------------------------------------------------------
  nsExec::ExecToStack 'sc.exe query ${SVC}'
  Pop $0
  Pop $1
  ${If} $0 == 1060   ; ERROR_SERVICE_DOES_NOT_EXIST
    nsExec::ExecToLog 'sc.exe create ${SVC} binPath= "\"$INSTDIR\ssd.exe\" service" start= auto obj= LocalSystem DisplayName= "SecureShield Protection"'
    Pop $0
    ${If} $0 != 0
      MessageBox MB_ICONSTOP "Could not register the SecureShield service (sc.exe exit $0)." /SD IDOK
      Abort
    ${EndIf}
  ${Else}
    nsExec::ExecToLog 'sc.exe config ${SVC} binPath= "\"$INSTDIR\ssd.exe\" service" start= auto'
    Pop $0
  ${EndIf}
  nsExec::ExecToLog 'sc.exe description ${SVC} "Real-time protection, scheduled scans and signature updates for SecureShield Premium."'
  Pop $0
  nsExec::ExecToLog 'sc.exe failure ${SVC} reset= 86400 actions= restart/5000/restart/15000/restart/60000'
  Pop $0
  nsExec::ExecToLog 'sc.exe failureflag ${SVC} 1'
  Pop $0
  nsExec::ExecToLog 'sc.exe start ${SVC}'
  Pop $0

  ; ---- native messaging host (browser extension, Thunderbird add-in) --------
  !insertmacro NativeHost "Software\Google\Chrome" "webhost-chrome.json"
  !insertmacro NativeHost "Software\Microsoft\Edge" "webhost-chrome.json"
  !insertmacro NativeHost "Software\Chromium" "webhost-chrome.json"
  !insertmacro NativeHost "Software\Mozilla" "webhost-mozilla.json"

  ; ---- PATH ----------------------------------------------------------------
  InitPluginsDir
  File "/oname=$PLUGINSDIR\path-tool.ps1" "path-tool.ps1"
  nsExec::ExecToLog 'powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\path-tool.ps1" -Action Add -Dir "$INSTDIR"'
  Pop $0
  SendMessage ${HWND_BROADCAST} ${WM_WININICHANGE} 0 "STR:Environment" /TIMEOUT=3000

  ; ---- Start menu ----------------------------------------------------------
  CreateDirectory "$SMPROGRAMS\SecureShield"
  CreateShortcut "$SMPROGRAMS\SecureShield\SecureShield.lnk" "$INSTDIR\SecureShield.exe" "" "$INSTDIR\SecureShield.exe" 0
  ; Autostart the dashboard (tray) at sign-in for every user.
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Run" "SecureShield" '"$INSTDIR\SecureShield.exe" --minimized'
  !insertmacro Shortcut "Quick Scan" "scan --quick"
  !insertmacro Shortcut "Protection Status" "service status"
  !insertmacro Shortcut "Pause Protection (15 min)" "service pause --minutes 15"
  !insertmacro Shortcut "Resume Protection" "service resume"
  !insertmacro Shortcut "Quarantine" "quarantine list"
  CreateShortcut "$SMPROGRAMS\SecureShield\SecureShield Command Prompt.lnk" "$SYSDIR\cmd.exe" \
    '/k "cd /d "$INSTDIR" && ssctl --help"' "$INSTDIR\secureshield.ico" 0
  !insertmacro RunAsAdminLink "$SMPROGRAMS\SecureShield\SecureShield Command Prompt.lnk"
  CreateShortcut "$SMPROGRAMS\SecureShield\Quick-start guide.lnk" "$INSTDIR\README.txt"
  CreateShortcut "$SMPROGRAMS\SecureShield\Browser extension.lnk" "$INSTDIR\extensions\README.txt"
  CreateShortcut "$SMPROGRAMS\SecureShield\Uninstall SecureShield.lnk" "$INSTDIR\uninstall.exe"

  ; ---- Settings > Apps -----------------------------------------------------
  WriteRegStr   HKLM "${REGKEY}" "DisplayName"          "${PRODUCT} (Preview)"
  WriteRegStr   HKLM "${REGKEY}" "DisplayVersion"       "${VERSION}"
  WriteRegStr   HKLM "${REGKEY}" "Publisher"            "${PUBLISHER}"
  WriteRegStr   HKLM "${REGKEY}" "DisplayIcon"          "$INSTDIR\secureshield.ico"
  WriteRegStr   HKLM "${REGKEY}" "InstallLocation"      "$INSTDIR"
  WriteRegStr   HKLM "${REGKEY}" "UninstallString"      '"$INSTDIR\uninstall.exe"'
  WriteRegStr   HKLM "${REGKEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKLM "${REGKEY}" "NoModify" 1
  WriteRegDWORD HKLM "${REGKEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKLM "${REGKEY}" "EstimatedSize" "$0"
SectionEnd

Section "Uninstall"
  ; Stop and remove the service first so its files can be deleted.
  !insertmacro StopDashboards
  DeleteRegValue HKLM "Software\Microsoft\Windows\CurrentVersion\Run" "SecureShield"
  !insertmacro StopService
  nsExec::ExecToLog 'sc.exe delete ${SVC}'
  Pop $0

  ; Undo system changes made by protection modules (before the data dir may go:
  ; stealth mode restores the firewall settings saved there).
  nsExec::ExecToLog '"$INSTDIR\ssctl.exe" --data-dir "$DataDir" firewall reset'
  Pop $0
  ; VPN: kill-switch rules, routes, NRPT entries left by a crash.
  nsExec::ExecToLog '"$INSTDIR\ssctl.exe" --data-dir "$DataDir" vpn reset'
  Pop $0
  ; Web shield: the DNS filter's NRPT rule (removed on service stop; again here).
  nsExec::ExecToLog '"$INSTDIR\ssctl.exe" --data-dir "$DataDir" web reset'
  Pop $0
  nsExec::ExecToLog '"$INSTDIR\ssctl.exe" --data-dir "$DataDir" shield remove-decoys'
  Pop $0

  ; Keep data unless the user asks (quarantined items can still be restored after reinstalling).
  MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 \
    "Also delete the quarantine, scan history, file versions and signatures in $DataDir?" /SD IDNO IDNO keep
    RMDir /r "$DataDir"
    DeleteRegKey HKLM "${STATEKEY}"
  keep:

  InitPluginsDir
  File "/oname=$PLUGINSDIR\path-tool.ps1" "path-tool.ps1"
  nsExec::ExecToLog 'powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\path-tool.ps1" -Action Remove -Dir "$INSTDIR"'
  Pop $0
  SendMessage ${HWND_BROADCAST} ${WM_WININICHANGE} 0 "STR:Environment" /TIMEOUT=3000

  RMDir /r "$SMPROGRAMS\SecureShield"
  RMDir /r "$INSTDIR\licenses"
  Delete "$INSTDIR\signatures\baseline.ssdb"
  RMDir  "$INSTDIR\signatures"
  Delete "$INSTDIR\ssctl.exe"
  Delete "$INSTDIR\ssd.exe"
  Delete "$INSTDIR\SecureShield.exe"
  Delete "$INSTDIR\wintun.dll"
  Delete "$INSTDIR\wintun-LICENSE.txt"
  Delete "$INSTDIR\ss-webhost.exe"
  Delete "$INSTDIR\webhost-chrome.json"
  Delete "$INSTDIR\webhost-mozilla.json"
  RMDir /r "$INSTDIR\extensions"
  DeleteRegKey HKLM "Software\Google\Chrome\NativeMessagingHosts\com.secureshield.webhost"
  DeleteRegKey HKLM "Software\Microsoft\Edge\NativeMessagingHosts\com.secureshield.webhost"
  DeleteRegKey HKLM "Software\Chromium\NativeMessagingHosts\com.secureshield.webhost"
  DeleteRegKey HKLM "Software\Mozilla\NativeMessagingHosts\com.secureshield.webhost"
  Delete "$INSTDIR\README.txt"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\THIRD-PARTY-NOTICES.txt"
  Delete "$INSTDIR\secureshield.ico"
  Delete "$INSTDIR\uninstall.exe"
  RMDir  "$INSTDIR"
  DeleteRegKey HKLM "${REGKEY}"
SectionEnd
