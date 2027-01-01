//! User-editable JSON config + local history. Everything lives next to the exe
//! (portable) under `config\` and `data\`; no account, no cloud, no telemetry.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Clone, Serialize, Deserialize)]
pub struct Config {
    /// "si" | "en" — language of the next dictation (tray menu switches it).
    pub language: String,
    /// Output mode: "native" (Sinhala script) | "singlish" (partial, see MAGIC.md).
    pub output_mode: String,
    pub dictionary: BTreeMap<String, String>,
    pub snippets: BTreeMap<String, String>,
    pub fillers: Vec<String>,
    /// exe name (lowercase) -> "exact" | "casual" | "normal"
    pub app_profiles: BTreeMap<String, String>,
    /// exe name -> language remembered for that app (magic: per-app language).
    pub app_language: BTreeMap<String, String>,
    /// Mic gain multiplier; >1 helps whisper/quiet speech.
    pub mic_gain: f32,
    pub insert_method: String, // "paste" | "type"
}

impl Default for Config {
    fn default() -> Self {
        let mut dictionary = BTreeMap::new();
        // Seeded from Thenura's own Sinhala dictation test (2027-01-01).
        for (k, v) in [
            ("distop", "desktop"),
            ("brows", "browser"),
            ("penly", "friendly"),
            ("inbeat", "inbuilt"),
            ("ටයිනීස්", "TinyASR"),
        ] {
            dictionary.insert(k.to_string(), v.to_string());
        }
        let mut snippets = BTreeMap::new();
        snippets.insert(
            "my email".to_string(),
            "hello@example.com".to_string(),
        );
        snippets.insert(
            "ස්තූතියි".to_string(),
            "බොහොම ස්තූතියි!".to_string(),
        );
        let mut app_profiles = BTreeMap::new();
        for exe in [
            "windowsterminal.exe",
            "powershell.exe",
            "cmd.exe",
            "code.exe",
            "devenv.exe",
        ] {
            app_profiles.insert(exe.to_string(), "exact".to_string());
        }
        for exe in ["whatsapp.exe", "telegram.exe", "discord.exe", "slack.exe"] {
            app_profiles.insert(exe.to_string(), "casual".to_string());
        }
        Config {
            language: "si".to_string(),
            output_mode: "native".to_string(),
            dictionary,
            snippets,
            fillers: ["um", "uh", "er", "අම්", "ඒ කියන්නේ"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            app_profiles,
            app_language: BTreeMap::new(),
            mic_gain: 1.0,
            insert_method: "paste".to_string(),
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
        if let Ok(cfg) = serde_json::from_str::<Config>(&text) {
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
