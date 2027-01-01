# Per-user Aries installer (no administrator rights required)
param(
    [string]$SourceExe = (Join-Path $PSScriptRoot "..\target\release\aries.exe"),
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA "Programs\Aries")
)
$ErrorActionPreference = "Stop"

if (-not (Test-Path $SourceExe)) {
    throw "Source binary not found at $SourceExe. Run 'cargo build --release' first."
}

New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
Copy-Item -Path $SourceExe -Destination (Join-Path $InstallDir "aries.exe") -Force
foreach ($doc in @("LICENSE-MIT", "LICENSE-APACHE", "THIRD_PARTY_NOTICES.md", "README.md", "CHANGELOG.md", "aries.example.toml")) {
    $src = Join-Path $PSScriptRoot "..\$doc"
    if (Test-Path $src) {
        Copy-Item -Path $src -Destination (Join-Path $InstallDir $doc) -Force
    }
}

$wsh = New-Object -ComObject WScript.Shell
$shortcutPath = Join-Path ([Environment]::GetFolderPath("Programs")) "Aries.lnk"
$sc = $wsh.CreateShortcut($shortcutPath)
$sc.TargetPath = Join-Path $InstallDir "aries.exe"
$sc.Arguments = "ui"
$sc.WorkingDirectory = $InstallDir
$sc.Save()

Write-Host "Installed Aries to $InstallDir (no admin rights used)."
