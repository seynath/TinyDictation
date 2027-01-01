# Magic backlog — convenience features beyond raw transcription

Design rule: every magic must work **fully offline**, add **no account**, and
keep the app small. Status counts are honest for the Windows v0.4.1 build (UX smoothness pass:
watchdog mid-hold fix, non-blocking insert, same-session double-tap lock,
foreground-monitor pill, dashboard keyboard navigation — see CHANGELOG.md).

**Summary: 35 done · 1 partial · 2 todo (38 total)**

## Done
1. **Hold-to-talk anywhere** — hold the shortcut, speak, release; text lands
   in the focused input of any app. Double-tap for hands-free lock, `Esc` cancels.
2. **Configurable shortcut + recorder (v0.3)** — presets Ctrl+Win (default),
   Ctrl+Fn, Right Ctrl hold, CapsLock hold, Ctrl+Alt, or a recorded custom
   chord (Settings → Record shortcut, captures VK + scancode). **Fn-key
   diagnostic** (Settings → Test Fn key): many laptop Fn keys are
   firmware-only and never reach Windows; the test shows exactly what the
   keyboard emits, logs it to `data/debug.log`, and if Fn does emit a code it
   is saved and Ctrl+Fn becomes available automatically. Ctrl+Win always
   remains as fallback. Normal typing is never broken (only chord keys that
   would trigger OS actions are swallowed).
3. **History window (v0.3)** — tray click or `Ctrl+Alt+H`: searchable list
   (time, language, app, mode, word count, recovered-draft marker), full
   text view, Copy, Re-insert into the previous app, Delete, Export .txt.
   After each dictation the pill confirms "✓ Inserted · N words · in History"
   so text never just disappears from view. Persists across restarts
   (last 500, text only, audio never stored).
4. **Acrylic blur UI (v0.3)** — DWM system backdrop (acrylic) + rounded
   corners + dark mode on pill/History/Settings/onboarding, accent-policy
   acrylic on the layered pill, fade in/out animation, Nirmala UI typography.
   Pill still never steals focus.
5. **Live pill overlay** — 680px, auto-height 2–6 rows, waveform bars,
   language + mode badges, timer + word count, lock indicator,
   committed text solid / live tail dimmed, DPI aware.
6. **Long dictation never loses text** — sessions rotate every 60 s at
   sentence boundaries into durable segments; crash-safe draft every 2 s
   recovered into History on next start; history saved *before* insert;
   failed insert copies text to clipboard.
7. **Preloaded resident model** — Sinhala loads at startup
   (`preload: si|en|both|none`, cycle in Settings), tray tooltip shows Ready.
8. **Raw / Clean / Meaning modes** — Meaning recreates intent rule-based:
   mishearing phrases, self-corrections, repeated words, paragraph polish.
   Honest limit: no local LLM rewrite (see below).
9. **Correction dictionary + quick-add** — seeded loanword fixes; tray/Settings
   "Add correction…" teaches a word (also added to vocabulary).
10. **Dictionary auto-learn (v0.3)** — edit a dictation in History and
    "Save edit (learn)": word-level corrections become dictionary entries +
    vocabulary automatically.
11. **Vocabulary biasing** — dictionary values + `vocabulary` list fed to
    TinyASR context biasing (dictation and file transcription).
12. **Voice commands** — "new line / අලුත් පේළිය", "new paragraph / අලුත් ඡේදය",
    "delete that / ඒක මකන්න".
13. **Send-on-command (v0.3, opt-in)** — end with "send it / යවන්න" to press
    Enter, only in configured chat apps, off by default.
14. **Snippets** — say a trigger phrase, get the expansion. Editable JSON.
15. **Filler removal + tidy.**
16. **Per-app profiles** — terminal/VS Code exact, chat casual, else normal.
17. **Per-app language memory.**
18. **Auto language (v0.3)** — tinylid detects සිංහල/English from the first
    ~2.5 s (buffered, no words lost), badge shows the detected language.
19. **Singlish Latin output mode (v0.3)** — full Sinhala→Latin transliteration
    scheme (vowels, vowel signs, hal kirima, clusters, anusvara) with tests;
    tray/Settings toggle. Speak Sinhala, get "mama heta enawa".
20. **Whisper/quiet mode (v0.3)** — adaptive mic auto-gain (target level,
    fast attack/slow release, soft limiter) + manual gain setting.
21. **Number/date/phone formatting (v0.3)** — spoken digit runs (English +
    Sinhala digit words) → digits, 10-digit → `077 123 4567`, money →
    `Rs. 5,000`, percent → `50%`, spoken dates → `2027-01-01`.
22. **File / meeting transcription (v0.3)** — tray/Settings file picker;
    wav directly, mp3/mp4/m4a/flac/ogg via ffmpeg if present (clear error
    otherwise); writes `.txt` + `.srt` with word timestamps beside the
    source and records it in History.
23. **First-run onboarding (v0.3)** — real flow: how it works, microphone
    test with level, try-it dictation box. Reopenable from Settings.
24. **Mouse-button trigger (v0.3, opt-in)** — hold side mouse button
    (XButton1, configurable) to talk.
25. **Encrypted history (v0.3, opt-in)** — DPAPI encryption at rest bound to
    this Windows user; toggle in Settings rewrites the file either way.
26. **Undo last dictation (v0.3)** — `Ctrl+Alt+Z` / tray: backspaces exactly
    what was inserted if still in the same app and recent; otherwise copies
    it to the clipboard instead of deleting the wrong thing.
27. **Start with Windows (v0.3, opt-in)** — HKCU Run key toggle.
28. **Pause/resume (v0.3)** — tray + Settings; hook passes everything through.
29. **Mic device picker (v0.3)** — Settings dropdown of input devices.
30. **Sound cues, export history, backup/restore settings (v0.3)** — toggles
    and buttons in Settings; backups in `config/backups/`.
31. **Clipboard-safe paste + speed** — clipboard save/restore scaled with
    length, Unicode typing fallback, password-field refusal;
    ~3.3× realtime on the reference i7.

32. **Dashboard main window (v0.4)** — tray click / desktop shortcut opens a
   native dark acrylic dashboard: Home (status, selectors, try-it box, mic
   level, stats, recent), History, Dictionary + vocabulary CRUD, Snippets
   CRUD, Shortcuts, Settings, About/Licenses. Close minimises to tray.
33. **Customizable helper shortcuts + hook fail-safes (v0.4)** — History /
   Undo / Pause chords are recordable (defaults Ctrl+Alt+H/Z/P) with
   conflict warnings and reset; recorder times out after 10 s, Esc aborts;
   Ctrl+Alt+Shift+Esc panic-disables the hook; paired keydown/keyup
   swallowing + injected-event filtering + watchdog fix the v0.3 stuck-Win
   bug (Win pressed before Ctrl had its keyup swallowed).
34. **Proper icon (v0.4)** — programmatic mic + soundwave icon, 16–256 px
   .ico/PNGs in `assets/`, embedded in the exe with version info, tray
   recording variant (red dot), desktop/Start shortcuts.

35. **AI Meaning polish (v0.5, opt-in)** — Meaning rules + LLM pass.
    Local: Ollama, LM Studio, llama.cpp, Jan, GPT4All, LocalAI,
    KoboldCpp (Detect button, one-click select, fully offline).
    Cloud BYOK: OpenAI, Gemini, Anthropic (native), Groq, OpenRouter,
    DeepSeek, Mistral, Together, xAI, custom. DPAPI-encrypted keys,
    guardrail fallback to Meaning, worker-thread polish. Off by
    default; Meaning stays the offline default.

## Partial
35. **Auto-update check** — start-on-login is done; signed auto-update needs a
    release/signing pipeline that doesn't exist yet, so no fake updater.

## Todo
36. **Android IME keyboard** — same Rust core, platform shell (next platform).
37. **Mac menu-bar app** — after Android, per Thenura.

## Explicitly not doing (for now)
- Bundling an LLM model in the installer: still no (hundreds of MB).
  v0.5 AI Meaning instead connects to a provider the user already
  runs (local) or their own API key (cloud), opt-in only.
- Accounts, telemetry, storing audio by default.
