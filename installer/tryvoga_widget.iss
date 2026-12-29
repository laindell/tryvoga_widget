#ifndef MyAppVersion
  #define MyAppVersion "1.4.11"
#endif

[Setup]
AppId={{8C9E5B6A-4E7D-4C2B-9A3E-6B5D4F3C2E1A}}
AppName=Віджет Тривога
AppVersion={#MyAppVersion}
AppPublisher=Kawoman
AppPublisherURL=https://github.com/laindell/tryvoga_widget
AppSupportURL=https://github.com/laindell/tryvoga_widget/issues
AppUpdatesURL=https://github.com/laindell/tryvoga_widget/releases
DefaultDirName={autopf}\TryvogaWidget
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
DisableProgramGroupPage=yes
OutputDir=..\dist
OutputBaseFilename=TryvogaWidget-Setup-v{#MyAppVersion}
SetupIconFile=..\rust\assets\tryvoga.ico
UninstallDisplayIcon={app}\tryvoga_widget.exe
UninstallDisplayName=Віджет Тривога
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64
ArchitecturesInstallIn64BitMode=x64
CloseApplications=yes

[Languages]
Name: "ukrainian"; MessagesFile: "compiler:Languages\Ukrainian.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
ukrainian.AutoStartTask=Запускати разом із Windows
english.AutoStartTask=Start automatically with Windows

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"
Name: "autostart"; Description: "{cm:AutoStartTask}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "..\rust\target\release\tryvoga_widget.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.en.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\geodata\oblasts.geojson"; DestDir: "{app}\geodata"; Flags: ignoreversion
Source: "..\geodata\districts.geojson"; DestDir: "{app}\geodata"; Flags: ignoreversion
Source: "..\geodata\hromadas.geojson"; DestDir: "{app}\geodata"; Flags: ignoreversion
Source: "..\geodata\region_mapping.json"; DestDir: "{app}\geodata"; Flags: ignoreversion
Source: "..\geodata\shelters.json"; DestDir: "{app}\geodata"; Flags: ignoreversion
Source: "..\geodata\README.md"; DestDir: "{app}\geodata"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Віджет Тривога"; Filename: "{app}\tryvoga_widget.exe"; WorkingDir: "{app}"
Name: "{autodesktop}\Віджет Тривога"; Filename: "{app}\tryvoga_widget.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "TryvogaWidget"; ValueData: """{app}\tryvoga_widget.exe"""; Flags: uninsdeletevalue; Tasks: autostart

[Run]
Filename: "{app}\tryvoga_widget.exe"; WorkingDir: "{app}"; Description: "{cm:LaunchProgram,Віджет Тривога}"; Flags: nowait postinstall skipifsilent
Filename: "{app}\tryvoga_widget.exe"; WorkingDir: "{app}"; Flags: nowait skipifnotsilent

[Code]
procedure StopRunningWidget();
var
  ResultCode: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM tryvoga_widget.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopRunningWidget();
  Result := '';
end;

function InitializeUninstall(): Boolean;
begin
  StopRunningWidget();
  Result := True;
end;