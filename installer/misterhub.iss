; MisterHUB's setup, built with Inno Setup 7 (6 works too):
;
;   ISCC /DAppVersion=0.2.0 /DBin=..\target\release /DNotices=..\target\release\THIRD-PARTY-NOTICES.txt installer\misterhub.iss
;
; The release workflow (.github/workflows/release.yml) does this for each version.
;
; It installs for the current Windows account only (no admin prompt) into
; %LOCALAPPDATA%\Programs\MisterHUB. Before it copies anything it asks a running MisterHUB to
; quit (MisterHUB --quit), so an update can replace it; afterwards it starts it again.
; Uninstalling leaves the settings and profiles unless the user asks to remove them too.
;
; The non-English messages below are machine-written; corrections are welcome.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef Bin
  #define Bin "..\target\release"
#endif
#ifndef Notices
  #define Notices Bin + "\THIRD-PARTY-NOTICES.txt"
#endif
#ifndef OutDir
  #define OutDir Bin
#endif

[Setup]
AppId={{FF4B97BB-4BA8-4B7B-A5D1-D3D7891F57F9}
AppName=MisterHUB
AppVersion={#AppVersion}
AppVerName=MisterHUB {#AppVersion}
AppPublisher=MisterHUB contributors
AppPublisherURL=https://github.com/anglhuntr/MisterHUB
AppSupportURL=https://github.com/anglhuntr/MisterHUB/issues
AppUpdatesURL=https://github.com/anglhuntr/MisterHUB/releases
VersionInfoVersion={#AppVersion}
DefaultDirName={autopf}\MisterHUB
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
#if Ver >= EncodeVer(7, 0, 0)
SetupArchitecture=x64
#endif
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir={#OutDir}
OutputBaseFilename=MisterHUB-Setup-{#AppVersion}
SetupIconFile=..\crates\misterhub-daemon\assets\misterhub.ico
UninstallDisplayIcon={app}\MisterHUB.exe
UninstallDisplayName=MisterHUB
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
ShowLanguageDialog=no
; Start with Windows follows what's set now (the tray menu can change it), not the last setup.
UsePreviousTasks=no
RestartApplications=no

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
#if FileExists(CompilerPath + "Languages\German.isl")
Name: "de"; MessagesFile: "compiler:Languages\German.isl"
#endif
#if FileExists(CompilerPath + "Languages\French.isl")
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"
#endif
#if FileExists(CompilerPath + "Languages\Spanish.isl")
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"
#endif
#if FileExists(CompilerPath + "Languages\Japanese.isl")
Name: "ja"; MessagesFile: "compiler:Languages\Japanese.isl"
#endif
#if FileExists(CompilerPath + "Languages\ChineseSimplified.isl")
Name: "zh"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"
#endif

[CustomMessages]
en.StartWithWindows=Start MisterHUB when I sign in to Windows
en.StillRunning=MisterHUB is still running. Quit it from its icon in the notification area, then try again.
en.RemoveSettings=Also remove your MisterHUB settings and profiles?%n%nChoose No to keep them, in case you install MisterHUB again.


#if FileExists(CompilerPath + "Languages\German.isl")
de.StartWithWindows=MisterHUB bei der Anmeldung an Windows starten
de.StillRunning=MisterHUB läuft noch. Beenden Sie es über sein Symbol im Infobereich und versuchen Sie es dann erneut.
de.RemoveSettings=Auch Ihre MisterHUB-Einstellungen und -Profile entfernen?%n%nWählen Sie „Nein“, um sie für eine spätere Installation zu behalten.
#endif
#if FileExists(CompilerPath + "Languages\French.isl")
fr.StartWithWindows=Démarrer MisterHUB à l’ouverture de session Windows
fr.StillRunning=MisterHUB est toujours en cours d’exécution. Quittez-le depuis son icône dans la zone de notification, puis réessayez.
fr.RemoveSettings=Supprimer aussi vos réglages et profils MisterHUB ?%n%nChoisissez Non pour les garder, au cas où vous réinstalleriez MisterHUB.
#endif
#if FileExists(CompilerPath + "Languages\Spanish.isl")
es.StartWithWindows=Iniciar MisterHUB al iniciar sesión en Windows
es.StillRunning=MisterHUB sigue en ejecución. Ciérrelo desde su icono en el área de notificación y vuelva a intentarlo.
es.RemoveSettings=¿Quitar también la configuración y los perfiles de MisterHUB?%n%nElija No para conservarlos por si vuelve a instalar MisterHUB.
#endif
#if FileExists(CompilerPath + "Languages\Japanese.isl")
ja.StartWithWindows=Windows へのサインイン時に MisterHUB を起動する
ja.StillRunning=MisterHUB がまだ実行中です。通知領域のアイコンから終了してから、もう一度お試しください。
ja.RemoveSettings=MisterHUB の設定とプロファイルも削除しますか？%n%n再インストールに備えて残す場合は［いいえ］を選んでください。
#endif
#if FileExists(CompilerPath + "Languages\ChineseSimplified.isl")
zh.StartWithWindows=登录 Windows 时启动 MisterHUB
zh.StillRunning=MisterHUB 仍在运行。请从通知区域中的图标退出它，然后重试。
zh.RemoveSettings=同时删除 MisterHUB 的设置和配置文件吗？%n%n选择“否”可保留它们，以便以后重新安装 MisterHUB。
#endif

[Tasks]
Name: "startup"; Description: "{cm:StartWithWindows}"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#Bin}\MisterHUB.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Notices}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\MisterHUB"; Filename: "{app}\MisterHUB.exe"
Name: "{autodesktop}\MisterHUB"; Filename: "{app}\MisterHUB.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\MisterHUB.exe"; Description: "{cm:LaunchProgram,MisterHUB}"; Flags: nowait postinstall skipifsilent
; An update started from MisterHUB runs silently: start it again by itself, in the tray. It
; opens Settings again itself, if that was open.
Filename: "{app}\MisterHUB.exe"; Parameters: "--background"; Flags: nowait; Check: WizardSilent

[UninstallDelete]
Type: filesandordirs; Name: "{localappdata}\MisterHUB\updates"
Type: files; Name: "{localappdata}\MisterHUB\update.json"

[Code]
const
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';
  RunValue = 'MisterHUB';

{ Ask a running MisterHUB to quit, using Exe, and wait for it. True when none is running. }
function QuitMisterHub(Exe: String): Boolean;
var
  Code: Integer;
begin
  Result := True;
  if FileExists(Exe) then
    Result := Exec(Exe, '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  { The new copy asks, so this works whatever version is running. }
  ExtractTemporaryFile('MisterHUB.exe');
  if not QuitMisterHub(ExpandConstant('{tmp}\MisterHUB.exe')) then
    Result := CustomMessage('StillRunning');
end;

procedure CurPageChanged(CurPageID: Integer);
begin
  { On an update, the Start with Windows tick shows what's set now. }
  if (CurPageID = wpSelectTasks) and (WizardForm.PrevAppDir <> '') then
  begin
    if RegValueExists(HKCU, RunKey, RunValue) then
      WizardSelectTasks('startup')
    else
      WizardSelectTasks('!startup');
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  { A silent update leaves Start with Windows as it is. }
  if (CurStep = ssPostInstall) and not WizardSilent then
  begin
    if WizardIsTaskSelected('startup') then
      RegWriteStringValue(HKCU, RunKey, RunValue, '"' + ExpandConstant('{app}\MisterHUB.exe') + '" --background')
    else
      RegDeleteValue(HKCU, RunKey, RunValue);
  end;
end;

function InitializeUninstall: Boolean;
begin
  Result := QuitMisterHub(ExpandConstant('{app}\MisterHUB.exe'));
  if not Result then
    SuppressibleMsgBox(CustomMessage('StillRunning'), mbError, MB_OK, IDOK);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Cmd: String;
  Code: Integer;
begin
  if CurUninstallStep = usUninstall then
  begin
    { Only this copy's entry: one for a copy elsewhere stays. }
    if RegQueryStringValue(HKCU, RunKey, RunValue, Cmd)
      and (Pos(Lowercase(ExpandConstant('{app}\MisterHUB.exe')), Lowercase(Cmd)) > 0) then
      RegDeleteValue(HKCU, RunKey, RunValue);
    { Claude Code would go on looking for this copy. }
    Exec(ExpandConstant('{app}\MisterHUB.exe'), '--claude-disconnect', '', SW_HIDE, ewWaitUntilTerminated, Code);
  end;
  if (CurUninstallStep = usPostUninstall) and not UninstallSilent then
  begin
    if MsgBox(CustomMessage('RemoveSettings'), mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
    begin
      DelTree(ExpandConstant('{userappdata}\MisterHUB'), True, True, True);
      DelTree(ExpandConstant('{localappdata}\MisterHUB'), True, True, True);
    end;
  end;
end;
