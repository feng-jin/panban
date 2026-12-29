; Per-user installer: keeps the app under LocalAppData so the built-in updater
; can replace its own exe without an elevation prompt.
#ifndef AppVersion
#define AppVersion "0.1.0"
#endif

[Setup]
AppId={{8E3E1C55-6E8E-4C1B-9C55-4A2B1D9E7F10}
AppName=PanBan
AppVersion={#AppVersion}
AppPublisher=PanBan
VersionInfoProductName=PanBan
VersionInfoProductVersion={#AppVersion}
VersionInfoVersion={#AppVersion}
DefaultDirName={localappdata}\Programs\PanBan
DefaultGroupName=PanBan
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
CloseApplications=yes
RestartApplications=no
AppMutex=Local\PanBanSingleInstance
OutputDir=..\..\dist
OutputBaseFilename=PanBan-{#AppVersion}-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\PanBanDesktop.exe
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\..\assets\icon.ico

[InstallDelete]
Type: files; Name: "{app}\PanBan.exe"

[Files]
Source: "..\..\dist\PanBanDesktop.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\dist\panban.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\PanBan"; Filename: "{app}\PanBanDesktop.exe"
Name: "{userdesktop}\PanBan"; Filename: "{app}\PanBanDesktop.exe"; Tasks: desktopicon

[Tasks]
Name: "desktopicon"; Description: "创建桌面快捷方式"; GroupDescription: "附加任务:"

[Run]
; Interactive installs keep the normal completion-page checkbox. A silent update
; uses the second entry instead, so it does not depend on RegisterApplicationRestart.
Filename: "{app}\PanBanDesktop.exe"; Flags: nowait postinstall skipifsilent; Check: AutoRunEnabled
Filename: "{app}\PanBanDesktop.exe"; Flags: nowait skipifnotsilent; Check: AutoRunEnabled

[Code]
function AutoRunEnabled: Boolean;
begin
  Result := ExpandConstant('{param:AUTORUN|1}') <> '0';
end;

{ The app writes its own HKCU Run value when the user enables launch-at-login;
  the uninstaller has to remove it or a dead path stays behind. Installing a
  newer version runs the old uninstaller first, so remember the value and put
  it back afterwards; otherwise every update would silently turn the feature
  off. }
var
  SavedRunValue: String;
  SavedRunValueExists: Boolean;

function InitializeSetup(): Boolean;
begin
  SavedRunValueExists := RegQueryStringValue(HKEY_CURRENT_USER,
    'Software\Microsoft\Windows\CurrentVersion\Run', 'PanBan', SavedRunValue);
  Result := True;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and SavedRunValueExists then
    RegWriteStringValue(HKEY_CURRENT_USER,
      'Software\Microsoft\Windows\CurrentVersion\Run', 'PanBan', SavedRunValue);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RegDeleteValue(HKEY_CURRENT_USER,
      'Software\Microsoft\Windows\CurrentVersion\Run', 'PanBan');
end;
