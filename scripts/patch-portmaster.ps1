<#
.SYNOPSIS
    Portmaster Patcher / Installer for Windows
    Replaces or upgrades Portmaster core with Rust core (pm-core)
    and modern unlocked UI with Xray proxy integration.

.DESCRIPTION
    Usage in PowerShell (Run as Administrator):
        irm https://raw.githubusercontent.com/VLOD-ZDOV/portmaster-rust/main/scripts/patch-portmaster.ps1 | iex
        .\scripts\patch-portmaster.ps1 [-Core rs|go] [-Tag latest|<tag>] [-Compact] [-KeepBackups 2] [-Restore] [-Uninstall] [-Purge]
#>

function Invoke-PortmasterPatch {
    [CmdletBinding()]
    param (
        [ValidateSet("rs", "go")]
        [string]$Core = "rs",

        [string]$Tag = "latest",

        [ValidateRange(1, 9999)]
        [int]$KeepBackups = 1,

        [switch]$Compact,

        [switch]$WithAngular,

        [switch]$Restore,

        [switch]$Uninstall,

        [switch]$Purge
    )

    # Support environment variables for piped execution (irm ... | iex)
    if ($env:PORTMASTER_CORE -and (-not $PSBoundParameters.ContainsKey('Core'))) {
        $Core = $env:PORTMASTER_CORE
    }
    if ($env:PORTMASTER_TAG -and (-not $PSBoundParameters.ContainsKey('Tag'))) {
        $Tag = $env:PORTMASTER_TAG
    }
    if ($env:PORTMASTER_UNINSTALL -and ($env:PORTMASTER_UNINSTALL -in @("1", "true", "yes"))) {
        $Uninstall = $true
    }
    if ($env:PORTMASTER_PURGE -and ($env:PORTMASTER_PURGE -in @("1", "true", "yes"))) {
        $Purge = $true
    }

    $ErrorActionPreference = "Stop"

    # Replace a single directory entry without writing through a hard link.
    function Install-CoreFile([string]$Source, [string]$Target) {
        $staged = "$Target.$([guid]::NewGuid()).tmp"
        try {
            [IO.File]::Copy($Source, $staged)
            if ([IO.File]::Exists($Target)) {
                [IO.File]::Replace($staged, $Target, [System.Management.Automation.Language.NullString]::Value)
            } else {
                [IO.File]::Move($staged, $Target)
            }
        } finally {
            if ([IO.File]::Exists($staged)) { [IO.File]::Delete($staged) }
        }
    }

    # Configure TLS protocol safely on Windows PowerShell 5.1 and PS Core
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]'Tls12,Tls13'
    } catch {
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]'Tls12'
    }

    # Self-healing helper: only used after PortmasterCore stops, or when downloads fail.
    function Repair-NetworkState {
        # Unhang any orphaned kernel driver left behind by a stopped/crashed session
        & sc.exe stop PortmasterKext 2>$null | Out-Null
        & sc.exe delete PortmasterKext 2>$null | Out-Null

        # Only reset DNS to DHCP if the adapter is stuck pointing at Portmaster's local DNS (127.0.0.1 / ::1)
        $canConnect = $false
        try {
            $tcp = New-Object System.Net.Sockets.TcpClient
            $async = $tcp.BeginConnect("1.1.1.1", 53, $null, $null)
            $wait = $async.AsyncWaitHandle.WaitOne(1500, $false)
            if ($wait -and $tcp.Connected) {
                $canConnect = $true
                $tcp.EndConnect($async)
            }
            $tcp.Close()
        } catch {}

        if (-not $canConnect) {
            $loopbackDnsAdapters = Get-DnsClientServerAddress -ErrorAction SilentlyContinue | Where-Object {
                $_.ServerAddresses -and ($_.ServerAddresses | Where-Object { $_ -in @("127.0.0.1", "127.0.0.17", "::1") })
            }
            if ($loopbackDnsAdapters) {
                Write-Host "[*] Connectivity issue detected with local Portmaster DNS; resetting affected adapters to DHCP..." -ForegroundColor Yellow
                $loopbackDnsAdapters | ForEach-Object {
                    Set-DnsClientServerAddress -InterfaceIndex $_.InterfaceIndex -ResetServerAddresses -ErrorAction SilentlyContinue
                }
                & ipconfig /flushdns 2>$null | Out-Null
                Start-Sleep -Seconds 1
            }
        }
    }

    # Ensure Administrator
    $currentPrincipal = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
    if (-not $currentPrincipal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        Write-Error "Administrator privileges are required. Please run PowerShell as Administrator."
        return
    }

    $Repo = "VLOD-ZDOV/portmaster-rust"
    $InstallDir = "C:\Program Files\Portmaster"

    # Resolve DataDir: C:\ProgramData\Portmaster with fallback to $env:ProgramData\Portmaster and safing path
    $DataDir = "C:\ProgramData\Portmaster"
    if (-not (Test-Path $DataDir)) {
        if ($env:ProgramData -and (Test-Path (Join-Path $env:ProgramData "Portmaster"))) {
            $DataDir = Join-Path $env:ProgramData "Portmaster"
        } elseif (Test-Path "C:\ProgramData\safing\portmaster") {
            $DataDir = "C:\ProgramData\safing\portmaster"
        } elseif ($env:ProgramData) {
            $DataDir = Join-Path $env:ProgramData "Portmaster"
        }
    }

    $BackupDir = Join-Path $DataDir "core-backups"

    # Resolve Service Name: PortmasterCore with fallback to Portmaster
    $ServiceName = "PortmasterCore"
    if (-not (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue)) {
        if (Get-Service -Name "Portmaster" -ErrorAction SilentlyContinue) {
            $ServiceName = "Portmaster"
        }
    }

    # Resolve InstallDir: check service PathName first if service exists (ignore ProgramData update dirs)
    $programDataPrefix = if ($env:ProgramData) { $env:ProgramData.TrimEnd('\') } else { "C:\ProgramData" }
    $svcObj = Get-CimInstance Win32_Service -Filter "Name='$ServiceName'" -ErrorAction SilentlyContinue
    if (-not $svcObj) {
        $svcObj = Get-WmiObject Win32_Service -Filter "Name='$ServiceName'" -ErrorAction SilentlyContinue
    }
    if ($svcObj -and $svcObj.PathName) {
        $svcPath = $svcObj.PathName.Trim().Trim('"')
        if ($svcPath -match '^([a-zA-Z]:\\[^:]+?\.exe)') {
            $svcPath = $matches[1]
        }
        $svcDir = Split-Path -Path $svcPath -Parent
        if ($svcDir -and (Test-Path $svcDir) -and (-not $svcDir.StartsWith($programDataPrefix, [System.StringComparison]::OrdinalIgnoreCase))) {
            $InstallDir = $svcDir
        }
    }

    if (-not (Test-Path $InstallDir)) {
        $candidateDirs = @(
            "C:\Program Files\Portmaster",
            "C:\Program Files\safing\portmaster",
            "C:\Program Files (x86)\Portmaster",
            "C:\Program Files (x86)\safing\portmaster"
        )
        foreach ($cand in $candidateDirs) {
            if (Test-Path $cand) {
                $InstallDir = $cand
                break
            }
        }
    }

    if (-not (Test-Path $InstallDir)) {
        New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
    }
    if (-not (Test-Path $DataDir)) {
        New-Item -ItemType Directory -Path $DataDir -Force | Out-Null
    }
    if (-not (Test-Path $BackupDir)) {
        New-Item -ItemType Directory -Path $BackupDir -Force | Out-Null
    }

    function Register-PortmasterDesktopIntegration {
        param (
            [string]$TargetInstallDir,
            [string]$TargetDataDir
        )

        $shortcutTarget = Join-Path $TargetInstallDir "portmaster.exe"
        if (-not (Test-Path $shortcutTarget)) {
            $qtTarget = Join-Path $TargetInstallDir "qt\portmaster-qt.exe"
            if (Test-Path $qtTarget) {
                $shortcutTarget = $qtTarget
            }
        }

        $startMenuDir = Join-Path $env:ProgramData "Microsoft\Windows\Start Menu\Programs"
        if (-not $env:ProgramData) {
            $startMenuDir = "C:\ProgramData\Microsoft\Windows\Start Menu\Programs"
        }
        $shortcutPath = Join-Path $startMenuDir "Portmaster.lnk"
        if ((Test-Path $startMenuDir) -and (Test-Path $shortcutTarget)) {
            try {
                $wsh = New-Object -ComObject WScript.Shell
                $lnk = $wsh.CreateShortcut($shortcutPath)
                $lnk.TargetPath = $shortcutTarget
                $lnk.WorkingDirectory = (Split-Path -Path $shortcutTarget -Parent)
                $lnk.IconLocation = "$shortcutTarget,0"
                $lnk.Description = "Portmaster Application Firewall & DPI Bypass"
                $lnk.Save()
                Write-Host "[+] Start Menu shortcut created: $shortcutPath" -ForegroundColor Green
            } catch {
                Write-Host "[!] Could not create Start Menu shortcut: $_" -ForegroundColor Yellow
            }
        }

        $uninstallScriptPath = Join-Path $TargetInstallDir "uninstall-portmaster.ps1"
        $uninstallScript = @"
param([switch]`$Purge)
`$ErrorActionPreference = 'SilentlyContinue'
foreach (`$p in @('portmaster','portmaster-qt','ciadpi','winws2','winws','xray-rust','xray')) {
    Get-Process -Name `$p -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
}
foreach (`$svc in @('PortmasterCore','Portmaster')) {
    if (Get-Service -Name `$svc -ErrorAction SilentlyContinue) {
        Stop-Service -Name `$svc -Force -ErrorAction SilentlyContinue
        & sc.exe delete `$svc 2>`$null | Out-Null
    }
}
& sc.exe stop PortmasterKext 2>`$null | Out-Null
& sc.exe delete PortmasterKext 2>`$null | Out-Null
Get-DnsClientServerAddress -ErrorAction SilentlyContinue | Where-Object {
    `$_.ServerAddresses -and (`$_.ServerAddresses | Where-Object { `$_ -in @('127.0.0.1','127.0.0.17','::1') })
} | ForEach-Object {
    Set-DnsClientServerAddress -InterfaceIndex `$_.InterfaceIndex -ResetServerAddresses -ErrorAction SilentlyContinue
}
& ipconfig /flushdns 2>`$null | Out-Null
Remove-Item -Path '$shortcutPath' -Force -ErrorAction SilentlyContinue
Remove-ItemProperty -Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Run' -Name 'Portmaster' -ErrorAction SilentlyContinue
Remove-Item -Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Portmaster' -Recurse -Force -ErrorAction SilentlyContinue
if (`$Purge -and (Test-Path '$TargetDataDir')) {
    Remove-Item -Path '$TargetDataDir' -Recurse -Force -ErrorAction SilentlyContinue
}
if (Test-Path '$TargetInstallDir') {
    Start-Process -FilePath 'cmd.exe' -ArgumentList '/c timeout /t 2 >nul & rmdir /s /q "$TargetInstallDir"' -WindowStyle Hidden
}
Write-Host '[+] Portmaster uninstalled.' -ForegroundColor Green
"@
        try {
            Set-Content -Path $uninstallScriptPath -Value $uninstallScript -Encoding UTF8 -Force
        } catch {}

        $uninstallRegPath = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Portmaster"
        try {
            if (-not (Test-Path $uninstallRegPath)) {
                New-Item -Path $uninstallRegPath -Force | Out-Null
            }
            Set-ItemProperty -Path $uninstallRegPath -Name "DisplayName" -Value "Portmaster"
            Set-ItemProperty -Path $uninstallRegPath -Name "Publisher" -Value "Portmaster"
            Set-ItemProperty -Path $uninstallRegPath -Name "InstallLocation" -Value $TargetInstallDir
            Set-ItemProperty -Path $uninstallRegPath -Name "DisplayIcon" -Value "$shortcutTarget,0"
            Set-ItemProperty -Path $uninstallRegPath -Name "NoModify" -Value 1 -Type DWord
            Set-ItemProperty -Path $uninstallRegPath -Name "NoRepair" -Value 1 -Type DWord
            Set-ItemProperty -Path $uninstallRegPath -Name "UninstallString" -Value "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$uninstallScriptPath`""
            Write-Host "[+] Registered in Windows Apps & Features." -ForegroundColor Green
        } catch {
            Write-Host "[!] Could not register Uninstall entry: $_" -ForegroundColor Yellow
        }
    }

    if ($Uninstall) {
        Write-Host "[*] Uninstalling Portmaster..." -ForegroundColor Cyan
        foreach ($procName in @("portmaster", "portmaster-qt", "ciadpi", "winws2", "winws", "xray-rust", "xray")) {
            Get-Process -Name $procName -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
        }
        foreach ($svcName in @("PortmasterCore", "Portmaster")) {
            if (Get-Service -Name $svcName -ErrorAction SilentlyContinue) {
                Stop-Service -Name $svcName -Force -ErrorAction SilentlyContinue
                & sc.exe delete $svcName 2>$null | Out-Null
            }
        }
        Repair-NetworkState
        $startMenuDir = if ($env:ProgramData) { Join-Path $env:ProgramData "Microsoft\Windows\Start Menu\Programs" } else { "C:\ProgramData\Microsoft\Windows\Start Menu\Programs" }
        Remove-Item -Path (Join-Path $startMenuDir "Portmaster.lnk") -Force -ErrorAction SilentlyContinue
        Remove-ItemProperty -Path "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Run" -Name "Portmaster" -ErrorAction SilentlyContinue
        Remove-Item -Path "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Portmaster" -Recurse -Force -ErrorAction SilentlyContinue
        if (Test-Path $InstallDir) {
            Remove-Item -Path $InstallDir -Recurse -Force -ErrorAction SilentlyContinue
        }
        if ($Purge) {
            if (Test-Path $DataDir) {
                Remove-Item -Path $DataDir -Recurse -Force -ErrorAction SilentlyContinue
            }
            Write-Host "[+] Portmaster and data directory ($DataDir) removed." -ForegroundColor Green
        } else {
            Write-Host "[+] Portmaster removed. Settings and data kept in $DataDir (pass -Purge to delete them)." -ForegroundColor Green
        }
        return
    }

    if ($Restore) {
        Write-Host "[*] Restoring Portmaster from backup..." -ForegroundColor Cyan
        $backups = @(Get-ChildItem -LiteralPath $BackupDir -Directory | Where-Object {
            $_.Name -match '^\d{8}-\d{6}$' -and
            -not ($_.Attributes -band [IO.FileAttributes]::ReparsePoint) -and
            (Test-Path -LiteralPath (Join-Path $_.FullName "portmaster-core.exe") -PathType Leaf)
        } | Sort-Object Name -Descending)
        if ($backups.Count -eq 0) {
            Write-Error "No backups found in $BackupDir"
            return
        }
        $latestBackup = $backups[0].FullName
        Write-Host "[*] Restoring from $latestBackup..." -ForegroundColor Cyan

        Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
        Start-Sleep -Seconds 2
        & sc.exe stop PortmasterKext 2>$null | Out-Null
        & sc.exe delete PortmasterKext 2>$null | Out-Null
        Get-Process -Name "portmaster-core-rs", "portmaster-core", "portmaster-qt" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue

        if (Test-Path (Join-Path $latestBackup "portmaster-core.exe")) {
            Install-CoreFile (Join-Path $latestBackup "portmaster-core.exe") (Join-Path $InstallDir "portmaster-core.exe")
        }
        if (Test-Path (Join-Path $latestBackup "portmaster.exe")) {
            Get-Process -Name "*portmaster*" -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -notlike "*core*" } | Stop-Process -Force -ErrorAction SilentlyContinue
            Copy-Item -Path (Join-Path $latestBackup "portmaster.exe") -Destination (Join-Path $InstallDir "portmaster.exe") -Force
        }
        if (Test-Path (Join-Path $latestBackup "qt\portmaster-qt.exe")) {
            $qtBackupSrc = Join-Path $latestBackup "qt"
            $qtDestDir = Join-Path $InstallDir "qt"
            New-Item -ItemType Directory -Path $qtDestDir -Force | Out-Null
            Copy-Item -Path (Join-Path $qtBackupSrc "*") -Destination $qtDestDir -Recurse -Force
        }
        if (Test-Path (Join-Path $latestBackup "portmaster.zip")) {
            Copy-Item -Path (Join-Path $latestBackup "portmaster.zip") -Destination (Join-Path $InstallDir "portmaster.zip") -Force
        }
        if (Test-Path (Join-Path $latestBackup "assets.zip")) {
            Copy-Item -Path (Join-Path $latestBackup "assets.zip") -Destination (Join-Path $InstallDir "assets.zip") -Force
        }
        foreach ($xbin in @("xray-rust.exe", "xray.exe")) {
            if (Test-Path (Join-Path $latestBackup $xbin)) {
                Copy-Item -Path (Join-Path $latestBackup $xbin) -Destination (Join-Path $InstallDir $xbin) -Force
            }
        }
        if (Test-Path (Join-Path $latestBackup "config.json")) {
            Copy-Item -Path (Join-Path $latestBackup "config.json") -Destination (Join-Path $DataDir "config.json") -Force
        }
        try {
            Start-Service -Name $ServiceName -ErrorAction Stop
            Write-Host "[+] Restore completed successfully." -ForegroundColor Green
        } catch {
            Write-Error "Failed to start service '$ServiceName': $_"
        }
        return
    }

    Write-Host "==========================================================" -ForegroundColor Cyan
    Write-Host " Portmaster Windows Patcher (Core: $Core, Tag: $Tag)" -ForegroundColor Cyan
    Write-Host " Service: $ServiceName | DataDir: $DataDir" -ForegroundColor Cyan
    Write-Host "==========================================================" -ForegroundColor Cyan

    # Resolve release URLs
    Write-Host "[*] Resolving release from GitHub ($Repo)..." -ForegroundColor Gray
    $BaseUrl = ""
    if ($Tag -eq "latest") {
        $apiUrl = "https://api.github.com/repos/$Repo/releases/latest"
        try {
            $release = Invoke-RestMethod -Uri $apiUrl -UseBasicParsing -Headers @{ "User-Agent" = "PortmasterPatcher" }
            $resolvedTag = $release.tag_name
            $BaseUrl = "https://github.com/$Repo/releases/download/$resolvedTag"
        } catch {
            $BaseUrl = "https://github.com/$Repo/releases/latest/download"
        }
    } else {
        $BaseUrl = "https://github.com/$Repo/releases/download/$Tag"
    }

    $binName = "portmaster-core-$Core.exe"
    $binUrl = "$BaseUrl/$binName"
    $uiUrl = "$BaseUrl/portmaster.zip"
    $assetsUrl = "$BaseUrl/assets.zip"
    $rustUiUrl = "$BaseUrl/rust-ui.zip"
    $pilotUrl = "$BaseUrl/pilot-web.zip"
    $appUrl = "$BaseUrl/portmaster-app-windows-amd64.exe"
    $qtZipUrl = "$BaseUrl/portmaster-qt-windows-amd64.zip"

    New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
    New-Item -ItemType Directory -Path $DataDir -Force | Out-Null
    New-Item -ItemType Directory -Path (Join-Path $DataDir "logs") -Force | Out-Null
    New-Item -ItemType Directory -Path $BackupDir -Force | Out-Null

    function Invoke-DownloadWithRetry {
        param(
            [string]$Uri,
            [string]$OutFile,
            [string]$Label,
            [bool]$Required = $true
        )
        for ($attempt = 1; $attempt -le 3; $attempt++) {
            try {
                Write-Host "[*] Downloading $Label ($attempt/3) from $Uri..." -ForegroundColor Gray
                Invoke-WebRequest -Uri $Uri -OutFile $OutFile -UseBasicParsing -Headers @{ "User-Agent" = "PortmasterPatcher" }
                if ((Test-Path $OutFile) -and ((Get-Item $OutFile).Length -gt 0)) {
                    return $true
                }
            } catch {
                Write-Host "[!] Attempt $attempt failed for ${Label}: $($_.Exception.Message)" -ForegroundColor Yellow
                # On retry 1 failure, stop Portmaster firewall/kext so it cannot block GitHub downloads.
                $svc = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
                if ($svc -and $svc.Status -eq "Running") {
                    Write-Host "[*] Stopping $ServiceName and cleaning kext before retrying download..." -ForegroundColor Yellow
                    Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
                    Start-Sleep -Seconds 1
                    Repair-NetworkState
                }
                Start-Sleep -Seconds 2
            }
        }
        if ($Required) {
            throw "Failed to download required file '$Label' from '$Uri'."
        }
        return $false
    }

    function Invoke-VerifiedDownload {
        param(
            [string]$Uri,
            [string]$OutFile,
            [string]$Label,
            [bool]$Required = $true
        )
        if (-not (Invoke-DownloadWithRetry -Uri $Uri -OutFile $OutFile -Label $Label -Required $Required)) {
            return $false
        }
        $shaFile = "$OutFile.sha256"
        if (-not (Invoke-DownloadWithRetry -Uri "$Uri.sha256" -OutFile $shaFile -Label "$Label.sha256" -Required $Required)) {
            Remove-Item -Path $OutFile -Force -ErrorAction SilentlyContinue
            return $false
        }
        $shaText = (Get-Content -Path $shaFile -Raw -ErrorAction SilentlyContinue)
        Remove-Item -Path $shaFile -Force -ErrorAction SilentlyContinue
        if (-not ($shaText -match '([0-9a-fA-F]{64})')) {
            Remove-Item -Path $OutFile -Force -ErrorAction SilentlyContinue
            if ($Required) {
                throw "Invalid SHA-256 checksum format for '$Label'."
            }
            return $false
        }
        $expectedHash = $matches[1].ToUpperInvariant()
        $actualHash = (Get-FileHash -Path $OutFile -Algorithm SHA256).Hash.ToUpperInvariant()
        if ($actualHash -ne $expectedHash) {
            Remove-Item -Path $OutFile -Force -ErrorAction SilentlyContinue
            throw "SHA-256 mismatch for '$Label': expected $expectedHash, got $actualHash"
        }
        Write-Host "[+] SHA-256 verified for $Label ($actualHash)" -ForegroundColor Green
        return $true
    }

    $tempDir = Join-Path $env:TEMP ("pm-patch-" + [System.Guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Path $tempDir -Force | Out-Null

    try {
        $tempBin = Join-Path $tempDir $binName
        $null = Invoke-VerifiedDownload -Uri $binUrl -OutFile $tempBin -Label $binName -Required $true

        $tempApp = Join-Path $tempDir "portmaster.exe"
        $hasApp = Invoke-VerifiedDownload -Uri $appUrl -OutFile $tempApp -Label "portmaster-app-windows-amd64.exe" -Required $true

        function Test-UiWanted([string]$Flavor) {
            if (Test-Path -LiteralPath (Join-Path $DataDir "ui-disabled\$Flavor")) { return $false }
            if ($Flavor -eq "rust-wasm" -and $Compact) { return $false }
            if ($Flavor -eq "angular" -and $WithAngular) { return $true }
            if (-not (Test-Path (Join-Path $InstallDir "portmaster-core.exe"))) {
                return ($Flavor -ne "angular")
            }
            if ($Flavor -eq "angular") { return (Test-Path (Join-Path $InstallDir "portmaster.zip")) }
            return (Test-Path (Join-Path $InstallDir "rust-ui\index.html"))
        }

        $tempZip = Join-Path $tempDir "portmaster.zip"
        $hasUi = $false
        $hasAssets = $false
        if (Test-UiWanted "angular") {
            $hasUi = Invoke-VerifiedDownload -Uri $uiUrl -OutFile $tempZip -Label "portmaster.zip" -Required $true

            $tempAssetsZip = Join-Path $tempDir "assets.zip"
            $hasAssets = Invoke-VerifiedDownload -Uri $assetsUrl -OutFile $tempAssetsZip -Label "assets.zip" -Required $false

        }

        $tempRustUiZip = Join-Path $tempDir "rust-ui.zip"
        $hasRustUi = $false
        if (Test-UiWanted "rust-wasm") {
            $hasRustUi = Invoke-VerifiedDownload -Uri $rustUiUrl -OutFile $tempRustUiZip -Label "rust-ui.zip" -Required $false
        }

        $tempPilotZip = Join-Path $tempDir "pilot-web.zip"
        $hasPilot = $false
        if ((Test-UiWanted "rust-wasm") -and
            ((-not (Test-Path (Join-Path $InstallDir "portmaster-core.exe"))) -or
              (Test-Path (Join-Path $InstallDir "pilot-web\index.html")))) {
            $hasPilot = Invoke-VerifiedDownload -Uri $pilotUrl -OutFile $tempPilotZip -Label "pilot-web.zip" -Required $false
        }

        $tempQtZip = Join-Path $tempDir "portmaster-qt-windows-amd64.zip"
        $hasQtZip = Invoke-VerifiedDownload -Uri $qtZipUrl -OutFile $tempQtZip -Label "portmaster-qt-windows-amd64.zip" -Required $false

        # Capture full exe paths of running Portmaster tray/Qt UI processes before stopping them
        $trayProcs = Get-Process -ErrorAction SilentlyContinue | Where-Object {
            ($_.ProcessName -ieq "portmaster" -or $_.ProcessName -ieq "portmaster-app" -or $_.ProcessName -ieq "portmaster_app" -or $_.ProcessName -ieq "portmaster-qt")
        }
        $capturedTrayPaths = @()
        $appWasRunning = $false
        foreach ($tp in $trayProcs) {
            $appWasRunning = $true
            try {
                if ($tp.Path -and ($tp.ProcessName -ine "portmaster-qt") -and ($capturedTrayPaths -notcontains $tp.Path)) {
                    $capturedTrayPaths += $tp.Path
                }
            } catch {}
        }
        if ($appWasRunning) {
            Write-Host "[*] Stopping Portmaster tray UI processes ($($trayProcs.Count))..." -ForegroundColor Gray
            $trayProcs | Stop-Process -Force -ErrorAction SilentlyContinue
            # Also release WebView2 child file locks owned by Portmaster UI
            Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -ErrorAction SilentlyContinue |
                Where-Object { $_.CommandLine -match 'io\.safing\.portmaster|Portmaster' } |
                ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
            Start-Sleep -Milliseconds 1200
        }
        $serviceRunning = $false
        $pmService = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
        if ($pmService -and $pmService.Status -eq "Running") {
            Write-Host "[*] Stopping service $ServiceName..." -ForegroundColor Gray
            Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
            Start-Sleep -Seconds 2
            $serviceRunning = $true
        }
        # Forcibly stop and unhook kernel driver so network is never blocked during patching
        & sc.exe stop PortmasterKext 2>$null | Out-Null
        & sc.exe delete PortmasterKext 2>$null | Out-Null
        Get-Process -Name "portmaster-core-rs", "portmaster-core" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue

        # Backup existing binaries
        $stamp = Get-Date -Format "yyyyMMdd-HHmmss"
        $currentBackup = Join-Path $BackupDir "$stamp.partial"
        New-Item -ItemType Directory -Path $currentBackup | Out-Null

        $existingBin = Join-Path $InstallDir "portmaster-core.exe"
        if (Test-Path $existingBin) {
            Copy-Item -Path $existingBin -Destination (Join-Path $currentBackup "portmaster-core.exe") -Force
            Write-Host "[*] Backed up original binary to: $currentBackup" -ForegroundColor Gray
        }
        $existingApp = Join-Path $InstallDir "portmaster.exe"
        if ($hasApp -and (Test-Path $existingApp)) {
            Copy-Item -Path $existingApp -Destination (Join-Path $currentBackup "portmaster.exe") -Force
        }
        $existingZip = Join-Path $InstallDir "portmaster.zip"
        if (Test-Path $existingZip) {
            Copy-Item -Path $existingZip -Destination (Join-Path $currentBackup "portmaster.zip") -Force
        }
        $existingAssetsZip = Join-Path $InstallDir "assets.zip"
        if (Test-Path $existingAssetsZip) {
            Copy-Item -Path $existingAssetsZip -Destination (Join-Path $currentBackup "assets.zip") -Force
        }
        $existingQtDir = Join-Path $InstallDir "qt"
        if (Test-Path (Join-Path $existingQtDir "portmaster-qt.exe")) {
            $qtBackupDest = Join-Path $currentBackup "qt"
            New-Item -ItemType Directory -Path $qtBackupDest -Force | Out-Null
            Copy-Item -Path (Join-Path $existingQtDir "*") -Destination $qtBackupDest -Recurse -Force
        }
        foreach ($xbin in @("xray-rust.exe", "xray.exe")) {
            $existingXray = Join-Path $InstallDir $xbin
            if (Test-Path $existingXray) {
                Copy-Item -Path $existingXray -Destination (Join-Path $currentBackup $xbin) -Force
            }
        }
        $existingConfig = Join-Path $DataDir "config.json"
        if (Test-Path $existingConfig) {
            Copy-Item -Path $existingConfig -Destination (Join-Path $currentBackup "config.json") -Force
            Write-Host "[*] Backed up config.json to: $currentBackup" -ForegroundColor Gray
        }

        if (Test-Path -LiteralPath (Join-Path $currentBackup "portmaster-core.exe") -PathType Leaf) {
            New-Item -ItemType File -Path (Join-Path $currentBackup ".pm-snapshot") | Out-Null
        }

        Rename-Item -LiteralPath $currentBackup -NewName $stamp
        $currentBackup = Join-Path $BackupDir $stamp

        if (-not (Test-UiWanted "angular")) { $hasUi = $false }
        if (-not (Test-UiWanted "rust-wasm")) { $hasRustUi = $false; $hasPilot = $false }

        # Install new core binaries
        # Replace both directory entries so switching engines cannot overwrite
        # the previous engine through an existing hard link.
        $corePath = Join-Path $InstallDir "portmaster-core.exe"
        $namedCore = Join-Path $InstallDir $binName
        Install-CoreFile $tempBin $corePath
        if (Test-Path -LiteralPath $namedCore) {
            Remove-Item -LiteralPath $namedCore -Force
        }
        try {
            New-Item -ItemType HardLink -Path $namedCore -Target $corePath -ErrorAction Stop | Out-Null
        } catch {
            Copy-Item -LiteralPath $tempBin -Destination $namedCore
        }
        # Remove stale Go core binary when using Rust core to save disk space.
        if ($Core -eq "rs") {
            $staleGo = Join-Path $InstallDir "portmaster-core-go.exe"
            if (Test-Path -LiteralPath $staleGo) {
                Remove-Item -LiteralPath $staleGo -Force -ErrorAction SilentlyContinue
            }
        }

        # Install new tray binary in InstallDir, all captured running paths, and standard candidate paths
        $trayDestinations = @((Join-Path $InstallDir "portmaster.exe"))
        foreach ($cp in $capturedTrayPaths) {
            if ($trayDestinations -notcontains $cp) {
                $trayDestinations += $cp
            }
        }
        $knownTrayPaths = @(
            "C:\Program Files\Portmaster\portmaster.exe",
            "C:\Program Files\Safing\Portmaster\portmaster.exe",
            (Join-Path $DataDir "updates\windows_amd64\app\portmaster-app.exe")
        )
        foreach ($kp in $knownTrayPaths) {
            if ((Test-Path $kp) -and ($trayDestinations -notcontains $kp)) {
                $trayDestinations += $kp
            }
        }
        foreach ($destExe in $trayDestinations) {
            Copy-Item -Path $tempApp -Destination $destExe -Force
            Write-Host "[*] Updated tray UI binary: $destExe" -ForegroundColor Gray
        }

        # Verify updated tray binary actually contains the new Xray VPN strings (not legacy SPN)
        $trayBytes = [System.IO.File]::ReadAllBytes((Join-Path $InstallDir "portmaster.exe"))
        $trayAscii = [System.Text.Encoding]::ASCII.GetString($trayBytes)
        $hasXrayTray = $trayAscii.Contains("Xray VPN")
        $hasLegacySpn = $trayAscii.Contains("Enable SPN")
        if (-not $hasXrayTray -or $hasLegacySpn) {
            Write-Warning "Installed tray binary verification unexpected (XrayVPN=$hasXrayTray, LegacyEnableSPN=$hasLegacySpn)."
        } else {
            Write-Host "[+] Verified tray binary contains Xray VPN menu (no Enable SPN)." -ForegroundColor Green
        }
        $trayHash = (Get-FileHash -Path (Join-Path $InstallDir "portmaster.exe") -Algorithm SHA256).Hash

        # Also update in updates dir if present
        $updatesBin = Join-Path $DataDir "updates\windows_amd64\core\portmaster-core_windows_amd64.exe"
        if (Test-Path (Split-Path $updatesBin)) {
            Copy-Item -Path $tempBin -Destination $updatesBin -Force
        }

        # Update UI if downloaded (store strictly in trusted $InstallDir, never mutable $DataDir)
        if ($hasUi -and (Test-Path $tempZip)) {
            Write-Host "[*] Updating Web UI..." -ForegroundColor Gray

            # Copy UI & assets zip archives into $InstallDir for pm-api UiArchives
            Copy-Item -Path $tempZip -Destination (Join-Path $InstallDir "portmaster.zip") -Force
            if ($hasAssets -and (Test-Path $tempAssetsZip)) {
                Copy-Item -Path $tempAssetsZip -Destination (Join-Path $InstallDir "assets.zip") -Force
            }

        }

        # 1a. Rust WASM UI directory for Rust core: <InstallDir>\rust-ui
        if ($hasRustUi -and (Test-Path $tempRustUiZip)) {
            $rustUiDest = Join-Path $InstallDir "rust-ui"
            if (Test-Path $rustUiDest) {
                Remove-Item -Path $rustUiDest -Recurse -Force -ErrorAction SilentlyContinue
            }
            New-Item -ItemType Directory -Path $rustUiDest -Force | Out-Null
            Expand-Archive -Path $tempRustUiZip -DestinationPath $rustUiDest -Force
            Write-Host "[*] Extracted Rust WASM UI bundle to: $rustUiDest" -ForegroundColor Gray
        }

        # 1b. Pilot UI directory for Rust core: <InstallDir>\pilot-web
        if ($hasPilot -and (Test-Path $tempPilotZip)) {
            $pilotWebDest = Join-Path $InstallDir "pilot-web"
            if (Test-Path $pilotWebDest) {
                Remove-Item -Path $pilotWebDest -Recurse -Force -ErrorAction SilentlyContinue
            }
            New-Item -ItemType Directory -Path $pilotWebDest -Force | Out-Null
            Expand-Archive -Path $tempPilotZip -DestinationPath $pilotWebDest -Force
            Write-Host "[*] Extracted pilot UI bundle to: $pilotWebDest" -ForegroundColor Gray
        }

        # 1c. Native Qt 6 UI bundle: <InstallDir>\qt\portmaster-qt.exe
        if ($hasQtZip -and (Test-Path $tempQtZip)) {
            $qtDest = Join-Path $InstallDir "qt"
            if (Test-Path $qtDest) {
                Remove-Item -Path $qtDest -Recurse -Force -ErrorAction SilentlyContinue
            }
            New-Item -ItemType Directory -Path $qtDest -Force | Out-Null
            Expand-Archive -Path $tempQtZip -DestinationPath $qtDest -Force
            Write-Host "[+] Extracted Qt 6 Native UI bundle to: $qtDest" -ForegroundColor Green
        }

        # Clean legacy UI bundles from mutable $DataDir so upgrades migrate cleanly.
        foreach ($legacyUi in @("portmaster.zip", "assets.zip", "rust-ui", "pilot-web")) {
            $legacyPath = Join-Path $DataDir $legacyUi
            if (Test-Path $legacyPath) {
                Remove-Item -Path $legacyPath -Recurse -Force -ErrorAction SilentlyContinue
            }
        }

        # 2. Legacy Go core updates module directory (only when -Core go)
        if ($Core -eq "go" -and $hasUi) {
            $uiDest = Join-Path $DataDir "ui\modules\portmaster"
            New-Item -ItemType Directory -Path $uiDest -Force | Out-Null
            Expand-Archive -Path $tempZip -DestinationPath $uiDest -Force
            $updatesUi = Join-Path $DataDir "updates\windows_amd64\ui\modules\portmaster"
            if (Test-Path (Split-Path $updatesUi)) {
                New-Item -ItemType Directory -Path $updatesUi -Force | Out-Null
                Copy-Item -Path $tempZip -Destination (Join-Path $updatesUi "portmaster.zip") -Force
                Expand-Archive -Path $tempZip -DestinationPath $updatesUi -Force
            }
        }

        # Clear WebView2 HTTP cache so the desktop window loads fresh UI bundles immediately
        $webViewProfiles = Get-ChildItem -Path "C:\Users" -Directory -ErrorAction SilentlyContinue
        foreach ($prof in $webViewProfiles) {
            $ebBase = Join-Path $prof.FullName "AppData\Local\io.safing.portmaster\EBWebView\Default"
            foreach ($cacheSub in @("Cache", "Code Cache", "GPUCache", "DawnGraphiteCache", "DawnWebGPUCache")) {
                $cachePath = Join-Path $ebBase $cacheSub
                if (Test-Path $cachePath) {
                    Remove-Item -Path $cachePath -Recurse -Force -ErrorAction SilentlyContinue
                }
            }
        }

        # Ensure signed Windows kernel driver (portmaster-kext.sys) exists in trusted $InstallDir.
        $installKext = Join-Path $InstallDir "portmaster-kext.sys"
        $hasValidKext = $false
        if (Test-Path $installKext) {
            $sig = Get-AuthenticodeSignature -FilePath $installKext -ErrorAction SilentlyContinue
            if ($sig -and $sig.Status -eq "Valid") {
                $hasValidKext = $true
            }
        }
        if (-not $hasValidKext) {
            $legacyKextCandidates = @(
                (Join-Path $DataDir "portmaster-kext.sys"),
                (Join-Path $DataDir "updates\windows_amd64\kext\portmaster-kext.sys")
            )
            foreach ($kc in $legacyKextCandidates) {
                if (Test-Path $kc) {
                    $sig = Get-AuthenticodeSignature -FilePath $kc -ErrorAction SilentlyContinue
                    if ($sig -and $sig.Status -eq "Valid") {
                        Copy-Item -Path $kc -Destination $installKext -Force
                        $hasValidKext = $true
                        Write-Host "[*] Migrated verified signed driver to: $installKext" -ForegroundColor Gray
                        break
                    }
                }
            }
        }
        if (-not $hasValidKext) {
            Write-Host "[*] Fetching Microsoft/WHQL-signed kext into $InstallDir..." -ForegroundColor Yellow
            try {
                $stableIdx = Invoke-RestMethod -Uri "https://updates.safing.io/stable.v3.json" -UseBasicParsing -Headers @{ "User-Agent" = "PortmasterPatcher" }
                $kextArtifact = $stableIdx.Artifacts | Where-Object {
                    ($_.Platform -eq "windows_amd64" -or -not $_.Platform) -and ($_.Filename -like "*portmaster-kext.sys*")
                } | Select-Object -First 1
                if ($kextArtifact -and $kextArtifact.URLs -and $kextArtifact.URLs.Count -gt 0) {
                    $kextTmp = Join-Path $tempDir "portmaster-kext.download"
                    if (Invoke-DownloadWithRetry -Uri $kextArtifact.URLs[0] -OutFile $kextTmp -Label "signed portmaster-kext.sys" -Required $false) {
                        if ($kextArtifact.URLs[0] -like "*.gz") {
                            $fsIn = $null; $gz = $null; $fsOut = $null
                            try {
                                $fsIn = [System.IO.File]::OpenRead($kextTmp)
                                $gz = New-Object System.IO.Compression.GzipStream($fsIn, [System.IO.Compression.CompressionMode]::Decompress)
                                $fsOut = [System.IO.File]::Create($installKext)
                                $gz.CopyTo($fsOut)
                            } finally {
                                if ($fsOut) { $fsOut.Dispose() }
                                if ($gz) { $gz.Dispose() }
                                if ($fsIn) { $fsIn.Dispose() }
                            }
                        } else {
                            Copy-Item -Path $kextTmp -Destination $installKext -Force
                        }
                        if ($kextArtifact.SHA256) {
                            $actualKextHash = (Get-FileHash -Path $installKext -Algorithm SHA256).Hash
                            if ($actualKextHash -ne $kextArtifact.SHA256.ToUpper()) {
                                Remove-Item -Path $installKext -Force -ErrorAction SilentlyContinue
                                throw "Checksum mismatch for signed portmaster-kext.sys"
                            }
                        }
                        $sig = Get-AuthenticodeSignature -FilePath $installKext -ErrorAction SilentlyContinue
                        if (-not $sig -or $sig.Status -ne "Valid") {
                            Remove-Item -Path $installKext -Force -ErrorAction SilentlyContinue
                            throw "Authenticode signature verification failed for portmaster-kext.sys"
                        }
                        Write-Host "[+] Downloaded and verified signed driver: $installKext" -ForegroundColor Green
                    }
                }
            } catch {
                Write-Warning "Could not fetch signed portmaster-kext.sys automatically: $($_.Exception.Message)"
            }
        }

        # Harden $DataDir ACLs using locale-independent SIDs (SYSTEM + Administrators full; Users read-only on $DataDir).
        Write-Host "[*] Locking directory ACLs on $DataDir..." -ForegroundColor Gray
        $logsDir = Join-Path $DataDir "logs"
        New-Item -ItemType Directory -Path $logsDir -Force | Out-Null
        foreach ($privSub in @("databases", "logs", "xray", "zapret")) {
            New-Item -ItemType Directory -Path (Join-Path $DataDir $privSub) -Force | Out-Null
        }
        & icacls.exe $DataDir /inheritance:r /grant "*S-1-5-18:(OI)(CI)F" /grant "*S-1-5-32-544:(OI)(CI)F" /grant "*S-1-5-32-545:(OI)(CI)RX" | Out-Null
        foreach ($privSub in @("databases", "logs", "xray", "zapret")) {
            $privPath = Join-Path $DataDir $privSub
            & icacls.exe $privPath /inheritance:r /grant "*S-1-5-18:(OI)(CI)F" /grant "*S-1-5-32-544:(OI)(CI)F" | Out-Null
        }

        # Preserve or migrate xray-rust.exe into trusted $InstallDir so upgrades never lose it.
        $installXray = Join-Path $InstallDir "xray-rust.exe"
        if (Test-Path $installXray) {
            Write-Host "[+] Preserved existing xray-rust.exe in $installXray" -ForegroundColor Green
        } else {
            $xrayCandidates = @(
                (Join-Path $currentBackup "xray-rust.exe"),
                (Join-Path $DataDir "xray\xray-rust.exe"),
                "C:\Program Files\Safing\Portmaster\xray-rust.exe"
            )
            foreach ($xc in $xrayCandidates) {
                if ((Test-Path $xc) -and ((Get-Item $xc).Length -gt 0)) {
                    Copy-Item -Path $xc -Destination $installXray -Force
                    Write-Host "[+] Migrated xray-rust.exe from $xc to $installXray" -ForegroundColor Green
                    break
                }
            }
        }

        # Register or reconfigure Windows Service with explicit trusted paths (preserve quotes around paths with spaces).
        $svcBinaryPath = "`"$InstallDir\portmaster-core.exe`" --data-dir=`"$DataDir`" --bin-dir=`"$InstallDir`" --log-dir=`"$logsDir`""
        if (-not (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue)) {
            Write-Host "[*] Service $ServiceName not found, creating Windows Service..." -ForegroundColor Gray
            New-Service -Name $ServiceName -BinaryPathName $svcBinaryPath -DisplayName "Portmaster Core" -StartupType Automatic
            $serviceRunning = $true
        } else {
            $escapedBinPath = $svcBinaryPath.Replace('"', '\"')
            & sc.exe config $ServiceName binPath= $escapedBinPath | Out-Null
            if ($LASTEXITCODE -ne 0) {
                $svcRegPath = "HKLM:\SYSTEM\CurrentControlSet\Services\$ServiceName"
                if (Test-Path $svcRegPath) {
                    Set-ItemProperty -Path $svcRegPath -Name "ImagePath" -Value $svcBinaryPath
                }
            }
        }
        # Ensure SCM automatically restarts the service on crash or RESTART_EXIT_CODE (23).
        & sc.exe failure $ServiceName reset= 60 actions= restart/2000/restart/5000/restart/10000 2>$null | Out-Null

        # Register autostart shortcut in Registry (prefer lightweight native Qt6 tray over Tauri/WebView2)
        $qtExePath = Join-Path $InstallDir "qt\portmaster-qt.exe"
        $preferredTrayExe = if ((-not $WithAngular) -and (Test-Path $qtExePath)) { $qtExePath } else { Join-Path $InstallDir "portmaster.exe" }
        $runKeyPath = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Run"
        if (Test-Path $runKeyPath) {
            try {
                $existingRun = (Get-ItemProperty -Path $runKeyPath -Name "Portmaster" -ErrorAction SilentlyContinue).Portmaster
                if ((-not $existingRun) -or ((-not $WithAngular) -and (Test-Path $qtExePath) -and ($existingRun -match 'portmaster\.exe'))) {
                    Set-ItemProperty -Path $runKeyPath -Name "Portmaster" -Value "`"$preferredTrayExe`" --background"
                }
            } catch {}
        }

        Register-PortmasterDesktopIntegration -TargetInstallDir $InstallDir -TargetDataDir $DataDir

        # Restart Portmaster Service and verify Running state
        Write-Host "[*] Starting $ServiceName service..." -ForegroundColor Gray
        try {
            Start-Service -Name $ServiceName -ErrorAction Stop
        } catch {
            Write-Error "Failed to initiate start for service '$ServiceName': $_"
            return
        }

        # Wait for service to reach Running state (up to 30 seconds)
        Write-Host "[*] Waiting for $ServiceName to reach 'Running' status..." -ForegroundColor Gray
        $sw = [System.Diagnostics.Stopwatch]::StartNew()
        $timeoutSeconds = 30
        $isRunning = $false

        while ($sw.Elapsed.TotalSeconds -lt $timeoutSeconds) {
            $status = (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue).Status
            if ($status -eq "Running") {
                $isRunning = $true
                break
            }
            Start-Sleep -Seconds 1
        }

        if (-not $isRunning) {
            $finalStatus = (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue).Status
            Write-Error "Service '$ServiceName' failed to reach 'Running' state within $timeoutSeconds seconds. Current status: $finalStatus."
            return
        }

        Write-Host "[+] Service $ServiceName is Running." -ForegroundColor Green

        # Verify API health check
        Write-Host "[*] Verifying Portmaster Core API status (http://127.0.0.1:817)..." -ForegroundColor Gray
        $apiOk = $false
        $apiSw = [System.Diagnostics.Stopwatch]::StartNew()
        while ($apiSw.Elapsed.TotalSeconds -lt 25) {
            try {
                $statusResp = Invoke-RestMethod -Uri "http://127.0.0.1:817/ping" -TimeoutSec 2 -UseBasicParsing -ErrorAction Stop
                if ($statusResp) {
                    $apiOk = $true
                    break
                }
            } catch {
                try {
                    $statusResp = Invoke-RestMethod -Uri "http://127.0.0.1:817/api/v1/ping" -TimeoutSec 2 -UseBasicParsing -ErrorAction Stop
                    if ($statusResp) {
                        $apiOk = $true
                        break
                    }
                } catch {
                    Start-Sleep -Seconds 1
                }
            }
        }

        if ($apiOk -and (Test-Path -LiteralPath (Join-Path $currentBackup ".pm-snapshot"))) {
            Get-ChildItem -LiteralPath $BackupDir -Directory | Where-Object {
                $_.Name -match '^\d{8}-\d{6}$' -and $_.FullName -ne $currentBackup -and
                -not ($_.Attributes -band [IO.FileAttributes]::ReparsePoint) -and
                (Test-Path -LiteralPath (Join-Path $_.FullName ".pm-snapshot") -PathType Leaf) -and
                (Test-Path -LiteralPath (Join-Path $_.FullName "portmaster-core.exe") -PathType Leaf)
            } | Sort-Object Name -Descending | Select-Object -Skip ($KeepBackups - 1) | ForEach-Object {
                Remove-Item -LiteralPath $_.FullName -Recurse -Force -ErrorAction Continue
            }
        }
        if ($apiOk) {
            Write-Host "[+] API is responsive and ready on http://127.0.0.1:817" -ForegroundColor Green
        } else {
            Write-Host "[!] API is still initializing; background workers are running." -ForegroundColor Yellow
        }

        $launchExe = if ((-not $WithAngular) -and (Test-Path $qtExePath)) {
            $qtExePath
        } elseif ($capturedTrayPaths.Count -gt 0 -and (Test-Path $capturedTrayPaths[0])) {
            $capturedTrayPaths[0]
        } else {
            Join-Path $InstallDir "portmaster.exe"
        }
        if (($hasApp -or (Test-Path $qtExePath)) -and (Test-Path $launchExe)) {
            Write-Host "[*] Starting Portmaster tray UI ($launchExe)..." -ForegroundColor Gray
            # Launch via a temporary non-elevated scheduled task so the desktop UI does not inherit admin tokens.
            $trayLaunched = $false
            $taskCreated = $false
            $taskName = "PortmasterTrayLaunch-" + [System.Guid]::NewGuid().ToString("N").Substring(0, 8)
            $prevEap = $ErrorActionPreference
            try {
                $ErrorActionPreference = "Continue"
                $currentUser = [System.Security.Principal.WindowsIdentity]::GetCurrent().Name
                $taskCmd = "`"$launchExe`" --background --with-prompts --with-notifications"
                & schtasks.exe /Create /TN $taskName /TR $taskCmd /SC ONCE /ST 00:00 /RU $currentUser /IT /RL LIMITED /F 2>$null | Out-Null
                if ($LASTEXITCODE -eq 0) {
                    $taskCreated = $true
                    & schtasks.exe /Run /TN $taskName 2>$null | Out-Null
                    if ($LASTEXITCODE -eq 0) {
                        $trayLaunched = $true
                    }
                }
            } catch {
                $trayLaunched = $false
            } finally {
                if ($taskCreated) {
                    try {
                        & schtasks.exe /Delete /TN $taskName /F 2>$null | Out-Null
                    } catch {}
                }
                $ErrorActionPreference = $prevEap
            }
            if (-not $trayLaunched) {
                Start-Process -FilePath $launchExe -ArgumentList "--background", "--with-prompts", "--with-notifications"
            }
        }

        Write-Host ""
        Write-Host "==========================================================" -ForegroundColor Green
        Write-Host " [+] Portmaster Windows patched successfully!" -ForegroundColor Green
        Write-Host "     Service: $ServiceName (Running)" -ForegroundColor Green
        Write-Host "     Core: $binName ($InstallDir\portmaster-core.exe)" -ForegroundColor Green
        Write-Host "     Tray: $InstallDir\portmaster.exe (SHA256: $trayHash)" -ForegroundColor Green
        if (Test-Path (Join-Path $InstallDir "qt\portmaster-qt.exe")) {
            Write-Host "     QtUI: $InstallDir\qt\portmaster-qt.exe" -ForegroundColor Green
        }
        if ($hasUi) { Write-Host "     UI:   $InstallDir\portmaster.zip" -ForegroundColor Green }
        Write-Host "     Backup saved in: $currentBackup" -ForegroundColor Green
        Write-Host "==========================================================" -ForegroundColor Green
    } finally {
        Remove-Item -Path $tempDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Invoke-PortmasterPatch @args
