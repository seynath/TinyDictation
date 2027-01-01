# Download TinyDictation speech models (Sinhala + English + aux) from
# TelegramMessenger/TinyASR on Hugging Face (Apache-2.0), verifying SHA-256.
# Checksums computed from the pinned vendor copy (tinyasr @ 388ffb2).
# Usage: powershell -ExecutionPolicy Bypass -File scripts\download-models.ps1 [-Dest models]
param([string]$Dest = "")
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
if (-not $Dest) { $Dest = Join-Path $root "models" }
# The app also finds models in vendor\tinyasr\models; prefer that if it exists
# and no explicit -Dest was given, so dev builds just work.
$vendorModels = Join-Path $root "vendor\tinyasr\models"
# Installer/portable packaging reads models from vendor\tinyasr\models,
# so always land there when the vendor tree exists (CI sparse checkout
# has no models dir yet — create it via the New-Item below).
if (-not $PSBoundParameters.ContainsKey('Dest') -and (Test-Path (Join-Path $root "vendor\tinyasr"))) { $Dest = $vendorModels }
New-Item -ItemType Directory -Force $Dest | Out-Null
$files = @(
  @{ Name="gu-bn-pa-si-or-as.tzf.gz"; Sha256="5199fb8981ed019731d7baa1b078043607814b9c10ee76f0ef741a4583d9c83d" },
  @{ Name="en-es-it-pt.tzf.gz";       Sha256="7f2dcfcf16abd076769291aff538afa48ae08697c1ec69b90c7b9896f28b2e20" },
  @{ Name="silero_vad.onnx.gz";       Sha256="4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13" },
  @{ Name="tinylid.bin.gz";           Sha256="40237963d6012b31ac8a62a3efe887f0a1a1a07ed6dd99bf0b3e48b739029876" },
  @{ Name="tinypar.tpar.gz";          Sha256="cc84c450dd4e4fd84932e09f1e4154cced22ce2026a2e949d26ceeca072a4d50" }
)
foreach ($f in $files) {
  $path = Join-Path $Dest $f.Name
  if ((Test-Path $path) -and ((Get-FileHash $path -Algorithm SHA256).Hash.ToLower() -eq $f.Sha256)) {
    Write-Host "OK (cached) $($f.Name)"; continue
  }
  $url = "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/$($f.Name)"
  Write-Host "Downloading $($f.Name) ..."
  Invoke-WebRequest -Uri $url -OutFile "$path.part"
  $hash = (Get-FileHash "$path.part" -Algorithm SHA256).Hash.ToLower()
  if ($hash -ne $f.Sha256) { Remove-Item "$path.part" -Force; throw "SHA-256 mismatch for $($f.Name): $hash (expected $($f.Sha256)). Upstream may have updated models - verify licence + update checksums deliberately." }
  Move-Item "$path.part" $path -Force
  Write-Host "OK $($f.Name)"
}
Write-Host "Models ready in $Dest"
