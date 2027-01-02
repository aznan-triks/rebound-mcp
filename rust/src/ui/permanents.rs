use super::*;

/// Held around every load-change-save of the project list, so two actions never overwrite each other.
pub(super) static PERM_LIST_LOCK: Mutex<()> = Mutex::new(());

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
    // The token goes through the environment: arguments are readable by every local user.
    cmd.args(&args)
        .env("EASY_MCP_TOKEN", &inst.token)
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
        if !crate::platform::has_private_console() {
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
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
pub(super) async fn ensure_port_ready_for_start(state: &UiState, port: u16, folder: &str) -> std::result::Result<(), String> {
    if let Some(pid) = crate::platform::listening_pid(port) {
        // Only an orphan of this very project: another data folder may run its own server on this port.
        if crate::platform::is_rebound_mcp_process(pid) && crate::platform::process_has_arg(pid, folder) {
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
    if state.list_instances().iter().any(|r| runs_here(r, inst)) {
        return Ok(());
    }
    ensure_port_ready_for_start(state, inst.port, &inst.folder).await?;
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
            crate::platform::reap(Ok(child));
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    if is_process_alive(child_pid) {
        state.invalidate_instances_cache();
        state.mark_perm_started(inst.port);
        schedule_funnel_refresh(state);
        crate::platform::reap(Ok(child));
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

async fn process_gone_within(pid: u32, limit: Duration) -> bool {
    let _ = tokio::task::spawn_blocking(move || crate::updater::wait_for_pid_exit(pid, limit)).await;
    !is_process_alive(pid)
}

/// Waits for a server asked to stop, and ends it when it does not; false when it is still there.
/// The request is only acknowledged at first: saving sessions and worktrees comes after the answer.
pub(super) async fn finish_shutdown(rec: &AdminRecord, asked: bool) -> bool {
    let pid = rec.pid;
    let mut gone = process_gone_within(pid, Duration::from_secs(if asked { 15 } else { 2 })).await;
    if !gone && pid != std::process::id() && crate::platform::is_rebound_mcp_process(pid) {
        append_supervisor_log(&format!("Server on port {} did not stop, ending process {pid}", rec.port));
        let _ = tokio::task::spawn_blocking(move || crate::platform::kill_process_tree(pid)).await;
        gone = process_gone_within(pid, Duration::from_secs(3)).await;
    }
    if gone {
        let _ = fs::remove_file(crate::config::admin_file(rec.port));
    }
    gone
}

/// Asks a server to stop and returns once its process is really gone.
pub(super) async fn shutdown_and_wait(state: &UiState, rec: &AdminRecord) -> std::result::Result<(), String> {
    let asked = state.call_mcp_admin("shutdown", Some(json!({})), rec.port).await.is_ok();
    let gone = finish_shutdown(rec, asked).await;
    state.invalidate_instances_cache();
    if gone {
        Ok(())
    } else {
        Err(state.t("srv.err.perm_stop_failed", &[("port", rec.port.to_string())]))
    }
}

/// Whether `rec` is the server of this saved project, and not another project that took its port meanwhile.
/// An agent may have moved the server to another folder: the one it was started with still counts.
pub(crate) fn runs_here(rec: &AdminRecord, inst: &PermanentInstance) -> bool {
    rec.port == inst.port
        && (rec.project.is_empty()
            || crate::config::normalize_project_key(Path::new(&rec.project)) == crate::config::normalize_project_key(Path::new(&inst.folder))
            || crate::platform::process_has_arg(rec.pid, &inst.folder))
}

/// Stops the project server on its port. `Ok(false)`: nothing was running.
pub(super) async fn stop_permanent(state: &UiState, inst: &PermanentInstance, slug: &str) -> std::result::Result<bool, String> {
    let port = inst.port;
    state.clear_perm_started(port);
    state.invalidate_instances_cache();
    let mut stopped = false;
    if let Some(rec) = state.pick_instance(port).filter(|r| runs_here(r, inst)) {
        shutdown_and_wait(state, &rec).await?;
        stopped = true;
    } else if let Some(pid) = crate::platform::listening_pid(port) {
        if crate::platform::is_rebound_mcp_process(pid) && crate::platform::process_has_arg(pid, &inst.folder) {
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
    Ok(stopped)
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
            let actif = running.iter().any(|r| runs_here(r, &inst));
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
                    format!("{}/mcp/•••", crate::tunnel::funnel_public_url(&host, &inst.slug))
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
