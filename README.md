# TinyDictation (working name)

Lightweight, **fully offline** voice dictation for Windows, powered by
[Telegram's TinyASR](https://github.com/dkaraush/tinyasr) (Apache-2.0).
Wispr Flow-style convenience without the cloud: no account, no internet
needed after download, your voice never leaves the device.

## Use it
1. Click into any text input (WhatsApp, browser, Word, terminal…).
2. **Hold `Ctrl+Win`** and speak (Sinhala, Singlish or English).
3. Release — the text is inserted where your cursor is.

- **Double-tap `Ctrl+Win`** = hands-free lock (tap again to finish).
- **`Esc`** while recording = cancel, nothing is inserted.
- Tray icon menu: switch language (සිංහල/English), history, settings, stats.
- Voice commands: "new line", "අලුත් පේළිය", "new paragraph", "delete that".
- Say a snippet trigger (e.g. "my email") to insert its expansion.

Note on the hotkey: while `Ctrl` is held, the `Win` key press is swallowed so
the Start menu does not open. Plain `Win` shortcuts without Ctrl are untouched.

## Sizes
- App: a few MB (native Rust, no Electron).
- Sinhala pack `gu-bn-pa-si-or-as`: ~36.5 MiB. English pack `en-es-it-pt`: ~31 MiB.
- RAM while dictating: roughly 120 MiB. CPU only, no GPU needed.

## Privacy
- Recognition runs 100% on-device (TinyASR INT4 models).
- Audio is never stored. History keeps only final text (last 200), locally.
- No account, no telemetry, no network calls in the app.

## Config (all editable JSON, next to the exe)
- `config/config.json` — language, correction dictionary, snippets, fillers,
  per-app profiles (exact/casual), per-app language, mic gain, insert method.
- `data/history.json` — local dictation history.
- `models/` — TinyASR packs (`.tzf.gz` are decompressed on first run).

Known v0.1 limits: clipboard restore preserves text only (not images/files);
password-field detection is best-effort; auto language detection is manual
for now. See `docs/MAGIC.md` for the full feature backlog with honest status.

## Build (Windows)
```
cargo build --release -j 4
target\release\tinydictation.exe            :: tray app
target\release\tinydictation.exe transcribe --lang en sample.wav
```

Roadmap order: Windows → Android (IME keyboard) → Mac (menu-bar app),
sharing the same Rust core.
