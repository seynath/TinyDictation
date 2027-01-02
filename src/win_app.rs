//! Native Win32 shell: tray icon, configurable hold-to-talk shortcut
//! (Ctrl+Win default, Ctrl+Fn if the keyboard emits Fn, Right Ctrl,
//! CapsLock, Ctrl+Alt, or a recorded custom chord), no-focus-steal pill
//! overlay with acrylic blur, History + Settings + onboarding windows,
//! worker thread owning mic + TinyASR sessions.
//!
//! v0.4: dashboard main window (Home/History/Dictionary/Snippets/
//! Shortcuts/Settings/About), proper icon, configurable helper chords,
//! and keyboard-hook fail-safes after the v0.3 stuck-Win incident
//! (see hook_logic.rs for the root cause).
//! v0.3: shortcut recorder + Fn-key diagnostic capture, real History UI,
//! DWM acrylic/rounded/dark backdrop, auto-language (tinylid), whisper
//! auto-gain, mouse side-button trigger, send-on-command, undo, file
//! transcription with SRT, start-on-login, pause, sound cues, mic picker,
//! DPAPI-encrypted history toggle, backup/restore.

use crate::{ai, asr, audio, cleanup, config, hook_logic, insert};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU8, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateRoundRectRgn, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect,
    GetMonitorInfoW, GetStockObject, GetTextExtentPoint32W, InvalidateRect, MonitorFromWindow,
    RoundRect, SelectObject, SetBkMode, MONITORINFO, MONITOR_DEFAULTTONEAREST, NULL_BRUSH,
    SetTextColor, SetWindowRgn, TextOutW, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DEFAULT_PITCH, DT_CENTER, DT_LEFT, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE,
    HBRUSH, HGDIOBJ, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_SET_VALUE, REG_SZ,
};
use windows::Win32::UI::Controls::Dialogs::{GetOpenFileNameW, OPENFILENAMEW, OFN_FILEMUSTEXIST, OFN_PATHMUSTEXIST};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetAsyncKeyState, SetFocus};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, ShellExecuteW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, ODS_FOCUS, ODS_SELECTED};
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 1;
const WM_WORKER: u32 = WM_APP + 2;
const WM_OPEN_HISTORY: u32 = WM_APP + 10;
const WM_UNDO: u32 = WM_APP + 11;
const WM_CAPTURE_UPDATE: u32 = WM_APP + 12;
const WM_OPEN_DASHBOARD: u32 = WM_APP + 13; // wparam = page
const WM_TOGGLE_PAUSE: u32 = WM_APP + 14;
const WM_PANIC_DISABLE: u32 = WM_APP + 15;
const WM_STOP_RECORDING: u32 = WM_APP + 16;
const TIMER_WATCHDOG: usize = 3;
const TIMER_DASH: usize = 4;
const ID_LANG_SI: usize = 101;
const ID_LANG_EN: usize = 102;
const ID_HISTORY: usize = 103;
const ID_CONFIG: usize = 104;
const ID_STATS: usize = 105;
const ID_QUIT: usize = 106;
const ID_MODE_RAW: usize = 107;
const ID_MODE_CLEAN: usize = 108;
const ID_MODE_MEANING: usize = 109;
const ID_MODE_AI: usize = 120;
const ID_ADD_CORRECTION: usize = 110;
const ID_SETTINGS: usize = 111;
const ID_TRANSCRIBE_FILE: usize = 112;
const ID_PAUSE: usize = 113;
const ID_LANG_AUTO: usize = 114;
const ID_OUTPUT_NATIVE: usize = 115;
const ID_OUTPUT_SINGLISH: usize = 116;
const ID_UNDO: usize = 117;
const ID_OPEN_DASH: usize = 118;
const ID_SHORTCUTS: usize = 119;
const ID_CORR_SAVE: usize = 201;
const ID_CORR_CANCEL: usize = 202;
const TIMER_ID: usize = 1;
const TIMER_FADE: usize = 2;
// History window controls
const ID_H_SEARCH: usize = 401;
const ID_H_LIST: usize = 402;
const ID_H_DETAIL: usize = 403;
const ID_H_COPY: usize = 404;
const ID_H_REINSERT: usize = 405;
const ID_H_DELETE: usize = 406;
const ID_H_SAVE_EDIT: usize = 407;
const ID_H_EXPORT: usize = 408;
const ID_H_CLOSE: usize = 409;
// Settings controls (500..)
const ID_S_PRESET_BASE: usize = 500; // +0..5 presets
const ID_S_RECORD: usize = 510;
const ID_S_TEST_FN: usize = 511;
const ID_S_CHK_BASE: usize = 520; // +0..8 checkboxes
const ID_S_LANG_BASE: usize = 540; // si/en/auto
const ID_S_OUTPUT_BASE: usize = 545; // native/singlish
const ID_S_MIC_COMBO: usize = 550;
const ID_S_HISTORY: usize = 551;
const ID_S_FILE: usize = 552;
const ID_S_CORRECTION: usize = 553;
const ID_S_BACKUP: usize = 554;
const ID_S_RESTORE: usize = 555;
const ID_S_EXPORT: usize = 556;
const ID_S_CONFIG_JSON: usize = 557;
const ID_S_ONBOARDING: usize = 558;
const ID_S_CLOSE: usize = 559;
const ID_S_PRELOAD: usize = 560;
// Onboarding controls
const ID_O_MIC_TEST: usize = 601;
const ID_O_DONE: usize = 602;
const ID_O_SKIP: usize = 603;
const ID_O_TRY: usize = 604;
const ID_O_STATUS: usize = 605;

enum Cmd {
    Start {
        session_id: u64,
        lang: String, // "si" | "en" | "auto"
        gain: f32,
        whisper: bool,
        mic_device: String,
        app: String,
        opts: asr::SessionOpts,
        segment_seconds: u64,
        vocabulary: Vec<String>,
    },
    Stop,
    Cancel,
    TranscribeFile {
        path: String,
        lang: String,
        opts: asr::SessionOpts,
        vocabulary: Vec<String>,
    },
}

enum UiEvent {
    Partial { solid: String, tail: String, words: usize },
    Level(f32),
    Final { session_id: u64, raw: String, lang: String, app: String },
    Error(String),
    Ready { lang: String, secs: f64 },
    Detected { lang: String, prob: f32 },
    FileDone { txt_path: String, words: usize },
    MicTest { peak: f32, ok: bool, msg: String },
    /// AI polish finished on a worker thread; insert now (UI thread).
    AiFinal {
        session: u64,
        text: String,
        lang: String,
        app: String,
        send: bool,
        ai_applied: bool,
        ai_provider: String,
        note: Option<String>,
        latency_ms: u128,
    },
    /// AI settings async result (test/fetch/detect) for the dashboard.
    AiStatus { msg: String, rebuild: bool },
}

struct State {
    cfg: config::Config,
    cmd_tx: Option<Sender<Cmd>>,
    ui_tx: Option<Sender<UiEvent>>,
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
    /// (text, app exe, when) of the last insertion, for undo.
    last_insert: Option<(String, String, Instant)>,
    confirm: bool,
    /// Current dictation session id (monotonic; insert idempotency).
    session_id: u64,
    insert_gate: hook_logic::InsertGate,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
static PILL_HWND: AtomicIsize = AtomicIsize::new(0);
static CORR_HWND: AtomicIsize = AtomicIsize::new(0);
static CORR_HEARD: AtomicIsize = AtomicIsize::new(0);
static CORR_MEANT: AtomicIsize = AtomicIsize::new(0);
static HISTORY_HWND: AtomicIsize = AtomicIsize::new(0);
static SETTINGS_HWND: AtomicIsize = AtomicIsize::new(0);
static ONBOARD_HWND: AtomicIsize = AtomicIsize::new(0);
static PREV_FOREGROUND: AtomicIsize = AtomicIsize::new(0);
static RECORDING: AtomicBool = AtomicBool::new(false);
static LOCKED: AtomicBool = AtomicBool::new(false);
static UI_PENDING: AtomicBool = AtomicBool::new(false);
static PRESS_AT: Mutex<Option<Instant>> = Mutex::new(None);
static LAST_TAP: Mutex<Option<Instant>> = Mutex::new(None);
// Shortcut engine (read from the LL hook; keep it lock-light and fast).
static PAUSED: AtomicBool = AtomicBool::new(false);
static MOUSE_TRIGGER: AtomicBool = AtomicBool::new(false);
static MOUSE_BUTTON: AtomicU32 = AtomicU32::new(1);
/// 0 ctrl_win, 1 ctrl_fn, 2 right_ctrl, 3 capslock, 4 ctrl_alt, 5 custom
static PRESET: AtomicU8 = AtomicU8::new(0);
static FN_VK: AtomicU32 = AtomicU32::new(0);
static CUSTOM_VKS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
static PRESSED: Mutex<hook_logic::KeyTracker> = Mutex::new(hook_logic::KeyTracker::new());
static CHORD_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Configurable helper chords (VK lists), synced from config.
static HISTORY_VKS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
static UNDO_VKS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
static PAUSE_VKS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
/// Capture mode: 0 none, 1 record shortcut, 2 test Fn key.
/// Target for mode 1: 0 hold-to-talk, 1 history, 2 undo, 3 pause.
static CAPTURE_MODE: AtomicU8 = AtomicU8::new(0);
static CAPTURE_TARGET: AtomicU8 = AtomicU8::new(0);
static CAPTURE_HWND: AtomicIsize = AtomicIsize::new(0);
static CAPTURE_DEADLINE: Mutex<Option<Instant>> = Mutex::new(None);
static CAPTURED: Mutex<Vec<(u32, u32, bool)>> = Mutex::new(Vec::new());
static HOOK_KB: AtomicIsize = AtomicIsize::new(0);
static HOOK_MOUSE: AtomicIsize = AtomicIsize::new(0);
static DASH_HWND: AtomicIsize = AtomicIsize::new(0);
static DASH_PAGE: AtomicU8 = AtomicU8::new(0);
static DASH_HOT: AtomicU32 = AtomicU32::new(0);
static DASH_HIST_FILTERED: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static DASH_KEYS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static PILL_ALPHA: AtomicU32 = AtomicU32::new(243);
static PILL_FADE_TARGET: AtomicU32 = AtomicU32::new(243);
static HISTORY_FILTERED: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static PILL_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static WORKER_BUSY: AtomicBool = AtomicBool::new(true);
static TAP_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static AI_MODELS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static AI_DETECTED: Mutex<Vec<ai::Detected>> = Mutex::new(Vec::new());
static AI_LAST_STATUS: Mutex<String> = Mutex::new(String::new());

fn preset_id(name: &str) -> u8 {
    match name {
        "ctrl_fn" => 1,
        "right_ctrl" => 2,
        "capslock" => 3,
        "ctrl_alt" => 4,
        "custom" => 5,
        _ => 0,
    }
}
fn preset_name(id: u8) -> &'static str {
    ["ctrl_win", "ctrl_fn", "right_ctrl", "capslock", "ctrl_alt", "custom"]
        [(id as usize).min(5)]
}
fn preset_label(name: &str) -> &'static str {
    match name {
        "ctrl_fn" => "Ctrl + Fn",
        "right_ctrl" => "Right Ctrl (hold)",
        "capslock" => "CapsLock (hold)",
        "ctrl_alt" => "Ctrl + Alt",
        "custom" => "Custom chord",
        _ => "Ctrl + Win",
    }
}

/// Push config values the hooks need into atomics.
fn sync_hook_config(cfg: &config::Config) {
    PRESET.store(preset_id(&cfg.shortcut_preset), Ordering::SeqCst);
    FN_VK.store(cfg.fn_vk, Ordering::SeqCst);
    *CUSTOM_VKS.lock().unwrap() = cfg.custom_shortcut_vks.clone();
    *HISTORY_VKS.lock().unwrap() = cfg.history_shortcut_vks.clone();
    *UNDO_VKS.lock().unwrap() = cfg.undo_shortcut_vks.clone();
    *PAUSE_VKS.lock().unwrap() = cfg.pause_shortcut_vks.clone();
    let was_paused = PAUSED.swap(cfg.paused, Ordering::SeqCst);
    if cfg.paused && !was_paused {
        // Pausing mid-chord must not strand a modifier in the OS.
        reset_key_state("pause");
    }
    MOUSE_TRIGGER.store(cfg.mouse_trigger, Ordering::SeqCst);
    MOUSE_BUTTON.store(cfg.mouse_button.max(1), Ordering::SeqCst);
    config::set_encrypt_history(cfg.encrypt_history);
}

fn vk_name(vk: u32) -> String {
    match vk {
        0x11 => "Ctrl".into(),
        0xA2 => "Left Ctrl".into(),
        0xA3 => "Right Ctrl".into(),
        0x12 => "Alt".into(),
        0xA4 => "Left Alt".into(),
        0xA5 => "Right Alt".into(),
        0x10 => "Shift".into(),
        0xA0 => "Left Shift".into(),
        0xA1 => "Right Shift".into(),
        0x5B | 0x5C => "Win".into(),
        0x14 => "CapsLock".into(),
        0x20 => "Space".into(),
        0x09 => "Tab".into(),
        0x1B => "Esc".into(),
        0x0D => "Enter".into(),
        0x70..=0x7B => format!("F{}", vk - 0x6F),
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).unwrap_or('?').to_string(),
        _ => format!("VK 0x{vk:02X}"),
    }
}

fn chord_label(cfg: &config::Config) -> String {
    if cfg.shortcut_preset == "custom" && !cfg.custom_shortcut_vks.is_empty() {
        cfg.custom_shortcut_vks
            .iter()
            .map(|v| vk_name(*v))
            .collect::<Vec<_>>()
            .join(" + ")
    } else if cfg.shortcut_preset == "ctrl_fn" && cfg.fn_vk == 0 {
        "Ctrl + Fn (Fn not detected yet — use Test Fn key)".into()
    } else {
        preset_label(&cfg.shortcut_preset).into()
    }
}

fn vks_label(vks: &[u32]) -> String {
    vks.iter().map(|v| vk_name(*v)).collect::<Vec<_>>().join(" + ")
}

/// Clear all tracked key state and synthetically release every modifier.
/// The universal fail-safe: dictation end/cancel, pause, quit, panic,
/// watchdog, capture end.
fn reset_key_state(reason: &str) {
    PRESSED.lock().unwrap().clear();
    CHORD_ACTIVE.store(false, Ordering::SeqCst);
    insert::release_all_modifiers();
    debug_log(&format!("key state reset ({reason}); modifiers released"));
}

fn end_capture(reason: &str) {
    if CAPTURE_MODE.swap(0, Ordering::SeqCst) != 0 {
        *CAPTURE_DEADLINE.lock().unwrap() = None;
        reset_key_state(reason);
    }
}

fn start_capture(mode: u8, target: u8, hwnd: HWND) {
    CAPTURED.lock().unwrap().clear();
    CAPTURE_TARGET.store(target, Ordering::SeqCst);
    CAPTURE_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
    *CAPTURE_DEADLINE.lock().unwrap() = Some(Instant::now() + Duration::from_secs(10));
    CAPTURE_MODE.store(mode, Ordering::SeqCst);
}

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

pub fn run(show_dashboard: bool) {
    // Per-monitor DPI awareness: without it Windows bitmap-stretches
    // the whole UI blurry at 125/150% and scaled() is a no-op.
    unsafe {
        use windows::Win32::UI::HiDpi::{
            SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        };
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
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
        insert::release_all_modifiers();
    }));
    // Single instance: two tray apps would fight over the hotkey.
    unsafe {
        use windows::Win32::System::Threading::CreateMutexExW;
        use windows::Win32::Foundation::GetLastError;
        let name = wide("TinyDictationSingleInstance");
        let _mutex = CreateMutexExW(None, PCWSTR(name.as_ptr()), 0, 0x0010_0000);
        if GetLastError().0 == 183 {
            // ERROR_ALREADY_EXISTS: ask the running instance to show its
            // dashboard (desktop/Start shortcut behaviour), then exit.
            let existing = FindWindowW(PCWSTR(wide("TinyDictationMain").as_ptr()), None);
            if let Ok(hwnd) = existing {
                let _ = PostMessageW(hwnd, WM_OPEN_DASHBOARD, WPARAM(0), LPARAM(0));
            }
            eprintln!("TinyDictation already running; opening its dashboard.");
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
            mode: String::new(),
            recovered: true,
            words: 0,
            ai_applied: false,
            ai_provider: String::new(),
        });
    });
    sync_hook_config(&cfg);
    let show_onboarding = !cfg.onboarding_done;
    let preload = cfg.preload_langs();
    let (cmd_tx, cmd_rx) = channel::<Cmd>();
    let (ui_tx, ui_rx) = channel::<UiEvent>();
    let ui_tx_state = ui_tx.clone();
    std::thread::spawn(move || worker(cmd_rx, ui_tx, preload));

    *STATE.lock().unwrap() = Some(State {
        cfg,
        cmd_tx: Some(cmd_tx),
        ui_tx: Some(ui_tx_state),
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
        last_insert: None,
        confirm: false,
        session_id: 0,
        insert_gate: hook_logic::InsertGate::new(),
    });

    unsafe {
        let instance = GetModuleHandleW(None).unwrap();
        let class_name = wide("TinyDictationMain");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(main_proc),
            hInstance: instance.into(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: load_app_icon(false),
            hIconSm: load_app_icon(false),
            ..Default::default()
        };
        RegisterClassExW(&wc);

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
            hbrBackground: CreateSolidBrush(COLORREF(0x001d1612)),
            ..Default::default()
        };
        RegisterClassW(&cwc);

        for (name, proc_) in [
            ("TinyDictationHistory", history_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT),
            ("TinyDictationSettings", settings_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT),
            ("TinyDictationOnboarding", onboarding_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT),
            ("TinyDictationDashboard", dashboard_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT),
        ] {
            let cn = wide(name);
            let wc2 = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc_),
                hInstance: instance.into(),
                lpszClassName: PCWSTR(cn.as_ptr()),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hbrBackground: CreateSolidBrush(COLORREF(0x001a1410)),
                hIcon: load_app_icon(false),
                hIconSm: load_app_icon(false),
                ..Default::default()
            };
            let reg = RegisterClassExW(&wc2);
            if reg == 0 {
                debug_log(&format!("RegisterClassExW failed for {name}"));
            }
        }
        apply_blur(pill);

        debug_log("windows created, adding tray icon");
        add_tray_icon(hwnd);
        debug_log("tray icon added, installing hook");
        install_hooks();
        SetTimer(hwnd, TIMER_WATCHDOG, 1000, None);
        debug_log("hook installed, entering message loop");
        // Worker may have posted Ready/Error before MAIN_HWND existed.
        let _ = PostMessageW(hwnd, WM_WORKER, WPARAM(0), LPARAM(0));
        TASKBAR_CREATED.store(
            RegisterWindowMessageW(PCWSTR(wide("TaskbarCreated").as_ptr())),
            Ordering::SeqCst,
        );
        eprintln!("TinyDictation running. Hold the shortcut to dictate; tray icon for menu.");
        if show_onboarding {
            open_onboarding();
        }
        if show_dashboard {
            open_dashboard(0);
        }

        if recovered.is_some() {
            if let Some(state) = STATE.lock().unwrap().as_mut() {
                state.pill_status =
                    "Recovered an unsaved dictation → saved in History".to_string();
                state.lang_badge = "TinyDictation".to_string();
            }
            show_pill(true);
            schedule_hide_pill(4000);
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            // Tab / Enter / Esc navigation inside our own windows.
            let mut handled = false;
            for slot in [&DASH_HWND, &ONBOARD_HWND, &HISTORY_HWND, &SETTINGS_HWND, &CORR_HWND] {
                let w = slot.load(Ordering::SeqCst);
                if w != 0 {
                    let win = HWND(w as *mut _);
                    if IsWindowVisible(win).as_bool() && IsDialogMessageW(win, &msg).as_bool() {
                        handled = true;
                        break;
                    }
                }
            }
            if !handled {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        reset_key_state("quit");
        remove_hooks();
        remove_tray_icon(hwnd);
    }
}

/// Pill size for a given number of text rows (2..=6), bottom-center.
fn pill_geometry(rows: i32) -> (i32, i32, i32, i32) {
    unsafe {
        // Pill belongs on the monitor the user is dictating into, not
        // always the primary (multi-monitor setups).
        let mut area = RECT::default();
        let fg = GetForegroundWindow();
        let mon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !mon.0.is_null() && GetMonitorInfoW(mon, &mut info).as_bool() {
            area = info.rcWork;
        } else {
            let _ = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some(&mut area as *mut _ as *mut core::ffi::c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
        }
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
        Some(s) if s.cfg.paused => "TinyDictation — Paused (tray menu to resume)".to_string(),
        Some(s) if !s.ready.is_empty() => format!(
            "TinyDictation — Ready ({} loaded) · hold {}",
            s.ready.join(" + "),
            chord_label(&s.cfg)
        ),
        Some(s) => format!(
            "TinyDictation — hold {} to dictate (offline)",
            chord_label(&s.cfg)
        ),
        _ => "TinyDictation — offline dictation".to_string(),
    }
}

unsafe fn add_tray_icon(hwnd: HWND) {
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: load_app_icon(false),
        ..Default::default()
    };
    let tip = wide(&tray_tooltip());
    data.szTip[..tip.len().min(127)].copy_from_slice(&tip[..tip.len().min(127)]);
    let _ = Shell_NotifyIconW(NIM_ADD, &data);
}

/// Embedded icon resources (assets/tinydictation.rc): 1 = normal,
/// 2 = recording (red dot). Falls back to the stock icon if resources
/// were not embedded (e.g. rc.exe missing at build time).
unsafe fn load_app_icon(recording: bool) -> HICON {
    let instance = GetModuleHandleW(None).unwrap_or_default();
    LoadIconW(
        instance,
        PCWSTR(if recording { 2usize } else { 1usize } as *const u16),
    )
    .unwrap_or_else(|_| LoadIconW(None, IDI_APPLICATION).unwrap_or_default())
}

unsafe fn update_tray_icon() {
    let hwnd = MAIN_HWND.load(Ordering::SeqCst);
    if hwnd == 0 {
        return;
    }
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: HWND(hwnd as *mut _),
        uID: 1,
        uFlags: NIF_ICON,
        hIcon: load_app_icon(RECORDING.load(Ordering::SeqCst)),
        ..Default::default()
    };
    let _ = Shell_NotifyIconW(NIM_MODIFY, &mut data);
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
    WORKER_BUSY.store(true, Ordering::SeqCst);
    let mut engines: HashMap<String, asr::Engine> = HashMap::new();
    let mut lid: Option<tinyasr::lid::Model> = None;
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

    WORKER_BUSY.store(false, Ordering::SeqCst);
    while let Ok(cmd) = cmd_rx.recv() {
        match cmd {
            Cmd::TranscribeFile { path, lang, opts, vocabulary } => {
                WORKER_BUSY.store(true, Ordering::SeqCst);
                let result = transcribe_file(&mut engines, &path, &lang, opts, &vocabulary);
                WORKER_BUSY.store(false, Ordering::SeqCst);
                match result {
                    Ok((txt_path, words)) => {
                        let _ = ui_tx.send(UiEvent::FileDone { txt_path, words });
                    }
                    Err(err) => {
                        let _ = ui_tx.send(UiEvent::Error(err));
                    }
                }
                notify_ui();
            }
            Cmd::Start { session_id, lang, gain, whisper, mic_device, app, opts, segment_seconds, vocabulary } => {
                let mic = match audio::start(gain, whisper, &mic_device) {
                    Ok(m) => m,
                    Err(err) => {
                        let _ = ui_tx.send(UiEvent::Error(err));
                        notify_ui();
                        continue;
                    }
                };
                // Auto language: buffer ~2.5 s, let tinylid choose si/en,
                // then create the session and replay the buffer into it so
                // no early words are lost.
                let mut lang = lang;
                let mut session: Option<asr::Session> = None;
                // Load every engine this dictation might need BEFORE any
                // session borrows one (auto needs both si and en ready).
                let needed: Vec<&str> = if lang == "auto" {
                    vec!["si", "en"]
                } else if lang == "en" {
                    vec!["en"]
                } else {
                    vec!["si"]
                };
                let mut load_failed = false;
                for need in needed {
                    if !engines.contains_key(need) {
                        match asr::Engine::load(need) {
                            Ok(e) => {
                                engines.insert(need.to_string(), e);
                            }
                            Err(err) => {
                                let _ = ui_tx.send(UiEvent::Error(err));
                                notify_ui();
                                load_failed = true;
                            }
                        }
                    }
                }
                if load_failed {
                    continue;
                }
                if lang != "auto" {
                    match engines.get(&lang).unwrap().session(opts, &vocabulary) {
                        Ok(s) => session = Some(s),
                        Err(err) => {
                            let _ = ui_tx.send(UiEvent::Error(err));
                            notify_ui();
                            continue;
                        }
                    }
                }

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
                    while let Ok(chunk) = mic.rx.try_recv() {
                        audio_buf.extend_from_slice(&chunk);
                    }
                    while let Ok(level) = mic.level_rx.try_recv() {
                        peak = peak.max(level);
                    }
                    if !stopping {
                        if let Ok(err) = mic.error_rx.try_recv() {
                            let _ = ui_tx.send(UiEvent::Error(err));
                            notify_ui();
                            stopping = true;
                        }
                    }
                    if last_level_sent.elapsed() >= Duration::from_millis(50) {
                        let _ = ui_tx.send(UiEvent::Level(peak));
                        peak = 0.0;
                        last_level_sent = Instant::now();
                        notify_ui();
                    }

                    // Resolve auto language once we have enough audio (or
                    // the user already released the shortcut).
                    if session.is_none() && (audio_buf.len() >= 40_000 || stopping) {
                        if lid.is_none() {
                            lid = asr::load_lid().ok();
                        }
                        let (detected, prob) = match &lid {
                            Some(model) => asr::detect_language(model, &audio_buf)
                                .unwrap_or_else(|| ("si".to_string(), 0.0)),
                            None => ("si".to_string(), 0.0),
                        };
                        lang = detected.clone();
                        let _ = ui_tx.send(UiEvent::Detected { lang: detected, prob });
                        notify_ui();
                        if let Some(eng) = engines.get(&lang) {
                            match eng.session(opts, &vocabulary) {
                                Ok(s) => session = Some(s),
                                Err(err) => {
                                    let _ = ui_tx.send(UiEvent::Error(err));
                                    stopping = true;
                                }
                            }
                        }
                    }

                    let mut processed = false;
                    while session.is_some()
                        && (audio_buf.len() >= 2_560 || (stopping && !audio_buf.is_empty()))
                    {
                        let n = audio_buf.len().min(2_560);
                        let block: Vec<f32> = audio_buf.drain(..n).collect();
                        seg_samples += n as u64;
                        let (committed, partial) = session.as_mut().unwrap().push(&block);
                        let (committed, partial) = (committed.to_string(), partial.to_string());
                        acc.set_live(&committed, &partial);
                        processed = true;

                        let seg_s = seg_samples as f64 / 16_000.0;
                        if !stopping
                            && asr::should_rotate(seg_s, partial.trim().is_empty(), segment_seconds)
                        {
                            let final_text = session.take().unwrap().finish();
                            acc.rotate(final_text);
                            match engines.get(&lang).unwrap().session(opts, &vocabulary) {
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
                                    _ => {}
                                }
                            }
                        }
                    }

                    if processed {
                        let display = acc.display();
                        if display != last_display
                            && last_partial_sent.elapsed() >= Duration::from_millis(90)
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
                        std::thread::sleep(Duration::from_millis(120));
                        while let Ok(chunk) = mic.rx.try_recv() {
                            audio_buf.extend_from_slice(&chunk);
                        }
                        // Very short auto dictation: resolve language now.
                        if session.is_none() && !audio_buf.is_empty() {
                            if lid.is_none() {
                                lid = asr::load_lid().ok();
                            }
                            lang = match &lid {
                                Some(model) => asr::detect_language(model, &audio_buf)
                                    .map(|(l, _)| l)
                                    .unwrap_or_else(|| "si".to_string()),
                                None => "si".to_string(),
                            };
                            if let Some(eng) = engines.get(&lang) {
                                session = eng.session(opts, &vocabulary).ok();
                            }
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
                        Ok(_) => {}
                        Err(std::sync::mpsc::TryRecvError::Empty) => {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                    }
                }

                drop(mic);
                if cancelled {
                    config::clear_draft();
                    let _ = ui_tx.send(UiEvent::Final { session_id, raw: String::new(), lang, app });
                } else {
                    let final_text = session.take().map(|s| s.finish()).unwrap_or_default();
                    let raw = acc.finish(&final_text);
                    if !raw.trim().is_empty() {
                        config::save_draft(&config::Draft {
                            at_unix: config::now_unix(),
                            lang: lang.clone(),
                            app: app.clone(),
                            text: raw.clone(),
                        });
                    }
                    let _ = ui_tx.send(UiEvent::Final { session_id, raw, lang, app });
                }
                notify_ui();
            }
            Cmd::Stop | Cmd::Cancel => {}
        }
    }
}

/// File / meeting transcription: wav directly, anything else via ffmpeg
/// (if present) to 16 kHz wav. Writes `<name>.txt` + `<name>.srt` beside
/// the source and records the transcript in History.
fn transcribe_file(
    engines: &mut HashMap<String, asr::Engine>,
    path: &str,
    lang: &str,
    opts: asr::SessionOpts,
    vocabulary: &[String],
) -> Result<(String, usize), String> {
    let src = std::path::Path::new(path);
    let is_wav = src
        .extension()
        .map(|e| e.eq_ignore_ascii_case("wav"))
        .unwrap_or(false);
    let wav_path;
    let samples = if is_wav {
        audio::read_wav_16k(src)?
    } else {
        wav_path = std::env::temp_dir().join("tinydictation-file-16k.wav");
        let status = std::process::Command::new("ffmpeg")
            .args(["-y", "-v", "error", "-i"])
            .arg(src)
            .args(["-ar", "16000", "-ac", "1"])
            .arg(&wav_path)
            .status()
            .map_err(|e| format!("ffmpeg not available for non-wav files: {e}"))?;
        if !status.success() {
            return Err("ffmpeg could not decode that file".into());
        }
        audio::read_wav_16k(&wav_path)?
    };
    let lang = if lang == "auto" { "si" } else { lang };
    if !engines.contains_key(lang) {
        engines.insert(lang.to_string(), asr::Engine::load(lang)?);
    }
    let pieces = engines.get(lang).unwrap().transcribe_timed(&samples, opts, vocabulary);
    let text = pieces
        .iter()
        .map(|p| p.text.trim())
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    if text.trim().is_empty() {
        return Err("no speech found in that file".into());
    }
    let txt_path = src.with_extension("txt");
    let srt_path = src.with_extension("srt");
    std::fs::write(&txt_path, &text).map_err(|e| format!("write txt: {e}"))?;
    std::fs::write(&srt_path, asr::to_srt(&pieces)).map_err(|e| format!("write srt: {e}"))?;
    let words = text.split_whitespace().count();
    config::push_history(config::HistoryEntry {
        at_unix: config::now_unix(),
        lang: lang.to_string(),
        app: format!("file:{}", src.file_name().unwrap_or_default().to_string_lossy()),
        text,
        mode: "file".to_string(),
        recovered: false,
        words,
        ai_applied: false,
        ai_provider: String::new(),
    });
    Ok((txt_path.to_string_lossy().to_string(), words))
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
    if WORKER_BUSY.load(Ordering::SeqCst) {
        pill_message("⏳ Still loading / busy transcribing a file — try again in a moment");
        return;
    }
    let app = insert::foreground_exe();
    let mut guard = STATE.lock().unwrap();
    let Some(state) = guard.as_mut() else { return };
    if state.recording {
        return;
    }
    let lang = if state.cfg.auto_language || state.cfg.language == "auto" {
        "auto".to_string()
    } else {
        state
            .cfg
            .app_language
            .get(&app)
            .cloned()
            .unwrap_or_else(|| state.cfg.language.clone())
    };
    state.lang_badge = match lang.as_str() {
        "si" => "සිංහල".into(),
        "en" => "English".into(),
        _ => "Auto 🌐".into(),
    };
    state.confirm = false;
    state.session_id += 1;
    let session = state.session_id;
    state.recording = true;
    state.locked = locked;
    state.pill_solid.clear();
    state.pill_tail.clear();
    state.pill_status = if state.ready.is_empty() {
        "Loading model… keep holding".into()
    } else {
        "Listening…".into()
    };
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
    debug_log(&format!(
        "record_start session={session} lang={lang} app={app} locked={locked}"
    ));
    if let Some(tx) = &state.cmd_tx {
        let _ = tx.send(Cmd::Start {
            session_id: session,
            lang,
            gain: state.cfg.mic_gain,
            whisper: state.cfg.whisper_mode,
            mic_device: state.cfg.mic_device.clone(),
            app,
            opts: asr::SessionOpts { beam: state.cfg.beam, low_cpu: state.cfg.low_cpu },
            segment_seconds: state.cfg.segment_seconds,
            vocabulary,
        });
    }
    let sound = state.cfg.sound_cues;
    drop(guard);
    if sound {
        sound_cue(880);
    }
    unsafe {
        let main = MAIN_HWND.load(Ordering::SeqCst);
        if main != 0 {
            SetTimer(HWND(main as *mut _), TIMER_ID, 120, None);
        }
    }
    unsafe { update_tray_icon() };
    show_pill(true);
    refresh_dashboard();
}

fn stop_recording(cancel: bool) {
    let mut guard = STATE.lock().unwrap();
    let Some(state) = guard.as_mut() else { return };
    if !state.recording {
        return;
    }
    debug_log(&format!(
        "record_stop session={} cancel={cancel} words={}",
        state.session_id, state.words
    ));
    state.recording = false;
    state.locked = false;
    RECORDING.store(false, Ordering::SeqCst);
    LOCKED.store(false, Ordering::SeqCst);
    state.pill_status = if cancel { "Cancelled".into() } else { "Finishing…".into() };
    if let Some(tx) = &state.cmd_tx {
        let _ = tx.send(if cancel { Cmd::Cancel } else { Cmd::Stop });
    }
    drop(guard);
    unsafe {
        let main = MAIN_HWND.load(Ordering::SeqCst);
        if main != 0 {
            let _ = KillTimer(HWND(main as *mut _), TIMER_ID);
        }
    }
    // Dictation end/cancel: never leave a modifier stranded in the OS.
    insert::release_all_modifiers();
    unsafe { update_tray_icon() };
    repaint_pill();
    refresh_dashboard();
}

fn pill_rows_for(text_chars: usize) -> i32 {
    // ~58 chars/line at pill width/font; grow 2..=6 rows with content.
    let lines = (text_chars as f32 / 58.0).ceil() as i32;
    lines.clamp(2, 6)
}

fn schedule_hide_pill(ms: u64) {
    let gen = PILL_GEN.load(Ordering::SeqCst);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(ms));
        if !RECORDING.load(Ordering::SeqCst) && PILL_GEN.load(Ordering::SeqCst) == gen {
            show_pill(false);
        }
    });
}

fn show_pill(show: bool) {
    if show {
        PILL_GEN.fetch_add(1, Ordering::SeqCst);
    }
    let pill = PILL_HWND.load(Ordering::SeqCst);
    if pill == 0 {
        return;
    }
    unsafe {
        let hwnd = HWND(pill as *mut _);
        if show {
            resize_pill(hwnd, true);
            // Fade in (acrylic pill, smooth show).
            PILL_FADE_TARGET.store(243, Ordering::SeqCst);
            SetTimer(hwnd, TIMER_FADE, 16, None);
        } else {
            // Fade out, then hide (timer handler does the hide at 0).
            PILL_FADE_TARGET.store(0, Ordering::SeqCst);
            SetTimer(hwnd, TIMER_FADE, 16, None);
        }
    }
    repaint_pill();
}

/// DWM backdrop: acrylic blur + rounded corners + dark mode (Win11).
/// Falls back silently on older Windows (translucent layered pill remains).
unsafe fn apply_blur(hwnd: HWND) {
    // DWMWA_USE_IMMERSIVE_DARK_MODE = 20, DWMWA_WINDOW_CORNER_PREFERENCE = 33
    // (2 = round), DWMWA_SYSTEMBACKDROP_TYPE = 38 (3 = transient/acrylic).
    for (attr, value) in [(20u32, 1i32), (33, 2), (38, 3)] {
        let _ = DwmSetWindowAttribute(
            hwnd,
            windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(attr as i32),
            &value as *const i32 as *const core::ffi::c_void,
            4,
        );
    }
    // Accent-policy acrylic (works for the layered pill where DWM backdrop
    // alone doesn't blur): SetWindowCompositionAttribute, undocumented but
    // stable since Win10.
    #[repr(C)]
    struct AccentPolicy {
        accent_state: i32,
        accent_flags: i32,
        gradient_color: u32,
        animation_id: i32,
    }
    #[repr(C)]
    struct CompositionAttribData {
        attribute: i32,
        data: *mut core::ffi::c_void,
        size: usize,
    }
    if let Ok(user32) = windows::Win32::System::LibraryLoader::LoadLibraryW(
        PCWSTR(wide("user32.dll").as_ptr()),
    ) {
        if let Some(proc_) = windows::Win32::System::LibraryLoader::GetProcAddress(
            user32,
            windows::core::PCSTR(b"SetWindowCompositionAttribute\0".as_ptr()),
        ) {
            let set_comp: unsafe extern "system" fn(HWND, *mut CompositionAttribData) -> i32 =
                std::mem::transmute(proc_);
            let mut policy = AccentPolicy {
                accent_state: 4, // ACCENT_ENABLE_ACRYLICBLURBEHIND
                accent_flags: 0,
                gradient_color: 0xB4121A22, // ABGR dark tint
                animation_id: 0,
            };
            let mut data = CompositionAttribData {
                attribute: 19, // WCA_ACCENT_POLICY
                data: &mut policy as *mut _ as *mut core::ffi::c_void,
                size: std::mem::size_of::<AccentPolicy>(),
            };
            let _ = set_comp(hwnd, &mut data);
        }
    }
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

// ---------- shortcut engine (keyboard + mouse hooks) ----------
// Keep hooks FAST: Windows silently drops slow low-level hooks.
// Fail-safes (v0.4, after the stuck-Win incident — see hook_logic.rs):
//  * keyup swallowed ONLY if its first keydown was (paired tracking);
//  * injected events (our own SendInput paste/undo) are ignored;
//  * plain typing keys are never swallowed outside explicit capture;
//  * capture (recorder/Fn test) times out after 10 s, Esc aborts;
//  * Ctrl+Alt+Shift+Esc = panic: unhook + release all modifiers;
//  * watchdog reconciles tracked keys against physical state;
//  * a panicking hook callback disables itself instead of wedging input.

fn normalize_vk(vk: u32) -> u32 {
    hook_logic::normalize_vk(vk)
}

fn chord_satisfied_now(pressed: &[u32]) -> bool {
    let custom = CUSTOM_VKS.lock().unwrap().clone();
    hook_logic::chord_satisfied(
        pressed,
        PRESET.load(Ordering::SeqCst),
        FN_VK.load(Ordering::SeqCst),
        &custom,
    )
}

unsafe fn install_hooks() {
    let instance = GetModuleHandleW(None).unwrap_or_default();
    if HOOK_KB.load(Ordering::SeqCst) == 0 {
        if let Ok(hook) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), instance, 0) {
            HOOK_KB.store(hook.0 as isize, Ordering::SeqCst);
        }
    }
    if HOOK_MOUSE.load(Ordering::SeqCst) == 0 {
        if let Ok(hook) = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), instance, 0) {
            HOOK_MOUSE.store(hook.0 as isize, Ordering::SeqCst);
        }
    }
}

unsafe fn remove_hooks() {
    let kb = HOOK_KB.swap(0, Ordering::SeqCst);
    if kb != 0 {
        let _ = UnhookWindowsHookEx(HHOOK(kb as *mut _));
    }
    let ms = HOOK_MOUSE.swap(0, Ordering::SeqCst);
    if ms != 0 {
        let _ = UnhookWindowsHookEx(HHOOK(ms as *mut _));
    }
}

/// Panic disable: unhook everything, release modifiers, pause. Resume
/// from the tray re-installs the hooks.
fn panic_disable_hook() {
    debug_log("PANIC disable: unhooking keyboard/mouse, releasing modifiers");
    end_capture("panic");
    reset_key_state("panic");
    unsafe { remove_hooks() };
    with_cfg(|cfg| cfg.paused = true);
    pill_message("⛔ Shortcut hook disabled (panic). Resume from the tray menu to re-enable.");
}

fn toggle_pause() {
    let paused = {
        let mut guard = STATE.lock().unwrap();
        match guard.as_mut() {
            Some(state) => {
                state.cfg.paused = !state.cfg.paused;
                config::save(&state.cfg);
                sync_hook_config(&state.cfg);
                state.cfg.paused
            }
            None => false,
        }
    };
    if !paused {
        unsafe { install_hooks() };
    }
    unsafe { update_tray_tooltip() };
    pill_message(if paused { "⏸ Paused" } else { "▶ Resumed" });
    refresh_dashboard();
}

/// 1 s watchdog on the main window: capture timeout + drop tracked keys
/// whose physical keyup we missed (secure desktop, UAC, focus switch),
/// releasing modifiers so nothing can stay stuck.
fn watchdog_tick() {
    if CAPTURE_MODE.load(Ordering::SeqCst) != 0 {
        let expired = CAPTURE_DEADLINE
            .lock()
            .unwrap()
            .map(|d| Instant::now() > d)
            .unwrap_or(false);
        if expired {
            end_capture("capture timeout");
            let target = CAPTURE_HWND.load(Ordering::SeqCst);
            if target != 0 {
                unsafe {
                    let _ = PostMessageW(
                        HWND(target as *mut _),
                        WM_CAPTURE_UPDATE,
                        WPARAM(usize::MAX),
                        LPARAM(0),
                    );
                }
            }
            debug_log("capture timed out after 10s; released modifiers");
        }
    }
    let dropped = {
        let mut pressed = PRESSED.lock().unwrap();
        if pressed.is_empty() {
            Vec::new()
        } else {
            pressed.retain_physically_down(|vk| unsafe {
                GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0
            })
        }
    };
    if !dropped.is_empty() {
        debug_log(&format!(
            "watchdog: dropped stale tracked keys {dropped:02X?}; releasing modifiers"
        ));
        insert::release_all_modifiers();
        let pressed = PRESSED.lock().unwrap().vks();
        if !chord_satisfied_now(&pressed) && CHORD_ACTIVE.swap(false, Ordering::SeqCst) {
            chord_released();
        }
    }
}

fn chord_pressed() {
    *PRESS_AT.lock().unwrap() = Some(Instant::now());
    if RECORDING.load(Ordering::SeqCst) && !LOCKED.load(Ordering::SeqCst)
        && LAST_TAP.lock().unwrap().is_some()
    {
        // Second tap inside the window: lock the SAME session (no mic
        // gap, no fragment insert from tap 1).
        TAP_GEN.fetch_add(1, Ordering::SeqCst);
        *LAST_TAP.lock().unwrap() = None;
        LOCKED.store(true, Ordering::SeqCst);
        if let Some(state) = STATE.lock().unwrap().as_mut() {
            state.locked = true;
            state.pill_status = "🔒 Hands-free — press the shortcut again to finish".into();
        }
        repaint_pill();
    } else if LOCKED.load(Ordering::SeqCst) {
        stop_recording(false); // press while locked = finish
    } else if !RECORDING.load(Ordering::SeqCst) {
        start_recording(false);
    }
}

fn chord_released() {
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
                // Defer the stop for the double-tap window; a second
                // tap locks this same session instead.
                *LAST_TAP.lock().unwrap() = Some(now);
                let gen = TAP_GEN.fetch_add(1, Ordering::SeqCst) + 1;
                if let Some(state) = STATE.lock().unwrap().as_mut() {
                    state.pill_status = "Tap again for hands-free lock…".into();
                }
                repaint_pill();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(500));
                    if TAP_GEN.load(Ordering::SeqCst) == gen
                        && RECORDING.load(Ordering::SeqCst)
                        && !LOCKED.load(Ordering::SeqCst)
                    {
                        *LAST_TAP.lock().unwrap() = None;
                        let main = MAIN_HWND.load(Ordering::SeqCst);
                        if main != 0 {
                            unsafe {
                                let _ = PostMessageW(
                                    HWND(main as *mut _),
                                    WM_STOP_RECORDING,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        }
                    }
                });
            }
        } else {
            stop_recording(false);
        }
    }
}

unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // A panicking hook must never wedge the user's keyboard: disable
    // ourselves and pass the event through.
    match std::panic::catch_unwind(|| keyboard_hook_inner(code, wparam, lparam)) {
        Ok(result) => result,
        Err(_) => {
            PAUSED.store(true, Ordering::SeqCst);
            PRESSED.lock().unwrap().clear();
            CHORD_ACTIVE.store(false, Ordering::SeqCst);
            insert::release_all_modifiers();
            let main = MAIN_HWND.load(Ordering::SeqCst);
            if main != 0 {
                let _ = PostMessageW(HWND(main as *mut _), WM_PANIC_DISABLE, WPARAM(0), LPARAM(0));
            }
            CallNextHookEx(None, code, wparam, lparam)
        }
    }
}

unsafe fn keyboard_hook_inner(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 {
        return CallNextHookEx(None, code, wparam, lparam);
    }
    let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
    let vk = kb.vkCode;
    let scan = kb.scanCode;
    let down = wparam.0 as u32 == WM_KEYDOWN || wparam.0 as u32 == WM_SYSKEYDOWN;
    let up = wparam.0 as u32 == WM_KEYUP || wparam.0 as u32 == WM_SYSKEYUP;
    if !down && !up {
        return CallNextHookEx(None, code, wparam, lparam);
    }
    // Ignore injected events (LLKHF_INJECTED = 0x10): our own paste
    // Ctrl+V / undo backspaces / modifier releases must not feed back
    // into shortcut state.
    if kb.flags.0 & 0x10 != 0 {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    // Panic combo works even while paused: Ctrl+Alt+Shift+Esc.
    if down && vk == 0x1B {
        let pressed = PRESSED.lock().unwrap().vks();
        let has = |v: u32| pressed.iter().any(|p| normalize_vk(*p) == v);
        if has(0x11) && has(0x12) && has(0x10) {
            let main = MAIN_HWND.load(Ordering::SeqCst);
            if main != 0 {
                let _ = PostMessageW(HWND(main as *mut _), WM_PANIC_DISABLE, WPARAM(0), LPARAM(0));
            }
            PRESSED.lock().unwrap().key_down(vk, true);
            return LRESULT(1);
        }
    }

    // Capture modes (record shortcut / test Fn). Recorder swallows so
    // the chord being recorded does not trigger OS actions; it is
    // time-boxed (watchdog) and Esc aborts. Fn test only observes.
    let capture = CAPTURE_MODE.load(Ordering::SeqCst);
    if capture != 0 {
        if down && vk == 0x1B {
            end_capture("capture Esc abort");
            let target = CAPTURE_HWND.load(Ordering::SeqCst);
            if target != 0 {
                let _ = PostMessageW(
                    HWND(target as *mut _),
                    WM_CAPTURE_UPDATE,
                    WPARAM(usize::MAX),
                    LPARAM(0),
                );
            }
            PRESSED.lock().unwrap().key_down(vk, true);
            return LRESULT(1);
        }
        {
            let mut cap = CAPTURED.lock().unwrap();
            if cap.len() < 64 {
                cap.push((vk, scan, down));
            }
        }
        debug_log(&format!(
            "keycapture mode={capture} vk=0x{vk:02X} scan=0x{scan:02X} {} flags=0x{:X}",
            if down { "down" } else { "up" },
            kb.flags.0
        ));
        let target = CAPTURE_HWND.load(Ordering::SeqCst);
        if target != 0 {
            let _ = PostMessageW(HWND(target as *mut _), WM_CAPTURE_UPDATE, WPARAM(0), LPARAM(0));
        }
        if capture == 1 {
            // Paired tracking so a keyup after capture ends still
            // matches its swallowed keydown decision.
            let swallow = if down {
                PRESSED.lock().unwrap().key_down(vk, true)
            } else {
                PRESSED.lock().unwrap().key_up(vk)
            };
            if swallow {
                return LRESULT(1);
            }
            return CallNextHookEx(None, code, wparam, lparam);
        }
        // Fn test: observe only; track pairing, never trigger dictation.
        if down {
            PRESSED.lock().unwrap().key_down(vk, false);
        } else {
            PRESSED.lock().unwrap().key_up(vk);
        }
        return CallNextHookEx(None, code, wparam, lparam);
    }

    if PAUSED.load(Ordering::SeqCst) {
        // Pass everything, but keep pairing state truthful so resuming
        // mid-hold cannot strand anything.
        if down {
            PRESSED.lock().unwrap().key_down(vk, false);
        } else {
            PRESSED.lock().unwrap().key_up(vk);
        }
        return CallNextHookEx(None, code, wparam, lparam);
    }

    if down {
        let pressed_before = PRESSED.lock().unwrap().vks();
        // Configurable helper chords: History / Undo / Pause.
        let helpers: [(Vec<u32>, u32); 3] = [
            (HISTORY_VKS.lock().unwrap().clone(), WM_OPEN_HISTORY),
            (UNDO_VKS.lock().unwrap().clone(), WM_UNDO),
            (PAUSE_VKS.lock().unwrap().clone(), WM_TOGGLE_PAUSE),
        ];
        for (chord, msg) in helpers {
            if hook_logic::helper_triggered(vk, &pressed_before, &chord) {
                if pressed_before.contains(&vk) {
                    return LRESULT(1); // auto-repeat: already fired
                }
                let main = MAIN_HWND.load(Ordering::SeqCst);
                if main != 0 {
                    let _ = PostMessageW(HWND(main as *mut _), msg, WPARAM(0), LPARAM(0));
                }
                PRESSED.lock().unwrap().key_down(vk, true);
                return LRESULT(1);
            }
        }
        // Esc cancels a recording (paired swallow).
        if vk == 0x1B && RECORDING.load(Ordering::SeqCst) {
            PRESSED.lock().unwrap().key_down(vk, true);
            stop_recording(true);
            return LRESULT(1);
        }
        let custom = CUSTOM_VKS.lock().unwrap().clone();
        let want_swallow = hook_logic::should_swallow(
            vk,
            &pressed_before,
            PRESET.load(Ordering::SeqCst),
            FN_VK.load(Ordering::SeqCst),
            &custom,
            CHORD_ACTIVE.load(Ordering::SeqCst),
        );
        let swallow = PRESSED.lock().unwrap().key_down(vk, want_swallow);
        let pressed = PRESSED.lock().unwrap().vks();
        if chord_satisfied_now(&pressed) && !CHORD_ACTIVE.swap(true, Ordering::SeqCst) {
            chord_pressed();
        }
        if swallow {
            return LRESULT(1);
        }
    } else {
        // Keyup swallowed only if its first keydown was (pairing).
        let swallow = PRESSED.lock().unwrap().key_up(vk);
        let pressed = PRESSED.lock().unwrap().vks();
        if !chord_satisfied_now(&pressed) && CHORD_ACTIVE.swap(false, Ordering::SeqCst) {
            chord_released();
        }
        if swallow {
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && MOUSE_TRIGGER.load(Ordering::SeqCst) && !PAUSED.load(Ordering::SeqCst) {
        let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let button = (ms.mouseData >> 16) & 0xffff;
        let want = MOUSE_BUTTON.load(Ordering::SeqCst);
        if button == want {
            match wparam.0 as u32 {
                WM_XBUTTONDOWN => {
                    if !CHORD_ACTIVE.swap(true, Ordering::SeqCst) {
                        chord_pressed();
                    }
                    return LRESULT(1);
                }
                WM_XBUTTONUP => {
                    if CHORD_ACTIVE.swap(false, Ordering::SeqCst) {
                        chord_released();
                    }
                    return LRESULT(1);
                }
                _ => {}
            }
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
            if wparam.0 == TIMER_WATCHDOG {
                watchdog_tick();
            } else if RECORDING.load(Ordering::SeqCst) {
                repaint_pill();
            }
            LRESULT(0)
        }
        WM_TRAY => {
            let event = (lparam.0 as u32) & 0xffff;
            if event == WM_RBUTTONUP {
                show_tray_menu(hwnd);
            } else if event == WM_LBUTTONUP || event == WM_LBUTTONDBLCLK {
                open_dashboard(0);
            }
            LRESULT(0)
        }
        WM_OPEN_HISTORY => {
            open_dashboard(1);
            LRESULT(0)
        }
        WM_OPEN_DASHBOARD => {
            open_dashboard(wparam.0 as u8);
            LRESULT(0)
        }
        WM_TOGGLE_PAUSE => {
            toggle_pause();
            LRESULT(0)
        }
        WM_PANIC_DISABLE => {
            panic_disable_hook();
            LRESULT(0)
        }
        WM_UNDO => {
            undo_last();
            LRESULT(0)
        }
        WM_STOP_RECORDING => {
            stop_recording(false);
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            repaint_pill();
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            // Resume from sleep: mic stream may be dead; finalize what
            // we have instead of listening forever.
            if wparam.0 == 0x12 && RECORDING.load(Ordering::SeqCst) {
                stop_recording(false);
                pill_message("💤 Resumed from sleep — dictation finalized");
            }
            LRESULT(1)
        }
        WM_COMMAND => {
            handle_menu(hwnd, wparam.0 & 0xffff);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => {
            if msg != 0 && msg == TASKBAR_CREATED.load(Ordering::SeqCst) {
                // Explorer restarted: tray icon is gone, re-add it.
                unsafe { add_tray_icon(hwnd) };
                LRESULT(0)
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
    }
}

fn make_font(face: &str, points: i32, weight: i32) -> windows::Win32::Graphics::Gdi::HFONT {
    // Cached: dashboard rebuilds created ~30 fonts each and leaked
    // them toward the 10k GDI-object limit.
    static FONT_CACHE: Mutex<Option<HashMap<(String, i32, i32), isize>>> = Mutex::new(None);
    let key = (face.to_string(), points, weight);
    if let Some(cached) = FONT_CACHE.lock().unwrap().as_ref().and_then(|m| m.get(&key)) {
        return windows::Win32::Graphics::Gdi::HFONT(*cached as *mut _);
    }
    let font = unsafe {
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
    };
    FONT_CACHE
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(key, font.0 as isize);
    font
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
    // Truncate BEFORE splitting: long dictations must not make every
    // repaint O(full text).
    let solid_owned;
    let solid = if solid.chars().count() > 1600 {
        solid_owned = solid.chars().skip(solid.chars().count() - 1600).collect::<String>();
        &solid_owned
    } else {
        solid
    };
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
    if msg == WM_TIMER && wparam.0 == TIMER_FADE {
        let target = PILL_FADE_TARGET.load(Ordering::SeqCst) as i32;
        let cur = PILL_ALPHA.load(Ordering::SeqCst) as i32;
        let next = if cur < target {
            (cur + 36).min(target)
        } else {
            (cur - 36).max(target)
        };
        PILL_ALPHA.store(next as u32, Ordering::SeqCst);
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), next as u8, LWA_ALPHA);
        if next == target {
            let _ = KillTimer(hwnd, TIMER_FADE);
            if target == 0 && !RECORDING.load(Ordering::SeqCst) {
                let _ = ShowWindow(hwnd, SW_HIDE);
                // Reset for next show.
                PILL_ALPHA.store(0, Ordering::SeqCst);
            }
        }
        return LRESULT(0);
    }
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

        let (solid, tail, status, badge, locked, levels, words, elapsed, mode_label, confirm) = {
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
                    s.confirm,
                ),
                None => (String::new(), String::new(), String::new(), String::new(), false, Vec::new(), 0, 0, String::new(), false),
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
        let mut text_top = scaled(40);
        if confirm && !status.is_empty() {
            SetTextColor(hdc, COLORREF(0x0068c86a));
            let mut st: Vec<u16> = status.encode_utf16().collect();
            let mut r = RECT { left: pad, top: text_top, right: w - pad, bottom: text_top + scaled(22) };
            DrawTextW(hdc, &mut st, &mut r, DT_LEFT | DT_SINGLELINE | DT_VCENTER);
            text_top += scaled(24);
        }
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
                refresh_dashboard();
                debug_log("tray tooltip updated");
            }
            UiEvent::Error(err) => {
                if let Some(state) = STATE.lock().unwrap().as_mut() {
                    state.pill_status = format!("⚠ {err}");
                    state.recording = false;
                }
                RECORDING.store(false, Ordering::SeqCst);
                show_pill(true);
                schedule_hide_pill(3500);
            }
            UiEvent::Detected { lang, prob } => {
                debug_log(&format!("tinylid detected {lang} p={prob:.2}"));
                if let Some(state) = STATE.lock().unwrap().as_mut() {
                    state.lang_badge = if lang == "si" {
                        "සිංහල (auto)".into()
                    } else {
                        "English (auto)".into()
                    };
                }
                dirty = true;
            }
            UiEvent::FileDone { txt_path, words } => {
                if let Some(state) = STATE.lock().unwrap().as_mut() {
                    state.pill_status = format!(
                        "✓ Transcribed {words} words → {txt_path} (+ .srt) · saved in History"
                    );
                    state.pill_solid.clear();
                    state.pill_tail.clear();
                    state.lang_badge = "File".into();
                    state.confirm = true;
                }
                show_pill(true);
                open_path(std::path::Path::new(&txt_path));
                schedule_hide_pill(5000);
            }
            UiEvent::MicTest { peak, ok, msg } => {
                let onboard = ONBOARD_HWND.load(Ordering::SeqCst);
                if onboard != 0 {
                    unsafe {
                        let status = GetDlgItem(HWND(onboard as *mut _), ID_O_STATUS as i32);
                        if let Ok(status) = status {
                            let text = if ok {
                                format!("✓ Mic works (peak {:.0}%). {msg}", peak * 100.0)
                            } else {
                                format!("⚠ {msg}")
                            };
                            let _ = SetWindowTextW(status, PCWSTR(wide(&text).as_ptr()));
                        }
                    }
                }
            }
            UiEvent::Final { session_id, raw, lang, app } => finish_dictation(session_id, raw, lang, app),
            UiEvent::AiFinal { session, text, lang, app, send, ai_applied, ai_provider, note, latency_ms } => {
                debug_log(&format!(
                    "ai_polish session={session} provider={ai_provider} applied={ai_applied} latency_ms={latency_ms} words={}",
                    text.split_whitespace().count()
                ));
                insert_final(session, text, lang, app, send, "ai_meaning".into(), ai_applied, ai_provider, note);
            }
            UiEvent::AiStatus { msg, rebuild } => {
                *AI_LAST_STATUS.lock().unwrap() = msg.clone();
                let dash = DASH_HWND.load(Ordering::SeqCst);
                if dash != 0 {
                    let hwnd = unsafe { HWND(dash as *mut _) };
                    if rebuild && DASH_PAGE.load(Ordering::SeqCst) == 6 {
                        rebuild_dashboard(hwnd);
                    }
                    dash_status(hwnd, &msg);
                }
            }
        }
    }
    if dirty {
        repaint_pill();
    }
}

fn finish_dictation(session: u64, raw: String, lang: String, app: String) {
    // Insert idempotency: a session finishes/inserts at most once,
    // however many times its Final is delivered.
    {
        let mut guard = STATE.lock().unwrap();
        let Some(state) = guard.as_mut() else { return };
        if !state.insert_gate.claim(session) {
            debug_log(&format!(
                "duplicate_final_dropped session={session} words={}",
                raw.split_whitespace().count()
            ));
            return;
        }
    }
    debug_log(&format!(
        "final session={session} lang={lang} app={app} raw_words={}",
        raw.split_whitespace().count()
    ));
    let (text, send, mode_name, ai_job) = {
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
            format_numbers: state.cfg.format_numbers,
        };
        let (mut cleaned, send_cmd) = cleanup::apply_with_action(&raw, &ctx);
        if state.cfg.output_mode == "singlish" {
            cleaned = cleanup::to_singlish(&cleaned);
        }
        let send = send_cmd
            && state.cfg.send_on_command
            && state.cfg.send_apps.iter().any(|a| a.eq_ignore_ascii_case(&app));
        let ai_job = if state.cfg.cleanup_mode == "ai_meaning"
            && profile != cleanup::Profile::Exact
            && !cleaned.trim().is_empty()
        {
            let settings = ai::AiSettings {
                provider: state.cfg.ai_provider.clone(),
                base_url: state.cfg.ai_base_url.clone(),
                model: state.cfg.ai_model.clone(),
                api_key: config::ai_api_key(&state.cfg).unwrap_or_default(),
                timeout_secs: state.cfg.ai_timeout_secs,
            };
            let system = ai::build_system_prompt(
                &state.cfg.dictionary,
                &state.cfg.vocabulary,
                &state.cfg.output_mode,
            );
            Some((settings, system))
        } else {
            None
        };
        (cleaned, send, state.cfg.cleanup_mode.clone(), ai_job)
    };

    if text.trim().is_empty() {
        debug_log(&format!("insert_skipped session={session} reason=empty"));
        config::clear_draft();
        // Silent hide reads as "it ate my words". Say what happened.
        pill_message("🎙 Didn't catch that — hold the shortcut and speak a little longer");
        return;
    }
    if let Some((settings, system)) = ai_job {
        let provider = settings.provider.clone();
        if let Some(state) = STATE.lock().unwrap().as_mut() {
            state.pill_solid = text.clone();
            state.pill_tail.clear();
            state.pill_status = format!("✨ Polishing… ({})", ai::preset(&provider).label);
            state.confirm = true;
        }
        show_pill(true);
        repaint_pill();
        let ui_tx = STATE.lock().unwrap().as_ref().and_then(|st| st.ui_tx.clone());
        std::thread::spawn(move || {
            let started = Instant::now();
            let (final_text, applied, note) = ai::polish_with_fallback(&settings, &system, &text);
            if let Some(tx) = ui_tx {
                let _ = tx.send(UiEvent::AiFinal {
                    session, text: final_text, lang, app, send,
                    ai_applied: applied, ai_provider: provider, note,
                    latency_ms: started.elapsed().as_millis(),
                });
                notify_ui();
            }
        });
        return;
    }
    insert_final(session, text, lang, app, send, mode_name, false, String::new(), None);
}

/// History + insert for a finished dictation (rule or AI-polished).
/// Called exactly once per session (insert gate in finish_dictation).
#[allow(clippy::too_many_arguments)]
fn insert_final(
    session: u64, text: String, lang: String, app: String, send: bool,
    mode_name: String, ai_applied: bool, ai_provider: String, ai_note: Option<String>,
) {
    let method = STATE.lock().unwrap().as_ref()
        .map(|s| s.cfg.insert_method.clone()).unwrap_or_else(|| "paste".into());
    let words = text.split_whitespace().count();
    // History FIRST, insert second: even if insert fails, the dictation
    // exists in history and on the clipboard — it can never just vanish.
    config::push_history(config::HistoryEntry {
        at_unix: config::now_unix(),
        lang: lang.clone(),
        app: app.clone(),
        text: text.clone(),
        mode: mode_name,
        recovered: false,
        words,
        ai_applied,
        ai_provider: ai_provider.clone(),
    });
    config::clear_draft();
    {
        let mut guard = STATE.lock().unwrap();
        if let Some(state) = guard.as_mut() {
            if !app.is_empty() && lang != "auto" {
                state.cfg.app_language.insert(app.clone(), lang.clone());
                config::save(&state.cfg);
            }
            state.pill_solid = text.clone();
            state.pill_tail.clear();
            state.pill_status = if ai_applied {
                format!("✨ AI polished · {words} words · in History (Ctrl+Alt+H)")
            } else if let Some(note) = &ai_note {
                format!("✓ Inserted · {words} words · AI polish skipped: {note}")
            } else {
                format!("✓ Inserted · {words} words · in History (Ctrl+Alt+H)")
            };
            state.confirm = true;
            state.last_final = text.clone();
            state.words = words;
            state.last_insert = Some((text.clone(), app.clone(), Instant::now()));
        }
    }
    repaint_pill();
    let fg = insert::foreground_exe();
    if !app.is_empty() && !fg.is_empty() && !fg.eq_ignore_ascii_case(&app) {
        // Focus moved while finishing: don't paste into the wrong app.
        let copied = insert::copy_to_clipboard(&text);
        if let Some(state) = STATE.lock().unwrap().as_mut() {
            state.pill_status = if copied {
                format!("⚠ Focus moved to {fg} — text copied to clipboard (Ctrl+V) and saved in History")
            } else {
                "⚠ Focus moved — text saved in History".into()
            };
            state.pill_solid.clear();
        }
        show_pill(true);
        schedule_hide_pill(5000);
        refresh_history_window();
        return;
    }
    match insert::insert_text(&text, &method) {
        Ok(how) => {
            debug_log(&format!(
                "insert session={session} how={how} app={app} words={words}"
            ));
            if send {
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_millis(350));
                    insert::press_enter();
                });
            }
            let sound = STATE.lock().unwrap().as_ref().map(|s| s.cfg.sound_cues).unwrap_or(false);
            if sound {
                sound_cue(660);
            }
            schedule_hide_pill(if ai_note.is_some() { 4500 } else { 1800 });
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
            schedule_hide_pill(5000);
        }
    }
    refresh_history_window();
    refresh_dashboard();
}

/// Undo the last dictation: backspace exactly what was inserted, but only
/// if we're still in the same app and it was recent. Otherwise offer the
/// text on the clipboard instead of deleting the wrong thing.
fn undo_last() {
    let last = {
        let guard = STATE.lock().unwrap();
        guard.as_ref().and_then(|s| s.last_insert.clone())
    };
    let Some((text, app, at)) = last else {
        pill_message("Nothing to undo yet");
        return;
    };
    let fg = insert::foreground_exe();
    if at.elapsed() < Duration::from_secs(300) && fg.eq_ignore_ascii_case(&app) {
        insert::send_backspaces(text.chars().count());
        if let Some(state) = STATE.lock().unwrap().as_mut() {
            state.last_insert = None;
        }
        pill_message("↩ Undid last dictation");
    } else {
        let _ = insert::copy_to_clipboard(&text);
        pill_message("Undo skipped (different app) — last dictation copied to clipboard");
    }
}

fn sound_cue(freq: u32) {
    // kernel32 Beep, declared directly (not in the windows crate surface we use).
    extern "system" {
        fn Beep(freq: u32, duration: u32) -> i32;
    }
    std::thread::spawn(move || unsafe {
        Beep(freq, 60);
    });
}

fn pill_message(msg: &str) {
    if let Some(state) = STATE.lock().unwrap().as_mut() {
        state.pill_status = msg.to_string();
        state.pill_solid.clear();
        state.pill_tail.clear();
        state.lang_badge = "TinyDictation".into();
        state.confirm = true;
    }
    show_pill(true);
    schedule_hide_pill(2600);
}

unsafe fn show_tray_menu(hwnd: HWND) {
    let Ok(menu) = CreatePopupMenu() else { return };
    let (lang, mode, output, paused, stats, chord) = {
        let guard = STATE.lock().unwrap();
        match guard.as_ref() {
            Some(s) => (
                s.cfg.language.clone(),
                s.cfg.cleanup_mode.clone(),
                s.cfg.output_mode.clone(),
                s.cfg.paused,
                config::stats_line(),
                chord_label(&s.cfg),
            ),
            None => ("si".into(), "meaning".into(), "native".into(), false, String::new(), String::new()),
        }
    };
    let check = |active: bool, label: &str| {
        if active { format!("✓ {label}") } else { label.to_string() }
    };
    let item = |id: usize, label: String| {
        let _ = AppendMenuW(menu, MF_STRING, id, PCWSTR(wide(&label).as_ptr()));
    };
    let _ = AppendMenuW(menu, MF_STRING | MF_DEFAULT, ID_OPEN_DASH, PCWSTR(wide("Open TinyDictation").as_ptr()));
    item(ID_HISTORY, "History…".into());
    item(ID_SHORTCUTS, "Shortcuts…".into());
    item(ID_SETTINGS, format!("Settings…  (shortcut: {chord})"));
    item(ID_TRANSCRIBE_FILE, "Transcribe file… (txt + srt)".into());
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    item(ID_LANG_SI, check(lang == "si", "සිංහල (Sinhala)"));
    item(ID_LANG_EN, check(lang == "en", "English"));
    item(ID_LANG_AUTO, check(lang == "auto", "Auto language 🌐 (tinylid)"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    item(ID_OUTPUT_NATIVE, check(output == "native", "Output: සිංහල script"));
    item(ID_OUTPUT_SINGLISH, check(output == "singlish", "Output: Singlish (Latin)"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    item(ID_MODE_AI, check(mode == "ai_meaning", "AI Meaning ✨ (opt-in LLM polish)"));
    item(ID_MODE_MEANING, check(mode == "meaning", "Meaning ✦ (recreate what I meant)"));
    item(ID_MODE_CLEAN, check(mode == "clean", "Clean"));
    item(ID_MODE_RAW, check(mode == "raw", "Raw (verbatim)"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    item(ID_ADD_CORRECTION, "Add correction… (teach a word)".into());
    item(ID_UNDO, "Undo last dictation  (Ctrl+Alt+Z)".into());
    item(ID_PAUSE, if paused { "▶ Resume dictation".into() } else { "⏸ Pause dictation".into() });
    item(ID_CONFIG, "Settings / dictionary / snippets (JSON)".into());
    let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, ID_STATS, PCWSTR(wide(&stats).as_ptr()));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    item(ID_QUIT, "Quit".into());

    let mut pt = windows::Win32::Foundation::POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, None);
    let _ = DestroyMenu(menu);
}

fn with_cfg<F: FnOnce(&mut config::Config)>(f: F) {
    if let Some(state) = STATE.lock().unwrap().as_mut() {
        f(&mut state.cfg);
        config::save(&state.cfg);
        sync_hook_config(&state.cfg);
    }
    unsafe { update_tray_tooltip() };
}

fn handle_menu(hwnd: HWND, id: usize) {
    match id {
        ID_LANG_SI | ID_LANG_EN | ID_LANG_AUTO => {
            let lang = match id {
                ID_LANG_SI => "si",
                ID_LANG_EN => "en",
                _ => "auto",
            };
            with_cfg(|cfg| {
                cfg.language = lang.to_string();
                cfg.auto_language = lang == "auto";
            });
        }
        ID_OUTPUT_NATIVE | ID_OUTPUT_SINGLISH => {
            let out = if id == ID_OUTPUT_NATIVE { "native" } else { "singlish" };
            with_cfg(|cfg| cfg.output_mode = out.to_string());
        }
        ID_MODE_RAW | ID_MODE_CLEAN | ID_MODE_MEANING | ID_MODE_AI => {
            let mode = match id {
                ID_MODE_RAW => "raw",
                ID_MODE_CLEAN => "clean",
                ID_MODE_AI => "ai_meaning",
                _ => "meaning",
            };
            with_cfg(|cfg| cfg.cleanup_mode = mode.to_string());
            repaint_pill();
        }
        ID_ADD_CORRECTION => open_correction_dialog(),
        ID_OPEN_DASH => open_dashboard(0),
        ID_HISTORY => open_dashboard(1),
        ID_SHORTCUTS => open_dashboard(4),
        ID_SETTINGS => open_dashboard(5),
        ID_TRANSCRIBE_FILE => pick_and_transcribe_file(),
        ID_UNDO => undo_last(),
        ID_PAUSE => toggle_pause(),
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
            reset_key_state("quit");
            PostQuitMessage(0);
        },
        _ => {}
    }
}

fn pick_and_transcribe_file() {
    unsafe {
        let mut file_buf = [0u16; 1024];
        let filter = wide("Audio/video\0*.wav;*.mp3;*.mp4;*.m4a;*.flac;*.ogg;*.webm\0All files\0*.*\0");
        let mut ofn = OPENFILENAMEW {
            lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
            lpstrFilter: PCWSTR(filter.as_ptr()),
            lpstrFile: windows::core::PWSTR(file_buf.as_mut_ptr()),
            nMaxFile: file_buf.len() as u32,
            lpstrTitle: PCWSTR(wide("Transcribe file (offline)").as_ptr()),
            Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST,
            ..Default::default()
        };
        if !GetOpenFileNameW(&mut ofn).as_bool() {
            return;
        }
        let path = String::from_utf16_lossy(
            &file_buf[..file_buf.iter().position(|c| *c == 0).unwrap_or(0)],
        );
        let (lang, opts, vocabulary) = {
            let guard = STATE.lock().unwrap();
            match guard.as_ref() {
                Some(s) => (
                    s.cfg.language.clone(),
                    asr::SessionOpts { beam: s.cfg.beam, low_cpu: s.cfg.low_cpu },
                    s.cfg.vocabulary.clone(),
                ),
                None => return,
            }
        };
        if let Some(state) = STATE.lock().unwrap().as_mut() {
            state.pill_status = format!("Transcribing {path} …");
            state.pill_solid.clear();
            state.pill_tail.clear();
            state.lang_badge = "File".into();
            state.confirm = true;
            if let Some(tx) = &state.cmd_tx {
                let _ = tx.send(Cmd::TranscribeFile { path, lang, opts, vocabulary });
            }
        }
        show_pill(true);
    }
}

/// Start-on-login via HKCU Run key (per-user, no admin).
fn apply_start_on_login(enabled: bool) {
    unsafe {
        let subkey = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
        let mut key = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_SET_VALUE,
            &mut key,
        )
        .is_err()
        {
            return;
        }
        let name = wide("TinyDictation");
        if enabled {
            if let Ok(exe) = std::env::current_exe() {
                let value = wide(&format!("\"{}\"", exe.to_string_lossy()));
                let bytes = std::slice::from_raw_parts(
                    value.as_ptr() as *const u8,
                    value.len() * 2,
                );
                let _ = RegSetValueExW(key, PCWSTR(name.as_ptr()), 0, REG_SZ, Some(bytes));
            }
        } else {
            let _ = RegDeleteValueW(key, PCWSTR(name.as_ptr()));
        }
        let _ = RegCloseKey(key);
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
            WINDOW_EX_STYLE(0),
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
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
            let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut _);
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COL_TEXT);
            LRESULT(GetStockObject(NULL_BRUSH).0 as isize)
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut _);
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COL_TEXT);
            static LEGACY_BRUSH: AtomicIsize = AtomicIsize::new(0);
            let mut brush = LEGACY_BRUSH.load(Ordering::SeqCst);
            if brush == 0 {
                brush = CreateSolidBrush(COLORREF(0x00241b14)).0 as isize;
                LEGACY_BRUSH.store(brush, Ordering::SeqCst);
            }
            LRESULT(brush)
        }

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

// ---------- shared window helpers ----------

fn make_child(
    parent: HWND,
    class: &str,
    text: &str,
    style: WINDOW_STYLE,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: usize,
) -> HWND {
    make_child_ex(parent, class, text, style, x, y, w, h, id, "Nirmala UI", 10, 400)
}

#[allow(clippy::too_many_arguments)]
fn make_child_ex(
    parent: HWND,
    class: &str,
    text: &str,
    style: WINDOW_STYLE,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: usize,
    face: &str,
    points: i32,
    weight: i32,
) -> HWND {
    unsafe {
        let instance = GetModuleHandleW(None).unwrap();
        let tab = if matches!(class, "BUTTON" | "EDIT" | "LISTBOX" | "COMBOBOX") {
            WS_TABSTOP
        } else {
            WINDOW_STYLE(0)
        };
        let child = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(wide(class).as_ptr()),
            PCWSTR(wide(text).as_ptr()),
            WS_CHILD | WS_VISIBLE | tab | style,
            scaled(x),
            scaled(y),
            scaled(w),
            scaled(h),
            parent,
            HMENU(id as *mut _),
            instance,
            None,
        )
        .unwrap_or_default();
        let font = make_font(face, points, weight);
        SendMessageW(child, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
        child
    }
}

fn centered_window(class: &str, title: &str, w: i32, h: i32) -> Option<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None).unwrap();
        let mut area = RECT::default();
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut area as *mut _ as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        let (w, h) = (
            scaled(w).min(area.right - area.left),
            scaled(h).min(area.bottom - area.top),
        );
        let x = area.left + (area.right - area.left - w) / 2;
        let y = area.top + (area.bottom - area.top - h) / 2;
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(wide(class).as_ptr()),
            PCWSTR(wide(title).as_ptr()),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            x,
            y,
            w,
            h,
            None,
            None,
            instance,
            None,
        )
        .ok()?;
        apply_blur(hwnd);
        Some(hwnd)
    }
}

fn set_text(hwnd: HWND, text: &str) {
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(wide(text).as_ptr()));
    }
}

fn get_text(hwnd: HWND, cap: usize) -> String {
    unsafe {
        let mut buf = vec![0u16; cap];
        let n = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }
}

/// Unix seconds -> "2027-01-01 14:05" in local time (approx: standard bias).
fn fmt_time(unix: u64) -> String {
    let mut bias_min: i64 = 330; // Asia/Colombo fallback
    unsafe {
        #[repr(C)]
        struct TzInfo {
            bias: i32,
            standard_name: [u16; 32],
            standard_date: [u16; 8],
            standard_bias: i32,
            daylight_name: [u16; 32],
            daylight_date: [u16; 8],
            daylight_bias: i32,
        }
        let mut tz = TzInfo {
            bias: 0,
            standard_name: [0; 32],
            standard_date: [0; 8],
            standard_bias: 0,
            daylight_name: [0; 32],
            daylight_date: [0; 8],
            daylight_bias: 0,
        };
        let get_tz: Option<unsafe extern "system" fn(*mut TzInfo) -> u32> = {
            let kernel = windows::Win32::System::LibraryLoader::LoadLibraryW(
                PCWSTR(wide("kernel32.dll").as_ptr()),
            )
            .ok();
            kernel.and_then(|k| {
                windows::Win32::System::LibraryLoader::GetProcAddress(
                    k,
                    windows::core::PCSTR(b"GetTimeZoneInformation\0".as_ptr()),
                )
                .map(|p| std::mem::transmute(p))
            })
        };
        if let Some(f) = get_tz {
            f(&mut tz);
            bias_min = -(tz.bias as i64 + tz.standard_bias as i64);
        }
    }
    let local = unix as i64 + bias_min * 60;
    let days = local.div_euclid(86_400);
    let secs = local.rem_euclid(86_400);
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        secs / 3600,
        (secs % 3600) / 60
    )
}

// ---------- History window ----------

fn open_history() {
    unsafe {
        PREV_FOREGROUND.store(GetForegroundWindow().0 as isize, Ordering::SeqCst);
        let existing = HISTORY_HWND.load(Ordering::SeqCst);
        if existing != 0 {
            let hwnd = HWND(existing as *mut _);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            refresh_history_window();
            return;
        }
        let Some(hwnd) = centered_window("TinyDictationHistory", "TinyDictation — History", 760, 560)
        else {
            return;
        };
        HISTORY_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
        make_child(hwnd, "STATIC", "Search:", WINDOW_STYLE(0), 16, 14, 60, 22, 0);
        make_child(
            hwnd,
            "EDIT",
            "",
            WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            76,
            12,
            660,
            26,
            ID_H_SEARCH,
        );
        make_child(
            hwnd,
            "LISTBOX",
            "",
            WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32),
            16,
            48,
            724,
            210,
            ID_H_LIST,
        );
        make_child(
            hwnd,
            "EDIT",
            "",
            WS_BORDER
                | WS_VSCROLL
                | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32),
            16,
            268,
            724,
            180,
            ID_H_DETAIL,
        );
        let buttons = [
            (ID_H_COPY, "Copy"),
            (ID_H_REINSERT, "Re-insert"),
            (ID_H_SAVE_EDIT, "Save edit (learn)"),
            (ID_H_DELETE, "Delete"),
            (ID_H_EXPORT, "Export .txt"),
            (ID_H_CLOSE, "Close"),
        ];
        for (i, (id, label)) in buttons.iter().enumerate() {
            make_child(
                hwnd,
                "BUTTON",
                label,
                WINDOW_STYLE(0),
                16 + i as i32 * 122,
                460,
                114,
                34,
                *id,
            );
        }
        make_child(
            hwnd,
            "STATIC",
            "Tip: edit the text above and Save edit — TinyDictation learns the correction. Audio is never stored.",
            WINDOW_STYLE(0),
            16,
            504,
            724,
            22,
            0,
        );
        refresh_history_window();
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

fn history_selected_index(hwnd: HWND) -> Option<usize> {
    unsafe {
        let list = GetDlgItem(hwnd, ID_H_LIST as i32).ok()?;
        let sel = SendMessageW(list, LB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
        if sel < 0 {
            return None;
        }
        HISTORY_FILTERED.lock().unwrap().get(sel as usize).copied()
    }
}

fn refresh_history_window() {
    let existing = HISTORY_HWND.load(Ordering::SeqCst);
    if existing == 0 {
        return;
    }
    unsafe {
        let hwnd = HWND(existing as *mut _);
        let Ok(list) = GetDlgItem(hwnd, ID_H_LIST as i32) else { return };
        let query = GetDlgItem(hwnd, ID_H_SEARCH as i32)
            .map(|e| get_text(e, 256).to_lowercase())
            .unwrap_or_default();
        let hist = config::load_history();
        SendMessageW(list, LB_RESETCONTENT, WPARAM(0), LPARAM(0));
        let mut filtered = Vec::new();
        // Newest first.
        for (i, entry) in hist.iter().enumerate().rev() {
            if !query.is_empty()
                && !entry.text.to_lowercase().contains(&query)
                && !entry.app.to_lowercase().contains(&query)
            {
                continue;
            }
            let preview: String = entry
                .text
                .replace('\n', " ")
                .chars()
                .take(72)
                .collect();
            let words = if entry.words > 0 {
                entry.words
            } else {
                entry.text.split_whitespace().count()
            };
            let label = format!(
                "{} · {} · {} · {}w{}{}  {}",
                fmt_time(entry.at_unix),
                entry.lang,
                if entry.app.is_empty() { "—" } else { &entry.app },
                words,
                if entry.recovered { " · recovered" } else { "" },
                if entry.mode.is_empty() {
                    String::new()
                } else {
                    format!(" · {}", entry.mode)
                },
                preview
            );
            SendMessageW(
                list,
                LB_ADDSTRING,
                WPARAM(0),
                LPARAM(wide(&label).as_ptr() as isize),
            );
            filtered.push(i);
        }
        *HISTORY_FILTERED.lock().unwrap() = filtered;
        if !HISTORY_FILTERED.lock().unwrap().is_empty() {
            SendMessageW(list, LB_SETCURSEL, WPARAM(0), LPARAM(0));
            show_history_detail(hwnd);
        } else if let Ok(detail) = GetDlgItem(hwnd, ID_H_DETAIL as i32) {
            set_text(detail, "No dictations yet. Hold your shortcut and speak — everything lands here.");
        }
    }
}

fn show_history_detail(hwnd: HWND) {
    if let Some(idx) = history_selected_index(hwnd) {
        let hist = config::load_history();
        if let Some(entry) = hist.get(idx) {
            unsafe {
                if let Ok(detail) = GetDlgItem(hwnd, ID_H_DETAIL as i32) {
                    set_text(detail, &entry.text);
                }
            }
        }
    }
}

unsafe extern "system" fn history_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
            let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut _);
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COL_TEXT);
            LRESULT(GetStockObject(NULL_BRUSH).0 as isize)
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut _);
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COL_TEXT);
            static LEGACY_BRUSH: AtomicIsize = AtomicIsize::new(0);
            let mut brush = LEGACY_BRUSH.load(Ordering::SeqCst);
            if brush == 0 {
                brush = CreateSolidBrush(COLORREF(0x00241b14)).0 as isize;
                LEGACY_BRUSH.store(brush, Ordering::SeqCst);
            }
            LRESULT(brush)
        }

        WM_COMMAND => {
            let id = wparam.0 & 0xffff;
            let notify = (wparam.0 >> 16) & 0xffff;
            match id {
                ID_H_LIST if notify == LBN_SELCHANGE as usize => show_history_detail(hwnd),
                ID_H_SEARCH if notify == EN_CHANGE as usize => refresh_history_window(),
                ID_H_COPY => {
                    if let Ok(detail) = GetDlgItem(hwnd, ID_H_DETAIL as i32) {
                        let _ = insert::copy_to_clipboard(&get_text(detail, 65_536));
                    }
                }
                ID_H_REINSERT => {
                    if let Ok(detail) = GetDlgItem(hwnd, ID_H_DETAIL as i32) {
                        let text = get_text(detail, 65_536);
                        let prev = PREV_FOREGROUND.load(Ordering::SeqCst);
                        let _ = ShowWindow(hwnd, SW_HIDE);
                        std::thread::spawn(move || {
                            std::thread::sleep(Duration::from_millis(200));
                            unsafe {
                                if prev != 0 {
                                    let _ = SetForegroundWindow(HWND(prev as *mut _));
                                    std::thread::sleep(Duration::from_millis(150));
                                }
                            }
                            let method = STATE
                                .lock()
                                .unwrap()
                                .as_ref()
                                .map(|s| s.cfg.insert_method.clone())
                                .unwrap_or_else(|| "paste".into());
                            let _ = insert::insert_text(&text, &method);
                        });
                    }
                }
                ID_H_DELETE => {
                    if let Some(idx) = history_selected_index(hwnd) {
                        config::remove_history_at(idx);
                        refresh_history_window();
                    }
                }
                ID_H_SAVE_EDIT => {
                    // Dictionary auto-learn: word-level diff of the edit.
                    if let (Some(idx), Ok(detail)) =
                        (history_selected_index(hwnd), GetDlgItem(hwnd, ID_H_DETAIL as i32))
                    {
                        let edited = get_text(detail, 65_536);
                        let hist = config::load_history();
                        if let Some(entry) = hist.get(idx) {
                            let learned = learn_from_edit(&entry.text, &edited);
                            config::update_history_text(idx, &edited);
                            refresh_history_window();
                            pill_message(&format!(
                                "Saved edit{}",
                                if learned > 0 {
                                    format!(" · learned {learned} correction(s)")
                                } else {
                                    String::new()
                                }
                            ));
                        }
                    }
                }
                ID_H_EXPORT => {
                    let path = config::base_dir().join("data").join("history-export.txt");
                    match config::export_history_txt(&path) {
                        Ok(()) => open_path(&path),
                        Err(e) => pill_message(&format!("Export failed: {e}")),
                    }
                }
                ID_H_CLOSE => {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = ShowWindow(hwnd, SW_HIDE);
            LRESULT(0)
        }
        WM_DESTROY => {
            HISTORY_HWND.store(0, Ordering::SeqCst);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Compare original vs edited dictation; same-length word swaps become
/// dictionary corrections + vocabulary. Returns how many were learned.
fn learn_from_edit(original: &str, edited: &str) -> usize {
    let a: Vec<&str> = original.split_whitespace().collect();
    let b: Vec<&str> = edited.split_whitespace().collect();
    if a.len() != b.len() || a.is_empty() {
        return 0;
    }
    let mut learned = 0;
    let mut guard = STATE.lock().unwrap();
    if let Some(state) = guard.as_mut() {
        for (old, new) in a.iter().zip(b.iter()) {
            let old_bare = old.trim_matches(|c: char| !c.is_alphanumeric());
            let new_bare = new.trim_matches(|c: char| !c.is_alphanumeric());
            if !old_bare.is_empty()
                && !new_bare.is_empty()
                && old_bare.to_lowercase() != new_bare.to_lowercase()
            {
                state
                    .cfg
                    .dictionary
                    .insert(old_bare.to_lowercase(), new_bare.to_string());
                if !state.cfg.vocabulary.iter().any(|v| v == new_bare) {
                    state.cfg.vocabulary.push(new_bare.to_string());
                }
                learned += 1;
            }
        }
        if learned > 0 {
            config::save(&state.cfg);
        }
    }
    learned
}

// ---------- Settings window ----------

const CHECKBOXES: [(&str, &str); 9] = [
    ("auto_language", "Auto language (tinylid picks සිංහල / English)"),
    ("whisper_mode", "Whisper mode (auto mic gain for quiet speech)"),
    ("mouse_trigger", "Mouse side-button hold-to-talk (XButton1)"),
    ("send_on_command", "Send on command — say “send it / යවන්න” in chat apps"),
    ("sound_cues", "Sound cues"),
    ("start_on_login", "Start with Windows"),
    ("encrypt_history", "Encrypt history at rest (DPAPI, this Windows user)"),
    ("format_numbers", "Format numbers / dates / phone / money"),
    ("paused", "Paused"),
];

fn checkbox_value(cfg: &config::Config, key: &str) -> bool {
    match key {
        "auto_language" => cfg.auto_language,
        "whisper_mode" => cfg.whisper_mode,
        "mouse_trigger" => cfg.mouse_trigger,
        "send_on_command" => cfg.send_on_command,
        "sound_cues" => cfg.sound_cues,
        "start_on_login" => cfg.start_on_login,
        "encrypt_history" => cfg.encrypt_history,
        "format_numbers" => cfg.format_numbers,
        "paused" => cfg.paused,
        _ => false,
    }
}

fn set_checkbox_value(cfg: &mut config::Config, key: &str, value: bool) {
    match key {
        "auto_language" => {
            cfg.auto_language = value;
            if value {
                cfg.language = "auto".into();
            } else if cfg.language == "auto" {
                cfg.language = "si".into();
            }
        }
        "whisper_mode" => cfg.whisper_mode = value,
        "mouse_trigger" => cfg.mouse_trigger = value,
        "send_on_command" => cfg.send_on_command = value,
        "sound_cues" => cfg.sound_cues = value,
        "start_on_login" => cfg.start_on_login = value,
        "encrypt_history" => cfg.encrypt_history = value,
        "format_numbers" => cfg.format_numbers = value,
        "paused" => cfg.paused = value,
        _ => {}
    }
}

fn open_settings() {
    unsafe {
        let existing = SETTINGS_HWND.load(Ordering::SeqCst);
        if existing != 0 {
            let hwnd = HWND(existing as *mut _);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            refresh_settings(hwnd);
            return;
        }
        let Some(hwnd) = centered_window("TinyDictationSettings", "TinyDictation — Settings", 700, 760)
        else {
            return;
        };
        SETTINGS_HWND.store(hwnd.0 as isize, Ordering::SeqCst);

        make_child(hwnd, "STATIC", "Hold-to-talk shortcut:", WINDOW_STYLE(0), 16, 12, 300, 22, 0);
        let presets = ["ctrl_win", "ctrl_fn", "right_ctrl", "capslock", "ctrl_alt", "custom"];
        for (i, preset) in presets.iter().enumerate() {
            make_child(
                hwnd,
                "BUTTON",
                preset_label(preset),
                WINDOW_STYLE(0),
                16 + (i % 3) as i32 * 222,
                38 + (i / 3) as i32 * 40,
                214,
                34,
                ID_S_PRESET_BASE + i,
            );
        }
        make_child(hwnd, "BUTTON", "● Record shortcut…", WINDOW_STYLE(0), 16, 124, 214, 34, ID_S_RECORD);
        make_child(hwnd, "BUTTON", "Test Fn key…", WINDOW_STYLE(0), 238, 124, 214, 34, ID_S_TEST_FN);
        make_child(
            hwnd,
            "STATIC",
            "",
            WINDOW_STYLE(0),
            16,
            164,
            668,
            44,
            590, // status label
        );

        make_child(hwnd, "STATIC", "Language:", WINDOW_STYLE(0), 16, 216, 90, 22, 0);
        for (i, label) in ["සිංහල", "English", "Auto 🌐"].iter().enumerate() {
            make_child(hwnd, "BUTTON", label, WINDOW_STYLE(0), 110 + i as i32 * 140, 212, 132, 32, ID_S_LANG_BASE + i);
        }
        make_child(hwnd, "STATIC", "Output:", WINDOW_STYLE(0), 16, 254, 90, 22, 0);
        for (i, label) in ["සිංහල script", "Singlish (Latin)"].iter().enumerate() {
            make_child(hwnd, "BUTTON", label, WINDOW_STYLE(0), 110 + i as i32 * 180, 250, 172, 32, ID_S_OUTPUT_BASE + i);
        }
        make_child(hwnd, "BUTTON", "Preload: cycle", WINDOW_STYLE(0), 482, 250, 190, 32, ID_S_PRELOAD);

        for (i, (_, label)) in CHECKBOXES.iter().enumerate() {
            make_child(
                hwnd,
                "BUTTON",
                label,
                WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
                16,
                296 + i as i32 * 30,
                668,
                26,
                ID_S_CHK_BASE + i,
            );
        }

        make_child(hwnd, "STATIC", "Microphone:", WINDOW_STYLE(0), 16, 572, 110, 22, 0);
        let combo = make_child(
            hwnd,
            "COMBOBOX",
            "",
            WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32),
            130,
            568,
            542,
            220,
            ID_S_MIC_COMBO,
        );
        SendMessageW(combo, CB_ADDSTRING, WPARAM(0), LPARAM(wide("Default microphone").as_ptr() as isize));
        for name in audio::list_input_devices() {
            SendMessageW(combo, CB_ADDSTRING, WPARAM(0), LPARAM(wide(&name).as_ptr() as isize));
        }

        let actions = [
            (ID_S_HISTORY, "History…"),
            (ID_S_FILE, "Transcribe file…"),
            (ID_S_CORRECTION, "Add correction…"),
            (ID_S_BACKUP, "Backup settings"),
            (ID_S_RESTORE, "Restore backup"),
            (ID_S_EXPORT, "Export history"),
            (ID_S_CONFIG_JSON, "Config JSON"),
            (ID_S_ONBOARDING, "Onboarding"),
        ];
        for (i, (id, label)) in actions.iter().enumerate() {
            make_child(
                hwnd,
                "BUTTON",
                label,
                WINDOW_STYLE(0),
                16 + (i % 4) as i32 * 170,
                612 + (i / 4) as i32 * 42,
                162,
                34,
                *id,
            );
        }
        make_child(hwnd, "BUTTON", "Close", WINDOW_STYLE(BS_DEFPUSHBUTTON as u32), 556, 700, 128, 36, ID_S_CLOSE);
        refresh_settings(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

fn settings_status(hwnd: HWND, text: &str) {
    unsafe {
        if let Ok(label) = GetDlgItem(hwnd, 590) {
            set_text(label, text);
        }
    }
}

fn refresh_settings(hwnd: HWND) {
    let cfg = {
        let guard = STATE.lock().unwrap();
        match guard.as_ref() {
            Some(s) => s.cfg.clone(),
            None => return,
        }
    };
    unsafe {
        for (i, (key, _)) in CHECKBOXES.iter().enumerate() {
            if let Ok(chk) = GetDlgItem(hwnd, (ID_S_CHK_BASE + i) as i32) {
                SendMessageW(
                    chk,
                    BM_SETCHECK,
                    WPARAM(if checkbox_value(&cfg, key) { 1 } else { 0 }),
                    LPARAM(0),
                );
            }
        }
        if let Ok(combo) = GetDlgItem(hwnd, ID_S_MIC_COMBO as i32) {
            let devices = audio::list_input_devices();
            let sel = devices
                .iter()
                .position(|d| d == &cfg.mic_device)
                .map(|i| i + 1)
                .unwrap_or(0);
            SendMessageW(combo, CB_SETCURSEL, WPARAM(sel), LPARAM(0));
        }
        if let Ok(btn) = GetDlgItem(hwnd, ID_S_PRELOAD as i32) {
            set_text(btn, &format!("Preload: {} (cycle)", cfg.preload));
        }
    }
    settings_status(
        hwnd,
        &format!(
            "Current shortcut: {}  ·  double-tap = hands-free lock · Esc = cancel · {} = History · {} = undo",
            chord_label(&cfg),
            vks_label(&cfg.history_shortcut_vks),
            vks_label(&cfg.undo_shortcut_vks)
        ),
    );
}

unsafe extern "system" fn settings_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
            let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut _);
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COL_TEXT);
            LRESULT(GetStockObject(NULL_BRUSH).0 as isize)
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut _);
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COL_TEXT);
            static LEGACY_BRUSH: AtomicIsize = AtomicIsize::new(0);
            let mut brush = LEGACY_BRUSH.load(Ordering::SeqCst);
            if brush == 0 {
                brush = CreateSolidBrush(COLORREF(0x00241b14)).0 as isize;
                LEGACY_BRUSH.store(brush, Ordering::SeqCst);
            }
            LRESULT(brush)
        }

        WM_CAPTURE_UPDATE => {
            let mode = CAPTURE_MODE.load(Ordering::SeqCst);
            let captured = CAPTURED.lock().unwrap().clone();
            let desc = captured
                .iter()
                .map(|(vk, scan, down)| {
                    format!("{} vk=0x{vk:02X} scan=0x{scan:02X} {}", vk_name(*vk), if *down { "↓" } else { "↑" })
                })
                .collect::<Vec<_>>()
                .join("  ");
            if mode == 2 {
                // Fn test: any non-modifier key seen is a candidate Fn code.
                let candidate = captured
                    .iter()
                    .find(|(vk, _, down)| {
                        *down && ![0x11, 0xA2, 0xA3, 0x12, 0xA4, 0xA5, 0x10, 0xA0, 0xA1, 0x5B, 0x5C].contains(vk)
                    })
                    .map(|(vk, _, _)| *vk);
                settings_status(
                    hwnd,
                    &format!(
                        "Fn test — keys seen: {desc}{}",
                        match candidate {
                            Some(vk) => format!(
                                "  → Fn reaches Windows as {} (0x{vk:02X}). Saved: Ctrl+Fn is now available.",
                                vk_name(vk)
                            ),
                            None => "  → press Fn (alone, then Ctrl+Fn). If nothing appears, Fn is firmware-only on this laptop.".into(),
                        }
                    ),
                );
                if let Some(vk) = candidate {
                    with_cfg(|cfg| {
                        cfg.fn_vk = vk;
                        cfg.shortcut_preset = "ctrl_fn".into();
                    });
                }
            } else if mode == 1 {
                // Record: chord = keys held together; finish when all released.
                let mut held: Vec<u32> = Vec::new();
                let mut chord: Vec<u32> = Vec::new();
                for (vk, _, down) in &captured {
                    if *down {
                        if !held.contains(vk) {
                            held.push(*vk);
                        }
                        if held.len() > chord.len() {
                            chord = held.clone();
                        }
                    } else {
                        held.retain(|v| v != vk);
                    }
                }
                settings_status(hwnd, &format!("Recording… hold your shortcut, then release. Seen: {desc}"));
                if held.is_empty() && chord.len() >= 2 {
                    end_capture("shortcut recorded");
                    let normalized: Vec<u32> = chord.iter().map(|v| normalize_vk(*v)).collect();
                    with_cfg(|cfg| {
                        cfg.custom_shortcut_vks = normalized.clone();
                        cfg.shortcut_preset = "custom".into();
                    });
                    settings_status(
                        hwnd,
                        &format!(
                            "✓ Shortcut recorded: {}",
                            normalized.iter().map(|v| vk_name(*v)).collect::<Vec<_>>().join(" + ")
                        ),
                    );
                }
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xffff;
            let notify = (wparam.0 >> 16) & 0xffff;
            match id {
                x if (ID_S_PRESET_BASE..=ID_S_PRESET_BASE + 5).contains(&x) => {
                    let preset = preset_name((id - ID_S_PRESET_BASE) as u8);
                    with_cfg(|cfg| cfg.shortcut_preset = preset.to_string());
                    refresh_settings(hwnd);
                }
                ID_S_RECORD => {
                    start_capture(1, 0, hwnd);
                    settings_status(hwnd, "Recording… hold your shortcut (2+ keys), then release all keys.");
                }
                ID_S_TEST_FN => {
                    if CAPTURE_MODE.load(Ordering::SeqCst) == 2 {
                        end_capture("fn test stopped");
                        refresh_settings(hwnd);
                    } else {
                        start_capture(2, 0, hwnd);
                        settings_status(
                            hwnd,
                            "Fn test running: press Fn alone, then Ctrl+Fn. Click Test Fn key again to stop. (Also logged to data/debug.log)",
                        );
                    }
                }
                x if (ID_S_CHK_BASE..=ID_S_CHK_BASE + 8).contains(&x) => {
                    let (key, _) = CHECKBOXES[id - ID_S_CHK_BASE];
                    let checked = unsafe {
                        GetDlgItem(hwnd, id as i32)
                            .map(|c| SendMessageW(c, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 == 1)
                            .unwrap_or(false)
                    };
                    with_cfg(|cfg| set_checkbox_value(cfg, key, checked));
                    match key {
                        "start_on_login" => apply_start_on_login(checked),
                        "encrypt_history" => {
                            config::set_encrypt_history(checked);
                            config::rewrite_history_encryption();
                        }
                        _ => {}
                    }
                    refresh_settings(hwnd);
                }
                x if (ID_S_LANG_BASE..=ID_S_LANG_BASE + 2).contains(&x) => {
                    let lang = ["si", "en", "auto"][id - ID_S_LANG_BASE];
                    with_cfg(|cfg| {
                        cfg.language = lang.to_string();
                        cfg.auto_language = lang == "auto";
                    });
                    refresh_settings(hwnd);
                }
                x if (ID_S_OUTPUT_BASE..=ID_S_OUTPUT_BASE + 1).contains(&x) => {
                    let out = ["native", "singlish"][id - ID_S_OUTPUT_BASE];
                    with_cfg(|cfg| cfg.output_mode = out.to_string());
                    refresh_settings(hwnd);
                }
                ID_S_PRELOAD => {
                    with_cfg(|cfg| {
                        cfg.preload = match cfg.preload.as_str() {
                            "si" => "both".into(),
                            "both" => "en".into(),
                            "en" => "none".into(),
                            _ => "si".into(),
                        };
                    });
                    refresh_settings(hwnd);
                    settings_status(hwnd, "Preload changed — takes effect on next app start.");
                }
                ID_S_MIC_COMBO if notify == CBN_SELCHANGE as usize => {
                    let sel = unsafe {
                        GetDlgItem(hwnd, ID_S_MIC_COMBO as i32)
                            .map(|c| SendMessageW(c, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0)
                            .unwrap_or(0)
                    };
                    let devices = audio::list_input_devices();
                    let name = if sel <= 0 {
                        String::new()
                    } else {
                        devices.get((sel - 1) as usize).cloned().unwrap_or_default()
                    };
                    with_cfg(|cfg| cfg.mic_device = name);
                }
                ID_S_HISTORY => open_history(),
                ID_S_FILE => pick_and_transcribe_file(),
                ID_S_CORRECTION => open_correction_dialog(),
                ID_S_BACKUP => match config::backup_settings() {
                    Ok(path) => settings_status(hwnd, &format!("✓ Backed up to {}", path.display())),
                    Err(e) => settings_status(hwnd, &format!("Backup failed: {e}")),
                },
                ID_S_RESTORE => match config::restore_latest_backup() {
                    Ok(path) => {
                        let cfg = config::load();
                        if let Some(state) = STATE.lock().unwrap().as_mut() {
                            state.cfg = cfg;
                            sync_hook_config(&state.cfg);
                        }
                        refresh_settings(hwnd);
                        settings_status(hwnd, &format!("✓ Restored {}", path.display()));
                    }
                    Err(e) => settings_status(hwnd, &format!("Restore failed: {e}")),
                },
                ID_S_EXPORT => {
                    let path = config::base_dir().join("data").join("history-export.txt");
                    match config::export_history_txt(&path) {
                        Ok(()) => open_path(&path),
                        Err(e) => settings_status(hwnd, &format!("Export failed: {e}")),
                    }
                }
                ID_S_CONFIG_JSON => open_path(&config::config_path()),
                ID_S_ONBOARDING => open_onboarding(),
                ID_S_CLOSE => {
                    end_capture("settings closed");
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            end_capture("settings closed");
            let _ = ShowWindow(hwnd, SW_HIDE);
            LRESULT(0)
        }
        WM_DESTROY => {
            SETTINGS_HWND.store(0, Ordering::SeqCst);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// ---------- Onboarding ----------

fn open_onboarding() {
    unsafe {
        let existing = ONBOARD_HWND.load(Ordering::SeqCst);
        if existing != 0 {
            let hwnd = HWND(existing as *mut _);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            return;
        }
        let Some(hwnd) = centered_window("TinyDictationOnboarding", "Welcome to TinyDictation 🎙️", 640, 560)
        else {
            return;
        };
        ONBOARD_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
        let chord = STATE
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| chord_label(&s.cfg))
            .unwrap_or_else(|| "Ctrl + Win".into());
        make_child(
            hwnd,
            "STATIC",
            &format!(
                "Offline voice dictation — සිංහල + English, no cloud, no account.\n\n1. Click any text box.\n2. Hold {chord} and speak.\n3. Release — text lands at your cursor.\n\nDouble-tap the shortcut for hands-free lock. Esc cancels.\nCtrl+Alt+H opens History, Ctrl+Alt+Z undoes the last dictation."
            ),
            WINDOW_STYLE(0),
            20,
            16,
            600,
            170,
            0,
        );
        make_child(hwnd, "BUTTON", "🎤 Test microphone (2 s)", WINDOW_STYLE(0), 20, 196, 240, 36, ID_O_MIC_TEST);
        make_child(hwnd, "STATIC", "", WINDOW_STYLE(0), 20, 240, 600, 24, ID_O_STATUS);
        make_child(
            hwnd,
            "STATIC",
            "Try it here — click the box, hold your shortcut, say something in සිංහල or English:",
            WINDOW_STYLE(0),
            20,
            276,
            600,
            24,
            0,
        );
        make_child(
            hwnd,
            "EDIT",
            "",
            WS_BORDER | WS_VSCROLL | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32),
            20,
            306,
            600,
            110,
            ID_O_TRY,
        );
        make_child(hwnd, "BUTTON", "Done ✓", WINDOW_STYLE(BS_DEFPUSHBUTTON as u32), 420, 440, 200, 40, ID_O_DONE);
        make_child(hwnd, "BUTTON", "Skip", WINDOW_STYLE(0), 300, 440, 104, 40, ID_O_SKIP);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

unsafe extern "system" fn onboarding_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
            let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut _);
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COL_TEXT);
            LRESULT(GetStockObject(NULL_BRUSH).0 as isize)
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut _);
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COL_TEXT);
            static LEGACY_BRUSH: AtomicIsize = AtomicIsize::new(0);
            let mut brush = LEGACY_BRUSH.load(Ordering::SeqCst);
            if brush == 0 {
                brush = CreateSolidBrush(COLORREF(0x00241b14)).0 as isize;
                LEGACY_BRUSH.store(brush, Ordering::SeqCst);
            }
            LRESULT(brush)
        }

        WM_COMMAND => {
            match wparam.0 & 0xffff {
                ID_O_MIC_TEST => {
                    if let Ok(status) = GetDlgItem(hwnd, ID_O_STATUS as i32) {
                        set_text(status, "Listening… say something");
                    }
                    let (gain, whisper, device) = STATE
                        .lock()
                        .unwrap()
                        .as_ref()
                        .map(|s| (s.cfg.mic_gain, s.cfg.whisper_mode, s.cfg.mic_device.clone()))
                        .unwrap_or((1.0, false, String::new()));
                    std::thread::spawn(move || {
                        let result = audio::start(gain, whisper, &device);
                        match result {
                            Ok(mic) => {
                                let mut peak = 0f32;
                                let until = Instant::now() + Duration::from_secs(2);
                                while Instant::now() < until {
                                    while let Ok(level) = mic.level_rx.try_recv() {
                                        peak = peak.max(level);
                                    }
                                    std::thread::sleep(Duration::from_millis(30));
                                }
                                let _ = STATE.lock().unwrap().as_ref().map(|_| ());
                                // Deliver via a fresh UiEvent through the main window queue:
                                // reuse pill status if onboarding closed meanwhile.
                                if let Some(state) = STATE.lock().unwrap().as_mut() {
                                    state.pill_status = format!("Mic peak {:.0}%", peak * 100.0);
                                }
                                let onboard = ONBOARD_HWND.load(Ordering::SeqCst);
                                if onboard != 0 {
                                    if let Ok(status) =
                                        GetDlgItem(HWND(onboard as *mut _), ID_O_STATUS as i32)
                                    {
                                        let text = if peak > 0.02 {
                                            format!("✓ Mic works (peak {:.0}%). You're ready.", peak * 100.0)
                                        } else {
                                            "⚠ Very quiet — check the mic / enable Whisper mode in Settings.".into()
                                        };
                                        set_text(status, &text);
                                    }
                                }
                            }
                            Err(e) => {
                                let onboard = ONBOARD_HWND.load(Ordering::SeqCst);
                                if onboard != 0 {
                                    if let Ok(status) =
                                        GetDlgItem(HWND(onboard as *mut _), ID_O_STATUS as i32)
                                    {
                                        set_text(status, &format!("⚠ {e}"));
                                    }
                                }
                            }
                        }
                    });
                }
                ID_O_DONE | ID_O_SKIP => {
                    with_cfg(|cfg| cfg.onboarding_done = true);
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            with_cfg(|cfg| cfg.onboarding_done = true);
            let _ = ShowWindow(hwnd, SW_HIDE);
            LRESULT(0)
        }
        WM_DESTROY => {
            ONBOARD_HWND.store(0, Ordering::SeqCst);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// ---------- Dashboard (v0.4 main window) ----------
// Native Win32, owner-drawn dark UI over DWM acrylic: sidebar nav +
// Home / History / Dictionary / Snippets / Shortcuts / Settings /
// About. Close hides to tray; tray click / desktop shortcut reopen it.

const DASH_PAGES: [&str; 8] = [
    "Home", "History", "Dictionary", "Snippets", "Shortcuts", "Settings", "AI Polish", "About",
];
const ID_NAV_BASE: usize = 700; // +page
const ID_D_STATUS: usize = 799;
const ID_D_HOME_STATUS: usize = 798;
const ID_D_TRY: usize = 720;
const ID_D_MIC_LEVEL: usize = 721;
const ID_D_MIC_TEST: usize = 722;
const ID_D_RECENT: usize = 723;
const ID_D_LANG_BASE: usize = 730; // si/en/auto
const ID_D_MODE_BASE: usize = 733; // raw/clean/meaning/ai_meaning
const ID_D_OUT_BASE: usize = 737; // native/singlish (733..736 = modes)
const ID_D_HIST_SEARCH: usize = 740;
const ID_D_HIST_LIST: usize = 741;
const ID_D_HIST_DETAIL: usize = 742;
const ID_D_HIST_BASE: usize = 743; // copy/reinsert/save/delete/export
const ID_D_LIST: usize = 750; // dictionary/snippets main list
const ID_D_VOCAB_LIST: usize = 751;
const ID_D_EDIT_A: usize = 752;
const ID_D_EDIT_B: usize = 753;
const ID_D_VOCAB_EDIT: usize = 754;
const ID_D_ADD: usize = 755;
const ID_D_DELETE: usize = 756;
const ID_D_VOCAB_ADD: usize = 757;
const ID_D_VOCAB_DELETE: usize = 758;
const ID_D_PRESET_BASE: usize = 760; // +0..5
const ID_D_CHANGE_BASE: usize = 766; // talk/history/undo/pause
const ID_D_TEST_FN: usize = 770;
const ID_D_RESET_KEYS: usize = 771;
const ID_D_CHK_BASE: usize = 780; // +0..8 checkboxes
const ID_D_PRELOAD: usize = 790;
const ID_D_MIC_COMBO: usize = 791;
const ID_D_ACT_BASE: usize = 792; // file/backup/restore/export/json/onboarding (792..797)

// COLORREF is 0x00BBGGRR.
const COL_BG: COLORREF = COLORREF(0x001d1612); // #12161d
const COL_SIDEBAR: COLORREF = COLORREF(0x0015100d); // #0d1015
const COL_CARD: COLORREF = COLORREF(0x002c211b); // #1b212c
const COL_CARD_HOVER: COLORREF = COLORREF(0x003a2c23); // #232c3a
const COL_ACCENT: COLORREF = COLORREF(0x00bfd42d); // teal #2dd4bf
const COL_ACCENT_DARK: COLORREF = COLORREF(0x007a5f0f); // #0f5f7a-ish
const COL_TEXT: COLORREF = COLORREF(0x00f5ede8); // #e8edf5
const COL_MUTED: COLORREF = COLORREF(0x00baa79a); // #9aa7ba
const COL_DANGER: COLORREF = COLORREF(0x007171f8); // #f87171
const COL_BORDER: COLORREF = COLORREF(0x0043382e); // #2e3843

static DASH_SELECTED: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static DASH_PRIMARY: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static DASH_MUTED: Mutex<Vec<usize>> = Mutex::new(Vec::new());

fn dash_cfg() -> Option<config::Config> {
    STATE.lock().unwrap().as_ref().map(|s| s.cfg.clone())
}

fn open_dashboard(page: u8) {
    debug_log(&format!("open_dashboard page={page}"));
    unsafe {
        let fg = GetForegroundWindow();
        let dash = DASH_HWND.load(Ordering::SeqCst);
        if !fg.0.is_null() && fg.0 as isize != dash {
            PREV_FOREGROUND.store(fg.0 as isize, Ordering::SeqCst);
        }
    }
    unsafe {
        let existing = DASH_HWND.load(Ordering::SeqCst);
        if existing != 0 {
            let hwnd = HWND(existing as *mut _);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            if DASH_PAGE.load(Ordering::SeqCst) != page {
                DASH_PAGE.store(page, Ordering::SeqCst);
                rebuild_dashboard(hwnd);
            } else {
                refresh_dashboard();
            }
            return;
        }
        let Some(hwnd) = centered_window("TinyDictationDashboard", "TinyDictation", 1100, 760)
        else {
            debug_log("dashboard window creation FAILED");
            return;
        };
        debug_log("dashboard window created");
        DASH_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
        DASH_PAGE.store(page.min(7), Ordering::SeqCst);
        SetTimer(hwnd, TIMER_DASH, 120, None);
        rebuild_dashboard(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Rebuild Home in place (status/stats changed) without clobbering
/// other pages' in-progress edits.
fn refresh_dashboard() {
    let existing = DASH_HWND.load(Ordering::SeqCst);
    if existing == 0 {
        return;
    }
    unsafe {
        let hwnd = HWND(existing as *mut _);
        // Never rebuild here: destroying children steals focus from
        // the Try-it box mid-dictation. Update the status line only.
        if DASH_PAGE.load(Ordering::SeqCst) == 0 && IsWindowVisible(hwnd).as_bool() {
            if let Ok(label) = GetDlgItem(hwnd, ID_D_HOME_STATUS as i32) {
                let text = {
                    let guard = STATE.lock().unwrap();
                    match guard.as_ref() {
                        Some(s) if s.cfg.paused => "⏸ Paused".to_string(),
                        Some(s) if s.recording && s.locked => {
                            "● Recording (hands-free) — press shortcut to finish".into()
                        }
                        Some(s) if s.recording => "● Recording… release to insert".into(),
                        Some(s) if s.ready.is_empty() => "◌ Loading model…".into(),
                        Some(s) => format!("● Ready — {} loaded · fully offline", s.ready.join(" + ")),
                        None => String::new(),
                    }
                };
                if get_text(label, 256) != text {
                    set_text(label, &text);
                }
            }
        }
        let _ = InvalidateRect(hwnd, None, false);
    }
}

unsafe extern "system" fn enum_children_cb(hwnd: HWND, lparam: LPARAM) -> windows::Win32::Foundation::BOOL {
    let list = &mut *(lparam.0 as *mut Vec<HWND>);
    list.push(hwnd);
    windows::Win32::Foundation::BOOL(1)
}

fn rebuild_dashboard(hwnd: HWND) {
    // Preserve the Try-it text across Home rebuilds.
    let try_text = unsafe {
        GetDlgItem(hwnd, ID_D_TRY as i32)
            .map(|e| get_text(e, 65_536))
            .unwrap_or_default()
    };
    unsafe {
        let mut children: Vec<HWND> = Vec::new();
        let _ = EnumChildWindows(
            hwnd,
            Some(enum_children_cb),
            LPARAM(&mut children as *mut _ as isize),
        );
        for child in children {
            let _ = DestroyWindow(child);
        }
    }
    DASH_SELECTED.lock().unwrap().clear();
    DASH_PRIMARY.lock().unwrap().clear();
    DASH_MUTED.lock().unwrap().clear();
    let page = DASH_PAGE.load(Ordering::SeqCst);
    // Sidebar nav.
    for (i, label) in DASH_PAGES.iter().enumerate() {
        let id = ID_NAV_BASE + i;
        if i as u8 == page {
            DASH_SELECTED.lock().unwrap().push(id);
        }
        make_child_ex(
            hwnd, "BUTTON", label,
            WINDOW_STYLE(BS_OWNERDRAW as u32),
            16, 120 + i as i32 * 48, 184, 40, id,
            "Segoe UI Variable Text", 11, if i as u8 == page { 600 } else { 400 },
        );
    }
    match page {
        0 => build_home(hwnd, &try_text),
        1 => build_history_page(hwnd),
        2 => build_dictionary_page(hwnd),
        3 => build_snippets_page(hwnd),
        4 => build_shortcuts_page(hwnd),
        5 => build_settings_page(hwnd),
        6 => build_ai_page(hwnd),
        _ => build_about_page(hwnd),
    }
    unsafe {
        let _ = InvalidateRect(hwnd, None, true);
    }
}

fn dash_label(hwnd: HWND, text: &str, x: i32, y: i32, w: i32, h: i32, id: usize, muted: bool) -> HWND {
    if muted && id != 0 {
        DASH_MUTED.lock().unwrap().push(id);
    }
    make_child_ex(
        hwnd, "STATIC", text, WINDOW_STYLE(0), x, y, w, h, id,
        "Segoe UI Variable Text", 10, 400,
    )
}

fn dash_heading(hwnd: HWND, text: &str, x: i32, y: i32, w: i32) -> HWND {
    make_child_ex(
        hwnd, "STATIC", text, WINDOW_STYLE(0), x, y, w, 26, 0,
        "Segoe UI Variable Display", 12, 600,
    )
}

fn dash_btn(hwnd: HWND, id: usize, label: &str, x: i32, y: i32, w: i32, primary: bool, selected: bool) -> HWND {
    if primary {
        DASH_PRIMARY.lock().unwrap().push(id);
    }
    if selected {
        DASH_SELECTED.lock().unwrap().push(id);
    }
    make_child_ex(
        hwnd, "BUTTON", label, WINDOW_STYLE(BS_OWNERDRAW as u32),
        x, y, w, 36, id, "Segoe UI Variable Text", 10, if selected { 600 } else { 400 },
    )
}

fn dash_edit(hwnd: HWND, id: usize, text: &str, x: i32, y: i32, w: i32, h: i32, multiline: bool) -> HWND {
    let style = if multiline {
        WS_BORDER | WS_VSCROLL | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32)
    } else {
        WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32)
    };
    make_child_ex(hwnd, "EDIT", text, style, x, y, w, h, id, "Nirmala UI", 11, 400)
}

fn dash_list(hwnd: HWND, id: usize, x: i32, y: i32, w: i32, h: i32) -> HWND {
    let list = make_child_ex(
        hwnd, "LISTBOX", "",
        WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32),
        x, y, w, h, id, "Nirmala UI", 10, 400,
    );
    unsafe {
        // Taller rows: touch target + Sinhala glyph clearance.
        SendMessageW(list, LB_SETITEMHEIGHT, WPARAM(0), LPARAM(scaled(28) as isize));
    }
    list
}

fn dash_status(hwnd: HWND, text: &str) {
    unsafe {
        if let Ok(label) = GetDlgItem(hwnd, ID_D_STATUS as i32) {
            set_text(label, text);
        }
    }
}

/// Card rectangles (logical coords) painted behind each page's controls.
fn dash_cards(page: u8) -> Vec<(i32, i32, i32, i32)> {
    match page {
        0 => vec![
            (248, 84, 800, 84),
            (248, 180, 800, 112),
            (248, 304, 800, 148),
            (248, 464, 256, 80),
            (520, 464, 256, 80),
            (792, 464, 256, 80),
            (248, 556, 800, 136),
        ],
        4 => vec![(248, 84, 800, 300), (248, 396, 800, 150), (248, 558, 800, 134)],
        5 => vec![(248, 84, 800, 330), (248, 426, 800, 150), (248, 588, 800, 104)],
        6 => vec![(248, 84, 800, 608)],
        _ => vec![(248, 84, 800, 608)],
    }
}

fn build_home(hwnd: HWND, try_text: &str) {
    let Some(cfg) = dash_cfg() else { return };
    let (ready, recording, locked) = {
        let guard = STATE.lock().unwrap();
        match guard.as_ref() {
            Some(s) => (s.ready.clone(), s.recording, s.locked),
            None => (Vec::new(), false, false),
        }
    };
    let status = if cfg.paused {
        "⏸ Paused — resume from Shortcuts/Settings or the tray".to_string()
    } else if recording {
        if locked { "● Recording (hands-free lock) — press the shortcut again to finish".into() }
        else { "● Recording… release to insert".into() }
    } else if ready.is_empty() {
        "◌ Loading model…".into()
    } else {
        format!("● Ready — {} loaded · fully offline", ready.join(" + "))
    };
    make_child_ex(hwnd, "STATIC", &status, WINDOW_STYLE(0), 272, 98, 752, 26,
        ID_D_HOME_STATUS, "Segoe UI Variable Display", 12, 600);
    dash_label(
        hwnd,
        &format!(
            "Hold {} and speak · double-tap = hands-free · Esc = cancel · {} = History · {} = undo · {} = pause",
            chord_label(&cfg),
            vks_label(&cfg.history_shortcut_vks),
            vks_label(&cfg.undo_shortcut_vks),
            vks_label(&cfg.pause_shortcut_vks),
        ),
        272, 128, 752, 36, 0, true,
    );
    // Selectors.
    dash_label(hwnd, "Language", 272, 194, 110, 22, 0, true);
    let lang_sel = match cfg.language.as_str() { "en" => 1, "auto" => 2, _ => 0 };
    for (i, label) in ["සිංහල", "English", "Auto 🌐"].iter().enumerate() {
        dash_btn(hwnd, ID_D_LANG_BASE + i, label, 380 + i as i32 * 118, 188, 110, false, i == lang_sel);
    }
    dash_label(hwnd, "Cleanup", 272, 238, 110, 22, 0, true);
    let mode_sel = match cfg.cleanup_mode.as_str() {
        "raw" => 0, "clean" => 1, "ai_meaning" => 3, _ => 2
    };
    for (i, label) in ["Raw", "Clean", "Meaning ✦", "AI Meaning ✨"].iter().enumerate() {
        dash_btn(hwnd, ID_D_MODE_BASE + i, label, 380 + i as i32 * 162, 232, 154, false, i == mode_sel);
    }
    // Try-it box.
    dash_heading(hwnd, "Try dictation", 272, 316, 300);
    dash_label(hwnd, "", 620, 318, 404, 22, ID_D_MIC_LEVEL, true);
    dash_edit(hwnd, ID_D_TRY, try_text, 272, 346, 640, 92, true);
    dash_btn(hwnd, ID_D_MIC_TEST, "🎤 Test mic", 924, 346, 100, false, false);
    // Stats cards.
    let hist = config::load_history();
    let words: usize = hist.iter().map(|h| h.words).sum();
    let saved_min = words as f64 / 40.0;
    for (i, (value, label)) in [
        (format!("{words}"), "words dictated"),
        (format!("{}", hist.len()), "dictations"),
        (format!("{saved_min:.0} min"), "typing time saved"),
    ]
    .iter()
    .enumerate()
    {
        let x = 272 + i as i32 * 272;
        make_child_ex(hwnd, "STATIC", value, WINDOW_STYLE(0), x, 476, 208, 36, 0,
            "Segoe UI Variable Display", 20, 700);
        dash_label(hwnd, label, x, 514, 208, 20, 0, true);
    }
    // Recent history preview.
    dash_label(hwnd, "", 272, 696, 752, 20, ID_D_STATUS, true);
    dash_heading(hwnd, "Recent", 272, 568, 200);
    let list = dash_list(hwnd, ID_D_RECENT, 272, 596, 752, 84);
    unsafe {
        for entry in hist.iter().rev().take(5) {
            let preview: String = entry.text.replace('\n', " ").chars().take(80).collect();
            let label = format!("{} · {}  {}", fmt_time(entry.at_unix), entry.lang, preview);
            SendMessageW(list, LB_ADDSTRING, WPARAM(0), LPARAM(wide(&label).as_ptr() as isize));
        }
        if hist.is_empty() {
            SendMessageW(list, LB_ADDSTRING, WPARAM(0),
                LPARAM(wide("No dictations yet — hold your shortcut and speak.").as_ptr() as isize));
        }
    }
    let out_sel = if cfg.output_mode == "singlish" { 1 } else { 0 };
    dash_btn(hwnd, ID_D_OUT_BASE, "සිංහල script", 748, 188, 134, false, out_sel == 0);
    dash_btn(hwnd, ID_D_OUT_BASE + 1, "Singlish", 890, 188, 134, false, out_sel == 1);
}

fn build_history_page(hwnd: HWND) {
    dash_label(hwnd, "Search", 272, 100, 70, 22, 0, true);
    let search = dash_edit(hwnd, ID_D_HIST_SEARCH, "", 348, 96, 676, 30, false);
    unsafe {
        // EM_SETCUEBANNER placeholder.
        SendMessageW(search, 0x1501, WPARAM(1),
            LPARAM(wide("Search text or app…").as_ptr() as isize));
    }
    dash_list(hwnd, ID_D_HIST_LIST, 272, 138, 752, 240);
    dash_edit(hwnd, ID_D_HIST_DETAIL, "", 272, 390, 752, 190, true);
    for (i, label) in ["Copy", "Re-insert", "Save edit (learn)", "Delete", "Export .txt"]
        .iter()
        .enumerate()
    {
        dash_btn(hwnd, ID_D_HIST_BASE + i, label, 272 + i as i32 * 154, 592, 146, i == 0, false);
    }
    dash_label(hwnd, "Edit the text and Save edit — TinyDictation learns the correction. Audio is never stored.",
        272, 640, 752, 22, 0, true);
    dash_label(hwnd, "", 272, 664, 752, 22, ID_D_STATUS, true);
    refresh_dash_history(hwnd);
}

fn dash_history_selected(hwnd: HWND) -> Option<usize> {
    unsafe {
        let list = GetDlgItem(hwnd, ID_D_HIST_LIST as i32).ok()?;
        let sel = SendMessageW(list, LB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
        if sel < 0 {
            return None;
        }
        DASH_HIST_FILTERED.lock().unwrap().get(sel as usize).copied()
    }
}

fn refresh_dash_history(hwnd: HWND) {
    unsafe {
        let Ok(list) = GetDlgItem(hwnd, ID_D_HIST_LIST as i32) else { return };
        let query = GetDlgItem(hwnd, ID_D_HIST_SEARCH as i32)
            .map(|e| get_text(e, 256).to_lowercase())
            .unwrap_or_default();
        let hist = config::load_history();
        SendMessageW(list, LB_RESETCONTENT, WPARAM(0), LPARAM(0));
        let mut filtered = Vec::new();
        for (i, entry) in hist.iter().enumerate().rev() {
            if !query.is_empty()
                && !entry.text.to_lowercase().contains(&query)
                && !entry.app.to_lowercase().contains(&query)
            {
                continue;
            }
            let preview: String = entry.text.replace('\n', " ").chars().take(72).collect();
            let label = format!(
                "{} · {} · {} · {}w{}  {}",
                fmt_time(entry.at_unix),
                entry.lang,
                if entry.app.is_empty() { "—" } else { &entry.app },
                entry.words,
                if entry.recovered { " · recovered" } else { "" },
                preview
            );
            SendMessageW(list, LB_ADDSTRING, WPARAM(0), LPARAM(wide(&label).as_ptr() as isize));
            filtered.push(i);
        }
        *DASH_HIST_FILTERED.lock().unwrap() = filtered;
        if !DASH_HIST_FILTERED.lock().unwrap().is_empty() {
            SendMessageW(list, LB_SETCURSEL, WPARAM(0), LPARAM(0));
            show_dash_history_detail(hwnd);
        } else if let Ok(detail) = GetDlgItem(hwnd, ID_D_HIST_DETAIL as i32) {
            set_text(detail, "No dictations yet. Hold your shortcut and speak — everything lands here.");
        }
    }
}

fn show_dash_history_detail(hwnd: HWND) {
    if let Some(idx) = dash_history_selected(hwnd) {
        let hist = config::load_history();
        if let Some(entry) = hist.get(idx) {
            unsafe {
                if let Ok(detail) = GetDlgItem(hwnd, ID_D_HIST_DETAIL as i32) {
                    set_text(detail, &entry.text);
                }
            }
        }
    }
}

fn build_dictionary_page(hwnd: HWND) {
    let Some(cfg) = dash_cfg() else { return };
    dash_heading(hwnd, "Corrections — heard → meant", 272, 98, 460);
    dash_heading(hwnd, "Vocabulary", 764, 98, 260);
    let list = dash_list(hwnd, ID_D_LIST, 272, 130, 460, 330);
    let vocab = dash_list(hwnd, ID_D_VOCAB_LIST, 764, 130, 260, 330);
    let mut keys = Vec::new();
    unsafe {
        for (heard, meant) in &cfg.dictionary {
            let label = format!("{heard}  →  {meant}");
            SendMessageW(list, LB_ADDSTRING, WPARAM(0), LPARAM(wide(&label).as_ptr() as isize));
            keys.push(heard.clone());
        }
        for word in &cfg.vocabulary {
            SendMessageW(vocab, LB_ADDSTRING, WPARAM(0), LPARAM(wide(word).as_ptr() as isize));
        }
    }
    *DASH_KEYS.lock().unwrap() = keys;
    dash_label(hwnd, "Heard", 272, 476, 220, 20, 0, true);
    dash_label(hwnd, "Meant", 504, 476, 228, 20, 0, true);
    dash_edit(hwnd, ID_D_EDIT_A, "", 272, 498, 220, 32, false);
    dash_edit(hwnd, ID_D_EDIT_B, "", 504, 498, 228, 32, false);
    dash_btn(hwnd, ID_D_ADD, "Add / update correction", 272, 542, 220, true, false);
    dash_btn(hwnd, ID_D_DELETE, "Delete selected", 504, 542, 228, false, false);
    dash_label(hwnd, "Word / name to recognise", 764, 476, 260, 20, 0, true);
    dash_edit(hwnd, ID_D_VOCAB_EDIT, "", 764, 498, 260, 32, false);
    dash_btn(hwnd, ID_D_VOCAB_ADD, "Add word", 764, 542, 126, true, false);
    dash_btn(hwnd, ID_D_VOCAB_DELETE, "Delete", 898, 542, 126, false, false);
    dash_label(hwnd, "", 272, 592, 752, 44, ID_D_STATUS, true);
}

fn build_snippets_page(hwnd: HWND) {
    let Some(cfg) = dash_cfg() else { return };
    dash_heading(hwnd, "Snippets — say the trigger, get the expansion", 272, 98, 752);
    let list = dash_list(hwnd, ID_D_LIST, 272, 130, 752, 330);
    let mut keys = Vec::new();
    unsafe {
        for (trigger, expansion) in &cfg.snippets {
            let label = format!("“{trigger}”  →  {expansion}");
            SendMessageW(list, LB_ADDSTRING, WPARAM(0), LPARAM(wide(&label).as_ptr() as isize));
            keys.push(trigger.clone());
        }
    }
    *DASH_KEYS.lock().unwrap() = keys;
    dash_label(hwnd, "Trigger phrase (what you say)", 272, 476, 360, 20, 0, true);
    dash_label(hwnd, "Expansion (what gets typed)", 644, 476, 380, 20, 0, true);
    dash_edit(hwnd, ID_D_EDIT_A, "", 272, 498, 360, 32, false);
    dash_edit(hwnd, ID_D_EDIT_B, "", 644, 498, 380, 32, false);
    dash_btn(hwnd, ID_D_ADD, "Add / update snippet", 272, 542, 220, true, false);
    dash_btn(hwnd, ID_D_DELETE, "Delete selected", 504, 542, 228, false, false);
    dash_label(hwnd, "", 272, 592, 752, 44, ID_D_STATUS, true);
}

fn shortcut_conflict_warnings(cfg: &config::Config) -> Vec<String> {
    hook_logic::chord_conflicts(&[
        ("Hold-to-talk", hook_logic::preset_vks(preset_id(&cfg.shortcut_preset), cfg.fn_vk, &cfg.custom_shortcut_vks)),
        ("History", cfg.history_shortcut_vks.clone()),
        ("Undo", cfg.undo_shortcut_vks.clone()),
        ("Pause", cfg.pause_shortcut_vks.clone()),
    ])
}

fn build_shortcuts_page(hwnd: HWND) {
    let Some(cfg) = dash_cfg() else { return };
    dash_heading(hwnd, "Hold-to-talk", 272, 98, 300);
    dash_label(hwnd, &chord_label(&cfg), 580, 98, 280, 26, 0, false);
    dash_btn(hwnd, ID_D_CHANGE_BASE, "Change…", 872, 92, 152, true, false);
    let presets = ["ctrl_win", "ctrl_fn", "right_ctrl", "capslock", "ctrl_alt", "custom"];
    for (i, preset) in presets.iter().enumerate() {
        dash_btn(
            hwnd, ID_D_PRESET_BASE + i, preset_label(preset),
            272 + (i % 3) as i32 * 256, 136 + (i / 3) as i32 * 48, 248,
            false, cfg.shortcut_preset == *preset,
        );
    }
    dash_label(
        hwnd,
        "Double-tap the shortcut for hands-free lock (press again to finish). Esc cancels a recording. \
         Plain typing keys are never swallowed; only the chord keys that would trigger OS actions are, \
         and always as a matched down/up pair.",
        272, 240, 752, 66, 0, true,
    );
    dash_btn(hwnd, ID_D_TEST_FN, "Test Fn key…", 272, 314, 220, false, false);
    dash_label(
        hwnd,
        if cfg.fn_vk == 0 {
            "Fn not detected yet — many laptop Fn keys never reach Windows. Test it here."
        } else {
            "Fn key detected — Ctrl+Fn preset is available."
        },
        504, 322, 520, 22, 0, true,
    );
    // Helper chords.
    dash_heading(hwnd, "Helper shortcuts", 272, 410, 300);
    let rows = [
        ("History", vks_label(&cfg.history_shortcut_vks)),
        ("Undo last dictation", vks_label(&cfg.undo_shortcut_vks)),
        ("Pause / resume", vks_label(&cfg.pause_shortcut_vks)),
    ];
    for (i, (name, chord)) in rows.iter().enumerate() {
        let y = 444 + i as i32 * 44;
        dash_label(hwnd, name, 272, y + 6, 280, 22, 0, false);
        dash_label(hwnd, chord, 580, y + 6, 280, 22, 0, true);
        dash_btn(hwnd, ID_D_CHANGE_BASE + 1 + i, "Change…", 872, y, 152, false, false);
    }
    // Safety + conflicts + reset.
    dash_heading(hwnd, "Safety", 272, 572, 200);
    let warnings = shortcut_conflict_warnings(&cfg);
    let safety = if warnings.is_empty() {
        "Panic: Ctrl+Alt+Shift+Esc instantly disables the keyboard hook and releases all modifiers. \
         Recorder times out after 10 s (Esc aborts). No conflicts detected."
            .to_string()
    } else {
        format!("⚠ {}", warnings.join("  "))
    };
    dash_label(hwnd, &safety, 272, 602, 560, 66, 0, warnings.is_empty());
    dash_btn(hwnd, ID_D_RESET_KEYS, "Reset defaults", 872, 602, 152, false, false);
    dash_label(hwnd, "", 272, 668, 752, 22, ID_D_STATUS, true);
}

fn build_settings_page(hwnd: HWND) {
    let Some(cfg) = dash_cfg() else { return };
    dash_heading(hwnd, "Behaviour", 272, 98, 300);
    for (i, (key, label)) in CHECKBOXES.iter().enumerate() {
        let chk = make_child_ex(
            hwnd, "BUTTON", label, WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
            272 + (i % 2) as i32 * 384, 132 + (i / 2) as i32 * 40, 376, 30,
            ID_D_CHK_BASE + i, "Segoe UI Variable Text", 10, 400,
        );
        unsafe {
            SendMessageW(chk, BM_SETCHECK, WPARAM(if checkbox_value(&cfg, key) { 1 } else { 0 }), LPARAM(0));
        }
    }
    dash_heading(hwnd, "Microphone & models", 272, 440, 400);
    dash_label(hwnd, "Microphone", 272, 478, 120, 22, 0, true);
    let combo = make_child_ex(
        hwnd, "COMBOBOX", "", WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32),
        400, 472, 624, 220, ID_D_MIC_COMBO, "Segoe UI Variable Text", 10, 400,
    );
    unsafe {
        SendMessageW(combo, CB_ADDSTRING, WPARAM(0), LPARAM(wide("Default microphone").as_ptr() as isize));
        let devices = audio::list_input_devices();
        for name in &devices {
            SendMessageW(combo, CB_ADDSTRING, WPARAM(0), LPARAM(wide(name).as_ptr() as isize));
        }
        let sel = devices.iter().position(|d| d == &cfg.mic_device).map(|i| i + 1).unwrap_or(0);
        SendMessageW(combo, CB_SETCURSEL, WPARAM(sel), LPARAM(0));
    }
    dash_label(hwnd, "Preload at startup", 272, 522, 180, 22, 0, true);
    dash_btn(hwnd, ID_D_PRELOAD, &format!("Preload: {} (cycle)", cfg.preload), 460, 516, 220, false, false);
    dash_label(hwnd, "takes effect on next start", 692, 522, 332, 22, 0, true);
    for (i, label) in ["Transcribe file…", "Backup settings", "Restore backup", "Export history", "Config JSON", "Onboarding"]
        .iter()
        .enumerate()
    {
        dash_btn(hwnd, ID_D_ACT_BASE + i, label, 272 + (i % 3) as i32 * 256, 600 + (i / 3) as i32 * 44, 248, false, false);
    }
    dash_btn(hwnd, ID_D_AI_OPEN, "AI Polish settings ✨ →", 776, 552, 248, false, false);
    dash_label(hwnd, "", 272, 560, 490, 22, ID_D_STATUS, true);
}

// ---------- AI Polish page (v0.5) ----------

const ID_D_AI_PROVIDER: usize = 800;
const ID_D_AI_BASE: usize = 801;
const ID_D_AI_MODEL: usize = 802;
const ID_D_AI_FETCH: usize = 803;
const ID_D_AI_MODELS: usize = 804;
const ID_D_AI_KEY: usize = 805;
const ID_D_AI_SAVE: usize = 806;
const ID_D_AI_CLEAR_KEY: usize = 807;
const ID_D_AI_TEST: usize = 808;
const ID_D_AI_DETECT: usize = 809;
const ID_D_AI_DETECTED: usize = 810;
const ID_D_AI_USE_DETECTED: usize = 811;
const ID_D_AI_ENABLE: usize = 812;
const ID_D_AI_DISABLE: usize = 813;
const ID_D_AI_TIMEOUT: usize = 814;
const ID_D_AI_OPEN: usize = 815;

fn ai_settings_from_cfg(cfg: &config::Config) -> ai::AiSettings {
    ai::AiSettings {
        provider: cfg.ai_provider.clone(),
        base_url: cfg.ai_base_url.clone(),
        model: cfg.ai_model.clone(),
        api_key: config::ai_api_key(cfg).unwrap_or_default(),
        timeout_secs: cfg.ai_timeout_secs,
    }
}

fn combo_sel(hwnd: HWND, id: usize) -> i32 {
    unsafe {
        GetDlgItem(hwnd, id as i32)
            .map(|c| SendMessageW(c, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0 as i32)
            .unwrap_or(-1)
    }
}

fn ai_edit_text(hwnd: HWND, id: usize) -> String {
    unsafe {
        GetDlgItem(hwnd, id as i32)
            .map(|e| get_text(e, 4096))
            .unwrap_or_default()
    }
}

fn set_edit_text(hwnd: HWND, id: usize, text: &str) {
    unsafe {
        if let Ok(e) = GetDlgItem(hwnd, id as i32) {
            set_text(e, text);
        }
    }
}

fn dash_combo(hwnd: HWND, id: usize, items: &[String], sel: usize, x: i32, y: i32, w: i32) {
    let combo = make_child_ex(
        hwnd, "COMBOBOX", "", WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32),
        x, y, w, 260, id, "Segoe UI Variable Text", 10, 400,
    );
    unsafe {
        for item in items {
            SendMessageW(combo, CB_ADDSTRING, WPARAM(0), LPARAM(wide(item).as_ptr() as isize));
        }
        if !items.is_empty() {
            SendMessageW(combo, CB_SETCURSEL, WPARAM(sel.min(items.len() - 1)), LPARAM(0));
        }
    }
}

/// Read the AI page fields into config and save. A non-empty key field
/// is DPAPI-encrypted here and cleared; it is never logged or shown.
fn save_ai_from_page(hwnd: HWND) -> Result<String, String> {
    let sel = combo_sel(hwnd, ID_D_AI_PROVIDER);
    let preset = ai::PRESETS
        .get(sel.max(0) as usize)
        .copied()
        .unwrap_or(ai::PRESETS[0]);
    let base = ai_edit_text(hwnd, ID_D_AI_BASE).trim().to_string();
    let model = ai_edit_text(hwnd, ID_D_AI_MODEL).trim().to_string();
    let timeout: u64 = ai_edit_text(hwnd, ID_D_AI_TIMEOUT)
        .trim()
        .parse()
        .unwrap_or(0);
    let key = ai_edit_text(hwnd, ID_D_AI_KEY);
    let mut guard = STATE.lock().unwrap();
    let Some(state) = guard.as_mut() else {
        return Err("app state unavailable".into());
    };
    state.cfg.ai_provider = preset.id.to_string();
    state.cfg.ai_base_url = if base.is_empty() {
        preset.base_url.to_string()
    } else {
        base
    };
    state.cfg.ai_model = model;
    state.cfg.ai_timeout_secs = timeout;
    let mut note = String::new();
    if !key.trim().is_empty() {
        config::set_ai_api_key(&mut state.cfg, &key)?;
        note = " · API key saved (DPAPI-encrypted)".into();
    }
    config::save(&state.cfg);
    drop(guard);
    set_edit_text(hwnd, ID_D_AI_KEY, "");
    Ok(format!("✓ AI settings saved: {}{note}", preset.label))
}

fn ai_spawn<F>(work: F)
where
    F: FnOnce() -> (String, bool) + Send + 'static,
{
    let ui_tx = STATE
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|s| s.ui_tx.clone());
    std::thread::spawn(move || {
        let (msg, rebuild) = work();
        if let Some(tx) = ui_tx {
            let _ = tx.send(UiEvent::AiStatus { msg, rebuild });
            notify_ui();
        }
    });
}

fn build_ai_page(hwnd: HWND) {
    let Some(cfg) = dash_cfg() else { return };
    let preset = ai::preset(&cfg.ai_provider);
    let enabled = cfg.cleanup_mode == "ai_meaning";
    dash_heading(
        hwnd,
        if enabled {
            "AI Meaning ✨ is ON — Meaning rules + LLM polish"
        } else {
            "AI Meaning ✨ (opt-in, off by default)"
        },
        272, 98, 752,
    );
    let privacy = if preset.local {
        format!(
            "🔒 {} runs on this PC — fully offline. Nothing leaves your machine.",
            preset.label
        )
    } else {
        format!(
            "⚠ Cloud provider: dictated TEXT (never audio) is sent to {} with your own API key. \
             Meaning mode stays fully offline.",
            preset.label
        )
    };
    dash_label(hwnd, &privacy, 272, 126, 752, 36, 0, true);

    dash_label(hwnd, "Provider", 272, 170, 110, 22, 0, true);
    let items: Vec<String> = ai::PRESETS
        .iter()
        .map(|p| {
            if p.local {
                format!("Local · {} (offline)", p.label)
            } else {
                format!("Cloud · {}", p.label)
            }
        })
        .collect();
    let sel = ai::PRESETS.iter().position(|p| p.id == cfg.ai_provider).unwrap_or(0);
    dash_combo(hwnd, ID_D_AI_PROVIDER, &items, sel, 390, 164, 634);

    dash_label(hwnd, "Base URL", 272, 210, 110, 22, 0, true);
    dash_edit(hwnd, ID_D_AI_BASE, &cfg.ai_base_url, 390, 204, 634, 32, false);

    dash_label(hwnd, "Model", 272, 250, 110, 22, 0, true);
    dash_edit(hwnd, ID_D_AI_MODEL, &cfg.ai_model, 390, 244, 470, 32, false);
    dash_btn(hwnd, ID_D_AI_FETCH, "Fetch models", 872, 242, 152, false, false);

    dash_label(hwnd, "Models found", 272, 290, 110, 22, 0, true);
    let models = AI_MODELS.lock().unwrap().clone();
    if models.is_empty() {
        dash_combo(
            hwnd, ID_D_AI_MODELS,
            &["(click Fetch models / Detect local)".to_string()], 0, 390, 284, 634,
        );
    } else {
        let msel = models.iter().position(|m| m == &cfg.ai_model).unwrap_or(0);
        dash_combo(hwnd, ID_D_AI_MODELS, &models, msel, 390, 284, 634);
    }

    let key_label = if config::has_ai_api_key(&cfg) {
        "API key ✓ saved"
    } else {
        "API key"
    };
    dash_label(hwnd, key_label, 272, 330, 110, 22, 0, true);
    // Password-masked edit (ES_PASSWORD = 0x20).
    make_child_ex(
        hwnd, "EDIT", "",
        WS_BORDER | WINDOW_STYLE((ES_AUTOHSCROLL | 0x20) as u32),
        390, 324, 470, 32, ID_D_AI_KEY, "Segoe UI Variable Text", 10, 400,
    );
    dash_btn(hwnd, ID_D_AI_CLEAR_KEY, "Clear key", 872, 322, 152, false, false);

    dash_label(hwnd, "Timeout (s)", 272, 370, 110, 22, 0, true);
    dash_edit(
        hwnd, ID_D_AI_TIMEOUT, &cfg.ai_timeout_secs.to_string(),
        390, 364, 110, 32, false,
    );
    dash_label(hwnd, "0 = auto (20 local / 8 cloud)", 512, 370, 300, 22, 0, true);
    dash_btn(hwnd, ID_D_AI_TEST, "Test connection", 872, 362, 152, false, false);

    dash_btn(hwnd, ID_D_AI_DETECT, "🔍 Detect local providers", 272, 406, 260, false, false);
    let detected = AI_DETECTED.lock().unwrap().clone();
    let det_items: Vec<String> = if detected.is_empty() {
        vec!["(none detected yet — click Detect)".to_string()]
    } else {
        detected
            .iter()
            .map(|d| {
                if d.models.is_empty() {
                    format!("{} — running, no models", d.label)
                } else {
                    format!("{} — {}", d.label, d.models.join(", "))
                }
            })
            .collect()
    };
    dash_combo(hwnd, ID_D_AI_DETECTED, &det_items, 0, 544, 406, 320);
    dash_btn(hwnd, ID_D_AI_USE_DETECTED, "Use selected", 872, 406, 152, false, false);

    dash_btn(hwnd, ID_D_AI_SAVE, "Save AI settings", 272, 452, 240, true, false);
    dash_btn(
        hwnd, ID_D_AI_ENABLE,
        if enabled { "✨ AI Meaning is ON" } else { "Enable AI Meaning" },
        524, 452, 240, false, enabled,
    );
    dash_btn(hwnd, ID_D_AI_DISABLE, "Use Meaning (offline)", 776, 452, 248, false, !enabled);

    let mut help = format!(
        "{}\nModels: {}\n",
        preset.key_hint, preset.model_hints
    );
    if preset.id == "ollama" {
        help.push_str(
            "Recommended: ollama pull qwen3:4b  (2.5 GB, multilingual incl. Sinhala). \
             Sinhala quality varies by model; English/Singlish are strong. \
             TinyDictation never downloads models without you asking.\n",
        );
    }
    help.push_str(
        "How it works: Meaning rules run first, then the LLM fixes mishearings in the \
         same language/script. On any error/timeout the Meaning result is inserted \
         unchanged (pill says \"AI polish skipped\"). Keys are DPAPI-encrypted for \
         this Windows user and never logged.",
    );
    dash_label(hwnd, &help, 272, 500, 752, 150, 0, true);
    let last = AI_LAST_STATUS.lock().unwrap().clone();
    dash_label(hwnd, &last, 272, 664, 752, 22, ID_D_STATUS, true);
}


fn build_about_page(hwnd: HWND) {
    dash_heading(hwnd, "TinyDictation 0.5.1", 272, 98, 752);
    dash_label(
        hwnd,
        "Offline voice dictation for සිංහල + English. No account, no telemetry; audio is never stored. AI Meaning polish is opt-in (AI Polish page): local providers stay fully offline; cloud providers receive dictated text only, with your own API key.",
        272, 130, 752, 44, 0, true,
    );
    let notices = ["THIRD_PARTY_NOTICES.md", "docs/THIRD_PARTY_NOTICES.md", "NOTICE", "docs/NOTICE.md"]
        .iter()
        .find_map(|rel| std::fs::read_to_string(config::base_dir().join(rel)).ok());
    let text = match notices {
        Some(n) => format!(
            "TinyDictation is open source under the Apache License 2.0.\n\
             Speech recognition: TinyASR (Telegram), Apache-2.0.\n\n{n}"
        ),
        None => "TinyDictation is open source under the Apache License 2.0.\n\
                 Speech recognition: TinyASR (Telegram), Apache-2.0.\n\n\
                 Third-party notices will be listed here (THIRD_PARTY_NOTICES.md)."
            .to_string(),
    };
    let edit = dash_edit(hwnd, ID_D_HIST_DETAIL, &text, 272, 184, 752, 470, true);
    unsafe {
        SendMessageW(edit, 0x00CF /* EM_SETREADONLY */, WPARAM(1), LPARAM(0));
    }
}

unsafe fn dash_paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rect = RECT::default();
    let _ = GetClientRect(hwnd, &mut rect);
    let bg = CreateSolidBrush(COL_BG);
    FillRect(hdc, &rect, bg);
    let _ = DeleteObject(HGDIOBJ(bg.0));
    // Sidebar.
    let sidebar = RECT { left: 0, top: 0, right: scaled(216), bottom: rect.bottom };
    let brush = CreateSolidBrush(COL_SIDEBAR);
    FillRect(hdc, &sidebar, brush);
    let _ = DeleteObject(HGDIOBJ(brush.0));
    // Logo: accent rounded square with white sound bars.
    let logo_brush = CreateSolidBrush(COL_ACCENT_DARK);
    let pen = CreatePen(PS_SOLID, 1, COL_ACCENT_DARK);
    let old_brush = SelectObject(hdc, HGDIOBJ(logo_brush.0));
    let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
    let _ = RoundRect(hdc, scaled(20), scaled(24), scaled(64), scaled(68), scaled(12), scaled(12));
    let white = CreateSolidBrush(COLORREF(0x00ffffff));
    SelectObject(hdc, HGDIOBJ(white.0));
    for (i, h) in [10, 20, 28, 20, 10].iter().enumerate() {
        let x = scaled(28 + i as i32 * 6);
        let mid = scaled(46);
        let bar = RECT { left: x, top: mid - scaled(*h) / 2, right: x + scaled(3), bottom: mid + scaled(*h) / 2 };
        FillRect(hdc, &bar, white);
    }
    let _ = DeleteObject(HGDIOBJ(white.0));
    SelectObject(hdc, old_brush);
    SelectObject(hdc, old_pen);
    let _ = DeleteObject(HGDIOBJ(logo_brush.0));
    let _ = DeleteObject(HGDIOBJ(pen.0));
    // Sidebar title + page header.
    SetBkMode(hdc, TRANSPARENT);
    let title_font = make_font("Segoe UI Variable Display", 16, 700);
    let old_font = SelectObject(hdc, HGDIOBJ(title_font.0));
    SetTextColor(hdc, COL_TEXT);
    let title: Vec<u16> = "TinyDictation".encode_utf16().collect();
    let _ = TextOutW(hdc, scaled(76), scaled(30), &title);
    let sub_font = make_font("Segoe UI Variable Text", 9, 400);
    SelectObject(hdc, HGDIOBJ(sub_font.0));
    SetTextColor(hdc, COL_MUTED);
    let sub: Vec<u16> = "offline · සිංහල + English".encode_utf16().collect();
    let _ = TextOutW(hdc, scaled(76), scaled(56), &sub);
    let page = DASH_PAGE.load(Ordering::SeqCst);
    let head_font = make_font("Segoe UI Variable Display", 20, 700);
    SelectObject(hdc, HGDIOBJ(head_font.0));
    SetTextColor(hdc, COL_TEXT);
    let head: Vec<u16> = DASH_PAGES[page as usize].encode_utf16().collect();
    let _ = TextOutW(hdc, scaled(248), scaled(28), &head);
    // Cards.
    for (x, y, w, h) in dash_cards(page) {
        let card_brush = CreateSolidBrush(COL_CARD);
        let card_pen = CreatePen(PS_SOLID, 1, COL_BORDER);
        let ob = SelectObject(hdc, HGDIOBJ(card_brush.0));
        let op = SelectObject(hdc, HGDIOBJ(card_pen.0));
        let _ = RoundRect(
            hdc, scaled(x), scaled(y), scaled(x + w), scaled(y + h), scaled(16), scaled(16),
        );
        SelectObject(hdc, ob);
        SelectObject(hdc, op);
        let _ = DeleteObject(HGDIOBJ(card_brush.0));
        let _ = DeleteObject(HGDIOBJ(card_pen.0));
    }
    SelectObject(hdc, old_font);
    let _ = DeleteObject(HGDIOBJ(title_font.0));
    let _ = DeleteObject(HGDIOBJ(sub_font.0));
    let _ = DeleteObject(HGDIOBJ(head_font.0));
    let _ = EndPaint(hwnd, &ps);
}

unsafe fn dash_draw_button(dis: &DRAWITEMSTRUCT) {
    let id = dis.CtlID as usize;
    let selected = DASH_SELECTED.lock().unwrap().contains(&id);
    let primary = DASH_PRIMARY.lock().unwrap().contains(&id);
    let hot = DASH_HOT.load(Ordering::SeqCst) as usize == id;
    let pressed = dis.itemState.0 & ODS_SELECTED.0 != 0;
    let (fill, text_color) = if selected || primary {
        (COL_ACCENT_DARK, COL_TEXT)
    } else if hot || pressed {
        (COL_CARD_HOVER, COL_TEXT)
    } else if id >= ID_NAV_BASE && id < ID_NAV_BASE + 8 {
        (COL_SIDEBAR, COL_MUTED)
    } else {
        (COL_CARD, COL_TEXT)
    };
    let brush = CreateSolidBrush(fill);
    let pen = CreatePen(PS_SOLID, 1, if selected || primary { COL_ACCENT } else { COL_BORDER });
    let ob = SelectObject(dis.hDC, HGDIOBJ(brush.0));
    let op = SelectObject(dis.hDC, HGDIOBJ(pen.0));
    let r = dis.rcItem;
    let _ = RoundRect(dis.hDC, r.left, r.top, r.right, r.bottom, scaled(10), scaled(10));
    SelectObject(dis.hDC, ob);
    SelectObject(dis.hDC, op);
    let _ = DeleteObject(HGDIOBJ(brush.0));
    let _ = DeleteObject(HGDIOBJ(pen.0));
    // Accent bar for the active nav item.
    if selected && id >= ID_NAV_BASE && id < ID_NAV_BASE + 8 {
        let bar_brush = CreateSolidBrush(COL_ACCENT);
        let bar = RECT { left: r.left + scaled(2), top: r.top + scaled(8), right: r.left + scaled(5), bottom: r.bottom - scaled(8) };
        FillRect(dis.hDC, &bar, bar_brush);
        let _ = DeleteObject(HGDIOBJ(bar_brush.0));
    }
    let mut buf = [0u16; 128];
    let n = GetWindowTextW(dis.hwndItem, &mut buf);
    let font = SendMessageW(dis.hwndItem, WM_GETFONT, WPARAM(0), LPARAM(0)).0;
    let old_font = if font != 0 {
        SelectObject(dis.hDC, HGDIOBJ(font as *mut _))
    } else {
        HGDIOBJ::default()
    };
    SetBkMode(dis.hDC, TRANSPARENT);
    SetTextColor(dis.hDC, text_color);
    let mut text_rect = r;
    if id >= ID_NAV_BASE && id < ID_NAV_BASE + 8 {
        text_rect.left += scaled(16);
        let _ = DrawTextW(dis.hDC, &mut buf[..n.max(0) as usize], &mut text_rect,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER);
    } else {
        let _ = DrawTextW(dis.hDC, &mut buf[..n.max(0) as usize], &mut text_rect,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER);
    }
    if font != 0 {
        SelectObject(dis.hDC, old_font);
    }
    if dis.itemState.0 & ODS_FOCUS.0 != 0 {
        let focus_pen = CreatePen(PS_SOLID, 1, COL_ACCENT);
        let ob2 = SelectObject(dis.hDC, GetStockObject(NULL_BRUSH));
        let op2 = SelectObject(dis.hDC, HGDIOBJ(focus_pen.0));
        let _ = RoundRect(
            dis.hDC,
            r.left + scaled(3), r.top + scaled(3),
            r.right - scaled(3), r.bottom - scaled(3),
            scaled(8), scaled(8),
        );
        SelectObject(dis.hDC, ob2);
        SelectObject(dis.hDC, op2);
        let _ = DeleteObject(HGDIOBJ(focus_pen.0));
    }
}

fn dash_capture_update(hwnd: HWND, aborted: bool) {
    if aborted {
        dash_status(hwnd, "Shortcut recording cancelled (Esc or 10 s timeout). Nothing changed.");
        return;
    }
    let mode = CAPTURE_MODE.load(Ordering::SeqCst);
    let captured = CAPTURED.lock().unwrap().clone();
    let desc = captured
        .iter()
        .map(|(vk, scan, down)| {
            format!("{} vk=0x{vk:02X} scan=0x{scan:02X} {}", vk_name(*vk), if *down { "↓" } else { "↑" })
        })
        .collect::<Vec<_>>()
        .join("  ");
    if mode == 2 {
        let candidate = captured
            .iter()
            .find(|(vk, _, down)| {
                *down && ![0x11, 0xA2, 0xA3, 0x12, 0xA4, 0xA5, 0x10, 0xA0, 0xA1, 0x5B, 0x5C].contains(vk)
            })
            .map(|(vk, _, _)| *vk);
        match candidate {
            Some(vk) => {
                if !confirm(
                    hwnd,
                    &format!(
                        "Use {} (0x{vk:02X}) as your Fn key and switch hold-to-talk to Ctrl+Fn?",
                        vk_name(vk)
                    ),
                ) {
                    end_capture("fn candidate declined");
                    rebuild_dashboard(hwnd);
                    dash_status(hwnd, "Fn test: candidate declined, nothing changed.");
                    return;
                }
                with_cfg(|cfg| {
                    cfg.fn_vk = vk;
                    cfg.shortcut_preset = "ctrl_fn".into();
                });
                end_capture("fn detected");
                rebuild_dashboard(hwnd);
                dash_status(hwnd, &format!("✓ Fn reaches Windows as {} (0x{vk:02X}) — Ctrl+Fn is now your shortcut.", vk_name(vk)));
            }
            None => dash_status(
                hwnd,
                &format!("Fn test — keys seen: {desc}  → press Fn alone, then Ctrl+Fn. If nothing appears, Fn is firmware-only on this laptop. (Esc / 10 s to stop)"),
            ),
        }
        return;
    }
    if mode != 1 {
        return;
    }
    // Chord = largest set of keys held together; finish on all-release.
    let mut held: Vec<u32> = Vec::new();
    let mut chord: Vec<u32> = Vec::new();
    for (vk, _, down) in &captured {
        if *down {
            if !held.contains(vk) {
                held.push(*vk);
            }
            if held.len() > chord.len() {
                chord = held.clone();
            }
        } else {
            held.retain(|v| v != vk);
        }
    }
    if !held.is_empty() || chord.is_empty() {
        dash_status(hwnd, &format!("Recording… hold the chord, then release all keys. Seen: {desc}"));
        return;
    }
    let normalized: Vec<u32> = chord.iter().map(|v| normalize_vk(*v)).collect();
    let target = CAPTURE_TARGET.load(Ordering::SeqCst);
    let has_modifier = normalized.iter().any(|v| hook_logic::is_modifier(*v));
    let valid = if target == 0 {
        normalized.len() >= 2 || (normalized.len() == 1 && has_modifier)
    } else {
        normalized.len() >= 2 && has_modifier && normalized.iter().any(|v| !hook_logic::is_modifier(*v))
    };
    end_capture("shortcut recorded");
    if !valid {
        rebuild_dashboard(hwnd);
        dash_status(hwnd, "⚠ That chord is not safe (helper shortcuts need a modifier + a key; hold-to-talk needs 2 keys or one modifier). Nothing changed.");
        return;
    }
    with_cfg(|cfg| match target {
        1 => cfg.history_shortcut_vks = normalized.clone(),
        2 => cfg.undo_shortcut_vks = normalized.clone(),
        3 => cfg.pause_shortcut_vks = normalized.clone(),
        _ => {
            cfg.custom_shortcut_vks = normalized.clone();
            cfg.shortcut_preset = "custom".into();
        }
    });
    rebuild_dashboard(hwnd);
    let warnings = dash_cfg().map(|c| shortcut_conflict_warnings(&c)).unwrap_or_default();
    dash_status(
        hwnd,
        &format!(
            "✓ Shortcut saved: {}{}",
            vks_label(&normalized),
            if warnings.is_empty() { String::new() } else { format!("  ⚠ {}", warnings.join(" ")) }
        ),
    );
}

unsafe extern "system" fn dashboard_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            dash_paint(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_DRAWITEM => {
            let dis = &*(lparam.0 as *const DRAWITEMSTRUCT);
            dash_draw_button(dis);
            LRESULT(1)
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
            let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut _);
            let id = GetDlgCtrlID(HWND(lparam.0 as *mut _)) as usize;
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(
                hdc,
                if DASH_MUTED.lock().unwrap().contains(&id) { COL_MUTED } else { COL_TEXT },
            );
            LRESULT(GetStockObject(NULL_BRUSH).0 as isize)
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut _);
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COL_TEXT);
            // Leak one brush per call would grow; use a cached static.
            static EDIT_BRUSH: AtomicIsize = AtomicIsize::new(0);
            let mut brush = EDIT_BRUSH.load(Ordering::SeqCst);
            if brush == 0 {
                brush = CreateSolidBrush(COLORREF(0x00241b14)).0 as isize; // #141b24
                EDIT_BRUSH.store(brush, Ordering::SeqCst);
            }
            LRESULT(brush)
        }
        WM_TIMER if wparam.0 == TIMER_DASH => {
            if !IsWindowVisible(hwnd).as_bool() {
                return LRESULT(0);
            }
            // Hover tracking for owner-drawn buttons.
            let mut pt = windows::Win32::Foundation::POINT::default();
            let _ = GetCursorPos(&mut pt);
            let over = WindowFromPoint(pt);
            let hot = if over.0.is_null() { 0 } else { GetDlgCtrlID(over).max(0) as u32 };
            let prev = DASH_HOT.swap(hot, Ordering::SeqCst);
            if prev != hot {
                for id in [prev, hot] {
                    if id != 0 {
                        if let Ok(btn) = GetDlgItem(hwnd, id as i32) {
                            let _ = InvalidateRect(btn, None, false);
                        }
                    }
                }
            }
            // Live mic level on Home.
            if DASH_PAGE.load(Ordering::SeqCst) == 0 {
                if let Ok(label) = GetDlgItem(hwnd, ID_D_MIC_LEVEL as i32) {
                    let level = STATE
                        .lock()
                        .unwrap()
                        .as_ref()
                        .and_then(|s| s.levels.back().copied())
                        .unwrap_or(0.0);
                    let filled = (level.clamp(0.0, 1.0) * 10.0).round() as usize;
                    let bars: String = (0..10).map(|i| if i < filled { '▮' } else { '▯' }).collect();
                    let text = format!("Mic level {bars} {:.0}%", level * 100.0);
                    if get_text(label, 128) != text {
                        set_text(label, &text);
                    }
                }
            }
            LRESULT(0)
        }
        WM_CAPTURE_UPDATE => {
            dash_capture_update(hwnd, wparam.0 == usize::MAX);
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xffff;
            let notify = (wparam.0 >> 16) & 0xffff;
            dash_command(hwnd, id, notify);
            LRESULT(0)
        }
        WM_CLOSE => {
            // Close minimises to tray; the app keeps dictating.
            end_capture("dashboard closed");
            let _ = ShowWindow(hwnd, SW_HIDE);
            static TOLD_TRAY: AtomicBool = AtomicBool::new(false);
            if !TOLD_TRAY.swap(true, Ordering::SeqCst) {
                pill_message("TinyDictation keeps running in the tray — right-click its icon to quit");
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            DASH_HWND.store(0, Ordering::SeqCst);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn page_is_dict_or_snippets(_hwnd: HWND) -> bool {
    matches!(DASH_PAGE.load(Ordering::SeqCst), 2 | 3)
}

fn confirm(hwnd: HWND, text: &str) -> bool {
    unsafe {
        MessageBoxW(
            hwnd,
            PCWSTR(wide(text).as_ptr()),
            PCWSTR(wide("TinyDictation").as_ptr()),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        )
        .0 == 6 // IDYES
    }
}

fn dash_command(hwnd: HWND, id: usize, notify: usize) {
    if id == 1 && (page_is_dict_or_snippets(hwnd)) {
        // Enter in an edit box = Add.
        dash_command(hwnd, ID_D_ADD, 0);
        return;
    }
    if id == 2 {
        // Esc: back to tray.
        end_capture("dashboard Esc");
        unsafe { let _ = ShowWindow(hwnd, SW_HIDE); }
        return;
    }
    let page = DASH_PAGE.load(Ordering::SeqCst);
    unsafe {
        match id {
            x if (ID_NAV_BASE..ID_NAV_BASE + 8).contains(&x) => {
                end_capture("page change");
                DASH_PAGE.store((x - ID_NAV_BASE) as u8, Ordering::SeqCst);
                rebuild_dashboard(hwnd);
            }
            x if (ID_D_LANG_BASE..ID_D_LANG_BASE + 3).contains(&x) => {
                let lang = ["si", "en", "auto"][x - ID_D_LANG_BASE];
                with_cfg(|cfg| {
                    cfg.language = lang.to_string();
                    cfg.auto_language = lang == "auto";
                });
                rebuild_dashboard(hwnd);
            }
            x if (ID_D_MODE_BASE..ID_D_MODE_BASE + 4).contains(&x) => {
                let mode = ["raw", "clean", "meaning", "ai_meaning"][x - ID_D_MODE_BASE];
                with_cfg(|cfg| cfg.cleanup_mode = mode.to_string());
                rebuild_dashboard(hwnd);
            }
            x if (ID_D_OUT_BASE..ID_D_OUT_BASE + 2).contains(&x) => {
                let out = ["native", "singlish"][x - ID_D_OUT_BASE];
                with_cfg(|cfg| cfg.output_mode = out.to_string());
                rebuild_dashboard(hwnd);
            }
            ID_D_MIC_TEST => {
                dash_status(hwnd, "Listening… say something");
                if let Ok(btn) = GetDlgItem(hwnd, ID_D_MIC_TEST as i32) {
                    let _ = EnableWindow(btn, false);
                }
                let (gain, whisper, device) = STATE
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|s| (s.cfg.mic_gain, s.cfg.whisper_mode, s.cfg.mic_device.clone()))
                    .unwrap_or((1.0, false, String::new()));
                std::thread::spawn(move || {
                    let msg = match audio::start(gain, whisper, &device) {
                        Ok(mic) => {
                            let mut peak = 0f32;
                            let until = Instant::now() + Duration::from_secs(2);
                            while Instant::now() < until {
                                while let Ok(level) = mic.level_rx.try_recv() {
                                    peak = peak.max(level);
                                }
                                std::thread::sleep(Duration::from_millis(30));
                            }
                            if peak > 0.02 {
                                format!("✓ Mic works (peak {:.0}%).", peak * 100.0)
                            } else {
                                "⚠ Very quiet — check the mic / enable Whisper mode.".into()
                            }
                        }
                        Err(e) => format!("⚠ {e}"),
                    };
                    let dash = DASH_HWND.load(Ordering::SeqCst);
                    if dash != 0 {
                        // Status label, not the level meter (timer
                        // rewrites the meter every 120 ms).
                        dash_status(HWND(dash as *mut _), &msg);
                        if let Ok(btn) = GetDlgItem(HWND(dash as *mut _), ID_D_MIC_TEST as i32) {
                            let _ = EnableWindow(btn, true);
                        }
                    }
                });
            }
            ID_D_RECENT if notify == LBN_DBLCLK as usize => {
                DASH_PAGE.store(1, Ordering::SeqCst);
                rebuild_dashboard(hwnd);
            }
            // History page.
            ID_D_HIST_LIST if notify == LBN_SELCHANGE as usize => show_dash_history_detail(hwnd),
            ID_D_HIST_SEARCH if notify == EN_CHANGE as usize => refresh_dash_history(hwnd),
            x if (ID_D_HIST_BASE..ID_D_HIST_BASE + 5).contains(&x) => {
                match x - ID_D_HIST_BASE {
                    0 => {
                        if let Ok(detail) = GetDlgItem(hwnd, ID_D_HIST_DETAIL as i32) {
                            let _ = insert::copy_to_clipboard(&get_text(detail, 65_536));
                            dash_status(hwnd, "Copied to clipboard.");
                        }
                    }
                    1 => {
                        if let Ok(detail) = GetDlgItem(hwnd, ID_D_HIST_DETAIL as i32) {
                            let text = get_text(detail, 65_536);
                            let prev = PREV_FOREGROUND.load(Ordering::SeqCst);
                            let _ = ShowWindow(hwnd, SW_HIDE);
                            std::thread::spawn(move || {
                                std::thread::sleep(Duration::from_millis(200));
                                unsafe {
                                    if prev != 0 {
                                        let _ = SetForegroundWindow(HWND(prev as *mut _));
                                        std::thread::sleep(Duration::from_millis(150));
                                    }
                                }
                                let method = STATE.lock().unwrap().as_ref()
                                    .map(|s| s.cfg.insert_method.clone())
                                    .unwrap_or_else(|| "paste".into());
                                let _ = insert::insert_text(&text, &method);
                            });
                        }
                    }
                    2 => {
                        if let (Some(idx), Ok(detail)) =
                            (dash_history_selected(hwnd), GetDlgItem(hwnd, ID_D_HIST_DETAIL as i32))
                        {
                            let edited = get_text(detail, 65_536);
                            let hist = config::load_history();
                            if let Some(entry) = hist.get(idx) {
                                let learned = learn_from_edit(&entry.text, &edited);
                                config::update_history_text(idx, &edited);
                                refresh_dash_history(hwnd);
                                dash_status(hwnd, &format!("Saved edit{}", if learned > 0 {
                                    format!(" · learned {learned} correction(s)")
                                } else { String::new() }));
                            }
                        }
                    }
                    3 => {
                        if let Some(idx) = dash_history_selected(hwnd) {
                            if !confirm(hwnd, "Delete this dictation from History?") {
                                return;
                            }
                            config::remove_history_at(idx);
                            refresh_dash_history(hwnd);
                            dash_status(hwnd, "Deleted.");
                        }
                    }
                    _ => {
                        let path = config::base_dir().join("data").join("history-export.txt");
                        match config::export_history_txt(&path) {
                            Ok(()) => open_path(&path),
                            Err(e) => dash_status(hwnd, &format!("Export failed: {e}")),
                        }
                    }
                }
            }
            // Dictionary / Snippets pages.
            ID_D_LIST if notify == LBN_SELCHANGE as usize => {
                if let Ok(list) = GetDlgItem(hwnd, ID_D_LIST as i32) {
                    let sel = SendMessageW(list, LB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
                    if sel >= 0 {
                        if let Some(key) = DASH_KEYS.lock().unwrap().get(sel as usize).cloned() {
                            if let Some(cfg) = dash_cfg() {
                                let value = if page == 2 {
                                    cfg.dictionary.get(&key).cloned().unwrap_or_default()
                                } else {
                                    cfg.snippets.get(&key).cloned().unwrap_or_default()
                                };
                                if let Ok(a) = GetDlgItem(hwnd, ID_D_EDIT_A as i32) { set_text(a, &key); }
                                if let Ok(b) = GetDlgItem(hwnd, ID_D_EDIT_B as i32) { set_text(b, &value); }
                            }
                        }
                    }
                }
            }
            ID_D_VOCAB_LIST if notify == LBN_SELCHANGE as usize => {
                if let Ok(list) = GetDlgItem(hwnd, ID_D_VOCAB_LIST as i32) {
                    let sel = SendMessageW(list, LB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
                    if sel >= 0 {
                        if let Some(cfg) = dash_cfg() {
                            if let Some(word) = cfg.vocabulary.get(sel as usize) {
                                if let Ok(e) = GetDlgItem(hwnd, ID_D_VOCAB_EDIT as i32) {
                                    set_text(e, word);
                                }
                            }
                        }
                    }
                }
            }
            ID_D_ADD => {
                let a = GetDlgItem(hwnd, ID_D_EDIT_A as i32).map(|e| get_text(e, 1024)).unwrap_or_default();
                let b = GetDlgItem(hwnd, ID_D_EDIT_B as i32).map(|e| get_text(e, 4096)).unwrap_or_default();
                let (a, b) = (
                    if page == 2 { a.trim().to_lowercase() } else { a.trim().to_string() },
                    b.trim().to_string(),
                );
                let existed = dash_cfg()
                    .map(|c| {
                        if page == 2 { c.dictionary.contains_key(&a) } else { c.snippets.contains_key(&a) }
                    })
                    .unwrap_or(false);
                if a.is_empty() || b.is_empty() {
                    dash_status(hwnd, "⚠ Fill both boxes first.");
                } else {
                    with_cfg(|cfg| {
                        if page == 2 {
                            cfg.dictionary.insert(a.clone(), b.clone());
                            if !cfg.vocabulary.iter().any(|v| v == &b) {
                                cfg.vocabulary.push(b.clone());
                            }
                        } else {
                            cfg.snippets.insert(a.clone(), b.clone());
                        }
                    });
                    rebuild_dashboard(hwnd);
                    dash_status(hwnd, &format!("✓ {} “{a}” → “{b}”.", if existed { "Updated" } else { "Saved" }));
                }
            }
            ID_D_DELETE => {
                if let Ok(list) = GetDlgItem(hwnd, ID_D_LIST as i32) {
                    let sel = SendMessageW(list, LB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
                    if sel >= 0 {
                        if let Some(key) = DASH_KEYS.lock().unwrap().get(sel as usize).cloned() {
                            with_cfg(|cfg| {
                                if page == 2 { cfg.dictionary.remove(&key); }
                                else { cfg.snippets.remove(&key); }
                            });
                            rebuild_dashboard(hwnd);
                            dash_status(hwnd, &format!("Deleted “{key}”."));
                        }
                    }
                }
            }
            ID_D_VOCAB_ADD => {
                let word = GetDlgItem(hwnd, ID_D_VOCAB_EDIT as i32)
                    .map(|e| get_text(e, 1024)).unwrap_or_default().trim().to_string();
                if !word.is_empty() {
                    with_cfg(|cfg| {
                        if !cfg.vocabulary.iter().any(|v| v == &word) {
                            cfg.vocabulary.push(word.clone());
                        }
                    });
                    rebuild_dashboard(hwnd);
                    dash_status(hwnd, &format!("✓ Vocabulary: added “{word}”."));
                }
            }
            ID_D_VOCAB_DELETE => {
                if let Ok(list) = GetDlgItem(hwnd, ID_D_VOCAB_LIST as i32) {
                    let sel = SendMessageW(list, LB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
                    if sel >= 0 {
                        with_cfg(|cfg| {
                            if (sel as usize) < cfg.vocabulary.len() {
                                cfg.vocabulary.remove(sel as usize);
                            }
                        });
                        rebuild_dashboard(hwnd);
                        dash_status(hwnd, "Vocabulary word deleted.");
                    }
                }
            }
            // Shortcuts page.
            x if (ID_D_PRESET_BASE..ID_D_PRESET_BASE + 6).contains(&x) => {
                let preset = preset_name((x - ID_D_PRESET_BASE) as u8);
                let cfg_now = dash_cfg();
                if preset == "custom"
                    && cfg_now.as_ref().map(|c| c.custom_shortcut_vks.is_empty()).unwrap_or(true)
                {
                    dash_status(hwnd, "⚠ Record a custom chord first (Change… above).");
                    return;
                }
                if preset == "ctrl_fn"
                    && cfg_now.as_ref().map(|c| c.fn_vk == 0).unwrap_or(true)
                {
                    dash_status(hwnd, "⚠ Fn not detected yet — run Test Fn key… first.");
                    return;
                }
                with_cfg(|cfg| cfg.shortcut_preset = preset.to_string());
                rebuild_dashboard(hwnd);
                dash_status(hwnd, &format!("✓ Hold-to-talk: {}", preset_label(preset)));
            }
            x if (ID_D_CHANGE_BASE..ID_D_CHANGE_BASE + 4).contains(&x) => {
                let target = (x - ID_D_CHANGE_BASE) as u8;
                start_capture(1, target, hwnd);
                dash_status(hwnd, "Recording… hold the new chord, then release all keys. Esc aborts; 10 s timeout.");
            }
            ID_D_TEST_FN => {
                if CAPTURE_MODE.load(Ordering::SeqCst) == 2 {
                    end_capture("fn test stopped");
                    rebuild_dashboard(hwnd);
                } else {
                    start_capture(2, 0, hwnd);
                    dash_status(hwnd, "Fn test running: press Fn alone, then Ctrl+Fn. Esc or 10 s to stop. (Logged to data/debug.log)");
                }
            }
            ID_D_RESET_KEYS => {
                if !confirm(hwnd, "Reset all shortcuts to defaults?") {
                    return;
                }
                with_cfg(|cfg| {
                    cfg.shortcut_preset = "ctrl_win".into();
                    cfg.custom_shortcut_vks.clear();
                    cfg.history_shortcut_vks = vec![0x11, 0x12, 0x48];
                    cfg.undo_shortcut_vks = vec![0x11, 0x12, 0x5A];
                    cfg.pause_shortcut_vks = vec![0x11, 0x12, 0x50];
                });
                rebuild_dashboard(hwnd);
                dash_status(hwnd, "✓ Shortcuts reset: Ctrl+Win talk · Ctrl+Alt+H history · Ctrl+Alt+Z undo · Ctrl+Alt+P pause.");
            }
            // AI Polish page.
            ID_D_AI_OPEN => {
                DASH_PAGE.store(6, Ordering::SeqCst);
                rebuild_dashboard(hwnd);
            }
            ID_D_AI_PROVIDER if notify == CBN_SELCHANGE as usize => {
                let sel = combo_sel(hwnd, ID_D_AI_PROVIDER);
                if let Some(p) = ai::PRESETS.get(sel.max(0) as usize) {
                    set_edit_text(hwnd, ID_D_AI_BASE, p.base_url);
                    set_edit_text(hwnd, ID_D_AI_MODEL, p.default_model);
                    dash_status(hwnd, &format!(
                        "{} — {} · {} · Click Save AI settings.",
                        p.label,
                        if p.local { "fully offline" } else { "cloud: text (not audio) is sent with your key" },
                        p.key_hint
                    ));
                }
            }
            ID_D_AI_MODELS if notify == CBN_SELCHANGE as usize => {
                let sel = combo_sel(hwnd, ID_D_AI_MODELS);
                if sel >= 0 {
                    if let Some(m) = AI_MODELS.lock().unwrap().get(sel as usize).cloned() {
                        set_edit_text(hwnd, ID_D_AI_MODEL, &m);
                        dash_status(hwnd, &format!("Model: {m} — click Save AI settings."));
                    }
                }
            }
            ID_D_AI_SAVE => match save_ai_from_page(hwnd) {
                Ok(msg) => {
                    *AI_LAST_STATUS.lock().unwrap() = msg.clone();
                    rebuild_dashboard(hwnd);
                    dash_status(hwnd, &msg);
                }
                Err(e) => dash_status(hwnd, &format!("⚠ Save failed: {e}")),
            },
            ID_D_AI_CLEAR_KEY => {
                with_cfg(|cfg| cfg.ai_api_key_encrypted = String::new());
                rebuild_dashboard(hwnd);
                dash_status(hwnd, "API key cleared.");
            }
            ID_D_AI_FETCH => {
                if let Err(e) = save_ai_from_page(hwnd) {
                    dash_status(hwnd, &format!("⚠ Save failed: {e}"));
                    return;
                }
                dash_status(hwnd, "Fetching models…");
                let cfg = dash_cfg().unwrap_or_default();
                ai_spawn(move || {
                    let settings = ai_settings_from_cfg(&cfg);
                    match ai::list_models(&settings, Duration::from_secs(10)) {
                        Ok(models) => {
                            let n = models.len();
                            let first = models.first().cloned().unwrap_or_default();
                            *AI_MODELS.lock().unwrap() = models;
                            if n == 0 && settings.provider == "ollama" {
                                ("Ollama is running but has no models — run: ollama pull qwen3:4b".into(), true)
                            } else if n == 0 {
                                ("Connected, but no models listed — load a model in the provider app.".into(), true)
                            } else {
                                (format!("✓ {n} model(s) found (first: {first}) — pick one above, then Save."), true)
                            }
                        }
                        Err(e) => (format!("✗ Fetch models failed: {e}"), false),
                    }
                });
            }
            ID_D_AI_TEST => {
                if let Err(e) = save_ai_from_page(hwnd) {
                    dash_status(hwnd, &format!("⚠ Save failed: {e}"));
                    return;
                }
                dash_status(hwnd, "Testing connection…");
                let cfg = dash_cfg().unwrap_or_default();
                ai_spawn(move || {
                    let settings = ai_settings_from_cfg(&cfg);
                    let label = settings.preset().label;
                    match ai::list_models(&settings, Duration::from_secs(10)) {
                        Ok(models) if models.is_empty() && settings.provider == "ollama" => (
                            "✓ Ollama reachable, but no models installed — run: ollama pull qwen3:4b".into(), true),
                        Ok(models) => (
                            format!("✓ Connected to {label} — {} model(s) available.", models.len()), false),
                        Err(e) => (format!("✗ {label} test failed: {e}"), false),
                    }
                });
            }
            ID_D_AI_DETECT => {
                // Preserve typed fields across the rebuild after detect.
                let _ = save_ai_from_page(hwnd);
                dash_status(hwnd, "Detecting local providers (Ollama, LM Studio, llama.cpp, Jan, GPT4All, LocalAI, KoboldCpp)…");
                ai_spawn(move || {
                    let found = ai::detect_local();
                    let summary = if found.is_empty() {
                        "No local AI providers detected. Install Ollama (ollama.com) or start LM Studio / Jan / etc., then Detect again.".to_string()
                    } else {
                        format!(
                            "✓ Detected: {} — pick one and click Use selected.",
                            found.iter().map(|d| d.label.clone()).collect::<Vec<_>>().join(", ")
                        )
                    };
                    *AI_DETECTED.lock().unwrap() = found;
                    (summary, true)
                });
            }
            ID_D_AI_USE_DETECTED => {
                let sel = combo_sel(hwnd, ID_D_AI_DETECTED);
                let chosen = if sel >= 0 {
                    AI_DETECTED.lock().unwrap().get(sel as usize).cloned()
                } else {
                    None
                };
                match chosen {
                    Some(d) => {
                        let model = d.models.first().cloned()
                            .unwrap_or_else(|| ai::preset(&d.provider_id).default_model.to_string());
                        *AI_MODELS.lock().unwrap() = d.models.clone();
                        with_cfg(|cfg| {
                            cfg.ai_provider = d.provider_id.clone();
                            cfg.ai_base_url = d.base_url.clone();
                            cfg.ai_model = model.clone();
                        });
                        rebuild_dashboard(hwnd);
                        dash_status(hwnd, &format!(
                            "✓ Using {} (model: {}) — fully offline. Click Enable AI Meaning.",
                            d.label, model
                        ));
                    }
                    None => dash_status(hwnd, "⚠ Click Detect local providers first."),
                }
            }
            ID_D_AI_ENABLE => {
                if let Err(e) = save_ai_from_page(hwnd) {
                    dash_status(hwnd, &format!("⚠ Save failed: {e}"));
                    return;
                }
                with_cfg(|cfg| cfg.cleanup_mode = "ai_meaning".into());
                rebuild_dashboard(hwnd);
                let cfg = dash_cfg().unwrap_or_default();
                let p = ai::preset(&cfg.ai_provider);
                dash_status(hwnd, &format!(
                    "✨ AI Meaning ON via {} ({}){}",
                    p.label,
                    cfg.ai_model,
                    if p.local { " — fully offline." } else { " — dictated text (not audio) will be sent to this cloud provider." }
                ));
            }
            ID_D_AI_DISABLE => {
                with_cfg(|cfg| cfg.cleanup_mode = "meaning".into());
                rebuild_dashboard(hwnd);
                dash_status(hwnd, "Meaning mode — fully offline, no AI calls.");
            }
            // Settings page.
            x if (ID_D_CHK_BASE..ID_D_CHK_BASE + 9).contains(&x) => {
                let (key, _) = CHECKBOXES[x - ID_D_CHK_BASE];
                let checked = GetDlgItem(hwnd, x as i32)
                    .map(|c| SendMessageW(c, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 == 1)
                    .unwrap_or(false);
                with_cfg(|cfg| set_checkbox_value(cfg, key, checked));
                match key {
                    "start_on_login" => apply_start_on_login(checked),
                    "encrypt_history" => {
                        config::set_encrypt_history(checked);
                        config::rewrite_history_encryption();
                    }
                    "paused" if !checked => install_hooks(),
                    _ => {}
                }
                dash_status(hwnd, "✓ Saved — takes effect immediately.");
            }
            ID_D_PRELOAD => {
                with_cfg(|cfg| {
                    cfg.preload = match cfg.preload.as_str() {
                        "si" => "both".into(),
                        "both" => "en".into(),
                        "en" => "none".into(),
                        _ => "si".into(),
                    };
                });
                rebuild_dashboard(hwnd);
                dash_status(hwnd, "Preload changed — takes effect on next app start.");
            }
            ID_D_MIC_COMBO if notify == CBN_SELCHANGE as usize => {
                let sel = GetDlgItem(hwnd, ID_D_MIC_COMBO as i32)
                    .map(|c| SendMessageW(c, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0)
                    .unwrap_or(0);
                let devices = audio::list_input_devices();
                let name = if sel <= 0 {
                    String::new()
                } else {
                    devices.get((sel - 1) as usize).cloned().unwrap_or_default()
                };
                with_cfg(|cfg| cfg.mic_device = name);
                dash_status(hwnd, "✓ Microphone saved.");
            }
            x if (ID_D_ACT_BASE..ID_D_ACT_BASE + 6).contains(&x) => match x - ID_D_ACT_BASE {
                0 => pick_and_transcribe_file(),
                1 => match config::backup_settings() {
                    Ok(path) => dash_status(hwnd, &format!("✓ Backed up to {}", path.display())),
                    Err(e) => dash_status(hwnd, &format!("Backup failed: {e}")),
                },
                2 => {
                    if !confirm(hwnd, "Restore the latest settings backup? Current settings are backed up first.") {
                        return;
                    }
                    let _ = config::backup_settings();
                    match config::restore_latest_backup() {
                    Ok(path) => {
                        let cfg = config::load();
                        if let Some(state) = STATE.lock().unwrap().as_mut() {
                            state.cfg = cfg;
                            sync_hook_config(&state.cfg);
                        }
                        rebuild_dashboard(hwnd);
                        dash_status(hwnd, &format!("✓ Restored {}", path.display()));
                    }
                    Err(e) => dash_status(hwnd, &format!("Restore failed: {e}")),
                    }
                }
                3 => {
                    let path = config::base_dir().join("data").join("history-export.txt");
                    match config::export_history_txt(&path) {
                        Ok(()) => open_path(&path),
                        Err(e) => dash_status(hwnd, &format!("Export failed: {e}")),
                    }
                }
                4 => open_path(&config::config_path()),
                _ => open_onboarding(),
            },
            _ => {}
        }
    }
}
