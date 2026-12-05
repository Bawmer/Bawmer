; KitBridge Windows x64 installer (Inno Setup 6)
;   iscc /DAppVersion=1.0.0 installer\kitbridge.iss     (after pyinstaller built dist\KitBridge.exe)

#ifndef AppVersion
  #define AppVersion "1.0.0"
#endif
#define AppName "KitBridge"
#define AppExe "KitBridge.exe"

[Setup]
AppId={{0AE84C32-06D0-473E-AE9B-61C114A4FE67}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=KitBridge
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
; per-user install by default (no admin prompt); "install for all users" offered
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputDir=..\dist
OutputBaseFilename=KitBridge-Setup-{#AppVersion}-win-x64
SetupIconFile=..\assets\kitbridge.ico
UninstallDisplayIcon={app}\{#AppExe}
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Dirs]
Name: "{userappdata}\KitBridge\templates"

[Files]
Source: "..\dist\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\templates\HOW_TO_MAKE_THE_TEMPLATE.txt"; DestDir: "{userappdata}\KitBridge\templates"; Flags: ignoreversion
; Bundled Live template if present at build time; never overwrite one the user saved.
#if FileExists(AddBackslash(SourcePath) + "..\templates\template_drumrack.adg")
Source: "..\templates\template_drumrack.adg"; DestDir: "{userappdata}\KitBridge\templates"; Flags: onlyifdoesntexist
#endif

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autoprograms}\KitBridge template folder"; Filename: "{userappdata}\KitBridge\templates"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Run]
Filename: "{userappdata}\KitBridge\templates"; Description: "Open the template folder (put template_drumrack.adg here)"; Flags: postinstall shellexec skipifsilent unchecked
Filename: "{app}\{#AppExe}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent
