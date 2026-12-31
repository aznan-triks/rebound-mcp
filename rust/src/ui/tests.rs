use super::*;

#[test]
fn split_cli_args_handles_quotes_and_windows_paths() {
    assert_eq!(
        split_cli_args(r#"-y blender-mcp --dir "C:\My Projects\demo" 'a b'"#),
        vec!["-y", "blender-mcp", "--dir", r"C:\My Projects\demo", "a b"]
    );
}

#[test]
fn filter_ui_prefs_keeps_allowed_and_drops_unknown() {
    let mut raw = Map::new();
    raw.insert("studioMulti".into(), json!(true));
    raw.insert("studioMultiLayout".into(), json!("cols"));
    raw.insert("studioMultiActiveOnly".into(), json!(true));
    raw.insert("activeTab".into(), json!("studio"));
    raw.insert("selectedPort".into(), json!(9494));
    raw.insert("treeWidth".into(), Value::Null);
    raw.insert("callsFilter".into(), json!("errors"));
    raw.insert("unknownKey".into(), json!("nope"));
    raw.insert("theme".into(), json!("injected"));

    let out = filter_ui_prefs(raw);
    assert_eq!(out.get("studioMulti"), Some(&json!(true)));
    assert_eq!(out.get("studioMultiLayout"), Some(&json!("cols")));
    assert_eq!(out.get("studioMultiActiveOnly"), Some(&json!(true)));
    assert_eq!(out.get("activeTab"), Some(&json!("studio")));
    assert_eq!(out.get("selectedPort"), Some(&json!(9494)));
    assert_eq!(out.get("treeWidth"), Some(&Value::Null));
    assert_eq!(out.get("callsFilter"), Some(&json!("errors")));
    assert!(!out.contains_key("unknownKey"));
    assert!(!out.contains_key("theme"));

    let mut onb = Map::new();
    onb.insert("onboardingDone".into(), json!(true));
    onb.insert("settingsView".into(), json!("essential"));
    onb.insert("projectsSort".into(), json!("nom-asc"));
    let out2 = filter_ui_prefs(onb);
    assert_eq!(out2.get("onboardingDone"), Some(&json!(true)));
    assert_eq!(out2.get("settingsView"), Some(&json!("essential")));
    assert_eq!(out2.get("projectsSort"), Some(&json!("nom-asc")));
}

#[test]
fn funnel_repair_tracker_exponential_backoff_and_reset() {
    let mut tracker = FunnelRepairTracker::default();
    let t0 = Instant::now();

    assert!(tracker.should_attempt("inst-1", t0));

    // 1st failure -> 30s
    let w1 = tracker.record_failure("inst-1", t0);
    assert_eq!(w1, Duration::from_secs(30));
    assert!(!tracker.should_attempt("inst-1", t0 + Duration::from_secs(29)));
    assert!(tracker.should_attempt("inst-1", t0 + Duration::from_secs(30)));

    // 2nd failure -> 60s, 3rd -> 120s, 4th -> 240s, 5th -> 480s, 6th+ -> capped at 600s
    assert_eq!(tracker.record_failure("inst-1", t0), Duration::from_secs(60));
    assert_eq!(tracker.record_failure("inst-1", t0), Duration::from_secs(120));
    assert_eq!(tracker.record_failure("inst-1", t0), Duration::from_secs(240));
    assert_eq!(tracker.record_failure("inst-1", t0), Duration::from_secs(480));
    assert_eq!(tracker.record_failure("inst-1", t0), Duration::from_secs(600));
    assert_eq!(tracker.record_failure("inst-1", t0), Duration::from_secs(600));

    // Reset restores immediate retry
    tracker.reset("inst-1");
    assert!(tracker.should_attempt("inst-1", t0));

    // retain_active prunes stopped instances
    tracker.record_failure("inst-1", t0);
    tracker.record_failure("inst-2", t0);
    let active: std::collections::HashSet<String> = ["inst-2".to_string()].into_iter().collect();
    tracker.retain_active(&active);
    assert!(tracker.should_attempt("inst-1", t0));
    assert!(!tracker.should_attempt("inst-2", t0));
}

#[test]
fn has_funnel_route_matches_exact_port_and_slug() {
    let routes = vec![(443, "/easy-mcp".to_string(), 9494)];
    assert!(has_funnel_route(&routes, 9494, "easy-mcp"));
    assert!(!has_funnel_route(&routes, 9495, "easy-mcp"));
    assert!(!has_funnel_route(&routes, 9494, "other"));
}

#[test]
fn tunnel_grace_period_covers_startup_window_and_expires() {
    let t0 = Instant::now();
    assert!(!is_in_tunnel_grace(None, t0));
    assert!(is_in_tunnel_grace(Some(t0), t0));
    assert!(is_in_tunnel_grace(
        Some(t0),
        t0 + Duration::from_secs(PERM_TUNNEL_GRACE_SECS - 1)
    ));
    assert!(!is_in_tunnel_grace(
        Some(t0),
        t0 + Duration::from_secs(PERM_TUNNEL_GRACE_SECS)
    ));
}

#[test]
fn native_ui_handler_dispatches_and_clears() {
    clear_native_ui_handler();
    assert!(!notify_native_ui(NativeUiCommand::SyncTray));

    let received = Arc::new(Mutex::new(Vec::new()));
    let rec_clone = received.clone();
    set_native_ui_handler(move |cmd| {
        rec_clone.lock().unwrap().push(cmd);
    });

    assert!(notify_native_ui(NativeUiCommand::ShowWindow));
    assert!(notify_native_ui(NativeUiCommand::SyncTray));
    assert!(notify_native_ui(NativeUiCommand::RefreshLang));
    assert!(notify_native_ui(NativeUiCommand::QuitForUpdate));
    assert!(notify_native_ui(NativeUiCommand::NotifyAttention {
        title: "t".into(),
        body: "b".into(),
        critical: true,
        force: false,
    }));

    assert_eq!(
        *received.lock().unwrap(),
        vec![
            NativeUiCommand::ShowWindow,
            NativeUiCommand::SyncTray,
            NativeUiCommand::RefreshLang,
            NativeUiCommand::QuitForUpdate,
            NativeUiCommand::NotifyAttention {
                title: "t".into(),
                body: "b".into(),
                critical: true,
                force: false,
            },
        ]
    );

    clear_native_ui_handler();
    assert!(!notify_native_ui(NativeUiCommand::ShowWindow));
}

#[test]
fn read_git_branch_handles_branch_detached_and_worktree() {
    let tmp = std::env::temp_dir().join(format!("rebound-git-branch-{}", random_hex(6)));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join(".git")).unwrap();
    fs::write(tmp.join(".git").join("HEAD"), "ref: refs/heads/feature/qol\n").unwrap();
    assert_eq!(read_git_branch(&tmp).as_deref(), Some("feature/qol"));

    fs::write(tmp.join(".git").join("HEAD"), "0123456789abcdef0123456789abcdef01234567\n").unwrap();
    assert_eq!(read_git_branch(&tmp).as_deref(), Some("0123456"));

    let wt = tmp.join("worktree");
    let wt_git = tmp.join("wt-meta");
    fs::create_dir_all(&wt).unwrap();
    fs::create_dir_all(&wt_git).unwrap();
    fs::write(wt_git.join("HEAD"), "ref: refs/heads/durci\n").unwrap();
    fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_git.display())).unwrap();
    assert_eq!(read_git_branch(&wt).as_deref(), Some("durci"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn strip_sensitive_backup_fields_removes_tokens() {
    let mut m = Map::new();
    m.insert("token".into(), json!("secret-tok"));
    m.insert("adminToken".into(), json!("secret-adm"));
    m.insert("apiKey".into(), json!("secret-key"));
    m.insert("tunnel".into(), json!("funnel"));
    let mut ui_obj = Map::new();
    ui_obj.insert("readOnlyToken".into(), json!("secret-ro-token"));
    ui_obj.insert("trayIcon".into(), json!(true));
    m.insert("ui".into(), Value::Object(ui_obj));
    strip_sensitive_backup_fields(&mut m);
    assert!(!m.contains_key("token"));
    assert!(!m.contains_key("adminToken"));
    assert!(!m.contains_key("apiKey"));
    assert!(!m["ui"].as_object().unwrap().contains_key("readOnlyToken"));
    assert_eq!(m["ui"]["trayIcon"], json!(true));
    assert_eq!(m.get("tunnel").and_then(|v| v.as_str()), Some("funnel"));
}

#[test]
fn split_comma_list_preserves_spaces_in_commands_and_paths() {
    let parsed = split_comma_list("git push --force, C:\\Program Files\\skills; rm -rf /tmp/x\nnpm run build");
    assert_eq!(
        parsed,
        vec![
            "git push --force",
            "C:\\Program Files\\skills",
            "rm -rf /tmp/x",
            "npm run build",
        ]
    );
}

#[test]
fn allowed_host_and_cors_matching_rules() {
    let hosts = vec![
        "rebound.example.com".to_string(),
        "*.internal.lan".to_string(),
        "dash.local:9490".to_string(),
    ];
    assert!(is_allowed_ui_host("127.0.0.1:9490", 9490, "127.0.0.1", &[]));
    assert!(is_allowed_ui_host("localhost:9490", 9490, "127.0.0.1", &[]));
    assert!(!is_allowed_ui_host("evil.example", 9490, "127.0.0.1", &hosts));
    assert!(is_allowed_ui_host("rebound.example.com", 9490, "127.0.0.1", &hosts));
    assert!(is_allowed_ui_host("rebound.example.com:443", 9490, "127.0.0.1", &hosts));
    assert!(is_allowed_ui_host("dev.internal.lan:8080", 9490, "127.0.0.1", &hosts));
    assert!(is_allowed_ui_host("dash.local:9490", 9490, "127.0.0.1", &hosts));

    let cors = vec!["https://dash.example.com".to_string()];
    assert_eq!(
        cors_origin_for("https://dash.example.com", &cors).as_deref(),
        Some("https://dash.example.com")
    );
    assert_eq!(cors_origin_for("https://other.example", &cors), None);
    assert_eq!(cors_origin_for("https://any.site", &["*".to_string()]).as_deref(), Some("*"));
}

#[test]
fn factory_reset_validation_requires_all_three_steps_and_keyword() {
    assert!(validate_factory_reset_payload(&json!({})).is_err());
    assert!(validate_factory_reset_payload(&json!({
        "confirmStep1": true,
        "confirmStep2": true,
        "confirmStep3": false,
        "confirmWord": "RESET"
    }))
    .is_err());
    assert!(validate_factory_reset_payload(&json!({
        "confirmStep1": true,
        "confirmStep2": true,
        "confirmStep3": true,
        "confirmWord": "wrong"
    }))
    .is_err());
    assert!(validate_factory_reset_payload(&json!({
        "confirmStep1": true,
        "confirmStep2": true,
        "confirmStep3": true,
        "confirmWord": "reset"
    }))
    .is_ok());
    assert!(validate_factory_reset_payload(&json!({
        "confirmStep1": true,
        "confirmStep2": true,
        "confirmStep3": true,
        "confirmWord": "R\u{00C9}INITIALISER"
    }))
    .is_ok());
}

#[test]
fn resolve_rebound_exe_recovers_renamed_or_moved_binary() {
    let base = std::env::temp_dir().join(format!("rebound-exe-test-{}", crate::config::random_hex(6)));
    let _ = fs::create_dir_all(&base);
    let fallback_dir = base.join("alt");
    let _ = fs::create_dir_all(&fallback_dir);

    #[cfg(target_os = "windows")]
    let bin_name = "rebound-mcp.exe";
    #[cfg(not(target_os = "windows"))]
    let bin_name = "rebound-mcp";

    let missing = base.join("rebound-mcp-windows-x64.exe");
    let err = resolve_rebound_exe_from(&missing, &[]).unwrap_err();
    assert!(err.contains("moved or renamed"));

    let alt_bin = fallback_dir.join(bin_name);
    fs::write(&alt_bin, b"stub").unwrap();
    let found = resolve_rebound_exe_from(&missing, std::slice::from_ref(&fallback_dir)).unwrap();
    assert_eq!(found, PathBuf::from(crate::config::display_path(&alt_bin)));

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn multi_sync_query_parsers_ignore_invalid_tokens() {
    let seqs = parse_port_seq_map(Some("9494:42, 9495:0, bad:1, 0:9, 9496:nope"));
    assert_eq!(seqs.len(), 2);
    assert_eq!(seqs.get(&9494), Some(&42));
    assert_eq!(seqs.get(&9495), Some(&0));

    let ports = parse_port_set(Some("9494, 0, abc, 9495"));
    assert_eq!(ports.len(), 2);
    assert!(ports.contains(&9494));
    assert!(ports.contains(&9495));
}

#[test]
fn ffmpeg_progress_and_ffprobe_parsers_handle_valid_and_edge_cases() {
    assert_eq!(parse_ffmpeg_progress_line("out_time_us=12500000"), Some(12.5));
    assert_eq!(parse_ffmpeg_progress_line("out_time_us=N/A"), None);
    assert_eq!(parse_ffmpeg_progress_line("out_time_us=-500"), None);
    assert_eq!(parse_ffmpeg_progress_line("out_time=00:01:30.500000"), Some(90.5));
    assert_eq!(parse_ffmpeg_progress_line("frame=120"), None);

    assert_eq!(compute_progress_pct(0.0, 10.0), 0);
    assert_eq!(compute_progress_pct(5.0, 10.0), 50);
    assert_eq!(compute_progress_pct(15.0, 10.0), 99);
    assert_eq!(compute_progress_pct(3.0, 0.0), 0);

    let probe_ok = br#"{"streams":[{"width":1920,"height":1080}],"format":{"duration":"14.250000"}}"#;
    assert_eq!(parse_ffprobe_json(probe_ok).unwrap(), (1920, 1080, Some(14.25)));

    let probe_na = br#"{"streams":[{"width":1280,"height":720}],"format":{"duration":"N/A"}}"#;
    assert_eq!(parse_ffprobe_json(probe_na).unwrap(), (1280, 720, None));

    let probe_bad = br#"{"streams":[{"width":0,"height":720}]}"#;
    assert!(parse_ffprobe_json(probe_bad).is_err());
}

#[test]
fn http_byte_range_parser_handles_standard_ranges() {
    assert_eq!(parse_http_byte_range("bytes=0-99", 1000), Some((0, 99)));
    assert_eq!(parse_http_byte_range("bytes=500-", 1000), Some((500, 999)));
    assert_eq!(parse_http_byte_range("bytes=-100", 1000), Some((900, 999)));
    assert_eq!(parse_http_byte_range("bytes=0-5000", 1000), Some((0, 999)));
    assert_eq!(parse_http_byte_range("bytes=1000-", 1000), None);
    assert_eq!(parse_http_byte_range("bytes=200-100", 1000), None);
    assert_eq!(parse_http_byte_range("bytes=0-10,20-30", 1000), None);
}

#[test]
fn recordings_persistence_recovery_variants_and_retention_respect_pinned() {
    let root = std::env::temp_dir().join(format!("rebound-rec-test-{}", crate::config::random_hex(6)));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();

    let mk = |id: &str, created_at: &str, status: &str, pinned: bool, raw_sz: usize, mp4_sz: usize| {
        let dir = root.join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("raw.webm"), vec![1u8; raw_sz]).unwrap();
        if mp4_sz > 0 {
            fs::write(dir.join("film.mp4"), vec![2u8; mp4_sz]).unwrap();
        }
        let meta = RecordingMeta {
            id: id.to_string(),
            title: format!("Rec {id}"),
            project: "demo".to_string(),
            mode: "live".to_string(),
            created_at: created_at.to_string(),
            duration_ms: 4000,
            raw_ext: "webm".to_string(),
            raw_bytes: raw_sz as u64,
            mp4_bytes: mp4_sz as u64,
            status: status.to_string(),
            progress_pct: if status == "ready" { 100 } else { 40 },
            encoded_sec: 1.5,
            encoder: if mp4_sz > 0 { "libx264".into() } else { String::new() },
            pinned,
            error: String::new(),
        };
        save_recording_meta(&dir, &meta).unwrap();
        meta
    };

    let m1 = mk("rec-000001", "2026-12-16T10:00:00Z", "ready", true, 1000, 400);
    let m2 = mk("rec-000002", "2026-12-16T10:01:00Z", "encoding", false, 1000, 0);
    let _m3 = mk("rec-000003", "2026-12-16T10:02:00Z", "ready", false, 1000, 300);

    // Variant resolution: encoding item must NOT serve raw when mp4 is requested, but serves raw when requested explicitly.
    assert!(film_file_path_for_variant(&root.join(&m2.id), &m2, "mp4").is_none());
    assert_eq!(
        film_file_path_for_variant(&root.join(&m2.id), &m2, "raw").unwrap().2,
        "webm"
    );
    assert_eq!(
        film_file_path_for_variant(&root.join(&m1.id), &m1, "mp4").unwrap().2,
        "mp4"
    );
    // Repeated lookups never delete files.
    assert!(root.join(&m1.id).join("film.mp4").is_file());
    assert!(root.join(&m1.id).join("raw.webm").is_file());

    // Loading from disk recovers stale mid-encode recording to "error" with raw intact.
    let loaded = load_recordings_from_disk(&root);
    assert_eq!(loaded.len(), 3);
    assert_eq!(loaded["rec-000002"].status, "error");
    assert_eq!(loaded["rec-000002"].raw_bytes, 1000);

    // Retention with max_count = 2 must keep pinned rec-000001 and newest rec-000003, evicting rec-000002.
    let removed = enforce_retention_in(&root, &std::collections::HashSet::new(), 2, 10_000_000);
    assert_eq!(removed, vec!["rec-000002".to_string()]);
    assert!(root.join("rec-000001").is_dir());
    assert!(!root.join("rec-000002").exists());
    assert!(root.join("rec-000003").is_dir());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn agent_idle_alert_prefs_and_evaluator_honor_configurable_threshold() {
    let empty = Map::new();
    assert_eq!(parse_agent_idle_alert_min(&empty), DEFAULT_AGENT_IDLE_ALERT_MIN);
    assert!(parse_notif_sound_enabled(&empty));

    let mut prefs = Map::new();
    prefs.insert("agentIdleAlertMin".into(), json!(12));
    prefs.insert("notifSound".into(), json!(false));
    let filtered = filter_ui_prefs(prefs.clone());
    assert_eq!(parse_agent_idle_alert_min(&filtered), 12);
    assert!(!parse_notif_sound_enabled(&filtered));

    let mut clamped = Map::new();
    clamped.insert("agentIdleAlertMin".into(), json!(999));
    assert_eq!(parse_agent_idle_alert_min(&clamped), 120);

    let mut disabled = Map::new();
    disabled.insert("agentIdleAlertMin".into(), json!(0));
    assert_eq!(parse_agent_idle_alert_min(&disabled), 0);

    let sessions = vec![
        json!({ "id": "s1", "displayName": "Gemini · Fix", "calls": 5, "active": 0, "idleSec": 420, "lastTool": "edit_file" }),
        json!({ "id": "s2", "displayName": "Claude · Active", "calls": 3, "active": 1, "idleSec": 0, "lastTool": "read_file" }),
        json!({ "id": "s3", "displayName": "Fresh", "calls": 0, "active": 0, "idleSec": 900, "lastTool": "" }),
        json!({ "id": "s4", "displayName": "Recent", "calls": 2, "active": 0, "idleSec": 120, "lastTool": "search_files" }),
    ];
    // At 5 min (300s) threshold: only s1 fires
    let alerts_5m = evaluate_session_idle_alerts("rebound-mcp", 9510, &sessions, &[], 5, "en");
    assert_eq!(alerts_5m.len(), 1);
    assert_eq!(alerts_5m[0].key, "idle:9510:s1:5");
    assert!(alerts_5m[0].body.contains("Gemini · Fix") && alerts_5m[0].body.contains("7m") && alerts_5m[0].body.contains("edit_file"));

    // At 10 min (600s) threshold: s1 (420s) does NOT fire
    assert!(evaluate_session_idle_alerts("rebound-mcp", 9510, &sessions, &[], 10, "en").is_empty());

    // Disabled (0): never fires
    assert!(evaluate_session_idle_alerts("rebound-mcp", 9510, &sessions, &[], 0, "en").is_empty());
}

#[test]
fn agent_ask_notification_pref_is_configurable_and_preserved_by_filter() {
    let empty = Map::new();
    assert!(parse_notif_on_agent_ask(&empty));

    let mut prefs = Map::new();
    prefs.insert("notifOnAgentAsk".into(), json!(false));
    prefs.insert("notifSound".into(), json!(true));
    let filtered = filter_ui_prefs(prefs);
    assert!(filtered.contains_key("notifOnAgentAsk"));
    assert!(!parse_notif_on_agent_ask(&filtered));

    let mut enabled = Map::new();
    enabled.insert("notifOnAgentAsk".into(), json!(true));
    let filtered_on = filter_ui_prefs(enabled);
    assert!(parse_notif_on_agent_ask(&filtered_on));
}

#[test]
fn confirm_destructive_pref_defaults_on_and_is_preserved_by_filter() {
    let empty = Map::new();
    assert!(parse_confirm_destructive(&empty));

    let mut off = Map::new();
    off.insert("confirmDestructive".into(), json!(false));
    let filtered_off = filter_ui_prefs(off);
    assert!(filtered_off.contains_key("confirmDestructive"));
    assert!(!parse_confirm_destructive(&filtered_off));

    let mut on = Map::new();
    on.insert("confirmDestructive".into(), json!(true));
    let filtered_on = filter_ui_prefs(on);
    assert!(parse_confirm_destructive(&filtered_on));
}

#[test]
fn tray_alerts_cover_access_tunnel_stuck_and_error_streak() {
    let scene = json!({
        "sessions": [{"id": "s1", "label": "Gem"}],
        "accessRequests": [
            {"id": "r1", "status": "pending", "kind": "run", "target": "x", "sessionId": "s1"},
            {"id": "r2", "status": "granted"}
        ]
    });
    let access = super::tray_alerts::access_alerts("proj", 1, &scene, "en");
    assert_eq!(access.len(), 1);
    assert_eq!((access[0].key.as_str(), access[0].body.as_str()), ("access:1:r1", "Gem — [run] x"));
    assert_eq!(access[0].session, "s1");

    let failed = json!({"id": 9, "ts": chrono::Utc::now().to_rfc3339(), "tool": "grep", "ok": false});
    let dash = json!({
        "tunnelError": " down ",
        "activeCalls": [
            {"id": 1, "tool": "read_file", "ms": 95_000, "sessionId": "s1"},
            {"id": 2, "tool": "batch", "ms": 95_000}
        ],
        "recentCalls": [failed.clone(), failed.clone(), failed.clone(), failed]
    });
    let alerts = super::tray_alerts::dashboard_alerts("proj", 1, &dash, 0, "en");
    let keys: Vec<(&str, &str)> = alerts.iter().map(|a| (a.key.as_str(), a.session.as_str())).collect();
    assert_eq!(keys, [("tunnel:1:down", ""), ("stuck:1:s1:1", "s1"), ("errstreak:1:", "")]);
}

#[test]
fn account_risk_alerts_keep_their_own_title_in_both_languages() {
    for reason in ["approval", "account_suspended", "captcha_challenge", "unusual_activity", "safe_escalation"] {
        for lang in ["fr", "en"] {
            let key = ask_title_key(reason);
            assert_ne!(key, ask_title_key("ask"), "{reason}");
            assert_ne!(translate_ui_text(lang, key, &[]), key, "{lang} {key}");
        }
    }
}

#[test]
fn funnel_backoff_survives_cleanup_for_the_gateway_and_running_projects() {
    let mut tracker = FunnelRepairTracker::default();
    let now = Instant::now();
    for key in [super::funnel_health::GATEWAY_PROBE_KEY, "id-1", "slug-1", "stopped"] {
        tracker.record_failure(key, now);
    }
    tracker.retain_active(&["id-1".to_string(), "slug-1".to_string()].into());
    let mut kept: Vec<&str> = tracker.entries.keys().map(String::as_str).collect();
    kept.sort_unstable();
    assert_eq!(kept, [super::funnel_health::GATEWAY_PROBE_KEY, "id-1", "slug-1"]);
}

#[test]
fn importing_settings_keeps_the_tokens_of_this_machine() {
    let current = json!({ "token": "a", "adminToken": "b", "ui": { "readOnlyToken": "c", "theme": "x" } });
    let mut next = json!({ "token": "***", "ui": { "theme": "y" } }).as_object().unwrap().clone();
    super::backup_widgets::keep_sensitive_fields(current.as_object().unwrap(), &mut next);
    assert_eq!(Value::Object(next), json!({ "token": "a", "adminToken": "b", "ui": { "readOnlyToken": "c", "theme": "y" } }));
}
