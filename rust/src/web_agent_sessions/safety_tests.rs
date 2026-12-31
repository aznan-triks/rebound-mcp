//! A child tab, its settings and its account: in doubt, refuse; never act on another tab.
use super::*;

fn tab(id: &str, url: &str) -> CdpTab {
    CdpTab {
        target_id: id.into(),
        browser_context_id: "CTX".into(),
        title: "Google Gemini".into(),
        url: url.into(),
        surface: detect_surface_kind(url),
        cdp_port: if id.starts_with("ext:") { 0 } else { 9222 },
        browser: "Chrome".into(),
        account_label: String::new(),
        streaming: None,
        visible: None,
        has_focus: None,
        mentions_project: false,
        mcp_connector: String::new(),
        match_score: 0,
    }
}

fn child(id: &str, port: u16, depth: u8, effort: &str) -> SpawnedChild {
    SpawnedChild {
        target_id: id.into(),
        browser_context_id: "CTX".into(),
        surface: WebSurfaceKind::GeminiWeb,
        url: String::new(),
        model: String::new(),
        effort: effort.into(),
        auto_continue: None,
        max_turns: None,
        cdp_port: port,
        parent_target_id: String::new(),
        parent_session: String::new(),
        depth,
        role: String::new(),
        created_at_ms: 0,
    }
}

#[test]
fn a_surface_is_the_exact_site() {
    for (url, want) in [
        ("https://gemini.google.com/app", Some(WebSurfaceKind::GeminiWeb)),
        ("https://www.kimi.com/?next=https://claude.ai/new", None),
        ("https://claude.ai.evil.example/chat", None),
        ("https://evil.example/claude.ai", None),
        ("http://claude.ai/new", None),
        ("https://notclaude.ai/new", None),
    ] {
        assert_eq!(detect_surface_kind(url), want, "{url}");
    }
}

#[test]
fn the_account_number_is_read_wherever_google_writes_it() {
    assert_eq!(extract_google_account_prefix("https://gemini.google.com/app?authuser=3"), "/u/3");
    assert_eq!(extract_google_account_prefix("https://gemini.google.com/app?authuser=me"), "");
}

#[test]
fn an_account_has_one_guard_key_in_every_window() {
    let key = |url: &str| account_guard_profile("Google Chrome", url);
    assert_eq!(key("https://gemini.google.com/app"), "chrome:gemini.google.com:default");
    assert_eq!(key("https://gemini.google.com/u/2/app/x"), "chrome:gemini.google.com:u2");
}

#[test]
fn effort_words_are_read_whole() {
    for (label, high) in [
        ("Thinking off", false),
        ("Extended thinking: off", false),
        ("Pro (low)", false),
        ("Neon Medium", false),
        ("Conversation", false),
        ("option", false),
        ("Produce", false),
        ("Neon High", true),
        ("Extended thinking on", true),
        ("xhigh", true),
    ] {
        assert_eq!(is_high_effort_label(label), high, "{label}");
    }
}

#[test]
fn a_send_keeps_the_effort_of_its_child() {
    let low = child("T", 1, 1, "low");
    assert_eq!(send_effort(None, "high", true, None, Some(&low)), ("low".into(), false));
    assert_eq!(send_effort(Some("high"), "high", true, None, Some(&low)), ("high".into(), true));
    assert_eq!(send_effort(None, "high", true, None, None), ("high".into(), true));
}

#[test]
fn the_connector_of_another_project_is_never_passed_on() {
    let got = build_gemini_mcp_mention_candidates(Some("@Rebound Mcp/other-project"), "alpha", "alpha");
    assert!(!got.is_empty() && got.iter().all(|m| !m.contains("other-project")), "{got:?}");
    let own = build_gemini_mcp_mention_candidates(Some("@Rebound Mcp/alpha"), "alpha", "alpha");
    assert!(own[0].contains("alpha"), "{own:?}");
}

#[test]
fn a_waiting_or_blocked_worker_is_not_called_done() {
    let state = |status: &str, ac: Value| classify_worker_state(status, false, "an answer", Some(&ac), None);
    assert_eq!(state("done", json!({ "status": "safe_pending" })), "needs_user_input");
    assert_eq!(state("done", json!({ "statusReason": "MCP approval needed" })), "needs_user_input");
    assert_eq!(state("done", json!({ "statusReason": "Blocked: account locked" })), "stopped");
    assert_eq!(state("unknown", Value::Null), "unknown");
}

#[test]
fn two_accounts_on_the_same_home_page_stay_two_tabs() {
    let home = "https://gemini.google.com/app";
    let (mut ext, mut cdp) = (tab("ext:c:1", home), tab("A", home));
    ext.account_label = "Work".into();
    cdp.account_label = "Home".into();
    assert_eq!(merge_extension_and_cdp_tabs(vec![ext.clone()], vec![cdp.clone()]).len(), 2);
    cdp.account_label = "work".into();
    assert_eq!(merge_extension_and_cdp_tabs(vec![ext], vec![cdp]).len(), 1);
}

#[test]
fn a_parent_that_is_not_found_is_never_replaced() {
    let tabs = [tab("A", "https://gemini.google.com/app/1")];
    let find = |ctx: Option<&str>, url: Option<&str>, title: Option<&str>| {
        resolve_spawn_parent_index(&tabs, &HashSet::new(), None, None, ctx, url, title, 1)
    };
    assert_eq!(find(None, Some("app/1"), None).unwrap(), Some(0));
    for (ctx, url, title) in [(Some("OTHER"), None, None), (None, Some("app/999"), None), (None, None, Some("Nope"))] {
        let err = find(ctx, url, title).unwrap_err().to_string();
        assert!(err.contains("nothing was opened"), "{err}");
    }
}

#[test]
fn a_browser_that_did_not_answer_keeps_its_children() {
    let mut reg = WebSessionRegistry::default();
    for c in [child("ext:a:1", 0, 1, ""), child("ext:b:1", 0, 1, ""), child("X", 9222, 1, ""), child("Y", 9333, 1, "")] {
        reg.register(c);
    }
    let open = HashSet::from(["Z".to_string()]);
    reg.prune_closed(&open, &HashSet::from(["a".to_string()]), &HashSet::from([9222]));
    assert_eq!(reg.id_set(), HashSet::from(["ext:b:1".to_string(), "Y".to_string()]));
}

#[test]
fn places_are_taken_before_the_tab_opens() {
    let mut reg = WebSessionRegistry { opening: MAX_CONCURRENT_CHILDREN, ..Default::default() };
    assert!(reg.can_spawn(0).is_err(), "spawns under way count");
    reg.opening -= 1;
    assert!(reg.can_spawn(0).is_ok());

    // The registry of the process: a failed spawn gives its place back, and depth is not taken on trust.
    let before = registry().lock().unwrap().opening;
    drop(SpawnSlot::reserve(0).unwrap());
    assert_eq!(registry().lock().unwrap().opening, before);
    registry().lock().unwrap().register(child("depth-test", 1, 1, ""));
    let depth = spawn_depth(&json!({ "parent_depth": 0 }), Some("depth-test"));
    registry().lock().unwrap().remove("depth-test");
    assert_eq!(depth, 1);
    assert_eq!(spawn_depth(&json!({ "parent_depth": 300 }), None), u8::MAX, "never wraps to 44");
}

#[test]
fn every_browser_gets_its_tabs_probed() {
    let mut owners = vec!["big".to_string(); 40];
    owners.push("small".into());
    let order = probe_order(&owners);
    assert_eq!(order.len(), 24);
    assert!(order[..2].contains(&40), "{order:?}");
}

#[test]
fn a_target_without_a_name_is_searched_in_every_browser() {
    for action in ["send", "read", "status", "configure", "spawn", "list"] {
        assert!(needs_hybrid_scan(action, None, None), "{action}");
        assert!(!needs_hybrid_scan(action, None, Some("ext:c1:7")), "{action}");
        assert!(!needs_hybrid_scan(action, Some(9222), None), "{action}");
    }
}
