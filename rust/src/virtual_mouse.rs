//! Independent virtual mouse engine for background GUI automation.
//!
//! Guarantees:
//! - NEVER calls `SetCursorPos`, `SendInput`, `mouse_event`, `keybd_event`, `SetKeyboardState`,
//!   `SetFocus`, `SetForegroundWindow`, or `AttachThreadInput`. The user's physical mouse, physical
//!   keyboard, modifier/lock key state, and active focus stay untouched (guarded by `repo_guards`).
//! - Virtual keyboard: key chords and sequences are resolved to background routes before anything is
//!   sent (plain key = posted key messages, chord = the app's own menu command or a documented
//!   Edit/RichEdit message); a chord with no background route fails explicitly instead of typing the
//!   bare key. Keystrokes are shown in a session-tinted banner under the virtual cursor.
//! - Renders an independent, click-through, non-activating visual cursor overlay
//!   (`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOPMOST`)
//!   with smooth glide animation, session-tinted pointer, and click ripples.
//! - Drives target windows in the background via Windows UI Automation (Invoke/Toggle/
//!   SelectionItem/ExpandCollapse/Value), `PostMessageW` (mouse/wheel/char/key), and
//!   `PrintWindow(PW_RENDERFULLCONTENT)` off-screen window capture.

use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

#[derive(Debug, Clone)]
pub struct VirtualMouseOutput {
    pub text: String,
    pub images: Vec<(String, String)>,
    pub saved_captures: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default)]
struct CursorSnapshot {
    visible: bool,
    x: i32,
    y: i32,
    label: String,
    last_action: String,
    last_keys: String,
}

fn cursor_snapshot() -> &'static Mutex<CursorSnapshot> {
    static SNAP: OnceLock<Mutex<CursorSnapshot>> = OnceLock::new();
    SNAP.get_or_init(|| Mutex::new(CursorSnapshot::default()))
}

/// Maps a key name (e.g. "enter", "tab", "f5", "a") to a Windows Virtual-Key code.
pub fn map_key_name_to_vk(key: &str) -> Option<u32> {
    let k = key.trim().to_ascii_lowercase();
    match k.as_str() {
        "enter" | "return" | "cr" => Some(0x0D),
        "tab" => Some(0x09),
        "esc" | "escape" => Some(0x1B),
        "space" | " " => Some(0x20),
        "backspace" | "bs" | "back" => Some(0x08),
        "delete" | "del" | "suppr" => Some(0x2E),
        "insert" | "ins" => Some(0x2D),
        "home" => Some(0x24),
        "end" => Some(0x23),
        "pageup" | "pgup" | "page_up" => Some(0x21),
        "pagedown" | "pgdn" | "page_down" => Some(0x22),
        "left" | "arrowleft" | "arrow_left" => Some(0x25),
        "up" | "arrowup" | "arrow_up" => Some(0x26),
        "right" | "arrowright" | "arrow_right" => Some(0x27),
        "down" | "arrowdown" | "arrow_down" => Some(0x28),
        "f1" => Some(0x70),
        "f2" => Some(0x71),
        "f3" => Some(0x72),
        "f4" => Some(0x73),
        "f5" => Some(0x74),
        "f6" => Some(0x75),
        "f7" => Some(0x76),
        "f8" => Some(0x77),
        "f9" => Some(0x78),
        "f10" => Some(0x79),
        "f11" => Some(0x7A),
        "f12" => Some(0x7B),
        _ => {
            let mut chars = k.chars();
            if let (Some(ch), None) = (chars.next(), chars.next()) {
                if ch.is_ascii_alphanumeric() {
                    return Some(ch.to_ascii_uppercase() as u32);
                }
            }
            None
        }
    }
}

/// A parsed keyboard chord such as `ctrl+shift+t`: modifiers plus exactly one main key.
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyChord {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub win: bool,
    pub vk: u32,
    pub key: String,
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
impl KeyChord {
    pub fn has_modifiers(&self) -> bool {
        self.ctrl || self.shift || self.alt || self.win
    }

    /// Same physical keys (ignores the spelling of the key name, e.g. `del` vs `suppr`).
    pub fn same_keys(&self, other: &KeyChord) -> bool {
        self.ctrl == other.ctrl
            && self.shift == other.shift
            && self.alt == other.alt
            && self.win == other.win
            && self.vk == other.vk
    }

    /// Human label shown in the keystroke banner, e.g. `Ctrl + Shift + T`.
    pub fn label(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        for (on, name) in [(self.ctrl, "Ctrl"), (self.shift, "Shift"), (self.alt, "Alt"), (self.win, "Win")] {
            if on {
                parts.push(name.to_string());
            }
        }
        let mut chars = self.key.chars();
        let main = match (chars.next(), chars.clone().next()) {
            (Some(c), None) => c.to_ascii_uppercase().to_string(),
            (Some(c), Some(_)) if c == 'f' && self.key[1..].chars().all(|d| d.is_ascii_digit()) => self.key.to_ascii_uppercase(),
            (Some(c), Some(_)) => format!("{}{}", c.to_ascii_uppercase(), chars.as_str()),
            _ => String::new(),
        };
        parts.push(main);
        parts.join(" + ")
    }
}

/// Parses `ctrl+a`, `Ctrl+Shift+T`, `alt+f4`, or a localized menu accelerator such as
/// `Ctrl+Maj+N` (French) or `Strg+S` (German).
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub fn parse_key_chord(spec: &str) -> Result<KeyChord> {
    let spec = spec.trim();
    if spec.is_empty() {
        bail!("Empty key name");
    }
    let mut chord = KeyChord { ctrl: false, shift: false, alt: false, win: false, vk: 0, key: String::new() };
    let mut main: Option<&str> = None;
    for tok in spec.split('+').map(str::trim) {
        match tok.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "ctl" | "strg" => chord.ctrl = true,
            "shift" | "maj" | "umschalt" => chord.shift = true,
            "alt" | "option" => chord.alt = true,
            "win" | "windows" | "meta" | "cmd" | "super" => chord.win = true,
            _ => {
                if main.is_some() {
                    bail!("Key chord '{spec}' has more than one main key (use `keys` for a sequence)");
                }
                main = Some(tok);
            }
        }
    }
    let key = main.with_context(|| format!("Key chord '{spec}' has no main key, only modifiers"))?;
    chord.vk = map_key_name_to_vk(key).with_context(|| {
        format!("Unsupported key name '{key}' in '{spec}'. Supported: enter, tab, escape, space, backspace, delete, insert, arrows, home, end, pageup, pagedown, f1-f12, a-z, 0-9, with ctrl/shift/alt/win modifiers (e.g. ctrl+shift+t).")
    })?;
    chord.key = key.to_ascii_lowercase();
    Ok(chord)
}

/// Reads the shortcut shown after the tab in a menu item label (`Select &All\tCtrl+A`).
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub fn menu_accelerator_chord(item_text: &str) -> Option<KeyChord> {
    let (_, acc) = item_text.split_once('\t')?;
    parse_key_chord(acc).ok()
}

/// Documented Edit/RichEdit messages equivalent to the common Ctrl shortcuts. They act on the
/// control directly, so they work in the background without any modifier key state.
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub fn edit_message_for_chord(chord: &KeyChord) -> Option<(u32, usize, isize, &'static str)> {
    if !chord.ctrl || chord.shift || chord.alt || chord.win {
        return None;
    }
    match chord.vk {
        0x41 => Some((0x00B1, 0, -1, "EM_SETSEL")),
        0x43 => Some((0x0301, 0, 0, "WM_COPY")),
        0x58 => Some((0x0300, 0, 0, "WM_CUT")),
        0x56 => Some((0x0302, 0, 0, "WM_PASTE")),
        0x5A => Some((0x0304, 0, 0, "WM_UNDO")),
        _ => None,
    }
}

/// Classic Win32 text controls that understand the messages of `edit_message_for_chord`.
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub fn is_edit_window_class(class_name: &str) -> bool {
    let low = class_name.to_ascii_lowercase();
    low == "edit" || low.starts_with("richedit")
}

/// Banner label for typed text: the text itself, single-line and shortened.
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub fn typed_banner_label(text: &str) -> String {
    let flat: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let flat = flat.trim();
    if flat.chars().count() > 40 {
        format!("\"{}...\"", flat.chars().take(40).collect::<String>())
    } else {
        format!("\"{flat}\"")
    }
}

/// Picks a distinct, high-contrast RGBA accent color for a session's virtual cursor
/// (never white, so it is immediately distinguishable from the user's OS pointer).
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub fn session_cursor_rgb(session_id: &str) -> (u8, u8, u8) {
    const PALETTE: &[(u8, u8, u8)] = &[
        (34, 211, 238),  // cyan neon
        (168, 85, 247),  // violet
        (249, 115, 22),  // vivid orange (Claude-like)
        (52, 211, 153),  // emerald
        (244, 114, 182), // rose
        (59, 130, 246),  // electric blue
    ];
    let mut h: u32 = 2166136261;
    for b in session_id.as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(16777619);
    }
    PALETTE[(h as usize) % PALETTE.len()]
}

/// Returns true if a window class belongs to Chromium / Electron (where background
/// PostMessage clicks on web content may be ignored and CDP / browser_click is preferred).
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub fn is_chromium_window_class(class_name: &str) -> bool {
    let low = class_name.to_ascii_lowercase();
    low.starts_with("chrome_widgetwin") || low.contains("chromium") || low.contains("electron")
}

pub fn is_read_only_virtual_mouse_action(action: &str) -> bool {
    matches!(
        action.trim().to_ascii_lowercase().as_str(),
        "status" | "list_windows" | "inspect" | "screenshot" | "hide"
    )
}

#[cfg(target_os = "windows")]
mod win_impl {
    use super::*;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::process::Stdio;
    use std::sync::mpsc::{self, RecvTimeoutError, Sender};
    use std::thread;
    use std::time::Instant;

    use sysinfo::{Pid, ProcessesToUpdate, System};
    use windows::core::{w, BOOL};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
        GdiFlush, GetDC, ReleaseDC, SelectObject, SetBkMode, SetTextColor, AC_SRC_ALPHA,
        AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
        CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CALCRECT, DT_END_ELLIPSIS,
        DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, HDC, OUT_DEFAULT_PRECIS, TRANSPARENT,
    };
    use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{MapVirtualKeyW, MAPVK_VK_TO_VSC};
    use windows::Win32::UI::WindowsAndMessaging::{
        ChildWindowFromPointEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, EnumChildWindows,
        EnumWindows, GetAncestor, GetClassNameW, GetClientRect, GetGUIThreadInfo, GetMenu,
        GetMenuItemCount, GetMenuItemID, GetMenuStringW, GetSubMenu, GetWindow, GetWindowRect,
        GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsChild, IsIconic,
        IsWindow, IsWindowVisible, GUITHREADINFO, HMENU, MF_BYPOSITION, WM_COMMAND,
        PeekMessageW, PostMessageW, RegisterClassW, ShowWindow, TranslateMessage,
        UpdateLayeredWindow, WindowFromPoint, CWP_SKIPDISABLED, CWP_SKIPINVISIBLE,
        CWP_SKIPTRANSPARENT, GA_ROOT, GW_OWNER, MSG, PM_REMOVE, SW_HIDE, SW_SHOWNOACTIVATE,
        ULW_ALPHA, WM_CHAR, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
        WM_LBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP,
        WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        WS_EX_TRANSPARENT, WS_POPUP,
    };

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // Wide enough for the keystroke banner; the window is click-through, so extra width is harmless.
    pub(crate) const OVERLAY_W: i32 = 360;
    pub(crate) const OVERLAY_H: i32 = 128;
    pub(crate) const BANNER_X: i32 = HOTSPOT_X + 14;
    pub(crate) const BANNER_Y: i32 = HOTSPOT_Y + 38;
    pub(crate) const BANNER_H: i32 = 26;
    const BANNER_PAD_X: i32 = 10;
    const HOTSPOT_X: i32 = 40;
    const HOTSPOT_Y: i32 = 40;
    const IDLE_HIDE_MS: u64 = 2500;
    const PW_RENDERFULLCONTENT: u32 = 0x0000_0002;

    #[derive(Debug, Clone)]
    pub struct WinWindowInfo {
        pub hwnd: u64,
        pub pid: u32,
        pub process: String,
        pub title: String,
        pub class_name: String,
        pub x: i32,
        pub y: i32,
        pub width: i32,
        pub height: i32,
        pub minimized: bool,
        pub visible: bool,
        pub is_chromium: bool,
    }

    #[derive(Debug, Clone)]
    pub enum OverlayTarget {
        Any,
        Hwnd(u64),
        BrowserHint(String),
    }

    #[derive(Debug, Clone)]
    enum OverlayCmd {
        Move {
            x: i32,
            y: i32,
            rgb: (u8, u8, u8),
            click_ripple: bool,
            right_click: bool,
            target: OverlayTarget,
            keys: Option<String>,
        },
        Hide,
    }

    fn process_matches_browser_hint(proc_name: &str, hint: &str) -> bool {
        let p = proc_name.trim().to_ascii_lowercase();
        let h = hint.trim().to_ascii_lowercase();
        if p.is_empty() {
            return false;
        }
        if h.is_empty() || h == "auto" {
            return matches!(
                p.as_str(),
                "chrome.exe" | "brave.exe" | "msedge.exe" | "vivaldi.exe" | "chromium.exe" | "opera.exe"
            );
        }
        if h.contains("edge") {
            return p.contains("msedge");
        }
        if h.contains("brave") {
            return p.contains("brave");
        }
        if h.contains("vivaldi") {
            return p.contains("vivaldi");
        }
        if h.contains("chromium") {
            return p.contains("chromium") || p.contains("chrome");
        }
        if h.contains("chrome") {
            return p.contains("chrome");
        }
        p.contains(&h)
    }

    fn lookup_pid_name(pid: u32, cache: &mut std::collections::HashMap<u32, String>) -> String {
        if pid == 0 {
            return String::new();
        }
        if let Some(name) = cache.get(&pid) {
            return name.clone();
        }
        let mut sys = System::new();
        sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
        let name = sys
            .process(Pid::from_u32(pid))
            .map(|p| p.name().to_string_lossy().to_string())
            .unwrap_or_default();
        if cache.len() > 128 {
            cache.clear();
        }
        cache.insert(pid, name.clone());
        name
    }

    /// Returns true only when `(x, y)` is visibly uncovered on the intended target window/browser.
    /// Because the overlay uses `WS_EX_TRANSPARENT`, `WindowFromPoint` hits the real window beneath it.
    fn is_point_visible_on_target(
        x: i32,
        y: i32,
        target: &OverlayTarget,
        overlay_hwnd: HWND,
        pid_cache: &mut std::collections::HashMap<u32, String>,
    ) -> bool {
        match target {
            OverlayTarget::Any => true,
            OverlayTarget::Hwnd(raw) => {
                if *raw == 0 {
                    return false;
                }
                let target_hwnd = HWND(*raw as *mut core::ffi::c_void);
                unsafe {
                    if !IsWindow(Some(target_hwnd)).as_bool()
                        || !IsWindowVisible(target_hwnd).as_bool()
                        || IsIconic(target_hwnd).as_bool()
                    {
                        return false;
                    }
                    let hit = WindowFromPoint(POINT { x, y });
                    if hit.0.is_null() || hit == overlay_hwnd {
                        return false;
                    }
                    let root = GetAncestor(hit, GA_ROOT);
                    if root == target_hwnd {
                        return true;
                    }
                    if let Ok(owner) = GetWindow(root, GW_OWNER) {
                        if owner == target_hwnd {
                            return true;
                        }
                    }
                    false
                }
            }
            OverlayTarget::BrowserHint(hint) => unsafe {
                let hit = WindowFromPoint(POINT { x, y });
                if hit.0.is_null() || hit == overlay_hwnd {
                    return false;
                }
                let root = GetAncestor(hit, GA_ROOT);
                if root.0.is_null()
                    || root == overlay_hwnd
                    || !IsWindowVisible(root).as_bool()
                    || IsIconic(root).as_bool()
                {
                    return false;
                }
                let mut pid = 0u32;
                GetWindowThreadProcessId(root, Some(&mut pid));
                let proc_name = lookup_pid_name(pid, pid_cache);
                process_matches_browser_hint(&proc_name, hint)
            },
        }
    }

    fn overlay_sender() -> Option<&'static Mutex<Sender<OverlayCmd>>> {
        static TX: OnceLock<Option<Mutex<Sender<OverlayCmd>>>> = OnceLock::new();
        TX.get_or_init(|| {
            if !crate::platform::has_interactive_desktop() {
                return None;
            }
            let (tx, rx) = mpsc::channel::<OverlayCmd>();
            let spawn_res = thread::Builder::new()
                .name("rebound-virtual-cursor".to_string())
                .spawn(move || run_overlay_thread(rx));
            match spawn_res {
                Ok(_) => Some(Mutex::new(tx)),
                Err(_) => None,
            }
        })
        .as_ref()
    }

    pub fn send_overlay_move(
        x: i32,
        y: i32,
        session_id: &str,
        click_ripple: bool,
        right_click: bool,
        target: OverlayTarget,
    ) {
        send_overlay(x, y, session_id, click_ripple, right_click, target, None);
    }

    /// Moves the virtual cursor and shows the keystroke banner (`Ctrl + A`) under it.
    pub fn send_overlay_keys(x: i32, y: i32, session_id: &str, label: &str, target: OverlayTarget) {
        send_overlay(x, y, session_id, false, false, target, Some(label.to_string()));
    }

    fn send_overlay(
        x: i32,
        y: i32,
        session_id: &str,
        click_ripple: bool,
        right_click: bool,
        target: OverlayTarget,
        keys: Option<String>,
    ) {
        let rgb = session_cursor_rgb(session_id);
        if let Ok(mut s) = cursor_snapshot().lock() {
            s.visible = true;
            s.x = x;
            s.y = y;
            s.label = if session_id.is_empty() {
                "Agent".to_string()
            } else {
                session_id.chars().take(16).collect()
            };
            s.last_action = if keys.is_some() {
                "keys"
            } else if click_ripple {
                if right_click { "right_click" } else { "click" }
            } else {
                "move"
            }
            .to_string();
            if let Some(k) = &keys {
                s.last_keys = k.clone();
            }
        }
        if let Some(tx) = overlay_sender() {
            if let Ok(g) = tx.lock() {
                let _ = g.send(OverlayCmd::Move {
                    x,
                    y,
                    rgb,
                    click_ripple,
                    right_click,
                    target,
                    keys,
                });
            }
        }
    }

    pub fn send_overlay_hide() {
        if let Ok(mut s) = cursor_snapshot().lock() {
            s.visible = false;
            s.last_action = "hide".to_string();
        }
        if let Some(tx) = overlay_sender() {
            if let Ok(g) = tx.lock() {
                let _ = g.send(OverlayCmd::Hide);
            }
        }
    }

    unsafe extern "system" fn overlay_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    /// Renders an anti-aliased colored cursor arrow + optional click ripple into a BGRA premultiplied buffer.
    fn render_cursor_bitmap(
        buf: &mut [u8],
        w: i32,
        h: i32,
        rgb: (u8, u8, u8),
        ripple_t: Option<f32>,
        right_click: bool,
    ) {
        buf.fill(0);
        let (cr, cg, cb) = rgb;
        let (rr, rg, rb) = if right_click {
            (249u8, 115u8, 22u8)
        } else {
            (cr, cg, cb)
        };

        // Helper to alpha-blend premultiplied BGRA pixel over existing pixel
        let blend = |buf: &mut [u8], px: i32, py: i32, r: u8, g: u8, b: u8, a: f32| {
            if px < 0 || py < 0 || px >= w || py >= h || a <= 0.001 {
                return;
            }
            let a = a.clamp(0.0, 1.0);
            let idx = ((py * w + px) * 4) as usize;
            let dst_b = buf[idx] as f32 / 255.0;
            let dst_g = buf[idx + 1] as f32 / 255.0;
            let dst_r = buf[idx + 2] as f32 / 255.0;
            let dst_a = buf[idx + 3] as f32 / 255.0;

            let src_b = (b as f32 / 255.0) * a;
            let src_g = (g as f32 / 255.0) * a;
            let src_r = (r as f32 / 255.0) * a;

            let out_a = a + dst_a * (1.0 - a);
            let out_b = src_b + dst_b * (1.0 - a);
            let out_g = src_g + dst_g * (1.0 - a);
            let out_r = src_r + dst_r * (1.0 - a);

            buf[idx] = (out_b.clamp(0.0, 1.0) * 255.0) as u8;
            buf[idx + 1] = (out_g.clamp(0.0, 1.0) * 255.0) as u8;
            buf[idx + 2] = (out_r.clamp(0.0, 1.0) * 255.0) as u8;
            buf[idx + 3] = (out_a.clamp(0.0, 1.0) * 255.0) as u8;
        };

        // 1. Concentric click ripple rings centered at hotspot
        if let Some(t) = ripple_t {
            let t = t.clamp(0.0, 1.0);
            let r1 = 5.0 + t * 28.0;
            let a1 = (1.0 - t) * 0.85;
            let r2 = 2.0 + t * 17.0;
            let a2 = (1.0 - t) * 0.55;
            let min_x = (HOTSPOT_X - 36).max(0);
            let max_x = (HOTSPOT_X + 36).min(w - 1);
            let min_y = (HOTSPOT_Y - 36).max(0);
            let max_y = (HOTSPOT_Y + 36).min(h - 1);
            for py in min_y..=max_y {
                for px in min_x..=max_x {
                    let dx = (px - HOTSPOT_X) as f32;
                    let dy = (py - HOTSPOT_Y) as f32;
                    let dist = (dx * dx + dy * dy).sqrt();
                    let d1 = (dist - r1).abs();
                    if d1 < 2.6 {
                        let ring = (1.0 - d1 / 2.6) * a1;
                        blend(buf, px, py, rr, rg, rb, ring);
                    }
                    let d2 = (dist - r2).abs();
                    if d2 < 1.8 {
                        let ring = (1.0 - d2 / 1.8) * a2;
                        blend(buf, px, py, 255, 255, 255, ring);
                    }
                }
            }
        }

        // 2. Soft session glow halo around the arrow silhouette
        for py in (HOTSPOT_Y - 8)..=(HOTSPOT_Y + 36) {
            for px in (HOTSPOT_X - 8)..=(HOTSPOT_X + 30) {
                let dx = (px - (HOTSPOT_X + 7)) as f32;
                let dy = (py - (HOTSPOT_Y + 12)) as f32;
                let dist = (dx * dx + dy * dy).sqrt();
                if dist < 24.0 {
                    let g_alpha = ((1.0 - dist / 24.0).powi(2)) * 0.24;
                    blend(buf, px, py, cr, cg, cb, g_alpha);
                }
            }
        }

        // 3. Classic crisp arrow polygon relative to HOTSPOT (0,0) = tip
        let poly: &[(f32, f32)] = &[
            (0.0, 0.0),
            (0.0, 23.0),
            (5.8, 17.5),
            (10.2, 26.2),
            (13.6, 24.4),
            (9.2, 15.8),
            (16.8, 15.6),
        ];

        let point_in_poly = |x: f32, y: f32| -> bool {
            let mut inside = false;
            let mut j = poly.len() - 1;
            for i in 0..poly.len() {
                let (xi, yi) = poly[i];
                let (xj, yj) = poly[j];
                let intersect = ((yi > y) != (yj > y))
                    && (x < (xj - xi) * (y - yi) / ((yj - yi) + 1e-6) + xi);
                if intersect {
                    inside = !inside;
                }
                j = i;
            }
            inside
        };

        let min_dist_edge = |x: f32, y: f32| -> f32 {
            let mut best = 1e9f32;
            let mut j = poly.len() - 1;
            for i in 0..poly.len() {
                let (ax, ay) = poly[j];
                let (bx, by) = poly[i];
                let vx = bx - ax;
                let vy = by - ay;
                let wx = x - ax;
                let wy = y - ay;
                let len2 = vx * vx + vy * vy;
                let t = if len2 > 1e-6 {
                    ((wx * vx + wy * vy) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let dx = x - (ax + t * vx);
                let dy = y - (ay + t * vy);
                best = best.min((dx * dx + dy * dy).sqrt());
                j = i;
            }
            best
        };

        for py in (HOTSPOT_Y - 4)..=(HOTSPOT_Y + 32) {
            for px in (HOTSPOT_X - 4)..=(HOTSPOT_X + 24) {
                let lx = (px - HOTSPOT_X) as f32;
                let ly = (py - HOTSPOT_Y) as f32;
                // Subtle drop shadow offset (+1.5, +2.0)
                if point_in_poly(lx - 1.5, ly - 2.0) || min_dist_edge(lx - 1.5, ly - 2.0) < 2.2 {
                    blend(buf, px, py, 8, 12, 20, 0.35);
                }
                let inside = point_in_poly(lx, ly);
                let d = min_dist_edge(lx, ly);
                if inside {
                    if d < 1.65 {
                        blend(buf, px, py, 255, 255, 255, 0.98);
                    } else {
                        blend(buf, px, py, cr, cg, cb, 0.96);
                    }
                } else if d < 2.1 {
                    let edge_a = ((2.1 - d) / 2.1).clamp(0.0, 1.0);
                    blend(buf, px, py, 255, 255, 255, edge_a * 0.95);
                }
            }
        }

        // 4. Compact AI status pill to the bottom-right of the pointer ("AI" dot badge)
        let bx0 = HOTSPOT_X + 18;
        let by0 = HOTSPOT_Y + 20;
        let bw = 22;
        let bh = 12;
        for py in by0..(by0 + bh) {
            for px in bx0..(bx0 + bw) {
                let rx = px - bx0;
                let ry = py - by0;
                // Rounded pill corners
                let corner = (rx < 2 || rx >= bw - 2) && (ry < 2 || ry >= bh - 2);
                if corner {
                    continue;
                }
                let border = rx == 0 || rx == bw - 1 || ry == 0 || ry == bh - 1;
                if border {
                    blend(buf, px, py, cr, cg, cb, 0.92);
                } else {
                    blend(buf, px, py, 14, 19, 29, 0.88);
                }
            }
        }
        // Small glowing indicator dot inside the pill
        let dot_cx = (bx0 + 6) as f32;
        let dot_cy = (by0 + 6) as f32;
        for py in (by0 + 2)..=(by0 + 10) {
            for px in (bx0 + 2)..=(bx0 + 10) {
                let dist = ((px as f32 - dot_cx).powi(2) + (py as f32 - dot_cy).powi(2)).sqrt();
                if dist <= 3.0 {
                    blend(buf, px, py, cr, cg, cb, ((3.0 - dist) / 1.5).clamp(0.0, 1.0));
                }
            }
        }
        // Tiny "AI" glyphs (3x5 pixel crisp strokes)
        let glyphs: &[(i32, i32)] = &[
            // 'A'
            (11, 3), (12, 3), (10, 4), (13, 4), (10, 5), (11, 5), (12, 5), (13, 5), (10, 6), (13, 6), (10, 7), (13, 7),
            // 'I'
            (16, 3), (17, 3), (18, 3), (17, 4), (17, 5), (17, 6), (16, 7), (17, 7), (18, 7),
        ];
        for &(gx, gy) in glyphs {
            blend(buf, bx0 + gx, by0 + gy, 241, 245, 249, 0.96);
        }
    }

    /// Draws the keystroke banner (opaque pill with a session-tinted border + label) under the
    /// pointer into the selected 32-bit DIB `bits`.
    unsafe fn draw_key_banner(mem_dc: HDC, bits: *mut u8, rgb: (u8, u8, u8), label: &str) {
        let mut text: Vec<u16> = label.encode_utf16().collect();
        if text.is_empty() {
            return;
        }
        unsafe {
            let font = CreateFontW(
                -15, 0, 0, 0, 600, 0, 0, 0,
                DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0,
                w!("Segoe UI"),
            );
            let old_font = SelectObject(mem_dc, font.into());
            let mut calc = RECT::default();
            DrawTextW(mem_dc, &mut text, &mut calc, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
            let (x0, y0, h) = (BANNER_X, BANNER_Y, BANNER_H);
            let w = (calc.right - calc.left + 2 * BANNER_PAD_X).clamp(2 * BANNER_PAD_X, OVERLAY_W - x0 - 2);
            let buf = std::slice::from_raw_parts_mut(bits, (OVERLAY_W * OVERLAY_H * 4) as usize);
            for py in y0..y0 + h {
                for px in x0..x0 + w {
                    let (rx, ry) = (px - x0, py - y0);
                    if rx.min(w - 1 - rx) + ry.min(h - 1 - ry) < 3 {
                        continue; // rounded corners
                    }
                    let border = rx < 2 || rx >= w - 2 || ry < 2 || ry >= h - 2;
                    let (r, g, b) = if border { rgb } else { (14, 19, 29) };
                    let i = ((py * OVERLAY_W + px) * 4) as usize;
                    buf[i] = b;
                    buf[i + 1] = g;
                    buf[i + 2] = r;
                    buf[i + 3] = 255;
                }
            }
            SetBkMode(mem_dc, TRANSPARENT);
            SetTextColor(mem_dc, windows::Win32::Foundation::COLORREF(0x00F9_F5F1));
            let mut rc = RECT { left: x0 + BANNER_PAD_X, top: y0, right: x0 + w - BANNER_PAD_X, bottom: y0 + h };
            DrawTextW(mem_dc, &mut text, &mut rc, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS);
            let _ = GdiFlush();
            // GDI text writes alpha = 0; the pill interior is opaque, so restore it.
            for py in y0 + 2..y0 + h - 2 {
                for px in x0 + 2..x0 + w - 2 {
                    buf[((py * OVERLAY_W + px) * 4 + 3) as usize] = 255;
                }
            }
            let _ = SelectObject(mem_dc, old_font);
            let _ = DeleteObject(font.into());
        }
    }

    /// Renders one overlay frame (cursor + optional ripple + optional keystroke banner) into a DIB
    /// and hands the memory DC and its pixels to `present`.
    fn compose_overlay<F: FnOnce(HDC, *const u8)>(
        pixels: &mut [u8],
        rgb: (u8, u8, u8),
        ripple_t: Option<f32>,
        right_click: bool,
        banner: Option<&str>,
        present: F,
    ) {
        render_cursor_bitmap(pixels, OVERLAY_W, OVERLAY_H, rgb, ripple_t, right_click);
        unsafe {
            let screen_dc = GetDC(None);
            if screen_dc.is_invalid() {
                return;
            }
            let mem_dc = CreateCompatibleDC(Some(screen_dc));
            if mem_dc.is_invalid() {
                let _ = ReleaseDC(None, screen_dc);
                return;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: OVERLAY_W,
                    biHeight: -OVERLAY_H, // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            if let Ok(hbmp) = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                if !bits.is_null() {
                    std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());
                    let old = SelectObject(mem_dc, hbmp.into());
                    if let Some(label) = banner {
                        draw_key_banner(mem_dc, bits as *mut u8, rgb, label);
                    }
                    present(mem_dc, bits as *const u8);
                    let _ = SelectObject(mem_dc, old);
                }
                let _ = DeleteObject(hbmp.into());
            }
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn update_overlay_frame(
        hwnd: HWND,
        screen_x: i32,
        screen_y: i32,
        rgb: (u8, u8, u8),
        ripple_t: Option<f32>,
        right_click: bool,
        banner: Option<&str>,
        pixels: &mut [u8],
    ) {
        compose_overlay(pixels, rgb, ripple_t, right_click, banner, |mem_dc, _| unsafe {
            let dst_pt = POINT {
                x: screen_x - HOTSPOT_X,
                y: screen_y - HOTSPOT_Y,
            };
            let sz = SIZE {
                cx: OVERLAY_W,
                cy: OVERLAY_H,
            };
            let src_pt = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                hwnd,
                None,
                Some(&dst_pt),
                Some(&sz),
                Some(mem_dc),
                Some(&src_pt),
                windows::Win32::Foundation::COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        });
    }

    /// Off-screen render of one overlay frame as top-down BGRA (tests and visual previews).
    #[cfg(test)]
    pub fn render_overlay_bgra(rgb: (u8, u8, u8), banner: Option<&str>) -> Vec<u8> {
        let mut pixels = vec![0u8; (OVERLAY_W * OVERLAY_H * 4) as usize];
        let mut out = Vec::new();
        compose_overlay(&mut pixels, rgb, None, false, banner, |_, bits| unsafe {
            out = std::slice::from_raw_parts(bits, (OVERLAY_W * OVERLAY_H * 4) as usize).to_vec();
        });
        out
    }

    fn pump_messages() {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    fn run_overlay_thread(rx: mpsc::Receiver<OverlayCmd>) {
        let hwnd = unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let class_name = w!("ReboundVirtualCursorOverlay");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(overlay_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
            let ex_style = WS_EX_LAYERED
                | WS_EX_TRANSPARENT
                | WS_EX_TOPMOST
                | WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE;
            match CreateWindowExW(
                ex_style,
                class_name,
                w!("Rebound Virtual Cursor"),
                WS_POPUP,
                0,
                0,
                OVERLAY_W,
                OVERLAY_H,
                None,
                None,
                Some(hinst.into()),
                None,
            ) {
                Ok(h) => h,
                Err(_) => return,
            }
        };

        let mut pixels = vec![0u8; (OVERLAY_W * OVERLAY_H * 4) as usize];
        let mut visible = false;
        let mut cur_x: f32 = 160.0;
        let mut cur_y: f32 = 160.0;
        let mut cur_target = OverlayTarget::Any;
        let mut banner: Option<String>;
        let mut pid_cache: std::collections::HashMap<u32, String> = std::collections::HashMap::new();
        let mut last_activity = Instant::now();

        loop {
            pump_messages();
            let wait = if visible {
                Duration::from_millis(80)
            } else {
                Duration::from_millis(250)
            };
            match rx.recv_timeout(wait) {
                Ok(OverlayCmd::Hide) => {
                    if visible {
                        unsafe {
                            let _ = ShowWindow(hwnd, SW_HIDE);
                        }
                        visible = false;
                    }
                }
                Ok(OverlayCmd::Move {
                    x,
                    y,
                    rgb,
                    click_ripple,
                    right_click,
                    target,
                    keys,
                }) => {
                    cur_target = target;
                    banner = keys;
                    if !is_point_visible_on_target(x, y, &cur_target, hwnd, &mut pid_cache) {
                        if visible {
                            unsafe {
                                let _ = ShowWindow(hwnd, SW_HIDE);
                            }
                            visible = false;
                        }
                        cur_x = x as f32;
                        cur_y = y as f32;
                        if let Ok(mut s) = cursor_snapshot().lock() {
                            s.visible = false;
                        }
                        continue;
                    }
                    let start_x = if visible { cur_x } else { (x - 42) as f32 };
                    let start_y = if visible { cur_y } else { (y - 24) as f32 };
                    let dst_x = x as f32;
                    let dst_y = y as f32;
                    if !visible {
                        update_overlay_frame(hwnd, start_x as i32, start_y as i32, rgb, None, false, banner.as_deref(), &mut pixels);
                        unsafe {
                            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                        }
                        visible = true;
                    }
                    // Smooth 10-step ease-out glide (~140 ms total)
                    let dist = ((dst_x - start_x).powi(2) + (dst_y - start_y).powi(2)).sqrt();
                    let steps = if dist > 12.0 { 10 } else { 1 };
                    let mut occluded_mid_anim = false;
                    for step in 1..=steps {
                        let t = step as f32 / steps as f32;
                        let ease = 1.0 - (1.0 - t).powi(3);
                        let gx = (start_x + (dst_x - start_x) * ease).round() as i32;
                        let gy = (start_y + (dst_y - start_y) * ease).round() as i32;
                        if !is_point_visible_on_target(gx, gy, &cur_target, hwnd, &mut pid_cache) {
                            occluded_mid_anim = true;
                            break;
                        }
                        update_overlay_frame(hwnd, gx, gy, rgb, None, false, banner.as_deref(), &mut pixels);
                        pump_messages();
                        if steps > 1 {
                            thread::sleep(Duration::from_millis(14));
                        }
                    }
                    cur_x = dst_x;
                    cur_y = dst_y;

                    if occluded_mid_anim {
                        if visible {
                            unsafe {
                                let _ = ShowWindow(hwnd, SW_HIDE);
                            }
                            visible = false;
                        }
                        if let Ok(mut s) = cursor_snapshot().lock() {
                            s.visible = false;
                        }
                        continue;
                    }

                    if click_ripple {
                        for frame in 0..=8 {
                            if !is_point_visible_on_target(x, y, &cur_target, hwnd, &mut pid_cache) {
                                occluded_mid_anim = true;
                                break;
                            }
                            let rt = frame as f32 / 8.0;
                            update_overlay_frame(
                                hwnd,
                                x,
                                y,
                                rgb,
                                Some(rt),
                                right_click,
                                banner.as_deref(),
                                &mut pixels,
                            );
                            pump_messages();
                            thread::sleep(Duration::from_millis(24));
                        }
                        if occluded_mid_anim {
                            if visible {
                                unsafe {
                                    let _ = ShowWindow(hwnd, SW_HIDE);
                                }
                                visible = false;
                            }
                            if let Ok(mut s) = cursor_snapshot().lock() {
                                s.visible = false;
                            }
                            continue;
                        }
                        update_overlay_frame(hwnd, x, y, rgb, None, false, banner.as_deref(), &mut pixels);
                    }
                    last_activity = Instant::now();
                }
                Err(RecvTimeoutError::Timeout) => {
                    if visible
                        && (last_activity.elapsed() >= Duration::from_millis(IDLE_HIDE_MS)
                            || !is_point_visible_on_target(
                                cur_x.round() as i32,
                                cur_y.round() as i32,
                                &cur_target,
                                hwnd,
                                &mut pid_cache,
                            ))
                    {
                        unsafe {
                            let _ = ShowWindow(hwnd, SW_HIDE);
                        }
                        visible = false;
                        if let Ok(mut s) = cursor_snapshot().lock() {
                            s.visible = false;
                        }
                    }
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }

    fn hwnd_title(hwnd: HWND) -> String {
        unsafe {
            let len = GetWindowTextLengthW(hwnd);
            if len <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; (len as usize) + 2];
            let read = GetWindowTextW(hwnd, &mut buf);
            if read <= 0 {
                return String::new();
            }
            OsString::from_wide(&buf[..read as usize])
                .to_string_lossy()
                .to_string()
        }
    }

    fn hwnd_class(hwnd: HWND) -> String {
        unsafe {
            let mut buf = vec![0u16; 256];
            let read = GetClassNameW(hwnd, &mut buf);
            if read <= 0 {
                return String::new();
            }
            OsString::from_wide(&buf[..read as usize])
                .to_string_lossy()
                .to_string()
        }
    }

    fn hwnd_rect(hwnd: HWND) -> Option<RECT> {
        unsafe {
            let mut r = RECT::default();
            if GetWindowRect(hwnd, &mut r).is_ok() {
                Some(r)
            } else {
                None
            }
        }
    }

    struct EnumCtx {
        out: Vec<WinWindowInfo>,
        sys: System,
    }

    unsafe extern "system" fn enum_windows_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut EnumCtx) };
        let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
        if !visible {
            return BOOL(1);
        }
        let title = hwnd_title(hwnd);
        if title.trim().is_empty() {
            return BOOL(1);
        }
        let class_name = hwnd_class(hwnd);
        if class_name == "ReboundVirtualCursorOverlay" {
            return BOOL(1);
        }
        let mut pid = 0u32;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        let Some(rect) = hwnd_rect(hwnd) else {
            return BOOL(1);
        };
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        if width <= 0 || height <= 0 {
            return BOOL(1);
        }
        let minimized = unsafe { IsIconic(hwnd).as_bool() };
        let process = ctx
            .sys
            .process(Pid::from_u32(pid))
            .map(|p| p.name().to_string_lossy().to_string())
            .unwrap_or_default();
        let is_chromium = is_chromium_window_class(&class_name);
        ctx.out.push(WinWindowInfo {
            hwnd: hwnd.0 as usize as u64,
            pid,
            process,
            title,
            class_name,
            x: rect.left,
            y: rect.top,
            width,
            height,
            minimized,
            visible,
            is_chromium,
        });
        BOOL(1)
    }

    pub fn list_windows(query: Option<&str>, pid_filter: Option<u32>) -> Vec<WinWindowInfo> {
        let mut sys = System::new();
        sys.refresh_processes(ProcessesToUpdate::All, true);
        let mut ctx = EnumCtx {
            out: Vec::new(),
            sys,
        };
        unsafe {
            let _ = EnumWindows(
                Some(enum_windows_cb),
                LPARAM(&mut ctx as *mut EnumCtx as isize),
            );
        }
        let q = query.unwrap_or("").trim().to_ascii_lowercase();
        ctx.out
            .into_iter()
            .filter(|w| {
                if let Some(p) = pid_filter {
                    if w.pid != p {
                        return false;
                    }
                }
                if !q.is_empty() {
                    let hay = format!("{} {} {}", w.title, w.process, w.class_name).to_ascii_lowercase();
                    if !hay.contains(&q) {
                        return false;
                    }
                }
                true
            })
            .collect()
    }

    pub fn select_unique_window(
        wins: Vec<WinWindowInfo>,
        title_opt: Option<&str>,
        pid_opt: Option<u32>,
    ) -> Result<WinWindowInfo> {
        if wins.is_empty() {
            bail!("No matching window found. Call virtual_mouse(action='list_windows') first to obtain a valid hwnd.");
        }
        if wins.len() > 1 {
            let listed: Vec<String> = wins
                .iter()
                .take(12)
                .map(|w| {
                    format!(
                        "  - hwnd={} pid={} process=\"{}\" title=\"{}\"",
                        w.hwnd, w.pid, w.process, w.title
                    )
                })
                .collect();
            bail!(
                "Refused ambiguous window match ({} windows matched title={:?} pid={:?}). Pass the exact 'hwnd' from virtual_mouse(action='list_windows') so input never goes to the wrong window:\n{}",
                wins.len(),
                title_opt.unwrap_or(""),
                pid_opt,
                listed.join("\n")
            );
        }
        Ok(wins.into_iter().next().unwrap())
    }

    pub fn resolve_target_window(
        hwnd_opt: Option<u64>,
        pid_opt: Option<u32>,
        title_opt: Option<&str>,
    ) -> Result<WinWindowInfo> {
        if let Some(h) = hwnd_opt {
            if h == 0 {
                bail!("Invalid hwnd: 0");
            }
            let hwnd = HWND(h as usize as *mut std::ffi::c_void);
            if !unsafe { IsWindow(Some(hwnd)).as_bool() } {
                bail!("Window handle {h} is no longer valid. Call list_windows again.");
            }
            let rect = hwnd_rect(hwnd).context("Could not query window bounds")?;
            let mut pid = 0u32;
            unsafe {
                let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
            }
            let class_name = hwnd_class(hwnd);
            let title = hwnd_title(hwnd);
            let mut sys = System::new();
            sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
            let process = sys
                .process(Pid::from_u32(pid))
                .map(|p| p.name().to_string_lossy().to_string())
                .unwrap_or_default();
            return Ok(WinWindowInfo {
                hwnd: h,
                pid,
                process,
                title,
                is_chromium: is_chromium_window_class(&class_name),
                class_name,
                x: rect.left,
                y: rect.top,
                width: (rect.right - rect.left).max(1),
                height: (rect.bottom - rect.top).max(1),
                minimized: unsafe { IsIconic(hwnd).as_bool() },
                visible: unsafe { IsWindowVisible(hwnd).as_bool() },
            });
        }
        let wins = list_windows(title_opt, pid_opt);
        select_unique_window(wins, title_opt, pid_opt)
    }

    /// Resolves the deepest child HWND at a window-local point and returns (child_hwnd, client_x, client_y).
    fn resolve_child_at_point(top_hwnd: HWND, win_x: i32, win_y: i32) -> (HWND, i32, i32) {
        let Some(top_rect) = hwnd_rect(top_hwnd) else {
            return (top_hwnd, win_x, win_y);
        };
        let screen_x = top_rect.left + win_x;
        let screen_y = top_rect.top + win_y;
        let mut cur = top_hwnd;
        for _ in 0..8 {
            let Some(r) = hwnd_rect(cur) else { break };
            let pt = POINT {
                x: screen_x - r.left,
                y: screen_y - r.top,
            };
            let next = unsafe {
                ChildWindowFromPointEx(
                    cur,
                    pt,
                    CWP_SKIPINVISIBLE | CWP_SKIPDISABLED | CWP_SKIPTRANSPARENT,
                )
            };
            if next.0.is_null() || next == cur {
                break;
            }
            cur = next;
        }
        let (cx, cy) = if let Some(cr) = hwnd_rect(cur) {
            let mut client_rect = RECT::default();
            let _ = unsafe { GetClientRect(cur, &mut client_rect) };
            let border_x = ((cr.right - cr.left) - (client_rect.right - client_rect.left)) / 2;
            let border_y = (cr.bottom - cr.top) - (client_rect.bottom - client_rect.top) - border_x.max(0);
            (
                (screen_x - cr.left - border_x.max(0)).max(0),
                (screen_y - cr.top - border_y.max(0)).max(0),
            )
        } else {
            (win_x, win_y)
        };
        (cur, cx, cy)
    }

    fn make_lparam(x: i32, y: i32) -> LPARAM {
        let lx = (x as i16 as u16) as usize;
        let ly = (y as i16 as u16) as usize;
        LPARAM(((ly << 16) | lx) as isize)
    }

    /// Captures ONLY the target window in the background via PrintWindow(PW_RENDERFULLCONTENT).
    /// Works even when the target window is behind the user's active window.
    pub fn capture_window_png(win: &WinWindowInfo) -> Result<(Vec<u8>, u32, u32)> {
        if win.minimized {
            bail!("Cannot screenshot a minimized window via PrintWindow (bounds unavailable while minimized). Use action='inspect' for its UIA tree.");
        }
        let hwnd = HWND(win.hwnd as usize as *mut std::ffi::c_void);
        let w = win.width.clamp(1, 7680);
        let h = win.height.clamp(1, 4320);
        let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
        let captured = unsafe {
            let screen_dc = GetDC(None);
            if screen_dc.is_invalid() {
                bail!("GetDC failed");
            }
            let mem_dc = CreateCompatibleDC(Some(screen_dc));
            if mem_dc.is_invalid() {
                let _ = ReleaseDC(None, screen_dc);
                bail!("CreateCompatibleDC failed");
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let res = if let Ok(hbmp) =
                CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            {
                let old = SelectObject(mem_dc, hbmp.into());
                let mut ok = PrintWindow(hwnd, mem_dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)).as_bool();
                if !ok {
                    ok = PrintWindow(hwnd, mem_dc, PRINT_WINDOW_FLAGS(0)).as_bool();
                }
                if ok && !bits.is_null() {
                    let raw = std::slice::from_raw_parts(bits as *const u8, rgba.len());
                    for i in (0..rgba.len()).step_by(4) {
                        rgba[i] = raw[i + 2];
                        rgba[i + 1] = raw[i + 1];
                        rgba[i + 2] = raw[i];
                        rgba[i + 3] = 255;
                    }
                }
                let _ = SelectObject(mem_dc, old);
                let _ = DeleteObject(hbmp.into());
                ok
            } else {
                false
            };
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
            res
        };
        if !captured {
            bail!("PrintWindow failed for hwnd {} ({})", win.hwnd, win.title);
        }
        let mut png_bytes = Vec::new();
        let mut cursor = std::io::Cursor::new(&mut png_bytes);
        let img = image::RgbaImage::from_raw(w as u32, h as u32, rgba)
            .context("Failed to assemble RGBA image")?;
        img.write_to(&mut cursor, image::ImageFormat::Png)
            .context("Failed to encode PNG screenshot")?;
        Ok((png_bytes, w as u32, h as u32))
    }

    /// Runs a PowerShell UI Automation script strictly without stealing focus or moving the physical mouse.
    async fn run_uia_powershell(script: &str, envs: &[(&str, String)], budget: Duration) -> Result<String> {
        let timeout = budget.min(Duration::from_millis(8000));
        let mut cmd = tokio::process::Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-Sta", "-Command", script])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for (k, v) in envs {
            cmd.env(k, v);
        }
        cmd.creation_flags(CREATE_NO_WINDOW);
        let out = tokio::time::timeout(timeout, cmd.output())
            .await
            .context("UI Automation query timed out")??;
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if !out.status.success() && stdout.is_empty() {
            bail!("UI Automation error: {}", if stderr.is_empty() { "unknown" } else { &stderr });
        }
        Ok(stdout)
    }

    pub async fn inspect_window_uia(
        win: &WinWindowInfo,
        query: &str,
        max_elements: usize,
        budget: Duration,
    ) -> Result<Value> {
        let script = r#"
$ErrorActionPreference='SilentlyContinue'
[Console]::OutputEncoding=[System.Text.Encoding]::UTF8
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
$hwnd=[IntPtr][int64]$env:REBOUND_VM_HWND
$q=($env:REBOUND_VM_QUERY).ToLowerInvariant()
$max=[int]$env:REBOUND_VM_MAX
$win=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
if($null -eq $win){ Write-Output '{"error":"window_not_found"}'; exit 1 }
$wr=$win.Current.BoundingRectangle
$wx=[int]$wr.Left; $wy=[int]$wr.Top
$all=$win.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
$items=New-Object System.Collections.ArrayList
$idx=0
foreach($el in $all){
  if($items.Count -ge $max){ break }
  $c=$el.Current
  if($c.IsOffscreen){ continue }
  $ct=$c.ControlType.ProgrammaticName -replace '^ControlType\.',''
  $name=[string]$c.Name
  $aid=[string]$c.AutomationId
  $pats=@()
  $p=$null
  if($el.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$p)){ $pats+='Invoke' }
  if($el.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern,[ref]$p)){ $pats+='Toggle' }
  if($el.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern,[ref]$p)){ $pats+='Value' }
  if($el.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern,[ref]$p)){ $pats+='Select' }
  if($el.TryGetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern,[ref]$p)){ $pats+='Expand' }
  if($pats.Count -eq 0 -and $name.Trim().Length -eq 0 -and $aid.Trim().Length -eq 0){ continue }
  if($q.Length -gt 0){
    $hay=($name+' '+$aid+' '+$ct).ToLowerInvariant()
    if(-not $hay.Contains($q)){ continue }
  }
  $r=$c.BoundingRectangle
  if([double]::IsInfinity($r.Width) -or [double]::IsNaN($r.Width) -or $r.Width -le 0 -or $r.Height -le 0){ continue }
  $lx=[int]($r.Left - $wx); $ly=[int]($r.Top - $wy)
  $rw=[int]$r.Width; $rh=[int]$r.Height
  [void]$items.Add([ordered]@{
    index=$idx; role=$ct; name=$name; automationId=$aid;
    x=$lx; y=$ly; width=$rw; height=$rh;
    centerX=($lx + [int]($rw/2)); centerY=($ly + [int]($rh/2));
    patterns=$pats
  })
  $idx++
}
$res=[ordered]@{ hwnd=[int64]$hwnd; totalScanned=$all.Count; count=$items.Count; elements=$items }
Write-Output ($res | ConvertTo-Json -Depth 5 -Compress)
"#;
        let raw = run_uia_powershell(
            script,
            &[
                ("REBOUND_VM_HWND", win.hwnd.to_string()),
                ("REBOUND_VM_QUERY", query.to_string()),
                ("REBOUND_VM_MAX", max_elements.clamp(1, 250).to_string()),
            ],
            budget,
        )
        .await?;
        let parsed: Value = serde_json::from_str(&raw)
            .with_context(|| format!("Invalid UIA JSON output: {}", raw.chars().take(200).collect::<String>()))?;
        Ok(parsed)
    }

    /// Attempts background UIA activation (Invoke/Toggle/Select/Expand) for a matching element.
    /// Returns Some((route, screen_x, screen_y, matched_name)) on success; never touches physical mouse or focus.
    pub async fn try_uia_activate(
        win: &WinWindowInfo,
        element_name: Option<&str>,
        automation_id: Option<&str>,
        point_screen: Option<(i32, i32)>,
        budget: Duration,
    ) -> Option<(String, i32, i32, String)> {
        let script = r#"
$ErrorActionPreference='SilentlyContinue'
[Console]::OutputEncoding=[System.Text.Encoding]::UTF8
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
$hwnd=[IntPtr][int64]$env:REBOUND_VM_HWND
$wantName=$env:REBOUND_VM_NAME
$wantAid=$env:REBOUND_VM_AID
$wantPt=$env:REBOUND_VM_PT
$win=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
if($null -eq $win){ exit 2 }
$target=$null
if($wantAid -and $wantAid.Length -gt 0){
  $cond=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::AutomationIdProperty,$wantAid)
  $target=$win.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$cond)
}
if($null -eq $target -and $wantName -and $wantName.Length -gt 0){
  $cond=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,$wantName)
  $target=$win.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$cond)
  if($null -eq $target){
    $low=$wantName.ToLowerInvariant()
    $all=$win.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
    foreach($el in $all){
      $n=[string]$el.Current.Name
      if($n -and $n.ToLowerInvariant().Contains($low)){ $target=$el; break }
    }
  }
}
if($null -eq $target -and $wantPt -and $wantPt.Contains(',')){
  $parts=$wantPt.Split(',')
  $pt=New-Object System.Windows.Point([double]$parts[0],[double]$parts[1])
  $cand=[System.Windows.Automation.AutomationElement]::FromPoint($pt)
  if($null -ne $cand -and $cand.Current.ProcessId -eq $win.Current.ProcessId){
    $target=$cand
  }
}
if($null -eq $target){ exit 3 }
$r=$target.Current.BoundingRectangle
$sx=[int]($r.Left + $r.Width/2); $sy=[int]($r.Top + $r.Height/2)
$route=''
$p=$null
if($target.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$p)){ $p.Invoke(); $route='uia_invoke' }
elseif($target.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern,[ref]$p)){ $p.Toggle(); $route='uia_toggle' }
elseif($target.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern,[ref]$p)){ $p.Select(); $route='uia_select' }
elseif($target.TryGetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern,[ref]$p)){
  if($p.Current.ExpandCollapseState -eq [System.Windows.Automation.ExpandCollapseState]::Collapsed){ $p.Expand() } else { $p.Collapse() }
  $route='uia_expand'
}
if($route -eq ''){ exit 4 }
$out=[ordered]@{ route=$route; sx=$sx; sy=$sy; name=[string]$target.Current.Name }
Write-Output ($out | ConvertTo-Json -Compress)
"#;
        let pt_s = point_screen
            .map(|(x, y)| format!("{x},{y}"))
            .unwrap_or_default();
        let raw = run_uia_powershell(
            script,
            &[
                ("REBOUND_VM_HWND", win.hwnd.to_string()),
                ("REBOUND_VM_NAME", element_name.unwrap_or("").to_string()),
                ("REBOUND_VM_AID", automation_id.unwrap_or("").to_string()),
                ("REBOUND_VM_PT", pt_s),
            ],
            budget,
        )
        .await
        .ok()?;
        let v: Value = serde_json::from_str(&raw).ok()?;
        let route = v.get("route")?.as_str()?.to_string();
        let sx = v.get("sx")?.as_i64()? as i32;
        let sy = v.get("sy")?.as_i64()? as i32;
        let nm = v.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string();
        Some((route, sx, sy, nm))
    }

    /// Sets a text value directly via UIA ValuePattern in the background (zero focus steal).
    pub async fn try_uia_set_value(
        win: &WinWindowInfo,
        element_name: Option<&str>,
        automation_id: Option<&str>,
        text: &str,
        budget: Duration,
    ) -> Option<(i32, i32, String)> {
        let script = r#"
$ErrorActionPreference='SilentlyContinue'
[Console]::OutputEncoding=[System.Text.Encoding]::UTF8
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
$hwnd=[IntPtr][int64]$env:REBOUND_VM_HWND
$wantName=$env:REBOUND_VM_NAME
$wantAid=$env:REBOUND_VM_AID
$val=$env:REBOUND_VM_VAL
$win=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
if($null -eq $win){ exit 2 }
$target=$null
if($wantAid -and $wantAid.Length -gt 0){
  $cond=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::AutomationIdProperty,$wantAid)
  $target=$win.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$cond)
}
if($null -eq $target -and $wantName -and $wantName.Length -gt 0){
  $cond=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,$wantName)
  $target=$win.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$cond)
}
if($null -eq $target){ exit 3 }
$p=$null
if(-not $target.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern,[ref]$p)){ exit 4 }
$p.SetValue($val)
$r=$target.Current.BoundingRectangle
$sx=[int]($r.Left + $r.Width/2); $sy=[int]($r.Top + $r.Height/2)
Write-Output (([ordered]@{ sx=$sx; sy=$sy; name=[string]$target.Current.Name }) | ConvertTo-Json -Compress)
"#;
        let raw = run_uia_powershell(
            script,
            &[
                ("REBOUND_VM_HWND", win.hwnd.to_string()),
                ("REBOUND_VM_NAME", element_name.unwrap_or("").to_string()),
                ("REBOUND_VM_AID", automation_id.unwrap_or("").to_string()),
                ("REBOUND_VM_VAL", text.to_string()),
            ],
            budget,
        )
        .await
        .ok()?;
        let v: Value = serde_json::from_str(&raw).ok()?;
        let sx = v.get("sx")?.as_i64()? as i32;
        let sy = v.get("sy")?.as_i64()? as i32;
        let nm = v.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string();
        Some((sx, sy, nm))
    }

    pub fn post_background_click(
        win: &WinWindowInfo,
        win_x: i32,
        win_y: i32,
        kind: &str,
    ) -> Result<(u64, i32, i32)> {
        let top = HWND(win.hwnd as usize as *mut std::ffi::c_void);
        let (target, cx, cy) = resolve_child_at_point(top, win_x, win_y);
        let lp = make_lparam(cx, cy);
        unsafe {
            let _ = PostMessageW(Some(target), WM_MOUSEMOVE, WPARAM(0), lp);
            match kind {
                "right_click" => {
                    let _ = PostMessageW(Some(target), WM_RBUTTONDOWN, WPARAM(0x0002), lp);
                    let _ = PostMessageW(Some(target), WM_RBUTTONUP, WPARAM(0), lp);
                }
                "double_click" => {
                    let _ = PostMessageW(Some(target), WM_LBUTTONDOWN, WPARAM(0x0001), lp);
                    let _ = PostMessageW(Some(target), WM_LBUTTONUP, WPARAM(0), lp);
                    let _ = PostMessageW(Some(target), WM_LBUTTONDBLCLK, WPARAM(0x0001), lp);
                    let _ = PostMessageW(Some(target), WM_LBUTTONUP, WPARAM(0), lp);
                }
                _ => {
                    let _ = PostMessageW(Some(target), WM_LBUTTONDOWN, WPARAM(0x0001), lp);
                    let _ = PostMessageW(Some(target), WM_LBUTTONUP, WPARAM(0), lp);
                }
            }
        }
        Ok((target.0 as usize as u64, cx, cy))
    }

    pub fn post_background_scroll(
        win: &WinWindowInfo,
        win_x: i32,
        win_y: i32,
        delta_y: i32,
        delta_x: i32,
    ) -> Result<()> {
        let top = HWND(win.hwnd as usize as *mut std::ffi::c_void);
        let (target, _, _) = resolve_child_at_point(top, win_x, win_y);
        // WM_MOUSEWHEEL / WM_MOUSEHWHEEL carry screen coordinates in lParam
        let screen_x = win.x + win_x;
        let screen_y = win.y + win_y;
        let lp = make_lparam(screen_x, screen_y);
        unsafe {
            if delta_y != 0 {
                let wheel = ((delta_y as i16 as u16) as usize) << 16;
                let _ = PostMessageW(Some(target), WM_MOUSEWHEEL, WPARAM(wheel), lp);
            }
            if delta_x != 0 {
                let wheel = ((delta_x as i16 as u16) as usize) << 16;
                let _ = PostMessageW(Some(target), WM_MOUSEHWHEEL, WPARAM(wheel), lp);
            }
        }
        Ok(())
    }

    pub fn post_background_text(
        win: &WinWindowInfo,
        text: &str,
        win_x: Option<i32>,
        win_y: Option<i32>,
    ) -> Result<(usize, u64)> {
        let target = resolve_key_target(win, win_x, win_y);
        let mut count = 0usize;
        for unit in text.encode_utf16() {
            unsafe {
                let _ = PostMessageW(Some(target), WM_CHAR, WPARAM(unit as usize), LPARAM(1));
            }
            count += 1;
        }
        Ok((count, target.0 as usize as u64))
    }

    unsafe extern "system" fn find_edit_child_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let found = unsafe { &mut *(lparam.0 as *mut isize) };
        if is_edit_window_class(&hwnd_class(hwnd)) && unsafe { IsWindowVisible(hwnd).as_bool() } {
            *found = hwnd.0 as isize;
            return BOOL(0);
        }
        BOOL(1)
    }

    /// Control that receives background keystrokes, chosen without touching any focus:
    /// explicit point > the target thread's own focus (read-only `GetGUIThreadInfo`) >
    /// first visible Edit/RichEdit child > the top window.
    fn resolve_key_target(win: &WinWindowInfo, win_x: Option<i32>, win_y: Option<i32>) -> HWND {
        let top = HWND(win.hwnd as usize as *mut std::ffi::c_void);
        if let (Some(x), Some(y)) = (win_x, win_y) {
            return resolve_child_at_point(top, x, y).0;
        }
        unsafe {
            let tid = GetWindowThreadProcessId(top, None);
            let mut gui = GUITHREADINFO {
                cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            if tid != 0
                && GetGUIThreadInfo(tid, &mut gui).is_ok()
                && !gui.hwndFocus.0.is_null()
                && (gui.hwndFocus == top || IsChild(top, gui.hwndFocus).as_bool())
            {
                return gui.hwndFocus;
            }
            let mut found: isize = 0;
            let _ = EnumChildWindows(Some(top), Some(find_edit_child_cb), LPARAM(&mut found as *mut isize as isize));
            if found != 0 {
                return HWND(found as *mut std::ffi::c_void);
            }
        }
        top
    }

    /// Finds the app's own menu command bound to `chord` (shortcut text after the tab in a menu item).
    fn find_menu_command(menu: HMENU, chord: &KeyChord, depth: u32) -> Option<(u32, String)> {
        if menu.0.is_null() || depth > 3 {
            return None;
        }
        let count = unsafe { GetMenuItemCount(Some(menu)) };
        for i in 0..count.max(0) {
            let sub = unsafe { GetSubMenu(menu, i) };
            if !sub.0.is_null() {
                if let Some(hit) = find_menu_command(sub, chord, depth + 1) {
                    return Some(hit);
                }
                continue;
            }
            let id = unsafe { GetMenuItemID(menu, i) };
            if id == 0 || id == u32::MAX {
                continue;
            }
            let mut buf = [0u16; 256];
            let n = unsafe { GetMenuStringW(menu, i as u32, Some(&mut buf), MF_BYPOSITION) };
            if n <= 0 {
                continue;
            }
            let text = String::from_utf16_lossy(&buf[..n as usize]);
            if menu_accelerator_chord(&text).is_some_and(|acc| acc.same_keys(chord)) {
                let item = text.split('\t').next().unwrap_or("").replace('&', "");
                return Some((id, item));
            }
        }
        None
    }

    /// One resolved keystroke: the messages posted to one window, and how they were chosen.
    pub struct KeyStep {
        pub label: String,
        pub route: &'static str,
        pub detail: String,
        target: u64,
        msgs: Vec<(u32, usize, isize)>,
    }

    /// Resolves every chord to a background route BEFORE anything is sent, so a sequence never
    /// runs half-way. Returns the steps and the control that receives plain keys.
    pub fn plan_key_steps(
        win: &WinWindowInfo,
        chords: &[KeyChord],
        win_x: Option<i32>,
        win_y: Option<i32>,
    ) -> Result<(Vec<KeyStep>, u64)> {
        let top = HWND(win.hwnd as usize as *mut std::ffi::c_void);
        let target = resolve_key_target(win, win_x, win_y);
        let target_raw = target.0 as usize as u64;
        let target_is_edit = is_edit_window_class(&hwnd_class(target));
        let menu = unsafe { GetMenu(top) };
        let mut steps = Vec::with_capacity(chords.len());
        for chord in chords {
            let label = chord.label();
            if !chord.has_modifiers() {
                let scan = unsafe { MapVirtualKeyW(chord.vk, MAPVK_VK_TO_VSC) } as usize;
                let down = (1usize | (scan << 16)) as isize;
                let up = (1usize | (scan << 16) | (1usize << 30) | (1usize << 31)) as isize;
                let vk = chord.vk as usize;
                steps.push(KeyStep { label, route: "post_message_key", detail: String::new(), target: target_raw, msgs: vec![(WM_KEYDOWN, vk, down), (WM_KEYUP, vk, up)] });
                continue;
            }
            if let Some((id, item)) = find_menu_command(menu, chord, 0) {
                steps.push(KeyStep { label, route: "menu_command", detail: item, target: win.hwnd, msgs: vec![(WM_COMMAND, id as usize, 0)] });
                continue;
            }
            if target_is_edit {
                if let Some((msg, wp, lp, name)) = edit_message_for_chord(chord) {
                    steps.push(KeyStep { label, route: "edit_message", detail: name.to_string(), target: target_raw, msgs: vec![(msg, wp, lp)] });
                    continue;
                }
            }
            if win.is_chromium {
                bail!(
                    "Nothing was sent: '{label}' targets a Chromium/Electron window, where background key chords need CDP. Use a CDP browser tool instead (playwright or chrome-devtools press_key, cua-driver browser tools), which dispatch modifiers without touching the user's keyboard."
                );
            }
            bail!(
                "Nothing was sent: no background route for '{label}' in this window (no menu command bound to it, and the target is not a standard text field). Posting the bare key would type it without the modifier, because apps read the user's real modifier state. Use type_text for text, click with element_name / automation_id for a named button (UI Automation), or pass x/y over a text field."
            );
        }
        Ok((steps, target_raw))
    }

    /// Posts the planned messages in order (one thread queue keeps them ordered).
    pub fn run_key_steps(steps: &[KeyStep]) -> Result<()> {
        for step in steps {
            let hwnd = HWND(step.target as usize as *mut std::ffi::c_void);
            for &(msg, wp, lp) in &step.msgs {
                unsafe { PostMessageW(Some(hwnd), msg, WPARAM(wp), LPARAM(lp)) }
                    .with_context(|| format!("Could not post '{}' to window {}", step.label, step.target))?;
            }
        }
        Ok(())
    }

    /// Screen point for the keystroke banner: the given window-local point, else inside the target control.
    pub fn key_overlay_point(win: &WinWindowInfo, target: u64, win_x: Option<i32>, win_y: Option<i32>) -> (i32, i32) {
        if let (Some(x), Some(y)) = (win_x, win_y) {
            return (win.x + x, win.y + y);
        }
        match hwnd_rect(HWND(target as usize as *mut std::ffi::c_void)) {
            Some(r) => (r.left + 24, r.top + 24),
            None => (win.x + 24, win.y + 48),
        }
    }
}

pub async fn execute_virtual_mouse(
    args: &Value,
    session_id: &str,
    protect_user_mouse: bool,
    protect_user_keyboard: bool,
    ocr_images: bool,
    pass_images: bool,
    capture_root: &Path,
    configured_ext_servers: &[String],
    budget: Duration,
) -> Result<VirtualMouseOutput> {
    let action = args
        .get("action")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("status")
        .to_ascii_lowercase();

    if action == "status" {
        let snap = cursor_snapshot().lock().unwrap().clone();
        let has_cua = configured_ext_servers
            .iter()
            .any(|s| s.eq_ignore_ascii_case("cua-driver"));
        let has_anode = configured_ext_servers
            .iter()
            .any(|s| s.eq_ignore_ascii_case("anode"));
        let has_browser_mcp = configured_ext_servers.iter().any(|s| {
            let l = s.to_ascii_lowercase();
            l.contains("playwright") || l.contains("chrome-devtools")
        });
        let payload = json!({
            "supported": cfg!(target_os = "windows"),
            "os": std::env::consts::OS,
            "engine": if cfg!(target_os = "windows") { "rebound-native-win32-overlay-uia-postmessage" } else { "delegate-to-cua-driver" },
            "neverMovesPhysicalMouse": true,
            "neverStealsFocus": true,
            "protectUserMouse": protect_user_mouse,
            "protectUserKeyboard": protect_user_keyboard,
            "neverTouchesPhysicalKeyboard": true,
            "interactiveDesktop": crate::platform::has_interactive_desktop(),
            "cursor": {
                "visible": snap.visible,
                "x": snap.x,
                "y": snap.y,
                "label": snap.label,
                "lastAction": snap.last_action,
                "lastKeys": snap.last_keys
            },
            "companions": {
                "cuaDriverConfigured": has_cua,
                "anodeConfigured": has_anode,
                "browserMcpConfigured": has_browser_mcp
            }
        });
        return Ok(VirtualMouseOutput {
            text: serde_json::to_string_pretty(&payload)?,
            images: Vec::new(),
                    saved_captures: Vec::new(),
        });
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = (ocr_images, pass_images, capture_root, budget, session_id);
        if action == "hide" {
            if let Ok(mut s) = cursor_snapshot().lock() {
                s.visible = false;
            }
            return Ok(VirtualMouseOutput {
                text: json!({ "ok": true, "action": "hide", "physicalMouseMoved": false }).to_string(),
                images: Vec::new(),
                    saved_captures: Vec::new(),
            });
        }
        bail!(
            "Native virtual_mouse action '{}' is currently built-in on Windows. On {}, use ext_call with cua-driver (delivery_mode='background') or playwright/chrome-devtools for zero physical-mouse interference.",
            action,
            std::env::consts::OS
        );
    }

    #[cfg(target_os = "windows")]
    {
        let hwnd_opt = args.get("hwnd").and_then(|v| v.as_u64());
        let pid_opt = args.get("pid").and_then(|v| v.as_u64()).map(|n| n as u32);
        let title_opt = args
            .get("title")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let x_opt = args.get("x").and_then(|v| v.as_f64()).map(|n| n.round() as i32);
        let y_opt = args.get("y").and_then(|v| v.as_f64()).map(|n| n.round() as i32);
        let element_name = args
            .get("element_name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let automation_id = args
            .get("automation_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());

        match action.as_str() {
            "hide" => {
                win_impl::send_overlay_hide();
                Ok(VirtualMouseOutput {
                    text: json!({ "ok": true, "action": "hide", "physicalMouseMoved": false, "focusStolen": false }).to_string(),
                    images: Vec::new(),
                    saved_captures: Vec::new(),
                })
            }
            "list_windows" => {
                let query = args.get("query").and_then(|v| v.as_str()).or(title_opt);
                let wins = win_impl::list_windows(query, pid_opt);
                let items: Vec<Value> = wins
                    .into_iter()
                    .take(80)
                    .map(|w| {
                        json!({
                            "hwnd": w.hwnd,
                            "pid": w.pid,
                            "process": w.process,
                            "title": w.title,
                            "class": w.class_name,
                            "x": w.x,
                            "y": w.y,
                            "width": w.width,
                            "height": w.height,
                            "minimized": w.minimized,
                            "visible": w.visible,
                            "isChromium": w.is_chromium
                        })
                    })
                    .collect();
                Ok(VirtualMouseOutput {
                    text: serde_json::to_string_pretty(&json!({
                        "count": items.len(),
                        "windows": items,
                        "physicalMouseMoved": false,
                        "focusStolen": false
                    }))?,
                    images: Vec::new(),
                    saved_captures: Vec::new(),
                })
            }
            "inspect" => {
                let win = win_impl::resolve_target_window(hwnd_opt, pid_opt, title_opt)?;
                let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                let max_el = args
                    .get("max_elements")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as usize)
                    .unwrap_or(100);
                let tree = win_impl::inspect_window_uia(&win, query, max_el, budget).await?;
                Ok(VirtualMouseOutput {
                    text: serde_json::to_string_pretty(&json!({
                        "window": {
                            "hwnd": win.hwnd,
                            "pid": win.pid,
                            "process": win.process,
                            "title": win.title,
                            "width": win.width,
                            "height": win.height,
                            "isChromium": win.is_chromium
                        },
                        "uia": tree,
                        "physicalMouseMoved": false,
                        "focusStolen": false
                    }))?,
                    images: Vec::new(),
                    saved_captures: Vec::new(),
                })
            }
            "screenshot" => {
                let win = win_impl::resolve_target_window(hwnd_opt, pid_opt, title_opt)?;
                let win_clone = win.clone();
                let (png_bytes, w, h) =
                    tokio::task::spawn_blocking(move || win_impl::capture_window_png(&win_clone))
                        .await
                        .context("Screenshot task failed")??;
                let mut images = Vec::new();
                if pass_images {
                    let b64 = crate::icon::base64_encode(&png_bytes);
                    images.push(("image/png".to_string(), b64));
                }
                let saved = crate::mcp_hub::save_external_capture(
                    capture_root,
                    "virtual-mouse",
                    "screenshot",
                    "image/png",
                    &png_bytes,
                    1,
                );
                let mut text = format!(
                    "Background window screenshot: hwnd={} pid={} title=\"{}\" ({w}x{h}, {} bytes, physicalMouseMoved=false, focusStolen=false)",
                    win.hwnd,
                    win.pid,
                    win.title,
                    png_bytes.len()
                );
                let mut saved_captures = Vec::new();
                if let Some(saved_path) = saved {
                    if let Some(fname) = saved_path.file_name().and_then(|s| s.to_str()) {
                        saved_captures.push((fname.to_string(), "image/png".to_string()));
                    }
                    text.push_str(&format!(
                        "\n[image image/png {w}x{h}, {} bytes, saved: {}]",
                        png_bytes.len(),
                        crate::config::display_path(&saved_path)
                    ));
                    if ocr_images {
                        if let Some((engine, ocr_txt)) =
                            crate::mcp_hub::run_local_ocr(&saved_path, budget).await
                        {
                            text.push_str(&format!(
                                "\n[local OCR ({engine}) -- window-local pixel coordinates (x,y):]\n{ocr_txt}"
                            ));
                        }
                    }
                }
                Ok(VirtualMouseOutput { text, images, saved_captures })
            }
            "move" => {
                let x = x_opt.context("Missing x coordinate for virtual_mouse move")?;
                let y = y_opt.context("Missing y coordinate for virtual_mouse move")?;
                let (sx, sy, win_meta, target) = if hwnd_opt.is_some() || pid_opt.is_some() || title_opt.is_some() {
                    let win = win_impl::resolve_target_window(hwnd_opt, pid_opt, title_opt)?;
                    (
                        win.x + x,
                        win.y + y,
                        Some(json!({ "hwnd": win.hwnd, "title": win.title })),
                        win_impl::OverlayTarget::Hwnd(win.hwnd),
                    )
                } else {
                    (x, y, None, win_impl::OverlayTarget::Any)
                };
                win_impl::send_overlay_move(sx, sy, session_id, false, false, target);
                Ok(VirtualMouseOutput {
                    text: json!({
                        "ok": true,
                        "action": "move",
                        "screenX": sx,
                        "screenY": sy,
                        "window": win_meta,
                        "physicalMouseMoved": false,
                        "focusStolen": false
                    })
                    .to_string(),
                    images: Vec::new(),
                    saved_captures: Vec::new(),
                })
            }
            "click" | "double_click" | "right_click" => {
                let win = win_impl::resolve_target_window(hwnd_opt, pid_opt, title_opt)?;
                let is_right = action == "right_click";
                let is_single_left = action == "click";

                // Priority 1: Background UIA Invoke/Toggle/Select/Expand (works on UWP/WinUI3/WPF/Win32 even when occluded/minimized)
                if is_single_left && (element_name.is_some() || automation_id.is_some()) {
                    if let Some((route, sx, sy, matched)) =
                        win_impl::try_uia_activate(&win, element_name, automation_id, None, budget).await
                    {
                        win_impl::send_overlay_move(sx, sy, session_id, true, false, win_impl::OverlayTarget::Hwnd(win.hwnd));
                        return Ok(VirtualMouseOutput {
                            text: json!({
                                "ok": true,
                                "action": action,
                                "route": route,
                                "matchedElement": matched,
                                "hwnd": win.hwnd,
                                "pid": win.pid,
                                "title": win.title,
                                "screenX": sx,
                                "screenY": sy,
                                "physicalMouseMoved": false,
                                "focusStolen": false
                            })
                            .to_string(),
                            images: Vec::new(),
                    saved_captures: Vec::new(),
                        });
                    }
                }

                let wx = x_opt.context("Provide (x, y) window-local pixels or element_name / automation_id")?;
                let wy = y_opt.context("Provide (x, y) window-local pixels or element_name / automation_id")?;
                let sx = win.x + wx;
                let sy = win.y + wy;

                // For single left-click at (x, y), try UIA hit-test at that screen point if window isn't minimized
                if is_single_left && !win.minimized {
                    if let Some((route, usx, usy, matched)) =
                        win_impl::try_uia_activate(&win, None, None, Some((sx, sy)), budget.min(Duration::from_millis(2500))).await
                    {
                        win_impl::send_overlay_move(usx, usy, session_id, true, false, win_impl::OverlayTarget::Hwnd(win.hwnd));
                        return Ok(VirtualMouseOutput {
                            text: json!({
                                "ok": true,
                                "action": action,
                                "route": route,
                                "matchedElement": matched,
                                "hwnd": win.hwnd,
                                "pid": win.pid,
                                "title": win.title,
                                "windowX": wx,
                                "windowY": wy,
                                "screenX": usx,
                                "screenY": usy,
                                "physicalMouseMoved": false,
                                "focusStolen": false
                            })
                            .to_string(),
                            images: Vec::new(),
                    saved_captures: Vec::new(),
                        });
                    }
                }

                // Priority 2: Background PostMessageW directly to target child control (zero physical cursor movement, zero focus steal)
                win_impl::send_overlay_move(sx, sy, session_id, true, is_right, win_impl::OverlayTarget::Hwnd(win.hwnd));
                let (child_hwnd, cx, cy) = win_impl::post_background_click(&win, wx, wy, &action)?;
                let mut res = json!({
                    "ok": true,
                    "action": action,
                    "route": "post_message",
                    "hwnd": win.hwnd,
                    "childHwnd": child_hwnd,
                    "pid": win.pid,
                    "title": win.title,
                    "windowX": wx,
                    "windowY": wy,
                    "clientX": cx,
                    "clientY": cy,
                    "screenX": sx,
                    "screenY": sy,
                    "physicalMouseMoved": false,
                    "focusStolen": false
                });
                if win.is_chromium {
                    res["hint"] = json!(
                        "Target is a Chromium/Electron window: web DOM content may ignore Win32 PostMessage. For reliable background browser clicks without touching the user's mouse, prefer CDP tools (cua-driver/browser_click, playwright, or chrome-devtools)."
                    );
                }
                Ok(VirtualMouseOutput {
                    text: res.to_string(),
                    images: Vec::new(),
                    saved_captures: Vec::new(),
                })
            }
            "scroll" => {
                let win = win_impl::resolve_target_window(hwnd_opt, pid_opt, title_opt)?;
                let wx = x_opt.unwrap_or(win.width / 2);
                let wy = y_opt.unwrap_or(win.height / 2);
                let delta_y = args.get("delta_y").and_then(|v| v.as_i64()).unwrap_or(-120) as i32;
                let delta_x = args.get("delta_x").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                let sx = win.x + wx;
                let sy = win.y + wy;
                win_impl::send_overlay_move(sx, sy, session_id, false, false, win_impl::OverlayTarget::Hwnd(win.hwnd));
                win_impl::post_background_scroll(&win, wx, wy, delta_y, delta_x)?;
                Ok(VirtualMouseOutput {
                    text: json!({
                        "ok": true,
                        "action": "scroll",
                        "route": "post_message",
                        "hwnd": win.hwnd,
                        "deltaY": delta_y,
                        "deltaX": delta_x,
                        "screenX": sx,
                        "screenY": sy,
                        "physicalMouseMoved": false,
                        "focusStolen": false
                    })
                    .to_string(),
                    images: Vec::new(),
                    saved_captures: Vec::new(),
                })
            }
            "type_text" => {
                let win = win_impl::resolve_target_window(hwnd_opt, pid_opt, title_opt)?;
                let text = args
                    .get("text")
                    .and_then(|v| v.as_str())
                    .context("Missing text for virtual_mouse type_text")?;
                if element_name.is_some() || automation_id.is_some() {
                    if let Some((sx, sy, matched)) =
                        win_impl::try_uia_set_value(&win, element_name, automation_id, text, budget).await
                    {
                        win_impl::send_overlay_keys(sx, sy, session_id, &typed_banner_label(text), win_impl::OverlayTarget::Hwnd(win.hwnd));
                        return Ok(VirtualMouseOutput {
                            text: json!({
                                "ok": true,
                                "action": "type_text",
                                "route": "uia_value",
                                "matchedElement": matched,
                                "hwnd": win.hwnd,
                                "chars": text.chars().count(),
                                "physicalMouseMoved": false,
                                "focusStolen": false
                            })
                            .to_string(),
                            images: Vec::new(),
                    saved_captures: Vec::new(),
                        });
                    }
                }
                let (sent, target) = win_impl::post_background_text(&win, text, x_opt, y_opt)?;
                let (sx, sy) = win_impl::key_overlay_point(&win, target, x_opt, y_opt);
                win_impl::send_overlay_keys(sx, sy, session_id, &typed_banner_label(text), win_impl::OverlayTarget::Hwnd(win.hwnd));
                Ok(VirtualMouseOutput {
                    text: json!({
                        "ok": true,
                        "action": "type_text",
                        "route": "post_message_char",
                        "hwnd": win.hwnd,
                        "targetHwnd": target,
                        "utf16Units": sent,
                        "physicalMouseMoved": false,
                        "focusStolen": false
                    })
                    .to_string(),
                    images: Vec::new(),
                    saved_captures: Vec::new(),
                })
            }
            "press_key" | "hotkey" => {
                let win = win_impl::resolve_target_window(hwnd_opt, pid_opt, title_opt)?;
                let specs: Vec<String> = match args.get("keys").and_then(|v| v.as_array()) {
                    Some(arr) => arr
                        .iter()
                        .map(|v| v.as_str().map(str::to_string).context("Every entry of `keys` must be a string such as \"ctrl+a\""))
                        .collect::<Result<_>>()?,
                    None => vec![args
                        .get("key")
                        .and_then(|v| v.as_str())
                        .with_context(|| format!("Missing key (or keys) for virtual_mouse {action}"))?
                        .to_string()],
                };
                if specs.is_empty() || specs.len() > 64 {
                    bail!("`keys` must hold 1 to 64 entries (got {})", specs.len());
                }
                let chords = specs.iter().map(|s| parse_key_chord(s)).collect::<Result<Vec<_>>>()?;
                let (steps, target) = win_impl::plan_key_steps(&win, &chords, x_opt, y_opt)?;
                let label = steps.iter().map(|s| s.label.as_str()).collect::<Vec<_>>().join("   ");
                let (sx, sy) = win_impl::key_overlay_point(&win, target, x_opt, y_opt);
                win_impl::send_overlay_keys(sx, sy, session_id, &label, win_impl::OverlayTarget::Hwnd(win.hwnd));
                win_impl::run_key_steps(&steps)?;
                let routes: Vec<Value> = steps
                    .iter()
                    .map(|s| json!({ "keys": s.label, "route": s.route, "detail": s.detail }))
                    .collect();
                Ok(VirtualMouseOutput {
                    text: json!({
                        "ok": true,
                        "action": action,
                        "hwnd": win.hwnd,
                        "targetHwnd": target,
                        "steps": routes,
                        "physicalKeyboardTouched": false,
                        "modifierStateTouched": false,
                        "physicalMouseMoved": false,
                        "focusStolen": false
                    })
                    .to_string(),
                    images: Vec::new(),
                    saved_captures: Vec::new(),
                })
            }
            other => bail!(
                "Unknown virtual_mouse action '{other}'. Supported: status, list_windows, inspect, screenshot, move, click, double_click, right_click, scroll, type_text, press_key, hotkey, hide."
            ),
        }
    }
}

/// Moves the independent click-through overlay cursor to `(screen_x, screen_y)` with an optional
/// click ripple, without ever moving the user's physical mouse or stealing window focus.
/// No-op on platforms without a Win32 layered overlay.
pub fn animate_overlay_at(
    screen_x: i32,
    screen_y: i32,
    session_id: &str,
    click_ripple: bool,
    right_click: bool,
    browser_hint: Option<&str>,
) {
    #[cfg(target_os = "windows")]
    {
        let target = match browser_hint.map(str::trim).filter(|s| !s.is_empty()) {
            Some(hint) => win_impl::OverlayTarget::BrowserHint(hint.to_string()),
            None => win_impl::OverlayTarget::BrowserHint("auto".to_string()),
        };
        win_impl::send_overlay_move(screen_x, screen_y, session_id, click_ripple, right_click, target);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (screen_x, screen_y, session_id, click_ripple, right_click, browser_hint);
    }
}

/// Hides the independent virtual cursor overlay if currently visible.
#[allow(dead_code)]
pub fn hide_overlay() {
    #[cfg(target_os = "windows")]
    {
        win_impl::send_overlay_hide();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_mapping_and_session_colors_work() {
        assert_eq!(map_key_name_to_vk("Enter"), Some(0x0D));
        assert_eq!(map_key_name_to_vk("escape"), Some(0x1B));
        assert_eq!(map_key_name_to_vk("F5"), Some(0x74));
        assert_eq!(map_key_name_to_vk("a"), Some(0x41));
        assert_eq!(map_key_name_to_vk("unknown_key_xyz"), None);

        let c1 = session_cursor_rgb("sess-a");
        let c2 = session_cursor_rgb("sess-a");
        assert_eq!(c1, c2);
        // Never plain white
        assert_ne!(c1, (255, 255, 255));
        assert!(is_chromium_window_class("Chrome_WidgetWin_1"));
        assert!(!is_chromium_window_class("Notepad"));
        assert!(is_read_only_virtual_mouse_action("list_windows"));
        assert!(is_read_only_virtual_mouse_action("screenshot"));
        assert!(!is_read_only_virtual_mouse_action("click"));
    }

    #[test]
    fn key_chords_parse_combinations_menu_accelerators_and_edit_routes() {
        let c = parse_key_chord("ctrl+shift+t").unwrap();
        assert!(c.ctrl && c.shift && !c.alt && !c.win);
        assert_eq!(c.vk, 0x54);
        assert_eq!(c.label(), "Ctrl + Shift + T");
        assert_eq!(parse_key_chord(" Alt + F4 ").unwrap().label(), "Alt + F4");
        assert_eq!(parse_key_chord("enter").unwrap().label(), "Enter");
        assert!(!parse_key_chord("enter").unwrap().has_modifiers());
        // Localized menu spellings map to the same physical keys.
        assert!(parse_key_chord("Ctrl+Maj+N").unwrap().same_keys(&parse_key_chord("ctrl+shift+n").unwrap()));
        assert!(parse_key_chord("Strg+S").unwrap().same_keys(&parse_key_chord("ctrl+s").unwrap()));
        assert!(parse_key_chord("suppr").unwrap().same_keys(&parse_key_chord("delete").unwrap()));
        assert!(!parse_key_chord("ctrl+s").unwrap().same_keys(&parse_key_chord("ctrl+shift+s").unwrap()));
        // Malformed chords fail instead of guessing.
        assert!(parse_key_chord("").is_err());
        assert!(parse_key_chord("ctrl+shift").is_err());
        assert!(parse_key_chord("ctrl+a+b").is_err());
        assert!(parse_key_chord("ctrl+unknownkey").is_err());
        // Shortcut text after the tab of a menu item (Windows Notepad, French UI).
        assert_eq!(menu_accelerator_chord("S\u{e9}lectionner &tout\tCtrl+A").unwrap().vk, 0x41);
        assert!(menu_accelerator_chord("&Nouvelle fen\u{ea}tre\tCtrl+Maj+N").unwrap().shift);
        assert_eq!(menu_accelerator_chord("&Supprimer\tSuppr").unwrap().vk, 0x2E);
        assert!(menu_accelerator_chord("&Ouvrir...").is_none());
        // Edit/RichEdit fallbacks only for plain Ctrl+A/C/X/V/Z.
        let msg = |s: &str| edit_message_for_chord(&parse_key_chord(s).unwrap()).map(|m| m.3);
        assert_eq!(msg("ctrl+a"), Some("EM_SETSEL"));
        assert_eq!(msg("ctrl+z"), Some("WM_UNDO"));
        assert_eq!(msg("ctrl+shift+a"), None);
        assert_eq!(msg("ctrl+s"), None);
        assert_eq!(msg("a"), None);
        assert!(is_edit_window_class("Edit") && is_edit_window_class("RICHEDIT50W"));
        assert!(!is_edit_window_class("Chrome_WidgetWin_1"));
        // Keyboard actions are side effects (canonical fail-closed table).
        assert!(!is_read_only_virtual_mouse_action("hotkey"));
        assert!(!is_read_only_virtual_mouse_action("press_key"));
        assert_eq!(typed_banner_label("a\nb"), "\"a b\"");
        assert!(typed_banner_label(&"x".repeat(60)).ends_with("...\""));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn key_banner_renders_opaque_session_tinted_pill_with_text() {
        use win_impl::{BANNER_H, BANNER_X, BANNER_Y, OVERLAY_H, OVERLAY_W};
        let rgb = session_cursor_rgb("kb-test");
        let plain = win_impl::render_overlay_bgra(rgb, None);
        let with = win_impl::render_overlay_bgra(rgb, Some("Ctrl + A"));
        assert_eq!(with.len(), (OVERLAY_W * OVERLAY_H * 4) as usize);
        let px = |buf: &[u8], x: i32, y: i32| {
            let i = ((y * OVERLAY_W + x) * 4) as usize;
            (buf[i + 2], buf[i + 1], buf[i], buf[i + 3])
        };
        // Pill exists only with a banner, is opaque, and its border carries the session tint.
        let inner = (BANNER_X + 4, BANNER_Y + 4);
        assert_eq!(px(&plain, inner.0, inner.1).3, 0);
        assert_eq!(px(&with, inner.0, inner.1).3, 255);
        let border = px(&with, BANNER_X + 6, BANNER_Y);
        assert_eq!((border.0, border.1, border.2), rgb);
        // GDI drew light label pixels inside the pill.
        let light = (BANNER_X..BANNER_X + 120)
            .flat_map(|x| (BANNER_Y + 3..BANNER_Y + BANNER_H - 3).map(move |y| (x, y)))
            .filter(|&(x, y)| { let (r, g, b, a) = px(&with, x, y); a == 255 && r > 180 && g > 180 && b > 180 })
            .count();
        assert!(light > 20, "expected label pixels in the banner, got {light}");
        // Optional visual preview for the work notes.
        if let Ok(path) = std::env::var("REBOUND_KB_BANNER_PNG") {
            let rgba: Vec<u8> = with.chunks(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
            image::RgbaImage::from_raw(OVERLAY_W as u32, OVERLAY_H as u32, rgba).unwrap().save(path).unwrap();
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn virtual_mouse_overlay_and_list_never_move_physical_cursor() {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
        let mut before = POINT::default();
        let has_before = unsafe { GetCursorPos(&mut before).is_ok() };

        let wins = win_impl::list_windows(None, None);
        // Move overlay cursor without touching OS cursor
        win_impl::send_overlay_move(before.x + 123, before.y + 77, "test-session", false, false, win_impl::OverlayTarget::Any);
        std::thread::sleep(Duration::from_millis(60));
        win_impl::send_overlay_hide();

        if has_before {
            let mut after = POINT::default();
            if unsafe { GetCursorPos(&mut after).is_ok() } {
                // Physical mouse MUST NOT have been warped to before + (123, 77)
                assert_ne!((after.x, after.y), (before.x + 123, before.y + 77));
            }
        }
        let _ = wins;

        // Ambiguous window list without hwnd must fail closed rather than picking wins[0].
        let mk_w = |hwnd: u64, title: &str| win_impl::WinWindowInfo {
            hwnd,
            pid: 1000 + hwnd as u32,
            process: "chrome.exe".into(),
            title: title.into(),
            class_name: "Chrome_WidgetWin_1".into(),
            is_chromium: true,
            x: 0,
            y: 0,
            width: 1200,
            height: 800,
            minimized: false,
            visible: true,
        };
        let ambig = win_impl::select_unique_window(
            vec![
                mk_w(11, "Google AI Studio - Chrome"),
                mk_w(22, "Google AI Studio - Chrome"),
            ],
            Some("AI Studio"),
            None,
        );
        assert!(ambig.is_err());
        let ambig_msg = ambig.unwrap_err().to_string();
        assert!(ambig_msg.contains("Refused ambiguous window match"));
        assert!(ambig_msg.contains("hwnd=11") && ambig_msg.contains("hwnd=22"));
        let uniq = win_impl::select_unique_window(
            vec![mk_w(22, "Google AI Studio - Chrome")],
            Some("AI Studio"),
            None,
        )
        .unwrap();
        assert_eq!(uniq.hwnd, 22);
    }
}
