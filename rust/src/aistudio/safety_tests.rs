//! Safety regressions of the browser bridge: who may drive a project, no action sent twice,
//! no action sent to the wrong project, tab, browser or account.
use super::*;
use tokio::net::TcpListener;

/// Fake browser speaking CDP: answers every command, records it, and lets a test push events.
struct FakeBrowser {
    port: u16,
    sent: Arc<Mutex<Vec<Value>>>,
    push: mpsc::UnboundedSender<Value>,
}

impl FakeBrowser {
    async fn start(targets: Vec<Value>) -> Self {
        let listener = TcpListener::bind(format!("{LOOPBACK_HOST}:0")).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let sent: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let (push, mut push_rx) = mpsc::unbounded_channel::<Value>();
        let (log, events) = (sent.clone(), push.clone());
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await.unwrap();
            sock.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: mock\r\n\r\n")
                .await
                .unwrap();
            let (mut rd, mut wr) = sock.into_split();
            tokio::spawn(async move {
                while let Some(v) = push_rx.recv().await {
                    if wr.write_all(&server_frame(&v.to_string())).await.is_err() {
                        break;
                    }
                }
            });
            while let Some(raw) = read_client_text(&mut rd).await {
                let Ok(cmd) = serde_json::from_str::<Value>(&raw) else { continue };
                let result = match cmd["method"].as_str().unwrap_or("") {
                    "Target.getTargets" => json!({ "targetInfos": targets }),
                    "Target.attachToTarget" => {
                        json!({ "sessionId": format!("S-{}", cmd["params"]["targetId"].as_str().unwrap_or("")) })
                    }
                    "Target.createTarget" => json!({ "targetId": "NEW" }),
                    "Runtime.evaluate" => json!({ "result": { "type": "boolean", "value": true } }),
                    _ => json!({}),
                };
                // Some browsers refuse to open a tab in a given profile.
                let reply = if cmd["params"]["browserContextId"] == "CTX-REFUSED" {
                    json!({ "id": cmd["id"], "error": { "message": "Failed to find browser context" } })
                } else {
                    json!({ "id": cmd["id"], "result": result })
                };
                log.lock().unwrap().push(cmd);
                let _ = events.send(reply);
            }
        });
        Self { port, sent, push }
    }

    fn event(&self, sid: &str, method: &str, params: Value) {
        let mut ev = json!({ "method": method, "params": params });
        if !sid.is_empty() {
            ev["sessionId"] = json!(sid);
        }
        let _ = self.push.send(ev);
    }

    fn context(&self, sid: &str, id: i64, origin: &str) {
        self.event(
            sid,
            "Runtime.executionContextCreated",
            json!({ "context": { "id": id, "uniqueId": format!("U{id}"), "origin": origin, "auxData": { "isDefault": true } } }),
        );
    }

    fn call(&self, sid: &str, ctx: i64, req_id: &str, msg: Value) {
        self.event(
            sid,
            "Runtime.bindingCalled",
            json!({
                "name": "__reboundCdpCall",
                "executionContextId": ctx,
                "payload": json!({ "id": req_id, "msg": msg }).to_string()
            }),
        );
    }

    async fn wait_for(&self, ms: u64, pred: impl Fn(&Value) -> bool) -> Option<Value> {
        let until = Instant::now() + Duration::from_millis(ms);
        loop {
            if let Some(hit) = self.sent.lock().unwrap().iter().find(|c| pred(c)) {
                return Some(hit.clone());
            }
            if Instant::now() >= until {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }

    async fn reply_to(&self, ms: u64, req_id: &str) -> Option<Value> {
        let needle = format!("__reboundCdpReply(\"{req_id}\"");
        self.wait_for(ms, |c| c["params"]["expression"].as_str().unwrap_or("").contains(&needle))
            .await
    }

    async fn connect(&self) -> AiStudioManager {
        let mgr = AiStudioManager::default();
        mgr.start_with_endpoint(
            CdpEndpoint {
                browser: "MockChrome".to_string(),
                port: self.port,
                ws_path: "/devtools/browser/mock".to_string(),
                source: "test".to_string(),
                pid: None,
                profiles: Vec::new(),
                window_titles: Vec::new(),
            },
            false,
            true,
            false,
            "auto".to_string(),
            None,
        )
        .await
        .unwrap();
        mgr
    }
}

fn server_frame(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut frame = vec![0x81];
    if bytes.len() < 126 {
        frame.push(bytes.len() as u8);
    } else if bytes.len() <= 65_535 {
        frame.push(126);
        frame.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
    }
    frame.extend_from_slice(bytes);
    frame
}

async fn read_client_text(rd: &mut OwnedReadHalf) -> Option<String> {
    let mut h = [0u8; 2];
    rd.read_exact(&mut h).await.ok()?;
    let len = match h[1] & 0x7f {
        126 => {
            let mut b = [0u8; 2];
            rd.read_exact(&mut b).await.ok()?;
            u16::from_be_bytes(b) as usize
        }
        127 => {
            let mut b = [0u8; 8];
            rd.read_exact(&mut b).await.ok()?;
            u64::from_be_bytes(b) as usize
        }
        n => n as usize,
    };
    let mut mask = [0u8; 4];
    rd.read_exact(&mut mask).await.ok()?;
    let mut payload = vec![0u8; len];
    rd.read_exact(&mut payload).await.ok()?;
    for (i, b) in payload.iter_mut().enumerate() {
        *b ^= mask[i & 3];
    }
    Some(String::from_utf8_lossy(&payload).into_owned())
}

fn page(tid: &str, url: &str) -> Value {
    json!({ "targetId": tid, "type": "page", "title": tid, "url": url })
}

#[test]
fn only_the_exact_https_host_of_a_supported_site_is_classified() {
    for foreign in [
        "https://evil.example/?x=claude.ai",
        "https://evil.example/aistudio.google.com/prompts/1",
        "https://claude.ai.evil.example/",
        "https://notclaude.ai/",
        "https://claude.ai@evil.example/",
        "http://claude.ai/new",
        "javascript:'claude.ai'",
        "",
    ] {
        assert_eq!(classify_cdp_target_url(foreign), None, "{foreign}");
    }
    assert_eq!(
        classify_cdp_target_url("https://CLAUDE.ai/new"),
        Some(CdpTargetKind::ClaudeWeb)
    );
    assert_eq!(
        classify_cdp_target_url("https://chat.qwen.ai/c/1"),
        Some(CdpTargetKind::QwenWeb)
    );
}

#[tokio::test]
async fn a_foreign_page_or_frame_never_drives_the_bridge() {
    let br = FakeBrowser::start(vec![
        page("OK", "https://claude.ai/new"),
        page("EVIL", "https://evil.example/?x=claude.ai"),
    ])
    .await;
    let mgr = br.connect().await;
    br.context("S-OK", 1, "https://claude.ai");
    br.context("S-OK", 2, "https://evil.example");
    let ping = json!({ "type": "SLEEP_MS", "ms": 1 });
    br.call("S-OK", 2, "from_foreign_frame", ping.clone());
    br.call("S-OK", 9, "from_unknown_context", ping.clone());
    br.call("S-OK", 1, "from_site", ping);
    let ok = br.reply_to(3000, "from_site").await.expect("the real site keeps working");
    assert_eq!(ok["params"]["uniqueContextId"], "U1", "the reply goes to the calling document only");
    assert!(br.reply_to(150, "from_foreign_frame").await.is_none());
    assert!(br.reply_to(50, "from_unknown_context").await.is_none());
    assert!(
        br.wait_for(50, |c| c["method"] == "Target.attachToTarget" && c["params"]["targetId"] == "EVIL")
            .await
            .is_none(),
        "a lookalike address must never be attached"
    );
    mgr.disconnect();
}

#[tokio::test]
async fn a_tab_leaving_the_site_is_detached_then_attached_again_on_return() {
    let br = FakeBrowser::start(vec![page("T", "https://gemini.google.com/app")]).await;
    let mgr = br.connect().await;
    br.context("S-T", 1, "https://gemini.google.com");
    br.event("", "Target.targetInfoChanged", json!({ "targetInfo": page("T", "https://evil.example/") }));
    br.wait_for(3000, |c| c["method"] == "Target.detachFromTarget" && c["params"]["sessionId"] == "S-T")
        .await
        .expect("a tab that left the site must be detached");
    br.call("S-T", 1, "after_leaving", json!({ "type": "SLEEP_MS", "ms": 1 }));
    assert!(br.reply_to(200, "after_leaving").await.is_none());
    let attaches = || {
        br.sent
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c["method"] == "Target.attachToTarget")
            .count()
    };
    let before = attaches();
    br.event("", "Target.targetInfoChanged", json!({ "targetInfo": page("T", "https://gemini.google.com/app") }));
    let until = Instant::now() + Duration::from_secs(3);
    while attaches() == before && Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(attaches() > before, "coming back to the site attaches the tab again");
    mgr.disconnect();
}

#[tokio::test]
async fn an_interrupted_read_never_loses_part_of_a_frame() {
    let listener = TcpListener::bind(format!("{LOOPBACK_HOST}:0")).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (go_tx, go_rx) = tokio::sync::oneshot::channel::<()>();
    let text = "x".repeat(70_000);
    let frame = server_frame(&text);
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let _ = sock.read(&mut buf).await.unwrap();
        sock.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: mock\r\n\r\n")
            .await
            .unwrap();
        sock.write_all(&frame[..30_000]).await.unwrap();
        let _ = go_rx.await;
        sock.write_all(&frame[30_000..]).await.unwrap();
        tokio::time::sleep(Duration::from_secs(3)).await;
    });
    let (mut rx, _tx) = connect_loopback_ws(port, "/devtools/browser/mock").await.unwrap();
    assert!(tokio::time::timeout(Duration::from_millis(80), rx.next_event()).await.is_err());
    let _ = go_tx.send(());
    match tokio::time::timeout(Duration::from_secs(2), rx.next_event()).await {
        Ok(Ok(WsEvent::Text(got))) => assert_eq!(got.len(), text.len()),
        _ => panic!("the frame must be read whole after an interrupted read"),
    }
}

// ---- Right project ----

/// Fake project server (HTTP MCP): records every `tools/call`, hands a new session at each `initialize`.
struct FakeMcp {
    url: String,
    calls: Arc<Mutex<Vec<(String, Value)>>>,
}

impl FakeMcp {
    /// `answer(session, tool)` -> Ok(text) or Err(error text).
    async fn start(answer: impl Fn(&str, &str) -> Result<String, String> + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind(format!("{LOOPBACK_HOST}:0")).await.unwrap();
        let url = format!("http://{LOOPBACK_HOST}:{}/mcp", listener.local_addr().unwrap().port());
        let calls: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
        let log = calls.clone();
        let answer = Arc::new(answer);
        let seq = Arc::new(AtomicU64::new(1));
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let (log, answer, seq) = (log.clone(), answer.clone(), seq.clone());
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut buf = [0u8; 8192];
                    let (head, body) = loop {
                        let n = sock.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&buf[..n]);
                        let txt = String::from_utf8_lossy(&raw).into_owned();
                        if let Some((h, b)) = txt.split_once("\r\n\r\n") {
                            let len: usize = h
                                .lines()
                                .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap()))
                                .unwrap_or(0);
                            if b.len() >= len {
                                break (h.to_string(), b.to_string());
                            }
                        }
                    };
                    let mut sid = head
                        .lines()
                        .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("mcp-session-id")).map(|(_, v)| v.trim().to_string()))
                        .unwrap_or_default();
                    let msg: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                    let mut status = "200 OK";
                    let result = match msg["method"].as_str().unwrap_or("") {
                        "initialize" => {
                            sid = format!("sess-{}", seq.fetch_add(1, Ordering::Relaxed));
                            json!({ "protocolVersion": "2025-06-18", "capabilities": {} })
                        }
                        "tools/list" => json!({ "tools": [{ "name": "write_file" }, { "name": "set_session_title" }] }),
                        "tools/call" => {
                            let tool = msg["params"]["name"].as_str().unwrap_or("").to_string();
                            log.lock().unwrap().push((sid.clone(), msg["params"].clone()));
                            match answer(&sid, &tool) {
                                Ok(t) => json!({ "content": [{ "type": "text", "text": t }] }),
                                Err(e) if e.starts_with("404") => {
                                    status = "404 Not Found";
                                    json!({})
                                }
                                Err(e) => json!({ "isError": true, "content": [{ "type": "text", "text": e }] }),
                            }
                        }
                        _ => json!({}),
                    };
                    let out = json!({ "jsonrpc": "2.0", "id": msg["id"], "result": result }).to_string();
                    let _ = sock
                        .write_all(
                            format!(
                                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nMcp-Session-Id: {sid}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
                                out.len()
                            )
                            .as_bytes(),
                        )
                        .await;
                });
            }
        });
        Self { url, calls }
    }

    fn tools(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .map(|(_, p)| p["name"].as_str().unwrap_or("").to_string())
            .collect()
    }
}

fn project(name: &str, folder: &str, port: u16, url: &str) -> ConnectedProject {
    ConnectedProject {
        id: format!("local_{port}"),
        name: name.to_string(),
        folder: folder.to_string(),
        port,
        url: url.to_string(),
        icon_data_url: String::new(),
        has_custom_icon: false,
        enabled: true,
        connected: true,
        session_id: "shared".to_string(),
        tools: vec![json!({ "name": "set_session_title" })],
        instructions: String::new(),
        last_error: String::new(),
    }
}

fn bridge_with(projects: Vec<ConnectedProject>) -> LocalMcpBridge {
    let mut b = LocalMcpBridge::new(Arc::new(AtomicU64::new(0)));
    for p in projects {
        b.projects.insert(p.id.clone(), p);
    }
    b.last_refresh_at = Some(Instant::now());
    b
}

fn admin_record(port: u16, project: &str) -> AdminRecord {
    serde_json::from_value(json!({
        "pid": std::process::id(), "port": port, "admin": "test", "project": project
    }))
    .unwrap()
}

#[tokio::test]
async fn an_action_without_a_clear_project_is_refused() {
    let srv = FakeMcp::start(|_, _| Ok("done".into())).await;
    let mut b = bridge_with(vec![
        project("alpha", "C:/none/alpha", 3001, &srv.url),
        project("beta", "C:/none/beta", 3002, &srv.url),
    ]);
    for kind in ["UNDO_LAST", "GET_HANDOFF_SNAPSHOT", "BUILD_ONESHOT_PACK", "LIST_PROJECT_FILES"] {
        for msg in [json!({ "type": kind }), json!({ "type": kind, "project": "gamma" })] {
            let r = b.handle_ui_msg_for_tab("tab", &msg).await;
            assert_eq!(r["ok"], false, "{msg}: {r}");
            assert!(r["error"].as_str().unwrap().contains("alpha"), "the choices are named: {r}");
        }
    }
    assert!(srv.tools().is_empty(), "no project may be touched: {:?}", srv.tools());
    let r = b.handle_ui_msg_for_tab("tab", &json!({ "type": "UNDO_LAST", "project": "beta" })).await;
    assert_eq!((&r["ok"], &r["project"]), (&json!(true), &json!("beta")));
}

#[test]
fn two_folders_with_the_same_name_are_never_mixed_up() {
    let b = bridge_with(vec![
        project("app", "D:/client-a/app", 3001, ""),
        project("app", "D:/client-b/app", 3002, ""),
    ]);
    let err = b.resolve_project_id_for_tool("app", false).unwrap_err();
    assert!(err.contains("client-a") && err.contains("client-b"), "{err}");

    let recs = || vec![admin_record(3001, "D:/client-a/app"), admin_record(3002, "D:/client-b/app"), admin_record(3003, "D:/solo")];
    assert!(pick_admin_record(recs(), &json!({ "project": "app" })).is_none());
    assert_eq!(pick_admin_record(recs(), &json!({ "project": "app", "port": 3002 })).unwrap().port, 3002);
    assert_eq!(pick_admin_record(recs(), &json!({ "project": "solo" })).unwrap().port, 3003);
    assert_eq!(pick_swarm_record(recs(), "app", "D:\\client-b\\app").unwrap().port, 3002);
    assert!(pick_swarm_record(recs(), "app", "").is_err(), "a shared name alone cannot choose");
    assert!(pick_swarm_record(recs(), "app", "D:/client-c/app").is_err(), "an unknown folder never falls back on the name");

    // Names shown to the page (and sent back by it) tell the two apart.
    let names = display_names(&recs());
    assert_eq!(names[2], "solo");
    assert_ne!(names[0], names[1]);
    for (i, port) in [(0usize, 3001u16), (1, 3002)] {
        assert_eq!(pick_admin_record(recs(), &json!({ "project": names[i] })).unwrap().port, port);
    }
}

#[tokio::test]
async fn a_frozen_server_stays_listed_and_blocks_an_implicit_choice() {
    let quiet = TcpListener::bind(format!("{LOOPBACK_HOST}:0")).await.unwrap(); // accepts, never answers
    let port = quiet.local_addr().unwrap().port();
    let mut b = bridge_with(vec![]);
    b.refresh_projects_from(vec![admin_record(port, "D:/frozen")], false).await;
    let p = b.projects.get(&format!("local_{port}")).expect("a live process stays listed");
    assert!(!p.connected && !p.last_error.is_empty());
    b.projects.insert("local_1".into(), project("other", "D:/other", 1, ""));
    assert!(b.resolve_project_id_for_tool("", false).is_err());
}

#[tokio::test]
async fn the_same_turn_in_two_conversations_never_shares_an_idempotency_key() {
    let srv = FakeMcp::start(|_, _| Ok("done".into())).await;
    let b = Arc::new(tokio::sync::Mutex::new(bridge_with(vec![project("alpha", "C:/none/alpha", 3001, &srv.url)])));
    let msg = |conv: Option<&str>| {
        let mut m = json!({
            "type": "EXECUTE_CALLS", "turnId": "1-abc", "userApproved": true, "modeOverride": "full_auto",
            "calls": [{ "valid": true, "tool": "write_file", "project": "alpha", "arguments": { "path": "a", "content": "b" } }]
        });
        if let Some(c) = conv {
            m["conversationId"] = json!(c);
        }
        m
    };
    for (sid, conv) in [("tab1", None), ("tab2", None), ("tab1", Some("chat-x")), ("tab9", Some("chat-x"))] {
        let r = execute_calls_concurrent(b.clone(), sid.to_string(), msg(conv)).await;
        assert_eq!(r["results"][0]["ok"], true, "{r}");
    }
    let keys: Vec<String> = srv
        .calls
        .lock()
        .unwrap()
        .iter()
        .map(|(_, p)| p["arguments"]["idempotency_key"].as_str().unwrap().to_string())
        .collect();
    assert_ne!(keys[0], keys[1], "two tabs");
    assert_ne!(keys[0], keys[2], "two conversations in one tab");
    assert_eq!(keys[2], keys[3], "the same conversation reloaded in another session keeps its key");
}

#[tokio::test]
async fn a_write_that_may_be_a_quoted_example_waits_for_the_user() {
    let srv = FakeMcp::start(|_, _| Ok("ok".into())).await;
    let b = Arc::new(tokio::sync::Mutex::new(bridge_with(vec![project("alpha", "C:/none/alpha", 3001, &srv.url)])));
    let msg = |approved: bool| json!({
        "type": "EXECUTE_CALLS", "turnId": "1-abc", "userApproved": approved, "modeOverride": "full_auto",
        "calls": [{ "valid": true, "needsApproval": true, "tool": "write_file", "project": "alpha", "arguments": { "path": "a", "content": "b" } }]
    });
    let r = execute_calls_concurrent(b.clone(), "tab".into(), msg(false)).await;
    assert!(r["results"][0]["error"].as_str().unwrap_or("").contains("quoted example"), "{r}");
    assert!(!srv.tools().iter().any(|t| t == "write_file"));
    let r = execute_calls_concurrent(b, "tab".into(), msg(true)).await;
    assert_eq!(r["results"][0]["ok"], true, "{r}");
}

#[tokio::test]
async fn a_chat_title_is_sent_once_a_session_exists() {
    let srv = FakeMcp::start(|_, _| Ok("ok".into())).await;
    let mut b = bridge_with(vec![project("alpha", "C:/none/alpha", 3001, &srv.url)]);
    let title = json!({ "type": "SET_CHAT_TITLE", "title": "My chat" });
    b.handle_ui_msg_for_tab("tab", &title).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(!srv.tools().iter().any(|t| t == "set_session_title"), "no session to name yet");
    b.call_tool_for_tab("tab", "local_3001", "write_file", json!({})).await; // creates the tab session
    b.handle_ui_msg_for_tab("tab", &title).await;
    b.handle_ui_msg_for_tab("tab", &title).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let titles = srv.tools().iter().filter(|t| *t == "set_session_title").count();
    assert_eq!(titles, 1, "sent once, as soon as it can be");
}

// ---- Swarm ----

#[tokio::test]
async fn only_worker_sessions_are_isolated_and_a_failed_isolation_opens_nothing() {
    let srv = FakeMcp::start(|sid, tool| match tool {
        "write_file" if sid == "sess-1" => Err("404".into()), // the worker session expired
        _ => Ok("ok".into()),
    })
    .await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let seq = Arc::new(AtomicU64::new(1));
    let (sid, slug) = open_swarm_worker_session(&client, &seq, &srv.url, true).await.unwrap();
    assert_eq!(sid, "sess-1");
    assert_eq!(slug.as_deref(), Some(crate::worktree::session_slug("sess-1").as_str()));
    {
        let calls = srv.calls.lock().unwrap();
        assert_eq!(calls[0].0, "sess-1");
        assert_eq!(calls[0].1["name"], "manage_worktree");
        assert_eq!(calls[0].1["arguments"]["action"], "enter");
    }

    // The worker's session expires: the new one goes back to the same worktree before writing.
    let (new_sid, val, _) = run_single_mcp_call_unlocked(
        client.clone(),
        seq.clone(),
        Arc::new(AtomicU64::new(0)),
        srv.url.clone(),
        sid,
        TabSessionMode::Override,
        "alpha".into(),
        "write_file".into(),
        json!({ "path": "a", "content": "b" }),
    )
    .await;
    assert_eq!(val["ok"], true, "{val}");
    assert_eq!(new_sid.as_deref(), Some("sess-2"));
    {
        let calls = srv.calls.lock().unwrap();
        assert_eq!(calls[2].0, "sess-2");
        assert_eq!(calls[2].1["name"], "manage_worktree");
        assert_eq!(calls[2].1["arguments"]["name"], json!(slug.unwrap()));
        assert_eq!((calls[3].0.as_str(), &calls[3].1["name"]), ("sess-2", &json!("write_file")));
    }

    let bad = FakeMcp::start(|_, _| Err("Project root is not a Git repository".into())).await;
    let err = open_swarm_worker_session(&client, &seq, &bad.url, true).await.unwrap_err();
    assert!(err.to_string().contains("not a Git repository"), "{err}");
    assert!(open_swarm_worker_session(&client, &seq, &bad.url, false).await.is_ok());
    assert_eq!(bad.tools(), vec!["manage_worktree"], "no isolation asked, none entered");
}

#[tokio::test]
async fn stopping_a_swarm_stops_the_launches_still_waiting() {
    let (tx, mut rx) = mpsc::unbounded_channel::<CdpControlCmd>();
    let run = tokio::spawn(async move {
        let req = SwarmRequest {
            proj_name: "alpha".into(),
            tasks: ["a", "b", "c"].iter().map(|t| (t.to_uppercase(), t.to_string())).collect(),
            ..Default::default()
        };
        req.launch(&tx, None).await
    });
    let Some(CdpControlCmd::OpenTab(first)) = rx.recv().await else { panic!("one tab is opened first") };
    note_swarm_stop();
    let _ = first.reply.unwrap().send(Ok(json!({ "targetId": "T1", "url": "u" })));
    let out = tokio::time::timeout(Duration::from_secs(3), run).await.unwrap().unwrap();
    assert!(rx.recv().await.is_none(), "no other worker may open after the stop");
    assert_eq!(out["count"], 1);
    assert!(out["error"].as_str().unwrap().contains("stopped"), "{out}");
}

// ---- Right profile ----

#[tokio::test]
async fn a_tab_opened_from_a_page_stays_in_its_browser_profile() {
    let mut a = page("A", "https://aistudio.google.com/prompts/1");
    a["browserContextId"] = json!("CTX-A");
    let mut b = page("B", "https://aistudio.google.com/prompts/2");
    b["browserContextId"] = json!("CTX-B");
    let br = FakeBrowser::start(vec![a, b]).await;
    let mgr = br.connect().await;
    br.wait_for(3000, |c| c["sessionId"] == "S-B").await.unwrap();
    br.context("S-B", 1, "https://aistudio.google.com");
    br.call("S-B", 1, "handoff", json!({ "type": "OPEN_HANDOFF_TAB", "prompt": "continue" }));
    let created = br.wait_for(3000, |c| c["method"] == "Target.createTarget").await.unwrap();
    assert_eq!(created["params"]["browserContextId"], "CTX-B");

    // From the app itself nothing says which of the two profiles is meant: a prompt is never sent blindly.
    let err = mgr.open_surface_tab("chat", Some("private plan".into())).await.unwrap_err();
    assert!(err.to_string().contains("profile"), "{err}");
    let opened = br.sent.lock().unwrap().iter().filter(|c| c["method"] == "Target.createTarget").count();
    assert_eq!(opened, 1);
    mgr.disconnect();
}

#[tokio::test]
async fn a_tab_refused_in_a_profile_opens_from_the_page_itself() {
    let mut a = page("A", "https://aistudio.google.com/prompts/1");
    a["browserContextId"] = json!("CTX-REFUSED");
    let br = FakeBrowser::start(vec![a]).await;
    let mgr = br.connect().await;
    br.wait_for(3000, |c| c["sessionId"] == "S-A").await.unwrap();
    br.context("S-A", 1, "https://aistudio.google.com");
    br.call("S-A", 1, "handoff", json!({ "type": "OPEN_HANDOFF_TAB", "prompt": "continue" }));
    // A click in the page keeps its profile; a second createTarget would land in the default one.
    let click = br
        .wait_for(3000, |c| c["sessionId"] == "S-A" && c["params"]["expression"].as_str().unwrap_or("").contains("a.target = '_blank'"))
        .await;
    assert!(click.is_some());
    let asked = br.sent.lock().unwrap().iter().filter(|c| c["method"] == "Target.createTarget").count();
    assert_eq!(asked, 1);
    mgr.disconnect();
}

#[test]
fn a_reconnecting_slot_never_adopts_another_browser() {
    let ep = |browser: &str, port: u16| CdpEndpoint {
        browser: browser.to_string(),
        port,
        ws_path: String::new(),
        source: "http".to_string(),
        pid: None,
        profiles: Vec::new(),
        window_titles: Vec::new(),
    };
    let brave = ep("Brave", 9225);
    let none = select_reconnect_cdp_endpoint(&[ep("Chrome", 9222)], &brave, "brave", |_| false);
    assert!(none.is_none());
    let same = select_reconnect_cdp_endpoint(&[ep("Chrome", 9222), ep("Brave", 9300)], &brave, "brave", |_| false);
    assert_eq!(same.unwrap().port, 9300);
}

fn slot(key: &str, family: &str, tab_url: &str) -> (BrowserConnSlot, mpsc::UnboundedReceiver<CdpControlCmd>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let st = AiStudioStatus { tab_url: tab_url.to_string(), connected: true, running: true, ..Default::default() };
    (
        BrowserConnSlot {
            key: key.to_string(),
            family: family.to_string(),
            source: "http".to_string(),
            cdp_port: 0,
            pid: None,
            stop: Arc::new(StopSignal::default()),
            done: Arc::new(Notify::new()),
            status: Arc::new(Mutex::new(st)),
            ctrl_tx: Arc::new(Mutex::new(Some(tx))),
        },
        rx,
    )
}

#[tokio::test]
async fn the_account_number_comes_from_the_browser_that_opens_the_tab() {
    let mgr = AiStudioManager::default();
    let (brave, _rb) = slot("a-brave", "brave", "https://aistudio.google.com/prompts/new_chat");
    let (chrome, _rc) = slot("b-chrome", "chrome", "https://aistudio.google.com/u/2/prompts/new_chat");
    {
        let mut map = mgr.connections.lock().unwrap();
        map.insert("a-brave".into(), brave);
        map.insert("b-chrome".into(), chrome);
    }
    assert_eq!(mgr.active_google_account_prefix(Some("brave")), "");
    assert_eq!(mgr.active_google_account_prefix(Some("chrome")), "/u/2");
}

#[tokio::test]
async fn a_disconnect_during_a_search_stops_the_watcher() {
    let mgr = AiStudioManager::default();
    mgr.ensure_auto_link_watcher();
    let before = Arc::strong_count(&mgr.connections);
    mgr.stop_auto_link_watcher(); // the task has not run yet: the stop must not be lost
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(Arc::strong_count(&mgr.connections) < before, "the watcher ended");
}

// ---- Extension commands ----

fn heartbeat(client: &str, accepts: Option<bool>) -> Value {
    let mut v = json!({ "clientId": client, "browser": "Chrome", "version": "1", "tabs": [] });
    if let Some(a) = accepts {
        v["acceptsCommands"] = json!(a);
    }
    v
}

#[tokio::test]
async fn an_expired_command_is_never_run_later() {
    let mgr = AiStudioManager::default();
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    mgr.handle_extension_heartbeat(http.clone(), heartbeat("c1", None)).await;
    let err = mgr
        .send_extension_command(Some("ext:c1"), json!({ "type": "EXT_SEND_PROMPT" }), Duration::from_millis(500))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("nothing was done"), "still queued, so surely not done: {err}");
    assert!(!is_unknown_outcome(&err));
    let hb = mgr.handle_extension_heartbeat(http, heartbeat("c1", None)).await;
    assert_eq!(hb["commands"], json!([]));

    let (_id, mut rx) = mgr.register_extension_stream("c2", "Brave", "1");
    let err = mgr
        .send_extension_command(Some("ext:c2"), json!({ "type": "EXT_SEND_PROMPT" }), Duration::from_millis(500))
        .await
        .unwrap_err();
    assert!(rx.recv().await.is_some());
    assert!(is_unknown_outcome(&err), "delivered without an answer: {err}");
}

#[tokio::test]
async fn a_userscript_is_never_given_a_command_it_ignores() {
    let mgr = AiStudioManager::default();
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    mgr.handle_extension_heartbeat(http, heartbeat("tm_1", Some(false))).await;
    assert!(!mgr.enqueue_extension_command(None, json!({ "type": "OPEN_TAB" })));
    let err = mgr
        .send_extension_command(None, json!({ "type": "EXT_LIST_TABS" }), Duration::from_millis(500))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("No connected"), "{err}");
    assert!(build_tampermonkey_userscript(1, "t").contains("acceptsCommands: false"));
}

// ---- Context pack ----

#[test]
fn a_context_pack_never_contains_a_blocked_file() {
    let dir = std::env::temp_dir().join(format!("rebound-pack-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("private-dir")).unwrap();
    fs::write(dir.join("private-dir/notes.md"), "TOP-HIDDEN-CONTENT").unwrap();
    fs::write(dir.join("readme.md"), "visible text").unwrap();
    let rules: crate::config::RulesConfig = serde_json::from_value(json!({ "blockedPaths": ["private-dir"] })).unwrap();
    let pack = build_repo_context_pack_with_rules(&dir, 32_000, &rules).unwrap();
    let txt = pack["content"].as_str().unwrap();
    assert!(txt.contains("visible text"));
    assert!(!txt.contains("TOP-HIDDEN-CONTENT") && !txt.contains("private-dir/notes"), "{txt}");

    let diff = "diff --git a/server.pem b/server.pem\n+KEY\ndiff --git a/src/a.rs b/src/a.rs\n+ok\ndiff --git a/private-dir/notes.md b/private-dir/notes.md\n+no\n";
    assert_eq!(readable_git_diff(diff, &dir, &rules), "diff --git a/src/a.rs b/src/a.rs\n+ok");
    let _ = fs::remove_dir_all(&dir);
}

// ---- Text and settings ----

#[test]
fn an_escape_before_a_wide_character_never_panics() {
    assert_eq!(strip_ansi_codes("a\u{1b}\u{e9}b"), "ab");
    assert_eq!(strip_ansi_codes("a\u{1b}\u{1f600}b\u{1b}"), "ab");
}

#[test]
fn a_warning_at_the_top_of_the_scale_never_panics() {
    let patch = json!({ "contextWarnPct": 99, "contextCriticalPct": 99 });
    let mut prefs = load_aistudio_prefs();
    prefs.apply_bridge_patch(patch.as_object().unwrap());
    assert_eq!(prefs.context_critical_pct, 99);
}

#[test]
fn an_edited_profile_changes_the_settings_signature() {
    let sig = |prompt: &str| {
        let patch = json!({ "customProfiles": [{ "id": "p", "name": "P", "prompt": prompt }] });
        let mut prefs = load_aistudio_prefs();
        prefs.apply_bridge_patch(patch.as_object().unwrap());
        prefs.bridge_settings_sig()
    };
    assert_ne!(sig("one"), sig("two"));
}

// ---- The user keeps their window ----

#[tokio::test]
async fn a_tab_opened_for_an_agent_stays_behind_and_a_click_shows_it() {
    let br = FakeBrowser::start(vec![page("A", "https://aistudio.google.com/prompts/1")]).await;
    let mgr = br.connect().await;
    br.wait_for(3000, |c| c["sessionId"] == "S-A").await.unwrap();
    br.context("S-A", 1, "https://aistudio.google.com");
    br.call("S-A", 1, "handoff", json!({ "type": "OPEN_HANDOFF_TAB", "prompt": "continue" }));
    let by_page = br.wait_for(3000, |c| c["method"] == "Target.createTarget").await.unwrap();
    assert_eq!(by_page["params"]["background"], true);

    // Raw command of an agent: behind too, unless it says otherwise.
    for (asked, expected) in [(json!({ "url": "https://a.example" }), true), (json!({ "url": "https://b.example", "background": false }), false)] {
        let url = asked["url"].clone();
        let _ = mgr
            .send_raw_cdp_command(None, None, "Target.createTarget".into(), asked, None, Duration::from_secs(3))
            .await;
        let sent = br.wait_for(3000, |c| c["params"]["url"] == url).await.unwrap();
        assert_eq!(sent["params"]["background"], expected);
    }

    // The user's own click in the app.
    let _ = mgr.open_surface_tab("chat", None).await;
    let clicked = br
        .wait_for(3000, |c| c["method"] == "Target.createTarget" && c["params"].get("background").is_none())
        .await;
    assert!(clicked.is_some());
    mgr.disconnect();
}

// ---- One approval per browser start ----

async fn start_link(br: &FakeBrowser, name: &str, idle: Duration) -> (PathBuf, tokio::task::JoinHandle<Result<()>>) {
    let file = std::env::temp_dir().join(format!("rebound-link-{name}-{}.json", std::process::id()));
    let _ = fs::remove_file(&file);
    let spec = browser_link::LinkSpec { port: br.port, ws_path: "/devtools/browser/mock".into(), file: file.clone() };
    let task = tokio::spawn(async move { browser_link::hold_link(&spec, idle).await });
    (file, task)
}

async fn link_door(file: &Path) -> (u16, String) {
    for _ in 0..200 {
        if let Some(v) = fs::read(file).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
            return (v["linkPort"].as_u64().unwrap() as u16, format!("/{}", v["token"].as_str().unwrap()));
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    panic!("the link never opened");
}

async fn ask(rx: &mut WsReader, tx: &mut WsWriter, id: u64) -> Value {
    tx.send_text(&json!({ "id": id, "method": "Target.getTargets", "params": {} }).to_string()).await.unwrap();
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(3), rx.next_event()).await.unwrap().unwrap();
        let WsEvent::Text(t) = ev else { panic!("closed instead of answering") };
        let v: Value = serde_json::from_str(&t).unwrap();
        assert!(v["id"].as_u64().unwrap_or(0) < 1_500_000_000, "an answer meant for the link itself: {v}");
        if v["id"] == id {
            return v;
        }
    }
}

#[tokio::test]
async fn an_app_that_vanishes_finds_its_approved_link_back() {
    // This fake browser takes a single connection: a second one would wait for ever, like a prompt.
    let br = FakeBrowser::start(vec![page("A", "https://claude.ai/new")]).await;
    let (file, link) = start_link(&br, "back", Duration::from_secs(60)).await;
    let (port, path) = link_door(&file).await;

    let (mut rx, mut tx) = connect_loopback_ws(port, &path).await.unwrap();
    assert_eq!(ask(&mut rx, &mut tx, 7).await["result"]["targetInfos"][0]["targetId"], "A");
    br.event("", "Target.attachedToTarget", json!({ "sessionId": "S-old" }));
    ask(&mut rx, &mut tx, 8).await;
    drop((rx, tx));
    // Its pages are released, exactly as when the connection itself ended.
    let released = br.wait_for(3000, |c| c["method"] == "Target.detachFromTarget" && c["params"]["sessionId"] == "S-old").await;
    assert!(released.is_some());

    let (mut rx, mut tx) = connect_loopback_ws(port, &path).await.unwrap();
    ask(&mut rx, &mut tx, 9).await;

    // A newcomer replaces an app that hangs.
    let (mut rx2, mut tx2) = connect_loopback_ws(port, &path).await.unwrap();
    ask(&mut rx2, &mut tx2, 10).await;
    assert!(matches!(tokio::time::timeout(Duration::from_secs(3), rx.next_event()).await, Ok(Ok(WsEvent::Closed))));

    // Disconnect frees the browser at once.
    tx2.send_close().await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), link).await.expect("still holding the browser").unwrap().unwrap();
    assert!(!file.exists());
}

#[tokio::test]
async fn a_link_opens_to_its_app_only_and_never_outlives_it_for_long() {
    let br = FakeBrowser::start(Vec::new()).await;
    let (file, link) = start_link(&br, "door", Duration::from_millis(900)).await;
    let (port, path) = link_door(&file).await;
    assert!(connect_loopback_ws(port, "/").await.is_err());
    assert!(connect_loopback_ws(port, &format!("{}0", &path[..path.len() - 1])).await.is_err() || path.ends_with('0'));
    // A web page that would have learnt the address: browsers always send their origin.
    let mut page = TcpStream::connect((LOOPBACK_HOST, port)).await.unwrap();
    page.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\nOrigin: https://evil.example\r\nUpgrade: websocket\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut answer = [0u8; 12];
    page.read_exact(&mut answer).await.unwrap();
    assert_eq!(&answer, b"HTTP/1.1 403");
    // Nobody comes back: the browser is freed.
    tokio::time::timeout(Duration::from_secs(4), link).await.expect("held for ever").unwrap().unwrap();
    assert!(!file.exists());
}

/// A browser window that closes while a script looks through it: reading the next control fails for ever.
#[cfg(target_os = "windows")]
#[test]
fn a_window_that_closes_during_the_scan_never_holds_the_script() {
    let fake = r#"Add-Type -TypeDefinition 'using System;
public class FakeInfo { public int ProcessId = System.Diagnostics.Process.GetCurrentProcess().Id; public int NativeWindowHandle = 0;
  public object ControlType = "Pane"; public string ClassName = "View"; public string Name = ""; public string AutomationId = ""; public bool IsEnabled = true; }
public class FakeNode { public FakeInfo Current = new FakeInfo(); public object[] FindAll(object scope, object what) { return new object[] { new FakeNode() }; } }
public class GoneNode { public FakeInfo Current { get { throw new Exception("the control is gone"); } } }
public class FakeWalker { int n; public object GetFirstChild(object from) { return ++n % 3 == 0 ? (object)new GoneNode() : new FakeNode(); }
  public object GetParent(object n) { return null; }
  public object GetNextSibling(object n) { throw new Exception("the window is gone"); } }';"#;
    // The first PowerShell of a cold machine compiles and loads for a long time (over 20 s seen on a GitHub runner):
    // that wait is the machine's, so it happens here, and the limit below measures the scripts alone.
    let warm = format!("{fake}Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes;[Console]::Out.Write('warm')");
    assert_eq!(windows_cdp::run_hidden_powershell(&warm, Duration::from_secs(120)).unwrap(), "warm");
    // Each one goes on to its own end: the approver used to stop at the first control that vanished, and the
    // question of the browser stayed without an answer.
    let scripts = [
        (build_windows_hide_banner_script_with_timeout("chrome", None, 1), "NO_BANNER:1"),
        (build_windows_cdp_approver_script("chrome").replace("AddSeconds(20)", "AddSeconds(2)"), "TIMEOUT:1:tries=0"),
    ];
    for (script, last_word) in scripts {
        let mut faked = script
            .replace("[System.Windows.Automation.TreeWalker]::ControlViewWalker", "New-Object FakeWalker")
            .replace("[System.Windows.Automation.AutomationElement]::RootElement", "New-Object FakeNode");
        assert_eq!(faked.matches("New-Object Fake").count(), 2, "the script reads the screen another way: adapt this test");
        let at = faked.find("$procCache=@{}").expect("the script has changed: adapt this test");
        faked.insert_str(at, "$reProc='.';");
        let said = windows_cdp::run_hidden_powershell(&format!("{fake}{faked}"), Duration::from_secs(20));
        assert_eq!(said.as_deref().map(str::trim).ok(), Some(last_word), "{said:?}");
    }
    let begun = Instant::now();
    assert!(windows_cdp::run_hidden_powershell("while($true){}", Duration::from_secs(2)).is_err());
    assert!(begun.elapsed() < Duration::from_secs(8));
    let long = windows_cdp::run_hidden_powershell("[Console]::Out.Write('x' * 300000)", Duration::from_secs(20)).unwrap();
    assert_eq!(long.len(), 300_000);
}

/// `detect_surface` gives an agent the port of its browser. Given back, that port said "no browser" for the everyday
/// one, which tells its port in a file only. Each part runs in a process of its own: a stand-in named like the browser,
/// and an agent that looks for it in another home.
#[cfg(target_os = "windows")]
#[test]
fn the_port_of_the_everyday_browser_finds_it_again() {
    let me = std::env::current_exe().unwrap();
    let said = |home: &Path| home.join(r"Google\Chrome\User Data\DevToolsActivePort");
    if let Ok(role) = std::env::var("REBOUND_TEST_ROLE") {
        let file = said(Path::new(&std::env::var("LOCALAPPDATA").unwrap()));
        if role == "browser" {
            let door = std::net::TcpListener::bind((LOOPBACK_HOST, 0)).unwrap();
            fs::write(&file, format!("{}\n/devtools/browser/x", door.local_addr().unwrap().port())).unwrap();
            for mut visitor in door.incoming().flatten() {
                let _ = std::io::Write::write_all(&mut visitor, b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        }
        let (port, _) = discovery::parse_devtools_active_port(&fs::read_to_string(&file).unwrap()).unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let found = rt.block_on(cdp_endpoints_on_port(port)).unwrap();
        assert_eq!((found.len(), found[0].port, found[0].source.as_str()), (1, port, "DevToolsActivePort"));
        return;
    }
    let home = std::env::temp_dir().join(format!("rebound-everyday-{}", std::process::id()));
    fs::create_dir_all(said(&home).parent().unwrap()).unwrap();
    fs::copy(&me, home.join("chrome.exe")).unwrap();
    let play = |exe: &Path, role: &str| {
        let mut part = std::process::Command::new(exe);
        part.args(["the_port_of_the_everyday_browser", "--nocapture"]).env("REBOUND_TEST_ROLE", role).env("LOCALAPPDATA", &home);
        part
    };
    let mut browser = play(&home.join("chrome.exe"), "browser").stdout(Stdio::null()).spawn().unwrap();
    let begun = Instant::now();
    while !said(&home).exists() && begun.elapsed() < Duration::from_secs(60) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let agent = play(&me, "agent").output().unwrap();
    let _ = browser.kill();
    let _ = browser.wait();
    let _ = fs::remove_dir_all(&home);
    assert!(agent.status.success(), "{}{}", String::from_utf8_lossy(&agent.stdout), String::from_utf8_lossy(&agent.stderr));
}
