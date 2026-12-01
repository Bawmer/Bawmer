; Windows installer for Drumkit Clone (Inno Setup 6).
; Built by CI after the Release build:
;   iscc /DBuildDir=<cmake build dir> /DAppVersion=1.0.0 installer\DrumkitClone.iss

#ifndef BuildDir
  #define BuildDir "..\build"
#endif
#ifndef AppVersion
  #define AppVersion "1.0.0"
#endif
#define Artefacts BuildDir + "\DrumkitClone_artefacts\Release"

[Setup]
AppId={{6E1C2B57-3F0A-4C1E-9B7D-2D4A8C5E7F10}
AppName=Drumkit Clone
AppVersion={#AppVersion}
AppVerName=Drumkit Clone {#AppVersion}
AppPublisher=Bawmer
DefaultDirName={autopf}\Bawmer\Drumkit Clone
DefaultGroupName=Drumkit Clone
DisableProgramGroupPage=yes
DisableDirPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=Output
OutputBaseFilename=DrumkitClone-{#AppVersion}-Windows-x64-Setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
UninstallDisplayName=Drumkit Clone {#AppVersion}
UninstallDisplayIcon={app}\Drumkit Clone.exe
CloseApplications=yes
LicenseFile=..\Resources\THIRD_PARTY_NOTICES.txt

[Types]
Name: "full"; Description: "VST3 plug-in and standalone app"
Name: "plugin"; Description: "VST3 plug-in only"
Name: "custom"; Description: "Custom"; Flags: iscustom

[Components]
Name: "vst3"; Description: "VST3 plug-in (includes the AI drum model)"; Types: full plugin custom; Flags: fixed
Name: "standalone"; Description: "Standalone app"; Types: full

[InstallDelete]
; a previous version's bundle is replaced as a whole
Type: filesandordirs; Name: "{commoncf64}\VST3\Drumkit Clone.vst3"; Components: vst3

[Files]
Source: "{#Artefacts}\VST3\Drumkit Clone.vst3\*"; DestDir: "{commoncf64}\VST3\Drumkit Clone.vst3"; Components: vst3; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#Artefacts}\Standalone\Drumkit Clone.exe"; DestDir: "{app}"; Components: standalone; Flags: ignoreversion
Source: "{#Artefacts}\Standalone\drums-unet.bin"; DestDir: "{app}"; Components: standalone; Flags: ignoreversion
Source: "..\Resources\THIRD_PARTY_NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; DestName: "README.md"; Flags: ignoreversion

[Icons]
Name: "{group}\Drumkit Clone"; Filename: "{app}\Drumkit Clone.exe"; Components: standalone
Name: "{group}\Uninstall Drumkit Clone"; Filename: "{uninstallexe}"

[Run]
Filename: "{app}\Drumkit Clone.exe"; Description: "Open the standalone app"; Components: standalone; Flags: nowait postinstall skipifsilent unchecked

[Messages]
FinishedLabel=Drumkit Clone is installed.%n%nThe VST3 plug-in is in C:\Program Files\Common Files\VST3. Rescan plug-ins in your DAW and add Drumkit Clone to an instrument track.
