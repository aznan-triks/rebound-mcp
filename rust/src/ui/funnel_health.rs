use super::*;

pub(super) const FUNNEL_REPAIR_BASE_BACKOFF_SECS: u64 = 30;
pub(super) const FUNNEL_REPAIR_MAX_BACKOFF_SECS: u64 = 600;
pub(super) const PERM_TUNNEL_GRACE_SECS: u64 = 20;

pub(super) fn is_in_tunnel_grace(started_at: Option<Instant>, now: Instant) -> bool {
    started_at
        .map(|t| now.saturating_duration_since(t) < Duration::from_secs(PERM_TUNNEL_GRACE_SECS))
        .unwrap_or(false)
}

pub(super) fn schedule_funnel_refresh(state: &UiState) {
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
pub(super) struct FunnelRepairTracker {
    pub(super) entries: HashMap<String, (u32, Instant)>,
}

impl FunnelRepairTracker {
    pub(super) fn backoff_duration(failures: u32) -> Duration {
        let shift = failures.saturating_sub(1).min(5);
        let secs = (FUNNEL_REPAIR_BASE_BACKOFF_SECS << shift).min(FUNNEL_REPAIR_MAX_BACKOFF_SECS);
        Duration::from_secs(secs)
    }

    pub(super) fn should_attempt(&self, id: &str, now: Instant) -> bool {
        match self.entries.get(id) {
            Some((_, next_attempt)) => now >= *next_attempt,
            None => true,
        }
    }

    pub(super) fn record_failure(&mut self, id: &str, now: Instant) -> Duration {
        let failures = self
            .entries
            .get(id)
            .map(|(f, _)| f.saturating_add(1))
            .unwrap_or(1);
        let wait = Self::backoff_duration(failures);
        self.entries.insert(id.to_string(), (failures, now + wait));
        wait
    }

    pub(super) fn reset(&mut self, id: &str) {
        self.entries.remove(id);
    }

    pub(super) fn retain_active(&mut self, active_ids: &std::collections::HashSet<String>) {
        self.entries.retain(|k, _| active_ids.contains(k));
    }
}

pub(super) fn has_funnel_route(routes: &[(u16, String, u16)], port: u16, slug: &str) -> bool {
    let expected = format!("/{slug}");
    routes
        .iter()
        .any(|(_, mount, lp)| *lp == port && mount == &expected)
}

pub(super) fn has_funnel_route_for(routes: &[(u16, String, u16)], port: u16, expected_slug: Option<&str>) -> bool {
    match expected_slug.filter(|s| !s.trim().is_empty()) {
        Some(slug) => has_funnel_route(routes, port, slug),
        None => routes.iter().any(|(_, _, lp)| *lp == port),
    }
}

pub(super) fn tailscale_refresh_on_launch_enabled() -> bool {
    load_config()
        .get("tailscaleRefreshOnLaunch")
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

pub(super) fn auto_clean_dead_root_funnel_enabled() -> bool {
    load_config()
        .get("autoCleanDeadRootFunnel")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

pub(super) fn has_any_active_funnel(state: &UiState) -> bool {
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

pub(super) fn has_any_active_cloudflare(state: &UiState) -> bool {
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

pub(super) async fn sync_served_public_url(state: &UiState, port: u16, url: &str) {
    if url.is_empty() {
        return;
    }
    let _ = state
        .call_mcp_admin("set-public-url", Some(json!({ "url": url })), port)
        .await;
}

pub(super) async fn refresh_cloudflare_instances_filtered(
    state: &UiState,
    target_port: Option<u16>,
) -> usize {
    let instances = state.list_instances();
    let perms = load_permanent_instances();
    let mut refreshed = 0usize;
    for rec in instances {
        if let Some(tp) = target_port {
            if rec.port != tp {
                continue;
            }
        }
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

pub(super) async fn refresh_cloudflare_instances(state: &UiState) -> usize {
    refresh_cloudflare_instances_filtered(state, None).await
}

pub(super) struct RecoveringFlagGuard {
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
pub(super) async fn reconnect_tailscale_and_routes(state: &UiState) -> (bool, usize, String) {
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

pub(super) fn is_local_rebound_target(target: &str, state: &UiState) -> bool {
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
pub(super) async fn check_root_funnel_conflict(state: &UiState, any_project_route_ok: Option<bool>) {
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
pub(super) async fn verify_and_heal_public_funnel_gateway(state: &UiState, tracker: &mut FunnelRepairTracker) {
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

pub(super) async fn probe_routes_partition<'a>(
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

pub(super) fn effective_tunnel_mode_for_folder(folder: &str) -> String {
    crate::config::effective_tunnel_mode_for_folder(folder)
}

pub(super) async fn auto_repair_permanent_funnel_routes(state: &UiState, tracker: &mut FunnelRepairTracker) {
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

pub(super) async fn refresh_funnel_routes(state: &UiState) {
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
