; HarmonyForge — Windows installer (Inno Setup 6)
; Build:  iscc installer\HarmonyForge.iss        (run from the harmony-forge folder after a Release build)
; Output: build\installer-output\HarmonyForge-<version>-Setup-x64.exe
;
; Installs HarmonyForge.vst3 into the standard VST3 folder:
;   all users : C:\Program Files\Common Files\VST3\       (needs elevation)
;   just me   : %LOCALAPPDATA%\Programs\Common\VST3\      (no elevation; the per-user VST3 path)
; plus the factory presets, documentation and an uninstaller.

#define AppName "HarmonyForge"
#define AppVersion "1.0.0"
#define AppPublisher "Bawmer Audio"
#define BuildDir "..\build"

[Setup]
AppId={{3E0B6E52-5C7A-4D8E-9B1E-6A2F1C9D4B70}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
DefaultDirName={code:VST3Root}\{#AppName}.vst3
DisableDirPage=yes
DefaultGroupName={#AppName}
AllowNoIcons=yes
LicenseFile=..\LICENSE
OutputDir={#BuildDir}\installer-output
OutputBaseFilename={#AppName}-{#AppVersion}-Setup-x64
Compression=lzma2/max
SolidCompression=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.19044
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=dialog commandline
UninstallDisplayName={#AppName} {#AppVersion} (VST3)
WizardStyle=modern
SetupLogging=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Files]
; the complete VST3 bundle (Contents\x86_64-win\HarmonyForge.vst3, moduleinfo.json, Resources)
Source: "{#BuildDir}\VST3\Release\HarmonyForge.vst3\*"; DestDir: "{code:VST3Root}\HarmonyForge.vst3"; Flags: ignoreversion recursesubdirs createallsubdirs
; factory presets (.hfp) - also built into the plug-in; provided as files for import/sharing
Source: "{#BuildDir}\presets\Factory\*.hfp"; DestDir: "{code:DocsRoot}\Factory Presets"; Flags: ignoreversion skipifsourcedoesntexist
Source: "..\README.md"; DestDir: "{code:DocsRoot}"; Flags: ignoreversion
Source: "..\docs\USER_GUIDE.md"; DestDir: "{code:DocsRoot}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{code:DocsRoot}"; Flags: ignoreversion
Source: "..\THIRD_PARTY_NOTICES.txt"; DestDir: "{code:DocsRoot}"; Flags: ignoreversion
Source: "..\CHANGELOG.md"; DestDir: "{code:DocsRoot}"; Flags: ignoreversion

[Icons]
Name: "{group}\HarmonyForge User Guide"; Filename: "{code:DocsRoot}\USER_GUIDE.md"
Name: "{group}\HarmonyForge Read Me"; Filename: "{code:DocsRoot}\README.md"
Name: "{group}\Factory Presets"; Filename: "{code:DocsRoot}\Factory Presets"
Name: "{group}\Uninstall HarmonyForge"; Filename: "{uninstallexe}"

[UninstallDelete]
; remove the whole bundle folder (and nothing else); user presets in %APPDATA% are kept
Type: filesandordirs; Name: "{code:VST3Root}\HarmonyForge.vst3"
Type: dirifempty; Name: "{code:DocsRoot}\Factory Presets"
Type: dirifempty; Name: "{code:DocsRoot}"

[Code]
function VST3Root (Param: String): String;
begin
  if IsAdminInstallMode then
    Result := ExpandConstant ('{commoncf64}\VST3')
  else
    Result := ExpandConstant ('{localappdata}\Programs\Common\VST3');
end;

function DocsRoot (Param: String): String;
begin
  if IsAdminInstallMode then
    Result := ExpandConstant ('{commonpf64}\{#AppPublisher}\{#AppName}')
  else
    Result := ExpandConstant ('{localappdata}\Programs\{#AppPublisher}\{#AppName}');
end;
