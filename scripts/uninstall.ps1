# Clean per-user Aries uninstaller
param(
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA "Programs\Aries"),
    [switch]$RemoveUserData
)
$ErrorActionPreference = "Stop"

Get-Process -Name "aries" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue

$shortcutPath = Join-Path ([Environment]::GetFolderPath("Programs")) "Aries.lnk"
if (Test-Path $shortcutPath) {
    Remove-Item -Path $shortcutPath -Force
}

if (Test-Path $InstallDir) {
    Remove-Item -Path $InstallDir -Recurse -Force
    Write-Host "Removed $InstallDir"
}

if ($RemoveUserData) {
    $dataDir = Join-Path $env:LOCALAPPDATA "Aries"
    if (Test-Path $dataDir) {
        Remove-Item -Path $dataDir -Recurse -Force
        Write-Host "Removed user data at $dataDir"
    }
}
Write-Host "Aries uninstalled cleanly."
