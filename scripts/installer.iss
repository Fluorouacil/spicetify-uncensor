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
russian.InstallingStatus=Применяем Spicetify и настраиваем Spicetify Uncensor...
english.InstallingStatus=Configuring Spicetify and Spicetify Uncensor...
russian.UpdatingStatus=Обновляем Spicetify Uncensor и применяем расширение...
english.UpdatingStatus=Updating Spicetify Uncensor and applying extension...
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

[Tasks]
Name: "autostart"; Description: "{cm:AutostartTask}"; Check: not IsUpgradeMode

[Files]
Source: "..\dist\spicetify-uncensor.exe"; DestDir: "{app}\dist"; Flags: ignoreversion
Source: "..\dist\uncensor.js"; DestDir: "{app}\dist"; Flags: ignoreversion
Source: "..\assets\icon.ico"; DestDir: "{app}\assets"; Flags: ignoreversion
Source: "..\scripts\install.ps1"; DestDir: "{app}\scripts"; Flags: ignoreversion

[Run]
Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\scripts\install.ps1"" -Update"; StatusMsg: "{cm:UpdatingStatus}"; Check: IsUpgradeMode; Flags: runhidden waituntilterminated
Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\scripts\install.ps1"" -Autostart"; StatusMsg: "{cm:InstallingStatus}"; Tasks: autostart; Check: not IsUpgradeMode; Flags: runhidden waituntilterminated
Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\scripts\install.ps1"" -NoAutostart"; StatusMsg: "{cm:InstallingStatus}"; Tasks: not autostart; Check: not IsUpgradeMode; Flags: runhidden waituntilterminated

[UninstallRun]
Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\scripts\install.ps1"" -Uninstall -NoDeleteDir"; StatusMsg: "{cm:UninstallStatus}"; Flags: runhidden waituntilterminated; RunOnceId: "SpicetifyUncensorClean"

[UninstallDelete]
Type: files; Name: "{app}\spicetify-uncensor.exe"
Type: files; Name: "{app}\icon.ico"
Type: files; Name: "{app}\ffmpeg.exe"
Type: files; Name: "{app}\yt-dlp.exe"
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

function IsUpgradeMode: Boolean;
begin
  Result := IsUpgrade;
end;

function InitializeSetup(): Boolean;
var
  UninstallKey: String;
  ExePath: String;
begin
  IsUpgrade := False;
  InstalledVersion := '';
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

procedure CurPageChanged(CurPageID: Integer);
begin
  if IsUpgrade and (CurPageID = wpReady) then
  begin
    WizardForm.NextButton.Caption := CustomMessage('UpdateButton');
    WizardForm.ReadyLabel.Caption := CustomMessage('UpdateReadyBody');
  end;
end;
