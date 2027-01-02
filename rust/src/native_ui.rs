use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use image::imageops::FilterType;
use serde_json::{json, Map};
use tao::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::{Icon as WindowIcon, UserAttentionType, Window, WindowBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{
    Icon as TrayIconImg, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};
use url::{Host, Url};
use wry::{DragDropEvent, WebContext, WebView, WebViewBuilder};
#[cfg(target_os = "windows")]
use wry::{WebViewBuilderExtWindows, WebViewExtWindows};

use crate::config::{
    display_path, easy_mcp_home, load_config, load_json_object, local_state_dir, save_config_patch,
};
use crate::platform::{confirm_yes_no, record_notice, send_os_notification};
use crate::supervisor::read_box_state;
use crate::ui::{
    clear_native_ui_handler, copy_active_mcp_link, forget_own_server, list_running_instances, poll_background_alerts,
    set_native_ui_handler, shutdown_all_services, start_all_permanent_from_tray,
    stop_all_permanent_from_tray, translate_ui_text, tray_status_summary, NativeUiCommand,
};

const TRAY_ICON_SIZE: u32 = 32;
const MENU_ID_SHOW: &str = "tray_show";
const MENU_ID_STUDIO: &str = "tray_studio";
const MENU_ID_BROWSER: &str = "tray_browser";
const MENU_ID_COPY: &str = "tray_copy";
const MENU_ID_START_ALL: &str = "tray_start_all";
const MENU_ID_STOP_ALL: &str = "tray_stop_all";
const MENU_ID_STOP: &str = "tray_stop";
const MENU_ID_QUIT: &str = "tray_quit";

#[derive(Debug)]
enum UserEvent {
    ShowWindow,
    OpenStudio,
    OpenBrowser,
    CopyLink,
    StartAllProjects,
    StopAllProjects,
    StopSandbox,
    SyncTray,
    UpdateTrayTooltip(String),
    RefreshLang,
    NativeDragHover(bool),
    NativeDropPaths(Vec<PathBuf>),
    NotifyAttention {
        title: String,
        body: String,
        critical: bool,
        force: bool,
    },
    QuitApp,
    QuitForUpdate,
}

struct TrayMenuHandles {
    item_show: MenuItem,
    item_studio: MenuItem,
    item_browser: MenuItem,
    item_copy: MenuItem,
    item_start_all: MenuItem,
    item_stop_all: MenuItem,
    item_stop: MenuItem,
    item_quit: MenuItem,
}

impl TrayMenuHandles {
    fn refresh_lang(&self, lang: &str) {
        self.item_show
            .set_text(translate_ui_text(lang, "nat.rs.tray_open", &[]));
        self.item_studio
            .set_text(translate_ui_text(lang, "nat.rs.tray_studio", &[]));
        self.item_browser
            .set_text(translate_ui_text(lang, "nat.rs.tray_browser", &[]));
        self.item_copy
            .set_text(translate_ui_text(lang, "nat.rs.tray_copy", &[]));
        self.item_start_all
            .set_text(translate_ui_text(lang, "nat.rs.tray_start_all", &[]));
        self.item_stop_all
            .set_text(translate_ui_text(lang, "nat.rs.tray_stop_all", &[]));
        self.item_stop
            .set_text(translate_ui_text(lang, "nat.rs.tray_stop", &[]));
        self.item_quit
            .set_text(translate_ui_text(lang, "nat.rs.tray_quit", &[]));
    }
}

struct TrayHolder {
    icon: TrayIcon,
    handles: TrayMenuHandles,
}

fn decode_app_icon_rgba() -> Option<(Vec<u8>, u32, u32)> {
    let bytes = include_bytes!("../../interface/icone.png");
    let img = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    Some((img.into_raw(), w, h))
}

fn decode_tray_icon_rgba() -> Option<(Vec<u8>, u32, u32)> {
    let bytes = include_bytes!("../../interface/icone.png");
    let img = image::load_from_memory(bytes).ok()?;
    let resized = img
        .resize_exact(TRAY_ICON_SIZE, TRAY_ICON_SIZE, FilterType::Lanczos3)
        .into_rgba8();
    let (w, h) = resized.dimensions();
    Some((resized.into_raw(), w, h))
}

fn build_tray(lang: &str) -> Option<TrayHolder> {
    let (rgba, w, h) = decode_tray_icon_rgba()?;
    let icon = TrayIconImg::from_rgba(rgba, w, h).ok()?;

    let menu = Menu::new();
    let item_show = MenuItem::with_id(
        MENU_ID_SHOW,
        translate_ui_text(lang, "nat.rs.tray_open", &[]),
        true,
        None,
    );
    let item_studio = MenuItem::with_id(
        MENU_ID_STUDIO,
        translate_ui_text(lang, "nat.rs.tray_studio", &[]),
        true,
        None,
    );
    let item_browser = MenuItem::with_id(
        MENU_ID_BROWSER,
        translate_ui_text(lang, "nat.rs.tray_browser", &[]),
        true,
        None,
    );
    let item_copy = MenuItem::with_id(
        MENU_ID_COPY,
        translate_ui_text(lang, "nat.rs.tray_copy", &[]),
        true,
        None,
    );
    let item_start_all = MenuItem::with_id(
        MENU_ID_START_ALL,
        translate_ui_text(lang, "nat.rs.tray_start_all", &[]),
        true,
        None,
    );
    let item_stop_all = MenuItem::with_id(
        MENU_ID_STOP_ALL,
        translate_ui_text(lang, "nat.rs.tray_stop_all", &[]),
        true,
        None,
    );
    let item_stop = MenuItem::with_id(
        MENU_ID_STOP,
        translate_ui_text(lang, "nat.rs.tray_stop", &[]),
        true,
        None,
    );
    let item_quit = MenuItem::with_id(
        MENU_ID_QUIT,
        translate_ui_text(lang, "nat.rs.tray_quit", &[]),
        true,
        None,
    );
    let _ = menu.append(&item_show);
    let _ = menu.append(&item_studio);
    let _ = menu.append(&item_browser);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&item_copy);
    let _ = menu.append(&item_start_all);
    let _ = menu.append(&item_stop_all);
    let _ = menu.append(&item_stop);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&item_quit);

    let tray = TrayIconBuilder::new()
        .with_tooltip(format_tray_tooltip(lang))
        .with_icon(icon)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()
        .ok()?;

    Some(TrayHolder {
        icon: tray,
        handles: TrayMenuHandles {
            item_show,
            item_studio,
            item_browser,
            item_copy,
            item_start_all,
            item_stop_all,
            item_stop,
            item_quit,
        },
    })
}

fn format_tray_tooltip(lang: &str) -> String {
    let (count, names) = tray_status_summary();
    if count == 0 {
        return translate_ui_text(lang, "nat.rs.tray_tooltip_idle", &[]);
    }
    let preview: Vec<String> = names.iter().take(3).cloned().collect();
    let suffix = if names.len() > 3 {
        format!("{} +{}", preview.join(", "), names.len() - 3)
    } else {
        preview.join(", ")
    };
    translate_ui_text(
        lang,
        "nat.rs.tray_tooltip_active",
        &[("count", count.to_string()), ("names", suffix)],
    )
}

fn is_loopback_host(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

fn is_http_or_https_url(raw: &str) -> bool {
    Url::parse(raw.trim())
        .map(|u| matches!(u.scheme(), "http" | "https") && u.host().is_some())
        .unwrap_or(false)
}

fn is_loopback_http_url(raw: &str) -> bool {
    Url::parse(raw.trim())
        .map(|u| matches!(u.scheme(), "http" | "https") && is_loopback_host(&u))
        .unwrap_or(false)
}

fn is_internal_webview_scheme(trimmed: &str) -> bool {
    let lower = trimmed.to_ascii_lowercase();
    trimmed.is_empty()
        || lower.starts_with("about:")
        || lower.starts_with("blob:")
        || lower.starts_with("data:")
        || lower.starts_with("javascript:")
}

fn is_local_ui_url(url: &str, port: u16) -> bool {
    let trimmed = url.trim();
    if is_internal_webview_scheme(trimmed) {
        return true;
    }
    Url::parse(trimmed)
        .map(|u| {
            matches!(u.scheme(), "http" | "https")
                && is_loopback_host(&u)
                && u.port_or_known_default() == Some(port)
        })
        .unwrap_or(false)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavigationDecision {
    /// Load inside the native WebView (Studio UI, local preview/dev iframes, internal schemes).
    AllowInWebView,
    /// Block in the WebView and open in the user's external browser (non-loopback HTTP/HTTPS).
    OpenExternally,
    /// Block silently without spawning an external browser (unknown/unsafe schemes).
    DenySilently,
}

/// Decides how a WebView navigation policy callback should be handled.
/// On Linux (WebKitGTK) and macOS (WKWebView), wry's navigation handler fires for subframes
/// (`<iframe>`) as well as main-frame navigations. Allowing loopback HTTP/HTTPS origins on any
/// port keeps Studio preview iframes (`http://127.0.0.1:<ephemeral>/...` and local dev servers,
/// matching the UI CSP `frame-src`) inside the WebView instead of spamming `xdg-open` windows.
fn decide_navigation(raw_url: &str, ui_port: u16) -> NavigationDecision {
    let trimmed = raw_url.trim();
    if is_local_ui_url(trimmed, ui_port) || is_loopback_http_url(trimmed) {
        return NavigationDecision::AllowInWebView;
    }
    if is_http_or_https_url(trimmed) {
        NavigationDecision::OpenExternally
    } else {
        NavigationDecision::DenySilently
    }
}

#[derive(Default)]
struct ExternalOpenGuard {
    recent: Vec<(String, Instant)>,
}

impl ExternalOpenGuard {
    const DEDUP_WINDOW: Duration = Duration::from_millis(1500);
    const BURST_WINDOW: Duration = Duration::from_secs(5);
    const MAX_BURST_OPENS: usize = 3;

    fn allow_at(&mut self, url: &str, now: Instant) -> bool {
        let key = url.trim();
        if key.is_empty() {
            return false;
        }
        self.recent
            .retain(|(_, ts)| now.saturating_duration_since(*ts) < Self::BURST_WINDOW);
        if self
            .recent
            .iter()
            .any(|(u, ts)| u == key && now.saturating_duration_since(*ts) < Self::DEDUP_WINDOW)
        {
            return false;
        }
        if self.recent.len() >= Self::MAX_BURST_OPENS {
            return false;
        }
        self.recent.push((key.to_string(), now));
        true
    }
}

fn open_external_url_guarded(url: &str, guard: &Arc<Mutex<ExternalOpenGuard>>) {
    let allowed = {
        let mut g = guard.lock().unwrap_or_else(|e| e.into_inner());
        g.allow_at(url, Instant::now())
    };
    if allowed {
        let _ = webbrowser::open(url);
    } else {
        crate::debug_log::info(
            "native_ui",
            format!("suppressed burst/duplicate external browser open for {url}"),
        );
    }
}

fn is_valid_window_size(width: u32, height: u32) -> bool {
    (300..=7680).contains(&width) && (260..=4320).contains(&height)
}

fn is_valid_window_position(x: i32, y: i32) -> bool {
    // Reject Windows minimized sentinel (-32000, -32000) and absurd off-screen values
    // while still allowing multi-monitor setups with negative coordinates.
    (-3840..=7680).contains(&x) && (-2160..=4320).contains(&y)
}

fn is_valid_window_geometry(width: u32, height: u32, x: i32, y: i32) -> bool {
    is_valid_window_size(width, height) && is_valid_window_position(x, y)
}

fn save_window_geometry(width: u32, height: u32, x: i32, y: i32) {
    if !is_valid_window_geometry(width, height, x, y) {
        return;
    }
    let mut cfg = load_config();
    let ui_obj = cfg.entry("ui").or_insert_with(|| json!({}));
    if let Some(m) = ui_obj.as_object_mut() {
        m.insert("width".into(), json!(width));
        m.insert("height".into(), json!(height));
        m.insert("x".into(), json!(x));
        m.insert("y".into(), json!(y));
    }
    let mut patch = Map::new();
    if let Some(u) = cfg.get("ui") {
        patch.insert("ui".into(), u.clone());
    }
    let _ = save_config_patch(patch);
}

fn create_webview<'a>(
    window: &'a Window,
    web_context: &'a mut WebContext,
    url: &str,
    port: u16,
    proxy: EventLoopProxy<UserEvent>,
) -> Result<WebView> {
    let open_guard_nav = Arc::new(Mutex::new(ExternalOpenGuard::default()));
    let open_guard_new_win = Arc::clone(&open_guard_nav);

    let (r, g, b) = crate::ui::saved_theme_background();
    let background = (r, g, b, 255);
    let builder = WebViewBuilder::new_with_web_context(web_context)
        .with_url(url)
        .with_background_color(background)
        .with_clipboard(true)
        .with_devtools(cfg!(debug_assertions))
        .with_drag_drop_handler(move |ev| {
            match ev {
                DragDropEvent::Enter { .. } => {
                    let _ = proxy.send_event(UserEvent::NativeDragHover(true));
                }
                DragDropEvent::Leave => {
                    let _ = proxy.send_event(UserEvent::NativeDragHover(false));
                }
                DragDropEvent::Drop { paths, .. } => {
                    let _ = proxy.send_event(UserEvent::NativeDragHover(false));
                    if !paths.is_empty() {
                        let _ = proxy.send_event(UserEvent::NativeDropPaths(paths));
                    }
                }
                _ => {}
            }
            true
        })
        .with_navigation_handler(move |nav_url| match decide_navigation(&nav_url, port) {
            NavigationDecision::AllowInWebView => true,
            NavigationDecision::OpenExternally => {
                open_external_url_guarded(&nav_url, &open_guard_nav);
                false
            }
            NavigationDecision::DenySilently => false,
        })
        .with_new_window_req_handler(move |new_url, _features| {
            if is_http_or_https_url(&new_url) {
                open_external_url_guarded(&new_url, &open_guard_new_win);
            }
            wry::NewWindowResponse::Deny
        });

    #[cfg(target_os = "windows")]
    let builder = builder.with_additional_browser_args(
        "--in-process-gpu --renderer-process-limit=1 --disable-webgl --disable-gpu-shader-disk-cache --disk-cache-size=2097152 --media-cache-size=2097152 --disable-extensions --disable-sync --disable-background-networking --disable-component-update --disable-default-apps --disable-speech-api --disable-breakpad --disable-crash-reporter --disable-metrics --disable-metrics-reporting --no-pings --disable-domain-reliability --disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,Translate,OptimizationHints,MediaRouter,BackForwardCache,SpareRendererForSitePerProcess --js-flags=--max-old-space-size=128",
    );

    // On Linux, `build_gtk` works on both Wayland and X11 (`build(window)` only supports X11).
    #[cfg(target_os = "linux")]
    let wv = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        if let Some(vbox) = window.default_vbox() {
            builder.build_gtk(vbox)
        } else {
            builder.build_gtk(window.gtk_window())
        }
        .map_err(|e| anyhow::anyhow!("WebKitGTK init error: {e}"))?
    };

    #[cfg(not(target_os = "linux"))]
    let wv = builder
        .build(window)
        .map_err(|e| anyhow::anyhow!("WebView init error: {e}"))?;

    #[cfg(target_os = "windows")]
    {
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
        };
        use windows_core::Interface;
        if let Ok(wv19) = wv.webview().cast::<ICoreWebView2_19>() {
            unsafe {
                let _ = wv19.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL);
            }
        }
    }

    Ok(wv)
}

#[cfg(target_os = "windows")]
fn set_webview_memory_low(wv: &WebView, low: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
    };
    use windows_core::Interface;
    if let Ok(wv19) = wv.webview().cast::<ICoreWebView2_19>() {
        let level = if low {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
        } else {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
        };
        unsafe {
            let _ = wv19.SetMemoryUsageTargetLevel(level);
        }
    }
}

fn restore_window_and_webview(
    window: &Window,
    webview: &mut Option<WebView>,
    web_context: &mut WebContext,
    native_url: &str,
    port: u16,
    proxy: &EventLoopProxy<UserEvent>,
) {
    // Show and unminimize BEFORE recreating WebView so the host HWND has valid non-zero bounds.
    window.set_visible(true);
    window.set_minimized(false);
    window.set_focus();
    if webview.is_none() {
        if let Ok(wv) = create_webview(window, web_context, native_url, port, proxy.clone()) {
            *webview = Some(wv);
        }
    }
}

#[cfg(target_os = "macos")]
fn init_macos_app_menu(is_fr: bool) -> Menu {
    use tray_icon::menu::Submenu;
    let app_menu = Menu::new();
    let app_sub = Submenu::with_items(
        "rebound-mcp",
        true,
        &[
            &PredefinedMenuItem::hide(Some(if is_fr {
                "Masquer rebound-mcp"
            } else {
                "Hide rebound-mcp"
            })),
            &PredefinedMenuItem::hide_others(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::close_window(Some(if is_fr {
                "Fermer la fenetre"
            } else {
                "Close Window"
            })),
            &PredefinedMenuItem::quit(Some(if is_fr {
                "Quitter rebound-mcp"
            } else {
                "Quit rebound-mcp"
            })),
        ],
    );
    let edit_sub = Submenu::with_items(
        if is_fr { "Edition" } else { "Edit" },
        true,
        &[
            &PredefinedMenuItem::undo(None),
            &PredefinedMenuItem::redo(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::cut(None),
            &PredefinedMenuItem::copy(None),
            &PredefinedMenuItem::paste(None),
            &PredefinedMenuItem::select_all(None),
        ],
    );
    let window_sub = Submenu::with_items(
        if is_fr { "Fenetre" } else { "Window" },
        true,
        &[
            &PredefinedMenuItem::minimize(None),
            &PredefinedMenuItem::maximize(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::close_window(Some(if is_fr {
                "Fermer la fenetre"
            } else {
                "Close Window"
            })),
        ],
    );
    if let Ok(sub) = app_sub {
        let _ = app_menu.append(&sub);
    }
    if let Ok(sub) = edit_sub {
        let _ = app_menu.append(&sub);
    }
    if let Ok(sub) = window_sub {
        let _ = app_menu.append(&sub);
    }
    app_menu.init_for_nsapp();
    app_menu
}

pub(crate) fn detect_ui_lang() -> String {
    let prefs = load_json_object(&easy_mcp_home().join("interface.json"));
    if let Some(l) = prefs.get("langue").and_then(|v| v.as_str()) {
        if l == "fr" || l == "en" {
            return l.to_string();
        }
    }
    "en".to_string()
}

fn is_tray_enabled() -> bool {
    load_config()
        .get("ui")
        .and_then(|u| u.get("trayIcon"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

/// Ten agents waiting at once are one desktop notification that names them, not ten in a row (each starts a process).
fn one_notification(lang: &str, mut fresh: Vec<(String, String, bool)>) -> Option<(String, String, bool)> {
    if fresh.len() < 2 {
        return fresh.pop();
    }
    let title = translate_ui_text(lang, "nat.rs.notif_many", &[("count", fresh.len().to_string())]);
    let critical = fresh.iter().any(|a| a.2);
    let names: Vec<String> = fresh.into_iter().map(|a| a.0).collect();
    Some((title, names.join(" · "), critical))
}

pub fn run_native_window(rt: tokio::runtime::Handle, port: u16, token: String) -> Result<()> {
    let url = format!("http://127.0.0.1:{port}/?t={token}&native=1");
    let browser_url = format!("http://127.0.0.1:{port}/?t={token}");
    let cfg = load_config();
    let ui = cfg.get("ui").and_then(|v| v.as_object());
    let saved_size = ui.and_then(|m| {
        let w = m.get("width").and_then(|v| v.as_u64())? as u32;
        let h = m.get("height").and_then(|v| v.as_u64())? as u32;
        if is_valid_window_size(w, h) {
            Some(PhysicalSize::new(w, h))
        } else {
            None
        }
    });
    let init_pos = ui.and_then(|m| {
        let x = m.get("x").and_then(|v| v.as_i64())? as i32;
        let y = m.get("y").and_then(|v| v.as_i64())? as i32;
        if is_valid_window_position(x, y) {
            Some(PhysicalPosition::new(x, y))
        } else {
            None
        }
    });

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    {
        let proxy_cmd = proxy.clone();
        set_native_ui_handler(move |cmd| {
            let ev = match cmd {
                NativeUiCommand::ShowWindow => UserEvent::ShowWindow,
                NativeUiCommand::SyncTray => UserEvent::SyncTray,
                NativeUiCommand::RefreshLang => UserEvent::RefreshLang,
                NativeUiCommand::QuitForUpdate => UserEvent::QuitForUpdate,
                NativeUiCommand::NotifyAttention {
                    title,
                    body,
                    critical,
                    force,
                } => UserEvent::NotifyAttention {
                    title,
                    body,
                    critical,
                    force,
                },
            };
            let _ = proxy_cmd.send_event(ev);
        });
    }

    let icon_rgba = decode_app_icon_rgba();
    let win_icon = icon_rgba
        .as_ref()
        .and_then(|(rgba, w, h)| WindowIcon::from_rgba(rgba.clone(), *w, *h).ok());

    let (r, g, b) = crate::ui::saved_theme_background();
    let background = (r, g, b, 255);
    let mut wb = WindowBuilder::new()
        .with_title("rebound-mcp")
        .with_background_color(background)
        .with_min_inner_size(LogicalSize::new(300.0, 260.0));
    wb = match saved_size {
        Some(phys) => wb.with_inner_size(phys),
        None => wb.with_inner_size(LogicalSize::new(1320.0, 840.0)),
    };
    if let Some(ic) = win_icon {
        wb = wb.with_window_icon(Some(ic));
    }
    if let Some(pos) = init_pos {
        wb = wb.with_position(pos);
    }
    let window = wb
        .build(&event_loop)
        .map_err(|e| anyhow::anyhow!("Native window error: {e}"))?;

    // Keep WebView user data under local_state_dir() ("webview2" on Windows for existing state, "webview" elsewhere)
    let wv_dir = local_state_dir().join(if cfg!(target_os = "windows") {
        "webview2"
    } else {
        "webview"
    });
    let _ = fs::create_dir_all(&wv_dir);
    let mut web_context = WebContext::new(Some(wv_dir));

    let mut webview: Option<WebView> = Some(create_webview(
        &window,
        &mut web_context,
        &url,
        port,
        proxy.clone(),
    )?);

    // Periodic tray tooltip & background alert monitor (notifies on pending MCP authorizations
    // and blocking issues even when the window is minimized to tray with WebView unloaded).
    {
        let proxy_tip = proxy.clone();
        rt.spawn(async move {
            let mut last_tip = String::new();
            // Key -> last time seen: one missed poll must not re-notify the same alert.
            let mut seen_alerts: HashMap<String, Instant> = HashMap::new();
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                let lang = detect_ui_lang();
                let (pending_count, alerts) = poll_background_alerts(&lang).await;
                seen_alerts.retain(|_, seen| seen.elapsed() < Duration::from_secs(60));
                let mut fresh = Vec::new();
                for alert in alerts {
                    if seen_alerts.insert(alert.key.clone(), Instant::now()).is_none() {
                        record_notice(&alert.title, &alert.body, &alert.key, &alert.session);
                        fresh.push((alert.title, alert.body, alert.critical));
                    }
                }
                if let Some((title, body, critical)) = one_notification(&lang, fresh) {
                    if proxy_tip.send_event(UserEvent::NotifyAttention { title, body, critical, force: false }).is_err() {
                        return;
                    }
                }
                let mut tip = format_tray_tooltip(&lang);
                if pending_count > 0 {
                    let suffix = translate_ui_text(
                        &lang,
                        "nat.rs.tray_pending_suffix",
                        &[("count", pending_count.to_string())],
                    );
                    tip = format!("{tip} — {suffix}");
                }
                if tip != last_tip {
                    last_tip = tip.clone();
                    if proxy_tip.send_event(UserEvent::UpdateTrayTooltip(tip)).is_err() {
                        break;
                    }
                }
            }
        });
    }

    // System Tray (close hides to tray and unloads WebView -> 0 MB browser RAM in background)
    let init_lang = detect_ui_lang();
    #[cfg(target_os = "macos")]
    let _macos_menu = init_macos_app_menu(init_lang == "fr");

    let mut tray_holder: Option<TrayHolder> = if is_tray_enabled() {
        build_tray(&init_lang)
    } else {
        None
    };

    let proxy_tray = proxy.clone();
    TrayIconEvent::set_event_handler(Some(move |ev| match ev {
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        }
        | TrayIconEvent::DoubleClick {
            button: MouseButton::Left,
            ..
        } => {
            let _ = proxy_tray.send_event(UserEvent::ShowWindow);
        }
        _ => {}
    }));

    let proxy_menu = proxy.clone();
    MenuEvent::set_event_handler(Some(move |ev: MenuEvent| match ev.id.as_ref() {
        MENU_ID_SHOW => {
            let _ = proxy_menu.send_event(UserEvent::ShowWindow);
        }
        MENU_ID_STUDIO => {
            let _ = proxy_menu.send_event(UserEvent::OpenStudio);
        }
        MENU_ID_BROWSER => {
            let _ = proxy_menu.send_event(UserEvent::OpenBrowser);
        }
        MENU_ID_COPY => {
            let _ = proxy_menu.send_event(UserEvent::CopyLink);
        }
        MENU_ID_START_ALL => {
            let _ = proxy_menu.send_event(UserEvent::StartAllProjects);
        }
        MENU_ID_STOP_ALL => {
            let _ = proxy_menu.send_event(UserEvent::StopAllProjects);
        }
        MENU_ID_STOP => {
            let _ = proxy_menu.send_event(UserEvent::StopSandbox);
        }
        MENU_ID_QUIT => {
            let _ = proxy_menu.send_event(UserEvent::QuitApp);
        }
        _ => {}
    }));

    let native_url = url.clone();
    let mut last_size = window.inner_size();
    let mut last_pos = window
        .outer_position()
        .ok()
        .filter(|p| is_valid_window_position(p.x, p.y))
        .unwrap_or(PhysicalPosition::new(80, 60));

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::Reopen {
                has_visible_windows: false,
                ..
            }
            | Event::UserEvent(UserEvent::ShowWindow) => {
                restore_window_and_webview(
                    &window,
                    &mut webview,
                    &mut web_context,
                    &native_url,
                    port,
                    &proxy,
                );
            }
            Event::UserEvent(UserEvent::OpenStudio) => {
                let was_none = webview.is_none();
                let target = if was_none {
                    format!("{native_url}&tab=studio")
                } else {
                    native_url.clone()
                };
                restore_window_and_webview(
                    &window,
                    &mut webview,
                    &mut web_context,
                    &target,
                    port,
                    &proxy,
                );
                if !was_none {
                    if let Some(ref wv) = webview {
                        let _ = wv.evaluate_script(
                            "if (window.__reboundOpenTab) window.__reboundOpenTab('studio');",
                        );
                    }
                }
            }
            Event::UserEvent(UserEvent::OpenBrowser) => {
                let _ = webbrowser::open(&browser_url);
            }
            Event::UserEvent(UserEvent::CopyLink) => {
                rt.spawn(async {
                    let _ = copy_active_mcp_link().await;
                });
            }
            Event::UserEvent(UserEvent::StartAllProjects) => {
                rt.spawn(async {
                    start_all_permanent_from_tray().await;
                });
            }
            Event::UserEvent(UserEvent::StopAllProjects) => {
                rt.spawn(async {
                    stop_all_permanent_from_tray().await;
                });
            }
            Event::UserEvent(UserEvent::StopSandbox) => {
                rt.spawn(async {
                    if read_box_state().is_some() {
                        let _ = crate::sandbox::stop_sandbox(false).await;
                    }
                });
            }
            Event::UserEvent(UserEvent::UpdateTrayTooltip(tip)) => {
                if let Some(ref holder) = tray_holder {
                    let _ = holder.icon.set_tooltip(Some(tip));
                }
            }
            Event::UserEvent(UserEvent::NotifyAttention {
                title,
                body,
                critical,
                force,
            }) => {
                let is_focused = window.is_visible() && window.is_focused();
                if !is_focused {
                    let att = if critical {
                        UserAttentionType::Critical
                    } else {
                        UserAttentionType::Informational
                    };
                    window.request_user_attention(Some(att));
                    send_os_notification(&title, &body);
                } else if force {
                    send_os_notification(&title, &body);
                }
            }
            Event::UserEvent(UserEvent::NativeDragHover(active)) => {
                if let Some(ref wv) = webview {
                    let js = format!(
                        "if (window.__reboundNativeDrag) window.__reboundNativeDrag({});",
                        if active { "true" } else { "false" }
                    );
                    let _ = wv.evaluate_script(&js);
                }
            }
            Event::UserEvent(UserEvent::NativeDropPaths(paths)) => {
                let mut dirs: Vec<String> = Vec::new();
                for p in paths {
                    let target = if p.is_dir() {
                        Some(p)
                    } else {
                        p.parent().map(PathBuf::from)
                    };
                    if let Some(d) = target {
                        let clean = display_path(&d);
                        if !clean.is_empty() && !dirs.iter().any(|x| x.eq_ignore_ascii_case(&clean)) {
                            dirs.push(clean);
                        }
                    }
                }
                if !dirs.is_empty() {
                    if let Some(ref wv) = webview {
                        if let Ok(payload) = serde_json::to_string(&dirs) {
                            let js = format!(
                                "if (window.__reboundNativeDrop) window.__reboundNativeDrop({payload});"
                            );
                            let _ = wv.evaluate_script(&js);
                        }
                    }
                }
            }
            Event::UserEvent(UserEvent::SyncTray) => {
                let enabled = is_tray_enabled();
                if enabled && tray_holder.is_none() {
                    let lang = detect_ui_lang();
                    tray_holder = build_tray(&lang);
                } else if !enabled && tray_holder.is_some() {
                    tray_holder = None;
                    // Never leave the app stranded invisibly if hidden in tray when tray is disabled.
                    if !window.is_visible() {
                        restore_window_and_webview(
                            &window,
                            &mut webview,
                            &mut web_context,
                            &native_url,
                            port,
                            &proxy,
                        );
                    }
                }
            }
            Event::UserEvent(UserEvent::RefreshLang) => {
                if let Some(ref holder) = tray_holder {
                    let lang = detect_ui_lang();
                    holder.handles.refresh_lang(&lang);
                    let _ = holder.icon.set_tooltip(Some(format_tray_tooltip(&lang)));
                }
            }
            Event::UserEvent(UserEvent::QuitForUpdate) => {
                save_window_geometry(last_size.width, last_size.height, last_pos.x, last_pos.y);
                clear_native_ui_handler();
                tray_holder = None;
                webview = None;
                window.set_visible(false);
                forget_own_server();
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(UserEvent::QuitApp) => {
                let instances = list_running_instances();
                let has_sandbox =
                    read_box_state().is_some() || instances.iter().any(|i| i.sandbox);
                if has_sandbox || !instances.is_empty() {
                    let lang = detect_ui_lang();
                    let title = translate_ui_text(&lang, "nat.rs.close_all_title", &[]);
                    let msg = if has_sandbox {
                        translate_ui_text(
                            &lang,
                            "nat.rs.tray_quit_msg",
                            &[("instances", instances.len().to_string())],
                        )
                    } else {
                        translate_ui_text(
                            &lang,
                            "nat.rs.tray_quit_msg_nosandbox",
                            &[("instances", instances.len().to_string())],
                        )
                    };
                    if !confirm_yes_no(&title, &msg) {
                        return;
                    }
                }
                save_window_geometry(last_size.width, last_size.height, last_pos.x, last_pos.y);
                clear_native_ui_handler();
                tray_holder = None;
                webview = None;
                window.set_visible(false);
                if has_sandbox || !instances.is_empty() {
                    rt.block_on(shutdown_all_services());
                }
                forget_own_server();
                *control_flow = ControlFlow::Exit;
            }
            Event::WindowEvent { event, .. } => match event {
                WindowEvent::Focused(focused) => {
                    #[cfg(target_os = "windows")]
                    if let Some(ref wv) = webview {
                        set_webview_memory_low(wv, !focused || window.is_minimized());
                    }
                    let _ = focused;
                }
                WindowEvent::Resized(sz) => {
                    #[cfg(target_os = "windows")]
                    if let Some(ref wv) = webview {
                        if window.is_minimized() {
                            set_webview_memory_low(wv, true);
                        }
                    }
                    if !window.is_minimized() && is_valid_window_size(sz.width, sz.height) {
                        last_size = sz;
                    }
                }
                WindowEvent::Moved(pos) => {
                    if !window.is_minimized() && is_valid_window_position(pos.x, pos.y) {
                        last_pos = pos;
                    }
                }
                WindowEvent::CloseRequested => {
                    save_window_geometry(last_size.width, last_size.height, last_pos.x, last_pos.y);
                    if is_tray_enabled() && tray_holder.is_some() {
                        // On Windows, drop WebView2 completely while minimized to tray (0 MB browser RAM).
                        // On Linux/macOS, keep the native WebView attached and hide the window to avoid
                        // GTK vbox child conflicts when restoring from tray.
                        #[cfg(target_os = "windows")]
                        {
                            webview = None;
                        }
                        window.set_visible(false);
                    } else {
                        let lang = detect_ui_lang();
                        let instances = list_running_instances();
                        let has_sandbox =
                            read_box_state().is_some() || instances.iter().any(|i| i.sandbox);
                        let title = translate_ui_text(&lang, "nat.rs.close_all_title", &[]);
                        let msg = if has_sandbox {
                            translate_ui_text(
                                &lang,
                                "nat.rs.close_all_msg",
                                &[("instances", instances.len().to_string())],
                            )
                        } else if !instances.is_empty() {
                            translate_ui_text(
                                &lang,
                                "nat.rs.close_all_msg_nosandbox",
                                &[("instances", instances.len().to_string())],
                            )
                        } else {
                            translate_ui_text(&lang, "nat.rs.close_all_msg_idle", &[])
                        };
                        if !confirm_yes_no(&title, &msg) {
                            return;
                        }
                        clear_native_ui_handler();
                        tray_holder = None;
                        webview = None;
                        window.set_visible(false);
                        rt.block_on(shutdown_all_services());
                        forget_own_server();
                        *control_flow = ControlFlow::Exit;
                    }
                }
                _ => {}
            },
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_alerts_at_once_are_one_notification() {
        let alert = |t: &str, critical| (t.to_string(), "why".to_string(), critical);
        assert_eq!(one_notification("en", vec![]), None);
        assert_eq!(one_notification("en", vec![alert("A", false)]), Some(alert("A", false)));
        let (title, body, critical) = one_notification("en", vec![alert("A", false), alert("B", true), alert("C", false)]).unwrap();
        assert!(title.contains('3') && !title.contains("nat.rs") && critical, "{title}");
        assert_eq!(body, "A · B · C");
    }

    #[test]
    fn tray_icon_rgba_is_resized_to_32x32() {
        let (rgba, w, h) = decode_tray_icon_rgba().expect("embedded icon should decode");
        assert_eq!((w, h), (TRAY_ICON_SIZE, TRAY_ICON_SIZE));
        assert_eq!(rgba.len(), (TRAY_ICON_SIZE * TRAY_ICON_SIZE * 4) as usize);
    }

    #[test]
    fn window_geometry_rejects_windows_minimized_sentinel() {
        assert!(!is_valid_window_position(-32000, -32000));
        assert!(!is_valid_window_geometry(1320, 840, -32000, -32000));
        assert!(!is_valid_window_geometry(160, 28, 100, 100));
        assert!(is_valid_window_geometry(1320, 840, -1920, 100));
        assert!(is_valid_window_geometry(1320, 840, 80, 60));
    }

    #[test]
    fn local_ui_url_check_matches_only_local_origin() {
        assert!(is_local_ui_url("http://127.0.0.1:9494/?t=abc", 9494));
        assert!(is_local_ui_url("http://localhost:9494/studio", 9494));
        assert!(is_local_ui_url("http://[::1]:9494/studio", 9494));
        assert!(is_local_ui_url("about:blank", 9494));
        assert!(is_local_ui_url("blob:http://127.0.0.1:9494/123", 9494));
        assert!(is_local_ui_url("data:text/html,hi", 9494));
        assert!(!is_local_ui_url("https://example.com", 9494));
        assert!(!is_local_ui_url("http://127.0.0.1:9999/", 9494));
        assert!(!is_local_ui_url("http://127.0.0.1:94940/", 9494));
        assert!(!is_local_ui_url("http://localhost.evil.com:9494/", 9494));
    }

    #[test]
    fn navigation_policy_keeps_loopback_preview_iframes_in_webview_and_blocks_spam() {
        // Main UI origin
        assert_eq!(
            decide_navigation("http://127.0.0.1:9494/?t=abc&native=1", 9494),
            NavigationDecision::AllowInWebView
        );
        // Studio preview iframe on ephemeral loopback port (Linux WebKitGTK subframe policy)
        assert_eq!(
            decide_navigation("http://127.0.0.1:41823/secret123/index.html?_t=1", 9494),
            NavigationDecision::AllowInWebView
        );
        assert_eq!(
            decide_navigation("http://localhost:5173/app", 9494),
            NavigationDecision::AllowInWebView
        );
        assert_eq!(
            decide_navigation("http://[::1]:3000/", 9494),
            NavigationDecision::AllowInWebView
        );
        assert_eq!(decide_navigation("", 9494), NavigationDecision::AllowInWebView);
        assert_eq!(
            decide_navigation("about:blank", 9494),
            NavigationDecision::AllowInWebView
        );
        assert_eq!(
            decide_navigation("data:text/html,ok", 9494),
            NavigationDecision::AllowInWebView
        );

        // External HTTP/HTTPS URLs open in the external browser (including spoofed loopback domains)
        assert_eq!(
            decide_navigation("https://github.com/aznan-triks/rebound-mcp", 9494),
            NavigationDecision::OpenExternally
        );
        assert_eq!(
            decide_navigation("http://localhost.evil.com:9494/", 9494),
            NavigationDecision::OpenExternally
        );
        assert_eq!(
            decide_navigation("https://127.0.0.1@evil.com/", 9494),
            NavigationDecision::OpenExternally
        );

        // Non-HTTP(S) schemes must never spawn xdg-open / external browser
        assert_eq!(
            decide_navigation("file:///etc/passwd", 9494),
            NavigationDecision::DenySilently
        );
        assert_eq!(
            decide_navigation("not-a-valid-url", 9494),
            NavigationDecision::DenySilently
        );

        // ExternalOpenGuard deduplicates identical URLs and caps rapid bursts
        let mut guard = ExternalOpenGuard::default();
        let t0 = Instant::now();
        assert!(guard.allow_at("https://example.com/a", t0));
        assert!(!guard.allow_at("https://example.com/a", t0 + Duration::from_millis(500)));
        assert!(guard.allow_at("https://example.com/b", t0 + Duration::from_millis(200)));
        assert!(guard.allow_at("https://example.com/c", t0 + Duration::from_millis(400)));
        // 4th open within 5s burst window is suppressed
        assert!(!guard.allow_at("https://example.com/d", t0 + Duration::from_millis(600)));
        // Once the 5s window passes, opens are allowed again
        assert!(guard.allow_at("https://example.com/d", t0 + Duration::from_secs(6)));
        assert!(guard.allow_at("https://example.com/a", t0 + Duration::from_secs(6)));
    }
}
