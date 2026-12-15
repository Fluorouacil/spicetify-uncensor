param(
    [switch]$Autostart,
    [switch]$NoAutostart,
    [switch]$DisableAutostart,
    [switch]$EnableAutostart,
    [switch]$Update,
    [switch]$Uninstall,
    [switch]$NoDeleteDir
)

$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
$BackendDir = Join-Path $RepoRoot "backend"
$ExtensionDir = Join-Path $RepoRoot "extension"
$DistDir = Join-Path $RepoRoot "dist"
$AssetsDir = Join-Path $RepoRoot "assets"
$InstallDir = Join-Path $env:LOCALAPPDATA "SpicetifyUncensor"
$MusicDir = Join-Path $env:USERPROFILE "Music\SpotifyUncensored"
$TargetExe = Join-Path $InstallDir "spicetify-uncensor.exe"
$RunKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
$ApprovedKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"

$IsAdmin = ([Security.Principal.WindowsPrincipal] [Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator
)

function Find-SpicetifyBin {
    $cmd = Get-Command spicetify -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $fallback = Join-Path $env:LOCALAPPDATA "spicetify\spicetify.exe"
    if (Test-Path $fallback) { return $fallback }
    return $null
}

function Invoke-SpicetifyBin {
    param([string]$Bin, [string[]]$ArgsList)
    if ($IsAdmin) {
        & $Bin --bypass-admin @ArgsList
    } else {
        & $Bin @ArgsList
    }
}

function Get-SpicetifyExtDir {
    param([string]$Bin)
    $userData = $null
    if ($Bin) {
        try {
            $raw = (Invoke-SpicetifyBin -Bin $Bin -ArgsList @("path", "userdata") 2>$null | Select-Object -First 1)
            if ($LASTEXITCODE -eq 0 -and $raw) {
                $candidate = $raw.Trim()
                if ($candidate -and ($candidate -notmatch ([string][char]27)) -and [System.IO.Path]::IsPathRooted($candidate)) {
                    $userData = $candidate
                }
            }
        } catch {
            $userData = $null
        }
    }
    if (-not $userData) {
        $userData = Join-Path $env:APPDATA "spicetify"
    }
    return (Join-Path $userData "Extensions")
}

function Test-UncensorAutostartEnabled {
    if (-not (Test-Path $RunKey)) { return $false }
    $prop = Get-ItemProperty -Path $RunKey -Name "SpicetifyUncensor" -ErrorAction SilentlyContinue
    return ($null -ne $prop -and -not [string]::IsNullOrWhiteSpace($prop.SpicetifyUncensor))
}

function Stop-UncensorBackend {
    $procs = Get-Process -Name "spicetify-uncensor" -ErrorAction SilentlyContinue
    if (-not $procs) { return }

    $port = 18492
    $cfgPath = Join-Path $InstallDir "config.json"
    if (Test-Path $cfgPath) {
        try {
            $cfg = Get-Content -Raw -Path $cfgPath | ConvertFrom-Json
            if ($cfg.port -and [int]$cfg.port -gt 0) {
                $port = [int]$cfg.port
            }
        } catch {
            # ignore malformed config.json
        }
    }

    try {
        Invoke-RestMethod -Uri "http://127.0.0.1:$port/shutdown" -Method Post -TimeoutSec 2 -ErrorAction SilentlyContinue | Out-Null
    } catch {
        # fallback to process termination if HTTP shutdown is unavailable
    }

    $deadline = (Get-Date).AddMilliseconds(2500)
    while ((Get-Date) -lt $deadline) {
        if (-not (Get-Process -Name "spicetify-uncensor" -ErrorAction SilentlyContinue)) {
            return
        }
        Start-Sleep -Milliseconds 150
    }

    Get-Process -Name "spicetify-uncensor" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    $killDeadline = (Get-Date).AddMilliseconds(2000)
    while ((Get-Date) -lt $killDeadline) {
        if (-not (Get-Process -Name "spicetify-uncensor" -ErrorAction SilentlyContinue)) {
            return
        }
        Start-Sleep -Milliseconds 100
    }
}

function Set-UncensorAutostart {
    param([bool]$Enable, [string]$ExePath)

    $legacyVbs = Join-Path $InstallDir "run-hidden.vbs"
    if (Test-Path $legacyVbs) {
        Remove-Item -Force $legacyVbs -ErrorAction SilentlyContinue
    }

    if ($Enable) {
        if (-not (Test-Path $RunKey)) {
            New-Item -Path $RunKey -Force | Out-Null
        }
        Set-ItemProperty -Path $RunKey -Name "SpicetifyUncensor" -Value "`"$ExePath`""
        if (Test-Path $ApprovedKey) {
            Remove-ItemProperty -Path $ApprovedKey -Name "SpicetifyUncensor" -ErrorAction SilentlyContinue
        }
    } else {
        if (Test-Path $RunKey) {
            Remove-ItemProperty -Path $RunKey -Name "SpicetifyUncensor" -ErrorAction SilentlyContinue
        }
        if (Test-Path $ApprovedKey) {
            Remove-ItemProperty -Path $ApprovedKey -Name "SpicetifyUncensor" -ErrorAction SilentlyContinue
        }
    }
}

function Set-UncensorShortcut {
    param([bool]$Create, [string]$ExePath)

    $programsDir = [Environment]::GetFolderPath("Programs")
    if (-not $programsDir) { return }
    $shortcutPath = Join-Path $programsDir "Spicetify Uncensor.lnk"

    if ($Create) {
        $wsh = New-Object -ComObject WScript.Shell
        $sc = $wsh.CreateShortcut($shortcutPath)
        $sc.TargetPath = $ExePath
        $sc.WorkingDirectory = Split-Path -Parent $ExePath
        $sc.IconLocation = "$ExePath,0"
        $sc.Description = "Spicetify Uncensor Backend"
        $sc.Save()
    } elseif (Test-Path $shortcutPath) {
        Remove-Item -Force $shortcutPath -ErrorAction SilentlyContinue
    }
}

if ($DisableAutostart) {
    Set-UncensorAutostart -Enable $false -ExePath $TargetExe
    Write-Host "Autostart disabled (SpicetifyUncensor removed from HKCU Run)."
    Write-Host "You can start the backend anytime via Start Menu ('Spicetify Uncensor') or '$TargetExe'."
    exit 0
}

if (($EnableAutostart -or $Autostart) -and $NoAutostart) {
    throw "Cannot combine -Autostart / -EnableAutostart with -NoAutostart."
}

if ($EnableAutostart -and (Test-Path $TargetExe)) {
    Set-UncensorAutostart -Enable $true -ExePath $TargetExe
    if (-not (Get-Process -Name "spicetify-uncensor" -ErrorAction SilentlyContinue)) {
        Start-Process -FilePath $TargetExe -WindowStyle Hidden
    }
    Write-Host "Autostart enabled: $TargetExe"
    exit 0
}

if ($Uninstall) {
    Stop-UncensorBackend
    Set-UncensorAutostart -Enable $false -ExePath $TargetExe
    Set-UncensorShortcut -Create $false -ExePath $TargetExe

    $spBin = Find-SpicetifyBin
    $extDir = Get-SpicetifyExtDir -Bin $spBin
    $extFile = Join-Path $extDir "uncensor.js"
    if (Test-Path $extFile) {
        Remove-Item -Force $extFile -ErrorAction SilentlyContinue
    }
    if ($spBin) {
        try {
            Invoke-SpicetifyBin -Bin $spBin -ArgsList @("config", "extensions", "uncensor.js-") | Out-Null
            Invoke-SpicetifyBin -Bin $spBin -ArgsList @("apply") | Out-Null
        } catch {
            Write-Warning "Spicetify apply returned an error during uninstall: $_"
        }
    }
    if (-not $NoDeleteDir -and (Test-Path $InstallDir)) {
        Remove-Item -Recurse -Force $InstallDir -ErrorAction SilentlyContinue
    }
    Write-Host "Spicetify Uncensor uninstalled. Downloaded music in '$MusicDir' was kept."
    exit 0
}

$IsInstalled = Test-Path $TargetExe
$IsUpdateMode = $Update -or $IsInstalled
if ($IsUpdateMode) {
    Write-Host "Existing Spicetify Uncensor installation detected at '$InstallDir'."
    Write-Host "Updating in place (settings, track lists, overrides, and cache will be preserved)..."
} else {
    Write-Host "Installing Spicetify Uncensor to '$InstallDir'..."
}

New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
New-Item -ItemType Directory -Force -Path $MusicDir | Out-Null

function Test-Tool($Name, $LocalPath) {
    if (Test-Path $LocalPath) { return $true }
    return [bool](Get-Command $Name -ErrorAction SilentlyContinue)
}

$SpicetifyBin = Find-SpicetifyBin
if (-not $SpicetifyBin) {
    $fallbackHint = Join-Path $env:LOCALAPPDATA "spicetify\spicetify.exe"
    throw "spicetify not found in PATH or $fallbackHint. Install Spicetify first: https://spicetify.app/docs/getting-started"
}

$YtDlpLocal = Join-Path $InstallDir "yt-dlp.exe"
if (-not (Test-Tool "yt-dlp" $YtDlpLocal)) {
    Write-Host "Downloading portable yt-dlp..."
    try {
        Invoke-WebRequest -Uri "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe" -OutFile $YtDlpLocal -UseBasicParsing
    } catch {
        if (Get-Command winget -ErrorAction SilentlyContinue) {
            winget install --id yt-dlp.yt-dlp -e --accept-source-agreements --accept-package-agreements
        } else {
            throw "Failed to install yt-dlp: $_"
        }
    }
}

$FfmpegLocal = Join-Path $InstallDir "ffmpeg.exe"
if (-not (Test-Tool "ffmpeg" $FfmpegLocal)) {
    Write-Host "Downloading portable ffmpeg..."
    $TempZip = Join-Path $env:TEMP "spicetify-uncensor-ffmpeg.zip"
    $TempExtract = Join-Path $env:TEMP "spicetify-uncensor-ffmpeg"
    try {
        Invoke-WebRequest -Uri "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip" -OutFile $TempZip -UseBasicParsing
        if (Test-Path $TempExtract) { Remove-Item -Recurse -Force $TempExtract }
        Expand-Archive -Path $TempZip -DestinationPath $TempExtract -Force
        $FfmpegExe = Get-ChildItem -Path $TempExtract -Filter "ffmpeg.exe" -Recurse | Select-Object -First 1
        if (-not $FfmpegExe) { throw "ffmpeg.exe not found inside archive" }
        Copy-Item $FfmpegExe.FullName $FfmpegLocal -Force
        Remove-Item -Force $TempZip -ErrorAction SilentlyContinue
        Remove-Item -Recurse -Force $TempExtract -ErrorAction SilentlyContinue
    } catch {
        if (Get-Command winget -ErrorAction SilentlyContinue) {
            winget install --id Gyan.FFmpeg -e --accept-source-agreements --accept-package-agreements
        } else {
            throw "Failed to install ffmpeg: $_"
        }
    }
}

Stop-UncensorBackend

$PrebuiltExe = Join-Path $DistDir "spicetify-uncensor.exe"

if ((Test-Path (Join-Path $BackendDir "Cargo.toml")) -and (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Write-Host "Building Rust backend (release)..."
    Push-Location $BackendDir
    try {
        cargo build --release
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
    } finally {
        Pop-Location
    }
    Copy-Item (Join-Path $BackendDir "target\release\spicetify-uncensor.exe") $TargetExe -Force
} elseif (Test-Path $PrebuiltExe) {
    Write-Host "Using prebuilt backend binary from dist/..."
    if ([System.IO.Path]::GetFullPath($PrebuiltExe) -ne [System.IO.Path]::GetFullPath($TargetExe)) {
        Copy-Item $PrebuiltExe $TargetExe -Force
    }
} else {
    throw "cargo not found (or backend source absent) and no prebuilt binary at $PrebuiltExe"
}

$IconSource = Join-Path $AssetsDir "icon.ico"
$IconTarget = Join-Path $InstallDir "icon.ico"
if ((Test-Path $IconSource) -and ([System.IO.Path]::GetFullPath($IconSource) -ne [System.IO.Path]::GetFullPath($IconTarget))) {
    Copy-Item $IconSource $IconTarget -Force
}

$ExtBuilt = Join-Path $ExtensionDir "dist\uncensor.js"
$ExtPrebuilt = Join-Path $DistDir "uncensor.js"

if ((Get-Command npm -ErrorAction SilentlyContinue) -and (Test-Path (Join-Path $ExtensionDir "package.json"))) {
    Write-Host "Building Spicetify extension..."
    Push-Location $ExtensionDir
    try {
        if (-not (Test-Path (Join-Path $ExtensionDir "node_modules"))) {
            npm install
            if ($LASTEXITCODE -ne 0) { throw "npm install failed" }
        }
        npm run build
        if ($LASTEXITCODE -ne 0) { throw "npm run build failed" }
    } finally {
        Pop-Location
    }
    $ExtSource = $ExtBuilt
} elseif (Test-Path $ExtPrebuilt) {
    $ExtSource = $ExtPrebuilt
} elseif (Test-Path $ExtBuilt) {
    $ExtSource = $ExtBuilt
} else {
    throw "npm not found and no prebuilt uncensor.js available"
}

$SpicetifyExtDir = Get-SpicetifyExtDir -Bin $SpicetifyBin
New-Item -ItemType Directory -Force -Path $SpicetifyExtDir | Out-Null
Copy-Item $ExtSource (Join-Path $SpicetifyExtDir "uncensor.js") -Force

Invoke-SpicetifyBin -Bin $SpicetifyBin -ArgsList @("config", "extensions", "uncensor.js")
if ($LASTEXITCODE -ne 0) { throw "spicetify config extensions failed" }

Invoke-SpicetifyBin -Bin $SpicetifyBin -ArgsList @("apply")
if ($LASTEXITCODE -ne 0) {
    Write-Host "Running spicetify backup apply..."
    Invoke-SpicetifyBin -Bin $SpicetifyBin -ArgsList @("backup", "apply")
    if ($LASTEXITCODE -ne 0) { throw "spicetify backup apply failed" }
}

Set-UncensorShortcut -Create $true -ExePath $TargetExe

$ExistingAutostart = Test-UncensorAutostartEnabled
$ShouldAutostart = $true
$KeepAutostartAsIs = $false

if ($NoAutostart) {
    $ShouldAutostart = $false
} elseif ($Autostart -or $EnableAutostart) {
    $ShouldAutostart = $true
} elseif ($IsUpdateMode) {
    $ShouldAutostart = $ExistingAutostart
    $KeepAutostartAsIs = $true
} elseif ((-not [Console]::IsInputRedirected) -and [Environment]::UserInteractive) {
    $answer = Read-Host "Add Spicetify Uncensor backend to Windows autostart? [Y/n]"
    if ($answer -match '^(n|no|н|нет)$') {
        $ShouldAutostart = $false
    }
}

if (-not $KeepAutostartAsIs) {
    Set-UncensorAutostart -Enable $ShouldAutostart -ExePath $TargetExe
} elseif ($ShouldAutostart) {
    if (-not (Test-Path $RunKey)) {
        New-Item -Path $RunKey -Force | Out-Null
    }
    Set-ItemProperty -Path $RunKey -Name "SpicetifyUncensor" -Value "`"$TargetExe`""
}

Start-Process -FilePath $TargetExe -WindowStyle Hidden

Write-Host ""
if ($IsUpdateMode) {
    Write-Host "Spicetify Uncensor updated!"
} else {
    Write-Host "Spicetify Uncensor installed!"
}
Write-Host "  Backend dir : $InstallDir"
Write-Host "  Extension   : $(Join-Path $SpicetifyExtDir 'uncensor.js')"
Write-Host "  Autostart   : $(if ($ShouldAutostart) { 'Enabled (toggleable in Task Manager -> Startup or via .\scripts\install.ps1 -DisableAutostart)' } else { 'Disabled (start via Start Menu or .\scripts\install.ps1 -EnableAutostart)' })"
Write-Host "  Local Files : $MusicDir"
Write-Host "Add '$MusicDir' in Spotify -> Settings -> Local Files if using /download."
