//! User-editable JSON config + local history + crash-safe draft.
//! Everything lives next to the exe (portable) under `config\` and `data\`;
//! no account, no cloud, no telemetry.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

fn default_language() -> String { "si".to_string() }
fn default_output_mode() -> String { "native".to_string() }
fn default_cleanup_mode() -> String { "meaning".to_string() }
fn default_ai_provider() -> String { "ollama".to_string() }
fn default_ai_base_url() -> String { "http://127.0.0.1:11434".to_string() }
fn default_ai_model() -> String { "qwen3:4b".to_string() }
fn default_preload() -> String { "si".to_string() }
fn default_beam() -> usize { 2 }
fn default_true() -> bool { true }
fn default_segment_seconds() -> u64 { 60 }
fn default_mic_gain() -> f32 { 1.0 }
fn default_insert_method() -> String { "paste".to_string() }
fn default_shortcut_preset() -> String { "ctrl_win".to_string() }
fn default_mouse_button() -> u32 { 1 }
fn default_history_shortcut() -> Vec<u32> { vec![0x11, 0x12, 0x48] } // Ctrl+Alt+H
fn default_undo_shortcut() -> Vec<u32> { vec![0x11, 0x12, 0x5A] } // Ctrl+Alt+Z
fn default_pause_shortcut() -> Vec<u32> { vec![0x11, 0x12, 0x50] } // Ctrl+Alt+P
fn default_send_apps() -> Vec<String> {
    ["whatsapp.exe", "telegram.exe", "discord.exe", "slack.exe"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

/// Whether history.json is DPAPI-encrypted on save. Mirrors
/// `Config::encrypt_history`; set by `load()`/`save()` so the history
/// functions don't need the whole config (and can't recurse into load()).
pub static ENCRYPT_HISTORY: AtomicBool = AtomicBool::new(false);

pub fn set_encrypt_history(on: bool) {
    ENCRYPT_HISTORY.store(on, Ordering::Relaxed);
}

pub fn encrypt_history_enabled() -> bool {
    ENCRYPT_HISTORY.load(Ordering::Relaxed)
}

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
    /// Cleanup mode: "raw" | "clean" | "meaning" | "ai_meaning".
    /// Default "meaning" (fully offline). "ai_meaning" is opt-in LLM
    /// polish (see ai_* fields); it falls back to Meaning on any error.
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
    /// Hold-to-talk shortcut preset: "ctrl_win" | "ctrl_fn" | "right_ctrl"
    /// | "capslock" | "ctrl_alt" | "custom" (see `custom_shortcut_vks`).
    #[serde(default = "default_shortcut_preset")]
    pub shortcut_preset: String,
    /// Virtual-key codes for the "custom" preset (all must be held).
    #[serde(default)]
    pub custom_shortcut_vks: Vec<u32>,
    /// VK code the Fn key reports on this keyboard (0 = unknown/unset;
    /// learned by the shortcut-capture UI, used by the "ctrl_fn" preset).
    #[serde(default)]
    pub fn_vk: u32,
    /// Detect si vs en with tinylid before each dictation.
    #[serde(default)]
    pub auto_language: bool,
    /// Whisper mode: auto-gain the mic so quiet speech still recognises.
    #[serde(default)]
    pub whisper_mode: bool,
    /// Hold a mouse side button to talk instead of / as well as keys.
    #[serde(default)]
    pub mouse_trigger: bool,
    /// 1 = XBUTTON1 (back), 2 = XBUTTON2 (forward).
    #[serde(default = "default_mouse_button")]
    pub mouse_button: u32,
    /// A trailing spoken "send" command presses Enter after inserting,
    /// but only in `send_apps`.
    #[serde(default)]
    pub send_on_command: bool,
    /// exe names (lowercase) where the spoken send command may press Enter.
    #[serde(default = "default_send_apps")]
    pub send_apps: Vec<String>,
    /// Launch TinyDictation at Windows login (Run registry key).
    #[serde(default)]
    pub start_on_login: bool,
    /// Short start/stop chimes around a dictation.
    #[serde(default = "default_true")]
    pub sound_cues: bool,
    /// Dictation shortcut temporarily disabled (tray pause).
    #[serde(default)]
    pub paused: bool,
    /// Input device name (see audio::list_input_devices); "" = system default.
    #[serde(default)]
    pub mic_device: String,
    /// Encrypt history.json at rest with Windows DPAPI (per-user key).
    #[serde(default)]
    pub encrypt_history: bool,
    /// First-run onboarding has been shown/completed.
    #[serde(default)]
    pub onboarding_done: bool,
    /// Write spoken numbers as digits ("twenty five" -> "25") in cleanup.
    #[serde(default = "default_true")]
    pub format_numbers: bool,
    /// Global helper chords (VK codes, all held; last key non-modifier).
    #[serde(default = "default_history_shortcut")]
    pub history_shortcut_vks: Vec<u32>,
    #[serde(default = "default_undo_shortcut")]
    pub undo_shortcut_vks: Vec<u32>,
    #[serde(default = "default_pause_shortcut")]
    pub pause_shortcut_vks: Vec<u32>,
    /// AI polish provider id (see ai::PRESETS): ollama/lmstudio/.../
    /// openai/gemini/anthropic/groq/openrouter/deepseek/mistral/
    /// together/xai/custom. Only used in ai_meaning mode.
    #[serde(default = "default_ai_provider")]
    pub ai_provider: String,
    #[serde(default = "default_ai_base_url")]
    pub ai_base_url: String,
    #[serde(default = "default_ai_model")]
    pub ai_model: String,
    /// API key, DPAPI-encrypted (hex) for this Windows user.
    /// NEVER plaintext. Empty = no key saved.
    #[serde(default)]
    pub ai_api_key_encrypted: String,
    /// AI polish timeout seconds; 0 = auto (20 local / 8 cloud).
    #[serde(default)]
    pub ai_timeout_secs: u64,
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
            shortcut_preset: default_shortcut_preset(),
            custom_shortcut_vks: Vec::new(),
            fn_vk: 0,
            auto_language: false,
            whisper_mode: false,
            mouse_trigger: false,
            mouse_button: default_mouse_button(),
            send_on_command: false,
            send_apps: default_send_apps(),
            start_on_login: false,
            sound_cues: true,
            paused: false,
            mic_device: String::new(),
            encrypt_history: false,
            onboarding_done: false,
            format_numbers: true,
            history_shortcut_vks: default_history_shortcut(),
            undo_shortcut_vks: default_undo_shortcut(),
            pause_shortcut_vks: default_pause_shortcut(),
            ai_provider: default_ai_provider(),
            ai_base_url: default_ai_base_url(),
            ai_model: default_ai_model(),
            ai_api_key_encrypted: String::new(),
            ai_timeout_secs: 0,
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

    /// Drop entries already destroyed by an encoding accident (U+FFFD
    /// replacement chars cannot be recovered); seeded entries are then
    /// re-merged by `merge_seeds`. Learned ASCII corrections survive.
    pub fn repair_mojibake(&mut self) -> bool {
        let bad = |s: &str| s.contains('\u{fffd}');
        let before = self.dictionary.len() + self.snippets.len() + self.fillers.len();
        self.dictionary.retain(|k, v| !bad(k) && !bad(v));
        self.snippets.retain(|k, v| !bad(k) && !bad(v));
        self.fillers.retain(|f| !bad(f));
        self.vocabulary.retain(|f| !bad(f));
        before != self.dictionary.len() + self.snippets.len() + self.fillers.len()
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

/// Strip a UTF-8 BOM if present. Config is written WITH a BOM (see
/// `save`) so Windows tools that guess ANSI for BOM-less UTF-8
/// (PowerShell 5.1 `Get-Content`, older Notepad) show Sinhala correctly
/// instead of mojibake; every reader here tolerates either form.
pub fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

pub fn load() -> Config {
    let path = config_path();
    if let Ok(text) = std::fs::read_to_string(&path) {
        // One-time pre-v0.4 backup before anything rewrites the file.
        let backup = path.with_file_name("config.json.bak-v03");
        if !backup.exists() {
            let _ = std::fs::copy(&path, &backup);
        }
        if let Ok(mut cfg) = serde_json::from_str::<Config>(strip_bom(&text)) {
            set_encrypt_history(cfg.encrypt_history);
            let repaired = cfg.repair_mojibake();
            if cfg.merge_seeds() || repaired {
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
    set_encrypt_history(cfg.encrypt_history);
    let path = config_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(cfg) {
        // UTF-8 with BOM: see strip_bom.
        let _ = std::fs::write(path, format!("\u{feff}{text}"));
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub at_unix: u64,
    pub lang: String,
    pub app: String,
    pub text: String,
    /// Cleanup mode the text was produced with ("raw"|"clean"|"meaning");
    /// "" for entries written before v0.3.
    #[serde(default)]
    pub mode: String,
    /// True when recovered from a crash-safe draft rather than inserted.
    #[serde(default)]
    pub recovered: bool,
    /// Word count of `text`; computed on push when left 0.
    #[serde(default)]
    pub words: usize,
    /// True when AI polish actually rewrote this entry (ai_meaning).
    #[serde(default)]
    pub ai_applied: bool,
    /// AI provider id used (or attempted) for this entry; "" if none.
    #[serde(default)]
    pub ai_provider: String,
}

pub const HISTORY_CAP: usize = 500;

/// Header of an encrypted history file: this line, then hex of the
/// DPAPI-protected JSON bytes.
const ENCRYPTED_HEADER: &str = "TDENC1\n";

pub fn history_path() -> PathBuf {
    base_dir().join("data").join("history.json")
}

pub fn load_history() -> Vec<HistoryEntry> {
    let Ok(raw) = std::fs::read_to_string(history_path()) else {
        return Vec::new();
    };
    let raw = strip_bom(&raw).to_string();
    let json = if let Some(hex) = raw
        .strip_prefix(ENCRYPTED_HEADER)
        .or_else(|| raw.strip_prefix("TDENC1\r\n"))
    {
        // Encrypted at rest: decrypt regardless of the current setting,
        // so toggling encryption off can still read (and rewrite) it.
        let Some(bytes) = hex_decode(hex.trim()) else {
            eprintln!("history: corrupt encrypted payload (bad hex)");
            return Vec::new();
        };
        let Some(json) = decrypt_history(&bytes) else {
            return Vec::new();
        };
        json
    } else {
        raw
    };
    let mut hist: Vec<HistoryEntry> = serde_json::from_str(&json).unwrap_or_default();
    for entry in &mut hist {
        if entry.words == 0 {
            entry.words = entry.text.split_whitespace().count();
        }
    }
    hist
}

/// Persist history (newest last), capped at HISTORY_CAP entries.
/// Encrypted with DPAPI when `encrypt_history_enabled()` and on Windows;
/// plaintext JSON otherwise (including the non-Windows fallback).
/// Write-then-rename so a crash mid-write can't corrupt history.
pub fn save_history(entries: &[HistoryEntry]) {
    let entries = if entries.len() > HISTORY_CAP {
        &entries[entries.len() - HISTORY_CAP..]
    } else {
        entries
    };
    let Ok(json) = serde_json::to_string_pretty(entries) else {
        return;
    };
    #[allow(unused_mut)] // only mutated on Windows (DPAPI branch)
    let mut contents = json.clone();
    if encrypt_history_enabled() {
        #[cfg(windows)]
        match dpapi_protect(json.as_bytes()) {
            Ok(sealed) => {
                contents = format!("{ENCRYPTED_HEADER}{}", hex_encode(&sealed));
            }
            Err(e) => {
                // Never lose a dictation over encryption: keep plaintext
                // and say so, rather than dropping the write entirely.
                eprintln!("history: DPAPI encrypt failed ({e}); writing plaintext");
            }
        }
        #[cfg(not(windows))]
        eprintln!("history: encrypt_history needs Windows DPAPI; writing plaintext");
    }
    let path = history_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, contents).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// Audio is never stored. Only final text, capped at HISTORY_CAP entries.
pub fn push_history(mut entry: HistoryEntry) {
    if entry.words == 0 {
        entry.words = entry.text.split_whitespace().count();
    }
    let mut hist = load_history();
    hist.push(entry);
    save_history(&hist);
}

/// Remove the entry at `index` (0 = oldest, as in load_history order).
pub fn remove_history_at(index: usize) -> bool {
    let mut hist = load_history();
    if index >= hist.len() {
        return false;
    }
    hist.remove(index);
    save_history(&hist);
    true
}

/// Remove the first entry matching both timestamp and text.
pub fn delete_history_entry(at_unix: u64, text: &str) -> bool {
    let mut hist = load_history();
    let Some(index) = hist
        .iter()
        .position(|h| h.at_unix == at_unix && h.text == text)
    else {
        return false;
    };
    hist.remove(index);
    save_history(&hist);
    true
}

/// Replace an entry's text (history editor); word count is recomputed.
pub fn update_history_text(index: usize, new_text: &str) -> bool {
    let mut hist = load_history();
    let Some(entry) = hist.get_mut(index) else {
        return false;
    };
    entry.text = new_text.to_string();
    entry.words = entry.text.split_whitespace().count();
    save_history(&hist);
    true
}

/// Re-save history in whatever form the current setting dictates.
/// Call after flipping `encrypt_history` (via config save or
/// `set_encrypt_history`): load decrypts by header, save re-encrypts
/// or writes plaintext according to the flag.
pub fn rewrite_history_encryption() {
    let hist = load_history();
    save_history(&hist);
}

/// Plain-text export of history, oldest first, one block per dictation.
pub fn export_history_txt(path: &std::path::Path) -> Result<(), String> {
    let hist = load_history();
    let mut out = String::new();
    for entry in &hist {
        out.push_str(&format!("[{}] {}", entry.at_unix, entry.lang));
        if !entry.app.is_empty() {
            out.push_str(&format!(" · {}", entry.app));
        }
        if entry.recovered {
            out.push_str(" · recovered");
        }
        out.push('\n');
        out.push_str(entry.text.trim());
        out.push_str("\n\n");
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("export history: {e}"))?;
        }
    }
    std::fs::write(path, format!("\u{feff}{out}")).map_err(|e| format!("export history: {e}"))
}

// ---- hex + DPAPI -------------------------------------------------------

pub fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn hex_decode(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if text.len() % 2 != 0 {
        return None;
    }
    fn nibble(c: u8) -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        out.push((nibble(pair[0])? << 4) | nibble(pair[1])?);
    }
    Some(out)
}

#[cfg(windows)]
fn decrypt_history(bytes: &[u8]) -> Option<String> {
    match dpapi_unprotect(bytes) {
        Ok(plain) => Some(String::from_utf8_lossy(&plain).into_owned()),
        Err(e) => {
            eprintln!("history: DPAPI decrypt failed: {e}");
            None
        }
    }
}

#[cfg(not(windows))]
fn decrypt_history(_bytes: &[u8]) -> Option<String> {
    eprintln!("history: DPAPI-encrypted file cannot be read off Windows");
    None
}

/// CRYPTPROTECT_UI_FORBIDDEN: never pop a DPAPI prompt from a tray app.
#[cfg(windows)]
const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

#[cfg(windows)]
fn dpapi_protect(data: &[u8]) -> Result<Vec<u8>, String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{CryptProtectData, CRYPT_INTEGER_BLOB};
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    unsafe {
        CryptProtectData(
            &input,
            PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
        .map_err(|e| format!("CryptProtectData: {e}"))?;
        let sealed =
            std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(HLOCAL(output.pbData.cast()));
        Ok(sealed)
    }
}

#[cfg(windows)]
fn dpapi_unprotect(data: &[u8]) -> Result<Vec<u8>, String> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{CryptUnprotectData, CRYPT_INTEGER_BLOB};
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    unsafe {
        CryptUnprotectData(
            &input,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
        .map_err(|e| format!("CryptUnprotectData: {e}"))?;
        let plain =
            std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(HLOCAL(output.pbData.cast()));
        Ok(plain)
    }
}

// ---- AI API key (DPAPI) -------------------------------------------------
// The key is stored only as DPAPI ciphertext (hex) in config.json.
// It is never written in plaintext, never logged. On non-Windows
// there is no DPAPI, so storing a key is refused rather than
// falling back to plaintext.

/// Encrypt and store `key` into cfg (caller saves cfg). Empty clears.
pub fn set_ai_api_key(cfg: &mut Config, key: &str) -> Result<(), String> {
    let key = key.trim();
    if key.is_empty() {
        cfg.ai_api_key_encrypted = String::new();
        return Ok(());
    }
    #[cfg(windows)]
    {
        let sealed = dpapi_protect(key.as_bytes())?;
        cfg.ai_api_key_encrypted = hex_encode(&sealed);
        Ok(())
    }
    #[cfg(not(windows))]
    {
        Err("API key storage needs Windows DPAPI".into())
    }
}

/// Decrypted key for in-memory use only. None if unset/undecryptable.
pub fn ai_api_key(cfg: &Config) -> Option<String> {
    if cfg.ai_api_key_encrypted.trim().is_empty() {
        return None;
    }
    #[cfg(windows)]
    {
        let bytes = hex_decode(cfg.ai_api_key_encrypted.trim())?;
        let plain = dpapi_unprotect(&bytes).ok()?;
        String::from_utf8(plain).ok()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub fn has_ai_api_key(cfg: &Config) -> bool {
    !cfg.ai_api_key_encrypted.trim().is_empty()
}

// ---- settings backup / restore -----------------------------------------

pub fn backups_dir() -> PathBuf {
    base_dir().join("config").join("backups")
}

/// Copy config.json to config\backups\config-<unix>.json; returns the
/// backup path. Same-second backups get a numeric suffix, never clobber.
pub fn backup_settings() -> Result<PathBuf, String> {
    let src = config_path();
    if !src.exists() {
        return Err(format!("no settings file at {}", src.display()));
    }
    let dir = backups_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("backup settings: {e}"))?;
    let stamp = now_unix();
    let mut dest = dir.join(format!("config-{stamp}.json"));
    let mut n = 1;
    while dest.exists() {
        dest = dir.join(format!("config-{stamp}-{n}.json"));
        n += 1;
    }
    std::fs::copy(&src, &dest).map_err(|e| format!("backup settings: {e}"))?;
    Ok(dest)
}

/// Restore the newest backup over config.json; returns the backup used.
/// Caller should `load()` again afterwards to pick the settings up
/// (which also refreshes the encrypt-history flag).
pub fn restore_latest_backup() -> Result<PathBuf, String> {
    let dir = backups_dir();
    let entries = std::fs::read_dir(&dir)
        .map_err(|_| "no settings backups found".to_string())?;
    let mut best: Option<(u64, PathBuf)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        // config-<unix>.json or config-<unix>-<n>.json
        let Some(stamp) = name
            .strip_prefix("config-")
            .and_then(|rest| rest.strip_suffix(".json"))
            .and_then(|rest| rest.split('-').next())
            .and_then(|digits| digits.parse::<u64>().ok())
        else {
            continue;
        };
        if best.as_ref().map_or(true, |(t, _)| stamp >= *t) {
            best = Some((stamp, path));
        }
    }
    let (_, src) = best.ok_or_else(|| "no settings backups found".to_string())?;
    let dest = config_path();
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("restore settings: {e}"))?;
    }
    std::fs::copy(&src, &dest).map_err(|e| format!("restore settings: {e}"))?;
    Ok(src)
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
    let draft: Draft = serde_json::from_str(strip_bom(&text)).ok()?;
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
    let words: usize = hist.iter().map(|h| h.words).sum();
    let typing_min = words as f64 / 40.0;
    format!(
        "{} dictations, {} words — about {:.0} minutes of typing saved",
        hist.len(),
        words,
        typing_min
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn dpapi_roundtrip() {
        let sealed = dpapi_protect(b"history secret").unwrap();
        assert_ne!(sealed, b"history secret".to_vec());
        assert_eq!(dpapi_unprotect(&sealed).unwrap(), b"history secret".to_vec());
    }

    #[test]
    fn hex_roundtrip() {
        for bytes in [&[][..], &[0u8][..], &[0xde, 0xad, 0xbe, 0xef][..], &[255, 0, 16][..]] {
            assert_eq!(hex_decode(&hex_encode(bytes)).unwrap(), bytes);
        }
        assert_eq!(hex_encode(&[0xab, 0x01]), "ab01");
        assert_eq!(hex_decode("AB01").unwrap(), vec![0xab, 0x01]);
        assert!(hex_decode("abc").is_none(), "odd length");
        assert!(hex_decode("zz").is_none(), "bad digits");
    }

    #[test]
    fn old_history_json_still_parses() {
        // v0.2 entry: no mode/recovered/words.
        let old = r#"[{"at_unix":1,"lang":"si","app":"code.exe","text":"hello world"}]"#;
        let hist: Vec<HistoryEntry> = serde_json::from_str(old).unwrap();
        assert_eq!(hist[0].mode, "");
        assert!(!hist[0].recovered);
        assert_eq!(hist[0].words, 0);
    }

    #[test]
    fn history_new_fields_roundtrip() {
        let entry = HistoryEntry {
            at_unix: 42,
            lang: "en".into(),
            app: "whatsapp.exe".into(),
            text: "send this please".into(),
            mode: "meaning".into(),
            recovered: true,
            words: 3,
            ai_applied: true,
            ai_provider: "ollama".into(),
        };
        let json = serde_json::to_string(&vec![entry]).unwrap();
        let back: Vec<HistoryEntry> = serde_json::from_str(&json).unwrap();
        assert_eq!(back[0].mode, "meaning");
        assert!(back[0].recovered);
        assert_eq!(back[0].words, 3);
        assert_eq!(back[0].text, "send this please");
    }

    #[test]
    fn old_config_json_gets_new_defaults() {
        let cfg: Config = serde_json::from_str(r#"{"language":"en"}"#).unwrap();
        assert_eq!(cfg.language, "en");
        assert_eq!(cfg.shortcut_preset, "ctrl_win");
        assert!(cfg.custom_shortcut_vks.is_empty());
        assert_eq!(cfg.fn_vk, 0);
        assert!(!cfg.auto_language && !cfg.whisper_mode && !cfg.mouse_trigger);
        assert_eq!(cfg.mouse_button, 1);
        assert!(!cfg.send_on_command);
        assert_eq!(
            cfg.send_apps,
            vec!["whatsapp.exe", "telegram.exe", "discord.exe", "slack.exe"]
        );
        assert!(!cfg.start_on_login && !cfg.paused && !cfg.encrypt_history);
        assert!(cfg.sound_cues && cfg.format_numbers);
        assert_eq!(cfg.mic_device, "");
        assert!(!cfg.onboarding_done);
        assert_eq!(cfg.history_shortcut_vks, vec![0x11, 0x12, 0x48]);
        assert_eq!(cfg.undo_shortcut_vks, vec![0x11, 0x12, 0x5A]);
        assert_eq!(cfg.pause_shortcut_vks, vec![0x11, 0x12, 0x50]);
    }

    #[test]
    fn sinhala_config_roundtrip_with_bom() {
        let mut cfg = Config::default();
        cfg.dictionary.insert("ඇප්ලිකේෂන්".into(), "application".into());
        cfg.snippets.insert("ස්තූතියි".into(), "බොහොම ස්තූතියි!".into());
        cfg.fillers.push("ඒ කියන්නේ".into());
        let json = serde_json::to_string_pretty(&cfg).unwrap();
        // Written form carries a BOM; reader strips it; text is intact.
        let written = format!("\u{feff}{json}");
        let back: Config = serde_json::from_str(strip_bom(&written)).unwrap();
        assert_eq!(back.dictionary["ඇප්ලිකේෂන්"], "application");
        assert_eq!(back.snippets["ස්තූතියි"], "බොහොම ස්තූතියි!");
        assert!(back.fillers.iter().any(|f| f == "ඒ කියන්නේ"));
        assert!(!written.contains('\u{fffd}'));
    }

    #[cfg(windows)]
    #[test]
    fn ai_key_dpapi_roundtrip_and_never_plaintext() {
        let mut cfg = Config::default();
        assert!(!has_ai_api_key(&cfg));
        set_ai_api_key(&mut cfg, "sk-test-SECRET-value-12345").unwrap();
        assert!(has_ai_api_key(&cfg));
        assert_eq!(ai_api_key(&cfg).unwrap(), "sk-test-SECRET-value-12345");
        // Serialised config must not contain the plaintext key.
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(!json.contains("sk-test-SECRET-value-12345"), "key leaked into config JSON");
        assert!(json.contains("ai_api_key_encrypted"));
        // Clearing works.
        set_ai_api_key(&mut cfg, "").unwrap();
        assert!(!has_ai_api_key(&cfg));
        assert!(ai_api_key(&cfg).is_none());
    }

    #[test]
    fn ai_defaults_are_offline_and_opt_in() {
        let cfg: Config = serde_json::from_str(r#"{"language":"si"}"#).unwrap();
        assert_eq!(cfg.cleanup_mode, "meaning", "AI must not be default");
        assert_eq!(cfg.ai_provider, "ollama");
        assert_eq!(cfg.ai_base_url, "http://127.0.0.1:11434");
        assert_eq!(cfg.ai_timeout_secs, 0);
        assert!(cfg.ai_api_key_encrypted.is_empty());
    }

    #[test]
    fn mojibake_repair_keeps_learned_corrections() {
        let mut cfg = Config::default();
        cfg.dictionary.insert("keybord".into(), "keyboard".into());
        cfg.dictionary.insert("\u{fffd}\u{fffd}".into(), "broken".into());
        assert!(cfg.repair_mojibake());
        assert_eq!(cfg.dictionary["keybord"], "keyboard");
        assert_eq!(cfg.dictionary.len(), Config::default().dictionary.len());
    }
}
