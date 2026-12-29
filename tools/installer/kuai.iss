; Kuai 的安装程序（Inno Setup 6.7）。tools/package.ps1 打完包后调 ISCC 编译：
;   ISCC /DAppVersion=1.8.0 /DPackageDir=<打好的 Kuai 文件夹> /DOutputDir=<dist> tools\installer\kuai.iss
; 出来的是 kuai-<版本>-windows-x64-setup.exe。
;
; 装在当前用户的目录下（%LOCALAPPDATA%\Programs\Kuai），不要管理员权限，所以 Kuai 自己能升级。
; 向导只有两三步：第一次装时选位置（默认就行）、要不要桌面图标，装完勾「启动 Kuai」。
; 语言跟系统：中文系统是简体中文，别的是英文。
;
; Kuai 升级时在后台跑新的安装程序（crates/fr-app/src/update.rs 的 run_setup）：
;   kuai-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /relaunch=1 /DIR=<文件夹> /LOG=<文件> /waitpid=<进程号>
; /waitpid：先等老的 Kuai 退出（最多 30 秒）；/relaunch=1：装好后打开新的 Kuai。
; 装之前把旧版本挪进 .kuai-setup-old，没装成就挪回来（见 [Code] 的 MoveOldAside）。
;
; 卸载：先确认 Kuai 没在运行；开机自启指向这里的话删掉（kuai.exe --uninstall）；
; 凭据管理器里存着服务器密码的话问一句删不删；有本机 kuaid 的目录（~/.kuai）的话问一句要不要
; 停掉它、删掉这个目录（默认不删：这台电脑的 kuaid 也给连到这台电脑的别的电脑用）；
; 设置文件（%APPDATA%\kuai）留着。

#ifndef AppVersion
  #error 要用 /DAppVersion=<版本号> 编译
#endif
#ifndef FileVersion
  #define FileVersion AppVersion
#endif
#ifndef PackageDir
  #error 要用 /DPackageDir=<打好的 Kuai 文件夹> 编译
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif

[Setup]
; 不能改：Windows 靠它认出装过的 Kuai，升级时装回原来的位置
AppId={{C735581E-2007-4092-88E3-D90D0CDCC820}
AppName=Kuai
AppVersion={#AppVersion}
AppVerName=Kuai {#AppVersion}
AppPublisher=finmoor
AppPublisherURL=https://github.com/finmoor/kuai
AppSupportURL=https://github.com/finmoor/kuai/issues
AppUpdatesURL=https://github.com/finmoor/kuai/releases
VersionInfoVersion={#FileVersion}
; 不要管理员权限时 {autopf} 就是 %LOCALAPPDATA%\Programs
DefaultDirName={autopf}\Kuai
PrivilegesRequired=lowest
; 不要 Windows 的 Redirection Guard（Inno Setup 6.5 起默认给安装程序开）：它让进程不跟随普通用户建的
; 目录联接和符号链接，而且会传给子进程、开了关不掉。下面 [Run] 拉起的 Kuai 带着它，再传给 kuaid、
; 终端和终端里的所有程序：nvm 的 node、scoop、pnpm 的 node_modules、rustup 的 cargo 都进不去
; （untrusted mount point）。这个安装程序不要管理员权限，这项防护对它没有用处。
; Kuai 自己启动时也查一遍（crates/fr-ui/src/redirect_guard.rs）：旧版本更新上来的那一次还带着
RedirectionGuard=no
DisableProgramGroupPage=yes
DisableDirPage=auto
DisableReadyPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
WizardStyle=modern dynamic
; 最后一页左边的竖条图，按屏幕缩放挑一张（make-wizard-image.py 画的）
WizardImageFile=wizard-125.png,wizard-150.png,wizard-200.png,wizard-250.png,wizard-300.png
WizardSmallImageFile=..\..\crates\fr-app\assets\icon.png
SetupIconFile=..\..\crates\fr-app\assets\icon.ico
UninstallDisplayIcon={app}\kuai.exe
UninstallDisplayName=Kuai
ShowLanguageDialog=no
LanguageDetectionMethod=uilanguage
; Kuai 开着时先关掉它；装完由下面的 [Run] 打开，不用安装程序自己重开
CloseApplications=force
RestartApplications=no
; 装完请资源管理器重新读图标（它按路径记着，换了程序文件也不重读）
ChangesAssociations=yes
OutputDir={#OutputDir}
OutputBaseFilename=kuai-{#AppVersion}-windows-x64-setup
Compression=lzma2/max
SolidCompression=yes

[Languages]
; 第一个是认不出系统语言时用的
Name: "en"; MessagesFile: "compiler:Default.isl"
; 取自 Inno Setup 仓库 is-6_7_3 标签下的 Files/Languages/Unofficial/ChineseSimplified.isl
Name: "zh"; MessagesFile: "ChineseSimplified.isl"
Name: "zhTW"; MessagesFile: "ChineseTraditional.isl"
Name: "ja"; MessagesFile: "compiler:Languages\Japanese.isl"
Name: "ko"; MessagesFile: "compiler:Languages\Korean.isl"
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"
Name: "de"; MessagesFile: "compiler:Languages\German.isl"

[CustomMessages]
en.ForgetPasswords=Also delete the host passwords and key passphrases saved in Windows Credential Manager?
zh.ForgetPasswords=是否同时删除凭据管理器中保存的主机密码和私钥口令？
zhTW.ForgetPasswords=是否也要刪除儲存在 Windows 認證管理員中的主機密碼和私密金鑰密碼？
ja.ForgetPasswords=Windows 資格情報マネージャーに保存されているホストのパスワードとキーのパスフレーズも削除しますか？
ko.ForgetPasswords=Windows 자격 증명 관리자에 저장된 호스트 암호와 키 암호도 삭제하시겠습니까?
es.ForgetPasswords=¿Quieres eliminar también las contraseñas de los hosts y las frases de contraseña de las claves guardadas en el Administrador de credenciales de Windows?
fr.ForgetPasswords=Supprimer aussi les mots de passe des hôtes et les phrases secrètes des clés enregistrés dans le Gestionnaire d’identification Windows ?
de.ForgetPasswords=Auch die in der Windows-Anmeldeinformationsverwaltung gespeicherten Hostkennwörter und Schlüsselpassphrasen löschen?
en.CloseKuai=Kuai is running. Quit it, then click Retry.
zh.CloseKuai=Kuai 正在运行。请退出后点击「重试」。
zhTW.CloseKuai=Kuai 正在執行。請先結束 Kuai，再按一下「重試」。
ja.CloseKuai=Kuai が実行中です。Kuai を終了してから［再試行］をクリックしてください。
ko.CloseKuai=Kuai가 실행 중입니다. Kuai를 종료한 후 다시 시도를 클릭하세요.
es.CloseKuai=Kuai está en ejecución. Cierra Kuai y haz clic en Reintentar.
fr.CloseKuai=Kuai est en cours d’exécution. Quittez Kuai, puis cliquez sur Réessayer.
de.CloseKuai=Kuai wird ausgeführt. Beenden Sie Kuai und klicken Sie auf „Wiederholen“.
en.RemoveKuaid=Also stop kuaid and delete %1? All terminals on this computer will close, including those opened from other computers. The tasks and sessions folders inside are kept.
zh.RemoveKuaid=是否同时停止 kuaid 并删除 %1？本机的终端将全部关闭，包括从其他电脑打开的。其中的 tasks、sessions 目录会保留。
zhTW.RemoveKuaid=是否也要停止 kuaid 並刪除 %1？這台電腦的所有終端機都將關閉，包括從其他電腦開啟的終端機。系統會保留其中的 tasks 和 sessions 資料夾。
ja.RemoveKuaid=kuaid を停止して %1 も削除しますか？ 他のコンピューターから開いたものも含め、このコンピューター上のすべてのターミナルが閉じます。中の tasks フォルダーと sessions フォルダーは残ります。
ko.RemoveKuaid=kuaid를 중지하고 %1도 삭제하시겠습니까? 다른 컴퓨터에서 연 터미널을 포함하여 이 컴퓨터의 모든 터미널이 닫힙니다. 내부의 tasks 폴더와 sessions 폴더는 유지됩니다.
es.RemoveKuaid=¿Quieres detener también kuaid y eliminar %1? Se cerrarán todas las terminales de este equipo, incluidas las abiertas desde otros equipos. Se conservarán las carpetas tasks y sessions.
fr.RemoveKuaid=Arrêter aussi kuaid et supprimer %1 ? Tous les terminaux de cet ordinateur se fermeront, y compris ceux ouverts depuis d’autres ordinateurs. Les sous-dossiers tasks et sessions seront conservés.
de.RemoveKuaid=Auch kuaid beenden und %1 löschen? Alle Terminals auf diesem Computer werden geschlossen, auch die von anderen Computern aus geöffneten. Die Unterordner tasks und sessions bleiben erhalten.

[Messages]
; 不显示「准备安装」页，任务页上的按钮是「安装」（见 CurPageChanged），说明跟着改
en.SelectTasksLabel2=Select additional tasks, then click Install.
zh.SelectTasksLabel2=选择附加任务，然后点击「安装」。
zhTW.SelectTasksLabel2=請選擇其他工作，然後按一下「安裝」。
ja.SelectTasksLabel2=追加タスクを選択し、［インストール］をクリックしてください。
ko.SelectTasksLabel2=추가 작업을 선택한 후 설치를 클릭하세요.
es.SelectTasksLabel2=Selecciona las tareas adicionales y haz clic en Instalar.
fr.SelectTasksLabel2=Sélectionnez les tâches supplémentaires, puis cliquez sur Installer.
de.SelectTasksLabel2=Wählen Sie zusätzliche Aufgaben aus und klicken Sie auf „Installieren“.
; 卸载完了说一句主机那一头：主机上的 kuaid 和终端照常运行（这是卖点），不说的话不知道还要去主机上删
en.UninstalledAll=%1 was removed.%n%nkuaid and its terminals keep running on remote hosts. To remove them, on each host run ~/.kuai/bin/kuai autostart disable and ~/.kuai/bin/kuai daemon stop, then delete ~/.kuai. Scheduled tasks keep running until then.
zh.UninstalledAll=已移除 %1。%n%n远程主机上的 kuaid 和终端仍在运行；如需清理，请在各主机上依次运行 ~/.kuai/bin/kuai autostart disable、~/.kuai/bin/kuai daemon stop，再删除 ~/.kuai 目录；在此之前定时任务仍会运行。
zhTW.UninstalledAll=已移除 %1。%n%n遠端主機的 kuaid 和終端機仍在執行。若要移除，請在每台主機上依序執行 ~/.kuai/bin/kuai autostart disable 和 ~/.kuai/bin/kuai daemon stop，再刪除 ~/.kuai。排程工作在此之前仍會執行。
ja.UninstalledAll=%1 を削除しました。%n%nリモートホストの kuaid とターミナルは引き続き動作します。削除するには、各ホストで ~/.kuai/bin/kuai autostart disable と ~/.kuai/bin/kuai daemon stop を順に実行し、~/.kuai を削除してください。それまではスケジュールされたタスクも実行されます。
ko.UninstalledAll=%1을(를) 제거했습니다.%n%n원격 호스트에서 kuaid와 터미널은 계속 실행됩니다. 제거하려면 각 호스트에서 ~/.kuai/bin/kuai autostart disable 및 ~/.kuai/bin/kuai daemon stop 명령을 순서대로 실행한 후 ~/.kuai 폴더를 삭제하세요. 그때까지 예약된 작업도 계속 실행됩니다.
es.UninstalledAll=Se ha eliminado %1.%n%nEn los hosts remotos, kuaid y sus terminales siguen activos. Para eliminarlos, ejecuta ~/.kuai/bin/kuai autostart disable y ~/.kuai/bin/kuai daemon stop en cada host. Después, elimina ~/.kuai. Hasta entonces, las tareas programadas seguirán ejecutándose.
fr.UninstalledAll=%1 a été supprimé.%n%nSur les hôtes distants, kuaid et les terminaux restent actifs. Pour les supprimer, exécutez ~/.kuai/bin/kuai autostart disable puis ~/.kuai/bin/kuai daemon stop sur chaque hôte et supprimez ~/.kuai. Les tâches planifiées continueront de s’exécuter jusque-là.
de.UninstalledAll=%1 wurde entfernt.%n%nAuf den Remotehosts laufen kuaid und die Terminals weiter. Zum Entfernen führen Sie auf jedem Host zuerst ~/.kuai/bin/kuai autostart disable und dann ~/.kuai/bin/kuai daemon stop aus. Löschen Sie anschließend ~/.kuai. Bis dahin werden geplante Aufgaben weiterhin ausgeführt.

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[InstallDelete]
; 1.23.0 及以前是 MIT 或 Apache-2.0 双许可，之后改成 GPL-3.0（LICENSE）：升级时删掉旧的许可证
Type: files; Name: "{app}\LICENSE-MIT"
Type: files; Name: "{app}\LICENSE-APACHE"

[Files]
Source: "{#PackageDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\Kuai"; Filename: "{app}\kuai.exe"
Name: "{autodesktop}\Kuai"; Filename: "{app}\kuai.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\kuai.exe"; Description: "{cm:LaunchProgram,Kuai}"; Flags: nowait postinstall skipifsilent
; Kuai 自己升级时（静默安装）装好后打开新的
Filename: "{app}\kuai.exe"; Parameters: "{code:RelaunchParams}"; Flags: nowait; Check: RelaunchAfterUpdate

[UninstallDelete]
; 升级时挪开的旧版本（装好后没删掉的）
Type: filesandordirs; Name: "{app}\.kuai-setup-old"
; 升级时下载、暂存的东西
Type: filesandordirs; Name: "{localappdata}\kuai\update"
Type: dirifempty; Name: "{localappdata}\kuai"

[Code]
const
  SYNCHRONIZE = $00100000;

function OpenProcess(DesiredAccess: DWORD; InheritHandle: BOOL; ProcessId: DWORD): THandle;
  external 'OpenProcess@kernel32.dll stdcall';
function WaitForSingleObject(Handle: THandle; Milliseconds: DWORD): DWORD;
  external 'WaitForSingleObject@kernel32.dll stdcall';
function CloseHandle(Handle: THandle): BOOL;
  external 'CloseHandle@kernel32.dll stdcall';

{ /waitpid=<进程号>：先等老的 Kuai 退出，免得它还占着 kuai.exe }
function InitializeSetup(): Boolean;
var
  Pid: Integer;
  Process: THandle;
begin
  Result := True;
  Pid := StrToIntDef(ExpandConstant('{param:waitpid|0}'), 0);
  if Pid > 0 then
  begin
    Process := OpenProcess(SYNCHRONIZE, False, Pid);
    if Process <> 0 then
    begin
      WaitForSingleObject(Process, 30000);
      CloseHandle(Process);
    end;
  end;
end;

{ 不显示「准备安装」页，所以任务页上的按钮点了就开始装：写成「安装」 }
procedure CurPageChanged(CurPageID: Integer);
begin
  if CurPageID = wpSelectTasks then
    WizardForm.NextButton.Caption := SetupMessage(msgButtonInstall);
end;

function RelaunchAfterUpdate(): Boolean;
begin
  Result := ExpandConstant('{param:relaunch|0}') = '1';
end;

{ 拉起新的 Kuai 时带上的参数：Kuai 启动时换上新版本的，带着开机自启的最小化（/minimized=1）和
  要打开的目录（/open="…"） }
function RelaunchParams(Param: String): String;
var
  Open: String;
begin
  Result := '';
  if ExpandConstant('{param:minimized|0}') = '1' then
    Result := '--minimized';
  Open := ExpandConstant('{param:open|}');
  if Open <> '' then
    Result := Result + ' "' + Open + '"';
end;

{ ---------- 升级时保住旧版本 ----------
  Inno 换文件是先删旧的、再把写好的临时文件改名过去。改名没成就放弃、回滚，可旧的已经删了，
  Kuai 就没了：杀毒软件扣着刚写出的 exe 扫描时就会这样，安装程序看不见这种占用。
  所以开始装之前把旧版本整个挪进 OldDir，没有旧文件要删；装成了删掉 OldDir；没装成挪回去，
  是 Kuai 自己升级的再把旧版本打开（它会说这次没装上）。 }
const
  OldDir = '.kuai-setup-old';

var
  MovedOld: Boolean;
  Installed: Boolean;

{ Dir 下的文件和文件夹；Skip 时不列卸载程序和 OldDir }
function ListDir(const Dir: String; const Skip: Boolean): TStringList;
var
  Rec: TFindRec;
  Name: String;
begin
  Result := TStringList.Create;
  if FindFirst(Dir + '\*', Rec) then
    try
      repeat
        Name := Rec.Name;
        if (Name <> '.') and (Name <> '..') and
           not (Skip and ((CompareText(Name, OldDir) = 0) or (Pos('unins', Lowercase(Name)) = 1))) then
          Result.Add(Name);
      until not FindNext(Rec);
    finally
      FindClose(Rec);
    end;
end;

{ 把 FromDir 下的都挪到 ToDir（同一个盘，只改名）；Replace 时 ToDir 里同名的先删。都挪过去了返回 True }
function MoveAll(const FromDir, ToDir: String; const Skip, Replace: Boolean): Boolean;
var
  Names: TStringList;
  I: Integer;
  Dest: String;
begin
  Result := True;
  Names := ListDir(FromDir, Skip);
  try
    for I := 0 to Names.Count - 1 do
    begin
      Dest := ToDir + '\' + Names[I];
      if Replace then
      begin
        if DirExists(Dest) then
          DelTree(Dest, True, True, True)
        else if FileExists(Dest) then
          DeleteFile(Dest);
      end;
      if not RenameFile(FromDir + '\' + Names[I], Dest) then
      begin
        Log('Cannot move ' + FromDir + '\' + Names[I] + ' to ' + Dest);
        Result := False;
      end;
    end;
  finally
    Names.Free;
  end;
end;

procedure MoveOldAside();
var
  App, Old: String;
begin
  App := ExpandConstant('{app}');
  Old := App + '\' + OldDir;
  if not FileExists(App + '\kuai.exe') then
    Exit;
  { 上次装好后没删掉的 }
  if DirExists(Old) then
    DelTree(Old, True, True, True);
  if DirExists(Old) or not CreateDir(Old) then
  begin
    Log('Cannot create ' + Old + ', replacing the files in place');
    Exit;
  end;
  MovedOld := True;
  if MoveAll(App, Old, True, False) then
    Log('Moved the old version to ' + Old)
  else
  begin
    { 有挪不动的（被占着）：都挪回去，照 Inno 原来的办法换。那样换不了的是删不掉，旧的还在 }
    MoveAll(Old, App, False, True);
    RemoveDir(Old);
    MovedOld := False;
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssInstall then
    MoveOldAside()
  else if CurStep = ssPostInstall then
  begin
    Installed := True;
    if MovedOld then
      DelTree(ExpandConstant('{app}\') + OldDir, True, True, True);
  end;
end;

procedure DeinitializeSetup();
var
  App: String;
  Code: Integer;
begin
  if not MovedOld or Installed then
    Exit;
  { 没装成：回滚删了这次装上的，剩下的也删掉，挪回旧版本 }
  App := ExpandConstant('{app}');
  if MoveAll(App + '\' + OldDir, App, False, True) then
    RemoveDir(App + '\' + OldDir);
  Log('Restored the old version');
  if RelaunchAfterUpdate() and FileExists(App + '\kuai.exe') then
    Exec(App + '\kuai.exe', RelaunchParams(''), '', SW_SHOWNORMAL, ewNoWait, Code);
end;

{ 这个文件夹里的 kuai.exe 还在运行吗（问 WMI；问不成当作没在运行） }
function KuaiRunning(): Boolean;
var
  Locator, Service, Found: Variant;
  Path: String;
begin
  Result := False;
  Path := ExpandConstant('{app}\kuai.exe');
  StringChangeEx(Path, '\', '\\', True);
  StringChangeEx(Path, '''', '\''', True);
  try
    Locator := CreateOleObject('WbemScripting.SWbemLocator');
    Service := Locator.ConnectServer('.', 'root\CIMV2');
    Found := Service.ExecQuery('SELECT ProcessId FROM Win32_Process WHERE ExecutablePath = ''' + Path + '''');
    Result := Found.Count > 0;
  except
    Result := False;
  end;
end;

function InitializeUninstall(): Boolean;
begin
  Result := True;
  while KuaiRunning() do
    if SuppressibleMsgBox(CustomMessage('CloseKuai'), mbError, MB_RETRYCANCEL, IDCANCEL) = IDCANCEL then
    begin
      Result := False;
      Exit;
    end;
end;

{ 删文件之前：让 kuai.exe 自己清开机自启；存着密码的话问一句 }
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Exe, Params: String;
  Code: Integer;
begin
  if CurUninstallStep <> usUninstall then
    Exit;
  Exe := ExpandConstant('{app}\kuai.exe');
  if not FileExists(Exe) then
    Exit;
  Params := '--uninstall';
  if Exec(Exe, '--has-saved-passwords', '', SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0) then
    if SuppressibleMsgBox(CustomMessage('ForgetPasswords'), mbConfirmation, MB_YESNO, IDNO) = IDYES then
      Params := Params + ' --forget-passwords';
  { 默认按钮是「否」，静默卸载也当「否」 }
  if Exec(Exe, '--has-local-kuaid', '', SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0) then
    if SuppressibleMsgBox(FmtMessage(CustomMessage('RemoveKuaid'), [ExpandConstant('{%USERPROFILE}') + '\.kuai']),
        mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES then
      Params := Params + ' --remove-local-kuaid';
  Exec(Exe, Params, '', SW_HIDE, ewWaitUntilTerminated, Code);
end;
