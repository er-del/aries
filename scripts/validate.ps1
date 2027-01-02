# Local validation cache. PowerShell 7, Git and the Rust toolchain are required.
# Usage: pwsh -File scripts/validate.ps1 [-Check fmt,clippy,test,build] [-Force]
# -SelfCheck checks key construction in memory without invoking tools.
param(
    [ValidateSet('fmt', 'clippy', 'test', 'build')]
    [string[]]$Check = @('fmt', 'clippy', 'test', 'build'),
    [ValidateRange(1, 2)]
    [int]$TestJobs = 2,
    [switch]$Force,
    [switch]$SelfCheck
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
if ($PSVersionTable.PSVersion.Major -lt 7) { throw 'PowerShell 7 or newer is required.' }

function Add-Field {
    param([System.Security.Cryptography.IncrementalHash]$Hash, [string]$Value)
    $bytes = [Text.Encoding]::UTF8.GetBytes($Value)
    $Hash.AppendData([BitConverter]::GetBytes([long]$bytes.Length))
    $Hash.AppendData($bytes)
}

function New-Digest {
    [Security.Cryptography.IncrementalHash]::CreateHash([Security.Cryptography.HashAlgorithmName]::SHA256)
}

function Finish-Digest {
    param([System.Security.Cryptography.IncrementalHash]$Hash)
    [Convert]::ToHexString($Hash.GetHashAndReset()).ToLowerInvariant()
}

function Get-FieldsHash {
    param([string[]]$Fields)
    $hash = New-Digest
    try {
        foreach ($field in $Fields) { Add-Field $hash $field }
        Finish-Digest $hash
    } finally { $hash.Dispose() }
}

function Get-CheckKey {
    param([string]$Inputs, [string]$Name, [string[]]$Command)
    Get-FieldsHash (@('aries-validation-v2', $Inputs, $Name) + $Command)
}

if ($SelfCheck) {
    $a = Get-CheckKey 'input-a' 'test' @('cargo', 'test')
    if ($a -ne (Get-CheckKey 'input-a' 'test' @('cargo', 'test')) -or
        $a -eq (Get-CheckKey 'input-b' 'test' @('cargo', 'test')) -or
        $a -eq (Get-CheckKey 'input-a' 'build' @('cargo', 'test')) -or
        $a -eq (Get-CheckKey 'input-a' 'test' @('cargo', 'test', '-j', '2')) -or
        (Get-FieldsHash @('ab', 'c')) -eq (Get-FieldsHash @('a', 'bc'))) {
        throw 'Validation key self-check failed.'
    }
    Write-Host 'Validation key self-check passed.'
    return
}

$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$repoPrefix = $repo.TrimEnd([IO.Path]::DirectorySeparatorChar) + [IO.Path]::DirectorySeparatorChar
$commands = @{
    fmt = @('fmt', '--all', '--', '--check')
    clippy = @('clippy', '--all-targets', '-j', '2', '--', '-D', 'warnings')
    test = @('test', '--no-fail-fast', '-j', [string]$TestJobs)
    build = @('build', '--release', '-j', '2')
}
$git = (Get-Command git -CommandType Application | Select-Object -First 1).Source
$cargo = (Get-Command cargo -CommandType Application | Select-Object -First 1).Source

# Read Git without index refreshes, shell quoting, or recording stderr.
function Read-Git {
    param([string[]]$Arguments)
    $info = [Diagnostics.ProcessStartInfo]::new($git)
    $info.WorkingDirectory = $repo
    $info.UseShellExecute = $false
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.StandardOutputEncoding = [Text.Encoding]::UTF8
    $info.Environment['GIT_OPTIONAL_LOCKS'] = '0'
    foreach ($arg in $Arguments) { $info.ArgumentList.Add($arg) }
    $process = [Diagnostics.Process]::Start($info)
    try {
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        $process.WaitForExit()
        $output = $stdout.GetAwaiter().GetResult()
        $null = $stderr.GetAwaiter().GetResult()
        if ($process.ExitCode -ne 0) { throw 'Could not read Git inventory.' }
        $output
    } finally { $process.Dispose() }
}

# Reject links in every existing component, including external config/cache paths.
function Assert-PlainPath {
    param([string]$Path)
    $current = [IO.Path]::GetFullPath($Path)
    while ($current) {
        if (Test-Path -LiteralPath $current) {
            $item = Get-Item -LiteralPath $current -Force
            if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
                throw 'Linked paths cannot be used for validation caching.'
            }
        }
        $parent = [IO.Path]::GetDirectoryName($current)
        if ($parent -eq $current) { break }
        $current = $parent
    }
}

function Test-RelevantPath {
    param([string]$Path)
    # Never read sensitive files, including tracked ones.
    if ($Path -match '(^|/)(\.git|target|dist|node_modules|\.worktrees|reference|\.agents|\.codex|\.aws)(/|$)') { return $false }
    if ($Path -match '(^|/)(\.env(?:\..*)?|credentials|secrets?|id_rsa|id_ed25519)(/|$)' -or
        $Path -match '(^|/)(credentials|secrets?)\.(json|toml|txt|yaml|yml)$' -or
        $Path -match '(\.local\.(toml|json)|runtime\.toml|\.(key|pem|pfx|p12|kdbx))$') { return $false }
    if ($Path -match '^docs/.*\.md$' -or
        ($Path -notmatch '/' -and $Path -match '\.md$')) { return $false }
    return $true
}

function Get-RepoPath {
    param([string]$Relative)
    if ([IO.Path]::IsPathRooted($Relative) -or $Relative.Contains('\') -or
        $Relative -match '(^|/)\.\.?(/|$)' -or $Relative.Contains(':')) { throw 'Unsafe Git path.' }
    $path = [IO.Path]::GetFullPath((Join-Path $repo $Relative))
    if (-not $path.StartsWith($repoPrefix, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Git path is outside the checkout.'
    }
    Assert-PlainPath $path
    $path
}

# Exclude generated trees before asking Git to enumerate untracked files.
$pathspec = @('.')
foreach ($dir in @('.worktrees', 'target', 'dist', 'node_modules', 'reference', '.agents', '.codex', '.aws',
        'release', 'releases', 'logs', '.vscode', '.idea', '__pycache__', 'marketing')) {
    $pathspec += ":(exclude,glob)$dir/**"
    $pathspec += ":(exclude,glob)**/$dir/**"
}
$pathspec += @(':(exclude,glob)**/.env*', ':(exclude,glob)**/*.key',
    ':(exclude,glob)**/*.pem', ':(exclude,glob)**/*.pfx', ':(exclude,glob)**/*.p12',
    ':(exclude,glob)**/*.local.toml', ':(exclude,glob)**/*.local.json',
    ':(exclude,glob)**/*runtime.toml', ':(exclude,glob)**/docs/screenshots/**')

function Get-ToolInfo {
    $versions = @{}
    $identity = New-Digest
    try {
        foreach ($tool in @('cargo', 'rustc', 'rustfmt', 'clippy-driver')) {
            $app = (Get-Command $tool -CommandType Application | Select-Object -First 1).Source
            $output = & $app --version 2>&1
            if ($LASTEXITCODE -ne 0) { throw 'Could not identify the Rust toolchain.' }
            $text = $output -join [Environment]::NewLine
            Add-Field $identity $tool
            Add-Field $identity $app
            Add-Field $identity $text
            # Store only a version token, never arbitrary tool output.
            if ($text -match '\b\d+\.\d+\.\d+(?:[-+][A-Za-z0-9.-]+)?') {
                $versions[$tool] = $Matches[0]
            } else { throw 'Unrecognized Rust tool version.' }
        }
        $verbose = & (Get-Command rustc -CommandType Application | Select-Object -First 1).Source -vV 2>&1
        if ($LASTEXITCODE -ne 0) { throw 'Could not identify the Rust host.' }
        $verboseText = $verbose -join [Environment]::NewLine
        Add-Field $identity $verboseText
        $hostTriple = if ($verboseText -match '(?m)^host: ([A-Za-z0-9_.-]+)\s*$') { $Matches[1] } else { 'unknown' }
        $runner = $cargo
        $wrapper = $false
        $versions['rtk'] = 'unavailable'
        $rtk = Get-Command rtk -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($rtk) {
            try {
                $rtkPath = $rtk.Source
                $rtkItem = Get-Item -LiteralPath $rtkPath
                if ($rtkItem.LinkType -eq 'SymbolicLink' -and $rtkItem.Target) {
                    $rtkPath = $rtkItem.Target
                }
                $output = & $rtkPath --version 2>&1
                if ($LASTEXITCODE -eq 0) {
                    $runner = $rtkPath
                    $wrapper = $true
                    $versions['rtk'] = if (($output -join ' ') -match '\b\d+\.\d+\.\d+(?:[-+][A-Za-z0-9.-]+)?') {
                        $Matches[0]
                    } else { 'unrecognized' }
                    Add-Field $identity $runner
                    Add-Field $identity ($output -join [Environment]::NewLine)
                }
            } catch { $wrapper = $false; $runner = $cargo }
        }
        if (-not $wrapper) { Add-Field $identity 'direct cargo' }
        @{
            Versions = $versions
            Host = $hostTriple
            Identity = Finish-Digest $identity
            Runner = $runner
            Wrapper = $wrapper
        }
    } finally { $identity.Dispose() }
}

function Get-EnvironmentHash {
    $hash = New-Digest
    try {
        $vars = [Environment]::GetEnvironmentVariables()
        [string[]]$names = @($vars.Keys | Where-Object {
            $_ -match '^(CARGO|RUST|CLIPPY|ARIES|CC|CXX|CFLAGS|CXXFLAGS|LDFLAGS|VSCMD|VCTOOLS|WINDOWSSDK|LLVM)' -or
            $_ -match '^(PATH|PATHEXT|INCLUDE|LIB|LIBPATH|HOME|USERPROFILE|TEMP|TMP|CI|LOCALAPPDATA|APPDATA|PROGRAMFILES|SYSTEMROOT)$'
        })
        [Array]::Sort($names, [StringComparer]::Ordinal)
        foreach ($name in $names) {
            Add-Field $hash $name
            Add-Field $hash ([string]$vars[$name])
        }
        Finish-Digest $hash
    } finally { $hash.Dispose() }
}

function Get-Snapshot {
    param($Tools)
    $revision = (Read-Git @('rev-parse', '--verify', 'HEAD')).Trim()
    if ($revision -notmatch '^(?:[0-9a-f]{40}|[0-9a-f]{64})$') { throw 'Unrecognized Git revision.' }
    $envHash = Get-EnvironmentHash
    $hash = New-Digest
    try {
        foreach ($field in @($repo, $envHash, $Tools.Identity,
            [Environment]::OSVersion.Version.ToString(),
            [Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString(),
            [Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture.ToString())) {
            Add-Field $hash $field
        }
        $inventory = Read-Git (@('ls-files', '--cached', '--others', '--exclude-standard', '-z', '--') + $pathspec)
        $ignored = Read-Git (@('ls-files', '--others', '--ignored', '--exclude-standard', '-z', '--') + $pathspec)
        # Ignored source assets can still be read by build.rs or include macros.
        $ignoredSources = @($ignored.Split([char]0, [StringSplitOptions]::RemoveEmptyEntries) |
            Where-Object { $_ -match '^(src|tests|ui|assets|config)/' -and (Test-RelevantPath $_) })
        $inventory += ($ignoredSources -join [char]0) + [char]0
        [string[]]$files = @($inventory.Split([char]0, [StringSplitOptions]::RemoveEmptyEntries) |
            Where-Object { Test-RelevantPath $_ } | Select-Object -Unique)
        [Array]::Sort($files, [StringComparer]::Ordinal)
        $manifests = @{}
        $plainFilesOnly = $true
        foreach ($relative in $files) {
            $path = Get-RepoPath $relative
            Add-Field $hash $relative
            if (Test-Path -LiteralPath $path -PathType Leaf) {
                $digest = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
                Add-Field $hash $digest
                if ($relative -match '(^|/)(Cargo\.toml|Cargo\.lock|rust-toolchain(?:\.toml)?)$') {
                    $manifests[$relative] = $digest
                    # Local path dependencies may refer outside this checkout.
                    # Do not read those paths; conservatively disable reuse.
                    if ($relative -match '(^|/)Cargo\.toml$' -and
                        (Get-Content -LiteralPath $path -Raw) -match '\bpath\s*=') {
                        $plainFilesOnly = $false
                    }
                }
            } else {
                if (Test-Path -LiteralPath $path -PathType Container) { $plainFilesOnly = $false }
                Add-Field $hash '<missing or directory>'
            }
        }
        $status = Read-Git (@('status', '--porcelain=v1', '-z', '--no-renames',
            '--untracked-files=all', '--ignored=no', '--') + $pathspec)
        $dirty = @($status.Split([char]0, [StringSplitOptions]::RemoveEmptyEntries) |
            Where-Object { $_.Length -ge 4 -and (Test-RelevantPath $_.Substring(3)) } |
            ForEach-Object { @{ status = $_.Substring(0, 2); path = $_.Substring(3) } })
        # Staging does not change Cargo's working-tree inputs. Record status for
        # provenance without invalidating a result when the same files are committed.
        # Unknown ignored inputs disable caching; generated documentation is not a build input.
        $unknownInputs = @($ignored.Split([char]0, [StringSplitOptions]::RemoveEmptyEntries) |
            Where-Object {
                (Test-RelevantPath $_) -and
                $_ -notmatch '^(src|tests|ui|assets|config|docs)/' -and
                $_ -notin @('verify_and_build.ps1', 'opencode.jsonc', 'UPdate.txt') -and
                $_ -notmatch '\.(log|jsonl|tmp|bak|pyc|exe|msi|zip|7z|pdb)$' -and
                ($_ -notmatch '^docs/' -or $_ -match '\.(rs|toml|slint|svg|ico)$')
            })
        $customTarget = $env:CARGO_BUILD_TARGET -and
            ($env:CARGO_BUILD_TARGET -notmatch '^[A-Za-z0-9_-]+$')
        $reusable = $plainFilesOnly -and -not $customTarget -and $unknownInputs.Count -eq 0
        Add-Field $hash ([string]$reusable)

        # Only known external Cargo/rustfmt configurations are read.
        $parent = [IO.Directory]::GetParent($repo)
        while ($null -ne $parent) {
            foreach ($name in @('.cargo/config', '.cargo/config.toml', 'rustfmt.toml', '.rustfmt.toml')) {
                $path = Join-Path $parent.FullName $name
                Assert-PlainPath $path
                if (Test-Path -LiteralPath $path -PathType Leaf) {
                    Add-Field $hash $path
                    Add-Field $hash (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash
                }
            }
            $parent = $parent.Parent
        }
        $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME '.cargo' }
        if (-not [IO.Path]::IsPathRooted($cargoHome)) { $cargoHome = Join-Path $repo $cargoHome }
        foreach ($name in @('config', 'config.toml')) {
            $path = Join-Path $cargoHome $name
            Assert-PlainPath $path
            if (Test-Path -LiteralPath $path -PathType Leaf) {
                Add-Field $hash $path
                Add-Field $hash (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash
            }
        }
        @{
            Fingerprint = Finish-Digest $hash
            Revision = $revision
            EnvironmentHash = $envHash
            Dirty = $dirty
            Manifests = $manifests
            Reusable = $reusable
        }
    } finally { $hash.Dispose() }
}

function Test-Record {
    param([string]$Path, [string]$Key, [string]$Name, [string]$Fingerprint)
    Assert-PlainPath $Path
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { return $false }
    try {
        $record = Get-Content -LiteralPath $Path -Raw | ConvertFrom-Json
        return ($record.schema -eq 2 -and $record.key -ceq $Key -and $record.check -ceq $Name -and
            $record.inputFingerprint -ceq $Fingerprint -and $null -ne $record.exitCode -and
            $record.exitCode -eq 0 -and -not [string]::IsNullOrWhiteSpace($record.completedUtc))
    } catch { return $false }
}

function Save-Record {
    param([string]$Path, $Record)
    $temp = "$Path.$([Guid]::NewGuid().ToString('N')).tmp"
    try {
        $Record | ConvertTo-Json -Depth 8 -Compress | Set-Content -LiteralPath $temp -Encoding utf8NoBOM
        [IO.File]::Move($temp, $Path, $true)
    } finally {
        if (Test-Path -LiteralPath $temp) { Remove-Item -LiteralPath $temp -Force }
    }
}

if (-not $env:LOCALAPPDATA) { throw 'LOCALAPPDATA is required for the local cache.' }
$cacheRoot = [IO.Path]::GetFullPath((Join-Path $env:LOCALAPPDATA 'Aries/validation-cache'))
if ($cacheRoot.Equals($repo, [StringComparison]::OrdinalIgnoreCase) -or
    $cacheRoot.StartsWith($repoPrefix, [StringComparison]::OrdinalIgnoreCase)) {
    throw 'Validation cache must be outside the repository.'
}
Assert-PlainPath $repo
Assert-PlainPath $cacheRoot
$originalTarget = $env:CARGO_TARGET_DIR
Push-Location -LiteralPath $repo
try {
    $base = 'D:\Lenovo\Documents\aries-clean-release-build'
    if (-not $env:CARGO_TARGET_DIR -and (Test-Path -LiteralPath $base -PathType Container)) {
        $env:CARGO_TARGET_DIR = Join-Path $base 'target'
    }
    [IO.Directory]::CreateDirectory($cacheRoot) | Out-Null
    $results = [Collections.Generic.List[string]]::new()
    $failed = $false
    foreach ($name in @($Check | Select-Object -Unique)) {
        if ($failed) { $results.Add("$name : NOT RUN"); continue }
        $tools = Get-ToolInfo
        if (-not $tools.Wrapper -and $name -ne 'fmt') {
            Write-Host 'rtk unavailable; invoking Cargo directly to preserve validation exit codes.'
        }
        $command = if ($tools.Wrapper -and $name -ne 'fmt') {
            @('rtk', 'cargo') + $commands[$name]
        } else { @('cargo') + $commands[$name] }
        $runner = if ($command[0] -eq 'rtk') { $tools.Runner } else { $cargo }
        [string[]]$runArgs = $command[1..($command.Count - 1)]
        $snapshot = Get-Snapshot $tools
        $key = Get-CheckKey $snapshot.Fingerprint $name $command
        $path = Join-Path $cacheRoot "$key.json"
        if (-not $Force -and $snapshot.Reusable -and (Test-Record $path $key $name $snapshot.Fingerprint)) {
            Write-Host "$name : REUSED (previous success; fingerprint matches)"
            $results.Add("$name : REUSED")
            continue
        }
        Write-Host "$name : RUN"
        if (-not $snapshot.Reusable) { Write-Host 'Ignored inputs present; cache reuse and storage disabled.' }
        $watch = [Diagnostics.Stopwatch]::StartNew()
        & $runner @runArgs | Out-Host
        $code = $LASTEXITCODE
        $watch.Stop()
        if ($code -ne 0) {
            Assert-PlainPath $path
            if (Test-Path -LiteralPath $path -PathType Leaf) { Remove-Item -LiteralPath $path -Force }
            $results.Add("$name : FAIL (exit $code)")
            $failed = $true
            continue
        }
        $afterTools = Get-ToolInfo
        $after = Get-Snapshot $afterTools
        if ($snapshot.Reusable -and $after.Reusable -and $after.Fingerprint -ceq $snapshot.Fingerprint) {
            $record = @{
                schema = 2; key = $key; check = $name; command = $command
                revision = $snapshot.Revision; toolVersions = $tools.Versions
                osVersion = [Environment]::OSVersion.Version.ToString()
                osArchitecture = [Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
                processArchitecture = [Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture.ToString()
                target = @{
                    selection = 'Cargo configuration or host'
                    rustHost = $tools.Host
                    environment = if ($env:CARGO_BUILD_TARGET -match '^[A-Za-z0-9_-]+$') {
                        $env:CARGO_BUILD_TARGET
                    } elseif ($env:CARGO_BUILD_TARGET) { 'custom target' } else { 'unset' }
                }
                features = 'default features; no feature flags'
                environmentHash = $snapshot.EnvironmentHash; dirtyPaths = $snapshot.Dirty
                manifestHashes = $snapshot.Manifests; inputFingerprint = $snapshot.Fingerprint
                exitCode = 0; completedUtc = [DateTime]::UtcNow.ToString('o')
                durationSeconds = [math]::Round($watch.Elapsed.TotalSeconds, 1)
            }
            Save-Record $path $record
            $results.Add("$name : PASS (stored)")
        } else {
            $results.Add("$name : PASS (inputs changed or unknown; not stored)")
        }
    }
    foreach ($result in $results) { Write-Host $result }
    if ($failed) { exit 1 }
} finally {
    $env:CARGO_TARGET_DIR = $originalTarget
    Pop-Location
}
