use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::{Json, Router};
use chrono::Utc;
use serde_json::{json, Map, Value};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_stream::wrappers::UnboundedReceiverStream;
use tokio_stream::StreamExt;

use crate::config::{
    activity_file, add_recent_project, admin_file, captures_dir, display_path, load_or_create_token,
    random_hex, save_config_patch, slugify_folder, write_atomic, AdminRecord, APP_VERSION,
};
use crate::history::load_changes;
use crate::jobs::{bwrap_bin, wsl_bin, JobManager, SandboxSpec};
use crate::mcp::{handle_rpc, SessionHub, DEFAULT_PROTOCOL_VERSION};
use crate::preview::start_preview_server;
use crate::scene::{
    choose_preview_entry, image_mime_for_ext, list_project_files, list_recent_captures,
    pre_render_event, read_scene_file_window, resolve_capture_file, SceneLog,
    SCENE_FILE_DEFAULT_LIMIT, TREE_MAX,
};
use crate::security::{
    host_allowed, is_loopback_host, is_secret_rel_path, rel_of, resolve_read, safe_equal,
};
use crate::sessions_archive::{
    auto_checkpoint_session, delete_session_archive, import_session_archive, list_session_archives,
    load_session_archive, save_session_archive, update_session_archive_meta,
};
use crate::tools::{
    execute_tool, studio_exec_command, studio_exec_stdin, studio_file_op, studio_job_status,
    studio_write_file, tool_definitions, undo_change_with_scene, ToolContext,
};
use crate::tunnel::{start_tunnel, stop_tunnel, TunnelState};

pub struct ServerOptions {
    pub project: PathBuf,
    pub port: u16,
    pub token: Option<String>,
    pub rotate_token: bool,
    pub tunnel_mode: Option<String>,
    pub path_slug: Option<String>,
    pub read_only: bool,
    pub enable_shell: bool,
    pub skip_jail: bool,
    pub allow_private_network: bool,
    pub worktree_isolation: bool,
    pub sandbox_bwrap: bool,
    pub sandbox_wsl: Option<String>,
    pub sandbox_wsl_net: Option<String>,
    pub trust_mode: Option<String>,
}

#[derive(Clone, Copy)]
struct StartupFlags {
    read_only: bool,
    enable_shell: bool,
    skip_jail: bool,
    allow_private_network: bool,
    worktree_isolation: bool,
}

#[derive(Clone)]
struct AppState {
    port: u16,
    token: String,
    admin_secret: String,
    url_slug: Option<String>,
    started_at: Instant,
    started_iso: String,
    startup_flags: StartupFlags,
    tool_ctx: ToolContext,
    hub: Arc<Mutex<SessionHub>>,
    tunnel: Arc<Mutex<TunnelState>>,
    tunnel_refresh_lock: Arc<tokio::sync::Mutex<()>>,
    preview_port: Arc<RwLock<u16>>,
    preview_secret: String,
    recent_projects: Arc<RwLock<Vec<String>>>,
    shutting_down: Arc<AtomicBool>,
}

impl AppState {
    fn reload_effective_project_settings(&self, project_root: &std::path::Path) {
        let cfg = crate::config::effective_config_for_project(project_root);
        let mut disable_shell = !self.startup_flags.enable_shell
            && std::env::var("EASY_MCP_ENABLE_SHELL").ok().as_deref() != Some("1");
        let mut read_only = self.startup_flags.read_only
            || std::env::var("EASY_MCP_READ_ONLY").ok().as_deref() == Some("1");
        let mut skip_jail = self.startup_flags.skip_jail
            || std::env::var("EASY_MCP_SKIP_JAIL").ok().as_deref() == Some("1");
        let mut allow_private_network = self.startup_flags.allow_private_network
            || std::env::var("EASY_MCP_ALLOW_PRIVATE_NET").ok().as_deref() == Some("1");
        let mut worktree_isolation = self.startup_flags.worktree_isolation
            || std::env::var("EASY_MCP_WORKTREE_ISOLATION").ok().as_deref() == Some("1");

        if !self.startup_flags.enable_shell && std::env::var("EASY_MCP_ENABLE_SHELL").is_err() {
            if let Some(b) = cfg.get("disableShell").and_then(|v| v.as_bool()) {
                disable_shell = b;
            }
        }
        if !self.startup_flags.read_only && std::env::var("EASY_MCP_READ_ONLY").is_err() {
            if let Some(b) = cfg.get("readOnly").and_then(|v| v.as_bool()) {
                read_only = b;
            }
        }
        if !self.startup_flags.skip_jail && std::env::var("EASY_MCP_SKIP_JAIL").is_err() {
            if let Some(b) = cfg.get("skipJail").and_then(|v| v.as_bool()) {
                skip_jail = b;
            }
        }
        if !self.startup_flags.allow_private_network
            && std::env::var("EASY_MCP_ALLOW_PRIVATE_NET").is_err()
        {
            if let Some(b) = cfg.get("allowPrivateNetwork").and_then(|v| v.as_bool()) {
                allow_private_network = b;
            }
        }
        if !self.startup_flags.worktree_isolation
            && std::env::var("EASY_MCP_WORKTREE_ISOLATION").is_err()
        {
            worktree_isolation = crate::config::effective_worktree_isolation(&cfg);
        }
        if self.tool_ctx.sandbox.is_some() {
            disable_shell = false;
        }
        let budget_ms = std::env::var("EASY_MCP_BUDGET_MS")
            .ok()
            .and_then(|s| s.parse().ok())
            .or_else(|| cfg.get("budgetAppelMs").and_then(|v| v.as_u64()))
            .unwrap_or(15_000)
            .clamp(3_000, 60_000);

        *self.tool_ctx.read_only.write().unwrap() = read_only;
        *self.tool_ctx.disable_shell.write().unwrap() = disable_shell;
        *self.tool_ctx.skip_jail.write().unwrap() = skip_jail;
        *self.tool_ctx.allow_private_network.write().unwrap() = allow_private_network;
        *self.tool_ctx.auto_approve_override.write().unwrap() = None;
        *self.tool_ctx.budget_ms.write().unwrap() = budget_ms;
        self.tool_ctx.worktrees.lock().unwrap().enabled = worktree_isolation;
    }
    fn write_activity(&self) {
        let running = self.tool_ctx.jobs.lock().unwrap().running_count();
        let last_call = self.hub.lock().unwrap().last_call_at.clone();
        let data = json!({
            "pid": std::process::id(),
            "dernierAppel": last_call,
            "tachesEnCours": running,
            "ecritLe": Utc::now().to_rfc3339(),
        });
        if let Ok(bytes) = serde_json::to_vec(&data) {
            let _ = write_atomic(&activity_file(self.port), &bytes, false);
        }
    }

    fn write_admin_file(&self) {
        let rec = AdminRecord {
            pid: std::process::id(),
            port: self.port,
            admin: self.admin_secret.clone(),
            project: display_path(&self.tool_ctx.project_root.read().unwrap()),
            sandbox: self.tool_ctx.sandbox.is_some(),
            started_at: self.started_iso.clone(),
        };
        if let Ok(bytes) = serde_json::to_vec(&rec) {
            let _ = write_atomic(&admin_file(self.port), &bytes, true);
        }
    }

    fn dashboard_data(&self, session_filter: &str) -> Value {
        let root = self.tool_ctx.project_root.read().unwrap().clone();
        let ro = *self.tool_ctx.read_only.read().unwrap();
        let ds = *self.tool_ctx.disable_shell.read().unwrap();
        let sj = *self.tool_ctx.skip_jail.read().unwrap();
        let apn = *self.tool_ctx.allow_private_network.read().unwrap();
        let tm = self.tool_ctx.active_trust_mode();
        let tools = tool_definitions(sj, self.tool_ctx.sandbox.is_some(), apn, &tm);
        let tools_hash = crate::tools::tools_list_hash(&tools);
        let tool_names: Vec<String> = tools
            .iter()
            .filter_map(|t| t["name"].as_str().map(|s| s.to_string()))
            .collect();
        let hub = self.hub.lock().unwrap();
        let recent_calls: Vec<_> = hub
            .recent_calls
            .iter()
            .filter(|c| session_filter.is_empty() || c.session_id == session_filter)
            .cloned()
            .collect();
        let now_utc = Utc::now();
        let active_calls: Vec<Value> = hub
            .active_calls
            .values()
            .filter(|c| session_filter.is_empty() || c.session_id == session_filter)
            .map(|c| {
                let elapsed_ms = chrono::DateTime::parse_from_rfc3339(&c.debut)
                    .map(|dt| (now_utc - dt.with_timezone(&Utc)).num_milliseconds().max(0) as u64)
                    .unwrap_or(0);
                let (s_label, s_title, s_disp) = hub
                    .session_display_info(&c.session_id)
                    .unwrap_or_default();
                let mut v = json!({
                    "id": c.id,
                    "tool": c.tool,
                    "cible": c.cible,
                    "debut": c.debut,
                    "ms": elapsed_ms,
                });
                if c.is_batch {
                    v["isBatch"] = json!(true);
                }
                if !c.session_id.is_empty() {
                    v["sessionId"] = json!(c.session_id);
                }
                if !s_label.is_empty() {
                    v["sessionLabel"] = json!(s_label);
                }
                if !s_title.is_empty() {
                    v["sessionTitle"] = json!(s_title);
                }
                if !s_disp.is_empty() {
                    v["sessionDisplay"] = json!(s_disp);
                }
                v
            })
            .collect();
        let sessions = hub.list_sessions();
        let sse_count = hub.sse_senders.len();
        let total_calls = hub.total_calls;
        let total_errors = hub.total_errors;
        drop(hub);

        let tun = self.tunnel.lock().unwrap();
        let pub_url = tun.public_url.clone();
        let tunnel_mode = tun.mode.clone();
        let tunnel_err = tun.error.clone();
        drop(tun);

        let mcp_url = if pub_url.is_empty() {
            Value::Null
        } else {
            json!(format!("{pub_url}/mcp/{}", self.token))
        };
        let sse_url = if pub_url.is_empty() {
            Value::Null
        } else {
            json!(format!("{pub_url}/sse/{}", self.token))
        };
        let local_mcp_url = format!("http://127.0.0.1:{}/mcp/{}", self.port, self.token);
        let local_sse_url = format!("http://127.0.0.1:{}/sse/{}", self.port, self.token);

        let changes: Vec<Value> = match load_changes(&root) {
            Ok(list) => list
                .into_iter()
                .rev()
                .filter(|c| session_filter.is_empty() || c.session_id == session_filter)
                .take(8)
                .map(|c| {
                    json!({
                        "id": c.id,
                        "ts": c.ts,
                        "summary": c.summary,
                        "undone": c.undone,
                        "sessionId": c.session_id,
                    })
                })
                .collect(),
            Err(e) => vec![json!({
                "id": 0,
                "ts": Utc::now().to_rfc3339(),
                "summary": e.to_string(),
                "undone": true
            })],
        };

        let jobs: Vec<Value> = self
            .tool_ctx
            .jobs
            .lock()
            .unwrap()
            .list_snapshots()
            .into_iter()
            .filter(|j| session_filter.is_empty() || j.session_id == session_filter)
            .map(|j| {
                let mut v = json!({
                    "id": j.id,
                    "command": j.command,
                    "status": j.status,
                    "startedAt": j.started_at,
                });
                if !j.session_id.is_empty() {
                    v["sessionId"] = json!(j.session_id);
                }
                v
            })
            .collect();

        let (wt_enabled, worktrees) = {
            let wt = self.tool_ctx.worktrees.lock().unwrap();
            (wt.enabled, wt.list_info(&root))
        };

        let eff_rules = crate::config::current_rules_for_project(&root);
        let auto_approve = self.tool_ctx.active_auto_approve_mode(&eff_rules);
        let plan_summary = self.tool_ctx.plans.lock().unwrap().summary_json();
        let pending_attachments = self
            .hub
            .lock()
            .unwrap()
            .list_existing_pending_attachments(&root, &crate::config::captures_dir());
        let pending_access: Vec<Value> = self
            .tool_ctx
            .access
            .lock()
            .unwrap()
            .requests
            .iter()
            .filter(|r| {
                r.status == "pending"
                    && (session_filter.is_empty() || r.session_id == session_filter)
            })
            .map(|r| {
                json!({
                    "id": r.id,
                    "kind": r.kind,
                    "target": r.target,
                    "reason": r.reason,
                    "sessionId": r.session_id,
                })
            })
            .collect();

        json!({
            "status": "online",
            "version": APP_VERSION,
            "port": self.port,
            "sandbox": self.tool_ctx.sandbox.is_some(),
            "sandboxEngine": self.tool_ctx.sandbox.as_ref().map(|s| s.engine_name()),
            "worktreeIsolation": wt_enabled,
            "worktrees": worktrees,
            "project": display_path(&root),
            "recentProjects": *self.recent_projects.read().unwrap(),
            "readOnly": ro,
            "disableShell": ds,
            "skipJail": sj,
            "allowPrivateNetwork": apn,
            "autoApproveRequests": auto_approve,
            "budgetAppelMs": self.tool_ctx.current_budget_ms(),
            "trustMode": tm,
            "toolsHash": tools_hash,
            "toolsCount": tools.len(),
            "toolNames": tool_names,
            "sseSessions": sse_count,
            "sessions": sessions,
            "uptimeSec": self.started_at.elapsed().as_secs(),
            "startedAt": self.started_iso,
            "totalCalls": total_calls,
            "totalErrors": total_errors,
            "jobs": jobs,
            "plan": plan_summary,
            "pendingAccessRequests": pending_access,
            "pendingAttachments": pending_attachments,
            "publicUrl": if pub_url.is_empty() { Value::Null } else { json!(pub_url) },
            "tunnelMode": tunnel_mode,
            "tunnelError": if tunnel_err.is_empty() { Value::Null } else { json!(tunnel_err) },
            "mcpUrl": mcp_url,
            "sseUrl": sse_url,
            "localMcpUrl": local_mcp_url,
            "localSseUrl": local_sse_url,
            "dashboardUrl": format!("http://127.0.0.1:{}/", self.port),
            "recentCalls": recent_calls,
            "activeCalls": active_calls,
            "changes": changes,
        })
    }
}

pub async fn run_mcp_server(opts: ServerOptions) -> Result<()> {
    crate::debug_log::info(
        "serve",
        format!(
            "starting MCP server port={} project={} tunnel={:?}",
            opts.port,
            opts.project.display(),
            opts.tunnel_mode
        ),
    );
    if !opts.project.is_dir() && !opts.skip_jail {
        let msg = format!("Project folder does not exist: {}", opts.project.display());
        crate::debug_log::error("serve", &msg);
        bail!("{msg}");
    }
    let project_canon = fs::canonicalize(&opts.project).unwrap_or(opts.project);
    let token = load_or_create_token(opts.token.as_deref(), opts.rotate_token);
    let admin_secret = random_hex(32);

    let cfg = crate::config::effective_config_for_project(&project_canon);
    let env_engine = std::env::var("EASY_MCP_SANDBOX_ENGINE")
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let env_sandbox = std::env::var("EASY_MCP_SANDBOX")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let validate_sb_name = |label: &str, name: &str| -> Result<()> {
        let valid = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'));
        if !valid {
            bail!("Invalid {label}: {name}");
        }
        Ok(())
    };

    let cli_wsl = opts
        .sandbox_wsl
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let sandbox: Option<SandboxSpec> = if opts.sandbox_bwrap || env_engine.as_deref() == Some("bwrap") {
        let net_raw = opts
            .sandbox_wsl_net
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .or_else(|| {
                std::env::var("EASY_MCP_SANDBOX_WSL_NET")
                    .ok()
                    .map(|s| s.trim().to_ascii_lowercase())
            })
            .unwrap_or_else(|| "none".to_string());
        if !matches!(net_raw.as_str(), "none" | "shared") {
            bail!("Invalid sandbox network value '{net_raw}' (expected 'none' or 'shared')");
        }
        let tools_dir = std::env::var("EASY_MCP_SANDBOX_TOOLS_DIR")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        Some(SandboxSpec::LinuxBwrap {
            bwrap_bin: bwrap_bin(),
            unshare_net: net_raw != "shared",
            tools_dir,
        })
    } else if let Some(distro) = cli_wsl {
        validate_sb_name("--sandbox-wsl distro name", &distro)?;
        let net_raw = opts
            .sandbox_wsl_net
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .or_else(|| {
                std::env::var("EASY_MCP_SANDBOX_WSL_NET")
                    .ok()
                    .map(|s| s.trim().to_ascii_lowercase())
            })
            .unwrap_or_else(|| "none".to_string());
        if !matches!(net_raw.as_str(), "none" | "shared") {
            bail!("Invalid --sandbox-wsl-net value '{net_raw}' (expected 'none' or 'shared')");
        }
        let tools_dir = std::env::var("EASY_MCP_SANDBOX_TOOLS_DIR")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        Some(SandboxSpec::WslBwrap {
            distro,
            wsl_bin: wsl_bin(),
            unshare_net: net_raw != "shared",
            tools_dir,
        })
    } else if env_engine.as_deref() == Some("wsl-bwrap") {
        let distro = env_sandbox.ok_or_else(|| {
            anyhow::anyhow!("EASY_MCP_SANDBOX_ENGINE=wsl-bwrap requires EASY_MCP_SANDBOX=<distro>")
        })?;
        validate_sb_name("EASY_MCP_SANDBOX WSL distro name", &distro)?;
        let net_raw = opts
            .sandbox_wsl_net
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .or_else(|| {
                std::env::var("EASY_MCP_SANDBOX_WSL_NET")
                    .ok()
                    .map(|s| s.trim().to_ascii_lowercase())
            })
            .unwrap_or_else(|| "none".to_string());
        if !matches!(net_raw.as_str(), "none" | "shared") {
            bail!("Invalid EASY_MCP_SANDBOX_WSL_NET value '{net_raw}' (expected 'none' or 'shared')");
        }
        let tools_dir = std::env::var("EASY_MCP_SANDBOX_TOOLS_DIR")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        Some(SandboxSpec::WslBwrap {
            distro,
            wsl_bin: wsl_bin(),
            unshare_net: net_raw != "shared",
            tools_dir,
        })
    } else if let Some(eng) = env_engine
        .as_deref()
        .filter(|e| !matches!(*e, "docker" | "podman" | "nerdctl" | "custom"))
    {
        bail!(
            "Invalid EASY_MCP_SANDBOX_ENGINE '{eng}' (expected 'docker', 'podman', 'nerdctl', 'custom', 'bwrap', or 'wsl-bwrap')"
        );
    } else if let Some(container) = env_sandbox {
        validate_sb_name("EASY_MCP_SANDBOX container name", &container)?;
        let engine = env_engine.unwrap_or_else(|| "docker".to_string());
        let env_cli = std::env::var("EASY_MCP_CONTAINER_CLI")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let cli_bin = match env_cli {
            Some(c) => c,
            None => crate::sandbox::resolve_container_cli(&engine, "")
                .unwrap_or_else(|_| engine.clone()),
        };
        Some(SandboxSpec::Container {
            engine,
            container,
            cli_bin,
        })
    } else {
        None
    };
    let sandbox_dir =
        std::env::var("EASY_MCP_SANDBOX_DIR").unwrap_or_else(|_| "/travail".to_string());

    let mut disable_shell = !opts.enable_shell && std::env::var("EASY_MCP_ENABLE_SHELL").ok().as_deref() != Some("1");
    let mut read_only = opts.read_only || std::env::var("EASY_MCP_READ_ONLY").ok().as_deref() == Some("1");
    let mut skip_jail = opts.skip_jail || std::env::var("EASY_MCP_SKIP_JAIL").ok().as_deref() == Some("1");
    let mut allow_private_network = opts.allow_private_network || std::env::var("EASY_MCP_ALLOW_PRIVATE_NET").ok().as_deref() == Some("1");
    let mut worktree_isolation = opts.worktree_isolation
        || std::env::var("EASY_MCP_WORKTREE_ISOLATION").ok().as_deref() == Some("1");
    if !opts.worktree_isolation && std::env::var("EASY_MCP_WORKTREE_ISOLATION").is_err() {
        worktree_isolation = crate::config::effective_worktree_isolation(&cfg);
    }
    if !opts.enable_shell && std::env::var("EASY_MCP_ENABLE_SHELL").is_err() {
        if let Some(b) = cfg.get("disableShell").and_then(|v| v.as_bool()) {
            disable_shell = b;
        }
    }
    if !opts.read_only && std::env::var("EASY_MCP_READ_ONLY").is_err() {
        if let Some(b) = cfg.get("readOnly").and_then(|v| v.as_bool()) {
            read_only = b;
        }
    }
    if !opts.skip_jail && std::env::var("EASY_MCP_SKIP_JAIL").is_err() {
        if let Some(b) = cfg.get("skipJail").and_then(|v| v.as_bool()) {
            skip_jail = b;
        }
    }
    if !opts.allow_private_network && std::env::var("EASY_MCP_ALLOW_PRIVATE_NET").is_err() {
        if let Some(b) = cfg.get("allowPrivateNetwork").and_then(|v| v.as_bool()) {
            allow_private_network = b;
        }
    }
    if sandbox.is_some() {
        disable_shell = false;
    }

    let budget_ms = std::env::var("EASY_MCP_BUDGET_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .or_else(|| cfg.get("budgetAppelMs").and_then(|v| v.as_u64()))
        .unwrap_or(15_000);

    let tunnel_mode = opts
        .tunnel_mode
        .or_else(|| std::env::var("EASY_MCP_TUNNEL").ok())
        .or_else(|| cfg.get("tunnel").and_then(|v| v.as_str()).map(|s| s.to_string()))
        .filter(|m| matches!(m.as_str(), "cloudflare" | "funnel" | "none"))
        .unwrap_or_else(|| "cloudflare".to_string());

    let recents = add_recent_project(&project_canon.to_string_lossy());
    let project_arc = Arc::new(RwLock::new(project_canon.clone()));
    let preview_secret = random_hex(16);
    let preview_port = start_preview_server(project_arc.clone(), preview_secret.clone())
        .await
        .unwrap_or(0);

    let url_slug = opts
        .path_slug
        .or_else(|| std::env::var("EASY_MCP_PATH_SLUG").ok())
        .map(|s| s.trim().trim_matches('/').to_string())
        .filter(|s| !s.is_empty());

    let hub = Arc::new(Mutex::new(SessionHub::default()));
    let startup_flags = StartupFlags {
        read_only: opts.read_only,
        enable_shell: opts.enable_shell,
        skip_jail: opts.skip_jail,
        allow_private_network: opts.allow_private_network,
        worktree_isolation: opts.worktree_isolation,
    };
    let state = AppState {
        port: opts.port,
        token: token.clone(),
        admin_secret,
        url_slug: url_slug.clone(),
        started_at: Instant::now(),
        started_iso: Utc::now().to_rfc3339(),
        startup_flags,
        tool_ctx: ToolContext {
            project_root: project_arc,
            read_only: Arc::new(RwLock::new(read_only)),
            disable_shell: Arc::new(RwLock::new(disable_shell)),
            skip_jail: Arc::new(RwLock::new(skip_jail)),
            allow_private_network: Arc::new(RwLock::new(allow_private_network)),
            auto_approve_override: Arc::new(RwLock::new(None)),
            trust_mode_override: opts.trust_mode,
            sandbox,
            sandbox_dir,
            jobs: Arc::new(Mutex::new(JobManager::default())),
            scene: Arc::new(Mutex::new(SceneLog::load_for_project(&project_canon))),
            access: Arc::new(Mutex::new(crate::tools::AccessStore::default())),
            hub: Arc::clone(&hub),
            idempotency: Arc::new(Mutex::new(crate::harness::IdempotencyStore::default())),
            plans: Arc::new(Mutex::new(crate::harness::PlanStore::load_for_project(
                &project_canon,
            ))),
            mcp_hub: Arc::new(crate::mcp_hub::ExternalMcpHub::default()),
            lsp: Arc::new(crate::lsp::LspHub::default()),
            worktrees: Arc::new(Mutex::new(crate::worktree::WorktreeManager::new(
                worktree_isolation,
            ))),
            write_lock: Arc::new(Mutex::new(())),
            git_lock: Arc::new(Mutex::new(())),
            budget_ms: Arc::new(RwLock::new(budget_ms.clamp(3_000, 60_000))),
        },
        hub,
        tunnel: Arc::new(Mutex::new(TunnelState {
            mode: tunnel_mode.clone(),
            public_url: std::env::var("EASY_MCP_PUBLIC_URL")
                .unwrap_or_default()
                .trim_end_matches('/')
                .to_string(),
            error: String::new(),
            child: None,
            funnel_port: None,
            funnel_path: None,
            generation: 0,
        })),
        tunnel_refresh_lock: Arc::new(tokio::sync::Mutex::new(())),
        preview_port: Arc::new(RwLock::new(preview_port)),
        preview_secret,
        recent_projects: Arc::new(RwLock::new(recents)),
        shutting_down: Arc::new(AtomicBool::new(false)),
    };

    let listener = TcpListener::bind(("127.0.0.1", opts.port))
        .await
        .map_err(|e| {
            let msg = format!(
                "Port {} is already in use ({e}) — stop the old instance or pass --port <n>",
                opts.port
            );
            crate::debug_log::error("serve", &msg);
            anyhow::anyhow!(msg)
        })?;

    println!(
        "rebound-mcp (Rust) listening on http://127.0.0.1:{} — project: {}",
        opts.port,
        project_canon.display()
    );
    state.write_activity();
    state.write_admin_file();

    // Background heartbeat: self-heal missing admin-<port>.json while alive, refresh activity when jobs run,
    // and recover dead/stale tunnels after network changes.
    {
        let st = state.clone();
        tokio::spawn(async move {
            let mut ticks = 0u64;
            let mut last_net = crate::platform::network_fingerprint();
            let mut last_heal: Option<Instant> = None;
            loop {
                tokio::time::sleep(Duration::from_secs(10)).await;
                if st.shutting_down.load(Ordering::SeqCst) {
                    break;
                }
                if !admin_file(st.port).is_file() {
                    st.write_admin_file();
                }
                ticks = ticks.wrapping_add(1);
                if ticks % 6 == 0 && st.tool_ctx.jobs.lock().unwrap().running_count() > 0 {
                    st.write_activity();
                }

                let cur_net = crate::platform::network_fingerprint();
                let net_changed = cur_net != last_net;
                if net_changed {
                    last_net = cur_net.clone();
                }
                if !cur_net.0 {
                    continue;
                }

                let (tun_mode, tun_url_empty, cf_dead) = {
                    let mut g = st.tunnel.lock().unwrap();
                    let dead = g
                        .child
                        .as_mut()
                        .and_then(|c| c.try_wait().ok())
                        .is_some_and(|opt| opt.is_some());
                    (g.mode.clone(), g.public_url.is_empty(), dead)
                };

                // When the UI supervisor is active, it drives network-switch Cloudflare refreshes via /api/refresh-tunnel;
                // only self-restart from the serve heartbeat if cloudflared actually died or when running standalone.
                let ui_active = crate::config::ui_server_file().is_file();
                let cf_needs_heal = cf_dead || (net_changed && !ui_active);
                if tun_mode == "cloudflare"
                    && cf_needs_heal
                    && last_heal.is_none_or(|t| t.elapsed() >= Duration::from_secs(15))
                {
                    last_heal = Some(Instant::now());
                    if net_changed {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                    }
                    let _guard = st.tunnel_refresh_lock.lock().await;
                    stop_tunnel(&st.tunnel);
                    let proj = st.tool_ctx.project_root.read().unwrap().clone();
                    if let Err(e) = start_tunnel(
                        st.tunnel.clone(),
                        "cloudflare",
                        st.port,
                        st.token.clone(),
                        st.url_slug.clone(),
                        Some(&proj),
                    )
                    .await
                    {
                        st.tunnel.lock().unwrap().error = e.to_string();
                    }
                } else if tun_mode == "funnel"
                    && std::env::var("EASY_MCP_NO_TS_BOUNCE").is_err()
                    && !ui_active
                    && (net_changed || tun_url_empty)
                    && last_heal.is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
                {
                    last_heal = Some(Instant::now());
                    if net_changed {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                    }
                    let _guard = st.tunnel_refresh_lock.lock().await;
                    let proj = st.tool_ctx.project_root.read().unwrap().clone();
                    if let Err(e) = start_tunnel(
                        st.tunnel.clone(),
                        "funnel",
                        st.port,
                        st.token.clone(),
                        st.url_slug.clone(),
                        Some(&proj),
                    )
                    .await
                    {
                        st.tunnel.lock().unwrap().error = e.to_string();
                    }
                }
            }
        });
    }

    // Start tunnel asynchronously
    {
        let tun = state.tunnel.clone();
        let mode = tunnel_mode.clone();
        let p = opts.port;
        let tok = token.clone();
        let slug = url_slug.clone();
        let proj_for_tun = project_canon.clone();
        tokio::spawn(async move {
            if let Err(e) = start_tunnel(tun.clone(), &mode, p, tok, slug, Some(&proj_for_tun)).await {
                tun.lock().unwrap().error = e.to_string();
            }
        });
    }

    let app = Router::new()
        .fallback(any(dispatch_request))
        .layer(axum::extract::DefaultBodyLimit::max(16 * 1024 * 1024))
        .with_state(state.clone());

    let shutdown_state = state.clone();
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            shutdown_state.shutting_down.store(true, Ordering::SeqCst);
            {
                let proj = shutdown_state.tool_ctx.project_root.read().unwrap().clone();
                let events: Vec<Value> = shutdown_state.tool_ctx.scene.lock().unwrap().events.iter().cloned().collect();
                let sessions = shutdown_state.hub.lock().unwrap().list_sessions();
                let label = display_path(&proj);
                let _ = auto_checkpoint_session(&proj, &label, &events, &sessions, "shutdown");
            }
            shutdown_state.tool_ctx.lsp.shutdown_all().await;
            let _ = shutdown_state.tool_ctx.worktrees.lock().unwrap().cleanup_all(false, false);
            stop_tunnel(&shutdown_state.tunnel);
            let _ = fs::remove_file(admin_file(shutdown_state.port));
        })
        .await?;

    state.shutting_down.store(true, Ordering::SeqCst);
    state.tool_ctx.lsp.shutdown_all().await;
    let _ = state.tool_ctx.worktrees.lock().unwrap().cleanup_all(false, false);
    stop_tunnel(&state.tunnel);
    let _ = fs::remove_file(admin_file(state.port));
    Ok(())
}

fn add_cors(headers: &mut HeaderMap) {
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, OPTIONS, DELETE, HEAD"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(
            "Content-Type, Accept, Authorization, Mcp-Session-Id, MCP-Protocol-Version, Last-Event-ID, x-easy-mcp-token, x-api-key, mcp-method, mcp-name, *",
        ),
    );
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("Mcp-Session-Id, MCP-Protocol-Version, *"),
    );
}

fn check_mcp_auth(
    state: &AppState,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
    path_token: Option<&str>,
) -> bool {
    let candidates = [
        path_token.map(|s| s.to_string()),
        headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer ").or_else(|| s.strip_prefix("bearer ")))
            .map(|s| s.trim().to_string()),
        headers
            .get("x-easy-mcp-token")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string()),
        headers
            .get("x-api-key")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string()),
        query.get("token").cloned(),
    ];

    for cand in candidates.into_iter().flatten() {
        if safe_equal(&cand, &state.token) {
            return true;
        }
        if let Some(sid) = query.get("sessionId") {
            let hub = state.hub.lock().unwrap();
            if let Some(expected) = hub.sse_tokens.get(sid) {
                if safe_equal(&cand, expected) {
                    return true;
                }
            }
        }
    }
    false
}

fn decode_path_token(raw: &str) -> Result<String, ()> {
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len()
                || !bytes[i + 1].is_ascii_hexdigit()
                || !bytes[i + 2].is_ascii_hexdigit()
            {
                return Err(());
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    percent_encoding::percent_decode_str(raw)
        .decode_utf8()
        .map(|c| c.into_owned())
        .map_err(|_| ())
}

async fn dispatch_request(
    State(state): State<AppState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    // 1. Parse path & optional /<slug>/mcp/<token> or /mcp/<token> or /sse/<token>
    let raw_path_full = uri.path();
    let raw_path = if let Some(ref slug) = state.url_slug {
        let prefix = format!("/{slug}");
        if let Some(rest) = raw_path_full.strip_prefix(&prefix) {
            if rest.is_empty() {
                "/"
            } else if rest.starts_with('/') {
                rest
            } else {
                raw_path_full
            }
        } else {
            raw_path_full
        }
    } else {
        raw_path_full
    };
    let mut path_token: Option<String> = None;
    let mut pathname = raw_path.to_string();
    let icon_route = crate::icon::public_icon_subpath(raw_path);

    if icon_route.is_none() {
        if let Some(rest) = raw_path.strip_prefix("/mcp/") {
            let trimmed = rest.trim_end_matches('/');
            if !trimmed.is_empty() && !trimmed.contains('/') {
                match decode_path_token(trimmed) {
                    Ok(decoded) => {
                        path_token = Some(decoded);
                        pathname = "/mcp".to_string();
                    }
                    Err(_) => return StatusCode::BAD_REQUEST.into_response(),
                }
            } else if trimmed.is_empty() {
                pathname = "/mcp".to_string();
            }
        } else if let Some(rest) = raw_path.strip_prefix("/sse/") {
            let trimmed = rest.trim_end_matches('/');
            if !trimmed.is_empty() && !trimmed.contains('/') {
                match decode_path_token(trimmed) {
                    Ok(decoded) => {
                        path_token = Some(decoded);
                        pathname = "/sse".to_string();
                    }
                    Err(_) => return StatusCode::BAD_REQUEST.into_response(),
                }
            } else if trimmed.is_empty() {
                pathname = "/sse".to_string();
            }
        }
    }

    // 2. Host & browser-to-localhost hardening
    if headers
        .get("access-control-request-private-network")
        .and_then(|v| v.to_str().ok())
        == Some("true")
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let pub_url = state.tunnel.lock().unwrap().public_url.clone();
    if !host_allowed(host, state.port, &pub_url) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let is_mcp_transport_path = matches!(pathname.as_str(), "/mcp" | "/sse" | "/messages");
    let is_extension_origin = headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(|o| {
            o.starts_with("chrome-extension://")
                || o.starts_with("moz-extension://")
                || o.starts_with("safari-web-extension://")
        })
        .unwrap_or(false);
    if is_loopback_host(host)
        && method != Method::GET
        && method != Method::HEAD
        && headers
            .get("sec-fetch-site")
            .and_then(|v| v.to_str().ok())
            == Some("cross-site")
        && !(is_mcp_transport_path && is_extension_origin)
    {
        return StatusCode::FORBIDDEN.into_response();
    }

    let is_cors_path = is_mcp_transport_path || icon_route.is_some() || pathname.starts_with("/.well-known/");
    if method == Method::OPTIONS {
        let mut resp = StatusCode::NO_CONTENT.into_response();
        if is_cors_path {
            add_cors(resp.headers_mut());
        }
        return resp;
    }

    // 2b. Public favicon & icon routes (root, /<slug>/..., and relative /mcp/.../favicon.ico)
    if (method == Method::GET || method == Method::HEAD) && icon_route.is_some() {
        let route = icon_route.unwrap_or("/favicon.ico");
        let root = state.tool_ctx.project_root.read().unwrap().clone();
        let ic = crate::icon::resolve_http_icon(&root, route);
        let payload = if method == Method::HEAD {
            Bytes::new()
        } else {
            Bytes::from(ic.bytes)
        };
        let mut resp = (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, ic.mime),
                (header::CACHE_CONTROL, "public, max-age=300"),
                (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
            ],
            payload,
        )
            .into_response();
        resp.headers_mut().insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        return resp;
    }

    // 3. Admin routes (local only, never via tunnel)
    let is_admin = pathname == "/" || pathname == "/dashboard" || pathname.starts_with("/api/");
    if is_admin {
        let forwarded = headers.contains_key("x-forwarded-for")
            || headers.contains_key("cf-connecting-ip")
            || headers.contains_key("x-forwarded-host");
        if forwarded || !is_loopback_host(host) {
            // Tunneled GET/HEAD on "/" (or "/<slug>/") returns a minimal HTML stub with <link rel="icon">
            // so web AI clients and favicon scrapers discover the server icon without exposing the admin UI.
            if pathname == "/" && (method == Method::GET || method == Method::HEAD) {
                let html = if method == Method::HEAD {
                    String::new()
                } else {
                    crate::icon::public_icon_discovery_html(state.url_slug.as_deref())
                };
                let mut resp = (
                    StatusCode::OK,
                    [
                        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                        (header::CACHE_CONTROL, "public, max-age=300"),
                    ],
                    html,
                )
                    .into_response();
                resp.headers_mut()
                    .insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
                resp.headers_mut().insert(
                    header::X_CONTENT_TYPE_OPTIONS,
                    HeaderValue::from_static("nosniff"),
                );
                resp.headers_mut().insert(
                    header::REFERRER_POLICY,
                    HeaderValue::from_static("no-referrer"),
                );
                return resp;
            }
            return (StatusCode::NOT_FOUND, Json(json!({ "error": "Not found" }))).into_response();
        }
        if pathname.starts_with("/api/") {
            let adm = headers
                .get("x-easy-mcp-admin")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if !safe_equal(adm, &state.admin_secret) {
                return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "Unauthorized" }))).into_response();
            }
        }
        return handle_admin(state, method, &pathname, &query, body).await;
    }

    // 4. Clean RFC 9728 404 for OAuth well-known discovery probes (no OAuth server here; URL token auth)
    if pathname.starts_with("/.well-known/") {
        let mut resp = (StatusCode::NOT_FOUND, Json(json!({ "error": "Not found" }))).into_response();
        add_cors(resp.headers_mut());
        return resp;
    }

    // 5. MCP routes (token-gated)
    if !check_mcp_auth(&state, &headers, &query, path_token.as_deref()) {
        let mut resp = (StatusCode::UNAUTHORIZED, Json(json!({ "error": "Unauthorized" }))).into_response();
        if is_cors_path {
            add_cors(resp.headers_mut());
        }
        return resp;
    }

    let mut resp = handle_mcp(state, method, &pathname, &headers, &query, body).await;
    if is_cors_path {
        add_cors(resp.headers_mut());
    }
    resp
}

async fn handle_admin(
    state: AppState,
    method: Method,
    pathname: &str,
    query: &HashMap<String, String>,
    body: Bytes,
) -> Response {
    let parse_body = || -> Value { serde_json::from_slice(&body).unwrap_or_else(|_| json!({})) };

    match (method, pathname) {
        (Method::GET, "/api/dashboard") => {
            let sess = query.get("session").map(|s| s.as_str()).unwrap_or("");
            Json(state.dashboard_data(sess)).into_response()
        }
        (Method::GET, "/api/status") => {
            let d = state.dashboard_data("");
            Json(json!({
                "status": d["status"],
                "project": d["project"],
                "toolsCount": d["toolsCount"],
                "sseSessions": d["sseSessions"],
                "uptimeSec": d["uptimeSec"],
            }))
            .into_response()
        }
        (Method::GET, "/api/scene") => {
            let depuis = query
                .get("depuis")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let want_tree = query.get("arbre").map(|s| s == "1").unwrap_or(false);
            let pre_render = query.get("pre").map(|s| s == "1").unwrap_or(false);
            let sess = query.get("session").map(|s| s.as_str()).unwrap_or("");

            let (seq, raw_events, lost) = {
                let sc = state.tool_ctx.scene.lock().unwrap();
                (sc.seq, sc.since(depuis, sess), sc.lost_since(depuis))
            };
            let events = if pre_render && !raw_events.is_empty() {
                tokio::task::spawn_blocking(move || {
                    raw_events
                        .iter()
                        .map(|e| pre_render_event(e, 40))
                        .collect::<Vec<_>>()
                })
                .await
                .unwrap_or_default()
            } else {
                raw_events
            };
            let sessions = state.hub.lock().unwrap().list_sessions();
            let pport = *state.preview_port.read().unwrap();
            let apercu = if pport > 0 {
                format!("http://127.0.0.1:{pport}/{}/", state.preview_secret)
            } else {
                String::new()
            };

            let mut out = Map::new();
            out.insert("seq".into(), json!(seq));
            out.insert("evenements".into(), json!(events));
            if lost > 0 {
                out.insert("perdus".into(), json!(lost));
            }
            out.insert("sessions".into(), json!(sessions));
            out.insert("apercu".into(), json!(apercu));
            out.insert("apercuErreur".into(), json!(""));
            out.insert(
                "skipJail".into(),
                json!(*state.tool_ctx.skip_jail.read().unwrap()),
            );
            let ro_keys: Vec<String> = {
                let ro = state.tool_ctx.current_read_only_folders();
                let mut ks: Vec<String> = ro.keys().cloned().collect();
                ks.sort();
                ks
            };
            out.insert("roFolders".into(), json!(ro_keys));
            let caps = list_recent_captures(&captures_dir(), 8);
            if !caps.is_empty() {
                out.insert("captures".into(), json!(caps));
            }

            if want_tree {
                let root = state.tool_ctx.project_root.read().unwrap().clone();
                let cached = state
                    .tool_ctx
                    .scene
                    .lock()
                    .unwrap()
                    .get_cached_tree(&root, crate::scene::TREE_CACHE_TTL);
                let (rels, is_cut, entree_apercu) = if let Some(hit) = cached {
                    hit
                } else {
                    let ro_folders = state.tool_ctx.current_read_only_folders();
                    let root_walk = root.clone();
                    let fresh = tokio::task::spawn_blocking(move || {
                        let (files, cut) = list_project_files(&root_walk, Duration::from_secs(2));
                        let total = files.len();
                        let rels: Vec<String> = files
                            .iter()
                            .map(|f| rel_of(&root_walk, &ro_folders, f))
                            .filter(|r| !is_secret_rel_path(r))
                            .take(TREE_MAX)
                            .collect();
                        let entree = choose_preview_entry(&rels);
                        (rels, total > TREE_MAX || cut, entree)
                    })
                    .await
                    .unwrap_or_else(|_| (Vec::new(), true, String::new()));
                    if !fresh.0.is_empty() || !fresh.1 {
                        state.tool_ctx.scene.lock().unwrap().set_cached_tree(
                            root,
                            fresh.0.clone(),
                            fresh.1,
                            fresh.2.clone(),
                        );
                    }
                    fresh
                };
                out.insert("arbreCoupe".into(), json!(is_cut));
                out.insert("arbre".into(), json!(rels));
                if !entree_apercu.is_empty() {
                    out.insert("entreeApercu".into(), json!(entree_apercu));
                }
            }
            let access_reqs: Vec<Value> = {
                let st = state.tool_ctx.access.lock().unwrap();
                let hub = state.hub.lock().unwrap();
                st.requests
                    .iter()
                    .filter(|r| r.status == "pending")
                    .filter_map(|r| {
                        let mut v = serde_json::to_value(r).ok()?;
                        if let Some((s_label, s_title, s_disp)) = hub.session_display_info(&r.session_id) {
                            if let Some(obj) = v.as_object_mut() {
                                obj.insert("sessionLabel".into(), json!(s_label));
                                if !s_title.is_empty() {
                                    obj.insert("sessionTitle".into(), json!(s_title));
                                }
                                obj.insert("sessionDisplay".into(), json!(s_disp));
                            }
                        }
                        Some(v)
                    })
                    .collect()
            };
            out.insert("accessRequests".into(), json!(access_reqs));
            Json(Value::Object(out)).into_response()
        }
        (Method::GET, "/api/scene-file") => {
            let rel = query.get("path").map(|s| s.as_str()).unwrap_or("").trim().to_string();
            if rel.is_empty() {
                return Json(json!({ "ok": false, "texte": null, "raison": "missing" })).into_response();
            }
            if is_secret_rel_path(&rel) {
                return Json(json!({ "ok": false, "texte": null, "raison": "secret" })).into_response();
            }
            let offset = query
                .get("offset")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(1)
                .max(1);
            let limit = query
                .get("limit")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(SCENE_FILE_DEFAULT_LIMIT);
            let include_raw = query.get("raw").map(|s| s == "1" || s == "true").unwrap_or(false);
            let root = state.tool_ctx.project_root.read().unwrap().clone();
            let ro_folders = state.tool_ctx.current_read_only_folders();
            let skip_jail = *state.tool_ctx.skip_jail.read().unwrap();
            let res = tokio::task::spawn_blocking(move || {
                let Ok(abs) = resolve_read(&root, &ro_folders, &rel, skip_jail) else {
                    return json!({ "ok": false, "texte": null, "raison": "missing" });
                };
                read_scene_file_window(&root, &ro_folders, &abs, offset, limit, include_raw)
            })
            .await
            .unwrap_or_else(|_| json!({ "ok": false, "texte": null }));
            Json(res).into_response()
        }
        (Method::GET, "/api/scene-capture") => {
            let name = query.get("name").map(|s| s.as_str()).unwrap_or("");
            let Some(full) = resolve_capture_file(&captures_dir(), name) else {
                return StatusCode::NOT_FOUND.into_response();
            };
            let ext = full.extension().and_then(|e| e.to_str()).unwrap_or("png");
            let mime = image_mime_for_ext(ext).unwrap_or("image/png");
            match tokio::fs::read(&full).await {
                Ok(bytes) => (
                    StatusCode::OK,
                    [
                        (header::CONTENT_TYPE, mime),
                        (header::CACHE_CONTROL, "no-store"),
                        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                    ],
                    bytes,
                )
                    .into_response(),
                Err(_) => StatusCode::NOT_FOUND.into_response(),
            }
        }
        (Method::GET, "/api/scene-raw") => {
            let rel = query.get("path").map(|s| s.as_str()).unwrap_or("").trim().to_string();
            if rel.is_empty() || is_secret_rel_path(&rel) {
                return StatusCode::NOT_FOUND.into_response();
            }
            let root = state.tool_ctx.project_root.read().unwrap().clone();
            let ro_folders = state.tool_ctx.current_read_only_folders();
            let skip_jail = *state.tool_ctx.skip_jail.read().unwrap();
            let Ok(abs) = resolve_read(&root, &ro_folders, &rel, skip_jail) else {
                return StatusCode::NOT_FOUND.into_response();
            };
            let shown = rel_of(&root, &ro_folders, &abs);
            if is_secret_rel_path(&shown) {
                return StatusCode::NOT_FOUND.into_response();
            }
            let ext = abs.extension().and_then(|e| e.to_str()).unwrap_or("");
            let Some(mime) = image_mime_for_ext(ext) else {
                return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
            };
            let Ok(meta) = tokio::fs::metadata(&abs).await else {
                return StatusCode::NOT_FOUND.into_response();
            };
            if !meta.is_file() || meta.len() > 10 * 1024 * 1024 {
                return StatusCode::NOT_FOUND.into_response();
            }
            match tokio::fs::read(&abs).await {
                Ok(bytes) => (
                    StatusCode::OK,
                    [
                        (header::CONTENT_TYPE, mime),
                        (header::CACHE_CONTROL, "no-store"),
                        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                    ],
                    bytes,
                )
                    .into_response(),
                Err(_) => StatusCode::NOT_FOUND.into_response(),
            }
        }
        (Method::GET, "/api/access-requests") => {
            let list = state.tool_ctx.access.lock().unwrap().requests.clone();
            Json(json!({ "requests": list })).into_response()
        }
        (Method::POST, "/api/session-title") => {
            let b = parse_body();
            let sid = b.get("sessionId").and_then(|v| v.as_str()).unwrap_or("").trim();
            let title = b.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let agent = b
                .get("agent")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let ok = if sid.is_empty() {
                false
            } else {
                state.hub.lock().unwrap().set_session_title(sid, title, agent)
            };
            Json(json!({ "ok": ok })).into_response()
        }
        (Method::GET, "/api/sessions-saved") => {
            let proj = state.tool_ctx.project_root.read().unwrap().clone();
            if let Some(id) = query.get("id").map(|s| s.trim()).filter(|s| !s.is_empty()) {
                let pre = query.get("pre").map(|s| s == "1").unwrap_or(true);
                let id_owned = id.to_string();
                let res = tokio::task::spawn_blocking(move || {
                    load_session_archive(&proj, &id_owned, pre)
                })
                .await;
                match res {
                    Ok(Ok(Some(archive))) => {
                        Json(json!({ "ok": true, "archive": archive })).into_response()
                    }
                    Ok(Ok(None)) => (
                        StatusCode::NOT_FOUND,
                        Json(json!({ "ok": false, "error": "Session archive not found" })),
                    )
                        .into_response(),
                    Ok(Err(e)) => (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({ "ok": false, "error": e.to_string() })),
                    )
                        .into_response(),
                    Err(e) => (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({ "ok": false, "error": e.to_string() })),
                    )
                        .into_response(),
                }
            } else {
                let list = list_session_archives(&proj);
                Json(json!({
                    "ok": true,
                    "project": display_path(&proj),
                    "sessions": list,
                }))
                .into_response()
            }
        }
        (Method::POST, "/api/sessions-save") => {
            let b = parse_body();
            let proj = state.tool_ctx.project_root.read().unwrap().clone();
            let label = display_path(&proj);
            if let Some(imported_payload) = b.get("import").filter(|v| v.is_object()) {
                match import_session_archive(&proj, imported_payload, &label) {
                    Ok(summary) => Json(json!({ "ok": true, "session": summary })).into_response(),
                    Err(e) => (
                        StatusCode::BAD_REQUEST,
                        Json(json!({ "ok": false, "error": e.to_string() })),
                    )
                        .into_response(),
                }
            } else {
                let title = b.get("title").and_then(|v| v.as_str()).unwrap_or("");
                let events: Vec<Value> = state
                    .tool_ctx
                    .scene
                    .lock()
                    .unwrap()
                    .events
                    .iter()
                    .cloned()
                    .collect();
                let sessions = state.hub.lock().unwrap().list_sessions();
                match save_session_archive(&proj, title, &label, &events, &sessions, false) {
                    Ok(summary) => Json(json!({ "ok": true, "session": summary })).into_response(),
                    Err(e) => (
                        StatusCode::BAD_REQUEST,
                        Json(json!({ "ok": false, "error": e.to_string() })),
                    )
                        .into_response(),
                }
            }
        }
        (Method::POST, "/api/sessions-saved/action") => {
            let b = parse_body();
            let action = b.get("action").and_then(|v| v.as_str()).unwrap_or("");
            let id = b.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
            let proj = state.tool_ctx.project_root.read().unwrap().clone();
            match action {
                "delete" => match delete_session_archive(&proj, id) {
                    Ok(true) => Json(json!({ "ok": true, "id": id })).into_response(),
                    Ok(false) => (
                        StatusCode::NOT_FOUND,
                        Json(json!({ "ok": false, "error": "Session archive not found" })),
                    )
                        .into_response(),
                    Err(e) => (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({ "ok": false, "error": e.to_string() })),
                    )
                        .into_response(),
                },
                "pin" | "unpin" => {
                    match update_session_archive_meta(&proj, id, None, Some(action == "pin")) {
                        Ok(Some(s)) => Json(json!({ "ok": true, "session": s })).into_response(),
                        Ok(None) => (
                            StatusCode::NOT_FOUND,
                            Json(json!({ "ok": false, "error": "Session archive not found" })),
                        )
                            .into_response(),
                        Err(e) => (
                            StatusCode::BAD_REQUEST,
                            Json(json!({ "ok": false, "error": e.to_string() })),
                        )
                            .into_response(),
                    }
                }
                "rename" => {
                    let title = b.get("title").and_then(|v| v.as_str()).unwrap_or("");
                    match update_session_archive_meta(&proj, id, Some(title), None) {
                        Ok(Some(s)) => Json(json!({ "ok": true, "session": s })).into_response(),
                        Ok(None) => (
                            StatusCode::NOT_FOUND,
                            Json(json!({ "ok": false, "error": "Session archive not found" })),
                        )
                            .into_response(),
                        Err(e) => (
                            StatusCode::BAD_REQUEST,
                            Json(json!({ "ok": false, "error": e.to_string() })),
                        )
                            .into_response(),
                    }
                }
                _ => (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "ok": false, "error": "Unknown action" })),
                )
                    .into_response(),
            }
        }
        (Method::DELETE, "/api/sessions-saved") => {
            let id = query.get("id").map(|s| s.trim()).unwrap_or("");
            let proj = state.tool_ctx.project_root.read().unwrap().clone();
            match delete_session_archive(&proj, id) {
                Ok(true) => Json(json!({ "ok": true, "id": id })).into_response(),
                Ok(false) => (
                    StatusCode::NOT_FOUND,
                    Json(json!({ "ok": false, "error": "Session archive not found" })),
                )
                    .into_response(),
                Err(e) => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "ok": false, "error": e.to_string() })),
                )
                    .into_response(),
            }
        }
        (Method::POST, "/api/access-requests/decide") => {
            let b = parse_body();
            let id = b.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
            let decision = b.get("decision").and_then(|v| v.as_str()).unwrap_or("deny").trim();
            let note = b.get("note").and_then(|v| v.as_str()).unwrap_or("");
            let proj_root = state.tool_ctx.project_root.read().unwrap().clone();
            let updated = state
                .tool_ctx
                .access
                .lock()
                .unwrap()
                .decide(id, decision, note, &proj_root);
            match updated {
                Some(req) => {
                    if req.status == "approved_always" {
                        if req.kind == "task" && !req.program.is_empty() {
                            let eff = crate::config::effective_config_for_project(&proj_root);
                            let existing_cwd = eff
                                .get("rules")
                                .and_then(|r| r.get("tasks"))
                                .and_then(|t| t.as_array())
                                .and_then(|tasks| {
                                    tasks.iter().find(|t| {
                                        t.get("name").and_then(|x| x.as_str()) == Some(&req.target)
                                    })
                                })
                                .and_then(|t| t.get("cwd").and_then(|x| x.as_str()))
                                .unwrap_or("")
                                .to_string();
                            let new_task = json!({
                                "name": req.target,
                                "program": req.program,
                                "args": req.args,
                                "cwd": existing_cwd,
                                "policy": "auto"
                            });
                            let task_name = req.target.clone();
                            let _ = crate::config::update_project_overrides(&proj_root, |m| {
                                let rules_val = m.entry("rules").or_insert_with(|| json!({}));
                                if !rules_val.is_object() {
                                    *rules_val = json!({});
                                }
                                if let Some(rmap) = rules_val.as_object_mut() {
                                    let arr = rmap.entry("tasks").or_insert_with(|| json!([]));
                                    if !arr.is_array() {
                                        *arr = json!([]);
                                    }
                                    if let Some(tasks) = arr.as_array_mut() {
                                        tasks.retain(|t| {
                                            t.get("name").and_then(|x| x.as_str()) != Some(&task_name)
                                        });
                                        tasks.push(new_task);
                                    }
                                }
                            });
                        } else if req.kind == "read_only_override" && !req.target.is_empty() {
                            let eff = crate::config::effective_config_for_project(&proj_root);
                            let target_ro = req.target.clone();
                            let mut next_ro: Vec<Value> = eff
                                .get("rules")
                                .and_then(|r| r.get("readOnlyFiles"))
                                .and_then(|v| v.as_array())
                                .cloned()
                                .unwrap_or_default();
                            let before_len = next_ro.len();
                            next_ro.retain(|item| {
                                item.as_str().is_none_or(|pat| {
                                    !crate::security::matches_rule_pattern(pat, &target_ro, &target_ro, false)
                                })
                            });
                            if next_ro.len() != before_len {
                                let _ = crate::config::update_project_overrides(&proj_root, |m| {
                                    crate::config::set_nested_value(
                                        m,
                                        "rules.readOnlyFiles",
                                        Value::Array(next_ro),
                                    );
                                });
                            }
                        } else if req.kind == "folder" && !req.target.is_empty() {
                            let eff = crate::config::effective_config_for_project(&proj_root);
                            let canon = fs::canonicalize(&req.target)
                                .map(|p| display_path(&p))
                                .unwrap_or_else(|_| req.target.clone());
                            let mut map = eff
                                .get("lecture")
                                .and_then(|v| v.as_object())
                                .cloned()
                                .unwrap_or_default();
                            let already = map.values().any(|v| {
                                v.as_str().is_some_and(|s| s.eq_ignore_ascii_case(&canon))
                            });
                            if !already {
                                let base = slugify_folder(&canon);
                                let mut alias = base.clone();
                                let mut n = 2usize;
                                while map.contains_key(&alias) {
                                    alias = format!("{base}-{n}");
                                    n += 1;
                                }
                                map.insert(alias, json!(canon));
                            }
                            let _ = crate::config::update_project_overrides(&proj_root, |m| {
                                m.insert("lecture".to_string(), Value::Object(map));
                            });
                        } else if req.kind == "ext_tool" && !req.target.is_empty() {
                            if let Some((srv_name, tool_name)) = req.target.split_once('/') {
                                let eff = crate::config::effective_config_for_project(&proj_root);
                                let mut auto_list: Vec<Value> = eff
                                    .get("mcpServers")
                                    .and_then(|ms| ms.get(srv_name))
                                    .and_then(|s| s.get("autoTools"))
                                    .and_then(|v| v.as_array())
                                    .cloned()
                                    .unwrap_or_default();
                                if !auto_list.iter().any(|x| {
                                    x.as_str().is_some_and(|s| s.eq_ignore_ascii_case(tool_name))
                                }) {
                                    auto_list.push(json!(tool_name));
                                }
                                let srv_key = srv_name.to_string();
                                let _ = crate::config::update_project_overrides(&proj_root, |m| {
                                    let ms = m
                                        .entry("mcpServers".to_string())
                                        .or_insert_with(|| Value::Object(Map::new()));
                                    if !ms.is_object() {
                                        *ms = Value::Object(Map::new());
                                    }
                                    if let Some(map) = ms.as_object_mut() {
                                        let srv_obj = map
                                            .entry(srv_key)
                                            .or_insert_with(|| Value::Object(Map::new()));
                                        if !srv_obj.is_object() {
                                            *srv_obj = Value::Object(Map::new());
                                        }
                                        if let Some(obj) = srv_obj.as_object_mut() {
                                            obj.insert("autoTools".to_string(), Value::Array(auto_list));
                                        }
                                    }
                                });
                            }
                        } else if req.kind == "ext_server" && !req.target.is_empty() {
                            let approved_cfg = state
                                .tool_ctx
                                .access
                                .lock()
                                .unwrap()
                                .approved_ext_servers
                                .get(&req.target)
                                .cloned();
                            if let Some(srv_cfg) = approved_cfg {
                                if let Ok(val) = serde_json::to_value(&srv_cfg) {
                                    let target_name = req.target.clone();
                                    let _ = crate::config::update_project_overrides(&proj_root, |m| {
                                        let ms = m
                                            .entry("mcpServers".to_string())
                                            .or_insert_with(|| Value::Object(Map::new()));
                                        if !ms.is_object() {
                                            *ms = Value::Object(Map::new());
                                        }
                                        if let Some(map) = ms.as_object_mut() {
                                            map.insert(target_name, val);
                                        }
                                    });
                                }
                            }
                        }
                    }
                    Json(json!({ "success": true, "request": req })).into_response()
                }
                None => (StatusCode::NOT_FOUND, Json(json!({ "error": "Request not found" }))).into_response(),
            }
        }
        (Method::POST, "/api/attachments/claim") => {
            let b = parse_body();
            let ids: Vec<u64> = b
                .get("ids")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|x| x.as_u64()).collect())
                .unwrap_or_default();
            let claimer = b.get("claimer").and_then(|v| v.as_str()).unwrap_or("");
            let session_id = b.get("sessionId").and_then(|v| v.as_str()).unwrap_or("");
            let lease_sec = b.get("leaseSec").and_then(|v| v.as_i64()).unwrap_or(90);
            let claimed = state
                .hub
                .lock()
                .unwrap()
                .claim_pending_attachments(&ids, claimer, session_id, lease_sec);
            let claimed_ids: Vec<u64> = claimed.iter().map(|a| a.id).collect();
            Json(json!({ "ok": true, "claimed": claimed, "claimedIds": claimed_ids })).into_response()
        }
        (Method::POST, "/api/attachments/release") => {
            let b = parse_body();
            let ids: Vec<u64> = b
                .get("ids")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|x| x.as_u64()).collect())
                .unwrap_or_default();
            let claimer = b.get("claimer").and_then(|v| v.as_str()).unwrap_or("");
            let released = state
                .hub
                .lock()
                .unwrap()
                .release_pending_attachments(&ids, claimer);
            Json(json!({ "ok": true, "released": released })).into_response()
        }
        (Method::POST, "/api/attachments/ack") => {
            let b = parse_body();
            let clear_all = b.get("all").and_then(|v| v.as_bool()).unwrap_or(false);
            let ids: Vec<u64> = b
                .get("ids")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|x| x.as_u64()).collect())
                .unwrap_or_default();
            let removed = state
                .hub
                .lock()
                .unwrap()
                .ack_pending_attachments(&ids, clear_all);
            Json(json!({ "ok": true, "removed": removed })).into_response()
        }
        (Method::GET, "/api/settings") => {
            let ro = *state.tool_ctx.read_only.read().unwrap();
            let ds = *state.tool_ctx.disable_shell.read().unwrap();
            let sj = *state.tool_ctx.skip_jail.read().unwrap();
            let apn = *state.tool_ctx.allow_private_network.read().unwrap();
            let bm = state.tool_ctx.current_budget_ms();
            let wt = state.tool_ctx.worktrees.lock().unwrap().enabled;
            let proj_root = state.tool_ctx.project_root.read().unwrap().clone();
            let aa = state
                .tool_ctx
                .active_auto_approve_mode(&crate::config::current_rules_for_project(&proj_root));
            Json(json!({
                "readOnly": ro,
                "disableShell": ds,
                "skipJail": sj,
                "allowPrivateNetwork": apn,
                "autoApproveRequests": aa,
                "budgetAppelMs": bm,
                "worktreeIsolation": wt,
            }))
            .into_response()
        }
        (Method::POST, "/api/settings") => {
            let b = parse_body();
            let mut to_persist = Map::new();
            if let Some(v) = b.get("readOnly").and_then(|x| x.as_bool()) {
                *state.tool_ctx.read_only.write().unwrap() = v;
                to_persist.insert("readOnly".into(), json!(v));
            }
            if let Some(v) = b.get("disableShell").and_then(|x| x.as_bool()) {
                *state.tool_ctx.disable_shell.write().unwrap() = v;
                if state.tool_ctx.sandbox.is_none() {
                    to_persist.insert("disableShell".into(), json!(v));
                }
            }
            if let Some(v) = b.get("skipJail").and_then(|x| x.as_bool()) {
                *state.tool_ctx.skip_jail.write().unwrap() = v;
                if state.tool_ctx.sandbox.is_none() {
                    to_persist.insert("skipJail".into(), json!(v));
                }
            }
            if let Some(v) = b.get("allowPrivateNetwork").and_then(|x| x.as_bool()) {
                *state.tool_ctx.allow_private_network.write().unwrap() = v;
                to_persist.insert("allowPrivateNetwork".into(), json!(v));
            }
            if let Some(v) = b.get("budgetAppelMs").and_then(|x| x.as_u64()) {
                let clamped = v.clamp(3_000, 60_000);
                *state.tool_ctx.budget_ms.write().unwrap() = clamped;
                to_persist.insert("budgetAppelMs".into(), json!(clamped));
            }
            if let Some(v) = b.get("worktreeIsolation").and_then(|x| x.as_bool()) {
                state.tool_ctx.worktrees.lock().unwrap().enabled = v;
                to_persist.insert("worktreeIsolation".into(), json!(v));
            }
            let persist = b.get("persist").and_then(|x| x.as_bool()).unwrap_or(true);
            let sync_from_config = b.get("syncFromConfig").and_then(|x| x.as_bool()).unwrap_or(false);
            let mut auto_approve_touched = sync_from_config;
            if sync_from_config {
                *state.tool_ctx.auto_approve_override.write().unwrap() = None;
                crate::config::invalidate_config_caches();
            } else if let Some(raw_aa) = b.get("autoApproveRequests").and_then(|x| x.as_str()) {
                let norm = crate::config::normalize_auto_approve_mode(raw_aa);
                auto_approve_touched = true;
                if persist {
                    *state.tool_ctx.auto_approve_override.write().unwrap() = None;
                    to_persist.insert("rules.autoApproveRequests".into(), json!(norm));
                } else {
                    *state.tool_ctx.auto_approve_override.write().unwrap() = Some(norm);
                }
            }
            let ro = *state.tool_ctx.read_only.read().unwrap();
            let ds = *state.tool_ctx.disable_shell.read().unwrap();
            let sj = *state.tool_ctx.skip_jail.read().unwrap();
            let apn = *state.tool_ctx.allow_private_network.read().unwrap();
            let bm = state.tool_ctx.current_budget_ms();
            let wt = state.tool_ctx.worktrees.lock().unwrap().enabled;
            let proj_root = state.tool_ctx.project_root.read().unwrap().clone();
            if persist && !to_persist.is_empty() {
                let is_global = b.get("scope").and_then(|x| x.as_str()) == Some("global");
                if is_global {
                    let _ = save_config_patch(to_persist);
                } else {
                    let _ = crate::config::update_project_overrides(&proj_root, |m| {
                        for (k, v) in to_persist {
                            if k.contains('.') {
                                crate::config::set_nested_value(m, &k, v);
                            } else {
                                m.insert(k, v);
                            }
                        }
                    });
                }
            }
            let eff_rules = crate::config::current_rules_for_project(&proj_root);
            let aa = state.tool_ctx.active_auto_approve_mode(&eff_rules);
            let auto_approved_count = if auto_approve_touched && aa != "off" {
                state
                    .tool_ctx
                    .access
                    .lock()
                    .unwrap()
                    .drain_auto_approvable(&aa, &proj_root, &eff_rules)
                    .len()
            } else {
                0
            };
            Json(json!({
                "success": true,
                "readOnly": ro,
                "disableShell": ds,
                "skipJail": sj,
                "allowPrivateNetwork": apn,
                "autoApproveRequests": aa,
                "autoApprovedPending": auto_approved_count,
                "budgetAppelMs": bm,
                "worktreeIsolation": wt,
            }))
            .into_response()
        }
        (Method::POST, "/api/set-project") => {
            if state.tool_ctx.sandbox.is_some() {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "success": false, "error": "Sandbox mode: the project folder is fixed" })),
                )
                    .into_response();
            }
            let b = parse_body();
            let p = b.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let pb = PathBuf::from(p);
            if !pb.is_dir() {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "success": false, "error": format!("Folder not found: {p}") })),
                )
                    .into_response();
            }
            let canon = fs::canonicalize(&pb).unwrap_or(pb);
            {
                let old_proj = state.tool_ctx.project_root.read().unwrap().clone();
                if old_proj != canon {
                    let events: Vec<Value> = state
                        .tool_ctx
                        .scene
                        .lock()
                        .unwrap()
                        .events
                        .iter()
                        .cloned()
                        .collect();
                    let sessions = state.hub.lock().unwrap().list_sessions();
                    let label = display_path(&old_proj);
                    let _ = auto_checkpoint_session(&old_proj, &label, &events, &sessions, "switch");
                }
            }
            *state.tool_ctx.project_root.write().unwrap() = canon.clone();
            state.reload_effective_project_settings(&canon);
            state.tool_ctx.scene.lock().unwrap().switch_project(&canon);
            state.tool_ctx.plans.lock().unwrap().switch_project(&canon);
            state.hub.lock().unwrap().reset_context_injection_cache();
            let recents = add_recent_project(&canon.to_string_lossy());
            *state.recent_projects.write().unwrap() = recents;
            state.write_admin_file();
            Json(json!({ "success": true, "project": display_path(&canon) })).into_response()
        }
        (Method::POST, "/api/set-tunnel") => {
            let b = parse_body();
            let mode = b.get("mode").and_then(|v| v.as_str()).unwrap_or("cloudflare");
            if !matches!(mode, "cloudflare" | "funnel" | "none") {
                return Json(json!({ "success": false, "error": format!("Unknown tunnel mode: {mode}") })).into_response();
            }
            stop_tunnel(&state.tunnel);
            let persist = b.get("persist").and_then(|v| v.as_bool()).unwrap_or(true);
            let proj_root = state.tool_ctx.project_root.read().unwrap().clone();
            if persist {
                if b.get("scope").and_then(|x| x.as_str()) == Some("global") {
                    let mut patch = Map::new();
                    patch.insert("tunnel".into(), json!(mode));
                    let _ = save_config_patch(patch);
                } else {
                    let _ = crate::config::update_project_overrides(&proj_root, |m| {
                        m.insert("tunnel".into(), json!(mode));
                    });
                }
            }
            let res = start_tunnel(
                state.tunnel.clone(),
                mode,
                state.port,
                state.token.clone(),
                state.url_slug.clone(),
                Some(&proj_root),
            )
            .await;
            let tun = state.tunnel.lock().unwrap();
            let err = res
                .err()
                .map(|e| e.to_string())
                .or_else(|| if tun.error.is_empty() { None } else { Some(tun.error.clone()) });
            Json(json!({
                "success": err.is_none(),
                "tunnelMode": tun.mode,
                "publicUrl": if tun.public_url.is_empty() { Value::Null } else { json!(tun.public_url) },
                "error": err,
            }))
            .into_response()
        }
        (Method::POST, "/api/set-public-url") => {
            let b = parse_body();
            let clean = b
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .trim_end_matches('/')
                .to_string();
            if !clean.starts_with("https://") {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "success": false, "error": "url must be https://..." })),
                )
                    .into_response();
            }
            {
                let mut tun = state.tunnel.lock().unwrap();
                tun.public_url = clean.clone();
                tun.error.clear();
            }
            Json(json!({ "success": true, "publicUrl": clean })).into_response()
        }
        (Method::POST, "/api/refresh-tunnel") => {
            let mode = state.tunnel.lock().unwrap().mode.clone();
            if mode == "none" {
                return Json(json!({
                    "success": true,
                    "tunnelMode": "none",
                    "publicUrl": Value::Null,
                    "error": Value::Null,
                }))
                .into_response();
            }
            let _guard = state.tunnel_refresh_lock.lock().await;
            if mode == "cloudflare" {
                stop_tunnel(&state.tunnel);
            }
            let proj_root = state.tool_ctx.project_root.read().unwrap().clone();
            let res = start_tunnel(
                state.tunnel.clone(),
                &mode,
                state.port,
                state.token.clone(),
                state.url_slug.clone(),
                Some(&proj_root),
            )
            .await;
            let tun = state.tunnel.lock().unwrap();
            let err = res
                .err()
                .map(|e| e.to_string())
                .or_else(|| if tun.error.is_empty() { None } else { Some(tun.error.clone()) });
            Json(json!({
                "success": err.is_none(),
                "tunnelMode": tun.mode,
                "publicUrl": if tun.public_url.is_empty() { Value::Null } else { json!(tun.public_url) },
                "error": err,
            }))
            .into_response()
        }
        (Method::POST, "/api/undo") => {
            let b = parse_body();
            let id = b.get("id").and_then(|v| v.as_u64());
            match undo_change_with_scene(&state.tool_ctx, id, "") {
                Ok(msg) => Json(json!({ "success": true, "message": msg })).into_response(),
                Err(e) => Json(json!({ "success": false, "error": e.to_string() })).into_response(),
            }
        }
        (Method::POST, "/api/stop-job") => {
            let b = parse_body();
            let id = b.get("id").and_then(|v| v.as_str()).unwrap_or("");
            if state.tool_ctx.jobs.lock().unwrap().stop_job(id) {
                Json(json!({ "success": true })).into_response()
            } else {
                (StatusCode::NOT_FOUND, Json(json!({ "success": false, "error": "Unknown job" }))).into_response()
            }
        }
        (Method::POST, "/api/studio-write") => {
            let b = parse_body();
            let path_s = b.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let content = b.get("content").and_then(|v| v.as_str()).unwrap_or("");
            let expected_hash = b.get("expectedHash").and_then(|v| v.as_str());
            let force = b.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
            match studio_write_file(&state.tool_ctx, path_s, content, expected_hash, force) {
                Ok(v) => {
                    state.write_activity();
                    Json(v).into_response()
                }
                Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "ok": false, "error": e.to_string() }))).into_response(),
            }
        }
        (Method::POST, "/api/studio-file-op") => {
            let b = parse_body();
            let op = b.get("op").and_then(|v| v.as_str()).unwrap_or("");
            let path_s = b.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let new_path = b.get("newPath").and_then(|v| v.as_str());
            match studio_file_op(&state.tool_ctx, op, path_s, new_path) {
                Ok(v) => {
                    state.write_activity();
                    Json(v).into_response()
                }
                Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "ok": false, "error": e.to_string() }))).into_response(),
            }
        }
        (Method::POST, "/api/studio-exec") => {
            let b = parse_body();
            let cmd = b.get("command").and_then(|v| v.as_str()).unwrap_or("");
            let wait_ms = b.get("waitMs").and_then(|v| v.as_u64());
            match studio_exec_command(&state.tool_ctx, cmd, wait_ms).await {
                Ok(v) => {
                    state.write_activity();
                    Json(v).into_response()
                }
                Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "ok": false, "error": e.to_string() }))).into_response(),
            }
        }
        (Method::POST, "/api/studio-exec-stdin") => {
            let b = parse_body();
            let id = b.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let input = b.get("input").and_then(|v| v.as_str());
            let close_stdin = b.get("closeStdin").and_then(|v| v.as_bool()).unwrap_or(false);
            match studio_exec_stdin(&state.tool_ctx, id, input, close_stdin).await {
                Ok(v) => Json(v).into_response(),
                Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "ok": false, "error": e.to_string() }))).into_response(),
            }
        }
        (Method::GET, "/api/studio-job") => {
            let id = query.get("id").map(|s| s.as_str()).unwrap_or("");
            match studio_job_status(&state.tool_ctx, id) {
                Ok(v) => Json(v).into_response(),
                Err(e) => (StatusCode::NOT_FOUND, Json(json!({ "ok": false, "error": e.to_string() }))).into_response(),
            }
        }
        (Method::GET, "/api/worktrees") => {
            let root = state.tool_ctx.project_root.read().unwrap().clone();
            let wt = state.tool_ctx.worktrees.lock().unwrap();
            Json(json!({
                "enabled": wt.enabled,
                "worktrees": wt.list_info(&root),
            }))
            .into_response()
        }
        (Method::POST, "/api/worktrees/cleanup") => {
            let b = parse_body();
            let sid = b
                .get("sessionId")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let force = b.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
            let delete_branch = b
                .get("deleteBranch")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let mut wt = state.tool_ctx.worktrees.lock().unwrap();
            if let Some(id) = sid {
                match wt.cleanup_session(id, force, delete_branch) {
                    Ok(Some(outcome)) => Json(json!({ "success": true, "results": [outcome] })).into_response(),
                    Ok(None) => (
                        StatusCode::NOT_FOUND,
                        Json(json!({ "success": false, "error": "Unknown session worktree" })),
                    )
                        .into_response(),
                    Err(e) => Json(json!({ "success": false, "error": e.to_string() })).into_response(),
                }
            } else {
                let results = wt.cleanup_all(force, delete_branch);
                Json(json!({ "success": true, "results": results })).into_response()
            }
        }
        (Method::POST, "/api/shutdown") => {
            state.shutting_down.store(true, Ordering::SeqCst);
            {
                let proj = state.tool_ctx.project_root.read().unwrap().clone();
                let events: Vec<Value> = state
                    .tool_ctx
                    .scene
                    .lock()
                    .unwrap()
                    .events
                    .iter()
                    .cloned()
                    .collect();
                let sessions = state.hub.lock().unwrap().list_sessions();
                let label = display_path(&proj);
                let _ = auto_checkpoint_session(&proj, &label, &events, &sessions, "shutdown");
            }
            let port = state.port;
            let tun = state.tunnel.clone();
            let lsp = Arc::clone(&state.tool_ctx.lsp);
            let worktrees = Arc::clone(&state.tool_ctx.worktrees);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(50)).await;
                lsp.shutdown_all().await;
                let _ = worktrees.lock().unwrap().cleanup_all(false, false);
                stop_tunnel(&tun);
                let _ = fs::remove_file(admin_file(port));
                std::process::exit(0);
            });
            Json(json!({ "success": true })).into_response()
        }
        _ => (StatusCode::NOT_FOUND, Json(json!({ "error": "Not found" }))).into_response(),
    }
}

async fn handle_mcp(
    state: AppState,
    method: Method,
    pathname: &str,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
    body: Bytes,
) -> Response {
    match (method, pathname) {
        (Method::POST, "/call") => {
            let b: Value = serde_json::from_slice(&body).unwrap_or_else(|_| json!({}));
            let name = b.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = b.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let deadline = Instant::now() + Duration::from_millis(state.tool_ctx.current_budget_ms());
            match execute_tool(&state.tool_ctx, name, args, deadline, "").await {
                Ok(result) => Json(json!({ "success": true, "result": result })).into_response(),
                Err(e) => (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "success": false, "error": e.to_string() })),
                )
                    .into_response(),
            }
        }
        (Method::HEAD, "/mcp") => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/json"),
                (
                    header::HeaderName::from_static("mcp-protocol-version"),
                    DEFAULT_PROTOCOL_VERSION,
                ),
            ],
        )
            .into_response(),
        (Method::POST, "/mcp") => {
            let parsed: Value = match serde_json::from_slice(&body) {
                Ok(v) => v,
                Err(_) => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({
                            "jsonrpc": "2.0",
                            "id": null,
                            "error": { "code": -32700, "message": "Parse error" }
                        })),
                    )
                        .into_response();
                }
            };
            let is_batch = parsed.is_array();
            let messages = if is_batch {
                parsed.as_array().cloned().unwrap_or_default()
            } else {
                vec![parsed]
            };

            let is_init = messages
                .iter()
                .any(|m| m.get("method").and_then(|v| v.as_str()) == Some("initialize"));
            let mut session_id = headers
                .get("mcp-session-id")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string())
                .or_else(|| query.get("sessionId").cloned())
                .unwrap_or_default();
            if is_init {
                session_id = random_hex(16);
                state.hub.lock().unwrap().touch_session(&session_id, None, None);
            } else if !session_id.is_empty() {
                state.hub.lock().unwrap().touch_session(&session_id, None, None);
            }

            let pub_url = state.tunnel.lock().unwrap().public_url.clone();
            let mut outs = Vec::new();
            for m in messages {
                if let Some(out) = handle_rpc(m, &session_id, &state.hub, &state.tool_ctx, &pub_url, || {
                    state.write_activity()
                })
                .await
                {
                    outs.push(out);
                }
            }

            let proto_ver = state
                .hub
                .lock()
                .unwrap()
                .sessions
                .get(&session_id)
                .map(|s| s.protocol_version.clone())
                .unwrap_or_else(|| DEFAULT_PROTOCOL_VERSION.to_string());

            if outs.is_empty() {
                let mut resp = StatusCode::ACCEPTED.into_response();
                if let Ok(v) = HeaderValue::from_str(&proto_ver) {
                    resp.headers_mut().insert("mcp-protocol-version", v);
                }
                if !session_id.is_empty() {
                    if let Ok(v) = HeaderValue::from_str(&session_id) {
                        resp.headers_mut().insert("mcp-session-id", v);
                    }
                }
                return resp;
            }

            let payload = if is_batch { Value::Array(outs) } else { outs.remove(0) };
            let sse_id = query
                .get("sessionId")
                .map(|s| s.as_str())
                .unwrap_or(&session_id);
            if !sse_id.is_empty() {
                if let Some(tx) = state.hub.lock().unwrap().sse_senders.get(sse_id) {
                    let _ = tx.send(payload.to_string());
                }
            }

            let accept = headers
                .get(header::ACCEPT)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let wants_only_sse = accept.contains("text/event-stream")
                && !accept.contains("application/json")
                && !accept.contains("*/*");

            let mut resp = if wants_only_sse {
                let sse_body = format!("event: message\ndata: {payload}\n\n");
                (
                    StatusCode::OK,
                    [
                        (header::CONTENT_TYPE, "text/event-stream; charset=utf-8"),
                        (header::CACHE_CONTROL, "no-cache, no-transform"),
                    ],
                    sse_body,
                )
                    .into_response()
            } else {
                Json(payload).into_response()
            };
            if let Ok(v) = HeaderValue::from_str(&proto_ver) {
                resp.headers_mut().insert("mcp-protocol-version", v);
            }
            if !session_id.is_empty() {
                if let Ok(v) = HeaderValue::from_str(&session_id) {
                    resp.headers_mut().insert("mcp-session-id", v);
                }
            }
            resp
        }
        (Method::GET, "/mcp") => {
            let accept = headers
                .get(header::ACCEPT)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if !accept.contains("text/event-stream") {
                let sj = *state.tool_ctx.skip_jail.read().unwrap();
                let apn = *state.tool_ctx.allow_private_network.read().unwrap();
                let tm = state.tool_ctx.active_trust_mode();
                let tools = tool_definitions(sj, state.tool_ctx.sandbox.is_some(), apn, &tm);
                let names: Vec<String> = tools
                    .iter()
                    .filter_map(|t| t["name"].as_str().map(|s| s.to_string()))
                    .collect();
                return Json(json!({
                    "status": "online",
                    "service": "rebound-mcp",
                    "version": APP_VERSION,
                    "protocolVersion": DEFAULT_PROTOCOL_VERSION,
                    "transports": ["streamable-http", "sse"],
                    "toolsCount": tools.len(),
                    "tools": names,
                }))
                .into_response();
            }

            let sid = headers
                .get("mcp-session-id")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string())
                .unwrap_or_else(|| random_hex(16));
            let (tx, rx) = mpsc::unbounded_channel::<String>();
            {
                let mut hub = state.hub.lock().unwrap();
                hub.touch_session(&sid, None, None);
                hub.sse_senders.insert(sid.clone(), tx.clone());
            }
            let guard = SseDisconnectGuard {
                hub: Arc::clone(&state.hub),
                sid,
                tx,
                remove_token: false,
            };

            let init_comment = tokio_stream::once(Ok::<Event, std::convert::Infallible>(
                Event::default().comment("connected"),
            ));
            let msg_stream = UnboundedReceiverStream::new(rx).map(move |data| {
                let _keep = &guard;
                Ok::<Event, std::convert::Infallible>(Event::default().event("message").data(data))
            });
            Sse::new(init_comment.chain(msg_stream))
                .keep_alive(KeepAlive::new().interval(Duration::from_secs(20)).text("ping"))
                .into_response()
        }
        (Method::DELETE, "/mcp") => {
            if let Some(sid) = headers.get("mcp-session-id").and_then(|v| v.to_str().ok()) {
                {
                    let mut hub = state.hub.lock().unwrap();
                    hub.sessions.remove(sid);
                    hub.sse_senders.remove(sid);
                    hub.sse_tokens.remove(sid);
                }
                let _ = state
                    .tool_ctx
                    .worktrees
                    .lock()
                    .unwrap()
                    .cleanup_session(sid, false, false);
                crate::hooks::cleanup_session_transcript(sid);
            }
            StatusCode::OK.into_response()
        }
        (Method::GET, "/sse") => {
            let sid = random_hex(8);
            let sse_tok = random_hex(16);
            let (tx, rx) = mpsc::unbounded_channel::<String>();
            {
                let mut hub = state.hub.lock().unwrap();
                hub.sse_senders.insert(sid.clone(), tx.clone());
                hub.sse_tokens.insert(sid.clone(), sse_tok.clone());
            }
            let guard = SseDisconnectGuard {
                hub: Arc::clone(&state.hub),
                sid: sid.clone(),
                tx,
                remove_token: true,
            };
            let endpoint = match &state.url_slug {
                Some(slug) => format!("/{slug}/messages?token={sse_tok}&sessionId={sid}"),
                None => format!("/messages?token={sse_tok}&sessionId={sid}"),
            };
            let init_stream = tokio_stream::once(Ok::<Event, std::convert::Infallible>(
                Event::default().event("endpoint").data(endpoint),
            ));
            let msg_stream = UnboundedReceiverStream::new(rx).map(move |data| {
                let _keep = &guard;
                Ok::<Event, std::convert::Infallible>(Event::default().event("message").data(data))
            });
            Sse::new(init_stream.chain(msg_stream))
                .keep_alive(KeepAlive::new().interval(Duration::from_secs(25)).text("ping"))
                .into_response()
        }
        (Method::POST, "/messages") => {
            let sid = query.get("sessionId").cloned().unwrap_or_default();
            let msg: Value = match serde_json::from_slice(&body) {
                Ok(v) => v,
                Err(_) => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({
                            "jsonrpc": "2.0",
                            "id": null,
                            "error": { "code": -32700, "message": "Parse error" }
                        })),
                    )
                        .into_response();
                }
            };
            if !sid.is_empty() {
                state.hub.lock().unwrap().touch_session(&sid, None, None);
            }
            let pub_url = state.tunnel.lock().unwrap().public_url.clone();
            if let Some(out) = handle_rpc(msg, &sid, &state.hub, &state.tool_ctx, &pub_url, || {
                state.write_activity()
            })
            .await
            {
                if let Some(tx) = state.hub.lock().unwrap().sse_senders.get(&sid) {
                    let _ = tx.send(out.to_string());
                }
            }
            StatusCode::ACCEPTED.into_response()
        }
        _ => (StatusCode::NOT_FOUND, Json(json!({ "error": "Not found" }))).into_response(),
    }
}

struct SseDisconnectGuard {
    hub: Arc<Mutex<SessionHub>>,
    sid: String,
    tx: mpsc::UnboundedSender<String>,
    remove_token: bool,
}

impl Drop for SseDisconnectGuard {
    fn drop(&mut self) {
        if let Ok(mut hub) = self.hub.lock() {
            let should_remove = hub
                .sse_senders
                .get(&self.sid)
                .is_some_and(|cur| cur.same_channel(&self.tx));
            if should_remove {
                hub.sse_senders.remove(&self.sid);
                if self.remove_token {
                    hub.sse_tokens.remove(&self.sid);
                }
            }
        }
    }
}
