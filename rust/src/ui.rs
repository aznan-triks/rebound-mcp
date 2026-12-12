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
    remove_funnel_path, remove_funnel_root_route, resolve_public_funnel_ip, tailscale_bin,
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

#[derive(Debug)]
struct FilmJob {
    dir: PathBuf,
    done: bool,
    ok: bool,
    encoder: String,
    error: String,
}

#[derive(Clone)]
struct CachedAsset {
    mtime: Option<SystemTime>,
    bytes: Bytes,
}

#[derive(Clone)]
struct UiState {
    port: u16,
    bind_host: String,
    token: String,
    cli_allowed_hosts: Vec<String>,
    cli_embed_origins: Vec<String>,
    cli_cors_origins: Vec<String>,
    repo_root: PathBuf,
    textes: Arc<Value>,
    themes: Arc<Vec<Value>>,
    prefs: Arc<RwLock<Map<String, Value>>>,
    assets: Arc<Mutex<HashMap<&'static str, CachedAsset>>>,
    op: Arc<Mutex<OpState>>,
    pickers: Arc<Mutex<HashMap<String, PickerJob>>>,
    films: Arc<Mutex<HashMap<String, FilmJob>>>,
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

    fn set_ui_pref(&self, key: &str, val: Value) {
        let mut patch = Map::new();
        patch.insert(key.to_string(), val);
        self.set_ui_prefs_batch(patch);
    }

    fn set_ui_prefs_batch(&self, patch: Map<String, Value>) {
        if patch.is_empty() {
            return;
        }
        let obj = {
            let mut w = self.prefs.write().unwrap();
            for (k, v) in patch {
                if v.is_null() {
                    w.remove(&k);
                } else {
                    w.insert(k, v);
                }
            }
            w.clone()
        };
        if let Ok(bytes) = serde_json::to_vec_pretty(&Value::Object(obj)) {
            let _ = write_atomic(&Self::ui_prefs_path(), &bytes, false);
        }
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

    fn pick_instance(&self, target_port: u16) -> Option<AdminRecord> {
        let mut all = self.list_instances();
        if target_port > 0 {
            if let Some(found) = all.iter().find(|r| r.port == target_port) {
                return Some(found.clone());
            }
            self.invalidate_instances_cache();
            all = self.list_instances();
            if let Some(found) = all.iter().find(|r| r.port == target_port) {
                return Some(found.clone());
            }
        }
        all.into_iter().next()
    }

    fn pick_exact_or_first(&self, target_port: u16) -> Option<AdminRecord> {
        if target_port == 0 {
            return self.pick_instance(0);
        }
        let all = self.list_instances();
        if let Some(found) = all.iter().find(|r| r.port == target_port) {
            return Some(found.clone());
        }
        self.invalidate_instances_cache();
        self.list_instances().into_iter().find(|r| r.port == target_port)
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

/// Stops all running MCP instances (and their permanent Funnel routes) as well as the Docker/WSL sandbox.
pub async fn shutdown_all_services() {
    let instances = list_running_instances();
    let has_sandbox = read_box_state().is_some() || instances.iter().any(|i| i.sandbox);
    let perms = load_permanent_instances();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    // 1. Gracefully stop all non-sandbox MCP instances and remove their Funnel routes.
    for inst in instances.iter().filter(|i| !i.sandbox) {
        let url = format!("http://127.0.0.1:{}/api/shutdown", inst.port);
        let _ = client
            .post(&url)
            .header("X-Easy-Mcp-Admin", &inst.admin)
            .json(&json!({}))
            .send()
            .await;
        if let Some(perm) = perms.iter().find(|p| p.port == inst.port) {
            let slug = perm.slug.clone();
            let _ = tokio::task::spawn_blocking(move || remove_funnel_path(&slug)).await;
        }
    }

    // 1b. Also clean up any orphaned permanent MCP processes missing their admin-*.json.
    for perm in &perms {
        if instances.iter().any(|i| i.port == perm.port) {
            continue;
        }
        if let Some(pid) = crate::platform::listening_pid(perm.port) {
            if crate::platform::is_rebound_mcp_process(pid) {
                let _ = tokio::task::spawn_blocking(move || crate::platform::kill_process_tree(pid)).await;
                let _ = fs::remove_file(crate::config::admin_file(perm.port));
                let slug = perm.slug.clone();
                let _ = tokio::task::spawn_blocking(move || remove_funnel_path(&slug)).await;
            }
        }
    }

    // 2. Stop the Docker/WSL sandbox (Funnel, containers, Drive sync, Docker Desktop & WSL).
    if has_sandbox {
        let _ = stop_sandbox(false).await;
    }

    // 3. Fallback: kill any remaining MCP process that did not exit cleanly.
    tokio::time::sleep(Duration::from_millis(300)).await;
    for inst in &instances {
        if is_process_alive(inst.pid) {
            crate::platform::kill_process_tree(inst.pid);
        }
    }
    append_supervisor_log("Native UI closed without tray: stopped all MCP instances and sandbox");
}

/// `<title>` of the embedded page: the app window carries it, so the watchdog follows a rename.
fn page_title() -> String {
    let html = String::from_utf8_lossy(EMBED_INDEX_HTML);
    regex::Regex::new(r"<title>([^<]+)</title>")
        .unwrap()
        .captures(&html)
        .map(|c| c[1].trim().to_string())
        .unwrap_or_else(|| "rebound-mcp".to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeUiCommand {
    ShowWindow,
    SyncTray,
    RefreshLang,
    QuitForUpdate,
    NotifyAttention {
        title: String,
        body: String,
        critical: bool,
    },
}

#[derive(Debug, Clone)]
pub struct BackgroundAlert {
    pub key: String,
    pub title: String,
    pub body: String,
    pub critical: bool,
}

/// Inspects all running MCP instances for pending authorization requests or blocking conditions
/// (works even when the native window is hidden in the system tray).
pub async fn poll_background_alerts(lang: &str) -> (usize, Vec<BackgroundAlert>) {
    let running = list_running_instances();
    if running.is_empty() {
        return (0, Vec::new());
    }
    static BG_HTTP_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    let client = BG_HTTP_CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_millis(1200))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    });
    let mut pending_total = 0usize;
    let mut alerts = Vec::new();
    for inst in running {
        let proj = Path::new(&inst.project)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("rebound-mcp")
            .to_string();

        // 1. Check pending MCP authorization requests (request_access, run_task, ext_call)
        let scene_url = format!("http://127.0.0.1:{}/api/scene?depuis=999999999&arbre=0", inst.port);
        if let Ok(resp) = client
            .get(&scene_url)
            .header("X-Easy-Mcp-Admin", &inst.admin)
            .send()
            .await
        {
            if let Ok(val) = resp.json::<Value>().await {
                let mut sess_disp_map: HashMap<String, String> = HashMap::new();
                if let Some(sessions) = val.get("sessions").and_then(|v| v.as_array()) {
                    for s in sessions {
                        if let Some(sid) = s.get("id").and_then(|v| v.as_str()) {
                            let disp = s
                                .get("displayName")
                                .and_then(|v| v.as_str())
                                .filter(|x| !x.is_empty())
                                .or_else(|| s.get("label").and_then(|v| v.as_str()))
                                .unwrap_or("");
                            if !disp.is_empty() {
                                sess_disp_map.insert(sid.to_string(), disp.to_string());
                            }
                        }
                    }
                }
                if let Some(arr) = val.get("accessRequests").and_then(|v| v.as_array()) {
                    for req in arr {
                        if req.get("status").and_then(|v| v.as_str()) != Some("pending") {
                            continue;
                        }
                        pending_total += 1;
                        let id = req.get("id").and_then(|v| v.as_str()).unwrap_or("");
                        let kind = req.get("kind").and_then(|v| v.as_str()).unwrap_or("access");
                        let target = req.get("target").and_then(|v| v.as_str()).unwrap_or("");
                        let reason = req.get("reason").and_then(|v| v.as_str()).unwrap_or("");
                        let sid = req.get("sessionId").and_then(|v| v.as_str()).unwrap_or("");
                        let agent = req
                            .get("sessionDisplay")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .or_else(|| {
                                req.get("sessionLabel")
                                    .and_then(|v| v.as_str())
                                    .filter(|s| !s.is_empty())
                            })
                            .map(str::to_string)
                            .or_else(|| sess_disp_map.get(sid).cloned())
                            .unwrap_or_default();
                        let title = translate_ui_text(
                            lang,
                            "nat.rs.notif_access_title",
                            &[("project", proj.clone())],
                        );
                        let detail = if reason.is_empty() {
                            format!("[{kind}] {target}")
                        } else {
                            format!("[{kind}] {target} - {reason}")
                        };
                        let body = if agent.is_empty() {
                            detail
                        } else {
                            format!("{agent} — {detail}")
                        };
                        alerts.push(BackgroundAlert {
                            key: format!("access:{}:{id}", inst.port),
                            title,
                            body,
                            critical: true,
                        });
                    }
                }
            }
        }

        // 2. Check tunnel errors, long-blocked active calls (> 35s), or per-session error streaks
        let dash_url = format!("http://127.0.0.1:{}/api/dashboard", inst.port);
        if let Ok(resp) = client
            .get(&dash_url)
            .header("X-Easy-Mcp-Admin", &inst.admin)
            .send()
            .await
        {
            if let Ok(val) = resp.json::<Value>().await {
                let mut sess_disp_map: HashMap<String, String> = HashMap::new();
                if let Some(sessions) = val.get("sessions").and_then(|v| v.as_array()) {
                    for s in sessions {
                        if let Some(sid) = s.get("id").and_then(|v| v.as_str()) {
                            let disp = s
                                .get("displayName")
                                .and_then(|v| v.as_str())
                                .filter(|x| !x.is_empty())
                                .or_else(|| s.get("label").and_then(|v| v.as_str()))
                                .unwrap_or("");
                            if !disp.is_empty() {
                                sess_disp_map.insert(sid.to_string(), disp.to_string());
                            }
                        }
                    }
                }
                if let Some(err) = val.get("tunnelError").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
                    let title = translate_ui_text(
                        lang,
                        "nat.rs.notif_blocked_title",
                        &[("project", proj.clone())],
                    );
                    alerts.push(BackgroundAlert {
                        key: format!("tunnel:{}:{}", inst.port, err.trim()),
                        title,
                        body: err.trim().to_string(),
                        critical: true,
                    });
                }
                if let Some(active) = val.get("activeCalls").and_then(|v| v.as_array()) {
                    let now_utc = chrono::Utc::now();
                    for call in active {
                        let ms = call
                            .get("ms")
                            .and_then(|v| v.as_u64())
                            .filter(|&m| m > 0)
                            .unwrap_or_else(|| {
                                call.get("debut")
                                    .and_then(|v| v.as_str())
                                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                                    .map(|dt| (now_utc - dt.with_timezone(&chrono::Utc)).num_milliseconds().max(0) as u64)
                                    .unwrap_or(0)
                            });
                        let tool = call.get("tool").and_then(|v| v.as_str()).unwrap_or("tool");
                        let stuck_threshold_ms = match tool {
                            "execute_command" | "interact_job" | "run_task" | "git_push" | "batch" | "ext_call" | "start_job" => 180_000,
                            _ => 90_000,
                        };
                        if ms >= stuck_threshold_ms {
                            let id = call.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
                            let target = call
                                .get("cible")
                                .or_else(|| call.get("target"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let sid = call.get("sessionId").and_then(|v| v.as_str()).unwrap_or("");
                            let agent = call
                                .get("sessionDisplay")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.is_empty())
                                .or_else(|| {
                                    call.get("sessionLabel")
                                        .and_then(|v| v.as_str())
                                        .filter(|s| !s.is_empty())
                                })
                                .map(str::to_string)
                                .or_else(|| sess_disp_map.get(sid).cloned())
                                .unwrap_or_default();
                            let title = translate_ui_text(
                                lang,
                                "nat.rs.notif_stuck_title",
                                &[("project", proj.clone())],
                            );
                            let base_body = translate_ui_text(
                                lang,
                                "nat.rs.notif_stuck_body",
                                &[
                                    ("tool", tool.to_string()),
                                    ("target", target.chars().take(80).collect()),
                                    ("sec", (ms / 1000).to_string()),
                                ],
                            );
                            let body = if agent.is_empty() {
                                base_body
                            } else {
                                format!("{agent} — {base_body}")
                            };
                            alerts.push(BackgroundAlert {
                                key: format!("stuck:{}:{id}:{tool}", inst.port),
                                title,
                                body,
                                critical: false,
                            });
                        }
                    }
                }
                if let Some(recent) = val.get("recentCalls").and_then(|v| v.as_array()) {
                    let mut by_sess: HashMap<String, Vec<&Value>> = HashMap::new();
                    for c in recent {
                        let sid = c
                            .get("sessionId")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        by_sess.entry(sid).or_default().push(c);
                    }
                    for (sid, calls) in by_sess {
                        let mut streak = 0usize;
                        for c in calls.iter().take(6) {
                            if c.get("ok").and_then(|v| v.as_bool()) == Some(false) {
                                streak += 1;
                            } else {
                                break;
                            }
                        }
                        let top_recent = calls
                            .first()
                            .and_then(|c| c.get("ts").and_then(|v| v.as_str()))
                            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                            .map(|dt| (chrono::Utc::now() - dt.with_timezone(&chrono::Utc)).num_seconds() <= 120)
                            .unwrap_or(false);
                        if streak >= 4 && top_recent {
                            let top = calls[0];
                            let top_id = top
                                .get("id")
                                .and_then(|v| v.as_u64())
                                .map(|n| n.to_string())
                                .unwrap_or_default();
                            let tool = top.get("tool").and_then(|v| v.as_str()).unwrap_or("tool");
                            let agent = sess_disp_map
                                .get(&sid)
                                .cloned()
                                .unwrap_or_else(|| "Agent".to_string());
                            let title = translate_ui_text(
                                lang,
                                "nat.rs.notif_blocked_title",
                                &[("project", proj.clone())],
                            );
                            let base_body = translate_ui_text(
                                lang,
                                "ui.notif.repeated_errors",
                                &[
                                    ("agent", agent.clone()),
                                    ("count", streak.to_string()),
                                    ("tool", tool.to_string()),
                                ],
                            );
                            alerts.push(BackgroundAlert {
                                key: format!("errstreak:{}:{sid}:{top_id}", inst.port),
                                title,
                                body: base_body,
                                critical: true,
                            });
                        }
                    }
                }
            }
        }
    }
    (pending_total, alerts)
}

/// Returns `(active_count, project_names)` for dynamic system tray tooltip updates.
pub fn tray_status_summary() -> (usize, Vec<String>) {
    let running = list_running_instances();
    let mut names: Vec<String> = running
        .iter()
        .map(|r| {
            Path::new(&r.project)
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!(":{}", r.port))
        })
        .collect();
    names.sort_by_key(|a| a.to_ascii_lowercase());
    names.dedup();
    (running.len(), names)
}

/// Starts all stopped permanent projects from the system tray (best-effort, no UI state needed).
pub async fn start_all_permanent_from_tray() {
    let running_ports: std::collections::HashSet<u16> =
        list_running_instances().into_iter().map(|r| r.port).collect();
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    for inst in load_permanent_instances() {
        if running_ports.contains(&inst.port) || !Path::new(&inst.folder).is_dir() {
            continue;
        }
        let tun = effective_tunnel_mode_for_folder(&inst.folder);
        let mut cmd = std::process::Command::new(&exe);
        cmd.args([
            "serve",
            &inst.folder,
            "--port",
            &inst.port.to_string(),
            "--token",
            &inst.token,
            "--no-open",
        ]);
        if tun == "cloudflare" {
            cmd.args(["--tunnel", "cloudflare"]);
        } else {
            cmd.args(["--tunnel", "none"]);
        }
        let _ = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        if tun == "funnel" {
            let port = inst.port;
            let slug = inst.slug.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(800)).await;
                let _ = ensure_funnel_path(port, &slug).await;
            });
        }
    }
}

/// Stops all running permanent projects from the system tray.
pub async fn stop_all_permanent_from_tray() {
    let running = list_running_instances();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    for inst in load_permanent_instances() {
        if let Some(rec) = running.iter().find(|r| r.port == inst.port) {
            let url = format!("http://127.0.0.1:{}/api/shutdown", rec.port);
            let _ = client.post(&url).header("X-Easy-Mcp-Admin", &rec.admin).send().await;
            let slug = inst.slug.clone();
            tokio::task::spawn_blocking(move || remove_funnel_path(&slug));
        }
    }
}

pub enum UiBackendStart {
    Started { port: u16, token: String },
    AlreadyRunning,
}

type NativeUiHandler = Arc<dyn Fn(NativeUiCommand) + Send + Sync>;

fn native_ui_slot() -> &'static Mutex<Option<NativeUiHandler>> {
    static SLOT: OnceLock<Mutex<Option<NativeUiHandler>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

pub fn set_native_ui_handler<F>(handler: F)
where
    F: Fn(NativeUiCommand) + Send + Sync + 'static,
{
    *native_ui_slot().lock().unwrap() = Some(Arc::new(handler));
}

pub fn clear_native_ui_handler() {
    *native_ui_slot().lock().unwrap() = None;
}

pub fn notify_native_ui(cmd: NativeUiCommand) -> bool {
    let handler = native_ui_slot().lock().unwrap().clone();
    if let Some(h) = handler {
        h(cmd);
        true
    } else {
        false
    }
}

pub async fn copy_active_mcp_link() -> bool {
    let instances = list_running_instances();
    if let Some(inst) = instances.first() {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let url = format!("http://127.0.0.1:{}/api/dashboard", inst.port);
        if let Ok(resp) = client
            .get(&url)
            .header("X-Easy-Mcp-Admin", &inst.admin)
            .send()
            .await
        {
            if let Ok(val) = resp.json::<Value>().await {
                let mode = val["tunnelMode"].as_str().unwrap_or("none");
                let err = val["tunnelError"].as_str().unwrap_or("").trim();
                if mode == "none" {
                    if let Some(local) = val["localMcpUrl"].as_str().filter(|s| !s.is_empty()) {
                        return copy_to_clipboard(local);
                    }
                    return false;
                }
                if !err.is_empty() {
                    return false;
                }
                let Some(link) = val["mcpUrl"].as_str().filter(|s| !s.is_empty()) else {
                    return false;
                };
                if mode == "funnel" {
                    let status = Command::new(tailscale_bin())
                        .args(["funnel", "status"])
                        .output()
                        .await
                        .ok()
                        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                        .unwrap_or_default();
                    let routes = parse_funnel_routes(&status);
                    if !routes.iter().any(|(_, _, lp)| *lp == inst.port) {
                        return false;
                    }
                }
                return copy_to_clipboard(link);
            }
        }
    }
    false
}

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
    // Single-instance check: wake an already-running native window (even if hidden in tray)
    // instead of spawning a duplicate window or second tray icon.
    let srv_file = ui_server_file();
    if let Ok(raw) = fs::read_to_string(&srv_file) {
        if let Ok(v) = serde_json::from_str::<Value>(&raw) {
            let pid = v.get("pid").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            let port = v.get("port").and_then(|x| x.as_u64()).unwrap_or(0) as u16;
            let tok = v.get("token").and_then(|x| x.as_str()).unwrap_or("");
            if port > 0 && !tok.is_empty() && is_process_alive(pid) {
                let wake_url = format!("http://127.0.0.1:{port}/api/show-window");
                let probe = reqwest::Client::builder()
                    .timeout(Duration::from_millis(1500))
                    .build()
                    .unwrap_or_else(|_| reqwest::Client::new())
                    .post(&wake_url)
                    .header("X-Token", tok)
                    .json(&json!({}))
                    .send()
                    .await;
                if let Ok(resp) = probe {
                    if resp.status().is_success() {
                        let native = resp
                            .json::<Value>()
                            .await
                            .ok()
                            .and_then(|j| j.get("native").and_then(|b| b.as_bool()))
                            .unwrap_or(false);
                        let url = format!("http://127.0.0.1:{port}/?t={tok}");
                        if let Some(tx) = ready_tx {
                            if !native {
                                open_app_window(&url, None, None);
                            }
                            let _ = tx.send(UiBackendStart::AlreadyRunning);
                            return Ok(());
                        }
                        if no_browser {
                            println!("{url}");
                        } else if !native {
                            open_app_window(&url, None, None);
                        }
                        return Ok(());
                    }
                }
                // Stale state file (PID reused or unresponsive server): clean up and start fresh.
                let _ = fs::remove_file(&srv_file);
            }
        }
    }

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
        .unwrap_or(0);
    let listener = match TcpListener::bind((bind_host.as_str(), wanted_port)).await {
        Ok(l) => l,
        Err(e) if !explicit_cli_port && (wanted_port != 0 || bind_host != "127.0.0.1") => {
            append_supervisor_log(&format!(
                "Configured UI bind {bind_host}:{wanted_port} failed ({e}); falling back to 127.0.0.1:0"
            ));
            TcpListener::bind("127.0.0.1:0").await?
        }
        Err(e) => return Err(e.into()),
    };
    let port = listener.local_addr()?.port();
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

    let state = UiState {
        port,
        bind_host: actual_bind_host,
        token: token.clone(),
        cli_allowed_hosts,
        cli_embed_origins,
        cli_cors_origins,
        repo_root,
        textes: Arc::new(textes),
        themes: Arc::new(themes),
        prefs: Arc::new(RwLock::new(load_json_object(&UiState::ui_prefs_path()))),
        assets: Arc::new(Mutex::new(HashMap::new())),
        op: Arc::new(Mutex::new(OpState::default())),
        pickers: Arc::new(Mutex::new(HashMap::new())),
        films: Arc::new(Mutex::new(HashMap::new())),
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
    };

    // Periodic ETag-aware update check & optional background pre-staging.
    {
        let st = state.clone();
        tokio::spawn(async move {
            let mut first = true;
            loop {
                let prefs = load_update_prefs();
                if prefs.auto_check && prefs.check_interval_hours > 0 {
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
            let running_ports: std::collections::HashSet<u16> =
                st.list_instances().into_iter().map(|r| r.port).collect();
            let mut spawned_any = false;
            let relaunch_ids: std::collections::HashSet<String> = relaunch_state
                .map(|rs| rs.restarted_perm_ids.into_iter().collect())
                .unwrap_or_default();
            for inst in perms_at_boot {
                let uses_funnel = effective_tunnel_mode_for_folder(&inst.folder) == "funnel";
                if running_ports.contains(&inst.port) {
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
                } else if (inst.autostart || relaunch_ids.contains(&inst.id)) && Path::new(&inst.folder).is_dir() {
                    if start_permanent_instance(&st, &inst).await.is_ok() {
                        spawned_any = true;
                    }
                }
            }
            let mut repair_tracker = FunnelRepairTracker::default();
            if spawned_any {
                tokio::time::sleep(Duration::from_secs(4)).await;
                auto_repair_permanent_funnel_routes(&st, &mut repair_tracker).await;
            } else {
                refresh_funnel_routes(&st).await;
            }
            check_root_funnel_conflict(&st, None).await;
            let mut last_wall = SystemTime::now();
            let (init_online, mut last_net_fp) = network_fingerprint();
            let mut last_net_online = init_online;
            st.network_online.store(init_online, Ordering::Relaxed);
            if !init_online {
                *st.network_status_note.write().unwrap() = "offline".to_string();
            }
            let mut last_auto_repair: Option<Instant> = None;
            let mut last_public_probe: Option<Instant> = Some(Instant::now());
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                    _ = st.force_network_check.notified() => {
                        last_public_probe = None;
                    }
                }
                let now_wall = SystemTime::now();
                let woke_from_sleep = now_wall
                    .duration_since(last_wall)
                    .map(|d| d > Duration::from_secs(45))
                    .unwrap_or(false);
                last_wall = now_wall;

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
    if let Some(tx) = ready_tx {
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

    let app = Router::new()
        .route(
            "/api/film",
            post(handle_ui_film_upload).layer(DefaultBodyLimit::disable()),
        )
        .fallback(any(handle_ui_request))
        .with_state(state);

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
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = stop.notified() => {}
            }
            let _ = fs::remove_file(&srv_file_cleanup);
        })
        .await?;

    let _ = fs::remove_file(&srv_file);
    Ok(())
}

const FUNNEL_REPAIR_BASE_BACKOFF_SECS: u64 = 30;
const FUNNEL_REPAIR_MAX_BACKOFF_SECS: u64 = 600;
const PERM_TUNNEL_GRACE_SECS: u64 = 20;

fn is_in_tunnel_grace(started_at: Option<Instant>, now: Instant) -> bool {
    started_at
        .map(|t| now.saturating_duration_since(t) < Duration::from_secs(PERM_TUNNEL_GRACE_SECS))
        .unwrap_or(false)
}

fn schedule_funnel_refresh(state: &UiState) {
    let st = state.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(2500)).await;
        refresh_funnel_routes(&st).await;
        tokio::time::sleep(Duration::from_millis(3000)).await;
        refresh_funnel_routes(&st).await;
        let running_ports: std::collections::HashSet<u16> =
            st.list_instances().into_iter().map(|r| r.port).collect();
        let missing: Vec<(u16, String)> = {
            let routes = st.funnel_routes.read().unwrap();
            load_permanent_instances()
                .into_iter()
                .filter(|inst| {
                    running_ports.contains(&inst.port)
                        && effective_tunnel_mode_for_folder(&inst.folder) == "funnel"
                        && !has_funnel_route(&routes, inst.port, &inst.slug)
                })
                .map(|inst| (inst.port, inst.slug))
                .collect()
        };
        if !missing.is_empty() {
            for (port, slug) in missing {
                let _ = ensure_funnel_path(port, &slug).await;
            }
            refresh_funnel_routes(&st).await;
        }
    });
}

#[derive(Debug, Default)]
struct FunnelRepairTracker {
    entries: HashMap<String, (u32, Instant)>,
}

impl FunnelRepairTracker {
    fn backoff_duration(failures: u32) -> Duration {
        let shift = failures.saturating_sub(1).min(5);
        let secs = (FUNNEL_REPAIR_BASE_BACKOFF_SECS << shift).min(FUNNEL_REPAIR_MAX_BACKOFF_SECS);
        Duration::from_secs(secs)
    }

    fn should_attempt(&self, id: &str, now: Instant) -> bool {
        match self.entries.get(id) {
            Some((_, next_attempt)) => now >= *next_attempt,
            None => true,
        }
    }

    fn record_failure(&mut self, id: &str, now: Instant) -> Duration {
        let failures = self
            .entries
            .get(id)
            .map(|(f, _)| f.saturating_add(1))
            .unwrap_or(1);
        let wait = Self::backoff_duration(failures);
        self.entries.insert(id.to_string(), (failures, now + wait));
        wait
    }

    fn reset(&mut self, id: &str) {
        self.entries.remove(id);
    }

    fn retain_active(&mut self, active_ids: &std::collections::HashSet<String>) {
        self.entries.retain(|k, _| active_ids.contains(k));
    }
}

fn has_funnel_route(routes: &[(u16, String, u16)], port: u16, slug: &str) -> bool {
    let expected = format!("/{slug}");
    routes
        .iter()
        .any(|(_, mount, lp)| *lp == port && mount == &expected)
}

fn has_funnel_route_for(routes: &[(u16, String, u16)], port: u16, expected_slug: Option<&str>) -> bool {
    match expected_slug.filter(|s| !s.trim().is_empty()) {
        Some(slug) => has_funnel_route(routes, port, slug),
        None => routes.iter().any(|(_, _, lp)| *lp == port),
    }
}

fn tailscale_refresh_on_launch_enabled() -> bool {
    load_config()
        .get("tailscaleRefreshOnLaunch")
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

fn auto_clean_dead_root_funnel_enabled() -> bool {
    load_config()
        .get("autoCleanDeadRootFunnel")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn has_any_active_funnel(state: &UiState) -> bool {
    let instances = state.list_instances();
    let running_ports: std::collections::HashSet<u16> =
        instances.iter().map(|r| r.port).collect();
    if load_permanent_instances().into_iter().any(|inst| {
        running_ports.contains(&inst.port)
            && effective_tunnel_mode_for_folder(&inst.folder) == "funnel"
    }) {
        return true;
    }
    instances
        .iter()
        .any(|r| effective_tunnel_mode_for_folder(&r.project) == "funnel")
}

fn has_any_active_cloudflare(state: &UiState) -> bool {
    let instances = state.list_instances();
    let running_ports: std::collections::HashSet<u16> =
        instances.iter().map(|r| r.port).collect();
    if load_permanent_instances().into_iter().any(|inst| {
        running_ports.contains(&inst.port)
            && effective_tunnel_mode_for_folder(&inst.folder) == "cloudflare"
    }) {
        return true;
    }
    instances
        .iter()
        .any(|r| effective_tunnel_mode_for_folder(&r.project) == "cloudflare")
}

async fn sync_served_public_url(state: &UiState, port: u16, url: &str) {
    if url.is_empty() {
        return;
    }
    let _ = state
        .call_mcp_admin("set-public-url", Some(json!({ "url": url })), port)
        .await;
}

async fn refresh_cloudflare_instances(state: &UiState) -> usize {
    let instances = state.list_instances();
    let perms = load_permanent_instances();
    let mut refreshed = 0usize;
    for rec in instances {
        let folder = perms
            .iter()
            .find(|p| p.port == rec.port)
            .map(|p| p.folder.as_str())
            .unwrap_or(rec.project.as_str());
        if effective_tunnel_mode_for_folder(folder) == "cloudflare" {
            if let Ok(Some(v)) = state
                .call_mcp_admin("refresh-tunnel", Some(json!({})), rec.port)
                .await
            {
                if v.get("success").and_then(|x| x.as_bool()).unwrap_or(false) {
                    refreshed += 1;
                }
            }
        }
    }
    refreshed
}

struct RecoveringFlagGuard {
    flag: Arc<AtomicBool>,
}

impl Drop for RecoveringFlagGuard {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::Relaxed);
    }
}

/// Reconnects Tailscale (waking it silently if stopped/closed, else cycling `down` -> `up`),
/// refreshes every running Funnel route (`off` -> `--bg`) without touching non-Rebound routes,
/// and syncs live URLs back to running `serve` instances.
async fn reconnect_tailscale_and_routes(state: &UiState) -> (bool, usize, String) {
    if state.tailscale_recovering.swap(true, Ordering::SeqCst) {
        let host = state.funnel_host.read().unwrap().clone();
        return (false, 0, host);
    }
    let _guard = RecoveringFlagGuard {
        flag: state.tailscale_recovering.clone(),
    };
    *state.network_status_note.write().unwrap() = "recovering".to_string();

    let mut bounced = false;
    match bounce_tailscale_connection().await {
        Ok(Some(dns)) => {
            *state.funnel_host.write().unwrap() = dns;
            bounced = true;
            *state.network_status_note.write().unwrap() = String::new();
        }
        Ok(None) => {
            let snap = tailscale_snapshot().await;
            if snap.needs_login() {
                *state.network_status_note.write().unwrap() = "tailscale_needs_login".to_string();
            } else {
                *state.network_status_note.write().unwrap() = String::new();
            }
        }
        Err(e) => {
            let msg = e.to_string();
            append_supervisor_log(&format!(
                "Tailscale wake/cycle unavailable ({msg}); refreshing Funnel handlers directly"
            ));
            if msg.to_ascii_lowercase().contains("login") {
                *state.network_status_note.write().unwrap() = "tailscale_needs_login".to_string();
            } else {
                *state.network_status_note.write().unwrap() = String::new();
            }
        }
    }

    if state.funnel_host.read().unwrap().is_empty() {
        if let Some(dns) = tailscale_dns_name().await {
            *state.funnel_host.write().unwrap() = dns;
        }
    }

    let host = state.funnel_host.read().unwrap().clone();
    let instances = state.list_instances();
    let running_ports: std::collections::HashSet<u16> =
        instances.iter().map(|r| r.port).collect();
    let perms = load_permanent_instances();
    let mut perm_ports = std::collections::HashSet::new();
    let mut repaired = 0usize;
    for inst in &perms {
        perm_ports.insert(inst.port);
        if running_ports.contains(&inst.port)
            && effective_tunnel_mode_for_folder(&inst.folder) == "funnel"
            && cycle_funnel_path(inst.port, &inst.slug).await
        {
            repaired += 1;
            if !host.is_empty() {
                let pub_url = format!("https://{host}/{}", inst.slug);
                sync_served_public_url(state, inst.port, &pub_url).await;
            }
        }
    }
    for rec in &instances {
        if !perm_ports.contains(&rec.port)
            && effective_tunnel_mode_for_folder(&rec.project) == "funnel"
        {
            if let Ok(Some(v)) = state
                .call_mcp_admin("refresh-tunnel", Some(json!({})), rec.port)
                .await
            {
                if v.get("success").and_then(|x| x.as_bool()).unwrap_or(false) {
                    repaired += 1;
                }
            }
        }
    }
    refresh_funnel_routes(state).await;
    state.funnel_repair_failures.write().unwrap().clear();
    check_root_funnel_conflict(state, None).await;
    (bounced, repaired, host)
}

fn is_local_rebound_target(target: &str, state: &UiState) -> bool {
    let mut ports: std::collections::HashSet<u16> =
        state.list_instances().into_iter().map(|r| r.port).collect();
    for inst in load_permanent_instances() {
        ports.insert(inst.port);
    }
    crate::tunnel::is_local_target_in_ports(target, &ports)
}

/// Checks whether an unrelated root `/` Funnel handler (such as a stale LAN proxy from a previous
/// network) is blocking `/.well-known/oauth-protected-resource` for Gemini/Claude.
/// When `any_project_route_ok == Some(false)`, transport timeouts are treated as a general outage rather than blaming `/`.
async fn check_root_funnel_conflict(state: &UiState, any_project_route_ok: Option<bool>) {
    if std::env::var("EASY_MCP_NO_TS_BOUNCE").is_ok()
        || !state.network_online.load(Ordering::Relaxed)
    {
        return;
    }
    let host = state.funnel_host.read().unwrap().clone();
    if host.is_empty() {
        return;
    }
    let Some(target) = query_root_funnel_proxy().await else {
        state.root_route_blocked_target.write().unwrap().clear();
        *state.root_route_fail_streak.lock().unwrap() = (String::new(), 0);
        return;
    };
    if is_local_rebound_target(&target, state) {
        state.root_route_blocked_target.write().unwrap().clear();
        *state.root_route_fail_streak.lock().unwrap() = (String::new(), 0);
        return;
    }
    let pub_ip = resolve_public_funnel_ip(&host).await;
    let client = probe_http_client_for_host(&host, pub_ip);
    match probe_root_well_known_status(&client, &host).await {
        RootWellKnownProbe::Ok => {
            state.root_route_blocked_target.write().unwrap().clear();
            *state.root_route_fail_streak.lock().unwrap() = (String::new(), 0);
        }
        RootWellKnownProbe::TransportFailed if any_project_route_ok == Some(false) => {
            // Do not blame `/` during a general gateway/internet outage.
        }
        RootWellKnownProbe::ServerError(_) | RootWellKnownProbe::TransportFailed => {
            let count = {
                let mut streak = state.root_route_fail_streak.lock().unwrap();
                if streak.0 == target {
                    streak.1 = streak.1.saturating_add(1);
                } else {
                    *streak = (target.clone(), 1);
                }
                streak.1
            };
            if auto_clean_dead_root_funnel_enabled() && count >= 2 && remove_funnel_root_route().await {
                state.root_route_blocked_target.write().unwrap().clear();
                *state.root_route_fail_streak.lock().unwrap() = (String::new(), 0);
                append_supervisor_log(&format!(
                    "Auto-removed dead Tailscale root Funnel route / -> {target} (autoCleanDeadRootFunnel enabled)"
                ));
                return;
            }
            let prev = state.root_route_blocked_target.read().unwrap().clone();
            if prev != target {
                append_supervisor_log(&format!(
                    "Dead Tailscale root Funnel route / -> {target} is blocking /.well-known/* for Gemini/Claude MCP clients"
                ));
            }
            *state.root_route_blocked_target.write().unwrap() = target;
        }
    }
}

/// Probes Tailscale daemon health and one active Funnel route end-to-end when localhost is healthy.
/// Wakes Tailscale if stopped/closed, cycles routes, and uses pool-free HTTP clients pinned to the
/// real public Funnel ingress IP (via DoH) so MagicDNS loopback never masks real internet failures.
async fn verify_and_heal_public_funnel_gateway(state: &UiState, tracker: &mut FunnelRepairTracker) {
    if std::env::var("EASY_MCP_NO_TS_BOUNCE").is_ok()
        || !state.network_online.load(Ordering::Relaxed)
    {
        return;
    }

    let running_ports: std::collections::HashSet<u16> =
        state.list_instances().into_iter().map(|r| r.port).collect();
    let active_funnel: Vec<PermanentInstance> = load_permanent_instances()
        .into_iter()
        .filter(|inst| {
            running_ports.contains(&inst.port)
                && effective_tunnel_mode_for_folder(&inst.folder) == "funnel"
        })
        .collect();
    if active_funnel.is_empty() {
        return;
    }

    let snap = tailscale_snapshot().await;
    if snap.needs_login() {
        *state.network_status_note.write().unwrap() = "tailscale_needs_login".to_string();
        return;
    }
    if !snap.dns_name.is_empty() {
        let mut w = state.funnel_host.write().unwrap();
        if *w != snap.dns_name {
            *w = snap.dns_name.clone();
        }
    }

    let now = Instant::now();
    if !snap.daemon_reachable || snap.backend_state != "Running" || snap.has_connectivity_warning() {
        if tracker.should_attempt("__gateway_probe__", now) {
            append_supervisor_log(&format!(
                "Tailscale unhealthy (reachable={}, state={}, online={}) — waking/reconnecting",
                snap.daemon_reachable, snap.backend_state, snap.self_online
            ));
            let (bounced, repaired, new_host) = reconnect_tailscale_and_routes(state).await;
            if (bounced || repaired > 0) && !new_host.is_empty() {
                tokio::time::sleep(Duration::from_millis(1500)).await;
                let pub_ip = resolve_public_funnel_ip(&new_host).await;
                let fresh_client = probe_http_client_for_host(&new_host, pub_ip);
                if let Some(sample) = active_funnel.first() {
                    if probe_public_funnel_route(&fresh_client, &new_host, &sample.slug).await {
                        tracker.reset("__gateway_probe__");
                        *state.network_status_note.write().unwrap() = String::new();
                        append_supervisor_log("Tailscale and public Funnel gateway recovered");
                        return;
                    }
                }
            }
            let wait = tracker.record_failure("__gateway_probe__", Instant::now());
            append_supervisor_log(&format!(
                "Tailscale recovery pending (next retry in {}s)",
                wait.as_secs()
            ));
        }
        return;
    }

    let mut host = state.funnel_host.read().unwrap().clone();
    if host.is_empty() {
        if let Ok(Some(dns)) = ensure_tailscale_running(Duration::from_secs(10)).await {
            *state.funnel_host.write().unwrap() = dns.clone();
            host = dns;
        }
    }
    if host.is_empty() {
        return;
    }

    let local_healthy: Vec<&PermanentInstance> = active_funnel
        .iter()
        .filter(|inst| {
            std::net::TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], inst.port)),
                Duration::from_millis(500),
            )
            .is_ok()
        })
        .collect();
    if local_healthy.is_empty() {
        check_root_funnel_conflict(state, None).await;
        return;
    }

    let pub_ip = resolve_public_funnel_ip(&host).await;
    let probe_client = probe_http_client_for_host(&host, pub_ip);
    let (ok_routes, failed_routes) = probe_routes_partition(&probe_client, &host, &local_healthy).await;
    check_root_funnel_conflict(state, Some(!ok_routes.is_empty())).await;
    for inst in &ok_routes {
        tracker.reset(&inst.slug);
    }
    if failed_routes.is_empty() {
        tracker.reset("__gateway_probe__");
        *state.network_status_note.write().unwrap() = String::new();
        return;
    }

    // Partial outage: only some active routes are unreachable, cycle only those without disturbing healthy routes.
    if failed_routes.len() < local_healthy.len() {
        for inst in failed_routes {
            if !tracker.should_attempt(&inst.slug, now) {
                continue;
            }
            append_supervisor_log(&format!(
                "Public Tailscale Funnel route /{} unreachable while 127.0.0.1:{} is healthy -- cycling route",
                inst.slug, inst.port
            ));
            if cycle_funnel_path(inst.port, &inst.slug).await {
                sync_served_public_url(state, inst.port, &format!("https://{host}/{}", inst.slug)).await;
            }
            tokio::time::sleep(Duration::from_millis(1200)).await;
            let recheck_client = probe_http_client_for_host(&host, pub_ip);
            if probe_public_funnel_route(&recheck_client, &host, &inst.slug).await {
                tracker.reset(&inst.slug);
                append_supervisor_log(&format!(
                    "Public Tailscale Funnel route /{} recovered",
                    inst.slug
                ));
            } else {
                let wait = tracker.record_failure(&inst.slug, Instant::now());
                append_supervisor_log(&format!(
                    "Public Tailscale Funnel route /{} still unreachable (next retry in {}s)",
                    inst.slug, wait.as_secs()
                ));
            }
        }
        return;
    }

    if !tracker.should_attempt("__gateway_probe__", now) {
        return;
    }
    append_supervisor_log(&format!(
        "Public Tailscale Funnel gateway probe failed for all {} active route(s) while localhost is healthy -- cycling routes",
        local_healthy.len()
    ));
    for inst in &local_healthy {
        if cycle_funnel_path(inst.port, &inst.slug).await {
            sync_served_public_url(state, inst.port, &format!("https://{host}/{}", inst.slug)).await;
        }
    }
    refresh_funnel_routes(state).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let probe_after_cycle = probe_http_client_for_host(&host, pub_ip);
    let (ok_after_cycle, fail_after_cycle) =
        probe_routes_partition(&probe_after_cycle, &host, &local_healthy).await;
    for inst in &ok_after_cycle {
        tracker.reset(&inst.slug);
    }
    if fail_after_cycle.is_empty() {
        tracker.reset("__gateway_probe__");
        *state.network_status_note.write().unwrap() = String::new();
        append_supervisor_log("Public Tailscale Funnel gateway recovered after route cycle");
        return;
    }

    let (bounced, _, new_host) = reconnect_tailscale_and_routes(state).await;
    let check_host = if !new_host.is_empty() { new_host } else { host };
    if bounced {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let check_ip = resolve_public_funnel_ip(&check_host).await;
        let probe_after_bounce = probe_http_client_for_host(&check_host, check_ip);
        let (ok_after_bounce, fail_after_bounce) =
            probe_routes_partition(&probe_after_bounce, &check_host, &local_healthy).await;
        for inst in &ok_after_bounce {
            tracker.reset(&inst.slug);
        }
        if fail_after_bounce.is_empty() {
            tracker.reset("__gateway_probe__");
            *state.network_status_note.write().unwrap() = String::new();
            append_supervisor_log("Public Tailscale Funnel gateway recovered after Tailscale reconnect");
            return;
        }
    }
    let wait = tracker.record_failure("__gateway_probe__", Instant::now());
    append_supervisor_log(&format!(
        "Public Tailscale Funnel gateway probe still failing (next retry in {}s)",
        wait.as_secs()
    ));
}

async fn probe_routes_partition<'a>(
    client: &reqwest::Client,
    host: &str,
    routes: &[&'a PermanentInstance],
) -> (Vec<&'a PermanentInstance>, Vec<&'a PermanentInstance>) {
    let futs = routes.iter().map(|inst| async move {
        let ok = probe_public_funnel_route(client, host, &inst.slug).await;
        (*inst, ok)
    });
    let results = futures_util::future::join_all(futs).await;
    let mut ok_list = Vec::new();
    let mut fail_list = Vec::new();
    for (inst, ok) in results {
        if ok {
            ok_list.push(inst);
        } else {
            fail_list.push(inst);
        }
    }
    (ok_list, fail_list)
}

fn effective_tunnel_mode_for_folder(folder: &str) -> String {
    crate::config::effective_tunnel_mode_for_folder(folder)
}

async fn auto_repair_permanent_funnel_routes(state: &UiState, tracker: &mut FunnelRepairTracker) {
    let perms: Vec<PermanentInstance> = load_permanent_instances()
        .into_iter()
        .filter(|inst| effective_tunnel_mode_for_folder(&inst.folder) == "funnel")
        .collect();
    if perms.is_empty() {
        tracker.entries.clear();
        state.funnel_repair_failures.write().unwrap().clear();
        return;
    }

    if state.funnel_host.read().unwrap().is_empty() {
        if let Some(dns) = tailscale_dns_name().await {
            *state.funnel_host.write().unwrap() = dns;
        }
    }

    refresh_funnel_routes(state).await;

    let running_ports: std::collections::HashSet<u16> =
        state.list_instances().into_iter().map(|r| r.port).collect();
    let active_ids: std::collections::HashSet<String> = perms
        .iter()
        .filter(|inst| running_ports.contains(&inst.port))
        .map(|inst| inst.id.clone())
        .collect();
    tracker.retain_active(&active_ids);

    let now = Instant::now();
    let mut attempted: Vec<(String, u16, String)> = Vec::new();
    {
        let routes = state.funnel_routes.read().unwrap();
        for inst in &perms {
            if !running_ports.contains(&inst.port) {
                continue;
            }
            if has_funnel_route(&routes, inst.port, &inst.slug) {
                tracker.reset(&inst.id);
                continue;
            }
            if tracker.should_attempt(&inst.id, now) {
                attempted.push((inst.id.clone(), inst.port, inst.slug.clone()));
            }
        }
    }

    if attempted.is_empty() {
        let mut fail_map = state.funnel_repair_failures.write().unwrap();
        fail_map.clear();
        for (id, (count, _)) in &tracker.entries {
            fail_map.insert(id.clone(), *count);
        }
        return;
    }

    let mut succeeded_any = false;
    let mut failed_ids = std::collections::HashSet::new();
    for (id, port, slug) in &attempted {
        if ensure_funnel_path(*port, slug).await {
            succeeded_any = true;
        } else {
            failed_ids.insert(id.clone());
        }
    }

    if succeeded_any {
        refresh_funnel_routes(state).await;
    }

    let after = Instant::now();
    let routes = state.funnel_routes.read().unwrap().clone();
    for (id, port, slug) in &attempted {
        if !failed_ids.contains(id) && has_funnel_route(&routes, *port, slug) {
            tracker.reset(id);
            append_supervisor_log(&format!(
                "Auto-repaired Funnel route /{slug} -> 127.0.0.1:{port}"
            ));
        } else {
            let wait = tracker.record_failure(id, after);
            append_supervisor_log(&format!(
                "Funnel auto-repair failed for /{slug} (retry in {}s)",
                wait.as_secs()
            ));
        }
    }
    {
        let mut fail_map = state.funnel_repair_failures.write().unwrap();
        fail_map.clear();
        for (id, (count, _)) in &tracker.entries {
            fail_map.insert(id.clone(), *count);
        }
    }
}

async fn refresh_funnel_routes(state: &UiState) {
    let mut cmd = Command::new(tailscale_bin());
    cmd.args(["funnel", "status"]);
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(0x0800_0000);
    }
    match cmd.output().await {
        Ok(o) if o.status.success() => {
            let out = String::from_utf8_lossy(&o.stdout);
            let parsed = parse_funnel_routes(&out);
            *state.funnel_routes.write().unwrap() = parsed;
        }
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            append_supervisor_log(&format!(
                "tailscale funnel status failed ({}): {}",
                o.status,
                if err.is_empty() { "no stderr" } else { &err }
            ));
        }
        Err(e) => {
            append_supervisor_log(&format!("tailscale funnel status exec error: {e}"));
        }
    }
}

fn split_origin_list(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for tok in raw.split(|c: char| c == ',' || c == ';' || c.is_whitespace()) {
        let s = tok.trim();
        if !s.is_empty() && !s.contains('\r') && !s.contains('\n') && !out.iter().any(|x| x == s) {
            out.push(s.to_string());
        }
    }
    out
}

/// Splits comma/semicolon/newline-separated settings lists while preserving internal spaces
/// (required for paths like `C:\Program Files\...` and commands like `git push --force`).
fn split_comma_list(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for tok in raw.split(|c: char| matches!(c, ',' | ';' | '\n' | '\r')) {
        let s = tok.trim();
        if !s.is_empty() && !out.iter().any(|x| x == s) {
            out.push(s.to_string());
        }
    }
    out
}

fn configured_ui_string_list(key: &str) -> Vec<String> {
    let cfg = load_config();
    let Some(val) = cfg.get("ui").and_then(|v| v.get(key)) else {
        return Vec::new();
    };
    if let Some(arr) = val.as_array() {
        let mut out = Vec::new();
        for item in arr {
            if let Some(s) = item.as_str() {
                for clean in split_origin_list(s) {
                    if !out.contains(&clean) {
                        out.push(clean);
                    }
                }
            }
        }
        return out;
    }
    if let Some(s) = val.as_str() {
        return split_origin_list(s);
    }
    Vec::new()
}

fn effective_embed_origins(state: &UiState) -> String {
    let mut list = configured_ui_string_list("embedOrigins");
    for s in &state.cli_embed_origins {
        if !list.contains(s) {
            list.push(s.clone());
        }
    }
    list.join(" ")
}

fn effective_cors_origins(state: &UiState) -> Vec<String> {
    let mut list = configured_ui_string_list("corsOrigins");
    for s in &state.cli_cors_origins {
        if !list.contains(s) {
            list.push(s.clone());
        }
    }
    list
}

fn effective_allowed_hosts(state: &UiState) -> Vec<String> {
    let mut list = configured_ui_string_list("allowedHosts");
    for s in &state.cli_allowed_hosts {
        if !list.contains(s) {
            list.push(s.clone());
        }
    }
    list
}

fn configured_read_only_token() -> Option<String> {
    let cfg = load_config();
    cfg.get("ui")
        .and_then(|v| v.get("readOnlyToken"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| s.len() >= 16)
        .map(str::to_string)
}

fn host_without_port(host: &str) -> &str {
    let h = host.trim();
    if let Some(rest) = h.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            return &h[..=end + 1];
        }
    }
    h.rsplit_once(':').map(|(left, _)| left).unwrap_or(h)
}

fn is_allowed_ui_host(host: &str, port: u16, bind_host: &str, allowed: &[String]) -> bool {
    let h = host.trim();
    if h.is_empty() {
        return false;
    }
    let expected_ip = format!("127.0.0.1:{port}");
    let expected_lh = format!("localhost:{port}");
    let expected_v6 = format!("[::1]:{port}");
    if h.eq_ignore_ascii_case(&expected_ip)
        || h.eq_ignore_ascii_case(&expected_lh)
        || h.eq_ignore_ascii_case(&expected_v6)
    {
        return true;
    }
    if !bind_host.is_empty() && bind_host != "0.0.0.0" && bind_host != "::" {
        let expected_bind = format!("{bind_host}:{port}");
        if h.eq_ignore_ascii_case(&expected_bind) {
            return true;
        }
    }
    let bare = host_without_port(h);
    for entry in allowed {
        let pat = entry.trim();
        if pat.is_empty() {
            continue;
        }
        if pat == "*" || h.eq_ignore_ascii_case(pat) || bare.eq_ignore_ascii_case(pat) {
            return true;
        }
        if let Some(suffix) = pat.strip_prefix("*.") {
            let low = bare.to_ascii_lowercase();
            let suf_low = suffix.to_ascii_lowercase();
            if low == suf_low || low.ends_with(&format!(".{suf_low}")) {
                return true;
            }
        }
    }
    false
}

fn cors_origin_for(origin: &str, allowed: &[String]) -> Option<String> {
    let o = origin.trim();
    if o.is_empty() || o.contains('\r') || o.contains('\n') {
        return None;
    }
    for entry in allowed {
        let pat = entry.trim();
        if pat == "*" {
            return Some("*".to_string());
        }
        if pat.eq_ignore_ascii_case(o) {
            return Some(o.to_string());
        }
    }
    None
}

fn apply_ui_cors(resp: &mut Response, req_origin: Option<&str>, allowed: &[String]) {
    let Some(origin) = req_origin else {
        return;
    };
    let Some(allow_val) = cors_origin_for(origin, allowed) else {
        return;
    };
    if let Ok(v) = allow_val.parse() {
        resp.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, v);
    }
    resp.headers_mut()
        .insert(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, POST, OPTIONS".parse().unwrap());
    resp.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        "X-Token, Authorization, Content-Type".parse().unwrap(),
    );
    resp.headers_mut().insert(header::VARY, "Origin".parse().unwrap());
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuthScope {
    Admin,
    ReadOnly,
}

fn extract_request_token<'a>(
    headers: &'a HeaderMap,
    query: &'a HashMap<String, String>,
    allow_query: bool,
) -> &'a str {
    if let Some(v) = headers.get("x-token").and_then(|v| v.to_str().ok()) {
        if !v.is_empty() {
            return v;
        }
    }
    if let Some(auth) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        if let Some(rest) = auth.strip_prefix("Bearer ").or_else(|| auth.strip_prefix("bearer ")) {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                return trimmed;
            }
        }
    }
    if allow_query {
        if let Some(t) = query.get("t").map(String::as_str) {
            if !t.is_empty() {
                return t;
            }
        }
    }
    ""
}

fn authenticate_ui_request(
    state: &UiState,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
    allow_query: bool,
) -> Option<AuthScope> {
    let tok = extract_request_token(headers, query, allow_query);
    if tok.is_empty() {
        return None;
    }
    if safe_equal(tok, &state.token) {
        return Some(AuthScope::Admin);
    }
    if let Some(ro) = configured_read_only_token() {
        if safe_equal(tok, &ro) {
            return Some(AuthScope::ReadOnly);
        }
    }
    None
}

fn ui_security_headers(resp: &mut Response, embed_origins: &str) {
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    resp.headers_mut()
        .insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    let ancestors = if embed_origins.trim().is_empty() {
        "frame-ancestors 'self'".to_string()
    } else {
        format!("frame-ancestors 'self' {}", embed_origins.trim())
    };
    let csp = format!(
        "default-src 'self'; img-src 'self' data: blob:; style-src 'self' 'unsafe-inline'; frame-src http://127.0.0.1:* http://localhost:*; media-src 'self' blob:; {ancestors}"
    );
    if let Ok(val) = csp.parse() {
        resp.headers_mut().insert(header::CONTENT_SECURITY_POLICY, val);
    }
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
    if method == Method::OPTIONS {
        let mut resp = StatusCode::NO_CONTENT.into_response();
        if path == "/embed.js" {
            resp.headers_mut()
                .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*".parse().unwrap());
            resp.headers_mut()
                .insert(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, OPTIONS".parse().unwrap());
        } else {
            apply_ui_cors(&mut resp, req_origin, &cors_origins);
        }
        return resp;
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
            "/scene-logique.js" => Some(("scene-logique.js", EMBED_SCENE_JS, "text/javascript; charset=utf-8")),
            "/app.css" => Some(("app.css", EMBED_APP_CSS, "text/css; charset=utf-8")),
            "/themes.css" => Some(("themes.css", EMBED_THEMES_CSS, "text/css; charset=utf-8")),
            "/textes.json" => Some(("textes.json", EMBED_TEXTES_JSON, "application/json; charset=utf-8")),
            "/icone.png" => Some(("icone.png", EMBED_ICONE_PNG, "image/png")),
            "/icone.svg" => Some(("icone.svg", EMBED_ICONE_SVG, "image/svg+xml; charset=utf-8")),
            _ => None,
        };
        if let Some((name, fallback, mime)) = asset {
            let bytes = state.load_asset(name, fallback);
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
            "/api/project-icon" | "/api/widgets/summary" | "/api/events" | "/api/embed/catalog"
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
                    | "/api/env"
                    | "/api/doctor"
                    | "/api/config"
                    | "/api/mcp"
                    | "/api/scene"
                    | "/api/scene-file"
                    | "/api/scene-capture"
                    | "/api/scene-raw"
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
        "/api/widgets/summary" => handle_ui_widgets_summary(&state, &query).await,
        "/api/events" => handle_ui_events(&state, &query),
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
        "/api/film-etat" => handle_ui_film_status(&state, &body),
        "/api/film-fichier" => handle_ui_film_download(&state, &query),
        "/api/memoire" => handle_ui_memory(&state, &body),
        "/api/prefs" => handle_ui_prefs(&state, &method, &body),
        "/api/favoris" => handle_ui_favoris(&state, &method, &body),
        "/api/snippets" => handle_ui_snippets(&state, &query).await,
        "/api/aistudio/status" => Json(state.aistudio.status_json().await).into_response(),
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
        "/api/theme" => handle_ui_theme(&state, &body),
        "/api/langue" => handle_ui_lang(&state, &body),
        "/api/show-window" => {
            let native = notify_native_ui(NativeUiCommand::ShowWindow);
            Json(json!({ "ok": true, "native": native })).into_response()
        }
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
            let native = notify_native_ui(NativeUiCommand::NotifyAttention {
                title: title.clone(),
                body: text.clone(),
                critical,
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
    let chosen_theme = prefs
        .get("theme")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            state
                .themes
                .first()
                .and_then(|t| t["id"].as_str())
                .unwrap_or("neon-planetaire")
                .to_string()
        });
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
            let _ = crate::config::update_project_overrides(proj_p, |m| m.clear());
            sync_live_project_settings(state, Some(proj_p)).await;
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
            let (nested_key, need_sync) = if let Some(rest) = reset_key.strip_prefix("bac:") {
                (
                    format!("sandbox.{rest}"),
                    matches!(rest, "worktreeParSeance" | "autoriserReseauLocal"),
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
                )
            };
            let _ = crate::config::update_project_overrides(proj_p, |m| {
                crate::config::remove_nested_value(m, &nested_key);
            });
            if need_sync {
                sync_live_project_settings(state, Some(proj_p)).await;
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
            let _ = crate::config::update_project_overrides(proj_p, |m| match preset {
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
            });
            sync_live_project_settings(state, Some(proj_p)).await;
            return Json(json!({
                "ok": true,
                "recharger": true,
                "message": state.t("srv.save.project_preset", &[("preset", preset.to_string())])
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
            let _ = crate::config::update_project_overrides(proj_p, |m| {
                *m = src_ov;
            });
            sync_live_project_settings(state, Some(proj_p)).await;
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
        if cfg_p.is_file() {
            let _ = fs::copy(&cfg_p, cfg_p.with_extension("json.bak"));
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&Value::Object(g)) {
            let _ = write_atomic(&cfg_p, &bytes, false);
            crate::config::invalidate_config_caches();
        }
        sync_live_project_settings(state, None).await;
        return Json(json!({
            "ok": true,
            "recharger": true,
            "message": state.t("srv.save.project_preset", &[("preset", preset.to_string())])
        }))
        .into_response();
    }

    let mut easy = load_json_object(&config_file());
    let mut proj_patch_entries: Vec<(String, Value)> = Vec::new();
    let bac_path = crate::config::sandbox_config_file();
    let mut bac = load_json_object(&bac_path);
    let mut touched_easy = false;
    let mut touched_bac = false;
    let mut live_sync_needed = false;
    let mut tray_setting_touched = false;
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
                "rules.extraInstructions"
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
            let _ = crate::config::update_project_overrides(proj_p, |m| {
                for (rk, rv) in proj_patch_entries {
                    crate::config::set_nested_value(m, &rk, rv);
                }
            });
        } else {
            let cfg_p = config_file();
            if cfg_p.is_file() {
                let _ = fs::copy(&cfg_p, cfg_p.with_extension("json.bak"));
            }
            if let Ok(bytes) = serde_json::to_vec_pretty(&Value::Object(easy)) {
                let _ = write_atomic(&cfg_p, &bytes, false);
                crate::config::invalidate_config_caches();
            }
            if tray_setting_touched {
                notify_native_ui(NativeUiCommand::SyncTray);
            }
        }
    }
    if touched_bac {
        if let Some(parent) = bac_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if bac_path.is_file() {
            let _ = fs::copy(&bac_path, bac_path.with_extension("json.bak"));
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&Value::Object(bac)) {
            let _ = write_atomic(&bac_path, &bytes, false);
        }
    }
    if live_sync_needed {
        sync_live_project_settings(state, project_path.as_deref()).await;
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
    let chosen_theme = prefs
        .get("theme")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| {
            state
                .themes
                .first()
                .and_then(|t| t["id"].as_str())
                .unwrap_or("neon-planetaire")
                .to_string()
        });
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
                json!({
                    "port": r.port,
                    "dossier": r.project,
                    "sandbox": r.sandbox,
                    "actif": r.port == target.port,
                    "overrideCount": ov_count,
                    "overrideBadges": ov_badges,
                    "gitBranch": git_branch,
                })
            })
            .collect()
    };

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

    Json(json!({
        "enMarche": true,
        "readOnlyAuth": read_only_auth,
        "port": target.port,
        "sandbox": d["sandbox"],
        "sandboxEngine": d["sandboxEngine"],
        "instances": inst,
        "permanentes": permanentes_out,
        "sessions": d["sessions"],
        "dossier": d["project"],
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
        "plan": d["plan"],
    }))
    .into_response()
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
    let mut ids: Vec<u64> = dash["changes"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|c| !c["undone"].as_bool().unwrap_or(false))
        .filter_map(|c| c["id"].as_u64())
        .collect();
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
        ],
        Bytes::from_static(EMBED_ICONE_PNG),
    )
        .into_response()
}

async fn handle_ui_doctor() -> Response {
    let report = crate::sandbox::build_doctor_report().await;
    Json(report).into_response()
}

fn strip_sensitive_backup_fields(cfg: &mut Map<String, Value>) {
    cfg.remove("token");
    cfg.remove("adminToken");
    cfg.remove("apiKey");
    if let Some(ui) = cfg.get_mut("ui").and_then(|v| v.as_object_mut()) {
        ui.remove("readOnlyToken");
    }
}

async fn build_widgets_summary(state: &UiState, project_filter: Option<&str>) -> Value {
    let filter_clean = project_filter.map(str::trim).filter(|s| !s.is_empty());
    let running = state.list_instances();
    let perms = load_permanent_instances();
    let mut projects_out: Vec<Value> = Vec::new();
    let mut seen_ports: std::collections::HashSet<u16> = std::collections::HashSet::new();
    let mut total_agents = 0usize;
    let mut total_pending = 0usize;
    let mut total_calls = 0u64;
    let mut total_errors = 0u64;
    let mut active_count = 0usize;

    let matches_filter = |slug: &str, name: &str, port: u16| -> bool {
        let Some(f) = filter_clean else {
            return true;
        };
        if let Ok(p) = f.parse::<u16>() {
            return port == p;
        }
        slug.eq_ignore_ascii_case(f) || name.eq_ignore_ascii_case(f)
    };

    for perm in &perms {
        seen_ports.insert(perm.port);
        let name = Path::new(&perm.folder)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&perm.slug);
        if !matches_filter(&perm.slug, name, perm.port) {
            continue;
        }
        let rec = running.iter().find(|r| r.port == perm.port);
        let mut active_calls = 0usize;
        let mut calls = 0u64;
        let mut errs = 0u64;
        let mut pending = 0usize;
        let mut uptime_sec = 0u64;
        let mut tunnel_mode = effective_tunnel_mode_for_folder(&perm.folder);
        let mut tunnel_ok = false;
        let mut sandbox = false;
        let mut read_only = false;
        let active = rec.is_some();
        if let Some(r) = rec {
            active_count += 1;
            sandbox = r.sandbox;
            if let Ok(Some(d)) = state.call_mcp_admin("dashboard", None, r.port).await {
                active_calls = d["activeCalls"].as_array().map(|a| a.len()).unwrap_or(0);
                calls = d["totalCalls"].as_u64().unwrap_or(0);
                errs = d["totalErrors"].as_u64().unwrap_or(0);
                pending = d["pendingAccessRequests"].as_array().map(|a| a.len()).unwrap_or(0);
                uptime_sec = d["uptimeSec"].as_u64().unwrap_or(0);
                if let Some(tm) = d["tunnelMode"].as_str() {
                    tunnel_mode = tm.to_string();
                }
                tunnel_ok = d["tunnelError"].as_str().unwrap_or("").trim().is_empty();
                read_only = d["readOnly"].as_bool().unwrap_or(false);
            }
        }
        total_agents += active_calls;
        total_pending += pending;
        total_calls += calls;
        total_errors += errs;
        let branch = if Path::new(&perm.folder).is_dir() {
            read_git_branch(Path::new(&perm.folder))
        } else {
            None
        };
        projects_out.push(json!({
            "slug": perm.slug,
            "name": name,
            "port": perm.port,
            "iconUrl": format!("/api/project-icon?slug={}", perm.slug),
            "active": active,
            "sandbox": sandbox,
            "readOnly": read_only,
            "gitBranch": branch,
            "activeCalls": active_calls,
            "totalCalls": calls,
            "errors": errs,
            "pendingAccess": pending,
            "uptimeSec": uptime_sec,
            "tunnelMode": tunnel_mode,
            "tunnelOk": tunnel_ok,
        }));
    }

    for rec in &running {
        if seen_ports.contains(&rec.port) {
            continue;
        }
        let name = Path::new(&rec.project)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("project");
        let slug = slugify_folder(&rec.project);
        if !matches_filter(&slug, name, rec.port) {
            continue;
        }
        active_count += 1;
        let mut active_calls = 0usize;
        let mut calls = 0u64;
        let mut errs = 0u64;
        let mut pending = 0usize;
        let mut uptime_sec = 0u64;
        let mut tunnel_mode = "none".to_string();
        let mut tunnel_ok = true;
        let mut read_only = false;
        if let Ok(Some(d)) = state.call_mcp_admin("dashboard", None, rec.port).await {
            active_calls = d["activeCalls"].as_array().map(|a| a.len()).unwrap_or(0);
            calls = d["totalCalls"].as_u64().unwrap_or(0);
            errs = d["totalErrors"].as_u64().unwrap_or(0);
            pending = d["pendingAccessRequests"].as_array().map(|a| a.len()).unwrap_or(0);
            uptime_sec = d["uptimeSec"].as_u64().unwrap_or(0);
            if let Some(tm) = d["tunnelMode"].as_str() {
                tunnel_mode = tm.to_string();
            }
            tunnel_ok = d["tunnelError"].as_str().unwrap_or("").trim().is_empty();
            read_only = d["readOnly"].as_bool().unwrap_or(false);
        }
        total_agents += active_calls;
        total_pending += pending;
        total_calls += calls;
        total_errors += errs;
        let branch = if !rec.project.is_empty() {
            read_git_branch(Path::new(&rec.project))
        } else {
            None
        };
        projects_out.push(json!({
            "slug": slug,
            "name": name,
            "port": rec.port,
            "iconUrl": format!("/api/project-icon?port={}", rec.port),
            "active": true,
            "sandbox": rec.sandbox,
            "readOnly": read_only,
            "gitBranch": branch,
            "activeCalls": active_calls,
            "totalCalls": calls,
            "errors": errs,
            "pendingAccess": pending,
            "uptimeSec": uptime_sec,
            "tunnelMode": tunnel_mode,
            "tunnelOk": tunnel_ok,
        }));
    }

    let sandbox_state = if read_box_state().is_some() {
        "allume"
    } else {
        "eteint"
    };

    json!({
        "ok": true,
        "version": APP_VERSION,
        "os": std::env::consts::OS,
        "activeProjects": active_count,
        "totalProjects": projects_out.len(),
        "activeAgents": total_agents,
        "pendingAccess": total_pending,
        "totalCalls": total_calls,
        "totalErrors": total_errors,
        "sandboxState": sandbox_state,
        "projects": projects_out,
    })
}

async fn handle_ui_widgets_summary(state: &UiState, query: &HashMap<String, String>) -> Response {
    let filter = query.get("project").map(String::as_str);
    let summary = build_widgets_summary(state, filter).await;
    Json(summary).into_response()
}

fn handle_ui_events(state: &UiState, query: &HashMap<String, String>) -> Response {
    let interval_ms = query
        .get("interval")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(2000)
        .clamp(1000, 15000);
    let project_filter = query
        .get("project")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let st = state.clone();

    let stream = futures_util::stream::unfold(
        (st, project_filter, interval_ms, true, String::new()),
        |(st, filter, interval_ms, first, prev_json)| async move {
            if !first {
                tokio::time::sleep(Duration::from_millis(interval_ms)).await;
            }
            let summary = build_widgets_summary(&st, filter.as_deref()).await;
            let payload = serde_json::to_string(&summary).unwrap_or_else(|_| "{}".to_string());
            let ev = if first || payload != prev_json {
                Event::default().event("summary").data(payload.clone())
            } else {
                Event::default().comment("ping")
            };
            Some((
                Ok::<Event, std::convert::Infallible>(ev),
                (st, filter, interval_ms, false, payload),
            ))
        },
    );

    Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)).text("keepalive"))
        .into_response()
}

fn handle_ui_embed_catalog(state: &UiState, scope: AuthScope) -> Response {
    let ro_tok = configured_read_only_token();
    let running_ports: std::collections::HashSet<u16> =
        state.list_instances().into_iter().map(|r| r.port).collect();
    let projects: Vec<Value> = load_permanent_instances()
        .into_iter()
        .map(|p| {
            let name = Path::new(&p.folder)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&p.slug)
                .to_string();
            json!({
                "slug": p.slug,
                "name": name,
                "port": p.port,
                "active": running_ports.contains(&p.port),
            })
        })
        .collect();
    let ui_base = format!("http://{}:{}", state.bind_host, state.port);
    Json(json!({
        "ok": true,
        "version": APP_VERSION,
        "os": std::env::consts::OS,
        "uiPort": state.port,
        "uiHost": state.bind_host,
        "uiBaseUrl": ui_base,
        "embedScriptUrl": format!("{ui_base}/embed.js"),
        "summaryUrl": format!("{ui_base}/api/widgets/summary"),
        "eventsUrl": format!("{ui_base}/api/events"),
        "hasReadOnlyToken": ro_tok.is_some(),
        "readOnlyToken": if scope == AuthScope::Admin { ro_tok.unwrap_or_default() } else { String::new() },
        "embedOrigins": effective_embed_origins(state),
        "corsOrigins": effective_cors_origins(state),
        "allowedHosts": effective_allowed_hosts(state),
        "widgets": [
            "studio", "editor", "terminal", "tree", "preview",
            "activity", "changes", "live-strip", "projects",
            "kpis", "permissions", "calls", "multi", "doctor", "full"
        ],
        "projects": projects,
    }))
    .into_response()
}

fn handle_ui_config_backup(state: &UiState) -> Response {
    let mut cfg = load_config();
    strip_sensitive_backup_fields(&mut cfg);
    let bac = load_json_object(&state.repo_root.join("bac-a-sable").join("config.json"));
    let prefs = state.prefs.read().unwrap().clone();
    let mut safe_prefs = Map::new();
    for k in ["theme", "langue", "density", "projectsSort", "settingsView"] {
        if let Some(v) = prefs.get(k) {
            safe_prefs.insert(k.to_string(), v.clone());
        }
    }
    // Never include access tokens in exported backups.
    let projects: Vec<Value> = load_permanent_instances()
        .into_iter()
        .map(|p| {
            json!({
                "slug": p.slug,
                "folder": p.folder,
                "autostart": p.autostart,
            })
        })
        .collect();
    Json(json!({
        "format": "rebound-mcp-backup",
        "version": 1,
        "appVersion": APP_VERSION,
        "exportedAt": Local::now().to_rfc3339(),
        "config": cfg,
        "sandboxConfig": bac,
        "uiPrefs": safe_prefs,
        "projects": projects,
    }))
    .into_response()
}

fn handle_ui_config_restore(state: &UiState, body: &Bytes) -> Response {
    let Ok(val) = serde_json::from_slice::<Value>(body) else {
        return Json(json!({ "ok": false, "message": state.t("srv.err.backup_invalid", &[]) })).into_response();
    };
    if val.get("format").and_then(|v| v.as_str()) != Some("rebound-mcp-backup") {
        return Json(json!({ "ok": false, "message": state.t("srv.err.backup_invalid", &[]) })).into_response();
    }
    let mut config_restored = false;
    let mut sandbox_restored = false;
    let mut projects_added = 0usize;

    if let Some(cfg_obj) = val.get("config").and_then(|v| v.as_object()) {
        let mut next = cfg_obj.clone();
        strip_sensitive_backup_fields(&mut next);
        let cfg_p = config_file();
        if cfg_p.is_file() {
            let _ = fs::copy(&cfg_p, cfg_p.with_extension("json.bak"));
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&Value::Object(next)) {
            if write_atomic(&cfg_p, &bytes, false).is_ok() {
                crate::config::invalidate_config_caches();
                config_restored = true;
            }
        }
    }

    if let Some(bac_obj) = val.get("sandboxConfig").and_then(|v| v.as_object()) {
        if !bac_obj.is_empty() {
            let bac_p = state.repo_root.join("bac-a-sable").join("config.json");
            if let Some(parent) = bac_p.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if bac_p.is_file() {
                let _ = fs::copy(&bac_p, bac_p.with_extension("json.bak"));
            }
            if let Ok(bytes) = serde_json::to_vec_pretty(&Value::Object(bac_obj.clone())) {
                if write_atomic(&bac_p, &bytes, false).is_ok() {
                    sandbox_restored = true;
                }
            }
        }
    }

    if let Some(prefs_obj) = val.get("uiPrefs").and_then(|v| v.as_object()) {
        let mut allowed = Map::new();
        for k in ["density", "projectsSort", "settingsView"] {
            if let Some(v) = prefs_obj.get(k) {
                allowed.insert(k.to_string(), v.clone());
            }
        }
        if !allowed.is_empty() {
            state.set_ui_prefs_batch(allowed);
        }
        if let Some(theme) = prefs_obj.get("theme").and_then(|v| v.as_str()) {
            state.set_ui_pref("theme", json!(theme));
        }
        if let Some(lang) = prefs_obj.get("langue").and_then(|v| v.as_str()) {
            if lang == "fr" || lang == "en" {
                state.set_ui_pref("langue", json!(lang));
                notify_native_ui(NativeUiCommand::RefreshLang);
            }
        }
    }

    if let Some(projs) = val.get("projects").and_then(|v| v.as_array()) {
        let mut list = load_permanent_instances();
        for entry in projs {
            let folder = entry.get("folder").and_then(|v| v.as_str()).unwrap_or("").trim();
            if folder.is_empty() || !Path::new(folder).is_dir() {
                continue;
            }
            let canon = fs::canonicalize(folder)
                .map(|p| crate::config::display_path(&p))
                .unwrap_or_else(|_| folder.to_string());
            if list.iter().any(|i| i.folder.eq_ignore_ascii_case(&canon)) {
                continue;
            }
            let raw_slug = entry.get("slug").and_then(|v| v.as_str()).unwrap_or("").trim();
            let slug = unique_slug(if raw_slug.is_empty() { &canon } else { raw_slug }, &list);
            let port = next_permanent_port(&list);
            list.push(PermanentInstance {
                id: random_hex(8),
                slug,
                folder: canon,
                port,
                token: random_hex(24),
                autostart: entry.get("autostart").and_then(|v| v.as_bool()).unwrap_or(true),
            });
            projects_added += 1;
        }
        if projects_added > 0 {
            let _ = save_permanent_instances(&list);
        }
    }

    Json(json!({
        "ok": true,
        "configRestored": config_restored,
        "sandboxRestored": sandbox_restored,
        "projectsAdded": projects_added,
        "message": state.t("srv.act.backup_restored", &[("projects", projects_added.to_string())])
    }))
    .into_response()
}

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

const MAX_FILM_UPLOAD_BYTES: u64 = 512 * 1024 * 1024;

async fn handle_ui_film_upload(
    State(state): State<UiState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let allowed_hosts = effective_allowed_hosts(&state);
    if !is_allowed_ui_host(host, state.port, &state.bind_host, &allowed_hosts) {
        return (StatusCode::FORBIDDEN, Json(json!({ "erreur": "host denied" }))).into_response();
    }
    if authenticate_ui_request(&state, &headers, &HashMap::new(), false) != Some(AuthScope::Admin) {
        return (StatusCode::UNAUTHORIZED, Json(json!({ "erreur": "invalid token" }))).into_response();
    }
    let embed_origins = effective_embed_origins(&state);

    let id = random_hex(12);
    let dir = std::env::temp_dir().join(format!("easy-mcp-film-{id}"));
    if fs::create_dir_all(&dir).is_err() {
        let mut resp = (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "erreur": "temp folder creation failed" }))).into_response();
        ui_security_headers(&mut resp, &embed_origins);
        return resp;
    }
    let source_path = dir.join("source");
    let mut file = match tokio::fs::File::create(&source_path).await {
        Ok(f) => f,
        Err(_) => {
            let _ = fs::remove_dir_all(&dir);
            let mut resp = (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "erreur": "write failed" }))).into_response();
            ui_security_headers(&mut resp, &embed_origins);
            return resp;
        }
    };

    let mut total: u64 = 0;
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        let bytes = match chunk {
            Ok(b) => b,
            Err(e) => {
                drop(file);
                let _ = fs::remove_dir_all(&dir);
                let mut resp = (StatusCode::BAD_REQUEST, Json(json!({ "erreur": format!("upload interrupted: {e}") }))).into_response();
                ui_security_headers(&mut resp, &embed_origins);
                return resp;
            }
        };
        total = total.saturating_add(bytes.len() as u64);
        if total > MAX_FILM_UPLOAD_BYTES {
            drop(file);
            let _ = fs::remove_dir_all(&dir);
            let mut resp = (StatusCode::PAYLOAD_TOO_LARGE, Json(json!({ "erreur": "recording exceeds 512 MB limit" }))).into_response();
            ui_security_headers(&mut resp, &embed_origins);
            return resp;
        }
        if file.write_all(&bytes).await.is_err() {
            drop(file);
            let _ = fs::remove_dir_all(&dir);
            let mut resp = (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "erreur": "write failed" }))).into_response();
            ui_security_headers(&mut resp, &embed_origins);
            return resp;
        }
    }
    if file.flush().await.is_err() || total == 0 {
        drop(file);
        let _ = fs::remove_dir_all(&dir);
        let (code, msg) = if total == 0 {
            (StatusCode::BAD_REQUEST, "empty recording")
        } else {
            (StatusCode::INTERNAL_SERVER_ERROR, "write failed")
        };
        let mut resp = (code, Json(json!({ "erreur": msg }))).into_response();
        ui_security_headers(&mut resp, &embed_origins);
        return resp;
    }
    drop(file);

    state.films.lock().unwrap().insert(
        id.clone(),
        FilmJob {
            dir: dir.clone(),
            done: false,
            ok: false,
            encoder: String::new(),
            error: String::new(),
        },
    );

    let films = state.films.clone();
    let job_id = id.clone();
    tokio::spawn(async move {
        let res = encode_vfr_h264(&dir).await;
        if let Some(job) = films.lock().unwrap().get_mut(&job_id) {
            job.done = true;
            match res {
                Ok(enc) => {
                    job.ok = true;
                    job.encoder = enc;
                }
                Err(e) => {
                    job.ok = false;
                    job.error = e.to_string();
                    let _ = fs::remove_dir_all(&job.dir);
                }
            }
        }
    });

    let mut resp = Json(json!({ "id": id })).into_response();
    ui_security_headers(&mut resp, &embed_origins);
    resp
}

/// Cross-platform VFR H.264 re-encoder (replaces `interface/film.ps1`).
/// Prefers `libx264` with `mpdecimate` + animation tuning for ultra-compact UI/code recordings,
/// falling back to hardware encoders (VideoToolbox / NVENC / AMF / QSV) if unavailable.
async fn encode_vfr_h264(dir: &Path) -> Result<String> {
    let source = dir.join("source");
    let output = dir.join("film.mp4");
    let ffprobe_bin = crate::platform::resolve_command("ffprobe", &[]).unwrap_or_else(|| "ffprobe".to_string());
    let ffmpeg_bin = crate::platform::resolve_command("ffmpeg", &[]).unwrap_or_else(|| "ffmpeg".to_string());
    let mut probe_cmd = Command::new(&ffprobe_bin);
    probe_cmd
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=p=0",
        ])
        .arg(&source);
    #[cfg(target_os = "windows")]
    {
        probe_cmd.creation_flags(0x0800_0000);
    }
    let probe = probe_cmd.output().await?;
    let dims = String::from_utf8_lossy(&probe.stdout).trim().to_string();
    let mut parts = dims.split(',');
    let w: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let h: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    if w == 0 || h == 0 {
        anyhow::bail!("unreadable recording");
    }
    let w_even = (w + 1) & !1;
    let h_even = (h + 1) & !1;
    let vf = format!(
        "mpdecimate,scale={w_even}:{h_even}:force_original_aspect_ratio=decrease:force_divisible_by=2,pad={w_even}:{h_even}:-1:-1,format=yuv420p"
    );

    let mut encoders: Vec<(&str, Vec<&str>)> = vec![
        ("libx264", vec!["-preset", "fast", "-crf", "28", "-maxrate", "2500k", "-bufsize", "5000k", "-profile:v", "high", "-tune", "animation", "-g", "240"]),
    ];
    #[cfg(target_os = "macos")]
    encoders.push(("h264_videotoolbox", vec!["-q:v", "55", "-profile:v", "high", "-g", "240"]));
    encoders.push(("h264_nvenc", vec!["-preset", "p5", "-rc", "vbr", "-cq", "30", "-b:v", "0", "-maxrate", "2500k", "-bufsize", "5000k", "-profile:v", "high", "-g", "240"]));
    encoders.push(("h264_amf", vec!["-quality", "quality", "-rc", "cqp", "-qp_i", "30", "-qp_p", "32", "-profile:v", "high", "-g", "240"]));
    encoders.push(("h264_qsv", vec!["-preset", "medium", "-global_quality", "30", "-profile:v", "high", "-g", "240"]));

    let mut last_err = String::new();
    for (enc, opts) in encoders {
        let mut cmd = Command::new(&ffmpeg_bin);
        cmd.args(["-v", "error", "-y", "-fflags", "+genpts", "-i"])
            .arg(&source)
            .args(["-an", "-vf", &vf, "-fps_mode", "vfr", "-c:v", enc])
            .args(&opts)
            .args(["-movflags", "+faststart"])
            .arg(&output);
        #[cfg(target_os = "windows")]
        {
            cmd.creation_flags(0x0800_0000);
        }
        if let Ok(out) = cmd.output().await {
            if out.status.success() {
                return Ok(enc.to_string());
            }
            last_err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        }
    }
    anyhow::bail!("no video encoder worked: {last_err}")
}

fn handle_ui_film_status(state: &UiState, body: &Bytes) -> Response {
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let id = b.get("id").and_then(|v| v.as_str()).unwrap_or("");
    let mut films = state.films.lock().unwrap();
    let Some(job) = films.get(id) else {
        return Json(json!({ "fini": true, "ok": false, "erreur": "unknown recording" })).into_response();
    };
    if !job.done {
        return Json(json!({ "fini": false })).into_response();
    }
    if job.ok {
        Json(json!({ "fini": true, "ok": true, "encodeur": job.encoder })).into_response()
    } else {
        let err = job.error.clone();
        films.remove(id);
        Json(json!({ "fini": true, "ok": false, "erreur": err })).into_response()
    }
}

fn handle_ui_film_download(state: &UiState, query: &HashMap<String, String>) -> Response {
    let id = query.get("id").map(|s| s.as_str()).unwrap_or("");
    let job = state.films.lock().unwrap().remove(id);
    let Some(j) = job else {
        return (StatusCode::NOT_FOUND, Json(json!({ "erreur": "unknown recording" }))).into_response();
    };
    let read_res = fs::read(j.dir.join("film.mp4"));
    let _ = fs::remove_dir_all(&j.dir);
    match read_res {
        Ok(bytes) if !bytes.is_empty() => {
            (StatusCode::OK, [(header::CONTENT_TYPE, "video/mp4")], bytes).into_response()
        }
        _ => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "erreur": "compressed video missing" }))).into_response(),
    }
}

fn handle_ui_memory(state: &UiState, body: &Bytes) -> Response {
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    if let Some(d) = b.get("dossier").and_then(|v| v.as_str()) {
        state.set_ui_pref("dernierDossier", json!(d));
    }
    if let Some(f) = b.get("fenetre") {
        state.set_ui_pref("fenetre", f.clone());
    }
    Json(json!({ "ok": true })).into_response()
}

async fn handle_ui_action(state: &UiState, body: &Bytes) -> Response {
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let nom = b.get("nom").and_then(|v| v.as_str()).unwrap_or("");
    if !matches!(nom, "lien" | "journal" | "ouvrir-dossier" | "garder") {
        state.invalidate_instances_cache();
    }

    match nom {
        "allumer" => {
            let dir = b.get("dossier").and_then(|v| v.as_str()).unwrap_or("").trim();
            if dir.is_empty() || !Path::new(dir).is_dir() {
                return Json(json!({ "ok": false, "message": state.t("srv.err.folder_missing", &[]) })).into_response();
            }
            {
                let mut op = state.op.lock().unwrap();
                if op.running {
                    return Json(json!({ "ok": false, "message": state.t("srv.err.op_running", &[]) })).into_response();
                }
                op.running = true;
                op.name = "allumage".to_string();
            }
            add_recent_project(dir);
            let dir_owned = dir.to_string();
            let st = state.clone();
            tokio::spawn(async move {
                let res = start_sandbox(Some(&dir_owned)).await;
                let mut op = st.op.lock().unwrap();
                op.running = false;
                match res {
                    Ok(_) => {
                        op.last_error = false;
                        op.set_msg(st.t("srv.started_clipboard", &[]), false);
                    }
                    Err(e) => {
                        op.last_error = true;
                        op.set_msg(e.to_string(), true);
                    }
                }
            });
            Json(json!({ "ok": true, "message": state.t("srv.act.starting", &[]) })).into_response()
        }
        "eteindre" => {
            {
                let mut op = state.op.lock().unwrap();
                if op.running {
                    return Json(json!({ "ok": false, "message": state.t("srv.err.op_running", &[]) })).into_response();
                }
                op.running = true;
                op.name = "extinction".to_string();
            }
            let st = state.clone();
            tokio::spawn(async move {
                let res = stop_sandbox(false).await;
                let mut op = st.op.lock().unwrap();
                op.running = false;
                match res {
                    Ok(_) => {
                        op.last_error = false;
                        op.set_msg(st.t("srv.stopped", &[]), false);
                    }
                    Err(e) => {
                        op.last_error = true;
                        op.set_msg(e.to_string(), true);
                    }
                }
            });
            Json(json!({ "ok": true, "message": state.t("srv.act.stopping", &[]) })).into_response()
        }
        "garder" => {
            let until = Local::now() + chrono::Duration::hours(1);
            let data = json!({ "garderJusqua": until.format("%Y-%m-%dT%H:%M:%S").to_string() });
            let _ = write_atomic(
                &supervisor_state_file(),
                serde_json::to_string(&data).unwrap().as_bytes(),
                false,
            );
            Json(json!({
                "ok": true,
                "message": state.t("srv.act.kept", &[("time", until.format("%H:%M").to_string())])
            }))
            .into_response()
        }
        "lien" => {
            let port = b.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
            let Some(inst) = state.pick_exact_or_first(port) else {
                return Json(json!({ "ok": false, "message": state.t("srv.err.mcp_not_running", &[]) })).into_response();
            };
            let matching_perm = load_permanent_instances()
                .into_iter()
                .find(|p| p.port == inst.port);
            let slug = matching_perm.as_ref().map(|p| p.slug.as_str());
            let tok = matching_perm.as_ref().map(|p| p.token.as_str());
            match resolve_verified_mcp_link(state, &inst, slug, tok).await {
                Ok((link, _)) => {
                    copy_to_clipboard(&link);
                    Json(json!({ "ok": true, "message": state.t("srv.act.link_copied", &[]) })).into_response()
                }
                Err(reason) => Json(json!({ "ok": false, "message": reason })).into_response(),
            }
        }
        "arreter-instance" => {
            let port = b.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
            let Some(inst) = state.pick_instance(port) else {
                return Json(json!({ "ok": false, "message": state.t("srv.err.mcp_not_running", &[]) })).into_response();
            };
            if inst.sandbox {
                return Json(json!({ "ok": false, "message": state.t("srv.err.use_stop_sandbox", &[]) })).into_response();
            }
            match state.call_mcp_admin("shutdown", Some(json!({})), inst.port).await {
                Ok(_) => {
                    // Clean up Tailscale Funnel path if this port belongs to a permanent project.
                    if let Some(perm) = load_permanent_instances().into_iter().find(|p| p.port == inst.port) {
                        let slug_owned = perm.slug;
                        tokio::task::spawn_blocking(move || remove_funnel_path(&slug_owned));
                    }
                    Json(json!({ "ok": true, "message": state.t("srv.act.instance_stopped", &[("port", inst.port.to_string())]) })).into_response()
                }
                Err(e) => Json(json!({ "ok": false, "message": e.to_string() })).into_response(),
            }
        }
        "simple" => {
            let raw_dir = b.get("dossier").and_then(|v| v.as_str()).unwrap_or("").trim().trim_matches('"');
            let dir_expanded = crate::config::expand_env_vars(raw_dir);
            let dir = dir_expanded.as_str();
            if dir.is_empty() || !Path::new(dir).is_dir() {
                return Json(json!({ "ok": false, "message": state.t("srv.err.folder_missing", &[]) })).into_response();
            }
            let canon = fs::canonicalize(dir)
                .map(|p| crate::config::display_path(&p))
                .unwrap_or_else(|_| dir.to_string());
            // Reuse an existing permanent folder entry so its stable slug, port, token, and Funnel URL stay unchanged.
            if let Some(perm) = load_permanent_instances()
                .into_iter()
                .find(|i| i.folder.eq_ignore_ascii_case(&canon))
            {
                return match start_permanent_instance(state, &perm).await {
                    Ok(()) => {
                        add_recent_project(&canon);
                        Json(json!({ "ok": true, "message": state.t("srv.act.perm_started", &[("slug", perm.slug)]) })).into_response()
                    }
                    Err(err) => Json(json!({ "ok": false, "message": err })).into_response(),
                };
            }
            let port = find_free_port(9494);
            match resolve_rebound_exe() {
                Ok(exe) => {
                    let log_path = crate::debug_log::serve_log_path(port);
                    if let Some(parent) = log_path.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    let stderr_stdio = fs::OpenOptions::new()
                        .create(true)
                        .truncate(true)
                        .write(true)
                        .open(&log_path)
                        .map(Stdio::from)
                        .unwrap_or_else(|_| Stdio::null());
                    let mut cmd = std::process::Command::new(&exe);
                    cmd.args(["serve", "--port", &port.to_string(), "--no-open", "--", dir])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(stderr_stdio);
                    if crate::config::is_custom_data_dir() {
                        cmd.env("REBOUND_MCP_HOME", easy_mcp_home());
                    }
                    if crate::debug_log::is_debug_enabled() {
                        cmd.env("REBOUND_MCP_DEBUG", "1");
                    }
                    #[cfg(target_os = "windows")]
                    {
                        use std::os::windows::process::CommandExt;
                        cmd.creation_flags(0x0800_0000);
                    }
                    crate::debug_log::info("ui.action", format!("simple start port={port} dir={dir} exe={}", exe.display()));
                    if let Err(e) = cmd.spawn() {
                        let msg = format!("spawn failed ({}): {e}", exe.display());
                        crate::debug_log::error("ui.action", &msg);
                        return Json(json!({ "ok": false, "message": msg })).into_response();
                    }
                    add_recent_project(dir);
                    Json(json!({ "ok": true, "message": state.t("srv.act.simple_started", &[("dir", dir.to_string())]) })).into_response()
                }
                Err(msg) => {
                    crate::debug_log::error("ui.action", &msg);
                    Json(json!({ "ok": false, "message": msg })).into_response()
                }
            }
        }
        "ajouter-permanente" => {
            static PERM_MUTATION_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
            let raw_dir = b.get("dossier").and_then(|v| v.as_str()).unwrap_or("").trim().trim_matches('"');
            let dir_expanded = crate::config::expand_env_vars(raw_dir);
            let dir = dir_expanded.as_str();
            crate::debug_log::info("ui.action", format!("ajouter-permanente dossier={dir}"));
            if dir.is_empty() || !Path::new(dir).is_dir() {
                crate::debug_log::warn("ui.action", format!("ajouter-permanente folder missing: {dir}"));
                return Json(json!({ "ok": false, "message": state.t("srv.err.folder_missing", &[]) })).into_response();
            }
            if let Err(e) = crate::config::verify_dir_writable(&easy_mcp_home()) {
                let msg = format!("Config directory is not writable ({}): {e}", easy_mcp_home().display());
                crate::debug_log::error("ui.action", &msg);
                return Json(json!({ "ok": false, "message": msg })).into_response();
            }
            let canon = fs::canonicalize(dir)
                .map(|p| crate::config::display_path(&p))
                .unwrap_or_else(|_| dir.to_string());
            let raw_slug = b.get("slug").and_then(|v| v.as_str()).unwrap_or("").trim();
            let autostart = b.get("autostart").and_then(|v| v.as_bool()).unwrap_or(true);
            let (inst, slug, port) = {
                let _guard = PERM_MUTATION_LOCK.get_or_init(|| Mutex::new(())).lock().unwrap();
                let mut list = load_permanent_instances();
                if list.iter().any(|i| i.folder.eq_ignore_ascii_case(&canon)) {
                    return Json(json!({
                        "ok": false,
                        "alreadyExists": true,
                        "message": state.t("srv.err.perm_exists", &[])
                    }))
                    .into_response();
                }
                let slug = unique_slug(if raw_slug.is_empty() { &canon } else { raw_slug }, &list);
                let port = next_permanent_port(&list);
                let inst = PermanentInstance {
                    id: random_hex(8),
                    slug: slug.clone(),
                    folder: canon.clone(),
                    port,
                    token: random_hex(24),
                    autostart,
                };
                list.push(inst.clone());
                if let Err(e) = save_permanent_instances(&list) {
                    let msg = format!("Failed to save project list: {e}");
                    crate::debug_log::error("ui.action", &msg);
                    return Json(json!({ "ok": false, "message": msg })).into_response();
                }
                (inst, slug, port)
            };
            add_recent_project(&canon);
            let start_now = b.get("demarrer").and_then(|v| v.as_bool()).unwrap_or(true);
            if start_now {
                if let Err(err) = start_permanent_instance(state, &inst).await {
                    crate::debug_log::error(
                        "ui.action",
                        format!("ajouter-permanente saved {slug} (port {port}) but start failed: {err}"),
                    );
                    return Json(json!({ "ok": false, "saved": true, "message": err })).into_response();
                }
            }
            crate::debug_log::info("ui.action", format!("ajouter-permanente ok slug={slug} port={port}"));
            Json(json!({ "ok": true, "message": state.t("srv.act.perm_added", &[("slug", slug)]) })).into_response()
        }
        "demarrer-permanente" => {
            let id = b.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let list = load_permanent_instances();
            let Some(inst) = list.into_iter().find(|i| i.id == id) else {
                return Json(json!({ "ok": false, "message": state.t("srv.err.perm_not_found", &[]) })).into_response();
            };
            if !Path::new(&inst.folder).is_dir() {
                return Json(json!({ "ok": false, "message": state.t("srv.err.folder_missing", &[]) })).into_response();
            }
            match start_permanent_instance(state, &inst).await {
                Ok(()) => Json(json!({ "ok": true, "message": state.t("srv.act.perm_started", &[("slug", inst.slug)]) })).into_response(),
                Err(err) => Json(json!({ "ok": false, "message": err })).into_response(),
            }
        }
        "arreter-permanente" => {
            let id = b.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let list = load_permanent_instances();
            let Some(inst) = list.into_iter().find(|i| i.id == id) else {
                return Json(json!({ "ok": false, "message": state.t("srv.err.perm_not_found", &[]) })).into_response();
            };
            let _ = stop_permanent_by_port(state, inst.port, &inst.slug).await;
            Json(json!({ "ok": true, "message": state.t("srv.act.perm_stopped", &[("slug", inst.slug)]) })).into_response()
        }
        "redemarrer-permanente" => {
            let id = b.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let list = load_permanent_instances();
            let Some(inst) = list.into_iter().find(|i| i.id == id) else {
                return Json(json!({ "ok": false, "message": state.t("srv.err.perm_not_found", &[]) })).into_response();
            };
            if !Path::new(&inst.folder).is_dir() {
                return Json(json!({ "ok": false, "message": state.t("srv.err.folder_missing", &[]) })).into_response();
            }
            let _ = stop_permanent_by_port(state, inst.port, &inst.slug).await;
            tokio::time::sleep(Duration::from_millis(250)).await;
            match start_permanent_instance(state, &inst).await {
                Ok(()) => Json(json!({ "ok": true, "message": state.t("srv.act.perm_restarted", &[("slug", inst.slug)]) })).into_response(),
                Err(err) => Json(json!({ "ok": false, "message": err })).into_response(),
            }
        }
        "renommer-permanente" => {
            let id = b.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let raw_slug = b.get("slug").and_then(|v| v.as_str()).unwrap_or("").trim();
            if raw_slug.is_empty() {
                return Json(json!({ "ok": false, "message": state.t("srv.err.slug_empty", &[]) })).into_response();
            }
            let mut list = load_permanent_instances();
            let Some(pos) = list.iter().position(|i| i.id == id) else {
                return Json(json!({ "ok": false, "message": state.t("srv.err.perm_not_found", &[]) })).into_response();
            };
            let new_slug = slugify_folder(raw_slug);
            if list.iter().enumerate().any(|(idx, i)| idx != pos && i.slug.eq_ignore_ascii_case(&new_slug)) {
                return Json(json!({ "ok": false, "message": state.t("srv.err.slug_taken", &[("slug", new_slug)]) })).into_response();
            }
            let old_slug = list[pos].slug.clone();
            if old_slug == new_slug {
                return Json(json!({ "ok": true, "slug": new_slug, "restarted": false, "message": state.t("srv.act.perm_renamed", &[("slug", list[pos].slug.clone())]) })).into_response();
            }
            list[pos].slug = new_slug.clone();
            let updated = list[pos].clone();
            if let Err(e) = save_permanent_instances(&list) {
                return Json(json!({ "ok": false, "message": e.to_string() })).into_response();
            }
            let was_running = state.list_instances().iter().any(|r| r.port == updated.port);
            let mut restarted = false;
            if was_running {
                let _ = stop_permanent_by_port(state, updated.port, &old_slug).await;
                tokio::time::sleep(Duration::from_millis(250)).await;
                if let Err(err) = start_permanent_instance(state, &updated).await {
                    return Json(json!({ "ok": false, "slug": new_slug, "restarted": false, "message": err })).into_response();
                }
                restarted = true;
            }
            Json(json!({
                "ok": true,
                "slug": new_slug,
                "restarted": restarted,
                "message": state.t("srv.act.perm_renamed", &[("slug", updated.slug)])
            }))
            .into_response()
        }
        "supprimer-permanente" => {
            let id = b.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let purge_cfg = b
                .get("supprimerConfig")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let mut list = load_permanent_instances();
            let Some(pos) = list.iter().position(|i| i.id == id) else {
                return Json(json!({ "ok": false, "message": state.t("srv.err.perm_not_found", &[]) })).into_response();
            };
            let inst = list.remove(pos);
            let _ = stop_permanent_by_port(state, inst.port, &inst.slug).await;
            let _ = fs::remove_file(crate::config::activity_file(inst.port));
            let _ = fs::remove_file(crate::config::admin_file(inst.port));
            if let Err(e) = save_permanent_instances(&list) {
                return Json(json!({ "ok": false, "message": e.to_string() })).into_response();
            }
            if purge_cfg {
                if let Err(e) = crate::config::purge_project_config(Path::new(&inst.folder)) {
                    return Json(json!({ "ok": false, "message": e.to_string() })).into_response();
                }
                let target_norm = crate::config::normalize_project_key(Path::new(&inst.folder));
                let mut patch = Map::new();
                let prefs = state.get_ui_prefs();
                if let Some(arr) = prefs.get("favoris").and_then(|v| v.as_array()) {
                    let filtered: Vec<Value> = arr
                        .iter()
                        .filter(|v| {
                            v.as_str()
                                .map(|s| crate::config::normalize_project_key(Path::new(s)) != target_norm)
                                .unwrap_or(true)
                        })
                        .cloned()
                        .collect();
                    if filtered.len() != arr.len() {
                        patch.insert("favoris".into(), Value::Array(filtered));
                    }
                }
                if prefs.get("selectedPort").and_then(|v| v.as_u64()) == Some(inst.port as u64) {
                    patch.insert("selectedPort".into(), Value::Null);
                }
                if !patch.is_empty() {
                    state.set_ui_prefs_batch(patch);
                }
                return Json(json!({
                    "ok": true,
                    "purgedConfig": true,
                    "message": state.t("srv.act.perm_removed_purged", &[("slug", inst.slug)])
                }))
                .into_response();
            }
            Json(json!({
                "ok": true,
                "purgedConfig": false,
                "message": state.t("srv.act.perm_removed", &[("slug", inst.slug)])
            }))
            .into_response()
        }
        "basculer-autostart" => {
            let id = b.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let mut list = load_permanent_instances();
            let Some(inst) = list.iter_mut().find(|i| i.id == id) else {
                return Json(json!({ "ok": false, "message": state.t("srv.err.perm_not_found", &[]) })).into_response();
            };
            inst.autostart = b.get("autostart").and_then(|v| v.as_bool()).unwrap_or(!inst.autostart);
            let enabled = inst.autostart;
            if let Err(e) = save_permanent_instances(&list) {
                return Json(json!({ "ok": false, "message": e.to_string() })).into_response();
            }
            let key = if enabled { "srv.act.perm_auto_on" } else { "srv.act.perm_auto_off" };
            Json(json!({ "ok": true, "message": state.t(key, &[]) })).into_response()
        }
        "demarrer-toutes-permanentes" => {
            state.invalidate_instances_cache();
            let running_ports: std::collections::HashSet<u16> =
                state.list_instances().into_iter().map(|r| r.port).collect();
            let mut started = 0usize;
            let mut errors: Vec<String> = Vec::new();
            for inst in load_permanent_instances() {
                if running_ports.contains(&inst.port) || !Path::new(&inst.folder).is_dir() {
                    continue;
                }
                match start_permanent_instance(state, &inst).await {
                    Ok(()) => started += 1,
                    Err(err) => errors.push(err),
                }
            }
            if errors.is_empty() {
                Json(json!({ "ok": true, "message": state.t("srv.act.perm_all_started", &[("count", started.to_string())]) })).into_response()
            } else {
                let msg = if started > 0 {
                    format!(
                        "{} — {}",
                        state.t("srv.act.perm_all_started", &[("count", started.to_string())]),
                        errors.join(" ; ")
                    )
                } else {
                    errors.join(" ; ")
                };
                Json(json!({ "ok": false, "message": msg })).into_response()
            }
        }
        "arreter-toutes-permanentes" => {
            let mut stopped = 0usize;
            for inst in load_permanent_instances() {
                if stop_permanent_by_port(state, inst.port, &inst.slug).await {
                    stopped += 1;
                }
            }
            Json(json!({ "ok": true, "message": state.t("srv.act.perm_all_stopped", &[("count", stopped.to_string())]) })).into_response()
        }
        "lien-permanente" => {
            let id = b.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let list = load_permanent_instances();
            let Some(inst) = list.into_iter().find(|i| i.id == id) else {
                return Json(json!({ "ok": false, "message": state.t("srv.err.perm_not_found", &[]) })).into_response();
            };
            let Some(running_rec) = state.list_instances().into_iter().find(|r| r.port == inst.port) else {
                return Json(json!({
                    "ok": false,
                    "message": state.t("srv.err.link_project_stopped", &[("slug", inst.slug)])
                }))
                .into_response();
            };
            match resolve_verified_mcp_link(state, &running_rec, Some(&inst.slug), Some(&inst.token)).await {
                Ok((link, _)) => {
                    copy_to_clipboard(&link);
                    Json(json!({ "ok": true, "message": state.t("srv.act.perm_link_copied", &[("slug", inst.slug)]) })).into_response()
                }
                Err(reason) => Json(json!({ "ok": false, "message": reason })).into_response(),
            }
        }
        "verifier-bac" => {
            let env = get_env_detection(state, true).await;
            Json(json!({ "ok": true, "env": env })).into_response()
        }
        "verifier-tunnel" => {
            let health = crate::tunnel::check_tailscale_funnel_health().await;
            let open = b.get("open").and_then(|v| v.as_bool()).unwrap_or(false);
            if open && !health.action_url.is_empty() {
                let _ = webbrowser::open(&health.action_url);
            }
            let env = get_env_detection(state, true).await;
            let ok = health.installed && health.signed_in && health.funnel_enabled;
            let message = if ok {
                state.t("srv.act.funnel_ready", &[("host", health.host.clone())])
            } else if !health.installed {
                state.t("srv.err.ts_not_installed", &[])
            } else if !health.signed_in {
                state.t("srv.err.ts_not_signed_in", &[])
            } else {
                state.t("srv.err.ts_funnel_disabled", &[])
            };
            Json(json!({
                "ok": ok,
                "health": health,
                "env": env,
                "message": message,
            }))
            .into_response()
        }
        "creer-raccourci" => {
            match crate::platform::create_desktop_shortcut() {
                Ok(path) => {
                    let env = get_env_detection(state, true).await;
                    Json(json!({
                        "ok": true,
                        "path": crate::config::display_path(&path),
                        "env": env,
                        "message": state.t("srv.act.shortcut_created", &[("path", crate::config::display_path(&path))])
                    }))
                    .into_response()
                }
                Err(e) => Json(json!({ "ok": false, "message": e.to_string() })).into_response(),
            }
        }
        "installer-wsl" => {
            let distro = b
                .get("distro")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| crate::sandbox::load_sandbox_config().ok().map(|c| c.wsl_distro))
                .unwrap_or_else(|| "rebound-sandbox".to_string());
            let base = b
                .get("base")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            match crate::sandbox::setup_wsl_sandbox(&distro, base).await {
                Ok(report) => {
                    let env = get_env_detection(state, true).await;
                    Json(json!({
                        "ok": true,
                        "report": report,
                        "env": env,
                        "message": state.t("srv.act.wsl_ready", &[("distro", report.distro)])
                    }))
                    .into_response()
                }
                Err(e) => Json(json!({ "ok": false, "message": e.to_string() })).into_response(),
            }
        }
        "journal" => {
            let log = supervisor_log_file();
            if log.is_file() {
                open_file_in_editor(&log);
                Json(json!({ "ok": true, "message": state.t("srv.act.log_opened", &[]) })).into_response()
            } else {
                Json(json!({ "ok": false, "message": state.t("srv.err.no_log", &[]) })).into_response()
            }
        }
        "cle" => {
            if read_box_state().is_some() {
                return Json(json!({ "ok": false, "message": state.t("srv.err.op_running", &[]) })).into_response();
            }
            let _ = load_or_create_token(None, true);
            Json(json!({ "ok": true, "message": state.t("srv.act.key_rotated", &[]) })).into_response()
        }
        "generer-jeton-lecture" => {
            let mut cfg = load_config();
            let ui_obj = cfg.entry("ui").or_insert_with(|| json!({}));
            let new_tok = random_hex(24);
            if let Some(m) = ui_obj.as_object_mut() {
                m.insert("readOnlyToken".into(), Value::String(new_tok.clone()));
            }
            let mut patch = Map::new();
            if let Some(u) = cfg.get("ui") {
                patch.insert("ui".into(), u.clone());
            }
            match crate::config::save_config_patch(patch) {
                Ok(_) => Json(json!({
                    "ok": true,
                    "token": new_tok,
                    "message": state.t("srv.act.ro_token_generated", &[])
                }))
                .into_response(),
                Err(e) => Json(json!({ "ok": false, "message": e.to_string() })).into_response(),
            }
        }
        "revoquer-jeton-lecture" => {
            let mut cfg = load_config();
            if let Some(m) = cfg.get_mut("ui").and_then(|v| v.as_object_mut()) {
                m.remove("readOnlyToken");
            }
            let mut patch = Map::new();
            if let Some(u) = cfg.get("ui") {
                patch.insert("ui".into(), u.clone());
            }
            match crate::config::save_config_patch(patch) {
                Ok(_) => Json(json!({
                    "ok": true,
                    "message": state.t("srv.act.ro_token_revoked", &[])
                }))
                .into_response(),
                Err(e) => Json(json!({ "ok": false, "message": e.to_string() })).into_response(),
            }
        }
        "sauver-embed-config" => {
            let mut cfg = load_config();
            let ui_obj = cfg.entry("ui").or_insert_with(|| json!({}));
            let mut restart_required = false;
            if let Some(m) = ui_obj.as_object_mut() {
                if let Some(raw) = b.get("embedOrigins").and_then(|v| v.as_str()) {
                    let list: Vec<Value> = split_origin_list(raw).into_iter().map(Value::String).collect();
                    m.insert("embedOrigins".into(), Value::Array(list));
                }
                if let Some(raw) = b.get("corsOrigins").and_then(|v| v.as_str()) {
                    let list: Vec<Value> = split_origin_list(raw).into_iter().map(Value::String).collect();
                    m.insert("corsOrigins".into(), Value::Array(list));
                }
                if let Some(raw) = b.get("allowedHosts").and_then(|v| v.as_str()) {
                    let list: Vec<Value> = split_origin_list(raw).into_iter().map(Value::String).collect();
                    m.insert("allowedHosts".into(), Value::Array(list));
                }
                if let Some(port_val) = b.get("port").and_then(|v| v.as_u64()) {
                    if port_val == 0 || (1024..=65535).contains(&port_val) {
                        if port_val as u16 != state.port {
                            restart_required = true;
                        }
                        m.insert("port".into(), json!(port_val));
                    }
                }
                if let Some(host_val) = b.get("host").and_then(|v| v.as_str()) {
                    let clean_h = host_val.trim();
                    if !clean_h.is_empty() && !clean_h.contains('\r') && !clean_h.contains('\n') {
                        if clean_h != state.bind_host {
                            restart_required = true;
                        }
                        m.insert("host".into(), json!(clean_h));
                    }
                }
            }
            let mut patch = Map::new();
            if let Some(u) = cfg.get("ui") {
                patch.insert("ui".into(), u.clone());
            }
            match crate::config::save_config_patch(patch) {
                Ok(_) => Json(json!({
                    "ok": true,
                    "restartRequired": restart_required,
                    "message": state.t("srv.act.embed_config_saved", &[])
                }))
                .into_response(),
                Err(e) => Json(json!({ "ok": false, "message": e.to_string() })).into_response(),
            }
        }
        "ouvrir-dossier" => {
            let dir = b.get("dossier").and_then(|v| v.as_str()).unwrap_or("").trim();
            if dir.is_empty() || !Path::new(dir).is_dir() {
                return Json(json!({ "ok": false, "message": state.t("srv.err.folder_missing", &[]) })).into_response();
            }
            open_folder_in_explorer(Path::new(dir));
            Json(json!({ "ok": true, "message": state.t("srv.act.folder_opened", &[]) })).into_response()
        }
        "ouvrir-fichier" => {
            let port = b.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
            let rel = b.get("chemin").and_then(|v| v.as_str()).unwrap_or("").trim();
            let root = state
                .pick_exact_or_first(port)
                .map(|r| r.project)
                .unwrap_or_default();
            if root.is_empty() || rel.is_empty() {
                return Json(json!({ "ok": false, "message": state.t("srv.err.file_not_found", &[]) })).into_response();
            }
            let Ok(canon_root) = fs::canonicalize(&root) else {
                return Json(json!({ "ok": false, "message": state.t("srv.err.folder_missing", &[]) })).into_response();
            };
            let Ok(canon_file) = fs::canonicalize(canon_root.join(rel)) else {
                return Json(json!({ "ok": false, "message": state.t("srv.err.file_not_found", &[]) })).into_response();
            };
            if !canon_file.starts_with(&canon_root) || !canon_file.is_file() {
                return Json(json!({ "ok": false, "message": state.t("srv.err.file_not_found", &[]) })).into_response();
            }
            open_file_in_editor(&canon_file);
            Json(json!({ "ok": true, "message": state.t("srv.act.file_opened", &[]) })).into_response()
        }
        "reparer-tunnel" => {
            let target_id = b.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let running_ports: std::collections::HashSet<u16> =
                state.list_instances().into_iter().map(|r| r.port).collect();
            let mut repaired = 0usize;
            if std::env::var("EASY_MCP_NO_TS_BOUNCE").is_err() && has_any_active_funnel(state) {
                if let Ok(Some(dns)) = ensure_tailscale_running(Duration::from_secs(10)).await {
                    *state.funnel_host.write().unwrap() = dns;
                }
            }
            let host = state.funnel_host.read().unwrap().clone();
            for inst in load_permanent_instances() {
                if !target_id.is_empty() && inst.id != target_id {
                    continue;
                }
                if running_ports.contains(&inst.port)
                    && effective_tunnel_mode_for_folder(&inst.folder) == "funnel"
                    && cycle_funnel_path(inst.port, &inst.slug).await
                {
                    repaired += 1;
                    if !host.is_empty() {
                        sync_served_public_url(state, inst.port, &format!("https://{host}/{}", inst.slug)).await;
                    }
                }
            }
            if target_id.is_empty() {
                repaired += refresh_cloudflare_instances(state).await;
            }
            refresh_funnel_routes(state).await;
            Json(json!({
                "ok": repaired > 0,
                "repaired": repaired,
                "message": if repaired > 0 {
                    state.t("srv.act.tunnel_repaired", &[("count", repaired.to_string())])
                } else {
                    state.t("srv.err.tunnel_repair_none", &[])
                }
            }))
            .into_response()
        }
        "reparer-tailscale" => {
            let (bounced, mut repaired, host) = reconnect_tailscale_and_routes(state).await;
            repaired += refresh_cloudflare_instances(state).await;
            let ok = bounced || repaired > 0;
            let message = if bounced {
                state.t("srv.act.ts_reconnected", &[("count", repaired.to_string())])
            } else if repaired > 0 {
                state.t("srv.act.tunnel_repaired", &[("count", repaired.to_string())])
            } else {
                state.t("srv.err.tunnel_repair_none", &[])
            };
            Json(json!({
                "ok": ok,
                "bounced": bounced,
                "repaired": repaired,
                "host": host,
                "message": message
            }))
            .into_response()
        }
        "verifier-reseau" => {
            let (online, _fp) = network_fingerprint();
            state.network_online.store(online, Ordering::Relaxed);
            state.force_network_check.notify_one();
            let recovering = state.tailscale_recovering.load(Ordering::Relaxed);
            let note = state.network_status_note.read().unwrap().clone();
            let host = state.funnel_host.read().unwrap().clone();
            let root_blocked = state.root_route_blocked_target.read().unwrap().clone();
            Json(json!({
                "ok": true,
                "enLigne": online,
                "recuperation": recovering,
                "note": note,
                "tailscaleHost": host,
                "rootRouteBlocked": !root_blocked.is_empty(),
                "rootRouteTarget": root_blocked
            }))
            .into_response()
        }
        "nettoyer-route-racine" => {
            let ok = remove_funnel_root_route().await;
            if ok {
                state.root_route_blocked_target.write().unwrap().clear();
                refresh_funnel_routes(state).await;
                append_supervisor_log("Removed dead Tailscale root Funnel route /");
                Json(json!({
                    "ok": true,
                    "message": state.t("srv.act.root_route_removed", &[])
                }))
                .into_response()
            } else {
                Json(json!({
                    "ok": false,
                    "message": state.t("srv.err.root_route_remove_failed", &[])
                }))
                .into_response()
            }
        }
        "tester-tache" => {
            let name = b.get("tache").and_then(|v| v.as_str()).unwrap_or("").trim();
            let project = b.get("project").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
            let cfg = match project {
                Some(p) => crate::config::effective_config_for_project(Path::new(p)),
                None => load_config(),
            };
            let task_val = cfg
                .get("rules")
                .and_then(|r| r.get("tasks"))
                .and_then(|v| v.as_array())
                .and_then(|arr| {
                    arr.iter()
                        .find(|t| t.get("name").and_then(|x| x.as_str()) == Some(name))
                })
                .or_else(|| {
                    cfg.get("rules")
                        .and_then(|r| r.get("tasks"))
                        .and_then(|v| v.get(name))
                });
            let Some(task_val) = task_val else {
                return Json(json!({ "ok": false, "message": state.t("srv.err.task_not_found", &[("name", name.to_string())]) })).into_response();
            };
            let program = task_val.get("program").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let args: Vec<String> = task_val
                .get("args")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            if program.is_empty() {
                return Json(json!({ "ok": false, "message": "Empty program" })).into_response();
            }
            let mut cmd = crate::jobs::build_program_command(&program, &args);
            cmd.stdin(Stdio::null());
            if let Some(p) = project {
                if Path::new(p).is_dir() {
                    cmd.current_dir(p);
                }
            }
            let out = tokio::time::timeout(Duration::from_secs(12), cmd.output()).await;
            match out {
                Ok(Ok(o)) => {
                    let stdout = String::from_utf8_lossy(&o.stdout).chars().take(1200).collect::<String>();
                    let stderr = String::from_utf8_lossy(&o.stderr).chars().take(1200).collect::<String>();
                    Json(json!({
                        "ok": o.status.success(),
                        "exitCode": o.status.code(),
                        "stdout": stdout,
                        "stderr": stderr,
                    }))
                    .into_response()
                }
                Ok(Err(e)) => Json(json!({ "ok": false, "stderr": e.to_string() })).into_response(),
                Err(_) => Json(json!({ "ok": false, "stderr": "Timeout (12s)" })).into_response(),
            }
        }
        "ajouter-tache" => {
            let name = b.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let program = b.get("program").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let args_raw = b.get("args").and_then(|v| v.as_str()).unwrap_or("");
            let policy = if b.get("policy").and_then(|v| v.as_str()) == Some("auto") { "auto" } else { "ask" };
            let project = b.get("project").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
            if name.is_empty() || program.is_empty() {
                return Json(json!({ "ok": false, "message": state.t("srv.err.task_invalid", &[]) })).into_response();
            }
            let arg_list: Vec<String> = args_raw.split_whitespace().map(|s| s.to_string()).collect();
            let new_task = json!({
                "name": name,
                "program": program,
                "args": arg_list,
                "cwd": "",
                "policy": policy,
            });
            if let Some(proj) = project {
                let _ = crate::config::update_project_overrides(Path::new(proj), |m| {
                    let rules_val = m.entry("rules").or_insert_with(|| json!({}));
                    if let Some(rmap) = rules_val.as_object_mut() {
                        if let Some(tasks) = rmap.entry("tasks").or_insert_with(|| json!([])).as_array_mut() {
                            tasks.retain(|t| t.get("name").and_then(|x| x.as_str()) != Some(&name));
                            tasks.push(new_task);
                        }
                    }
                });
            } else {
                let mut cfg = load_config();
                let rules_val = cfg.entry("rules").or_insert_with(|| json!({}));
                if let Some(rmap) = rules_val.as_object_mut() {
                    let arr = rmap.entry("tasks").or_insert_with(|| json!([])).as_array_mut();
                    if let Some(tasks) = arr {
                        tasks.retain(|t| t.get("name").and_then(|x| x.as_str()) != Some(&name));
                        tasks.push(new_task);
                    }
                }
                let mut patch = Map::new();
                if let Some(r) = cfg.get("rules") {
                    patch.insert("rules".into(), r.clone());
                }
                let _ = crate::config::save_config_patch(patch);
            }
            Json(json!({ "ok": true, "recharger": true, "message": state.t("srv.act.task_added", &[("name", name)]) })).into_response()
        }
        "supprimer-tache" => {
            let name = b.get("tache").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let project = b.get("project").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
            if let Some(proj) = project {
                let _ = crate::config::update_project_overrides(Path::new(proj), |m| {
                    let mut remove_tasks = false;
                    if let Some(tasks) = m.get_mut("rules").and_then(|r| r.get_mut("tasks")).and_then(|t| t.as_array_mut()) {
                        tasks.retain(|t| t.get("name").and_then(|x| x.as_str()) != Some(&name));
                        remove_tasks = tasks.is_empty();
                    }
                    if remove_tasks {
                        if let Some(rmap) = m.get_mut("rules").and_then(|r| r.as_object_mut()) {
                            rmap.remove("tasks");
                        }
                    }
                });
            } else {
                let mut cfg = load_config();
                if let Some(tasks) = cfg.get_mut("rules").and_then(|r| r.get_mut("tasks")).and_then(|t| t.as_array_mut()) {
                    tasks.retain(|t| t.get("name").and_then(|x| x.as_str()) != Some(&name));
                }
                let mut patch = Map::new();
                if let Some(r) = cfg.get("rules") {
                    patch.insert("rules".into(), r.clone());
                }
                let _ = crate::config::save_config_patch(patch);
            }
            Json(json!({ "ok": true, "recharger": true, "message": state.t("srv.act.task_removed", &[("name", name)]) })).into_response()
        }
        "importer-mcp" => {
            let project = b.get("project").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
            let policy = match b.get("policy").and_then(|v| v.as_str()).unwrap_or("ask").trim() {
                "auto" => "auto",
                "deny" => "deny",
                _ => "ask",
            };
            let mut wanted: Vec<String> = Vec::new();
            if let Some(arr) = b.get("names").and_then(|v| v.as_array()) {
                for x in arr {
                    if let Some(s) = x.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                        wanted.push(s.to_string());
                    }
                }
            }
            if let Some(one) = b.get("name").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
                if !wanted.iter().any(|w| w.eq_ignore_ascii_case(one)) {
                    wanted.push(one.to_string());
                }
            }
            let effective_rules = match project {
                Some(p) => crate::config::load_rules_for_project(Path::new(p)),
                None => crate::config::load_rules(),
            };
            let discovered = crate::mcp_hub::discover_machine_mcp_servers(
                project.map(Path::new),
                &effective_rules.mcp_config_files,
                effective_rules.auto_discover_mcp,
            );
            let import_all = b.get("all").and_then(|v| v.as_bool()) == Some(true);
            let mut to_save: Vec<(String, Value)> = Vec::new();
            for d in discovered {
                if !import_all && !wanted.iter().any(|w| w.eq_ignore_ascii_case(&d.name)) {
                    continue;
                }
                let mut cfg = d.config;
                cfg.enabled = true;
                cfg.policy = policy.to_string();
                if let Ok(val) = serde_json::to_value(&cfg) {
                    to_save.push((d.name, val));
                }
            }
            if to_save.is_empty() {
                return Json(json!({ "ok": false, "message": state.t("srv.err.mcp_import_none", &[]) })).into_response();
            }
            let count = to_save.len();
            if let Some(proj) = project {
                let _ = crate::config::update_project_overrides(Path::new(proj), |m| {
                    let ms = m.entry("mcpServers".to_string()).or_insert_with(|| Value::Object(Map::new()));
                    if !ms.is_object() {
                        *ms = Value::Object(Map::new());
                    }
                    if let Some(map) = ms.as_object_mut() {
                        for (name, val) in to_save {
                            map.insert(name, val);
                        }
                    }
                });
            } else {
                let mut cfg = load_config();
                let ms = cfg.entry("mcpServers".to_string()).or_insert_with(|| Value::Object(Map::new()));
                if !ms.is_object() {
                    *ms = Value::Object(Map::new());
                }
                if let Some(map) = ms.as_object_mut() {
                    for (name, val) in to_save {
                        map.insert(name, val);
                    }
                }
                let mut patch = Map::new();
                if let Some(m) = cfg.get("mcpServers") {
                    patch.insert("mcpServers".into(), m.clone());
                }
                let _ = crate::config::save_config_patch(patch);
            }
            Json(json!({
                "ok": true,
                "recharger": true,
                "count": count,
                "message": state.t("srv.act.mcp_imported", &[("count", count.to_string())])
            }))
            .into_response()
        }
        "importer-mcp-json" => {
            let raw = b.get("raw").and_then(|v| v.as_str()).unwrap_or("").trim();
            let project = b.get("project").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
            let policy_override = b.get("policy").and_then(|v| v.as_str()).map(str::trim).filter(|s| matches!(*s, "auto" | "ask" | "deny"));
            if raw.is_empty() {
                return Json(json!({ "ok": false, "message": state.t("srv.err.mcp_import_none", &[]) })).into_response();
            }
            let parsed = if raw.starts_with('{') {
                crate::mcp_hub::parse_mcp_json_snippet(raw)
            } else if raw.contains("[mcp_servers.") {
                Ok(crate::mcp_hub::parse_codex_toml_servers(raw))
            } else {
                crate::mcp_hub::parse_mcp_json_snippet(raw)
            };
            let entries = match parsed {
                Ok(list) if !list.is_empty() => list,
                Ok(_) => return Json(json!({ "ok": false, "message": state.t("srv.err.mcp_import_none", &[]) })).into_response(),
                Err(e) => return Json(json!({ "ok": false, "message": state.t("srv.err.mcp_parse", &[("err", e.to_string())]) })).into_response(),
            };
            let count = entries.len();
            let mut to_save: Vec<(String, Value)> = Vec::new();
            for (name, mut cfg) in entries {
                if let Some(pol) = policy_override {
                    cfg.policy = pol.to_string();
                }
                if let Ok(val) = serde_json::to_value(&cfg) {
                    to_save.push((name, val));
                }
            }
            if let Some(proj) = project {
                let _ = crate::config::update_project_overrides(Path::new(proj), |m| {
                    let ms = m.entry("mcpServers".to_string()).or_insert_with(|| Value::Object(Map::new()));
                    if !ms.is_object() {
                        *ms = Value::Object(Map::new());
                    }
                    if let Some(map) = ms.as_object_mut() {
                        for (name, val) in to_save {
                            map.insert(name, val);
                        }
                    }
                });
            } else {
                let mut cfg = load_config();
                let ms = cfg.entry("mcpServers".to_string()).or_insert_with(|| Value::Object(Map::new()));
                if !ms.is_object() {
                    *ms = Value::Object(Map::new());
                }
                if let Some(map) = ms.as_object_mut() {
                    for (name, val) in to_save {
                        map.insert(name, val);
                    }
                }
                let mut patch = Map::new();
                if let Some(m) = cfg.get("mcpServers") {
                    patch.insert("mcpServers".into(), m.clone());
                }
                let _ = crate::config::save_config_patch(patch);
            }
            Json(json!({
                "ok": true,
                "recharger": true,
                "count": count,
                "message": state.t("srv.act.mcp_imported", &[("count", count.to_string())])
            }))
            .into_response()
        }
        "installer-preset-mcp" => {
            let id = b.get("id").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let project = b.get("project").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
            let policy = match b.get("policy").and_then(|v| v.as_str()).unwrap_or("ask").trim() {
                "auto" => "auto",
                "deny" => "deny",
                _ => "ask",
            };
            let Some(mut srv_cfg) = crate::mcp_hub::computer_use_preset_config(&id) else {
                return Json(json!({ "ok": false, "message": state.t("srv.err.mcp_preset_not_found", &[("name", id)]) })).into_response();
            };
            srv_cfg.enabled = true;
            srv_cfg.policy = policy.to_string();
            let val = serde_json::to_value(&srv_cfg).unwrap_or_else(|_| json!({}));
            if let Some(proj) = project {
                let nm = id.clone();
                let _ = crate::config::update_project_overrides(Path::new(proj), |m| {
                    let ms = m.entry("mcpServers".to_string()).or_insert_with(|| Value::Object(Map::new()));
                    if !ms.is_object() {
                        *ms = Value::Object(Map::new());
                    }
                    if let Some(map) = ms.as_object_mut() {
                        map.insert(nm, val);
                    }
                });
            } else {
                let mut cfg = load_config();
                let ms = cfg.entry("mcpServers".to_string()).or_insert_with(|| Value::Object(Map::new()));
                if !ms.is_object() {
                    *ms = Value::Object(Map::new());
                }
                if let Some(map) = ms.as_object_mut() {
                    map.insert(id.clone(), val);
                }
                let mut patch = Map::new();
                if let Some(m) = cfg.get("mcpServers") {
                    patch.insert("mcpServers".into(), m.clone());
                }
                let _ = crate::config::save_config_patch(patch);
            }
            Json(json!({
                "ok": true,
                "recharger": true,
                "message": state.t("srv.act.mcp_preset_added", &[("name", id)])
            }))
            .into_response()
        }
        "enregistrer-mcp" => {
            let name = b.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let valid_name = !name.is_empty()
                && name.len() <= 80
                && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
            if !valid_name {
                return Json(json!({ "ok": false, "message": state.t("srv.err.mcp_invalid_name", &[]) })).into_response();
            }
            let project = b.get("project").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
            let transport = b.get("transport").and_then(|v| v.as_str()).unwrap_or("stdio").trim();
            let command = if transport == "http" {
                String::new()
            } else {
                b.get("command").and_then(|v| v.as_str()).unwrap_or("").trim().to_string()
            };
            let url = if transport == "http" {
                b.get("url").and_then(|v| v.as_str()).unwrap_or("").trim().to_string()
            } else {
                String::new()
            };
            if command.is_empty() && url.is_empty() {
                return Json(json!({ "ok": false, "message": state.t("srv.err.mcp_invalid_target", &[]) })).into_response();
            }
            let args: Vec<String> = match b.get("args") {
                Some(Value::Array(arr)) => arr.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
                Some(Value::String(s)) => split_cli_args(s),
                _ => Vec::new(),
            };
            let cwd = b.get("cwd").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let enabled = b.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
            let policy = match b.get("policy").and_then(|v| v.as_str()).unwrap_or("ask").trim() {
                "auto" => "auto".to_string(),
                "deny" => "deny".to_string(),
                _ => "ask".to_string(),
            };
            let timeout_ms = b.get("timeoutMs").and_then(|v| v.as_u64()).unwrap_or(10_000).clamp(1000, 60_000);
            let parse_csv = |key: &str| -> Vec<String> {
                match b.get(key) {
                    Some(Value::Array(arr)) => arr.iter().filter_map(|x| x.as_str().map(|s| s.trim().to_string())).filter(|s| !s.is_empty()).collect(),
                    Some(Value::String(s)) => s.split([',', ';']).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(),
                    _ => Vec::new(),
                }
            };
            let parse_kv_lines = |key: &str| -> HashMap<String, String> {
                let mut m = HashMap::new();
                if let Some(obj) = b.get(key).and_then(|v| v.as_object()) {
                    for (k, v) in obj {
                        if let Some(s) = v.as_str() {
                            m.insert(k.clone(), s.to_string());
                        }
                    }
                    return m;
                }
                if let Some(raw) = b.get(key).and_then(|v| v.as_str()) {
                    for line in raw.lines() {
                        let t = line.trim();
                        if t.is_empty() || t.starts_with('#') {
                            continue;
                        }
                        if let Some((k, v)) = t.split_once('=').or_else(|| t.split_once(':')) {
                            let kt = k.trim();
                            if !kt.is_empty() {
                                m.insert(kt.to_string(), v.trim().to_string());
                            }
                        }
                    }
                }
                m
            };
            let existing = match project {
                Some(p) => crate::config::load_mcp_servers_for_project(Path::new(p)).remove(&name),
                None => crate::config::load_mcp_servers().remove(&name),
            };
            let mut env = existing.as_ref().map(|e| e.env.clone()).unwrap_or_default();
            for (k, v) in parse_kv_lines("env") {
                env.insert(k, v);
            }
            let mut headers = existing.as_ref().map(|e| e.headers.clone()).unwrap_or_default();
            for (k, v) in parse_kv_lines("headers") {
                headers.insert(k, v);
            }
            let srv_cfg = crate::config::ExternalMcpServerConfig {
                enabled,
                command,
                args: if transport == "http" { Vec::new() } else { args },
                env,
                cwd,
                url,
                headers,
                policy,
                allow_tools: parse_csv("allowTools"),
                deny_tools: parse_csv("denyTools"),
                auto_tools: parse_csv("autoTools"),
                timeout_ms,
            };
            let val = serde_json::to_value(&srv_cfg).unwrap_or_else(|_| json!({}));
            if let Some(proj) = project {
                let nm = name.clone();
                let _ = crate::config::update_project_overrides(Path::new(proj), |m| {
                    let ms = m.entry("mcpServers".to_string()).or_insert_with(|| Value::Object(Map::new()));
                    if !ms.is_object() {
                        *ms = Value::Object(Map::new());
                    }
                    if let Some(map) = ms.as_object_mut() {
                        map.insert(nm, val);
                    }
                });
            } else {
                let mut cfg = load_config();
                let ms = cfg.entry("mcpServers".to_string()).or_insert_with(|| Value::Object(Map::new()));
                if !ms.is_object() {
                    *ms = Value::Object(Map::new());
                }
                if let Some(map) = ms.as_object_mut() {
                    map.insert(name.clone(), val);
                }
                let mut patch = Map::new();
                if let Some(m) = cfg.get("mcpServers") {
                    patch.insert("mcpServers".into(), m.clone());
                }
                let _ = crate::config::save_config_patch(patch);
            }
            Json(json!({ "ok": true, "recharger": true, "message": state.t("srv.act.mcp_saved", &[("name", name)]) })).into_response()
        }
        "basculer-mcp" => {
            let name = b.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let project = b.get("project").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
            if name.is_empty() {
                return Json(json!({ "ok": false, "message": state.t("srv.err.mcp_invalid_name", &[]) })).into_response();
            }
            let apply_fields = |obj: &mut Map<String, Value>| {
                if let Some(en) = b.get("enabled").and_then(|v| v.as_bool()) {
                    obj.insert("enabled".into(), Value::Bool(en));
                }
                if let Some(pol) = b.get("policy").and_then(|v| v.as_str()).map(str::trim) {
                    if matches!(pol, "auto" | "ask" | "deny") {
                        obj.insert("policy".into(), Value::String(pol.to_string()));
                    }
                }
                if let Some(tm) = b.get("timeoutMs").and_then(|v| v.as_u64()) {
                    obj.insert("timeoutMs".into(), json!(tm.clamp(1000, 60_000)));
                }
                for list_key in ["allowTools", "denyTools", "autoTools"] {
                    if let Some(raw) = b.get(list_key) {
                        let items: Vec<Value> = match raw {
                            Value::Array(arr) => arr.iter().filter_map(|x| x.as_str().map(|s| s.trim().to_string())).filter(|s| !s.is_empty()).map(Value::String).collect(),
                            Value::String(s) => s.split([',', ';']).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).map(Value::String).collect(),
                            _ => Vec::new(),
                        };
                        obj.insert(list_key.into(), Value::Array(items));
                    }
                }
            };
            if let Some(proj) = project {
                let nm = name.clone();
                let _ = crate::config::update_project_overrides(Path::new(proj), |m| {
                    let ms = m.entry("mcpServers".to_string()).or_insert_with(|| Value::Object(Map::new()));
                    if !ms.is_object() {
                        *ms = Value::Object(Map::new());
                    }
                    if let Some(map) = ms.as_object_mut() {
                        let entry = map.entry(nm).or_insert_with(|| Value::Object(Map::new()));
                        if !entry.is_object() {
                            *entry = Value::Object(Map::new());
                        }
                        if let Some(obj) = entry.as_object_mut() {
                            apply_fields(obj);
                        }
                    }
                });
            } else {
                let mut cfg = load_config();
                if let Some(obj) = cfg
                    .get_mut("mcpServers")
                    .and_then(|m| m.get_mut(&name))
                    .and_then(|v| v.as_object_mut())
                {
                    apply_fields(obj);
                    let mut patch = Map::new();
                    if let Some(m) = cfg.get("mcpServers") {
                        patch.insert("mcpServers".into(), m.clone());
                    }
                    let _ = crate::config::save_config_patch(patch);
                } else {
                    return Json(json!({ "ok": false, "message": state.t("srv.err.mcp_not_found", &[("name", name)]) })).into_response();
                }
            }
            Json(json!({ "ok": true, "recharger": true, "message": state.t("srv.act.mcp_saved", &[("name", name)]) })).into_response()
        }
        "supprimer-mcp" => {
            let name = b.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let project = b.get("project").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
            if let Some(proj) = project {
                let nm = name.clone();
                let _ = crate::config::update_project_overrides(Path::new(proj), |m| {
                    if let Some(map) = m.get_mut("mcpServers").and_then(|v| v.as_object_mut()) {
                        map.remove(&nm);
                    }
                });
            } else {
                let mut cfg = load_config();
                if let Some(map) = cfg.get_mut("mcpServers").and_then(|v| v.as_object_mut()) {
                    map.remove(&name);
                }
                let mut patch = Map::new();
                if let Some(m) = cfg.get("mcpServers") {
                    patch.insert("mcpServers".into(), m.clone());
                }
                let _ = crate::config::save_config_patch(patch);
            }
            Json(json!({ "ok": true, "recharger": true, "message": state.t("srv.act.mcp_removed", &[("name", name)]) })).into_response()
        }
        "tester-mcp" => {
            let name = b.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let project = b.get("project").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
            let effective_mcp = match project {
                Some(p) => crate::config::load_mcp_servers_for_project(Path::new(p)),
                None => crate::config::load_mcp_servers(),
            };
            let cfg_opt = effective_mcp.get(&name).cloned().or_else(|| {
                let rules = match project {
                    Some(p) => crate::config::load_rules_for_project(Path::new(p)),
                    None => crate::config::load_rules(),
                };
                crate::mcp_hub::discover_machine_mcp_servers(
                    project.map(Path::new),
                    &rules.mcp_config_files,
                    rules.auto_discover_mcp,
                )
                .into_iter()
                .find(|d| d.name.eq_ignore_ascii_case(&name))
                .map(|d| d.config)
            });
            let Some(srv_cfg) = cfg_opt else {
                return Json(json!({ "ok": false, "error": state.t("srv.err.mcp_not_found", &[("name", name)]) })).into_response();
            };
            let root = project
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
                .unwrap_or_else(|| state.repo_root.clone());
            let hub = crate::mcp_hub::ExternalMcpHub::default();
            let timeout = Duration::from_millis(srv_cfg.timeout_ms.clamp(2000, 15_000));
            match hub.test_server(&name, &srv_cfg, &root, timeout).await {
                Ok(tools) => {
                    let items: Vec<Value> = tools
                        .iter()
                        .take(80)
                        .map(|t| {
                            json!({
                                "name": t.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                                "description": t.get("description").and_then(|v| v.as_str()).unwrap_or("").chars().take(120).collect::<String>(),
                            })
                        })
                        .collect();
                    Json(json!({
                        "ok": true,
                        "count": tools.len(),
                        "tools": items,
                    }))
                    .into_response()
                }
                Err(e) => Json(json!({ "ok": false, "error": e.to_string() })).into_response(),
            }
        }
        "importer-lsp" => {
            let name = b.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let project = b.get("project").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
            let Some(lsp_cfg) = crate::lsp::builtin_lsp_config(&name) else {
                return Json(json!({ "ok": false, "message": state.t("srv.err.lsp_not_found", &[("name", name)]) })).into_response();
            };
            let val = serde_json::to_value(&lsp_cfg).unwrap_or_else(|_| json!({}));
            if let Some(proj) = project {
                let nm = name.clone();
                let _ = crate::config::update_project_overrides(Path::new(proj), |m| {
                    let ls = m.entry("lspServers".to_string()).or_insert_with(|| Value::Object(Map::new()));
                    if !ls.is_object() {
                        *ls = Value::Object(Map::new());
                    }
                    if let Some(map) = ls.as_object_mut() {
                        map.insert(nm, val);
                    }
                });
            } else {
                let mut cfg = load_config();
                let ls = cfg.entry("lspServers".to_string()).or_insert_with(|| Value::Object(Map::new()));
                if !ls.is_object() {
                    *ls = Value::Object(Map::new());
                }
                if let Some(map) = ls.as_object_mut() {
                    map.insert(name.clone(), val);
                }
                let mut patch = Map::new();
                if let Some(m) = cfg.get("lspServers") {
                    patch.insert("lspServers".into(), m.clone());
                }
                let _ = crate::config::save_config_patch(patch);
            }
            Json(json!({ "ok": true, "recharger": true, "message": state.t("srv.act.lsp_saved", &[("name", name)]) })).into_response()
        }
        "enregistrer-lsp" => {
            let name = b.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let valid_name = !name.is_empty()
                && name.len() <= 80
                && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
            if !valid_name {
                return Json(json!({ "ok": false, "message": state.t("srv.err.lsp_invalid_name", &[]) })).into_response();
            }
            let command = b.get("command").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            if command.is_empty() {
                return Json(json!({ "ok": false, "message": state.t("srv.err.lsp_invalid_cmd", &[]) })).into_response();
            }
            let project = b.get("project").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
            let args: Vec<String> = match b.get("args") {
                Some(Value::Array(arr)) => arr.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
                Some(Value::String(s)) => split_cli_args(s),
                _ => Vec::new(),
            };
            let parse_csv = |key: &str| -> Vec<String> {
                match b.get(key) {
                    Some(Value::Array(arr)) => arr.iter().filter_map(|x| x.as_str().map(|s| s.trim().to_string())).filter(|s| !s.is_empty()).collect(),
                    Some(Value::String(s)) => s.split([',', ';']).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(),
                    _ => Vec::new(),
                }
            };
            let extensions: Vec<String> = parse_csv("extensions")
                .into_iter()
                .map(|e| {
                    let low = e.to_ascii_lowercase();
                    if low.starts_with('.') { low } else { format!(".{low}") }
                })
                .collect();
            let language_ids: Vec<String> = parse_csv("languageIds")
                .into_iter()
                .map(|l| l.to_ascii_lowercase())
                .collect();
            let cwd = b.get("cwd").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let enabled = b.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
            let timeout_ms = b.get("timeoutMs").and_then(|v| v.as_u64()).unwrap_or(12_000).clamp(1000, 60_000);
            let existing = match project {
                Some(p) => crate::config::load_lsp_servers_for_project(Path::new(p)).remove(&name),
                None => crate::config::load_lsp_servers().remove(&name),
            };
            let mut env = existing.as_ref().map(|e| e.env.clone()).unwrap_or_default();
            if let Some(raw) = b.get("env").and_then(|v| v.as_str()) {
                for line in raw.lines() {
                    let t = line.trim();
                    if t.is_empty() || t.starts_with('#') {
                        continue;
                    }
                    if let Some((k, v)) = t.split_once('=') {
                        let kt = k.trim();
                        if !kt.is_empty() {
                            env.insert(kt.to_string(), v.trim().to_string());
                        }
                    }
                }
            }
            let lsp_cfg = crate::config::LspServerConfig {
                enabled,
                command,
                args,
                env,
                cwd,
                extensions,
                language_ids,
                initialization_options: existing.as_ref().and_then(|e| e.initialization_options.clone()),
                settings: existing.as_ref().and_then(|e| e.settings.clone()),
                timeout_ms,
            };
            let val = serde_json::to_value(&lsp_cfg).unwrap_or_else(|_| json!({}));
            if let Some(proj) = project {
                let nm = name.clone();
                let _ = crate::config::update_project_overrides(Path::new(proj), |m| {
                    let ls = m.entry("lspServers".to_string()).or_insert_with(|| Value::Object(Map::new()));
                    if !ls.is_object() {
                        *ls = Value::Object(Map::new());
                    }
                    if let Some(map) = ls.as_object_mut() {
                        map.insert(nm, val);
                    }
                });
            } else {
                let mut cfg = load_config();
                let ls = cfg.entry("lspServers".to_string()).or_insert_with(|| Value::Object(Map::new()));
                if !ls.is_object() {
                    *ls = Value::Object(Map::new());
                }
                if let Some(map) = ls.as_object_mut() {
                    map.insert(name.clone(), val);
                }
                let mut patch = Map::new();
                if let Some(m) = cfg.get("lspServers") {
                    patch.insert("lspServers".into(), m.clone());
                }
                let _ = crate::config::save_config_patch(patch);
            }
            Json(json!({ "ok": true, "recharger": true, "message": state.t("srv.act.lsp_saved", &[("name", name)]) })).into_response()
        }
        "basculer-lsp" => {
            let name = b.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let project = b.get("project").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
            if name.is_empty() {
                return Json(json!({ "ok": false, "message": state.t("srv.err.lsp_invalid_name", &[]) })).into_response();
            }
            let apply_fields = |obj: &mut Map<String, Value>| {
                if let Some(en) = b.get("enabled").and_then(|v| v.as_bool()) {
                    obj.insert("enabled".into(), Value::Bool(en));
                }
                if let Some(tm) = b.get("timeoutMs").and_then(|v| v.as_u64()) {
                    obj.insert("timeoutMs".into(), json!(tm.clamp(1000, 60_000)));
                }
                if let Some(raw) = b.get("extensions") {
                    let items: Vec<Value> = match raw {
                        Value::Array(arr) => arr.iter().filter_map(|x| x.as_str().map(|s| s.trim().to_ascii_lowercase())).filter(|s| !s.is_empty()).map(|e| Value::String(if e.starts_with('.') { e } else { format!(".{e}") })).collect(),
                        Value::String(s) => s.split([',', ';']).map(|x| x.trim().to_ascii_lowercase()).filter(|x| !x.is_empty()).map(|e| Value::String(if e.starts_with('.') { e } else { format!(".{e}") })).collect(),
                        _ => Vec::new(),
                    };
                    obj.insert("extensions".into(), Value::Array(items));
                }
                if let Some(raw) = b.get("languageIds") {
                    let items: Vec<Value> = match raw {
                        Value::Array(arr) => arr.iter().filter_map(|x| x.as_str().map(|s| s.trim().to_ascii_lowercase())).filter(|s| !s.is_empty()).map(Value::String).collect(),
                        Value::String(s) => s.split([',', ';']).map(|x| x.trim().to_ascii_lowercase()).filter(|x| !x.is_empty()).map(Value::String).collect(),
                        _ => Vec::new(),
                    };
                    obj.insert("languageIds".into(), Value::Array(items));
                }
            };
            if let Some(proj) = project {
                let nm = name.clone();
                let _ = crate::config::update_project_overrides(Path::new(proj), |m| {
                    let ls = m.entry("lspServers".to_string()).or_insert_with(|| Value::Object(Map::new()));
                    if !ls.is_object() {
                        *ls = Value::Object(Map::new());
                    }
                    if let Some(map) = ls.as_object_mut() {
                        let entry = map.entry(nm).or_insert_with(|| Value::Object(Map::new()));
                        if !entry.is_object() {
                            *entry = Value::Object(Map::new());
                        }
                        if let Some(obj) = entry.as_object_mut() {
                            apply_fields(obj);
                        }
                    }
                });
            } else {
                let mut cfg = load_config();
                if let Some(obj) = cfg
                    .get_mut("lspServers")
                    .and_then(|m| m.get_mut(&name))
                    .and_then(|v| v.as_object_mut())
                {
                    apply_fields(obj);
                    let mut patch = Map::new();
                    if let Some(m) = cfg.get("lspServers") {
                        patch.insert("lspServers".into(), m.clone());
                    }
                    let _ = crate::config::save_config_patch(patch);
                } else {
                    return Json(json!({ "ok": false, "message": state.t("srv.err.lsp_not_found", &[("name", name)]) })).into_response();
                }
            }
            Json(json!({ "ok": true, "recharger": true, "message": state.t("srv.act.lsp_saved", &[("name", name)]) })).into_response()
        }
        "supprimer-lsp" => {
            let name = b.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let project = b.get("project").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
            if let Some(proj) = project {
                let nm = name.clone();
                let _ = crate::config::update_project_overrides(Path::new(proj), |m| {
                    if let Some(map) = m.get_mut("lspServers").and_then(|v| v.as_object_mut()) {
                        map.remove(&nm);
                    }
                });
            } else {
                let mut cfg = load_config();
                if let Some(map) = cfg.get_mut("lspServers").and_then(|v| v.as_object_mut()) {
                    map.remove(&name);
                }
                let mut patch = Map::new();
                if let Some(m) = cfg.get("lspServers") {
                    patch.insert("lspServers".into(), m.clone());
                }
                let _ = crate::config::save_config_patch(patch);
            }
            Json(json!({ "ok": true, "recharger": true, "message": state.t("srv.act.lsp_removed", &[("name", name)]) })).into_response()
        }
        "tester-lsp" => {
            let name = b.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let project = b.get("project").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
            let effective_lsp = match project {
                Some(p) => crate::config::load_lsp_servers_for_project(Path::new(p)),
                None => crate::config::load_lsp_servers(),
            };
            let cfg_opt = effective_lsp
                .get(&name)
                .cloned()
                .or_else(|| crate::lsp::builtin_lsp_config(&name));
            let Some(lsp_cfg) = cfg_opt else {
                return Json(json!({ "ok": false, "error": state.t("srv.err.lsp_not_found", &[("name", name)]) })).into_response();
            };
            let root = project
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
                .unwrap_or_else(|| state.repo_root.clone());
            let hub = crate::lsp::LspHub::default();
            let timeout = Duration::from_millis(lsp_cfg.timeout_ms.clamp(2000, 15_000));
            match hub.test_server(&name, &lsp_cfg, &root, timeout).await {
                Ok(info) => Json(json!({ "ok": true, "server": info })).into_response(),
                Err(e) => Json(json!({ "ok": false, "error": e.to_string() })).into_response(),
            }
        }
        "aistudio-connect" => {
            let cdp_port = b
                .get("cdpPort")
                .and_then(|v| v.as_u64())
                .map(|n| n as u16)
                .filter(|&p| p > 0);
            let browser = b.get("browser").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
            let auto_open = b.get("autoOpen").and_then(|v| v.as_bool()).unwrap_or(true);
            let persistent = b.get("persistent").and_then(|v| v.as_bool()).unwrap_or(true);
            let auto_approve = b.get("autoApproveCdpPrompt").and_then(|v| v.as_bool());
            match state
                .aistudio
                .connect_auto(cdp_port, browser, auto_open, persistent, auto_approve)
                .await
            {
                Ok(st) => Json(json!({ "ok": true, "status": st })).into_response(),
                Err(e) => Json(json!({ "ok": false, "error": e.to_string(), "status": state.aistudio.status_json().await })).into_response(),
            }
        }
        "aistudio-launch" => {
            let cdp_port = b
                .get("cdpPort")
                .and_then(|v| v.as_u64())
                .map(|n| n as u16)
                .filter(|&p| p > 0);
            let browser = b.get("browser").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
            let persistent = b.get("persistent").and_then(|v| v.as_bool()).unwrap_or(true);
            let auto_approve = b.get("autoApproveCdpPrompt").and_then(|v| v.as_bool());
            match state
                .aistudio
                .launch_and_connect(cdp_port, browser, persistent, auto_approve)
                .await
            {
                Ok(st) => Json(json!({ "ok": true, "status": st })).into_response(),
                Err(e) => Json(json!({ "ok": false, "error": e.to_string(), "status": state.aistudio.status_json().await })).into_response(),
            }
        }
        "aistudio-prefs" => {
            let browser = b.get("browser").and_then(|v| v.as_str());
            let persistent = b.get("persistent").and_then(|v| v.as_bool());
            let auto_approve = b.get("autoApproveCdpPrompt").and_then(|v| v.as_bool());
            let auto_link: Option<Vec<String>> = b
                .get("autoLinkBrowsers")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                });
            if browser.is_some() || persistent.is_some() || auto_approve.is_some() || auto_link.is_some() {
                state.aistudio.update_prefs(
                    browser,
                    persistent,
                    auto_approve,
                    auto_link.as_deref(),
                );
            }
            if let Some(bs) = b.get("bridgeSettings").and_then(|v| v.as_object()) {
                state.aistudio.update_bridge_settings(bs);
            } else if let Some(obj) = b.as_object() {
                state.aistudio.update_bridge_settings(obj);
            }
            Json(json!({ "ok": true, "status": state.aistudio.status_json().await })).into_response()
        }
        "aistudio-disconnect" => {
            if let Some(target) = b.get("browser").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all")) {
                state.aistudio.disconnect_browser(target);
            } else {
                state.aistudio.disconnect_and_clear_persistent();
            }
            Json(json!({ "ok": true, "status": state.aistudio.status_json().await })).into_response()
        }
        "aistudio-focus" => {
            let hwnd = b.get("hwnd").and_then(|v| v.as_u64()).filter(|&h| h > 0);
            let cdp_port = b
                .get("cdpPort")
                .and_then(|v| v.as_u64())
                .map(|n| n as u16)
                .filter(|&p| p > 0);
            let browser = b
                .get("browser")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            match state.aistudio.focus_window(hwnd, browser, cdp_port).await {
                Ok(res) => Json(res).into_response(),
                Err(e) => Json(json!({ "ok": false, "error": e.to_string() })).into_response(),
            }
        }
        "aistudio-open-surface" => {
            let surface = b.get("surface").and_then(|v| v.as_str()).unwrap_or("chat").trim();
            let prompt = b
                .get("prompt")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            match state.aistudio.open_surface_tab(surface, prompt).await {
                Ok(res) => Json(json!({ "ok": true, "result": res, "status": state.aistudio.status_json().await })).into_response(),
                Err(e) => Json(json!({ "ok": false, "error": e.to_string(), "status": state.aistudio.status_json().await })).into_response(),
            }
        }
        "aistudio-swarm-spawn" => {
            let project_req = b.get("project").and_then(|v| v.as_str()).unwrap_or("").trim();
            let goal = b.get("goal").and_then(|v| v.as_str()).unwrap_or("").trim();
            let use_worktrees = b.get("useWorktrees").and_then(|v| v.as_bool()).unwrap_or(true);
            let open_compare = b.get("openCompare").and_then(|v| v.as_bool()).unwrap_or(true);
            let raw_tasks = b.get("tasks").and_then(|v| v.as_array()).cloned().unwrap_or_default();
            let mut tasks: Vec<(String, String)> = Vec::new();
            for (idx, item) in raw_tasks.iter().take(6).enumerate() {
                if let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    tasks.push((format!("Worker-{}", idx + 1), s.to_string()));
                } else if let Some(obj) = item.as_object() {
                    if let Some(t) = obj.get("task").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
                        let role = obj
                            .get("role")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("Worker-{}", idx + 1));
                        tasks.push((role, t.to_string()));
                    }
                }
            }
            let running = state.list_instances();
            let target_rec = if project_req.is_empty() {
                running.first()
            } else {
                running.iter().find(|r| {
                    let nm = Path::new(&r.project).file_name().and_then(|s| s.to_str()).unwrap_or("");
                    nm.eq_ignore_ascii_case(project_req) || r.project.eq_ignore_ascii_case(project_req)
                })
            };
            let (proj_name, proj_folder) = match target_rec {
                Some(r) => {
                    let nm = Path::new(&r.project)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("project")
                        .to_string();
                    (nm, r.project.clone())
                }
                None => (
                    if project_req.is_empty() { "project".to_string() } else { project_req.to_string() },
                    String::new(),
                ),
            };
            match state
                .aistudio
                .spawn_swarm(&proj_name, &proj_folder, goal, tasks, use_worktrees, open_compare)
                .await
            {
                Ok(res) => Json(json!({ "ok": res["ok"].as_bool().unwrap_or(true), "result": res, "status": state.aistudio.status_json().await })).into_response(),
                Err(e) => Json(json!({ "ok": false, "error": e.to_string(), "status": state.aistudio.status_json().await })).into_response(),
            }
        }
        "aistudio-swarm-stop" => {
            let res = state.aistudio.stop_swarm();
            Json(json!({ "ok": true, "result": res, "status": state.aistudio.status_json().await })).into_response()
        }
        _ => Json(json!({ "ok": false, "message": state.t("srv.err.unknown_action", &[("name", nom.to_string())]) })).into_response(),
    }
}

const ALLOWED_UI_PREFS: &[&str] = &[
    "activeTab",
    "selectedPort",
    "studioMulti",
    "studioMultiLayout",
    "studioMultiActiveOnly",
    "studioIdeMode",
    "showTree",
    "showTerminal",
    "showInspector",
    "showCursor",
    "studioSpeed",
    "editorMode",
    "editorWrap",
    "editorFontSize",
    "cameraRatio",
    "inspectorTab",
    "previewViewport",
    "treeWidth",
    "inspectorWidth",
    "terminalHeight",
    "treeModifiedOnly",
    "callsFilter",
    "density",
    "reducedMotion",
    "collapsedSections",
    "dismissedUpdate",
    "onboardingDone",
    "settingsView",
    "projectsSort",
];

fn filter_ui_prefs(raw: Map<String, Value>) -> Map<String, Value> {
    raw.into_iter()
        .filter(|(k, _)| ALLOWED_UI_PREFS.contains(&k.as_str()))
        .collect()
}

fn handle_ui_prefs(state: &UiState, method: &Method, body: &Bytes) -> Response {
    if *method == Method::GET {
        return Json(Value::Object(state.get_ui_prefs())).into_response();
    }
    let b: Map<String, Value> = serde_json::from_slice(body).unwrap_or_default();
    let filtered = filter_ui_prefs(b);
    state.set_ui_prefs_batch(filtered);
    Json(json!({ "ok": true, "prefs": state.get_ui_prefs() })).into_response()
}

fn handle_ui_favoris(state: &UiState, method: &Method, body: &Bytes) -> Response {
    let read_favs = || -> Vec<String> {
        state
            .prefs
            .read()
            .unwrap()
            .get("favoris")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
            .unwrap_or_default()
    };
    if *method == Method::GET {
        return Json(json!({ "favoris": read_favs() })).into_response();
    }
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let mut favs = read_favs();
    if let Some(arr) = b.get("favoris").and_then(|v| v.as_array()) {
        favs = arr.iter().filter_map(|x| x.as_str().map(str::to_string)).collect();
    } else if let Some(dir) = b.get("dossier").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
        let toggle = b.get("action").and_then(|v| v.as_str()).unwrap_or("toggle");
        let pos = favs.iter().position(|x| x.eq_ignore_ascii_case(dir));
        match toggle {
            "add" if pos.is_none() => favs.push(dir.to_string()),
            "remove" if pos.is_some() => {
                favs.remove(pos.unwrap());
            }
            "toggle" => {
                if let Some(i) = pos {
                    favs.remove(i);
                } else {
                    favs.push(dir.to_string());
                }
            }
            _ => {}
        }
    }
    state.set_ui_pref("favoris", json!(favs));
    Json(json!({ "ok": true, "favoris": favs })).into_response()
}

async fn handle_ui_snippets(state: &UiState, query: &HashMap<String, String>) -> Response {
    let target_port = query.get("port").and_then(|s| s.parse::<u16>().ok()).unwrap_or(0);
    let mut mcp_url = String::new();
    let mut sse_url = String::new();
    let mut local_mcp_url = String::new();
    let mut folder = String::new();
    let mut link_error = String::new();
    if let Some(inst) = state.pick_exact_or_first(target_port) {
        folder = inst.project.clone();
        if let Ok(Some(d)) = state.call_mcp_admin("dashboard", None, inst.port).await {
            local_mcp_url = d["localMcpUrl"].as_str().unwrap_or("").trim().to_string();
        }
        let matching_perm = load_permanent_instances()
            .into_iter()
            .find(|p| p.port == inst.port);
        let slug = matching_perm.as_ref().map(|p| p.slug.as_str());
        let tok = matching_perm.as_ref().map(|p| p.token.as_str());
        match resolve_verified_mcp_link(state, &inst, slug, tok).await {
            Ok((u, s)) => {
                mcp_url = u;
                sse_url = s;
            }
            Err(err) => {
                link_error = err;
            }
        }
    } else {
        link_error = state.t("srv.err.mcp_not_running", &[]);
    }
    let live_instances = state.list_instances();
    let mut ai_studio_projects: Vec<Value> = Vec::new();
    for inst in &live_instances {
        if let Ok(Some(d)) = state.call_mcp_admin("dashboard", None, inst.port).await {
            let lurl = d["localMcpUrl"].as_str().unwrap_or("").trim();
            if !lurl.is_empty() {
                let pname = Path::new(&inst.project)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("project")
                    .to_string();
                ai_studio_projects.push(json!({
                    "name": pname,
                    "url": lurl,
                    "folder": inst.project,
                    "port": inst.port,
                }));
            }
        }
    }
    let ai_studio_bundle = if ai_studio_projects.is_empty() {
        String::new()
    } else {
        serde_json::to_string_pretty(&json!({
            "reboundAiStudio": 1,
            "projects": ai_studio_projects,
        }))
        .unwrap_or_default()
    };
    let dev_ext_dir = state.repo_root.join("extensions").join("aistudio-bridge");
    let ai_studio_ext_dir = if dev_ext_dir.join("manifest.json").is_file() {
        dev_ext_dir
    } else {
        crate::aistudio::sync_unpacked_extension_dir()
    }
    .to_string_lossy()
    .to_string();
    let local_or_mcp = if !local_mcp_url.is_empty() {
        local_mcp_url.as_str()
    } else {
        mcp_url.as_str()
    };
    let gemini_cli_json = if local_or_mcp.is_empty() {
        String::new()
    } else {
        serde_json::to_string_pretty(&json!({
            "mcpServers": {
                "rebound-mcp": {
                    "httpUrl": local_or_mcp
                }
            }
        }))
        .unwrap_or_default()
    };
    let ui_base = format!("http://127.0.0.1:{}", state.port);
    let ui_embed_url = format!("{ui_base}/?embed=1&widget=studio");
    let iframe_html = format!(
        "<iframe src=\"{ui_embed_url}\" style=\"width:100%;height:720px;border:0;border-radius:12px\" allow=\"clipboard-write\"></iframe>"
    );
    let ro_token = configured_read_only_token().unwrap_or_default();
    let cfg_ui_port = load_config()
        .get("ui")
        .and_then(|u| u.get("port"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let cfg_ui_host = load_config()
        .get("ui")
        .and_then(|u| u.get("host"))
        .and_then(|v| v.as_str())
        .unwrap_or("127.0.0.1")
        .to_string();
    let running_ports: std::collections::HashSet<u16> =
        state.list_instances().into_iter().map(|r| r.port).collect();
    let perm_projects: Vec<Value> = load_permanent_instances()
        .into_iter()
        .map(|p| {
            let name = Path::new(&p.folder)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&p.slug)
                .to_string();
            json!({
                "slug": p.slug,
                "name": name,
                "port": p.port,
                "active": running_ports.contains(&p.port),
            })
        })
        .collect();
    let claude_json = if mcp_url.is_empty() {
        String::new()
    } else {
        serde_json::to_string_pretty(&json!({
            "mcpServers": {
                "rebound-mcp": {
                    "type": "http",
                    "url": mcp_url
                }
            }
        }))
        .unwrap_or_default()
    };
    let vscode_json = if mcp_url.is_empty() {
        String::new()
    } else {
        serde_json::to_string_pretty(&json!({
            "servers": {
                "rebound-mcp": {
                    "type": "http",
                    "url": mcp_url
                }
            }
        }))
        .unwrap_or_default()
    };
    let claude_code_permissions = serde_json::to_string_pretty(&json!({
        "permissions": {
            "allow": [
                "mcp__rebound-mcp__*"
            ]
        }
    }))
    .unwrap_or_default();
    Json(json!({
        "folder": folder,
        "mcpUrl": mcp_url,
        "sseUrl": sse_url,
        "localMcpUrl": local_mcp_url,
        "linkValid": !mcp_url.is_empty(),
        "linkError": link_error,
        "claudeDesktop": claude_json,
        "cursor": claude_json,
        "vscode": vscode_json,
        "geminiCli": gemini_cli_json,
        "aiStudioBundle": ai_studio_bundle,
        "aiStudioExtDir": ai_studio_ext_dir,
        "claudeCodePermissions": claude_code_permissions,
        "embedUrl": ui_embed_url,
        "iframeHtml": iframe_html,
        "uiPort": state.port,
        "uiConfiguredPort": cfg_ui_port,
        "uiHost": cfg_ui_host,
        "uiBaseUrl": ui_base,
        "os": std::env::consts::OS,
        "readOnlyToken": ro_token,
        "hasReadOnlyToken": !ro_token.is_empty(),
        "embedOrigins": effective_embed_origins(state),
        "corsOrigins": effective_cors_origins(state).join(", "),
        "allowedHosts": effective_allowed_hosts(state).join(", "),
        "embedScriptUrl": format!("{ui_base}/embed.js"),
        "summaryUrl": format!("{ui_base}/api/widgets/summary"),
        "eventsUrl": format!("{ui_base}/api/events"),
        "projects": perm_projects,
    }))
    .into_response()
}

fn handle_ui_data_dir(state: &UiState, method: &Method, body: &Bytes) -> Response {
    if *method == Method::GET {
        return Json(crate::config::data_dir_status()).into_response();
    }
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    if b.get("open").and_then(|v| v.as_bool()) == Some(true) {
        let dir = easy_mcp_home();
        let _ = fs::create_dir_all(&dir);
        open_folder_in_explorer(&dir);
        return Json(json!({ "ok": true, "status": crate::config::data_dir_status() })).into_response();
    }
    let reset = b.get("reset").and_then(|v| v.as_bool()).unwrap_or(false);
    let target = if reset {
        ""
    } else {
        b.get("path").and_then(|v| v.as_str()).unwrap_or("")
    };
    let migrate = b.get("migrate").and_then(|v| v.as_bool()).unwrap_or(true);
    match crate::config::set_custom_data_dir(target, migrate) {
        Ok(res) => {
            *state.prefs.write().unwrap() = load_json_object(&UiState::ui_prefs_path());
            state.invalidate_instances_cache();
            crate::debug_log::info(
                "data_dir",
                format!(
                    "switched config/data directory: {} -> {} (migrated={})",
                    res["oldDir"].as_str().unwrap_or(""),
                    res["newDir"].as_str().unwrap_or(""),
                    res["migrated"].as_u64().unwrap_or(0)
                ),
            );
            Json(json!({
                "ok": true,
                "result": res,
                "status": crate::config::data_dir_status(),
            }))
            .into_response()
        }
        Err(e) => {
            let msg = e.to_string();
            crate::debug_log::error("data_dir", format!("failed to switch config/data directory: {msg}"));
            Json(json!({
                "ok": false,
                "error": msg,
                "status": crate::config::data_dir_status(),
            }))
            .into_response()
        }
    }
}

fn validate_factory_reset_payload(b: &Value) -> Result<(), String> {
    let s1 = b.get("confirmStep1").and_then(|v| v.as_bool()).unwrap_or(false);
    let s2 = b.get("confirmStep2").and_then(|v| v.as_bool()).unwrap_or(false);
    let s3 = b.get("confirmStep3").and_then(|v| v.as_bool()).unwrap_or(false);
    if !(s1 && s2 && s3) {
        return Err("All 3 danger confirmations are required.".to_string());
    }
    let word = b
        .get("confirmWord")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_uppercase();
    let valid_word = matches!(word.as_str(), "RESET" | "REINITIALISER" | "R\u{00C9}INITIALISER" | "DANGER");
    if !valid_word {
        return Err("Confirmation keyword must be RESET or REINITIALISER.".to_string());
    }
    Ok(())
}

async fn handle_ui_factory_reset(state: &UiState, method: &Method, body: &Bytes) -> Response {
    if *method != Method::POST {
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            Json(json!({ "ok": false, "error": "POST required" })),
        )
            .into_response();
    }
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    if let Err(msg) = validate_factory_reset_payload(&b) {
        return (StatusCode::BAD_REQUEST, Json(json!({ "ok": false, "error": msg }))).into_response();
    }

    // 1. Disconnect AI Studio / Gemini Web browser bridge cleanly
    state.aistudio.disconnect_and_clear_persistent();

    // 2. Gracefully stop all running MCP server instances and clear Funnel routes
    let running = list_running_instances();
    let perms = load_permanent_instances();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    let mut stopped_instances = 0usize;
    for rec in &running {
        let url = format!("http://127.0.0.1:{}/api/shutdown", rec.port);
        if client.post(&url).header("X-Easy-Mcp-Admin", &rec.admin).send().await.is_ok() {
            stopped_instances += 1;
        }
    }
    for inst in perms {
        let slug = inst.slug.clone();
        let _ = tokio::task::spawn_blocking(move || remove_funnel_path(&slug)).await;
    }

    // 3. Disable runtime debug tracing before wiping logs and config
    crate::debug_log::set_debug_runtime_enabled(false);

    // 4. Perform full factory reset on disk and reset in-memory caches
    match crate::config::perform_factory_reset() {
        Ok(res) => {
            *state.prefs.write().unwrap() = Map::new();
            state.invalidate_instances_cache();
            Json(json!({
                "ok": true,
                "stoppedInstances": stopped_instances,
                "result": res,
                "status": crate::config::data_dir_status(),
            }))
            .into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({
                "ok": false,
                "error": e.to_string(),
                "status": crate::config::data_dir_status(),
            })),
        )
            .into_response(),
    }
}

fn handle_ui_debug(
    _state: &UiState,
    method: &Method,
    query: &HashMap<String, String>,
    body: &Bytes,
) -> Response {
    if *method == Method::GET {
        let limit = query
            .get("limit")
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(120);
        let level = query.get("level").map(String::as_str).unwrap_or("DEBUG");
        return Json(crate::debug_log::debug_status_json(limit, level)).into_response();
    }
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let action = b.get("action").and_then(|v| v.as_str()).unwrap_or("");
    match action {
        "toggle" => {
            let enabled = b.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
            crate::debug_log::set_debug_runtime_enabled(enabled);
            let mut patch = Map::new();
            patch.insert("debug".to_string(), json!(enabled));
            let _ = crate::config::save_config_patch(patch);
            crate::debug_log::log_event(
                if enabled { "INFO" } else { "WARN" },
                "debug",
                &format!("debug mode set to {enabled}"),
            );
            Json(json!({ "ok": true, "status": crate::debug_log::debug_status_json(120, "DEBUG") })).into_response()
        }
        "clear" => {
            crate::debug_log::clear_logs();
            Json(json!({ "ok": true, "status": crate::debug_log::debug_status_json(120, "DEBUG") })).into_response()
        }
        "open" => {
            let p = crate::debug_log::debug_log_path();
            if !p.exists() {
                let _ = crate::config::write_atomic(&p, b"", false);
            }
            open_file_in_editor(&p);
            Json(json!({ "ok": true, "path": p.to_string_lossy() })).into_response()
        }
        "client_error" => {
            let lvl = b.get("level").and_then(|v| v.as_str()).unwrap_or("ERROR");
            let scope = b.get("scope").and_then(|v| v.as_str()).unwrap_or("ui.js");
            let message = b.get("message").and_then(|v| v.as_str()).unwrap_or("");
            if !message.trim().is_empty() {
                crate::debug_log::log_event(lvl, scope, message);
            }
            Json(json!({ "ok": true })).into_response()
        }
        _ => Json(json!({ "ok": false, "error": "unknown debug action" })).into_response(),
    }
}

fn handle_ui_update_status(state: &UiState) -> Response {
    let mut info = state.update_info.read().unwrap().clone();
    let juf = state.just_updated_from.read().unwrap().clone();
    enrich_update_info(&mut info, &juf);
    let progress = state.update_progress.read().unwrap().clone();
    Json(json!({
        "ok": true,
        "update": info,
        "progress": progress,
    }))
    .into_response()
}

async fn handle_ui_update_check(state: &UiState) -> Response {
    let prefs = load_update_prefs();
    let mut info = check_for_update_with_prefs(&state.http_client, true, &prefs).await;
    let juf = state.just_updated_from.read().unwrap().clone();
    enrich_update_info(&mut info, &juf);
    *state.update_info.write().unwrap() = info.clone();
    Json(info).into_response()
}

async fn handle_ui_update_prefs(state: &UiState, method: &Method, body: &[u8]) -> Response {
    if *method == Method::GET {
        return Json(json!({ "ok": true, "prefs": load_update_prefs() })).into_response();
    }
    let val: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let mut cur = load_update_prefs();
    let prev_channel = cur.channel.clone();
    if let Some(ch) = val.get("channel").and_then(|v| v.as_str()) {
        cur.channel = ch.to_string();
    }
    if let Some(ac) = val.get("autoCheck").and_then(|v| v.as_bool()) {
        cur.auto_check = ac;
    }
    if let Some(hrs) = val.get("checkIntervalHours").and_then(|v| v.as_u64()) {
        cur.check_interval_hours = hrs as u32;
        if hrs > 0 && val.get("autoCheck").is_none() {
            cur.auto_check = true;
        }
    }
    if let Some(ad) = val.get("autoDownload").and_then(|v| v.as_bool()) {
        cur.auto_download = ad;
    }
    let saved = match save_update_prefs(&cur) {
        Ok(p) => p,
        Err(e) => return Json(json!({ "ok": false, "message": e.to_string() })).into_response(),
    };
    let juf = state.just_updated_from.read().unwrap().clone();
    let mut info = if saved.channel != prev_channel {
        check_for_update_with_prefs(&state.http_client, true, &saved).await
    } else {
        state.update_info.read().unwrap().clone()
    };
    enrich_update_info(&mut info, &juf);
    *state.update_info.write().unwrap() = info.clone();
    Json(json!({ "ok": true, "prefs": saved, "update": info })).into_response()
}

async fn handle_ui_update_stage(state: &UiState) -> Response {
    if state.update_progress.read().unwrap().active {
        return Json(json!({
            "ok": true,
            "started": false,
            "progress": state.update_progress.read().unwrap().clone(),
            "message": state.t("ui.upd.installing", &[])
        }))
        .into_response();
    }
    let mut info = state.update_info.read().unwrap().clone();
    if info.asset_url.is_empty() || !info.update_available {
        let prefs = load_update_prefs();
        info = check_for_update_with_prefs(&state.http_client, true, &prefs).await;
        let juf = state.just_updated_from.read().unwrap().clone();
        enrich_update_info(&mut info, &juf);
        *state.update_info.write().unwrap() = info.clone();
    }
    if !info.update_available {
        return Json(json!({ "ok": false, "message": state.t("srv.upd.up_to_date", &[]) })).into_response();
    }
    let st = state.clone();
    let info_clone = info.clone();
    {
        let mut p = st.update_progress.write().unwrap();
        *p = UpdateProgress {
            active: true,
            phase: "downloading".to_string(),
            step: 0,
            target_version: info.latest_version.clone(),
            bytes_total: info.asset_size,
            detail: format!("Preparing download v{}...", info.latest_version),
            ..Default::default()
        };
    }
    tokio::spawn(async move {
        let res = stage_update(&st.http_client, &info_clone, Some(&st.update_progress)).await;
        let juf = st.just_updated_from.read().unwrap().clone();
        match res {
            Ok((_path, sha)) => {
                {
                    let mut cur = st.update_info.write().unwrap();
                    enrich_update_info(&mut cur, &juf);
                }
                let mut p = st.update_progress.write().unwrap();
                p.active = false;
                p.phase = "done".to_string();
                p.step = 2;
                p.percent = 100;
                p.detail = format!(
                    "v{} downloaded & verified ({})",
                    info_clone.latest_version,
                    &sha[..sha.len().min(12)]
                );
                p.error.clear();
            }
            Err(e) => {
                let mut p = st.update_progress.write().unwrap();
                p.active = false;
                p.phase = "error".to_string();
                p.error = e.to_string();
                p.detail = e.to_string();
            }
        }
    });
    Json(json!({
        "ok": true,
        "started": true,
        "version": info.latest_version,
        "progress": state.update_progress.read().unwrap().clone(),
    }))
    .into_response()
}

async fn stop_running_permanents_for_update(state: &UiState) -> Vec<String> {
    let running_ports: std::collections::HashSet<u16> = state
        .list_instances()
        .into_iter()
        .map(|r| r.port)
        .collect();
    let mut stopped_ids = Vec::new();
    for inst in load_permanent_instances() {
        if running_ports.contains(&inst.port) {
            stopped_ids.push(inst.id.clone());
            let _ = stop_permanent_by_port(state, inst.port, &inst.slug).await;
        }
    }
    stopped_ids
}

async fn handle_ui_update_install(state: &UiState) -> Response {
    if state.update_progress.read().unwrap().active {
        return Json(json!({
            "ok": true,
            "started": false,
            "progress": state.update_progress.read().unwrap().clone(),
            "message": state.t("ui.upd.installing", &[])
        }))
        .into_response();
    }
    let mut info = state.update_info.read().unwrap().clone();
    if info.asset_url.is_empty() || !info.update_available {
        let prefs = load_update_prefs();
        info = check_for_update_with_prefs(&state.http_client, true, &prefs).await;
        let juf = state.just_updated_from.read().unwrap().clone();
        enrich_update_info(&mut info, &juf);
        *state.update_info.write().unwrap() = info.clone();
    }
    if !info.update_available {
        return Json(json!({ "ok": false, "message": state.t("srv.upd.up_to_date", &[]) })).into_response();
    }
    if !info.can_self_update {
        let reason = if info.self_update_reason.is_empty() {
            "Self-update is not available in this installation".to_string()
        } else {
            info.self_update_reason.clone()
        };
        return Json(json!({ "ok": false, "message": reason })).into_response();
    }

    let st = state.clone();
    let info_clone = info.clone();
    {
        let mut p = st.update_progress.write().unwrap();
        *p = UpdateProgress {
            active: true,
            phase: "downloading".to_string(),
            step: 0,
            target_version: info.latest_version.clone(),
            bytes_total: info.asset_size,
            detail: format!("Starting update to v{}...", info.latest_version),
            ..Default::default()
        };
    }

    tokio::spawn(async move {
        // 1. Download + SHA-256 + magic + --version smoke test BEFORE stopping any running project.
        let staged = match stage_update(&st.http_client, &info_clone, Some(&st.update_progress)).await {
            Ok(v) => v,
            Err(e) => {
                let mut p = st.update_progress.write().unwrap();
                p.active = false;
                p.phase = "error".to_string();
                p.error = e.to_string();
                p.detail = e.to_string();
                return;
            }
        };

        // 2. Gracefully stop permanent MCP child servers so they restart on the new binary too.
        {
            let mut p = st.update_progress.write().unwrap();
            p.phase = "installing".to_string();
            p.step = 3;
            p.detail = "Stopping active project servers for clean restart...".to_string();
        }
        let stopped_ids = stop_running_permanents_for_update(&st).await;
        save_relaunch_state(&UpdateRelaunchState {
            from_version: APP_VERSION.to_string(),
            to_version: info_clone.latest_version.clone(),
            restarted_perm_ids: stopped_ids,
            created_at: chrono::Utc::now().to_rfc3339(),
        });

        // 3. Swap binary + spawn new process with --wait-pid <current_pid>.
        if let Err(e) = finalize_swap_and_relaunch(
            &staged.0,
            &info_clone.latest_version,
            Some(&st.update_progress),
            true,
        ) {
            let mut p = st.update_progress.write().unwrap();
            p.active = false;
            p.phase = "error".to_string();
            p.error = e.to_string();
            p.detail = e.to_string();
            return;
        }

        tokio::time::sleep(Duration::from_millis(650)).await;
        notify_native_ui(NativeUiCommand::QuitForUpdate);
        st.shutdown_notify.notify_one();
        tokio::time::sleep(Duration::from_millis(650)).await;
        std::process::exit(0);
    });

    Json(json!({
        "ok": true,
        "started": true,
        "version": info.latest_version,
        "message": state.t("ui.upd.installing", &[]),
        "progress": state.update_progress.read().unwrap().clone(),
    }))
    .into_response()
}

async fn handle_ui_update_rollback(state: &UiState) -> Response {
    if state.update_progress.read().unwrap().active {
        return Json(json!({ "ok": false, "message": state.t("ui.upd.installing", &[]) })).into_response();
    }
    let (rb, backup_path) = match verify_rollback_backup(Some(&state.update_progress)) {
        Ok(v) => v,
        Err(e) => {
            let mut p = state.update_progress.write().unwrap();
            p.active = false;
            p.phase = "error".to_string();
            p.error = e.to_string();
            p.detail = e.to_string();
            return Json(json!({ "ok": false, "message": e.to_string() })).into_response();
        }
    };

    let target_ver = rb.previous_version.clone();
    let st = state.clone();
    tokio::spawn(async move {
        let stopped_ids = stop_running_permanents_for_update(&st).await;
        save_relaunch_state(&UpdateRelaunchState {
            from_version: APP_VERSION.to_string(),
            to_version: rb.previous_version.clone(),
            restarted_perm_ids: stopped_ids,
            created_at: chrono::Utc::now().to_rfc3339(),
        });
        if let Err(e) = apply_rollback_and_relaunch(&rb, &backup_path, Some(&st.update_progress), true) {
            let mut p = st.update_progress.write().unwrap();
            p.active = false;
            p.phase = "error".to_string();
            p.error = e.to_string();
            p.detail = e.to_string();
            return;
        }
        tokio::time::sleep(Duration::from_millis(650)).await;
        notify_native_ui(NativeUiCommand::QuitForUpdate);
        st.shutdown_notify.notify_one();
        tokio::time::sleep(Duration::from_millis(650)).await;
        std::process::exit(0);
    });

    Json(json!({
        "ok": true,
        "started": true,
        "version": target_ver,
        "message": state.t("srv.upd.installed", &[("ver", target_ver)]),
        "progress": state.update_progress.read().unwrap().clone(),
    }))
    .into_response()
}

fn find_free_port(start: u16) -> u16 {
    for p in start..=start.saturating_add(50) {
        if std::net::TcpListener::bind(("127.0.0.1", p)).is_ok() {
            return p;
        }
    }
    start
}

fn resolve_rebound_exe_from(current: &Path, extra_dirs: &[PathBuf]) -> std::result::Result<PathBuf, String> {
    let cleaned = PathBuf::from(crate::config::display_path(current));
    if cleaned.is_file() {
        return Ok(cleaned);
    }
    #[cfg(target_os = "windows")]
    let names = ["rebound-mcp.exe", "rebound-mcp-windows-x64.exe", "easy-mcp.exe"];
    #[cfg(not(target_os = "windows"))]
    let names = ["rebound-mcp", "easy-mcp"];

    let mut search_dirs: Vec<PathBuf> = Vec::new();
    if let Some(parent) = cleaned.parent() {
        search_dirs.push(parent.to_path_buf());
    }
    for d in extra_dirs {
        if !search_dirs.iter().any(|x| x == d) {
            search_dirs.push(d.clone());
        }
    }
    for dir in &search_dirs {
        for name in names {
            let cand = dir.join(name);
            if cand.is_file() {
                return Ok(PathBuf::from(crate::config::display_path(&cand)));
            }
        }
    }
    Err(format!(
        "Executable not found at {} (it may have been moved or renamed while rebound-mcp was running). Close rebound-mcp and relaunch it from its new location.",
        cleaned.display()
    ))
}

fn resolve_rebound_exe() -> std::result::Result<PathBuf, String> {
    let exe_raw = std::env::current_exe().map_err(|_| "failed to locate executable".to_string())?;
    let mut extra = vec![easy_mcp_home()];
    if let Ok(cwd) = std::env::current_dir() {
        extra.push(cwd);
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            extra.push(dir);
        }
    }
    resolve_rebound_exe_from(&exe_raw, &extra)
}

fn spawn_permanent_child(inst: &PermanentInstance) -> std::result::Result<std::process::Child, String> {
    let exe = resolve_rebound_exe()?;
    let tunnel_mode = effective_tunnel_mode_for_folder(&inst.folder);
    let mut args = vec![
        "serve".to_string(),
        "--port".to_string(),
        inst.port.to_string(),
        "--token".to_string(),
        inst.token.clone(),
        "--path-slug".to_string(),
        inst.slug.clone(),
        "--no-open".to_string(),
    ];
    match tunnel_mode.as_str() {
        "none" => args.push("--no-tunnel".to_string()),
        "cloudflare" => args.push("--cloudflare".to_string()),
        _ => args.push("--funnel".to_string()),
    }
    args.push("--".to_string());
    args.push(inst.folder.clone());

    let log_path = crate::debug_log::serve_log_path(inst.port);
    if let Some(parent) = log_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let stderr_stdio = fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(&log_path)
        .map(Stdio::from)
        .unwrap_or_else(|_| Stdio::null());

    let mut cmd = std::process::Command::new(&exe);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr_stdio);
    if crate::config::is_custom_data_dir() {
        cmd.env("REBOUND_MCP_HOME", easy_mcp_home());
    }
    if crate::debug_log::is_debug_enabled() {
        cmd.env("REBOUND_MCP_DEBUG", "1");
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    crate::debug_log::info(
        "spawn",
        format!(
            "spawning {} serve port={} slug={} tunnel={} folder={}",
            exe.display(),
            inst.port,
            inst.slug,
            tunnel_mode,
            inst.folder
        ),
    );
    cmd.spawn().map_err(|e| {
        let msg = format!("spawn failed ({}): {e}", exe.display());
        crate::debug_log::error("spawn", &msg);
        msg
    })
}

/// Ensures `port` is free before spawning a permanent MCP server:
/// - If an orphaned easy-mcp / rebound-mcp process is holding it without an admin file, cleans it up.
/// - If another program owns the port, refuses safely with an explicit error.
async fn ensure_port_ready_for_start(state: &UiState, port: u16) -> std::result::Result<(), String> {
    if let Some(pid) = crate::platform::listening_pid(port) {
        if crate::platform::is_rebound_mcp_process(pid) {
            append_supervisor_log(&format!(
                "Cleaning up orphaned rebound-mcp instance on port {port} (pid {pid}) before restart"
            ));
            let _ = tokio::task::spawn_blocking(move || crate::platform::kill_process_tree(pid)).await;
            let _ = fs::remove_file(crate::config::admin_file(port));
            for _ in 0..30 {
                if crate::platform::listening_pid(port).is_none()
                    && std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
                {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(80)).await;
            }
            return Err(state.t("srv.err.port_still_busy", &[("port", port.to_string())]));
        }
        return Err(state.t(
            "srv.err.port_in_use",
            &[("port", port.to_string()), ("pid", pid.to_string())],
        ));
    }
    if std::net::TcpListener::bind(("127.0.0.1", port)).is_err() {
        return Err(state.t("srv.err.port_still_busy", &[("port", port.to_string())]));
    }
    Ok(())
}

async fn start_permanent_instance(
    state: &UiState,
    inst: &PermanentInstance,
) -> std::result::Result<(), String> {
    state.invalidate_instances_cache();
    if state.list_instances().iter().any(|r| r.port == inst.port) {
        return Ok(());
    }
    ensure_port_ready_for_start(state, inst.port).await?;
    let mut child = spawn_permanent_child(inst).map_err(|e| {
        state.t(
            "srv.err.perm_start_failed",
            &[
                ("slug", inst.slug.clone()),
                ("port", inst.port.to_string()),
                ("err", e),
            ],
        )
    })?;
    let child_pid = child.id();
    let adm_path = crate::config::admin_file(inst.port);
    for _ in 0..45 {
        if let Ok(Some(status)) = child.try_wait() {
            let stderr_detail = crate::debug_log::read_serve_log_tail(inst.port, 6);
            let err_str = if stderr_detail.is_empty() {
                status.to_string()
            } else {
                format!("{status} — {stderr_detail}")
            };
            crate::debug_log::error(
                "start_perm",
                format!("instance {} (port {}) exited early: {}", inst.slug, inst.port, err_str),
            );
            return Err(state.t(
                "srv.err.perm_start_failed",
                &[
                    ("slug", inst.slug.clone()),
                    ("port", inst.port.to_string()),
                    ("err", err_str),
                ],
            ));
        }
        if adm_path.is_file()
            && (crate::platform::listening_pid(inst.port).is_some()
                || std::net::TcpStream::connect(("127.0.0.1", inst.port)).is_ok())
        {
            state.invalidate_instances_cache();
            state.mark_perm_started(inst.port);
            schedule_funnel_refresh(state);
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    if is_process_alive(child_pid) {
        state.invalidate_instances_cache();
        state.mark_perm_started(inst.port);
        schedule_funnel_refresh(state);
        Ok(())
    } else {
        let stderr_detail = crate::debug_log::read_serve_log_tail(inst.port, 6);
        let err_str = if stderr_detail.is_empty() {
            "process exited before listening".to_string()
        } else {
            format!("process exited before listening — {stderr_detail}")
        };
        crate::debug_log::error(
            "start_perm",
            format!("instance {} (port {}) died: {}", inst.slug, inst.port, err_str),
        );
        Err(state.t(
            "srv.err.perm_start_failed",
            &[
                ("slug", inst.slug.clone()),
                ("port", inst.port.to_string()),
                ("err", err_str),
            ],
        ))
    }
}

async fn stop_permanent_by_port(state: &UiState, port: u16, slug: &str) -> bool {
    state.clear_perm_started(port);
    state.invalidate_instances_cache();
    let mut stopped = false;
    if state.list_instances().iter().any(|r| r.port == port) {
        if state.call_mcp_admin("shutdown", Some(json!({})), port).await.is_ok() {
            stopped = true;
        }
    } else if let Some(pid) = crate::platform::listening_pid(port) {
        if crate::platform::is_rebound_mcp_process(pid) {
            append_supervisor_log(&format!(
                "Stopping orphaned rebound-mcp instance on port {port} (pid {pid})"
            ));
            let _ = tokio::task::spawn_blocking(move || crate::platform::kill_process_tree(pid)).await;
            let _ = fs::remove_file(crate::config::admin_file(port));
            stopped = true;
        }
    }
    state.invalidate_instances_cache();
    let slug_owned = slug.to_string();
    let _ = tokio::task::spawn_blocking(move || remove_funnel_path(&slug_owned)).await;
    stopped
}

fn build_permanentes_json(state: &UiState, running: &[AdminRecord]) -> Vec<Value> {
    let host = state.funnel_host.read().unwrap().clone();
    let routes = state.funnel_routes.read().unwrap().clone();
    let repair_failures = state.funnel_repair_failures.read().unwrap().clone();
    let now = Instant::now();
    let started_snapshot: HashMap<u16, Instant> = {
        let mut map = state.perm_started_at.lock().unwrap();
        map.retain(|_, t| is_in_tunnel_grace(Some(*t), now));
        map.clone()
    };
    let global_cfg = load_config();
    load_permanent_instances()
        .into_iter()
        .map(|inst| {
            let actif = running.iter().any(|r| r.port == inst.port);
            let in_grace = is_in_tunnel_grace(started_snapshot.get(&inst.port).copied(), now);
            let tunnel_mode = effective_tunnel_mode_for_folder(&inst.folder);
            let (tunnel_ok, tunnel_repairing, link_ready, apercu) = if tunnel_mode == "none" {
                (
                    true,
                    false,
                    actif,
                    format!("http://127.0.0.1:{}/mcp/•••", inst.port),
                )
            } else if tunnel_mode == "cloudflare" {
                (
                    true,
                    false,
                    actif,
                    format!("/{}/mcp/••• (Cloudflare)", inst.slug),
                )
            } else {
                let route_live = has_funnel_route(&routes, inst.port, &inst.slug);
                let ok = !actif || route_live || in_grace;
                let failures = repair_failures.get(&inst.id).copied().unwrap_or(0);
                let repairing = actif && !route_live && !in_grace && failures < 2;
                let preview = if host.is_empty() {
                    format!("/{}/mcp/•••", inst.slug)
                } else {
                    format!("https://{host}/{}/mcp/•••", inst.slug)
                };
                (ok, repairing, actif && route_live, preview)
            };
            let ov = crate::config::load_project_overrides_from(&global_cfg, Path::new(&inst.folder));
            let ov_count = crate::config::count_project_overrides(&ov);
            let ov_badges = crate::config::project_override_badges(&ov);
            let git_branch = read_git_branch(Path::new(&inst.folder));
            json!({
                "id": inst.id,
                "slug": inst.slug,
                "dossier": inst.folder,
                "port": inst.port,
                "autostart": inst.autostart,
                "actif": actif,
                "tunnelMode": tunnel_mode,
                "tunnelOk": tunnel_ok,
                "tunnelRepairing": tunnel_repairing,
                "linkReady": link_ready,
                "lienApercu": apercu,
                "overrideCount": ov_count,
                "overrideBadges": ov_badges,
                "gitBranch": git_branch,
            })
        })
        .collect()
}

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
    state.set_ui_pref("theme", json!(id));
    Json(json!({ "ok": true })).into_response()
}

fn handle_ui_lang(state: &UiState, body: &Bytes) -> Response {
    let b: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let lang = b.get("langue").and_then(|v| v.as_str()).unwrap_or("");
    if lang != "fr" && lang != "en" {
        return (StatusCode::BAD_REQUEST, Json(json!({ "erreur": "unknown language" }))).into_response();
    }
    state.set_ui_pref("langue", json!(lang));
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
mod tests {
    use super::*;

    #[test]
    fn split_cli_args_handles_quotes_and_windows_paths() {
        assert_eq!(
            split_cli_args(r#"-y blender-mcp --dir "C:\My Projects\demo" 'a b'"#),
            vec!["-y", "blender-mcp", "--dir", r"C:\My Projects\demo", "a b"]
        );
    }

    #[test]
    fn filter_ui_prefs_keeps_allowed_and_drops_unknown() {
        let mut raw = Map::new();
        raw.insert("studioMulti".into(), json!(true));
        raw.insert("studioMultiLayout".into(), json!("cols"));
        raw.insert("studioMultiActiveOnly".into(), json!(true));
        raw.insert("activeTab".into(), json!("studio"));
        raw.insert("selectedPort".into(), json!(9494));
        raw.insert("treeWidth".into(), Value::Null);
        raw.insert("callsFilter".into(), json!("errors"));
        raw.insert("unknownKey".into(), json!("nope"));
        raw.insert("theme".into(), json!("injected"));

        let out = filter_ui_prefs(raw);
        assert_eq!(out.get("studioMulti"), Some(&json!(true)));
        assert_eq!(out.get("studioMultiLayout"), Some(&json!("cols")));
        assert_eq!(out.get("studioMultiActiveOnly"), Some(&json!(true)));
        assert_eq!(out.get("activeTab"), Some(&json!("studio")));
        assert_eq!(out.get("selectedPort"), Some(&json!(9494)));
        assert_eq!(out.get("treeWidth"), Some(&Value::Null));
        assert_eq!(out.get("callsFilter"), Some(&json!("errors")));
        assert!(!out.contains_key("unknownKey"));
        assert!(!out.contains_key("theme"));

        let mut onb = Map::new();
        onb.insert("onboardingDone".into(), json!(true));
        onb.insert("settingsView".into(), json!("essential"));
        onb.insert("projectsSort".into(), json!("nom-asc"));
        let out2 = filter_ui_prefs(onb);
        assert_eq!(out2.get("onboardingDone"), Some(&json!(true)));
        assert_eq!(out2.get("settingsView"), Some(&json!("essential")));
        assert_eq!(out2.get("projectsSort"), Some(&json!("nom-asc")));
    }

    #[test]
    fn funnel_repair_tracker_exponential_backoff_and_reset() {
        let mut tracker = FunnelRepairTracker::default();
        let t0 = Instant::now();

        assert!(tracker.should_attempt("inst-1", t0));

        // 1st failure -> 30s
        let w1 = tracker.record_failure("inst-1", t0);
        assert_eq!(w1, Duration::from_secs(30));
        assert!(!tracker.should_attempt("inst-1", t0 + Duration::from_secs(29)));
        assert!(tracker.should_attempt("inst-1", t0 + Duration::from_secs(30)));

        // 2nd failure -> 60s, 3rd -> 120s, 4th -> 240s, 5th -> 480s, 6th+ -> capped at 600s
        assert_eq!(tracker.record_failure("inst-1", t0), Duration::from_secs(60));
        assert_eq!(tracker.record_failure("inst-1", t0), Duration::from_secs(120));
        assert_eq!(tracker.record_failure("inst-1", t0), Duration::from_secs(240));
        assert_eq!(tracker.record_failure("inst-1", t0), Duration::from_secs(480));
        assert_eq!(tracker.record_failure("inst-1", t0), Duration::from_secs(600));
        assert_eq!(tracker.record_failure("inst-1", t0), Duration::from_secs(600));

        // Reset restores immediate retry
        tracker.reset("inst-1");
        assert!(tracker.should_attempt("inst-1", t0));

        // retain_active prunes stopped instances
        tracker.record_failure("inst-1", t0);
        tracker.record_failure("inst-2", t0);
        let active: std::collections::HashSet<String> = ["inst-2".to_string()].into_iter().collect();
        tracker.retain_active(&active);
        assert!(tracker.should_attempt("inst-1", t0));
        assert!(!tracker.should_attempt("inst-2", t0));
    }

    #[test]
    fn has_funnel_route_matches_exact_port_and_slug() {
        let routes = vec![(443, "/easy-mcp".to_string(), 9494)];
        assert!(has_funnel_route(&routes, 9494, "easy-mcp"));
        assert!(!has_funnel_route(&routes, 9495, "easy-mcp"));
        assert!(!has_funnel_route(&routes, 9494, "other"));
    }

    #[test]
    fn tunnel_grace_period_covers_startup_window_and_expires() {
        let t0 = Instant::now();
        assert!(!is_in_tunnel_grace(None, t0));
        assert!(is_in_tunnel_grace(Some(t0), t0));
        assert!(is_in_tunnel_grace(
            Some(t0),
            t0 + Duration::from_secs(PERM_TUNNEL_GRACE_SECS - 1)
        ));
        assert!(!is_in_tunnel_grace(
            Some(t0),
            t0 + Duration::from_secs(PERM_TUNNEL_GRACE_SECS)
        ));
    }

    #[test]
    fn native_ui_handler_dispatches_and_clears() {
        clear_native_ui_handler();
        assert!(!notify_native_ui(NativeUiCommand::SyncTray));

        let received = Arc::new(Mutex::new(Vec::new()));
        let rec_clone = received.clone();
        set_native_ui_handler(move |cmd| {
            rec_clone.lock().unwrap().push(cmd);
        });

        assert!(notify_native_ui(NativeUiCommand::ShowWindow));
        assert!(notify_native_ui(NativeUiCommand::SyncTray));
        assert!(notify_native_ui(NativeUiCommand::RefreshLang));
        assert!(notify_native_ui(NativeUiCommand::QuitForUpdate));
        assert!(notify_native_ui(NativeUiCommand::NotifyAttention {
            title: "t".into(),
            body: "b".into(),
            critical: true,
        }));

        assert_eq!(
            *received.lock().unwrap(),
            vec![
                NativeUiCommand::ShowWindow,
                NativeUiCommand::SyncTray,
                NativeUiCommand::RefreshLang,
                NativeUiCommand::QuitForUpdate,
                NativeUiCommand::NotifyAttention {
                    title: "t".into(),
                    body: "b".into(),
                    critical: true,
                },
            ]
        );

        clear_native_ui_handler();
        assert!(!notify_native_ui(NativeUiCommand::ShowWindow));
    }

    #[test]
    fn read_git_branch_handles_branch_detached_and_worktree() {
        let tmp = std::env::temp_dir().join(format!("rebound-git-branch-{}", random_hex(6)));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join(".git")).unwrap();
        fs::write(tmp.join(".git").join("HEAD"), "ref: refs/heads/feature/qol\n").unwrap();
        assert_eq!(read_git_branch(&tmp).as_deref(), Some("feature/qol"));

        fs::write(tmp.join(".git").join("HEAD"), "0123456789abcdef0123456789abcdef01234567\n").unwrap();
        assert_eq!(read_git_branch(&tmp).as_deref(), Some("0123456"));

        let wt = tmp.join("worktree");
        let wt_git = tmp.join("wt-meta");
        fs::create_dir_all(&wt).unwrap();
        fs::create_dir_all(&wt_git).unwrap();
        fs::write(wt_git.join("HEAD"), "ref: refs/heads/durci\n").unwrap();
        fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_git.display())).unwrap();
        assert_eq!(read_git_branch(&wt).as_deref(), Some("durci"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn strip_sensitive_backup_fields_removes_tokens() {
        let mut m = Map::new();
        m.insert("token".into(), json!("secret-tok"));
        m.insert("adminToken".into(), json!("secret-adm"));
        m.insert("apiKey".into(), json!("secret-key"));
        m.insert("tunnel".into(), json!("funnel"));
        let mut ui_obj = Map::new();
        ui_obj.insert("readOnlyToken".into(), json!("secret-ro-token"));
        ui_obj.insert("trayIcon".into(), json!(true));
        m.insert("ui".into(), Value::Object(ui_obj));
        strip_sensitive_backup_fields(&mut m);
        assert!(!m.contains_key("token"));
        assert!(!m.contains_key("adminToken"));
        assert!(!m.contains_key("apiKey"));
        assert!(!m["ui"].as_object().unwrap().contains_key("readOnlyToken"));
        assert_eq!(m["ui"]["trayIcon"], json!(true));
        assert_eq!(m.get("tunnel").and_then(|v| v.as_str()), Some("funnel"));
    }

    #[test]
    fn split_comma_list_preserves_spaces_in_commands_and_paths() {
        let parsed = split_comma_list("git push --force, C:\\Program Files\\skills; rm -rf /tmp/x\nnpm run build");
        assert_eq!(
            parsed,
            vec![
                "git push --force",
                "C:\\Program Files\\skills",
                "rm -rf /tmp/x",
                "npm run build",
            ]
        );
    }

    #[test]
    fn allowed_host_and_cors_matching_rules() {
        let hosts = vec![
            "rebound.example.com".to_string(),
            "*.internal.lan".to_string(),
            "dash.local:9490".to_string(),
        ];
        assert!(is_allowed_ui_host("127.0.0.1:9490", 9490, "127.0.0.1", &[]));
        assert!(is_allowed_ui_host("localhost:9490", 9490, "127.0.0.1", &[]));
        assert!(!is_allowed_ui_host("evil.example", 9490, "127.0.0.1", &hosts));
        assert!(is_allowed_ui_host("rebound.example.com", 9490, "127.0.0.1", &hosts));
        assert!(is_allowed_ui_host("rebound.example.com:443", 9490, "127.0.0.1", &hosts));
        assert!(is_allowed_ui_host("dev.internal.lan:8080", 9490, "127.0.0.1", &hosts));
        assert!(is_allowed_ui_host("dash.local:9490", 9490, "127.0.0.1", &hosts));

        let cors = vec!["https://dash.example.com".to_string()];
        assert_eq!(
            cors_origin_for("https://dash.example.com", &cors).as_deref(),
            Some("https://dash.example.com")
        );
        assert_eq!(cors_origin_for("https://other.example", &cors), None);
        assert_eq!(cors_origin_for("https://any.site", &["*".to_string()]).as_deref(), Some("*"));
    }

    #[test]
    fn factory_reset_validation_requires_all_three_steps_and_keyword() {
        assert!(validate_factory_reset_payload(&json!({})).is_err());
        assert!(validate_factory_reset_payload(&json!({
            "confirmStep1": true,
            "confirmStep2": true,
            "confirmStep3": false,
            "confirmWord": "RESET"
        }))
        .is_err());
        assert!(validate_factory_reset_payload(&json!({
            "confirmStep1": true,
            "confirmStep2": true,
            "confirmStep3": true,
            "confirmWord": "wrong"
        }))
        .is_err());
        assert!(validate_factory_reset_payload(&json!({
            "confirmStep1": true,
            "confirmStep2": true,
            "confirmStep3": true,
            "confirmWord": "reset"
        }))
        .is_ok());
        assert!(validate_factory_reset_payload(&json!({
            "confirmStep1": true,
            "confirmStep2": true,
            "confirmStep3": true,
            "confirmWord": "R\u{00C9}INITIALISER"
        }))
        .is_ok());
    }

    #[test]
    fn resolve_rebound_exe_recovers_renamed_or_moved_binary() {
        let base = std::env::temp_dir().join(format!("rebound-exe-test-{}", crate::config::random_hex(6)));
        let _ = fs::create_dir_all(&base);
        let fallback_dir = base.join("alt");
        let _ = fs::create_dir_all(&fallback_dir);

        #[cfg(target_os = "windows")]
        let bin_name = "rebound-mcp.exe";
        #[cfg(not(target_os = "windows"))]
        let bin_name = "rebound-mcp";

        let missing = base.join("rebound-mcp-windows-x64.exe");
        let err = resolve_rebound_exe_from(&missing, &[]).unwrap_err();
        assert!(err.contains("moved or renamed"));

        let alt_bin = fallback_dir.join(bin_name);
        fs::write(&alt_bin, b"stub").unwrap();
        let found = resolve_rebound_exe_from(&missing, std::slice::from_ref(&fallback_dir)).unwrap();
        assert_eq!(found, PathBuf::from(crate::config::display_path(&alt_bin)));

        let _ = fs::remove_dir_all(&base);
    }
}
