//! Layered, topmost capsule pill window running on its own Win32 message-loop thread.
//! Uses `UpdateLayeredWindow` with a 32-bit premultiplied ARGB DIB section and SDF
//! anti-aliasing so the fully rounded corners and outside animated border stroke are
//! silky smooth with zero halos or artifacts behind the window.
//! Never activates or steals focus from the foreground application.
use std::{
    f32::consts::PI,
    ffi::OsStr,
    os::windows::ffi::OsStrExt,
    ptr::null_mut,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::*,
};

const WM_APP_SHOW: u32 = WM_APP + 1;
const WM_APP_HIDE: u32 = WM_APP + 2;
const WM_APP_UPDATE: u32 = WM_APP + 3;
const TIMER_ANIM: usize = 1;
const ANIM_INTERVAL_MS: u32 = 25; // ~40 FPS smooth border orbit & waveform
const GLOW_PAD: i32 = 14; // generous transparent margin for rich outside glow + stroke
const STROKE_W: f32 = 2.6; // outside animated border thickness (px)
const WAVE_SAMPLES: usize = 48;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OverlayDisplayMode {
    #[default]
    Text,
    Waveform,
}

#[derive(Debug, Clone, Copy)]
pub struct OverlayTheme {
    pub bg_rgb: u32,
    pub accent_rgb: u32,
    pub text_rgb: u32,
    pub muted_rgb: u32,
    pub alpha: u8,
    pub width: i32,
    pub height: i32,
    pub display_mode: OverlayDisplayMode,
}

impl Default for OverlayTheme {
    fn default() -> Self {
        Self {
            bg_rgb: 0x181922,
            accent_rgb: 0x6655d9,
            text_rgb: 0xf1f2f8,
            muted_rgb: 0x9aa0b8,
            alpha: 245,
            width: 340,
            height: 52,
            display_mode: OverlayDisplayMode::Text,
        }
    }
}

fn unpack_rgb(c: u32) -> (f32, f32, f32) {
    (
        ((c >> 16) & 0xff) as f32,
        ((c >> 8) & 0xff) as f32,
        (c & 0xff) as f32,
    )
}

fn pack_rgb(r: f32, g: f32, b: f32) -> u32 {
    let ri = r.clamp(0.0, 255.0).round() as u32;
    let gi = g.clamp(0.0, 255.0).round() as u32;
    let bi = b.clamp(0.0, 255.0).round() as u32;
    (ri << 16) | (gi << 8) | bi
}

fn blend_rgb(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    let (ar, ag, ab) = unpack_rgb(a);
    let (br, bg, bb) = unpack_rgb(b);
    pack_rgb(ar * inv + br * t, ag * inv + bg * t, ab * inv + bb * t)
}

fn lighten_rgb(c: u32, amount: f32) -> u32 {
    blend_rgb(c, 0xffffff, amount)
}

fn premultiply_bgra(rgb: u32, alpha: f32) -> u32 {
    let a = alpha.clamp(0.0, 1.0);
    let (r, g, b) = unpack_rgb(rgb);
    let ai = (a * 255.0).round() as u32;
    let ri = (r * a).round() as u32;
    let gi = (g * a).round() as u32;
    let bi = (b * a).round() as u32;
    (ai << 24) | (ri << 16) | (gi << 8) | bi
}

/// Alpha-composite a premultiplied foreground pixel (rgb, fg_a) over an existing BGRA pixel.
fn composite_over(dst: u32, fg_rgb: u32, fg_a: f32) -> u32 {
    let fa = fg_a.clamp(0.0, 1.0);
    if fa <= 0.001 {
        return dst;
    }
    let da = ((dst >> 24) & 0xff) as f32 / 255.0;
    let dr = ((dst >> 16) & 0xff) as f32;
    let dg = ((dst >> 8) & 0xff) as f32;
    let db = (dst & 0xff) as f32;
    let (fr, fg, fb) = unpack_rgb(fg_rgb);
    let inv = 1.0 - fa;
    let out_a = fa + da * inv;
    let out_r = (fr * fa + dr * inv).clamp(0.0, 255.0).round() as u32;
    let out_g = (fg * fa + dg * inv).clamp(0.0, 255.0).round() as u32;
    let out_b = (fb * fa + db * inv).clamp(0.0, 255.0).round() as u32;
    let out_ai = (out_a * 255.0).clamp(0.0, 255.0).round() as u32;
    (out_ai << 24) | (out_r << 16) | (out_g << 8) | out_b
}

#[derive(Clone)]
struct OverlayState {
    text: String,
    level: f32,
    wave: [f32; WAVE_SAMPLES],
    wave_idx: usize,
    seconds: u64,
    accent_rgb: u32,
    bg_rgb: u32,
    text_rgb: u32,
    muted_rgb: u32,
    bar_bg_rgb: u32,
    alpha: u8,
    width: i32,
    height: i32,
    display_mode: OverlayDisplayMode,
    show_timer: bool,
    flash_active: bool,
    phase: f32,
    processing: bool,
}

impl Default for OverlayState {
    fn default() -> Self {
        let t = OverlayTheme::default();
        Self {
            text: "Listening…".into(),
            level: 0.0,
            wave: [0.0; WAVE_SAMPLES],
            wave_idx: 0,
            seconds: 0,
            accent_rgb: t.accent_rgb,
            bg_rgb: t.bg_rgb,
            text_rgb: t.text_rgb,
            muted_rgb: t.muted_rgb,
            bar_bg_rgb: 0x323548,
            alpha: t.alpha,
            width: t.width,
            height: t.height,
            display_mode: t.display_mode,
            show_timer: true,
            flash_active: false,
            phase: 0.0,
            processing: false,
        }
    }
}

static HWND_ATOMIC: AtomicUsize = AtomicUsize::new(0);
static FLASH_GEN: AtomicU64 = AtomicU64::new(0);
static STARTED: OnceLock<()> = OnceLock::new();
static THEME: OnceLock<Mutex<OverlayTheme>> = OnceLock::new();
static STATE: OnceLock<Mutex<OverlayState>> = OnceLock::new();

fn theme_store() -> &'static Mutex<OverlayTheme> {
    THEME.get_or_init(|| Mutex::new(OverlayTheme::default()))
}

fn state() -> &'static Mutex<OverlayState> {
    STATE.get_or_init(|| Mutex::new(OverlayState::default()))
}

fn apply_theme_to_state(s: &mut OverlayState, t: OverlayTheme) {
    s.bg_rgb = t.bg_rgb;
    s.accent_rgb = t.accent_rgb;
    s.text_rgb = t.text_rgb;
    s.muted_rgb = t.muted_rgb;
    s.alpha = t.alpha.max(195);
    s.width = t.width.clamp(160, 640);
    s.height = t.height.clamp(38, 84);
    s.display_mode = t.display_mode;
    let lum = (((t.bg_rgb >> 16) & 0xff) * 299
        + ((t.bg_rgb >> 8) & 0xff) * 587
        + (t.bg_rgb & 0xff) * 114)
        / 1000;
    s.bar_bg_rgb = if lum > 140 { 0xd8dce6 } else { 0x323548 };
}

pub fn set_theme(theme: OverlayTheme) {
    *theme_store().lock().unwrap() = theme;
    {
        let mut s = state().lock().unwrap();
        apply_theme_to_state(&mut s, theme);
    }
    let h = HWND_ATOMIC.load(Ordering::Acquire);
    if h != 0 {
        unsafe {
            PostMessageW(h as HWND, WM_APP_UPDATE, 0, 0);
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain([0]).collect()
}

fn ensure_thread() {
    STARTED.get_or_init(|| {
        thread::Builder::new()
            .name("typefast-overlay".into())
            .spawn(|| unsafe {
                let class = wide("TypeFastOverlayPillV2");
                let module = GetModuleHandleW(null_mut());
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(wnd_proc),
                    hInstance: module,
                    lpszClassName: class.as_ptr(),
                    ..Default::default()
                };
                RegisterClassW(&wc);
                let hwnd = CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
                    class.as_ptr(),
                    null_mut(),
                    WS_POPUP,
                    0,
                    0,
                    360,
                    72,
                    null_mut(),
                    null_mut(),
                    module,
                    null_mut(),
                );
                if hwnd.is_null() {
                    return;
                }
                HWND_ATOMIC.store(hwnd as usize, Ordering::Release);
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            })
            .ok();
        for _ in 0..50 {
            if HWND_ATOMIC.load(Ordering::Acquire) != 0 {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
    });
}

pub fn start() {
    FLASH_GEN.fetch_add(1, Ordering::Relaxed);
    ensure_thread();
    let t = *theme_store().lock().unwrap();
    {
        let mut s = state().lock().unwrap();
        apply_theme_to_state(&mut s, t);
        s.text = "Listening…".into();
        s.level = 0.0;
        s.wave = [0.0; WAVE_SAMPLES];
        s.seconds = 0;
        s.show_timer = true;
        s.flash_active = false;
        s.processing = false;
    }
    let h = HWND_ATOMIC.load(Ordering::Acquire);
    if h != 0 {
        unsafe {
            PostMessageW(h as HWND, WM_APP_SHOW, 0, 0);
        }
    }
}

pub fn update(seconds: u64, text: &str) {
    update_with_level(seconds, 0.0, text, false);
}

pub fn update_with_level(seconds: u64, level: f32, text: &str, processing: bool) {
    ensure_thread();
    let t = *theme_store().lock().unwrap();
    {
        let mut s = state().lock().unwrap();
        apply_theme_to_state(&mut s, t);
        s.seconds = seconds;
        let clamped = level.clamp(0.0, 1.0);
        s.level = clamped;
        let wi = s.wave_idx;
        s.wave[wi] = clamped;
        s.wave_idx = (wi + 1) % WAVE_SAMPLES;
        let chars: Vec<char> = text.chars().collect();
        s.text = if chars.len() > 240 {
            chars[chars.len() - 240..].iter().collect()
        } else {
            text.to_owned()
        };
        s.accent_rgb = if processing { 0xf59e0b } else { t.accent_rgb };
        s.processing = processing;
        s.flash_active = false;
        s.show_timer = true;
    }
    let h = HWND_ATOMIC.load(Ordering::Acquire);
    if h != 0 {
        unsafe {
            PostMessageW(h as HWND, WM_APP_UPDATE, 0, 0);
        }
    }
}

/// Briefly displays a status confirmation (e.g. "Inserted ✓") on the pill and auto-hides.
pub fn flash_status(text: &str, is_error: bool) {
    let flash_id = FLASH_GEN.fetch_add(1, Ordering::Relaxed) + 1;
    ensure_thread();
    let t = *theme_store().lock().unwrap();
    {
        let mut s = state().lock().unwrap();
        apply_theme_to_state(&mut s, t);
        s.text = text.chars().take(46).collect();
        s.level = 0.0;
        s.accent_rgb = if is_error { 0xef4444 } else { 0x22c55e };
        s.processing = false;
        s.show_timer = false;
        s.flash_active = true;
    }
    let h = HWND_ATOMIC.load(Ordering::Acquire);
    if h != 0 {
        unsafe {
            PostMessageW(h as HWND, WM_APP_SHOW, 0, 0);
        }
    }
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(1350));
        if FLASH_GEN.load(Ordering::Acquire) == flash_id {
            close();
        }
    });
}

pub fn close() {
    let h = HWND_ATOMIC.load(Ordering::Acquire);
    if h != 0 {
        unsafe {
            PostMessageW(h as HWND, WM_APP_HIDE, 0, 0);
        }
    }
}

/// Exact signed distance to a horizontal stadium/capsule centered at `(cx, cy)`.
/// Returns `< 0` inside, `0` on the exact perimeter, `> 0` outside.
#[inline]
fn sd_capsule(px: f32, py: f32, cx: f32, cy: f32, half_straight: f32, r: f32) -> f32 {
    let dx = (px - cx).abs() - half_straight;
    let dy = py - cy;
    let qx = dx.max(0.0);
    let qy = dy.abs();
    (qx * qx + qy * qy).sqrt() + dx.min(0.0).max(0.0) - r
}

/// Perimeter parameter `t in [0, 1)` for a point `(px, py)` relative to capsule center `(cx, cy)`.
#[inline]
fn capsule_param(px: f32, py: f32, cx: f32, cy: f32, half_straight: f32, r: f32) -> f32 {
    let x = px - cx;
    let y = py - cy;
    let straight = 2.0 * half_straight;
    let arc = PI * r;
    let total = (2.0 * straight + 2.0 * arc).max(1.0);

    let d = if x < -half_straight {
        // Left semicircle (bottom -> top)
        let angle = y.atan2(x + half_straight); // [-pi, -pi/2] or [pi/2, pi]
        let frac = if angle >= 0.0 {
            (angle - PI * 0.5) / PI
        } else {
            (angle + 1.5 * PI) / PI
        };
        2.0 * straight + arc + frac * arc
    } else if x > half_straight {
        // Right semicircle (top -> bottom)
        let angle = y.atan2(x - half_straight); // [-pi/2, pi/2]
        let frac = (angle + PI * 0.5) / PI;
        straight + frac * arc
    } else if y < 0.0 {
        // Top straight edge (left -> right)
        x + half_straight
    } else {
        // Bottom straight edge (right -> left)
        straight + arc + (half_straight - x)
    };
    (d / total).rem_euclid(1.0)
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Renders the entire capsule body, outside animated border, soft glow, and waveform or text
/// directly into a 32-bit premultiplied ARGB DIB and presents via `UpdateLayeredWindow`.
unsafe fn render_layered(hwnd: HWND, snap: &OverlayState) {
    let win_w = snap.width + GLOW_PAD * 2;
    let win_h = snap.height + GLOW_PAD * 2;
    let cx = win_w as f32 * 0.5;
    let cy = win_h as f32 * 0.5;
    let r = snap.height as f32 * 0.5;
    let half_straight = ((snap.width as f32 - snap.height as f32) * 0.5).max(0.0);

    let body_alpha = snap.alpha as f32 / 255.0;
    let base_border = blend_rgb(snap.bg_rgb, snap.accent_rgb, 0.42);
    let peak_color = lighten_rgb(snap.accent_rgb, 0.65);
    let secondary_color = blend_rgb(snap.accent_rgb, 0x38bdf8, 0.48);

    let mut bmi = BITMAPINFO::default();
    bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = win_w;
    bmi.bmiHeader.biHeight = -win_h; // top-down
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;

    unsafe {
        let screen_dc = GetDC(null_mut());
        let mem_dc = CreateCompatibleDC(screen_dc);
        let mut bits_ptr: *mut core::ffi::c_void = null_mut();
        let dib = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, null_mut(), 0);
        if dib.is_null() || bits_ptr.is_null() {
            DeleteDC(mem_dc);
            ReleaseDC(null_mut(), screen_dc);
            return;
        }
        let old_bmp = SelectObject(mem_dc, dib as HGDIOBJ);
        let pixels = std::slice::from_raw_parts_mut(bits_ptr as *mut u32, (win_w * win_h) as usize);

        // 1. SDF capsule body + clean OUTSIDE animated stroke + soft outer glow
        for y in 0..win_h {
            let py = y as f32 + 0.5;
            for x in 0..win_w {
                let px = x as f32 + 0.5;
                let sd = sd_capsule(px, py, cx, cy, half_straight, r);
                let mut out = 0u32;

                // Rich soft outer ambient glow strictly outside the border
                if sd > STROKE_W - 0.6 && sd < GLOW_PAD as f32 {
                    let t = capsule_param(px, py, cx, cy, half_straight, r);
                    let d1 = {
                        let d = (t - snap.phase).rem_euclid(1.0);
                        d.min(1.0 - d)
                    };
                    let d2 = {
                        let d = (t - (snap.phase + 0.5).rem_euclid(1.0)).rem_euclid(1.0);
                        d.min(1.0 - d)
                    };
                    let glow_wave = (-(d1 * 3.8).powi(2)).exp()
                        .max((-(d2 * 4.2).powi(2)).exp() * 0.72);
                    let falloff = (1.0 - smoothstep(STROKE_W - 0.6, GLOW_PAD as f32, sd)).powf(1.85);
                    let ga = falloff * (0.14 + 0.52 * glow_wave);
                    if ga > 0.004 {
                        let col = blend_rgb(
                            blend_rgb(snap.accent_rgb, secondary_color, 0.25),
                            peak_color,
                            glow_wave * 0.62,
                        );
                        out = premultiply_bgra(col, ga);
                    }
                }

                // Outside animated border stroke: spans sd in [0.0, STROKE_W] strictly outside the body
                if sd >= -0.75 && sd <= STROKE_W + 0.75 {
                    let outer_cov = 1.0 - smoothstep(STROKE_W - 0.6, STROKE_W + 0.6, sd);
                    let inner_cov = smoothstep(-0.6, 0.6, sd);
                    let stroke_cov = outer_cov * inner_cov;
                    if stroke_cov > 0.004 {
                        let t = capsule_param(px, py, cx, cy, half_straight, r);
                        let d1 = {
                            let d = (t - snap.phase).rem_euclid(1.0);
                            d.min(1.0 - d)
                        };
                        let d2 = {
                            let d = (t - (snap.phase + 0.5).rem_euclid(1.0)).rem_euclid(1.0);
                            d.min(1.0 - d)
                        };
                        let w1 = (-(d1 * 4.0).powi(2)).exp();
                        let w2 = (-(d2 * 4.4).powi(2)).exp() * 0.72;
                        let col = if w1 >= w2 {
                            let c = blend_rgb(base_border, snap.accent_rgb, (w1 * 1.15).min(1.0));
                            blend_rgb(c, peak_color, (w1 * w1 * 0.90).min(1.0))
                        } else {
                            blend_rgb(base_border, secondary_color, (w2 * 1.1).min(1.0))
                        };
                        out = composite_over(out, col, stroke_cov * (0.72 + 0.28 * w1.max(w2)));
                    }
                }

                // Solid interior capsule body: sd <= 0.0 (never overridden by outside stroke)
                if sd <= 0.6 {
                    let body_cov = 1.0 - smoothstep(-0.6, 0.6, sd);
                    out = composite_over(out, snap.bg_rgb, body_cov * body_alpha);
                }

                pixels[(y * win_w + x) as usize] = out;
            }
        }

        // 2. Interior content: Waveform-only mode OR Text mode
        let use_waveform =
            snap.display_mode == OverlayDisplayMode::Waveform && !snap.flash_active;

        if use_waveform {
            // Polished flowing oval/mirror waveform with soft ambient glow and tapered ends
            let inner_pad = (r * 0.68).max(20.0);
            let avail_w = (snap.width as f32 - inner_pad * 2.0).max(80.0);
            let x_start = cx - avail_w * 0.5;
            let x_end = cx + avail_w * 0.5;
            let max_half_h = (snap.height as f32 * 0.36).max(10.0);
            let min_half_h = 2.0f32;
            let bar_step = 5.0f32;
            let bar_w = 3.0f32;
            let bar_count = ((avail_w / bar_step).floor() as usize).clamp(14, WAVE_SAMPLES);
            let used_w = (bar_count as f32 - 1.0) * bar_step + bar_w;
            let start_x = cx - used_w * 0.5;

            // Smooth horizontal center guide line
            let guide_col = blend_rgb(snap.bg_rgb, snap.accent_rgb, 0.25);
            for xx in x_start.floor() as i32..=x_end.ceil() as i32 {
                if xx < 0 || xx >= win_w {
                    continue;
                }
                let t = ((xx as f32 - x_start) / avail_w).clamp(0.0, 1.0);
                let env = (t * PI).sin();
                let y_mid = cy.round() as i32;
                if y_mid >= 0 && y_mid < win_h {
                    let idx = (y_mid * win_w + xx) as usize;
                    pixels[idx] = composite_over(pixels[idx], guide_col, env * 0.45);
                }
            }

            // Smooth symmetrical oval-shaped wave bars + subtle glow halo
            let glow_col = blend_rgb(snap.accent_rgb, peak_color, 0.35);
            for i in 0..bar_count {
                let offset = (snap.wave_idx + WAVE_SAMPLES - bar_count + i) % WAVE_SAMPLES;
                let prev_off = (offset + WAVE_SAMPLES - 1) % WAVE_SAMPLES;
                let next_off = (offset + 1) % WAVE_SAMPLES;
                // 3-tap smoothing so bars form a liquid, continuous oval silhouette
                let raw = snap.wave[prev_off] * 0.22
                    + snap.wave[offset] * 0.56
                    + snap.wave[next_off] * 0.22;

                let t = (i as f32 + 0.5) / bar_count as f32;
                // Classic oval taper: fuller in center, gracefully tapering to both ends
                let oval_env = (t * PI).sin().powf(0.95);
                let ripple = if snap.processing {
                    0.26 + 0.28 * ((snap.phase * 4.5 * PI + t * 5.2).sin() * 0.5 + 0.5)
                } else {
                    0.10 + 0.09 * ((snap.phase * 2.4 * PI + t * 4.4).sin() * 0.5 + 0.5)
                };
                let energy = (raw.sqrt() * 1.25).max(ripple);
                let half_h = (min_half_h + (max_half_h - min_half_h) * energy.clamp(0.0, 1.0))
                    * (0.28 + 0.72 * oval_env);

                let bx = start_x + i as f32 * bar_step + bar_w * 0.5;
                let bar_col = if snap.processing {
                    blend_rgb(snap.accent_rgb, 0xfde68a, (energy * 0.45).min(0.6))
                } else {
                    blend_rgb(
                        blend_rgb(snap.accent_rgb, secondary_color, (t - 0.5).abs() * 0.7),
                        peak_color,
                        (energy * 0.5).min(0.65),
                    )
                };

                let br = bar_w * 0.5;
                let y0 = (cy - half_h - 4.0).floor().max(0.0) as i32;
                let y1 = (cy + half_h + 4.0).ceil().min(win_h as f32) as i32;
                let x0 = (bx - br - 3.5).floor().max(0.0) as i32;
                let x1 = (bx + br + 3.5).ceil().min(win_w as f32) as i32;

                for yy in y0..y1 {
                    let py = yy as f32 + 0.5;
                    for xx in x0..x1 {
                        let px = xx as f32 + 0.5;
                        let dx = (px - bx).abs();
                        let dy = (py - cy).abs() - (half_h - br).max(0.0);
                        let qy = dy.max(0.0);
                        let d = (dx * dx + qy * qy).sqrt() + dy.min(0.0) - br;

                        // Soft luminous halo behind each capsule bar
                        if d > -0.5 && d < 3.6 {
                            let ga = (1.0 - smoothstep(0.0, 3.6, d)).powi(2) * 0.22 * oval_env;
                            if ga > 0.005 {
                                let idx = (yy * win_w + xx) as usize;
                                pixels[idx] = composite_over(pixels[idx], glow_col, ga);
                            }
                        }
                        // Crisp anti-aliased oval capsule bar
                        let cov = 1.0 - smoothstep(-0.55, 0.55, d);
                        if cov > 0.004 {
                            let idx = (yy * win_w + xx) as usize;
                            let grad_t = ((py - cy).abs() / half_h.max(1.0)).clamp(0.0, 1.0);
                            let col = blend_rgb(peak_color, bar_col, grad_t * 0.72 + 0.28);
                            pixels[idx] = composite_over(pixels[idx], col, cov);
                        }
                    }
                }
            }
        } else {
            // Text mode: pulsing dot + crisp label + optional timer + thin level bar
            let dot_cx = GLOW_PAD as f32 + 24.0;
            let dot_cy = cy;
            let pulse = ((snap.phase * 2.0 * PI).sin() * 0.5 + 0.5) * 0.45;
            let dot_col = blend_rgb(
                snap.accent_rgb,
                0xffffff,
                if snap.show_timer { pulse } else { 0.0 },
            );
            let dot_r = 5.5f32;
            for yy in (dot_cy - 8.0) as i32..=(dot_cy + 8.0) as i32 {
                if yy < 0 || yy >= win_h {
                    continue;
                }
                for xx in (dot_cx - 8.0) as i32..=(dot_cx + 8.0) as i32 {
                    if xx < 0 || xx >= win_w {
                        continue;
                    }
                    let d = ((xx as f32 + 0.5 - dot_cx).powi(2)
                        + (yy as f32 + 0.5 - dot_cy).powi(2))
                    .sqrt()
                        - dot_r;
                    let cov = 1.0 - smoothstep(-0.6, 0.6, d);
                    if cov > 0.004 {
                        let idx = (yy * win_w + xx) as usize;
                        pixels[idx] = composite_over(pixels[idx], dot_col, cov);
                    }
                }
            }

            // Rounded mini level meter along bottom inner edge
            if snap.show_timer {
                let bar_left = GLOW_PAD as f32 + 40.0;
                let bar_right = (GLOW_PAD + snap.width) as f32 - 22.0;
                let bar_cy = (GLOW_PAD + snap.height) as f32 - 8.0;
                let bar_r = 1.8f32;
                let fill_w = ((bar_right - bar_left) * snap.level.sqrt().min(1.0)).max(0.0);
                for yy in (bar_cy - 3.0) as i32..=(bar_cy + 3.0) as i32 {
                    if yy < 0 || yy >= win_h {
                        continue;
                    }
                    for xx in (bar_left - 1.0) as i32..=(bar_right + 1.0) as i32 {
                        if xx < 0 || xx >= win_w {
                            continue;
                        }
                        let px = xx as f32 + 0.5;
                        let py = yy as f32 + 0.5;
                        let bg_cov = 1.0 - smoothstep(-0.5, 0.5, (py - bar_cy).abs() - bar_r);
                        if bg_cov > 0.004 && px >= bar_left && px <= bar_right {
                            let idx = (yy * win_w + xx) as usize;
                            let col = if px <= bar_left + fill_w && fill_w > 2.0 {
                                snap.accent_rgb
                            } else {
                                snap.bar_bg_rgb
                            };
                            pixels[idx] = composite_over(pixels[idx], col, bg_cov);
                        }
                    }
                }
            }

            // Draw GDI text into a temporary slice then fix alpha channel where GDI drew glyphs
            let mut tbmi = bmi;
            tbmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            let t_dc = CreateCompatibleDC(screen_dc);
            let mut t_bits: *mut core::ffi::c_void = null_mut();
            let t_dib = CreateDIBSection(t_dc, &tbmi, DIB_RGB_COLORS, &mut t_bits, null_mut(), 0);
            if !t_dib.is_null() && !t_bits.is_null() {
                let old_tb = SelectObject(t_dc, t_dib as HGDIOBJ);
                let font = CreateFontW(
                    -14,
                    0,
                    0,
                    0,
                    600,
                    0,
                    0,
                    0,
                    1,
                    0,
                    0,
                    5, // CLEARTYPE_QUALITY
                    0,
                    wide("Segoe UI Variable").as_ptr(),
                );
                let old_f = SelectObject(t_dc, font as HGDIOBJ);
                SetBkMode(t_dc, TRANSPARENT as i32);
                SetTextColor(t_dc, 0x00ff_ffff);

                let text_left = GLOW_PAD + 40;
                let text_right = (GLOW_PAD + snap.width - if snap.show_timer { 68 } else { 22 })
                    .max(text_left + 16);
                let max_text_w = text_right - text_left;
                let text_y =
                    (GLOW_PAD + (snap.height - 18) / 2 - if snap.show_timer { 2 } else { 0 })
                        .max(0);

                // Dynamically trim text to fit strictly within `max_text_w`,
                // keeping the most recent spoken words visible.
                let fit_text: String = {
                    let full_w = wide(&snap.text);
                    let mut sz = SIZE::default();
                    GetTextExtentPoint32W(t_dc, full_w.as_ptr(), (full_w.len() - 1) as i32, &mut sz);
                    if sz.cx <= max_text_w {
                        snap.text.clone()
                    } else {
                        let chars: Vec<char> = snap.text.chars().collect();
                        let mut lo = 1usize;
                        let mut hi = chars.len();
                        let mut best = String::new();
                        while lo <= hi {
                            let mid = (lo + hi) / 2;
                            let start = chars.len() - mid;
                            let candidate: String =
                                std::iter::once('…').chain(chars[start..].iter().copied()).collect();
                            let cw = wide(&candidate);
                            let mut csz = SIZE::default();
                            GetTextExtentPoint32W(
                                t_dc,
                                cw.as_ptr(),
                                (cw.len() - 1) as i32,
                                &mut csz,
                            );
                            if csz.cx <= max_text_w {
                                best = candidate;
                                lo = mid + 1;
                            } else {
                                if mid == 0 {
                                    break;
                                }
                                hi = mid - 1;
                            }
                        }
                        best
                    }
                };

                let label_w = wide(&fit_text);
                let text_rect = RECT {
                    left: text_left,
                    top: GLOW_PAD,
                    right: text_right,
                    bottom: GLOW_PAD + snap.height - if snap.show_timer { 6 } else { 0 },
                };
                DrawTextW(
                    t_dc,
                    label_w.as_ptr(),
                    (label_w.len() - 1) as i32,
                    &mut { text_rect },
                    DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_LEFT,
                );
                let t_pixels =
                    std::slice::from_raw_parts(t_bits as *const u32, (win_w * win_h) as usize);
                // Strictly clip composited glyphs to [text_left, text_right)
                for yy in GLOW_PAD..(GLOW_PAD + snap.height).min(win_h) {
                    for xx in text_left..text_right.min(win_w) {
                        let idx = (yy * win_w + xx) as usize;
                        let lum = (t_pixels[idx] >> 16) & 0xff;
                        if lum > 0 {
                            pixels[idx] =
                                composite_over(pixels[idx], snap.text_rgb, lum as f32 / 255.0);
                        }
                    }
                }

                // Timer on right side (strictly separated from text region)
                if snap.show_timer {
                    std::ptr::write_bytes(t_bits as *mut u8, 0, (win_w * win_h * 4) as usize);
                    let timer = format!("{:02}:{:02}", snap.seconds / 60, snap.seconds % 60);
                    let timer_w = wide(&timer);
                    let timer_left = (GLOW_PAD + snap.width - 58).max(text_right + 4);
                    let timer_right = (GLOW_PAD + snap.width - 14).min(win_w);
                    TextOutW(
                        t_dc,
                        timer_left,
                        text_y,
                        timer_w.as_ptr(),
                        (timer_w.len() - 1) as i32,
                    );
                    let t_pixels =
                        std::slice::from_raw_parts(t_bits as *const u32, (win_w * win_h) as usize);
                    for yy in GLOW_PAD..(GLOW_PAD + snap.height).min(win_h) {
                        for xx in timer_left..timer_right {
                            let idx = (yy * win_w + xx) as usize;
                            let lum = (t_pixels[idx] >> 16) & 0xff;
                            if lum > 0 {
                                pixels[idx] =
                                    composite_over(pixels[idx], snap.muted_rgb, lum as f32 / 255.0);
                            }
                        }
                    }
                }

                SelectObject(t_dc, old_f);
                DeleteObject(font as HGDIOBJ);
                SelectObject(t_dc, old_tb);
                DeleteObject(t_dib as HGDIOBJ);
            }
            DeleteDC(t_dc);
        }

        // 3. Present premultiplied ARGB window centered cleanly ABOVE the Windows taskbar
        let mut work = RECT::default();
        let has_work = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            (&raw mut work).cast(),
            0,
        ) != 0;
        let (area_left, area_right, area_bottom) = if has_work {
            (work.left, work.right, work.bottom)
        } else {
            (0, GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN) - 48)
        };
        let dst_pt = POINT {
            x: area_left + ((area_right - area_left) - win_w) / 2,
            y: area_bottom - win_h - 16,
        };
        let win_sz = SIZE {
            cx: win_w,
            cy: win_h,
        };
        let src_pt = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };

        UpdateLayeredWindow(
            hwnd,
            screen_dc,
            &dst_pt,
            &win_sz,
            mem_dc,
            &src_pt,
            0,
            &blend,
            ULW_ALPHA,
        );

        SelectObject(mem_dc, old_bmp);
        DeleteObject(dib as HGDIOBJ);
        DeleteDC(mem_dc);
        ReleaseDC(null_mut(), screen_dc);
    }
}

unsafe extern "system" fn wnd_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
        WM_APP_SHOW => {
            let snap = state().lock().unwrap().clone();
            unsafe {
                render_layered(h, &snap);
                ShowWindow(h, SW_SHOWNOACTIVATE);
                SetTimer(h, TIMER_ANIM, ANIM_INTERVAL_MS, None);
            }
            0
        }
        WM_APP_HIDE => {
            unsafe {
                KillTimer(h, TIMER_ANIM);
                ShowWindow(h, SW_HIDE);
            }
            0
        }
        WM_APP_UPDATE => {
            let snap = state().lock().unwrap().clone();
            unsafe {
                render_layered(h, &snap);
            }
            0
        }
        WM_TIMER => {
            if w == TIMER_ANIM {
                let snap = {
                    let mut s = state().lock().unwrap();
                    let speed = if s.processing { 0.022 } else { 0.011 };
                    s.phase = (s.phase + speed).rem_euclid(1.0);
                    s.clone()
                };
                unsafe {
                    render_layered(h, &snap);
                }
            }
            0
        }
        WM_ERASEBKGND => 1,
        _ => unsafe { DefWindowProcW(h, m, w, l) },
    }
}
