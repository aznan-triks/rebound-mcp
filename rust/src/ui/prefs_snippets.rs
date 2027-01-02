use super::*;

pub(super) const ALLOWED_UI_PREFS: &[&str] = &[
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
    "notifSound",
    "notifOnAgentAsk",
    "agentIdleAlertMin",
    "confirmDestructive",
    "collapsedSections",
    "dismissedUpdate",
    "onboardingDone",
    "settingsView",
    "projectsSort",
];

pub(super) const DEFAULT_AGENT_IDLE_ALERT_MIN: u64 = 5;

pub(super) fn parse_agent_idle_alert_min(prefs: &Map<String, Value>) -> u64 {
    match prefs.get("agentIdleAlertMin") {
        Some(Value::Number(n)) => {
            if let Some(v) = n.as_u64() {
                v.min(120)
            } else if let Some(v) = n.as_i64() {
                v.clamp(0, 120) as u64
            } else {
                DEFAULT_AGENT_IDLE_ALERT_MIN
            }
        }
        Some(Value::String(s)) => s
            .trim()
            .parse::<i64>()
            .map(|v| v.clamp(0, 120) as u64)
            .unwrap_or(DEFAULT_AGENT_IDLE_ALERT_MIN),
        _ => DEFAULT_AGENT_IDLE_ALERT_MIN,
    }
}

pub(super) fn parse_notif_sound_enabled(prefs: &Map<String, Value>) -> bool {
    prefs
        .get("notifSound")
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

pub(super) fn parse_notif_on_agent_ask(prefs: &Map<String, Value>) -> bool {
    prefs
        .get("notifOnAgentAsk")
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn parse_confirm_destructive(prefs: &Map<String, Value>) -> bool {
    prefs
        .get("confirmDestructive")
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

pub(super) fn filter_ui_prefs(raw: Map<String, Value>) -> Map<String, Value> {
    raw.into_iter()
        .filter(|(k, _)| ALLOWED_UI_PREFS.contains(&k.as_str()))
        .collect()
}

pub(super) fn handle_ui_prefs(state: &UiState, method: &Method, body: &Bytes) -> Response {
    if *method == Method::GET {
        return Json(Value::Object(state.get_ui_prefs())).into_response();
    }
    let b: Map<String, Value> = serde_json::from_slice(body).unwrap_or_default();
    let filtered = filter_ui_prefs(b);
    if let Err(e) = state.set_ui_prefs_batch(filtered) {
        return save_failed(e);
    }
    Json(json!({ "ok": true, "prefs": state.get_ui_prefs() })).into_response()
}

pub(super) fn handle_ui_favoris(state: &UiState, method: &Method, body: &Bytes) -> Response {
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
    if let Err(e) = state.set_ui_pref("favoris", json!(favs)) {
        return save_failed(e);
    }
    Json(json!({ "ok": true, "favoris": favs })).into_response()
}

pub(super) async fn handle_ui_snippets(state: &UiState, query: &HashMap<String, String>) -> Response {
    let target_port = query.get("port").and_then(|s| s.parse::<u16>().ok()).unwrap_or(0);
    let mut mcp_url = String::new();
    let mut sse_url = String::new();
    let mut local_mcp_url = String::new();
    let mut folder = String::new();
    let mut link_error = String::new();
    if let Some(inst) = state.pick_instance(target_port) {
        folder = inst.project.clone();
        if let Ok(Some(d)) = state.call_mcp_admin("dashboard", None, inst.port).await {
            local_mcp_url = d["localMcpUrl"].as_str().unwrap_or("").trim().to_string();
        }
        let matching_perm = load_permanent_instances()
            .into_iter()
            .find(|p| runs_here(&inst, p));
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
    let ai_studio_firefox_ext_dir = crate::aistudio::sync_unpacked_firefox_extension_dir()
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
    let mut seen_proj_ports: std::collections::HashSet<u16> = std::collections::HashSet::new();
    let mut perm_projects: Vec<Value> = load_permanent_instances()
        .into_iter()
        .map(|p| {
            let active = live_instances.iter().find(|r| runs_here(r, &p));
            if active.is_some() {
                seen_proj_ports.insert(p.port);
            }
            let name = Path::new(&p.folder)
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(&p.slug)
                .to_string();
            json!({
                "slug": p.slug,
                "name": name,
                "folder": p.folder,
                "port": p.port,
                "active": active.is_some(),
            })
        })
        .collect();
    for rec in &live_instances {
        if seen_proj_ports.insert(rec.port) {
            let name = Path::new(&rec.project)
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("project")
                .to_string();
            let slug = slugify_folder(&rec.project);
            perm_projects.push(json!({
                "slug": slug,
                "name": name,
                "folder": rec.project,
                "port": rec.port,
                "active": true,
            }));
        }
    }
    let desktop_url = if !mcp_url.is_empty() {
        mcp_url.as_str()
    } else {
        local_mcp_url.as_str()
    };
    let claude_json = if desktop_url.is_empty() {
        String::new()
    } else {
        serde_json::to_string_pretty(&json!({
            "mcpServers": {
                "rebound-mcp": {
                    "type": "http",
                    "url": desktop_url
                }
            }
        }))
        .unwrap_or_default()
    };
    let vscode_json = if desktop_url.is_empty() {
        String::new()
    } else {
        serde_json::to_string_pretty(&json!({
            "servers": {
                "rebound-mcp": {
                    "type": "http",
                    "url": desktop_url
                }
            }
        }))
        .unwrap_or_default()
    };
    let claude_code_cli = if local_or_mcp.is_empty() {
        String::new()
    } else {
        format!("claude mcp add --transport http rebound-mcp \"{local_or_mcp}\"")
    };
    let codex_toml = if local_or_mcp.is_empty() {
        String::new()
    } else {
        format!("[mcp_servers.rebound-mcp]\nurl = \"{local_or_mcp}\"")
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
        "claudeCodeCli": claude_code_cli,
        "codexToml": codex_toml,
        "cursor": claude_json,
        "vscode": vscode_json,
        "geminiCli": gemini_cli_json,
        "aiStudioBundle": ai_studio_bundle,
        "aiStudioExtDir": ai_studio_ext_dir,
        "aiStudioFirefoxExtDir": ai_studio_firefox_ext_dir,
        "aiStudioFirefoxPackage": crate::aistudio::firefox_package_path().to_string_lossy(),
        "firefoxPackagePath": "/api/extension/rebound-mcp-firefox.xpi",
        "userscriptPath": "/api/userscript/rebound-mcp-bridge.user.js",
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
        "embedOrigins": configured_ui_string_list("embedOrigins").join(" "),
        "corsOrigins": configured_ui_string_list("corsOrigins").join(", "),
        "allowedHosts": configured_ui_string_list("allowedHosts").join(", "),
        "embedScriptUrl": format!("{ui_base}/embed.js"),
        "summaryUrl": format!("{ui_base}/api/widgets/summary"),
        "eventsUrl": format!("{ui_base}/api/events"),
        "projects": perm_projects,
    }))
    .into_response()
}

pub(super) fn handle_ui_data_dir(state: &UiState, method: &Method, body: &Bytes) -> Response {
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

pub(super) fn validate_factory_reset_payload(b: &Value) -> Result<(), String> {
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

pub(super) async fn handle_ui_factory_reset(state: &UiState, method: &Method, body: &Bytes) -> Response {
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

pub(super) fn handle_ui_debug(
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
            if let Err(e) = crate::config::save_config_patch(patch) {
                return save_failed(e);
            }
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
