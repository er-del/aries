# Package a portable Windows x64 release ZIP + SHA-256 checksums for Aries.
# Does NOT publish any release or modify GitHub settings.
param(
    [string]$Version = "",
    [string]$TargetDir = $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $PSScriptRoot "..\target" }),
    [string]$ProfileDir = "release",
    [string]$OutDir = (Join-Path $PSScriptRoot "..\dist")
)
$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path

if (-not $Version) {
    $cargoToml = Get-Content (Join-Path $RepoRoot "Cargo.toml") -Raw
    if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw "Could not read version from Cargo.toml"
    }
}

$ExePath = Join-Path (Join-Path $TargetDir $ProfileDir) "aries.exe"
if (-not (Test-Path $ExePath)) {
    throw "Release binary not found at $ExePath. Run 'cargo build --release' first."
}

$PackageName = "Aries-$Version-windows-x64"
$StageDir = Join-Path $OutDir $PackageName
$ZipPath = Join-Path $OutDir "$PackageName.zip"

if (Test-Path $StageDir) {
    Remove-Item -Path $StageDir -Recurse -Force
}
if (Test-Path $ZipPath) {
    Remove-Item -Path $ZipPath -Force
}
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

# Copy executable and required legal/user files (never .env, logs, or secrets).
Copy-Item -Path $ExePath -Destination (Join-Path $StageDir "aries.exe") -Force
foreach ($doc in @("README.md", "LICENSE-MIT", "LICENSE-APACHE", "THIRD_PARTY_NOTICES.md", "CHANGELOG.md", "aries.example.toml")) {
    $src = Join-Path $RepoRoot $doc
    if (-not (Test-Path $src)) {
        throw "Required release file missing: $src"
    }
    Copy-Item -Path $src -Destination (Join-Path $StageDir $doc) -Force
}

$InstallTxt = @"
Aries $Version — Portable Windows 11 (x64)
=========================================

Quick start (no administrator rights required):
1. Extract this folder anywhere writable (for example: %LOCALAPPDATA%\Programs\Aries).
2. Double-click or run in PowerShell:
     .\aries.exe ui
3. First run opens Setup:
   - Choose an AI provider (or use local Ollama / LM Studio).
   - API keys are stored in Windows Credential Manager (never commit or share keys).
   - Permission mode always starts in Ask mode (safe default).
4. Optional readiness check:
     .\aries.exe doctor --json
5. Optional MCP config for coding agents:
     .\aries.exe mcp --print-config

Global hotkeys:
- Alt+A      : Open / focus floating Pill command bar
- Alt+S      : Stop active task (Ctrl+Alt+S also detected)
- Alt+Space  : Toggle microphone
- Esc        : Stop / deny / collapse Panel -> Pill -> Orb
- F8         : Interrupt active action

Licensing & notices:
- Original Aries code & vector assets: MIT OR Apache-2.0 (see LICENSE-MIT & LICENSE-APACHE).
- Third-party attributions & Slint license terms: see THIRD_PARTY_NOTICES.md.

Verify download integrity:
  Get-FileHash .\aries.exe -Algorithm SHA256
  Compare with Aries-$Version-windows-x64.zip.sha256 / aries.exe.sha256.
"@
Set-Content -Path (Join-Path $StageDir "INSTALL.txt") -Value $InstallTxt -Encoding UTF8

# Generate SHA-256 for executable before zipping.
$ExeHash = (Get-FileHash -Path (Join-Path $StageDir "aries.exe") -Algorithm SHA256).Hash.ToLowerInvariant()
Set-Content -Path (Join-Path $OutDir "aries.exe.sha256") -Value "$ExeHash  aries.exe" -Encoding ASCII

# Create portable ZIP.
Compress-Archive -Path $StageDir -DestinationPath $ZipPath -CompressionLevel Optimal
$ZipHash = (Get-FileHash -Path $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
Set-Content -Path (Join-Path $OutDir "$PackageName.zip.sha256") -Value "$ZipHash  $PackageName.zip" -Encoding ASCII

# Remove staging directory so OutDir holds only distributable artifacts.
Remove-Item -Path $StageDir -Recurse -Force

Write-Host "Packaged: $ZipPath"
Write-Host "ZIP SHA-256: $ZipHash"
Write-Host "EXE SHA-256: $ExeHash"
