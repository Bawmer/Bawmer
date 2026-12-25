; Windows setup: the VST3 plugin plus the separation engine (the Stem Studio app).
; Build: ISCC /DPluginDir=<folder with "Stem Studio.vst3"> /DEngineWheel=<stemstudio-*.whl> StemStudio.iss
#define Version "1.2.1"

[Setup]
AppId={{6C0B0C5E-2D0E-4C0B-9B53-3B6E5A5D7C18}
AppName=Stem Studio
AppVersion={#Version}
AppPublisher=Bawmer
DefaultDirName={autopf}\Stem Studio
DisableDirPage=yes
DisableProgramGroupPage=yes
DefaultGroupName=Stem Studio
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
OutputDir=output
OutputBaseFilename=StemStudio-VST3-Setup-{#Version}
SetupIconFile=..\..\icon.ico
UninstallDisplayIcon={app}\engine\icon.ico
; The engine is installed per user, on behalf of the person who started this setup.
UsedUserAreasWarning=no

[Types]
Name: full; Description: "Plugin and separation engine"
Name: custom; Description: "Custom"; Flags: iscustom

[Components]
Name: vst3; Description: "VST3 plugin"; Types: full custom; Flags: fixed
Name: engine; Description: "Separation engine and desktop app (downloads about 3 GB)"; Types: full; ExtraDiskSpaceRequired: 7000000000

[Files]
Source: "{#PluginDir}\Stem Studio.vst3\*"; DestDir: "{commoncf64}\VST3\Stem Studio.vst3"; Components: vst3; Flags: ignoreversion recursesubdirs
Source: "{#EngineWheel}"; DestDir: "{app}\engine"; Flags: ignoreversion
Source: "..\..\constraints.txt"; DestDir: "{app}\engine"; Flags: ignoreversion
Source: "..\..\install.ps1"; DestDir: "{app}\engine"; Flags: ignoreversion
Source: "..\..\Install Stem Studio.bat"; DestDir: "{app}\engine"; Flags: ignoreversion
Source: "..\..\icon.ico"; DestDir: "{app}\engine"; Flags: ignoreversion

[InstallDelete]
; an older engine package would confuse install.ps1
Type: files; Name: "{app}\engine\*.whl"

[Icons]
Name: "{group}\Install or repair the Stem Studio engine"; Filename: "{app}\engine\Install Stem Studio.bat"; IconFilename: "{app}\engine\icon.ico"

[Code]
procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
  Mode: String;
begin
  if (CurStep <> ssPostInstall) or not WizardIsComponentSelected('engine') then
    exit;
  Mode := '/setup';
  if WizardSilent then
    Mode := '/silent';
  WizardForm.StatusLabel.Caption := 'Installing the separation engine. This downloads about 3 GB, progress is shown in the other window.';
  WizardForm.FilenameLabel.Caption := '';
  if not ExecAsOriginalUser(ExpandConstant('{cmd}'),
      '/C ""' + ExpandConstant('{app}\engine\Install Stem Studio.bat') + '" ' + Mode + '"',
      '', SW_SHOW, ewWaitUntilTerminated, Code) or (Code <> 0) then
    SuppressibleMsgBox('The plugin is installed, but the separation engine is not. It is needed to split songs.' + #13#10#13#10 +
      'Check your internet connection and disk space, then choose "Install or repair the Stem Studio engine" in the Start menu.',
      mbError, MB_OK, IDOK);
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  Engine: String;
  Code: Integer;
  Remove: Boolean;
begin
  Engine := ExpandConstant('{localappdata}\StemStudio');
  if (Step <> usPostUninstall) or not DirExists(Engine) then
    exit;
  { A silent uninstall keeps the engine unless it is told otherwise. }
  if UninstallSilent then
    Remove := Pos('/REMOVEENGINE', Uppercase(GetCmdTail)) > 0
  else
    Remove := MsgBox('Also remove the separation engine, the desktop app and the downloaded models?' + #13#10 +
      'Your stems and recordings in the Music folder are kept.', mbConfirmation, MB_YESNO) = IDYES;
  if Remove then
  begin
    { A running engine locks its files. }
    Exec('powershell.exe', '-NoProfile -Command "Get-CimInstance Win32_Process -Filter \"Name like ''python%''\" | ' +
      'Where-Object { $_.CommandLine -like ''*-m stemstudio*'' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }; Start-Sleep 2"',
      '', SW_HIDE, ewWaitUntilTerminated, Code);
    DelTree(Engine, True, True, True);
    DeleteFile(ExpandConstant('{userdesktop}\Stem Studio.lnk'));
    DeleteFile(ExpandConstant('{userprograms}\Stem Studio.lnk'));
  end;
end;
