use super::*;

pub(super) async fn handle_ui_action(state: &UiState, body: &Bytes) -> Response {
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
            if let Err(e) = write_atomic(
                &supervisor_state_file(),
                serde_json::to_string(&data).unwrap().as_bytes(),
                false,
            ) {
                return save_failed(e);
            }
            Json(json!({
                "ok": true,
                "message": state.t("srv.act.kept", &[("time", until.format("%H:%M").to_string())])
            }))
            .into_response()
        }
        "lien" => {
            let port = b.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
            let Some(inst) = state.pick_instance(port) else {
                return Json(json!({ "ok": false, "message": state.t("srv.err.mcp_not_running", &[]) })).into_response();
            };
            let matching_perm = load_permanent_instances()
                .into_iter()
                .find(|p| runs_here(&inst, p));
            let slug = matching_perm.as_ref().map(|p| p.slug.as_str());
            let tok = matching_perm.as_ref().map(|p| p.token.as_str());
            match resolve_verified_mcp_link(state, &inst, slug, tok).await {
                Ok((link, _)) => {
                    if !copy_to_clipboard(&link) {
                        return Json(json!({ "ok": false, "message": state.t("nat.rs.clip_err", &[]) })).into_response();
                    }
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
            match shutdown_and_wait(state, &inst).await {
                Ok(()) => {
                    // Clean up Tailscale Funnel path if this port belongs to a permanent project.
                    if let Some(perm) = load_permanent_instances().into_iter().find(|p| runs_here(&inst, p)) {
                        let slug_owned = perm.slug;
                        tokio::task::spawn_blocking(move || remove_funnel_path(&slug_owned));
                    }
                    Json(json!({ "ok": true, "message": state.t("srv.act.instance_stopped", &[("port", inst.port.to_string())]) })).into_response()
                }
                Err(e) => Json(json!({ "ok": false, "message": e })).into_response(),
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
                    match cmd.spawn() {
                        Ok(child) => crate::platform::reap(Ok(child)),
                        Err(e) => {
                            let msg = format!("spawn failed ({}): {e}", exe.display());
                            crate::debug_log::error("ui.action", &msg);
                            return Json(json!({ "ok": false, "message": msg })).into_response();
                        }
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
                let _guard = PERM_LIST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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
            if let Err(e) = stop_permanent(state, &inst, &inst.slug).await {
                return Json(json!({ "ok": false, "message": e })).into_response();
            }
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
            if let Err(e) = stop_permanent(state, &inst, &inst.slug).await {
                return Json(json!({ "ok": false, "message": e })).into_response();
            }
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
            let new_slug = slugify_folder(raw_slug);
            let (old_slug, updated) = {
                let _guard = PERM_LIST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                let mut list = load_permanent_instances();
                let Some(pos) = list.iter().position(|i| i.id == id) else {
                    return Json(json!({ "ok": false, "message": state.t("srv.err.perm_not_found", &[]) })).into_response();
                };
                if list.iter().enumerate().any(|(idx, i)| idx != pos && i.slug.eq_ignore_ascii_case(&new_slug)) {
                    return Json(json!({ "ok": false, "message": state.t("srv.err.slug_taken", &[("slug", new_slug)]) })).into_response();
                }
                let old_slug = list[pos].slug.clone();
                if old_slug == new_slug {
                    return Json(json!({ "ok": true, "slug": new_slug, "restarted": false, "message": state.t("srv.act.perm_renamed", &[("slug", old_slug)]) })).into_response();
                }
                list[pos].slug = new_slug.clone();
                let updated = list[pos].clone();
                if let Err(e) = save_permanent_instances(&list) {
                    return Json(json!({ "ok": false, "message": e.to_string() })).into_response();
                }
                (old_slug, updated)
            };
            let was_running = state.list_instances().iter().any(|r| r.port == updated.port);
            let mut restarted = false;
            if was_running {
                let relaunched = match stop_permanent(state, &updated, &old_slug).await {
                    Ok(_) => start_permanent_instance(state, &updated).await,
                    Err(e) => Err(e),
                };
                if let Err(err) = relaunched {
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
            let Some(inst) = load_permanent_instances().into_iter().find(|i| i.id == id) else {
                return Json(json!({ "ok": false, "message": state.t("srv.err.perm_not_found", &[]) })).into_response();
            };
            // Stays listed when it cannot be stopped: a hidden server would keep answering with its token.
            if let Err(e) = stop_permanent(state, &inst, &inst.slug).await {
                return Json(json!({ "ok": false, "message": e })).into_response();
            }
            let _ = fs::remove_file(crate::config::activity_file(inst.port));
            let _ = fs::remove_file(crate::config::admin_file(inst.port));
            {
                let _guard = PERM_LIST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                let mut list = load_permanent_instances();
                list.retain(|i| i.id != inst.id);
                if let Err(e) = save_permanent_instances(&list) {
                    return Json(json!({ "ok": false, "message": e.to_string() })).into_response();
                }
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
                if let Err(e) = state.set_ui_prefs_batch(patch) {
                    return save_failed(e);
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
            let _guard = PERM_LIST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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
            let running = state.list_instances();
            let mut started = 0usize;
            let mut errors: Vec<String> = Vec::new();
            for inst in load_permanent_instances() {
                if running.iter().any(|r| runs_here(r, &inst)) || !Path::new(&inst.folder).is_dir() {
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
            let mut errors = Vec::new();
            for inst in load_permanent_instances() {
                match stop_permanent(state, &inst, &inst.slug).await {
                    Ok(true) => stopped += 1,
                    Ok(false) => {}
                    Err(e) => errors.push(e),
                }
            }
            let done = state.t("srv.act.perm_all_stopped", &[("count", stopped.to_string())]);
            let message = std::iter::once(done).chain(errors.iter().cloned()).collect::<Vec<_>>().join(" ; ");
            Json(json!({ "ok": errors.is_empty(), "message": message })).into_response()
        }
        "lien-permanente" => {
            let id = b.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let list = load_permanent_instances();
            let Some(inst) = list.into_iter().find(|i| i.id == id) else {
                return Json(json!({ "ok": false, "message": state.t("srv.err.perm_not_found", &[]) })).into_response();
            };
            let Some(running_rec) = state.list_instances().into_iter().find(|r| runs_here(r, &inst)) else {
                return Json(json!({
                    "ok": false,
                    "message": state.t("srv.err.link_project_stopped", &[("slug", inst.slug)])
                }))
                .into_response();
            };
            match resolve_verified_mcp_link(state, &running_rec, Some(&inst.slug), Some(&inst.token)).await {
                Ok((link, _)) => {
                    if !copy_to_clipboard(&link) {
                        return Json(json!({ "ok": false, "message": state.t("nat.rs.clip_err", &[]) })).into_response();
                    }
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
            let prev_cfg_port = cfg
                .get("ui")
                .and_then(|u| u.get("port"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let prev_cfg_host = cfg
                .get("ui")
                .and_then(|u| u.get("host"))
                .and_then(|v| v.as_str())
                .unwrap_or(state.bind_host.as_str())
                .to_string();
            if let Some(raw_port) = b.get("port") {
                let valid = raw_port
                    .as_u64()
                    .map(|p| p == 0 || (1024..=65535).contains(&p))
                    .unwrap_or(false);
                if !valid {
                    return Json(json!({
                        "ok": false,
                        "message": state.t("srv.err.embed_invalid_port", &[])
                    }))
                    .into_response();
                }
            }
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
                    if port_val != prev_cfg_port
                        && !(port_val > 0 && port_val as u16 == state.port)
                    {
                        restart_required = true;
                    }
                    m.insert("port".into(), json!(port_val));
                }
                if let Some(host_val) = b.get("host").and_then(|v| v.as_str()) {
                    let clean_h = host_val.trim();
                    if !clean_h.is_empty() && !clean_h.contains('\r') && !clean_h.contains('\n') {
                        if clean_h != prev_cfg_host && clean_h != state.bind_host {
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
                .pick_instance(port)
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
            let running = state.list_instances();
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
                if !running.iter().any(|r| runs_here(r, &inst)) {
                    continue;
                }
                let mode = effective_tunnel_mode_for_folder(&inst.folder);
                if mode == "funnel" && cycle_funnel_path(inst.port, &inst.slug).await {
                    repaired += 1;
                    if !host.is_empty() {
                        sync_served_public_url(state, inst.port, &crate::tunnel::funnel_public_url(&host, &inst.slug)).await;
                    }
                } else if mode == "cloudflare" && !target_id.is_empty() {
                    repaired += refresh_cloudflare_instances_filtered(state, Some(inst.port)).await;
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
            match remove_funnel_root_route_detailed().await {
                Ok(()) => {
                    state.root_route_blocked_target.write().unwrap().clear();
                    refresh_funnel_routes(state).await;
                    append_supervisor_log("Removed dead Tailscale root Funnel route /");
                    Json(json!({
                        "ok": true,
                        "message": state.t("srv.act.root_route_removed", &[])
                    }))
                    .into_response()
                }
                Err(reason) => {
                    append_supervisor_log(&format!(
                        "Failed to remove Tailscale root Funnel route /: {reason}"
                    ));
                    Json(json!({
                        "ok": false,
                        "detail": reason,
                        "message": format!(
                            "{} ({reason})",
                            state.t("srv.err.root_route_remove_failed", &[])
                        )
                    }))
                    .into_response()
                }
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
            cmd.stdin(Stdio::null()).kill_on_drop(true);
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
                if let Err(e) = crate::config::update_project_overrides(Path::new(proj), |m| {
                    let rules_val = m.entry("rules").or_insert_with(|| json!({}));
                    if let Some(rmap) = rules_val.as_object_mut() {
                        if let Some(tasks) = rmap.entry("tasks").or_insert_with(|| json!([])).as_array_mut() {
                            tasks.retain(|t| t.get("name").and_then(|x| x.as_str()) != Some(&name));
                            tasks.push(new_task);
                        }
                    }
                }) {
                    return save_failed(e);
                }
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
                if let Err(e) = crate::config::save_config_patch(patch) {
                    return save_failed(e);
                }
            }
            Json(json!({ "ok": true, "recharger": true, "message": state.t("srv.act.task_added", &[("name", name)]) })).into_response()
        }
        "supprimer-tache" => {
            let name = b.get("tache").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let project = b.get("project").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
            if let Some(proj) = project {
                if let Err(e) = crate::config::update_project_overrides(Path::new(proj), |m| {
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
                }) {
                    return save_failed(e);
                }
            } else {
                let mut cfg = load_config();
                if let Some(tasks) = cfg.get_mut("rules").and_then(|r| r.get_mut("tasks")).and_then(|t| t.as_array_mut()) {
                    tasks.retain(|t| t.get("name").and_then(|x| x.as_str()) != Some(&name));
                }
                let mut patch = Map::new();
                if let Some(r) = cfg.get("rules") {
                    patch.insert("rules".into(), r.clone());
                }
                if let Err(e) = crate::config::save_config_patch(patch) {
                    return save_failed(e);
                }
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
                if let Err(e) = crate::config::update_project_overrides(Path::new(proj), |m| {
                    let ms = m.entry("mcpServers".to_string()).or_insert_with(|| Value::Object(Map::new()));
                    if !ms.is_object() {
                        *ms = Value::Object(Map::new());
                    }
                    if let Some(map) = ms.as_object_mut() {
                        for (name, val) in to_save {
                            map.insert(name, val);
                        }
                    }
                }) {
                    return save_failed(e);
                }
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
                if let Err(e) = crate::config::save_config_patch(patch) {
                    return save_failed(e);
                }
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
                if let Err(e) = crate::config::update_project_overrides(Path::new(proj), |m| {
                    let ms = m.entry("mcpServers".to_string()).or_insert_with(|| Value::Object(Map::new()));
                    if !ms.is_object() {
                        *ms = Value::Object(Map::new());
                    }
                    if let Some(map) = ms.as_object_mut() {
                        for (name, val) in to_save {
                            map.insert(name, val);
                        }
                    }
                }) {
                    return save_failed(e);
                }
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
                if let Err(e) = crate::config::save_config_patch(patch) {
                    return save_failed(e);
                }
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
                if let Err(e) = crate::config::update_project_overrides(Path::new(proj), |m| {
                    let ms = m.entry("mcpServers".to_string()).or_insert_with(|| Value::Object(Map::new()));
                    if !ms.is_object() {
                        *ms = Value::Object(Map::new());
                    }
                    if let Some(map) = ms.as_object_mut() {
                        map.insert(nm, val);
                    }
                }) {
                    return save_failed(e);
                }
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
                if let Err(e) = crate::config::save_config_patch(patch) {
                    return save_failed(e);
                }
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
                if let Err(e) = crate::config::update_project_overrides(Path::new(proj), |m| {
                    let ms = m.entry("mcpServers".to_string()).or_insert_with(|| Value::Object(Map::new()));
                    if !ms.is_object() {
                        *ms = Value::Object(Map::new());
                    }
                    if let Some(map) = ms.as_object_mut() {
                        map.insert(nm, val);
                    }
                }) {
                    return save_failed(e);
                }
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
                if let Err(e) = crate::config::save_config_patch(patch) {
                    return save_failed(e);
                }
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
                if let Err(e) = crate::config::update_project_overrides(Path::new(proj), |m| {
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
                }) {
                    return save_failed(e);
                }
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
                    if let Err(e) = crate::config::save_config_patch(patch) {
                        return save_failed(e);
                    }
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
                if let Err(e) = crate::config::update_project_overrides(Path::new(proj), |m| {
                    if let Some(map) = m.get_mut("mcpServers").and_then(|v| v.as_object_mut()) {
                        map.remove(&nm);
                    }
                }) {
                    return save_failed(e);
                }
            } else {
                let mut cfg = load_config();
                if let Some(map) = cfg.get_mut("mcpServers").and_then(|v| v.as_object_mut()) {
                    map.remove(&name);
                }
                let mut patch = Map::new();
                if let Some(m) = cfg.get("mcpServers") {
                    patch.insert("mcpServers".into(), m.clone());
                }
                if let Err(e) = crate::config::save_config_patch(patch) {
                    return save_failed(e);
                }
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
                if let Err(e) = crate::config::update_project_overrides(Path::new(proj), |m| {
                    let ls = m.entry("lspServers".to_string()).or_insert_with(|| Value::Object(Map::new()));
                    if !ls.is_object() {
                        *ls = Value::Object(Map::new());
                    }
                    if let Some(map) = ls.as_object_mut() {
                        map.insert(nm, val);
                    }
                }) {
                    return save_failed(e);
                }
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
                if let Err(e) = crate::config::save_config_patch(patch) {
                    return save_failed(e);
                }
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
                if let Err(e) = crate::config::update_project_overrides(Path::new(proj), |m| {
                    let ls = m.entry("lspServers".to_string()).or_insert_with(|| Value::Object(Map::new()));
                    if !ls.is_object() {
                        *ls = Value::Object(Map::new());
                    }
                    if let Some(map) = ls.as_object_mut() {
                        map.insert(nm, val);
                    }
                }) {
                    return save_failed(e);
                }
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
                if let Err(e) = crate::config::save_config_patch(patch) {
                    return save_failed(e);
                }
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
                if let Err(e) = crate::config::update_project_overrides(Path::new(proj), |m| {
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
                }) {
                    return save_failed(e);
                }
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
                    if let Err(e) = crate::config::save_config_patch(patch) {
                        return save_failed(e);
                    }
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
                if let Err(e) = crate::config::update_project_overrides(Path::new(proj), |m| {
                    if let Some(map) = m.get_mut("lspServers").and_then(|v| v.as_object_mut()) {
                        map.remove(&nm);
                    }
                }) {
                    return save_failed(e);
                }
            } else {
                let mut cfg = load_config();
                if let Some(map) = cfg.get_mut("lspServers").and_then(|v| v.as_object_mut()) {
                    map.remove(&name);
                }
                let mut patch = Map::new();
                if let Some(m) = cfg.get("lspServers") {
                    patch.insert("lspServers".into(), m.clone());
                }
                if let Err(e) = crate::config::save_config_patch(patch) {
                    return save_failed(e);
                }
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
            let auto_open = b.get("autoOpen").and_then(|v| v.as_bool()).unwrap_or(false);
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
            if let Some(target) = b
                .get("browser")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| {
                    !s.is_empty()
                        && !s.eq_ignore_ascii_case("all")
                        && !s.eq_ignore_ascii_case("auto")
                })
            {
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
        "aistudio-open-ext-dir" => {
            let dev_ext = state.repo_root.join("extensions").join("aistudio-bridge");
            let ext_dir = if dev_ext.join("manifest.json").is_file() {
                dev_ext
            } else {
                crate::aistudio::sync_unpacked_extension_dir()
            };
            crate::aistudio::sync_extension_bridge_config(state.port, &state.ext_token, &state.repo_root);
            open_folder_in_explorer(&ext_dir);
            Json(json!({ "ok": true, "dir": ext_dir.to_string_lossy() })).into_response()
        }
        "aistudio-open-firefox-ext-dir" => {
            let ff_dir = crate::aistudio::sync_unpacked_firefox_extension_dir();
            crate::aistudio::sync_extension_bridge_config(state.port, &state.ext_token, &state.repo_root);
            let package = crate::aistudio::firefox_package_path();
            open_folder_in_explorer(package.parent().filter(|d| d.is_dir()).unwrap_or(&ff_dir));
            Json(json!({ "ok": true, "dir": ff_dir.to_string_lossy(), "package": package.to_string_lossy() })).into_response()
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
            for (idx, item) in raw_tasks.iter().take(10).enumerate() {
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
        "restaurer" => {
            let cfg_p = config_file();
            let bac_p = crate::config::sandbox_config_file();
            let snap = &state.initial_config_snapshot;
            if let Some(ref bytes) = snap.easy_bytes {
                if let Some(parent) = cfg_p.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                if let Err(e) = write_atomic(&cfg_p, bytes, false) {
                    return Json(json!({ "ok": false, "message": e.to_string() })).into_response();
                }
            } else if cfg_p.is_file() {
                if let Err(e) = write_atomic(&cfg_p, b"{}\n", false) {
                    return save_failed(e);
                }
            }
            if let Some(ref bytes) = snap.bac_bytes {
                if let Some(parent) = bac_p.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                if let Err(e) = write_atomic(&bac_p, bytes, false) {
                    return Json(json!({ "ok": false, "message": e.to_string() })).into_response();
                }
            } else if bac_p.is_file() {
                if let Err(e) = write_atomic(&bac_p, b"{}\n", false) {
                    return save_failed(e);
                }
            }
            crate::config::invalidate_config_caches();
            notify_native_ui(NativeUiCommand::SyncTray);
            sync_live_project_settings(state, None).await;
            Json(json!({
                "ok": true,
                "recharger": true,
                "message": state.t("srv.act.restored", &[])
            }))
            .into_response()
        }
        "aistudio-swarm-stop" => {
            let res = state.aistudio.stop_swarm();
            Json(json!({ "ok": true, "result": res, "status": state.aistudio.status_json().await })).into_response()
        }
        _ => Json(json!({ "ok": false, "message": state.t("srv.err.unknown_action", &[("name", nom.to_string())]) })).into_response(),
    }
}

