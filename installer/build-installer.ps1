# Build the TinyDictation installer with Inno Setup 6.
# Usage: powershell -ExecutionPolicy Bypass -File installer\build-installer.ps1 [-Version 0.4.2] [-Build]
param([string]$Version = "0.4.2", [switch]$Build)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
if ($Build) { Push-Location $root; cargo build --release; Pop-Location }
$exe = Join-Path $root "target\release\tinydictation.exe"
if (-not (Test-Path $exe)) { throw "Missing $exe - run cargo build --release first (or pass -Build)." }
$iscc = @(
  "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
  "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
  "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw "Inno Setup 6 not found. Install: winget install --id JRSoftware.InnoSetup -e" }
& $iscc "/DMyAppVersion=$Version" (Join-Path $PSScriptRoot "TinyDictation.iss")
if ($LASTEXITCODE -ne 0) { throw "ISCC failed ($LASTEXITCODE)" }
$out = Join-Path $root "dist\TinyDictation-$Version-setup.exe"
Get-Item $out | Select-Object FullName, @{n='MiB';e={[math]::Round($_.Length/1MB,2)}}
Get-FileHash $out -Algorithm SHA256
