use super::*;

pub(super) async fn handle_ui_doctor() -> Response {
    let report = crate::sandbox::build_doctor_report().await;
    Json(report).into_response()
}

pub(super) fn strip_sensitive_backup_fields(cfg: &mut Map<String, Value>) {
    cfg.remove("token");
    cfg.remove("adminToken");
    cfg.remove("apiKey");
    if let Some(ui) = cfg.get_mut("ui").and_then(|v| v.as_object_mut()) {
        ui.remove("readOnlyToken");
    }
}

/// Backups never carry secrets: a restore keeps the ones in use here.
pub(super) fn keep_sensitive_fields(current: &Map<String, Value>, next: &mut Map<String, Value>) {
    for k in ["token", "adminToken", "apiKey"] {
        if let Some(v) = current.get(k) {
            next.insert(k.to_string(), v.clone());
        }
    }
    if let Some(v) = current.get("ui").and_then(|u| u.get("readOnlyToken")) {
        if let Some(ui) = next.entry("ui").or_insert_with(|| json!({})).as_object_mut() {
            ui.insert("readOnlyToken".to_string(), v.clone());
        }
    }
}

pub(super) async fn build_widgets_summary(state: &UiState, project_filter: Option<&str>) -> Value {
    let filter_clean = project_filter.map(str::trim).filter(|s| !s.is_empty());
    let running = state.list_instances();
    let perms = load_permanent_instances();
    let mut projects_out: Vec<Value> = Vec::new();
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
        let name = Path::new(&perm.folder)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&perm.slug);
        if !matches_filter(&perm.slug, name, perm.port) {
            continue;
        }
        let rec = running.iter().find(|r| runs_here(r, &perm));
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
        if perms.iter().any(|p| runs_here(rec, p)) {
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

pub(super) async fn handle_ui_widgets_summary(state: &UiState, query: &HashMap<String, String>) -> Response {
    let filter = query.get("project").map(String::as_str);
    let summary = build_widgets_summary(state, filter).await;
    Json(summary).into_response()
}

pub(super) fn parse_port_seq_map(raw: Option<&str>) -> HashMap<u16, u64> {
    let mut map = HashMap::new();
    let Some(s) = raw else { return map };
    for tok in s.split(',') {
        let tok = tok.trim();
        if let Some((p_str, seq_str)) = tok.split_once(':') {
            if let (Ok(port), Ok(seq)) = (p_str.trim().parse::<u16>(), seq_str.trim().parse::<u64>()) {
                if port > 0 {
                    map.insert(port, seq);
                }
            }
        }
    }
    map
}

pub(super) fn parse_port_set(raw: Option<&str>) -> std::collections::HashSet<u16> {
    let mut set = std::collections::HashSet::new();
    let Some(s) = raw else { return set };
    for tok in s.split(',') {
        if let Ok(port) = tok.trim().parse::<u16>() {
            if port > 0 {
                set.insert(port);
            }
        }
    }
    set
}

pub(super) async fn build_multi_activity_snapshot(state: &UiState, exclude_port: Option<u16>) -> Value {
    let running: Vec<AdminRecord> = state
        .list_instances()
        .into_iter()
        .filter(|r| Some(r.port) != exclude_port)
        .collect();
    let futs = running.into_iter().map(|inst| {
        let st = state.clone();
        async move {
            let active_calls = match st.call_mcp_admin("dashboard", None, inst.port).await {
                Ok(Some(d)) => d["activeCalls"].as_array().map(|a| a.len()).unwrap_or(0),
                _ => 0,
            };
            (inst.port, inst.project, active_calls)
        }
    });
    let results = futures_util::future::join_all(futs).await;
    let active: Vec<Value> = results
        .into_iter()
        .filter(|(_, _, n)| *n > 0)
        .map(|(port, dossier, active_calls)| {
            json!({
                "port": port,
                "dossier": dossier,
                "activeCalls": active_calls,
            })
        })
        .collect();
    json!({
        "ok": true,
        "mode": "activity",
        "active": active,
    })
}

pub(super) async fn build_multi_full_snapshot(
    state: &UiState,
    seqs: &mut HashMap<u16, u64>,
    need_trees: &mut std::collections::HashSet<u16>,
    read_only_auth: bool,
) -> (Value, bool, bool) {
    let running = state.list_instances();
    let alive_ports: std::collections::HashSet<u16> = running.iter().map(|r| r.port).collect();
    seqs.retain(|p, _| alive_ports.contains(p));
    need_trees.retain(|p| alive_ports.contains(p));

    let futs = running.into_iter().map(|inst| {
        let st = state.clone();
        let depuis = seqs.get(&inst.port).copied().unwrap_or(0);
        let arbre = need_trees.contains(&inst.port);
        async move {
            let (mcp, scene) = tokio::join!(
                build_ui_mcp_lite_for_instance(&st, &inst, read_only_auth),
                fetch_instance_scene_json(&st, &inst, depuis, arbre, true)
            );
            (inst, mcp, scene)
        }
    });
    let results = futures_util::future::join_all(futs).await;

    let mut items = Vec::with_capacity(results.len());
    let mut any_active = false;
    let mut any_scene_delta = false;
    for (inst, mcp, scene) in results {
        if let Some(ref m) = mcp {
            if m.get("enCours").and_then(|v| v.as_array()).is_some_and(|a| !a.is_empty()) {
                any_active = true;
            }
        }
        if let Some(ref s) = scene {
            if let Some(next_seq) = s.get("seq").and_then(|v| v.as_u64()) {
                seqs.insert(inst.port, next_seq);
            }
            if s.get("arbre").and_then(|v| v.as_array()).is_some() {
                need_trees.remove(&inst.port);
                any_scene_delta = true;
            }
            if s.get("evenements").and_then(|v| v.as_array()).is_some_and(|a| !a.is_empty()) {
                any_active = true;
                any_scene_delta = true;
            }
        }
        items.push(json!({
            "port": inst.port,
            "dossier": inst.project,
            "sandbox": inst.sandbox,
            "mcp": mcp,
            "scene": scene,
        }));
    }

    let payload = json!({
        "ok": true,
        "mode": "full",
        "active": any_active,
        "items": items,
    });
    (payload, any_active, any_scene_delta)
}

pub(super) async fn handle_ui_multi_sync(
    state: &UiState,
    query: &HashMap<String, String>,
    read_only_auth: bool,
) -> Response {
    let mode = query.get("mode").map(String::as_str).unwrap_or("full");
    if mode == "activity" {
        let exclude = query.get("exclude").and_then(|s| s.parse::<u16>().ok()).filter(|&p| p > 0);
        let payload = build_multi_activity_snapshot(state, exclude).await;
        return Json(payload).into_response();
    }
    let mut seqs = parse_port_seq_map(query.get("seqs").map(String::as_str));
    let mut trees = parse_port_set(query.get("trees").map(String::as_str));
    let (payload, _, _) = build_multi_full_snapshot(state, &mut seqs, &mut trees, read_only_auth).await;
    Json(payload).into_response()
}

pub(super) fn handle_ui_events(
    state: &UiState,
    query: &HashMap<String, String>,
    read_only_auth: bool,
) -> Response {
    let scope = query.get("scope").map(String::as_str).unwrap_or("summary");
    if scope == "multi" {
        let mode = query.get("mode").map(String::as_str).unwrap_or("full").to_string();
        let custom_interval = query
            .get("interval")
            .and_then(|s| s.parse::<u64>().ok())
            .map(|ms| ms.clamp(700, 15000));
        let exclude_port = query
            .get("exclude")
            .and_then(|s| s.parse::<u16>().ok())
            .filter(|&p| p > 0);
        let init_seqs = parse_port_seq_map(query.get("seqs").map(String::as_str));
        let init_trees = parse_port_set(query.get("trees").map(String::as_str));
        let st = state.clone();

        if mode == "activity" {
            let interval_ms = custom_interval.unwrap_or(2400);
            let stream = futures_util::stream::unfold(
                (st, exclude_port, interval_ms, true, String::new()),
                |(st, exclude_port, interval_ms, first, prev_json)| async move {
                    if !first {
                        tokio::time::sleep(Duration::from_millis(interval_ms)).await;
                    }
                    let snap = build_multi_activity_snapshot(&st, exclude_port).await;
                    let payload = serde_json::to_string(&snap).unwrap_or_else(|_| "{}".to_string());
                    let ev = if first || payload != prev_json {
                        Event::default().event("multi").data(payload.clone())
                    } else {
                        Event::default().comment("ping")
                    };
                    Some((
                        Ok::<Event, std::convert::Infallible>(ev),
                        (st, exclude_port, interval_ms, false, payload),
                    ))
                },
            );
            return Sse::new(stream)
                .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)).text("keepalive"))
                .into_response();
        }

        let stream = futures_util::stream::unfold(
            (st, init_seqs, init_trees, read_only_auth, custom_interval, true, false, String::new()),
            |(st, mut seqs, mut need_trees, ro, custom_interval, first, prev_active, prev_sig)| async move {
                if !first {
                    let wait_ms = custom_interval.unwrap_or(if prev_active { 900 } else { 2400 });
                    tokio::time::sleep(Duration::from_millis(wait_ms)).await;
                }
                let (snap, any_active, any_scene_delta) =
                    build_multi_full_snapshot(&st, &mut seqs, &mut need_trees, ro).await;
                let sig = serde_json::to_string(&snap).unwrap_or_else(|_| "{}".to_string());
                let ev = if first || any_active || any_scene_delta || sig != prev_sig {
                    Event::default().event("multi").data(sig.clone())
                } else {
                    Event::default().comment("ping")
                };
                Some((
                    Ok::<Event, std::convert::Infallible>(ev),
                    (st, seqs, need_trees, ro, custom_interval, false, any_active, sig),
                ))
            },
        );
        return Sse::new(stream)
            .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)).text("keepalive"))
            .into_response();
    }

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

pub(super) fn handle_ui_embed_catalog(state: &UiState, scope: AuthScope) -> Response {
    let ro_tok = configured_read_only_token();
    let live_instances = state.list_instances();
    let mut seen_ports: std::collections::HashSet<u16> = std::collections::HashSet::new();
    let mut projects: Vec<Value> = load_permanent_instances()
        .into_iter()
        .map(|p| {
            let active = live_instances.iter().find(|r| runs_here(r, &p));
            if active.is_some() {
                seen_ports.insert(p.port);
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
                "port": p.port,
                "active": active.is_some(),
            })
        })
        .collect();
    for rec in &live_instances {
        if seen_ports.insert(rec.port) {
            let name = Path::new(&rec.project)
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("project")
                .to_string();
            projects.push(json!({
                "slug": slugify_folder(&rec.project),
                "name": name,
                "port": rec.port,
                "active": true,
            }));
        }
    }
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

pub(super) fn handle_ui_config_backup(state: &UiState) -> Response {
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

pub(super) fn handle_ui_config_restore(state: &UiState, body: &Bytes) -> Response {
    let Ok(val) = serde_json::from_slice::<Value>(body) else {
        return Json(json!({ "ok": false, "message": state.t("srv.err.backup_invalid", &[]) })).into_response();
    };
    if val.get("format").and_then(|v| v.as_str()) != Some("rebound-mcp-backup") {
        return Json(json!({ "ok": false, "message": state.t("srv.err.backup_invalid", &[]) })).into_response();
    }
    let mut config_restored = false;
    let mut sandbox_restored = false;
    let mut projects_added = 0usize;
    let mut errors: Vec<String> = Vec::new();

    if let Some(cfg_obj) = val.get("config").and_then(|v| v.as_object()) {
        let mut next = cfg_obj.clone();
        strip_sensitive_backup_fields(&mut next);
        keep_sensitive_fields(&load_config(), &mut next);
        let cfg_p = config_file();
        crate::config::keep_backup(&cfg_p);
        if let Ok(bytes) = serde_json::to_vec_pretty(&Value::Object(next)) {
            match write_atomic(&cfg_p, &bytes, false) {
                Ok(()) => {
                    crate::config::invalidate_config_caches();
                    config_restored = true;
                }
                Err(e) => errors.push(e.to_string()),
            }
        }
    }

    if let Some(bac_obj) = val.get("sandboxConfig").and_then(|v| v.as_object()) {
        if !bac_obj.is_empty() {
            let bac_p = state.repo_root.join("bac-a-sable").join("config.json");
            if let Some(parent) = bac_p.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if load_json_object(&bac_p) == *bac_obj {
                sandbox_restored = true;
            } else if let Ok(bytes) = serde_json::to_vec_pretty(&Value::Object(bac_obj.clone())) {
                crate::config::keep_backup(&bac_p);
                match write_atomic(&bac_p, &bytes, false) {
                    Ok(()) => sandbox_restored = true,
                    Err(e) => errors.push(e.to_string()),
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
        if let Some(theme) = prefs_obj.get("theme").and_then(|v| v.as_str()) {
            allowed.insert("theme".into(), json!(theme));
        }
        let lang = prefs_obj.get("langue").filter(|v| *v == "fr" || *v == "en");
        if let Some(lang) = lang {
            allowed.insert("langue".into(), lang.clone());
        }
        match state.set_ui_prefs_batch(allowed) {
            Ok(()) => {
                if lang.is_some() {
                    notify_native_ui(NativeUiCommand::RefreshLang);
                }
            }
            Err(e) => errors.push(e.to_string()),
        }
    }

    if let Some(projs) = val.get("projects").and_then(|v| v.as_array()) {
        let _guard = PERM_LIST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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
            if let Err(e) = save_permanent_instances(&list) {
                projects_added = 0;
                errors.push(e.to_string());
            }
        }
    }

    let message = if errors.is_empty() {
        state.t("srv.act.backup_restored", &[("projects", projects_added.to_string())])
    } else {
        errors.join(" ; ")
    };
    Json(json!({
        "ok": errors.is_empty(),
        "configRestored": config_restored,
        "sandboxRestored": sandbox_restored,
        "projectsAdded": projects_added,
        "message": message
    }))
    .into_response()
}
