; The Windows installer: the App, the Bridge Service and the Task Hub, each
; chosen on its own. The Release workflow builds it.
; By hand, with Inno Setup 6.7.4 or a newer 6.x:
;   cargo build --release -p unimatrix-app -p unimatrix-bridge -p unimatrix-hub
;   ISCC /DVersion=0.1.0 packaging\windows\unimatrix.iss
; It comes out in target\installer.
;
; Unattended: UniMatrix-Setup.exe /VERYSILENT /COMPONENTS="app,bridge,hub"
;   /HUBDOMAIN=hub.example.com /HUBEMAIL=you@example.com
;
; An update closes the programs it replaces and starts again the ones that were
; running: the Task Hub as its service, the App, and the Bridge Service, which
; starts in the tray. test-update.ps1 checks this on the runner.

#ifndef Version
  #define Version "0.0.0"
#endif
#define Bin "..\..\target\release"
#define WebView2 "MicrosoftEdgeWebview2Setup.exe"
#define HubService "UniMatrixHub"

[Setup]
AppId={{B9F70371-CF38-4523-AB21-7E1C338FDADC}
AppName=UniMatrix
AppVersion={#Version}
AppVerName=UniMatrix {#Version}
AppPublisher=Octagon Interactive
VersionInfoVersion={#Version}
DefaultDirName={autopf}\UniMatrix
DefaultGroupName=UniMatrix
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; WebView2 needs Windows 10 1809 or later.
MinVersion=10.0.17763
OutputDir=..\..\target\installer
OutputBaseFilename=UniMatrix-Setup-{#Version}-x64
SetupIconFile=..\..\app\src-tauri\icons\icon.ico
UninstallDisplayIcon={uninstallexe}
UninstallDisplayName=UniMatrix
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
; CloseRunning closes the programs of this install, and Restart Manager whatever
; else holds their files. Closing the Bridge Service ends the agents it runs.
CloseApplications=yes
RestartApplications=no
; In the temporary folder. It says when a folder was moved aside (MakeFolder).
SetupLogging=yes

[Types]
Name: "everyday"; Description: "App and Bridge Service"
Name: "app"; Description: "App only"
Name: "bridge"; Description: "Bridge Service only"
Name: "custom"; Description: "Custom"; Flags: iscustom

; Which computer needs which, in a few words each.
[Components]
Name: "app"; Description: "App, where you direct the work from"; Types: everyday app
Name: "bridge"; Description: "Bridge Service, where your agents work on your projects"; Types: everyday bridge
Name: "hub"; Description: "Task Hub server, on a computer that is always on"

[Tasks]
Name: "desktopicon"; Description: "Desktop shortcuts"; Flags: unchecked

[Files]
Source: "{#Bin}\unimatrix-app.exe"; DestDir: "{app}"; Components: app; Flags: ignoreversion
Source: "{#Bin}\unimatrix-bridge.exe"; DestDir: "{app}"; Components: bridge; Flags: ignoreversion
; Turns voice messages into text, started by the Bridge Service for each one.
Source: "{#Bin}\unimatrix-speech.exe"; DestDir: "{app}"; Components: bridge; Flags: ignoreversion
; Speaks answers and clones voices locally, started by the Bridge Service.
Source: "{#Bin}\unimatrix-voice.exe"; DestDir: "{app}"; Components: bridge; Flags: ignoreversion
Source: "{#Bin}\unimatrix-hub.exe"; DestDir: "{app}"; Components: hub; Flags: ignoreversion
; With whichever component is chosen.
Source: "..\..\LICENSE.md"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "..\..\THIRD-PARTY-NOTICES.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion
#if FileExists(AddBackslash(SourcePath) + WebView2)
Source: "{#WebView2}"; DestDir: "{tmp}"; Components: app bridge; Check: NeedsWebView2; Flags: deleteafterinstall
#endif

[Icons]
; A program's notifications carry its identifier, and Windows shows them only for a shortcut with that id. The Bridge
; Service shows one when a newer version is out.
Name: "{autoprograms}\UniMatrix"; Filename: "{app}\unimatrix-app.exe"; Components: app; AppUserModelID: "com.octagoninteractive.unimatrix.app"
Name: "{autoprograms}\UniMatrix Bridge Service"; Filename: "{app}\unimatrix-bridge.exe"; Components: bridge; AppUserModelID: "com.octagoninteractive.unimatrix.bridge"
Name: "{autodesktop}\UniMatrix"; Filename: "{app}\unimatrix-app.exe"; Components: app; Tasks: desktopicon; AppUserModelID: "com.octagoninteractive.unimatrix.app"
Name: "{autodesktop}\UniMatrix Bridge Service"; Filename: "{app}\unimatrix-bridge.exe"; Components: bridge; Tasks: desktopicon; AppUserModelID: "com.octagoninteractive.unimatrix.bridge"

[Run]
#if FileExists(AddBackslash(SourcePath) + WebView2)
Filename: "{tmp}\{#WebView2}"; Parameters: "/silent /install"; StatusMsg: "Installing Microsoft Edge WebView2..."; Components: app bridge; Check: NeedsWebView2
#endif
; Setup turns on Windows' redirection guard for itself, which stops it at links that no administrator made, such as the
; junctions in a project's node_modules. An older Inno Setup hands the guard down to the two programs started here and in
; StartAgain, and so to every agent. Version 7 is untried, and [Code] declares pointers as Longword, which fits only a
; 32-bit Setup.
#if Ver < EncodeVer(6, 7, 4) || Ver >= EncodeVer(7, 0, 0)
  #error Use Inno Setup 6.7.4 or a newer 6.x. With an older one, agents started after an install or update can't follow links in a project. Version 7 has not been tried with this script.
#endif
; A program that was running starts again by itself (StartAgain).
Filename: "{app}\unimatrix-bridge.exe"; Description: "Start the Bridge Service"; Components: bridge; Check: not WasRunning('unimatrix-bridge.exe'); Flags: nowait postinstall skipifsilent runasoriginaluser
Filename: "{app}\unimatrix-app.exe"; Description: "Open UniMatrix"; Components: app; Check: not WasRunning('unimatrix-app.exe'); Flags: nowait postinstall skipifsilent runasoriginaluser

; The voice models the Bridge Service downloads, the speech model and Phonon, about 1 GB, which nothing else uses.
[UninstallDelete]
Type: filesandordirs; Name: "{localappdata}\com.octagoninteractive.unimatrix.bridge\speech"; Components: bridge

; CloseRunning has stopped the Task Hub and closed the programs by then.
[UninstallRun]
Filename: "{sys}\sc.exe"; Parameters: "delete {#HubService}"; Components: hub; Flags: runhidden; RunOnceId: "DeleteHub"
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""UniMatrix Task Hub"""; Components: hub; Flags: runhidden; RunOnceId: "HubFirewall"
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""UniMatrix Bridge Service"""; Components: bridge; Flags: runhidden; RunOnceId: "BridgeFirewall"

[Code]
const
  WM_ENDSESSION = $0016;
  ENDSESSION_CLOSEAPP = 1;
  { How long the programs have to close before they are ended, in milliseconds. }
  CloseWait = 10000;
  SE_FILE_OBJECT = 1;
  OWNER_SECURITY_INFORMATION = 1;
  WinLocalSystemSid = 22;
  WinBuiltinAdministratorsSid = 26;

var
  HubPage: TInputQueryWizardPage;
  WmiService: Variant;
  { The programs of this install running when it began: each process, the file
    it runs, and whether it was asked to close. }
  RunningPids: array of Integer;
  RunningFiles: array of String;
  RunningAsked: array of Boolean;

function EnumWindows(Callback: Longword; Param: Longint): Longint;
  external 'EnumWindows@user32.dll stdcall';
function GetWindowThreadProcessId(Wnd: HWND; var ProcessId: Integer): Integer;
  external 'GetWindowThreadProcessId@user32.dll stdcall';
{ Owner points into Descriptor, which LocalFree frees. }
function GetNamedSecurityInfo(Path: String; ObjectType, Wanted: Longint; var Owner: Longword; Group, Dacl, Sacl: Longword; var Descriptor: Longword): Longint;
  external 'GetNamedSecurityInfoW@advapi32.dll stdcall';
function IsWellKnownSid(Sid: Longword; Known: Longint): Longint;
  external 'IsWellKnownSid@advapi32.dll stdcall';
function LocalFree(Memory: Longword): Longword;
  external 'LocalFree@kernel32.dll stdcall';

{ WebView2 shows the App and the Bridge Service. Windows 11 has it, and so do
  most copies of Windows 10. }
function NeedsWebView2: Boolean;
var
  Version: String;
begin
  Result := not ((RegQueryStringValue(HKLM32, 'SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}', 'pv', Version)
                  and (Version <> '') and (Version <> '0.0.0.0'))
              or (RegQueryStringValue(HKCU, 'Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}', 'pv', Version)
                  and (Version <> '') and (Version <> '0.0.0.0')));
end;

function HubParent: String;
begin
  Result := ExpandConstant('{commonappdata}\UniMatrix');
end;

function HubFolder: String;
begin
  Result := HubParent + '\Hub';
end;

function HubSettingsFile: String;
begin
  Result := HubFolder + '\hub.env';
end;

{ Whether it ran and reported no error. }
function RunHidden(FileName, Parameters: String): Boolean;
var
  Code: Integer;
begin
  Result := Exec(ExpandConstant('{sys}\') + FileName, Parameters, '', SW_HIDE, ewWaitUntilTerminated, Code);
  if Code <> 0 then Result := False;
end;

{ The attributes of what is at Path, of a link itself and not of what it leads to. 0 when nothing is there. }
function AttributesOf(Path: String): Longword;
var
  Found: TFindRec;
begin
  Result := 0;
  if FindFirst(Path, Found) then begin
    Result := Found.Attributes;
    FindClose(Found);
  end;
end;

{ A junction is one too. }
function IsLink(Path: String): Boolean;
begin
  Result := (AttributesOf(Path) and FILE_ATTRIBUTE_REPARSE_POINT) <> 0;
end;

{ Whether Path belongs to Administrators or SYSTEM, to whom no other account can give what it made. }
function BelongsToAdministrators(Path: String): Boolean;
var
  Owner, Descriptor: Longword;
begin
  Result := False;
  if GetNamedSecurityInfo(Path, SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION, Owner, 0, 0, 0, Descriptor) <> 0 then exit;
  Result := (IsWellKnownSid(Owner, WinBuiltinAdministratorsSid) <> 0) or (IsWellKnownSid(Owner, WinLocalSystemSid) <> 0);
  LocalFree(Descriptor);
end;

{ Whether Path is a folder that no other account prepared. }
function IsOurFolder(Path: String): Boolean;
begin
  Result := DirExists(Path) and (not IsLink(Path)) and BelongsToAdministrators(Path);
end;

function HubInstalled: Boolean;
begin
  Result := RegKeyExists(HKLM, 'SYSTEM\CurrentControlSet\Services\{#HubService}') and DirExists(HubFolder);
end;

{ Whether the Task Hub's folder stays, with its settings: that of a Task Hub installed now, or one an earlier
  installation left. Any account may make folders in ProgramData, so another one is not trusted (MakeFolder). }
function KeepsHubFolder: Boolean;
begin
  Result := HubInstalled or (IsOurFolder(HubParent) and IsOurFolder(HubFolder));
end;

function Wmi: Variant;
var
  Locator: Variant;
begin
  if VarIsEmpty(WmiService) then begin
    Locator := CreateOleObject('WbemScripting.SWbemLocator');
    WmiService := Locator.ConnectServer('.', 'root\CIMV2');
  end;
  Result := WmiService;
end;

{ Notes each running copy of FileName from the install folder, whoever runs it. }
procedure FindRunning(FileName: String);
var
  Service, Processes, Process: Variant;
  Path: String;
  I, N: Integer;
begin
  Service := Wmi;
  Processes := Service.ExecQuery('SELECT ProcessId, ExecutablePath FROM Win32_Process WHERE Name = ''' + FileName + '''');
  for I := 0 to Processes.Count - 1 do begin
    Process := Processes.ItemIndex(I);
    if not VarIsNull(Process.ExecutablePath) then begin
      Path := Process.ExecutablePath;
      if CompareText(Path, ExpandConstant('{app}\') + FileName) = 0 then begin
        N := GetArrayLength(RunningPids);
        SetArrayLength(RunningPids, N + 1);
        SetArrayLength(RunningFiles, N + 1);
        SetArrayLength(RunningAsked, N + 1);
        RunningPids[N] := Process.ProcessId;
        RunningFiles[N] := FileName;
        RunningAsked[N] := False;
      end;
    end;
  end;
end;

function IsRunning(Pid: Integer): Boolean;
var
  Service, Processes: Variant;
begin
  Service := Wmi;
  Processes := Service.ExecQuery('SELECT ProcessId FROM Win32_Process WHERE ProcessId = ' + IntToStr(Pid));
  Result := Processes.Count > 0;
end;

{ Called for each window on this desktop. tao, which the App and the Bridge
  Service are built on, exits on WM_ENDSESSION, as it does for Restart Manager. }
function AskToClose(Wnd: HWND; Param: Longint): Longint;
var
  Pid, I: Integer;
begin
  Pid := 0;
  GetWindowThreadProcessId(Wnd, Pid);
  for I := 0 to GetArrayLength(RunningPids) - 1 do
    if RunningPids[I] = Pid then begin
      PostMessage(Wnd, WM_ENDSESSION, 1, ENDSESSION_CLOSEAPP);
      RunningAsked[I] := True;
    end;
  Result := 1;
end;

function AnyAskedRunning: Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 0 to GetArrayLength(RunningPids) - 1 do
    if RunningAsked[I] then
      if IsRunning(RunningPids[I]) then
        Result := True;
end;

procedure AddFile(var Files: TArrayOfString; FileName: String);
begin
  SetArrayLength(Files, GetArrayLength(Files) + 1);
  Files[GetArrayLength(Files) - 1] := FileName;
end;

{ Stops the Task Hub's service, asks the programs with a window on this
  desktop to close, waits for them, and ends whatever still runs, such as a
  voice message being turned into text or a program of another user. }
procedure CloseRunning(Files: TArrayOfString; StopHub: Boolean);
var
  I, Waited: Integer;
begin
  if StopHub then RunHidden('net.exe', 'stop {#HubService}');
  { Should this fail, Restart Manager still closes the programs. }
  try
    for I := 0 to GetArrayLength(Files) - 1 do
      FindRunning(Files[I]);
    EnumWindows(CreateCallback(@AskToClose), 0);
    Waited := 0;
    while (Waited < CloseWait) and AnyAskedRunning do begin
      Sleep(250);
      Waited := Waited + 250;
    end;
    for I := 0 to GetArrayLength(RunningPids) - 1 do
      if IsRunning(RunningPids[I]) then begin
        Log(Format('Ended %s (%d)', [RunningFiles[I], RunningPids[I]]));
        RunHidden('taskkill.exe', '/F /PID ' + IntToStr(RunningPids[I]));
      end else
        Log(Format('Closed %s (%d)', [RunningFiles[I], RunningPids[I]]));
    Waited := 0;
    for I := 0 to GetArrayLength(RunningPids) - 1 do
      while (Waited < CloseWait) and IsRunning(RunningPids[I]) do begin
        Sleep(250);
        Waited := Waited + 250;
      end;
  except
    Log('Could not close the programs: ' + GetExceptionMessage);
  end;
end;

{ Whether FileName from the install folder runs now, for any user. }
function RunsNow(FileName: String): Boolean;
var
  Service, Processes, Process: Variant;
  I: Integer;
begin
  Result := False;
  try
    Service := Wmi;
    Processes := Service.ExecQuery('SELECT ExecutablePath FROM Win32_Process WHERE Name = ''' + FileName + '''');
    for I := 0 to Processes.Count - 1 do begin
      Process := Processes.ItemIndex(I);
      if not VarIsNull(Process.ExecutablePath) then
        if CompareText(Process.ExecutablePath, ExpandConstant('{app}\') + FileName) = 0 then
          Result := True;
    end;
  except
    Log('Could not look for running programs: ' + GetExceptionMessage);
  end;
end;

function WasRunning(FileName: String): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 0 to GetArrayLength(RunningFiles) - 1 do
    if RunningFiles[I] = FileName then
      Result := True;
end;

{ The rest, such as the ports and the proxy, is in docs/hosting-task-hub.md. }
procedure InitializeWizard;
begin
  HubPage := CreateInputQueryPage(wpSelectComponents, 'Task Hub', '',
    'A domain name that points to this computer gets HTTPS from Let''s Encrypt. Without one, the Task Hub is for a proxy on this computer.');
  HubPage.Add('Domain name:', False);
  HubPage.Add('Email for Let''s Encrypt (optional):', False);
  HubPage.Values[0] := ExpandConstant('{param:HUBDOMAIN|}');
  HubPage.Values[1] := ExpandConstant('{param:HUBEMAIL|}');
end;

{ Updating closes the Bridge Service, which stops the agents it runs, so the Ready page says so. }
function UpdateReadyMemo(Space, NewLine, MemoUserInfoInfo, MemoDirInfo, MemoTypeInfo, MemoComponentsInfo, MemoGroupInfo, MemoTasksInfo: String): String;
begin
  Result := MemoDirInfo + NewLine + NewLine + MemoTypeInfo + NewLine + MemoComponentsInfo;
  if MemoTasksInfo <> '' then
    Result := Result + NewLine + NewLine + MemoTasksInfo;
  if WizardIsComponentSelected('bridge') and RunsNow('unimatrix-bridge.exe') then
    Result := Result + NewLine + NewLine + 'The Bridge Service closes to update, which stops any agent it is running. It starts again afterwards.';
end;

{ An update keeps the settings the Task Hub already has. }
function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := (PageID = HubPage.ID) and ((not WizardIsComponentSelected('hub')) or (KeepsHubFolder and FileExists(HubSettingsFile)));
end;

{ The domain name alone, from whatever was pasted: hub.example.com from https://hub.example.com/x. }
function HubDomain: String;
var
  Slash: Integer;
begin
  Result := Trim(HubPage.Values[0]);
  StringChangeEx(Result, 'https://', '', True);
  StringChangeEx(Result, 'http://', '', True);
  Slash := Pos('/', Result);
  if Slash > 0 then
    Result := Copy(Result, 1, Slash - 1);
end;

function NextButtonClick(CurPageID: Integer): Boolean;
var
  Email: String;
begin
  Result := True;
  if CurPageID <> HubPage.ID then exit;
  Email := Trim(HubPage.Values[1]);
  if Pos(' ', HubDomain) > 0 then begin
    MsgBox('Enter a domain name without spaces, such as hub.example.com.', mbError, MB_OK);
    Result := False;
  end else if (Email <> '') and ((Pos('@', Email) < 2) or (Pos(' ', Email) > 0)) then begin
    MsgBox('Enter an email address, such as you@example.com, or leave it empty.', mbError, MB_OK);
    Result := False;
  end;
end;

{ A program cannot be replaced while it runs, so the ones being installed close first. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Files: TArrayOfString;
begin
  if WizardIsComponentSelected('app') then AddFile(Files, 'unimatrix-app.exe');
  if WizardIsComponentSelected('bridge') then begin
    AddFile(Files, 'unimatrix-bridge.exe');
    AddFile(Files, 'unimatrix-speech.exe');
    AddFile(Files, 'unimatrix-voice.exe');
  end;
  if WizardIsComponentSelected('hub') then AddFile(Files, 'unimatrix-hub.exe');
  CloseRunning(Files, WizardIsComponentSelected('hub'));
  Result := '';
end;

{ Makes Folder unless it is there and ours. Anything else in its place is moved aside, not deleted. }
function MakeFolder(Folder: String): Boolean;
var
  Aside: String;
begin
  Result := IsOurFolder(Folder);
  if Result then exit;
  if AttributesOf(Folder) <> 0 then begin
    Aside := Folder + ' ' + GetDateTimeString('yyyymmdd-hhnnss', #0, #0);
    if not RenameFile(Folder, Aside) then begin
      Log(Format('Could not move %s aside, which is a link or belongs to another account', [Folder]));
      exit;
    end;
    Log(Format('Moved %s aside to %s, since it is a link or belongs to another account', [Folder, Aside]));
  end;
  { This fails when another account was quicker. }
  Result := CreateDir(Folder);
  if not Result then Log('Could not make ' + Folder);
end;

{ Gives Path to Administrators, and lets only them, SYSTEM and the Task Hub's service account in, the last with
  ServiceRights. Where another account owned it, whatever that account allowed in there ends too. }
function Protect(Path, ServiceRights: String): Boolean;
var
  Foreign: Boolean;
  Below: String;
begin
  { What a link leads to stays as its administrator set it up, but for the rights below. }
  Foreign := (not IsLink(Path)) and (not BelongsToAdministrators(Path));
  if Foreign then begin
    RunHidden('takeown.exe', '/F "' + Path + '" /A');
    RunHidden('icacls.exe', '"' + Path + '" /reset');
  end;
  if DirExists(Path) then Below := '(OI)(CI)' else Below := '';
  Result := RunHidden('icacls.exe', '"' + Path + '" /inheritance:r /grant:r *S-1-5-18:' + Below + 'F *S-1-5-32-544:' + Below + 'F *S-1-5-19:' + Below + ServiceRights);
  if Foreign and DirExists(Path) then begin
    RunHidden('icacls.exe', '"' + Path + '\*" /setowner *S-1-5-32-544 /T /C /L /Q');
    RunHidden('icacls.exe', '"' + Path + '\*" /reset /T /C /L /Q');
  end;
  if not BelongsToAdministrators(Path) then Result := False;
  if not Result then Log('Could not protect ' + Path);
end;

{ Has the Task Hub's folder there with its rights set, before anything is written into it. Its parent comes first,
  since whoever owns that could still put another folder in its place. }
function PrepareHubFolder: Boolean;
begin
  if HubInstalled then begin
    { An update keeps the folder in any case, with the settings, the database and the certificates. }
    if not IsLink(HubParent) then Protect(HubParent, 'RX');
    Protect(HubFolder, 'M');
    Result := True;
    exit;
  end;
  Result := MakeFolder(HubParent);
  if Result then Result := Protect(HubParent, 'RX');
  if Result then Result := MakeFolder(HubFolder);
  if Result then Result := Protect(HubFolder, 'M');
end;

{ What hub.env says, read as the Task Hub reads it (hub/src/main.rs): the last line of that name counts. }
function HubSetting(Name: String): String;
var
  Lines: TArrayOfString;
  Line: String;
  I, Equals: Integer;
begin
  Result := '';
  if not LoadStringsFromFile(HubSettingsFile, Lines) then exit;
  for I := 0 to GetArrayLength(Lines) - 1 do begin
    Line := Trim(Lines[I]);
    Equals := Pos('=', Line);
    if Equals > 0 then
      if Trim(Copy(Line, 1, Equals - 1)) = Name then begin
        Result := Trim(Copy(Line, Equals + 1, Length(Line)));
        StringChangeEx(Result, '"', '', True);
      end;
  end;
end;

{ Adds the port of an address the Task Hub listens on, unless only this computer can reach it there. }
procedure AddPort(var Ports: String; Address: String);
var
  Host, Port: String;
  I, Colon: Integer;
begin
  Colon := 0;
  for I := 1 to Length(Address) do
    if Address[I] = ':' then Colon := I;
  Host := LowerCase(Copy(Address, 1, Colon - 1));
  Port := Copy(Address, Colon + 1, Length(Address));
  if (Host = '127.0.0.1') or (Host = 'localhost') or (Host = '[::1]') then exit;
  if StrToIntDef(Port, 0) <= 0 then exit;
  if Ports <> '' then Ports := Ports + ',';
  Ports := Ports + Port;
end;

{ The ports other computers may reach the Task Hub on, with the defaults of hub/src/main.rs. The certificate needs no
  other: Let's Encrypt asks on the HTTPS port. }
function HubPorts: String;
var
  Domains, Address: String;
begin
  Result := '';
  Domains := HubSetting('HUB_DOMAIN');
  StringChangeEx(Domains, ',', '', True);
  Domains := Trim(Domains);
  Address := HubSetting('HUB_ADDR');
  if (Address = '') and (Domains = '') then Address := '0.0.0.0:8787';
  AddPort(Result, Address);
  if Domains = '' then exit;
  Address := HubSetting('HUB_HTTPS_ADDR');
  if Address = '' then Address := '0.0.0.0:443';
  AddPort(Result, Address);
end;

procedure SetUpHub;
var
  Settings, Exe, Ports: String;
begin
  if not PrepareHubFolder then begin
    SuppressibleMsgBox('The Task Hub was not set up, because its folder could not be protected from other accounts on this computer. Look at ' + HubParent + ', then run this installer again.', mbError, MB_OK, IDOK);
    exit;
  end;
  if not FileExists(HubSettingsFile) then begin
    Settings := '# The Task Hub''s settings, described in docs/hosting-task-hub.md of the UniMatrix repository.' + #13#10 +
                '# After a change: net stop {#HubService} && net start {#HubService}' + #13#10 +
                '# After another address, port or domain, run the installer again, which opens the firewall for it.' + #13#10;
    if HubDomain <> '' then
      Settings := Settings + 'HUB_DOMAIN=' + HubDomain + #13#10 + 'HUB_ACME_EMAIL=' + Trim(HubPage.Values[1]) + #13#10
    else
      Settings := Settings + 'HUB_ADDR=127.0.0.1:8787' + #13#10 + 'HUB_TRUSTED_PROXIES=127.0.0.1,::1' + #13#10;
    SaveStringToFile(HubSettingsFile, Settings, False);
  end;
  { The service writes its database and certificates beside its settings, and only reads those. }
  Protect(HubSettingsFile, 'R');
  Exe := ExpandConstant('{app}\unimatrix-hub.exe');
  RunHidden('sc.exe', 'create {#HubService} binPath= "\"' + Exe + '\" service" start= auto obj= "NT AUTHORITY\LocalService" DisplayName= "UniMatrix Task Hub"');
  RunHidden('sc.exe', 'config {#HubService} binPath= "\"' + Exe + '\" service"');
  RunHidden('sc.exe', 'description {#HubService} "Passes sealed messages between UniMatrix Apps and machines."');
  RunHidden('sc.exe', 'failure {#HubService} reset= 86400 actions= restart/5000/restart/5000/restart/60000');
  RunHidden('netsh.exe', 'advfirewall firewall delete rule name="UniMatrix Task Hub"');
  Ports := HubPorts;
  if Ports <> '' then
    RunHidden('netsh.exe', 'advfirewall firewall add rule name="UniMatrix Task Hub" dir=in action=allow program="' + Exe + '" protocol=TCP localport=' + Ports + ' enable=yes');
  RunHidden('net.exe', 'start {#HubService}');
end;

{ Phones on the same network reach the Bridge Service directly, so Windows
  need not ask. Only on private and work networks. }
procedure LetPhonesIn;
var
  Exe: String;
begin
  Exe := ExpandConstant('{app}\unimatrix-bridge.exe');
  RunHidden('netsh.exe', 'advfirewall firewall delete rule name="UniMatrix Bridge Service"');
  RunHidden('netsh.exe', 'advfirewall firewall add rule name="UniMatrix Bridge Service" dir=in action=allow program="' + Exe + '" profile=private,domain enable=yes');
end;

{ As the user who ran the installer. The Task Hub's service starts in SetUpHub. }
procedure StartAgain;
var
  Code: Integer;
begin
  if WasRunning('unimatrix-bridge.exe') then begin
    Log('Starting the Bridge Service again');
    ExecAsOriginalUser(ExpandConstant('{app}\unimatrix-bridge.exe'), '', '', SW_SHOWNORMAL, ewNoWait, Code);
  end;
  if WasRunning('unimatrix-app.exe') then begin
    Log('Starting the App again');
    ExecAsOriginalUser(ExpandConstant('{app}\unimatrix-app.exe'), '', '', SW_SHOWNORMAL, ewNoWait, Code);
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then begin
    if WizardIsComponentSelected('bridge') then LetPhonesIn;
    if WizardIsComponentSelected('hub') then SetUpHub;
    StartAgain;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Files: TArrayOfString;
begin
  if CurUninstallStep = usUninstall then begin
    AddFile(Files, 'unimatrix-app.exe');
    AddFile(Files, 'unimatrix-bridge.exe');
    AddFile(Files, 'unimatrix-speech.exe');
    AddFile(Files, 'unimatrix-voice.exe');
    AddFile(Files, 'unimatrix-hub.exe');
    CloseRunning(Files, True);
  end;
end;
