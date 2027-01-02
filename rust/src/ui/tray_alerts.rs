use super::*;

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
        if let Some(perm) = perms.iter().find(|p| runs_here(inst, p)) {
            let slug = perm.slug.clone();
            let _ = tokio::task::spawn_blocking(move || remove_funnel_path(&slug)).await;
        }
    }

    // 1b. Also clean up any orphaned permanent MCP processes missing their admin-*.json.
    for perm in &perms {
        if instances.iter().any(|i| runs_here(i, perm)) {
            continue;
        }
        if let Some(pid) = crate::platform::listening_pid(perm.port) {
            if crate::platform::is_rebound_mcp_process(pid) && crate::platform::process_has_arg(pid, &perm.folder) {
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
pub(super) fn page_title() -> String {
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
        force: bool,
    },
}

#[derive(Debug, Clone)]
pub struct BackgroundAlert {
    pub key: String,
    pub title: String,
    pub body: String,
    pub critical: bool,
    /// MCP session the alert is about; empty when it concerns the whole project.
    pub session: String,
}

pub(super) fn format_idle_duration_compact(sec: u64) -> String {
    if sec < 60 {
        format!("{sec}s")
    } else if sec < 3600 {
        let m = sec / 60;
        let rem = sec % 60;
        if rem > 0 && m < 10 {
            format!("{m}m {rem:02}s")
        } else {
            format!("{m}m")
        }
    } else {
        let h = sec / 3600;
        let m = (sec % 3600) / 60;
        format!("{h}h {m:02}m")
    }
}

pub(super) fn evaluate_session_idle_alerts(
    proj: &str,
    port: u16,
    sessions: &[Value],
    active_calls: &[Value],
    threshold_min: u64,
    lang: &str,
) -> Vec<BackgroundAlert> {
    if threshold_min == 0 || sessions.is_empty() {
        return Vec::new();
    }
    let threshold_sec = threshold_min.saturating_mul(60);
    let active_sids: std::collections::HashSet<&str> = active_calls
        .iter()
        .filter_map(|c| c.get("sessionId").and_then(|v| v.as_str()))
        .filter(|s| !s.is_empty())
        .collect();
    let mut out = Vec::new();
    for s in sessions {
        let calls = s.get("calls").and_then(|v| v.as_u64()).unwrap_or(0);
        let active = s.get("active").and_then(|v| v.as_u64()).unwrap_or(0);
        if calls == 0 || active > 0 {
            continue;
        }
        let sid = s.get("id").and_then(|v| v.as_str()).unwrap_or("");
        if !sid.is_empty() && active_sids.contains(sid) {
            continue;
        }
        let idle_sec = s.get("idleSec").and_then(|v| v.as_u64()).unwrap_or(0);
        if idle_sec < threshold_sec {
            continue;
        }
        let agent = s
            .get("displayName")
            .and_then(|v| v.as_str())
            .filter(|x| !x.is_empty())
            .or_else(|| s.get("label").and_then(|v| v.as_str()))
            .unwrap_or("Agent")
            .to_string();
        let last_tool = s
            .get("lastTool")
            .and_then(|v| v.as_str())
            .filter(|x| !x.is_empty())
            .unwrap_or("MCP")
            .to_string();
        let dur = format_idle_duration_compact(idle_sec);
        let title = translate_ui_text(
            lang,
            "nat.rs.notif_idle_title",
            &[("project", proj.to_string())],
        );
        let body = translate_ui_text(
            lang,
            "nat.rs.notif_idle_body",
            &[
                ("agent", agent),
                ("dur", dur),
                ("tool", last_tool),
            ],
        );
        out.push(BackgroundAlert {
            key: format!("idle:{port}:{sid}:{calls}"),
            title,
            body,
            critical: false,
            session: sid.to_string(),
        });
    }
    out
}

fn text_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn items<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

fn first_text<'a>(v: &'a Value, keys: [&str; 2]) -> Option<&'a str> {
    keys.into_iter().map(|k| text_of(v, k)).find(|s| !s.is_empty())
}

/// Session id -> display name, from the `sessions` list of a scene or dashboard payload.
fn session_names(payload: &Value) -> HashMap<&str, &str> {
    items(payload, "sessions")
        .iter()
        .filter_map(|s| Some((s.get("id")?.as_str()?, first_text(s, ["displayName", "label"])?)))
        .collect()
}

/// Prefixes `body` with the agent that owns `item`, when known.
fn with_agent(item: &Value, names: &HashMap<&str, &str>, body: String) -> String {
    let agent = first_text(item, ["sessionDisplay", "sessionLabel"])
        .or_else(|| names.get(text_of(item, "sessionId")).copied());
    match agent {
        Some(agent) => format!("{agent} — {body}"),
        None => body,
    }
}

fn project_alert(lang: &str, title_key: &str, proj: &str, key: String, body: String, critical: bool, session: &str) -> BackgroundAlert {
    let title = translate_ui_text(lang, title_key, &[("project", proj.to_string())]);
    BackgroundAlert { key, title, body, critical, session: session.to_string() }
}

/// Pending MCP authorization requests (request_access, run_task, ext_call).
pub(super) fn access_alerts(proj: &str, port: u16, scene: &Value, lang: &str) -> Vec<BackgroundAlert> {
    let names = session_names(scene);
    items(scene, "accessRequests")
        .iter()
        .filter(|req| text_of(req, "status") == "pending")
        .map(|req| {
            let kind = req.get("kind").and_then(Value::as_str).unwrap_or("access");
            let mut detail = format!("[{kind}] {}", text_of(req, "target"));
            let reason = text_of(req, "reason");
            if !reason.is_empty() {
                detail = format!("{detail} - {reason}");
            }
            let key = format!("access:{port}:{}", text_of(req, "id"));
            project_alert(lang, "nat.rs.notif_access_title", proj, key, with_agent(req, &names, detail), true, text_of(req, "sessionId"))
        })
        .collect()
}

/// Active calls running longer than their tool normally does.
fn stuck_call_alerts(proj: &str, port: u16, dash: &Value, lang: &str) -> Vec<BackgroundAlert> {
    let names = session_names(dash);
    let now = chrono::Utc::now();
    let mut out = Vec::new();
    for call in items(dash, "activeCalls") {
        let ms = call.get("ms").and_then(Value::as_u64).filter(|&m| m > 0).unwrap_or_else(|| {
            chrono::DateTime::parse_from_rfc3339(text_of(call, "debut"))
                .map(|dt| (now - dt.with_timezone(&chrono::Utc)).num_milliseconds().max(0) as u64)
                .unwrap_or(0)
        });
        let tool = call.get("tool").and_then(Value::as_str).unwrap_or("tool");
        let threshold_ms = match tool {
            "execute_command" | "interact_job" | "run_task" | "git_push" | "batch" | "ext_call" | "start_job" => 180_000,
            _ => 90_000,
        };
        if ms < threshold_ms {
            continue;
        }
        let id = call.get("id").and_then(Value::as_u64).unwrap_or(0);
        let target = call.get("cible").or_else(|| call.get("target")).and_then(Value::as_str).unwrap_or("");
        let body = translate_ui_text(
            lang,
            "nat.rs.notif_stuck_body",
            &[
                ("tool", tool.to_string()),
                ("target", target.chars().take(80).collect()),
                ("sec", (ms / 1000).to_string()),
            ],
        );
        // Same key as the dashboard banner (`evaluerAlertesBlocage`).
        let sid = text_of(call, "sessionId");
        let key = if id > 0 { format!("stuck:{port}:{sid}:{id}") } else { format!("stuck:{port}:{sid}:{tool}") };
        out.push(project_alert(lang, "nat.rs.notif_stuck_title", proj, key, with_agent(call, &names, body), false, sid));
    }
    out
}

/// Four or more consecutive failures in one session, the latest within two minutes.
fn error_streak_alerts(proj: &str, port: u16, dash: &Value, lang: &str) -> Vec<BackgroundAlert> {
    let names = session_names(dash);
    // `recentCalls` is newest first.
    let mut by_session: HashMap<&str, Vec<&Value>> = HashMap::new();
    for call in items(dash, "recentCalls") {
        by_session.entry(text_of(call, "sessionId")).or_default().push(call);
    }
    let mut out = Vec::new();
    for (sid, calls) in by_session {
        let streak = calls
            .iter()
            .take(6)
            .take_while(|c| c.get("ok").and_then(Value::as_bool) == Some(false))
            .count();
        let recent = chrono::DateTime::parse_from_rfc3339(text_of(calls[0], "ts"))
            .is_ok_and(|dt| (chrono::Utc::now() - dt.with_timezone(&chrono::Utc)).num_seconds() <= 120);
        if streak < 4 || !recent {
            continue;
        }
        let body = translate_ui_text(
            lang,
            "ui.notif.repeated_errors",
            &[
                ("agent", names.get(sid).copied().unwrap_or("Agent").to_string()),
                ("count", streak.to_string()),
                ("tool", calls[0].get("tool").and_then(Value::as_str).unwrap_or("tool").to_string()),
            ],
        );
        // Keyed by session, not by call: one alert per streak, not one per new failure.
        let key = format!("errstreak:{port}:{sid}");
        out.push(project_alert(lang, "nat.rs.notif_blocked_title", proj, key, body, true, sid));
    }
    out
}

/// Everything blocking that one instance dashboard reports: tunnel, stuck calls, error streaks, idle agents.
pub(super) fn dashboard_alerts(proj: &str, port: u16, dash: &Value, idle_alert_min: u64, lang: &str) -> Vec<BackgroundAlert> {
    let mut out = Vec::new();
    let tunnel_error = text_of(dash, "tunnelError").trim();
    if !tunnel_error.is_empty() {
        let key = format!("tunnel:{port}:{tunnel_error}");
        out.push(project_alert(lang, "nat.rs.notif_blocked_title", proj, key, tunnel_error.to_string(), true, ""));
    }
    out.extend(stuck_call_alerts(proj, port, dash, lang));
    out.extend(error_streak_alerts(proj, port, dash, lang));
    out.extend(evaluate_session_idle_alerts(
        proj,
        port,
        items(dash, "sessions"),
        items(dash, "activeCalls"),
        idle_alert_min,
        lang,
    ));
    out
}

async fn admin_get_json(client: &reqwest::Client, inst: &AdminRecord, path: &str) -> Option<Value> {
    client
        .get(format!("http://127.0.0.1:{}{path}", inst.port))
        .header("X-Easy-Mcp-Admin", &inst.admin)
        .send()
        .await
        .ok()?
        .json()
        .await
        .ok()
}

/// Inspects all running MCP instances for pending authorization requests or blocking conditions
/// (works even when the native window is hidden in the system tray).
/// Returns the pending request count (for the tray tooltip) and the alerts the user wants to see.
pub async fn poll_background_alerts(lang: &str) -> (usize, Vec<BackgroundAlert>) {
    let running = list_running_instances();
    if running.is_empty() {
        return (0, Vec::new());
    }
    let ui_prefs = load_json_object(&easy_mcp_home().join("interface.json"));
    let notifs_enabled = parse_notif_sound_enabled(&ui_prefs);
    let ask_notifs_enabled = parse_notif_on_agent_ask(&ui_prefs);
    let idle_alert_min = parse_agent_idle_alert_min(&ui_prefs);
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
    // Asked together: one after the other, ten projects kept the program busy for a good part of the five seconds.
    let answers = futures_util::future::join_all(running.iter().map(|inst| async move {
        tokio::join!(
            admin_get_json(client, inst, "/api/scene?depuis=999999999&arbre=0"),
            admin_get_json(client, inst, "/api/dashboard")
        )
    }))
    .await;
    for (inst, (scene, dash)) in running.iter().zip(answers) {
        let proj = Path::new(&inst.project)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("rebound-mcp");
        if let Some(scene) = scene {
            let pending = access_alerts(proj, inst.port, &scene, lang);
            pending_total += pending.len();
            if ask_notifs_enabled {
                alerts.extend(pending);
            }
        }
        if let Some(dash) = dash {
            alerts.extend(dashboard_alerts(proj, inst.port, &dash, idle_alert_min, lang));
        }
    }
    if !notifs_enabled {
        alerts.clear();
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
    let running = list_running_instances();
    for inst in load_permanent_instances() {
        if running.iter().any(|r| runs_here(r, &inst)) || !Path::new(&inst.folder).is_dir() {
            continue;
        }
        let tun = effective_tunnel_mode_for_folder(&inst.folder);
        match spawn_permanent_child(&inst) {
            Ok(child) => crate::platform::reap(Ok(child)),
            Err(e) => {
                append_supervisor_log(&format!("Tray start of {} failed: {e}", inst.slug));
                continue;
            }
        }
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
        if let Some(rec) = running.iter().find(|r| runs_here(r, &inst)) {
            let url = format!("http://127.0.0.1:{}/api/shutdown", rec.port);
            let asked = client.post(&url).header("X-Easy-Mcp-Admin", &rec.admin).send().await;
            if !finish_shutdown(rec, asked.is_ok_and(|r| r.status().is_success())).await {
                append_supervisor_log(&format!("Tray stop: {} is still running on port {}", inst.slug, rec.port));
                continue;
            }
            let slug = inst.slug.clone();
            tokio::task::spawn_blocking(move || remove_funnel_path(&slug));
        }
    }
}

pub enum UiBackendStart {
    Started { port: u16, token: String },
    AlreadyRunning,
}

pub(super) type NativeUiHandler = Arc<dyn Fn(NativeUiCommand) + Send + Sync>;

pub(super) fn native_ui_slot() -> &'static Mutex<Option<NativeUiHandler>> {
    static SLOT: OnceLock<Mutex<Option<NativeUiHandler>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

pub fn set_native_ui_handler<F>(handler: F)
where
    F: Fn(NativeUiCommand) + Send + Sync + 'static,
{
    *native_ui_slot().lock().unwrap() = Some(Arc::new(handler));
    set_window_stage(WindowStage::Open);
}

pub fn clear_native_ui_handler() {
    *native_ui_slot().lock().unwrap() = None;
    set_window_stage(WindowStage::Closing);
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
