//! Insert text into the focused app: clipboard paste (with save/restore),
//! falling back to Unicode SendInput typing. Never into password fields.

#[cfg(windows)]
pub fn foreground_exe() -> String {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let hwnd = GetForegroundWindow();
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return String::new();
        }
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok {
            return String::new();
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit('\\').next().unwrap_or("").to_lowercase()
    }
}

#[cfg(not(windows))]
pub fn foreground_exe() -> String {
    String::new()
}

/// Best-effort password-field detection: focused control is an Edit with
/// ES_PASSWORD style. (UIA IsPassword would be stronger; see MAGIC.md.)
#[cfg(windows)]
pub fn focus_is_password() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowLongW, GetWindowThreadProcessId,
        GUITHREADINFO, GWL_STYLE,
    };
    const ES_PASSWORD: i32 = 0x0020;
    unsafe {
        let hwnd = GetForegroundWindow();
        let tid = GetWindowThreadProcessId(hwnd, None);
        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if GetGUIThreadInfo(tid, &mut info).is_err() || info.hwndFocus.0.is_null() {
            return false;
        }
        let mut class = [0u16; 64];
        let n = GetClassNameW(info.hwndFocus, &mut class);
        let class = String::from_utf16_lossy(&class[..n.max(0) as usize]);
        if class.eq_ignore_ascii_case("Edit") {
            let style = GetWindowLongW(info.hwndFocus, GWL_STYLE);
            return style & ES_PASSWORD != 0;
        }
        false
    }
}

#[cfg(not(windows))]
pub fn focus_is_password() -> bool {
    false
}

#[cfg(windows)]
mod win {
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
        OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
        KEYEVENTF_UNICODE, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_RCONTROL, VK_RETURN, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_V,
    };

    const CF_UNICODETEXT: u32 = 13;

    pub fn get_clipboard_text() -> Option<String> {
        unsafe {
            OpenClipboard(None).ok()?;
            let result = (|| {
                let handle = GetClipboardData(CF_UNICODETEXT).ok()?;
                let ptr = GlobalLock(HGLOBAL(handle.0)) as *const u16;
                if ptr.is_null() {
                    return None;
                }
                let mut len = 0;
                while *ptr.add(len) != 0 {
                    len += 1;
                }
                let text = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
                let _ = GlobalUnlock(HGLOBAL(handle.0));
                Some(text)
            })();
            let _ = CloseClipboard();
            result
        }
    }

    pub fn set_clipboard_text(text: &str) -> bool {
        unsafe {
            let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
            let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) else {
                return false;
            };
            let ptr = GlobalLock(mem) as *mut u16;
            if ptr.is_null() {
                let _ = GlobalFree(mem);
                return false;
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
            let _ = GlobalUnlock(mem);
            if OpenClipboard(None).is_err() {
                let _ = GlobalFree(mem);
                return false;
            }
            let _ = EmptyClipboard();
            let ok = SetClipboardData(CF_UNICODETEXT, HANDLE(mem.0)).is_ok();
            let _ = CloseClipboard();
            if !ok {
                let _ = GlobalFree(mem);
            }
            ok
        }
    }

    fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    /// Synthetic KEYUP for every modifier. Fail-safe against stuck
    /// Ctrl/Win/Alt/Shift (v0.3 incident): called before/after paste,
    /// on dictation end/cancel, pause, quit, panic and watchdog trips.
    /// These events are injected; the keyboard hook ignores injected
    /// events, so this cannot feed back into shortcut state.
    pub fn release_all_modifiers() {
        let inputs: Vec<INPUT> = [
            VK_LCONTROL, VK_RCONTROL, VK_LMENU, VK_RMENU, VK_LSHIFT, VK_RSHIFT, VK_LWIN, VK_RWIN,
        ]
        .iter()
        .map(|vk| key(*vk, true))
        .collect();
        unsafe {
            SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        }
    }

    pub fn send_ctrl_v() -> bool {
        let inputs = [
            key(VK_CONTROL, false),
            key(VK_V, false),
            key(VK_V, true),
            key(VK_CONTROL, true),
        ];
        unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) as usize == inputs.len() }
    }

    pub fn clipboard_sequence() -> u32 {
        unsafe { GetClipboardSequenceNumber() }
    }

    pub fn press_enter() {
        let inputs = [key(VK_RETURN, false), key(VK_RETURN, true)];
        unsafe {
            SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        }
    }

    pub fn send_backspaces(n: usize) {
        // Chunked like type_unicode: one giant SendInput can outrun
        // slow (Electron/browser) targets and drop keystrokes.
        let mut remaining = n;
        while remaining > 0 {
            let batch = remaining.min(50);
            let mut inputs = Vec::with_capacity(batch * 2);
            for _ in 0..batch {
                inputs.push(key(VK_BACK, false));
                inputs.push(key(VK_BACK, true));
            }
            unsafe {
                SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
            }
            remaining -= batch;
            if remaining > 0 {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    }

    pub fn type_unicode(text: &str) {
        let mut inputs = Vec::new();
        for unit in text.encode_utf16() {
            for up in [false, true] {
                inputs.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VIRTUAL_KEY(0),
                            wScan: unit,
                            dwFlags: if up {
                                KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
                            } else {
                                KEYEVENTF_UNICODE
                            },
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                });
            }
        }
        // Chunk to avoid overwhelming the target app.
        for chunk in inputs.chunks(200) {
            unsafe {
                SendInput(chunk, std::mem::size_of::<INPUT>() as i32);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

/// Put text on the clipboard (fallback offer when insert fails, so the
/// dictation is one Ctrl+V away instead of gone).
pub fn copy_to_clipboard(text: &str) -> bool {
    #[cfg(windows)]
    {
        win::set_clipboard_text(text)
    }
    #[cfg(not(windows))]
    {
        let _ = text;
        false
    }
}

/// Press Enter in the focused app (spoken "send" command). No password
/// guard here: the caller decides whether Enter is appropriate for the
/// foreground app (config `send_apps` + `focus_is_password`).
pub fn press_enter() {
    #[cfg(windows)]
    {
        win::release_all_modifiers();
        win::press_enter();
        win::release_all_modifiers();
    }
}

/// Release every modifier key (synthetic KEYUPs). See win module.
pub fn release_all_modifiers() {
    #[cfg(windows)]
    win::release_all_modifiers();
}

/// Send `n` Backspace presses (e.g. erasing a spoken command word or a
/// dictated phrase the user asked to delete). No-op for n = 0.
pub fn send_backspaces(n: usize) {
    #[cfg(windows)]
    {
        win::release_all_modifiers();
        win::send_backspaces(n);
        win::release_all_modifiers();
    }
    #[cfg(not(windows))]
    let _ = n;
}

/// Insert `text` into the focused control. Returns how it was inserted.
pub fn insert_text(text: &str, method: &str) -> Result<&'static str, String> {
    if text.is_empty() {
        return Ok("empty");
    }
    if focus_is_password() {
        return Err("focused field looks like a password field; not inserting".into());
    }
    #[cfg(windows)]
    {
        if method != "type" {
            let saved = win::get_clipboard_text();
            if win::set_clipboard_text(text) {
                // If the user is still physically holding Win/Alt from
                // the dictation chord, Ctrl+V would land as Win+Ctrl+V.
                win::release_all_modifiers();
                let pasted = win::send_ctrl_v();
                win::release_all_modifiers();
                if !pasted {
                    // UIPI/elevated target swallowed the paste.
                    win::release_all_modifiers();
                    win::type_unicode(text);
                    win::release_all_modifiers();
                    return Ok("type (paste blocked)");
                }
                let seq = win::clipboard_sequence();
                // Slow apps (Electron, browsers) may read the clipboard
                // late; restoring too early pastes the OLD clipboard and
                // the dictation looks lost. Scale the wait with length.
                // Restore the previous clipboard AFTER slow apps have
                // read ours — but on a side thread: sleeping here froze
                // the UI thread (and the low-level keyboard hook on it)
                // for up to 1.5 s after every dictation. Only restore
                // if the clipboard still holds our text (the user may
                // have copied something else meanwhile).
                if let Some(prev) = saved {
                    let ours = text.to_string();
                    let wait_ms = 350 + (text.chars().count() as u64 / 4).min(1200);
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(wait_ms));
                        if win::clipboard_sequence() == seq
                            && win::get_clipboard_text().as_deref() == Some(ours.as_str())
                        {
                            let _ = win::set_clipboard_text(&prev);
                        }
                    });
                }
                return Ok("paste");
            }
        }
        win::release_all_modifiers();
        win::type_unicode(text);
        win::release_all_modifiers();
        Ok("type")
    }
    #[cfg(not(windows))]
    {
        let _ = method;
        Err("insert is Windows-only in v0.1".into())
    }
}
