# DONE 2027-01-01 (v0.4 integration): vendor/tinyasr IS a submodule now,
# added as a gitlink in place so the existing vendor clone + models were
# preserved. DO NOT RUN this script - kept for reference only.
# Original plan: convert vendor/tinyasr to a git submodule
# pinned at 388ffb2. Run ONCE at integration time when no other agent is
# editing the tree. It touches .gitmodules and the git index.
# The existing vendor clone (with downloaded models) is preserved as
# vendor-tinyasr-backup; models are re-fetched via download-models.ps1.
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$pin = "388ffb2eb7d3ba39d9c6b39272f2d6a47b1dc454"
if (Test-Path ".gitmodules") { throw ".gitmodules already exists - submodule conversion may already be done." }
if (Test-Path "vendor\tinyasr") {
  $head = git -C vendor\tinyasr rev-parse HEAD
  if ($head -ne $pin) { Write-Warning "vendor HEAD is $head, expected pin $pin" }
  Move-Item "vendor\tinyasr" "vendor-tinyasr-backup"
}
# .gitignore ignores /vendor; force-add the gitlink.
git submodule add --force https://github.com/dkaraush/tinyasr vendor/tinyasr
git -C vendor/tinyasr checkout $pin
git add .gitmodules vendor/tinyasr
Write-Host "Submodule added at $pin. Review 'git status', run download-models.ps1, build+test, then commit."
Write-Host "Backup of old vendor clone: vendor-tinyasr-backup (delete after verifying build)."
