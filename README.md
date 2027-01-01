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
- The pill shows live text (committed solid, live tail dimmed), timer and
  word count; it grows to 6 rows for long dictation.
- **Long dictation is safe**: sessions rotate every 60 s into durable
  segments and a crash-safe draft is kept, so minutes of speech never vanish.
- Tray click = **History** (search, copy, re-insert, edit-to-teach);
  `Ctrl+Alt+H` opens it too, `Ctrl+Alt+Z` undoes the last dictation.
- Tray menu: language (සිංහල/English/**Auto 🌐** via tinylid), output
  (සිංහල script / **Singlish Latin**), **Meaning ✦ / Clean / Raw** mode,
  **Add correction…**, **Transcribe file…** (txt + srt), pause, settings.
- **Settings window**: shortcut presets (Ctrl+Win, **Ctrl+Fn**, Right Ctrl,
  CapsLock, Ctrl+Alt, recorded custom chord), **Test Fn key** diagnostic
  (many laptop Fn keys never reach Windows — the test shows what yours
  emits), whisper auto-gain, mouse side-button trigger, send-on-command,
  start with Windows, DPAPI-encrypted history, mic picker, backup/restore.
- After dictating, the pill confirms "✓ Inserted · N words · in History".
- Voice commands: "new line", "අලුත් පේළිය", "new paragraph", "delete that".
- Say a snippet trigger (e.g. "my email") to insert its expansion.

Modes: **Raw** = verbatim recogniser output. **Clean** = dictionary,
commands, fillers, tidy. **Meaning ✦** (default) = Clean + mishearing
phrases, self-correction handling ("Tuesday, wait no, Friday" → Friday),
repeated-word removal and paragraph polish. Rule-based, fully offline —
no LLM, so the app stays tiny.

Note on the hotkey: while `Ctrl` is held, the `Win` key press is swallowed so
the Start menu does not open. Plain `Win` shortcuts without Ctrl are untouched.

## Sizes
- App: ~2 MB (native Rust, no Electron).
- Sinhala pack `gu-bn-pa-si-or-as`: ~36.5 MiB. English pack `en-es-it-pt`: ~31 MiB.
- The Sinhala model is **preloaded at startup** (tray tooltip shows Ready)
  so dictation starts instantly; set `preload` to `both`/`en`/`none` in
  config to change the resident footprint.
- Speed: ~3.3× realtime on an i7 laptop CPU. No GPU needed.

## Privacy
- Recognition runs 100% on-device (TinyASR INT4 models).
- Audio is never stored. History keeps only final text (last 500), locally;
  optional DPAPI encryption at rest (Settings).
- A crash-safe draft of the current dictation is kept in `data/draft.json`
  while you speak and deleted after a successful insert.
- No account, no telemetry, no network calls in the app.

## Config (all editable JSON, next to the exe)
- `config/config.json` — language, cleanup mode, preload, beam, segment
  length, correction dictionary, snippets, fillers, vocabulary biasing,
  per-app profiles (exact/casual), per-app language, mic gain, insert method.
- `data/history.json` — local dictation history.
- `models/` — TinyASR packs (`.tzf.gz` are decompressed on first run).

Known limits: clipboard restore preserves text only (not images/files);
password-field detection is best-effort; Ctrl+Fn works only if the keyboard
emits an Fn code to Windows (Settings → Test Fn key tells you). See
`docs/MAGIC.md` for the full feature backlog with honest status.

## Build (Windows)
```
cargo build --release -j 4
target\release\tinydictation.exe            :: tray app
target\release\tinydictation.exe transcribe --lang en sample.wav
```

Roadmap order: Windows → Android (IME keyboard) → Mac (menu-bar app),
sharing the same Rust core.
