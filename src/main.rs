//! TinyDictation — lightweight fully-offline voice dictation (Windows v0.1).
//! Hold Ctrl+Win, speak, release: text lands in the focused app.
//! Double-tap = hands-free lock, Esc = cancel. See docs/MAGIC.md.

mod asr;
mod audio;
mod cleanup;
mod config;
mod insert;
#[cfg(windows)]
mod win_app;

use std::io::Write;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() > 1 && args[1] == "selftest" {
        let cfg = config::load();
        let ctx = cleanup::Cleanup {
            dictionary: &cfg.dictionary,
            snippets: &cfg.snippets,
            fillers: &cfg.fillers,
            profile: cleanup::Profile::Normal,
        };
        println!("cleanup: {}", cleanup::apply("um distop එකේ brows එක new line හරි.", &ctx));
        println!("foreground exe: {}", insert::foreground_exe());
        println!("password focus: {}", insert::focus_is_password());
        println!("stats: {}", config::stats_line());
        return;
    }
    if args.len() > 1 && args[1] == "transcribe" {
        std::process::exit(cli_transcribe(&args[2..]));
    }
    if args.len() > 1 && (args[1] == "--help" || args[1] == "-h") {
        println!("tinydictation                  run the tray app (hold Ctrl+Win to dictate)");
        println!("tinydictation transcribe [--lang si|en] <file.wav>");
        return;
    }
    #[cfg(windows)]
    win_app::run();
    #[cfg(not(windows))]
    eprintln!("The tray app is Windows-only in v0.1; use `transcribe` here.");
}

fn cli_transcribe(args: &[String]) -> i32 {
    let mut lang = "si".to_string();
    let mut file: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--lang" if i + 1 < args.len() => {
                lang = args[i + 1].clone();
                i += 2;
            }
            other => {
                file = Some(other.to_string());
                i += 1;
            }
        }
    }
    let Some(file) = file else {
        eprintln!("usage: tinydictation transcribe [--lang si|en] <file.wav>");
        return 2;
    };
    let samples = match audio::read_wav_16k(std::path::Path::new(&file)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let load_start = std::time::Instant::now();
    let engine = match asr::Engine::load(&lang) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    eprintln!(
        "model {} loaded in {:.2}s; audio {:.1}s",
        asr::pack_for(&lang),
        load_start.elapsed().as_secs_f64(),
        samples.len() as f64 / 16000.0
    );
    let (text, rtf) = engine.transcribe(&samples);
    println!("{text}");
    eprintln!("realtime factor: {rtf:.1}x");
    let _ = std::io::stdout().flush();
    0
}
