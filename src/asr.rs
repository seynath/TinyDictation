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
    ///
    /// ROOT CAUSE of the v0.4.2 duplicate-insert bug: this used to push
    /// BOTH the live `committed` text and the session's `final_text`
    /// whenever `final_text` did not contain `committed` *verbatim*.
    /// At finish, TinyASR/tinypar reformats the whole session
    /// (paragraph breaks, punctuation), so the verbatim `contains`
    /// check failed even though the final text was the same words
    /// plus the last (previously partial) sentence. Result: the long
    /// committed paragraph appeared twice back-to-back and the final
    /// sentence once — exactly the reported screenshot, and exactly
    /// what the single 182-word history entry showed
    /// (87-word prefix repeated, then 8 new words).
    ///
    /// Fix: compare on normalised words (case/punctuation/whitespace
    /// ignored). The final text is authoritative for its session: if
    /// it contains the committed words (in order), keep ONLY the
    /// final text. Only when the two genuinely diverge (final text
    /// lost most committed words — a defensive never-lose case) are
    /// both kept, and even then identical consecutive segments are
    /// dropped by `push_segment`.
    pub fn rotate(&mut self, final_text: String) {
        let t = final_text.trim().to_string();
        let committed = self.committed.trim().to_string();
        if t.is_empty() {
            if !committed.is_empty() {
                self.push_segment(committed);
            }
        } else if committed.is_empty() || words_contained(&committed, &t) {
            self.push_segment(t);
        } else if words_contained(&t, &committed) {
            // Final text is a subset of what was already committed
            // (formatting pass shrank it): keep the fuller committed.
            self.push_segment(committed);
        } else {
            // Genuinely divergent: never silently drop either side.
            self.push_segment(committed);
            self.push_segment(t);
        }
        self.committed.clear();
        self.partial.clear();
    }

    /// Append a finished segment, dropping an identical (normalised)
    /// consecutive duplicate — segment/finalize duplication guard.
    fn push_segment(&mut self, seg: String) {
        let seg = seg.trim().to_string();
        if seg.is_empty() {
            return;
        }
        if let Some(last) = self.segments.last() {
            if normalised_words(last) == normalised_words(&seg) {
                return;
            }
        }
        self.segments.push(seg);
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

/// Words with case, punctuation and whitespace normalised away, for
/// duplication checks. Sinhala ZWJ (U+200D) is kept: it is part of
/// the word, not punctuation.
pub fn normalised_words(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|w| {
            w.chars()
                .filter(|c| c.is_alphanumeric() || *c == '\u{200d}')
                .flat_map(|c| c.to_lowercase())
                .collect::<String>()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

/// True when `needle`'s normalised words appear in `haystack` in
/// order (not necessarily contiguously) and cover at least 80% of
/// the needle — i.e. haystack is the same dictation, reformatted,
/// possibly with extra words (the final partial sentence) added.
/// Short needles (<8 words) require full containment so a common
/// short phrase cannot swallow a genuinely different segment.
pub fn words_contained(needle: &str, haystack: &str) -> bool {
    let n = normalised_words(needle);
    if n.is_empty() {
        return true;
    }
    let h = normalised_words(haystack);
    if h.len() < n.len() * 4 / 5 {
        return false;
    }
    // Longest prefix of needle matched as a subsequence of haystack.
    let mut matched = 0usize;
    for word in &h {
        if matched < n.len() && *word == n[matched] {
            matched += 1;
        }
    }
    if n.len() < 8 {
        matched == n.len()
    } else {
        matched * 5 >= n.len() * 4
    }
}

pub fn join_segments(segments: &[String]) -> String {
    let mut out: Vec<&str> = Vec::new();
    for seg in segments.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        // Identical consecutive segment guard (normalised compare).
        if let Some(last) = out.last() {
            if normalised_words(last) == normalised_words(seg) {
                continue;
            }
        }
        out.push(seg);
    }
    out.join("\n\n")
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
    fn rotate_does_not_duplicate_reformatted_final() {
        // Regression (v0.4.2 duplicate insert): live committed text is
        // one paragraph; the finish/Replace pass reformats it with a
        // paragraph break + punctuation change and appends the final
        // sentence that was still partial. Old verbatim `contains`
        // failed and BOTH copies were kept (87-word paragraph twice,
        // final sentence once in the real history entry).
        let committed: String = (0..87)
            .map(|i| format!("word{}", i % 13))
            .collect::<Vec<_>>()
            .join(" ");
        let mut acc = TextAccumulator::new();
        acc.set_live(&committed, "final partial sentence here");
        // Reformatted: paragraph break after word 78, capitalisation
        // and punctuation changed, final sentence appended.
        let words: Vec<&str> = committed.split_whitespace().collect();
        let reformatted = format!(
            "{}.\n\n{} Final sentence appears once.",
            words[..78].join(" "),
            words[78..].join(" ")
        );
        let out = acc.finish(&reformatted);
        assert_eq!(out, reformatted);
        assert_eq!(out.matches("Final sentence appears once.").count(), 1);
    }

    #[test]
    fn rotate_keeps_committed_when_final_lost_text() {
        // Defensive never-lose: final text genuinely missing the
        // committed words -> both are kept (divergent case).
        let mut acc = TextAccumulator::new();
        acc.set_live("alpha bravo charlie delta echo foxtrot golf hotel india juliet", "");
        let out = acc.finish("completely different words entirely here now please");
        assert!(out.contains("alpha bravo"), "{out}");
        assert!(out.contains("completely different"), "{out}");
    }

    #[test]
    fn identical_consecutive_segments_dropped() {
        let mut acc = TextAccumulator::new();
        acc.rotate("Same segment here.".into());
        acc.rotate("Same segment here.".into());
        acc.rotate("same segment here".into());
        assert_eq!(acc.finish(""), "Same segment here.");
        assert_eq!(
            join_segments(&["One.".into(), "One.".into(), "Two.".into()]),
            "One.\n\nTwo."
        );
    }

    #[test]
    fn words_contained_ignores_formatting() {
        assert!(words_contained(
            "hello world this is a test of the system today",
            "Hello, world!\n\nThis is a test of the system today. Extra tail."
        ));
        assert!(!words_contained(
            "hello world this is a test of the system today",
            "something else entirely was said instead here"
        ));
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
