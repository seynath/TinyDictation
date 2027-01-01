# Build the portable zip: exe + si/en/aux models (.gz) + config template + licences.
# Usage: powershell -ExecutionPolicy Bypass -File installer\package-portable.ps1 [-Version 0.4.2]
param([string]$Version = "0.4.2")
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$stage = Join-Path $root "dist\TinyDictation-$Version-portable"
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory -Force "$stage\models", "$stage\config", "$stage\LICENSES" | Out-Null
Copy-Item "$root\target\release\tinydictation.exe" $stage
foreach ($m in "gu-bn-pa-si-or-as.tzf.gz","en-es-it-pt.tzf.gz","silero_vad.onnx.gz","tinylid.bin.gz","tinypar.tpar.gz") {
  Copy-Item "$root\vendor\tinyasr\models\$m" "$stage\models\"
}
Copy-Item "$PSScriptRoot\config.template.json" "$stage\config\config.json"
foreach ($f in "LICENSE","NOTICE","THIRD_PARTY_NOTICES.md","README.md") { Copy-Item "$root\$f" $stage }
Copy-Item "$root\LICENSES\*" "$stage\LICENSES\"
$zip = "$stage.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
Compress-Archive -Path "$stage\*" -DestinationPath $zip -CompressionLevel Optimal
Get-Item $zip | Select-Object FullName, @{n='MiB';e={[math]::Round($_.Length/1MB,2)}}
Get-FileHash $zip -Algorithm SHA256
