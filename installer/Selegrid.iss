; The installer (Inno Setup). Build it with ./scripts/build-installer.ps1,
; which passes the version, the app's folder (scripts\app-folder.ps1) and the
; folder to write to.
;
; It installs for this user only, without an administrator, and offers the app
; under "Open with" for .xlsx and .csv. It never makes the app the default:
; nothing writes the (Default) value of a file type or a user's choice.
;
; Until 2026-12-21 the app was called FastSpreadsheet. Installing over such an
; install (the same AppId) moves it to a Selegrid folder and removes what the
; old name left: the program, its shortcuts, file types and Default apps entry.

#ifndef AppVersion
  #error Run scripts\build-installer.ps1
#endif
#define AppName "Selegrid"
#define AppExe "Selegrid.exe"
; Windows groups the app's windows and shortcuts by it (main.rs's APP_ID).
#define AppUserModelId "dev.selegrid.app"
#define OldName "FastSpreadsheet"
#define OldExe "FastSpreadsheet.exe"

[Setup]
; Never change it: an update finds the earlier version by it (the
; FastSpreadsheet installs too).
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
; The uninstaller stays out of the app's folder, so that the folder holds just
; what a release's zip does: NSH's updater then patches it (a patch fits only
; files that are exactly the previous release's) instead of downloading it all.
UninstallFilesDir={localappdata}\{#AppName}\Uninstall
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern dynamic
; Windows' Restart Manager would close a running app without letting it ask
; about unsaved changes: the code below asks the user to close it.
CloseApplications=no
ChangesAssociations=yes

[Tasks]
Name: "desktopicon"; Description: "Put an icon on the &desktop"; Flags: unchecked

[InstallDelete]
; What the old name left where the new one goes. (The old folder itself, when
; the app moves out of it, is emptied by the code below.)
Type: files; Name: "{app}\{#OldExe}"
Type: files; Name: "{autoprograms}\{#OldName}.lnk"
Type: files; Name: "{autodesktop}\{#OldName}.lnk"
; Before 0.2.1 the uninstaller was in the app's folder (now UninstallFilesDir).
Type: files; Name: "{app}\unins???.*"

[Files]
; The app's folder as scripts\app-folder.ps1 lays it out: the program, the
; licenses (Selegrid's, PolyForm Strict 1.0.0; the icons', Microsoft's MIT) and
; what NSH's updater reads (nsh\app.json, nsh\assets\nsh-updater.json). An
; update's zip holds the same, and replaces these files in place.
Source: "{#AppDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[UninstallDelete]
; An update replaces the files above with its own, and may bring new ones,
; which the uninstaller's list doesn't name; and the updater leaves what was
; in use (.nsh-updater-old-*) for the next start to remove.
Type: filesandordirs; Name: "{app}\nsh"
Type: filesandordirs; Name: "{app}\licenses"
Type: filesandordirs; Name: "{app}\.nsh-updater-*"
Type: dirifempty; Name: "{app}"

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"; AppUserModelID: "{#AppUserModelId}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; AppUserModelID: "{#AppUserModelId}"; Tasks: desktopicon

[Registry]
; The old name's file types and Default apps entry go first, so Windows lists
; the app once.
Root: HKA; Subkey: "Software\Classes\{#OldName}.xlsx"; ValueType: none; Flags: deletekey
Root: HKA; Subkey: "Software\Classes\{#OldName}.csv"; ValueType: none; Flags: deletekey
Root: HKA; Subkey: "Software\Classes\.xlsx\OpenWithProgids"; ValueType: none; ValueName: "{#OldName}.xlsx"; Flags: deletevalue
Root: HKA; Subkey: "Software\Classes\.csv\OpenWithProgids"; ValueType: none; ValueName: "{#OldName}.csv"; Flags: deletevalue
Root: HKA; Subkey: "Software\Classes\Applications\{#OldExe}"; ValueType: none; Flags: deletekey
Root: HKA; Subkey: "Software\{#OldName}"; ValueType: none; Flags: deletekey
Root: HKA; Subkey: "Software\RegisteredApplications"; ValueType: none; ValueName: "{#OldName}"; Flags: deletevalue
; What opening a file with the app does.
#define ProgXlsx "Selegrid.xlsx"
#define ProgCsv "Selegrid.csv"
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
Root: HKA; Subkey: "Software\{#AppName}\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "A fast, native editor for Excel workbooks and CSV files."
Root: HKA; Subkey: "Software\{#AppName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".xlsx"; ValueData: "{#ProgXlsx}"
Root: HKA; Subkey: "Software\{#AppName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".csv"; ValueData: "{#ProgCsv}"
Root: HKA; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "{#AppName}"; ValueData: "Software\{#AppName}\Capabilities"; Flags: uninsdeletevalue

[Code]
var
  { The folder of an install under the old name that the app moves out of
    ('' when there is none). }
  OldDir: String;

{ An install in a folder of the old name moves to one of the new name beside
  it; a folder the user named otherwise stays. }
procedure InitializeWizard;
var
  Dir: String;
begin
  Dir := RemoveBackslashUnlessRoot(WizardForm.DirEdit.Text);
  if CompareText(ExtractFileName(Dir), '{#OldName}') = 0 then
  begin
    OldDir := Dir;
    WizardForm.DirEdit.Text := ExtractFilePath(Dir) + '{#AppName}';
  end;
end;

{ Whether the program at Path is running: Windows refuses to write to it. }
function IsRunning(Path: String): Boolean;
var
  Stream: TFileStream;
begin
  Result := False;
  if not FileExists(Path) then
    Exit;
  try
    Stream := TFileStream.Create(Path, fmOpenReadWrite or fmShareDenyNone);
    Stream.Free;
  except
    Result := True;
  end;
end;

{ Whether the installed app is running, under either name. }
function IsOpen: Boolean;
begin
  Result := IsRunning(ExpandConstant('{app}\{#AppExe}'))
    or IsRunning(ExpandConstant('{app}\{#OldExe}'))
    or ((OldDir <> '') and IsRunning(OldDir + '\{#OldExe}'));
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

{ Once the app is in its new folder: the old one's program, uninstaller and
  license go, and the folder too when nothing else is in it. }
procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and (OldDir <> '') then
  begin
    DeleteFile(OldDir + '\{#OldExe}');
    DeleteFile(OldDir + '\unins000.exe');
    DeleteFile(OldDir + '\unins000.dat');
    DeleteFile(OldDir + '\unins000.msg');
    DeleteFile(OldDir + '\licenses\Fluent UI System Icons.txt');
    RemoveDir(OldDir + '\licenses');
    RemoveDir(OldDir);
  end;
end;

function InitializeUninstall: Boolean;
begin
  Result := WaitUntilClosed;
end;

[Run]
Filename: "{app}\{#AppExe}"; Description: "Open {#AppName}"; Flags: nowait postinstall skipifsilent
