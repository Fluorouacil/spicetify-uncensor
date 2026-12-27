#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif

[Setup]
AppId={{B3F2E8D1-4A91-4C8B-9C4D-7F6A2E8E9B12}
AppName=Spicetify Uncensor
AppVersion={#MyAppVersion}
AppPublisher=Fluorouacil
AppPublisherURL=https://github.com/Fluorouacil/spicetify-uncensor
AppSupportURL=https://github.com/Fluorouacil/spicetify-uncensor/issues
DefaultDirName={localappdata}\SpicetifyUncensor
DisableWelcomePage=no
DisableProgramGroupPage=yes
DisableDirPage=yes
PrivilegesRequired=lowest
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\spicetify-uncensor.exe
UninstallDisplayName=Spicetify Uncensor
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
WizardStyle=modern
Compression=lzma2/ultra64
SolidCompression=yes
OutputDir=..\release-out
OutputBaseFilename=SpicetifyUncensor-Setup-windows-x64

[Languages]
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
russian.AutostartTask=Запускать бэкенд автоматически при входе в Windows
english.AutostartTask=Start backend automatically with Windows
russian.InstallingStatus=Проверяем зависимости, настраиваем Spicetify и устанавливаем Spicetify Uncensor...
english.InstallingStatus=Checking dependencies, configuring Spicetify, and installing Spicetify Uncensor...
russian.UpdatingStatus=Проверяем зависимости и обновляем Spicetify Uncensor...
english.UpdatingStatus=Checking dependencies and updating Spicetify Uncensor...
russian.UninstallStatus=Удаляем расширение Spicetify Uncensor...
english.UninstallStatus=Removing Spicetify Uncensor extension...
russian.UpdateWelcomeTitle=Обновление Spicetify Uncensor
english.UpdateWelcomeTitle=Updating Spicetify Uncensor
russian.UpdateWelcomeBodyVer=Обнаружена установленная версия Spicetify Uncensor (%1).%n%nМастер обновит программу до версии %2 и переподключит расширение Spicetify.%n%nВаши настройки, списки треков, привязки и кэш аудио будут сохранены. Нажмите «Далее», чтобы продолжить.
english.UpdateWelcomeBodyVer=An existing Spicetify Uncensor installation (%1) was detected.%n%nSetup will update it to version %2 and reapply the Spicetify extension.%n%nYour settings, track lists, overrides, and audio cache will be preserved. Click Next to continue.
russian.UpdateWelcomeBody=Обнаружена уже установленная копия Spicetify Uncensor.%n%nМастер обновит бэкенд и расширение Spicetify до версии %1.%n%nВаши настройки, списки треков, привязки и кэш аудио будут сохранены. Нажмите «Далее», чтобы продолжить.
english.UpdateWelcomeBody=An existing Spicetify Uncensor installation was detected.%n%nSetup will update the backend and Spicetify extension to version %1.%n%nYour settings, track lists, overrides, and audio cache will be preserved. Click Next to continue.
russian.UpdateReadyBody=Мастер готов обновить Spicetify Uncensor.%n%nБудут обновлены исполняемый файл бэкенда и расширение Spicetify. Текущие настройки автозапуска, списки треков и кэш останутся без изменений.%n%nНажмите «Обновить», чтобы начать.
english.UpdateReadyBody=Setup is ready to update Spicetify Uncensor.%n%nThe backend binary and Spicetify extension will be replaced. Existing autostart settings, track lists, and cache will be kept.%n%nClick Update to begin.
russian.UpdateButton=Обновить
english.UpdateButton=Update
russian.UpdateFinishedTitle=Обновление завершено
english.UpdateFinishedTitle=Update Complete
russian.UpdateFinishedBody=Spicetify Uncensor успешно обновлён, а расширение применено в Spicetify.%n%nЕсли Spotify сейчас открыт, перезапустите его для загрузки обновлённого расширения.
english.UpdateFinishedBody=Spicetify Uncensor has been updated and the extension was applied to Spicetify.%n%nIf Spotify is currently running, restart it to load the updated extension.
russian.SpicetifyMissingError=Spicetify не найден на этом компьютере.%n%nПожалуйста, сначала установите Spotify и Spicetify, а затем запустите этот установщик снова.%n%nИнструкция по установке: https://spicetify.app/docs/getting-started
english.SpicetifyMissingError=Spicetify was not found on this computer.%n%nPlease install Spotify and Spicetify first, then run this installer again.%n%nGetting started: https://spicetify.app/docs/getting-started
russian.DepsMemoHeader=Зависимости:
english.DepsMemoHeader=Dependencies:
russian.DepSpicetify=Spicetify
english.DepSpicetify=Spicetify
russian.DepFfmpeg=FFmpeg
english.DepFfmpeg=FFmpeg
russian.DepVcRedist=Microsoft Visual C++ Runtime (x64)
english.DepVcRedist=Microsoft Visual C++ Runtime (x64)
russian.DepFound=найден
english.DepFound=found
russian.DepWillInstall=будет установлен автоматически
english.DepWillInstall=will be installed automatically
russian.InstallFailedMsg=Во время настройки Spicetify Uncensor произошла ошибка:%n%n%1%n%nПодробности записаны в лог:%n%2
english.InstallFailedMsg=An error occurred while configuring Spicetify Uncensor:%n%n%1%n%nSee the log file for details:%n%2
russian.InstallFailedTitle=Установка завершилась с ошибкой
english.InstallFailedTitle=Installation Failed
russian.InstallFailedBody=Файлы были скопированы, но настройка Spicetify Uncensor или установка зависимостей завершились с ошибкой.%n%nПроверьте файл install.log в папке установки и повторите запуск установщика.
english.InstallFailedBody=Files were copied, but configuring Spicetify Uncensor or installing dependencies failed.%n%nCheck install.log in the installation directory and rerun Setup.

[Tasks]
Name: "autostart"; Description: "{cm:AutostartTask}"; Check: not IsUpgradeMode

[Files]
Source: "..\dist\spicetify-uncensor.exe"; DestDir: "{app}\dist"; Flags: ignoreversion
Source: "..\dist\uncensor.js"; DestDir: "{app}\dist"; Flags: ignoreversion
Source: "..\assets\icon.ico"; DestDir: "{app}\assets"; Flags: ignoreversion
Source: "..\scripts\install.ps1"; DestDir: "{app}\scripts"; Flags: ignoreversion

[UninstallRun]
Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\scripts\install.ps1"" -Uninstall -NoDeleteDir"; StatusMsg: "{cm:UninstallStatus}"; Flags: runhidden waituntilterminated; RunOnceId: "SpicetifyUncensorClean"

[UninstallDelete]
Type: files; Name: "{app}\spicetify-uncensor.exe"
Type: files; Name: "{app}\icon.ico"
Type: files; Name: "{app}\ffmpeg.exe"
Type: files; Name: "{app}\yt-dlp.exe"
Type: files; Name: "{app}\install.log"
Type: files; Name: "{app}\custom_tracks.json"
Type: files; Name: "{app}\excluded_tracks.json"
Type: files; Name: "{app}\track_overrides.json"
Type: files; Name: "{app}\fckcensor_cache.html"
Type: files; Name: "{app}\fckcensor_cache.html.etag"
Type: files; Name: "{app}\uncensor.log"
Type: files; Name: "{app}\uncensor.log.1"
Type: files; Name: "{app}\config.json"
Type: files; Name: "{app}\proxy_settings.json"
Type: files; Name: "{app}\run-hidden.vbs"
Type: filesandordirs; Name: "{app}\cache"
Type: dirifempty; Name: "{app}"

[Code]
var
  IsUpgrade: Boolean;
  InstalledVersion: String;
  InstallScriptFailed: Boolean;

function IsUpgradeMode: Boolean;
begin
  Result := IsUpgrade;
end;

function FindInPath(const FileName: String): Boolean;
var
  PathEnv, Dir: String;
  SepPos: Integer;
begin
  Result := False;
  PathEnv := GetEnv('PATH');
  while PathEnv <> '' do
  begin
    SepPos := Pos(';', PathEnv);
    if SepPos > 0 then
    begin
      Dir := Copy(PathEnv, 1, SepPos - 1);
      Delete(PathEnv, 1, SepPos);
    end
    else
    begin
      Dir := PathEnv;
      PathEnv := '';
    end;
    Dir := Trim(Dir);
    if (Length(Dir) >= 2) and (Dir[1] = '"') and (Dir[Length(Dir)] = '"') then
      Dir := Copy(Dir, 2, Length(Dir) - 2);
    if (Dir <> '') and FileExists(AddBackslash(Dir) + FileName) then
    begin
      Result := True;
      Exit;
    end;
  end;
end;

function HasSpicetify(): Boolean;
var
  UserProfile: String;
begin
  UserProfile := GetEnv('USERPROFILE');
  Result :=
    FindInPath('spicetify.exe') or
    FindInPath('spicetify.cmd') or
    FileExists(ExpandConstant('{localappdata}\spicetify\spicetify.exe')) or
    ((UserProfile <> '') and FileExists(AddBackslash(UserProfile) + '.spicetify\spicetify.exe')) or
    ((UserProfile <> '') and FileExists(AddBackslash(UserProfile) + 'scoop\shims\spicetify.exe')) or
    FileExists('C:\ProgramData\chocolatey\bin\spicetify.exe');
end;

function HasFfmpeg(): Boolean;
var
  UserProfile: String;
begin
  UserProfile := GetEnv('USERPROFILE');
  Result :=
    FileExists(ExpandConstant('{localappdata}\SpicetifyUncensor\ffmpeg.exe')) or
    FindInPath('ffmpeg.exe') or
    FileExists(ExpandConstant('{localappdata}\Microsoft\WinGet\Links\ffmpeg.exe')) or
    ((UserProfile <> '') and FileExists(AddBackslash(UserProfile) + 'scoop\shims\ffmpeg.exe')) or
    FileExists('C:\ProgramData\chocolatey\bin\ffmpeg.exe');
end;

function HasVcRedist(): Boolean;
begin
  Result := FileExists(ExpandConstant('{sys}\vcruntime140.dll'));
end;

function InitializeSetup(): Boolean;
var
  UninstallKey: String;
  ExePath: String;
begin
  IsUpgrade := False;
  InstalledVersion := '';
  InstallScriptFailed := False;

  if not HasSpicetify() then
  begin
    MsgBox(CustomMessage('SpicetifyMissingError'), mbError, MB_OK);
    Result := False;
    Exit;
  end;

  UninstallKey := 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{B3F2E8D1-4A91-4C8B-9C4D-7F6A2E8E9B12}_is1';
  ExePath := ExpandConstant('{localappdata}\SpicetifyUncensor\spicetify-uncensor.exe');

  if RegQueryStringValue(HKCU, UninstallKey, 'DisplayVersion', InstalledVersion) then
    IsUpgrade := True
  else if RegKeyExists(HKCU, UninstallKey) or FileExists(ExePath) then
    IsUpgrade := True;

  Result := True;
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  if IsUpgrade and (PageID = wpSelectTasks) then
    Result := True
  else
    Result := False;
end;

function UpdateReadyMemo(Space, NewLine, MemoUserInfoInfo, MemoDirInfo, MemoTypeInfo, MemoComponentsInfo, MemoGroupInfo, MemoTasksInfo: String): String;
var
  S, FfStatus, VcStatus: String;
begin
  S := '';
  if MemoTasksInfo <> '' then
    S := S + MemoTasksInfo + NewLine + NewLine;

  if HasFfmpeg() then
    FfStatus := CustomMessage('DepFound')
  else
    FfStatus := CustomMessage('DepWillInstall');

  if HasVcRedist() then
    VcStatus := CustomMessage('DepFound')
  else
    VcStatus := CustomMessage('DepWillInstall');

  S := S + CustomMessage('DepsMemoHeader') + NewLine;
  S := S + Space + CustomMessage('DepSpicetify') + ': ' + CustomMessage('DepFound') + NewLine;
  S := S + Space + CustomMessage('DepFfmpeg') + ': ' + FfStatus + NewLine;
  S := S + Space + CustomMessage('DepVcRedist') + ': ' + VcStatus;

  Result := S;
end;

function ReadLastLogLine(const LogPath: String): String;
var
  Lines: TArrayOfString;
  I: Integer;
begin
  Result := '';
  if not FileExists(LogPath) then
    Exit;
  if not LoadStringsFromFile(LogPath, Lines) then
    Exit;
  for I := GetArrayLength(Lines) - 1 downto 0 do
  begin
    if Trim(Lines[I]) <> '' then
    begin
      Result := Trim(Lines[I]);
      Exit;
    end;
  end;
end;

procedure InitializeWizard();
begin
  if IsUpgrade then
  begin
    WizardForm.WelcomeLabel1.Caption := CustomMessage('UpdateWelcomeTitle');
    if InstalledVersion <> '' then
      WizardForm.WelcomeLabel2.Caption := FmtMessage(CustomMessage('UpdateWelcomeBodyVer'), [InstalledVersion, '{#MyAppVersion}'])
    else
      WizardForm.WelcomeLabel2.Caption := FmtMessage(CustomMessage('UpdateWelcomeBody'), ['{#MyAppVersion}']);
    WizardForm.FinishedHeadingLabel.Caption := CustomMessage('UpdateFinishedTitle');
    WizardForm.FinishedLabel.Caption := CustomMessage('UpdateFinishedBody');
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  PowerShellExe, ScriptPath, LogPath, ModeArg, Params, LastErr: String;
  ResultCode: Integer;
  ExecOk: Boolean;
begin
  if CurStep = ssPostInstall then
  begin
    PowerShellExe := ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe');
    ScriptPath := ExpandConstant('{app}\scripts\install.ps1');
    LogPath := ExpandConstant('{app}\install.log');

    if IsUpgrade then
    begin
      ModeArg := '-Update';
      WizardForm.StatusLabel.Caption := CustomMessage('UpdatingStatus');
    end
    else if WizardIsTaskSelected('autostart') then
    begin
      ModeArg := '-Autostart';
      WizardForm.StatusLabel.Caption := CustomMessage('InstallingStatus');
    end
    else
    begin
      ModeArg := '-NoAutostart';
      WizardForm.StatusLabel.Caption := CustomMessage('InstallingStatus');
    end;

    Params := '-NoProfile -ExecutionPolicy Bypass -File "' + ScriptPath + '" ' + ModeArg + ' -LogFile "' + LogPath + '"';
    ExecOk := Exec(PowerShellExe, Params, '', SW_HIDE, ewWaitUntilTerminated, ResultCode);

    if (not ExecOk) or (ResultCode <> 0) then
    begin
      InstallScriptFailed := True;
      LastErr := ReadLastLogLine(LogPath);
      if LastErr = '' then
        LastErr := 'Exit code: ' + IntToStr(ResultCode);
      MsgBox(FmtMessage(CustomMessage('InstallFailedMsg'), [LastErr, LogPath]), mbError, MB_OK);
    end;
  end;
end;

procedure CurPageChanged(CurPageID: Integer);
begin
  if IsUpgrade and (CurPageID = wpReady) then
  begin
    WizardForm.NextButton.Caption := CustomMessage('UpdateButton');
    WizardForm.ReadyLabel.Caption := CustomMessage('UpdateReadyBody');
  end;

  if (CurPageID = wpFinished) and InstallScriptFailed then
  begin
    WizardForm.FinishedHeadingLabel.Caption := CustomMessage('InstallFailedTitle');
    WizardForm.FinishedLabel.Caption := CustomMessage('InstallFailedBody');
  end;
end;
