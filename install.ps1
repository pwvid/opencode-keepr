<#
.SYNOPSIS
    Installs the native opencode-keepr binary and its command shims.
.DESCRIPTION
    Copies the release binary to %LOCALAPPDATA%\opencode-keepr\bin, writes the
    opencode / opencode-keepr command shims, prepends that folder to the user
    PATH and registers the opencode-keepr-Keeper / opencode-keepr-Guard sign-in
    tasks against the installed copy.

    Run this from the repository root after `cargo build --release`, or let it
    build.
#>
[CmdletBinding()]
param(
    # Binary to install. Defaults to this folder's target\release\opencode-keepr.exe.
    [string]$Source = "",
    # Data/bin folder. Defaults to %LOCALAPPDATA%\opencode-keepr.
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA "opencode-keepr"),
    # Fail instead of running cargo when the binary is missing.
    [switch]$SkipBuild,
    # Do not register or start the sign-in tasks (for smoke tests).
    [switch]$NoTasks,
    # Do not change the user PATH (for smoke tests).
    [switch]$NoPath,
    # Register tasks but do not start them now.
    [switch]$NoStart,
    # Do not stop a running app or workers before copying.
    [switch]$NoStop,
    # Open the window when the install finishes.
    [switch]$Launch
)

$ErrorActionPreference = "Stop"

$Root = $PSScriptRoot
if (-not $Root) {
    if ($MyInvocation.MyCommand.Path) {
        $Root = Split-Path -Parent $MyInvocation.MyCommand.Path
    } else {
        $Root = (Get-Location).Path
    }
}
if (-not (Test-Path (Join-Path $Root "Cargo.toml"))) {
    throw "install.ps1 must sit next to Cargo.toml"
}

$BinDest = Join-Path $InstallDir "bin"
$ExeDest = Join-Path $BinDest "opencode-keepr.exe"
$TaskKeeper = "opencode-keepr-Keeper"
$TaskGuard = "opencode-keepr-Guard"

function Say([string]$Msg) { Write-Host "  $Msg" }
function Ok([string]$Msg) { Write-Host "  [OK] $Msg" -ForegroundColor Green }
function Warn([string]$Msg) { Write-Host "  [!]  $Msg" -ForegroundColor Yellow }
function Die([string]$Msg) { Write-Host "  [X]  $Msg" -ForegroundColor Red; exit 1 }

Write-Host ""
Write-Host "  ==================================================="
Write-Host "  opencode-keepr (native)"
Write-Host "  ==================================================="
Write-Host ""

# ---------------------------------------------------------------- Build
if (-not $Source) {
    $Source = Join-Path $Root "target\release\opencode-keepr.exe"
}
if (-not (Test-Path $Source)) {
    if ($SkipBuild) {
        Die "binary not found: $Source (run cargo build --release first)"
    }
    $Cargo = Get-Command cargo.exe -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $Cargo) {
        Die "cargo.exe not found - install Rust from https://rustup.rs/ or pass -Source"
    }
    Say "building release binary..."
    Push-Location $Root
    try {
        & $Cargo.Source build --release
        if ($LASTEXITCODE -ne 0) { Die "cargo build failed with exit code $LASTEXITCODE" }
    } finally {
        Pop-Location
    }
}
if (-not (Test-Path $Source)) { Die "binary not found: $Source" }
$Source = (Resolve-Path $Source).Path
Ok "binary: $Source"

# ---------------------------------------------------------------- Stop existing workers
if (-not $NoStop) {
    foreach ($tn in @($TaskKeeper, $TaskGuard)) {
        Stop-ScheduledTask -TaskName $tn -ErrorAction SilentlyContinue
    }
    # Old builds may have added a Run entry; this app uses scheduled tasks only.
    Remove-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name "opencode-keepr" -ErrorAction SilentlyContinue

    $Stopped = 0
    # A previous native GUI/worker must stop too: Windows locks a running exe
    # and the copy below would fail.
    Get-CimInstance Win32_Process -Filter "Name = 'opencode-keepr.exe'" -ErrorAction SilentlyContinue |
        Where-Object { $_.ProcessId -ne $PID } |
        ForEach-Object {
            Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue
            $Stopped++
        }
    if ($Stopped -gt 0) {
        Ok "stopped $Stopped existing opencode-keepr process(es)"
    } else {
        Say "no existing opencode-keepr processes were running"
    }
}

# ---------------------------------------------------------------- Copy the binary
New-Item -ItemType Directory -Force -Path $BinDest | Out-Null
if ([System.IO.Path]::GetFullPath($Source) -ieq [System.IO.Path]::GetFullPath($ExeDest)) {
    Say "binary is already in place: $ExeDest"
} else {
    Copy-Item -Path $Source -Destination $ExeDest -Force
}
Ok "installed: $ExeDest"

# ---------------------------------------------------------------- Command shims
$Wrappers = [ordered]@{
    "opencode.cmd"              = "@echo off`r`n`"%~dp0opencode-keepr.exe`" --lane %*`r`nexit /b %ERRORLEVEL%`r`n"
    "opencode-desktop.cmd"      = "@echo off`r`nstart `"`" `"%~dp0opencode-keepr.exe`" --lane --ouc-desktop %*`r`n"
    "opencode-keepr.cmd"        = "@echo off`r`nstart `"`" `"%~dp0opencode-keepr.exe`" %*`r`n"
    "opencode-keepr-hop.cmd"    = "@echo off`r`n`"%~dp0opencode-keepr.exe`" --hop %*`r`nexit /b %ERRORLEVEL%`r`n"
    "opencode-keepr-doctor.cmd" = "@echo off`r`n`"%~dp0opencode-keepr.exe`" --doctor %*`r`nexit /b %ERRORLEVEL%`r`n"
    "opencode-keepr-keeper.cmd" = "@echo off`r`n`"%~dp0opencode-keepr.exe`" --worker keeper %*`r`nexit /b %ERRORLEVEL%`r`n"
    "opencode-keepr-guard.cmd"  = "@echo off`r`n`"%~dp0opencode-keepr.exe`" --worker guard %*`r`nexit /b %ERRORLEVEL%`r`n"
}
foreach ($kv in $Wrappers.GetEnumerator()) {
    Set-Content -Path (Join-Path $BinDest $kv.Key) -Value $kv.Value -Encoding ASCII -NoNewline
}
Ok "command shims written to $BinDest"

# ---------------------------------------------------------------- User PATH
if (-not $NoPath) {
    $UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
    $Parts = @()
    if ($UserPath) {
        $Parts = $UserPath -split ";" | Where-Object {
            $_ -and
            ($_.TrimEnd("\") -ine $BinDest.TrimEnd("\"))
        }
    }
    $NewUserPath = (@($BinDest) + $Parts) -join ";"
    [Environment]::SetEnvironmentVariable("Path", $NewUserPath, "User")
    $env:PATH = "$BinDest;" + (($env:PATH -split ";" | Where-Object {
        $_ -and ($_.TrimEnd("\") -ine $BinDest.TrimEnd("\"))
    }) -join ";")
    # Tell already-open Explorer/new terminals that PATH changed.
    try {
        Add-Type -Namespace Win32 -Name NativeMethods -MemberDefinition '[DllImport("user32.dll", SetLastError=true, CharSet=CharSet.Auto)] public static extern IntPtr SendMessageTimeout(IntPtr hWnd, uint Msg, UIntPtr wParam, string lParam, uint fuFlags, uint uTimeout, out UIntPtr lpdwResult);' -ErrorAction SilentlyContinue
        $res = [UIntPtr]::Zero
        [Win32.NativeMethods]::SendMessageTimeout([IntPtr]0xffff, 0x001A, [UIntPtr]::Zero, "Environment", 2, 2000, [ref]$res) | Out-Null
    } catch {}
    Ok "User PATH updated (prepended $BinDest)"
}

# ---------------------------------------------------------------- Sign-in tasks
if (-not $NoTasks) {
    $Trigger = New-ScheduledTaskTrigger -AtLogOn -User "$env:USERDOMAIN\$env:USERNAME"
    $Settings = New-ScheduledTaskSettingsSet `
        -AllowStartIfOnBatteries `
        -DontStopIfGoingOnBatteries `
        -StartWhenAvailable `
        -ExecutionTimeLimit (New-TimeSpan -Seconds 0) `
        -RestartCount 3 `
        -RestartInterval (New-TimeSpan -Minutes 1) `
        -MultipleInstances IgnoreNew

    $Registered = @()
    foreach ($item in @(
        @{ Name = $TaskKeeper; Role = "keeper"; Desc = "opencode-keepr - keeps WARP and the local proxy running" },
        @{ Name = $TaskGuard;  Role = "guard";  Desc = "opencode-keepr - new IP when OpenCode hits the free limit" }
    )) {
        try {
            $Action = New-ScheduledTaskAction -Execute $ExeDest -Argument "--worker $($item.Role)"
            Unregister-ScheduledTask -TaskName $item.Name -Confirm:$false -ErrorAction SilentlyContinue
            Register-ScheduledTask -TaskName $item.Name -Action $Action -Trigger $Trigger `
                -Settings $Settings -Description $item.Desc -ErrorAction Stop | Out-Null
            $Registered += $item.Name
        } catch {
            Warn "couldn't register $($item.Name): $_"
        }
    }
    if ($Registered.Count -eq 2) {
        Ok "sign-in tasks registered ($TaskKeeper, $TaskGuard)"
    }
    if (-not $NoStart) {
        foreach ($name in $Registered) {
            Start-ScheduledTask -TaskName $name -ErrorAction SilentlyContinue
        }
        if ($Registered.Count -gt 0) { Ok "background protection started" }
    }
}

# ---------------------------------------------------------------- Shortcuts & uninstall entry
try {
    Copy-Item -Path (Join-Path $Root "uninstall.ps1") -Destination (Join-Path $InstallDir "uninstall.ps1") -Force
} catch {
    Warn "couldn't copy uninstall.ps1: $_"
}

$Shell = $null
try { $Shell = New-Object -ComObject WScript.Shell } catch {}
function New-AppShortcut([string]$Path, [string]$Target) {
    if ($Shell) {
        $shortcut = $Shell.CreateShortcut($Path)
        $shortcut.TargetPath = $Target
        $shortcut.WorkingDirectory = $BinDest
        $shortcut.IconLocation = "$ExeDest,0"
        $shortcut.Description = "opencode-keepr"
        $shortcut.Save()
    }
}
foreach ($dir in @(
    (Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"),
    [Environment]::GetFolderPath('Desktop')
)) {
    try {
        New-AppShortcut -Path (Join-Path $dir "opencode-keepr.lnk") -Target $ExeDest
    } catch {
        Warn "couldn't create shortcut in $dir`: $_"
    }
}
if ($Shell) { Ok "shortcuts created (Start Menu, Desktop)" }

try {
    $uninstallKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\opencode-keepr"
    New-Item -Path $uninstallKey -Force | Out-Null
    $version = (Get-Item $ExeDest).VersionInfo.FileVersion
    if (-not $version) { $version = "" }
    New-ItemProperty -Path $uninstallKey -Name DisplayName -Value "opencode-keepr" -PropertyType String -Force | Out-Null
    New-ItemProperty -Path $uninstallKey -Name DisplayVersion -Value $version -PropertyType String -Force | Out-Null
    New-ItemProperty -Path $uninstallKey -Name Publisher -Value "pwvid" -PropertyType String -Force | Out-Null
    New-ItemProperty -Path $uninstallKey -Name InstallLocation -Value $InstallDir -PropertyType String -Force | Out-Null
    New-ItemProperty -Path $uninstallKey -Name DisplayIcon -Value "$ExeDest,0" -PropertyType String -Force | Out-Null
    New-ItemProperty -Path $uninstallKey -Name UninstallString -Value "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$InstallDir\uninstall.ps1`"" -PropertyType String -Force | Out-Null
    New-ItemProperty -Path $uninstallKey -Name NoModify -Value 1 -PropertyType DWord -Force | Out-Null
    New-ItemProperty -Path $uninstallKey -Name NoRepair -Value 1 -PropertyType DWord -Force | Out-Null
    Ok "uninstall entry registered (Apps & features)"
} catch {
    Warn "couldn't register the uninstall entry: $_"
}

# ---------------------------------------------------------------- Doctor
& $ExeDest --doctor

if ($Launch) {
    Start-Process -FilePath $ExeDest
}

Write-Host ""
Write-Host "  Open a NEW terminal window and run:  opencode"
Write-Host "  Open the app:  opencode-keepr    New IP now:  opencode-keepr-hop    Health check:  opencode-keepr-doctor"
Write-Host ""
