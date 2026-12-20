; The installer (Inno Setup). Build it with ./scripts/build-installer.ps1,
; which passes the version, the program and the folder to write to.
;
; It installs for this user only, without an administrator, and offers the app
; under "Open with" for .xlsx and .csv. It never makes the app the default:
; nothing writes the (Default) value of a file type or a user's choice.

#ifndef AppVersion
  #error Run scripts\build-installer.ps1
#endif
#define AppName "FastSpreadsheet"
#define AppExe "FastSpreadsheet.exe"

[Setup]
; Never change it: an update finds the earlier version by it.
AppId={{6E0C2B5B-3F0E-4C57-9C0B-5A4F3D7F2E11}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
VersionInfoVersion={#AppVersion}
DefaultDirName={autopf}\{#AppName}
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.22000
OutputDir={#OutDir}
OutputBaseFilename={#AppName}-{#AppVersion}-setup
SetupIconFile=icon.ico
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern dynamic
; Windows' Restart Manager would close a running app without letting it ask
; about unsaved changes: the code below asks the user to close it.
CloseApplications=no
ChangesAssociations=yes

[Tasks]
Name: "desktopicon"; Description: "Put an icon on the &desktop"; Flags: unchecked

[Files]
Source: "{#Program}"; DestDir: "{app}"; DestName: "{#AppExe}"; Flags: ignoreversion
; The icons are Microsoft's, under the MIT license, which goes with them.
Source: "..\crates\fs-app\icons\fluent\LICENSE"; DestDir: "{app}\licenses"; DestName: "Fluent UI System Icons.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Registry]
; What opening a file with the app does.
#define ProgXlsx "FastSpreadsheet.xlsx"
#define ProgCsv "FastSpreadsheet.csv"
Root: HKA; Subkey: "Software\Classes\{#ProgXlsx}"; ValueType: string; ValueData: "Excel Workbook"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\{#ProgXlsx}\DefaultIcon"; ValueType: string; ValueData: "{app}\{#AppExe},0"
Root: HKA; Subkey: "Software\Classes\{#ProgXlsx}\shell\open\command"; ValueType: string; ValueData: """{app}\{#AppExe}"" ""%1"""
Root: HKA; Subkey: "Software\Classes\{#ProgCsv}"; ValueType: string; ValueData: "CSV File"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\{#ProgCsv}\DefaultIcon"; ValueType: string; ValueData: "{app}\{#AppExe},0"
Root: HKA; Subkey: "Software\Classes\{#ProgCsv}\shell\open\command"; ValueType: string; ValueData: """{app}\{#AppExe}"" ""%1"""
; Offered under "Open with", beside what is there. (Uninstalling goes from the
; last line to the first, so a key comes before what is in it.)
Root: HKA; Subkey: "Software\Classes\.xlsx"; Flags: uninsdeletekeyifempty
Root: HKA; Subkey: "Software\Classes\.csv"; Flags: uninsdeletekeyifempty
Root: HKA; Subkey: "Software\Classes\.xlsx\OpenWithProgids"; ValueType: string; ValueName: "{#ProgXlsx}"; ValueData: ""; Flags: uninsdeletevalue uninsdeletekeyifempty
Root: HKA; Subkey: "Software\Classes\.csv\OpenWithProgids"; ValueType: string; ValueName: "{#ProgCsv}"; ValueData: ""; Flags: uninsdeletevalue uninsdeletekeyifempty
; The name and file types Windows shows for the program itself.
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExe}"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "{#AppName}"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExe}\SupportedTypes"; ValueType: string; ValueName: ".xlsx"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExe}\SupportedTypes"; ValueType: string; ValueName: ".csv"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExe}\shell\open\command"; ValueType: string; ValueData: """{app}\{#AppExe}"" ""%1"""
; Listed under Settings > Apps > Default apps, for people who want to choose it.
Root: HKA; Subkey: "Software\{#AppName}"; Flags: uninsdeletekeyifempty
Root: HKA; Subkey: "Software\{#AppName}\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "{#AppName}"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\{#AppName}\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "A fast spreadsheet editor for Excel workbooks and CSV files."
Root: HKA; Subkey: "Software\{#AppName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".xlsx"; ValueData: "{#ProgXlsx}"
Root: HKA; Subkey: "Software\{#AppName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".csv"; ValueData: "{#ProgCsv}"
Root: HKA; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "{#AppName}"; ValueData: "Software\{#AppName}\Capabilities"; Flags: uninsdeletevalue

[Code]
{ Whether the installed app is running: Windows refuses to write to it. }
function IsOpen: Boolean;
var
  Stream: TFileStream;
  Path: String;
begin
  Result := False;
  Path := ExpandConstant('{app}\{#AppExe}');
  if not FileExists(Path) then
    Exit;
  try
    Stream := TFileStream.Create(Path, fmOpenReadWrite or fmShareDenyNone);
    Stream.Free;
  except
    Result := True;
  end;
end;

{ Asks to close the app until it is closed; False when the user gives up, and
  at once when nobody is asked (a silent run). }
function WaitUntilClosed: Boolean;
begin
  Result := True;
  while Result and IsOpen do
    Result := SuppressibleMsgBox('{#AppName} is open. Save your work and close it, then choose Retry.',
      mbError, MB_RETRYCANCEL, IDCANCEL) = IDRETRY;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  if WaitUntilClosed then
    Result := ''
  else
    Result := '{#AppName} is open. Close it, then run this installer again.';
end;

function InitializeUninstall: Boolean;
begin
  Result := WaitUntilClosed;
end;

[Run]
Filename: "{app}\{#AppExe}"; Description: "Open {#AppName}"; Flags: nowait postinstall skipifsilent
