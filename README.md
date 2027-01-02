# TinyDictation

**Lightweight, fully offline voice dictation for Windows — built for
Sinhala, Singlish and English.** Hold a shortcut, speak, and the text
lands in whatever app you're typing in. No account, no cloud, no
subscription: your voice never leaves your PC.

Powered by [TinyASR](https://github.com/dkaraush/tinyasr) (Telegram
Messenger / dkaraush, Apache-2.0) — tiny INT4 speech models that run
fast on an ordinary laptop CPU. The app itself is a ~2.5 MB native
Rust tray app (no Electron).

> Status: early (v0.5.1 prerelease). Windows first; Android IME
> and Mac are on the roadmap, sharing the same Rust core.

<!-- Screenshots: TODO add docs/screenshots/pill.png, history.png, settings.png
![Dictation pill](docs/screenshots/pill.png) -->

## Features

- **Hold-to-talk anywhere**: hold `Ctrl+Win` (configurable: Ctrl+Fn,
  Right Ctrl, CapsLock, Ctrl+Alt, custom chord, mouse side-button),
  speak, release — text is inserted at your cursor. Double-tap for
  hands-free lock, `Esc` cancels.
- **Sinhala / Singlish / English**: Sinhala script output, Singlish
  Latin output, English, or **Auto** language detection (tinylid).
- **Cleanup modes**: Raw / Clean / **Meaning** (default, fully offline) /
  **AI Meaning ✨** (opt-in LLM polish) — correction
  dictionary that learns from your edits, filler removal, voice
  commands ("new line", "delete that"), snippets ("my email" →
  your address), self-correction handling ("Tuesday, wait no, Friday"
  → Friday), number formatting, paragraph polish.
- **Long dictation is safe**: 60-second rotating segments + crash-safe
  draft, so minutes of speech never vanish.
- **History**: searchable (`Ctrl+Alt+H`), copy / re-insert / edit-to-
  teach, optional DPAPI encryption at rest. `Ctrl+Alt+Z` undoes the
  last dictation.
- **File transcription**: transcribe a `.wav` to `.txt` + `.srt`.
- Per-app profiles and per-app language, mic picker + whisper
  auto-gain, start-with-Windows, onboarding guide.

## AI Meaning polish (opt-in, off by default)

Meaning mode is rule-based and fully offline. If you want a real LLM
to fix mishearings, open **AI Polish** in the dashboard and pick:

- **Local (fully offline)**: Ollama (`ollama pull qwen3:4b`
  recommended), LM Studio, llama.cpp server, Jan, GPT4All, LocalAI,
  KoboldCpp — **Detect local providers** finds what's running.
- **Cloud, bring your own key**: OpenAI, Google Gemini, Anthropic
  Claude, Groq, OpenRouter, DeepSeek, Mistral, Together, xAI, or any
  custom OpenAI-compatible endpoint. Keys are DPAPI-encrypted for
  your Windows user, never logged.

Then enable **AI Meaning**. Rules run first, the LLM polishes in the
same language/script (Sinhala stays Sinhala, Singlish stays
Singlish), and any error/timeout silently falls back to the Meaning
result. Terminal check: `tinydictation ai-status`.

## Privacy

Recognition runs 100% on-device. Audio is never stored or uploaded;
history keeps only final text, locally (last 500). No account, no
telemetry. **By default the app makes no network calls.** The only
exception is opt-in AI Meaning: local providers stay on your PC;
cloud providers receive the dictated *text* (never audio) with your
own API key. Models download once at install/build time.

## Install (users)

Download the installer or portable zip from the Releases page
(coming soon), run it (per-user install, no admin needed), then hold
`Ctrl+Win` and speak. The bundle includes the Sinhala + English
models (~74 MiB compressed).

> Unsigned builds may show a Windows SmartScreen warning
> ("Windows protected your PC" → *More info* → *Run anyway*) until
> code signing is set up. See `docs/RELEASING.md`.

## Build from source (developers)

Requirements: Windows 10/11, [Rust stable (MSVC)](https://rustup.rs), Git.

```powershell
git clone https://github.com/seynath/TinyDictation
cd TinyDictation
# TinyASR is a submodule pinned at 388ffb2. A plain --recurse-submodules
# clone also downloads every upstream language model (~1.4 GB); the sparse
# checkout below fetches only the engine source (~6 MB):
git clone --filter=blob:none --sparse --no-checkout https://github.com/dkaraush/tinyasr vendor/tinyasr
git -C vendor/tinyasr sparse-checkout set --no-cone '/*' '!/models/'
git -C vendor/tinyasr checkout 388ffb2eb7d3ba39d9c6b39272f2d6a47b1dc454
powershell -ExecutionPolicy Bypass -File scripts\download-models.ps1
cargo build --release
target\release\tinydictation.exe
```

Tests: `cargo test --release`. Installer/portable packaging:
`installer\build-installer.ps1`, `installer\package-portable.ps1`
(see `docs/RELEASING.md`). Contributions: `CONTRIBUTING.md`.

## Sizes

- App: ~2.5 MB. Sinhala pack ~36.5 MiB, English pack ~30.7 MiB
  (compressed; decompressed on first run), aux models ~6 MiB.
- Sinhala model preloads at startup so dictation starts instantly
  (configurable). No GPU needed.

## Known limits

Clipboard restore preserves text only; password-field detection is
best-effort; Ctrl+Fn works only if your keyboard sends an Fn code to
Windows (Settings → *Test Fn key* tells you). See `docs/MAGIC.md`
for the honest feature backlog.

## Credits & licence

TinyDictation is **Apache-2.0** (see `LICENSE` / `NOTICE`).

- Speech engine & models: [TinyASR](https://github.com/dkaraush/tinyasr)
  by Telegram Messenger / dkaraush, Apache-2.0. Models trained
  primarily on [YODAS v3](https://huggingface.co/datasets/espnet/yodas3)
  (ESPnet, CC BY 3.0).
- Voice activity detection: [Silero VAD](https://github.com/snakers4/silero-vad)
  (MIT, © Silero Team).
- Full list: `THIRD_PARTY_NOTICES.md`. Plain-English licensing:
  `docs/LICENSING.md`.

Not affiliated with or endorsed by Telegram or Wispr.
