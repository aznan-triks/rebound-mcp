use super::*;

pub(super) fn find_free_port(start: u16) -> u16 {
    for p in start..=start.saturating_add(50) {
        if std::net::TcpListener::bind(("127.0.0.1", p)).is_ok() {
            return p;
        }
    }
    start
}

pub(super) fn resolve_rebound_exe_from(current: &Path, extra_dirs: &[PathBuf]) -> std::result::Result<PathBuf, String> {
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

pub(super) fn resolve_rebound_exe() -> std::result::Result<PathBuf, String> {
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

pub(super) fn spawn_permanent_child(inst: &PermanentInstance) -> std::result::Result<std::process::Child, String> {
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
pub(super) async fn ensure_port_ready_for_start(state: &UiState, port: u16) -> std::result::Result<(), String> {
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

pub(super) async fn start_permanent_instance(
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

pub(super) async fn stop_permanent_by_port(state: &UiState, port: u16, slug: &str) -> bool {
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

pub(super) fn build_permanentes_json(state: &UiState, running: &[AdminRecord]) -> Vec<Value> {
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
            let has_custom_icon = crate::icon::has_project_icon(Path::new(&inst.folder));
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
                "hasCustomIcon": has_custom_icon,
            })
        })
        .collect()
}
