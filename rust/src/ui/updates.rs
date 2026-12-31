use super::*;

pub(super) fn handle_ui_update_status(state: &UiState) -> Response {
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

pub(super) async fn handle_ui_update_check(state: &UiState) -> Response {
    {
        let mut p = state.update_progress.write().unwrap();
        if !p.active && p.phase == "error" {
            *p = UpdateProgress::default();
        }
    }
    let prefs = load_update_prefs();
    let mut info = check_for_update_with_prefs(&state.http_client, true, &prefs).await;
    let juf = state.just_updated_from.read().unwrap().clone();
    enrich_update_info(&mut info, &juf);
    *state.update_info.write().unwrap() = info.clone();
    Json(info).into_response()
}

pub(super) async fn handle_ui_update_prefs(state: &UiState, method: &Method, body: &[u8]) -> Response {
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

pub(super) async fn handle_ui_update_stage(state: &UiState) -> Response {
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

pub(super) async fn stop_running_permanents_for_update(state: &UiState) -> Vec<String> {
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

/// The swap failed: this version keeps running, so the projects stopped for it come back.
async fn restart_after_failed_update(state: &UiState, stopped_ids: &[String], error: String) {
    let _ = take_relaunch_state();
    for inst in load_permanent_instances().into_iter().filter(|i| stopped_ids.contains(&i.id)) {
        if let Err(e) = start_permanent_instance(state, &inst).await {
            append_supervisor_log(&format!("Restart after failed update: {e}"));
        }
    }
    let mut p = state.update_progress.write().unwrap();
    p.active = false;
    p.phase = "error".to_string();
    p.error = error.clone();
    p.detail = error;
}

pub(super) async fn handle_ui_update_install(state: &UiState) -> Response {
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
            restarted_perm_ids: stopped_ids.clone(),
            created_at: chrono::Utc::now().to_rfc3339(),
        });

        // 3. Swap binary + spawn new process with --wait-pid <current_pid>.
        if let Err(e) = finalize_swap_and_relaunch(
            &staged.0,
            &info_clone.latest_version,
            Some(&st.update_progress),
            true,
        ) {
            restart_after_failed_update(&st, &stopped_ids, e.to_string()).await;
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

pub(super) async fn handle_ui_update_rollback(state: &UiState) -> Response {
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
            restarted_perm_ids: stopped_ids.clone(),
            created_at: chrono::Utc::now().to_rfc3339(),
        });
        if let Err(e) = apply_rollback_and_relaunch(&rb, &backup_path, Some(&st.update_progress), true) {
            restart_after_failed_update(&st, &stopped_ids, e.to_string()).await;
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
