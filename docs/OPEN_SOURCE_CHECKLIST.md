# Open-source launch checklist / integration notes

Prepared 2027-01-01 (v0.4 slice B). Repo creation/push is Thenura's
call (name/account pending) — nothing has been pushed anywhere.

## History secret / personal-data scan (done, read-only)
Scanned all blobs in commits 4048a05 (v0.1), a177017 (v0.2),
284dbb7 (v0.3) for token patterns, secret assignments, emails,
user paths, personal names:
- **No secrets, API keys, tokens, passwords, or user paths found.**
- Only email present: placeholder `hello@example.com` (seeded snippet).
- "Thenura" appears in `docs/MAGIC.md` / code comments — fine for an
  author-owned repo, remove only if anonymity is wanted.
- `config/config.json` IS tracked (all 3 commits). Contents are the
  seeded defaults (36 dictionary entries, 2 snippets incl. the
  placeholder email, 21 vocabulary words) — no personal data found —
  but it must stop being tracked so future personal dictionary/
  snippets never leak.
- **No history rewrite needed** on current evidence. If that changes:
  use `git filter-repo` on a fresh clone before first push (never
  after people have cloned), then force-push + rotate any secret.

## Integration steps (do once, in one commit, when src/ work settles)
1. `git rm --cached config/config.json` (file stays on disk;
   `.gitignore` now covers it). Ship `installer/config.template.json`
   as the fresh-install default instead.
2. Convert `vendor/tinyasr` to a submodule pinned at
   `388ffb2eb7d3ba39d9c6b39272f2d6a47b1dc454` — run
   `scripts/convert-vendor-to-submodule.ps1` (prepared, NOT run:
   it touches `.gitmodules`/index while another agent edits src/).
   Why submodule: pinned upstream, licence evidence travels with it,
   no 1.5 GB of other-language models in our repo history.
   Update process afterwards: `git -C vendor/tinyasr fetch`,
   checkout new commit, test, commit the gitlink bump; re-check
   upstream LICENSE/README licence section on every bump
   (TinyASR was GPL-3.0 before ~29 Dec 2026 — never pin a pre-Apache
   commit).
3. Add `assets/icon.ico` (UI slice) — installer picks it up
   automatically if present.
4. Decide final name (⚠️ "Tiny Dictation" Android app already exists;
   see `docs/LICENSING.md`), then create GitHub repo, push, enable
   Actions, protect `main`.
5. Add screenshots to README, privacy-policy page, release v0.4.0
   via tag (release workflow builds installer + portable zip).
