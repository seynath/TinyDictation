//! User-editable JSON config + local history + crash-safe draft.
//! Everything lives next to the exe (portable) under `config\` and `data\`;
//! no account, no cloud, no telemetry.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn default_language() -> String { "si".to_string() }
fn default_output_mode() -> String { "native".to_string() }
fn default_cleanup_mode() -> String { "meaning".to_string() }
fn default_preload() -> String { "si".to_string() }
fn default_beam() -> usize { 2 }
fn default_true() -> bool { true }
fn default_segment_seconds() -> u64 { 60 }
fn default_mic_gain() -> f32 { 1.0 }
fn default_insert_method() -> String { "paste".to_string() }

/// Seeded correction dictionary: English loanwords as Sinhala dictation
/// commonly mishears them. Merged into existing configs on load (missing
/// keys only — user edits always win).
pub fn seeded_dictionary() -> Vec<(&'static str, &'static str)> {
    vec![
        ("distop", "desktop"),
        ("brows", "browser"),
        ("penly", "friendly"),
        ("inbeat", "inbuilt"),
        ("ටයිනීස්", "TinyASR"),
        ("ඇප්ලිකේෂන්", "application"),
        ("applicaton", "application"),
        ("appliction", "application"),
        ("sofware", "software"),
        ("softwere", "software"),
        ("shotcut", "shortcut"),
        ("shortcat", "shortcut"),
        ("androi", "Android"),
        ("windos", "Windows"),
        ("keybord", "keyboard"),
        ("keyboad", "keyboard"),
        ("microfone", "microphone"),
        ("micraphone", "microphone"),
        ("transcipt", "transcript"),
        ("transkript", "transcript"),
        ("dictaton", "dictation"),
        ("languge", "language"),
        ("langage", "language"),
        ("modle", "model"),
        ("downlod", "download"),
        ("dowload", "download"),
        ("updete", "update"),
        ("improvment", "improvement"),
        ("convenince", "convenience"),
        ("convinience", "convenience"),
        ("watsapp", "WhatsApp"),
        ("whatsap", "WhatsApp"),
        ("telegam", "Telegram"),
        ("telegrm", "Telegram"),
        ("wisper", "Wispr"),
        ("whisperflow", "Wispr Flow"),
    ]
}

pub fn seeded_vocabulary() -> Vec<String> {
    [
        "TinyASR", "TinyDictation", "Wispr Flow", "WhatsApp", "Telegram",
        "Android", "Windows", "desktop", "browser", "application",
        "shortcut", "keyboard", "microphone", "transcript", "dictation",
        "offline", "Sinhala", "Singlish", "model", "download", "update",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Config {
    /// "si" | "en" — language of the next dictation (tray menu switches it).
    #[serde(default = "default_language")]
    pub language: String,
    /// Output mode: "native" (Sinhala script) | "singlish" (partial, see MAGIC.md).
    #[serde(default = "default_output_mode")]
    pub output_mode: String,
    /// Cleanup mode: "raw" | "clean" | "meaning" (tray menu switches it).
    #[serde(default = "default_cleanup_mode")]
    pub cleanup_mode: String,
    /// Keep model(s) resident from startup: "si" | "en" | "both" | "none".
    #[serde(default = "default_preload")]
    pub preload: String,
    /// Beam width of TinyASR full-context re-decodes (1 = greedy/fastest).
    #[serde(default = "default_beam")]
    pub beam: usize,
    /// Greedy mid-sentence re-decodes, beam only at sentence ends (smoother).
    #[serde(default = "default_true")]
    pub low_cpu: bool,
    /// Rotate to a fresh ASR session after this many seconds of dictation
    /// (at a sentence boundary) so long dictation never depends on one
    /// session's context. 0 disables rotation.
    #[serde(default = "default_segment_seconds")]
    pub segment_seconds: u64,
    #[serde(default)]
    pub dictionary: BTreeMap<String, String>,
    #[serde(default)]
    pub snippets: BTreeMap<String, String>,
    #[serde(default)]
    pub fillers: Vec<String>,
    /// Words fed to the recogniser's context biasing (names, jargon).
    #[serde(default)]
    pub vocabulary: Vec<String>,
    /// exe name (lowercase) -> "exact" | "casual" | "normal"
    #[serde(default)]
    pub app_profiles: BTreeMap<String, String>,
    /// exe name -> language remembered for that app (magic: per-app language).
    #[serde(default)]
    pub app_language: BTreeMap<String, String>,
    /// Mic gain multiplier; >1 helps whisper/quiet speech.
    #[serde(default = "default_mic_gain")]
    pub mic_gain: f32,
    #[serde(default = "default_insert_method")]
    pub insert_method: String, // "paste" | "type"
}

impl Default for Config {
    fn default() -> Self {
        let mut dictionary = BTreeMap::new();
        for (k, v) in seeded_dictionary() {
            dictionary.insert(k.to_string(), v.to_string());
        }
        let mut snippets = BTreeMap::new();
        snippets.insert("my email".to_string(), "hello@example.com".to_string());
        snippets.insert("ස්තූතියි".to_string(), "බොහොම ස්තූතියි!".to_string());
        let mut app_profiles = BTreeMap::new();
        for exe in ["windowsterminal.exe", "powershell.exe", "cmd.exe", "code.exe", "devenv.exe"] {
            app_profiles.insert(exe.to_string(), "exact".to_string());
        }
        for exe in ["whatsapp.exe", "telegram.exe", "discord.exe", "slack.exe"] {
            app_profiles.insert(exe.to_string(), "casual".to_string());
        }
        Config {
            language: default_language(),
            output_mode: default_output_mode(),
            cleanup_mode: default_cleanup_mode(),
            preload: default_preload(),
            beam: default_beam(),
            low_cpu: true,
            segment_seconds: default_segment_seconds(),
            dictionary,
            snippets,
            fillers: ["um", "uh", "er", "අම්", "ඒ කියන්නේ"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            vocabulary: seeded_vocabulary(),
            app_profiles,
            app_language: BTreeMap::new(),
            mic_gain: 1.0,
            insert_method: default_insert_method(),
        }
    }
}

impl Config {
    /// Add newly seeded entries to an older config without overwriting
    /// anything the user changed. Returns true if something was added.
    pub fn merge_seeds(&mut self) -> bool {
        let mut changed = false;
        for (k, v) in seeded_dictionary() {
            if !self.dictionary.contains_key(k) {
                self.dictionary.insert(k.to_string(), v.to_string());
                changed = true;
            }
        }
        if self.vocabulary.is_empty() {
            self.vocabulary = seeded_vocabulary();
            changed = true;
        }
        if self.fillers.is_empty() {
            self.fillers = Config::default().fillers;
            changed = true;
        }
        changed
    }

    pub fn preload_langs(&self) -> Vec<&'static str> {
        match self.preload.as_str() {
            "both" => vec!["si", "en"],
            "en" => vec!["en"],
            "none" => vec![],
            _ => vec!["si"],
        }
    }
}

pub fn base_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            // target\release -> project root is three levels up in dev layout;
            // a shipped portable folder keeps config next to the exe.
            let dev_root = dir.join("..").join("..");
            if dev_root.join("Cargo.toml").exists() {
                return dev_root.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
            }
            return dir.to_path_buf();
        }
    }
    PathBuf::from(".")
}

pub fn config_path() -> PathBuf {
    base_dir().join("config").join("config.json")
}

pub fn load() -> Config {
    let path = config_path();
    if let Ok(text) = std::fs::read_to_string(&path) {
        if let Ok(mut cfg) = serde_json::from_str::<Config>(&text) {
            if cfg.merge_seeds() {
                save(&cfg);
            }
            return cfg;
        }
    }
    let cfg = Config::default();
    save(&cfg);
    cfg
}

pub fn save(cfg: &Config) {
    let path = config_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(cfg) {
        let _ = std::fs::write(path, text);
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub at_unix: u64,
    pub lang: String,
    pub app: String,
    pub text: String,
}

pub fn history_path() -> PathBuf {
    base_dir().join("data").join("history.json")
}

pub fn load_history() -> Vec<HistoryEntry> {
    std::fs::read_to_string(history_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Audio is never stored. Only final text, capped at 200 entries.
pub fn push_history(entry: HistoryEntry) {
    let mut hist = load_history();
    hist.push(entry);
    if hist.len() > 200 {
        let drop = hist.len() - 200;
        hist.drain(..drop);
    }
    let path = history_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(&hist) {
        let _ = std::fs::write(path, text);
    }
}

// ---- crash-safe draft -------------------------------------------------
// While dictating, the accumulated text is written here every couple of
// seconds. If the app dies mid-dictation (or insert fails), the text is
// recovered into history on next start instead of vanishing.

#[derive(Clone, Serialize, Deserialize)]
pub struct Draft {
    pub at_unix: u64,
    pub lang: String,
    pub app: String,
    pub text: String,
}

pub fn draft_path() -> PathBuf {
    base_dir().join("data").join("draft.json")
}

pub fn save_draft(draft: &Draft) {
    let path = draft_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string(draft) {
        // Write-then-rename so a crash mid-write can't corrupt the draft.
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

pub fn clear_draft() {
    let _ = std::fs::remove_file(draft_path());
}

/// Take a leftover draft (previous dictation never finished cleanly).
pub fn take_draft() -> Option<Draft> {
    let text = std::fs::read_to_string(draft_path()).ok()?;
    clear_draft();
    let draft: Draft = serde_json::from_str(&text).ok()?;
    if draft.text.trim().is_empty() {
        None
    } else {
        Some(draft)
    }
}

pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Stats for the "time saved" magic: words dictated vs typing at 40 wpm.
pub fn stats_line() -> String {
    let hist = load_history();
    let words: usize = hist.iter().map(|h| h.text.split_whitespace().count()).sum();
    let typing_min = words as f64 / 40.0;
    format!(
        "{} dictations, {} words — about {:.0} minutes of typing saved",
        hist.len(),
        words,
        typing_min
    )
}
