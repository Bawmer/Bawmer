; Windows setup for Lumen MC-64.
; Build: ISCC /DArtefacts=<build>\LumenMC64_artefacts\Release LumenMC64.iss
#define Version "1.0.1"

[Setup]
AppId={{B8B0B4F1-6E0C-4B56-9E0B-0F4C64A1D2E7}
AppName=Lumen MC-64
AppVersion={#Version}
AppPublisher=Lumen Audio
DefaultDirName={autopf}\Lumen MC-64
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
OutputDir=output
OutputBaseFilename=LumenMC64-VST3-Setup-{#Version}

[Types]
Name: plugin; Description: "VST3 plugin"
Name: full; Description: "VST3 plugin and standalone app"
Name: custom; Description: "Custom"; Flags: iscustom

[Components]
Name: vst3; Description: "VST3 plugin"; Types: plugin full custom; Flags: fixed
Name: standalone; Description: "Standalone app"; Types: full

[Files]
Source: "{#Artefacts}\VST3\Lumen MC-64.vst3\*"; DestDir: "{commoncf64}\VST3\Lumen MC-64.vst3"; Components: vst3; Flags: ignoreversion recursesubdirs
Source: "{#Artefacts}\Standalone\Lumen MC-64.exe"; DestDir: "{app}"; Components: standalone; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Lumen MC-64"; Filename: "{app}\Lumen MC-64.exe"; Components: standalone
