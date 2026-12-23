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
        });
    }
    out
}

/// Inspects all running MCP instances for pending authorization requests or blocking conditions
/// (works even when the native window is hidden in the system tray).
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
                        if !ask_notifs_enabled {
                            continue;
                        }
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
                if idle_alert_min > 0 {
                    let sess_slice = val
                        .get("sessions")
                        .and_then(|v| v.as_array())
                        .map(|v| v.as_slice())
                        .unwrap_or(&[]);
                    let active_slice = val
                        .get("activeCalls")
                        .and_then(|v| v.as_array())
                        .map(|v| v.as_slice())
                        .unwrap_or(&[]);
                    alerts.extend(evaluate_session_idle_alerts(
                        &proj,
                        inst.port,
                        sess_slice,
                        active_slice,
                        idle_alert_min,
                        lang,
                    ));
                }
            }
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
