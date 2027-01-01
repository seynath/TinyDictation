//! Native Win32 shell: tray icon, configurable hold-to-talk shortcut
//! (Ctrl+Win default, Ctrl+Fn if the keyboard emits Fn, Right Ctrl,
//! CapsLock, Ctrl+Alt, or a recorded custom chord), no-focus-steal pill
//! overlay with acrylic blur, History + Settings + onboarding windows,
//! worker thread owning mic + TinyASR sessions.
//!
//! v0.3: shortcut recorder + Fn-key diagnostic capture, real History UI,
//! DWM acrylic/rounded/dark backdrop, auto-language (tinylid), whisper
//! auto-gain, mouse side-button trigger, send-on-command, undo, file
//! transcription with SRT, start-on-login, pause, sound cues, mic picker,
//! DPAPI-encrypted history toggle, backup/restore.

use crate::{asr, audio, cleanup, config, insert};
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
    GetTextExtentPoint32W, InvalidateRect, RoundRect, SelectObject, SetBkMode,
    SetTextColor, SetWindowRgn, TextOutW, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DEFAULT_PITCH, DT_LEFT, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE,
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
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, ShellExecuteW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 1;
const WM_WORKER: u32 = WM_APP + 2;
const WM_OPEN_HISTORY: u32 = WM_APP + 10;
const WM_UNDO: u32 = WM_APP + 11;
const WM_CAPTURE_UPDATE: u32 = WM_APP + 12;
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
const ID_SETTINGS: usize = 111;
const ID_TRANSCRIBE_FILE: usize = 112;
const ID_PAUSE: usize = 113;
const ID_LANG_AUTO: usize = 114;
const ID_OUTPUT_NATIVE: usize = 115;
const ID_OUTPUT_SINGLISH: usize = 116;
const ID_UNDO: usize = 117;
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
    Final { raw: String, lang: String, app: String },
    Error(String),
    Ready { lang: String, secs: f64 },
    Detected { lang: String, prob: f32 },
    FileDone { txt_path: String, words: usize },
    MicTest { peak: f32, ok: bool, msg: String },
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
    /// (text, app exe, when) of the last insertion, for undo.
    last_insert: Option<(String, String, Instant)>,
    confirm: bool,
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
static PRESSED: Mutex<Vec<u32>> = Mutex::new(Vec::new());
static SWALLOWED: Mutex<Vec<u32>> = Mutex::new(Vec::new());
static CHORD_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Capture mode for Settings: 0 none, 1 record shortcut, 2 test Fn key.
static CAPTURE_MODE: AtomicU8 = AtomicU8::new(0);
static CAPTURED: Mutex<Vec<(u32, u32, bool)>> = Mutex::new(Vec::new());
static PILL_ALPHA: AtomicU32 = AtomicU32::new(243);
static PILL_FADE_TARGET: AtomicU32 = AtomicU32::new(243);
static HISTORY_FILTERED: Mutex<Vec<usize>> = Mutex::new(Vec::new());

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
    PAUSED.store(cfg.paused, Ordering::SeqCst);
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
            mode: String::new(),
            recovered: true,
            words: 0,
        });
    });
    sync_hook_config(&cfg);
    let show_onboarding = !cfg.onboarding_done;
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
        last_insert: None,
        confirm: false,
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

        for (name, proc_) in [
            ("TinyDictationHistory", history_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT),
            ("TinyDictationSettings", settings_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT),
            ("TinyDictationOnboarding", onboarding_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT),
        ] {
            let cn = wide(name);
            let wc2 = WNDCLASSW {
                lpfnWndProc: Some(proc_),
                hInstance: instance.into(),
                lpszClassName: PCWSTR(cn.as_ptr()),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hbrBackground: CreateSolidBrush(COLORREF(0x00221a12)),
                ..Default::default()
            };
            RegisterClassW(&wc2);
        }
        apply_blur(pill);

        debug_log("windows created, adding tray icon");
        add_tray_icon(hwnd);
        debug_log("tray icon added, installing hook");
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), instance, 0)
            .expect("install keyboard hook");
        let mouse_hook = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), instance, 0).ok();
        debug_log("hook installed, entering message loop");
        eprintln!("TinyDictation running. Hold the shortcut to dictate; tray icon for menu.");
        if show_onboarding {
            open_onboarding();
        }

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
        if let Some(mh) = mouse_hook {
            let _ = UnhookWindowsHookEx(mh);
        }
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

    while let Ok(cmd) = cmd_rx.recv() {
        match cmd {
            Cmd::TranscribeFile { path, lang, opts, vocabulary } => {
                let result = transcribe_file(&mut engines, &path, &lang, opts, &vocabulary);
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
            Cmd::Start { lang, gain, whisper, mic_device, app, opts, segment_seconds, vocabulary } => {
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
                    if peak > 0.0 && last_level_sent.elapsed() >= Duration::from_millis(80) {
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
                        && (audio_buf.len() >= 5_120 || (stopping && !audio_buf.is_empty()))
                    {
                        let n = audio_buf.len().min(5_120);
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
                    let _ = ui_tx.send(UiEvent::Final { raw: String::new(), lang, app });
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
                    let _ = ui_tx.send(UiEvent::Final { raw, lang, app });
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
    debug_log("start_recording");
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

fn normalize_vk(vk: u32) -> u32 {
    match vk {
        0xA2 | 0xA3 => 0x11, // ctrl
        0xA4 | 0xA5 => 0x12, // alt
        0xA0 | 0xA1 => 0x10, // shift
        0x5C => 0x5B,        // win
        other => other,
    }
}

/// Is the configured hold-to-talk chord currently satisfied?
fn chord_satisfied(pressed: &[u32]) -> bool {
    let has = |vk: u32| pressed.iter().any(|p| normalize_vk(*p) == vk);
    let has_raw = |vk: u32| pressed.contains(&vk);
    match PRESET.load(Ordering::SeqCst) {
        1 => {
            let fn_vk = FN_VK.load(Ordering::SeqCst);
            fn_vk != 0 && has(0x11) && has_raw(fn_vk)
        }
        2 => has_raw(0xA3), // Right Ctrl alone
        3 => has_raw(0x14), // CapsLock
        4 => has(0x11) && has(0x12),
        5 => {
            let custom = CUSTOM_VKS.lock().unwrap();
            !custom.is_empty() && custom.iter().all(|v| has(normalize_vk(*v)) || has_raw(*v))
        }
        _ => has(0x11) && has(0x5B), // Ctrl+Win
    }
}

/// Keys we swallow so the chord doesn't trigger OS actions (Start menu,
/// Alt menu, CapsLock toggle, Fn firmware combos that reach Windows).
fn should_swallow(vk: u32, pressed_before: &[u32]) -> bool {
    let preset = PRESET.load(Ordering::SeqCst);
    let ctrl = pressed_before.iter().any(|p| normalize_vk(*p) == 0x11);
    match vk {
        0x5B | 0x5C => ctrl,                       // Win while Ctrl held
        0xA4 | 0xA5 | 0x12 => preset == 4 && ctrl,  // Alt in Ctrl+Alt
        0x14 => preset == 3,                        // CapsLock preset
        _ => {
            (preset == 1 && vk == FN_VK.load(Ordering::SeqCst) && vk != 0)
                || (preset == 5
                    && CUSTOM_VKS.lock().unwrap().iter().any(|v| normalize_vk(*v) == normalize_vk(vk))
                    && CHORD_ACTIVE.load(Ordering::SeqCst))
        }
    }
}

fn chord_pressed() {
    *PRESS_AT.lock().unwrap() = Some(Instant::now());
    if LOCKED.load(Ordering::SeqCst) {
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
                *LAST_TAP.lock().unwrap() = Some(now);
                stop_recording(false);
            }
        } else {
            stop_recording(false);
        }
    }
}

unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let vk = kb.vkCode;
        let scan = kb.scanCode;
        let down = wparam.0 as u32 == WM_KEYDOWN || wparam.0 as u32 == WM_SYSKEYDOWN;
        let up = wparam.0 as u32 == WM_KEYUP || wparam.0 as u32 == WM_SYSKEYUP;

        // Settings capture modes (record shortcut / test Fn key). Every
        // key event is recorded with VK + scancode so we can discover
        // whether this laptop's Fn key reaches Windows at all.
        let capture = CAPTURE_MODE.load(Ordering::SeqCst);
        if capture != 0 && (down || up) {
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
            let settings = SETTINGS_HWND.load(Ordering::SeqCst);
            if settings != 0 {
                let _ = PostMessageW(HWND(settings as *mut _), WM_CAPTURE_UPDATE, WPARAM(0), LPARAM(0));
            }
            if capture == 1 {
                return LRESULT(1); // swallow while recording a shortcut
            }
            // Fn test: observe only, don't swallow.
        }

        if PAUSED.load(Ordering::SeqCst) {
            return CallNextHookEx(None, code, wparam, lparam);
        }

        // Global helpers: Ctrl+Alt+H = History, Ctrl+Alt+Z = undo.
        if down && (vk == 0x48 || vk == 0x5A) {
            let pressed = PRESSED.lock().unwrap();
            let ctrl = pressed.iter().any(|p| normalize_vk(*p) == 0x11);
            let alt = pressed.iter().any(|p| normalize_vk(*p) == 0x12);
            drop(pressed);
            if ctrl && alt {
                let main = MAIN_HWND.load(Ordering::SeqCst);
                if main != 0 {
                    let msg = if vk == 0x48 { WM_OPEN_HISTORY } else { WM_UNDO };
                    let _ = PostMessageW(HWND(main as *mut _), msg, WPARAM(0), LPARAM(0));
                }
                return LRESULT(1);
            }
        }

        if vk == 0x1B && down && RECORDING.load(Ordering::SeqCst) {
            stop_recording(true);
            return LRESULT(1);
        }

        if down {
            let mut pressed = PRESSED.lock().unwrap();
            let repeat = pressed.contains(&vk);
            let swallow = should_swallow(vk, &pressed);
            if !repeat {
                pressed.push(vk);
            }
            let satisfied = chord_satisfied(&pressed);
            drop(pressed);
            if swallow {
                let mut sw = SWALLOWED.lock().unwrap();
                if !sw.contains(&vk) {
                    sw.push(vk);
                }
            }
            if satisfied && !CHORD_ACTIVE.swap(true, Ordering::SeqCst) {
                chord_pressed();
            }
            if swallow {
                return LRESULT(1);
            }
        } else if up {
            let was_swallowed = {
                let mut sw = SWALLOWED.lock().unwrap();
                if let Some(i) = sw.iter().position(|v| *v == vk) {
                    sw.remove(i);
                    true
                } else {
                    false
                }
            };
            let mut pressed = PRESSED.lock().unwrap();
            pressed.retain(|p| *p != vk);
            let satisfied = chord_satisfied(&pressed);
            drop(pressed);
            if !satisfied && CHORD_ACTIVE.swap(false, Ordering::SeqCst) {
                chord_released();
            }
            if was_swallowed {
                return LRESULT(1);
            }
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
            if RECORDING.load(Ordering::SeqCst) {
                repaint_pill();
            }
            LRESULT(0)
        }
        WM_TRAY => {
            let event = (lparam.0 as u32) & 0xffff;
            if event == WM_RBUTTONUP {
                show_tray_menu(hwnd);
            } else if event == WM_LBUTTONUP {
                open_history();
            } else if event == WM_LBUTTONDBLCLK {
                open_settings();
            }
            LRESULT(0)
        }
        WM_OPEN_HISTORY => {
            open_history();
            LRESULT(0)
        }
        WM_UNDO => {
            undo_last();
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
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_millis(5000));
                    if !RECORDING.load(Ordering::SeqCst) {
                        show_pill(false);
                    }
                });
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
            UiEvent::Final { raw, lang, app } => finish_dictation(raw, lang, app),
        }
    }
    if dirty {
        repaint_pill();
    }
}

fn finish_dictation(raw: String, lang: String, app: String) {
    let (text, method, send, mode_name) = {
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
        (
            cleaned,
            state.cfg.insert_method.clone(),
            send,
            state.cfg.cleanup_mode.clone(),
        )
    };

    if text.trim().is_empty() {
        config::clear_draft();
        show_pill(false);
        return;
    }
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
            state.pill_status = format!("✓ Inserted · {words} words · in History (Ctrl+Alt+H)");
            state.confirm = true;
            state.last_final = text.clone();
            state.words = words;
            state.last_insert = Some((text.clone(), app.clone(), Instant::now()));
        }
    }
    repaint_pill();
    match insert::insert_text(&text, &method) {
        Ok(how) => {
            eprintln!("inserted via {how} into {app}: {text}");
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
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_millis(1800));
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
    refresh_history_window();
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
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(2600));
        if !RECORDING.load(Ordering::SeqCst) {
            show_pill(false);
        }
    });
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
    item(ID_HISTORY, "History…  (Ctrl+Alt+H)".into());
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
    item(ID_MODE_MEANING, check(mode == "meaning", "Meaning ✦ (recreate what I meant)"));
    item(ID_MODE_CLEAN, check(mode == "clean", "Clean"));
    item(ID_MODE_RAW, check(mode == "raw", "Raw (verbatim)"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    item(ID_ADD_CORRECTION, "Add correction… (teach a word)".into());
    item(ID_UNDO, "Undo last dictation  (Ctrl+Alt+Z)".into());
    item(ID_PAUSE, if paused { "▶ Resume dictation".into() } else { "⏸ Pause dictation".into() });
    item(ID_CONFIG, "Settings / dictionary / snippets (JSON)".into());
    item(ID_STATS, stats);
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
        ID_MODE_RAW | ID_MODE_CLEAN | ID_MODE_MEANING => {
            let mode = match id {
                ID_MODE_RAW => "raw",
                ID_MODE_CLEAN => "clean",
                _ => "meaning",
            };
            with_cfg(|cfg| cfg.cleanup_mode = mode.to_string());
            repaint_pill();
        }
        ID_ADD_CORRECTION => open_correction_dialog(),
        ID_HISTORY => open_history(),
        ID_SETTINGS => open_settings(),
        ID_TRANSCRIBE_FILE => pick_and_transcribe_file(),
        ID_UNDO => undo_last(),
        ID_PAUSE => {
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
            unsafe { update_tray_tooltip() };
            pill_message(if paused { "⏸ Paused" } else { "▶ Resumed" });
        }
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
    unsafe {
        let instance = GetModuleHandleW(None).unwrap();
        let child = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(wide(class).as_ptr()),
            PCWSTR(wide(text).as_ptr()),
            WS_CHILD | WS_VISIBLE | style,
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
        let font = make_font("Nirmala UI", 10, 400);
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
        let (w, h) = (scaled(w), scaled(h));
        let x = area.left + (area.right - area.left - w) / 2;
        let y = area.top + (area.bottom - area.top - h) / 2;
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST,
            PCWSTR(wide(class).as_ptr()),
            PCWSTR(wide(title).as_ptr()),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME,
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
            "Current shortcut: {}  ·  double-tap = hands-free lock · Esc = cancel · Ctrl+Alt+H = History · Ctrl+Alt+Z = undo",
            chord_label(&cfg)
        ),
    );
}

unsafe extern "system" fn settings_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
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
                    CAPTURE_MODE.store(0, Ordering::SeqCst);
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
                    CAPTURED.lock().unwrap().clear();
                    CAPTURE_MODE.store(1, Ordering::SeqCst);
                    settings_status(hwnd, "Recording… hold your shortcut (2+ keys), then release all keys.");
                }
                ID_S_TEST_FN => {
                    if CAPTURE_MODE.load(Ordering::SeqCst) == 2 {
                        CAPTURE_MODE.store(0, Ordering::SeqCst);
                        refresh_settings(hwnd);
                    } else {
                        CAPTURED.lock().unwrap().clear();
                        CAPTURE_MODE.store(2, Ordering::SeqCst);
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
                    CAPTURE_MODE.store(0, Ordering::SeqCst);
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            CAPTURE_MODE.store(0, Ordering::SeqCst);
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
