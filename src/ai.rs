//! AI Meaning polish (v0.5, opt-in, OFF by default).
//!
//! Pipeline: rule-based Meaning cleanup first (cleanup.rs), then an
//! optional LLM polish pass. Two families of providers:
//!  - Local (fully offline): Ollama (native API), LM Studio,
//!    llama.cpp server, Jan, GPT4All, LocalAI, KoboldCpp — all the
//!    latter speak OpenAI-compatible chat completions on localhost.
//!  - Cloud BYOK (bring your own key): OpenAI, Gemini (OpenAI-compat
//!    endpoint), Anthropic (native Messages API), Groq, OpenRouter,
//!    DeepSeek, Mistral, Together, xAI, plus a custom base URL.
//!
//! Privacy: nothing is sent anywhere unless the user selects the
//! "AI Meaning" cleanup mode AND configures a provider. Cloud sends
//! the dictated *text* (never audio) to that provider. API keys are
//! stored DPAPI-encrypted (config.rs), never logged, never in
//! plaintext config. Any error / timeout / implausible output falls
//! back silently to the rule-Meaning result.

use std::collections::BTreeMap;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProviderKind {
    /// Ollama native API (/api/chat, /api/tags).
    Ollama,
    /// OpenAI-compatible chat completions (local servers + most cloud).
    OpenAiCompat,
    /// Anthropic native Messages API (/v1/messages).
    Anthropic,
}

#[derive(Clone, Copy, Debug)]
pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: ProviderKind,
    pub local: bool,
    pub base_url: &'static str,
    pub default_model: &'static str,
    /// Suggested models (editable in UI; providers change catalogues).
    pub model_hints: &'static str,
    /// Where to get a key / how to start the local server.
    pub key_hint: &'static str,
}

pub const PRESETS: &[Preset] = &[
    // ---- Local (fully offline) ----
    Preset { id: "ollama", label: "Ollama", kind: ProviderKind::Ollama, local: true,
        base_url: "http://127.0.0.1:11434", default_model: "qwen3:4b",
        model_hints: "qwen3:4b (recommended, multilingual incl. Sinhala) · gemma3:4b · llama3.1:8b (bigger, better English)",
        key_hint: "Install from ollama.com, then: ollama pull qwen3:4b" },
    Preset { id: "lmstudio", label: "LM Studio", kind: ProviderKind::OpenAiCompat, local: true,
        base_url: "http://127.0.0.1:1234/v1", default_model: "",
        model_hints: "Load a model in LM Studio, start the local server, then Fetch models",
        key_hint: "lmstudio.ai — Developer tab → Start Server (port 1234)" },
    Preset { id: "llamacpp", label: "llama.cpp server", kind: ProviderKind::OpenAiCompat, local: true,
        base_url: "http://127.0.0.1:8080/v1", default_model: "",
        model_hints: "Model name is whatever llama-server loaded; Fetch models shows it",
        key_hint: "Run: llama-server -m model.gguf --port 8080 (newer builds may default to 9931 — edit base URL)" },
    Preset { id: "jan", label: "Jan", kind: ProviderKind::OpenAiCompat, local: true,
        base_url: "http://127.0.0.1:1337/v1", default_model: "",
        model_hints: "Start a model in Jan, then Fetch models",
        key_hint: "jan.ai — Settings → Local API Server (port 1337); set an API key there if Jan asks" },
    Preset { id: "gpt4all", label: "GPT4All", kind: ProviderKind::OpenAiCompat, local: true,
        base_url: "http://127.0.0.1:4891/v1", default_model: "",
        model_hints: "Load a model in GPT4All, then Fetch models",
        key_hint: "gpt4all.io — Settings → Enable Local API Server (port 4891)" },
    Preset { id: "localai", label: "LocalAI", kind: ProviderKind::OpenAiCompat, local: true,
        base_url: "http://127.0.0.1:8080/v1", default_model: "",
        model_hints: "Fetch models lists LocalAI's installed models",
        key_hint: "localai.io — runs on port 8080 by default (same as llama.cpp; only one can use it)" },
    Preset { id: "koboldcpp", label: "KoboldCpp", kind: ProviderKind::OpenAiCompat, local: true,
        base_url: "http://127.0.0.1:5001/v1", default_model: "koboldcpp",
        model_hints: "KoboldCpp serves the loaded GGUF; model name is usually ignored",
        key_hint: "KoboldCpp — launch with a model; API on port 5001" },
    // ---- Cloud BYOK ----
    Preset { id: "openai", label: "OpenAI", kind: ProviderKind::OpenAiCompat, local: false,
        base_url: "https://api.openai.com/v1", default_model: "gpt-4o-mini",
        model_hints: "gpt-4o-mini (fast/cheap) · gpt-4o (stronger Sinhala)",
        key_hint: "platform.openai.com → API keys" },
    Preset { id: "gemini", label: "Google Gemini", kind: ProviderKind::OpenAiCompat, local: false,
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai", default_model: "gemini-2.5-flash",
        model_hints: "gemini-2.5-flash — check AI Studio for current model names; strong Sinhala",
        key_hint: "aistudio.google.com → Get API key" },
    Preset { id: "anthropic", label: "Anthropic Claude", kind: ProviderKind::Anthropic, local: false,
        base_url: "https://api.anthropic.com", default_model: "claude-3-5-haiku-latest",
        model_hints: "Haiku-class model is plenty for polish; check console for current names",
        key_hint: "console.anthropic.com → API keys" },
    Preset { id: "groq", label: "Groq", kind: ProviderKind::OpenAiCompat, local: false,
        base_url: "https://api.groq.com/openai/v1", default_model: "llama-3.3-70b-versatile",
        model_hints: "llama-3.3-70b-versatile (very fast) — check Groq console for current models",
        key_hint: "console.groq.com → API Keys" },
    Preset { id: "openrouter", label: "OpenRouter", kind: ProviderKind::OpenAiCompat, local: false,
        base_url: "https://openrouter.ai/api/v1", default_model: "openai/gpt-4o-mini",
        model_hints: "Any OpenRouter model id, e.g. openai/gpt-4o-mini, google/gemini-2.5-flash",
        key_hint: "openrouter.ai → Keys" },
    Preset { id: "deepseek", label: "DeepSeek", kind: ProviderKind::OpenAiCompat, local: false,
        base_url: "https://api.deepseek.com", default_model: "deepseek-chat",
        model_hints: "deepseek-chat",
        key_hint: "platform.deepseek.com → API keys" },
    Preset { id: "mistral", label: "Mistral", kind: ProviderKind::OpenAiCompat, local: false,
        base_url: "https://api.mistral.ai/v1", default_model: "mistral-small-latest",
        model_hints: "mistral-small-latest · mistral-large-latest",
        key_hint: "console.mistral.ai → API Keys" },
    Preset { id: "together", label: "Together AI", kind: ProviderKind::OpenAiCompat, local: false,
        base_url: "https://api.together.xyz/v1", default_model: "meta-llama/Llama-3.3-70B-Instruct-Turbo",
        model_hints: "meta-llama/Llama-3.3-70B-Instruct-Turbo and other Together model ids",
        key_hint: "api.together.ai → Settings → API Keys" },
    Preset { id: "xai", label: "xAI Grok", kind: ProviderKind::OpenAiCompat, local: false,
        base_url: "https://api.x.ai/v1", default_model: "grok-3-mini",
        model_hints: "grok-3-mini — check xAI console for current model names",
        key_hint: "console.x.ai → API Keys" },
    Preset { id: "custom", label: "Custom (OpenAI-compatible)", kind: ProviderKind::OpenAiCompat, local: false,
        base_url: "", default_model: "",
        model_hints: "Any OpenAI-compatible endpoint (cloud or your own server)",
        key_hint: "Enter the provider's base URL (usually ending /v1), model and key" },
];

pub fn preset(id: &str) -> &'static Preset {
    PRESETS.iter().find(|p| p.id == id).unwrap_or(&PRESETS[0])
}

pub fn local_presets() -> impl Iterator<Item = &'static Preset> {
    PRESETS.iter().filter(|p| p.local)
}

/// Effective settings for one polish/test call (snapshot from config).
#[derive(Clone, Debug)]
pub struct AiSettings {
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub api_key: String, // decrypted, in-memory only; never log this
    pub timeout_secs: u64, // 0 = auto (20 local / 8 cloud)
}

impl AiSettings {
    pub fn preset(&self) -> &'static Preset {
        preset(&self.provider)
    }
    pub fn is_local(&self) -> bool {
        let p = self.preset();
        p.local || is_loopback_url(&self.base_url)
    }
    pub fn timeout(&self) -> Duration {
        if self.timeout_secs > 0 {
            Duration::from_secs(self.timeout_secs.clamp(2, 120))
        } else if self.is_local() {
            Duration::from_secs(20)
        } else {
            Duration::from_secs(8)
        }
    }
    fn base(&self) -> String {
        let b = self.base_url.trim().trim_end_matches('/').to_string();
        if b.is_empty() {
            self.preset().base_url.to_string()
        } else {
            b
        }
    }
    fn model(&self) -> String {
        let m = self.model.trim().to_string();
        if m.is_empty() {
            self.preset().default_model.to_string()
        } else {
            m
        }
    }
}

pub fn is_loopback_url(url: &str) -> bool {
    let u = url.to_lowercase();
    u.contains("://localhost") || u.contains("://127.0.0.1") || u.contains("://[::1]")
}

/// System prompt. `output_script`: "native" | "singlish".
pub fn build_system_prompt(
    dictionary: &BTreeMap<String, String>,
    vocabulary: &[String],
    output_script: &str,
) -> String {
    let mut p = String::from(
        "You are a dictation cleanup engine. The user dictated text by voice; \
         speech recognition may have misheard words. Rewrite the text so it says \
         exactly what the user meant:\n\
         - Fix misheard words from context (especially English loanwords inside \
           Sinhala sentences).\n\
         - Keep the SAME language and script as the input: Sinhala script stays \
           Sinhala script, Singlish (Sinhala in Latin letters) stays Singlish, \
           English stays English. Never translate.\n\
         - Keep meaning, facts, names, numbers and tone. Do not add information, \
           do not answer questions in the text, do not summarise.\n\
         - Remove filler words and self-corrections (\"Tuesday, wait no, Friday\" \
           becomes \"Friday\").\n\
         - Fix punctuation, capitalisation and paragraph breaks.\n\
         - Output ONLY the corrected text. No explanations, no quotes, no preamble.",
    );
    if output_script == "singlish" {
        p.push_str("\nThe output must be Singlish: Sinhala written in Latin letters.");
    }
    if !dictionary.is_empty() {
        p.push_str("\nKnown corrections (mishearing -> intended word):");
        for (k, v) in dictionary.iter().take(80) {
            p.push_str(&format!("\n- {k} -> {v}"));
        }
    }
    if !vocabulary.is_empty() {
        let words: Vec<&str> = vocabulary.iter().take(80).map(|s| s.as_str()).collect();
        p.push_str(&format!(
            "\nNames/terms the user often says (prefer these spellings): {}",
            words.join(", ")
        ));
    }
    p
}

/// Guardrails: reject empty / wildly longer / wildly shorter output.
/// Returns the cleaned output on success.
pub fn validate_output(input: &str, output: &str) -> Result<String, String> {
    let out = output.trim().trim_matches('"').trim().to_string();
    if out.is_empty() {
        return Err("AI returned empty text".into());
    }
    let in_chars = input.trim().chars().count().max(1) as f64;
    let out_chars = out.chars().count() as f64;
    if out_chars > in_chars * 2.5 {
        return Err(format!(
            "AI output implausibly long ({:.1}x input)",
            out_chars / in_chars
        ));
    }
    if out_chars < in_chars * 0.3 {
        return Err(format!(
            "AI output implausibly short ({:.1}x input)",
            out_chars / in_chars
        ));
    }
    Ok(out)
}

fn agent(timeout: Duration) -> ureq::Agent {
    // Short connect timeout: an unreachable local provider must fall
    // back fast, not stall insertion for seconds.
    let connect = Duration::from_millis(900).min(timeout);
    ureq::AgentBuilder::new()
        .timeout_connect(connect)
        .timeout_read(timeout)
        .timeout_write(Duration::from_secs(5).min(timeout))
        .timeout(timeout)
        .build()
}

fn read_json(resp: ureq::Response) -> Result<serde_json::Value, String> {
    let text = resp
        .into_string()
        .map_err(|e| format!("read response: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("bad JSON from provider: {e}"))
}

fn post_json(
    url: &str,
    headers: &[(&str, String)],
    body: &serde_json::Value,
    timeout: Duration,
) -> Result<serde_json::Value, String> {
    let mut req = agent(timeout)
        .post(url)
        .set("Content-Type", "application/json");
    for (k, v) in headers {
        req = req.set(k, v);
    }
    match req.send_string(&body.to_string()) {
        Ok(resp) => read_json(resp),
        Err(ureq::Error::Status(code, resp)) => {
            let detail = resp.into_string().unwrap_or_default();
            let detail: String = detail.chars().take(220).collect();
            Err(format!("provider HTTP {code}: {detail}"))
        }
        Err(e) => Err(format!("connection failed: {e}")),
    }
}

fn get_json(
    url: &str,
    headers: &[(&str, String)],
    timeout: Duration,
) -> Result<serde_json::Value, String> {
    let mut req = agent(timeout).get(url);
    for (k, v) in headers {
        req = req.set(k, v);
    }
    match req.call() {
        Ok(resp) => read_json(resp),
        Err(ureq::Error::Status(code, resp)) => {
            let detail = resp.into_string().unwrap_or_default();
            let detail: String = detail.chars().take(220).collect();
            Err(format!("provider HTTP {code}: {detail}"))
        }
        Err(e) => Err(format!("connection failed: {e}")),
    }
}

fn auth_headers(s: &AiSettings) -> Vec<(&'static str, String)> {
    let mut h = Vec::new();
    if !s.api_key.trim().is_empty() {
        match s.preset().kind {
            ProviderKind::Anthropic => {
                h.push(("x-api-key", s.api_key.trim().to_string()));
                h.push(("anthropic-version", "2023-06-01".to_string()));
            }
            _ => h.push(("Authorization", format!("Bearer {}", s.api_key.trim()))),
        }
    } else if s.preset().kind == ProviderKind::Anthropic {
        h.push(("anthropic-version", "2023-06-01".to_string()));
    }
    h
}

/// One polish call. Err = caller falls back to rule-Meaning text.
pub fn polish(s: &AiSettings, system: &str, text: &str) -> Result<String, String> {
    let model = s.model();
    if model.is_empty() {
        return Err(format!(
            "no model set for {} — open AI Polish settings and Fetch models",
            s.preset().label
        ));
    }
    if !s.is_local() && s.api_key.trim().is_empty() {
        return Err(format!(
            "no API key saved for {} — open AI Polish settings",
            s.preset().label
        ));
    }
    let base = s.base();
    if base.is_empty() {
        return Err("no base URL set — open AI Polish settings".into());
    }
    let timeout = s.timeout();
    let raw = match s.preset().kind {
        ProviderKind::Ollama => {
            let url = format!("{base}/api/chat");
            let body = serde_json::json!({
                "model": model,
                "stream": false,
                "think": false,
                "options": { "temperature": 0.1 },
                "messages": [
                    { "role": "system", "content": system },
                    { "role": "user", "content": text }
                ]
            });
            let v = post_json(&url, &auth_headers(s), &body, timeout).map_err(|e| {
                if e.contains("connection failed") {
                    format!("Ollama not reachable at {base} — is it running? (ollama.com)")
                } else {
                    e
                }
            })?;
            v["message"]["content"]
                .as_str()
                .ok_or("Ollama response had no message content")?
                .to_string()
        }
        ProviderKind::Anthropic => {
            let url = format!("{base}/v1/messages");
            let max_tokens = ((text.chars().count() as u64) * 2 + 256).clamp(256, 4096);
            let body = serde_json::json!({
                "model": model,
                "max_tokens": max_tokens,
                "temperature": 0.1,
                "system": system,
                "messages": [{ "role": "user", "content": text }]
            });
            let v = post_json(&url, &auth_headers(s), &body, timeout)?;
            v["content"]
                .as_array()
                .and_then(|a| {
                    a.iter()
                        .filter_map(|b| b["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("")
                        .into()
                })
                .filter(|t: &String| !t.is_empty())
                .ok_or("Anthropic response had no text content")?
        }
        ProviderKind::OpenAiCompat => {
            let url = if base.ends_with("/chat/completions") {
                base.clone()
            } else {
                format!("{base}/chat/completions")
            };
            let body = serde_json::json!({
                "model": model,
                "temperature": 0.1,
                "messages": [
                    { "role": "system", "content": system },
                    { "role": "user", "content": text }
                ]
            });
            let v = post_json(&url, &auth_headers(s), &body, timeout)?;
            v["choices"][0]["message"]["content"]
                .as_str()
                .ok_or("provider response had no choices[0].message.content")?
                .to_string()
        }
    };
    validate_output(text, &raw)
}

/// Polish with fallback: (final_text, ai_applied, note).
pub fn polish_with_fallback(
    s: &AiSettings,
    system: &str,
    text: &str,
) -> (String, bool, Option<String>) {
    match polish(s, system, text) {
        Ok(out) => (out, true, None),
        Err(e) => (text.to_string(), false, Some(e)),
    }
}

/// List models for the configured provider (also used as Test).
pub fn list_models(s: &AiSettings, timeout: Duration) -> Result<Vec<String>, String> {
    let base = s.base();
    if base.is_empty() {
        return Err("no base URL set".into());
    }
    let v = match s.preset().kind {
        ProviderKind::Ollama => get_json(&format!("{base}/api/tags"), &auth_headers(s), timeout)
            .map_err(|e| {
                if e.contains("connection failed") {
                    format!("Ollama not reachable at {base} — install/start it (ollama.com), then Fetch models")
                } else {
                    e
                }
            })?,
        ProviderKind::Anthropic => {
            get_json(&format!("{base}/v1/models"), &auth_headers(s), timeout)?
        }
        ProviderKind::OpenAiCompat => {
            let root = base.strip_suffix("/chat/completions").unwrap_or(&base);
            get_json(&format!("{root}/models"), &auth_headers(s), timeout)?
        }
    };
    let mut models: Vec<String> = Vec::new();
    if let Some(arr) = v["models"].as_array() {
        // Ollama /api/tags
        for m in arr {
            if let Some(name) = m["name"].as_str().or_else(|| m["model"].as_str()) {
                models.push(name.to_string());
            }
        }
    }
    if let Some(arr) = v["data"].as_array() {
        for m in arr {
            if let Some(id) = m["id"].as_str() {
                models.push(id.to_string());
            }
        }
    }
    models.sort();
    models.dedup();
    Ok(models)
}

#[derive(Clone, Debug)]
pub struct Detected {
    pub provider_id: String,
    pub label: String,
    pub base_url: String,
    pub models: Vec<String>,
}

/// Probe known local providers in parallel (short timeouts). ONLY
/// called when the user opens AI Polish settings / clicks Detect —
/// never in the background.
pub fn detect_local() -> Vec<Detected> {
    let handles: Vec<_> = local_presets()
        .map(|p| {
            std::thread::spawn(move || {
                let s = AiSettings {
                    provider: p.id.to_string(),
                    base_url: p.base_url.to_string(),
                    model: String::new(),
                    api_key: String::new(),
                    timeout_secs: 0,
                };
                match list_models(&s, Duration::from_millis(900)) {
                    Ok(models) => Some(Detected {
                        provider_id: p.id.to_string(),
                        label: p.label.to_string(),
                        base_url: p.base_url.to_string(),
                        models,
                    }),
                    Err(_) => None,
                }
            })
        })
        .collect();
    handles
        .into_iter()
        .filter_map(|h| h.join().ok().flatten())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn settings(provider: &str, base: String) -> AiSettings {
        AiSettings {
            provider: provider.into(),
            base_url: base,
            model: "test-model".into(),
            api_key: "test-key-not-real".into(),
            timeout_secs: 5,
        }
    }

    /// One-shot mock HTTP server: captures the request, replies JSON.
    fn mock_server(response_json: &'static str, status: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            // Read headers + body (Content-Length aware enough for tests).
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        let text = String::from_utf8_lossy(&buf).to_string();
                        if let Some(pos) = text.find("\r\n\r\n") {
                            let head = &text[..pos];
                            let len: usize = head
                                .lines()
                                .find_map(|l| {
                                    l.to_lowercase()
                                        .strip_prefix("content-length:")
                                        .map(|v| v.trim().parse().unwrap_or(0))
                                })
                                .unwrap_or(0);
                            if buf.len() >= pos + 4 + len {
                                break;
                            }
                        }
                    }
                    Err(_) => break,
                }
            }
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_json.len(),
                response_json
            );
            let _ = stream.write_all(resp.as_bytes());
            String::from_utf8_lossy(&buf).to_string()
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn presets_sane() {
        let mut ids: Vec<&str> = PRESETS.iter().map(|p| p.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), PRESETS.len(), "unique preset ids");
        for p in PRESETS {
            if p.local {
                assert!(is_loopback_url(p.base_url), "{} local must be loopback", p.id);
            } else if p.id != "custom" {
                assert!(p.base_url.starts_with("https://"), "{} cloud must be https", p.id);
                assert!(!p.default_model.is_empty(), "{} needs default model", p.id);
            }
            assert!(!p.key_hint.is_empty());
        }
        // Required providers present.
        for id in ["ollama","lmstudio","llamacpp","jan","gpt4all","localai","koboldcpp",
                   "openai","gemini","anthropic","groq","openrouter","deepseek",
                   "mistral","together","xai","custom"] {
            assert!(PRESETS.iter().any(|p| p.id == id), "missing {id}");
        }
    }

    #[test]
    fn prompt_keeps_script_and_hints() {
        let mut dict = BTreeMap::new();
        dict.insert("distop".to_string(), "desktop".to_string());
        let p = build_system_prompt(&dict, &["TinyDictation".into()], "singlish");
        assert!(p.contains("Never translate"));
        assert!(p.contains("Singlish"));
        assert!(p.contains("distop -> desktop"));
        assert!(p.contains("TinyDictation"));
        assert!(p.contains("ONLY the corrected text"));
    }

    #[test]
    fn guardrails() {
        assert!(validate_output("hello world today", "").is_err());
        assert!(validate_output("hello world today", &"x".repeat(200)).is_err());
        assert!(validate_output(&"word ".repeat(50), "hi").is_err());
        assert_eq!(
            validate_output("hello world today", "  Hello world today.  ").unwrap(),
            "Hello world today."
        );
    }

    #[test]
    fn openai_compat_polish_mock() {
        let (base, handle) = mock_server(
            r#"{"choices":[{"message":{"content":"Hello world, this is polished."}}]}"#,
            "200 OK",
        );
        let s = settings("custom", format!("{base}/v1"));
        let out = polish(&s, "system", "hello world this is polished").unwrap();
        assert_eq!(out, "Hello world, this is polished.");
        let req = handle.join().unwrap();
        assert!(req.contains("POST /v1/chat/completions"), "{req}");
        assert!(req.to_lowercase().contains("authorization: bearer test-key-not-real"));
        assert!(req.contains("test-model"));
    }

    #[test]
    fn anthropic_polish_mock() {
        let (base, handle) = mock_server(
            r#"{"content":[{"type":"text","text":"Polished by Claude."}]}"#,
            "200 OK",
        );
        let s = settings("anthropic", base);
        let out = polish(&s, "system", "polished by claude please now").unwrap();
        assert_eq!(out, "Polished by Claude.");
        let req = handle.join().unwrap();
        assert!(req.contains("POST /v1/messages"), "{req}");
        assert!(req.to_lowercase().contains("x-api-key: test-key-not-real"));
        assert!(req.to_lowercase().contains("anthropic-version:"));
    }

    #[test]
    fn ollama_polish_and_tags_mock() {
        let (base, handle) = mock_server(
            r#"{"message":{"role":"assistant","content":"Local polish works."}}"#,
            "200 OK",
        );
        let mut s = settings("ollama", base);
        s.api_key = String::new();
        let out = polish(&s, "system", "local polish works please").unwrap();
        assert_eq!(out, "Local polish works.");
        let req = handle.join().unwrap();
        assert!(req.contains("POST /api/chat"), "{req}");

        let (base, handle) = mock_server(
            r#"{"models":[{"name":"qwen3:4b"},{"name":"gemma3:4b"}]}"#,
            "200 OK",
        );
        let s = settings("ollama", base);
        let models = list_models(&s, Duration::from_secs(5)).unwrap();
        assert_eq!(models, vec!["gemma3:4b", "qwen3:4b"]);
        let req = handle.join().unwrap();
        assert!(req.contains("GET /api/tags"), "{req}");
    }

    #[test]
    fn fallback_on_http_error_and_unreachable() {
        let (base, _h) = mock_server(r#"{"error":"nope"}"#, "500 Internal Server Error");
        let s = settings("custom", format!("{base}/v1"));
        let (out, applied, note) = polish_with_fallback(&s, "sys", "keep this text");
        assert_eq!(out, "keep this text");
        assert!(!applied);
        assert!(note.unwrap().contains("500"));

        // Unreachable local server -> fallback, never lose text.
        let mut s = settings("ollama", "http://127.0.0.1:9".into());
        s.timeout_secs = 2;
        let (out, applied, note) = polish_with_fallback(&s, "sys", "keep this too");
        assert_eq!(out, "keep this too");
        assert!(!applied);
        assert!(note.is_some());
    }

    #[test]
    fn fallback_on_guardrail_reject() {
        let long = format!(
            "{{\"choices\":[{{\"message\":{{\"content\":\"{}\"}}}}]}}",
            "word ".repeat(200)
        );
        // Leak to get 'static for the mock helper.
        let long: &'static str = Box::leak(long.into_boxed_str());
        let (base, _h) = mock_server(long, "200 OK");
        let s = settings("custom", format!("{base}/v1"));
        let (out, applied, _) = polish_with_fallback(&s, "sys", "short input");
        assert_eq!(out, "short input");
        assert!(!applied);
    }
}
