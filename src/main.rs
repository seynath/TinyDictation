//! TinyDictation — lightweight fully-offline voice dictation (Windows v0.3).
//! Hold Ctrl+Win, speak, release: text lands in the focused app.
//! Double-tap = hands-free lock, Esc = cancel. See docs/MAGIC.md.

mod ai;
mod asr;
mod audio;
mod cleanup;
mod config;
mod hook_logic;
mod format;
mod insert;
mod singlish;
#[cfg(windows)]
mod win_app;

use std::io::Write;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() > 1 && args[1] == "selftest" {
        let cfg = config::load();
        for mode in [cleanup::Mode::Raw, cleanup::Mode::Clean, cleanup::Mode::Meaning, cleanup::Mode::AiMeaning] {
            let ctx = cleanup::Cleanup {
                dictionary: &cfg.dictionary,
                snippets: &cfg.snippets,
                fillers: &cfg.fillers,
                profile: cleanup::Profile::Normal,
                mode,
                format_numbers: cfg.format_numbers,
            };
            println!(
                "{}: {}",
                mode.as_str(),
                cleanup::apply("um මේක ටයිනීස් සාර් කියලා motor එකක් distop එකේ new line හරි.", &ctx)
            );
        }
        println!(
            "singlish: {}",
            cleanup::to_singlish("මම meeting එකට යනවා, කොහොමද?")
        );
        println!(
            "format: {}",
            format::format_numbers(
                "zero seven seven one two three four five six seven, 50 percent, රුපියල් 5000, January first twenty twenty seven"
            )
        );
        println!("foreground exe: {}", insert::foreground_exe());
        println!("password focus: {}", insert::focus_is_password());
        println!("stats: {}", config::stats_line());
        return;
    }
    if args.len() > 1 && (args[1] == "ai-status" || args[1] == "ai-polish") {
        // Terminal check for AI Meaning setup (no key ever printed).
        let cfg = config::load();
        let settings = ai::AiSettings {
            provider: cfg.ai_provider.clone(),
            base_url: cfg.ai_base_url.clone(),
            model: cfg.ai_model.clone(),
            api_key: config::ai_api_key(&cfg).unwrap_or_default(),
            timeout_secs: cfg.ai_timeout_secs,
        };
        let preset = settings.preset();
        println!(
            "provider={} ({}) base={} model={} key_saved={} cleanup_mode={}",
            preset.id,
            if preset.local { "local/offline" } else { "cloud BYOK" },
            cfg.ai_base_url,
            cfg.ai_model,
            config::has_ai_api_key(&cfg),
            cfg.cleanup_mode
        );
        if args[1] == "ai-status" {
            match ai::list_models(&settings, std::time::Duration::from_secs(10)) {
                Ok(models) => println!("connected: {} model(s): {}", models.len(), models.join(", ")),
                Err(e) => println!("not connected: {e}"),
            }
            return;
        }
        let text = args[2..].join(" ");
        if text.trim().is_empty() {
            eprintln!("usage: tinydictation ai-polish <text to polish>");
            std::process::exit(2);
        }
        let system = ai::build_system_prompt(&cfg.dictionary, &cfg.vocabulary, &cfg.output_mode);
        let started = std::time::Instant::now();
        let (out, applied, note) = ai::polish_with_fallback(&settings, &system, &text);
        println!("{out}");
        eprintln!(
            "ai_applied={applied} latency_ms={}{}",
            started.elapsed().as_millis(),
            note.map(|n| format!(" note={n}")).unwrap_or_default()
        );
        return;
    }
    if args.len() > 1 && args[1] == "transcribe" {
        std::process::exit(cli_transcribe(&args[2..]));
    }
    if args.len() > 1 && (args[1] == "--help" || args[1] == "-h") {
        println!("tinydictation [--dashboard]    run the tray app (hold Ctrl+Win to dictate)");
        println!("tinydictation transcribe [--lang si|en] [--beam N] [--segment S] <file.wav>");
        println!("tinydictation ai-status | ai-polish <text>   check AI Meaning provider");
        return;
    }
    #[cfg(windows)]
    win_app::run(args.iter().any(|a| a == "--dashboard"));
    #[cfg(not(windows))]
    eprintln!("The tray app is Windows-only; use `transcribe` here.");
}

fn cli_transcribe(args: &[String]) -> i32 {
    let cfg = config::load();
    let mut lang = "si".to_string();
    let mut beam = cfg.beam;
    let mut segment = cfg.segment_seconds;
    let mut file: Option<String> = None;
    let mut write_srt = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--lang" if i + 1 < args.len() => {
                lang = args[i + 1].clone();
                i += 2;
            }
            "--beam" if i + 1 < args.len() => {
                beam = args[i + 1].parse().unwrap_or(cfg.beam);
                i += 2;
            }
            "--segment" if i + 1 < args.len() => {
                segment = args[i + 1].parse().unwrap_or(cfg.segment_seconds);
                i += 2;
            }
            "--srt" => {
                write_srt = true;
                i += 1;
            }
            other => {
                file = Some(other.to_string());
                i += 1;
            }
        }
    }
    let Some(file) = file else {
        eprintln!("usage: tinydictation transcribe [--lang si|en] [--beam N] [--segment S] <file.wav>");
        return 2;
    };
    let samples = match audio::read_wav_16k(std::path::Path::new(&file)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    if lang == "auto" {
        match asr::load_lid() {
            Ok(lid) => {
                let (detected, prob) = asr::detect_language(&lid, &samples)
                    .unwrap_or_else(|| ("si".to_string(), 0.0));
                eprintln!("tinylid detected {detected} p={prob:.2}");
                lang = detected;
            }
            Err(e) => {
                eprintln!("tinylid: {e}; defaulting to si");
                lang = "si".to_string();
            }
        }
    }
    let load_start = std::time::Instant::now();
    let engine = match asr::Engine::load(&lang) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    eprintln!(
        "model {} loaded in {:.2}s; audio {:.1}s; beam={} low_cpu={} segment={}s",
        asr::pack_for(&lang),
        load_start.elapsed().as_secs_f64(),
        samples.len() as f64 / 16000.0,
        beam,
        cfg.low_cpu,
        segment
    );
    let opts = asr::SessionOpts { beam, low_cpu: cfg.low_cpu };
    if write_srt {
        let pieces = engine.transcribe_timed(&samples, opts, &cfg.vocabulary);
        let srt_path = std::path::Path::new(&file).with_extension("srt");
        match std::fs::write(&srt_path, asr::to_srt(&pieces)) {
            Ok(()) => eprintln!("wrote {} ({} cues)", srt_path.display(), pieces.len()),
            Err(e) => eprintln!("srt write failed: {e}"),
        }
    }
    let (text, rtf, segments) = engine.transcribe(&samples, opts, &cfg.vocabulary, segment);
    println!("{text}");
    eprintln!(
        "realtime factor: {rtf:.2}x; segments: {segments}; words out: {}",
        text.split_whitespace().count()
    );
    let _ = std::io::stdout().flush();
    0
}
