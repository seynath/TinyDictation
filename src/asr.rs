//! TinyASR engine wrapper: model-pack management + streaming session.
//! Audio contract: mono f32 @ 16 kHz in [-1, 1]. One language per session;
//! Sinhala and English live in different packs, so switching reloads (~1 s)
//! unless both are preloaded (see config `preload`).

use std::io::Read;
use std::path::PathBuf;

pub fn pack_for(lang: &str) -> &'static str {
    match lang {
        "en" => "en-es-it-pt",
        _ => "gu-bn-pa-si-or-as", // Sinhala (si) + Gujarati/Bengali/Punjabi/Odia/Assamese
    }
}

fn model_dirs() -> Vec<PathBuf> {
    let base = crate::config::base_dir();
    vec![
        base.join("models"),
        base.join("vendor").join("tinyasr").join("models"),
    ]
}

/// Find `name` (e.g. "gu-bn-pa-si-or-as.tzf") decompressed, gunzipping the
/// shipped `.gz` into the local models cache on first use.
fn ensure_uncompressed(name: &str) -> Result<PathBuf, String> {
    let cache = crate::config::base_dir().join("models");
    let target = cache.join(name);
    if target.exists() {
        return Ok(target);
    }
    for dir in model_dirs() {
        let plain = dir.join(name);
        if plain.exists() {
            return Ok(plain);
        }
        let gz = dir.join(format!("{name}.gz"));
        if gz.exists() {
            std::fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
            let file = std::fs::File::open(&gz).map_err(|e| e.to_string())?;
            let mut decoder = flate2::read::GzDecoder::new(file);
            let mut bytes = Vec::new();
            decoder
                .read_to_end(&mut bytes)
                .map_err(|e| format!("gunzip {}: {e}", gz.display()))?;
            std::fs::write(&target, &bytes).map_err(|e| e.to_string())?;
            return Ok(target);
        }
    }
    Err(format!(
        "model file {name} not found in models\\ or vendor\\tinyasr\\models\\"
    ))
}

#[derive(Clone, Copy)]
pub struct SessionOpts {
    pub beam: usize,
    pub low_cpu: bool,
}

impl Default for SessionOpts {
    fn default() -> Self {
        SessionOpts { beam: 2, low_cpu: true }
    }
}

pub struct Engine {
    models: tinyasr::Models,
    pub lang: String,
}

impl Engine {
    pub fn load(lang: &str) -> Result<Engine, String> {
        let pack = pack_for(lang);
        let asr_path = ensure_uncompressed(&format!("{pack}.tzf"))?;
        let vad_path = ensure_uncompressed("silero_vad.onnx")?;
        let mut models = tinyasr::Models::load_file(&asr_path, &vad_path)
            .map_err(|e| format!("tinyasr load: {e}"))?;
        models.set_threads(4);
        // Optional paragraph model, if shipped alongside the packs.
        for name in ["tinypar.tpar", "tinypar.bin"] {
            if let Ok(path) = ensure_uncompressed(name) {
                if let Ok(bytes) = std::fs::read(&path) {
                    let _ = models.set_para(Some(&bytes));
                }
                break;
            }
        }
        Ok(Engine { models, lang: lang.to_string() })
    }

    /// New streaming session. `vocabulary` phrases bias the recogniser
    /// itself toward names/jargon (TinyASR context biasing), so "TinyASR"
    /// is heard correctly instead of only fixed afterwards.
    pub fn session(&self, opts: SessionOpts, vocabulary: &[String]) -> Result<Session<'_>, String> {
        let options = tinyasr::Options {
            beam: opts.beam.max(1),
            low_cpu: opts.low_cpu,
            ..Default::default()
        };
        let mut inner = tinyasr::Session::new(&self.models, &self.lang, options)?;
        if !vocabulary.is_empty() {
            let phrases: Vec<&str> = vocabulary.iter().map(|s| s.as_str()).collect();
            inner.set_context_phrases(&phrases, 0.0);
        }
        Ok(Session { inner, committed: String::new(), partial: String::new() })
    }

    /// Whole-file transcription, segmented: a fresh session every
    /// `segment_seconds` so arbitrarily long audio never depends on one
    /// session's context. Returns (text, realtime factor, segment count).
    pub fn transcribe(
        &self,
        samples: &[f32],
        opts: SessionOpts,
        vocabulary: &[String],
        segment_seconds: u64,
    ) -> (String, f64, usize) {
        let started = std::time::Instant::now();
        let seg_len = if segment_seconds == 0 {
            samples.len().max(1)
        } else {
            (segment_seconds as usize * 16_000).max(16_000)
        };
        let mut acc = TextAccumulator::new();
        let mut segments = 0usize;
        for seg in samples.chunks(seg_len) {
            segments += 1;
            let mut session = self.session(opts, vocabulary).expect("session");
            for chunk in seg.chunks(5_120) {
                session.push(chunk);
            }
            acc.rotate(session.finish());
        }
        let audio_s = samples.len() as f64 / 16_000.0;
        let elapsed = started.elapsed().as_secs_f64();
        (
            acc.finish(""),
            if elapsed > 0.0 { audio_s / elapsed } else { 0.0 },
            segments,
        )
    }

    /// Whole-file transcription keeping TinyASR's sentence pieces and
    /// their word timings (for SRT/subtitle export). Empty on failure
    /// (e.g. language not in this pack) rather than panicking.
    pub fn transcribe_timed(
        &self,
        samples: &[f32],
        opts: SessionOpts,
        vocabulary: &[String],
    ) -> Vec<TimedPiece> {
        let mut inner =
            match tinyasr::Transcription::new(&self.models, &self.lang, opts.beam.max(1)) {
                Ok(inner) => inner,
                Err(_) => return Vec::new(),
            };
        if !vocabulary.is_empty() {
            let phrases: Vec<&str> = vocabulary.iter().map(|s| s.as_str()).collect();
            let _ = inner.set_context_phrases(&phrases, 0.0);
        }
        for chunk in samples.chunks(16_000) {
            let _ = inner.push(chunk);
        }
        let _ = inner.finish();
        let mut pieces = Vec::new();
        for words in inner {
            let (Some(first), Some(last)) = (words.first(), words.last()) else {
                continue;
            };
            let text = words_to_string(&words);
            let text = text.trim().to_string();
            if text.is_empty() {
                continue;
            }
            pieces.push(TimedPiece {
                start: first.start,
                end: last.end.max(first.start),
                text,
            });
        }
        pieces
    }
}

/// One sentence-sized piece of a timed transcription (seconds from the
/// start of the audio).
#[derive(Clone, Debug)]
pub struct TimedPiece {
    pub start: f32,
    pub end: f32,
    pub text: String,
}

/// Load the tinylid spoken-language detector, with Silero VAD attached
/// when available so it only hears speech, not silence/music.
/// (Vendored tinyasr exposes `lid::Model::from_bytes`, not a from_file.)
pub fn load_lid() -> Result<tinyasr::lid::Model, String> {
    let path = ensure_uncompressed("tinylid.bin")?;
    let bytes = std::fs::read(&path)
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut model = tinyasr::lid::Model::from_bytes(&bytes)
        .map_err(|e| format!("tinylid load: {e}"))?;
    if let Ok(vad_path) = ensure_uncompressed("silero_vad.onnx") {
        if let Ok(vad_bytes) = std::fs::read(&vad_path) {
            let _ = model.set_vad(&vad_bytes);
        }
    }
    Ok(model)
}

/// Detect Sinhala vs English in 16 kHz mono samples.
/// Returns (language code, probability); None = no speech found.
/// The probability is relative to these two candidates only.
pub fn detect_language(
    lid: &tinyasr::lid::Model,
    samples: &[f32],
) -> Option<(String, f32)> {
    lid.detect(samples, &["si", "en"])
}

/// Render timed pieces as an SRT subtitle file body.
pub fn to_srt(pieces: &[TimedPiece]) -> String {
    let mut out = String::new();
    for (i, piece) in pieces.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            i + 1,
            srt_timestamp(piece.start),
            srt_timestamp(piece.end.max(piece.start)),
            piece.text.trim()
        ));
    }
    out
}

fn srt_timestamp(seconds: f32) -> String {
    // Round once in total milliseconds so 59.9999s carries into the
    // next minute instead of printing ",1000".
    let total_ms = (seconds.max(0.0) as f64 * 1000.0).round() as u64;
    let (h, rem) = (total_ms / 3_600_000, total_ms % 3_600_000);
    let (m, rem) = (rem / 60_000, rem % 60_000);
    let (s, ms) = (rem / 1000, rem % 1000);
    format!("{h:02}:{m:02}:{s:02},{ms:03}")
}

/// Durable accumulation across session rotations. Finished segments are
/// never rewritten; the live session only owns its own committed+partial.
/// This is the guarantee behind "long dictation never loses text".
#[derive(Default)]
pub struct TextAccumulator {
    segments: Vec<String>,
    committed: String,
    partial: String,
}

impl TextAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_live(&mut self, committed: &str, partial: &str) {
        self.committed = committed.to_string();
        self.partial = partial.to_string();
    }

    /// Freeze the current session's final text as a finished segment.
    /// If the live committed text is not contained in the final text
    /// (defensive: it always should be), keep it as its own segment —
    /// accumulation must never drop words.
    pub fn rotate(&mut self, final_text: String) {
        let t = final_text.trim().to_string();
        let committed = self.committed.trim().to_string();
        if !committed.is_empty() && !t.contains(&committed) {
            self.segments.push(committed);
        }
        if !t.is_empty() {
            self.segments.push(t);
        }
        self.committed.clear();
        self.partial.clear();
    }

    /// (solid text, dimmed live tail) for stable-prefix pill rendering.
    pub fn parts(&self) -> (String, String) {
        let mut solid = join_segments(&self.segments);
        if !self.committed.trim().is_empty() {
            if !solid.is_empty() {
                solid.push_str("\n\n");
            }
            solid.push_str(self.committed.trim());
        }
        (solid, self.partial.trim().to_string())
    }

    pub fn display(&self) -> String {
        let (solid, tail) = self.parts();
        if tail.is_empty() {
            solid
        } else if solid.is_empty() {
            tail
        } else {
            format!("{solid} {tail}")
        }
    }

    pub fn word_count(&self) -> usize {
        self.display().split_whitespace().count()
    }

    pub fn finish(mut self, final_text: &str) -> String {
        self.rotate(final_text.to_string());
        join_segments(&self.segments)
    }
}

pub fn join_segments(segments: &[String]) -> String {
    segments
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Rotate when the session is old enough AND we are at a sentence
/// boundary (partial empty), or unconditionally at 1.5x the limit so a
/// non-stop talker still gets bounded sessions.
pub fn should_rotate(session_audio_s: f64, partial_empty: bool, limit_s: u64) -> bool {
    if limit_s == 0 {
        return false;
    }
    let limit = limit_s as f64;
    (session_audio_s >= limit && partial_empty) || session_audio_s >= limit * 1.5
}

pub struct Session<'a> {
    inner: tinyasr::Session<'a>,
    committed: String,
    partial: String,
}

fn words_to_text(words: &[tinyasr::Word], into: &mut String) {
    for w in words {
        if !w.join && !into.is_empty() && !into.ends_with([' ', '\n']) {
            into.push(' ');
        }
        into.push_str(&w.text);
    }
}

fn words_to_string(words: &[tinyasr::Word]) -> String {
    let mut s = String::new();
    words_to_text(words, &mut s);
    s
}

/// TinyASR emits `Replace` at finish (tinypar paragraph formatting of all
/// committed words). Accept it only if it plausibly contains the same
/// text — a formatting pass must never delete a long dictation.
pub fn replace_is_safe(committed: &str, replacement: &str) -> bool {
    let old = committed.trim().chars().count();
    let new = replacement.trim().chars().count();
    old < 100 || new * 2 >= old
}

impl Session<'_> {
    fn handle(&mut self, events: Vec<tinyasr::Event>) {
        for event in events {
            match event {
                tinyasr::Event::Commit(words) => {
                    words_to_text(&words, &mut self.committed);
                    self.partial.clear();
                }
                tinyasr::Event::Replace(words) => {
                    let replacement = words_to_string(&words);
                    if replace_is_safe(&self.committed, &replacement) {
                        self.committed = replacement;
                    }
                    self.partial.clear();
                }
                tinyasr::Event::Partial { open, tail } => {
                    self.partial.clear();
                    words_to_text(&open, &mut self.partial);
                    words_to_text(&tail, &mut self.partial);
                }
                tinyasr::Event::Eou { .. } => {}
            }
        }
    }

    /// Feed audio; returns (committed, partial) for stable rendering.
    pub fn push(&mut self, samples: &[f32]) -> (&str, &str) {
        let events = self.inner.push(samples);
        self.handle(events);
        (&self.committed, &self.partial)
    }

    pub fn parts(&self) -> (&str, &str) {
        (&self.committed, &self.partial)
    }

    pub fn finish(mut self) -> String {
        let events = self.inner.finish();
        self.handle(events);
        let mut out = self.committed.trim().to_string();
        let tail = self.partial.trim();
        if !tail.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(tail);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accumulator_never_loses_segments() {
        let mut acc = TextAccumulator::new();
        acc.set_live("First segment sentence.", "partial words");
        assert_eq!(acc.display(), "First segment sentence. partial words");
        acc.rotate("First segment sentence.".into());
        acc.set_live("Second segment.", "");
        let (solid, tail) = acc.parts();
        assert_eq!(solid, "First segment sentence.\n\nSecond segment.");
        assert_eq!(tail, "");
        assert_eq!(
            acc.finish("Third and final."),
            "First segment sentence.\n\nSecond segment.\n\nThird and final."
        );
    }

    #[test]
    fn accumulator_long_dictation_word_count() {
        // Simulate 10 rotated segments of 100 words: nothing dropped.
        let mut acc = TextAccumulator::new();
        for i in 0..10 {
            let seg = vec![format!("word{i}"); 100].join(" ");
            acc.rotate(seg);
        }
        assert_eq!(acc.word_count(), 1000);
        assert_eq!(acc.finish("").split_whitespace().count(), 1000);
    }

    #[test]
    fn replace_guard_protects_long_text() {
        let long = "word ".repeat(100);
        assert!(!replace_is_safe(&long, "tiny"));
        assert!(replace_is_safe(&long, &long));
        assert!(replace_is_safe("short.", "Short!"));
    }

    #[test]
    fn srt_formatting() {
        let pieces = vec![
            TimedPiece { start: 0.0, end: 1.5, text: "Hello world.".into() },
            TimedPiece { start: 61.25, end: 3661.9999, text: "Second piece.".into() },
        ];
        assert_eq!(
            to_srt(&pieces),
            "1\n00:00:00,000 --> 00:00:01,500\nHello world.\n\n\
             2\n00:01:01,250 --> 01:01:02,000\nSecond piece.\n\n"
        );
        assert_eq!(to_srt(&[]), "");
        assert_eq!(srt_timestamp(-3.0), "00:00:00,000");
    }

    #[test]
    fn rotation_policy() {
        assert!(!should_rotate(59.0, true, 60));
        assert!(should_rotate(60.0, true, 60));
        assert!(!should_rotate(60.0, false, 60));
        assert!(should_rotate(90.0, false, 60));
        assert!(!should_rotate(10_000.0, true, 0));
    }
}
