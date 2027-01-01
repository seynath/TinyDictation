//! Native Win32 shell: tray icon, low-level keyboard hook (hold Ctrl+Win),
//! no-focus-steal pill overlay, worker thread owning mic + TinyASR session.

use crate::{asr, audio, cleanup, config, insert};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect, SetBkMode,
    InvalidateRect, SetTextColor, DT_EDITCONTROL, DT_LEFT, DT_WORDBREAK, HBRUSH, PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_ESCAPE, VK_LCONTROL, VK_LWIN, VK_RCONTROL, VK_RWIN};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, ShellExecuteW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NOTIFYICONDATAW,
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

enum Cmd {
    Start { lang: String, gain: f32, app: String },
    Stop,
    Cancel,
}

enum UiEvent {
    Partial(String),
    Level(f32),
    Final { raw: String, lang: String, app: String },
    Error(String),
}

struct State {
    cfg: config::Config,
    cmd_tx: Option<Sender<Cmd>>,
    ui_rx: Option<Receiver<UiEvent>>,
    pill_text: String,
    level: f32,
    recording: bool,
    locked: bool,
    lang_badge: String,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
static PILL_HWND: AtomicIsize = AtomicIsize::new(0);
static CTRL_DOWN: AtomicBool = AtomicBool::new(false);
static WIN_DOWN: AtomicBool = AtomicBool::new(false);
static RECORDING: AtomicBool = AtomicBool::new(false);
static LOCKED: AtomicBool = AtomicBool::new(false);
static PRESS_AT: Mutex<Option<Instant>> = Mutex::new(None);
static LAST_TAP: Mutex<Option<Instant>> = Mutex::new(None);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn run() {
    let cfg = config::load();
    let (cmd_tx, cmd_rx) = channel::<Cmd>();
    let (ui_tx, ui_rx) = channel::<UiEvent>();
    std::thread::spawn(move || worker(cmd_rx, ui_tx));

    *STATE.lock().unwrap() = Some(State {
        cfg,
        cmd_tx: Some(cmd_tx),
        ui_rx: Some(ui_rx),
        pill_text: String::new(),
        level: 0.0,
        recording: false,
        locked: false,
        lang_badge: String::new(),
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

        // Pill overlay: popup, topmost, tool window, NOACTIVATE (never steals focus).
        let pill_class = wide("TinyDictationPill");
        let pwc = WNDCLASSW {
            lpfnWndProc: Some(pill_proc),
            hInstance: instance.into(),
            lpszClassName: PCWSTR(pill_class.as_ptr()),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&pwc);
        let (px, py, pw, ph) = pill_geometry();
        let pill = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(pill_class.as_ptr()),
            PCWSTR(wide("").as_ptr()),
            WS_POPUP,
            px, py, pw, ph,
            None, None, instance, None,
        )
        .expect("create pill window");
        PILL_HWND.store(pill.0 as isize, Ordering::SeqCst);

        add_tray_icon(hwnd);
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), instance, 0)
            .expect("install keyboard hook");
        eprintln!("TinyDictation running. Hold Ctrl+Win to dictate; tray icon for menu.");

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = UnhookWindowsHookEx(hook);
        remove_tray_icon(hwnd);
    }
}

fn pill_geometry() -> (i32, i32, i32, i32) {
    unsafe {
        let mut area = RECT::default();
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut area as *mut _ as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        let w = 560;
        let h = 84;
        let x = area.left + (area.right - area.left - w) / 2;
        let y = area.bottom - h - 28;
        (x, y, w, h)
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
    let tip = wide("TinyDictation — hold Ctrl+Win to dictate (offline)");
    data.szTip[..tip.len().min(127)].copy_from_slice(&tip[..tip.len().min(127)]);
    let _ = Shell_NotifyIconW(NIM_ADD, &data);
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

// ---------- worker thread: mic + ASR ----------

fn worker(cmd_rx: Receiver<Cmd>, ui_tx: Sender<UiEvent>) {
    let mut engine: Option<asr::Engine> = None;
    while let Ok(cmd) = cmd_rx.recv() {
        match cmd {
            Cmd::Start { lang, gain, app } => {
                if engine.as_ref().map(|e| e.lang.as_str()) != Some(lang.as_str()) {
                    match asr::Engine::load(&lang) {
                        Ok(e) => engine = Some(e),
                        Err(err) => {
                            let _ = ui_tx.send(UiEvent::Error(err));
                            notify_ui();
                            continue;
                        }
                    }
                }
                let mic = match audio::start(gain) {
                    Ok(m) => m,
                    Err(err) => {
                        let _ = ui_tx.send(UiEvent::Error(err));
                        notify_ui();
                        continue;
                    }
                };
                let eng = engine.as_ref().unwrap();
                let mut session = match eng.session() {
                    Ok(s) => s,
                    Err(err) => {
                        let _ = ui_tx.send(UiEvent::Error(err));
                        notify_ui();
                        continue;
                    }
                };
                let mut cancelled = false;
                loop {
                    // Drain mic audio.
                    let mut got = false;
                    while let Ok(chunk) = mic.rx.try_recv() {
                        got = true;
                        let text = session.push(&chunk);
                        let _ = ui_tx.send(UiEvent::Partial(text));
                    }
                    while let Ok(level) = mic.level_rx.try_recv() {
                        let _ = ui_tx.send(UiEvent::Level(level));
                    }
                    if got {
                        notify_ui();
                    }
                    match cmd_rx.try_recv() {
                        Ok(Cmd::Stop) => break,
                        Ok(Cmd::Cancel) => {
                            cancelled = true;
                            break;
                        }
                        Ok(Cmd::Start { .. }) => {}
                        Err(std::sync::mpsc::TryRecvError::Empty) => {
                            std::thread::sleep(Duration::from_millis(15));
                        }
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                    }
                }
                drop(mic);
                if cancelled {
                    let _ = ui_tx.send(UiEvent::Final { raw: String::new(), lang, app });
                } else {
                    // Small tail so the last syllable is captured.
                    std::thread::sleep(Duration::from_millis(120));
                    let raw = session.finish();
                    let _ = ui_tx.send(UiEvent::Final { raw, lang, app });
                }
                notify_ui();
            }
            Cmd::Stop | Cmd::Cancel => {}
        }
    }
}

fn notify_ui() {
    let hwnd = MAIN_HWND.load(Ordering::SeqCst);
    if hwnd != 0 {
        unsafe {
            let _ = PostMessageW(HWND(hwnd as *mut _), WM_WORKER, WPARAM(0), LPARAM(0));
        }
    }
}

// ---------- recording control (UI thread) ----------

fn start_recording(locked: bool) {
    let app = insert::foreground_exe();
    let mut guard = STATE.lock().unwrap();
    let Some(state) = guard.as_mut() else { return };
    if state.recording {
        return;
    }
    // Per-app language memory overrides the tray language when known.
    let lang = state
        .cfg
        .app_language
        .get(&app)
        .cloned()
        .unwrap_or_else(|| state.cfg.language.clone());
    state.lang_badge = if lang == "si" { "සිංහල".into() } else { "English".into() };
    state.recording = true;
    state.locked = locked;
    state.pill_text = "Listening…".into();
    RECORDING.store(true, Ordering::SeqCst);
    LOCKED.store(locked, Ordering::SeqCst);
    if let Some(tx) = &state.cmd_tx {
        let _ = tx.send(Cmd::Start { lang, gain: state.cfg.mic_gain, app });
    }
    drop(guard);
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
    state.pill_text = if cancel { "Cancelled".into() } else { "Finishing…".into() };
    if let Some(tx) = &state.cmd_tx {
        let _ = tx.send(if cancel { Cmd::Cancel } else { Cmd::Stop });
    }
    drop(guard);
    repaint_pill();
}

fn show_pill(show: bool) {
    let pill = PILL_HWND.load(Ordering::SeqCst);
    if pill == 0 {
        return;
    }
    unsafe {
        let hwnd = HWND(pill as *mut _);
        if show {
            let (x, y, w, h) = pill_geometry();
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x, y, w, h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        } else {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
    repaint_pill();
}

fn repaint_pill() {
    let pill = PILL_HWND.load(Ordering::SeqCst);
    if pill != 0 {
        unsafe {
            let _ = InvalidateRect(HWND(pill as *mut _), None, true);
        }
    }
}

// ---------- keyboard hook ----------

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
                        // Short tap: maybe a double-tap for hands-free lock.
                        let now = Instant::now();
                        let double = LAST_TAP
                            .lock()
                            .unwrap()
                            .map(|t| now.duration_since(t) < Duration::from_millis(500))
                            .unwrap_or(false);
                        if double {
                            // Re-lock: keep recording hands-free. The worker
                            // session is already running; just mark locked.
                            LOCKED.store(true, Ordering::SeqCst);
                            if let Some(state) = STATE.lock().unwrap().as_mut() {
                                state.locked = true;
                            }
                            *LAST_TAP.lock().unwrap() = None;
                        } else {
                            *LAST_TAP.lock().unwrap() = Some(now);
                            // Wait briefly: if a second tap comes, start
                            // locked; handled on next Win-down below.
                            stop_recording(false);
                        }
                    } else {
                        stop_recording(false);
                    }
                }
                return LRESULT(1);
            }
            // Second tap of a double-tap: Win down again quickly after a tap
            // starts a locked session (handled because recording is off and
            // LAST_TAP is recent — upgrade it to locked).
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
            drain_ui_events();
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

unsafe extern "system" fn pill_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_PAINT {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut rect = RECT::default();
        let _ = GetClientRect(hwnd, &mut rect);
        let bg = CreateSolidBrush(COLORREF(0x00241c14)); // dark warm (BGR)
        FillRect(hdc, &rect, bg);
        let _ = DeleteObject(HBRUSH(bg.0));

        let (text, level, badge, locked) = {
            let guard = STATE.lock().unwrap();
            match guard.as_ref() {
                Some(s) => (s.pill_text.clone(), s.level, s.lang_badge.clone(), s.locked),
                None => (String::new(), 0.0, String::new(), false),
            }
        };
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, COLORREF(0x00ffffff));

        // Language badge + lock indicator.
        let badge_text = format!("● {badge}{}", if locked { "  🔒" } else { "" });
        let mut badge_wide: Vec<u16> = badge_text.encode_utf16().collect();
        let mut badge_rect = RECT { left: 16, top: 8, right: rect.right - 16, bottom: 30 };
        DrawTextW(hdc, &mut badge_wide, &mut badge_rect, DT_LEFT);

        // Partial text (tail end, so newest words are visible).
        let tail: String = {
            let chars: Vec<char> = text.chars().collect();
            if chars.len() > 140 {
                chars[chars.len() - 140..].iter().collect()
            } else {
                text.clone()
            }
        };
        let mut text_wide: Vec<u16> = tail.encode_utf16().collect();
        let mut text_rect = RECT { left: 16, top: 30, right: rect.right - 16, bottom: rect.bottom - 14 };
        DrawTextW(hdc, &mut text_wide, &mut text_rect, DT_LEFT | DT_WORDBREAK | DT_EDITCONTROL);

        // Level bar.
        let bar_w = ((rect.right - 32) as f32 * level.clamp(0.0, 1.0)) as i32;
        let bar = RECT { left: 16, top: rect.bottom - 10, right: 16 + bar_w, bottom: rect.bottom - 5 };
        let brush = CreateSolidBrush(COLORREF(0x0080e080));
        FillRect(hdc, &bar, brush);
        let _ = DeleteObject(HBRUSH(brush.0));

        let _ = EndPaint(hwnd, &ps);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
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
    for ev in events {
        match ev {
            UiEvent::Partial(text) => {
                if let Some(state) = STATE.lock().unwrap().as_mut() {
                    if !text.is_empty() {
                        state.pill_text = text;
                    }
                }
                repaint_pill();
            }
            UiEvent::Level(level) => {
                if let Some(state) = STATE.lock().unwrap().as_mut() {
                    state.level = level;
                }
                repaint_pill();
            }
            UiEvent::Error(err) => {
                if let Some(state) = STATE.lock().unwrap().as_mut() {
                    state.pill_text = format!("⚠ {err}");
                    state.recording = false;
                }
                RECORDING.store(false, Ordering::SeqCst);
                repaint_pill();
                // Hide after a moment via a detached timer thread.
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_millis(2500));
                    show_pill(false);
                });
            }
            UiEvent::Final { raw, lang, app } => finish_dictation(raw, lang, app),
        }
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
        };
        let mut cleaned = cleanup::apply(&raw, &ctx);
        if state.cfg.output_mode == "singlish" {
            cleaned = cleanup::to_singlish(&cleaned);
        }
        (cleaned, state.cfg.insert_method.clone())
    };

    if text.trim().is_empty() {
        show_pill(false);
        return;
    }
    // Remember this app's language for next time (per-app language magic).
    {
        let mut guard = STATE.lock().unwrap();
        if let Some(state) = guard.as_mut() {
            if !app.is_empty() {
                state.cfg.app_language.insert(app.clone(), lang.clone());
                config::save(&state.cfg);
            }
            state.pill_text = text.clone();
        }
    }
    repaint_pill();
    match insert::insert_text(&text, &method) {
        Ok(how) => {
            eprintln!("inserted via {how} into {app}: {text}");
            config::push_history(config::HistoryEntry {
                at_unix: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
                lang,
                app,
                text,
            });
        }
        Err(err) => {
            if let Some(state) = STATE.lock().unwrap().as_mut() {
                state.pill_text = format!("⚠ {err}");
            }
            repaint_pill();
        }
    }
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(900));
        if !RECORDING.load(Ordering::SeqCst) {
            show_pill(false);
        }
    });
}

unsafe fn show_tray_menu(hwnd: HWND) {
    let Ok(menu) = CreatePopupMenu() else { return };
    let (lang, stats) = {
        let guard = STATE.lock().unwrap();
        match guard.as_ref() {
            Some(s) => (s.cfg.language.clone(), config::stats_line()),
            None => ("si".into(), String::new()),
        }
    };
    let si_label = if lang == "si" { "✓ සිංහල (Sinhala)" } else { "සිංහල (Sinhala)" };
    let en_label = if lang == "en" { "✓ English" } else { "English" };
    let _ = AppendMenuW(menu, MF_STRING, ID_LANG_SI, PCWSTR(wide(si_label).as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, ID_LANG_EN, PCWSTR(wide(en_label).as_ptr()));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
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
