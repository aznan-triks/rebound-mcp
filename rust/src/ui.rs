use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime};

use anyhow::Result;
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{header, HeaderMap, Method, StatusCode, Uri};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, post};
use axum::{Json, Router};
use chrono::Local;
use futures_util::StreamExt;
use serde_json::{json, Map, Value};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::process::Command;

use crate::config::{
    add_recent_project, config_file, easy_mcp_home, find_repo_root, load_config, load_json_object,
    load_or_create_token, load_permanent_instances, load_recent_projects, next_permanent_port,
    random_hex, save_permanent_instances, slugify_folder, supervisor_log_file, supervisor_state_file,
    ui_server_file, unique_slug, write_atomic, AdminRecord, PermanentInstance, APP_VERSION,
};
use crate::platform::{
    command_exists, copy_to_clipboard, detect_system_language, free_memory_gb, is_process_alive,
    network_fingerprint, open_app_window, open_file_in_editor, open_folder_in_explorer,
    pick_path_native,
};
use crate::sandbox::{start_sandbox, stop_sandbox};
use crate::security::safe_equal;
use crate::supervisor::{
    append_supervisor_log, decide_supervisor, ensure_startup_entry, load_supervisor_settings,
    parse_local_datetime, read_activity, read_box_state, read_keep_until,
};
use crate::tunnel::{
    bounce_tailscale_connection, cleanup_stale_funnel_lock, cycle_funnel_path, ensure_funnel_path,
    ensure_tailscale_running, parse_funnel_routes, probe_http_client_for_host,
    probe_public_funnel_route, probe_root_well_known_status, query_root_funnel_proxy,
    remove_funnel_path, remove_funnel_root_route, remove_funnel_root_route_detailed,
    resolve_public_funnel_ip, tailscale_bin,
    tailscale_dns_name, tailscale_snapshot, wait_for_tailscale_ready, RootWellKnownProbe,
};
use crate::updater::{
    apply_rollback_and_relaunch, check_for_update_with_prefs, enrich_update_info,
    finalize_swap_and_relaunch, load_cached_update, load_update_prefs, save_relaunch_state,
    save_update_prefs, stage_update, take_relaunch_state, verify_rollback_backup, UpdateInfo,
    UpdateProgress, UpdateRelaunchState,
};

// Embedded HTML/CSS/JS/JSON assets (overridden by live files in `interface/` when present on disk)
const EMBED_INDEX_HTML: &[u8] = include_bytes!("../../interface/index.html");
const EMBED_APP_JS: &[u8] = include_bytes!("../../interface/app.js");
const EMBED_MOD_INTEGRATE_JS: &[u8] = include_bytes!("../../interface/modules/integrate.js");
const EMBED_MOD_STARTUP_JS: &[u8] = include_bytes!("../../interface/modules/startup.js");
const EMBED_MOD_BROWSER_JS: &[u8] = include_bytes!("../../interface/modules/browser.js");
const EMBED_EMBED_JS: &[u8] = include_bytes!("../../interface/embed.js");
const EMBED_SCENE_JS: &[u8] = include_bytes!("../../interface/scene-logique.js");
const EMBED_APP_CSS: &[u8] = include_bytes!("../../interface/app.css");
const EMBED_THEMES_CSS: &[u8] = include_bytes!("../../interface/themes.css");
const EMBED_TEXTES_JSON: &[u8] = include_bytes!("../../interface/textes.json");
const EMBED_ICONE_PNG: &[u8] = include_bytes!("../../interface/icone.png");
const EMBED_ICONE_SVG: &[u8] = include_bytes!("../../interface/icone.svg");
const EMBED_FAVICON_ICO: &[u8] = include_bytes!("../icone.ico");
const EMBED_THEMES_JSON: &[u8] = include_bytes!("../../reglages/themes.json");

#[derive(Debug, Default)]
struct OpState {
    name: String,
    running: bool,
    last_error: bool,
    msg_n: u64,
    msg_text: String,
    msg_err: bool,
}

impl OpState {
    fn set_msg(&mut self, text: String, err: bool) {
        self.msg_n += 1;
        self.msg_text = text;
        self.msg_err = err;
    }
}

#[derive(Debug)]
struct PickerJob {
    done: bool,
    path: String,
}

#[derive(Clone)]
struct CachedAsset {
    mtime: Option<SystemTime>,
    bytes: Bytes,
}

#[derive(Clone, Default)]
struct InitialConfigSnapshot {
    easy_bytes: Option<Vec<u8>>,
    bac_bytes: Option<Vec<u8>>,
}

#[derive(Clone)]
struct UiState {
    port: u16,
    bind_host: String,
    token: String,
    ext_token: String,
    cli_allowed_hosts: Vec<String>,
    cli_embed_origins: Vec<String>,
    cli_cors_origins: Vec<String>,
    repo_root: PathBuf,
    textes: Arc<Value>,
    startup: Arc<RwLock<Startup>>,
    themes: Arc<Vec<Value>>,
    prefs: Arc<RwLock<Map<String, Value>>>,
    assets: Arc<Mutex<HashMap<&'static str, CachedAsset>>>,
    op: Arc<Mutex<OpState>>,
    pickers: Arc<Mutex<HashMap<String, PickerJob>>>,
    films: Arc<Mutex<HashMap<String, RecordingMeta>>>,
    funnel_host: Arc<RwLock<String>>,
    funnel_routes: Arc<RwLock<Vec<(u16, String, u16)>>>,
    funnel_repair_failures: Arc<RwLock<HashMap<String, u32>>>,
    perm_started_at: Arc<Mutex<HashMap<u16, Instant>>>,
    update_info: Arc<RwLock<UpdateInfo>>,
    update_progress: Arc<RwLock<UpdateProgress>>,
    just_updated_from: Arc<RwLock<String>>,
    instances_cache: Arc<Mutex<Option<(Instant, Vec<AdminRecord>)>>>,
    env_cache: Arc<tokio::sync::RwLock<Option<(Instant, crate::sandbox::EnvDetection)>>>,
    has_ffmpeg: bool,
    aistudio: crate::aistudio::AiStudioManager,
    shutdown_notify: Arc<tokio::sync::Notify>,
    http_client: reqwest::Client,
    network_online: Arc<AtomicBool>,
    tailscale_recovering: Arc<AtomicBool>,
    network_status_note: Arc<RwLock<String>>,
    force_network_check: Arc<tokio::sync::Notify>,
    root_route_blocked_target: Arc<RwLock<String>>,
    root_route_fail_streak: Arc<Mutex<(String, u8)>>,
    initial_config_snapshot: Arc<InitialConfigSnapshot>,
}

/// Answer to a setting that could not be written; never "saved" when it is not.
fn save_failed(e: impl std::fmt::Display) -> Response {
    let e = e.to_string();
    Json(json!({ "ok": false, "message": e, "erreurs": [e] })).into_response()
}

impl UiState {
    fn mark_perm_started(&self, port: u16) {
        self.perm_started_at.lock().unwrap().insert(port, Instant::now());
    }

    fn clear_perm_started(&self, port: u16) {
        self.perm_started_at.lock().unwrap().remove(&port);
    }

    fn ui_prefs_path() -> PathBuf {
        easy_mcp_home().join("interface.json")
    }

    fn get_ui_prefs(&self) -> Map<String, Value> {
        self.prefs.read().unwrap().clone()
    }

    fn set_ui_pref(&self, key: &str, val: Value) -> anyhow::Result<()> {
        let mut patch = Map::new();
        patch.insert(key.to_string(), val);
        self.set_ui_prefs_batch(patch)
    }

    fn set_ui_prefs_batch(&self, patch: Map<String, Value>) -> anyhow::Result<()> {
        if patch.is_empty() {
            return Ok(());
        }
        // Written before the lock is given back: of two saves at the same time, the last one is the one on disk.
        let mut w = self.prefs.write().unwrap();
        for (k, v) in patch {
            if v.is_null() {
                w.remove(&k);
            } else {
                w.insert(k, v);
            }
        }
        write_atomic(&Self::ui_prefs_path(), &serde_json::to_vec_pretty(&*w)?, false)
    }

    fn current_lang(&self) -> String {
        if let Some(l) = self.prefs.read().unwrap().get("langue").and_then(|v| v.as_str()) {
            if l == "fr" || l == "en" {
                return l.to_string();
            }
        }
        detect_system_language().to_string()
    }

    fn t(&self, key: &str, vars: &[(&str, String)]) -> String {
        let lang = self.current_lang();
        let raw = self
            .textes
            .get(&lang)
            .and_then(|d| d.get(key))
            .or_else(|| self.textes.get("en").and_then(|d| d.get(key)))
            .and_then(|v| v.as_str())
            .unwrap_or(key);
        let mut s = raw.to_string();
        for (k, v) in vars {
            s = s.replace(&format!("{{{k}}}"), v);
        }
        s
    }

    fn load_asset(&self, name: &'static str, fallback: &'static [u8]) -> Bytes {
        let disk = self.repo_root.join("interface").join(name);
        let cur_mtime = fs::metadata(&disk).and_then(|m| m.modified()).ok();
        let mut cache = self.assets.lock().unwrap();
        if let Some(entry) = cache.get(name) {
            if entry.mtime == cur_mtime {
                return entry.bytes.clone();
            }
        }
        let bytes = match cur_mtime {
            Some(_) => fs::read(&disk)
                .map(Bytes::from)
                .unwrap_or_else(|_| Bytes::from_static(fallback)),
            None => Bytes::from_static(fallback),
        };
        cache.insert(
            name,
            CachedAsset {
                mtime: cur_mtime,
                bytes: bytes.clone(),
            },
        );
        bytes
    }

    fn list_instances(&self) -> Vec<AdminRecord> {
        let now = Instant::now();
        {
            let guard = self.instances_cache.lock().unwrap();
            if let Some((ts, cached)) = guard.as_ref() {
                if now.duration_since(*ts) < Duration::from_millis(900) {
                    return cached.clone();
                }
            }
        }
        let fresh = list_running_instances();
        *self.instances_cache.lock().unwrap() = Some((now, fresh.clone()));
        fresh
    }

    fn invalidate_instances_cache(&self) {
        *self.instances_cache.lock().unwrap() = None;
    }

    /// Running instance on `target_port`; 0 means the first one. A stopped target never falls back to
    /// another project: writes, commands and security settings go through here.
    fn pick_instance(&self, target_port: u16) -> Option<AdminRecord> {
        if target_port == 0 {
            return self.list_instances().into_iter().next();
        }
        let find = || self.list_instances().into_iter().find(|r| r.port == target_port);
        find().or_else(|| {
            self.invalidate_instances_cache();
            find()
        })
    }

    async fn call_mcp_admin(
        &self,
        route: &str,
        body: Option<Value>,
        target_port: u16,
    ) -> Result<Option<Value>> {
        let Some(inst) = self.pick_instance(target_port) else {
            return Ok(None);
        };
        let url = format!("http://127.0.0.1:{}/api/{route}", inst.port);
        let req = match body {
            Some(b) => self
                .http_client
                .post(&url)
                .header("X-Easy-Mcp-Admin", &inst.admin)
                .json(&b),
            None => self
                .http_client
                .get(&url)
                .header("X-Easy-Mcp-Admin", &inst.admin),
        };
        let resp = req.timeout(Duration::from_secs(5)).send().await?;
        let val: Value = resp.json().await?;
        Ok(Some(val))
    }
}

const WINDOW_CHECK_SECS: u64 = 10;
const NO_WINDOW_EXIT_SECS: u64 = 45;

pub use crate::supervisor::list_running_instances;

fn ask_title_key(reason: &str) -> &'static str {
    match reason {
        "approval" => "nat.rs.notif_ask_approval_title",
        "account_suspended" => "nat.rs.notif_risk_suspended_title",
        "captcha_challenge" => "nat.rs.notif_risk_captcha_title",
        "unusual_activity" => "nat.rs.notif_risk_unusual_title",
        "safe_escalation" => "nat.rs.notif_risk_safe_title",
        _ => "nat.rs.notif_ask_title",
    }
}

pub fn translate_ui_text(lang: &str, key: &str, vars: &[(&str, String)]) -> String {
    static TEXTES_CACHE: OnceLock<Value> = OnceLock::new();
    let textes = TEXTES_CACHE
        .get_or_init(|| serde_json::from_slice(EMBED_TEXTES_JSON).unwrap_or_else(|_| json!({})));
    let mut s = textes
        .get(lang)
        .and_then(|m| m.get(key))
        .and_then(|v| v.as_str())
        .or_else(|| textes.get("en").and_then(|m| m.get(key)).and_then(|v| v.as_str()))
        .unwrap_or(key)
        .to_string();
    for (k, v) in vars {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

mod startup;
pub(crate) use startup::saved_theme_background;
use startup::*;

mod launch;
pub use launch::forget_own_server;
use launch::*;

mod tray_alerts;
pub use tray_alerts::*;

#[derive(Debug, Clone, Default)]
pub struct UiServerOptions {
    pub no_browser: bool,
    pub port: Option<u16>,
    pub host: Option<String>,
    pub allowed_hosts: Option<String>,
    pub embed_origins: Option<String>,
    pub cors_origins: Option<String>,
}

pub async fn run_ui_server(no_browser: bool) -> Result<()> {
    run_ui_server_with_options(UiServerOptions {
        no_browser,
        ..Default::default()
    })
    .await
}

pub async fn run_ui_server_with_options(opts: UiServerOptions) -> Result<()> {
    run_ui_server_inner(opts, None).await
}

pub async fn start_ui_backend_bg_with_options(opts: UiServerOptions) -> Result<UiBackendStart> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let mut bg_opts = opts;
        bg_opts.no_browser = true;
        let _ = run_ui_server_inner(bg_opts, Some(tx)).await;
    });
    rx.await
        .map_err(|_| anyhow::anyhow!("UI backend failed to start"))
}

async fn run_ui_server_inner(
    opts: UiServerOptions,
    ready_tx: Option<tokio::sync::oneshot::Sender<UiBackendStart>>,
) -> Result<()> {
    let no_browser = opts.no_browser;
    let srv_file = ui_server_file();
    #[cfg(target_os = "windows")]
    crate::platform::has_private_console();
    // Single-instance check: one Rebound, one window.
    // Native start: the window is ours to open, so this never goes through a web browser.
    let starting = if let Some(tx) = ready_tx {
        let lock = launch_lock().await;
        let say_wait = || {
            let lang = crate::native_ui::detect_ui_lang();
            let text = |key| translate_ui_text(&lang, key, &[]);
            crate::platform::send_os_notification("rebound-mcp", &text("nat.rs.wait_closing"));
        };
        let found = match find_running(&srv_file, Some(&PATIENCE), say_wait).await {
            Running::No => None,
            Running::Shown { .. } => Some(UiBackendStart::AlreadyRunning),
            Running::WithoutWindow { port, token } => Some(UiBackendStart::Started { port, token }),
        };
        if let Some(found) = found {
            let _ = tx.send(found);
            return Ok(());
        }
        set_window_stage(WindowStage::Starting);
        Some((tx, lock))
    } else {
        // Browser start: `--web` shows the page in the browser, `--no-browser` prints its address.
        match find_running(&srv_file, None, || {}).await {
            Running::No => {}
            running @ (Running::Shown { .. } | Running::WithoutWindow { .. }) => {
                let shown = matches!(running, Running::Shown { .. });
                if let Running::Shown { port, token } | Running::WithoutWindow { port, token } = running {
                    let url = format!("http://127.0.0.1:{port}/?t={token}");
                    if no_browser {
                        println!("{url}");
                    } else if !shown {
                        open_app_window(&url, None, None);
                    }
                }
                return Ok(());
            }
        }
        None
    };
    let _ = fs::remove_file(&srv_file);

    let init_cfg = load_config();
    let cfg_ui = init_cfg.get("ui").and_then(|v| v.as_object());
    let bind_host = opts
        .host
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| cfg_ui.and_then(|u| u.get("host")).and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or("127.0.0.1")
        .to_string();
    let explicit_cli_port = opts.port.is_some();
    let wanted_port = opts
        .port
        .or_else(|| cfg_ui.and_then(|u| u.get("port")).and_then(|v| v.as_u64()).map(|n| n as u16))
        .filter(|p| explicit_cli_port || *p > 0)
        .or_else(crate::config::last_ui_port)
        .unwrap_or(0);
    let listener = match TcpListener::bind((bind_host.as_str(), wanted_port)).await {
        Ok(l) => l,
        Err(e) if !explicit_cli_port && (wanted_port != 0 || bind_host != "127.0.0.1") => {
            append_supervisor_log(&format!(
                "UI bind {bind_host}:{wanted_port} failed ({e}); falling back to 127.0.0.1:0"
            ));
            TcpListener::bind("127.0.0.1:0").await?
        }
        Err(e) => return Err(e.into()),
    };
    let port = listener.local_addr()?.port();
    if !explicit_cli_port {
        crate::config::remember_ui_port(port);
    }
    let actual_bind_host = listener.local_addr()?.ip().to_string();
    let cli_allowed_hosts = opts.allowed_hosts.as_deref().map(split_origin_list).unwrap_or_default();
    let cli_embed_origins = opts.embed_origins.as_deref().map(split_origin_list).unwrap_or_default();
    let cli_cors_origins = opts.cors_origins.as_deref().map(split_origin_list).unwrap_or_default();
    let token = random_hex(24);
    let repo_root = find_repo_root();

    let textes_bytes = fs::read(repo_root.join("interface").join("textes.json"))
        .unwrap_or_else(|_| EMBED_TEXTES_JSON.to_vec());
    let textes: Value = serde_json::from_slice(&textes_bytes).unwrap_or_else(|_| json!({}));

    let themes_bytes = fs::read(repo_root.join("reglages").join("themes.json"))
        .unwrap_or_else(|_| EMBED_THEMES_JSON.to_vec());
    let themes_val: Value = serde_json::from_slice(&themes_bytes).unwrap_or_else(|_| json!({}));
    let themes = themes_val
        .get("themes")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let http_client = reqwest::Client::builder()
        .pool_idle_timeout(Duration::from_secs(30))
        .pool_max_idle_per_host(2)
        .tcp_nodelay(true)
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    let relaunch_state = take_relaunch_state();
    let just_updated_from_val = relaunch_state
        .as_ref()
        .filter(|rs| !rs.from_version.is_empty() && rs.from_version != APP_VERSION)
        .map(|rs| rs.from_version.clone())
        .unwrap_or_default();
    let mut initial_update = load_cached_update().unwrap_or_else(|| UpdateInfo {
        current_version: APP_VERSION.to_string(),
        ..Default::default()
    });
    enrich_update_info(&mut initial_update, &just_updated_from_val);
    let stop = Arc::new(tokio::sync::Notify::new());

    let ext_token = crate::config::load_or_create_ext_token();
    let state = UiState {
        port,
        bind_host: actual_bind_host,
        token: token.clone(),
        ext_token: ext_token.clone(),
        cli_allowed_hosts,
        cli_embed_origins,
        cli_cors_origins,
        repo_root,
        textes: Arc::new(textes),
        startup: Arc::new(RwLock::new(Startup::default())),
        themes: Arc::new(themes),
        prefs: Arc::new(RwLock::new(load_json_object(&UiState::ui_prefs_path()))),
        assets: Arc::new(Mutex::new(HashMap::new())),
        op: Arc::new(Mutex::new(OpState::default())),
        pickers: Arc::new(Mutex::new(HashMap::new())),
        films: Arc::new(Mutex::new(load_recordings_from_disk(&recordings_root()))),
        funnel_host: Arc::new(RwLock::new(String::new())),
        funnel_routes: Arc::new(RwLock::new(Vec::new())),
        funnel_repair_failures: Arc::new(RwLock::new(HashMap::new())),
        perm_started_at: Arc::new(Mutex::new(HashMap::new())),
        update_info: Arc::new(RwLock::new(initial_update)),
        update_progress: Arc::new(RwLock::new(UpdateProgress::default())),
        just_updated_from: Arc::new(RwLock::new(just_updated_from_val)),
        instances_cache: Arc::new(Mutex::new(None)),
        env_cache: Arc::new(tokio::sync::RwLock::new(None)),
        has_ffmpeg: command_exists("ffmpeg") && command_exists("ffprobe"),
        aistudio: crate::aistudio::AiStudioManager::default(),
        shutdown_notify: stop.clone(),
        http_client,
        network_online: Arc::new(AtomicBool::new(network_fingerprint().0)),
        tailscale_recovering: Arc::new(AtomicBool::new(false)),
        network_status_note: Arc::new(RwLock::new(String::new())),
        force_network_check: Arc::new(tokio::sync::Notify::new()),
        root_route_blocked_target: Arc::new(RwLock::new(String::new())),
        root_route_fail_streak: Arc::new(Mutex::new((String::new(), 0))),
        initial_config_snapshot: Arc::new(InitialConfigSnapshot {
            easy_bytes: fs::read(config_file()).ok(),
            bac_bytes: fs::read(crate::config::sandbox_config_file()).ok(),
        }),
    };

    // Periodic ETag-aware update check & optional background pre-staging.
    {
        let st = state.clone();
        tokio::spawn(async move {
            let mut first = true;
            loop {
                let prefs = load_update_prefs();
                if prefs.auto_check && prefs.check_interval_hours > 0 && std::env::var_os("EASY_MCP_NO_UPDATE_CHECK").is_none() {
                    let mut info = check_for_update_with_prefs(&st.http_client, false, &prefs).await;
                    let juf = st.just_updated_from.read().unwrap().clone();
                    enrich_update_info(&mut info, &juf);
                    let should_stage = prefs.auto_download
                        && info.update_available
                        && info.can_self_update
                        && info.staged_version != info.latest_version
                        && !st.update_progress.read().unwrap().active;
                    *st.update_info.write().unwrap() = info.clone();
                    if should_stage {
                        let res = stage_update(&st.http_client, &info, None).await;
                        if res.is_ok() {
                            let mut cur = st.update_info.write().unwrap();
                            enrich_update_info(&mut cur, &juf);
                        }
                    }
                } else if first {
                    let juf = st.just_updated_from.read().unwrap().clone();
                    let mut cur = st.update_info.write().unwrap();
                    enrich_update_info(&mut cur, &juf);
                }
                first = false;
                let sleep_secs = (prefs.check_interval_hours.max(1) as u64) * 3600;
                tokio::time::sleep(Duration::from_secs(sleep_secs.min(86_400))).await;
            }
        });
    }
    let _ = crate::aistudio::sync_unpacked_extension_dir();
    crate::aistudio::sync_extension_bridge_config(port, &ext_token, &state.repo_root);
    {
        let st_ask = state.clone();
        crate::aistudio::set_ask_notifier(move |ev| {
            let title = st_ask.t(ask_title_key(&ev.reason), &[("source", ev.source.clone())]);
            let body = if !ev.chat_title.is_empty() && !ev.snippet.is_empty() {
                format!("{} — {}", ev.chat_title, ev.snippet)
            } else if !ev.snippet.is_empty() {
                ev.snippet.clone()
            } else if !ev.chat_title.is_empty() {
                let fallback_key = if ev.reason == "approval" {
                    "nat.rs.notif_ask_approval_body"
                } else {
                    "nat.rs.notif_ask_body"
                };
                format!("{} — {}", ev.chat_title, st_ask.t(fallback_key, &[]))
            } else {
                let fallback_key = if ev.reason == "approval" {
                    "nat.rs.notif_ask_approval_body"
                } else {
                    "nat.rs.notif_ask_body"
                };
                st_ask.t(fallback_key, &[])
            };
            crate::platform::record_notice(&title, &body, "", &ev.chat_title);
            let native = notify_native_ui(NativeUiCommand::NotifyAttention {
                title: title.clone(),
                body: body.clone(),
                critical: true,
                force: true,
            });
            if !native && (!title.is_empty() || !body.is_empty()) {
                crate::platform::send_os_notification(&title, &body);
            }
        });
    }
    state.aistudio.start_persistent_background();

    // Clean up stale lock/admin files, optionally refresh Tailscale on launch, autostart permanent folders,
    // and repair missing or stale Funnel path routes (including after OS sleep/hibernation).
    {
        let st = state.clone();
        tokio::spawn(async move {
            cleanup_stale_funnel_lock();
            let perms_at_boot = load_permanent_instances();
            let has_funnel_perm = perms_at_boot
                .iter()
                .any(|inst| effective_tunnel_mode_for_folder(&inst.folder) == "funnel");
            let mut bounced_on_launch = false;
            let relaunch_ids: std::collections::HashSet<String> = relaunch_state
                .map(|rs| rs.restarted_perm_ids.into_iter().collect())
                .unwrap_or_default();
            let wanted =
                |inst: &PermanentInstance| (inst.autostart || relaunch_ids.contains(&inst.id)) && Path::new(&inst.folder).is_dir();
            st.note_startup(|s| {
                s.begun = Some(Instant::now());
                s.total = perms_at_boot.iter().filter(|i| wanted(i)).count();
                s.tunnel = if has_funnel_perm { "waiting" } else { "off" };
            });

            if has_funnel_perm {
                let allow_bounce = tailscale_refresh_on_launch_enabled()
                    && std::env::var("EASY_MCP_NO_TS_BOUNCE").is_err();
                if allow_bounce {
                    append_supervisor_log("Refreshing Tailscale connection on launch (tailscaleRefreshOnLaunch=true)");
                    match bounce_tailscale_connection().await {
                        Ok(Some(dns)) => {
                            *st.funnel_host.write().unwrap() = dns;
                            bounced_on_launch = true;
                            append_supervisor_log("Tailscale connection refreshed cleanly on launch");
                        }
                        Ok(None) => {
                            if let Some(dns) = tailscale_dns_name().await {
                                *st.funnel_host.write().unwrap() = dns;
                            }
                        }
                        Err(e) => {
                            append_supervisor_log(&format!(
                                "Tailscale launch refresh skipped ({e}); falling back to Funnel route refresh"
                            ));
                            if let Some(dns) = wait_for_tailscale_ready(Duration::from_secs(15)).await {
                                *st.funnel_host.write().unwrap() = dns;
                            }
                        }
                    }
                } else if let Some(dns) = wait_for_tailscale_ready(Duration::from_secs(15)).await {
                    *st.funnel_host.write().unwrap() = dns;
                }
            } else if let Some(dns) = tailscale_dns_name().await {
                *st.funnel_host.write().unwrap() = dns;
            }

            refresh_funnel_routes(&st).await;
            if has_funnel_perm {
                let found = !st.funnel_host.read().unwrap().is_empty();
                st.note_startup(|s| s.tunnel = if found { "ready" } else { "failed" });
            }
            let running = st.list_instances();
            let mut spawned_any = false;
            for inst in perms_at_boot {
                let counted = wanted(&inst);
                if counted {
                    let name = Path::new(&inst.folder).file_name().map(|n| n.to_string_lossy().into_owned());
                    st.note_startup(|s| s.current = name.unwrap_or_default());
                }
                let mut ok = true;
                let uses_funnel = effective_tunnel_mode_for_folder(&inst.folder) == "funnel";
                if running.iter().any(|r| runs_here(r, &inst)) {
                    if uses_funnel {
                        let has_route = {
                            let routes = st.funnel_routes.read().unwrap();
                            routes.iter().any(|(_, mount, lp)| {
                                *lp == inst.port && mount == &format!("/{}", inst.slug)
                            })
                        };
                        if !has_route || bounced_on_launch || tailscale_refresh_on_launch_enabled() {
                            let _ = cycle_funnel_path(inst.port, &inst.slug).await;
                        }
                    }
                } else if counted {
                    ok = start_permanent_instance(&st, &inst).await.is_ok();
                    spawned_any |= ok;
                }
                if counted {
                    st.note_startup(|s| if ok { s.ready += 1 } else { s.failed += 1 });
                }
            }
            st.note_startup(|s| {
                s.current.clear();
                s.done = true;
            });
            let mut repair_tracker = FunnelRepairTracker::default();
            if spawned_any {
                tokio::time::sleep(Duration::from_secs(4)).await;
                auto_repair_permanent_funnel_routes(&st, &mut repair_tracker).await;
            } else {
                refresh_funnel_routes(&st).await;
            }
            check_root_funnel_conflict(&st, None).await;
            let (init_online, mut last_net_fp) = network_fingerprint();
            let mut last_net_online = init_online;
            st.network_online.store(init_online, Ordering::Relaxed);
            if !init_online {
                *st.network_status_note.write().unwrap() = "offline".to_string();
            }
            let mut last_auto_repair: Option<Instant> = None;
            let mut last_public_probe: Option<Instant> = Some(Instant::now());
            loop {
                // Measured around the 5 s pause only: a long repair is not a wake-up.
                let pause_start = SystemTime::now();
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                    _ = st.force_network_check.notified() => {
                        last_public_probe = None;
                    }
                }
                let woke_from_sleep = pause_start.elapsed().is_ok_and(|d| d > Duration::from_secs(45));

                let (net_online, net_fp) = network_fingerprint();
                if !net_online {
                    if last_net_online {
                        append_supervisor_log("Network connectivity lost (offline)");
                    }
                    last_net_online = false;
                    last_net_fp = net_fp;
                    st.network_online.store(false, Ordering::Relaxed);
                    *st.network_status_note.write().unwrap() = "offline".to_string();
                    continue;
                }

                let net_changed = !last_net_online || net_fp != last_net_fp;
                if net_changed || woke_from_sleep {
                    let reason = if woke_from_sleep && net_changed {
                        "System wake-up and network switch"
                    } else if woke_from_sleep {
                        "System wake-up"
                    } else if !last_net_online {
                        "Network connectivity restored"
                    } else {
                        "Network interface/IP change"
                    };
                    // Allow DHCP / mobile hotspot / VPN routes to stabilize before bouncing tunnels.
                    if net_changed {
                        tokio::time::sleep(Duration::from_millis(2500)).await;
                    }
                    let (stable_online, stable_fp) = network_fingerprint();
                    last_net_online = stable_online;
                    last_net_fp = stable_fp;
                    st.network_online.store(stable_online, Ordering::Relaxed);
                    if !stable_online {
                        *st.network_status_note.write().unwrap() = "offline".to_string();
                        continue;
                    }
                    *st.network_status_note.write().unwrap() = String::new();
                    append_supervisor_log(&format!(
                        "{reason} detected ({}): resetting backoff and refreshing active tunnels",
                        last_net_fp
                    ));
                    repair_tracker.entries.clear();
                    st.funnel_repair_failures.write().unwrap().clear();

                    if std::env::var("EASY_MCP_NO_TS_BOUNCE").is_err() {
                        let should_refresh_ts = !woke_from_sleep
                            || tailscale_refresh_on_launch_enabled();
                        if should_refresh_ts && has_any_active_funnel(&st) {
                            let _ = reconnect_tailscale_and_routes(&st).await;
                        }
                        if has_any_active_cloudflare(&st) {
                            let _ = refresh_cloudflare_instances(&st).await;
                        }
                    }
                    last_public_probe = None;
                } else {
                    st.network_online.store(true, Ordering::Relaxed);
                    let cur_note = st.network_status_note.read().unwrap().clone();
                    if cur_note == "offline" {
                        *st.network_status_note.write().unwrap() = String::new();
                    }
                }

                let repair_interval = if st.funnel_repair_failures.read().unwrap().is_empty() {
                    Duration::from_secs(30)
                } else {
                    Duration::from_secs(10)
                };
                if last_auto_repair.is_none_or(|t| t.elapsed() >= repair_interval) {
                    last_auto_repair = Some(Instant::now());
                    auto_repair_permanent_funnel_routes(&st, &mut repair_tracker).await;
                }

                if last_public_probe.is_none_or(|t| t.elapsed() >= Duration::from_secs(45)) {
                    last_public_probe = Some(Instant::now());
                    verify_and_heal_public_funnel_gateway(&st, &mut repair_tracker).await;
                }
            }
        });
    }

    let info = json!({ "pid": std::process::id(), "port": port, "token": token });
    let _ = write_atomic(&srv_file, serde_json::to_string(&info)?.as_bytes(), false);
    append_supervisor_log(&format!("Rust web UI listening on port {port}"));

    let url = format!("http://127.0.0.1:{port}/?t={token}");
    if let Some((tx, _lock)) = starting {
        let _ = tx.send(UiBackendStart::Started {
            port,
            token: token.clone(),
        });
    } else if no_browser {
        println!("{url}");
    } else {
        let prefs = state.get_ui_prefs();
        let (size, pos) = prefs
            .get("fenetre")
            .and_then(|v| v.as_object())
            .map(|f| {
                let w = f.get("largeur").and_then(|x| x.as_i64()).unwrap_or(980) as i32;
                let h = f.get("hauteur").and_then(|x| x.as_i64()).unwrap_or(1000) as i32;
                let x = f.get("x").and_then(|x| x.as_i64()).map(|n| n as i32);
                let y = f.get("y").and_then(|x| x.as_i64()).map(|n| n as i32);
                (Some((w, h)), x.zip(y))
            })
            .unwrap_or((None, None));
        open_app_window(&url, size, pos);
    }

    let repo_root_cleanup = state.repo_root.clone();
    let app = Router::new()
        .route(
            "/api/film",
            post(handle_ui_film_upload).layer(DefaultBodyLimit::disable()),
        )
        .fallback(any(handle_ui_request).layer(DefaultBodyLimit::max(16 * 1024 * 1024)))
        .with_state(state);

    // The idle countdown shown for the sandbox is only true if something carries it out.
    tokio::spawn(async {
        if let Err(e) = crate::supervisor::run_supervisor_loop().await {
            crate::debug_log::error("supervisor", e.to_string());
        }
    });

    // The console is hidden when launched from the shortcut, so the window is the only way to quit:
    // stop once no visible window titled like the page exists (same rule as interface/serveur.ps1).
    if !no_browser {
        let title = page_title();
        let s = stop.clone();
        tokio::spawn(async move {
            let mut seen = std::time::Instant::now();
            loop {
                tokio::time::sleep(Duration::from_secs(WINDOW_CHECK_SECS)).await;
                if crate::platform::visible_window_starts_with(&title) {
                    seen = std::time::Instant::now();
                } else if seen.elapsed() > Duration::from_secs(NO_WINDOW_EXIT_SECS) {
                    append_supervisor_log("Rust web UI stopped (window closed)");
                    s.notify_one();
                    break;
                }
            }
        });
    }

    let srv_file_cleanup = srv_file.clone();
    let repo_root_shutdown = repo_root_cleanup.clone();
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = stop.notified() => {}
            }
            let _ = fs::remove_file(&srv_file_cleanup);
            crate::aistudio::clear_extension_bridge_config(&repo_root_shutdown);
        })
        .await?;

    let _ = fs::remove_file(&srv_file);
    crate::aistudio::clear_extension_bridge_config(&repo_root_cleanup);
    Ok(())
}

mod browser_tabs;
use browser_tabs::*;
mod browser_view;
use browser_view::*;

mod funnel_health;
use funnel_health::*;

mod security_http;
use security_http::*;

fn is_extension_origin(origin: &str) -> bool {
    let low = origin.trim().to_ascii_lowercase();
    (low.starts_with("chrome-extension://") || low.starts_with("moz-extension://"))
        && !low.contains('\r')
        && !low.contains('\n')
}

fn is_supported_ai_site_origin(origin: &str) -> bool {
    let low = origin.trim().to_ascii_lowercase();
    matches!(
        low.as_str(),
        "https://aistudio.google.com"
            | "https://gemini.google.com"
            | "https://claude.ai"
            | "https://chat.deepseek.com"
            | "https://chat.qwen.ai"
            | "https://chatgpt.com"
    )
}

fn is_allowed_bridge_origin(origin: &str) -> bool {
    is_extension_origin(origin) || is_supported_ai_site_origin(origin)
}

struct ExtStreamGuard {
    mgr: crate::aistudio::AiStudioManager,
    client_id: String,
    stream_id: u64,
}

impl Drop for ExtStreamGuard {
    fn drop(&mut self) {
        self.mgr
            .unregister_extension_stream(&self.client_id, self.stream_id);
    }
}

async fn handle_ui_extension_bridge(
    state: &UiState,
    path: &str,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
    req_origin: Option<&str>,
    embed_origins: &str,
    body: &Bytes,
) -> Response {
    if let Some(o) = req_origin {
        if !is_allowed_bridge_origin(o) {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "ok": false, "error": "extension or supported AI site origin required" })),
            )
                .into_response();
        }
    }
    let ext_tok = headers
        .get("x-ext-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if ext_tok.is_empty() || !safe_equal(ext_tok, &state.ext_token) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "ok": false, "error": "invalid extension token" })),
        )
            .into_response();
    }
    if path == "/api/ext/events" {
        let client_id = query
            .get("clientId")
            .map(String::as_str)
            .unwrap_or("default")
            .trim()
            .chars()
            .take(64)
            .collect::<String>();
        let client_id = if client_id.is_empty() { "default".to_string() } else { client_id };
        let browser = query
            .get("browser")
            .map(String::as_str)
            .unwrap_or("Chrome")
            .trim()
            .to_string();
        let version = query
            .get("version")
            .map(String::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let (stream_id, rx) = state
            .aistudio
            .register_extension_stream(&client_id, &browser, &version);
        let guard = ExtStreamGuard {
            mgr: state.aistudio.clone(),
            client_id: client_id.clone(),
            stream_id,
        };
        let stream = futures_util::stream::unfold(
            (rx, guard, true, tokio::time::interval(Duration::from_secs(3))),
            |(mut rx, guard, first, mut tick)| async move {
                if first {
                    tick.tick().await;
                    let init_payload = json!({
                        "ok": true,
                        "clientId": guard.client_id,
                        "streamId": guard.stream_id,
                        "bridgeVersion": APP_VERSION,
                    });
                    let ev = Event::default().event("ready").data(init_payload.to_string());
                    return Some((Ok::<Event, std::convert::Infallible>(ev), (rx, guard, false, tick)));
                }
                tokio::select! {
                    maybe_cmd = rx.recv() => {
                        match maybe_cmd {
                            Some(cmd) => {
                                guard.mgr.touch_extension_stream(&guard.client_id, guard.stream_id);
                                let ev = Event::default().event("cmd").data(cmd.to_string());
                                Some((Ok::<Event, std::convert::Infallible>(ev), (rx, guard, false, tick)))
                            }
                            None => None,
                        }
                    }
                    _ = tick.tick() => {
                        guard.mgr.touch_extension_stream(&guard.client_id, guard.stream_id);
                        let ts = chrono::Utc::now().timestamp_millis();
                        let ev = Event::default().event("tick").data(json!({ "ts": ts }).to_string());
                        Some((Ok::<Event, std::convert::Infallible>(ev), (rx, guard, false, tick)))
                    }
                }
            },
        );
        let mut resp = Sse::new(stream)
            .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)).text("keepalive"))
            .into_response();
        ui_security_headers(&mut resp, embed_origins);
        if let Some(o) = req_origin.filter(|s| is_allowed_bridge_origin(s)) {
            if let Ok(v) = o.trim().parse() {
                resp.headers_mut()
                    .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, v);
            }
            resp.headers_mut()
                .insert(header::VARY, "Origin".parse().unwrap());
        }
        return resp;
    }

    let payload: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let out = if path == "/api/ext/heartbeat" {
        state
            .aistudio
            .handle_extension_heartbeat(state.http_client.clone(), payload)
            .await
    } else if path == "/api/ext/reply" {
        state.aistudio.resolve_extension_reply(payload)
    } else {
        state
            .aistudio
            .handle_extension_rpc(state.http_client.clone(), payload)
            .await
    };
    let mut resp = Json(out).into_response();
    ui_security_headers(&mut resp, embed_origins);
    if let Some(o) = req_origin.filter(|s| is_allowed_bridge_origin(s)) {
        if let Ok(v) = o.trim().parse() {
            resp.headers_mut()
                .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, v);
        }
        resp.headers_mut()
            .insert(header::VARY, "Origin".parse().unwrap());
    }
    resp
}

async fn handle_ui_request(
    State(state): State<UiState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let allowed_hosts = effective_allowed_hosts(&state);
    if !is_allowed_ui_host(host, state.port, &state.bind_host, &allowed_hosts) {
        return (StatusCode::FORBIDDEN, Json(json!({ "erreur": "host denied" }))).into_response();
    }
    let embed_origins = effective_embed_origins(&state);
    let cors_origins = effective_cors_origins(&state);
    let req_origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());

    let path = uri.path();
    let is_ext_route = matches!(
        path,
        "/api/ext/heartbeat" | "/api/ext/rpc" | "/api/ext/events" | "/api/ext/reply"
    );
    if method == Method::OPTIONS {
        let mut resp = StatusCode::NO_CONTENT.into_response();
        if path == "/embed.js" {
            resp.headers_mut()
                .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*".parse().unwrap());
            resp.headers_mut()
                .insert(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, OPTIONS".parse().unwrap());
        } else if is_ext_route {
            if let Some(o) = req_origin.filter(|s| is_allowed_bridge_origin(s)) {
                if let Ok(v) = o.trim().parse() {
                    resp.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, v);
                }
                resp.headers_mut()
                    .insert(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, POST, OPTIONS".parse().unwrap());
                resp.headers_mut().insert(
                    header::ACCESS_CONTROL_ALLOW_HEADERS,
                    "X-Ext-Token, Content-Type".parse().unwrap(),
                );
                resp.headers_mut().insert(header::VARY, "Origin".parse().unwrap());
            }
        } else {
            apply_ui_cors(&mut resp, req_origin, &cors_origins);
        }
        return resp;
    }

    if is_ext_route {
        return handle_ui_extension_bridge(&state, path, &headers, &query, req_origin, &embed_origins, &body).await;
    }

    if method == Method::GET {
        if path == "/embed.js" {
            let bytes = state.load_asset("embed.js", EMBED_EMBED_JS);
            let mut resp = (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                bytes,
            )
                .into_response();
            ui_security_headers(&mut resp, &embed_origins);
            resp.headers_mut()
                .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*".parse().unwrap());
            resp.headers_mut().insert(
                header::HeaderName::from_static("cross-origin-resource-policy"),
                "cross-origin".parse().unwrap(),
            );
            return resp;
        }
        if path == "/favicon.ico" {
            let disk = state.repo_root.join("rust").join("icone.ico");
            let bytes = fs::read(&disk)
                .map(Bytes::from)
                .unwrap_or_else(|_| Bytes::from_static(EMBED_FAVICON_ICO));
            let mut resp = (StatusCode::OK, [(header::CONTENT_TYPE, "image/x-icon")], bytes).into_response();
            ui_security_headers(&mut resp, &embed_origins);
            return resp;
        }
        let asset = match path {
            "/" => Some(("index.html", EMBED_INDEX_HTML, "text/html; charset=utf-8")),
            "/app.js" => Some(("app.js", EMBED_APP_JS, "text/javascript; charset=utf-8")),
            "/modules/integrate.js" => Some((
                "modules/integrate.js",
                EMBED_MOD_INTEGRATE_JS,
                "text/javascript; charset=utf-8",
            )),
            "/modules/startup.js" => Some(("modules/startup.js", EMBED_MOD_STARTUP_JS, "text/javascript; charset=utf-8")),
            "/modules/browser.js" => Some(("modules/browser.js", EMBED_MOD_BROWSER_JS, "text/javascript; charset=utf-8")),
            "/scene-logique.js" => Some(("scene-logique.js", EMBED_SCENE_JS, "text/javascript; charset=utf-8")),
            "/app.css" => Some(("app.css", EMBED_APP_CSS, "text/css; charset=utf-8")),
            "/themes.css" => Some(("themes.css", EMBED_THEMES_CSS, "text/css; charset=utf-8")),
            "/textes.json" => Some(("textes.json", EMBED_TEXTES_JSON, "application/json; charset=utf-8")),
            "/icone.png" => Some(("icone.png", EMBED_ICONE_PNG, "image/png")),
            "/icone.svg" => Some(("icone.svg", EMBED_ICONE_SVG, "image/svg+xml; charset=utf-8")),
            _ => None,
        };
        if let Some((name, fallback, mime)) = asset {
            let mut bytes = state.load_asset(name, fallback);
            if name == "index.html" {
                bytes = first_page(&state, &bytes, &query);
            }
            let mut resp = (StatusCode::OK, [(header::CONTENT_TYPE, mime)], bytes).into_response();
            ui_security_headers(&mut resp, &embed_origins);
            return resp;
        }
    }

    if !path.starts_with("/api/") {
        return (StatusCode::NOT_FOUND, Json(json!({ "erreur": "not found" }))).into_response();
    }

    let allow_query_token = method == Method::GET
        && matches!(
            path,
            "/api/project-icon"
                | "/api/widgets/summary"
                | "/api/events"
                | "/api/embed/catalog"
                | "/api/film-fichier"
                | "/api/userscript/rebound-mcp-bridge.user.js"
                | "/api/extension/rebound-mcp-firefox.xpi"
        );
    let Some(scope) = authenticate_ui_request(&state, &headers, &query, allow_query_token) else {
        let mut resp = (StatusCode::UNAUTHORIZED, Json(json!({ "erreur": "invalid token" }))).into_response();
        apply_ui_cors(&mut resp, req_origin, &cors_origins);
        return resp;
    };

    if scope == AuthScope::ReadOnly {
        let allowed_ro = method == Method::GET
            && matches!(
                path,
                "/api/etat"
                    | "/api/startup"
                    | "/api/env"
                    | "/api/doctor"
                    | "/api/config"
                    | "/api/mcp"
                    | "/api/scene"
                    | "/api/scene-file"
                    | "/api/scene-capture"
                    | "/api/scene-raw"
                    | "/api/sessions-saved"
                    | "/api/films"
                    | "/api/film-fichier"
                    | "/api/multi-sync"
                    | "/api/project-icon"
                    | "/api/widgets/summary"
                    | "/api/events"
                    | "/api/embed/catalog"
                    | "/api/aistudio/status"
                    | "/api/data-dir"
                    | "/api/debug"
                    | "/api/update"
            );
        if !allowed_ro {
            let mut resp = (
                StatusCode::FORBIDDEN,
                Json(json!({ "erreur": "read-only token cannot modify state" })),
            )
                .into_response();
            ui_security_headers(&mut resp, &embed_origins);
            apply_ui_cors(&mut resp, req_origin, &cors_origins);
            return resp;
        }
    }

    if method == Method::GET && path == "/api/project-icon" {
        let mut resp = handle_ui_project_icon(&state, &query);
        ui_security_headers(&mut resp, &embed_origins);
        apply_ui_cors(&mut resp, req_origin, &cors_origins);
        return resp;
    }

    if method == Method::GET && path == "/api/extension/rebound-mcp-firefox.xpi" {
        // Not the add-on type: Firefox would try to install it for good and refuse, as it is not signed by Mozilla.
        let mut resp = (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/octet-stream"),
                (header::CACHE_CONTROL, "no-store"),
                (header::CONTENT_DISPOSITION, "attachment; filename=\"rebound-mcp-firefox.xpi\""),
            ],
            crate::aistudio::build_firefox_package(state.port, &state.ext_token),
        )
            .into_response();
        ui_security_headers(&mut resp, &embed_origins);
        return resp;
    }

    if method == Method::GET && path == "/api/userscript/rebound-mcp-bridge.user.js" {
        let script = crate::aistudio::build_tampermonkey_userscript(state.port, &state.ext_token);
        let mut resp = (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            script,
        )
            .into_response();
        if query.get("download").map(String::as_str) == Some("1") {
            resp.headers_mut().insert(
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"rebound-mcp-bridge.user.js\"".parse().unwrap(),
            );
        }
        ui_security_headers(&mut resp, &embed_origins);
        return resp;
    }

    let mut resp = match path {
        "/api/etat" => handle_ui_etat(&state),
        "/api/env" => handle_ui_env(&state, &query).await,
        "/api/doctor" => handle_ui_doctor().await,
        "/api/config" => {
            if scope == AuthScope::ReadOnly {
                handle_ui_config_readonly(&state)
            } else {
                handle_ui_config(&state, &query)
            }
        }
        "/api/config-backup" => handle_ui_config_backup(&state),
        "/api/config-restore" => handle_ui_config_restore(&state, &body),
        "/api/reglages" => handle_ui_save_settings(&state, &body).await,
        "/api/mcp" => handle_ui_mcp(&state, &query, scope == AuthScope::ReadOnly).await,
        "/api/scene" => handle_ui_scene(&state, &query).await,
        "/api/scene-file" => handle_ui_scene_file(&state, &query).await,
        "/api/scene-capture" => handle_ui_scene_capture(&state, &query).await,
        "/api/scene-raw" => handle_ui_scene_raw(&state, &query).await,
        "/api/multi-sync" => handle_ui_multi_sync(&state, &query, scope == AuthScope::ReadOnly).await,
        "/api/widgets/summary" => handle_ui_widgets_summary(&state, &query).await,
        "/api/events" => handle_ui_events(&state, &query, scope == AuthScope::ReadOnly),
        "/api/embed/catalog" => handle_ui_embed_catalog(&state, scope),
        "/api/mcp-reglage" => handle_ui_mcp_setting(&state, &body).await,
        "/api/mcp-arreter" => handle_ui_mcp_stop_job(&state, &body).await,
        "/api/mcp-annuler" => handle_ui_mcp_undo(&state, &body).await,
        "/api/mcp-annuler-tout" => handle_ui_mcp_undo_all(&state, &body).await,
        "/api/studio-write" => handle_ui_studio_post(&state, "studio-write", &body).await,
        "/api/studio-file-op" => handle_ui_studio_post(&state, "studio-file-op", &body).await,
        "/api/studio-exec" => handle_ui_studio_post(&state, "studio-exec", &body).await,
        "/api/studio-exec-stdin" => handle_ui_studio_post(&state, "studio-exec-stdin", &body).await,
        "/api/studio-job" => handle_ui_studio_job(&state, &query).await,
        "/api/access-decide" => handle_ui_access_decide(&state, &body).await,
        "/api/session-title" => handle_ui_session_title(&state, &body).await,
        "/api/sessions-saved" => handle_ui_sessions_saved(&state, &method, &query).await,
        "/api/sessions-save" => handle_ui_studio_post(&state, "sessions-save", &body).await,
        "/api/sessions-saved-action" => handle_ui_studio_post(&state, "sessions-saved/action", &body).await,
        "/api/films" => handle_ui_films_list(&state),
        "/api/film-etat" => handle_ui_film_status(&state, &query, &body),
        "/api/film-fichier" => handle_ui_film_download(&state, &headers, &query),
        "/api/film-action" => handle_ui_film_action(&state, &body),
        "/api/memoire" => handle_ui_memory(&state, &body),
        "/api/prefs" => handle_ui_prefs(&state, &method, &body),
        "/api/favoris" => handle_ui_favoris(&state, &method, &body),
        "/api/snippets" => handle_ui_snippets(&state, &query).await,
        "/api/aistudio/status" => Json(state.aistudio.status_json().await).into_response(),
        "/api/aistudio/ext-command" => {
            let payload: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            if payload.get("probeOnly").and_then(|v| v.as_bool()) == Some(true) {
                let clients = state.aistudio.list_extension_clients();
                let connected = clients
                    .iter()
                    .any(|c| c.get("streamConnected").and_then(|v| v.as_bool()) == Some(true));
                Json(json!({ "ok": true, "connected": connected, "clients": clients })).into_response()
            } else {
                let target = payload
                    .get("target")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let cmd = payload.get("command").cloned().unwrap_or(Value::Null);
                if !cmd.is_object() {
                    Json(json!({ "ok": false, "error": "Missing extension command object" })).into_response()
                } else {
                    let timeout_ms = payload
                        .get("timeoutMs")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(8000)
                        .clamp(500, 30_000);
                    match state
                        .aistudio
                        .send_extension_command(target, cmd, Duration::from_millis(timeout_ms))
                        .await
                    {
                        Ok(val) => Json(json!({ "ok": true, "result": val })).into_response(),
                        Err(e) => Json(json!({ "ok": false, "error": e.to_string() })).into_response(),
                    }
                }
            }
        }
        "/api/browser/tabs" => handle_ui_browser_tabs(&state).await,
        "/api/browser/live" => handle_ui_browser_live(&state, &query).await,
        "/api/browser/act" => handle_ui_browser_act(&state, &body).await,
        "/api/aistudio/cdp-command" => {
            let payload: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let port = payload
                .get("port")
                .and_then(|v| v.as_u64())
                .and_then(|p| u16::try_from(p).ok())
                .filter(|&p| p > 0);
            let browser = payload
                .get("browser")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"));
            if payload.get("listBrowsers").and_then(|v| v.as_bool()) == Some(true) {
                let browsers = state.aistudio.list_connected_cdp_browsers();
                Json(json!({ "ok": true, "browsers": browsers })).into_response()
            } else if payload.get("probeOnly").and_then(|v| v.as_bool()) == Some(true) {
                let resolved = state.aistudio.resolve_connected_port(port, browser);
                let connected = resolved.is_some();
                Json(json!({
                    "ok": true,
                    "connected": connected,
                    "port": resolved.or(port).unwrap_or(0)
                }))
                .into_response()
            } else {
                let method = payload
                    .get("method")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if method.is_empty() {
                    Json(json!({ "ok": false, "error": "Missing CDP method" })).into_response()
                } else {
                    let effective_port = if port.is_some() || browser.is_some() {
                        match state.aistudio.resolve_connected_port(port, browser) {
                            Some(p) => Some(p),
                            None => {
                                let label = browser
                                    .map(|b| format!("browser '{b}'"))
                                    .unwrap_or_else(|| format!("port {}", port.unwrap_or(0)));
                                return Json(json!({
                                    "ok": false,
                                    "error": format!("No active CDP bridge connection for requested {label}.")
                                }))
                                .into_response();
                            }
                        }
                    } else {
                        None
                    };
                    let session_id = payload
                        .get("sessionId")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let params = payload.get("params").cloned().unwrap_or_else(|| json!({}));
                    let timeout_ms = payload
                        .get("timeoutMs")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(8000)
                        .clamp(500, 30_000);
                    let wait_for_event = payload.get("waitForEvent").and_then(|ev| {
                        let ev_sid = ev.get("sessionId").and_then(|v| v.as_str())?.to_string();
                        let ev_method = ev.get("method").and_then(|v| v.as_str())?.to_string();
                        if ev_sid.is_empty() || ev_method.is_empty() {
                            None
                        } else {
                            Some((ev_sid, ev_method))
                        }
                    });
                    let ev_timeout_ms = payload
                        .pointer("/waitForEvent/timeoutMs")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0)
                        .min(30_000);
                    let total_timeout = Duration::from_millis(timeout_ms.saturating_add(ev_timeout_ms));
                    match state
                        .aistudio
                        .send_raw_cdp_command(effective_port, session_id, method, params, wait_for_event.clone(), total_timeout)
                        .await
                    {
                        Ok(val) => {
                            if wait_for_event.is_some() {
                                Json(json!({
                                    "ok": true,
                                    "result": val.get("result").cloned().unwrap_or_else(|| json!({})),
                                    "event": val.get("event").cloned().unwrap_or(Value::Null),
                                }))
                                .into_response()
                            } else {
                                Json(json!({ "ok": true, "result": val })).into_response()
                            }
                        }
                        Err(e) => Json(json!({ "ok": false, "error": e.to_string() })).into_response(),
                    }
                }
            }
        }
        "/api/data-dir" => handle_ui_data_dir(&state, &method, &body),
        "/api/factory-reset" => handle_ui_factory_reset(&state, &method, &body).await,
        "/api/debug" => handle_ui_debug(&state, &method, &query, &body),
        "/api/update" => handle_ui_update_status(&state),
        "/api/update/status" => handle_ui_update_status(&state),
        "/api/update/check" => handle_ui_update_check(&state).await,
        "/api/update/prefs" => handle_ui_update_prefs(&state, &method, &body).await,
        "/api/update/stage" => handle_ui_update_stage(&state).await,
        "/api/update/install" => handle_ui_update_install(&state).await,
        "/api/update/rollback" => handle_ui_update_rollback(&state).await,
        "/api/action" => handle_ui_action(&state, &body).await,
        "/api/parcourir" => handle_ui_pick_start(&state, &body),
        "/api/parcourir-resultat" => handle_ui_pick_result(&state, &body),
        "/api/startup" => handle_ui_startup(&state).await,
        "/api/theme" => handle_ui_theme(&state, &body),
        "/api/langue" => handle_ui_lang(&state, &body),
        "/api/show-window" => {
            let native = notify_native_ui(NativeUiCommand::ShowWindow);
            Json(json!({ "ok": true, "native": native, "window": window_stage_name() })).into_response()
        }
        "/api/notices" => Json(json!({ "notices": crate::platform::recent_notices() })).into_response(),
        "/api/notify" => {
            let payload: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let title = payload
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("rebound-mcp")
                .trim()
                .chars()
                .take(120)
                .collect::<String>();
            let text = payload
                .get("body")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .chars()
                .take(280)
                .collect::<String>();
            let critical = payload
                .get("critical")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let force = payload
                .get("force")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let short = |k: &str| payload.get(k).and_then(|v| v.as_str()).unwrap_or("").chars().take(300).collect::<String>();
            crate::platform::record_notice(&title, &text, &short("key"), &short("session"));
            let native = notify_native_ui(NativeUiCommand::NotifyAttention {
                title: title.clone(),
                body: text.clone(),
                critical,
                force,
            });
            if !native && (!title.is_empty() || !text.is_empty()) {
                crate::platform::send_os_notification(&title, &text);
            }
            Json(json!({ "ok": true, "native": native })).into_response()
        }
        _ => (StatusCode::NOT_FOUND, Json(json!({ "erreur": "not found" }))).into_response(),
    };
    ui_security_headers(&mut resp, &embed_origins);
    apply_ui_cors(&mut resp, req_origin, &cors_origins);
    resp
}

async fn get_env_detection(state: &UiState, force: bool) -> crate::sandbox::EnvDetection {
    if !force {
        let guard = state.env_cache.read().await;
        if let Some((ts, ref cached)) = *guard {
            if ts.elapsed() < Duration::from_secs(30) {
                return cached.clone();
            }
        }
    }
    let fresh = crate::sandbox::detect_environment().await;
    *state.env_cache.write().await = Some((Instant::now(), fresh.clone()));
    fresh
}

async fn handle_ui_env(state: &UiState, query: &HashMap<String, String>) -> Response {
    let force = query
        .get("refresh")
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    let env = get_env_detection(state, force).await;
    Json(env).into_response()
}

/// Verifies that an instance is genuinely reachable and that its MCP link actually works
/// before letting any copy button or snippet expose it.
async fn resolve_verified_mcp_link(
    state: &UiState,
    inst: &AdminRecord,
    expected_slug: Option<&str>,
    fallback_token: Option<&str>,
) -> std::result::Result<(String, String), String> {
    let d = state
        .call_mcp_admin("dashboard", None, inst.port)
        .await
        .ok()
        .flatten()
        .ok_or_else(|| state.t("srv.err.mcp_not_running", &[]))?;

    let mode = d["tunnelMode"]
        .as_str()
        .unwrap_or("none")
        .trim()
        .to_ascii_lowercase();
    let tunnel_err = d["tunnelError"].as_str().unwrap_or("").trim();
    let mcp_url = d["mcpUrl"].as_str().unwrap_or("").trim();
    let sse_url = d["sseUrl"].as_str().unwrap_or("").trim();
    let local_mcp = d["localMcpUrl"].as_str().unwrap_or("").trim();
    let local_sse = d["localSseUrl"].as_str().unwrap_or("").trim();

    if mode == "none" {
        if !local_mcp.is_empty() {
            return Ok((local_mcp.to_string(), local_sse.to_string()));
        }
        return Err(state.t("srv.err.link_missing", &[]));
    }

    if mode == "funnel" {
        // Verify the live Tailscale Funnel route — never trust a stale or failed Funnel URL.
        let mut route_ok = {
            let routes = state.funnel_routes.read().unwrap();
            has_funnel_route_for(&routes, inst.port, expected_slug)
        };
        if !route_ok {
            refresh_funnel_routes(state).await;
            let routes = state.funnel_routes.read().unwrap();
            route_ok = has_funnel_route_for(&routes, inst.port, expected_slug);
        }
        if !route_ok {
            if !tunnel_err.is_empty() {
                return Err(state.t("srv.err.link_tunnel_error", &[("err", tunnel_err.to_string())]));
            }
            return Err(state.t("srv.err.link_funnel_down", &[]));
        }
        let current_host = state.funnel_host.read().unwrap().clone();
        let host_matches = current_host.is_empty()
            || mcp_url.starts_with(&format!("https://{current_host}/"))
            || mcp_url.starts_with(&format!("https://{current_host}:"));
        if !mcp_url.is_empty() && host_matches {
            return Ok((mcp_url.to_string(), sse_url.to_string()));
        }
        // Route was repaired live after startup or Tailscale DNS host changed: reconstruct ONLY from verified live route.
        let mut host = current_host;
        if host.is_empty() {
            if let Some(dns) = tailscale_dns_name().await {
                *state.funnel_host.write().unwrap() = dns.clone();
                host = dns;
            }
        }
        if !host.is_empty() {
            let matched = {
                let routes = state.funnel_routes.read().unwrap();
                routes
                    .iter()
                    .find(|(_, mount, lp)| {
                        *lp == inst.port
                            && expected_slug
                                .map(|s| mount == &format!("/{s}"))
                                .unwrap_or(true)
                    })
                    .cloned()
            };
            let tok = fallback_token
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| {
                    local_mcp
                        .rsplit_once("/mcp/")
                        .map(|(_, t)| t.to_string())
                });
            if let (Some((pub_p, mount, _)), Some(token)) = (matched, tok) {
                let port_part = if pub_p == 443 {
                    String::new()
                } else {
                    format!(":{pub_p}")
                };
                let mount_part = if mount.is_empty() || mount == "/" {
                    String::new()
                } else {
                    mount.trim_end_matches('/').to_string()
                };
                let base = format!("https://{host}{port_part}{mount_part}");
                return Ok((format!("{base}/mcp/{token}"), format!("{base}/sse/{token}")));
            }
        }
        if !mcp_url.is_empty() {
            return Ok((mcp_url.to_string(), sse_url.to_string()));
        }
        return Err(state.t("srv.err.link_funnel_down", &[]));
    }

    if !tunnel_err.is_empty() {
        return Err(state.t("srv.err.link_tunnel_error", &[("err", tunnel_err.to_string())]));
    }
    if !mcp_url.is_empty() {
        return Ok((mcp_url.to_string(), sse_url.to_string()));
    }
    Err(state.t("srv.err.link_pending", &[]))
}

fn handle_ui_etat(state: &UiState) -> Response {
    let reg = load_supervisor_settings();
    let box_state = read_box_state();
    let act = read_activity(reg.port);
    let alive = act.as_ref().is_some_and(|a| is_process_alive(a.pid));
    let keep = read_keep_until();
    let op_g = state.op.lock().unwrap();
    let op_name = if op_g.running { op_g.name.as_str() } else { "" };
    let now = Local::now();
    let d = decide_supervisor(
        now,
        op_name,
        box_state.as_ref(),
        act.as_ref(),
        alive,
        &reg,
        keep,
        None,
    );

    let mut details = Vec::new();
    if let Some(bs) = &box_state {
        let sync_note = if bs.synchro {
            state.t("srv.detail.drive_sync", &[])
        } else {
            String::new()
        };
        details.push(format!(
            "{}{sync_note}",
            state.t("srv.detail.shared_folder", &[("dir", bs.dossier.clone())])
        ));
        if let Some(dt) = parse_local_datetime(&bs.started_at) {
            details.push(state.t(
                "srv.detail.started_at",
                &[("time", dt.format("%H:%M").to_string())],
            ));
        }
    }
    if d.state == "allume" && reg.auto_off {
        if let Some(rem) = d.remaining_minutes {
            details.push(state.t(
                "srv.detail.auto_off",
                &[("min", (rem.ceil().max(0.0) as i64).to_string())],
            ));
        }
    }
    if let Some(k) = keep {
        if k > now {
            details.push(state.t(
                "srv.detail.kept_until",
                &[("time", k.format("%H:%M").to_string())],
            ));
        }
    }
    details.push(state.t(
        "srv.detail.free_mem",
        &[("gb", format!("{:.1}", free_memory_gb()))],
    ));

    let free = !op_g.running;
    let instances = state.list_instances();
    let visual = match d.state {
        "abandonne" => "nettoyage",
        "eteint" if op_g.last_error => "erreur",
        other => other,
    };

    let upd = state.update_info.read().unwrap().clone();
    let upd_progress = state.update_progress.read().unwrap().clone();
    let net_online = state.network_online.load(Ordering::Relaxed);
    let ts_recovering = state.tailscale_recovering.load(Ordering::Relaxed);
    let net_note = state.network_status_note.read().unwrap().clone();
    let ts_host = state.funnel_host.read().unwrap().clone();
    let root_blocked = state.root_route_blocked_target.read().unwrap().clone();

    Json(json!({
        "etat": visual,
        "details": details,
        "msg": { "n": op_g.msg_n, "texte": op_g.msg_text, "erreur": op_g.msg_err },
        "update": upd,
        "updateProgress": upd_progress,
        "reseau": {
            "enLigne": net_online,
            "recuperation": ts_recovering,
            "note": net_note,
            "tailscaleHost": ts_host,
            "rootRouteBlocked": !root_blocked.is_empty(),
            "rootRouteTarget": root_blocked,
        },
        "boutons": {
            "allumer": box_state.is_none() && free,
            "eteindre": box_state.is_some() && free,
            "garder": d.state == "allume",
            "lien": d.state == "allume" || !instances.is_empty(),
            "cle": box_state.is_none() && free,
            "journal": true,
            "restaurer": true,
            "icone": false,
            "simple": true
        }
    }))
    .into_response()
}

fn collect_known_projects(global_cfg: &Map<String, Value>, extra_project: Option<&str>) -> Vec<Value> {
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out: Vec<Value> = Vec::new();
    let perms = load_permanent_instances();

    let mut push_proj = |raw_path: &str, slug: Option<&str>| {
        let trimmed = raw_path.trim();
        if trimmed.is_empty() {
            return;
        }
        let p = Path::new(trimmed);
        let norm = crate::config::normalize_project_key(p);
        if norm.is_empty() || !seen.insert(norm) {
            return;
        }
        let disp = crate::config::canonical_project_display(p);
        let name = Path::new(&disp)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&disp)
            .to_string();
        let ov = crate::config::load_project_overrides_from(global_cfg, p);
        let ov_count = crate::config::count_project_overrides(&ov);
        let badges = crate::config::project_override_badges(&ov);
        out.push(json!({
            "path": disp,
            "name": name,
            "slug": slug.unwrap_or(""),
            "overrideCount": ov_count,
            "badges": badges,
        }));
    };

    for inst in &perms {
        push_proj(&inst.folder, Some(&inst.slug));
    }
    if let Some(proj_obj) = global_cfg.get("projects").and_then(|v| v.as_object()) {
        let mut keys: Vec<&String> = proj_obj.keys().collect();
        keys.sort();
        for k in keys {
            push_proj(k, None);
        }
    }
    for rec in load_recent_projects() {
        push_proj(&rec, None);
    }
    if let Some(ex) = extra_project {
        push_proj(ex, None);
    }
    out
}

fn handle_ui_config(state: &UiState, query: &HashMap<String, String>) -> Response {
    let global_easy = load_json_object(&config_file());
    let project_param = query
        .get("project")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let project_path = project_param.map(PathBuf::from);
    let proj_overrides = project_path
        .as_deref()
        .map(|p| crate::config::load_project_overrides_from(&global_easy, p))
        .unwrap_or_default();
    let easy = if project_path.is_some() {
        if proj_overrides.is_empty() {
            let mut g = global_easy.clone();
            g.remove("projects");
            g
        } else {
            crate::config::merge_project_config(&global_easy, &proj_overrides)
        }
    } else {
        global_easy.clone()
    };
    let is_project_scope = project_path.is_some();

    let bac_path = crate::config::sandbox_config_file();
    let bac_global = load_json_object(&bac_path);
    let mut bac = bac_global.clone();
    if is_project_scope {
        if let Some(proj_sb) = proj_overrides.get("sandbox").and_then(|v| v.as_object()) {
            crate::sandbox::apply_sandbox_overrides(&mut bac, proj_sb);
        }
    }
    let get_val = |obj: &Map<String, Value>, dotted: &str| -> String {
        let mut cur = obj.get(dotted.split('.').next().unwrap_or(""));
        for part in dotted.split('.').skip(1) {
            cur = cur.and_then(|v| v.get(part));
        }
        match cur {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Bool(b)) => if *b { "True" } else { "False" }.to_string(),
            Some(Value::Number(n)) => n.to_string(),
            Some(Value::Array(arr)) => arr
                .iter()
                .filter_map(|v| v.as_str().map(str::trim))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(", "),
            _ => String::new(),
        }
    };
    let get_lecture_json = |obj: &Map<String, Value>| -> String {
        let mut clean = Map::new();
        if let Some(m) = obj.get("lecture").and_then(|v| v.as_object()) {
            for (k, v) in m {
                if let Some(s) = v.as_str().filter(|s| !s.trim().is_empty()) {
                    clean.insert(k.clone(), Value::String(s.to_string()));
                }
            }
        }
        serde_json::to_string(&Value::Object(clean)).unwrap_or_else(|_| "{}".into())
    };

    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let group_help_key = |grp: &str| -> &'static str {
        match grp {
            "cfg.group.connection" => "cfg.group.connection_help",
            "cfg.group.security" => "cfg.group.security_help",
            "cfg.group.sandbox" => "cfg.group.sandbox_help",
            "cfg.group.rules" => "cfg.group.rules_help",
            "cfg.group.auto" => "cfg.group.auto_help",
            _ => "",
        }
    };
    let field = |k: &str, grp: &str, lbl: &str, help: &str, ty: &str, val: String, def_global: Option<String>, niveau: &str, extra: Value| {
        let mut m = Map::new();
        m.insert("k".into(), json!(k));
        m.insert("groupe".into(), json!(state.t(grp, &[])));
        m.insert("groupeCle".into(), json!(grp));
        let gh = group_help_key(grp);
        if !gh.is_empty() {
            m.insert("groupeAide".into(), json!(state.t(gh, &[])));
        }
        m.insert("niveau".into(), json!(niveau));
        m.insert("libelle".into(), json!(state.t(lbl, &[])));
        m.insert("aide".into(), json!(help));
        m.insert("type".into(), json!(ty));
        m.insert("valeur".into(), json!(val));
        if is_project_scope {
            let overridden = if let Some(rest) = k.strip_prefix("bac:") {
                crate::config::has_nested_key(&proj_overrides, &format!("sandbox.{rest}"))
            } else {
                let rest = k.strip_prefix("easy:").unwrap_or(k);
                crate::config::has_nested_key(&proj_overrides, rest)
            };
            m.insert("overridden".into(), json!(overridden));
            if let Some(dg) = def_global {
                m.insert("defautGlobal".into(), json!(dg));
            }
        }
        if let Some(ex) = extra.as_object() {
            for (ek, ev) in ex {
                m.insert(ek.clone(), ev.clone());
            }
        }
        Value::Object(m)
    };
    let with_default = |v: String, def: &str| -> String {
        if v.is_empty() { def.to_string() } else { v }
    };

    let mut champs = vec![
        // 1. Connection & Tunnel
        field("easy:tunnel", "cfg.group.connection", "cfg.tunnel.label", &state.t("cfg.tunnel.help", &[]), "choix", with_default(get_val(&easy, "tunnel"), "cloudflare"), Some(with_default(get_val(&global_easy, "tunnel"), "cloudflare")), "essentiel", json!({
            "choix": [
                { "v": "cloudflare", "l": state.t("cfg.tunnel.cloudflare", &[]) },
                { "v": "funnel", "l": state.t("cfg.tunnel.funnel", &[]) },
                { "v": "none", "l": state.t("cfg.tunnel.none", &[]) }
            ]
        })),
        field("easy:portFunnel", "cfg.group.connection", "cfg.funnel_port.label", &state.t("cfg.funnel_port.help", &[]), "choix", with_default(get_val(&easy, "portFunnel"), "auto"), Some(with_default(get_val(&global_easy, "portFunnel"), "auto")), "essentiel", json!({
            "choix": [
                { "v": "auto", "l": state.t("cfg.funnel_port.auto", &[]) },
                { "v": "443", "l": state.t("cfg.funnel_port.443", &[]) },
                { "v": "8443", "l": state.t("cfg.funnel_port.8443", &[]) },
                { "v": "10000", "l": state.t("cfg.funnel_port.10000", &[]) }
            ]
        })),
        field("easy:budgetAppelMs", "cfg.group.connection", "cfg.budget_ms.label", &state.t("cfg.budget_ms.help", &[]), "nombre", with_default(get_val(&easy, "budgetAppelMs"), "15000"), Some(with_default(get_val(&global_easy, "budgetAppelMs"), "15000")), "avance", json!({ "min": 3000, "max": 60000 })),
        field("easy:allowOauth", "cfg.group.connection", "cfg.allow_oauth.label", &state.t("cfg.allow_oauth.help", &[]), "oui-non", with_default(get_val(&easy, "allowOauth"), "False"), Some(with_default(get_val(&global_easy, "allowOauth"), "False")), "avance", json!({})),

        // 2. Security & Permissions
        field("easy:trustMode", "cfg.group.security", "cfg.trust_mode.label", &state.t("cfg.trust_mode.help", &[]), "choix", with_default(get_val(&easy, "trustMode"), "standard"), Some(with_default(get_val(&global_easy, "trustMode"), "standard")), "essentiel", json!({
            "choix": [
                { "v": "standard", "l": state.t("cfg.trust_mode.standard", &[]) },
                { "v": "undoable", "l": state.t("cfg.trust_mode.undoable", &[]) },
                { "v": "full", "l": state.t("cfg.trust_mode.full", &[]) }
            ]
        })),
        field("easy:rules.autoApproveRequests", "cfg.group.security", "cfg.auto_approve.label", &state.t("cfg.auto_approve.help", &[]), "choix", with_default(get_val(&easy, "rules.autoApproveRequests"), "off"), Some(with_default(get_val(&global_easy, "rules.autoApproveRequests"), "off")), "essentiel", json!({
            "choix": [
                { "v": "off", "l": state.t("cfg.auto_approve.off", &[]) },
                { "v": "safe", "l": state.t("cfg.auto_approve.safe", &[]) },
                { "v": "session", "l": state.t("cfg.auto_approve.session", &[]) }
            ]
        })),
        field("easy:readOnly", "cfg.group.security", "cfg.read_only.label", &state.t("cfg.read_only.help", &[]), "oui-non", with_default(get_val(&easy, "readOnly"), "False"), Some(with_default(get_val(&global_easy, "readOnly"), "False")), "essentiel", json!({})),
        field("easy:disableShell", "cfg.group.security", "cfg.disable_shell.label", &state.t("cfg.disable_shell.help", &[]), "oui-non", with_default(get_val(&easy, "disableShell"), "True"), Some(with_default(get_val(&global_easy, "disableShell"), "True")), "essentiel", json!({})),
        field("easy:lecture", "cfg.group.security", "cfg.read_folders.label", &state.t("cfg.read_folders.help", &[]), "dossiers-map", get_lecture_json(&easy), Some(get_lecture_json(&global_easy)), "essentiel", json!({})),
        field("easy:rules.blockUnsafeGit", "cfg.group.security", "cfg.unsafe_git.label", &state.t("cfg.unsafe_git.help", &[]), "oui-non", with_default(get_val(&easy, "rules.blockUnsafeGit"), "True"), Some(with_default(get_val(&global_easy, "rules.blockUnsafeGit"), "True")), "avance", json!({})),
        field("easy:allowPrivateNetwork", "cfg.group.security", "cfg.allow_private_net.label", &state.t("cfg.allow_private_net.help", &[]), "oui-non", with_default(get_val(&easy, "allowPrivateNetwork"), "False"), Some(with_default(get_val(&global_easy, "allowPrivateNetwork"), "False")), "avance", json!({})),
        field("easy:skipJail", "cfg.group.security", "cfg.skip_jail.label", &state.t("cfg.skip_jail.help", &[]), "oui-non", with_default(get_val(&easy, "skipJail"), "False"), Some(with_default(get_val(&global_easy, "skipJail"), "False")), "avance", json!({})),
        field("easy:rules.allowSecretFiles", "cfg.group.security", "cfg.allow_secret_files.label", &state.t("cfg.allow_secret_files.help", &[]), "oui-non", with_default(get_val(&easy, "rules.allowSecretFiles"), "False"), Some(with_default(get_val(&global_easy, "rules.allowSecretFiles"), "False")), "avance", json!({})),
        field("easy:rules.allowUnsafeHostGit", "cfg.group.security", "cfg.allow_unsafe_host_git.label", &state.t("cfg.allow_unsafe_host_git.help", &[]), "oui-non", with_default(get_val(&easy, "rules.allowUnsafeHostGit"), "False"), Some(with_default(get_val(&global_easy, "rules.allowUnsafeHostGit"), "False")), "avance", json!({})),
        field("easy:historyMaxChanges", "cfg.group.security", "cfg.history_max.label", &state.t("cfg.history_max.help", &[]), "nombre", with_default(get_val(&easy, "historyMaxChanges"), "1000"), Some(with_default(get_val(&global_easy, "historyMaxChanges"), "1000")), "avance", json!({ "min": 10, "max": 10000 })),
    ];
    if !is_project_scope {
        champs.insert(
            2,
            field(
                "easy:tailscaleRefreshOnLaunch",
                "cfg.group.connection",
                "cfg.ts_refresh_launch.label",
                &state.t("cfg.ts_refresh_launch.help", &[]),
                "oui-non",
                with_default(get_val(&global_easy, "tailscaleRefreshOnLaunch"), "True"),
                None,
                "essentiel",
                json!({}),
            ),
        );
        champs.insert(
            3,
            field(
                "easy:autoCleanDeadRootFunnel",
                "cfg.group.connection",
                "cfg.auto_clean_root_funnel.label",
                &state.t("cfg.auto_clean_root_funnel.help", &[]),
                "oui-non",
                with_default(get_val(&global_easy, "autoCleanDeadRootFunnel"), "False"),
                None,
                "avance",
                json!({}),
            ),
        );
    }

    // 3. Sandbox & Isolation Engines
    let mut engine_opts = vec![
        json!({ "v": "auto", "l": state.t("cfg.sandbox_engine.auto", &[]) }),
        json!({ "v": "none", "l": state.t("cfg.sandbox_engine.none", &[]) }),
        json!({ "v": "docker", "l": state.t("cfg.sandbox_engine.docker", &[]) }),
        json!({ "v": "podman", "l": state.t("cfg.sandbox_engine.podman", &[]) }),
        json!({ "v": "nerdctl", "l": state.t("cfg.sandbox_engine.nerdctl", &[]) }),
    ];
    if cfg!(target_os = "linux") {
        engine_opts.push(json!({ "v": "bwrap", "l": state.t("cfg.sandbox_engine.bwrap", &[]) }));
    }
    if cfg!(target_os = "windows") || cfg!(target_os = "linux") {
        engine_opts.push(json!({ "v": "wsl-bwrap", "l": state.t("cfg.sandbox_engine.wsl_bwrap", &[]) }));
    }
    engine_opts.push(json!({ "v": "custom", "l": state.t("cfg.sandbox_engine.custom", &[]) }));
    let engine_choices = json!({ "choix": engine_opts });

    if is_project_scope {
        champs.extend([
            field("bac:moteur", "cfg.group.sandbox", "cfg.sandbox_engine.label", &state.t("cfg.sandbox_engine.help", &[]), "choix", with_default(get_val(&bac, "moteur"), "docker"), Some(with_default(get_val(&bac_global, "moteur"), "docker")), "essentiel", engine_choices),
            field("bac:binaireConteneur", "cfg.group.sandbox", "cfg.sandbox_custom_cli.label", &state.t("cfg.sandbox_custom_cli.help", &[]), "texte", get_val(&bac, "binaireConteneur"), Some(get_val(&bac_global, "binaireConteneur")), "essentiel", json!({})),
            field("bac:wslDistro", "cfg.group.sandbox", "cfg.sandbox_wsl_distro.label", &state.t("cfg.sandbox_wsl_distro.help", &[]), "texte", with_default(get_val(&bac, "wslDistro"), "rebound-sandbox"), Some(with_default(get_val(&bac_global, "wslDistro"), "rebound-sandbox")), "essentiel", json!({})),
            field("bac:wslReseau", "cfg.group.sandbox", "cfg.sandbox_wsl_net.label", &state.t("cfg.sandbox_wsl_net.help", &[]), "choix", with_default(get_val(&bac, "wslReseau"), "none"), Some(with_default(get_val(&bac_global, "wslReseau"), "none")), "essentiel", json!({
                "choix": [
                    { "v": "none", "l": state.t("cfg.sandbox_wsl_net.none", &[]) },
                    { "v": "shared", "l": state.t("cfg.sandbox_wsl_net.shared", &[]) }
                ]
            })),
            field("bac:worktreeParSeance", "cfg.group.sandbox", "cfg.sandbox_worktree.label", &state.t("cfg.sandbox_worktree.help", &[]), "oui-non", with_default(get_val(&bac, "worktreeParSeance"), "False"), Some(with_default(get_val(&bac_global, "worktreeParSeance"), "False")), "essentiel", json!({})),
            field("bac:autoriserReseauLocal", "cfg.group.sandbox", "cfg.sandbox_allow_lan.label", &state.t("cfg.sandbox_allow_lan.help", &[]), "oui-non", with_default(get_val(&bac, "autoriserReseauLocal"), "False"), Some(with_default(get_val(&bac_global, "autoriserReseauLocal"), "False")), "avance", json!({})),
            field("bac:image", "cfg.group.sandbox", "cfg.image.label", &state.t("cfg.image.help", &[]), "texte", with_default(get_val(&bac, "image"), "node:22-bookworm"), Some(with_default(get_val(&bac_global, "image"), "node:22-bookworm")), "avance", json!({})),
            field("bac:cpus", "cfg.group.sandbox", "cfg.cpus.label", &state.t("cfg.cpus.help", &[("cpus", cpus.to_string())]), "nombre", with_default(get_val(&bac, "cpus"), "4"), Some(with_default(get_val(&bac_global, "cpus"), "4")), "avance", json!({ "min": 1, "max": cpus })),
            field("bac:memoire", "cfg.group.sandbox", "cfg.memory.label", &state.t("cfg.memory.help", &[]), "texte", with_default(get_val(&bac, "memoire"), "6g"), Some(with_default(get_val(&bac_global, "memoire"), "6g")), "avance", json!({})),
            field("bac:outils", "cfg.group.sandbox", "cfg.tools_dir.label", &state.t("cfg.tools_dir.help", &[]), "dossier", get_val(&bac, "outils"), Some(get_val(&bac_global, "outils")), "avance", json!({})),
        ]);
    } else {
        champs.extend([
            field("bac:moteur", "cfg.group.sandbox", "cfg.sandbox_engine.label", &state.t("cfg.sandbox_engine.help", &[]), "choix", with_default(get_val(&bac, "moteur"), "docker"), None, "essentiel", engine_choices),
            field("bac:binaireConteneur", "cfg.group.sandbox", "cfg.sandbox_custom_cli.label", &state.t("cfg.sandbox_custom_cli.help", &[]), "texte", get_val(&bac, "binaireConteneur"), None, "essentiel", json!({})),
            field("bac:wslDistro", "cfg.group.sandbox", "cfg.sandbox_wsl_distro.label", &state.t("cfg.sandbox_wsl_distro.help", &[]), "texte", with_default(get_val(&bac, "wslDistro"), "rebound-sandbox"), None, "essentiel", json!({})),
            field("bac:wslReseau", "cfg.group.sandbox", "cfg.sandbox_wsl_net.label", &state.t("cfg.sandbox_wsl_net.help", &[]), "choix", with_default(get_val(&bac, "wslReseau"), "none"), None, "essentiel", json!({
                "choix": [
                    { "v": "none", "l": state.t("cfg.sandbox_wsl_net.none", &[]) },
                    { "v": "shared", "l": state.t("cfg.sandbox_wsl_net.shared", &[]) }
                ]
            })),
            field("bac:worktreeParSeance", "cfg.group.sandbox", "cfg.sandbox_worktree.label", &state.t("cfg.sandbox_worktree.help", &[]), "oui-non", with_default(get_val(&bac, "worktreeParSeance"), "False"), None, "essentiel", json!({})),
            field("bac:autoriserReseauLocal", "cfg.group.sandbox", "cfg.sandbox_allow_lan.label", &state.t("cfg.sandbox_allow_lan.help", &[]), "oui-non", with_default(get_val(&bac, "autoriserReseauLocal"), "False"), None, "avance", json!({})),
            field("bac:image", "cfg.group.sandbox", "cfg.image.label", &state.t("cfg.image.help", &[]), "texte", with_default(get_val(&bac, "image"), "node:22-bookworm"), None, "avance", json!({})),
            field("bac:cpus", "cfg.group.sandbox", "cfg.cpus.label", &state.t("cfg.cpus.help", &[("cpus", cpus.to_string())]), "nombre", with_default(get_val(&bac, "cpus"), "4"), None, "avance", json!({ "min": 1, "max": cpus })),
            field("bac:memoire", "cfg.group.sandbox", "cfg.memory.label", &state.t("cfg.memory.help", &[]), "texte", with_default(get_val(&bac, "memoire"), "6g"), None, "avance", json!({})),
            field("bac:port", "cfg.group.sandbox", "cfg.port.label", &state.t("cfg.port.help", &[]), "nombre", with_default(get_val(&bac, "port"), "9494"), None, "avance", json!({ "min": 1024, "max": 65535 })),
            field("bac:dossierTravail", "cfg.group.sandbox", "cfg.work_dir.label", &state.t("cfg.work_dir.help", &[]), "dossier", get_val(&bac, "dossierTravail"), None, "avance", json!({})),
            field("bac:outils", "cfg.group.sandbox", "cfg.tools_dir.label", &state.t("cfg.tools_dir.help", &[]), "dossier", get_val(&bac, "outils"), None, "avance", json!({})),
            field("bac:conteneurTravail", "cfg.group.sandbox", "cfg.work_container.label", &state.t("cfg.work_container.help", &[]), "texte", with_default(get_val(&bac, "conteneurTravail"), "bas-travail"), None, "avance", json!({})),
            field("bac:conteneurGarde", "cfg.group.sandbox", "cfg.guard_container.label", &state.t("cfg.guard_container.help", &[]), "texte", with_default(get_val(&bac, "conteneurGarde"), "bas-garde"), None, "avance", json!({})),
            field("bac:volumeCaches", "cfg.group.sandbox", "cfg.caches_volume.label", &state.t("cfg.caches_volume.help", &[]), "texte", with_default(get_val(&bac, "volumeCaches"), "bas-caches"), None, "avance", json!({})),
        ]);
    }

    // 4. AI Rules, Skills & Integrations
    champs.extend([
        field("easy:rules.autoDiscoverSkills", "cfg.group.rules", "cfg.auto_skills.label", &state.t("cfg.auto_skills.help", &[]), "oui-non", with_default(get_val(&easy, "rules.autoDiscoverSkills"), "True"), Some(with_default(get_val(&global_easy, "rules.autoDiscoverSkills"), "True")), "essentiel", json!({})),
        field("easy:rules.autoDiscoverHooks", "cfg.group.rules", "cfg.auto_hooks.label", &state.t("cfg.auto_hooks.help", &[]), "oui-non", with_default(get_val(&easy, "rules.autoDiscoverHooks"), "True"), Some(with_default(get_val(&global_easy, "rules.autoDiscoverHooks"), "True")), "essentiel", json!({})),
        field("easy:rules.autoInjectProjectContext", "cfg.group.rules", "cfg.auto_project_context.label", &state.t("cfg.auto_project_context.help", &[]), "oui-non", with_default(get_val(&easy, "rules.autoInjectProjectContext"), "True"), Some(with_default(get_val(&global_easy, "rules.autoInjectProjectContext"), "True")), "essentiel", json!({})),
        field("easy:rules.autoDiscoverMcp", "cfg.group.rules", "cfg.auto_mcp.label", &state.t("cfg.auto_mcp.help", &[]), "oui-non", with_default(get_val(&easy, "rules.autoDiscoverMcp"), "True"), Some(with_default(get_val(&global_easy, "rules.autoDiscoverMcp"), "True")), "essentiel", json!({})),
        field("easy:rules.protectUserMouse", "cfg.group.rules", "cfg.protect_user_mouse.label", &state.t("cfg.protect_user_mouse.help", &[]), "oui-non", with_default(get_val(&easy, "rules.protectUserMouse"), "True"), Some(with_default(get_val(&global_easy, "rules.protectUserMouse"), "True")), "essentiel", json!({})),
        field("easy:rules.protectUserKeyboard", "cfg.group.rules", "cfg.protect_user_keyboard.label", &state.t("cfg.protect_user_keyboard.help", &[]), "oui-non", with_default(get_val(&easy, "rules.protectUserKeyboard"), "True"), Some(with_default(get_val(&global_easy, "rules.protectUserKeyboard"), "True")), "essentiel", json!({})),
        field("easy:rules.ocrExternalImages", "cfg.group.rules", "cfg.ocr_ext_images.label", &state.t("cfg.ocr_ext_images.help", &[]), "oui-non", with_default(get_val(&easy, "rules.ocrExternalImages"), "True"), Some(with_default(get_val(&global_easy, "rules.ocrExternalImages"), "True")), "essentiel", json!({})),
        field("easy:rules.passExternalImages", "cfg.group.rules", "cfg.pass_ext_images.label", &state.t("cfg.pass_ext_images.help", &[]), "oui-non", with_default(get_val(&easy, "rules.passExternalImages"), "False"), Some(with_default(get_val(&global_easy, "rules.passExternalImages"), "False")), "avance", json!({})),
        field("easy:rules.blockedPaths", "cfg.group.rules", "cfg.blocked_paths.label", &state.t("cfg.blocked_paths.help", &[]), "liste", get_val(&easy, "rules.blockedPaths"), Some(get_val(&global_easy, "rules.blockedPaths")), "avance", json!({})),
        field("easy:rules.readOnlyFiles", "cfg.group.rules", "cfg.readonly_files.label", &state.t("cfg.readonly_files.help", &[]), "liste", get_val(&easy, "rules.readOnlyFiles"), Some(get_val(&global_easy, "rules.readOnlyFiles")), "avance", json!({})),
        field("easy:rules.warnOnRead", "cfg.group.rules", "cfg.warn_on_read.label", &state.t("cfg.warn_on_read.help", &[]), "liste", get_val(&easy, "rules.warnOnRead"), Some(get_val(&global_easy, "rules.warnOnRead")), "avance", json!({})),
        field("easy:rules.blockedCommands", "cfg.group.rules", "cfg.blocked_commands.label", &state.t("cfg.blocked_commands.help", &[]), "liste", get_val(&easy, "rules.blockedCommands"), Some(get_val(&global_easy, "rules.blockedCommands")), "avance", json!({})),
        field("easy:rules.skillDirs", "cfg.group.rules", "cfg.skill_dirs.label", &state.t("cfg.skill_dirs.help", &[]), "liste", get_val(&easy, "rules.skillDirs"), Some(get_val(&global_easy, "rules.skillDirs")), "avance", json!({})),
        field("easy:rules.mcpConfigFiles", "cfg.group.rules", "cfg.mcp_config_files.label", &state.t("cfg.mcp_config_files.help", &[]), "liste", get_val(&easy, "rules.mcpConfigFiles"), Some(get_val(&global_easy, "rules.mcpConfigFiles")), "avance", json!({})),
        field("easy:rules.preToolHook", "cfg.group.rules", "cfg.pre_hook.label", &state.t("cfg.pre_hook.help", &[]), "texte", get_val(&easy, "rules.preToolHook"), Some(get_val(&global_easy, "rules.preToolHook")), "avance", json!({})),
        field("easy:rules.postToolHook", "cfg.group.rules", "cfg.post_hook.label", &state.t("cfg.post_hook.help", &[]), "texte", get_val(&easy, "rules.postToolHook"), Some(get_val(&global_easy, "rules.postToolHook")), "avance", json!({})),
        field("easy:rules.instructionsFile", "cfg.group.rules", "cfg.instructions_file.label", &state.t("cfg.instructions_file.help", &[]), "fichier", get_val(&easy, "rules.instructionsFile"), Some(get_val(&global_easy, "rules.instructionsFile")), "avance", json!({})),
        field("easy:rules.extraInstructions", "cfg.group.rules", "cfg.extra_instructions.label", &state.t("cfg.extra_instructions.help", &[]), "texte-long", get_val(&easy, "rules.extraInstructions"), Some(get_val(&global_easy, "rules.extraInstructions")), "avance", json!({})),
        field("easy:registre", "cfg.group.rules", "cfg.registry.label", &state.t("cfg.registry.help", &[]), "fichier", get_val(&easy, "registre"), Some(get_val(&global_easy, "registre")), "avance", json!({})),
        field("easy:driveGemini", "cfg.group.rules", "cfg.drive_gemini.label", &state.t("cfg.drive_gemini.help", &[]), "texte", get_val(&easy, "driveGemini"), Some(get_val(&global_easy, "driveGemini")), "avance", json!({})),
    ]);

    if !is_project_scope {
        champs.push(field(
            "easy:aistudio.autoApproveCdpPrompt",
            "cfg.group.rules",
            "cfg.aistudio_auto_approve.label",
            &state.t("cfg.aistudio_auto_approve.help", &[]),
            "oui-non",
            with_default(get_val(&easy, "aistudio.autoApproveCdpPrompt"), "False"),
            None,
            "essentiel",
            json!({}),
        ));
        champs.push(field(
            "easy:aistudio.hideRemoteDebuggingBanner",
            "cfg.group.rules",
            "cfg.aistudio_hide_banner.label",
            &state.t("cfg.aistudio_hide_banner.help", &[]),
            "oui-non",
            with_default(get_val(&easy, "aistudio.hideRemoteDebuggingBanner"), "False"),
            None,
            "essentiel",
            json!({}),
        ));
        let chosen = get_val(&easy, "agentTabsProfile");
        let mut names = crate::web_agent_sessions::profile_names();
        if !chosen.is_empty() && !names.contains(&chosen) {
            names.push(chosen.clone());
        }
        let mut choices = vec![json!({ "v": "", "l": state.t("cfg.agent_tabs_profile.beside", &[]) })];
        choices.extend(names.iter().map(|n| json!({ "v": n, "l": n })));
        champs.push(field(
            "easy:agentTabsProfile",
            "cfg.group.rules",
            "cfg.agent_tabs_profile.label",
            &state.t("cfg.agent_tabs_profile.help", &[]),
            "choix",
            chosen,
            None,
            "essentiel",
            json!({ "choix": choices }),
        ));
    }

    // 5. Automation & Drive Sync (global only)
    if !is_project_scope {
        champs.extend([
            field("easy:ui.trayIcon", "cfg.group.auto", "cfg.tray_icon.label", &state.t("cfg.tray_icon.help", &[]), "oui-non", with_default(get_val(&easy, "ui.trayIcon"), "True"), None, "essentiel", json!({})),
            field("easy:ui.port", "cfg.group.auto", "cfg.ui_port.label", &state.t("cfg.ui_port.help", &[]), "nombre", with_default(get_val(&easy, "ui.port"), "0"), None, "avance", json!({ "min": 0, "max": 65535 })),
            field("easy:ui.host", "cfg.group.auto", "cfg.ui_host.label", &state.t("cfg.ui_host.help", &[]), "texte", with_default(get_val(&easy, "ui.host"), "127.0.0.1"), None, "avance", json!({})),
            field("easy:ui.allowedHosts", "cfg.group.auto", "cfg.ui_allowed_hosts.label", &state.t("cfg.ui_allowed_hosts.help", &[]), "liste", get_val(&easy, "ui.allowedHosts"), None, "avance", json!({})),
            field("easy:ui.embedOrigins", "cfg.group.auto", "cfg.ui_embed_origins.label", &state.t("cfg.ui_embed_origins.help", &[]), "liste", get_val(&easy, "ui.embedOrigins"), None, "avance", json!({})),
            field("easy:ui.corsOrigins", "cfg.group.auto", "cfg.ui_cors_origins.label", &state.t("cfg.ui_cors_origins.help", &[]), "liste", get_val(&easy, "ui.corsOrigins"), None, "avance", json!({})),
            field("bac:superviseur.extinctionAuto", "cfg.group.auto", "cfg.auto_off.label", &state.t("cfg.auto_off.help", &[]), "oui-non", with_default(get_val(&bac, "superviseur.extinctionAuto"), "True"), None, "essentiel", json!({})),
            field("bac:superviseur.delaiMinutes", "cfg.group.auto", "cfg.idle_min.label", &state.t("cfg.idle_min.help", &[]), "nombre", with_default(get_val(&bac, "superviseur.delaiMinutes"), "15"), None, "essentiel", json!({ "min": 2, "max": 240 })),
            field("bac:superviseur.demarrageWindows", "cfg.group.auto", "cfg.win_startup.label", &state.t("cfg.win_startup.help", &[]), "oui-non", with_default(get_val(&bac, "superviseur.demarrageWindows"), "True"), None, "avance", json!({})),
            field("bac:drive.distant", "cfg.group.auto", "cfg.rclone_remote.label", &state.t("cfg.rclone_remote.help", &[]), "texte", get_val(&bac, "drive.distant"), None, "avance", json!({})),
            field("bac:drive.sauvegardes", "cfg.group.auto", "cfg.backups_dir.label", &state.t("cfg.backups_dir.help", &[]), "dossier", get_val(&bac, "drive.sauvegardes"), None, "avance", json!({})),
            field("bac:drive.maxSuppressions", "cfg.group.auto", "cfg.max_deletes.label", &state.t("cfg.max_deletes.help", &[]), "nombre", with_default(get_val(&bac, "drive.maxSuppressions"), "50"), None, "avance", json!({ "min": 0, "max": 100000 })),
        ]);
    }

    let prefs = state.get_ui_prefs();
    let chosen_theme = state.current_theme();
    let last_dir = prefs
        .get("dernierDossier")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let reg = load_supervisor_settings();
    let mut recents = load_recent_projects();
    if !reg.work_dir.is_empty() && !recents.contains(&reg.work_dir) {
        recents.push(reg.work_dir);
    }

    let favoris: Vec<String> = prefs
        .get("favoris")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let update = state.update_info.read().unwrap().clone();

    let proj_task_names: std::collections::HashSet<String> = proj_overrides
        .get("rules")
        .and_then(|r| r.get("tasks"))
        .and_then(|t| t.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.get("name").and_then(|x| x.as_str()).map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let global_task_names: std::collections::HashSet<String> = global_easy
        .get("rules")
        .and_then(|r| r.get("tasks"))
        .and_then(|t| t.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.get("name").and_then(|x| x.as_str()).map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let effective_rules = if let Some(ref p) = project_path {
        crate::config::load_rules_for_project(p)
    } else {
        crate::config::load_rules()
    };
    let effective_tasks = effective_rules.tasks.clone();
    let host_tasks: Vec<Value> = effective_tasks
        .into_iter()
        .map(|t| {
            let in_proj = proj_task_names.contains(&t.name);
            let in_global = global_task_names.contains(&t.name);
            json!({
                "name": t.name,
                "program": t.program,
                "args": t.args.join(" "),
                "policy": t.policy,
                "inherited": is_project_scope && !in_proj,
                "overridden": is_project_scope && in_proj && in_global,
                "projectOnly": is_project_scope && in_proj && !in_global,
            })
        })
        .collect();

    let proj_mcp_names: std::collections::HashSet<String> = proj_overrides
        .get("mcpServers")
        .and_then(|v| v.as_object())
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    let global_mcp_names: std::collections::HashSet<String> = global_easy
        .get("mcpServers")
        .and_then(|v| v.as_object())
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    let effective_mcp = if let Some(ref p) = project_path {
        crate::config::load_mcp_servers_for_project(p)
    } else {
        crate::config::load_mcp_servers()
    };
    let mut mcp_names: Vec<String> = effective_mcp.keys().cloned().collect();
    mcp_names.sort_by_key(|a| a.to_ascii_lowercase());
    let mcp_servers: Vec<Value> = mcp_names
        .iter()
        .map(|name| {
            let cfg = &effective_mcp[name];
            let in_proj = proj_mcp_names.contains(name);
            let in_global = global_mcp_names.contains(name);
            let mut summary = crate::mcp_hub::server_ui_summary(cfg);
            if let Some(obj) = summary.as_object_mut() {
                obj.insert("name".into(), json!(name));
                obj.insert("inherited".into(), json!(is_project_scope && !in_proj));
                obj.insert("overridden".into(), json!(is_project_scope && in_proj && in_global));
                obj.insert("projectOnly".into(), json!(is_project_scope && in_proj && !in_global));
            }
            summary
        })
        .collect();

    let discovered_mcp_servers: Vec<Value> = crate::mcp_hub::discover_machine_mcp_servers(
        project_path.as_deref(),
        &effective_rules.mcp_config_files,
        effective_rules.auto_discover_mcp,
    )
    .into_iter()
    .map(|d| {
        let already = effective_mcp
            .keys()
            .any(|k| k.eq_ignore_ascii_case(&d.name));
        let mut summary = crate::mcp_hub::server_ui_summary(&d.config);
        if let Some(obj) = summary.as_object_mut() {
            obj.insert("name".into(), json!(d.name));
            obj.insert("harness".into(), json!(d.harness));
            obj.insert("sourcePath".into(), json!(d.source_path));
            obj.insert("projectMatch".into(), json!(d.project_match));
            obj.insert("alreadyConfigured".into(), json!(already));
        }
        summary
    })
    .collect();

    let proj_lsp_names: std::collections::HashSet<String> = proj_overrides
        .get("lspServers")
        .and_then(|v| v.as_object())
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    let global_lsp_names: std::collections::HashSet<String> = global_easy
        .get("lspServers")
        .and_then(|v| v.as_object())
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    let effective_lsp = if let Some(ref p) = project_path {
        crate::config::load_lsp_servers_for_project(p)
    } else {
        crate::config::load_lsp_servers()
    };
    let mut lsp_names: Vec<String> = effective_lsp.keys().cloned().collect();
    lsp_names.sort_by_key(|a| a.to_ascii_lowercase());
    let lsp_servers: Vec<Value> = lsp_names
        .iter()
        .map(|name| {
            let cfg = &effective_lsp[name];
            let in_proj = proj_lsp_names.contains(name);
            let in_global = global_lsp_names.contains(name);
            let mut summary = crate::lsp::lsp_server_ui_summary(cfg);
            if let Some(obj) = summary.as_object_mut() {
                obj.insert("name".into(), json!(name));
                obj.insert("inherited".into(), json!(is_project_scope && !in_proj));
                obj.insert("overridden".into(), json!(is_project_scope && in_proj && in_global));
                obj.insert("projectOnly".into(), json!(is_project_scope && in_proj && !in_global));
            }
            summary
        })
        .collect();
    let detected_lsp_servers: Vec<Value> = crate::lsp::detected_builtin_lsp_servers()
        .into_iter()
        .map(|mut item| {
            let nm = item["name"].as_str().unwrap_or("").to_string();
            let already = effective_lsp.keys().any(|k| k.eq_ignore_ascii_case(&nm));
            if let Some(obj) = item.as_object_mut() {
                obj.insert("alreadyConfigured".into(), json!(already));
            }
            item
        })
        .collect();

    let projects_list = collect_known_projects(&global_easy, project_param);
    let project_display = project_path
        .as_deref()
        .map(crate::config::canonical_project_display)
        .unwrap_or_default();

    let configured_mcp_set: std::collections::HashSet<String> =
        effective_mcp.keys().cloned().collect();
    let computer_use_presets = crate::mcp_hub::computer_use_presets_ui(&configured_mcp_set);
    let computer_use_env = json!({
        "interactiveDesktop": crate::platform::has_interactive_desktop(),
        "ocrEngine": crate::mcp_hub::local_ocr_engine_name(),
        "os": std::env::consts::OS,
    });

    Json(json!({
        "version": APP_VERSION,
        "scope": if is_project_scope { "project" } else { "global" },
        "project": project_display,
        "overrideCount": if is_project_scope { crate::config::count_project_overrides(&proj_overrides) } else { 0 },
        "projects": projects_list,
        "champs": champs,
        "themes": *state.themes,
        "theme": chosen_theme,
        "langue": state.current_lang(),
        "dossier": last_dir,
        "ffmpeg": state.has_ffmpeg,
        "recents": recents,
        "favoris": favoris,
        "prefs": prefs,
        "update": update,
        "hostTasks": host_tasks,
        "mcpServers": mcp_servers,
        "discoveredMcpServers": discovered_mcp_servers,
        "computerUsePresets": computer_use_presets,
        "computerUseEnv": computer_use_env,
        "lspServers": lsp_servers,
        "detectedLspServers": detected_lsp_servers,
    }))
    .into_response()
}

fn set_nested(obj: &mut Map<String, Value>, dotted: &str, val: Value) {
    let parts: Vec<&str> = dotted.split('.').collect();
    if parts.len() == 1 {
        obj.insert(parts[0].to_string(), val);
        return;
    }
    let entry = obj
        .entry(parts[0].to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    if let Some(sub) = entry.as_object_mut() {
        set_nested(sub, &parts[1..].join("."), val);
    }
}

async fn sync_live_tunnel_mode(state: &UiState, target_project: Option<&Path>) {
    let target_norm = target_project.map(crate::config::normalize_project_key);
    let mut touched_funnel = false;
    for rec in state.list_instances() {
        if rec.project.is_empty() {
            continue;
        }
        let rec_path = Path::new(&rec.project);
        if let Some(ref tn) = target_norm {
            if crate::config::normalize_project_key(rec_path) != *tn {
                continue;
            }
        }
        let mode = crate::config::effective_tunnel_mode_for_folder(&rec.project);
        if mode == "funnel" {
            touched_funnel = true;
        }
        let _ = state
            .call_mcp_admin(
                "set-tunnel",
                Some(json!({ "mode": mode, "persist": false })),
                rec.port,
            )
            .await;
    }
    if touched_funnel {
        refresh_funnel_routes(state).await;
    }
}

async fn sync_live_project_settings(state: &UiState, target_project: Option<&Path>) {
    let target_norm = target_project.map(crate::config::normalize_project_key);
    let bac_global = load_json_object(&crate::config::sandbox_config_file());
    let bac_global_wt = bac_global
        .get("worktreeParSeance")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    for rec in state.list_instances() {
        if rec.project.is_empty() {
            continue;
        }
        let rec_path = Path::new(&rec.project);
        if let Some(ref tn) = target_norm {
            if crate::config::normalize_project_key(rec_path) != *tn {
                continue;
            }
        }
        let eff = crate::config::effective_config_for_project(rec_path);
        let mut patch = Map::new();
        let ro = eff.get("readOnly").and_then(|v| v.as_bool()).unwrap_or(false);
        patch.insert("readOnly".to_string(), Value::Bool(ro));
        let apn = eff.get("allowPrivateNetwork").and_then(|v| v.as_bool()).unwrap_or(false);
        patch.insert("allowPrivateNetwork".to_string(), Value::Bool(apn));
        let budget = eff
            .get("budgetAppelMs")
            .and_then(|v| v.as_u64())
            .unwrap_or(15_000)
            .clamp(3_000, 60_000);
        patch.insert("budgetAppelMs".to_string(), json!(budget));
        let has_wt_override = eff.get("worktreeIsolation").and_then(|v| v.as_bool()).is_some()
            || eff
                .get("sandbox")
                .and_then(|s| s.get("worktreeParSeance"))
                .and_then(|v| v.as_bool())
                .is_some();
        let wt = if has_wt_override {
            crate::config::effective_worktree_isolation(&eff)
        } else if rec.sandbox {
            bac_global_wt
        } else {
            false
        };
        patch.insert("worktreeIsolation".to_string(), Value::Bool(wt));
        if !rec.sandbox {
            let ds = eff.get("disableShell").and_then(|v| v.as_bool()).unwrap_or(true);
            patch.insert("disableShell".to_string(), Value::Bool(ds));
            let sj = eff.get("skipJail").and_then(|v| v.as_bool()).unwrap_or(false);
            patch.insert("skipJail".to_string(), Value::Bool(sj));
        }
        patch.insert("persist".to_string(), Value::Bool(false));
        patch.insert("syncFromConfig".to_string(), Value::Bool(true));
        let _ = state
            .call_mcp_admin("settings", Some(Value::Object(patch)), rec.port)
            .await;
    }
}

async fn handle_ui_save_settings(state: &UiState, body: &Bytes) -> Response {
    let payload: Map<String, Value> = serde_json::from_slice(body).unwrap_or_default();
    let project_param = payload
        .get("_project")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let project_path = project_param.as_deref().map(PathBuf::from);

    if let Some(ref proj_p) = project_path {
        if payload.get("_resetAll").and_then(|v| v.as_bool()) == Some(true) {
            if let Err(e) = crate::config::update_project_overrides(proj_p, |m| m.clear()) {
                return save_failed(e);
            }
            sync_live_project_settings(state, Some(proj_p)).await;
            sync_live_tunnel_mode(state, Some(proj_p)).await;
            return Json(json!({
                "ok": true,
                "recharger": true,
                "message": state.t("srv.save.project_reset_all", &[])
            }))
            .into_response();
        }
        if let Some(reset_key) = payload
            .get("_resetKey")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let (nested_key, need_sync, need_tunnel_sync) = if let Some(rest) = reset_key.strip_prefix("bac:") {
                (
                    format!("sandbox.{rest}"),
                    matches!(rest, "worktreeParSeance" | "autoriserReseauLocal"),
                    false,
                )
            } else {
                let rest = reset_key.strip_prefix("easy:").unwrap_or(reset_key);
                (
                    rest.to_string(),
                    matches!(
                        rest,
                        "readOnly"
                            | "disableShell"
                            | "skipJail"
                            | "allowPrivateNetwork"
                            | "budgetAppelMs"
                            | "worktreeIsolation"
                            | "rules.autoApproveRequests"
                    ),
                    rest == "tunnel",
                )
            };
            if let Err(e) = crate::config::update_project_overrides(proj_p, |m| {
                crate::config::remove_nested_value(m, &nested_key);
            }) {
                return save_failed(e);
            }
            if need_sync {
                sync_live_project_settings(state, Some(proj_p)).await;
            }
            if need_tunnel_sync {
                sync_live_tunnel_mode(state, Some(proj_p)).await;
            }
            return Json(json!({
                "ok": true,
                "recharger": true,
                "message": state.t("srv.save.project_reset_key", &[])
            }))
            .into_response();
        }
        if let Some(preset) = payload
            .get("_preset")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let valid = matches!(preset, "inherit" | "audit" | "dev" | "full" | "unrestricted");
            if !valid {
                return Json(json!({ "ok": false, "erreurs": ["Unknown preset"] })).into_response();
            }
            if let Err(e) = crate::config::update_project_overrides(proj_p, |m| match preset {
                "inherit" => m.clear(),
                "audit" => {
                    m.insert("readOnly".into(), Value::Bool(true));
                    m.insert("disableShell".into(), Value::Bool(true));
                    m.insert("trustMode".into(), Value::String("standard".into()));
                    crate::config::set_nested_value(m, "rules.autoApproveRequests", Value::String("off".into()));
                }
                "dev" => {
                    m.insert("readOnly".into(), Value::Bool(false));
                    m.insert("trustMode".into(), Value::String("undoable".into()));
                }
                "full" => {
                    m.insert("readOnly".into(), Value::Bool(false));
                    m.insert("trustMode".into(), Value::String("full".into()));
                }
                "unrestricted" => {
                    m.insert("readOnly".into(), Value::Bool(false));
                    m.insert("disableShell".into(), Value::Bool(false));
                    m.insert("skipJail".into(), Value::Bool(true));
                    m.insert("allowPrivateNetwork".into(), Value::Bool(true));
                    m.insert("trustMode".into(), Value::String("full".into()));
                    crate::config::set_nested_value(m, "rules.blockUnsafeGit", Value::Bool(false));
                    crate::config::set_nested_value(m, "rules.allowSecretFiles", Value::Bool(true));
                    crate::config::set_nested_value(m, "rules.allowUnsafeHostGit", Value::Bool(true));
                    crate::config::set_nested_value(m, "rules.autoApproveRequests", Value::String("session".into()));
                }
                _ => {}
            }) {
                return save_failed(e);
            }
            sync_live_project_settings(state, Some(proj_p)).await;
            if preset == "inherit" {
                sync_live_tunnel_mode(state, Some(proj_p)).await;
            }
            return Json(json!({
                "ok": true,
                "recharger": true,
                "message": state.t("srv.save.project_preset", &[("preset", state.t(&format!("ui.settings.preset_{preset}"), &[]))])
            }))
            .into_response();
        }
        if let Some(clone_from) = payload
            .get("_cloneFrom")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let global = load_config();
            let src_ov = crate::config::load_project_overrides_from(&global, Path::new(clone_from));
            if let Err(e) = crate::config::update_project_overrides(proj_p, |m| {
                *m = src_ov;
            }) {
                return save_failed(e);
            }
            sync_live_project_settings(state, Some(proj_p)).await;
            sync_live_tunnel_mode(state, Some(proj_p)).await;
            return Json(json!({
                "ok": true,
                "recharger": true,
                "message": state.t("srv.save.project_cloned", &[])
            }))
            .into_response();
        }
    } else if let Some(preset) = payload
        .get("_preset")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let valid = matches!(preset, "audit" | "dev" | "full" | "unrestricted");
        if !valid {
            return Json(json!({ "ok": false, "erreurs": ["Unknown preset"] })).into_response();
        }
        let lock = crate::config::settings_lock();
        let mut g = load_json_object(&config_file());
        match preset {
            "audit" => {
                g.insert("readOnly".into(), Value::Bool(true));
                g.insert("disableShell".into(), Value::Bool(true));
                g.insert("trustMode".into(), Value::String("standard".into()));
                set_nested(&mut g, "rules.autoApproveRequests", Value::String("off".into()));
            }
            "dev" => {
                g.insert("readOnly".into(), Value::Bool(false));
                g.insert("trustMode".into(), Value::String("undoable".into()));
            }
            "full" => {
                g.insert("readOnly".into(), Value::Bool(false));
                g.insert("trustMode".into(), Value::String("full".into()));
            }
            "unrestricted" => {
                g.insert("readOnly".into(), Value::Bool(false));
                g.insert("disableShell".into(), Value::Bool(false));
                g.insert("skipJail".into(), Value::Bool(true));
                g.insert("allowPrivateNetwork".into(), Value::Bool(true));
                g.insert("trustMode".into(), Value::String("full".into()));
                set_nested(&mut g, "rules.blockUnsafeGit", Value::Bool(false));
                set_nested(&mut g, "rules.allowSecretFiles", Value::Bool(true));
                set_nested(&mut g, "rules.allowUnsafeHostGit", Value::Bool(true));
                set_nested(&mut g, "rules.autoApproveRequests", Value::String("session".into()));
            }
            _ => {}
        }
        let cfg_p = config_file();
        crate::config::keep_backup(&cfg_p);
        if let Ok(bytes) = serde_json::to_vec_pretty(&Value::Object(g)) {
            if let Err(e) = write_atomic(&cfg_p, &bytes, false) {
                return save_failed(e);
            }
            crate::config::invalidate_config_caches();
        }
        drop(lock);
        sync_live_project_settings(state, None).await;
        return Json(json!({
            "ok": true,
            "recharger": true,
            "message": state.t("srv.save.global_preset", &[("preset", state.t(&format!("ui.settings.preset_{preset}"), &[]))])
        }))
        .into_response();
    }

    let lock = crate::config::settings_lock();
    let mut easy = load_json_object(&config_file());
    let mut proj_patch_entries: Vec<(String, Value)> = Vec::new();
    let bac_path = crate::config::sandbox_config_file();
    let mut bac = load_json_object(&bac_path);
    let mut touched_easy = false;
    let mut touched_bac = false;
    let mut live_sync_needed = false;
    let mut tunnel_sync_needed = false;
    let mut tray_setting_touched = false;
    let mut hide_banner_enabled = false;
    let mut startup_extra = String::new();

    let mut errors: Vec<String> = Vec::new();
    for (k, v) in payload {
        if k.starts_with('_') {
            continue;
        }
        if k == "easy:lecture" {
            let map_val: Result<Map<String, Value>, _> = match v {
                Value::Object(m) => Ok(m),
                Value::String(s) if s.trim().is_empty() => Ok(Map::new()),
                Value::String(s) => serde_json::from_str::<Map<String, Value>>(&s),
                _ => Ok(Map::new()),
            };
            let lbl = state.t("cfg.read_folders.label", &[]);
            match map_val {
                Err(e) => errors.push(state.t("err.field_custom", &[("label", lbl), ("err", e.to_string())])),
                Ok(raw_map) => {
                    let mut clean = Map::new();
                    for (alias, pv) in raw_map {
                        let a = alias.trim().to_string();
                        let p_raw = pv.as_str().unwrap_or("").trim().to_string();
                        if a.is_empty() && p_raw.is_empty() {
                            continue;
                        }
                        let valid_alias = !a.is_empty()
                            && a.len() <= 40
                            && a.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-');
                        if !valid_alias {
                            errors.push(state.t("err.field_alias_invalid", &[("label", lbl.clone()), ("alias", a)]));
                            continue;
                        }
                        let expanded = crate::config::expand_env_vars(&p_raw);
                        if expanded.is_empty() || !std::path::Path::new(&expanded).is_dir() {
                            errors.push(state.t("err.field_dir_not_found", &[("label", lbl.clone()), ("path", expanded)]));
                            continue;
                        }
                        let resolved = fs::canonicalize(&expanded)
                            .map(|p| {
                                let s = p.to_string_lossy().into_owned();
                                s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
                            })
                            .unwrap_or(expanded);
                        clean.insert(a, Value::String(resolved));
                    }
                    if errors.is_empty() {
                        if project_path.is_some() {
                            proj_patch_entries.push(("lecture".to_string(), Value::Object(clean)));
                        } else {
                            easy.insert("lecture".to_string(), Value::Object(clean));
                        }
                        touched_easy = true;
                    }
                }
            }
            continue;
        }
        let s = match v {
            Value::String(st) => st,
            Value::Bool(b) => if b { "True" } else { "False" }.to_string(),
            Value::Number(n) => n.to_string(),
            _ => continue,
        };
        let parsed_val = if s == "True" || s == "true" {
            Value::Bool(true)
        } else if s == "False" || s == "false" {
            Value::Bool(false)
        } else if let Ok(n) = s.parse::<i64>() {
            json!(n)
        } else {
            json!(s)
        };
        if let Some(rest) = k.strip_prefix("easy:") {
            if matches!(
                rest,
                "readOnly"
                    | "disableShell"
                    | "skipJail"
                    | "allowPrivateNetwork"
                    | "budgetAppelMs"
                    | "worktreeIsolation"
                    | "rules.autoApproveRequests"
            ) {
                live_sync_needed = true;
            }
            if rest == "tunnel" {
                tunnel_sync_needed = true;
            }
            let val_to_write = if matches!(
                rest,
                "rules.skillDirs"
                    | "rules.mcpConfigFiles"
                    | "rules.blockedPaths"
                    | "rules.readOnlyFiles"
                    | "rules.warnOnRead"
                    | "rules.blockedCommands"
            ) {
                let items: Vec<Value> = split_comma_list(&s)
                    .into_iter()
                    .map(Value::String)
                    .collect();
                Value::Array(items)
            } else if matches!(rest, "ui.embedOrigins" | "ui.corsOrigins" | "ui.allowedHosts") {
                let items: Vec<Value> = split_origin_list(&s)
                    .into_iter()
                    .map(Value::String)
                    .collect();
                Value::Array(items)
            } else if matches!(
                rest,
                "agentTabsProfile"
                    | "rules.extraInstructions"
                    | "rules.preToolHook"
                    | "rules.postToolHook"
                    | "registre"
                    | "driveGemini"
                    | "ui.host"
                    | "tunnel"
            ) {
                Value::String(s.clone())
            } else if rest == "ui.port" {
                let n = s.trim().parse::<i64>().unwrap_or(-1);
                if !(0..=65535).contains(&n) || (n > 0 && n < 1024) {
                    let lbl = state.t("cfg.ui_port.label", &[]);
                    errors.push(state.t("err.field_int_range", &[("label", lbl), ("min", "0".into()), ("max", "65535".into())]));
                    continue;
                }
                json!(n)
            } else if rest == "portFunnel" {
                let raw = s.trim();
                if !matches!(raw, "auto" | "443" | "8443" | "10000") {
                    let lbl = state.t("cfg.funnel_port.label", &[]);
                    errors.push(state.t("err.field_unknown_choice", &[("label", lbl), ("val", raw.to_string())]));
                    continue;
                }
                Value::String(raw.to_string())
            } else if rest == "trustMode" {
                let raw = s.trim();
                if !matches!(raw, "standard" | "undoable" | "full") {
                    let lbl = state.t("cfg.trust_mode.label", &[]);
                    errors.push(state.t("err.field_unknown_choice", &[("label", lbl), ("val", raw.to_string())]));
                    continue;
                }
                Value::String(raw.to_string())
            } else if rest == "rules.autoApproveRequests" {
                let raw = s.trim();
                if !matches!(raw, "off" | "safe" | "session") {
                    let lbl = state.t("cfg.auto_approve.label", &[]);
                    errors.push(state.t("err.field_unknown_choice", &[("label", lbl), ("val", raw.to_string())]));
                    continue;
                }
                Value::String(raw.to_string())
            } else if rest == "budgetAppelMs" {
                let n = s.trim().parse::<i64>().unwrap_or(-1);
                if !(3000..=60000).contains(&n) {
                    let lbl = state.t("cfg.budget_ms.label", &[]);
                    errors.push(state.t("err.field_int_range", &[("label", lbl), ("min", "3000".into()), ("max", "60000".into())]));
                    continue;
                }
                json!(n)
            } else if rest == "historyMaxChanges" {
                let n = s.trim().parse::<i64>().unwrap_or(-1);
                if !(10..=10000).contains(&n) {
                    let lbl = state.t("cfg.history_max.label", &[]);
                    errors.push(state.t("err.field_int_range", &[("label", lbl), ("min", "10".into()), ("max", "10000".into())]));
                    continue;
                }
                json!(n)
            } else {
                if rest == "rules.instructionsFile" {
                    let raw = s.trim();
                    if !raw.is_empty() {
                        if raw.contains('\0') || raw.contains('\n') || raw.contains('\r') {
                            let lbl = state.t("cfg.instructions_file.label", &[]);
                            errors.push(state.t("err.field_file_not_found", &[("label", lbl), ("path", raw.to_string())]));
                            continue;
                        }
                        let expanded = crate::config::expand_env_vars(raw);
                        let p = std::path::Path::new(&expanded);
                        // Relative paths (e.g. "AGENTS.md", ".claude/rappel.md") resolve per opened project at runtime,
                        // so always allow saving them in global or project settings without requiring an absolute path.
                        if p.is_absolute() && !p.is_file() {
                            let lbl = state.t("cfg.instructions_file.label", &[]);
                            errors.push(state.t("err.field_file_not_found", &[("label", lbl), ("path", expanded)]));
                            continue;
                        }
                    }
                    Value::String(raw.to_string())
                } else {
                    parsed_val
                }
            };
            if project_path.is_some() {
                proj_patch_entries.push((rest.to_string(), val_to_write));
            } else {
                if rest == "ui.trayIcon" {
                    tray_setting_touched = true;
                }
                if rest == "aistudio.hideRemoteDebuggingBanner" && val_to_write.as_bool() == Some(true) {
                    hide_banner_enabled = true;
                }
                set_nested(&mut easy, rest, val_to_write);
            }
            touched_easy = true;
        } else if let Some(rest) = k.strip_prefix("bac:") {
            let is_proj_bac = project_path.is_some();
            if is_proj_bac && !crate::sandbox::PER_PROJECT_SANDBOX_KEYS.contains(&rest) {
                continue;
            }
            let validated_val: Option<Value> = if rest == "outils" {
                let raw = s.trim();
                if !raw.is_empty() {
                    let expanded = crate::config::expand_env_vars(raw);
                    if !std::path::Path::new(&expanded).is_dir() {
                        let lbl = state.t("cfg.tools_dir.label", &[]);
                        errors.push(state.t("err.field_dir_not_found", &[("label", lbl), ("path", expanded)]));
                        continue;
                    }
                }
                Some(Value::String(raw.to_string()))
            } else if rest == "moteur" {
                let raw = s.trim();
                if !crate::sandbox::VALID_SANDBOX_ENGINES.contains(&raw) {
                    let lbl = state.t("cfg.sandbox_engine.label", &[]);
                    errors.push(state.t("err.field_unknown_choice", &[("label", lbl), ("val", raw.to_string())]));
                    continue;
                }
                Some(Value::String(raw.to_string()))
            } else if rest == "binaireConteneur" {
                let raw = s.trim();
                if raw.contains('\n') || raw.contains('\r') || raw.contains('\0') {
                    errors.push(state.t("err.field_pattern", &[
                        ("label", state.t("cfg.sandbox_custom_cli.label", &[])),
                        ("help", state.t("cfg.sandbox_custom_cli.help", &[])),
                    ]));
                    continue;
                }
                Some(Value::String(raw.to_string()))
            } else if rest == "wslReseau" {
                let raw = s.trim();
                if !matches!(raw, "none" | "shared") {
                    let lbl = state.t("cfg.sandbox_wsl_net.label", &[]);
                    errors.push(state.t("err.field_unknown_choice", &[("label", lbl), ("val", raw.to_string())]));
                    continue;
                }
                Some(Value::String(raw.to_string()))
            } else if matches!(rest, "conteneurTravail" | "conteneurGarde" | "volumeCaches" | "wslDistro") {
                let raw = s.trim();
                let valid = !raw.is_empty()
                    && raw.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
                    && raw.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'));
                if !valid {
                    let (lk, hk) = match rest {
                        "conteneurTravail" => ("cfg.work_container.label", "cfg.work_container.help"),
                        "conteneurGarde" => ("cfg.guard_container.label", "cfg.guard_container.help"),
                        "wslDistro" => ("cfg.sandbox_wsl_distro.label", "cfg.sandbox_wsl_distro.help"),
                        _ => ("cfg.caches_volume.label", "cfg.caches_volume.help"),
                    };
                    errors.push(state.t("err.field_pattern", &[("label", state.t(lk, &[])), ("help", state.t(hk, &[]))]));
                    continue;
                }
                Some(Value::String(raw.to_string()))
            } else if rest == "cpus" {
                let max_cpus = std::thread::available_parallelism()
                    .map(|n| n.get() as i64)
                    .unwrap_or(64);
                let n = s.trim().parse::<i64>().unwrap_or(-1);
                if !(1..=max_cpus).contains(&n) {
                    let lbl = state.t("cfg.cpus.label", &[]);
                    errors.push(state.t("err.field_int_range", &[("label", lbl), ("min", "1".into()), ("max", max_cpus.to_string())]));
                    continue;
                }
                Some(json!(n))
            } else if rest == "memoire" {
                let raw = s.trim();
                let valid = raw.len() >= 2
                    && matches!(raw.as_bytes().last(), Some(b'm' | b'g'))
                    && raw[..raw.len() - 1].chars().all(|c| c.is_ascii_digit());
                if !valid {
                    errors.push(state.t("err.field_pattern", &[("label", state.t("cfg.memory.label", &[])), ("help", state.t("cfg.memory.help", &[]))]));
                    continue;
                }
                Some(Value::String(raw.to_string()))
            } else if rest == "image" {
                let raw = s.trim();
                let valid = !raw.is_empty()
                    && raw.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | ':' | '-'));
                if !valid {
                    errors.push(state.t("err.field_pattern", &[("label", state.t("cfg.image.label", &[])), ("help", state.t("cfg.image.help", &[]))]));
                    continue;
                }
                Some(Value::String(raw.to_string()))
            } else {
                if !is_proj_bac && rest == "superviseur.demarrageWindows" {
                    let res = ensure_startup_entry(parsed_val.as_bool().unwrap_or(false));
                    startup_extra = format!(" ({res})");
                }
                Some(parsed_val)
            };
            if let Some(val_to_write) = validated_val {
                if rest == "worktreeParSeance" {
                    live_sync_needed = true;
                }
                if is_proj_bac {
                    proj_patch_entries.push((format!("sandbox.{rest}"), val_to_write));
                    touched_easy = true;
                } else {
                    set_nested(&mut bac, rest, val_to_write);
                    touched_bac = true;
                }
            }
        }
    }
    if !errors.is_empty() {
        return Json(json!({ "ok": false, "erreurs": errors })).into_response();
    }

    if touched_easy {
        if let Some(ref proj_p) = project_path {
            if let Err(e) = crate::config::update_project_overrides_locked(proj_p, |m| {
                for (rk, rv) in proj_patch_entries {
                    crate::config::set_nested_value(m, &rk, rv);
                }
            }) {
                return save_failed(e);
            }
        } else {
            let cfg_p = config_file();
            crate::config::keep_backup(&cfg_p);
            if let Ok(bytes) = serde_json::to_vec_pretty(&Value::Object(easy)) {
                if let Err(e) = write_atomic(&cfg_p, &bytes, false) {
                    return save_failed(e);
                }
                crate::config::invalidate_config_caches();
            }
            if tray_setting_touched {
                notify_native_ui(NativeUiCommand::SyncTray);
            }
            if hide_banner_enabled {
                state.aistudio.dismiss_remote_debugging_banners();
            }
        }
    }
    if touched_bac {
        if let Some(parent) = bac_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        crate::config::keep_backup(&bac_path);
        if let Ok(bytes) = serde_json::to_vec_pretty(&Value::Object(bac)) {
            if let Err(e) = write_atomic(&bac_path, &bytes, false) {
                return save_failed(e);
            }
        }
    }
    drop(lock);
    if live_sync_needed {
        sync_live_project_settings(state, project_path.as_deref()).await;
    }
    if tunnel_sync_needed {
        sync_live_tunnel_mode(state, project_path.as_deref()).await;
    }

    Json(json!({
        "ok": true,
        "overridden": project_path.is_some(),
        "message": state.t("srv.save.ok", &[("extra", startup_extra)])
    }))
    .into_response()
}

fn handle_ui_config_readonly(state: &UiState) -> Response {
    let prefs = state.get_ui_prefs();
    let chosen_theme = state.current_theme();
    Json(json!({
        "readOnlyAuth": true,
        "version": APP_VERSION,
        "langue": state.current_lang(),
        "theme": chosen_theme,
        "themes": *state.themes,
        "prefs": {
            "density": prefs.get("density").cloned().unwrap_or(Value::Null),
            "reducedMotion": prefs.get("reducedMotion").cloned().unwrap_or(Value::Null),
        },
        "champs": [],
        "hostTasks": [],
        "mcpServers": [],
        "discoveredMcp": [],
        "lspServers": [],
        "detectedLsp": [],
        "computerUsePresets": [],
    }))
    .into_response()
}

async fn handle_ui_mcp(state: &UiState, query: &HashMap<String, String>, read_only_auth: bool) -> Response {
    let target_port = query
        .get("port")
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let sess = query.get("session").map(|s| s.as_str()).unwrap_or("");
    let lite = query.get("lite").map(|s| s == "1" || s == "true").unwrap_or(false);
    let mut all = state.list_instances();
    if target_port > 0 && !all.iter().any(|r| r.port == target_port) {
        state.invalidate_instances_cache();
        all = state.list_instances();
    }
    let permanentes = if lite { Vec::new() } else { build_permanentes_json(state, &all) };
    if all.is_empty() {
        return Json(json!({ "enMarche": false, "instances": [], "permanentes": permanentes })).into_response();
    }
    if target_port > 0 {
        if let Some(pos) = all.iter().position(|r| r.port == target_port) {
            let preferred = all.remove(pos);
            all.insert(0, preferred);
        }
    }
    let route = if sess.is_empty() {
        "dashboard".to_string()
    } else {
        format!(
            "dashboard?session={}",
            percent_encoding::utf8_percent_encode(sess, percent_encoding::NON_ALPHANUMERIC)
        )
    };
    let mut picked: Option<(AdminRecord, Value)> = None;
    let mut last_err = String::new();
    for cand in all.clone() {
        match state.call_mcp_admin(&route, None, cand.port).await {
            Ok(Some(v)) => {
                picked = Some((cand, v));
                break;
            }
            Ok(None) => {}
            Err(e) => {
                last_err = e.to_string();
                let still_alive = is_process_alive(cand.pid)
                    || crate::platform::listening_pid(cand.port) == Some(cand.pid);
                if !still_alive {
                    let p = crate::config::admin_file(cand.port);
                    if let Ok(meta) = fs::metadata(&p) {
                        if meta.modified().ok().and_then(|m| m.elapsed().ok()).is_some_and(|el| el.as_secs() > 15) {
                            let _ = fs::remove_file(&p);
                            all.retain(|r| r.port != cand.port);
                            state.invalidate_instances_cache();
                        }
                    }
                }
            }
        }
    }
    let permanentes_out: Vec<Value> = if read_only_auth {
        permanentes
            .into_iter()
            .map(|mut p| {
                if let Some(m) = p.as_object_mut() {
                    m.insert("lien".into(), Value::Null);
                }
                p
            })
            .collect()
    } else {
        permanentes
    };
    let Some((target, d)) = picked else {
        if all.is_empty() {
            return Json(json!({ "enMarche": false, "readOnlyAuth": read_only_auth, "instances": [], "permanentes": permanentes_out })).into_response();
        }
        return Json(json!({
            "enMarche": false,
            "readOnlyAuth": read_only_auth,
            "instances": [],
            "permanentes": permanentes_out,
            "erreur": state.t("srv.err.mcp_down", &[("err", last_err)])
        }))
        .into_response();
    };

    let inst: Vec<Value> = if lite {
        Vec::new()
    } else {
        let global_cfg = load_config();
        all.iter()
            .map(|r| {
                let ov = if r.project.is_empty() {
                    Map::new()
                } else {
                    crate::config::load_project_overrides_from(&global_cfg, Path::new(&r.project))
                };
                let ov_count = crate::config::count_project_overrides(&ov);
                let ov_badges = crate::config::project_override_badges(&ov);
                let git_branch = if r.project.is_empty() {
                    None
                } else {
                    read_git_branch(Path::new(&r.project))
                };
                let has_custom_icon = !r.project.is_empty()
                    && crate::icon::has_project_icon(Path::new(&r.project));
                json!({
                    "port": r.port,
                    "dossier": r.project,
                    "sandbox": r.sandbox,
                    "actif": r.port == target.port,
                    "overrideCount": ov_count,
                    "overrideBadges": ov_badges,
                    "gitBranch": git_branch,
                    "hasCustomIcon": has_custom_icon,
                })
            })
            .collect()
    };

    Json(format_ui_mcp_json(state, &target, &d, inst, permanentes_out, read_only_auth)).into_response()
}

fn format_ui_mcp_json(
    state: &UiState,
    target: &AdminRecord,
    d: &Value,
    inst: Vec<Value>,
    permanentes_out: Vec<Value>,
    read_only_auth: bool,
) -> Value {
    let fmt_time = |iso: &str| {
        parse_local_datetime(iso)
            .map(|dt| dt.format("%H:%M:%S").to_string())
            .unwrap_or_else(|| iso.to_string())
    };

    let derniers: Vec<Value> = d["recentCalls"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .take(20)
        .map(|c| {
            json!({
                "id": c["id"],
                "ts": c["ts"],
                "heure": fmt_time(c["ts"].as_str().unwrap_or("")),
                "outil": c["tool"],
                "ok": c["ok"],
                "ms": c["ms"],
                "cible": c["cible"],
                "isBatch": c["isBatch"].as_bool().unwrap_or(false),
                "sessionId": c["sessionId"],
            })
        })
        .collect();

    let now_utc = chrono::Utc::now();
    let en_cours: Vec<Value> = d["activeCalls"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|c| {
            let ms = c["ms"]
                .as_u64()
                .filter(|&m| m > 0)
                .unwrap_or_else(|| {
                    c["debut"]
                        .as_str()
                        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                        .map(|dt| (now_utc - dt.with_timezone(&chrono::Utc)).num_milliseconds().max(0) as u64)
                        .unwrap_or(0)
                });
            json!({
                "id": c["id"],
                "outil": c["tool"],
                "cible": c["cible"],
                "debut": c["debut"],
                "ms": ms,
                "isBatch": c["isBatch"].as_bool().unwrap_or(false),
                "sessionId": c["sessionId"],
                "sessionLabel": c["sessionLabel"],
                "sessionTitle": c["sessionTitle"],
                "sessionDisplay": c["sessionDisplay"],
            })
        })
        .collect();

    let changements: Vec<Value> = d["changes"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|c| {
            json!({
                "id": c["id"],
                "heure": fmt_time(c["ts"].as_str().unwrap_or("")),
                "resume": c["summary"],
                "annule": c["undone"],
                "sessionId": c["sessionId"],
            })
        })
        .collect();

    let taches: Vec<Value> = d["jobs"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|j| j["status"].as_str() == Some("running"))
        .map(|j| json!({ "id": j["id"], "commande": j["command"] }))
        .collect();

    let tun_mode = d["tunnelMode"]
        .as_str()
        .unwrap_or("none")
        .trim()
        .to_ascii_lowercase();
    let raw_tun_err = d["tunnelError"].as_str().unwrap_or("").trim().to_string();
    let raw_mcp_url = d["mcpUrl"].as_str().unwrap_or("").trim().to_string();
    let raw_sse_url = d["sseUrl"].as_str().unwrap_or("").trim().to_string();
    let raw_local_mcp = d["localMcpUrl"].as_str().unwrap_or("").trim().to_string();
    let raw_local_sse = d["localSseUrl"].as_str().unwrap_or("").trim().to_string();

    let matching_perm = load_permanent_instances()
        .into_iter()
        .find(|p| p.port == target.port);
    let expected_slug = matching_perm.as_ref().map(|p| p.slug.as_str());
    let in_grace = {
        let map = state.perm_started_at.lock().unwrap();
        is_in_tunnel_grace(map.get(&target.port).copied(), Instant::now())
    };
    let (effective_lien, effective_sse, effective_tun_err, lien_valide) = if tun_mode == "none" {
        let ok = !raw_local_mcp.is_empty();
        (
            if ok { json!(raw_local_mcp) } else { Value::Null },
            if !raw_local_sse.is_empty() { json!(raw_local_sse) } else { Value::Null },
            Value::Null,
            ok,
        )
    } else if tun_mode == "funnel" {
        let route_live = {
            let routes = state.funnel_routes.read().unwrap();
            has_funnel_route_for(&routes, target.port, expected_slug)
        };
        let host = state.funnel_host.read().unwrap().clone();
        let host_matches = host.is_empty()
            || raw_mcp_url.starts_with(&format!("https://{host}/"))
            || raw_mcp_url.starts_with(&format!("https://{host}:"));
        if route_live && !raw_mcp_url.is_empty() && host_matches {
            (json!(raw_mcp_url), json!(raw_sse_url), Value::Null, true)
        } else if route_live && (raw_mcp_url.is_empty() || !host_matches) {
            let repaired_url = if !host.is_empty() {
                let tok = matching_perm
                    .as_ref()
                    .map(|p| p.token.clone())
                    .or_else(|| raw_local_mcp.rsplit_once("/mcp/").map(|(_, t)| t.to_string()));
                let routes = state.funnel_routes.read().unwrap();
                routes
                    .iter()
                    .find(|(_, m, lp)| *lp == target.port && expected_slug.map(|s| m == &format!("/{s}")).unwrap_or(true))
                    .and_then(|(pub_p, mount, _)| {
                        tok.map(|t| {
                            let pp = if *pub_p == 443 { String::new() } else { format!(":{pub_p}") };
                            let mp = if mount.is_empty() || mount == "/" { String::new() } else { mount.trim_end_matches('/').to_string() };
                            (format!("https://{host}{pp}{mp}/mcp/{t}"), format!("https://{host}{pp}{mp}/sse/{t}"))
                        })
                    })
            } else {
                None
            };
            if let Some((u, s)) = repaired_url {
                (json!(u), json!(s), Value::Null, true)
            } else if !raw_mcp_url.is_empty() {
                (json!(raw_mcp_url), json!(raw_sse_url), Value::Null, true)
            } else {
                (
                    Value::Null,
                    Value::Null,
                    if raw_tun_err.is_empty() { json!(state.t("srv.err.link_funnel_down", &[])) } else { json!(raw_tun_err) },
                    false,
                )
            }
        } else {
            let err_val = if !raw_tun_err.is_empty() {
                json!(raw_tun_err)
            } else if !in_grace {
                json!(state.t("srv.err.link_funnel_down", &[]))
            } else {
                Value::Null
            };
            (Value::Null, Value::Null, err_val, false)
        }
    } else {
        let ok = raw_tun_err.is_empty() && !raw_mcp_url.is_empty();
        (
            if ok { json!(raw_mcp_url) } else { Value::Null },
            if ok && !raw_sse_url.is_empty() { json!(raw_sse_url) } else { Value::Null },
            if raw_tun_err.is_empty() { Value::Null } else { json!(raw_tun_err) },
            ok,
        )
    };

    json!({
        "enMarche": true,
        "readOnlyAuth": read_only_auth,
        "port": target.port,
        "sandbox": d["sandbox"],
        "sandboxEngine": d["sandboxEngine"],
        "instances": inst,
        "permanentes": permanentes_out,
        "sessions": d["sessions"],
        "dossier": d["project"],
        "hasCustomIcon": !target.project.is_empty() && crate::icon::has_project_icon(Path::new(&target.project)),
        "lien": if read_only_auth { Value::Null } else { effective_lien },
        "lienSse": if read_only_auth { Value::Null } else { effective_sse },
        "lienValide": lien_valide,
        "tunnel": d["tunnelMode"],
        "tunnelErreur": effective_tun_err,
        "minutes": d["uptimeSec"].as_u64().unwrap_or(0) / 60,
        "appels": d["totalCalls"],
        "erreurs": d["totalErrors"],
        "lectureSeule": d["readOnly"],
        "shell": !d["disableShell"].as_bool().unwrap_or(true),
        "horsDossier": d["skipJail"],
        "reseauLocal": d["allowPrivateNetwork"],
        "autoApproveRequests": d["autoApproveRequests"],
        "worktreeIsolation": d["worktreeIsolation"],
        "budgetAppelMs": d["budgetAppelMs"],
        "trustMode": d["trustMode"],
        "toolsHash": d["toolsHash"],
        "taches": taches,
        "derniers": derniers,
        "enCours": en_cours,
        "changements": changements,
        "changementsActifs": d["activeChangeIds"].as_array().map(|a| a.len()),
        "plan": d["plan"],
    })
}

async fn build_ui_mcp_lite_for_instance(
    state: &UiState,
    target: &AdminRecord,
    read_only_auth: bool,
) -> Option<Value> {
    let d = state.call_mcp_admin("dashboard", None, target.port).await.ok().flatten()?;
    Some(format_ui_mcp_json(state, target, &d, Vec::new(), Vec::new(), read_only_auth))
}

async fn fetch_instance_scene_json(
    state: &UiState,
    inst: &AdminRecord,
    depuis: u64,
    arbre: bool,
    pre: bool,
) -> Option<Value> {
    let url = format!(
        "http://127.0.0.1:{}/api/scene?depuis={depuis}&arbre={}&pre={}",
        inst.port,
        if arbre { "1" } else { "0" },
        if pre { "1" } else { "0" }
    );
    let resp = state
        .http_client
        .get(&url)
        .header("X-Easy-Mcp-Admin", &inst.admin)
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .ok()?;
    resp.json::<Value>().await.ok()
}

async fn handle_ui_scene(state: &UiState, query: &HashMap<String, String>) -> Response {
    let target_port = query
        .get("port")
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let Some(inst) = state.pick_instance(target_port) else {
        return Json(json!({ "seq": 0, "evenements": [], "absent": true })).into_response();
    };
    let depuis = query.get("depuis").map(|s| s.as_str()).unwrap_or("0");
    let arbre = if query.get("arbre").map(|s| s == "1").unwrap_or(false) {
        "1"
    } else {
        "0"
    };
    let pre = if query.get("pre").map(|s| s == "1").unwrap_or(false) {
        "1"
    } else {
        "0"
    };
    let mut url = format!("http://127.0.0.1:{}/api/scene?depuis={depuis}&arbre={arbre}&pre={pre}", inst.port);
    if let Some(sess) = query.get("session").filter(|s| !s.is_empty()) {
        url.push_str("&session=");
        url.push_str(
            &percent_encoding::utf8_percent_encode(sess, percent_encoding::NON_ALPHANUMERIC)
                .to_string(),
        );
    }
    match state
        .http_client
        .get(&url)
        .header("X-Easy-Mcp-Admin", &inst.admin)
        .timeout(Duration::from_secs(5))
        .send()
        .await
    {
        Ok(resp) => match resp.bytes().await {
            Ok(bytes) => (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
                bytes,
            )
                .into_response(),
            Err(e) => Json(json!({ "seq": 0, "evenements": [], "erreur": e.to_string() })).into_response(),
        },
        Err(e) => Json(json!({ "seq": 0, "evenements": [], "erreur": e.to_string() })).into_response(),
    }
}

async fn handle_ui_scene_file(state: &UiState, query: &HashMap<String, String>) -> Response {
    let target_port = query
        .get("port")
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let Some(inst) = state.pick_instance(target_port) else {
        return Json(json!({ "ok": false, "texte": null })).into_response();
    };
    let path_q = query.get("path").map(|s| s.as_str()).unwrap_or("");
    if path_q.is_empty() {
        return Json(json!({ "ok": false, "texte": null })).into_response();
    }
    let encoded = percent_encoding::utf8_percent_encode(path_q, percent_encoding::NON_ALPHANUMERIC)
        .to_string();
    let mut url = format!("http://127.0.0.1:{}/api/scene-file?path={encoded}", inst.port);
    if let Some(off) = query.get("offset").and_then(|s| s.parse::<usize>().ok()) {
        url.push_str(&format!("&offset={off}"));
    }
    if let Some(lim) = query.get("limit").and_then(|s| s.parse::<usize>().ok()) {
        url.push_str(&format!("&limit={lim}"));
    }
    if query.get("raw").map(|s| s == "1" || s == "true").unwrap_or(false) {
        url.push_str("&raw=1");
    }
    match state
        .http_client
        .get(&url)
        .header("X-Easy-Mcp-Admin", &inst.admin)
        .timeout(Duration::from_secs(5))
        .send()
        .await
    {
        Ok(resp) => match resp.bytes().await {
            Ok(bytes) => (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
                bytes,
            )
                .into_response(),
            Err(_) => Json(json!({ "ok": false, "texte": null })).into_response(),
        },
        Err(_) => Json(json!({ "ok": false, "texte": null })).into_response(),
    }
}

async fn handle_ui_scene_capture(state: &UiState, query: &HashMap<String, String>) -> Response {
    let target_port = query
        .get("port")
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let Some(inst) = state.pick_instance(target_port) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let name = query.get("name").map(|s| s.as_str()).unwrap_or("");
    if name.is_empty() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let encoded = percent_encoding::utf8_percent_encode(name, percent_encoding::NON_ALPHANUMERIC)
        .to_string();
    let url = format!("http://127.0.0.1:{}/api/scene-capture?name={encoded}", inst.port);
    match state
        .http_client
        .get(&url)
        .header("X-Easy-Mcp-Admin", &inst.admin)
        .timeout(Duration::from_secs(5))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {
            let ct = resp
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("image/png")
                .to_string();
            match resp.bytes().await {
                Ok(bytes) => (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, ct)],
                    bytes,
                )
                    .into_response(),
                Err(_) => StatusCode::BAD_GATEWAY.into_response(),
            }
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn handle_ui_scene_raw(state: &UiState, query: &HashMap<String, String>) -> Response {
    let target_port = query
        .get("port")
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let Some(inst) = state.pick_instance(target_port) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let path_q = query.get("path").map(|s| s.as_str()).unwrap_or("");
    if path_q.is_empty() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let encoded = percent_encoding::utf8_percent_encode(path_q, percent_encoding::NON_ALPHANUMERIC)
        .to_string();
    let url = format!("http://127.0.0.1:{}/api/scene-raw?path={encoded}", inst.port);
    match state
        .http_client
        .get(&url)
        .header("X-Easy-Mcp-Admin", &inst.admin)
        .timeout(Duration::from_secs(5))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {
            let ct = resp
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("application/octet-stream")
                .to_string();
            match resp.bytes().await {
                Ok(bytes) => (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, ct)],
                    bytes,
                )
                    .into_response(),
                Err(_) => StatusCode::BAD_GATEWAY.into_response(),
            }
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn handle_ui_mcp_setting(state: &UiState, body: &Bytes) -> Response {
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let port = b.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
    let mut patch = Map::new();
    for k in ["readOnly", "disableShell", "skipJail", "allowPrivateNetwork", "worktreeIsolation"] {
        if let Some(v) = b.get(k).and_then(|x| x.as_bool()) {
            patch.insert(k.into(), json!(v));
        }
    }
    if let Some(bm) = b.get("budgetAppelMs").and_then(|x| x.as_u64().or_else(|| x.as_str().and_then(|s| s.parse().ok()))) {
        patch.insert("budgetAppelMs".into(), json!(bm.clamp(3_000, 60_000)));
    }
    if let Some(raw_aa) = b.get("autoApproveRequests").and_then(|x| x.as_str()) {
        let norm = crate::config::normalize_auto_approve_mode(raw_aa);
        patch.insert("autoApproveRequests".into(), json!(norm));
    }
    if patch.is_empty() {
        return Json(json!({ "ok": false, "message": state.t("srv.err.mcp_unknown", &[]) })).into_response();
    }
    match state.call_mcp_admin("settings", Some(Value::Object(patch)), port).await {
        Ok(Some(_)) => Json(json!({ "ok": true, "message": state.t("srv.mcp_saved", &[]) })).into_response(),
        Ok(None) => Json(json!({ "ok": false, "message": state.t("srv.err.mcp_not_running", &[]) })).into_response(),
        Err(e) => Json(json!({ "ok": false, "message": state.t("srv.err.mcp_down", &[("err", e.to_string())]) })).into_response(),
    }
}

async fn handle_ui_mcp_stop_job(state: &UiState, body: &Bytes) -> Response {
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let port = b.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
    let id = b.get("id").and_then(|v| v.as_str()).unwrap_or("");
    match state.call_mcp_admin("stop-job", Some(json!({ "id": id })), port).await {
        Ok(Some(r)) if r["success"].as_bool().unwrap_or(false) => {
            Json(json!({ "ok": true, "message": state.t("srv.job_stopped", &[]) })).into_response()
        }
        Ok(_) => Json(json!({ "ok": false, "message": state.t("srv.err.job_not_found", &[]) })).into_response(),
        Err(e) => Json(json!({ "ok": false, "message": state.t("srv.err.job_stop_failed", &[("err", e.to_string())]) })).into_response(),
    }
}

async fn handle_ui_mcp_undo(state: &UiState, body: &Bytes) -> Response {
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let port = b.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
    let id = b.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
    match state.call_mcp_admin("undo", Some(json!({ "id": id })), port).await {
        Ok(Some(r)) if r["success"].as_bool().unwrap_or(false) => {
            Json(json!({ "ok": true, "message": r["message"] })).into_response()
        }
        Ok(Some(r)) => Json(json!({ "ok": false, "message": r["error"] })).into_response(),
        Ok(None) => Json(json!({ "ok": false, "message": state.t("srv.err.mcp_not_running", &[]) })).into_response(),
        Err(e) => Json(json!({ "ok": false, "message": e.to_string() })).into_response(),
    }
}

async fn handle_ui_mcp_undo_all(state: &UiState, body: &Bytes) -> Response {
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let port = b.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
    let Ok(Some(dash)) = state.call_mcp_admin("dashboard", None, port).await else {
        return Json(json!({ "ok": false, "message": state.t("srv.err.mcp_not_running", &[]) })).into_response();
    };
    let mut ids: Vec<u64> =
        dash["activeChangeIds"].as_array().into_iter().flatten().filter_map(|v| v.as_u64()).collect();
    // Undo newest first so stacked edits on the same file unwind cleanly.
    ids.sort_unstable_by(|a, b| b.cmp(a));
    if ids.is_empty() {
        return Json(json!({
            "ok": true,
            "count": 0,
            "total": 0,
            "message": state.t("srv.act.undo_all_none", &[])
        }))
        .into_response();
    }
    let total = ids.len();
    let mut undone = 0usize;
    let mut errors: Vec<String> = Vec::new();
    for id in ids {
        match state.call_mcp_admin("undo", Some(json!({ "id": id })), port).await {
            Ok(Some(r)) if r["success"].as_bool().unwrap_or(false) => undone += 1,
            Ok(Some(r)) => {
                if let Some(err) = r["error"].as_str() {
                    errors.push(format!("#{id}: {err}"));
                }
            }
            Ok(None) => errors.push(format!("#{id}: server stopped")),
            Err(e) => errors.push(format!("#{id}: {e}")),
        }
    }
    let ok = errors.is_empty();
    let msg = if ok {
        state.t("srv.act.undo_all_ok", &[("count", undone.to_string())])
    } else {
        format!(
            "{} ({})",
            state.t("srv.act.undo_all_partial", &[("count", undone.to_string()), ("total", total.to_string())]),
            errors.join("; ")
        )
    };
    Json(json!({ "ok": ok, "count": undone, "total": total, "errors": errors, "message": msg })).into_response()
}

/// Reads the current Git branch (or short commit hash) directly from `.git/HEAD`
/// without spawning any external process. Handles worktrees where `.git` is a file.
pub(crate) fn read_git_branch(project_root: &Path) -> Option<String> {
    let dot_git = project_root.join(".git");
    let head_path = if dot_git.is_dir() {
        dot_git.join("HEAD")
    } else if dot_git.is_file() {
        let content = fs::read_to_string(&dot_git).ok()?;
        let gitdir = content
            .lines()
            .find_map(|l| l.trim().strip_prefix("gitdir:"))
            .map(str::trim)?;
        let resolved = Path::new(gitdir);
        let dir = if resolved.is_absolute() {
            resolved.to_path_buf()
        } else {
            project_root.join(resolved)
        };
        dir.join("HEAD")
    } else {
        return None;
    };
    let raw = fs::read_to_string(head_path).ok()?;
    let line = raw.lines().next()?.trim();
    if let Some(ref_name) = line.strip_prefix("ref:") {
        let r = ref_name.trim();
        let branch = r.strip_prefix("refs/heads/").unwrap_or(r);
        if !branch.is_empty() {
            return Some(branch.to_string());
        }
    } else if line.len() >= 7 && line.chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(line[..7].to_string());
    }
    None
}

fn is_allowed_project_icon_dir(state: &UiState, candidate: &str) -> bool {
    let norm = |s: &str| {
        let trimmed = s.trim();
        let resolved = if !trimmed.is_empty() {
            fs::canonicalize(trimmed)
                .map(|p| {
                    let s = p.to_string_lossy().into_owned();
                    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
                })
                .unwrap_or_else(|_| trimmed.to_string())
        } else {
            String::new()
        };
        resolved
            .trim()
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_ascii_lowercase()
    };
    let target = norm(candidate);
    if target.is_empty() {
        return false;
    }
    if load_permanent_instances().iter().any(|p| norm(&p.folder) == target) {
        return true;
    }
    if state.list_instances().iter().any(|r| norm(&r.project) == target) {
        return true;
    }
    if load_recent_projects().iter().any(|d| norm(d) == target) {
        return true;
    }
    let favs = state
        .prefs
        .read()
        .unwrap()
        .get("favoris")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str()).any(|d| norm(d) == target))
        .unwrap_or(false);
    favs
}

fn resolve_icon_dir_from_query(state: &UiState, query: &HashMap<String, String>) -> Option<PathBuf> {
    if let Some(dir) = query.get("path").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        if is_allowed_project_icon_dir(state, dir) {
            let p = PathBuf::from(dir);
            if p.is_dir() {
                return Some(p);
            }
        }
    }
    if let Some(port_str) = query.get("port").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        if let Ok(port) = port_str.parse::<u16>() {
            if let Some(r) = state.list_instances().into_iter().find(|r| r.port == port) {
                let p = PathBuf::from(&r.project);
                if p.is_dir() {
                    return Some(p);
                }
            }
            if let Some(perm) = load_permanent_instances().into_iter().find(|p| p.port == port) {
                let p = PathBuf::from(&perm.folder);
                if p.is_dir() {
                    return Some(p);
                }
            }
        }
    }
    if let Some(slug) = query.get("slug").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        if let Some(perm) = load_permanent_instances()
            .into_iter()
            .find(|p| p.slug.eq_ignore_ascii_case(slug))
        {
            let p = PathBuf::from(&perm.folder);
            if p.is_dir() {
                return Some(p);
            }
        }
        if let Some(r) = state
            .list_instances()
            .into_iter()
            .find(|r| slugify_folder(&r.project).eq_ignore_ascii_case(slug))
        {
            let p = PathBuf::from(&r.project);
            if p.is_dir() {
                return Some(p);
            }
        }
    }
    None
}

fn handle_ui_project_icon(state: &UiState, query: &HashMap<String, String>) -> Response {
    if let Some(p) = resolve_icon_dir_from_query(state, query) {
        if let Some(icon) = crate::icon::resolve_project_icon(&p) {
            return (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, icon.mime),
                    (header::CACHE_CONTROL, "private, max-age=120"),
                    (header::HeaderName::from_static("x-rebound-icon-kind"), "project"),
                ],
                Bytes::from(icon.bytes),
            )
                .into_response();
        }
    }
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "private, max-age=300"),
            (header::HeaderName::from_static("x-rebound-icon-kind"), "default"),
        ],
        Bytes::from_static(EMBED_ICONE_PNG),
    )
        .into_response()
}

mod backup_widgets;
use backup_widgets::*;

async fn handle_ui_access_decide(state: &UiState, body: &Bytes) -> Response {
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let port = b.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
    let id = b.get("id").and_then(|v| v.as_str()).unwrap_or("");
    let decision = b.get("decision").and_then(|v| v.as_str()).unwrap_or("deny");
    let note = b.get("note").and_then(|v| v.as_str()).unwrap_or("");
    match state
        .call_mcp_admin(
            "access-requests/decide",
            Some(json!({ "id": id, "decision": decision, "note": note })),
            port,
        )
        .await
    {
        Ok(Some(r)) if r["success"].as_bool().unwrap_or(false) => {
            Json(json!({ "ok": true, "request": r["request"] })).into_response()
        }
        Ok(Some(r)) => Json(json!({ "ok": false, "message": r["error"] })).into_response(),
        Ok(None) => Json(json!({ "ok": false, "message": state.t("srv.err.mcp_not_running", &[]) })).into_response(),
        Err(e) => Json(json!({ "ok": false, "message": e.to_string() })).into_response(),
    }
}

async fn handle_ui_studio_post(state: &UiState, route: &str, body: &Bytes) -> Response {
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let port = b.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
    let Some(inst) = state.pick_instance(port) else {
        return Json(json!({ "ok": false, "error": state.t("srv.err.mcp_not_running", &[]) })).into_response();
    };
    let url = format!("http://127.0.0.1:{}/api/{route}", inst.port);
    match state
        .http_client
        .post(&url)
        .header("X-Easy-Mcp-Admin", &inst.admin)
        .json(&b)
        .timeout(Duration::from_secs(20))
        .send()
        .await
    {
        Ok(resp) => match resp.bytes().await {
            Ok(bytes) => (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
                bytes,
            )
                .into_response(),
            Err(e) => Json(json!({ "ok": false, "error": e.to_string() })).into_response(),
        },
        Err(e) => Json(json!({ "ok": false, "error": e.to_string() })).into_response(),
    }
}

async fn handle_ui_studio_job(state: &UiState, query: &HashMap<String, String>) -> Response {
    let target_port = query.get("port").and_then(|s| s.parse::<u16>().ok()).unwrap_or(0);
    let Some(inst) = state.pick_instance(target_port) else {
        return Json(json!({ "ok": false, "error": state.t("srv.err.mcp_not_running", &[]) })).into_response();
    };
    let id = query.get("id").map(|s| s.as_str()).unwrap_or("");
    if id.is_empty() {
        return Json(json!({ "ok": false, "error": "Missing job id" })).into_response();
    }
    let encoded = percent_encoding::utf8_percent_encode(id, percent_encoding::NON_ALPHANUMERIC).to_string();
    let url = format!("http://127.0.0.1:{}/api/studio-job?id={encoded}", inst.port);
    match state
        .http_client
        .get(&url)
        .header("X-Easy-Mcp-Admin", &inst.admin)
        .timeout(Duration::from_secs(5))
        .send()
        .await
    {
        Ok(resp) => match resp.bytes().await {
            Ok(bytes) => (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
                bytes,
            )
                .into_response(),
            Err(e) => Json(json!({ "ok": false, "error": e.to_string() })).into_response(),
        },
        Err(e) => Json(json!({ "ok": false, "error": e.to_string() })).into_response(),
    }
}

async fn handle_ui_sessions_saved(
    state: &UiState,
    method: &Method,
    query: &HashMap<String, String>,
) -> Response {
    let target_port = query
        .get("port")
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let Some(inst) = state.pick_instance(target_port) else {
        return Json(json!({ "ok": false, "sessions": [], "error": state.t("srv.err.mcp_not_running", &[]) }))
            .into_response();
    };
    let mut url = format!("http://127.0.0.1:{}/api/sessions-saved", inst.port);
    let mut sep = '?';
    if let Some(id) = query.get("id").filter(|s| !s.is_empty()) {
        let enc = percent_encoding::utf8_percent_encode(id, percent_encoding::NON_ALPHANUMERIC)
            .to_string();
        url.push_str(&format!("{sep}id={enc}"));
        sep = '&';
    }
    if let Some(pre) = query.get("pre").filter(|s| !s.is_empty()) {
        url.push_str(&format!("{sep}pre={pre}"));
    }
    let req = if *method == Method::DELETE {
        state.http_client.delete(&url)
    } else {
        state.http_client.get(&url)
    };
    match req
        .header("X-Easy-Mcp-Admin", &inst.admin)
        .timeout(Duration::from_secs(10))
        .send()
        .await
    {
        Ok(resp) => {
            let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::OK);
            match resp.bytes().await {
                Ok(bytes) => (
                    status,
                    [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
                    bytes,
                )
                    .into_response(),
                Err(e) => Json(json!({ "ok": false, "error": e.to_string() })).into_response(),
            }
        }
        Err(e) => Json(json!({ "ok": false, "error": e.to_string() })).into_response(),
    }
}

async fn handle_ui_session_title(state: &UiState, body: &Bytes) -> Response {
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let port = b.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
    let sid = b.get("sessionId").and_then(|v| v.as_str()).unwrap_or("");
    let title = b.get("title").and_then(|v| v.as_str()).unwrap_or("");
    let agent = b.get("agent").and_then(|v| v.as_str()).unwrap_or("");
    match state
        .call_mcp_admin(
            "session-title",
            Some(json!({ "sessionId": sid, "title": title, "agent": agent })),
            port,
        )
        .await
    {
        Ok(Some(r)) => Json(r).into_response(),
        Ok(None) => Json(json!({ "ok": false })).into_response(),
        Err(e) => Json(json!({ "ok": false, "message": e.to_string() })).into_response(),
    }
}

mod film;
use film::*;

fn handle_ui_memory(state: &UiState, body: &Bytes) -> Response {
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let mut patch = Map::new();
    if let Some(d) = b.get("dossier").and_then(|v| v.as_str()) {
        patch.insert("dernierDossier".into(), json!(d));
    }
    if let Some(f) = b.get("fenetre") {
        patch.insert("fenetre".into(), f.clone());
    }
    if let Err(e) = state.set_ui_prefs_batch(patch) {
        return save_failed(e);
    }
    Json(json!({ "ok": true })).into_response()
}

mod actions;
use actions::*;

mod prefs_snippets;
use prefs_snippets::*;

mod updates;
use updates::*;
mod permanents;
use permanents::*;

fn handle_ui_pick_start(state: &UiState, body: &Bytes) -> Response {
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let kind = b.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if kind != "dossier" && kind != "fichier" {
        return (StatusCode::BAD_REQUEST, Json(json!({ "erreur": "unknown type" }))).into_response();
    }
    let depart = b.get("depart").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let title = state.t("srv.browse.folder_title", &[]);
    let id = random_hex(12);
    state.pickers.lock().unwrap().insert(
        id.clone(),
        PickerJob {
            done: false,
            path: String::new(),
        },
    );
    let pickers = state.pickers.clone();
    let job_id = id.clone();
    let kind_owned = kind.to_string();
    tokio::task::spawn_blocking(move || {
        let selected = pick_path_native(&kind_owned, &depart, &title);
        if let Some(job) = pickers.lock().unwrap().get_mut(&job_id) {
            job.path = selected;
            job.done = true;
        }
    });
    Json(json!({ "id": id })).into_response()
}

fn handle_ui_pick_result(state: &UiState, body: &Bytes) -> Response {
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let id = b.get("id").and_then(|v| v.as_str()).unwrap_or("");
    let mut pickers = state.pickers.lock().unwrap();
    let Some(job) = pickers.get(id) else {
        return Json(json!({ "fini": true, "chemin": "" })).into_response();
    };
    if job.done {
        let path = job.path.clone();
        pickers.remove(id);
        Json(json!({ "fini": true, "chemin": path })).into_response()
    } else {
        Json(json!({ "fini": false, "chemin": "" })).into_response()
    }
}

fn handle_ui_theme(state: &UiState, body: &Bytes) -> Response {
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let id = b.get("id").and_then(|v| v.as_str()).unwrap_or("");
    if !state.themes.iter().any(|t| t["id"].as_str() == Some(id)) {
        return (StatusCode::BAD_REQUEST, Json(json!({ "erreur": "unknown theme" }))).into_response();
    }
    if let Err(e) = state.set_ui_pref("theme", json!(id)) {
        return save_failed(e);
    }
    Json(json!({ "ok": true })).into_response()
}

fn handle_ui_lang(state: &UiState, body: &Bytes) -> Response {
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let lang = b.get("langue").and_then(|v| v.as_str()).unwrap_or("");
    if lang != "fr" && lang != "en" {
        return (StatusCode::BAD_REQUEST, Json(json!({ "erreur": "unknown language" }))).into_response();
    }
    if let Err(e) = state.set_ui_pref("langue", json!(lang)) {
        return save_failed(e);
    }
    notify_native_ui(NativeUiCommand::RefreshLang);
    Json(json!({ "ok": true, "langue": lang })).into_response()
}

fn split_cli_args(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = raw.chars().peekable();
    let mut in_token = false;
    while let Some(ch) = chars.next() {
        if let Some(q) = quote {
            if ch == '\\' && q == '"' && chars.peek() == Some(&'"') {
                cur.push(chars.next().unwrap());
            } else if ch == q {
                quote = None;
            } else {
                cur.push(ch);
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
            in_token = true;
        } else if ch.is_whitespace() {
            if in_token {
                out.push(std::mem::take(&mut cur));
                in_token = false;
            }
        } else {
            cur.push(ch);
            in_token = true;
        }
    }
    if in_token {
        out.push(cur);
    }
    out
}


#[cfg(test)]
mod tests;
