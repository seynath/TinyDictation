# Changelog

## 0.5.1 — no terminal window on launch

- Exe is now GUI-subsystem: launching the app (shortcut, tray, start-on-login, installer) no longer opens a terminal window.
- CLI subcommands (`transcribe`, `ai-status`, `ai-polish`, `selftest`) attach to the calling terminal and print there as before.

## 0.5.0 — AI Meaning polish (opt-in)

- New cleanup mode **AI Meaning ✨** (Home selector + tray): rule-based
  Meaning first, then an LLM polish pass that fixes mishearings in the
  same language/script. Meaning remains the default; AI is off until
  you configure a provider and enable it.
- **Local providers (fully offline)**: Ollama (native API, model list
  from `/api/tags`), LM Studio, llama.cpp server, Jan, GPT4All,
  LocalAI, KoboldCpp. **Detect local providers** probes known
  localhost ports only when you click it (no background scanning) and
  offers one-click select. Recommended Ollama model: `qwen3:4b`.
- **Cloud BYOK**: OpenAI, Google Gemini (OpenAI-compatible endpoint),
  Anthropic Claude (native Messages API), Groq, OpenRouter,
  DeepSeek, Mistral, Together, xAI, custom OpenAI-compatible URL.
  API keys are DPAPI-encrypted per Windows user, password-masked in
  the UI, never in plaintext config, never logged.
- Guardrails: empty / >2.5x / <0.3x output, errors and timeouts
  (20 s local / 8 s cloud default) fall back to the Meaning result
  with a pill note. Polish runs on a worker thread (UI/hook never
  block); pill shows "✨ Polishing…". History records mode, whether
  AI applied, and the provider.
- Privacy UX: cloud providers warn inline that dictated text (not
  audio) is sent to them; local providers are marked fully offline.
- `tinydictation ai-status` / `ai-polish <text>` terminal checks.

## 0.4.3 — duplicate-insert hotfix

- **Critical fix:** long dictations could insert the same paragraph
  twice back-to-back (final sentence once). Root cause: at session
  finish the paragraph formatter reformats the committed text, so the
  accumulator's verbatim containment check failed and it kept BOTH
  the live committed copy and the reformatted final copy. The
  accumulator now compares normalised words and keeps only the
  authoritative final text when it contains the committed words.
- Identical consecutive segments are dropped; a dictation session
  can now finish/insert at most once (session-id insert gate), so a
  duplicated Final event can never paste twice.
- `data/debug.log` now records record start/stop/final/insert with
  session id and word count (never text content) for diagnosis.

## 0.4.2 — dashboard polish

- Per-monitor DPI awareness (no more blurry bitmap-stretched UI at
  125/150%), cached fonts (no GDI leak on rebuild), fixed-size windows
  with minimize, taller list rows, search placeholder.
- Mic-test result no longer erased by the level meter; invalid
  shortcut presets (Custom/Ctrl+Fn before setup) explain themselves
  instead of silently killing dictation; Fn detection asks before
  switching your shortcut.
- Confirmations for History delete / shortcut reset / backup restore
  (restore backs up current settings first); Enter adds a
  correction/snippet; dashboard refreshes on Ready and after
  dictation; first close explains the tray.

## 0.4.1 — UX smoothness pass

- **Critical:** the 1 s watchdog dropped the swallowed Win key mid-hold
  (Windows' async key state never sees swallowed keys), chopping every
  Ctrl+Win dictation into ~1 s restart loops. Swallowed keys are now
  exempt from watchdog reconciliation; regression test added.
- Insert no longer freezes the UI/keyboard hook for 0.35–1.55 s:
  clipboard restore moved to a side thread and only restores if the
  clipboard is still ours (sequence-number check).
- Double-tap hands-free now locks the *same* session (no mic gap, no
  fragment insert from the first tap).
- Pill appears on the monitor you're dictating into; partials every
  ~160 ms of audio; level meter decays in silence; stale hide-timers
  can't blank a newer message.
- Empty/silent dictation says "Didn't catch that" instead of silently
  vanishing; pressing during model load / file transcription explains
  itself; focus moving mid-insert copies to clipboard instead of
  pasting into the wrong app.
- Dashboard: Tab/Enter/Esc keyboard navigation + focus ring, no longer
  always-on-top, no focus theft from the Try-it box while dictating,
  Home status line, re-insert targets the previous app.
- Tray: stats line disabled, Open is the default item; Explorer
  restart re-adds the tray icon; sleep-resume finalizes recording;
  mic disconnect mid-dictation is reported.
- CI/Release: updated tinylid model checksum (upstream file changed;
  verified the new file loads and detects language correctly).

## 0.4.0

Dashboard main window, icon, installer, Apache-2.0 open-source
packaging, keyboard-hook fail-safes (stuck-Win fix).
