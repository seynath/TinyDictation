# Licensing — plain English (not legal advice)

TinyDictation is **open source under Apache-2.0** (Thenura's decision,
2027-01-01). This page explains what that means and what the
third-party licences require. It is a plain-English summary, **not
legal advice**; for a paid/commercial launch, get a lawyer to check.

## The short version

| | |
|---|---|
| **You (and anyone) CAN** | Use, copy, modify, distribute and **sell** TinyDictation and derivatives, charge money, use it commercially, keep your own *additional* code closed if you fork it (Apache-2.0 allows that), patent-wise you're protected by Apache's patent grant. |
| **You MUST** | Keep the `LICENSE` (Apache-2.0), `NOTICE`, `THIRD_PARTY_NOTICES.md` and `LICENSES/` files in every copy/installer/zip; keep copyright/attribution notices (TinyASR/TelegramMessenger/dkaraush, Silero Team, YODAS v3 CC BY credit, Rust crates); mark files you changed (Apache §4b); state changes if you redistribute modified TinyASR. |
| **You MUST NOT** | Use Telegram's, Wispr's (Wispr Flow), or anyone else's name/logo/trademarks to imply endorsement or affiliation (Apache grants **no** trademark rights); remove licence notices; claim the TinyASR models are your own work; re-license third-party parts under different terms. |

## Why Apache-2.0 for our own code (recommendation: yes)

- It matches TinyASR (Apache-2.0) and most Rust crates (MIT/Apache),
  so the whole bundle is one simple, permissive story. `Cargo.toml`
  already declares `license = "Apache-2.0"` — no change needed.
- It has an explicit patent grant + retaliation clause (MIT doesn't),
  which matters a bit for speech tech.
- It still lets Thenura sell support, hosted services, premium
  builds, or dual-license his own code later (he owns the copyright;
  contributors license under Apache-2.0 per `CONTRIBUTING.md` —
  inbound = outbound, no CLA for now; revisit a CLA/DCO if dual
  licensing ever becomes a real plan, because without one he cannot
  re-license *contributors'* code).
- No reason found to choose otherwise. Copyleft (GPL) would be legal
  too but would shrink adoption and clash with the permissive stack.

## What we audited (2027-01-01, v0.3 284dbb7)

Full table: `THIRD_PARTY_NOTICES.md`. Summary:

- **TinyASR engine + models + tinylid + tinypar: Apache-2.0.**
  Evidence in-tree: `vendor/tinyasr/LICENSE` (full Apache text),
  `vendor/tinyasr/Cargo.toml` (`license = "Apache-2.0"`), README
  "License" section: "tinyasr, including the model files in
  `models/`, is licensed under the Apache License 2.0."
  Pinned vendored commit `388ffb2eb7d3ba39d9c6b39272f2d6a47b1dc454`
  (2027-01-01). ⚠️ History worth knowing: web sources report TinyASR
  was GPL-3.0 until ~29 Dec 2026, then relicensed to Apache-2.0.
  Our pinned commit post-dates that and carries the Apache licence —
  keep the pin and this evidence; do not swap in an older GPL-era
  copy of the models/code.
- **Training data: YODAS v3 (ESPnet), CC BY 3.0** — attribution
  required; wording copied in `LICENSES/CC-BY-3.0-attribution.txt`.
  We don't redistribute the dataset, only models trained on it.
- **Silero VAD (`silero_vad.onnx`): MIT**, © 2020-present Silero Team.
- **Rust crates in the Windows binary: all permissive**
  (MIT / Apache-2.0 / Unlicense / 0BSD / Zlib choices). v0.5 adds
  `ureq` + `rustls`/`ring`/`webpki-roots` for opt-in AI polish HTTP:
  MIT/Apache-2.0/ISC/BSD-3-Clause/Unicode-3.0/CDLA-Permissive-2.0
  (root-certificate data) — still no copyleft. AI providers/models
  themselves are the user's own installs/accounts; no model weights
  are bundled.
  **No GPL/LGPL/AGPL copyleft in the shipped binary.**
  `r-efi` (MIT OR Apache OR LGPL) appears in `Cargo.lock` for other
  platforms only, is not in the Windows tree, and the MIT/Apache
  option applies anyway.
- Models shipped: only `gu-bn-pa-si-or-as` (Sinhala pack, 36.5 MiB gz),
  `en-es-it-pt` (English pack, 30.7 MiB gz) + aux `silero_vad.onnx.gz`
  (1.9 MiB), `tinylid.bin.gz` (3.7 MiB), `tinypar.tpar.gz` (0.7 MiB).
  The vendor clone holds 41 model files — never bundle the rest.

## Name / trademark check ⚠️

Quick web search 2027-01-01: **"Tiny Dictation" already exists** — an
Android app by "Silent Miqo" (package `com.tinydictation.android`,
cloud/Deepgram-based, updated Oct 2026), and a similar "TinyDictate"
offline Android app (TinyASR-based, MIT) appeared 30–31 Dec 2026.
"TinyDictation" is descriptive and crowded. Before public launch:
consider a distinctive name, and check Sri Lanka NIPO / USPTO / EUIPO
trademark registers + Play/App Store + domain/GitHub availability.
This is a search note, not a legal clearance. Also never brand it as
Telegram/Wispr-affiliated; "powered by TinyASR" factual credit is fine.

## Distribution checklist (legal-adjacent)

- Ship `LICENSE`, `NOTICE`, `THIRD_PARTY_NOTICES.md`, `LICENSES/`
  in installer + portable zip (scripts already do). Installer shows
  Apache-2.0 as its licence page.
- **Privacy policy**: even though recognition is on-device and no
  telemetry exists, publish a short privacy policy (what is stored
  locally: history text, config; microphone use; no network calls by default, opt-in AI polish sends text to the user's chosen provider)
  before store/paid distribution — stores require one.
- **Code signing**: unsigned builds trigger Windows SmartScreen
  warnings; see `docs/RELEASING.md` for options/costs.
- Keep the audit fresh: re-run `cargo tree` licence check on every
  dependency change; add any new icon/font/sound licence to
  `THIRD_PARTY_NOTICES.md` before release.

## Sinhala summary (සරලව)

TinyDictation දැන් **open source** — Apache-2.0 licence එක යටතේ.
ඒ කියන්නේ ඕනෑම කෙනෙකුට මේක පාවිච්චි කරන්න, වෙනස් කරන්න,
බෙදාහරින්න, **විකුණන්නත්** පුළුවන් — සල්ලි අය කරන්නත් පුළුවන්.
අපි පාවිච්චි කරන TinyASR engine එකයි models ටිකයිත් Apache-2.0
නිසා ඒක ප්‍රශ්නයක් නෙවෙයි; GPL වගේ "code එක අනිවාර්යයෙන්ම open
කරන්න" කියන licence එකක් මේකේ නෑ.

කරන්න ඕන දේවල් තුනයි: (1) `LICENSE`, `NOTICE`,
`THIRD_PARTY_NOTICES.md` files ටික හැම copy එකකම තියන්න;
(2) TinyASR / Silero / YODAS credit එක අයින් කරන්න එපා;
(3) Telegram හරි Wispr හරි නම/logo එක පාවිච්චි කරලා "ඒගොල්ලෝ
අපිව endorse කරනවා" වගේ පෙන්වන්න එපා.

තව එකක්: "Tiny Dictation" කියන නමින් වෙන Android app එකක් දැනටමත්
තියෙනවා. Public launch එකට කලින් නම වෙනස් කරන එක ගැන හිතන්න
වෙනවා. මේක legal advice එකක් නෙවෙයි — විකුණන්න පටන් ගන්න කලින්
lawyer කෙනෙක්ගෙන් check කරගන්න.
