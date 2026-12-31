//! Gives the screen back to the user when a browser jumps in front on its own.
//!
//! Chromium raises its window by itself when it asks "Allow remote debugging?", opens a tab for an agent
//! or activates one, and nothing gave the place back. A guard watches the front window for a moment: a
//! browser that arrives there without a click or a key from the user goes back behind. Windows only;
//! elsewhere a guard does nothing.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The user is considered at rest after this long without touching the keyboard or the mouse.
#[cfg(target_os = "windows")]
const QUIET: Duration = Duration::from_secs(3);

/// A front window that changes this soon after a click or a key was chosen by the user.
#[cfg(target_os = "windows")]
const BY_THE_USER: Duration = Duration::from_millis(700);

/// Watches until dropped (plus `tail`: the browser may still raise its window a moment later).
pub struct FocusGuard {
    stop: Arc<AtomicBool>,
}

impl Drop for FocusGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// Which window counts as "the browser".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Whose {
    Pid(u32),
    AnyBrowser,
}

/// What to do about the window now in front.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Not a browser: this is where the user is now.
    Follow,
    /// The browser came by itself.
    GiveBack,
    /// The user went to the browser: nothing to protect until they leave it.
    UsersChoice,
    /// It insists: no endless fight for the screen.
    GiveUp,
}

/// The rule, apart from Windows so it can be tested.
#[cfg(any(target_os = "windows", test))]
pub fn judge(is_browser: bool, since_gesture: Option<Duration>, given_back: u32, max: u32, by_user: Duration) -> Verdict {
    if !is_browser {
        Verdict::Follow
    } else if since_gesture.is_some_and(|d| d < by_user) {
        Verdict::UsersChoice
    } else if given_back >= max {
        Verdict::GiveUp
    } else {
        Verdict::GiveBack
    }
}

/// Keeps the user's window in front for as long as the guard lives, then `tail`, `limit` at most.
/// `max`: how many times the place is given back before letting the browser have it.
pub fn guard(whose: Whose, tail: Duration, limit: Duration, max: u32) -> FocusGuard {
    let stop = Arc::new(AtomicBool::new(false));
    #[cfg(target_os = "windows")]
    {
        let stop = stop.clone();
        std::thread::spawn(move || win::watch(whose, &stop, tail, limit, max));
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (whose, tail, limit, max);
    FocusGuard { stop }
}

/// Same, without anything to hold: for a command whose effect comes within `lasting`. One watch per
/// browser at a time, prolonged by the commands that follow.
pub fn guard_for(whose: Whose, lasting: Duration) {
    static WATCHED: Mutex<Option<HashMap<Whose, Instant>>> = Mutex::new(None);
    let until = Instant::now() + lasting;
    {
        let mut slot = WATCHED.lock().unwrap_or_else(|e| e.into_inner());
        if slot.get_or_insert_default().insert(whose, until).is_some() {
            return;
        }
    }
    std::thread::spawn(move || {
        let running = guard(whose, Duration::ZERO, Duration::from_secs(120), 3);
        loop {
            let left = {
                let mut slot = WATCHED.lock().unwrap_or_else(|e| e.into_inner());
                let map = slot.get_or_insert_default();
                let left = map.get(&whose).map_or(Duration::ZERO, |t| t.saturating_duration_since(Instant::now()));
                if left.is_zero() {
                    map.remove(&whose);
                }
                left
            };
            if left.is_zero() {
                break;
            }
            std::thread::sleep(left);
        }
        drop(running);
    });
}

/// A command run for an agent may open a browser: the page loads behind the user's window.
pub fn keep_behind_command(command: &str) {
    if command_opens_browser(command) {
        guard_for(Whose::AnyBrowser, Duration::from_secs(8));
    }
}

/// True when a prompt would disturb nobody: hands off the keyboard and the mouse, nothing full screen.
pub fn user_is_at_rest() -> bool {
    #[cfg(target_os = "windows")]
    {
        win::idle() >= QUIET && !win::full_screen()
    }
    #[cfg(not(target_os = "windows"))]
    {
        true
    }
}

#[cfg(target_os = "windows")]
mod win {
    use super::*;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetLastInputInfo, LASTINPUTINFO};
    use windows::Win32::UI::Shell::{
        SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsWindow, SetForegroundWindow,
    };

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
        fn GetTickCount() -> u32;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn AttachThreadInput(from: u32, to: u32, attach: i32) -> i32;
    }

    /// Mouse buttons, Enter, Alt, Windows: what a user does to change window.
    const GESTURES: [i32; 7] = [0x01, 0x02, 0x04, 0x0D, 0x12, 0x5B, 0x5C];

    pub fn idle() -> Duration {
        let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
        // SAFETY: plain query into a correctly sized local.
        let elapsed = unsafe {
            if !GetLastInputInfo(&mut info).as_bool() {
                return Duration::MAX;
            }
            GetTickCount().wrapping_sub(info.dwTime)
        };
        Duration::from_millis(u64::from(elapsed))
    }

    pub fn full_screen() -> bool {
        // SAFETY: no argument, returns a value.
        unsafe { SHQueryUserNotificationState() }
            .map(|s| s == QUNS_BUSY || s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_PRESENTATION_MODE)
            .unwrap_or(false)
    }

    fn front() -> HWND {
        // SAFETY: no argument, returns a handle or null.
        unsafe { GetForegroundWindow() }
    }

    /// (thread, process) owning a window.
    fn owner(h: HWND) -> (u32, u32) {
        let mut pid = 0u32;
        // SAFETY: a dead handle gives 0.
        let thread = unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
        (thread, pid)
    }

    fn belongs(h: HWND, whose: &Whose) -> bool {
        let pid = owner(h).1;
        match whose {
            Whose::Pid(p) => pid == *p,
            Whose::AnyBrowser => crate::platform::process_name_for_pid(pid)
                .is_some_and(|n| crate::platform::chromium_browser_label_from_proc_name(&n).is_some()),
        }
    }

    fn gesture() -> bool {
        // Every key is read each time: the call also forgets what was pressed since the last one.
        // SAFETY: reads the state of a key.
        GESTURES.iter().fold(false, |seen, k| (unsafe { GetAsyncKeyState(*k) } != 0) || seen)
    }

    /// Windows only lets the front program choose the next one: borrow its input for the time of the call.
    fn give_back(to: HWND, from: HWND) {
        // SAFETY: the two threads are detached right after; dead handles make these calls fail, nothing more.
        unsafe {
            let me = GetCurrentThreadId();
            let other = owner(from).0;
            let joined = other != 0 && other != me && AttachThreadInput(me, other, 1) != 0;
            let _ = BringWindowToTop(to);
            let _ = SetForegroundWindow(to);
            if joined {
                AttachThreadInput(me, other, 0);
            }
        }
    }

    pub fn watch(whose: Whose, stop: &AtomicBool, tail: Duration, limit: Duration, max: u32) {
        let started = Instant::now();
        // The user's window; none while they are in the browser itself.
        let mut mine = Some(front()).filter(|h| !h.is_invalid() && !belongs(*h, &whose));
        gesture();
        let mut last_gesture: Option<Instant> = None;
        let mut ending: Option<Instant> = None;
        let mut given_back = 0;
        loop {
            if stop.load(Ordering::SeqCst) && ending.is_none() {
                ending = Some(Instant::now());
            }
            if ending.is_some_and(|t| t.elapsed() >= tail) || started.elapsed() >= limit + tail {
                return;
            }
            if gesture() {
                last_gesture = Some(Instant::now());
            }
            let now = front();
            // Null while Windows changes the front window.
            if !now.is_invalid() && Some(now) != mine {
                let is_browser = belongs(now, &whose);
                match (judge(is_browser, last_gesture.map(|t| t.elapsed()), given_back, max, BY_THE_USER), mine) {
                    (Verdict::Follow, _) => mine = Some(now),
                    (Verdict::GiveUp, Some(_)) => return,
                    // SAFETY: tests a handle, which may be dead by now.
                    (Verdict::GiveBack, Some(home)) if unsafe { IsWindow(Some(home)) }.as_bool() => {
                        give_back(home, now);
                        given_back += 1;
                        crate::debug_log::info("focus", "a browser came in front by itself: place given back");
                    }
                    _ => mine = None,
                }
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    }
}

/// True when a shell command starts a browser or hands it a page: its window is about to come in front.
pub fn command_opens_browser(command: &str) -> bool {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(
            r#"(?ix) \b(?:chrome|brave|msedge|vivaldi|chromium)(?:\.exe)?\b
               | \b(?:start|start-process|saps|explorer(?:\.exe)?|open|xdg-open)\b [^|;&\n]* https?://"#,
        )
        .unwrap()
    })
    .is_match(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_browser_that_comes_by_itself_goes_back_but_never_against_the_user() {
        let user = Duration::from_millis(700);
        let long_ago = Some(Duration::from_secs(5));
        assert_eq!(judge(true, None, 0, 3, user), Verdict::GiveBack);
        assert_eq!(judge(true, long_ago, 2, 3, user), Verdict::GiveBack);
        // A click, Alt+Tab or the taskbar just before: the user went there.
        assert_eq!(judge(true, Some(Duration::from_millis(120)), 0, 3, user), Verdict::UsersChoice);
        assert_eq!(judge(true, long_ago, 3, 3, user), Verdict::GiveUp);
        assert_eq!(judge(false, None, 0, 3, user), Verdict::Follow);
    }

    #[test]
    fn commands_that_open_a_browser_are_recognised() {
        for yes in [
            r#"& "C:\Program Files\Google\Chrome\Application\chrome.exe" --new-window https://example.com"#,
            "Start-Process chrome https://example.com",
            "start https://example.com/a?b=c",
            "xdg-open http://localhost:3000",
            "pwsh -File open-page.ps1 -Browser brave",
        ] {
            assert!(command_opens_browser(yes), "{yes}");
        }
        for no in ["npm start", "cargo test", "curl https://example.com", "git log --oneline", "node start.js"] {
            assert!(!command_opens_browser(no), "{no}");
        }
    }
}
