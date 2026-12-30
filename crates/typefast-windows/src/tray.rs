//! Lightweight native Windows system tray icon & background window show/hide helpers.
//! Keeps TypeFast alive in the background when the user closes the main window so the
//! global hotkey and floating pill continue to work anytime.
use std::{
    ffi::OsStr,
    os::windows::ffi::OsStrExt,
    ptr::null_mut,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::Sender,
    },
    thread,
};
use windows_sys::Win32::{
    Foundation::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{Shell::*, WindowsAndMessaging::*},
};

const WM_TRAYICON: u32 = WM_APP + 40;
const ID_TRAY_OPEN: usize = 1001;
const ID_TRAY_RECORD: usize = 1002;
const ID_TRAY_QUIT: usize = 1003;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayEvent {
    Open,
    ToggleRecord,
    Quit,
}

static TRAY_TX: OnceLock<Sender<TrayEvent>> = OnceLock::new();
static TRAY_STARTED: AtomicBool = AtomicBool::new(false);
static MAIN_HWND: AtomicUsize = AtomicUsize::new(0);
static TRAY_HWND: AtomicUsize = AtomicUsize::new(0);

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain([0]).collect()
}

/// Finds and stores the main TypeFast window HWND (belongs to current process, visible top-level).
pub fn find_main_window() -> Option<HWND> {
    let cached = MAIN_HWND.load(Ordering::Acquire);
    if cached != 0 && unsafe { IsWindow(cached as HWND) } != 0 {
        return Some(cached as HWND);
    }
    struct Finder {
        pid: u32,
        found: HWND,
    }
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> windows_sys::core::BOOL {
        let f = unsafe { &mut *(lparam as *mut Finder) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid == f.pid && unsafe { GetWindow(hwnd, GW_OWNER) }.is_null() {
            let mut title = [0u16; 64];
            let n = unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32) };
            if n > 0 {
                let s = String::from_utf16_lossy(&title[..n as usize]);
                if s.contains("TaypFast") || s.contains("TypeFast") {
                    f.found = hwnd;
                    return 0;
                }
            }
        }
        1
    }
    let mut finder = Finder {
        pid: std::process::id(),
        found: null_mut(),
    };
    unsafe {
        EnumWindows(Some(enum_proc), (&raw mut finder) as LPARAM);
    }
    if !finder.found.is_null() {
        MAIN_HWND.store(finder.found as usize, Ordering::Release);
        Some(finder.found)
    } else {
        None
    }
}

pub fn hide_main_window() {
    if let Some(hwnd) = find_main_window() {
        unsafe {
            ShowWindow(hwnd, SW_HIDE);
        }
    }
}

pub fn show_main_window() {
    if let Some(hwnd) = find_main_window() {
        unsafe {
            ShowWindow(hwnd, SW_SHOW);
            ShowWindow(hwnd, SW_RESTORE);
            SetForegroundWindow(hwnd);
        }
    }
}

pub fn start(tx: Sender<TrayEvent>) {
    let _ = TRAY_TX.set(tx);
    if TRAY_STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    thread::Builder::new()
        .name("typefast-tray".into())
        .spawn(|| unsafe {
            let class = wide("TypeFastTrayHost");
            let module = GetModuleHandleW(null_mut());
            let wc = WNDCLASSW {
                lpfnWndProc: Some(tray_proc),
                hInstance: module,
                lpszClassName: class.as_ptr(),
                ..Default::default()
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                null_mut(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                module,
                null_mut(),
            );
            if hwnd.is_null() {
                return;
            }
            TRAY_HWND.store(hwnd as usize, Ordering::Release);

            let custom_icon = LoadIconW(module, 1usize as *const u16);
            let tray_icon = if !custom_icon.is_null() {
                custom_icon
            } else {
                LoadIconW(null_mut(), IDI_APPLICATION)
            };
            let mut nid = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: 1,
                uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
                uCallbackMessage: WM_TRAYICON,
                hIcon: tray_icon,
                ..Default::default()
            };
            let tip = wide("TaypFast • Running in background");
            let copy_len = tip.len().min(nid.szTip.len());
            nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);
            Shell_NotifyIconW(NIM_ADD, &nid);

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            Shell_NotifyIconW(NIM_DELETE, &nid);
        })
        .ok();
}

unsafe extern "system" fn tray_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_TRAYICON => {
            let ev = l as u32;
            if ev == WM_LBUTTONDBLCLK || ev == WM_LBUTTONUP {
                show_main_window();
                if let Some(tx) = TRAY_TX.get() {
                    let _ = tx.send(TrayEvent::Open);
                }
            } else if ev == WM_RBUTTONUP {
                unsafe {
                    let menu = CreatePopupMenu();
                    if !menu.is_null() {
                        let open_w = wide("Open TaypFast");
                        let rec_w = wide("Start / Stop Dictation");
                        let quit_w = wide("Quit TaypFast");
                        AppendMenuW(menu, MF_STRING, ID_TRAY_OPEN, open_w.as_ptr());
                        AppendMenuW(menu, MF_STRING, ID_TRAY_RECORD, rec_w.as_ptr());
                        AppendMenuW(menu, MF_SEPARATOR, 0, null_mut());
                        AppendMenuW(menu, MF_STRING, ID_TRAY_QUIT, quit_w.as_ptr());
                        let mut pt = POINT::default();
                        GetCursorPos(&mut pt);
                        SetForegroundWindow(h);
                        let cmd = TrackPopupMenu(
                            menu,
                            TPM_RETURNCMD | TPM_NONOTIFY | TPM_BOTTOMALIGN | TPM_RIGHTALIGN,
                            pt.x,
                            pt.y,
                            0,
                            h,
                            null_mut(),
                        );
                        DestroyMenu(menu);
                        match cmd as usize {
                            ID_TRAY_OPEN => {
                                show_main_window();
                                if let Some(tx) = TRAY_TX.get() {
                                    let _ = tx.send(TrayEvent::Open);
                                }
                            }
                            ID_TRAY_RECORD => {
                                if let Some(tx) = TRAY_TX.get() {
                                    let _ = tx.send(TrayEvent::ToggleRecord);
                                }
                            }
                            ID_TRAY_QUIT => {
                                if let Some(tx) = TRAY_TX.get() {
                                    let _ = tx.send(TrayEvent::Quit);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            0
        }
        _ => unsafe { DefWindowProcW(h, m, w, l) },
    }
}
