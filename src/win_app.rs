//! Native Win32 shell: tray icon, low-level keyboard hook (hold Ctrl+Win),
//! no-focus-steal pill overlay, worker thread owning mic + TinyASR sessions.
//!
//! v0.2: preloaded resident model(s), segmented long dictation with a
//! crash-safe draft, coalesced UI updates (the v0.1 flood of partials could
//! saturate the UI thread on long dictation), Raw/Clean/Meaning modes,
//! correction quick-add dialog, larger auto-height pill with stable-prefix
//! rendering (committed solid, live tail dimmed).

use crate::{asr, audio, cleanup, config, insert};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateRoundRectRgn, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect,
    GetTextExtentPoint32W, InvalidateRect, RoundRect, SelectObject, SetBkMode,
    SetTextColor, SetWindowRgn, TextOutW, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DEFAULT_PITCH, DT_LEFT, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE,
    HBRUSH, HGDIOBJ, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, VK_CONTROL, VK_ESCAPE, VK_LCONTROL, VK_LWIN, VK_RCONTROL, VK_RWIN,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, ShellExecuteW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 1;
const WM_WORKER: u32 = WM_APP + 2;
const ID_LANG_SI: usize = 101;
const ID_LANG_EN: usize = 102;
const ID_HISTORY: usize = 103;
const ID_CONFIG: usize = 104;
const ID_STATS: usize = 105;
const ID_QUIT: usize = 106;
const ID_MODE_RAW: usize = 107;
const ID_MODE_CLEAN: usize = 108;
const ID_MODE_MEANING: usize = 109;
const ID_ADD_CORRECTION: usize = 110;
const ID_CORR_SAVE: usize = 201;
const ID_CORR_CANCEL: usize = 202;
const TIMER_ID: usize = 1;

enum Cmd {
    Start {
        lang: String,
        gain: f32,
        app: String,
        opts: asr::SessionOpts,
        segment_seconds: u64,
        vocabulary: Vec<String>,
    },
    Stop,
    Cancel,
}

enum UiEvent {
    Partial { solid: String, tail: String, words: usize },
    Level(f32),
    Final { raw: String, lang: String, app: String },
    Error(String),
    Ready { lang: String, secs: f64 },
}

struct State {
    cfg: config::Config,
    cmd_tx: Option<Sender<Cmd>>,
    ui_rx: Option<Receiver<UiEvent>>,
    pill_solid: String,
    pill_tail: String,
    pill_status: String,
    levels: VecDeque<f32>,
    recording: bool,
    locked: bool,
    lang_badge: String,
    words: usize,
    started_at: Option<Instant>,
    ready: Vec<String>,
    last_final: String,
    pill_h: i32,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
static PILL_HWND: AtomicIsize = AtomicIsize::new(0);
static CORR_HWND: AtomicIsize = AtomicIsize::new(0);
static CORR_HEARD: AtomicIsize = AtomicIsize::new(0);
static CORR_MEANT: AtomicIsize = AtomicIsize::new(0);
static CTRL_DOWN: AtomicBool = AtomicBool::new(false);
static WIN_DOWN: AtomicBool = AtomicBool::new(false);
static RECORDING: AtomicBool = AtomicBool::new(false);
static LOCKED: AtomicBool = AtomicBool::new(false);
static UI_PENDING: AtomicBool = AtomicBool::new(false);
static PRESS_AT: Mutex<Option<Instant>> = Mutex::new(None);
static LAST_TAP: Mutex<Option<Instant>> = Mutex::new(None);

pub fn debug_log(msg: &str) {
    let path = config::base_dir().join("data").join("debug.log");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        use std::io::Write;
        let _ = writeln!(f, "{} {msg}", config::now_unix());
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn dpi_scale() -> f32 {
    let dpi = unsafe { GetDpiForSystem() };
    if dpi == 0 {
        1.0
    } else {
        dpi as f32 / 96.0
    }
}

fn scaled(v: i32) -> i32 {
    (v as f32 * dpi_scale()).round() as i32
}

pub fn run() {
    // Crash log: a tray app must never die silently.
    std::panic::set_hook(Box::new(|info| {
        let path = config::base_dir().join("data").join("crash.log");
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let line = format!("{} panic: {info}\n", config::now_unix());
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            use std::io::Write;
            let _ = f.write_all(line.as_bytes());
        }
        eprintln!("{line}");
    }));
    // Single instance: two tray apps would fight over the hotkey.
    unsafe {
        use windows::Win32::System::Threading::CreateMutexExW;
        use windows::Win32::Foundation::GetLastError;
        let name = wide("TinyDictationSingleInstance");
        let _mutex = CreateMutexExW(None, PCWSTR(name.as_ptr()), 0, 0x0010_0000);
        if GetLastError().0 == 183 {
            // ERROR_ALREADY_EXISTS
            eprintln!("TinyDictation already running; exiting.");
            return;
        }
        // Leak the handle intentionally: held for process lifetime.
        std::mem::forget(_mutex);
    }
    let cfg = config::load();
    // Recover a dictation that never finished cleanly (crash / kill /
    // insert failure in a previous run) into history instead of losing it.
    let recovered = config::take_draft().map(|d| {
        config::push_history(config::HistoryEntry {
            at_unix: d.at_unix,
            lang: d.lang,
            app: "recovered-draft".to_string(),
            text: d.text,
        });
    });
    let preload = cfg.preload_langs();
    let (cmd_tx, cmd_rx) = channel::<Cmd>();
    let (ui_tx, ui_rx) = channel::<UiEvent>();
    std::thread::spawn(move || worker(cmd_rx, ui_tx, preload));

    *STATE.lock().unwrap() = Some(State {
        cfg,
        cmd_tx: Some(cmd_tx),
        ui_rx: Some(ui_rx),
        pill_solid: String::new(),
        pill_tail: String::new(),
        pill_status: String::new(),
        levels: VecDeque::new(),
        recording: false,
        locked: false,
        lang_badge: String::new(),
        words: 0,
        started_at: None,
        ready: Vec::new(),
        last_final: String::new(),
        pill_h: 0,
    });

    unsafe {
        let instance = GetModuleHandleW(None).unwrap();
        let class_name = wide("TinyDictationMain");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(main_proc),
            hInstance: instance.into(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(wide("TinyDictation").as_ptr()),
            WS_OVERLAPPEDWINDOW,
            0, 0, 10, 10,
            None, None, instance, None,
        )
        .expect("create main window");
        MAIN_HWND.store(hwnd.0 as isize, Ordering::SeqCst);

        // Pill overlay: popup, topmost, tool window, layered (translucent),
        // NOACTIVATE (never steals focus from the app being dictated into).
        let pill_class = wide("TinyDictationPill");
        let pwc = WNDCLASSW {
            lpfnWndProc: Some(pill_proc),
            hInstance: instance.into(),
            lpszClassName: PCWSTR(pill_class.as_ptr()),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&pwc);
        let (px, py, pw, ph) = pill_geometry(2);
        let pill = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            PCWSTR(pill_class.as_ptr()),
            PCWSTR(wide("").as_ptr()),
            WS_POPUP,
            px, py, pw, ph,
            None, None, instance, None,
        )
        .expect("create pill window");
        PILL_HWND.store(pill.0 as isize, Ordering::SeqCst);
        let _ = SetLayeredWindowAttributes(pill, COLORREF(0), 243, LWA_ALPHA);
        apply_pill_region(pill, pw, ph);

        // Correction quick-add dialog class.
        let corr_class = wide("TinyDictationCorrection");
        let cwc = WNDCLASSW {
            lpfnWndProc: Some(correction_proc),
            hInstance: instance.into(),
            lpszClassName: PCWSTR(corr_class.as_ptr()),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH(6 as *mut _), // COLOR_WINDOW + 1
            ..Default::default()
        };
        RegisterClassW(&cwc);

        debug_log("windows created, adding tray icon");
        add_tray_icon(hwnd);
        debug_log("tray icon added, installing hook");
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), instance, 0)
            .expect("install keyboard hook");
        debug_log("hook installed, entering message loop");
        eprintln!("TinyDictation running. Hold Ctrl+Win to dictate; tray icon for menu.");

        if recovered.is_some() {
            if let Some(state) = STATE.lock().unwrap().as_mut() {
                state.pill_status =
                    "Recovered an unsaved dictation → saved in History".to_string();
                state.lang_badge = "TinyDictation".to_string();
            }
            show_pill(true);
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_millis(4000));
                if !RECORDING.load(Ordering::SeqCst) {
                    show_pill(false);
                }
            });
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = UnhookWindowsHookEx(hook);
        remove_tray_icon(hwnd);
    }
}

/// Pill size for a given number of text rows (2..=6), bottom-center.
fn pill_geometry(rows: i32) -> (i32, i32, i32, i32) {
    unsafe {
        let mut area = RECT::default();
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut area as *mut _ as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        let w = scaled(680).min(area.right - area.left - 32);
        let h = scaled(46) + rows.clamp(2, 6) * scaled(25) + scaled(14);
        let x = area.left + (area.right - area.left - w) / 2;
        let y = area.bottom - h - scaled(28);
        (x, y, w, h)
    }
}

unsafe fn apply_pill_region(pill: HWND, w: i32, h: i32) {
    let r = scaled(22);
    let region = CreateRoundRectRgn(0, 0, w + 1, h + 1, r, r);
    let _ = SetWindowRgn(pill, region, true);
}

fn tray_tooltip() -> String {
    let guard = STATE.lock().unwrap();
    match guard.as_ref() {
        Some(s) if !s.ready.is_empty() => format!(
            "TinyDictation — Ready ({} loaded) · hold Ctrl+Win",
            s.ready.join(" + ")
        ),
        _ => "TinyDictation — hold Ctrl+Win to dictate (offline)".to_string(),
    }
}

unsafe fn add_tray_icon(hwnd: HWND) {
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
        ..Default::default()
    };
    let tip = wide(&tray_tooltip());
    data.szTip[..tip.len().min(127)].copy_from_slice(&tip[..tip.len().min(127)]);
    let _ = Shell_NotifyIconW(NIM_ADD, &data);
}

unsafe fn update_tray_tooltip() {
    let hwnd = MAIN_HWND.load(Ordering::SeqCst);
    if hwnd == 0 {
        return;
    }
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: HWND(hwnd as *mut _),
        uID: 1,
        uFlags: NIF_TIP,
        ..Default::default()
    };
    let tip = wide(&tray_tooltip());
    data.szTip[..tip.len().min(127)].copy_from_slice(&tip[..tip.len().min(127)]);
    let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
}

unsafe fn remove_tray_icon(hwnd: HWND) {
    let data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    };
    let _ = Shell_NotifyIconW(NIM_DELETE, &data);
}

// ---------- worker thread: mic + ASR (engines resident) ----------

fn worker(cmd_rx: Receiver<Cmd>, ui_tx: Sender<UiEvent>, preload: Vec<&'static str>) {
    let mut engines: HashMap<String, asr::Engine> = HashMap::new();
    // Preload resident model(s) so the first dictation starts instantly,
    // like a system feature. RAM cost is reported via Ready + tray tooltip.
    for lang in preload {
        let started = Instant::now();
        match asr::Engine::load(lang) {
            Ok(e) => {
                engines.insert(lang.to_string(), e);
                let _ = ui_tx.send(UiEvent::Ready {
                    lang: lang.to_string(),
                    secs: started.elapsed().as_secs_f64(),
                });
                notify_ui();
            }
            Err(err) => {
                let _ = ui_tx.send(UiEvent::Error(format!("preload {lang}: {err}")));
                notify_ui();
            }
        }
    }

    while let Ok(cmd) = cmd_rx.recv() {
        match cmd {
            Cmd::Start { lang, gain, app, opts, segment_seconds, vocabulary } => {
                // Mic first: audio queues in the channel while the engine /
                // session spins up, so early words are never clipped.
                let mic = match audio::start(gain) {
                    Ok(m) => m,
                    Err(err) => {
                        let _ = ui_tx.send(UiEvent::Error(err));
                        notify_ui();
                        continue;
                    }
                };
                if !engines.contains_key(&lang) {
                    match asr::Engine::load(&lang) {
                        Ok(e) => {
                            engines.insert(lang.clone(), e);
                        }
                        Err(err) => {
                            let _ = ui_tx.send(UiEvent::Error(err));
                            notify_ui();
                            continue;
                        }
                    }
                }
                let eng = engines.get(&lang).unwrap();
                let mut session = match eng.session(opts, &vocabulary) {
                    Ok(s) => Some(s),
                    Err(err) => {
                        let _ = ui_tx.send(UiEvent::Error(err));
                        notify_ui();
                        continue;
                    }
                };

                let mut acc = asr::TextAccumulator::new();
                let mut audio_buf: Vec<f32> = Vec::new();
                let mut seg_samples: u64 = 0;
                let mut cancelled = false;
                let mut stopping = false;
                let mut last_partial_sent = Instant::now() - Duration::from_secs(1);
                let mut last_level_sent = Instant::now() - Duration::from_secs(1);
                let mut last_draft_saved = Instant::now();
                let mut last_draft_text = String::new();
                let mut last_display = String::new();
                let mut peak = 0f32;

                loop {
                    // Drain mic into a coalescing buffer.
                    while let Ok(chunk) = mic.rx.try_recv() {
                        audio_buf.extend_from_slice(&chunk);
                    }
                    while let Ok(level) = mic.level_rx.try_recv() {
                        peak = peak.max(level);
                    }
                    if peak > 0.0 && last_level_sent.elapsed() >= Duration::from_millis(80) {
                        let _ = ui_tx.send(UiEvent::Level(peak));
                        peak = 0.0;
                        last_level_sent = Instant::now();
                        notify_ui();
                    }

                    // Feed the recogniser in 320 ms blocks (its natural
                    // chunk), checking for Stop/Cancel between blocks so a
                    // long backlog can never swallow the stop command.
                    let mut processed = false;
                    while session.is_some()
                        && (audio_buf.len() >= 5_120 || (stopping && !audio_buf.is_empty()))
                    {
                        let n = audio_buf.len().min(5_120);
                        let block: Vec<f32> = audio_buf.drain(..n).collect();
                        seg_samples += n as u64;
                        let (committed, partial) = session.as_mut().unwrap().push(&block);
                        let (committed, partial) = (committed.to_string(), partial.to_string());
                        acc.set_live(&committed, &partial);
                        processed = true;

                        // Segment rotation at sentence boundaries: finished
                        // text becomes durable, a fresh session continues.
                        let seg_s = seg_samples as f64 / 16_000.0;
                        if !stopping
                            && asr::should_rotate(seg_s, partial.trim().is_empty(), segment_seconds)
                        {
                            let final_text = session.take().unwrap().finish();
                            acc.rotate(final_text);
                            match eng.session(opts, &vocabulary) {
                                Ok(s) => session = Some(s),
                                Err(err) => {
                                    let _ = ui_tx.send(UiEvent::Error(err));
                                    stopping = true;
                                }
                            }
                            seg_samples = 0;
                        }
                        if !stopping {
                            if let Ok(cmd) = cmd_rx.try_recv() {
                                match cmd {
                                    Cmd::Stop => stopping = true,
                                    Cmd::Cancel => {
                                        cancelled = true;
                                        stopping = true;
                                    }
                                    Cmd::Start { .. } => {}
                                }
                            }
                        }
                    }

                    if processed {
                        let display = acc.display();
                        if display != last_display
                            && last_partial_sent.elapsed() >= Duration::from_millis(120)
                        {
                            let (solid, tail) = acc.parts();
                            let _ = ui_tx.send(UiEvent::Partial {
                                words: acc.word_count(),
                                solid,
                                tail,
                            });
                            last_display = display.clone();
                            last_partial_sent = Instant::now();
                            notify_ui();
                        }
                        // Crash-safe draft: the accumulated text survives
                        // even if the app dies right now.
                        if display != last_draft_text
                            && last_draft_saved.elapsed() >= Duration::from_secs(2)
                            && !display.trim().is_empty()
                        {
                            config::save_draft(&config::Draft {
                                at_unix: config::now_unix(),
                                lang: lang.clone(),
                                app: app.clone(),
                                text: display.clone(),
                            });
                            last_draft_text = display;
                            last_draft_saved = Instant::now();
                        }
                    }

                    if stopping {
                        // Capture the last syllable, then finish.
                        std::thread::sleep(Duration::from_millis(120));
                        while let Ok(chunk) = mic.rx.try_recv() {
                            audio_buf.extend_from_slice(&chunk);
                        }
                        if !audio_buf.is_empty() && session.is_some() {
                            let block = std::mem::take(&mut audio_buf);
                            let (committed, partial) = session.as_mut().unwrap().push(&block);
                            acc.set_live(&committed.to_string(), &partial.to_string());
                        }
                        break;
                    }

                    match cmd_rx.try_recv() {
                        Ok(Cmd::Stop) => stopping = true,
                        Ok(Cmd::Cancel) => {
                            cancelled = true;
                            stopping = true;
                        }
                        Ok(Cmd::Start { .. }) => {}
                        Err(std::sync::mpsc::TryRecvError::Empty) => {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                    }
                }

                drop(mic);
                if cancelled {
                    config::clear_draft();
                    let _ = ui_tx.send(UiEvent::Final { raw: String::new(), lang, app });
                } else {
                    let final_text = session.take().map(|s| s.finish()).unwrap_or_default();
                    let raw = acc.finish(&final_text);
                    // Keep the draft until the UI confirms history+insert;
                    // finish_dictation clears it. If anything dies in
                    // between, next start recovers it.
                    if !raw.trim().is_empty() {
                        config::save_draft(&config::Draft {
                            at_unix: config::now_unix(),
                            lang: lang.clone(),
                            app: app.clone(),
                            text: raw.clone(),
                        });
                    }
                    let _ = ui_tx.send(UiEvent::Final { raw, lang, app });
                }
                notify_ui();
            }
            Cmd::Stop | Cmd::Cancel => {}
        }
    }
}

fn notify_ui() {
    // Coalesce: at most one pending WM_WORKER in the UI queue.
    if UI_PENDING.swap(true, Ordering::SeqCst) {
        return;
    }
    let hwnd = MAIN_HWND.load(Ordering::SeqCst);
    if hwnd != 0 {
        unsafe {
            let _ = PostMessageW(HWND(hwnd as *mut _), WM_WORKER, WPARAM(0), LPARAM(0));
        }
    } else {
        UI_PENDING.store(false, Ordering::SeqCst);
    }
}

// ---------- recording control (UI thread) ----------

fn start_recording(locked: bool) {
    debug_log("start_recording");
    let app = insert::foreground_exe();
    let mut guard = STATE.lock().unwrap();
    let Some(state) = guard.as_mut() else { return };
    if state.recording {
        return;
    }
    let lang = state
        .cfg
        .app_language
        .get(&app)
        .cloned()
        .unwrap_or_else(|| state.cfg.language.clone());
    state.lang_badge = if lang == "si" { "සිංහල".into() } else { "English".into() };
    state.recording = true;
    state.locked = locked;
    state.pill_solid.clear();
    state.pill_tail.clear();
    state.pill_status = "Listening…".into();
    state.levels.clear();
    state.words = 0;
    state.started_at = Some(Instant::now());
    RECORDING.store(true, Ordering::SeqCst);
    LOCKED.store(locked, Ordering::SeqCst);
    let vocabulary: Vec<String> = state
        .cfg
        .vocabulary
        .iter()
        .cloned()
        .chain(state.cfg.dictionary.values().cloned())
        .collect();
    if let Some(tx) = &state.cmd_tx {
        let _ = tx.send(Cmd::Start {
            lang,
            gain: state.cfg.mic_gain,
            app,
            opts: asr::SessionOpts { beam: state.cfg.beam, low_cpu: state.cfg.low_cpu },
            segment_seconds: state.cfg.segment_seconds,
            vocabulary,
        });
    }
    drop(guard);
    unsafe {
        let main = MAIN_HWND.load(Ordering::SeqCst);
        if main != 0 {
            SetTimer(HWND(main as *mut _), TIMER_ID, 250, None);
        }
    }
    show_pill(true);
}

fn stop_recording(cancel: bool) {
    let mut guard = STATE.lock().unwrap();
    let Some(state) = guard.as_mut() else { return };
    if !state.recording {
        return;
    }
    state.recording = false;
    state.locked = false;
    RECORDING.store(false, Ordering::SeqCst);
    LOCKED.store(false, Ordering::SeqCst);
    state.pill_status = if cancel { "Cancelled".into() } else { "Finishing…".into() };
    if let Some(tx) = &state.cmd_tx {
        let _ = tx.send(if cancel { Cmd::Cancel } else { Cmd::Stop });
    }
    drop(guard);
    repaint_pill();
}

fn pill_rows_for(text_chars: usize) -> i32 {
    // ~58 chars/line at pill width/font; grow 2..=6 rows with content.
    let lines = (text_chars as f32 / 58.0).ceil() as i32;
    lines.clamp(2, 6)
}

fn show_pill(show: bool) {
    let pill = PILL_HWND.load(Ordering::SeqCst);
    if pill == 0 {
        return;
    }
    unsafe {
        let hwnd = HWND(pill as *mut _);
        if show {
            resize_pill(hwnd, true);
        } else {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
    repaint_pill();
}

/// Resize/reposition the pill for current content; returns true if changed.
unsafe fn resize_pill(pill: HWND, show: bool) -> bool {
    let chars = {
        let guard = STATE.lock().unwrap();
        match guard.as_ref() {
            Some(s) => s.pill_solid.chars().count() + s.pill_tail.chars().count(),
            None => 0,
        }
    };
    let rows = pill_rows_for(chars);
    let (x, y, w, h) = pill_geometry(rows);
    let changed = {
        let mut guard = STATE.lock().unwrap();
        match guard.as_mut() {
            Some(s) if s.pill_h != h => {
                s.pill_h = h;
                true
            }
            _ => false,
        }
    };
    if changed || show {
        let flags = if show {
            SWP_NOACTIVATE | SWP_SHOWWINDOW
        } else {
            SWP_NOACTIVATE
        };
        let _ = SetWindowPos(pill, HWND_TOPMOST, x, y, w, h, flags);
        apply_pill_region(pill, w, h);
    }
    changed
}

fn repaint_pill() {
    let pill = PILL_HWND.load(Ordering::SeqCst);
    if pill != 0 {
        unsafe {
            resize_pill(HWND(pill as *mut _), false);
            let _ = InvalidateRect(HWND(pill as *mut _), None, false);
        }
    }
}

// ---------- keyboard hook (keep it FAST: Windows drops slow LL hooks) ----------

unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let vk = kb.vkCode;
        let down = wparam.0 as u32 == WM_KEYDOWN || wparam.0 as u32 == WM_SYSKEYDOWN;
        let up = wparam.0 as u32 == WM_KEYUP || wparam.0 as u32 == WM_SYSKEYUP;
        let is_ctrl = vk == VK_LCONTROL.0 as u32 || vk == VK_RCONTROL.0 as u32 || vk == VK_CONTROL.0 as u32;
        let is_win = vk == VK_LWIN.0 as u32 || vk == VK_RWIN.0 as u32;

        if is_ctrl {
            if down {
                CTRL_DOWN.store(true, Ordering::SeqCst);
            } else if up {
                CTRL_DOWN.store(false, Ordering::SeqCst);
                if RECORDING.load(Ordering::SeqCst) && !LOCKED.load(Ordering::SeqCst) {
                    stop_recording(false);
                }
            }
        } else if is_win {
            if down && CTRL_DOWN.load(Ordering::SeqCst) {
                if !WIN_DOWN.swap(true, Ordering::SeqCst) {
                    *PRESS_AT.lock().unwrap() = Some(Instant::now());
                    if LOCKED.load(Ordering::SeqCst) {
                        stop_recording(false); // tap while locked = finish
                    } else if !RECORDING.load(Ordering::SeqCst) {
                        start_recording(false);
                    }
                }
                return LRESULT(1); // swallow Win so Start menu stays closed
            }
            if up && WIN_DOWN.swap(false, Ordering::SeqCst) {
                let held = PRESS_AT
                    .lock()
                    .unwrap()
                    .take()
                    .map(|t| t.elapsed())
                    .unwrap_or(Duration::from_secs(1));
                if RECORDING.load(Ordering::SeqCst) && !LOCKED.load(Ordering::SeqCst) {
                    if held < Duration::from_millis(350) {
                        let now = Instant::now();
                        let double = LAST_TAP
                            .lock()
                            .unwrap()
                            .map(|t| now.duration_since(t) < Duration::from_millis(500))
                            .unwrap_or(false);
                        if double {
                            LOCKED.store(true, Ordering::SeqCst);
                            if let Some(state) = STATE.lock().unwrap().as_mut() {
                                state.locked = true;
                            }
                            *LAST_TAP.lock().unwrap() = None;
                        } else {
                            *LAST_TAP.lock().unwrap() = Some(now);
                            stop_recording(false);
                        }
                    } else {
                        stop_recording(false);
                    }
                }
                return LRESULT(1);
            }
            if down && CTRL_DOWN.load(Ordering::SeqCst) && RECORDING.load(Ordering::SeqCst) {
                let recent_tap = LAST_TAP
                    .lock()
                    .unwrap()
                    .map(|t| t.elapsed() < Duration::from_millis(500))
                    .unwrap_or(false);
                if recent_tap {
                    LOCKED.store(true, Ordering::SeqCst);
                    if let Some(state) = STATE.lock().unwrap().as_mut() {
                        state.locked = true;
                    }
                    *LAST_TAP.lock().unwrap() = None;
                }
            }
        } else if vk == VK_ESCAPE.0 as u32 && down && RECORDING.load(Ordering::SeqCst) {
            stop_recording(true);
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

// ---------- window procedures ----------

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_WORKER => {
            UI_PENDING.store(false, Ordering::SeqCst);
            drain_ui_events();
            LRESULT(0)
        }
        WM_TIMER => {
            if RECORDING.load(Ordering::SeqCst) {
                repaint_pill();
            }
            LRESULT(0)
        }
        WM_TRAY => {
            let event = (lparam.0 as u32) & 0xffff;
            if event == WM_RBUTTONUP || event == WM_LBUTTONUP {
                show_tray_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            handle_menu(hwnd, wparam.0 & 0xffff);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn make_font(face: &str, points: i32, weight: i32) -> windows::Win32::Graphics::Gdi::HFONT {
    unsafe {
        CreateFontW(
            -scaled(points * 96 / 72),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_QUALITY.0 as u32,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(wide(face).as_ptr()),
        )
    }
}

/// Word-wrap solid+tail into lines of (word, is_tail); only the last
/// ~1400 chars are laid out (older text has scrolled away, word count in
/// the header proves it is all still there).
unsafe fn layout_lines(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    solid: &str,
    tail: &str,
    max_width: i32,
) -> Vec<Vec<(String, bool)>> {
    let mut words: Vec<(String, bool)> = Vec::new();
    for (text, is_tail) in [(solid, false), (tail, true)] {
        for (i, para) in text.split('\n').enumerate() {
            if i > 0 {
                words.push(("\n".to_string(), is_tail));
            }
            for w in para.split_whitespace() {
                words.push((w.to_string(), is_tail));
            }
        }
    }
    // Keep only the tail end for layout.
    let mut chars = 0usize;
    let mut start = words.len();
    while start > 0 && chars < 1400 {
        chars += words[start - 1].0.chars().count() + 1;
        start -= 1;
    }
    let words = &words[start..];

    let space_w = {
        let mut size = SIZE::default();
        let _ = GetTextExtentPoint32W(hdc, &[' ' as u16], &mut size);
        size.cx
    };
    let mut lines: Vec<Vec<(String, bool)>> = vec![Vec::new()];
    let mut line_w = 0i32;
    for (word, is_tail) in words {
        if word == "\n" {
            lines.push(Vec::new());
            line_w = 0;
            continue;
        }
        let wide_word: Vec<u16> = word.encode_utf16().collect();
        let mut size = SIZE::default();
        let _ = GetTextExtentPoint32W(hdc, &wide_word, &mut size);
        let need = if line_w == 0 { size.cx } else { space_w + size.cx };
        if line_w > 0 && line_w + need > max_width {
            lines.push(Vec::new());
            line_w = 0;
        }
        if line_w > 0 {
            line_w += space_w;
        }
        line_w += size.cx;
        lines.last_mut().unwrap().push((word.clone(), *is_tail));
    }
    lines.retain(|l| !l.is_empty());
    if lines.is_empty() {
        lines.push(Vec::new());
    }
    lines
}

unsafe extern "system" fn pill_proc_inner(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_PAINT {
        let mut ps = PAINTSTRUCT::default();
        let screen_dc = BeginPaint(hwnd, &mut ps);
        let mut rect = RECT::default();
        let _ = GetClientRect(hwnd, &mut rect);
        let (w, h) = (rect.right, rect.bottom);

        // Double-buffer: no flicker while partials stream in.
        let mem_dc = CreateCompatibleDC(screen_dc);
        let bitmap = CreateCompatibleBitmap(screen_dc, w, h);
        let old_bitmap = SelectObject(mem_dc, HGDIOBJ(bitmap.0));
        let hdc = mem_dc;

        let (solid, tail, status, badge, locked, levels, words, elapsed, mode_label) = {
            let guard = STATE.lock().unwrap();
            match guard.as_ref() {
                Some(s) => (
                    s.pill_solid.clone(),
                    s.pill_tail.clone(),
                    s.pill_status.clone(),
                    s.lang_badge.clone(),
                    s.locked,
                    s.levels.iter().copied().collect::<Vec<f32>>(),
                    s.words,
                    s.started_at.map(|t| t.elapsed().as_secs()).unwrap_or(0),
                    cleanup::Mode::from_str(&s.cfg.cleanup_mode).label().to_string(),
                ),
                None => (String::new(), String::new(), String::new(), String::new(), false, Vec::new(), 0, 0, String::new()),
            }
        };

        // Background + subtle border (BGR colors).
        let bg = CreateSolidBrush(COLORREF(0x00221a12));
        FillRect(hdc, &rect, bg);
        let _ = DeleteObject(HBRUSH(bg.0));
        let pen = CreatePen(PS_SOLID, 1, COLORREF(0x004a3a2a));
        let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
        let hollow = CreateSolidBrush(COLORREF(0x00221a12));
        let old_brush = SelectObject(hdc, HGDIOBJ(hollow.0));
        let _ = RoundRect(hdc, 0, 0, w, h, scaled(22), scaled(22));
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen);
        let _ = DeleteObject(HBRUSH(hollow.0));
        let _ = DeleteObject(HGDIOBJ(pen.0));

        SetBkMode(hdc, TRANSPARENT);
        let pad = scaled(20);

        // Header: recording dot, language + mode badge, timer/words, waveform.
        let header_font = make_font("Segoe UI", 10, 600);
        let old_font = SelectObject(hdc, HGDIOBJ(header_font.0));
        SetTextColor(hdc, COLORREF(0x005050e8)); // warm red dot (BGR)
        let _ = TextOutW(hdc, pad, scaled(11), &['●' as u16]);
        SetTextColor(hdc, COLORREF(0x00c8beb0));
        let badge_text = format!(
            "{badge}  ·  {mode_label}{}",
            if locked { "  ·  🔒 locked" } else { "" }
        );
        let mut badge_wide: Vec<u16> = badge_text.encode_utf16().collect();
        let mut badge_rect = RECT { left: pad + scaled(18), top: scaled(8), right: w - scaled(190), bottom: scaled(34) };
        DrawTextW(hdc, &mut badge_wide, &mut badge_rect, DT_LEFT | DT_SINGLELINE | DT_VCENTER);

        let meta = format!("{}:{:02}  ·  {} words", elapsed / 60, elapsed % 60, words);
        let mut meta_wide: Vec<u16> = meta.encode_utf16().collect();
        let mut meta_size = SIZE::default();
        let _ = GetTextExtentPoint32W(hdc, &meta_wide, &mut meta_size);
        let meta_x = w - pad - meta_size.cx;
        SetTextColor(hdc, COLORREF(0x009a8f80));
        let mut meta_rect = RECT { left: meta_x, top: scaled(8), right: w - pad, bottom: scaled(34) };
        DrawTextW(hdc, &mut meta_wide, &mut meta_rect, DT_LEFT | DT_SINGLELINE | DT_VCENTER);

        // Waveform bars (recent mic levels), left of the timer.
        let bar_brush = CreateSolidBrush(COLORREF(0x0068c86a));
        let bars = 24usize;
        let bar_w = scaled(3);
        let gap = scaled(2);
        let wave_w = bars as i32 * (bar_w + gap);
        let wave_x = meta_x - scaled(14) - wave_w;
        let wave_mid = scaled(21);
        for i in 0..bars {
            let level = levels
                .get(levels.len().saturating_sub(bars) + i)
                .copied()
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);
            let bh = (scaled(3) as f32 + level * scaled(16) as f32) as i32;
            let x = wave_x + i as i32 * (bar_w + gap);
            let bar = RECT { left: x, top: wave_mid - bh / 2, right: x + bar_w, bottom: wave_mid + bh / 2 };
            FillRect(hdc, &bar, bar_brush);
        }
        let _ = DeleteObject(HBRUSH(bar_brush.0));
        SelectObject(hdc, old_font);
        let _ = DeleteObject(HGDIOBJ(header_font.0));

        // Body: committed solid white, live tail dimmed, last rows visible.
        let text_font = make_font("Nirmala UI", 13, 400);
        let old_font = SelectObject(hdc, HGDIOBJ(text_font.0));
        let text_top = scaled(40);
        let row_h = scaled(25);
        let max_rows = ((h - text_top - scaled(10)) / row_h).max(1) as usize;
        if solid.is_empty() && tail.is_empty() {
            if !status.is_empty() {
                SetTextColor(hdc, COLORREF(0x00a89c8c));
                let mut status_wide: Vec<u16> = status.encode_utf16().collect();
                let mut status_rect = RECT { left: pad, top: text_top, right: w - pad, bottom: text_top + row_h };
                DrawTextW(hdc, &mut status_wide, &mut status_rect, DT_LEFT | DT_SINGLELINE | DT_VCENTER);
            }
        } else {
            let lines = layout_lines(hdc, &solid, &tail, w - pad * 2);
            let visible = &lines[lines.len().saturating_sub(max_rows)..];
            let space_w = {
                let mut size = SIZE::default();
                let _ = GetTextExtentPoint32W(hdc, &[' ' as u16], &mut size);
                size.cx
            };
            for (row, line) in visible.iter().enumerate() {
                let y = text_top + row as i32 * row_h;
                let mut x = pad;
                for (word, is_tail) in line {
                    SetTextColor(
                        hdc,
                        if *is_tail { COLORREF(0x00a89c8c) } else { COLORREF(0x00f5f0e8) },
                    );
                    let wide_word: Vec<u16> = word.encode_utf16().collect();
                    let _ = TextOutW(hdc, x, y, &wide_word);
                    let mut size = SIZE::default();
                    let _ = GetTextExtentPoint32W(hdc, &wide_word, &mut size);
                    x += size.cx + space_w;
                }
            }
        }
        SelectObject(hdc, old_font);
        let _ = DeleteObject(HGDIOBJ(text_font.0));

        let _ = BitBlt(screen_dc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
        SelectObject(mem_dc, old_bitmap);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(mem_dc);
        let _ = EndPaint(hwnd, &ps);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn pill_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    pill_proc_inner(hwnd, msg, wparam, lparam)
}

fn drain_ui_events() {
    let events: Vec<UiEvent> = {
        let mut guard = STATE.lock().unwrap();
        let Some(state) = guard.as_mut() else { return };
        let mut out = Vec::new();
        if let Some(rx) = &state.ui_rx {
            while let Ok(ev) = rx.try_recv() {
                out.push(ev);
            }
        }
        out
    };
    let mut dirty = false;
    for ev in events {
        match ev {
            UiEvent::Partial { solid, tail, words } => {
                if let Some(state) = STATE.lock().unwrap().as_mut() {
                    state.pill_solid = solid;
                    state.pill_tail = tail;
                    state.words = words;
                    if !state.pill_solid.is_empty() || !state.pill_tail.is_empty() {
                        state.pill_status.clear();
                    }
                }
                dirty = true;
            }
            UiEvent::Level(level) => {
                if let Some(state) = STATE.lock().unwrap().as_mut() {
                    state.levels.push_back(level);
                    while state.levels.len() > 24 {
                        state.levels.pop_front();
                    }
                }
                dirty = true;
            }
            UiEvent::Ready { lang, secs } => {
                debug_log(&format!("ready event {lang} {secs:.2}s"));
                eprintln!("preloaded {lang} in {secs:.2}s");
                if let Some(state) = STATE.lock().unwrap().as_mut() {
                    let label = if lang == "si" { "සිංහල" } else { "English" };
                    if !state.ready.iter().any(|r| r == label) {
                        state.ready.push(label.to_string());
                    }
                }
                debug_log("updating tray tooltip");
                unsafe { update_tray_tooltip() };
                debug_log("tray tooltip updated");
            }
            UiEvent::Error(err) => {
                if let Some(state) = STATE.lock().unwrap().as_mut() {
                    state.pill_status = format!("⚠ {err}");
                    state.recording = false;
                }
                RECORDING.store(false, Ordering::SeqCst);
                show_pill(true);
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_millis(3500));
                    if !RECORDING.load(Ordering::SeqCst) {
                        show_pill(false);
                    }
                });
            }
            UiEvent::Final { raw, lang, app } => finish_dictation(raw, lang, app),
        }
    }
    if dirty {
        repaint_pill();
    }
}

fn finish_dictation(raw: String, lang: String, app: String) {
    let (text, method) = {
        let guard = STATE.lock().unwrap();
        let Some(state) = guard.as_ref() else { return };
        let profile = match state.cfg.app_profiles.get(&app).map(|s| s.as_str()) {
            Some("exact") => cleanup::Profile::Exact,
            Some("casual") => cleanup::Profile::Casual,
            _ => cleanup::Profile::Normal,
        };
        let ctx = cleanup::Cleanup {
            dictionary: &state.cfg.dictionary,
            snippets: &state.cfg.snippets,
            fillers: &state.cfg.fillers,
            profile,
            mode: cleanup::Mode::from_str(&state.cfg.cleanup_mode),
        };
        let mut cleaned = cleanup::apply(&raw, &ctx);
        if state.cfg.output_mode == "singlish" {
            cleaned = cleanup::to_singlish(&cleaned);
        }
        (cleaned, state.cfg.insert_method.clone())
    };

    if text.trim().is_empty() {
        config::clear_draft();
        show_pill(false);
        return;
    }
    // History FIRST, insert second: even if insert fails, the dictation
    // exists in history and on the clipboard — it can never just vanish.
    config::push_history(config::HistoryEntry {
        at_unix: config::now_unix(),
        lang: lang.clone(),
        app: app.clone(),
        text: text.clone(),
    });
    config::clear_draft();
    {
        let mut guard = STATE.lock().unwrap();
        if let Some(state) = guard.as_mut() {
            if !app.is_empty() {
                state.cfg.app_language.insert(app.clone(), lang.clone());
                config::save(&state.cfg);
            }
            state.pill_solid = text.clone();
            state.pill_tail.clear();
            state.pill_status.clear();
            state.last_final = text.clone();
            state.words = text.split_whitespace().count();
        }
    }
    repaint_pill();
    match insert::insert_text(&text, &method) {
        Ok(how) => {
            eprintln!("inserted via {how} into {app}: {text}");
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_millis(900));
                if !RECORDING.load(Ordering::SeqCst) {
                    show_pill(false);
                }
            });
        }
        Err(err) => {
            let copied = insert::copy_to_clipboard(&text);
            if let Some(state) = STATE.lock().unwrap().as_mut() {
                state.pill_status = format!(
                    "⚠ {err} — {}",
                    if copied {
                        "text copied to clipboard (Ctrl+V) and saved in History"
                    } else {
                        "text saved in History"
                    }
                );
                state.pill_solid.clear();
            }
            show_pill(true);
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_millis(5000));
                if !RECORDING.load(Ordering::SeqCst) {
                    show_pill(false);
                }
            });
        }
    }
}

unsafe fn show_tray_menu(hwnd: HWND) {
    let Ok(menu) = CreatePopupMenu() else { return };
    let (lang, mode, stats) = {
        let guard = STATE.lock().unwrap();
        match guard.as_ref() {
            Some(s) => (s.cfg.language.clone(), s.cfg.cleanup_mode.clone(), config::stats_line()),
            None => ("si".into(), "meaning".into(), String::new()),
        }
    };
    let check = |active: bool, label: &str| {
        if active { format!("✓ {label}") } else { label.to_string() }
    };
    let _ = AppendMenuW(menu, MF_STRING, ID_LANG_SI, PCWSTR(wide(&check(lang == "si", "සිංහල (Sinhala)")).as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, ID_LANG_EN, PCWSTR(wide(&check(lang == "en", "English")).as_ptr()));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, ID_MODE_MEANING, PCWSTR(wide(&check(mode == "meaning", "Meaning ✦ (recreate what I meant)")).as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, ID_MODE_CLEAN, PCWSTR(wide(&check(mode == "clean", "Clean")).as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, ID_MODE_RAW, PCWSTR(wide(&check(mode == "raw", "Raw (verbatim)")).as_ptr()));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, ID_ADD_CORRECTION, PCWSTR(wide("Add correction… (teach a word)").as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, ID_HISTORY, PCWSTR(wide("History (re-copy from file)").as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, ID_CONFIG, PCWSTR(wide("Settings / dictionary / snippets (JSON)").as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, ID_STATS, PCWSTR(wide(&stats).as_ptr()));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, ID_QUIT, PCWSTR(wide("Quit").as_ptr()));

    let mut pt = windows::Win32::Foundation::POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, None);
    let _ = DestroyMenu(menu);
}

fn handle_menu(hwnd: HWND, id: usize) {
    match id {
        ID_LANG_SI | ID_LANG_EN => {
            let lang = if id == ID_LANG_SI { "si" } else { "en" };
            if let Some(state) = STATE.lock().unwrap().as_mut() {
                state.cfg.language = lang.to_string();
                config::save(&state.cfg);
            }
        }
        ID_MODE_RAW | ID_MODE_CLEAN | ID_MODE_MEANING => {
            let mode = match id {
                ID_MODE_RAW => "raw",
                ID_MODE_CLEAN => "clean",
                _ => "meaning",
            };
            if let Some(state) = STATE.lock().unwrap().as_mut() {
                state.cfg.cleanup_mode = mode.to_string();
                config::save(&state.cfg);
            }
            repaint_pill();
        }
        ID_ADD_CORRECTION => open_correction_dialog(),
        ID_HISTORY => open_path(&config::history_path()),
        ID_CONFIG => open_path(&config::config_path()),
        ID_STATS => {
            let stats = config::stats_line();
            unsafe {
                MessageBoxW(
                    hwnd,
                    PCWSTR(wide(&stats).as_ptr()),
                    PCWSTR(wide("TinyDictation stats").as_ptr()),
                    MB_OK,
                );
            }
        }
        ID_QUIT => unsafe {
            PostQuitMessage(0);
        },
        _ => {}
    }
}

fn open_path(path: &std::path::Path) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if !path.exists() {
        let _ = std::fs::write(path, if path.extension().map(|e| e == "json").unwrap_or(false) { "[]" } else { "" });
    }
    unsafe {
        ShellExecuteW(
            None,
            PCWSTR(wide("open").as_ptr()),
            PCWSTR(wide(&path.to_string_lossy()).as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

// ---------- correction quick-add dialog ----------

fn open_correction_dialog() {
    unsafe {
        let existing = CORR_HWND.load(Ordering::SeqCst);
        if existing != 0 {
            let _ = SetForegroundWindow(HWND(existing as *mut _));
            return;
        }
        let instance = GetModuleHandleW(None).unwrap();
        let class_name = wide("TinyDictationCorrection");
        let (w, h) = (scaled(430), scaled(225));
        let mut area = RECT::default();
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut area as *mut _ as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        let x = area.left + (area.right - area.left - w) / 2;
        let y = area.top + (area.bottom - area.top - h) / 2;
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(wide("Teach TinyDictation a word").as_ptr()),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
            x, y, w, h,
            None, None, instance, None,
        ) else {
            return;
        };
        CORR_HWND.store(hwnd.0 as isize, Ordering::SeqCst);

        let font = make_font("Segoe UI", 10, 400);
        let mut make = |class: &str, text: &str, style: WINDOW_STYLE, x: i32, y: i32, w: i32, h: i32, id: usize| {
            let child = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(wide(class).as_ptr()),
                PCWSTR(wide(text).as_ptr()),
                WS_CHILD | WS_VISIBLE | style,
                scaled(x), scaled(y), scaled(w), scaled(h),
                hwnd,
                HMENU(id as *mut _),
                instance,
                None,
            )
            .unwrap_or_default();
            SendMessageW(child, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
            child
        };
        make("STATIC", "It heard (wrong word):", WINDOW_STYLE(0), 16, 14, 380, 20, 0);
        let heard = make("EDIT", "", WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32), 16, 36, 380, 26, 301);
        make("STATIC", "I meant (correct word):", WINDOW_STYLE(0), 16, 74, 380, 20, 0);
        let meant = make("EDIT", "", WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32), 16, 96, 380, 26, 302);
        make("BUTTON", "Save correction", WINDOW_STYLE(BS_DEFPUSHBUTTON as u32), 216, 140, 180, 32, ID_CORR_SAVE);
        make("BUTTON", "Cancel", WINDOW_STYLE(0), 116, 140, 90, 32, ID_CORR_CANCEL);
        CORR_HEARD.store(heard.0 as isize, Ordering::SeqCst);
        CORR_MEANT.store(meant.0 as isize, Ordering::SeqCst);
        let _ = SetFocus(heard);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

unsafe fn edit_text(hwnd_isize: isize) -> String {
    if hwnd_isize == 0 {
        return String::new();
    }
    let mut buf = [0u16; 256];
    let n = GetWindowTextW(HWND(hwnd_isize as *mut _), &mut buf);
    String::from_utf16_lossy(&buf[..n.max(0) as usize]).trim().to_string()
}

unsafe extern "system" fn correction_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            match wparam.0 & 0xffff {
                ID_CORR_SAVE => {
                    let heard = edit_text(CORR_HEARD.load(Ordering::SeqCst));
                    let meant = edit_text(CORR_MEANT.load(Ordering::SeqCst));
                    if !heard.is_empty() && !meant.is_empty() {
                        if let Some(state) = STATE.lock().unwrap().as_mut() {
                            state.cfg.dictionary.insert(heard.to_lowercase(), meant.clone());
                            if !state.cfg.vocabulary.iter().any(|v| v == &meant) {
                                state.cfg.vocabulary.push(meant);
                            }
                            config::save(&state.cfg);
                        }
                    }
                    let _ = DestroyWindow(hwnd);
                }
                ID_CORR_CANCEL => {
                    let _ = DestroyWindow(hwnd);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            CORR_HWND.store(0, Ordering::SeqCst);
            CORR_HEARD.store(0, Ordering::SeqCst);
            CORR_MEANT.store(0, Ordering::SeqCst);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
