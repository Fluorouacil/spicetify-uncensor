param(
    [switch]$Autostart,
    [switch]$NoAutostart,
    [switch]$DisableAutostart,
    [switch]$EnableAutostart,
    [switch]$Update,
    [switch]$Uninstall,
    [switch]$NoDeleteDir,
    [string]$LogFile
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
} catch {
    # ignore on older/newer frameworks where enum differs
}

$RepoRoot = Split-Path -Parent $PSScriptRoot
$BackendDir = Join-Path $RepoRoot "backend"
$ExtensionDir = Join-Path $RepoRoot "extension"
$DistDir = Join-Path $RepoRoot "dist"
$AssetsDir = Join-Path $RepoRoot "assets"
$InstallDir = Join-Path $env:LOCALAPPDATA "SpicetifyUncensor"
$MusicDir = Join-Path $env:USERPROFILE "Music\SpotifyUncensored"
$TargetExe = Join-Path $InstallDir "spicetify-uncensor.exe"
$FfmpegLocal = Join-Path $InstallDir "ffmpeg.exe"
$LegacyYtDlp = Join-Path $InstallDir "yt-dlp.exe"
$RunKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
$ApprovedKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"

$IsAdmin = ([Security.Principal.WindowsPrincipal] [Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator
)

function Write-Log {
    param([string]$Message, [switch]$IsWarning)
    $ts = (Get-Date).ToString("yyyy-MM-dd HH:mm:ss")
    $line = "[$ts] $Message"
    if ($IsWarning) {
        Write-Warning $Message
    } else {
        Write-Host $Message
    }
    if ($LogFile) {
        try {
            $logDir = Split-Path -Parent $LogFile
            if ($logDir -and -not (Test-Path $logDir)) {
                New-Item -ItemType Directory -Force -Path $logDir | Out-Null
            }
            Add-Content -Path $LogFile -Value $line -Encoding UTF8 -ErrorAction SilentlyContinue
        } catch {
            # ignore log write failures
        }
    }
}

function Refresh-ProcessPath {
    $parts = New-Object System.Collections.Generic.List[string]
    $seen = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)

    $addDir = {
        param([string]$Dir)
        if ([string]::IsNullOrWhiteSpace($Dir)) { return }
        $trimmed = $Dir.Trim().Trim('"')
        if (-not $trimmed) { return }
        if ($seen.Add($trimmed)) {
            $parts.Add($trimmed)
        }
    }

    foreach ($scope in @("Machine", "User")) {
        $raw = [Environment]::GetEnvironmentVariable("Path", $scope)
        if ($raw) {
            foreach ($entry in ($raw -split ';')) {
                & $addDir $entry
            }
        }
    }

    if ($env:PATH) {
        foreach ($entry in ($env:PATH -split ';')) {
            & $addDir $entry
        }
    }

    $extraDirs = @(
        (Join-Path $env:LOCALAPPDATA "spicetify"),
        (Join-Path $env:USERPROFILE ".spicetify"),
        (Join-Path $env:LOCALAPPDATA "Microsoft\WinGet\Links"),
        (Join-Path $env:USERPROFILE ".cargo\bin"),
        "C:\Program Files\nodejs",
        (Join-Path $env:USERPROFILE "scoop\shims"),
        "C:\ProgramData\chocolatey\bin"
    )
    foreach ($dir in $extraDirs) {
        if ($dir -and (Test-Path $dir)) {
            & $addDir $dir
        }
    }

    $env:PATH = ($parts -join ';')
}

function Find-SpicetifyBin {
    Refresh-ProcessPath
    $cmd = Get-Command spicetify -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }

    $candidates = @(
        (Join-Path $env:LOCALAPPDATA "spicetify\spicetify.exe"),
        (Join-Path $env:USERPROFILE ".spicetify\spicetify.exe"),
        (Join-Path $env:USERPROFILE "scoop\shims\spicetify.exe"),
        "C:\ProgramData\chocolatey\bin\spicetify.exe"
    )
    foreach ($c in $candidates) {
        if ($c -and (Test-Path $c)) { return $c }
    }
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

function Test-FfmpegWorking {
    param([string]$Path)
    if ([string]::IsNullOrWhiteSpace($Path) -or -not (Test-Path $Path -PathType Leaf)) {
        return $false
    }
    try {
        $info = Get-Item -LiteralPath $Path -ErrorAction Stop
        if ($info.Length -le 0) { return $false }
        $prevEap = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        try {
            & $Path -version 1>$null 2>$null
            $code = $LASTEXITCODE
        } finally {
            $ErrorActionPreference = $prevEap
        }
        return ($code -eq 0)
    } catch {
        return $false
    }
}

function Find-WorkingFfmpeg {
    if (Test-Path $FfmpegLocal -PathType Leaf) {
        if (Test-FfmpegWorking -Path $FfmpegLocal) {
            return $FfmpegLocal
        }
        Write-Log "Removing broken portable ffmpeg at '$FfmpegLocal'..." -IsWarning
        Remove-Item -Force $FfmpegLocal -ErrorAction SilentlyContinue
    }

    $cmd = Get-Command ffmpeg -ErrorAction SilentlyContinue
    if ($cmd -and (Test-FfmpegWorking -Path $cmd.Source)) {
        return $cmd.Source
    }

    $candidates = @(
        (Join-Path $env:LOCALAPPDATA "Microsoft\WinGet\Links\ffmpeg.exe"),
        (Join-Path $env:USERPROFILE "scoop\shims\ffmpeg.exe"),
        "C:\ProgramData\chocolatey\bin\ffmpeg.exe"
    )
    foreach ($c in $candidates) {
        if ($c -and (Test-FfmpegWorking -Path $c)) {
            return $c
        }
    }

    $wingetPkgRoot = Join-Path $env:LOCALAPPDATA "Microsoft\WinGet\Packages"
    if (Test-Path $wingetPkgRoot) {
        $pkgDirs = Get-ChildItem -Path $wingetPkgRoot -Directory -Filter "Gyan.FFmpeg*" -ErrorAction SilentlyContinue
        foreach ($d in $pkgDirs) {
            $found = Get-ChildItem -Path $d.FullName -Filter "ffmpeg.exe" -File -Recurse -ErrorAction SilentlyContinue | Select-Object -First 1
            if ($found -and (Test-FfmpegWorking -Path $found.FullName)) {
                return $found.FullName
            }
        }
    }

    return $null
}

function Invoke-DownloadFile {
    param([string]$Url, [string]$Dest)
    if (Test-Path $Dest) {
        Remove-Item -Force $Dest -ErrorAction SilentlyContinue
    }

    $curlExe = Join-Path $env:SystemRoot "System32\curl.exe"
    if (Test-Path $curlExe -PathType Leaf) {
        Write-Log "Downloading $Url (curl)..."
        $prevEap = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        try {
            & $curlExe -fL --retry 2 --retry-delay 2 --connect-timeout 15 --max-time 300 -sS -o $Dest $Url
            $code = $LASTEXITCODE
        } finally {
            $ErrorActionPreference = $prevEap
        }
        if ($code -eq 0 -and (Test-Path $Dest -PathType Leaf) -and ((Get-Item -LiteralPath $Dest).Length -gt 0)) {
            return
        }
        Write-Log "curl failed (exit $code), falling back to Invoke-WebRequest..." -IsWarning
        Remove-Item -Force $Dest -ErrorAction SilentlyContinue
    }

    Write-Log "Downloading $Url (Invoke-WebRequest)..."
    Invoke-WebRequest -Uri $Url -OutFile $Dest -UseBasicParsing -TimeoutSec 300
    if (-not (Test-Path $Dest -PathType Leaf) -or ((Get-Item -LiteralPath $Dest).Length -le 0)) {
        throw "Downloaded file is missing or empty: $Dest"
    }
}

function Ensure-Ffmpeg {
    $existing = Find-WorkingFfmpeg
    if ($existing) {
        Write-Log "Dependency OK: ffmpeg ($existing)"
        return
    }

    Write-Log "ffmpeg not found. Installing portable ffmpeg to '$FfmpegLocal'..."
    $ffmpegUrls = @(
        "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip",
        "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip"
    )

    $tmpZip = Join-Path $env:TEMP ("spicetify-uncensor-ffmpeg-" + [guid]::NewGuid().ToString("N") + ".zip")
    $tmpBin = "$FfmpegLocal.tmp"
    $tmpExtract = Join-Path $env:TEMP ("spicetify-uncensor-ffmpeg-" + [guid]::NewGuid().ToString("N"))

    foreach ($url in $ffmpegUrls) {
        try {
            Invoke-DownloadFile -Url $url -Dest $tmpZip
            if (Test-Path $tmpBin) { Remove-Item -Force $tmpBin -ErrorAction SilentlyContinue }

            $extracted = $false
            try {
                Add-Type -AssemblyName System.IO.Compression.FileSystem
                $zip = [System.IO.Compression.ZipFile]::OpenRead($tmpZip)
                try {
                    $entry = $zip.Entries | Where-Object { $_.FullName -match '(?i)(^|/)ffmpeg\.exe$' } | Select-Object -First 1
                    if (-not $entry) {
                        throw "ffmpeg.exe entry not found inside archive"
                    }
                    [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $tmpBin, $true)
                    $extracted = $true
                } finally {
                    $zip.Dispose()
                }
            } catch {
                Write-Log "Direct zip extraction failed ($($_.Exception.Message)); falling back to Expand-Archive..." -IsWarning
                if (Test-Path $tmpExtract) { Remove-Item -Recurse -Force $tmpExtract -ErrorAction SilentlyContinue }
                Expand-Archive -Path $tmpZip -DestinationPath $tmpExtract -Force
                $ffEntry = Get-ChildItem -Path $tmpExtract -Filter "ffmpeg.exe" -File -Recurse | Select-Object -First 1
                if (-not $ffEntry) {
                    throw "ffmpeg.exe not found inside extracted archive"
                }
                Copy-Item -Path $ffEntry.FullName -Destination $tmpBin -Force
                $extracted = $true
            }

            if (-not $extracted -or -not (Test-FfmpegWorking -Path $tmpBin)) {
                throw "Extracted ffmpeg.exe failed verification (-version)"
            }

            Move-Item -Path $tmpBin -Destination $FfmpegLocal -Force
            Write-Log "Portable ffmpeg installed successfully: $FfmpegLocal"
            return
        } catch {
            Write-Log "Failed to install ffmpeg from ${url}: $($_.Exception.Message)" -IsWarning
        } finally {
            Remove-Item -Force $tmpZip -ErrorAction SilentlyContinue
            Remove-Item -Force $tmpBin -ErrorAction SilentlyContinue
            if (Test-Path $tmpExtract) {
                Remove-Item -Recurse -Force $tmpExtract -ErrorAction SilentlyContinue
            }
        }
    }

    Write-Log "Trying package manager fallbacks for ffmpeg..."
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        if (Get-Command winget -ErrorAction SilentlyContinue) {
            Write-Log "Attempting: winget install Gyan.FFmpeg.Essentials"
            & winget install --id Gyan.FFmpeg.Essentials -e --silent --accept-source-agreements --accept-package-agreements
            if ($LASTEXITCODE -ne 0) {
                Write-Log "Attempting: winget install Gyan.FFmpeg"
                & winget install --id Gyan.FFmpeg -e --silent --accept-source-agreements --accept-package-agreements
            }
        }
        Refresh-ProcessPath
        if (-not (Find-WorkingFfmpeg) -and (Get-Command scoop -ErrorAction SilentlyContinue)) {
            Write-Log "Attempting: scoop install ffmpeg"
            & scoop install ffmpeg
        }
        Refresh-ProcessPath
        if (-not (Find-WorkingFfmpeg) -and (Get-Command choco -ErrorAction SilentlyContinue)) {
            Write-Log "Attempting: choco install ffmpeg -y"
            & choco install ffmpeg -y
        }
    } finally {
        $ErrorActionPreference = $prevEap
    }

    Refresh-ProcessPath
    $resolved = Find-WorkingFfmpeg
    if (-not $resolved) {
        throw "Failed to install working ffmpeg. Please install ffmpeg manually and rerun the installer."
    }

    $inPath = Get-Command ffmpeg -ErrorAction SilentlyContinue
    if ((-not $inPath) -and ([System.IO.Path]::GetFullPath($resolved) -ne [System.IO.Path]::GetFullPath($FfmpegLocal))) {
        Copy-Item -Path $resolved -Destination $FfmpegLocal -Force
        $resolved = $FfmpegLocal
    }
    Write-Log "ffmpeg installed successfully: $resolved"
}

function Ensure-VcRedist {
    $vcDll = Join-Path $env:SystemRoot "System32\vcruntime140.dll"
    if (Test-Path $vcDll -PathType Leaf) {
        Write-Log "Dependency OK: Visual C++ Runtime ($vcDll)"
        return
    }

    Write-Log "Visual C++ 2015-2022 Redistributable (x64) not found. Installing..."
    if (Get-Command winget -ErrorAction SilentlyContinue) {
        $prevEap = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        try {
            & winget install --id Microsoft.VCRedist.2015+.x64 -e --silent --accept-source-agreements --accept-package-agreements
        } finally {
            $ErrorActionPreference = $prevEap
        }
    }

    if (-not (Test-Path $vcDll -PathType Leaf)) {
        $tmpVc = Join-Path $env:TEMP ("spicetify-uncensor-vcredist-" + [guid]::NewGuid().ToString("N") + ".exe")
        try {
            Invoke-DownloadFile -Url "https://aka.ms/vs/17/release/vc_redist.x64.exe" -Dest $tmpVc
            $proc = Start-Process -FilePath $tmpVc -ArgumentList "/install /quiet /norestart" -Wait -PassThru
            if ($proc.ExitCode -ne 0 -and $proc.ExitCode -ne 3010) {
                throw "vc_redist.x64.exe exited with code $($proc.ExitCode)"
            }
        } catch {
            Write-Log "Failed to install Visual C++ Runtime: $($_.Exception.Message)" -IsWarning
        } finally {
            Remove-Item -Force $tmpVc -ErrorAction SilentlyContinue
        }
    }

    if (-not (Test-Path $vcDll -PathType Leaf)) {
        throw "Visual C++ 2015-2022 Redistributable (x64) is missing and automatic installation failed. Install it from https://aka.ms/vs/17/release/vc_redist.x64.exe and rerun the installer."
    }
    Write-Log "Visual C++ Runtime installed successfully."
}

function Ensure-RustToolchain {
    Refresh-ProcessPath
    if (Get-Command cargo -ErrorAction SilentlyContinue) {
        Write-Log "Dependency OK: Rust (cargo)"
        return
    }

    Write-Log "Rust (cargo) not found and no prebuilt backend found. Installing Rustup..."
    $installed = $false
    if (Get-Command winget -ErrorAction SilentlyContinue) {
        $prevEap = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        try {
            & winget install --id Rustlang.Rustup -e --silent --accept-source-agreements --accept-package-agreements
            if ($LASTEXITCODE -eq 0) { $installed = $true }
        } finally {
            $ErrorActionPreference = $prevEap
        }
    }

    if (-not $installed) {
        $tmpRustup = Join-Path $env:TEMP ("rustup-init-" + [guid]::NewGuid().ToString("N") + ".exe")
        try {
            Invoke-DownloadFile -Url "https://win.rustup.rs/x86_64" -Dest $tmpRustup
            $proc = Start-Process -FilePath $tmpRustup -ArgumentList "-y" -Wait -PassThru
            if ($proc.ExitCode -ne 0) {
                throw "rustup-init.exe exited with code $($proc.ExitCode)"
            }
        } finally {
            Remove-Item -Force $tmpRustup -ErrorAction SilentlyContinue
        }
    }

    Refresh-ProcessPath
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        throw "Failed to install Rust (cargo). Install Rust from https://rustup.rs/ and rerun the installer."
    }
    Write-Log "Rust (cargo) installed successfully."
}

function Ensure-NodeJs {
    Refresh-ProcessPath
    if (Get-Command npm -ErrorAction SilentlyContinue) {
        Write-Log "Dependency OK: Node.js (npm)"
        return
    }

    Write-Log "Node.js (npm) not found and no prebuilt extension found. Installing Node.js LTS..."
    if (Get-Command winget -ErrorAction SilentlyContinue) {
        $prevEap = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        try {
            & winget install --id OpenJS.NodeJS.LTS -e --silent --accept-source-agreements --accept-package-agreements
        } finally {
            $ErrorActionPreference = $prevEap
        }
    }

    Refresh-ProcessPath
    if (-not (Get-Command npm -ErrorAction SilentlyContinue)) {
        throw "Failed to install Node.js (npm). Install Node.js LTS from https://nodejs.org/ and rerun the installer."
    }
    Write-Log "Node.js (npm) installed successfully."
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

try {
    if ($DisableAutostart) {
        Set-UncensorAutostart -Enable $false -ExePath $TargetExe
        Write-Log "Autostart disabled (SpicetifyUncensor removed from HKCU Run)."
        Write-Log "You can start the backend anytime via Start Menu ('Spicetify Uncensor') or '$TargetExe'."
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
        Write-Log "Autostart enabled: $TargetExe"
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
                Write-Log "Spicetify apply returned an error during uninstall: $_" -IsWarning
            }
        }
        if (-not $NoDeleteDir -and (Test-Path $InstallDir)) {
            Remove-Item -Recurse -Force $InstallDir -ErrorAction SilentlyContinue
        }
        Write-Log "Spicetify Uncensor uninstalled. Downloaded music in '$MusicDir' was kept."
        exit 0
    }

    # Spicetify is mandatory and must be installed by the user beforehand.
    $SpicetifyBin = Find-SpicetifyBin
    if (-not $SpicetifyBin) {
        throw "Spicetify is not installed. Please install Spotify and Spicetify before running this installer: https://spicetify.app/docs/getting-started"
    }

    $IsInstalled = Test-Path $TargetExe
    $IsUpdateMode = $Update -or $IsInstalled
    if ($IsUpdateMode) {
        Write-Log "Existing Spicetify Uncensor installation detected at '$InstallDir'."
        Write-Log "Updating in place (settings, track lists, overrides, and cache will be preserved)..."
    } else {
        Write-Log "Installing Spicetify Uncensor to '$InstallDir'..."
    }

    $PrebuiltExe = Join-Path $DistDir "spicetify-uncensor.exe"
    $ExtBuilt = Join-Path $ExtensionDir "dist\uncensor.js"
    $ExtPrebuilt = Join-Path $DistDir "uncensor.js"
    $HasBackendSource = Test-Path (Join-Path $BackendDir "Cargo.toml")
    $HasExtSource = Test-Path (Join-Path $ExtensionDir "package.json")
    $NeedBackendBuild = (-not (Test-Path $PrebuiltExe)) -and $HasBackendSource
    $NeedExtBuild = (-not (Test-Path $ExtPrebuilt)) -and (-not (Test-Path $ExtBuilt)) -and $HasExtSource

    Write-Log "Checking dependencies..."
    Write-Log "  spicetify   : OK ($SpicetifyBin)"
    $vcPresent = Test-Path (Join-Path $env:SystemRoot "System32\vcruntime140.dll") -PathType Leaf
    Write-Log "  VC++ Runtime: $(if ($vcPresent) { 'OK' } else { 'missing (will install)' })"
    $ffFound = Find-WorkingFfmpeg
    Write-Log "  ffmpeg      : $(if ($ffFound) { "OK ($ffFound)" } else { 'missing (will install)' })"
    if ($NeedBackendBuild) {
        $hasCargo = [bool](Get-Command cargo -ErrorAction SilentlyContinue)
        Write-Log "  cargo       : $(if ($hasCargo) { 'OK' } else { 'missing (will install)' })"
    }
    if ($NeedExtBuild) {
        $hasNpm = [bool](Get-Command npm -ErrorAction SilentlyContinue)
        Write-Log "  npm         : $(if ($hasNpm) { 'OK' } else { 'missing (will install)' })"
    }

    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    New-Item -ItemType Directory -Force -Path $MusicDir | Out-Null

    if (Test-Path $LegacyYtDlp -PathType Leaf) {
        Write-Log "Removing legacy portable yt-dlp.exe..."
        Remove-Item -Force $LegacyYtDlp -ErrorAction SilentlyContinue
    }

    Ensure-VcRedist
    Ensure-Ffmpeg
    if ($NeedBackendBuild) { Ensure-RustToolchain }
    if ($NeedExtBuild) { Ensure-NodeJs }

    Stop-UncensorBackend

    if ($HasBackendSource -and (Get-Command cargo -ErrorAction SilentlyContinue)) {
        Write-Log "Building Rust backend (release)..."
        Push-Location $BackendDir
        try {
            cargo build --release
            if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE" }
        } finally {
            Pop-Location
        }
        Copy-Item (Join-Path $BackendDir "target\release\spicetify-uncensor.exe") $TargetExe -Force
    } elseif (Test-Path $PrebuiltExe) {
        Write-Log "Using prebuilt backend binary from dist/..."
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

    if ((Get-Command npm -ErrorAction SilentlyContinue) -and $HasExtSource) {
        Write-Log "Building Spicetify extension..."
        Push-Location $ExtensionDir
        try {
            if (-not (Test-Path (Join-Path $ExtensionDir "node_modules"))) {
                npm install
                if ($LASTEXITCODE -ne 0) { throw "npm install failed with exit code $LASTEXITCODE" }
            }
            npm run build
            if ($LASTEXITCODE -ne 0) { throw "npm run build failed with exit code $LASTEXITCODE" }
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

    Write-Log "Applying Spicetify extension..."
    Invoke-SpicetifyBin -Bin $SpicetifyBin -ArgsList @("config", "extensions", "uncensor.js")
    if ($LASTEXITCODE -ne 0) { throw "spicetify config extensions failed with exit code $LASTEXITCODE" }

    Invoke-SpicetifyBin -Bin $SpicetifyBin -ArgsList @("apply")
    if ($LASTEXITCODE -ne 0) {
        Write-Log "Running spicetify backup apply..."
        Invoke-SpicetifyBin -Bin $SpicetifyBin -ArgsList @("backup", "apply")
        if ($LASTEXITCODE -ne 0) { throw "spicetify backup apply failed with exit code $LASTEXITCODE" }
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

    Refresh-ProcessPath
    Start-Process -FilePath $TargetExe -WindowStyle Hidden

    Write-Log ""
    if ($IsUpdateMode) {
        Write-Log "Spicetify Uncensor updated!"
    } else {
        Write-Log "Spicetify Uncensor installed!"
    }
    Write-Log "  Backend dir : $InstallDir"
    Write-Log "  Extension   : $(Join-Path $SpicetifyExtDir 'uncensor.js')"
    Write-Log "  Autostart   : $(if ($ShouldAutostart) { 'Enabled (toggleable in Task Manager -> Startup or via .\scripts\install.ps1 -DisableAutostart)' } else { 'Disabled (start via Start Menu or .\scripts\install.ps1 -EnableAutostart)' })"
    Write-Log "  Local Files : $MusicDir"
    Write-Log "Add '$MusicDir' in Spotify -> Settings -> Local Files if using /download."
} catch {
    Write-Log "ERROR: $($_.Exception.Message)" -IsWarning
    throw
}
