# Magic backlog — convenience features beyond raw transcription

Design rule: every magic must work **fully offline**, add **no account**, and
keep the app small. Status counts are honest for the Windows v0.1 build.

**Summary: 9 done · 4 partial · 11 todo (24 total)**

## Done in v0.1 (Windows)
1. **Hold-to-talk anywhere** — hold `Ctrl+Win`, speak, release; text lands in
   the focused input of any app. Double-tap for hands-free lock, `Esc` cancels.
2. **Live pill overlay** — bottom-center, never steals focus, shows waveform
   level, partial text and language badge while you speak.
3. **Correction dictionary** — exact-word fixes, seeded from real Sinhala
   dictation errors (`distop→desktop`, `brows→browser`, `penly→friendly`).
   Editable JSON; this is the main cleanup layer for English loanwords.
4. **Voice commands** — "new line / අලුත් පේළිය", "new paragraph / අලුත් ඡේදය",
   "delete that / ඒක මකන්න" (drops the last sentence of this dictation).
5. **Snippets** — say a trigger phrase, get the expansion (email, thanks, …).
   Editable JSON.
6. **Filler removal + tidy** — um/uh removed, spacing/punctuation cleaned.
7. **Per-app profiles** — terminal/VS Code = exact mode (no cleanup),
   chat apps = casual (no trailing period), everything else normal.
   Foreground exe detected automatically; mapping editable in config.
8. **Local history** — last 200 dictations (text only, audio never stored),
   re-copy from tray menu. Words/time-saved stats in tray tooltip/menu.
9. **Clipboard-safe paste** — previous clipboard text saved and restored;
   Unicode typing fallback; refuses password fields (best-effort detection).

## Partial
10. **Per-app language memory** — config stores exe→language and the app
    applies it; learning it automatically from manual switches is not wired yet.
11. **Singlish Latin output mode** — config flag + small common-word
    transliteration table; full Sinhala→Latin scheme still needed.
12. **Whisper/quiet mode** — mic gain setting exists; automatic gain based on
    measured level is not implemented.
13. **Auto language (si/en)** — manual tray switch works; `tinylid` automatic
    detection per utterance is the next step (model ships with TinyASR).

## Todo
14. **Dictionary auto-learn** — when the user corrects a word right after
    dictation, offer to remember it (the correction-dictionary flywheel).
15. **File / meeting transcription** — drag a wav/mp3 in, get text + `.srt`
    subtitles with word timestamps (TinyASR file API supports this).
16. **First-run onboarding tour** — 60-second guided setup: mic test, try the
    hotkey in a sandbox box, pick languages. (No dummy screens; real flow.)
17. **Mouse-button trigger** — hold a side mouse button to talk.
18. **Send-on-command** — say "send it / යවන්න" to press Enter in chat apps
    (per-app opt-in only).
19. **Number/date/phone formatting** — "zero seven seven…" → `077…`,
    spoken dates → `2027-01-01`, money, percentages.
20. **Encrypted history** — optional passphrase/DPAPI encryption at rest.
21. **Undo last dictation** — hotkey removes exactly what was just inserted.
22. **Custom vocabulary biasing** — feed names/terms to the recogniser itself
    (TinyASR context biasing) instead of only post-correcting.
23. **Start with Windows** toggle + auto-update check (opt-in, signed).
24. **Android IME keyboard** then **Mac menu-bar app** — same Rust core,
    platform shells (in that order, per Thenura).

## Explicitly not doing
- Cloud LLM cleanup (Wispr-style rewriting): breaks offline/privacy promise.
  Local rules + dictionary + (later) biasing is our answer.
- Accounts, telemetry, storing audio by default.
