# Contributing to TinyDictation

Thanks for helping make offline Sinhala/Singlish/English dictation
better! Bug reports, model/language feedback, and code are all welcome.

## Licence of contributions

TinyDictation is licensed under **Apache-2.0** (see `LICENSE`).
By submitting a contribution (code, docs, translations, tests), you
agree that your contribution is licensed under Apache-2.0
("inbound = outbound"). There is currently no CLA and no DCO
sign-off requirement. Only contribute work you have the right to
license this way; do not paste in GPL/copyleft or proprietary code,
fonts, icons, or audio without flagging its licence first.

## Dev setup (Windows)

1. Install Rust (stable, MSVC) from https://rustup.rs and Git.
2. Clone with submodules:
   `git clone https://github.com/seynath/TinyDictation` then fetch the
   TinyASR submodule sparsely (a full recursive clone downloads ~1.4 GB
   of upstream language models; see README 'Build from source').
3. Download the speech models (Sinhala + English + aux, ~74 MiB):
   `powershell -ExecutionPolicy Bypass -File scripts\download-models.ps1`
4. Build & test: `cargo build --release` / `cargo test --release`
5. Run: `target\release\tinydictation.exe` (tray app; hold Ctrl+Win).

Never commit: `models/`, `config/config.json`, `data/` (history),
`target/`, `dist/`, audio recordings, or personal dictionary/snippets.
`.gitignore` covers these — check `git status` before committing.

## Pull requests

- Keep PRs focused; describe what changed and how you tested it
  (language tested: Sinhala / Singlish / English; shortcut used).
- `cargo test` must pass; match existing code style (`cargo fmt`).
- UI text: keep Sinhala strings correct — ask if unsure.
- New dependency? Note its licence in the PR and update
  `THIRD_PARTY_NOTICES.md` (permissive licences only).

## Issues

Use the templates. For recognition-quality reports, include the
language/mode, what you said (typed), what came out, and mic type —
never attach private recordings unless you're happy sharing them.
