# Magic backlog — convenience features beyond raw transcription

Design rule: every magic must work **fully offline**, add **no account**, and
keep the app small. Status counts are honest for the Windows v0.2 build.

**Summary: 15 done · 3 partial · 10 todo (28 total)**

## Done
1. **Hold-to-talk anywhere** — hold `Ctrl+Win`, speak, release; text lands in
   the focused input of any app. Double-tap for hands-free lock, `Esc` cancels.
2. **Live pill overlay (v0.2 redesign)** — 680px, auto-height 2–6 rows,
   rounded translucent, Nirmala UI, waveform bars, language + mode badges,
   timer + word count, lock indicator, double-buffered (no flicker),
   committed text solid / live tail dimmed, never steals focus, DPI aware.
3. **Long dictation never loses text (v0.2)** — sessions rotate every 60 s
   at sentence boundaries into durable segments; accumulated text is
   written to a crash-safe draft every 2 s and recovered into History on
   next start; history is saved *before* insert, and a failed insert copies
   the text to the clipboard instead of dropping it.
4. **Preloaded resident model (v0.2)** — Sinhala loads at startup
   (`preload: si|en|both|none`), tray tooltip shows Ready; dictation
   starts instantly, mic audio buffers during session spin-up so early
   words don't clip.
5. **Raw / Clean / Meaning modes (v0.2)** — tray-switchable. Meaning
   recreates intent rule-based: mishearing phrases (`ටයිනීස් සාර්`→TinyASR,
   `motor එක`→model එක), self-corrections ("Tuesday, wait no, Friday" →
   Friday), repeated-word removal, paragraph polish, capitalisation.
   Honest limit: no local LLM rewrite yet (see below).
6. **Correction dictionary + quick-add (v0.2)** — seeded loanword fixes,
   expanded seed list merged into existing configs; tray
   "Add correction…" dialog teaches a word (also added to vocabulary).
7. **Vocabulary biasing (v0.2)** — dictionary values + `vocabulary` list are
   fed to TinyASR context biasing, so names/jargon are heard right, not
   only fixed afterwards.
8. **Voice commands** — "new line / අලුත් පේළිය", "new paragraph / අලුත් ඡේදය",
   "delete that / ඒක මකන්න" (drops the last sentence of this dictation).
9. **Snippets** — say a trigger phrase, get the expansion (email, thanks, …).
   Editable JSON.
10. **Filler removal + tidy** — um/uh removed, spacing/punctuation cleaned.
11. **Per-app profiles** — terminal/VS Code = exact mode (no cleanup),
    chat apps = casual (no trailing period), everything else normal.
12. **Per-app language memory** — exe→language remembered after each
    dictation and applied automatically next time in that app.
13. **Local history** — last 200 dictations (text only, audio never stored),
    re-copy from tray menu. Words/time-saved stats in tray menu.
14. **Clipboard-safe paste** — previous clipboard text saved and restored
    (restore delay scales with text length for slow apps); Unicode typing
    fallback; refuses password fields (best-effort detection).
15. **Speed (v0.2)** — beam 2 + low-CPU greedy mid-sentence re-decodes,
    320 ms audio blocks, coalesced UI updates: ~3.3× realtime on the
    reference i7 (v0.1: ~1.9×), smoother partials.

## Partial
16. **Singlish Latin output mode** — config flag + small common-word
    transliteration table; full Sinhala→Latin scheme still needed.
17. **Whisper/quiet mode** — mic gain setting exists; automatic gain based on
    measured level is not implemented.
18. **Auto language (si/en)** — manual tray switch + per-app memory work;
    `tinylid` automatic detection per utterance is the next step.

## Todo
19. **Dictionary auto-learn** — detect a correction made right after
    dictation and offer to remember it (quick-add dialog exists; the
    automatic detection is the remaining piece).
20. **File / meeting transcription** — drag a wav/mp3 in, get text + `.srt`
    subtitles with word timestamps (TinyASR file API supports this).
21. **First-run onboarding tour** — 60-second guided setup: mic test, try the
    hotkey in a sandbox box, pick languages. (No dummy screens; real flow.)
22. **Mouse-button trigger** — hold a side mouse button to talk.
23. **Send-on-command** — say "send it / යවන්න" to press Enter in chat apps
    (per-app opt-in only).
24. **Number/date/phone formatting** — "zero seven seven…" → `077…`,
    spoken dates → `2027-01-01`, money, percentages.
25. **Encrypted history** — optional passphrase/DPAPI encryption at rest.
26. **Undo last dictation** — hotkey removes exactly what was just inserted.
27. **Start with Windows** toggle + auto-update check (opt-in, signed).
28. **Android IME keyboard** then **Mac menu-bar app** — same Rust core,
    platform shells (in that order, per Thenura).

## Explicitly not doing (for now)
- Cloud LLM cleanup (Wispr-style rewriting): breaks offline/privacy promise.
- Local LLM rewrite: a useful model adds ~500 MB–2 GB and seconds of
  latency; Meaning mode's rules cover the common mishearings at zero size.
  Revisit as an optional download if users ask for true rewriting.
- Accounts, telemetry, storing audio by default.
