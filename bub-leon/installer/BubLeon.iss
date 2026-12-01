; BUB LEON – AI Plugin Producer — Inno Setup 6 script. Built by scripts/build.ps1 -Installer.
#ifndef StageDir
  #define StageDir "..\dist\stage"
#endif
#define AppName "BUB LEON – AI Plugin Producer"
#define AppVersion "1.0.0"

[Setup]
AppId={{6A0E4D8B-3F0B-4C8B-9B7E-B0B1E0A1C001}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=BUB LEON
DefaultDirName={autopf}\BUB LEON
DefaultGroupName=BUB LEON
OutputBaseFilename=BubLeon-Setup-{#AppVersion}
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
PrivilegesRequired=admin
DisableProgramGroupPage=yes

[Components]
Name: "app"; Description: "BUB LEON backend, MCP server and Desktop Control Center"; Types: full compact custom; Flags: fixed
Name: "vst3"; Description: "BUB LEON Link VST3 plugin (metering + mixdown capture)"; Types: full custom
Name: "midiremote"; Description: "Cubase MIDI Remote script (per-user)"; Types: full custom

[Files]
Source: "{#StageDir}\python\*"; DestDir: "{app}\python"; Components: app; Flags: recursesubdirs ignoreversion
Source: "{#StageDir}\BUB LEON.cmd"; DestDir: "{app}"; Components: app; Flags: ignoreversion
Source: "{#StageDir}\bubleon-cli.cmd"; DestDir: "{app}"; Components: app; Flags: ignoreversion
Source: "{#StageDir}\README.md"; DestDir: "{app}"; Components: app
Source: "{#StageDir}\CAPABILITIES.md"; DestDir: "{app}"; Components: app
Source: "{#StageDir}\docs\*"; DestDir: "{app}\docs"; Components: app; Flags: recursesubdirs
Source: "{#StageDir}\BUB LEON Link.vst3\*"; DestDir: "{commoncf64}\VST3\BUB LEON Link.vst3"; Components: vst3; Flags: recursesubdirs ignoreversion
Source: "{#StageDir}\MIDI Remote\BubLeon\*"; DestDir: "{userdocs}\Steinberg\Cubase\MIDI Remote\Driver Scripts\Local\BubLeon"; Components: midiremote; Flags: recursesubdirs ignoreversion

[Icons]
Name: "{group}\BUB LEON"; Filename: "{app}\BUB LEON.cmd"; WorkingDir: "{app}"
Name: "{group}\BUB LEON documentation"; Filename: "{app}\README.md"
Name: "{autodesktop}\BUB LEON"; Filename: "{app}\BUB LEON.cmd"; WorkingDir: "{app}"; Tasks: desktopicon

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"

[Run]
Filename: "{app}\BUB LEON.cmd"; Description: "Start BUB LEON now"; Flags: postinstall nowait skipifsilent shellexec

[Code]
procedure CurPageChanged(CurPageID: Integer);
begin
  if CurPageID = wpFinished then
    MsgBox('Setup wizard — next steps:' + #13#10#13#10 +
      '1. Install loopMIDI (tobias-erichsen.de) and create two ports:' + #13#10 +
      '   "BUB LEON Bridge In" and "BUB LEON Bridge Out".' + #13#10 +
      '2. Cubase: Studio > MIDI Remote Manager > Reload Scripts, add "BubLeon - Bridge".' + #13#10 +
      '3. Insert "BUB LEON Link" on the Stereo Out for metering and mixdown capture.' + #13#10 +
      '4. Connect Codex / Claude Code: see Settings > MCP in BUB LEON.', mbInformation, MB_OK);
end;
