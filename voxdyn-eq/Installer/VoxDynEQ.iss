; Inno Setup 6.3+ script. Build the plugin in Release first, then run from the project folder:
;   ISCC.exe Installer\VoxDynEQ.iss
; The installer is written to build\installer.

#define AppName      "VoxDyn EQ"
#define AppVersion   "1.0.0"
#define AppPublisher "BUB LEON"
#define Artefacts    "..\build\VoxDynEQ_artefacts\Release"

[Setup]
; Never change AppId: it is how a newer installer finds and upgrades an existing installation.
AppId={{6B0E3C52-7A4D-4F0B-9C1E-3D5A8E2F7B14}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppPublisher}
VersionInfoVersion={#AppVersion}
DefaultDirName={autopf}\{#AppPublisher}\{#AppName}
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir=..\build\installer
OutputBaseFilename=VoxDynEQ-{#AppVersion}-Windows-x64-Setup
UninstallDisplayName={#AppName}
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes

[Types]
Name: "full"; Description: "Everything"
Name: "custom"; Description: "Choose components"; Flags: iscustom

[Components]
Name: "vst3"; Description: "VST3 plugin (Cubase, Ableton Live, Studio One, Reaper, ...)"; Types: full custom
Name: "aax"; Description: "AAX plugin (Pro Tools)"; Types: full
Name: "standalone"; Description: "Standalone application"; Types: full

[InstallDelete]
; Plugin bundles are folders: clear the old one so that no stale files survive an upgrade.
Type: filesandordirs; Name: "{commoncf64}\VST3\{#AppName}.vst3"; Components: vst3
Type: filesandordirs; Name: "{commoncf64}\Avid\Audio\Plug-Ins\{#AppName}.aaxplugin"; Components: aax

[Files]
Source: "{#Artefacts}\VST3\{#AppName}.vst3\*"; DestDir: "{commoncf64}\VST3\{#AppName}.vst3"; Components: vst3; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#Artefacts}\AAX\{#AppName}.aaxplugin\*"; DestDir: "{commoncf64}\Avid\Audio\Plug-Ins\{#AppName}.aaxplugin"; Components: aax; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#Artefacts}\Standalone\{#AppName}.exe"; DestDir: "{app}"; Components: standalone; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppName}.exe"; Components: standalone
