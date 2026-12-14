<#
.SYNOPSIS
    Removes the native opencode-keepr install.
.DESCRIPTION
    Stops the background workers, removes the sign-in tasks, removes the
    opencode-keepr command shims, PATH entry, shortcuts and the Apps &
    features entry, asks OpenCode Desktop to drop the wordmark/limit patch,
    then deletes the data folder. Use -KeepData to keep the settings and logs
    as well, or -KeepDesktopLook to leave the Desktop patch in place.
#>
[CmdletBinding()]
param(
    # Data/bin folder. Defaults to %LOCALAPPDATA%\opencode-keepr.
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA "opencode-keepr"),
    # Keep settings, logs and the data folder.
    [switch]$KeepData,
    # Do not remove the Desktop wordmark / free-limit patch.
    [switch]$KeepDesktopLook
)

$ErrorActionPreference = "Stop"

$BinDir = Join-Path $InstallDir "bin"
$Exe = Join-Path $BinDir "opencode-keepr.exe"
$Tasks = @("opencode-keepr-Keeper", "opencode-keepr-Guard")

function Say([string]$Msg) { Write-Host "  $Msg" }
function Ok([string]$Msg) { Write-Host "  [OK] $Msg" -ForegroundColor Green }
function Warn([string]$Msg) { Write-Host "  [!]  $Msg" -ForegroundColor Yellow }

Write-Host ""
Write-Host "  ==================================================="
Write-Host "  opencode-keepr (native)  -  uninstall"
Write-Host "  ==================================================="
Write-Host ""

# ---------------------------------------------------------------- Stop tasks
foreach ($name in $Tasks) {
    Stop-ScheduledTask -TaskName $name -ErrorAction SilentlyContinue
    Unregister-ScheduledTask -TaskName $name -Confirm:$false -ErrorAction SilentlyContinue
}
Ok "sign-in tasks removed"

# ---------------------------------------------------------------- Stop processes
$Stopped = 0
$normalizedBin = [System.IO.Path]::GetFullPath($BinDir).TrimEnd("\")
$targetExe = "$normalizedBin\opencode-keepr.exe"
Get-CimInstance Win32_Process -Filter "Name = 'opencode-keepr.exe'" -ErrorAction SilentlyContinue |
    Where-Object {
        $_.ProcessId -ne $PID -and
        $_.ExecutablePath -and
        ([System.IO.Path]::GetFullPath($_.ExecutablePath).TrimEnd("\") -ieq $targetExe)
    } |
    ForEach-Object {
        Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue
        $Stopped++
    }
if ($Stopped -gt 0) {
    Ok "stopped $Stopped background process(es)"
} else {
    Say "no background processes were running"
}

# ---------------------------------------------------------------- Restore Desktop
if (-not $KeepDesktopLook -and (Test-Path $Exe)) {
    try {
        & $Exe --desktop-restore
    } catch {
        Warn "could not restore the OpenCode Desktop look: $_"
    }
}

# ---------------------------------------------------------------- PATH
$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
if ($UserPath) {
    $remove = @($BinDir)
    $Parts = $UserPath -split ";" | Where-Object {
        if (-not $_) { return $false }
        $part = $_.TrimEnd("\")
        foreach ($item in $remove) {
            if ($part -ieq $item.TrimEnd("\")) { return $false }
        }
        return $true
    }
    [Environment]::SetEnvironmentVariable("Path", ($Parts -join ";"), "User")
    $env:PATH = ($env:PATH -split ";" | Where-Object {
        if (-not $_) { return $false }
        $part = $_.TrimEnd("\")
        foreach ($item in $remove) {
            if ($part -ieq $item.TrimEnd("\")) { return $false }
        }
        return $true
    }) -join ";"
    Ok "user PATH cleaned"
}

# ---------------------------------------------------------------- Shortcuts & uninstall entry
$StartMenuShortcut = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\opencode-keepr.lnk"
$DesktopShortcut = Join-Path ([Environment]::GetFolderPath('Desktop')) "opencode-keepr.lnk"
foreach ($shortcut in @($StartMenuShortcut, $DesktopShortcut)) {
    Remove-Item -Path $shortcut -Force -ErrorAction SilentlyContinue
}
Remove-Item -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\opencode-keepr" -Recurse -Force -ErrorAction SilentlyContinue
Remove-Item -Path (Join-Path $InstallDir "uninstall.ps1") -Force -ErrorAction SilentlyContinue
Ok "shortcuts and uninstall entry removed"

# ---------------------------------------------------------------- Delete install
Remove-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name "opencode-keepr" -ErrorAction SilentlyContinue

if ($KeepData) {
    # Remove only the executable and shims, keep settings, logs and backups.
    Get-ChildItem -Path $BinDir -File -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue
    Remove-Item -Path $BinDir -Force -Recurse -ErrorAction SilentlyContinue
    Ok "kept data in $InstallDir"
} else {
    if (Test-Path $InstallDir) {
        Remove-Item -Path $InstallDir -Recurse -Force
        Ok "removed $InstallDir"
    } else {
        Say "nothing to remove at $InstallDir"
    }
}

Write-Host ""
Write-Host "  OpenCode itself, your projects and chats were not touched."
Write-Host ""
