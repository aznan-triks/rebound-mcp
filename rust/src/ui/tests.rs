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
