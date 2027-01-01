//! TinyASR engine wrapper: model-pack management + streaming session.
//! Audio contract: mono f32 @ 16 kHz in [-1, 1]. One language per session;
//! Sinhala and English live in different packs, so switching reloads (~1 s).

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

    pub fn session(&self) -> Result<Session<'_>, String> {
        Ok(Session {
            inner: tinyasr::Session::new(&self.models, &self.lang, Default::default())?,
            committed: String::new(),
            partial: String::new(),
        })
    }

    /// Whole-file transcription via the streaming session (second pass runs
    /// inside TinyASR at pauses/finish). Returns (text, realtime factor).
    pub fn transcribe(&self, samples: &[f32]) -> (String, f64) {
        let started = std::time::Instant::now();
        let mut session = self.session().expect("session");
        for chunk in samples.chunks(8_000) {
            session.push(chunk);
        }
        let text = session.finish();
        let audio_s = samples.len() as f64 / 16_000.0;
        let elapsed = started.elapsed().as_secs_f64();
        (text, if elapsed > 0.0 { audio_s / elapsed } else { 0.0 })
    }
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

impl Session<'_> {
    fn handle(&mut self, events: Vec<tinyasr::Event>) {
        for event in events {
            match event {
                tinyasr::Event::Commit(words) => {
                    words_to_text(&words, &mut self.committed);
                    self.partial.clear();
                }
                tinyasr::Event::Replace(words) => {
                    self.committed.clear();
                    words_to_text(&words, &mut self.committed);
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

    /// Feed audio; returns current display text (committed + partial).
    pub fn push(&mut self, samples: &[f32]) -> String {
        let events = self.inner.push(samples);
        self.handle(events);
        self.display()
    }

    pub fn display(&self) -> String {
        let mut out = self.committed.clone();
        if !self.partial.is_empty() {
            if !out.is_empty() && !out.ends_with([' ', '\n']) {
                out.push(' ');
            }
            out.push_str(&self.partial);
        }
        out
    }

    pub fn finish(mut self) -> String {
        let events = self.inner.finish();
        self.handle(events);
        self.display().trim().to_string()
    }
}
