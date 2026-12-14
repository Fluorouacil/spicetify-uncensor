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
russian.UninstallStatus=Удаляем расширение Spicetify Uncensor...
english.UninstallStatus=Removing Spicetify Uncensor extension...

[Tasks]
Name: "autostart"; Description: "{cm:AutostartTask}"

[Files]
Source: "..\dist\spicetify-uncensor.exe"; DestDir: "{app}\dist"; Flags: ignoreversion
Source: "..\dist\uncensor.js"; DestDir: "{app}\dist"; Flags: ignoreversion
Source: "..\assets\icon.ico"; DestDir: "{app}\assets"; Flags: ignoreversion
Source: "..\scripts\install.ps1"; DestDir: "{app}\scripts"; Flags: ignoreversion

[Run]
Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\scripts\install.ps1"" -Autostart"; StatusMsg: "{cm:InstallingStatus}"; Tasks: autostart; Flags: runhidden waituntilterminated
Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\scripts\install.ps1"" -NoAutostart"; StatusMsg: "{cm:InstallingStatus}"; Tasks: not autostart; Flags: runhidden waituntilterminated

[UninstallRun]
Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\scripts\install.ps1"" -Uninstall -NoDeleteDir"; StatusMsg: "{cm:UninstallStatus}"; Flags: runhidden waituntilterminated; RunOnceId: "SpicetifyUncensorClean"

[UninstallDelete]
Type: files; Name: "{app}\spicetify-uncensor.exe"
Type: files; Name: "{app}\icon.ico"
Type: files; Name: "{app}\ffmpeg.exe"
Type: files; Name: "{app}\yt-dlp.exe"
Type: files; Name: "{app}\custom_tracks.json"
Type: files; Name: "{app}\config.json"
Type: files; Name: "{app}\run-hidden.vbs"
Type: dirifempty; Name: "{app}"
