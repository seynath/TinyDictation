# Third-Party Notices — TinyDictation

TinyDictation includes third-party software and model files listed below.
Each component remains under its own licence; nothing here re-licenses
third-party work. Full licence texts are in `LICENSES/`.
This file must ship with every installer / portable zip / store build.

Audit basis (2027-01-01, v0.3 commit 284dbb7): `vendor/tinyasr/LICENSE`,
`vendor/tinyasr/Cargo.toml`, `vendor/tinyasr/README.md` (License section),
`Cargo.lock`, and `cargo tree --edges normal --target x86_64-pc-windows-msvc`
plus `cargo metadata` licence fields.

## 1. TinyASR (engine + ASR models + tinylid + tinypar) — Apache-2.0

- Copyright / authors: TinyASR by Telegram Messenger / dkaraush
  (repository: https://github.com/dkaraush/tinyasr ;
  models: https://huggingface.co/TelegramMessenger/TinyASR).
- Licence: Apache License 2.0 — see `LICENSES/Apache-2.0.txt`
  (copied verbatim from `vendor/tinyasr/LICENSE`).
- Upstream wording (`vendor/tinyasr/README.md`, "License"):
  > tinyasr, including the model files in `models/`, is licensed under
  > the Apache License 2.0.
- This covers, as shipped by TinyDictation:
  - the `tinyasr` Rust library (vendored at `vendor/tinyasr`, v0.1.0),
    including the `tinylid` spoken-language-identification code
    (`src/lid/`, `include/tinylid.h`) and the `tinypar` paragraph
    formatting code (`src/tinypar.rs`) — upstream presents both as
    part of the tinyasr library; no separate licence file for either
    was found in the vendored tree;
  - model pack `gu-bn-pa-si-or-as.tzf` (Sinhala pack; also Gujarati,
    Bengali, Punjabi, Odia, Assamese) — 40.81 MiB uncompressed,
    36.52 MiB as shipped `.tzf.gz`;
  - model pack `en-es-it-pt.tzf` (English pack; also Spanish, Italian,
    Portuguese) — 35.21 MiB / 30.71 MiB `.gz`;
  - `tinylid.bin` (language ID, 4-bit Whisper-tiny encoder per upstream
    README) — 4.24 MiB / 3.70 MiB `.gz`;
  - `tinypar.tpar` (paragraph splitting) — 0.77 MiB / 0.68 MiB `.gz`.
- Attribution: "Speech recognition powered by TinyASR
  (Telegram Messenger / dkaraush), Apache-2.0."
- Trademarks: Apache-2.0 grants no trademark rights. Do not use the
  Telegram name/logo to imply endorsement. See `docs/LICENSING.md`.
- Note: the vendored tree contains 41 model files (~all languages).
  TinyDictation ships ONLY the two packs + aux files above; the other
  packs must not be bundled (size, and needless redistribution).

## 2. Training-data attribution — YODAS v3, CC BY 3.0

Upstream wording (`vendor/tinyasr/README.md`, "License"), verbatim:

> Models were trained primarily on YODAS v3
> (https://huggingface.co/datasets/espnet/yodas3) (ESPnet,
> CC BY 3.0 — https://creativecommons.org/licenses/by/3.0/),
> a corpus of Creative Commons-licensed YouTube audio; see the
> dataset card for per-source attribution.

Attribution notice (keep in product credits / notices):
"TinyASR models were trained primarily on YODAS v3 (ESPnet),
licensed under CC BY 3.0; see the YODAS v3 dataset card for
per-source attribution." See `LICENSES/CC-BY-3.0-attribution.txt`.
The Uzbek-model collaboration credit in upstream README (kotib.ai)
does not apply: TinyDictation does not ship the Uzbek pack.

## 3. Silero VAD — MIT

- `silero_vad.onnx` (voice activity detection) — 2.10 MiB / 1.85 MiB `.gz`.
- Copyright (c) 2020-present Silero Team. MIT License —
  see `LICENSES/MIT.txt`. Upstream: https://github.com/snakers4/silero-vad
  (upstream tinyasr README: "Voice activity detection uses Silero VAD (MIT)").

## 4. Rust crates linked into the Windows binary

From `cargo tree --target x86_64-pc-windows-msvc` (normal edges) and
`cargo metadata` licence fields. All permissive; **no GPL/LGPL/AGPL,
no copyleft** in the shipped binary.

| Crate | Version | Licence (SPDX, as declared) |
|---|---|---|
| tinyasr (vendored) | 0.1.0 | Apache-2.0 |
| cpal | 0.15.3 | Apache-2.0 |
| dasp_sample | 0.11.0 | MIT OR Apache-2.0 |
| windows | 0.54.0, 0.58.0 | MIT OR Apache-2.0 |
| windows-core | 0.54.0, 0.58.0 | MIT OR Apache-2.0 |
| windows-result | 0.1.2, 0.2.0 | MIT OR Apache-2.0 |
| windows-strings | 0.1.0 | MIT OR Apache-2.0 |
| windows-targets | 0.52.6 | MIT OR Apache-2.0 |
| windows_x86_64_msvc | 0.52.6 | MIT OR Apache-2.0 |
| serde | 1.0.230 | MIT OR Apache-2.0 |
| serde_core | 1.0.230 | MIT OR Apache-2.0 |
| serde_json | 1.0.158 | MIT OR Apache-2.0 |
| itoa | 1.0.19 | MIT OR Apache-2.0 |
| memchr | 2.8.4 | Unlicense OR MIT |
| zmij | 1.0.23 | MIT |
| flate2 | 1.2.0 | MIT OR Apache-2.0 |
| crc32fast | 1.5.6 | MIT OR Apache-2.0 |
| cfg-if | 1.0.5 | MIT OR Apache-2.0 |
| miniz_oxide | 0.9.1 | MIT OR Zlib OR Apache-2.0 |
| adler2 | 2.0.1 | 0BSD OR MIT OR Apache-2.0 |
| simd-adler32 | 0.3.10 | MIT |

Where a crate offers a choice ("OR"), TinyDictation relies on the
MIT / Apache-2.0 option; the corresponding texts are in `LICENSES/`.

### Build-time only (not shipped in the binary)
serde_derive 1.0.230, proc-macro2 1.0.113, quote 1.0.47,
syn 2.0.119 / 3.0.15, windows-implement 0.58.0, windows-interface 0.58.0
(all MIT OR Apache-2.0) and unicode-ident 1.0.27
((MIT OR Apache-2.0) AND Unicode-3.0). Proc-macro code runs at build
time; it is listed for completeness.

### In Cargo.lock but NOT in the Windows binary
`Cargo.lock` (131 packages) also resolves other platforms
(macOS/Android/WASM/Linux deps of cpal etc.). None of those are in the
Windows exe. One to know about: `r-efi 7.2.0` declares
"MIT OR Apache-2.0 OR LGPL-2.1-or-later" — it is not in the Windows
dependency tree, and even where present the MIT/Apache option can be
chosen; it does not impose LGPL on TinyDictation. Re-run this audit
whenever dependencies change, especially before Android/Mac builds.

### Added in v0.5 (opt-in AI polish HTTP)

| Crate | Version | Licence (SPDX, as declared) |
|---|---|---|
| ureq | 2.12.1 | MIT OR Apache-2.0 |
| rustls | 0.23.49 | Apache-2.0 OR ISC OR MIT |
| rustls-webpki / untrusted | 0.103.17 / 0.9.0 | ISC |
| ring | 0.17.14 | Apache-2.0 AND ISC |
| webpki-roots | 0.26.11, 1.0.12 | CDLA-Permissive-2.0 (Mozilla root list data) |
| url / idna / form_urlencoded / percent-encoding | 2.5.9 / 1.1.0 / 1.2.3 / 2.3.2 | MIT OR Apache-2.0 |
| idna_adapter / utf8_iter / utf_types | 1.2.2 / 1.1.0 / 1.0.0 | Apache-2.0 OR MIT |
| icu_* / litemap / tinystr / writeable / yoke / zerovec / zerotrie / potential_utf | 2.4.0 etc. | Unicode-3.0 |
| subtle | 2.6.1 | BSD-3-Clause |
| base64 / log / once_cell / getrandom / smallvec / zeroize | — | MIT OR Apache-2.0 |

All permissive; no GPL/LGPL/AGPL. No LLM model weights are bundled:
local models are the user's own Ollama/LM Studio/etc. installs, and
cloud models are accessed with the user's own API key.

## 5. What is NOT included
No other third-party code, fonts, icons, or datasets are knowingly
bundled. If an icon/font/sound is added (v0.4 UI slice), its
licence must be added here before release.

Installer built with Inno Setup (Jordan Russell / Martijn Laan); its licence permits use including commercial applications, with copyright notices retained in the installer.
