//! Target window inspection & text delivery.
//! Strict mode (`snapshot`) allows only the system Notepad editor.
//! Permissive mode (`snapshot_editable`) allows any non-elevated, non-password
//! foreground window except TypeFast itself.
use rusqlite::OptionalExtension;
use std::{
    ptr::null_mut,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use windows_sys::Win32::{
    Foundation::*,
    Security::*,
    System::{DataExchange::*, Memory::*, Threading::*},
    UI::{Controls::EM_GETPASSWORDCHAR, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

pub(crate) static GENERATION: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct Target {
    window: usize,
    editor: usize,
    pid: u32,
    thread: u32,
    generation: u64,
    strict_notepad: bool,
}

impl Target {
    pub fn pid(&self) -> u32 {
        self.pid
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Outcome {
    Blocked,
    Sent,
    Partial,
}

static ARMED: Mutex<Option<String>> = Mutex::new(None);

pub fn arm_pending(q: &Mutex<Vec<String>>) -> bool {
    let mut q = q.lock().unwrap();
    if q.is_empty() {
        return false;
    }
    *ARMED.lock().unwrap() = Some(q.remove(0));
    true
}

pub fn arm_text(text: String) {
    *ARMED.lock().unwrap() = Some(text);
}

pub fn paste_armed() -> Outcome {
    paste_armed_mode(false)
}

pub fn paste_armed_mode(allow_any_app: bool) -> Outcome {
    let Some(text) = ARMED.lock().unwrap().take() else {
        return Outcome::Blocked;
    };
    let target = if allow_any_app {
        snapshot_editable()
    } else {
        snapshot()
    };
    match target {
        Some(t) => deliver(t, &text),
        None => {
            ARMED.lock().unwrap().replace(text);
            Outcome::Blocked
        }
    }
}

pub fn take_armed() -> Option<String> {
    ARMED.lock().unwrap().take()
}

pub fn queue_open(path: &std::path::Path) -> rusqlite::Result<rusqlite::Connection> {
    let db = rusqlite::Connection::open(path)?;
    db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE IF NOT EXISTS pending(id INTEGER PRIMARY KEY, body BLOB NOT NULL, created INTEGER NOT NULL DEFAULT(unixepoch()));")?;
    Ok(db)
}

pub fn queue_push(db: &rusqlite::Connection, text: &str) -> rusqlite::Result<()> {
    db.execute("INSERT INTO pending(body) VALUES(?1)", [text.as_bytes()])?;
    Ok(())
}

pub fn queue_pop(db: &rusqlite::Connection) -> rusqlite::Result<Option<String>> {
    let tx = db.unchecked_transaction()?;
    let row = tx
        .query_row("SELECT id,body FROM pending ORDER BY id LIMIT 1", [], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
        })
        .optional()?;
    let Some((id, body)) = row else {
        return Ok(None);
    };
    let text = String::from_utf8_lossy(&body).into_owned();
    tx.execute("DELETE FROM pending WHERE id=?1", [id])?;
    tx.commit()?;
    Ok(Some(text))
}

fn class(hwnd: HWND) -> String {
    let mut buf = [0; 128];
    let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize]).to_ascii_lowercase()
}

fn system_notepad(path: &str) -> bool {
    let name = path.to_ascii_lowercase();
    let Ok(root) = std::env::var("SystemRoot") else {
        return false;
    };
    if name == format!(r"{}\system32\notepad.exe", root.to_ascii_lowercase()) {
        return true;
    }
    let Ok(programs) = std::env::var("ProgramW6432").or_else(|_| std::env::var("ProgramFiles"))
    else {
        return false;
    };
    let prefix = format!(
        r"{}\windowsapps\microsoft.windowsnotepad_",
        programs.to_ascii_lowercase()
    );
    name.strip_prefix(&prefix)
        .and_then(|s| s.strip_suffix(r"__8wekyb3d8bbwe\notepad\notepad.exe"))
        .is_some_and(|s| !s.contains('\\'))
}

fn eligible_process(pid: u32) -> bool {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let mut token = null_mut();
        let mut path = [0; 1024];
        let mut n = path.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut n) != 0
            && system_notepad(&String::from_utf16_lossy(&path[..n as usize]))
            && OpenProcessToken(process, TOKEN_QUERY, &mut token) != 0;
        CloseHandle(process);
        if !ok {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut len = 0;
        let read = GetTokenInformation(
            token,
            TokenElevation,
            (&raw mut elevation).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        );
        CloseHandle(token);
        read != 0 && elevation.TokenIsElevated == 0
    }
}

fn non_elevated_other_process(pid: u32) -> bool {
    if pid == 0 || pid == std::process::id() {
        return false;
    }
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let mut token = null_mut();
        let ok = OpenProcessToken(process, TOKEN_QUERY, &mut token) != 0;
        CloseHandle(process);
        if !ok {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut len = 0;
        let read = GetTokenInformation(
            token,
            TokenElevation,
            (&raw mut elevation).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        );
        CloseHandle(token);
        read != 0 && elevation.TokenIsElevated == 0
    }
}

fn is_password_control(hwnd: HWND) -> bool {
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_STYLE);
        if style & ES_PASSWORD != 0 {
            return true;
        }
        let mut mask = 0;
        if matches!(
            class(hwnd).as_str(),
            "edit" | "richeditd2dpt" | "richeditd2d" | "richedit50w"
        ) && SendMessageTimeoutW(
            hwnd,
            EM_GETPASSWORDCHAR,
            0,
            0,
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            60,
            &mut mask,
        ) != 0
            && mask != 0
        {
            return true;
        }
        false
    }
}

fn writable(hwnd: HWND) -> bool {
    if !matches!(
        class(hwnd).as_str(),
        "edit" | "richeditd2dpt" | "richeditd2d" | "richedit50w"
    ) {
        return false;
    }
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_STYLE);
        let mut mask = 0;
        style & ES_MULTILINE != 0
            && style & (ES_PASSWORD | ES_READONLY | WS_DISABLED as i32) == 0
            && IsWindowVisible(hwnd) != 0
            && IsWindowEnabled(hwnd) != 0
            && SendMessageTimeoutW(
                hwnd,
                EM_GETPASSWORDCHAR,
                0,
                0,
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                60,
                &mut mask,
            ) != 0
            && mask == 0
    }
}

/// Strict Gate 2 snapshot: allows only the system Notepad editor.
pub fn snapshot() -> Option<Target> {
    let generation = GENERATION.load(Ordering::SeqCst);
    unsafe {
        let window = GetForegroundWindow();
        if window.is_null() || class(window) != "notepad" {
            return None;
        }
        let mut pid = 0;
        let thread = GetWindowThreadProcessId(window, &mut pid);
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if thread == 0 || GetGUIThreadInfo(thread, &mut info) == 0 || info.hwndActive != window {
            return None;
        }
        let editor = info.hwndFocus;
        let mut owner = 0;
        if editor.is_null()
            || GetAncestor(editor, GA_ROOT) != window
            || GetWindowThreadProcessId(editor, &mut owner) != thread
            || owner != pid
            || !eligible_process(pid)
            || !writable(editor)
            || GetForegroundWindow() != window
            || generation != GENERATION.load(Ordering::SeqCst)
        {
            return None;
        }
        Some(Target {
            window: window as usize,
            editor: editor as usize,
            pid,
            thread,
            generation,
            strict_notepad: true,
        })
    }
}

/// Permissive snapshot for user-opted "Allow editable apps" mode.
/// Still refuses elevated processes, password controls, and TypeFast's own window.
pub fn snapshot_editable() -> Option<Target> {
    let generation = GENERATION.load(Ordering::SeqCst);
    unsafe {
        let window = GetForegroundWindow();
        if window.is_null() {
            return None;
        }
        let mut pid = 0;
        let thread = GetWindowThreadProcessId(window, &mut pid);
        if thread == 0 || !non_elevated_other_process(pid) {
            return None;
        }
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let editor = if GetGUIThreadInfo(thread, &mut info) != 0 && !info.hwndFocus.is_null() {
            info.hwndFocus
        } else {
            window
        };
        if is_password_control(editor) || IsWindowEnabled(editor) == 0 {
            return None;
        }
        if GetForegroundWindow() != window || generation != GENERATION.load(Ordering::SeqCst) {
            return None;
        }
        Some(Target {
            window: window as usize,
            editor: editor as usize,
            pid,
            thread,
            generation,
            strict_notepad: false,
        })
    }
}

pub fn foreground_is_self() -> bool {
    unsafe {
        let window = GetForegroundWindow();
        if window.is_null() {
            return true;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(window, &mut pid);
        pid == std::process::id()
    }
}

#[cfg(test)]
fn inputs(text: &str) -> Option<Vec<INPUT>> {
    if text.trim().is_empty()
        || text
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        || text.encode_utf16().count() > 256
    {
        return None;
    }
    Some(
        text.encode_utf16()
            .flat_map(|unit| {
                [0, KEYEVENTF_KEYUP].map(|flag| INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wScan: unit,
                            dwFlags: KEYEVENTF_UNICODE | flag,
                            ..Default::default()
                        },
                    },
                })
            })
            .collect(),
    )
}

pub fn modifiers() -> bool {
    [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
        .into_iter()
        .any(|k| unsafe { GetAsyncKeyState(k.into()) } < 0)
}

const CF_UNICODETEXT_FMT: u32 = 13;

fn clipboard_write_utf16(text: &str, exclude_from_history: bool) -> bool {
    let utf16: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let byte_len = utf16.len() * size_of::<u16>();
    unsafe {
        if EmptyClipboard() == 0 {
            return false;
        }
        let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
        if hmem.is_null() {
            return false;
        }
        let ptr = GlobalLock(hmem) as *mut u16;
        if ptr.is_null() {
            GlobalFree(hmem);
            return false;
        }
        std::ptr::copy_nonoverlapping(utf16.as_ptr(), ptr, utf16.len());
        GlobalUnlock(hmem);
        if SetClipboardData(CF_UNICODETEXT_FMT, hmem as HANDLE).is_null() {
            GlobalFree(hmem);
            return false;
        }
        if exclude_from_history {
            let name: Vec<u16> = "ExcludeClipboardContentFromMonitorProcessing\0"
                .encode_utf16()
                .collect();
            let fmt = RegisterClipboardFormatW(name.as_ptr());
            if fmt != 0 {
                let flag = GlobalAlloc(GMEM_MOVEABLE, size_of::<u32>());
                if !flag.is_null() {
                    let p = GlobalLock(flag) as *mut u32;
                    if !p.is_null() {
                        *p = 0;
                        GlobalUnlock(flag);
                        if SetClipboardData(fmt, flag as HANDLE).is_null() {
                            GlobalFree(flag);
                        }
                    } else {
                        GlobalFree(flag);
                    }
                }
            }
        }
        true
    }
}

fn target_still_matches(target: Target) -> bool {
    if GENERATION.load(Ordering::SeqCst) != target.generation {
        return false;
    }
    if target.strict_notepad {
        snapshot() == Some(target)
    } else {
        snapshot_editable().is_some_and(|cur| cur.window == target.window && cur.pid == target.pid)
    }
}

/// Attempts fast, automatic Ctrl+V paste (works in Electron/Antigravity, Chrome, VS Code, Notepad, etc.).
/// Safely saves and restores any previous plain-text clipboard content.
/// Returns `None` if clipboard holds non-text data or couldn't be opened so caller can fall back to `SendInput`.
fn try_clipboard_paste(target: Target, text: &str) -> Option<Outcome> {
    let mut previous_text: Option<String> = None;
    let opened = unsafe {
        let mut ok = false;
        for _ in 0..15 {
            if OpenClipboard(null_mut()) != 0 {
                ok = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(12));
        }
        ok
    };
    if !opened {
        return None;
    }

    // Only use clipboard paste when current clipboard is empty or plain Unicode text
    let can_replace = unsafe {
        let has_unicode = IsClipboardFormatAvailable(CF_UNICODETEXT_FMT) != 0;
        let has_image = IsClipboardFormatAvailable(2) != 0 // CF_BITMAP
            || IsClipboardFormatAvailable(8) != 0 // CF_DIB
            || IsClipboardFormatAvailable(15) != 0; // CF_HDROP
        if has_image && !has_unicode {
            false
        } else if has_unicode {
            let h = GetClipboardData(CF_UNICODETEXT_FMT);
            if !h.is_null() {
                let p = GlobalLock(h) as *const u16;
                if !p.is_null() {
                    let mut len = 0usize;
                    while len < 1_000_000 && *p.add(len) != 0 {
                        len += 1;
                    }
                    let slice = std::slice::from_raw_parts(p, len);
                    previous_text = Some(String::from_utf16_lossy(slice));
                    GlobalUnlock(h);
                }
            }
            true
        } else {
            true
        }
    };

    if !can_replace {
        unsafe {
            CloseClipboard();
        }
        return None;
    }

    let wrote = clipboard_write_utf16(text, true);
    let seq_after_write = unsafe { GetClipboardSequenceNumber() };
    unsafe {
        CloseClipboard();
    }
    if !wrote {
        return None;
    }

    // Verify target still has focus before automatically dispatching paste
    if !target_still_matches(target) {
        return Some(Outcome::Blocked);
    }

    // Dispatch Ctrl+V
    let chord = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_CONTROL,
                    dwFlags: 0,
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: b'V' as u16,
                    dwFlags: 0,
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: b'V' as u16,
                    dwFlags: KEYEVENTF_KEYUP,
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_CONTROL,
                    dwFlags: KEYEVENTF_KEYUP,
                    ..Default::default()
                },
            },
        },
    ];

    let sent = unsafe { SendInput(chord.len() as u32, chord.as_ptr(), size_of::<INPUT>() as i32) };
    // Restore previous clipboard text shortly after paste finishes (only if nothing else changed it)
    if let Some(prev) = previous_text {
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(650));
            unsafe {
                if GetClipboardSequenceNumber() == seq_after_write && OpenClipboard(null_mut()) != 0
                {
                    let _ = clipboard_write_utf16(&prev, false);
                    CloseClipboard();
                }
            }
        });
    }

    if sent as usize == chord.len() {
        Some(Outcome::Sent)
    } else if sent == 0 {
        Some(Outcome::Blocked)
    } else {
        Some(Outcome::Partial)
    }
}

pub fn deliver(target: Target, text: &str) -> Outcome {
    let cleaned = text.replace("\r\n", "\n").replace('\r', "");
    if cleaned.trim().is_empty() {
        return Outcome::Blocked;
    }
    // Wait briefly for toggle shortcut modifiers (e.g. Ctrl+Space) to be released
    for _ in 0..60 {
        if !modifiers() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    if modifiers() || !target_still_matches(target) {
        return Outcome::Blocked;
    }

    // Prefer Ctrl+V paste for universal Electron/Antigravity/browser/VS Code/Notepad compatibility
    if let Some(outcome) = try_clipboard_paste(target, &cleaned) {
        return outcome;
    }

    // Fallback: build chunked Unicode INPUT batches
    let mut batches: Vec<Vec<INPUT>> = Vec::new();
    let mut cur: Vec<INPUT> = Vec::new();
    for ch in cleaned.chars() {
        if ch == '\n' {
            for flag in [0, KEYEVENTF_KEYUP] {
                cur.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VK_RETURN,
                            dwFlags: flag,
                            ..Default::default()
                        },
                    },
                });
            }
        } else if ch == '\t' {
            for flag in [0, KEYEVENTF_KEYUP] {
                cur.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VK_TAB,
                            dwFlags: flag,
                            ..Default::default()
                        },
                    },
                });
            }
        } else if ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}') {
            continue;
        } else {
            let mut buf = [0u16; 2];
            for &mut unit in ch.encode_utf16(&mut buf) {
                for flag in [0, KEYEVENTF_KEYUP] {
                    cur.push(INPUT {
                        r#type: INPUT_KEYBOARD,
                        Anonymous: INPUT_0 {
                            ki: KEYBDINPUT {
                                wScan: unit,
                                dwFlags: KEYEVENTF_UNICODE | flag,
                                ..Default::default()
                            },
                        },
                    });
                }
            }
        }
        if cur.len() >= 240 {
            batches.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        batches.push(cur);
    }
    if batches.is_empty() {
        return Outcome::Blocked;
    }

    let mut total_sent = 0usize;
    let total_expected: usize = batches.iter().map(|b| b.len()).sum();
    for (idx, events) in batches.iter().enumerate() {
        if idx > 0 && (modifiers() || !target_still_matches(target)) {
            return if total_sent == 0 {
                Outcome::Blocked
            } else {
                Outcome::Partial
            };
        }
        let sent = unsafe {
            SendInput(
                events.len() as u32,
                events.as_ptr(),
                size_of::<INPUT>() as i32,
            )
        };
        total_sent += sent as usize;
        if sent as usize != events.len() {
            return if total_sent == 0 {
                Outcome::Blocked
            } else {
                Outcome::Partial
            };
        }
    }
    if total_sent == total_expected {
        Outcome::Sent
    } else {
        Outcome::Partial
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_and_limits() {
        let data = inputs("ب🦀").unwrap();
        assert_eq!(data.len(), 6);
        for (pair, u) in data.chunks_exact(2).zip("ب🦀".encode_utf16()) {
            unsafe {
                assert_eq!(pair[0].Anonymous.ki.wScan, u);
                assert_eq!(
                    pair[1].Anonymous.ki.dwFlags,
                    KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
                );
            }
        }
        for t in ["", "a\nb", "\t", "\u{2028}", &"a".repeat(257)] {
            assert!(inputs(t).is_none());
        }
    }
    #[test]
    fn rejects_impostors() {
        assert!(!system_notepad(r"C:\Users\someone\notepad.exe"));
        assert!(!eligible_process(std::process::id()));
    }
}
