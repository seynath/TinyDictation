# Releasing TinyDictation

## Versioning
SemVer (`MAJOR.MINOR.PATCH`), matching `Cargo.toml` `version`.
Git tag `vX.Y.Z` triggers the release workflow. Bump the version in
`Cargo.toml` in the release commit; installer/portable names carry it.

## Build steps (manual, Windows)
```powershell
# 1. Models (once; verifies SHA-256)
powershell -ExecutionPolicy Bypass -File scripts\download-models.ps1
# 2. Build + test
cargo test --release
cargo build --release
# 3. Package (installer needs Inno Setup 6; see below)
powershell -ExecutionPolicy Bypass -File installer\build-installer.ps1 -Version 0.4.3
powershell -ExecutionPolicy Bypass -File installer\package-portable.ps1 -Version 0.4.3
# outputs in dist\ : TinyDictation-<ver>-setup.exe, TinyDictation-<ver>-portable.zip
```
Inno Setup: `winget install --id JRSoftware.InnoSetup -e`
(per-user install is fine; scripts find ISCC.exe in the usual paths).
Ship ONLY the si + en packs + aux (`silero_vad`, `tinylid`, `tinypar`)
— scripts hard-code that list; never bundle the other vendor packs.
Every artifact must contain `LICENSE`, `NOTICE`,
`THIRD_PARTY_NOTICES.md`, `LICENSES/`.

## CI / release automation
- `.github/workflows/ci.yml` — push/PR: windows-latest, checkout
  (submodules), download models (cached), `cargo test --release`,
  `cargo build --release`.
- `.github/workflows/release.yml` — tag `v*`: same build, installs
  Inno Setup, builds installer + portable zip, creates a GitHub
  Release with both artifacts + SHA-256 sums.
- Note: until `vendor/tinyasr` is a submodule, CI clones it at the
  pinned commit (see `docs/OPEN_SOURCE_CHECKLIST.md`).

## Unsigned builds & SmartScreen
Until code signing is in place, Windows SmartScreen will warn
("Windows protected your PC") and some antivirus may flag the
keyboard-hook behaviour. Mitigations: publish SHA-256 sums, build
from tagged source in public CI, tell users *More info → Run anyway*,
and sign as soon as practical. Self-signed certs do **not** help
public distribution.

## Code-signing options (estimates, checked Jan 2027 — verify before buying)
| Option | Rough cost | Notes |
|---|---|---|
| Azure Artifact Signing (ex-Trusted Signing), Basic | ~$9.99/mo (~$120/yr), 5,000 signatures/mo | Cheapest + CI-friendly, **but** individual developers currently limited to USA/Canada; organisations in ~12 regions. Sri Lanka individual likely **not eligible** today — check eligibility first. |
| OV certificate (Certum / SSL.com / Sectigo resellers) | ~€209/yr (Certum, cloud incl.) to ~$129/yr + token/cloud fees (SSL.com); DigiCert ~$696/yr | Worldwide, individuals OK at some CAs. Key must be on hardware token or cloud HSM. SmartScreen reputation builds with downloads. |
| EV certificate | ~€379/yr (Certum) to $349+/yr (SSL.com), DigiCert ~$972/yr | Stricter vetting; since 2024 EV no longer instantly skips SmartScreen, so OV is usually enough. Needed for kernel drivers (not us). |
| Microsoft Store | Store developer account fee | Store signs the package; MSIX packaging work + store policies (keyboard hook review). Later option. |

Recommendation: start unsigned + public CI + checksums; buy a Certum
(or similar) OV with cloud signing when downloads justify ~€209/yr;
re-check Azure Artifact Signing eligibility (if Sri Lanka/individuals
open up, it's the cheapest). Sign both the exe and the installer,
with RFC-3161 timestamping. Cert validity is now capped ~460 days,
so budget yearly renewal.

## Release checklist
1. Version bump + changelog notes; tests green in CI.
2. Licence audit fresh (`THIRD_PARTY_NOTICES.md`), icon/font licences in.
3. Privacy policy page live (store/paid); name/trademark decision made
   (see `docs/LICENSING.md` ⚠️ name collision).
4. Tag `vX.Y.Z`, let release workflow build, smoke-test the installer
   on a clean Windows user account (install → dictate si/en → uninstall).
5. Publish SHA-256 sums with the release.

Inno Setup note: its licence permits commercial use; since 6.5 the project asks commercial users to buy a support licence (compiler banner: non-commercial use only). Free/open-source distribution is fine; consider buying a licence if TinyDictation is sold commercially.
