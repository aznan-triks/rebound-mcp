use std::collections::HashMap;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

struct SysCache {
    sys: System,
    mem_gb: f64,
    mem_at: Option<Instant>,
    #[cfg(not(target_os = "windows"))]
    pid_cache: HashMap<u32, (bool, Instant)>,
    chromium_dirs_cache: Option<(Instant, Vec<(String, std::path::PathBuf)>)>,
}

impl SysCache {
    fn new() -> Self {
        Self {
            sys: System::new(),
            mem_gb: 0.0,
            mem_at: None,
            #[cfg(not(target_os = "windows"))]
            pid_cache: HashMap::new(),
            chromium_dirs_cache: None,
        }
    }
}

fn sys_cache() -> &'static Mutex<SysCache> {
    static CACHE: OnceLock<Mutex<SysCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(SysCache::new()))
}

/// Asks Windows about one process only: `sysinfo` reads the whole process table for each question, which cost
/// more than the rest of the program put together once ten projects were asked about every second.
#[cfg(target_os = "windows")]
mod one_process {
    use super::win32;
    const QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const WAIT_TIMEOUT: u32 = 258;
    const ERROR_ACCESS_DENIED: u32 = 5;

    pub fn alive(pid: u32) -> bool {
        unsafe {
            let h = win32::OpenProcess(SYNCHRONIZE, 0, pid);
            if h == 0 {
                // Another user's process exists but may not be opened.
                return win32::GetLastError() == ERROR_ACCESS_DENIED;
            }
            let running = win32::WaitForSingleObject(h, 0) == WAIT_TIMEOUT;
            win32::CloseHandle(h);
            running
        }
    }

    pub fn exe(pid: u32) -> Option<std::path::PathBuf> {
        unsafe {
            let h = win32::OpenProcess(QUERY_LIMITED_INFORMATION | SYNCHRONIZE, 0, pid);
            if h == 0 {
                return None;
            }
            let mut buf = vec![0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = win32::WaitForSingleObject(h, 0) == WAIT_TIMEOUT
                && win32::QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0;
            win32::CloseHandle(h);
            ok.then(|| String::from_utf16_lossy(&buf[..len as usize]).into())
        }
    }
}

/// Returns true if a process with `pid` is currently running (elsewhere than Windows, reuses a single `sysinfo::System`
/// with a 1-second TTL cache to avoid repeated kernel process-table allocations on polls).
pub fn is_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(target_os = "windows")]
    return one_process::alive(pid);
    #[cfg(not(target_os = "windows"))]
    alive_in_table(pid)
}

#[cfg(not(target_os = "windows"))]
fn alive_in_table(pid: u32) -> bool {
    let mut cache = sys_cache().lock().unwrap();
    let now = Instant::now();
    if let Some(&(alive, ts)) = cache.pid_cache.get(&pid) {
        if now.duration_since(ts) < Duration::from_secs(1) {
            return alive;
        }
    }
    let p = Pid::from_u32(pid);
    cache.sys.refresh_processes(ProcessesToUpdate::Some(&[p]), true);
    // A crashed child nobody waited for stays listed as a zombie on Unix.
    let alive = cache.sys.process(p).is_some_and(|pr| pr.status() != sysinfo::ProcessStatus::Zombie);
    if cache.pid_cache.len() > 64 {
        cache.pid_cache.retain(|_, (_, ts)| now.duration_since(*ts) < Duration::from_secs(5));
    }
    cache.pid_cache.insert(pid, (alive, now));
    alive
}

fn process_name_is_rebound(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    stem == "easy-mcp"
        || stem == "rebound-mcp"
        || stem.starts_with("easy-mcp-")
        || stem.starts_with("rebound-mcp-")
}

/// Returns true if `pid` belongs to a running easy-mcp / rebound-mcp process (never an unrelated app).
pub fn is_rebound_mcp_process(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let self_stem = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()));
    #[cfg(target_os = "windows")]
    if let Some(exe) = one_process::exe(pid) {
        return exe
            .file_stem()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .is_some_and(|stem| process_name_is_rebound(&stem) || self_stem.as_deref() == Some(stem.as_str()));
    }
    let mut cache = sys_cache().lock().unwrap();
    let p = Pid::from_u32(pid);
    cache.sys.refresh_processes(ProcessesToUpdate::Some(&[p]), true);
    let Some(proc_info) = cache.sys.process(p) else {
        return false;
    };
    let pname = proc_info.name().to_string_lossy();
    if process_name_is_rebound(&pname) {
        return true;
    }
    if let Some(exe) = proc_info.exe() {
        if let Some(stem) = exe.file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()) {
            if process_name_is_rebound(&stem) || self_stem.as_deref() == Some(stem.as_str()) {
                return true;
            }
        }
    }
    false
}

/// Whether the process was started with `arg` among its arguments (paths compare case-insensitively on Windows).
pub fn process_has_arg(pid: u32, arg: &str) -> bool {
    let mut sys = System::new();
    let p = Pid::from_u32(pid);
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[p]),
        true,
        sysinfo::ProcessRefreshKind::nothing().with_cmd(sysinfo::UpdateKind::Always),
    );
    sys.process(p).is_some_and(|pr| {
        pr.cmd().iter().any(|a| {
            let a = a.to_string_lossy();
            if cfg!(windows) { a.eq_ignore_ascii_case(arg) } else { a == arg }
        })
    })
}

/// Returns available physical RAM in GB rounded to 1 decimal place (cached for 3 seconds).
pub fn free_memory_gb() -> f64 {
    let mut cache = sys_cache().lock().unwrap();
    let now = Instant::now();
    if let Some(ts) = cache.mem_at {
        if now.duration_since(ts) < Duration::from_secs(3) {
            return cache.mem_gb;
        }
    }
    cache.sys.refresh_memory();
    let avail_bytes = cache.sys.available_memory() as f64;
    let gb = (avail_bytes / (1024.0 * 1024.0 * 1024.0) * 10.0).round() / 10.0;
    cache.mem_gb = gb;
    cache.mem_at = Some(now);
    gb
}

/// Opens a URL in the user's browser (preferring app-mode Edge/Chrome/Chromium when available).
pub fn open_app_window(url: &str, size: Option<(i32, i32)>, pos: Option<(i32, i32)>) {
    let (w, h) = size.unwrap_or((980, 1000));
    let mut app_args = vec![format!("--app={url}"), format!("--window-size={w},{h}")];
    if let Some((x, y)) = pos {
        app_args.push(format!("--window-position={x},{y}"));
    }

    #[cfg(target_os = "windows")]
    {
        let candidates = [
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe",
        ];
        for bin in candidates {
            if Path::new(bin).is_file() {
                let _ = Command::new(bin).args(&app_args).spawn();
                return;
            }
        }
        let _ = Command::new("cmd").args(["/C", "start", "", url]).spawn();
    }

    #[cfg(target_os = "macos")]
    {
        let candidates = [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
        ];
        for bin in candidates {
            if Path::new(bin).is_file() {
                let _ = Command::new(bin).args(&app_args).spawn();
                return;
            }
        }
        let _ = Command::new("open").arg(url).spawn();
    }

    #[cfg(target_os = "linux")]
    {
        let candidates = [
            "chromium",
            "chromium-browser",
            "google-chrome",
            "brave-browser",
            "brave",
            "microsoft-edge",
        ];
        for bin in candidates {
            if command_exists(bin) {
                let _ = Command::new(bin).args(&app_args).spawn();
                return;
            }
        }
        let _ = Command::new("xdg-open").arg(url).spawn();
    }
}

/// Opens a file (e.g., log file) in the default OS editor/viewer.
pub fn open_file_in_editor(path: &Path) {
    #[cfg(target_os = "windows")]
    {
        let _ = Command::new("notepad.exe").arg(path).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(path).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = Command::new("xdg-open").arg(path).spawn();
    }
}

/// Opens a folder in the OS file manager (Explorer / Finder / xdg-open).
pub fn open_folder_in_explorer(dir: &Path) {
    #[cfg(target_os = "windows")]
    {
        let _ = Command::new("explorer.exe").arg(dir).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(dir).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = Command::new("xdg-open").arg(dir).spawn();
    }
}

/// Returns the platform-appropriate Desktop/Application launcher path for rebound-mcp.
/// Respects `USERPROFILE`/`HOME` overrides (via `crate::config::user_home()`) so tests stay isolated.
pub fn desktop_shortcut_path() -> std::path::PathBuf {
    let home = crate::config::user_home();
    #[cfg(target_os = "windows")]
    {
        let desk = home.join("Desktop");
        if desk.is_dir() {
            desk.join("rebound-mcp.lnk")
        } else {
            dirs::desktop_dir()
                .unwrap_or(desk)
                .join("rebound-mcp.lnk")
        }
    }
    #[cfg(target_os = "macos")]
    {
        home.join("Desktop").join("rebound-mcp.command")
    }
    #[cfg(target_os = "linux")]
    {
        let app_dir = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| home.join(".local").join("share"))
            .join("applications");
        app_dir.join("rebound-mcp.desktop")
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        home.join("rebound-mcp")
    }
}

pub fn desktop_shortcut_exists() -> bool {
    desktop_shortcut_path().is_file()
}

/// Encodes a PowerShell script as UTF-16LE Base64 for `-EncodedCommand` (Unicode/accent-safe on PS 5.1).
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub fn encode_ps_utf16le_base64(script: &str) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bytes = Vec::with_capacity(script.len() * 2);
    for unit in script.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
    }
    out
}

/// Creates a desktop shortcut / application launcher pointing to the current native binary.
pub fn create_desktop_shortcut() -> anyhow::Result<std::path::PathBuf> {
    let exe = std::env::current_exe()?;
    let target = desktop_shortcut_path();
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let clean_exe = crate::config::display_path(&exe);
        let work_dir = exe
            .parent()
            .map(crate::config::display_path)
            .unwrap_or_else(|| ".".to_string());
        let target_str = crate::config::display_path(&target);
        let esc = |s: &str| s.replace('\'', "''");
        let ps = format!(
            "$ws = New-Object -ComObject WScript.Shell; \
             $s = $ws.CreateShortcut('{t}'); \
             $s.TargetPath = '{e}'; \
             $s.WorkingDirectory = '{w}'; \
             $s.IconLocation = '{e},0'; \
             $s.Description = 'rebound-mcp Studio'; \
             $s.Save()",
            t = esc(&target_str),
            e = esc(&clean_exe),
            w = esc(&work_dir),
        );
        let encoded = encode_ps_utf16le_base64(&ps);
        let status = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded])
            .creation_flags(0x0800_0000)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        if !status.success() || !target.is_file() {
            anyhow::bail!("Failed to create Windows desktop shortcut at {}", target.display());
        }
        Ok(target)
    }

    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        let exe_esc = exe.display().to_string().replace('\'', "'\\''");
        let script = format!("#!/bin/sh\nnohup '{}' >/dev/null 2>&1 &\n", exe_esc);
        std::fs::write(&target, script)?;
        let _ = std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755));
        Ok(target)
    }

    #[cfg(target_os = "linux")]
    {
        let exe_esc = exe.display().to_string().replace('"', "\\\"");
        let data_home = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| crate::config::user_home().join(".local").join("share"));
        let icon_dir = data_home.join("icons").join("hicolor").join("256x256").join("apps");
        if let Some(png) = crate::icon::default_png_256() {
            if std::fs::create_dir_all(&icon_dir).is_ok() {
                let _ = std::fs::write(icon_dir.join("rebound-mcp.png"), png);
            }
        }
        let content = format!(
            "[Desktop Entry]\nType=Application\nName=rebound-mcp\nComment=Connect local project folders to web AI clients via MCP\nExec=\"{exe_esc}\"\nIcon=rebound-mcp\nStartupWMClass=rebound-mcp\nTerminal=false\nCategories=Development;Utility;\n"
        );
        std::fs::write(&target, content)?;
        Ok(target)
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = exe;
        anyhow::bail!("Desktop shortcuts are not supported on this OS")
    }
}

/// Copies UTF-8 text to the OS clipboard natively (Win32 Unicode clipboard on Windows, no subprocess).
pub fn copy_to_clipboard(text: &str) -> bool {
    #[cfg(target_os = "windows")]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Foundation::{GlobalFree, HANDLE};
        use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
        use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
        use windows::Win32::System::Ole::CF_UNICODETEXT;

        let wide: Vec<u16> = OsStr::new(text).encode_wide().chain(std::iter::once(0)).collect();
        let byte_len = wide.len() * std::mem::size_of::<u16>();
        unsafe {
            let mut opened = false;
            for _ in 0..5 {
                if OpenClipboard(None).is_ok() {
                    opened = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            if !opened {
                return false;
            }
            let _ = EmptyClipboard();
            let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) else {
                let _ = CloseClipboard();
                return false;
            };
            let ptr = GlobalLock(hmem) as *mut u16;
            if ptr.is_null() {
                let _ = GlobalFree(Some(hmem));
                let _ = CloseClipboard();
                return false;
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
            let _ = GlobalUnlock(hmem);
            let ok = SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(hmem.0))).is_ok();
            if !ok {
                let _ = GlobalFree(Some(hmem));
            }
            let _ = CloseClipboard();
            return ok;
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        #[cfg(target_os = "macos")]
        let attempts: &[(&str, &[&str])] = &[("pbcopy", &[])];
        #[cfg(target_os = "linux")]
        let is_wayland = std::env::var("WAYLAND_DISPLAY")
            .ok()
            .is_some_and(|v| !v.trim().is_empty());
        #[cfg(target_os = "linux")]
        let attempts: &[(&str, &[&str])] = if is_wayland {
            &[
                ("wl-copy", &[]),
                ("xclip", &["-selection", "clipboard"]),
                ("xsel", &["--clipboard", "--input"]),
            ]
        } else {
            &[
                ("xclip", &["-selection", "clipboard"]),
                ("xsel", &["--clipboard", "--input"]),
                ("wl-copy", &[]),
            ]
        };

        for (cmd, args) in attempts {
            if let Ok(mut child) = Command::new(cmd)
                .args(*args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                if let Some(mut stdin) = child.stdin.take() {
                    use std::io::Write;
                    let _ = stdin.write_all(text.as_bytes());
                }
                if let Ok(status) = child.wait() {
                    if status.success() {
                        return true;
                    }
                }
            }
        }
        false
    }
}

/// Returns true if a graphical display server is available for a native desktop window.
/// On Linux, headless/SSH environments without `DISPLAY` or `WAYLAND_DISPLAY` return false
/// so `rebound-mcp` falls back cleanly to headless HTTP UI mode instead of crashing in GTK.
pub fn has_gui_display() -> bool {
    #[cfg(target_os = "linux")]
    {
        let has_x11 = std::env::var("DISPLAY")
            .ok()
            .is_some_and(|v| !v.trim().is_empty());
        let has_wayland = std::env::var("WAYLAND_DISPLAY")
            .ok()
            .is_some_and(|v| !v.trim().is_empty());
        has_x11 || has_wayland
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

/// Returns the current Windows session ID (0 = non-interactive service session, >=1 = desktop).
#[cfg(target_os = "windows")]
pub fn windows_session_id() -> Option<u32> {
    unsafe extern "system" {
        fn GetCurrentProcessId() -> u32;
        fn ProcessIdToSessionId(dwProcessId: u32, pSessionId: *mut u32) -> i32;
    }
    let mut sid: u32 = 0;
    let ok = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut sid) };
    if ok != 0 { Some(sid) } else { None }
}

/// Returns true when the server runs in an interactive desktop session capable of driving GUI
/// applications or visible browsers (non-Session-0 on Windows, X11/Wayland display on Linux).
pub fn has_interactive_desktop() -> bool {
    #[cfg(target_os = "windows")]
    {
        windows_session_id().map(|sid| sid > 0).unwrap_or(true)
    }
    #[cfg(target_os = "linux")]
    {
        has_gui_display()
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        true
    }
}

#[cfg(unix)]
fn is_executable_file(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    p.metadata()
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

/// Resolves an executable path across PATH and common OS install locations
/// (important when launched from a GUI app/shortcut on macOS or Linux with a minimal PATH).
pub fn resolve_command(name: &str, extra_paths: &[&str]) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let p = Path::new(trimmed);
    if p.components().count() > 1 {
        #[cfg(unix)]
        return is_executable_file(p).then(|| trimmed.to_string());
        #[cfg(not(unix))]
        return p.is_file().then(|| trimmed.to_string());
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        #[cfg(target_os = "windows")]
        let exts: Vec<String> = {
            let has_ext = p.extension().is_some();
            if has_ext {
                vec![String::new()]
            } else {
                std::env::var("PATHEXT")
                    .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string())
                    .split(';')
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
                    .collect()
            }
        };
        for dir in std::env::split_paths(&path_var) {
            #[cfg(target_os = "windows")]
            {
                for ext in &exts {
                    let candidate = if ext.is_empty() {
                        dir.join(trimmed)
                    } else {
                        dir.join(format!("{trimmed}{ext}"))
                    };
                    if candidate.is_file() {
                        return Some(candidate.to_string_lossy().into_owned());
                    }
                }
            }
            #[cfg(not(target_os = "windows"))]
            {
                let candidate = dir.join(trimmed);
                if is_executable_file(&candidate) {
                    return Some(candidate.to_string_lossy().into_owned());
                }
            }
        }
    }
    for cand in extra_paths {
        let cp = Path::new(cand);
        #[cfg(unix)]
        if is_executable_file(cp) {
            return Some((*cand).to_string());
        }
        #[cfg(not(unix))]
        if cp.is_file() {
            return Some((*cand).to_string());
        }
    }
    #[cfg(unix)]
    {
        for dir in [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/usr/bin",
            "/bin",
            "/snap/bin",
        ] {
            let candidate = Path::new(dir).join(trimmed);
            if is_executable_file(&candidate) {
                return Some(candidate.to_string_lossy().into_owned());
            }
        }
    }
    None
}

/// Returns true if an executable is available on PATH (or standard OS install paths, no subprocess).
pub fn command_exists(name: &str) -> bool {
    resolve_command(name, &[]).is_some()
}

/// Opens a native OS folder or file picker dialog (Win32 COM IFileOpenDialog on Windows, zero PowerShell).
pub fn pick_path_native(kind: &str, start_dir: &str, title: &str) -> String {
    let is_folder = kind == "dossier" || kind == "folder";

    #[cfg(target_os = "windows")]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows::core::{PCWSTR, PWSTR};
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
        };
        use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
        use windows::Win32::UI::Shell::{
            FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName,
            FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST,
            FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
        };
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

        fn to_wide(s: &str) -> Vec<u16> {
            OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
        }

        unsafe {
            let co_hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let should_uninit = co_hr.is_ok();
            let result = (|| -> windows::core::Result<String> {
                let dialog: IFileOpenDialog =
                    CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
                let mut opts = dialog.GetOptions()?;
                opts |= FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR;
                if is_folder {
                    opts |= FOS_PICKFOLDERS;
                } else {
                    opts |= FOS_FILEMUSTEXIST;
                }
                dialog.SetOptions(opts)?;

                if !title.is_empty() {
                    let title_w = to_wide(title);
                    let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));
                }

                if !is_folder {
                    let n1 = to_wide("JSON (*.json)");
                    let s1 = to_wide("*.json");
                    let n2 = to_wide("All files (*.*)");
                    let s2 = to_wide("*.*");
                    let filters = [
                        COMDLG_FILTERSPEC {
                            pszName: PCWSTR(n1.as_ptr()),
                            pszSpec: PCWSTR(s1.as_ptr()),
                        },
                        COMDLG_FILTERSPEC {
                            pszName: PCWSTR(n2.as_ptr()),
                            pszSpec: PCWSTR(s2.as_ptr()),
                        },
                    ];
                    let _ = dialog.SetFileTypes(&filters);
                }

                if !start_dir.trim().is_empty() {
                    let p = Path::new(start_dir.trim());
                    let init_path = if p.is_dir() {
                        Some(p)
                    } else {
                        p.parent().filter(|par| par.is_dir())
                    };
                    if let Some(dir) = init_path {
                        let dir_w = to_wide(&dir.to_string_lossy());
                        if let Ok(item) =
                            SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(dir_w.as_ptr()), None)
                        {
                            let _ = dialog.SetFolder(&item);
                        }
                    }
                }

                let owner = GetForegroundWindow();
                if dialog.Show(Some(owner)).is_err() {
                    return Ok(String::new());
                }
                let item = dialog.GetResult()?;
                let raw: PWSTR = item.GetDisplayName(SIGDN_FILESYSPATH)?;
                let path = raw.to_string().unwrap_or_default();
                CoTaskMemFree(Some(raw.0 as *const _));
                Ok(path)
            })();
            if should_uninit {
                CoUninitialize();
            }
            return result.unwrap_or_default();
        }
    }

    #[cfg(target_os = "macos")]
    {
        let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let start_clause = if !start_dir.trim().is_empty() {
            let p = Path::new(start_dir.trim());
            let dir = if p.is_dir() {
                Some(p)
            } else {
                p.parent().filter(|par| par.is_dir())
            };
            dir.map(|d| format!(" default location POSIX file \"{}\"", esc(&d.to_string_lossy())))
                .unwrap_or_default()
        } else {
            String::new()
        };
        let script = if is_folder {
            format!(
                "POSIX path of (choose folder with prompt \"{}\"{start_clause})",
                esc(title)
            )
        } else {
            format!(
                "POSIX path of (choose file with prompt \"{}\"{start_clause})",
                esc(title)
            )
        };
        if let Ok(out) = Command::new("osascript").args(["-e", &script]).output() {
            if out.status.success() {
                let picked = String::from_utf8_lossy(&out.stdout).trim().to_string();
                return if is_folder && picked.len() > 1 {
                    picked.trim_end_matches('/').to_string()
                } else {
                    picked
                };
            }
        }
        return String::new();
    }

    #[cfg(target_os = "linux")]
    {
        let init_dir = if !start_dir.trim().is_empty() {
            let p = Path::new(start_dir.trim());
            if p.is_dir() {
                Some(p.to_string_lossy().into_owned())
            } else {
                p.parent()
                    .filter(|par| par.is_dir())
                    .map(|par| par.to_string_lossy().into_owned())
            }
        } else {
            None
        };
        let prefer_kde = std::env::var("XDG_CURRENT_DESKTOP")
            .ok()
            .is_some_and(|d| d.to_ascii_lowercase().contains("kde"));
        if prefer_kde && command_exists("kdialog") {
            let mode = if is_folder { "--getexistingdirectory" } else { "--getopenfilename" };
            let start_arg = init_dir.as_deref().unwrap_or(".");
            if let Ok(out) = Command::new("kdialog").args([mode, start_arg, "--title", title]).output() {
                if out.status.success() {
                    return String::from_utf8_lossy(&out.stdout).trim().to_string();
                }
            }
        }
        if command_exists("zenity") {
            let mut args: Vec<String> = vec![
                "--file-selection".into(),
                "--title".into(),
                title.to_string(),
            ];
            if is_folder {
                args.push("--directory".into());
            }
            if let Some(ref d) = init_dir {
                let with_sep = if d.ends_with('/') { d.clone() } else { format!("{d}/") };
                args.push(format!("--filename={with_sep}"));
            }
            if let Ok(out) = Command::new("zenity").args(&args).output() {
                if out.status.success() {
                    return String::from_utf8_lossy(&out.stdout).trim().to_string();
                }
            }
        } else if command_exists("kdialog") {
            let mode = if is_folder { "--getexistingdirectory" } else { "--getopenfilename" };
            let start_arg = init_dir.as_deref().unwrap_or(".");
            if let Ok(out) = Command::new("kdialog").args([mode, start_arg, "--title", title]).output() {
                if out.status.success() {
                    return String::from_utf8_lossy(&out.stdout).trim().to_string();
                }
            }
        } else if command_exists("yad") {
            let mut args: Vec<String> = vec![
                "--file".into(),
                "--title".into(),
                title.to_string(),
            ];
            if is_folder {
                args.push("--directory".into());
            }
            if let Some(ref d) = init_dir {
                let with_sep = if d.ends_with('/') { d.clone() } else { format!("{d}/") };
                args.push(format!("--filename={with_sep}"));
            }
            if let Ok(out) = Command::new("yad").args(&args).output() {
                if out.status.success() {
                    return String::from_utf8_lossy(&out.stdout).trim().to_string();
                }
            }
        }
        String::new()
    }
}

/// Detects system UI language ("fr" or "en").
#[allow(dead_code)]
pub fn detect_system_language() -> &'static str {
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = std::env::var(var) {
            let low = val.to_ascii_lowercase();
            if low.starts_with("fr") {
                return "fr";
            }
            if low.starts_with("en") {
                return "en";
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        let lang_id = unsafe { win32::GetUserDefaultUILanguage() };
        if (lang_id & 0x03ff) == 0x0c {
            return "fr";
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(out) = Command::new("defaults")
            .args(["read", "-g", "AppleLanguages"])
            .output()
        {
            if out.status.success() {
                let txt = String::from_utf8_lossy(&out.stdout);
                for line in txt.lines() {
                    let clean = line.trim().trim_matches(|c| matches!(c, '"' | ',' | '(' | ')'));
                    let low = clean.to_ascii_lowercase();
                    if low.starts_with("fr") {
                        return "fr";
                    }
                    if low.starts_with("en") {
                        return "en";
                    }
                }
            }
        }
    }
    "en"
}

#[cfg(target_os = "windows")]
mod win32 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn GetConsoleWindow() -> isize;
        pub fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
        pub fn GetStdHandle(which: u32) -> isize;
        pub fn SetHandleInformation(handle: isize, mask: u32, flags: u32) -> i32;
        pub fn GetUserDefaultUILanguage() -> u16;
        pub fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
        pub fn WaitForSingleObject(handle: isize, ms: u32) -> u32;
        pub fn QueryFullProcessImageNameW(process: isize, flags: u32, buf: *mut u16, len: *mut u32) -> i32;
        pub fn CloseHandle(handle: isize) -> i32;
        pub fn GetLastError() -> u32;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        pub fn ShowWindow(hwnd: isize, cmd: i32) -> i32;
        pub fn EnumWindows(cb: unsafe extern "system" fn(isize, isize) -> i32, param: isize) -> i32;
        pub fn IsWindowVisible(hwnd: isize) -> i32;
        pub fn GetWindowTextW(hwnd: isize, buf: *mut u16, len: i32) -> i32;
        pub fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, flags: u32) -> i32;
    }
}

/// Hides the console window when this process is its only user (launched from a shortcut or a
/// startup .cmd), never a terminal the user typed in. Children keep sharing the hidden console,
/// so console tools they start (docker, tailscale...) open no window either.
pub fn hide_own_console() {
    #[cfg(target_os = "windows")]
    unsafe {
        let mut pids = [0u32; 4];
        let hwnd = win32::GetConsoleWindow();
        if hwnd != 0 && win32::GetConsoleProcessList(pids.as_mut_ptr(), 4) == 1 {
            win32::ShowWindow(hwnd, 0); // SW_HIDE
        }
    }
}

/// Whether this process has a console that no terminal uses. Programs started without `CREATE_NO_WINDOW` then
/// share it, instead of each bringing its own `conhost.exe`.
#[cfg(target_os = "windows")]
pub fn has_private_console() -> bool {
    // Asked once, before anything was started: later our own children are counted too.
    static ALONE: OnceLock<bool> = OnceLock::new();
    *ALONE.get_or_init(|| unsafe {
        let mut pids = [0u32; 4];
        let hwnd = win32::GetConsoleWindow();
        win32::GetConsoleProcessList(pids.as_mut_ptr(), 4) == 1 && (hwnd == 0 || win32::IsWindowVisible(hwnd) == 0)
    })
}

/// Stops children from inheriting this process's stdout/stderr (a caller piping our output would
/// otherwise wait for the long-running server child to exit). Only for short CLI commands.
pub fn stop_std_handle_inheritance() {
    #[cfg(target_os = "windows")]
    unsafe {
        // STD_OUTPUT_HANDLE = -11, STD_ERROR_HANDLE = -12; HANDLE_FLAG_INHERIT = 1.
        for which in [-11i32 as u32, -12i32 as u32] {
            let h = win32::GetStdHandle(which);
            if h != 0 && h != -1 {
                win32::SetHandleInformation(h, 1, 0);
            }
        }
    }
}

/// True if a visible top-level window title starts with `prefix`. Non-Windows: always true
/// (shortcut: no window watchdog there; the UI stops with Ctrl+C or its terminal).
pub fn visible_window_starts_with(prefix: &str) -> bool {
    #[cfg(target_os = "windows")]
    {
        struct Search {
            prefix: Vec<u16>,
            found: bool,
        }
        unsafe extern "system" fn each(hwnd: isize, param: isize) -> i32 {
            let s = unsafe { &mut *(param as *mut Search) };
            if unsafe { win32::IsWindowVisible(hwnd) } != 0 {
                let mut buf = [0u16; 256];
                let n = unsafe { win32::GetWindowTextW(hwnd, buf.as_mut_ptr(), 256) }.max(0) as usize;
                if buf[..n].starts_with(&s.prefix) {
                    s.found = true;
                    return 0;
                }
            }
            1
        }
        let mut s = Search { prefix: prefix.encode_utf16().collect(), found: false };
        unsafe { win32::EnumWindows(each, &mut s as *mut Search as isize) };
        s.found
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = prefix;
        true
    }
}

/// A window as the taskbar knows it. Chromium browsers name their profile in `taskbar_id`
/// ("Chrome.UserData.Profile29"; "Chrome" alone for the first profile).
#[derive(Debug, Clone)]
pub struct TaskbarWindow {
    pub taskbar_id: String,
    pub title: String,
}

/// Windows of the process `pid` that have a taskbar identity. Reads only; empty outside Windows.
pub fn taskbar_windows(pid: u32) -> Vec<TaskbarWindow> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::{HWND, LPARAM};
        use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
        use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
        use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible};
        use windows_core::BOOL;

        struct Search {
            pid: u32,
            found: Vec<(HWND, String)>,
        }
        unsafe extern "system" fn each(hwnd: HWND, param: LPARAM) -> BOOL {
            let s = unsafe { &mut *(param.0 as *mut Search) };
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
            if pid == s.pid && unsafe { IsWindowVisible(hwnd) }.as_bool() {
                let mut buf = [0u16; 1024];
                let n = unsafe { GetWindowTextW(hwnd, &mut buf) }.max(0) as usize;
                if n > 0 {
                    s.found.push((hwnd, String::from_utf16_lossy(&buf[..n])));
                }
            }
            BOOL(1)
        }
        // On a thread of its own: this one may already use COM another way.
        let read = std::thread::spawn(move || {
            let mut s = Search { pid, found: Vec::new() };
            let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut s as *mut Search as isize)) };
            let started = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
            let id_of = |hwnd: HWND| unsafe {
                let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).ok()?;
                Some(store.GetValue(&PKEY_AppUserModel_ID).ok()?.to_string()).filter(|id| !id.is_empty())
            };
            let out = s.found.into_iter().filter_map(|(h, title)| Some(TaskbarWindow { taskbar_id: id_of(h)?, title })).collect();
            if started {
                unsafe { CoUninitialize() };
            }
            out
        });
        read.join().unwrap_or_default()
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = pid;
        Vec::new()
    }
}

/// Returns the PID of the process listening on TCP `port` (native Win32 GetExtendedTcpTable on Windows).
pub fn listening_pid(port: u16) -> Option<u32> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::NO_ERROR;
        use windows::Win32::NetworkManagement::IpHelper::{
            GetExtendedTcpTable, MIB_TCP6TABLE_OWNER_PID, MIB_TCPTABLE_OWNER_PID,
            TCP_TABLE_OWNER_PID_LISTENER,
        };
        use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};

        unsafe {
            // IPv4 listeners
            let mut size = 0u32;
            let _ = GetExtendedTcpTable(
                None,
                &mut size,
                false,
                AF_INET.0 as u32,
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            );
            if size > 0 {
                let mut buf = vec![0u8; size as usize];
                if GetExtendedTcpTable(
                    Some(buf.as_mut_ptr() as *mut _),
                    &mut size,
                    false,
                    AF_INET.0 as u32,
                    TCP_TABLE_OWNER_PID_LISTENER,
                    0,
                ) == NO_ERROR.0
                {
                    let tbl = &*(buf.as_ptr() as *const MIB_TCPTABLE_OWNER_PID);
                    let rows = std::slice::from_raw_parts(
                        tbl.table.as_ptr(),
                        tbl.dwNumEntries as usize,
                    );
                    for row in rows {
                        let p = u16::from_be((row.dwLocalPort & 0xFFFF) as u16);
                        if p == port {
                            return Some(row.dwOwningPid);
                        }
                    }
                }
            }
            // IPv6 listeners
            let mut size6 = 0u32;
            let _ = GetExtendedTcpTable(
                None,
                &mut size6,
                false,
                AF_INET6.0 as u32,
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            );
            if size6 > 0 {
                let mut buf = vec![0u8; size6 as usize];
                if GetExtendedTcpTable(
                    Some(buf.as_mut_ptr() as *mut _),
                    &mut size6,
                    false,
                    AF_INET6.0 as u32,
                    TCP_TABLE_OWNER_PID_LISTENER,
                    0,
                ) == NO_ERROR.0
                {
                    let tbl = &*(buf.as_ptr() as *const MIB_TCP6TABLE_OWNER_PID);
                    let rows = std::slice::from_raw_parts(
                        tbl.table.as_ptr(),
                        tbl.dwNumEntries as usize,
                    );
                    for row in rows {
                        let p = u16::from_be((row.dwLocalPort & 0xFFFF) as u16);
                        if p == port {
                            return Some(row.dwOwningPid);
                        }
                    }
                }
            }
        }
        None
    }
    #[cfg(not(target_os = "windows"))]
    {
        #[cfg(target_os = "linux")]
        {
            if let Ok(out) = Command::new("ss")
                .args(["-H", "-tlnp", &format!("sport = :{port}")])
                .output()
            {
                if out.status.success() {
                    if let Some(pid) = parse_ss_listener_pid(&String::from_utf8_lossy(&out.stdout)) {
                        return Some(pid);
                    }
                }
            }
        }
        if let Ok(out) = Command::new("lsof")
            .args(["-t", &format!("-iTCP:{port}"), "-sTCP:LISTEN"])
            .output()
        {
            if let Some(pid) = String::from_utf8_lossy(&out.stdout)
                .lines()
                .find_map(|l| l.trim().parse().ok())
            {
                return Some(pid);
            }
        }
        #[cfg(target_os = "linux")]
        {
            if let Ok(out) = Command::new("fuser").arg(format!("{port}/tcp")).output() {
                if let Some(pid) = String::from_utf8_lossy(&out.stdout)
                    .split_whitespace()
                    .find_map(|tok| tok.trim_end_matches(|c: char| !c.is_ascii_digit()).parse().ok())
                {
                    return Some(pid);
                }
            }
        }
        None
    }
}

/// Extracts the first `pid=<N>` token from Linux `ss -H -tlnp` output.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_ss_listener_pid(stdout: &str) -> Option<u32> {
    for line in stdout.lines() {
        let mut rest = line;
        while let Some(idx) = rest.find("pid=") {
            let after = &rest[idx + 4..];
            let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(pid) = digits.parse::<u32>() {
                if pid > 0 {
                    return Some(pid);
                }
            }
            rest = after;
        }
    }
    None
}

/// Returns the lowercase process stem (without `.exe`) for a running PID, if available.
pub fn process_name_for_pid(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    #[cfg(target_os = "windows")]
    if let Some(exe) = one_process::exe(pid) {
        return exe.file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase());
    }
    let mut cache = sys_cache().lock().unwrap();
    let p = Pid::from_u32(pid);
    cache
        .sys
        .refresh_processes_specifics(ProcessesToUpdate::Some(&[p]), true, ProcessRefreshKind::nothing());
    let proc_info = cache.sys.process(p)?;
    let raw = proc_info.name().to_string_lossy().trim().to_ascii_lowercase();
    let stem = raw.strip_suffix(".exe").unwrap_or(&raw).to_string();
    if stem.is_empty() { None } else { Some(stem) }
}

/// Program file of a running process.
pub fn process_exe_for_pid(pid: u32) -> Option<std::path::PathBuf> {
    #[cfg(target_os = "windows")]
    if let Some(exe) = one_process::exe(pid) {
        return Some(exe).filter(|e| e.is_file());
    }
    let p = Pid::from_u32(pid);
    let mut cache = sys_cache().lock().unwrap();
    let what = ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet);
    cache.sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[p]), true, what);
    cache.sys.process(p)?.exe().filter(|e| e.is_file()).map(Into::into)
}

/// Maps a Chromium-family process stem to a human-readable browser label.
pub fn chromium_browser_label_from_proc_name(name: &str) -> Option<&'static str> {
    let low = name.trim().to_ascii_lowercase();
    let stem = low.strip_suffix(".exe").unwrap_or(&low);
    match stem {
        "chrome" | "google-chrome" | "google-chrome-stable" | "google chrome" => Some("Chrome"),
        "brave" | "brave-browser" | "brave browser" => Some("Brave"),
        "msedge" | "microsoft-edge" | "microsoft edge" => Some("Edge"),
        "vivaldi" | "vivaldi-bin" => Some("Vivaldi"),
        "chromium" | "chromium-browser" => Some("Chromium"),
        _ => None,
    }
}

/// Returns `(pid, browser_label)` if the current OS foreground window belongs to a known browser.
pub fn foreground_browser_info() -> Option<(u32, &'static str)> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId,
        };
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.0.is_null() {
            return None;
        }
        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid == 0 {
            return None;
        }
        let pname = process_name_for_pid(pid)?;
        let label = chromium_browser_label_from_proc_name(&pname).or_else(|| match pname.as_str() {
            "firefox" => Some("Firefox"),
            "librewolf" => Some("LibreWolf"),
            "waterfox" => Some("Waterfox"),
            "zen" => Some("Zen"),
            "opera" => Some("Opera"),
            _ => None,
        })?;
        Some((pid, label))
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// Parses `--user-data-dir=<path>` or `--user-data-dir <path>` from a process command line.
pub fn parse_user_data_dir_from_args(args: &[String]) -> Option<std::path::PathBuf> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let trimmed = arg.trim();
        if let Some(rest) = trimmed
            .strip_prefix("--user-data-dir=")
            .or_else(|| trimmed.strip_prefix("--User-Data-Dir="))
        {
            let clean = rest.trim().trim_matches('"').trim_matches('\'');
            if !clean.is_empty() {
                return Some(std::path::PathBuf::from(clean));
            }
        } else if trimmed.eq_ignore_ascii_case("--user-data-dir") {
            if let Some(next) = iter.next() {
                let clean = next.trim().trim_matches('"').trim_matches('\'');
                if !clean.is_empty() {
                    return Some(std::path::PathBuf::from(clean));
                }
            }
        }
    }
    None
}

/// `norm`: lowercase path with forward slashes.
fn is_standard_user_data_dir(norm: &str) -> bool {
    [
        "/google/chrome/user data",
        "/google/chrome beta/user data",
        "/google/chrome sxs/user data",
        "/bravesoftware/brave-browser/user data",
        "/microsoft/edge/user data",
        "/vivaldi/user data",
        "/application support/google/chrome",
        "/.config/google-chrome",
        "/.config/bravesoftware/brave-browser",
    ]
    .iter()
    .any(|d| norm.contains(d))
}

/// True for the browser the user opens every day: started without a data folder of its own, or on the
/// standard one. Any other instance (test, second agent, isolated tool) belongs to whoever started it.
pub fn is_everyday_chromium_args(args: &[String]) -> bool {
    parse_user_data_dir_from_args(args)
        .is_none_or(|dir| is_standard_user_data_dir(&dir.to_string_lossy().replace('\\', "/").to_ascii_lowercase()))
}

/// Same for a running browser; one whose command line cannot be read counts as everyday.
pub fn is_everyday_chromium_pid(pid: u32) -> bool {
    is_everyday_chromium_args(&chromium_args_of(pid))
}

/// Returns true when a Chromium process command line belongs to a third-party automation/test
/// browser (e.g. headless, Playwright/Puppeteer, BladeBro, scratch temp profiles, or custom
/// `--disable-extensions` profiles outside standard user profiles and rebound-mcp's own
/// `aistudio-browser*` folders).
pub fn is_third_party_automation_chromium_args(args: &[String]) -> bool {
    let has_headless_or_test = args.iter().any(|a| {
        let low = a.trim().to_ascii_lowercase();
        low == "--headless"
            || low.starts_with("--headless=")
            || low == "--test-type"
            || low.starts_with("--test-type=")
            || low == "--enable-automation"
            || low == "--remote-debugging-pipe"
            || low.contains("automationcontrolled")
    });
    if has_headless_or_test {
        return true;
    }
    let Some(dir) = parse_user_data_dir_from_args(args) else {
        return false;
    };
    let norm = dir.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    if norm.contains("aistudio-browser") {
        return false;
    }
    if is_standard_user_data_dir(&norm) {
        return false;
    }
    let automation_dir_markers = [
        "bladebro",
        "playwright",
        "ms-playwright",
        "playwright-mcp",
        "puppeteer",
        "selenium",
        "chromedriver",
        "chercheur-chrome",
        "chrome-agent",
        ".chrome-agent",
        "antigravity",
        "agent-browser",
        "browser-use",
        "browser_use",
        "cua-driver",
        "cua_driver",
        "chrome-devtools-mcp",
        "mcp-chrome",
        "openclaw",
        "stagehand",
        "skyvern",
        "easymcp-",
        "rebound-qa",
        "rebound-ui-qa",
        "/temp/",
        "/tmp/",
    ];
    if automation_dir_markers.iter().any(|m| norm.contains(m)) {
        return true;
    }
    args.iter()
        .any(|a| a.trim().eq_ignore_ascii_case("--disable-extensions"))
}

/// Command line of a running browser, empty when it cannot be read.
fn chromium_args_of(pid: u32) -> Vec<String> {
    if pid == 0 {
        return Vec::new();
    }
    let mut cache = sys_cache().lock().unwrap();
    let p = Pid::from_u32(pid);
    cache.sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[p]),
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::OnlyIfNotSet),
    );
    cache
        .sys
        .process(p)
        .map(|proc_info| proc_info.cmd().iter().map(|s| s.to_string_lossy().into_owned()).collect())
        .unwrap_or_default()
}

/// Checks whether a running Chromium PID was launched as a third-party automation/test browser.
pub fn is_third_party_automation_chromium_pid(pid: u32) -> bool {
    is_third_party_automation_chromium_args(&chromium_args_of(pid))
}

/// Discovers custom `--user-data-dir` directories of currently running Chromium main processes
/// (enabling discovery of multiple simultaneous browser instances and custom profiles).
pub fn discover_chromium_custom_user_data_dirs() -> Vec<(String, std::path::PathBuf)> {
    let mut cache = sys_cache().lock().unwrap();
    let now = Instant::now();
    if let Some((ts, ref cached)) = cache.chromium_dirs_cache {
        if now.duration_since(ts) < Duration::from_secs(3) {
            return cached.clone();
        }
    }
    // Pass 1: minimal snapshot (names/PIDs only) to locate Chromium-family processes cheaply.
    cache
        .sys
        .refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    let all_chromium: HashMap<Pid, &'static str> = cache
        .sys
        .processes()
        .iter()
        .filter_map(|(&pid, proc_info)| {
            let pname = proc_info.name().to_string_lossy();
            chromium_browser_label_from_proc_name(&pname).map(|label| (pid, label))
        })
        .collect();
    // Only inspect root Chromium processes (parent is not another Chromium process),
    // skipping dozens of renderer/gpu/utility child processes before reading command lines.
    let chromium_pids: Vec<(Pid, &'static str)> = all_chromium
        .iter()
        .filter(|&(&pid, _)| {
            cache
                .sys
                .process(pid)
                .and_then(|p| p.parent())
                .map(|ppid| !all_chromium.contains_key(&ppid))
                .unwrap_or(true)
        })
        .map(|(&pid, &label)| (pid, label))
        .collect();
    let mut out = Vec::new();
    if !chromium_pids.is_empty() {
        // Pass 2: fetch command line only for Chromium PIDs (cached when already populated).
        let pids_only: Vec<Pid> = chromium_pids.iter().map(|(p, _)| *p).collect();
        cache.sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&pids_only),
            true,
            ProcessRefreshKind::nothing().with_cmd(UpdateKind::OnlyIfNotSet),
        );
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        for (pid, label) in chromium_pids {
            let Some(proc_info) = cache.sys.process(pid) else {
                continue;
            };
            let args: Vec<String> = proc_info
                .cmd()
                .iter()
                .map(|s| s.to_string_lossy().into_owned())
                .collect();
            // Skip renderer/gpu/utility child processes; main browser process owns DevToolsActivePort.
            if args.iter().any(|a| a.starts_with("--type=")) {
                continue;
            }
            if is_third_party_automation_chromium_args(&args) {
                continue;
            }
            if let Some(dir) = parse_user_data_dir_from_args(&args) {
                let key = dir.to_string_lossy().to_ascii_lowercase();
                if seen.insert(key) {
                    out.push((label.to_string(), dir));
                }
            }
        }
    }
    cache.chromium_dirs_cache = Some((now, out.clone()));
    out
}

/// Lists all loopback TCP listening `(port, pid, browser_label)` owned by running Chromium-family browsers.
/// Used as a dynamic discovery source for instances launched with arbitrary `--remote-debugging-port=<N>`.
pub fn chromium_loopback_listeners() -> Vec<(u16, u32, String)> {
    #[cfg(target_os = "windows")]
    {
        use std::collections::{HashMap, HashSet};
        use windows::Win32::Foundation::NO_ERROR;
        use windows::Win32::NetworkManagement::IpHelper::{
            GetExtendedTcpTable, MIB_TCP6TABLE_OWNER_PID, MIB_TCPTABLE_OWNER_PID,
            TCP_TABLE_OWNER_PID_LISTENER,
        };
        use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};

        let mut candidates: Vec<(u16, u32)> = Vec::new();
        let mut seen_port: HashSet<u16> = HashSet::new();
        unsafe {
            let mut size = 0u32;
            let _ = GetExtendedTcpTable(
                None,
                &mut size,
                false,
                AF_INET.0 as u32,
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            );
            if size > 0 {
                let mut buf = vec![0u8; size as usize];
                if GetExtendedTcpTable(
                    Some(buf.as_mut_ptr() as *mut _),
                    &mut size,
                    false,
                    AF_INET.0 as u32,
                    TCP_TABLE_OWNER_PID_LISTENER,
                    0,
                ) == NO_ERROR.0
                {
                    let tbl = &*(buf.as_ptr() as *const MIB_TCPTABLE_OWNER_PID);
                    let rows = std::slice::from_raw_parts(
                        tbl.table.as_ptr(),
                        tbl.dwNumEntries as usize,
                    );
                    for row in rows {
                        let ip = std::net::Ipv4Addr::from(u32::from_be(row.dwLocalAddr));
                        if !(ip.is_loopback() || ip.is_unspecified()) {
                            continue;
                        }
                        let port = u16::from_be((row.dwLocalPort & 0xFFFF) as u16);
                        if port >= 1024 && row.dwOwningPid > 0 && seen_port.insert(port) {
                            candidates.push((port, row.dwOwningPid));
                        }
                    }
                }
            }
            let mut size6 = 0u32;
            let _ = GetExtendedTcpTable(
                None,
                &mut size6,
                false,
                AF_INET6.0 as u32,
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            );
            if size6 > 0 {
                let mut buf = vec![0u8; size6 as usize];
                if GetExtendedTcpTable(
                    Some(buf.as_mut_ptr() as *mut _),
                    &mut size6,
                    false,
                    AF_INET6.0 as u32,
                    TCP_TABLE_OWNER_PID_LISTENER,
                    0,
                ) == NO_ERROR.0
                {
                    let tbl = &*(buf.as_ptr() as *const MIB_TCP6TABLE_OWNER_PID);
                    let rows = std::slice::from_raw_parts(
                        tbl.table.as_ptr(),
                        tbl.dwNumEntries as usize,
                    );
                    for row in rows {
                        let ip = std::net::Ipv6Addr::from(row.ucLocalAddr);
                        if !(ip.is_loopback() || ip.is_unspecified()) {
                            continue;
                        }
                        let port = u16::from_be((row.dwLocalPort & 0xFFFF) as u16);
                        if port >= 1024 && row.dwOwningPid > 0 && seen_port.insert(port) {
                            candidates.push((port, row.dwOwningPid));
                        }
                    }
                }
            }
        }
        if candidates.is_empty() {
            return Vec::new();
        }
        let unique_pids: Vec<Pid> = candidates
            .iter()
            .map(|(_, pid)| Pid::from_u32(*pid))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let mut cache = sys_cache().lock().unwrap();
        cache.sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&unique_pids),
            true,
            ProcessRefreshKind::nothing(),
        );
        let mut pid_labels: HashMap<u32, &'static str> = HashMap::new();
        for p in unique_pids {
            if let Some(info) = cache.sys.process(p) {
                let pname = info.name().to_string_lossy();
                if let Some(label) = chromium_browser_label_from_proc_name(&pname) {
                    pid_labels.insert(p.as_u32(), label);
                }
            }
        }
        drop(cache);
        candidates
            .into_iter()
            .filter_map(|(port, pid)| pid_labels.get(&pid).map(|label| (port, pid, (*label).to_string())))
            .collect()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
}

/// Shows a native Yes/No confirmation dialog (No is the default button).
/// Returns true if the user clicked Yes.
pub fn confirm_yes_no(title: &str, message: &str) -> bool {
    #[cfg(target_os = "windows")]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        let title_w: Vec<u16> = OsStr::new(title).encode_wide().chain(std::iter::once(0)).collect();
        let msg_w: Vec<u16> = OsStr::new(message).encode_wide().chain(std::iter::once(0)).collect();
        // MB_YESNO (0x4) | MB_ICONWARNING (0x30) | MB_DEFBUTTON2 (0x100) | MB_SETFOREGROUND (0x10000) | MB_TOPMOST (0x40000)
        const FLAGS: u32 = 0x0000_0004 | 0x0000_0030 | 0x0000_0100 | 0x0001_0000 | 0x0004_0000;
        const IDYES: i32 = 6;
        let res = unsafe { win32::MessageBoxW(0, msg_w.as_ptr(), title_w.as_ptr(), FLAGS) };
        res == IDYES
    }
    #[cfg(target_os = "macos")]
    {
        let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!(
            "display dialog \"{}\" with title \"{}\" buttons {{\"No\", \"Yes\"}} default button \"No\" with icon caution",
            esc(message),
            esc(title)
        );
        match Command::new("osascript").args(["-e", &script]).output() {
            Ok(out) if out.status.success() => {
                String::from_utf8_lossy(&out.stdout).contains("button returned:Yes")
            }
            Ok(_) => false,
            Err(_) => true,
        }
    }
    #[cfg(target_os = "linux")]
    {
        if !has_gui_display() {
            return true;
        }
        if command_exists("zenity") {
            return Command::new("zenity")
                .args([
                    "--question",
                    "--title",
                    title,
                    "--text",
                    message,
                    "--default-cancel",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
        }
        if command_exists("kdialog") {
            return Command::new("kdialog")
                .args(["--warningyesno", message, "--title", title])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
        }
        true
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = (title, message);
        true
    }
}

/// Notification text is untrusted (AI replies, MCP reasons): one line, no character that breaks a toast.
pub fn notification_text(s: &str, max: usize) -> String {
    s.trim()
        .chars()
        .map(|c| if matches!(c, '\r' | '\n' | '\t') { ' ' } else { c })
        .filter(|&c| !c.is_control() && !matches!(c, '\u{fffe}' | '\u{ffff}'))
        .take(max)
        .collect()
}

/// Constant script: title and body arrive as environment variables, never as script text,
/// because PowerShell also closes a quoted string on typographic apostrophes.
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
const WINDOWS_TOAST_SCRIPT: &str = "$ErrorActionPreference='SilentlyContinue'; \
    try { \
      [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType=WindowsRuntime] | Out-Null; \
      [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType=WindowsRuntime] | Out-Null; \
      $xml = New-Object Windows.Data.Xml.Dom.XmlDocument; \
      $xml.LoadXml('<toast><visual><binding template=\"ToastText02\"><text id=\"1\"/><text id=\"2\"/></binding></visual></toast>'); \
      $text = $xml.GetElementsByTagName('text'); \
      $text.Item(0).AppendChild($xml.CreateTextNode($env:REBOUND_NOTIF_TITLE)) | Out-Null; \
      $text.Item(1).AppendChild($xml.CreateTextNode($env:REBOUND_NOTIF_BODY)) | Out-Null; \
      $toast = [Windows.UI.Notifications.ToastNotification]::new($xml); \
      $appId = '{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe'; \
      [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($appId).Show($toast); \
    } catch { \
      Add-Type -AssemblyName System.Windows.Forms, System.Drawing; \
      $ni = New-Object System.Windows.Forms.NotifyIcon; \
      $ni.Icon = [System.Drawing.SystemIcons]::Information; \
      $ni.Visible = $true; \
      $ni.ShowBalloonTip(5000, $env:REBOUND_NOTIF_TITLE, $env:REBOUND_NOTIF_BODY, [System.Windows.Forms.ToolTipIcon]::Warning); \
      Start-Sleep -Seconds 5; \
      $ni.Dispose(); \
    }";

/// Unix keeps a finished child as a zombie until someone waits for it.
pub fn reap(child: std::io::Result<std::process::Child>) {
    #[cfg(unix)]
    if let Ok(mut child) = child {
        std::thread::spawn(move || child.wait());
    }
    #[cfg(not(unix))]
    drop(child);
}

/// A past alert. `key` is the one the dashboard banners use; `session` is the MCP session id,
/// or the exact chat title when the alert comes from a web chat.
struct Notice {
    id: u64,
    title: String,
    body: String,
    key: String,
    session: String,
}

/// Latest alerts (`id` = unix ms, unique and increasing): the window shows why it flashed.
static RECENT_NOTICES: std::sync::Mutex<std::collections::VecDeque<Notice>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

pub fn record_notice(title: &str, body: &str, key: &str, session: &str) {
    let title = notification_text(title, 120);
    let body = notification_text(body, 280);
    if title.is_empty() && body.is_empty() {
        return;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let mut list = RECENT_NOTICES.lock().unwrap_or_else(|e| e.into_inner());
    let id = now.max(list.back().map_or(0, |n| n.id + 1));
    list.push_back(Notice { id, title, body, key: key.to_string(), session: session.to_string() });
    if list.len() > 20 {
        list.pop_front();
    }
}

pub fn recent_notices() -> serde_json::Value {
    let list = RECENT_NOTICES.lock().unwrap_or_else(|e| e.into_inner());
    list.iter()
        .map(|n| serde_json::json!({ "id": n.id, "title": n.title, "body": n.body, "key": n.key, "session": n.session }))
        .collect::<Vec<_>>()
        .into()
}

/// Sends a non-blocking native OS desktop notification (Windows Toast/Balloon, macOS Notification Center, Linux notify-send).
pub fn send_os_notification(title: &str, body: &str) {
    if std::env::var_os("EASY_MCP_NO_OS_NOTIFY").is_some() {
        return;
    }
    let clean_title = notification_text(title, 120);
    let clean_body = notification_text(body, 280);
    if clean_title.is_empty() && clean_body.is_empty() {
        return;
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        if !has_interactive_desktop() {
            return;
        }
        let _ = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", WINDOWS_TOAST_SCRIPT])
            .env("REBOUND_NOTIF_TITLE", &clean_title)
            .env("REBOUND_NOTIF_BODY", &clean_body)
            .creation_flags(0x0800_0000)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }

    #[cfg(target_os = "macos")]
    {
        let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', " ");
        let script = format!(
            "display notification \"{}\" with title \"{}\" sound name \"Submarine\"",
            esc(&clean_body),
            esc(&clean_title)
        );
        reap(Command::new("osascript")
            .args(["-e", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn());
    }

    #[cfg(target_os = "linux")]
    {
        if !has_gui_display() {
            return;
        }
        if command_exists("notify-send") {
            reap(Command::new("notify-send")
                .args(["--app-name=rebound-mcp", "--urgency=normal", "--", &clean_title, &clean_body])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn());
        }
    }
}

/// Stops a process and all it started, parents first: when only its current command dies, a shell that is still
/// there goes on with the next one (`build & publish`).
pub fn kill_process_tree(pid: u32) {
    if pid == 0 {
        return;
    }
    let root = Pid::from_u32(pid);
    let mut sys = System::new();
    let mut tree: Vec<(Pid, u64)> = Vec::new();
    // One of them can start another while the list is read: look again until nothing new shows up.
    for _ in 0..5 {
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
        let known = tree.len();
        if known == 0 {
            let Some(p) = sys.process(root) else { return };
            tree.push((root, p.start_time()));
        }
        let mut at = 0;
        while at < tree.len() {
            let (parent, born) = tree[at];
            for (child, p) in sys.processes() {
                // Older than its "parent": that number belonged to another program before.
                if p.parent() == Some(parent) && p.start_time() >= born && !tree.iter().any(|(t, _)| t == child) {
                    tree.push((*child, p.start_time()));
                }
            }
            at += 1;
        }
        if tree.len() == known {
            break;
        }
        let fresh: Vec<u32> = tree[known..].iter().map(|(p, _)| p.as_u32()).collect();
        end_processes(&fresh);
    }
}

/// Ends these processes in this order, each one gone before the next is touched.
#[cfg(target_os = "windows")]
fn end_processes(pids: &[u32]) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    };
    let until = Instant::now() + Duration::from_secs(2);
    for &pid in pids {
        // SAFETY: the handle is checked, used here only, and closed once.
        unsafe {
            if let Ok(handle) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid) {
                if TerminateProcess(handle, 1).is_ok() {
                    WaitForSingleObject(handle, until.saturating_duration_since(Instant::now()).as_millis() as u32);
                }
                let _ = CloseHandle(handle);
            }
        }
    }
}

/// Asks these processes to end, all with one command, then forces the ones that stay.
#[cfg(not(target_os = "windows"))]
fn end_processes(pids: &[u32]) {
    let send = |signal: &str| {
        let _ = Command::new("kill")
            .arg(signal)
            .args(pids.iter().map(u32::to_string))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    };
    send("-TERM");
    std::thread::sleep(Duration::from_millis(80));
    send("-KILL");
}

/// Returns `(has_route, fingerprint)` for the host's active network state without spawning a subprocess.
/// Detects interface switches (Wi-Fi -> phone hotspot, VPN reconnect, DHCP IP renewal, offline <-> online).
pub fn network_fingerprint() -> (bool, String) {
    let mut route_v4: Option<std::net::Ipv4Addr> = None;
    if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("1.1.1.1:53").is_ok() {
            if let Ok(std::net::SocketAddr::V4(addr)) = sock.local_addr() {
                let ip = *addr.ip();
                if !ip.is_loopback() && !ip.is_unspecified() && !ip.is_link_local() {
                    route_v4 = Some(ip);
                }
            }
        }
    }

    let mut route_v6: Option<std::net::Ipv6Addr> = None;
    if let Ok(sock) = std::net::UdpSocket::bind("[::]:0") {
        if sock.connect("[2606:4700:4700::1111]:53").is_ok() {
            if let Ok(std::net::SocketAddr::V6(addr)) = sock.local_addr() {
                let ip = *addr.ip();
                let seg0 = ip.segments()[0];
                let is_link_local = (seg0 & 0xffc0) == 0xfe80;
                let is_ula = (seg0 & 0xfe00) == 0xfc00;
                if !ip.is_loopback() && !ip.is_unspecified() && !is_link_local && !is_ula {
                    route_v6 = Some(ip);
                }
            }
        }
    }

    let mut addrs: Vec<std::net::Ipv4Addr> = Vec::new();
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::NO_ERROR;
        use windows::Win32::NetworkManagement::IpHelper::{GetIpAddrTable, MIB_IPADDRTABLE};

        unsafe {
            let mut size = 0u32;
            let _ = GetIpAddrTable(None, &mut size, true);
            if size as usize >= std::mem::size_of::<MIB_IPADDRTABLE>() {
                let words = (size as usize).div_ceil(std::mem::size_of::<u32>());
                let mut buf = vec![0u32; words];
                let mut out_size = (buf.len() * std::mem::size_of::<u32>()) as u32;
                if GetIpAddrTable(
                    Some(buf.as_mut_ptr() as *mut MIB_IPADDRTABLE),
                    &mut out_size,
                    true,
                ) == NO_ERROR.0
                    && (out_size as usize) >= std::mem::offset_of!(MIB_IPADDRTABLE, table)
                {
                    let tbl = &*(buf.as_ptr() as *const MIB_IPADDRTABLE);
                    let header_bytes = std::mem::offset_of!(MIB_IPADDRTABLE, table);
                    let row_bytes = std::mem::size_of_val(&tbl.table[0]);
                    let max_rows = (out_size as usize).saturating_sub(header_bytes) / row_bytes.max(1);
                    let count = (tbl.dwNumEntries as usize).min(max_rows);
                    let rows = std::slice::from_raw_parts(tbl.table.as_ptr(), count);
                    for row in rows {
                        let ip = std::net::Ipv4Addr::from(u32::from_be(row.dwAddr));
                        if !ip.is_loopback() && !ip.is_unspecified() && !ip.is_link_local() {
                            addrs.push(ip);
                        }
                    }
                }
            }
        }
    }
    if let Some(rip) = route_v4 {
        if !addrs.contains(&rip) {
            addrs.push(rip);
        }
    }
    addrs.sort();
    addrs.dedup();

    // Require an active default-route UDP egress (IPv4 or IPv6) rather than local adapter IPs
    // so dormant virtual adapters (Tailscale/Docker/WSL) never trigger reconnects while offline.
    let has_route = route_v4.is_some() || route_v6.is_some();
    let fp = if !has_route {
        "offline".to_string()
    } else {
        let route4_str = route_v4
            .map(|ip| ip.to_string())
            .unwrap_or_else(|| "none".to_string());
        let route6_str = route_v6
            .map(|ip| ip.to_string())
            .unwrap_or_else(|| "none".to_string());
        let list_str = addrs
            .iter()
            .map(|ip| ip.to_string())
            .collect::<Vec<_>>()
            .join(",");
        format!("route4={route4_str}|route6={route6_str}|addrs={list_str}")
    };
    (has_route, fp)
}

/// Returns true if any running process matches `target_stem` (case-insensitive, `.exe` stripped).
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub fn is_process_named_running(target_stem: &str) -> bool {
    let want = target_stem.trim().to_ascii_lowercase();
    let want_stem = want.strip_suffix(".exe").unwrap_or(&want);
    if want_stem.is_empty() {
        return false;
    }
    let mut cache = sys_cache().lock().unwrap();
    let what = ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet);
    cache.sys.refresh_processes_specifics(ProcessesToUpdate::All, true, what);
    for proc_info in cache.sys.processes().values() {
        let pname = proc_info.name().to_string_lossy().to_ascii_lowercase();
        let pstem = pname.strip_suffix(".exe").unwrap_or(&pname);
        if pstem == want_stem {
            return true;
        }
        if let Some(exe) = proc_info.exe() {
            if let Some(estem) = exe.file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()) {
                if estem == want_stem {
                    return true;
                }
            }
        }
    }
    false
}

/// Launches the Tailscale tray/background app silently (never steals window focus) when installed
/// and not yet running. Returns true if a launch was initiated.
pub fn launch_tailscale_background(tailscale_cli_path: &str) -> bool {
    if std::env::var("EASY_MCP_NO_TS_BOUNCE").is_ok() {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        if is_process_named_running("tailscale-ipn") {
            return false;
        }
        let mut candidates: Vec<std::path::PathBuf> = Vec::new();
        if let Some(parent) = Path::new(tailscale_cli_path).parent() {
            if !parent.as_os_str().is_empty() {
                candidates.push(parent.join("tailscale-ipn.exe"));
            }
        }
        candidates.push(std::path::PathBuf::from(
            r"C:\Program Files\Tailscale\tailscale-ipn.exe",
        ));
        for bin in candidates {
            if bin.is_file() {
                if Command::new(&bin)
                    .creation_flags(0x0800_0000)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .is_ok()
                {
                    return true;
                }
            }
        }
        false
    }
    #[cfg(target_os = "macos")]
    {
        let _ = tailscale_cli_path;
        let app = Path::new("/Applications/Tailscale.app");
        if app.exists() {
            return Command::new("open")
                .args(["-g", "-a", "Tailscale"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .is_ok();
        }
        false
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = tailscale_cli_path;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shell ends before the command it waits for, whatever the speed of the computer: the time each one ended says so.
    #[cfg(windows)]
    #[test]
    fn a_stopped_tree_ends_from_the_top() {
        use std::os::windows::process::CommandExt;
        use windows::Win32::Foundation::{CloseHandle, FILETIME};
        use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        let mut shell = Command::new("cmd");
        shell.raw_arg("/d /s /c \"cmd /d /c \"ping -n 60 127.0.0.1 >nul & echo a>nul\" & echo b>nul\"");
        let mut shell = shell.creation_flags(0x0800_0000).stdin(Stdio::null()).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        let mut sys = System::new();
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
        let mut line = vec![Pid::from_u32(shell.id())];
        for name in ["cmd.exe", "ping.exe"] {
            let child = sys.processes().iter().find(|(_, p)| p.parent() == line.last().copied() && p.name().eq_ignore_ascii_case(name));
            line.push(*child.unwrap_or_else(|| panic!("no {name} below {line:?}")).0);
        }
        // SAFETY: handles opened here, read after the end of the processes, closed once.
        unsafe {
            let handles: Vec<_> =
                line.iter().map(|p| OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, p.as_u32()).unwrap()).collect();
            kill_process_tree(shell.id());
            let _ = shell.wait();
            std::thread::sleep(Duration::from_millis(300));
            let ends: Vec<u64> = handles
                .into_iter()
                .map(|h| {
                    let (mut born, mut end, mut kernel, mut user) = <(FILETIME, FILETIME, FILETIME, FILETIME)>::default();
                    GetProcessTimes(h, &mut born, &mut end, &mut kernel, &mut user).unwrap();
                    let _ = CloseHandle(h);
                    (end.dwHighDateTime as u64) << 32 | end.dwLowDateTime as u64
                })
                .collect();
            assert!(ends[0] > 0 && ends.windows(2).all(|w| w[0] <= w[1]), "ended in this order: {ends:?}");
        }
    }

    /// Ending the current command of a shell first let the shell go on with the next one, now and then.
    #[test]
    fn a_stopped_command_never_goes_on_with_its_next_part() {
        let dir = std::env::temp_dir().join(format!("rebound-tree-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut shells = Vec::new();
        for i in 0..8 {
            let mut cmd;
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd = Command::new("cmd");
                cmd.creation_flags(0x0800_0000);
                cmd.raw_arg(format!("/d /s /c \"cmd /d /c \"ping -n 60 127.0.0.1 >nul & echo late>in-{i}.txt\" & echo late>out-{i}.txt\""));
            }
            #[cfg(not(windows))]
            {
                cmd = Command::new("sh");
                cmd.args(["-c", &format!("sh -c 'sleep 60; echo late > in-{i}.txt'; echo late > out-{i}.txt")]);
            }
            shells.push(cmd.current_dir(&dir).stdin(Stdio::null()).stdout(Stdio::null()).spawn().unwrap());
        }
        std::thread::sleep(Duration::from_millis(1500));
        for shell in &mut shells {
            assert!(shell.try_wait().unwrap().is_none(), "the command ended by itself: adapt this test");
            kill_process_tree(shell.id());
            let _ = shell.wait();
        }
        std::thread::sleep(Duration::from_millis(500));
        let late: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(late.is_empty(), "went on after being stopped: {late:?}");
    }

    #[test]
    fn a_process_is_recognised_by_its_exact_argument() {
        let mut child = if cfg!(windows) {
            Command::new("cmd").args(["/c", "pause", "D:/demo/project"]).stdin(Stdio::piped()).stdout(Stdio::null()).spawn()
        } else {
            Command::new("sh").args(["-c", "read x", "D:/demo/project"]).stdin(Stdio::piped()).spawn()
        }
        .unwrap();
        let (exact, part) = (process_has_arg(child.id(), "D:/demo/project"), process_has_arg(child.id(), "D:/demo"));
        let _ = child.kill();
        let _ = child.wait();
        assert!(exact);
        assert!(!part, "a parent folder is another project");
    }

    #[test]
    fn parse_ss_listener_pid_extracts_pid() {
        let line = r#"LISTEN 0 128 127.0.0.1:9494 0.0.0.0:* users:(("easy-mcp",pid=42198,fd=12))"#;
        assert_eq!(parse_ss_listener_pid(line), Some(42198));
        assert_eq!(parse_ss_listener_pid("LISTEN 0 128 127.0.0.1:9494 0.0.0.0:*"), None);
    }

    #[test]
    fn process_name_is_rebound_matches_only_own_binaries() {
        assert!(process_name_is_rebound("easy-mcp.exe"));
        assert!(process_name_is_rebound("rebound-mcp"));
        assert!(process_name_is_rebound("rebound-mcp-windows-x64.exe"));
        assert!(!process_name_is_rebound("node.exe"));
        assert!(!process_name_is_rebound("chrome.exe"));
        assert!(!is_rebound_mcp_process(0));
    }

    #[test]
    fn notification_text_is_one_clean_line_and_never_enters_the_script() {
        assert_eq!(notification_text(" J\u{2019}attends\r\n<ok>\x07 ", 99), "J\u{2019}attends  <ok>");
        assert_eq!(notification_text("abcdef", 3), "abc");
        assert!(WINDOWS_TOAST_SCRIPT.contains("CreateTextNode($env:REBOUND_NOTIF_BODY)"));
    }

    #[test]
    fn encode_ps_utf16le_base64_preserves_accents() {
        // U+00C9 (Latin capital E with acute) in UTF-16LE is [0xC9, 0x00] -> base64 "yQA="
        assert_eq!(encode_ps_utf16le_base64("\u{00C9}"), "yQA=");
        assert_eq!(encode_ps_utf16le_base64("hi"), "aABpAA==");
    }

    #[test]
    fn network_fingerprint_returns_valid_non_empty_state() {
        let (has_route, fp) = network_fingerprint();
        assert!(!fp.is_empty());
        if has_route {
            assert!(fp.starts_with("route4="));
            assert!(fp.contains("|route6="));
            assert!(fp.contains("|addrs="));
        } else {
            assert_eq!(fp, "offline");
        }
        assert!(!is_process_named_running(""));
        assert!(!is_process_named_running("definitely_not_a_real_rebound_proc_xyz"));
    }
}
