[CmdletBinding()]
param(
    [ValidateSet('release', 'debug')]
    [string]$Profile = $(if ([string]::IsNullOrWhiteSpace($env:PROFILE)) { 'release' } else { $env:PROFILE }),
    [string]$Target = ''
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# Stage the ephemeral `emi-agent` sidecar binary and any companion runtime DLLs
# for Tauri 2 `externalBin` and `bundle.resources` (app/src-tauri/tauri.windows.conf.json).
# Cleans stale sidecar caches (tauri#15134) prior to building.

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$RepoRoot = (Resolve-Path (Join-Path $ScriptDir '..\..')).Path

$HostTriple = (& rustc --print host-tuple).Trim()
if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace($HostTriple)) {
    throw "Failed to determine Rust host triple via 'rustc --print host-tuple'."
}

if ([string]::IsNullOrWhiteSpace($Target)) {
    $Target = $HostTriple
}

$BinDir = Join-Path $RepoRoot 'app\src-tauri\binaries'
$DllDir = Join-Path $BinDir 'msvc_dlls'
$Dest = Join-Path $BinDir "emi-agent-$Target.exe"

$CargoArgs = @('build', '-p', 'emi-agent')
if ($Profile -eq 'release') {
    $CargoArgs += '--release'
}

if ($Target -ne $HostTriple) {
    $CargoArgs += @('--target', $Target)
    $TargetDir = Join-Path $RepoRoot "target\$Target\$Profile"
} else {
    $TargetDir = Join-Path $RepoRoot "target\$Profile"
}

$Src = Join-Path $TargetDir 'emi-agent.exe'
$ReleaseSidecar = Join-Path $RepoRoot 'target\release\emi-agent.exe'

Write-Host "==> Cleaning stale emi-agent sidecar caches (tauri#15134)"
New-Item -ItemType Directory -Force -Path $BinDir | Out-Null
New-Item -ItemType Directory -Force -Path $DllDir | Out-Null

Get-ChildItem -Path $BinDir -Filter 'emi-agent-*' -ErrorAction SilentlyContinue | Remove-Item -Force
Get-ChildItem -Path $DllDir -Filter '*.dll' -ErrorAction SilentlyContinue | Remove-Item -Force
if (Test-Path $Src) { Remove-Item -Force $Src }
if (Test-Path $ReleaseSidecar) { Remove-Item -Force $ReleaseSidecar }

Write-Host "==> Building emi-agent (profile=$Profile, target=$Target)"
Push-Location $RepoRoot
try {
    & cargo @CargoArgs
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE"
    }
} finally {
    Pop-Location
}

if (-not (Test-Path $Src)) {
    throw "Expected built sidecar not found at $Src"
}

Copy-Item -Force -Path $Src -Destination $Dest
$StagedInfo = Get-Item -Path $Dest
if ($StagedInfo.Length -lt 1024) {
    throw "Staged sidecar looks too small ($($StagedInfo.Length) bytes): $Dest"
}

$DllPattern = '^(llama|ggml|onnxruntime|sherpa).*\.dll$'
$SearchDirs = @($TargetDir)
$BuildDir = Join-Path $TargetDir 'build'
if (Test-Path $BuildDir) {
    $OutDirs = Get-ChildItem -Path $BuildDir -Directory -ErrorAction SilentlyContinue |
        ForEach-Object { Join-Path $_.FullName 'out' } |
        Where-Object { Test-Path $_ }
    $SearchDirs += $OutDirs
}

$SeenDlls = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
$CopiedDllNames = @()
foreach ($dir in $SearchDirs) {
    Get-ChildItem -Path $dir -Filter '*.dll' -File -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -match $DllPattern } |
        ForEach-Object {
            if ($SeenDlls.Add($_.Name)) {
                Copy-Item -Force -Path $_.FullName -Destination (Join-Path $DllDir $_.Name)
                $CopiedDllNames += $_.Name
            }
        }
}

Write-Host "==> Staged $Dest ($($StagedInfo.Length) bytes)"
if ($CopiedDllNames.Count -eq 0) {
    Write-Host "==> Companion runtime DLLs staged in ${DllDir}: 0 (static/CPU-only build)"
} else {
    Write-Host "==> Companion runtime DLLs staged in ${DllDir}: $($CopiedDllNames.Count) ($($CopiedDllNames -join ', '))"
}
