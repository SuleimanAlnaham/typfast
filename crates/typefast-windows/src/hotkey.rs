use anyhow::{Result, anyhow};
use std::{
    ptr::null_mut,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering},
        mpsc::Sender,
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutSpec {
    pub vk: u32,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    /// If true, press once to start recording / open pill and press again to stop & paste.
    /// If false, hold the key to record and release to stop & paste.
    pub toggle: bool,
}

impl ShortcutSpec {
    pub fn right_ctrl_hold() -> Self {
        Self {
            vk: VK_RCONTROL as u32,
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
            toggle: false,
        }
    }

    pub fn ctrl_space_toggle() -> Self {
        Self {
            vk: VK_SPACE as u32,
            ctrl: true,
            alt: false,
            shift: false,
            win: false,
            toggle: true,
        }
    }

    pub fn pending_default() -> Self {
        Self {
            vk: VK_SPACE as u32,
            ctrl: true,
            alt: false,
            shift: true,
            win: false,
            toggle: true,
        }
    }

    pub fn translate_default() -> Self {
        Self {
            vk: VK_SPACE as u32,
            ctrl: false,
            alt: false,
            shift: true,
            win: false,
            toggle: true,
        }
    }

    pub fn is_modifier_vk(vk: u32) -> bool {
        matches!(
            vk as u16,
            VK_LCONTROL
                | VK_RCONTROL
                | VK_CONTROL
                | VK_LSHIFT
                | VK_RSHIFT
                | VK_SHIFT
                | VK_LMENU
                | VK_RMENU
                | VK_MENU
                | VK_LWIN
                | VK_RWIN
        )
    }

    pub fn display_name(&self) -> String {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".to_owned());
        }
        if self.alt {
            parts.push("Alt".to_owned());
        }
        if self.shift {
            parts.push("Shift".to_owned());
        }
        if self.win {
            parts.push("Win".to_owned());
        }
        parts.push(vk_label(self.vk));
        parts.join(" + ")
    }
}

pub fn vk_label(vk: u32) -> String {
    match vk as u16 {
        VK_RCONTROL => "Right Ctrl".into(),
        VK_LCONTROL => "Left Ctrl".into(),
        VK_RMENU => "Right Alt".into(),
        VK_LMENU => "Left Alt".into(),
        VK_SPACE => "Space".into(),
        VK_RETURN => "Enter".into(),
        VK_TAB => "Tab".into(),
        VK_ESCAPE => "Esc".into(),
        VK_BACK => "Backspace".into(),
        VK_DELETE => "Delete".into(),
        VK_INSERT => "Insert".into(),
        VK_HOME => "Home".into(),
        VK_END => "End".into(),
        VK_PRIOR => "PageUp".into(),
        VK_NEXT => "PageDown".into(),
        VK_OEM_3 => "`".into(),
        0x30..=0x39 => ((vk as u8) as char).to_string(),
        0x41..=0x5A => ((vk as u8) as char).to_string(),
        v if v >= VK_F1 && v <= VK_F12 => format!("F{}", v - VK_F1 + 1),
        other => format!("Key 0x{other:02X}"),
    }
}

#[derive(Debug, Clone)]
pub struct HookConfig {
    pub trigger: ShortcutSpec,
    pub pending: ShortcutSpec,
    pub translate: ShortcutSpec,
}

impl Default for HookConfig {
    fn default() -> Self {
        Self {
            trigger: ShortcutSpec::right_ctrl_hold(),
            pending: ShortcutSpec::pending_default(),
            translate: ShortcutSpec::translate_default(),
        }
    }
}

struct State {
    tx: Sender<Event>,
    pressed: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    rctrl_down: bool,
    lctrl_down: bool,
    lshift_down: bool,
    rshift_down: bool,
    lalt_down: bool,
    ralt_down: bool,
    lwin_down: bool,
    rwin_down: bool,
    trigger_held: bool,
    translate_held: bool,
    recording_active: Arc<AtomicBool>,
}

#[derive(Debug, Clone)]
pub enum Event {
    RightCtrl(Instant, bool),
    TriggerToggle,
    TranslateToggle,
    Cancel,
    Pending,
    CapturedTrigger(ShortcutSpec),
    CapturedPending(ShortcutSpec),
    CapturedTranslate(ShortcutSpec),
}

static STATE: AtomicPtr<State> = AtomicPtr::new(null_mut());
static CONFIG: OnceLock<Mutex<HookConfig>> = OnceLock::new();
static CAPTURE_MODE: AtomicU32 = AtomicU32::new(0); // 0 = off, 1 = trigger, 2 = pending, 3 = translate

fn config() -> &'static Mutex<HookConfig> {
    CONFIG.get_or_init(|| Mutex::new(HookConfig::default()))
}

pub fn set_config(cfg: HookConfig) {
    *config().lock().unwrap() = cfg;
}

pub fn begin_capture_trigger() {
    CAPTURE_MODE.store(1, Ordering::Release);
}

pub fn begin_capture_pending() {
    CAPTURE_MODE.store(2, Ordering::Release);
}

pub fn begin_capture_translate() {
    CAPTURE_MODE.store(3, Ordering::Release);
}

pub fn cancel_capture() {
    CAPTURE_MODE.store(0, Ordering::Release);
}

fn combo_matches(spec: &ShortcutSpec, vk: u32, ctrl: bool, alt: bool, shift: bool, win: bool) -> bool {
    if ShortcutSpec::is_modifier_vk(spec.vk) {
        vk == spec.vk && !alt && !shift && !win
    } else {
        vk == spec.vk
            && ctrl == spec.ctrl
            && alt == spec.alt
            && shift == spec.shift
            && win == spec.win
    }
}

unsafe extern "system" fn callback(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code < 0 {
        return unsafe { CallNextHookEx(null_mut(), code, w, l) };
    }
    let ptr = STATE.load(Ordering::Acquire);
    if ptr.is_null() {
        return unsafe { CallNextHookEx(null_mut(), code, w, l) };
    }
    let k = unsafe { &*(l as *const KBDLLHOOKSTRUCT) };
    if k.flags & LLKHF_INJECTED == 0 {
        let s = unsafe { &mut *ptr };
        let msg = w as u32;
        let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        if down || up {
            let vk = k.vkCode;
            let was_rctrl = s.rctrl_down;
            match vk as u16 {
                VK_LCONTROL => s.lctrl_down = down,
                VK_RCONTROL => s.rctrl_down = down,
                VK_LSHIFT => s.lshift_down = down,
                VK_RSHIFT => s.rshift_down = down,
                VK_LMENU => s.lalt_down = down,
                VK_RMENU => s.ralt_down = down,
                VK_LWIN => s.lwin_down = down,
                VK_RWIN => s.rwin_down = down,
                _ => {}
            }

            let ctrl = s.lctrl_down || s.rctrl_down;
            let shift = s.lshift_down || s.rshift_down;
            let alt = s.lalt_down || s.ralt_down;
            let win = s.lwin_down || s.rwin_down;

            // Live shortcut capture mode from the Shortcuts page
            let cap = CAPTURE_MODE.load(Ordering::Acquire);
            if cap != 0 && down {
                if vk == VK_ESCAPE as u32 {
                    CAPTURE_MODE.store(0, Ordering::Release);
                    return 1;
                }
                let standalone_allowed = vk == VK_RCONTROL as u32 || vk == VK_RMENU as u32;
                if !ShortcutSpec::is_modifier_vk(vk) || standalone_allowed {
                    let is_rctrl = vk == VK_RCONTROL as u32;
                    let spec = ShortcutSpec {
                        vk,
                        ctrl: if standalone_allowed { false } else { ctrl },
                        alt: if standalone_allowed { false } else { alt },
                        shift: if standalone_allowed { false } else { shift },
                        win: if standalone_allowed { false } else { win },
                        toggle: !is_rctrl,
                    };
                    CAPTURE_MODE.store(0, Ordering::Release);
                    if cap == 1 {
                        let _ = s.tx.send(Event::CapturedTrigger(spec));
                    } else if cap == 2 {
                        let _ = s.tx.send(Event::CapturedPending(spec));
                    } else {
                        let _ = s.tx.send(Event::CapturedTranslate(spec));
                    }
                    return 1;
                }
            }

            let cfg = config().lock().unwrap().clone();

            // Check pending paste shortcut first (e.g. Ctrl+Shift+Space)
            if down
                && combo_matches(&cfg.pending, vk, ctrl, alt, shift, win)
                && !ShortcutSpec::is_modifier_vk(cfg.pending.vk)
            {
                let _ = s.tx.send(Event::Pending);
                return 1;
            }

            // Check Escape to cancel active recording (in either hold or toggle mode)
            if down
                && vk == VK_ESCAPE as u32
                && (s.trigger_held || s.translate_held || s.recording_active.load(Ordering::Acquire))
            {
                s.cancel.store(true, Ordering::Release);
                s.pressed.store(false, Ordering::Release);
                s.trigger_held = false;
                s.translate_held = false;
                let _ = s.tx.send(Event::Cancel);
                return unsafe { CallNextHookEx(null_mut(), code, w, l) };
            }

            // Check Transcribe + Translate shortcut (default Shift+Space)
            let translate = &cfg.translate;
            if !ShortcutSpec::is_modifier_vk(translate.vk) {
                if down && combo_matches(translate, vk, ctrl, alt, shift, win) {
                    if !s.translate_held {
                        s.translate_held = true;
                        let _ = s.tx.send(Event::TranslateToggle);
                    }
                    return 1;
                } else if up && vk == translate.vk && s.translate_held {
                    s.translate_held = false;
                }
            }

            let trigger = &cfg.trigger;
            if trigger.toggle {
                if down && combo_matches(trigger, vk, ctrl, alt, shift, win) {
                    // Ignore key repeat while the key is already held
                    if !s.trigger_held {
                        s.trigger_held = true;
                        let _ = s.tx.send(Event::TriggerToggle);
                    }
                    // Consume combo chords like Ctrl+Space / Alt+Space so Windows doesn't steal them
                    if !ShortcutSpec::is_modifier_vk(trigger.vk) {
                        return 1;
                    }
                } else if up && vk == trigger.vk {
                    s.trigger_held = false;
                }
            } else {
                // Hold-to-talk mode (default Right Ctrl)
                if vk == trigger.vk {
                    let is_rctrl = vk == VK_RCONTROL as u32;
                    let start_ok = if is_rctrl {
                        down && !was_rctrl
                    } else {
                        down && !s.trigger_held && combo_matches(trigger, vk, ctrl, alt, shift, win)
                    };
                    if start_ok {
                        s.trigger_held = true;
                        s.cancel.store(false, Ordering::Release);
                        s.pressed.store(true, Ordering::Release);
                        let _ = s.tx.send(Event::RightCtrl(Instant::now(), true));
                    } else if up && s.trigger_held {
                        s.trigger_held = false;
                        s.pressed.store(false, Ordering::Release);
                        let _ = s.tx.send(Event::RightCtrl(Instant::now(), false));
                    }
                } else if down && s.trigger_held && !ShortcutSpec::is_modifier_vk(vk) {
                    // User pressed Right Ctrl + another key (e.g. Right Ctrl+C) -> cancel dictation
                    s.cancel.store(true, Ordering::Release);
                    let _ = s.tx.send(Event::Cancel);
                }
            }
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, w, l) }
}

pub struct Hook {
    pub pressed: Arc<AtomicBool>,
    pub cancelled: Arc<AtomicBool>,
    pub stop: Arc<AtomicBool>,
    tid: Arc<AtomicU32>,
}

impl Drop for Hook {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let id = self.tid.load(Ordering::Acquire);
        if id != 0 {
            unsafe {
                PostThreadMessageW(id, WM_QUIT, 0, 0);
            }
        }
    }
}

pub fn start(tx: Sender<Event>) -> Result<Hook> {
    start_with_recording_flag(tx, Arc::new(AtomicBool::new(false)))
}

pub fn start_with_recording_flag(
    tx: Sender<Event>,
    recording_active: Arc<AtomicBool>,
) -> Result<Hook> {
    if !STATE.load(Ordering::Acquire).is_null() {
        return Err(anyhow!("Keyboard hook is already running"));
    }
    let pressed = Arc::new(AtomicBool::new(false));
    let cancelled = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));
    let tid = Arc::new(AtomicU32::new(0));
    let p = pressed.clone();
    let c = cancelled.clone();
    let z = stop.clone();
    let id = tid.clone();
    let failed = Arc::new(AtomicBool::new(false));
    let fail_flag = failed.clone();

    thread::Builder::new()
        .name("typefast-hotkey".into())
        .spawn(move || unsafe {
            let state = Box::new(State {
                tx,
                pressed: p,
                cancel: c,
                rctrl_down: false,
                lctrl_down: false,
                lshift_down: false,
                rshift_down: false,
                lalt_down: false,
                ralt_down: false,
                lwin_down: false,
                rwin_down: false,
                trigger_held: false,
                translate_held: false,
                recording_active,
            });
            let raw = Box::into_raw(state);
            if STATE
                .compare_exchange(null_mut(), raw, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                drop(Box::from_raw(raw));
                fail_flag.store(true, Ordering::Release);
                return;
            }
            let module = GetModuleHandleW(std::ptr::null());
            let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(callback), module, 0);
            if hook.is_null() {
                STATE.store(null_mut(), Ordering::Release);
                drop(Box::from_raw(raw));
                fail_flag.store(true, Ordering::Release);
                return;
            }
            id.store(GetCurrentThreadId(), Ordering::Release);
            let mut msg = MSG::default();
            while !z.load(Ordering::Acquire) && GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            UnhookWindowsHookEx(hook);
            STATE.store(null_mut(), Ordering::Release);
            drop(Box::from_raw(raw));
        })?;

    for _ in 0..100 {
        if failed.load(Ordering::Acquire) {
            return Err(anyhow!("Could not install global keyboard hook"));
        }
        if tid.load(Ordering::Acquire) != 0 {
            thread::sleep(Duration::from_millis(15));
            return Ok(Hook {
                pressed,
                cancelled,
                stop,
                tid,
            });
        }
        thread::sleep(Duration::from_millis(10));
    }
    Err(anyhow!("Keyboard hook thread did not start"))
}
