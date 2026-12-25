#define MyAppName "KGen View"
#define MyAppExeName "KGenView.exe"

[Setup]
AppId={{E48C455C-0EB6-4D02-9FB8-4F09563CA3AD}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher=KGen View
LicenseFile=..\LICENSE
DefaultDirName={localappdata}\Programs\KGenView
DefaultGroupName=KGen View
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
CloseApplications=yes
RestartApplications=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=KGenView-Setup-x64
SetupIconFile=..\target\kgen-view.ico
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
ShowLanguageDialog=no
ChangesAssociations=yes
ChangesEnvironment=yes
UninstallDisplayIcon={app}\{#MyAppExeName}
VersionInfoVersion={#MyAppVersion}.0
VersionInfoDescription=Instalador de KGen View
VersionInfoCompany=KGen View
VersionInfoCopyright=Copyright (C) 2026 KGen View contributors
VersionInfoProductName=KGen View
VersionInfoProductVersion={#MyAppVersion}.0
VersionInfoOriginalFileName=KGenView-Setup-x64.exe

[Languages]
; The first one is for the systems in any other language.
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"

[CustomMessages]
spanish.ConsoleGroup=Consola:
spanish.ConsolePath=Poder usar kgen-cli desde cualquier carpeta (lo añade al PATH)
english.ConsoleGroup=Console:
english.ConsolePath=Use kgen-cli from any folder (adds it to the PATH)

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "consolepath"; Description: "{cm:ConsolePath}"; GroupDescription: "{cm:ConsoleGroup}"; Flags: unchecked

[Files]
; The first file is quick to extract: the first installation opens it before
; the others, see ShowInstallCard.
Source: "{#KGenExecutable}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#KGenConsole}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\filetype-icons\*.ico"; DestDir: "{app}\icons"; Flags: ignoreversion
Source: "{#VideoRuntime}\*"; DestDir: "{app}\vlc"; Flags: ignoreversion recursesubdirs
Source: "{#PdfiumRuntime}\*"; DestDir: "{app}\pdfium"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{group}\KGen View"; Filename: "{app}\{#MyAppExeName}"; AppUserModelID: "KGen.View"
Name: "{autodesktop}\KGen View"; Filename: "{app}\{#MyAppExeName}"; AppUserModelID: "KGen.View"; Tasks: desktopicon

[Registry]
; The uninstaller removes this folder from the list, see RemoveConsolePath.
Root: HKCU; Subkey: "Environment"; ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}"; Tasks: consolepath; Check: NeedsConsolePath
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\App Paths\KGenView.exe"; ValueType: string; ValueName: ""; ValueData: "{app}\{#MyAppExeName}"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "KGen View"; ValueData: "Software\KGenView\Capabilities"; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\KGenView\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "KGen View"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\KGenView\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "Visor de imágenes y vídeo para Windows"

; Let Windows route its screen clip shortcut to the same interactive overlay.
; Do not pass URI parameters through to the viewer or change the user's default.
Root: HKCU; Subkey: "Software\KGenView\Capabilities\URLAssociations"; ValueType: string; ValueName: "ms-screenclip"; ValueData: "KGenView.ScreenClip"; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Classes\KGenView.ScreenClip"; ValueType: string; ValueName: ""; ValueData: "KGen View"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\KGenView.ScreenClip"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\KGenView.ScreenClip\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\{#MyAppExeName},0"
Root: HKCU; Subkey: "Software\Classes\KGenView.ScreenClip\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" --screenclip"

#include "..\target\filetype-icons\associations.iss"

; Keep defaults selected with previous versions working after an update.
Root: HKCU; Subkey: "Software\Classes\KGenView.Archive"; ValueType: string; ValueName: ""; ValueData: "Archivo ZIP de imágenes"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\KGenView.Archive\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\icons\zip.ico"
Root: HKCU; Subkey: "Software\Classes\KGenView.Archive\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""
Root: HKCU; Subkey: "Software\Classes\KGenView.Video"; ValueType: string; ValueName: ""; ValueData: "Vídeo de KGen View"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\KGenView.Video\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\icons\video.ico"
Root: HKCU; Subkey: "Software\Classes\KGenView.Video\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""
Root: HKCU; Subkey: "Software\Classes\kgen-view"; ValueType: string; ValueName: ""; ValueData: "URL:KGen View catalog"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\kgen-view"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Classes\kgen-view\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\{#MyAppExeName},0"
Root: HKCU; Subkey: "Software\Classes\kgen-view\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""

Root: HKCU; Subkey: "Software\Classes\Applications\KGenView.exe"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "KGen View"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Applications\KGenView.exe\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\{#MyAppExeName},0"
Root: HKCU; Subkey: "Software\Classes\Applications\KGenView.exe\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""
Root: HKCU; Subkey: "Software\Classes\Applications\KGenView.exe\SupportedTypes"; ValueType: string; ValueName: ".zip"; ValueData: ""; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Classes\Applications\KGenView.exe\SupportedTypes"; ValueType: string; ValueName: ".cbz"; ValueData: ""; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Classes\Applications\KGenView.exe\SupportedTypes"; ValueType: string; ValueName: ".pdf"; ValueData: ""; Flags: uninsdeletevalue

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,KGen View}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; The first installation can add it, see src/platform/first_run.rs.
Type: files; Name: "{userdesktop}\KGen View.lnk"

[UninstallRun]
Filename: "{app}\{#MyAppExeName}"; Parameters: "--capture-stop"; Flags: runhidden waituntilterminated; RunOnceId: "StopCaptureHost"

[Code]
var
  ReopenViewer: Boolean;
  ReopenParameters: String;
  InstallStart: Cardinal;
  Lingered: Boolean;

function TickCount: Cardinal;
  external 'GetTickCount@kernel32.dll stdcall setuponly';
function OpenViewerProcess(Access: Cardinal; Inherit: Boolean; ProcessId: Cardinal): THandle;
  external 'OpenProcess@kernel32.dll stdcall setuponly';
function WaitForViewer(Process: THandle; Milliseconds: Cardinal): Cardinal;
  external 'WaitForSingleObject@kernel32.dll stdcall setuponly';
function CloseViewerProcessHandle(Process: THandle): Boolean;
  external 'CloseHandle@kernel32.dll stdcall setuponly';

function NeedsConsolePath: Boolean;
var
  Paths: String;
begin
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', Paths) then Paths := '';
  Result := Pos(';' + Uppercase(ExpandConstant('{app}')) + ';', ';' + Uppercase(Paths) + ';') = 0;
end;

procedure RemoveConsolePath;
var
  Paths, Folder: String;
  Position: Integer;
begin
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', Paths) then Exit;
  Folder := ExpandConstant('{app}');
  Position := Pos(';' + Uppercase(Folder) + ';', ';' + Uppercase(Paths) + ';');
  if Position = 0 then Exit;
  { The position counts the separator that was added in front. }
  if Position > 1 then
    Delete(Paths, Position - 1, Length(Folder) + 1)
  else
    Delete(Paths, 1, Length(Folder) + 1);
  RegWriteExpandStringValue(HKCU, 'Environment', 'Path', Paths);
end;

function UpdateParameter(Prefix: String): String;
var
  I: Integer;
  Arg: String;
begin
  Result := '';
  for I := 1 to ParamCount do
  begin
    Arg := ParamStr(I);
    if Copy(Arg, 1, Length(Prefix)) = Prefix then
    begin
      Result := Copy(Arg, Length(Prefix) + 1, Length(Arg));
      Exit;
    end;
  end;
end;

function DecodeReopenParameters(Encoded: String): Boolean;
var
  I, ByteValue: Integer;
  Bytes: AnsiString;
begin
  Result := False;
  if (Length(Encoded) > 28000) or ((Length(Encoded) mod 2) <> 0) then Exit;
  SetLength(Bytes, Length(Encoded) div 2);
  for I := 1 to Length(Bytes) do
  begin
    ByteValue := StrToIntDef('$' + Copy(Encoded, I * 2 - 1, 2), -1);
    if (ByteValue < 1) or (ByteValue > 255) then Exit;
    Bytes[I] := Chr(ByteValue);
  end;
  ReopenParameters := Utf8Decode(Bytes);
  Result := True;
end;

function IsFirstInstall: Boolean;
begin
  Result := not RegKeyExists(HKCU,
    'Software\Microsoft\Windows\CurrentVersion\Uninstall\{E48C455C-0EB6-4D02-9FB8-4F09563CA3AD}_is1');
end;

{ Any parameter asks for the classic pages. The loader adds /SL5= by itself. }
function HasParameters: Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
    if Copy(ParamStr(I), 1, 5) <> '/SL5=' then Result := True;
end;

{ The first installation happens in a card of the program itself, which runs
  this same installer again without pages and with /KGENCARD. Returns False
  when the card could not finish, and then the classic pages open.
  See src/platform/first_run.rs. }
function ShowInstallCard: Boolean;
var
  ExitCode: Integer;
begin
  Result := False;
  try
    ExtractTemporaryFile('{#MyAppExeName}');
    Result := Exec(ExpandConstant('{tmp}\{#MyAppExeName}'),
      '--install-window "' + ExpandConstant('{srcexe}') + '" ' + ActiveLanguage,
      '', SW_SHOWNORMAL, ewWaitUntilTerminated, ExitCode) and (ExitCode = 0);
  except
    Log('Could not show the installation card: ' + GetExceptionMessage);
  end;
end;

function InitializeSetup: Boolean;
var
  ParentId: Integer;
  Process: THandle;
begin
  Result := True;
  if IsFirstInstall and not HasParameters then
  begin
    Result := not ShowInstallCard;
    Exit;
  end;
  ParentId := StrToIntDef(UpdateParameter('/KGENPARENTPID='), 0);
  if ParentId <= 0 then Exit;
  ReopenViewer := DecodeReopenParameters(UpdateParameter('/KGENREOPEN='));
  if not ReopenViewer then
  begin
    Result := False;
    Exit;
  end;

  Process := OpenViewerProcess($00100000, False, ParentId);
  if Process = 0 then
    Result := DLLGetLastError = 87
  else
  begin
    try
      Result := WaitForViewer(Process, 30000) = 0;
    finally
      CloseViewerProcessHandle(Process);
    end;
  end;
  if not Result then
  begin
    if ActiveLanguage = 'spanish' then
      MsgBox('Cierra KGen View y vuelve a iniciar la actualización.', mbError, MB_OK)
    else
      MsgBox('Close KGen View and start the update again.', mbError, MB_OK);
  end;
end;

{ The process of the card that shows this installation, if there is one. }
function CardProcess: String;
begin
  Result := UpdateParameter('/KGENCARD=');
  if Result = '' then Result := UpdateParameter('/KGENPARENTPID=');
end;

{ The viewer that started the update leaves a card open to show the progress.
  See src/platform/update_window.rs: message WM_APP + 1, 0 = installing with
  the progress in thousandths, 1 = the new version is starting. }
function UpdateCard(Step, Progress: Integer): Boolean;
var
  Card: HWND;
begin
  Result := False;
  if CardProcess = '' then Exit;
  Card := FindWindowByClassName('KGenView.Update.' + CardProcess);
  Result := Card <> 0;
  if Result then PostMessage(Card, $8001, Step, Progress);
end;

{ The card shows the installation at half its speed, like the download, so that
  a quick one can be followed. The second half happens here, before Windows
  opens the other viewers again. The first installation keeps its own time. }
procedure LingerOnCard;
var
  Start, Elapsed, Work: Cardinal;
begin
  if Lingered or (UpdateParameter('/KGENCARD=') <> '') then Exit;
  Lingered := True;
  Start := TickCount;
  Work := Start - InstallStart;
  Elapsed := 0;
  while Elapsed < Work do
  begin
    if not UpdateCard(0, 500 + Round(500.0 * Elapsed / Work)) then Exit;
    Sleep(30);
    Elapsed := TickCount - Start;
  end;
  UpdateCard(0, 1000);
end;

procedure CurInstallProgressChanged(CurProgress, MaxProgress: Integer);
begin
  if (MaxProgress <= 0) or Lingered then Exit;
  if UpdateParameter('/KGENCARD=') <> '' then
  begin
    UpdateCard(0, Round(1000.0 * CurProgress / MaxProgress));
    Exit;
  end;
  UpdateCard(0, Round(500.0 * CurProgress / MaxProgress));
  if CurProgress >= MaxProgress then LingerOnCard;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Extensions: array[0..13] of String;
  I, ExitCode: Integer;
begin
  if CurStep = ssInstall then InstallStart := TickCount;
  if CurStep = ssPostInstall then
  begin
    LingerOnCard;
    Extensions[0] := '.bmp'; Extensions[1] := '.dib'; Extensions[2] := '.jpg';
    Extensions[3] := '.jpeg'; Extensions[4] := '.jpe'; Extensions[5] := '.png';
    Extensions[6] := '.gif'; Extensions[7] := '.tif'; Extensions[8] := '.tiff';
    Extensions[9] := '.ico'; Extensions[10] := '.webp'; Extensions[11] := '.heic';
    Extensions[12] := '.heif'; Extensions[13] := '.jxl';
    for I := 0 to 13 do
      RegDeleteValue(HKCU, 'Software\Classes\' + Extensions[I] + '\OpenWithProgids', 'KGenView.Image');
    RegDeleteValue(HKCU, 'Software\Classes\.jpeg\OpenWithProgids', 'KGenView.jpg');
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Classes\KGenView.Image');
  end;
  if CurStep = ssDone then UpdateCard(1, 0);
  if (CurStep = ssDone) and ReopenViewer then
    if not Exec(ExpandConstant('{app}\{#MyAppExeName}'), ReopenParameters,
      ExpandConstant('{app}'), SW_SHOWNORMAL, ewNoWait, ExitCode) then
      Log('Could not reopen KGen View. Win32 error: ' + IntToStr(ExitCode));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
  begin
    RemoveConsolePath;
    RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'KGenViewCapture');
    RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'KGenView');
  end;
end;
