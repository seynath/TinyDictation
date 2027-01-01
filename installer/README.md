# Installer & packaging

- `TinyDictation.iss` — Inno Setup 6 script: per-user install
  (`%LocalAppData%\Programs\TinyDictation`, no admin), Start-menu +
  optional desktop shortcut, optional start-on-login (HKCU Run),
  uninstaller (keeps user config/history), Apache-2.0 licence page,
  si+en+aux models only, full licence pack. Uses `assets/icon.ico`
  automatically when present.
- `build-installer.ps1 [-Version X] [-Build]` → `dist/TinyDictation-X-setup.exe`
- `package-portable.ps1 [-Version X]` → `dist/TinyDictation-X-portable.zip`
- `config.template.json` — fresh-install defaults (never overwrites
  an existing user config).

Install Inno Setup: `winget install --id JRSoftware.InnoSetup -e`.
See `docs/RELEASING.md` for the full release process and signing.
