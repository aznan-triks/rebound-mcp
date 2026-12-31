use super::*;
use tokio::net::TcpListener;

#[test]
fn parses_devtools_active_port_file() {
    let (p, path) = parse_devtools_active_port("9222\n/devtools/browser/abc-123\n").unwrap();
    assert_eq!(p, 9222);
    assert_eq!(path, "/devtools/browser/abc-123");
    assert!(parse_devtools_active_port("notaport\n/foo").is_none());
    assert!(parse_devtools_active_port("9222\nrelative").is_none());
}

#[test]
fn encodes_ws_frames_for_small_and_medium_payloads() {
    let small = encode_ws_client_frame(0x1, b"hello");
    assert_eq!(small[0], 0x81);
    assert_eq!(small[1], 0x80 | 5);
    assert_eq!(small.len(), 2 + 4 + 5);

    let med_payload = vec![b'x'; 300];
    let med = encode_ws_client_frame(0x1, &med_payload);
    assert_eq!(med[0], 0x81);
    assert_eq!(med[1], 0x80 | 126);
    assert_eq!(u16::from_be_bytes([med[2], med[3]]), 300);
    assert_eq!(med.len(), 4 + 4 + 300);
}

#[test]
fn tool_images_are_extracted_for_the_page() {
    let result = json!({ "content": [
        { "type": "text", "text": "Image: a.png" },
        { "type": "image", "mimeType": "image/png", "data": "iVBOR" },
        { "type": "image", "mimeType": "image/png", "data": "" }
    ]});
    let imgs = extract_mcp_images(&result);
    assert_eq!(imgs, vec![json!({ "mimeType": "image/png", "data": "iVBOR" })]);
    let text = extract_mcp_text(&result);
    assert!(text.contains("[image: image/png, attached to this message]"));
    assert!(!text.contains("iVBOR"), "base64 must not leak into the text reply");
    assert!(extract_mcp_images(&json!({ "content": "x" })).is_empty());
}

#[test]
fn write_tools_list_and_xml_formatter_work() {
    assert!(crate::tools::is_side_effect_tool("edit_file"));
    assert!(!crate::tools::is_side_effect_tool("read_file"));
    let xml = format_tool_results_xml(&[json!({
        "ok": true,
        "tool": "read_file",
        "project": "demo",
        "ms": 14,
        "text": "hello world"
    })]);
    assert!(xml.contains("<rebound_results>"));
    assert!(xml.contains("<result tool=\"read_file\" project=\"demo\" status=\"ok\" ms=\"14\">"));
    assert!(xml.contains("hello world"));
}

async fn read_ws_client_text(stream: &mut TcpStream) -> String {
    let mut h = [0u8; 2];
    stream.read_exact(&mut h).await.unwrap();
    let masked = (h[1] & 0x80) != 0;
    let mut len = (h[1] & 0x7f) as usize;
    if len == 126 {
        let mut b = [0u8; 2];
        stream.read_exact(&mut b).await.unwrap();
        len = u16::from_be_bytes(b) as usize;
    } else if len == 127 {
        let mut b = [0u8; 8];
        stream.read_exact(&mut b).await.unwrap();
        len = u64::from_be_bytes(b) as usize;
    }
    let mut mask = [0u8; 4];
    if masked {
        stream.read_exact(&mut mask).await.unwrap();
    }
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload).await.unwrap();
    if masked {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask[i & 3];
        }
    }
    String::from_utf8(payload).unwrap()
}

async fn write_ws_server_text(stream: &mut TcpStream, text: &str) {
    let bytes = text.as_bytes();
    let mut frame = Vec::with_capacity(10 + bytes.len());
    frame.push(0x81);
    if bytes.len() < 126 {
        frame.push(bytes.len() as u8);
    } else {
        frame.push(126);
        frame.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    }
    frame.extend_from_slice(bytes);
    stream.write_all(&frame).await.unwrap();
    stream.flush().await.unwrap();
}

/// The browser announces each document before the page can call the bridge.
fn page_context_event(sid: &str) -> String {
    json!({
        "method": "Runtime.executionContextCreated",
        "sessionId": sid,
        "params": { "context": { "id": 1, "uniqueId": "U1", "origin": format!("https://{AISTUDIO_HOST}"), "auxData": {} } }
    })
    .to_string()
}

#[tokio::test]
async fn cdp_bridge_attaches_injects_and_replies_to_binding_call() {
    let listener = TcpListener::bind(format!("{LOOPBACK_HOST}:0")).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel::<String>();

    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let n = sock.read(&mut buf).await.unwrap();
        let req = String::from_utf8_lossy(&buf[..n]);
        assert!(req.contains("GET /devtools/browser/mock HTTP/1.1"));
        let resp = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: mock\r\n\r\n";
        sock.write_all(resp.as_bytes()).await.unwrap();

        // Expect Target.getTargets
        let m1: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
        assert_eq!(m1["method"], "Target.getTargets");
        let mock_tab_url = format!("https://{AISTUDIO_HOST}/prompts/123");
        write_ws_server_text(
            &mut sock,
            &json!({
                "id": m1["id"],
                "result": {
                    "targetInfos": [{
                        "targetId": "T1",
                        "type": "page",
                        "title": "My AI Studio Chat",
                        "url": mock_tab_url
                    }]
                }
            })
            .to_string(),
        )
        .await;

        // Expect Target.attachToTarget
        let m2: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
        assert_eq!(m2["method"], "Target.attachToTarget");
        write_ws_server_text(
            &mut sock,
            &json!({ "id": m2["id"], "result": { "sessionId": "S-MOCK" } }).to_string(),
        )
        .await;

        // Read 7 setup commands (Page.enable, Runtime.enable, Emulation.setFocusEmulationEnabled, Runtime.addBinding, addScript, evaluate, Target.setDiscoverTargets)
        // Must NOT send Browser.setDownloadBehavior (hijacks Brave/Chrome native downloads).
        let mut saw_binding = false;
        let mut saw_inject = false;
        let mut saw_focus = false;
        let mut saw_download = false;
        let mut saw_discover = false;
        for _ in 0..7 {
            let m: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
            if m["method"] == "Emulation.setFocusEmulationEnabled" && m["params"]["enabled"] == true {
                saw_focus = true;
            }
            if m["method"] == "Runtime.addBinding" && m["params"]["name"] == "__reboundCdpCall" {
                saw_binding = true;
            }
            if m["method"] == "Browser.setDownloadBehavior" {
                saw_download = true;
            }
            if m["method"] == "Target.setDiscoverTargets" && m["params"]["discover"] == true {
                saw_discover = true;
            }
            if m["method"] == "Runtime.evaluate"
                && m["params"]["expression"]
                    .as_str()
                    .unwrap_or("")
                    .contains("ReboundProtocol")
            {
                saw_inject = true;
            }
        }
        assert!(saw_focus && saw_binding && saw_inject && !saw_download && saw_discover);

        // Simulate page invoking __reboundCdpCall with GET_STATE
        write_ws_server_text(&mut sock, &page_context_event("S-MOCK")).await;
        write_ws_server_text(
            &mut sock,
            &json!({
                "method": "Runtime.bindingCalled",
                "sessionId": "S-MOCK",
                "params": {
                    "executionContextId": 1,
                    "name": "__reboundCdpCall",
                    "payload": json!({ "id": "cdp_1", "msg": { "type": "GET_STATE" } }).to_string()
                }
            })
            .to_string(),
        )
        .await;

        // Expect Runtime.evaluate calling window.__reboundCdpReply("cdp_1", ...)
        // Skip any background heartbeat (__reboundCdpTick) frames that may arrive first under load.
        let expr = loop {
            let reply_cmd: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
            let candidate = reply_cmd["params"]["expression"].as_str().unwrap_or("").to_string();
            if candidate.contains("__reboundCdpTick") {
                continue;
            }
            break candidate;
        };
        let _ = reply_tx.send(expr);
    });

    let mgr = AiStudioManager::default();
    let st = mgr
        .start_with_endpoint(
            CdpEndpoint {
                browser: "MockChrome".to_string(),
                port,
                ws_path: "/devtools/browser/mock".to_string(),
                source: "test".to_string(),
                pid: None,
                profiles: Vec::new(),
                window_titles: Vec::new(),
            },
            false,
            false,
            false,
            "auto".to_string(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(st["connected"], true);
    assert_eq!(st["tabTitle"], "My AI Studio Chat");
    assert_eq!(st["attachedTabs"], 1);

    let reply_expr = tokio::time::timeout(Duration::from_secs(10), reply_rx)
        .await
        .unwrap()
        .unwrap();
    assert!(reply_expr.contains("__reboundCdpReply(\"cdp_1\""));
    assert!(reply_expr.contains("\"transport\":\"cdp\""));
    mgr.disconnect();
}

#[test]
fn browser_endpoint_matching_supports_names_and_ports() {
    let ep_chrome = CdpEndpoint {
        browser: "Chrome".to_string(),
        port: 9224,
        ws_path: "/devtools/browser/1".to_string(),
        source: "DevToolsActivePort".to_string(),
        pid: Some(18628),
        profiles: Vec::new(),
        window_titles: Vec::new(),
    };
    let ep_brave = CdpEndpoint {
        browser: "Brave".to_string(),
        port: 9225,
        ws_path: "/devtools/browser/2".to_string(),
        source: "DevToolsActivePort".to_string(),
        pid: Some(22000),
        profiles: Vec::new(),
        window_titles: Vec::new(),
    };
    assert!(endpoint_matches_browser(&ep_chrome, "auto"));
    assert!(endpoint_matches_browser(&ep_chrome, "chrome"));
    assert!(!endpoint_matches_browser(&ep_chrome, "brave"));
    assert!(endpoint_matches_browser(&ep_brave, "brave"));
    assert!(endpoint_matches_browser(&ep_chrome, "port:9224"));
    assert!(!endpoint_matches_browser(&ep_brave, "port:9224"));
}

#[test]
fn non_browser_embedded_targets_are_filtered_out() {
    let ts_targets = vec![json!({
        "type": "page",
        "title": "TeamSpeak Client UI",
        "url": "tsui://default/index.html#/connection8/channel1"
    })];
    assert!(!is_likely_web_browser_targets(&ts_targets));

    let chrome_targets = vec![json!({
        "type": "page",
        "title": "Google AI Studio",
        "url": "https://aistudio.google.com/prompts/new_chat"
    })];
    assert!(is_likely_web_browser_targets(&chrome_targets));

    let empty_targets: Vec<Value> = vec![];
    assert!(is_likely_web_browser_targets(&empty_targets));
}

#[tokio::test]
async fn cdp_bridge_persistent_attaches_second_tab_dynamically() {
    let listener = TcpListener::bind(format!("{LOOPBACK_HOST}:0")).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tab2_reply_tx, tab2_reply_rx) = tokio::sync::oneshot::channel::<(String, String)>();
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();

    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let _ = sock.read(&mut buf).await.unwrap();
        let resp = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: mock\r\n\r\n";
        sock.write_all(resp.as_bytes()).await.unwrap();

        // 1. Target.getTargets -> 1 initial tab
        let m1: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
        assert_eq!(m1["method"], "Target.getTargets");
        let tab1_url = format!("https://{AISTUDIO_HOST}/prompts/chat1");
        write_ws_server_text(
            &mut sock,
            &json!({
                "id": m1["id"],
                "result": {
                    "targetInfos": [{
                        "targetId": "T1",
                        "type": "page",
                        "title": "Chat 1",
                        "url": tab1_url
                    }]
                }
            })
            .to_string(),
        )
        .await;

        // 2. Attach to T1
        let m2: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
        assert_eq!(m2["method"], "Target.attachToTarget");
        write_ws_server_text(
            &mut sock,
            &json!({ "id": m2["id"], "result": { "sessionId": "S-TAB-1" } }).to_string(),
        )
        .await;

        // 3. Read 6 setup commands + Target.setDiscoverTargets
        let mut saw_discover = false;
        for _ in 0..7 {
            let m: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
            if m["method"] == "Target.setDiscoverTargets" && m["params"]["discover"] == true {
                saw_discover = true;
            }
        }
        assert!(saw_discover);

        // 4. Emit Target.targetInfoChanged for a newly navigated 2nd AI Studio tab
        let tab2_url = format!("https://{AISTUDIO_HOST}/prompts/chat2");
        write_ws_server_text(
            &mut sock,
            &json!({
                "method": "Target.targetInfoChanged",
                "params": {
                    "targetInfo": {
                        "targetId": "T2",
                        "type": "page",
                        "title": "Chat 2",
                        "url": tab2_url
                    }
                }
            })
            .to_string(),
        )
        .await;

        // 5. Expect Target.attachToTarget for T2 (skip any concurrent background Runtime.evaluate tick/verifier on S-TAB-1)
        let m_att2: Value = loop {
            let m: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
            if m["method"] == "Runtime.evaluate" && m["sessionId"] == "S-TAB-1" {
                continue;
            }
            break m;
        };
        assert_eq!(m_att2["method"], "Target.attachToTarget");
        assert_eq!(m_att2["params"]["targetId"], "T2");
        write_ws_server_text(
            &mut sock,
            &json!({ "id": m_att2["id"], "result": { "sessionId": "S-TAB-2" } }).to_string(),
        )
        .await;

        // 6. Expect 6 setup commands targeting S-TAB-2 (ignore concurrent background ticks on S-TAB-1)
        let mut saw_tab2_inject = false;
        let mut tab2_setup_count = 0;
        while tab2_setup_count < 6 {
            let m: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
            if m["method"] == "Runtime.evaluate" && m["sessionId"] == "S-TAB-1" {
                continue;
            }
            assert_eq!(m["sessionId"], "S-TAB-2");
            if m["method"] == "Page.addScriptToEvaluateOnNewDocument" {
                saw_tab2_inject = true;
            }
            tab2_setup_count += 1;
        }
        assert!(saw_tab2_inject);

        // 7. Invoke __reboundCdpCall on S-TAB-2 and verify reply routes to S-TAB-2
        write_ws_server_text(&mut sock, &page_context_event("S-TAB-2")).await;
        write_ws_server_text(
            &mut sock,
            &json!({
                "method": "Runtime.bindingCalled",
                "sessionId": "S-TAB-2",
                "params": {
                    "executionContextId": 1,
                    "name": "__reboundCdpCall",
                    "payload": json!({ "id": "cdp_tab2", "msg": { "type": "GET_STATE" } }).to_string()
                }
            })
            .to_string(),
        )
        .await;
        let (sid, expr) = loop {
            let reply_cmd: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
            let candidate = reply_cmd["params"]["expression"].as_str().unwrap_or("").to_string();
            if candidate.contains("__reboundCdpTick") {
                continue;
            }
            let s = reply_cmd["sessionId"].as_str().unwrap_or("").to_string();
            break (s, candidate);
        };
        let _ = tab2_reply_tx.send((sid, expr));
        let _ = done_rx.await;
    });

    let mgr = AiStudioManager::default();
    let st = mgr
        .start_with_endpoint(
            CdpEndpoint {
                browser: "MockChrome".to_string(),
                port,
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
    assert_eq!(st["connected"], true);

    let (sid, expr) = tokio::time::timeout(Duration::from_secs(10), tab2_reply_rx)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(sid, "S-TAB-2");
    assert!(expr.contains("__reboundCdpReply(\"cdp_tab2\""));

    let st2 = mgr.status_json().await;
    assert_eq!(st2["attachedTabs"], 2);
    assert_eq!(st2["tabTitle"], "Chat 2");
    let _ = done_tx.send(());
    mgr.disconnect();
}

#[test]
fn windows_cdp_approver_script_targets_specific_browser_and_unique_dialog() {
    let s_chrome = build_windows_cdp_approver_script("chrome");
    assert!(s_chrome.contains("^chrome$"));
    assert!(s_chrome.contains("Turn off in settings"));
    assert!(s_chrome.contains("InvokePattern"));
    assert!(s_chrome.contains("Autoriser"));
    assert!(s_chrome.contains("ControlType]::Document"));
    assert!(s_chrome.contains("ConfirmInfoBarWithNormalLabel"));
    assert!(s_chrome.contains("InfoBarContainerView"));
    assert!(s_chrome.contains("TIMEOUT:"));
    assert!(!s_chrome.contains("TreeScope]::Descendants"));
    let s_auto = build_windows_cdp_approver_script("auto");
    assert!(s_auto.contains("^(chrome|brave|msedge|vivaldi|chromium)$"));
}

#[test]
fn windows_cdp_approver_script_fixes_depth_focus_retry_and_foreground_restore() {
    let s = build_windows_cdp_approver_script("chrome");
    // PowerShell comma operator binds tighter than '+': @($ch,$d+1) pushes a 3-element array with $d=0 forever
    assert!(
        !s.contains("$ch,$d+1"),
        "approver script must wrap ($d+1) in parentheses to avoid PowerShell comma precedence bug"
    );
    assert!(s.contains("($d+1)"));
    // Chromium ignores UIA InvokePattern on unfocused RemoteDebuggingDialog unless focused
    assert!(s.contains("HasKeyboardFocus"));
    assert!(s.contains("SetFocus()"));
    // Must save and restore previous foreground window when SetFocus is needed
    assert!(s.contains("GetForegroundWindow"));
    assert!(s.contains("SetForegroundWindow"));
    // Must NOT exit immediately on first Invoke() without verifying the modal closed
    assert!(
        !s.contains("$inv.Invoke(); Write-Output ('APPROVED:'+$pn+':'+$bn); exit 0;"),
        "approver script must verify the modal closed and retry across Chromium input-protection delay"
    );
    assert!(s.contains("APPROVED:"));
}

#[test]
fn auto_link_watcher_skips_discovery_when_all_wanted_browsers_connected() {
    let mgr = AiStudioManager::default();
    let mut prefs = AiStudioPrefs::default();
    prefs.persistent = true;
    prefs.browser = "chrome".to_string();
    prefs.auto_link_browsers = vec!["chrome".to_string()];

    assert!(!mgr.all_wanted_browsers_have_active_slots(&prefs));

    // Insert an active Chrome slot
    {
        let mut map = mgr.connections.lock().unwrap();
        map.insert(
            "pid:1234".to_string(),
            BrowserConnSlot {
                key: "pid:1234".to_string(),
                family: "chrome".to_string(),
                source: "http:9224".to_string(),
                cdp_port: 9224,
                pid: Some(1234),
                stop: Arc::new(StopSignal::default()),
                done: Arc::new(Notify::new()),
                status: Arc::new(Mutex::new(AiStudioStatus {
                    running: true,
                    connected: true,
                    phase: "connected".to_string(),
                    ..Default::default()
                })),
                ctrl_tx: Arc::new(Mutex::new(None)),
            },
        );
    }

    assert!(mgr.all_wanted_browsers_have_active_slots(&prefs));

    // Adding brave to auto_link_browsers means not all wanted browsers are connected
    prefs.auto_link_browsers.push("brave".to_string());
    assert!(!mgr.all_wanted_browsers_have_active_slots(&prefs));

    // With empty auto_link_browsers and browser == "auto", never skip discovery
    prefs.auto_link_browsers.clear();
    prefs.browser = "auto".to_string();
    assert!(!mgr.all_wanted_browsers_have_active_slots(&prefs));
}

#[tokio::test]
async fn attach_endpoint_slot_prevents_concurrent_duplicate_connections_and_cancels_hanging_handshake() {
    use std::sync::atomic::AtomicUsize;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let accepts = Arc::new(AtomicUsize::new(0));
    let accepts_srv = accepts.clone();
    // Mock server that holds TCP connections open without completing WebSocket handshake
    let srv = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            accepts_srv.fetch_add(1, Ordering::SeqCst);
            held.push(stream);
        }
    });

    let mgr = AiStudioManager::default();
    let ep = CdpEndpoint {
        browser: "Chrome".to_string(),
        port,
        ws_path: "/devtools/browser/hanging".to_string(),
        source: "test".to_string(),
        pid: Some(99999),
        profiles: Vec::new(),
        window_titles: Vec::new(),
    };

    let mgr1 = mgr.clone();
    let ep1 = ep.clone();
    let h1 = tokio::spawn(async move {
        mgr1.attach_endpoint_slot(ep1, false, true, false, "chrome".to_string(), None).await
    });

    // Wait briefly so h1 reserves the slot and starts its handshake
    tokio::time::sleep(Duration::from_millis(120)).await;

    // Second concurrent attach for the exact same endpoint must short-circuit immediately
    // without opening a second TCP connection (no stacked Chrome approval modal).
    let r2 = tokio::time::timeout(
        Duration::from_secs(2),
        mgr.attach_endpoint_slot(ep.clone(), false, true, false, "chrome".to_string(), None),
    )
    .await
    .expect("second concurrent attach should return immediately");
    assert!(r2.is_ok());
    assert_eq!(accepts.load(Ordering::SeqCst), 1, "only one CDP handshake must be attempted");

    // Disconnecting must immediately cancel the hanging handshake via StopSignal
    mgr.disconnect();
    let r1 = tokio::time::timeout(Duration::from_secs(3), h1)
        .await
        .expect("hanging handshake should abort immediately on disconnect")
        .unwrap();
    assert!(r1.is_err());
    srv.abort();
}

#[test]
fn parses_open_browser_windows_and_enriches_cdp_endpoints() {
    let mut eps = vec![CdpEndpoint {
        browser: "Chrome".to_string(),
        port: 9224,
        ws_path: "/devtools/browser/1".to_string(),
        source: "DevToolsActivePort".to_string(),
        pid: Some(18628),
        profiles: Vec::new(),
        window_titles: Vec::new(),
    }];
    let sample = concat!(
        "18549292\t18628\tchrome\tWork (Main)\tTarget Chrome - Google Chrome\n",
        "31723580\t18628\tchrome\tAgent Profile\tGoogle AI Studio - Google Chrome\n",
        "199160\t18628\tchrome\tGuest\tPipeline Sheets - Google Chrome\n"
    );
    let wins = parse_windows_browser_probe_output(sample, &eps);
    assert_eq!(wins.len(), 3);
    assert_eq!(wins[0].profile, "Work (Main)");
    assert_eq!(wins[0].title, "Target Chrome");
    assert_eq!(wins[0].cdp_port, Some(9224));
    assert_eq!(wins[1].profile, "Agent Profile");
    assert_eq!(wins[2].profile, "Guest");

    enrich_endpoints_with_windows(&mut eps, &wins);
    assert_eq!(eps[0].profiles, vec!["Work (Main)", "Agent Profile", "Guest"]);
    assert_eq!(eps[0].window_titles.len(), 3);

    let focus_script = build_windows_focus_browser_script(Some(18549292), None, "chrome");
    assert!(focus_script.contains("18549292"));
    assert!(focus_script.contains("SetForegroundWindow"));
}

#[test]
fn bridge_settings_default_disables_auto_inject() {
    let def = BridgeSettings::default();
    assert!(!def.auto_inject);
    assert_eq!(def.mode, "full_auto");
    assert_eq!(def.turn_delay_ms, 120);
}

#[test]
fn truncate_batch_sections_preserves_small_subresults() {
    let batch = format!(
        "===== [1] read_file =====\nSMALL_ONE\n\n===== [2] read_file =====\n{}\n\n===== [3] read_file =====\nSMALL_MID\n\n===== [4] read_file =====\nSMALL_END",
        "X".repeat(5000)
    );
    let out = truncate_batch_sections(&batch, 1600);
    assert!(out.contains("SMALL_ONE"));
    assert!(out.contains("SMALL_MID"));
    assert!(out.contains("SMALL_END"));
    assert!(out.contains("truncated"));
    assert!(out.chars().count() < 2000);
}

#[test]
fn format_tool_results_xml_scales_single_result_cap_above_36k() {
    let big = "Y".repeat(50_000);
    let xml = format_tool_results_xml(&[json!({
        "ok": true,
        "tool": "batch_read",
        "project": "demo",
        "ms": 42,
        "text": big
    })]);
    assert!(!xml.contains("truncated"), "single 50k result should fit inside 200k dynamic cap");
    assert!(xml.len() > 50_000);
}

#[test]
fn ansi_stripping_line_aware_truncation_and_batch_partial_errors() {
    let dirty = "\x1b[2J\x1b[38;2;34;139;34mPASSED\x1b[0m 47/47";
    assert_eq!(strip_ansi_codes(dirty), "PASSED 47/47");

    let mut numbered = String::from("File: big.gd (300 lines)\n\n");
    for i in 1..=300 {
        numbered.push_str(&format!("{i:4} | var line_{i} = \"{}\"\n", "x".repeat(40)));
    }
    let trunc = truncate_smart(&numbered, 1800);
    assert!(trunc.contains("~lines "), "expected line range hint, got: {trunc}");
    assert!(trunc.contains("read_file(offset="));

    let batch_err = "===== [1] edit_file =====\nERROR: old_text not found\n\n===== [2] execute_command =====\nExit code: 105\nFailed\n\n===== [3] git_status =====\n## main";
    let (se, st) = detect_batch_sub_errors(batch_err);
    assert_eq!((se, st), (2, 3));

    let xml = format_tool_results_xml(&[json!({
        "ok": true,
        "tool": "batch",
        "project": "demo",
        "ms": 95,
        "text": format!("\x1b[31m{batch_err}\x1b[0m"),
    })]);
    assert!(xml.contains("status=\"partial_error\""));
    assert!(xml.contains("errors=\"2/3\""));
    assert!(!xml.contains('\x1b'));
}

#[test]
fn per_tab_mcp_sessions_are_isolated_and_cleaned_up() {
    let total = Arc::new(AtomicU64::new(0));
    let mut bridge = LocalMcpBridge::new(total);
    bridge.update_session_id("tab-A", "local_9001", TabSessionMode::TabDedicated, "sid-A".into());
    bridge.update_session_id("tab-B", "local_9001", TabSessionMode::TabDedicated, "sid-B".into());
    assert_eq!(bridge.effective_session_id("tab-A", "local_9001").0, "sid-A");
    assert_eq!(bridge.effective_session_id("tab-B", "local_9001").0, "sid-B");
    bridge.cleanup_tab("tab-A");
    assert_eq!(bridge.effective_session_id("tab-A", "local_9001").0, "");
    assert_eq!(bridge.effective_session_id("tab-B", "local_9001").0, "sid-B");
}

#[tokio::test]
async fn get_state_returns_unchanged_when_known_version_matches() {
    let total = Arc::new(AtomicU64::new(0));
    let mut bridge = LocalMcpBridge::new(total);
    bridge.last_refresh_at = Some(Instant::now());
    bridge.projects.insert(
        "local_9999".to_string(),
        ConnectedProject {
            id: "local_9999".to_string(),
            name: "demo".to_string(),
            folder: "C:/demo".to_string(),
            port: 9999,
            url: "http://127.0.0.1:9999/mcp/tok".to_string(),
            icon_data_url: String::new(),
            has_custom_icon: false,
            enabled: true,
            connected: true,
            session_id: "sid".to_string(),
            tools: vec![json!({"name": "read_file"})],
            instructions: String::new(),
            last_error: String::new(),
        },
    );
    let r1 = bridge.handle_ui_msg(&json!({ "type": "GET_STATE" })).await;
    let ver = r1["state"]["stateVersion"].as_str().unwrap_or("").to_string();
    assert!(!ver.is_empty());

    let r2 = bridge
        .handle_ui_msg(&json!({ "type": "GET_STATE", "knownVersion": ver }))
        .await;
    assert_eq!(r2["ok"], true);
    assert_eq!(r2["unchanged"], true);
    assert!(r2.get("state").is_none());

    bridge.settings.mode = "manual".to_string();
    let r3 = bridge
        .handle_ui_msg(&json!({ "type": "GET_STATE", "knownVersion": ver }))
        .await;
    assert_eq!(r3["ok"], true);
    assert!(r3.get("unchanged").is_none());
    assert_eq!(r3["state"]["settings"]["mode"], "manual");
}

#[test]
fn sanitize_mcp_error_redacts_secret_tokens() {
    let raw = "error sending request for url (http://127.0.0.1:9502/mcp/99740925071f5c7f6c4b2caa1871091f6081b8ccb58ea462)";
    let clean = sanitize_mcp_error(raw);
    assert!(clean.contains("/mcp/[REDACTED]"));
    assert!(!clean.contains("99740925071f5c7f"));
}

#[test]
fn classify_cdp_target_url_recognizes_aistudio_gemini_claude_and_deepseek() {
    assert_eq!(
        classify_cdp_target_url("https://aistudio.google.com/prompts/new_chat"),
        Some(CdpTargetKind::AiStudio)
    );
    assert_eq!(
        classify_cdp_target_url("https://gemini.google.com/app/abc123"),
        Some(CdpTargetKind::GeminiWeb)
    );
    assert_eq!(
        classify_cdp_target_url("https://claude.ai/chat/abc-123"),
        Some(CdpTargetKind::ClaudeWeb)
    );
    assert_eq!(
        classify_cdp_target_url("https://chat.deepseek.com/a/chat/s/ds-123"),
        Some(CdpTargetKind::DeepSeekWeb)
    );
    assert_eq!(classify_cdp_target_url("https://example.com"), None);
}

#[test]
fn chat_agent_cdp_script_bundles_protocol_chat_agent_and_adapters() {
    assert_eq!(
        classify_cdp_target_url(&format!("https://{QWEN_WEB_HOST}/c/qw-456")),
        Some(CdpTargetKind::QwenWeb)
    );
    let script = build_cdp_chat_agent_script();
    assert!(script.contains("__reboundCdpSend"), "missing CDP RPC shim");
    assert!(script.contains("ReboundProtocol"), "missing protocol.js for <rebound_call>");
    assert!(script.contains("ReboundChatAgent"), "missing chat-agent.js shared engine");
    assert!(script.contains("ReboundAutoContinue"), "missing autocontinue.js");
    assert!(script.contains("registerAdapter('deepseek'"), "missing deepseek adapter");
    assert!(script.contains("registerAdapter('qwen'"), "missing qwen adapter");
}

#[test]
fn format_tool_results_xml_respects_compact_128k_chat_budget() {
    let huge = "line content for 128k context test\n".repeat(2500);
    let xml = format_tool_results_xml_with_budget(
        &[
            json!({ "ok": true, "tool": "read_file", "project": "demo", "ms": 12, "text": huge }),
            json!({ "ok": true, "tool": "read_file", "project": "demo", "ms": 9, "text": huge }),
        ],
        28_000,
    );
    assert!(xml.chars().count() < 32_000, "compact 28k budget must cap total payload (got {})", xml.chars().count());
    assert!(xml.contains("truncated"));
}

#[tokio::test]
async fn cdp_bridge_injects_autocontinue_into_gemini_web_tab() {
    let listener = TcpListener::bind(format!("{LOOPBACK_HOST}:0")).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<bool>();

    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let _ = sock.read(&mut buf).await.unwrap();
        let resp = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: mock\r\n\r\n";
        sock.write_all(resp.as_bytes()).await.unwrap();

        let m1: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
        assert_eq!(m1["method"], "Target.getTargets");
        let mock_url = format!("https://{GEMINI_WEB_HOST}/app/session-1");
        write_ws_server_text(
            &mut sock,
            &json!({
                "id": m1["id"],
                "result": {
                    "targetInfos": [{
                        "targetId": "G1",
                        "type": "page",
                        "title": "Gemini",
                        "url": mock_url
                    }]
                }
            })
            .to_string(),
        )
        .await;

        let m2: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
        assert_eq!(m2["method"], "Target.attachToTarget");
        write_ws_server_text(
            &mut sock,
            &json!({ "id": m2["id"], "result": { "sessionId": "S-GEM" } }).to_string(),
        )
        .await;

        // Expect 7 commands (Page.enable, Runtime.enable, Emulation.setFocusEmulationEnabled, Runtime.addBinding, Page.addScriptToEvaluateOnNewDocument, Runtime.evaluate, Target.setDiscoverTargets)
        let mut saw_autocontinue = false;
        let mut saw_binding = false;
        let mut saw_focus = false;
        let mut saw_discover = false;
        for _ in 0..7 {
            let m: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
            if m["method"] == "Emulation.setFocusEmulationEnabled" && m["params"]["enabled"] == true {
                saw_focus = true;
            }
            if m["method"] == "Runtime.addBinding" && m["params"]["name"] == "__reboundCdpCall" {
                saw_binding = true;
            }
            if m["method"] == "Target.setDiscoverTargets" && m["params"]["discover"] == true {
                saw_discover = true;
            }
            if m["method"] == "Runtime.evaluate" {
                let expr = m["params"]["expression"].as_str().unwrap_or("");
                if expr.contains("ReboundAutoContinue") && expr.contains("__reboundCdpSend") && expr.contains("__reboundOnCdpTick") {
                    saw_autocontinue = true;
                }
            }
        }
        // Verify unthrottled SLEEP_MS helper works via __reboundCdpCall without blocking
        write_ws_server_text(&mut sock, &page_context_event("S-GEM")).await;
        write_ws_server_text(
            &mut sock,
            &json!({
                "method": "Runtime.bindingCalled",
                "sessionId": "S-GEM",
                "params": {
                    "executionContextId": 1,
                    "name": "__reboundCdpCall",
                    "payload": json!({ "id": "cdp_sleep", "msg": { "type": "SLEEP_MS", "ms": 10 } }).to_string()
                }
            })
            .to_string(),
        )
        .await;
        let sleep_ok = loop {
            let sleep_reply: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
            let expr = sleep_reply["params"]["expression"].as_str().unwrap_or("");
            if expr.contains("__reboundCdpReply(\"cdp_sleep\"") {
                break true;
            }
            if expr.contains("__reboundCdpTick") || expr.contains("__reboundAutoContinueInstalled") || expr.contains("__reboundAiStudioBridgeInstalled") {
                continue;
            }
            break false;
        };
        let _ = done_tx.send(saw_focus && saw_autocontinue && saw_binding && saw_discover && sleep_ok);
    });

    let mgr = AiStudioManager::default();
    let st = mgr
        .start_with_endpoint(
            CdpEndpoint {
                browser: "MockChrome".to_string(),
                port,
                ws_path: "/devtools/browser/mock".to_string(),
                source: "test".to_string(),
                pid: None,
                profiles: Vec::new(),
                window_titles: Vec::new(),
            },
            false,
            false,
            false,
            "auto".to_string(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(st["connected"], true);
    assert_eq!(st["attachedTabs"], 1);
    assert!(st["tabUrl"].as_str().unwrap_or("").contains(GEMINI_WEB_HOST));
    let ok = tokio::time::timeout(Duration::from_secs(3), done_rx)
        .await
        .unwrap()
        .unwrap();
    assert!(ok, "Gemini Web tab should receive ReboundAutoContinue + __reboundCdpCall ground-truth bridge");
    mgr.disconnect();
}

#[tokio::test]
async fn autocontinue_ground_truth_aggregates_live_dashboard_state() {
    let l1 = TcpListener::bind(format!("{LOOPBACK_HOST}:0")).await.unwrap();
    let p1 = l1.local_addr().unwrap().port();
    tokio::spawn(async move {
        if let Ok((mut sock, _)) = l1.accept().await {
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await;
            let body = json!({
                "port": p1,
                "project": "D:/dev/rebound-mcp",
                "sessions": [{ "title": "Debug AI Studio Bridge", "client": "Gemini Web" }],
                "jobs": [{ "id": "job-1", "status": "running" }],
                "activeCalls": [],
                "pendingAccessRequests": [],
                "plan": {
                    "hasPlan": true,
                    "totalSteps": 4,
                    "doneSteps": 2,
                    "remainingSteps": 2,
                    "blockedSteps": 0,
                    "nextStepTitle": "Upload remaining 4 files"
                }
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let l2 = TcpListener::bind(format!("{LOOPBACK_HOST}:0")).await.unwrap();
    let p2 = l2.local_addr().unwrap().port();
    tokio::spawn(async move {
        if let Ok((mut sock, _)) = l2.accept().await {
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await;
            let body = json!({
                "port": p2,
                "project": "D:/dev/other-kit",
                "sessions": [{ "title": "Menage et kit", "client": "Gemini Web" }],
                "jobs": [],
                "activeCalls": [{ "id": 9 }],
                "pendingAccessRequests": [{ "id": "req-1", "kind": "folder", "target": "D:/extra" }],
                "plan": { "hasPlan": false }
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let client = reqwest::Client::new();
    let gt = fetch_autocontinue_ground_truth(
        &client,
        vec![
            (loopback_url(p1, "/api/dashboard"), "tok1".to_string()),
            (loopback_url(p2, "/api/dashboard"), "tok2".to_string()),
        ],
    )
    .await;
    assert_eq!(gt["connectedServers"], 2);
    assert_eq!(gt["runningJobs"], 1);
    assert_eq!(gt["activeCalls"], 1);
    assert_eq!(gt["pendingAccessCount"], 1);
    assert_eq!(gt["pendingAccessSummary"], "folder: D:/extra");
    assert_eq!(gt["hasPlan"], true);
    assert_eq!(gt["totalSteps"], 4);
    assert_eq!(gt["doneSteps"], 2);
    assert_eq!(gt["remainingSteps"], 2);
    assert_eq!(gt["nextStepTitle"], "Upload remaining 4 files");
    let srvs = gt["servers"].as_array().expect("servers array");
    assert_eq!(srvs.len(), 2);
    let s1 = srvs.iter().find(|s| s["name"] == "rebound-mcp").expect("rebound-mcp server");
    let s2 = srvs.iter().find(|s| s["name"] == "other-kit").expect("other-kit server");
    assert_eq!(s1["nextStepTitle"], "Upload remaining 4 files");
    assert_eq!(s1["sessionTitles"][0], "Debug AI Studio Bridge");
    assert_eq!(s2["hasPlan"], false);
    assert_eq!(s2["nextStepTitle"], "");
    assert_eq!(s2["sessionTitles"][0], "Menage et kit");
}

#[tokio::test]
async fn autocontinue_ground_truth_isolates_parallel_sessions_and_plan_owners() {
    let l1 = TcpListener::bind(format!("{LOOPBACK_HOST}:0")).await.unwrap();
    let p1 = l1.local_addr().unwrap().port();
    tokio::spawn(async move {
        if let Ok((mut sock, _)) = l1.accept().await {
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await;
            let body = json!({
                "port": p1,
                "project": "D:/dev/workspace",
                "sessions": [
                    { "id": "s-secrets", "title": "Improve secrets manager", "client": "Gemini Web", "active": 0 },
                    { "id": "s-tv", "title": "CleanYourTV sur minibox", "client": "Gemini Web", "active": 1 }
                ],
                "jobs": [
                    { "id": "job-55", "status": "running", "sessionId": "s-tv" },
                    { "id": "job-58", "status": "running", "sessionId": "s-tv" }
                ],
                "activeCalls": [
                    { "id": 12, "sessionId": "s-tv" }
                ],
                "pendingAccessRequests": [
                    { "id": "req-tv", "kind": "task", "target": "adb-push", "sessionId": "s-tv" }
                ],
                "plan": {
                    "hasPlan": true,
                    "goal": "Duel Compact v3 Strata",
                    "sessionId": "s-strata",
                    "sessionTitle": "Duel Compact v3",
                    "totalSteps": 5,
                    "doneSteps": 2,
                    "remainingSteps": 3,
                    "blockedSteps": 0,
                    "nextStepTitle": "Lancer manche A1 (Compact v3)",
                    "updatedAtMs": 1_700_000_000_000u64,
                    "scopes": [
                        {
                            "scope": "default",
                            "goal": "Duel Compact v3 Strata",
                            "sessionId": "s-strata",
                            "sessionTitle": "Duel Compact v3",
                            "totalSteps": 5,
                            "doneSteps": 2,
                            "remainingSteps": 3,
                            "blockedSteps": 0,
                            "nextStepTitle": "Lancer manche A1 (Compact v3)",
                            "updatedAtMs": 1_700_000_000_000u64
                        }
                    ]
                }
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let client = reqwest::Client::new();
    let gt = fetch_autocontinue_ground_truth(
        &client,
        vec![(loopback_url(p1, "/api/dashboard"), "tok".to_string())],
    )
    .await;
    let s = &gt["servers"][0];
    assert_eq!(s["planSessionId"], "s-strata");
    assert_eq!(s["planSessionTitle"], "Duel Compact v3");
    assert_eq!(s["planGoal"], "Duel Compact v3 Strata");
    assert_eq!(s["planScopes"].as_array().unwrap().len(), 1);
    let sessions = s["sessions"].as_array().expect("per-session breakdown");
    let sec = sessions.iter().find(|x| x["id"] == "s-secrets").unwrap();
    let tv = sessions.iter().find(|x| x["id"] == "s-tv").unwrap();
    assert_eq!(sec["runningJobs"], 0);
    assert_eq!(sec["activeCalls"], 0);
    assert_eq!(sec["pendingAccessCount"], 0);
    assert_eq!(tv["runningJobs"], 2);
    assert_eq!(tv["activeCalls"], 1);
    assert_eq!(tv["pendingAccessCount"], 1);
    assert_eq!(tv["pendingAccessSummary"], "task: adb-push");
}

#[test]
fn repo_context_pack_excludes_secrets_and_prioritizes_key_files() {
    let base = std::env::temp_dir().join(format!("rebound-ctx-pack-{}", rand::random::<u32>()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(base.join("src")).unwrap();
    fs::write(base.join("AGENTS.md"), "# Agent Rules\nFollow tests.").unwrap();
    fs::write(base.join("README.md"), "# Demo Project").unwrap();
    fs::write(base.join("src").join("main.rs"), "fn main() { println!(\"hi\"); }").unwrap();
    fs::write(base.join(".env"), "API_KEY=SUPER_SECRET_NEVER_LEAK").unwrap();

    let pack = build_repo_context_pack(&base, 32_000).unwrap();
    assert_eq!(pack["ok"], true);
    let content = pack["content"].as_str().unwrap();
    assert!(content.contains("AGENTS.md"));
    assert!(content.contains("src/main.rs"));
    assert!(!content.contains("SUPER_SECRET_NEVER_LEAK"));
    assert!(!content.contains(".env"));
    assert!(!pack["data"].as_str().unwrap().is_empty());
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn multimodal_mcp_extractor_handles_image_audio_video_and_pdf() {
    let res = json!({
        "content": [
            { "type": "text", "text": "Attached media" },
            { "type": "image", "mimeType": "image/png", "data": "iVBOR" },
            { "type": "audio", "mimeType": "audio/mpeg", "data": "SUQz" },
            { "type": "resource", "resource": { "uri": "rebound-media://clip.mp4", "mimeType": "video/mp4", "blob": "AAAA" } },
            { "type": "resource", "resource": { "uri": "rebound-media://spec.pdf", "mimeType": "application/pdf", "blob": "JVBER" } }
        ]
    });
    let media = extract_mcp_images(&res);
    assert_eq!(media.len(), 4);
    assert_eq!(media[0]["mimeType"], "image/png");
    assert_eq!(media[1]["mimeType"], "audio/mpeg");
    assert_eq!(media[2]["mimeType"], "video/mp4");
    assert_eq!(media[2]["kind"], "video");
    assert_eq!(media[3]["mimeType"], "application/pdf");
    assert_eq!(media[3]["kind"], "pdf");

    let txt = extract_mcp_text(&res);
    assert!(txt.contains("[image: image/png"));
    assert!(txt.contains("[audio: audio/mpeg"));
    assert!(txt.contains("[media: video/mp4"));
    assert!(txt.contains("[media: application/pdf"));
}

#[test]
fn latest_studio_media_picks_newest_supported_file() {
    let base = std::env::temp_dir().join(format!("rebound-studio-media-{}", rand::random::<u32>()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    fs::write(base.join("old.png"), b"pngdata").unwrap();
    std::thread::sleep(Duration::from_millis(30));
    fs::write(base.join("latest.mp4"), b"mp4video").unwrap();

    let out = collect_latest_media_in_dirs(std::slice::from_ref(&base)).unwrap();
    assert_eq!(out["ok"], true);
    assert_eq!(out["filename"], "latest.mp4");
    assert_eq!(out["mimeType"], "video/mp4");
    assert!(!out["data"].as_str().unwrap().is_empty());
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn report_telemetry_updates_status_snapshot() {
    let total = Arc::new(AtomicU64::new(0));
    let status = Arc::new(Mutex::new(AiStudioStatus::default()));
    let mut bridge = LocalMcpBridge::with_controls(
        total,
        Some(status.clone()),
        None,
        Arc::new(Mutex::new(HashMap::new())),
    );
    let r = bridge
        .handle_ui_msg(&json!({
            "type": "REPORT_TELEMETRY",
            "telemetry": {
                "promptTokens": 12000,
                "outputTokens": 1500,
                "thoughtsTokens": 3000,
                "totalTokens": 16500,
                "contextWindow": 1048576,
                "finishReason": "STOP",
                "model": "gemini-2.5-pro"
            }
        }))
        .await;
    assert_eq!(r["ok"], true);
    let st = status.lock().unwrap();
    assert_eq!(st.telemetry.total_tokens, 16500);
    assert_eq!(st.telemetry.finish_reason, "STOP");
    assert_eq!(st.telemetry.model, "gemini-2.5-pro");
}

#[test]
fn resolve_project_id_enforces_strict_multi_project_routing_and_tab_session_overrides() {
    let mut bridge = LocalMcpBridge::new(Arc::new(AtomicU64::new(0)));
    bridge.projects.insert(
        "local_9101".to_string(),
        ConnectedProject {
            id: "local_9101".to_string(),
            name: "app".to_string(),
            folder: "D:/dev/app".to_string(),
            port: 9101,
            url: "http://127.0.0.1:9101/mcp/tok".to_string(),
            icon_data_url: String::new(),
            has_custom_icon: false,
            enabled: true,
            connected: true,
            session_id: "shared-sid-1".to_string(),
            tools: Vec::new(),
            instructions: String::new(),
            last_error: String::new(),
        },
    );
    // Single active project: empty project falls back cleanly
    assert_eq!(bridge.resolve_project_id("").unwrap().1, "app");
    // Inverted substring ("my-app" contains "app") must NOT match "app"
    let inv_err = bridge.resolve_project_id("my-app").unwrap_err();
    assert!(inv_err.contains("my-app"), "expected unknown project error, got: {inv_err}");

    // Add a second active project: empty project must fail explicitly instead of silently hitting enabled[0]
    bridge.projects.insert(
        "local_9102".to_string(),
        ConnectedProject {
            id: "local_9102".to_string(),
            name: "app-admin".to_string(),
            folder: "D:/dev/app-admin".to_string(),
            port: 9102,
            url: "http://127.0.0.1:9102/mcp/tok2".to_string(),
            icon_data_url: String::new(),
            has_custom_icon: false,
            enabled: true,
            connected: true,
            session_id: "shared-sid-2".to_string(),
            tools: Vec::new(),
            instructions: String::new(),
            last_error: String::new(),
        },
    );
    let multi_err = bridge.resolve_project_id("").unwrap_err();
    assert!(multi_err.contains("Multiple active projects"), "got: {multi_err}");
    // Ambiguous partial match ("ap" matches both "app" and "app-admin") must fail
    let amb_err = bridge.resolve_project_id("ap").unwrap_err();
    assert!(amb_err.contains("Ambiguous"), "got: {amb_err}");
    // Exact match ("app") still resolves cleanly even though "app-admin" also contains "app"
    assert_eq!(bridge.resolve_project_id("app").unwrap().0, "local_9101");

    // Tab-specific Swarm MCP session override isolates worker sessions from shared session
    bridge
        .tab_session_overrides
        .lock()
        .unwrap()
        .insert("cdp-worker-1".to_string(), ("local_9101".to_string(), "worker-mcp-sid-1".to_string()));
    assert_eq!(
        bridge.effective_session_id("cdp-worker-1", "local_9101"),
        ("worker-mcp-sid-1".to_string(), TabSessionMode::Override)
    );
    assert_eq!(
        bridge.effective_session_id("cdp-other-tab", "local_9101"),
        (String::new(), TabSessionMode::TabDedicated)
    );
    assert_eq!(
        bridge.effective_session_id("", "local_9101"),
        ("shared-sid-1".to_string(), TabSessionMode::Shared)
    );
}

#[test]
fn deduplicate_cdp_endpoints_removes_duplicate_ports_and_pids() {
    let eps = vec![
        CdpEndpoint {
            browser: "Chrome".to_string(),
            port: 9222,
            ws_path: "/devtools/browser/1".to_string(),
            source: "DevToolsActivePort".to_string(),
            pid: Some(4200),
            profiles: Vec::new(),
            window_titles: Vec::new(),
        },
        CdpEndpoint {
            browser: "Chrome".to_string(),
            port: 9223,
            ws_path: "/devtools/browser/1-dup-pid".to_string(),
            source: "http".to_string(),
            pid: Some(4200),
            profiles: Vec::new(),
            window_titles: Vec::new(),
        },
        CdpEndpoint {
            browser: "Brave".to_string(),
            port: 9224,
            ws_path: "/devtools/browser/2".to_string(),
            source: "DevToolsActivePort".to_string(),
            pid: Some(5300),
            profiles: Vec::new(),
            window_titles: Vec::new(),
        },
        CdpEndpoint {
            browser: "Brave".to_string(),
            port: 9224,
            ws_path: "/devtools/browser/2-dup-port".to_string(),
            source: "http".to_string(),
            pid: Some(5301),
            profiles: Vec::new(),
            window_titles: Vec::new(),
        },
    ];
    let deduped = deduplicate_cdp_endpoints(eps);
    assert_eq!(deduped.len(), 2);
    assert_eq!(deduped[0].browser, "Chrome");
    assert_eq!(deduped[1].browser, "Brave");
    assert_eq!(normalize_browser_family("Brave (AI Studio)"), "brave");
    let s_brave = build_windows_cdp_approver_script("Brave (AI Studio)");
    assert!(s_brave.contains("^brave$"));
    assert!(s_brave.contains("SendKeys"));
    assert!(s_brave.contains("Allow once"));
}

#[test]
fn compact_or_cap_results_text_and_cdp_shim_reliability_guards() {
    let huge = "line\n".repeat(60_000); // 300k chars
    let mut results_compact = vec![json!({
        "ok": true,
        "tool": "batch_read",
        "project": "demo",
        "ms": 42,
        "text": huge,
        "error": ""
    })];
    let xml = format_tool_results_xml(&results_compact);
    assert!(xml.contains("<rebound_results>"));
    compact_or_cap_results_text(&mut results_compact, true);
    assert_eq!(results_compact[0]["text"].as_str(), Some(""));
    assert_eq!(results_compact[0]["tool"].as_str(), Some("batch_read"));

    let mut results_full = vec![json!({
        "ok": true,
        "tool": "batch_read",
        "project": "demo",
        "ms": 42,
        "text": "line\n".repeat(60_000),
        "error": ""
    })];
    compact_or_cap_results_text(&mut results_full, false);
    assert!(results_full[0]["text"].as_str().unwrap().chars().count() <= 200_500);

    let shim = build_cdp_rpc_shim();
    assert!(shim.contains("__reboundCdpFlushPending"));
    assert!(shim.contains("CDP bridge reply timed out"));
}

#[test]
fn bridge_settings_unlimited_turns_presets_and_safe_attachments_work() {
    let mut bs = BridgeSettings::from_prefs(&AiStudioPrefs::default());
    assert_eq!(bs.max_consecutive_turns, 25);
    assert!(bs.virtual_cursor);
    assert!(bs.auto_submit_seed);

    let patch_val = json!({
        "maxConsecutiveTurns": 0,
        "turnDelayMs": 400,
        "resultBudgetChars": 400000,
        "contextWarnPct": 50,
        "contextCriticalPct": 70,
        "virtualCursor": false,
        "autoSubmitSeed": true,
        "customProfiles": [{ "id": "p1", "label": "Fast" }]
    });
    bs.apply_patch(patch_val.as_object().unwrap(), false);
    assert_eq!(bs.max_consecutive_turns, 0);
    assert_eq!(bs.turn_delay_ms, 400);
    assert_eq!(bs.result_budget_chars, 400_000);
    assert_eq!(bs.context_warn_pct, 50);
    assert_eq!(bs.context_critical_pct, 70);
    assert!(!bs.virtual_cursor);
    assert_eq!(bs.custom_profiles.len(), 1);

    let tmp = std::env::temp_dir().join(format!("rebound-att-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    fs::write(tmp.join("notes.md"), b"# Hello attachment\n").unwrap();
    fs::write(tmp.join(".env"), b"SECRET=123\n").unwrap();

    let att = read_project_files_for_attachment(
        &tmp,
        "demo",
        &[
            "notes.md".to_string(),
            ".env".to_string(),
            "../escape.txt".to_string(),
        ],
    )
    .unwrap();
    assert_eq!(att["ok"].as_bool(), Some(true));
    let items = att["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["filename"].as_str(), Some("notes.md"));
    assert_eq!(items[0]["mimeType"].as_str(), Some("text/markdown"));
    let errs = att["errors"].as_array().unwrap();
    assert_eq!(errs.len(), 2);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn sync_unpacked_extension_writes_all_files_and_is_idempotent() {
    let tmp = std::env::temp_dir().join(format!("rebound-ext-sync-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let first = sync_unpacked_extension_to(&tmp).unwrap();
    assert_eq!(first, EMBED_EXTENSION_FILES.len());
    let manifest_txt = fs::read_to_string(tmp.join("manifest.json")).unwrap();
    assert!(manifest_txt.contains(crate::config::APP_VERSION));
    assert!(tmp.join("background.js").is_file());
    assert!(tmp.join("icon.png").is_file());
    // Second sync without changes rewrites 0 files
    let second = sync_unpacked_extension_to(&tmp).unwrap();
    assert_eq!(second, 0);
    // Modifying one file causes only that file to be restored
    fs::write(tmp.join("manifest.json"), b"{}").unwrap();
    let third = sync_unpacked_extension_to(&tmp).unwrap();
    assert_eq!(third, 1);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn v334_account_prefix_model_urls_cdp_paths_and_media_save_work() {
    assert_eq!(
        extract_google_account_prefix("https://aistudio.google.com/u/2/prompts/new_chat"),
        "/u/2"
    );
    assert_eq!(
        extract_google_account_prefix("https://aistudio.google.com/prompts/new_chat"),
        ""
    );
    assert_eq!(
        build_aistudio_surface_url("chat", "/u/1", Some("gemini-4-neon")),
        "https://aistudio.google.com/u/1/prompts/new_chat?model=gemini-4-neon"
    );
    assert_eq!(
        build_aistudio_surface_url("speech", "/u/1", Some("gemini-3.8-flash-tts")),
        "https://aistudio.google.com/u/1/generate-speech"
    );
    assert_eq!(
        build_aistudio_surface_url("history", "/u/1", None),
        "https://aistudio.google.com/u/1/library"
    );
    assert_eq!(
        build_aistudio_surface_url("gallery", "/u/1", None),
        "https://aistudio.google.com/u/1/gallery"
    );
    assert_eq!(
        build_aistudio_surface_url("dashboard", "/u/1", None),
        "https://aistudio.google.com/u/1/usage"
    );

    let prefs = AiStudioPrefs::default();
    assert!(!prefs.dynamic_thinking);
    assert!(prefs.auto_max_output);
    assert!(prefs.auto_retry_errors);
    assert!(prefs.auto_wrap_up_enabled);

    let tmp = std::env::temp_dir().join(format!("rebound-v334-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    fs::write(tmp.join("report.docx"), b"PK\x03\x04fake-docx").unwrap();
    fs::write(tmp.join(".env"), b"SECRET=1").unwrap();

    let (abs, errs) = resolve_project_attachment_paths(
        &tmp,
        &["report.docx".to_string(), ".env".to_string(), "../bad.txt".to_string()],
    )
    .unwrap();
    assert_eq!(abs.len(), 1);
    assert!(abs[0].ends_with("report.docx"));
    assert_eq!(errs.len(), 2);

    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
    let saved = save_generated_media_to_project(
        &tmp,
        "demo",
        "aistudio-media",
        &[json!({
            "filename": "hero.png",
            "mimeType": "image/png",
            "data": png_b64
        })],
    )
    .unwrap();
    assert_eq!(saved["ok"].as_bool(), Some(true));
    assert_eq!(saved["count"].as_u64(), Some(1));
    assert!(saved["changeId"].as_u64().is_some());
    assert!(tmp.join("aistudio-media").join("hero.png").is_file());

    // Verify undo_change reverts saved AI Studio media cleanly.
    let change_id = saved["changeId"].as_u64().unwrap();
    let (undo_entry_id, _, _) =
        crate::history::undo_change(&tmp, &HashMap::new(), false, true, Some(change_id)).unwrap();
    assert!(undo_entry_id > change_id);
    let changes_after = crate::history::load_changes(&tmp).unwrap();
    assert!(changes_after.iter().any(|c| c.id == change_id && c.undone));
    assert!(!tmp.join("aistudio-media").join("hero.png").exists());

    // Verify filenames containing literal ".." (not ParentDir) are allowed while project rules block restricted paths.
    fs::write(tmp.join("v1..v2.png"), b"png").unwrap();
    fs::create_dir_all(tmp.join("private-vault")).unwrap();
    fs::write(tmp.join("private-vault").join("secret.txt"), b"classified").unwrap();
    let rules = crate::config::RulesConfig {
        blocked_paths: vec!["private-vault/**".into()],
        read_only_files: vec!["locked/**".into()],
        ..Default::default()
    };
    let (ok_paths, rule_errs) = resolve_project_attachment_paths_with_rules(
        &tmp,
        &[
            "v1..v2.png".to_string(),
            "private-vault/secret.txt".to_string(),
            "../escape.txt".to_string(),
        ],
        &rules,
    )
    .unwrap();
    assert_eq!(ok_paths.len(), 1);
    assert!(ok_paths[0].ends_with("v1..v2.png"));
    assert_eq!(rule_errs.len(), 2);

    let blocked_save = save_generated_media_to_project_with_rules(
        &tmp,
        "demo",
        "locked",
        &[json!({ "filename": "out.png", "mimeType": "image/png", "data": png_b64 })],
        &rules,
    );
    assert!(blocked_save.is_err());
    assert!(!tmp.join("locked").exists());

    let _ = fs::remove_dir_all(crate::history::hist_dir(&tmp));
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn capture_attachment_helpers_confine_to_captures_dir() {
    let tmp = std::env::temp_dir().join(format!("rebound-cap-att-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    let png_bytes = crate::mcp_hub::decode_base64(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==",
    )
    .unwrap();
    fs::write(tmp.join("vm_shot_1.png"), &png_bytes).unwrap();
    fs::write(tmp.join("empty.png"), b"").unwrap();
    fs::write(tmp.join("notes.txt"), b"not an image").unwrap();

    let (abs, errs) = resolve_capture_attachment_paths_in(
        &tmp,
        &[
            "vm_shot_1.png".to_string(),
            "../escape.png".to_string(),
            "notes.txt".to_string(),
            "empty.png".to_string(),
        ],
    );
    assert_eq!(abs.len(), 1);
    assert!(abs[0].ends_with("vm_shot_1.png"));
    assert_eq!(errs.len(), 3);

    let (items, read_errs) = read_capture_files_for_attachment_in(
        &tmp,
        &["vm_shot_1.png".to_string(), "../escape.png".to_string()],
    );
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["filename"].as_str(), Some("vm_shot_1.png"));
    assert_eq!(items[0]["mimeType"].as_str(), Some("image/png"));
    assert!(!items[0]["data"].as_str().unwrap_or("").is_empty());
    assert_eq!(read_errs.len(), 1);

    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn ws_reader_preserves_fragmented_message_across_interleaved_ping() {
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut req_buf = [0u8; 2048];
        let _ = stream.read(&mut req_buf).await.unwrap();
        stream
            .write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: dummy\r\n\r\n")
            .await
            .unwrap();
        // Fragment 1: FIN=0, opcode=0x1 ("hello ")
        let mut frames = Vec::new();
        frames.extend_from_slice(&[0x01, 6]);
        frames.extend_from_slice(b"hello ");
        // Interleaved Ping: FIN=1, opcode=0x9 ("pi")
        frames.extend_from_slice(&[0x89, 2]);
        frames.extend_from_slice(b"pi");
        // Continuation fragment 2: FIN=1, opcode=0x0 ("world")
        frames.extend_from_slice(&[0x80, 5]);
        frames.extend_from_slice(b"world");
        stream.write_all(&frames).await.unwrap();
        stream.flush().await.unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;
    });

    let (mut ws_rx, _ws_tx) = connect_loopback_ws(port, "/devtools/browser/test").await.unwrap();
    match ws_rx.next_event().await.unwrap() {
        WsEvent::Ping(p) => assert_eq!(p, b"pi"),
        _ => panic!("expected Ping before final continuation fragment"),
    }
    match ws_rx.next_event().await.unwrap() {
        WsEvent::Text(txt) => assert_eq!(txt, "hello world"),
        _ => panic!("expected reassembled fragmented Text after interleaved Ping"),
    }
    let _ = srv.await;
}

#[test]
fn write_classification_strict_retry_and_write_routing_guard_side_effects() {
    for tool in ["virtual_mouse", "fetch_url", "manage_worktree", "plan_manage", "request_access"] {
        assert!(crate::tools::is_side_effect_tool(tool), "expected {tool} to be classified as side-effecting");
    }
    assert!(should_retry_mcp_error("read_file", "HTTP 503 Service Unavailable"));
    assert!(should_retry_mcp_error("read_file", "request timed out"));
    assert!(should_retry_mcp_error("write_file", "HTTP 503 Service Unavailable"));
    assert!(!should_retry_mcp_error("write_file", "request timed out"));
    assert!(!should_retry_mcp_error("execute_command", "HTTP 503 Service Unavailable"));
    assert!(!should_retry_mcp_error("undo_change", "connection reset"));
    assert!(!should_retry_mcp_error("git_push", "HTTP 502 Bad Gateway"));
    assert!(should_retry_mcp_error("undo_change", "HTTP 404: session not found"));

    let mut bridge = LocalMcpBridge::new(Arc::new(AtomicU64::new(0)));
    bridge.projects.insert(
        "local_9201".to_string(),
        ConnectedProject {
            id: "local_9201".to_string(),
            name: "app-prod".to_string(),
            folder: "D:/dev/app-prod".to_string(),
            port: 9201,
            url: loopback_url(9201, "/mcp/tok"),
            icon_data_url: String::new(),
            has_custom_icon: false,
            enabled: true,
            connected: true,
            session_id: "sid-1".to_string(),
            tools: Vec::new(),
            instructions: String::new(),
            last_error: String::new(),
        },
    );
    // Partial match allowed for reads, strictly refused for writes
    assert_eq!(bridge.resolve_project_id_for_tool("app", true).unwrap().1, "app-prod");
    assert!(bridge.resolve_project_id_for_tool("app", false).is_err());
    assert_eq!(bridge.resolve_project_id_for_tool("app-prod", false).unwrap().1, "app-prod");
}

#[tokio::test]
async fn per_tab_session_settings_active_account_prefix_and_plan_updated_at_ms() {
    let mut bridge = LocalMcpBridge::new(Arc::new(AtomicU64::new(0)));
    let r1 = bridge
        .handle_ui_msg_for_tab(
            "tab-A",
            &json!({ "type": "SET_SETTINGS", "persist": false, "patch": { "turnDelayMs": 777 } }),
        )
        .await;
    assert_eq!(r1["state"]["settings"]["turnDelayMs"].as_u64(), Some(777));
    // Another tab must NOT receive tab-A's non-persistent session override
    let st_b = bridge.build_state_json_for_tab("tab-B");
    assert_ne!(st_b["settings"]["turnDelayMs"].as_u64(), Some(777));
    // Cleanup tab-A clears its session override
    bridge.cleanup_tab("tab-A");
    let st_a_after = bridge.build_state_json_for_tab("tab-A");
    assert_ne!(st_a_after["settings"]["turnDelayMs"].as_u64(), Some(777));

    // active_google_account_prefix reads /u/N from live connection slots (not only base self.status)
    let mgr = AiStudioManager::default();
    let slot_status = Arc::new(Mutex::new(AiStudioStatus {
        running: true,
        connected: true,
        phase: "connected".to_string(),
        browser: "Chrome".to_string(),
        tab_url: build_aistudio_surface_url("chat", "/u/2", None),
        ..Default::default()
    }));
    mgr.connections.lock().unwrap().insert(
        "port:9229".to_string(),
        BrowserConnSlot {
            key: "port:9229".to_string(),
            family: "chrome".to_string(),
            source: "http:9229".to_string(),
            cdp_port: 9229,
            pid: None,
            stop: Arc::new(StopSignal::default()),
            done: Arc::new(Notify::new()),
            status: slot_status,
            ctrl_tx: Arc::new(Mutex::new(Some(mpsc::unbounded_channel().0))),
        },
    );
    assert_eq!(mgr.active_google_account_prefix(Some("chrome")), "/u/2");

    // PlanStore::summary_json exposes non-zero updatedAtMs for stale-plan detection in Auto-Continue
    let mut store = crate::harness::PlanStore::default();
    store
        .set(
            "default",
            "Test goal".to_string(),
            vec![crate::harness::PlanStep {
                id: "1".to_string(),
                title: "Step 1".to_string(),
                status: "done".to_string(),
                note: String::new(),
            }],
        )
        .unwrap();
    let summary = store.summary_json();
    assert!(summary["updatedAtMs"].as_u64().unwrap_or(0) > 0);
    assert!(!summary["updatedAt"].as_str().unwrap_or("").is_empty());
}

#[test]
fn s2_d4_canonical_tool_classification_is_exhaustive_and_backend_mode_gate_enforced() {
    use std::collections::HashSet;
    let pure: HashSet<&str> = crate::tools::PURE_READ_TOOLS.iter().copied().collect();
    let effects: HashSet<&str> = crate::tools::SIDE_EFFECT_TOOLS.iter().copied().collect();
    // Disjointness: no tool can be both pure-read and side-effecting
    let overlap: Vec<&&str> = pure.intersection(&effects).collect();
    assert!(overlap.is_empty(), "Tools in both PURE_READ_TOOLS and SIDE_EFFECT_TOOLS: {overlap:?}");

    // Exhaustiveness: every tool exposed by tool_definitions must be explicitly classified
    let defs = crate::tools::tool_definitions(true, false, true, "standard");
    for d in &defs {
        let name = d["name"].as_str().unwrap_or("");
        assert!(
            pure.contains(name) || effects.contains(name),
            "Unclassified server tool '{name}' must be added to PURE_READ_TOOLS or SIDE_EFFECT_TOOLS"
        );
    }

    // Fail-closed: unknown tool name is treated as side-effecting
    assert!(crate::tools::is_side_effect_tool("unknown_future_tool"));
    assert!(!crate::tools::is_side_effect_tool("read_file"));
    assert!(crate::tools::is_side_effect_tool("virtual_mouse"));
    assert!(crate::tools::is_side_effect_tool("browser_upload"));
    assert!(crate::tools::is_side_effect_tool("web_agent_sessions"));
    assert!(crate::tools::is_side_effect_tool("fetch_url"));
    assert!(crate::tools::is_side_effect_tool("plan_manage"));
    assert!(crate::tools::is_side_effect_tool("request_access"));
    assert!(crate::tools::is_side_effect_tool("manage_worktree"));

    // Backend mode gate enforcement (S2 + D-0006 web-tool safety guard)
    assert!(check_backend_mode_gate("auto", "write_file", false, false).is_ok());
    assert!(check_backend_mode_gate("auto", "read_file", false, true).is_ok());
    assert!(check_backend_mode_gate("auto", "write_file", false, true).is_err());
    assert!(check_backend_mode_gate("auto", "write_file", true, true).is_ok());
    assert!(check_backend_mode_gate("read_auto", "read_file", false, false).is_ok());
    assert!(check_backend_mode_gate("read_auto", "write_file", false, false).is_err());
    assert!(check_backend_mode_gate("read_auto", "virtual_mouse", false, false).is_err());
    assert!(check_backend_mode_gate("read_auto", "browser_upload", false, false).is_err());
    assert!(check_backend_mode_gate("read_auto", "web_agent_sessions", false, false).is_err());
    assert!(check_backend_mode_gate("read_auto", "fetch_url", false, false).is_err());
    assert!(check_backend_mode_gate("read_auto", "write_file", true, false).is_ok());
    assert!(check_backend_mode_gate("manual", "read_file", false, false).is_err());
    assert!(check_backend_mode_gate("manual", "read_file", true, false).is_ok());

    // S7: Windows CDP approver is opt-in by default and uses an absolute PowerShell path
    assert!(!AiStudioPrefs::default().auto_approve_cdp_prompt);
    let ps_exe = windows_powershell_exe();
    assert!(
        ps_exe.to_ascii_lowercase().ends_with(r"\system32\windowspowershell\v1.0\powershell.exe"),
        "Expected absolute System32 PowerShell path, got: {ps_exe}"
    );
}

#[test]
fn vague_1a_embeds_gemini_usage_main_and_isolates_profile_prompt_preset_keys() {
    assert!(
        EMBED_EXTENSION_FILES
            .iter()
            .any(|(name, bytes)| *name == "gemini-usage-main.js" && !bytes.is_empty()),
        "EMBED_EXTENSION_FILES must include non-empty gemini-usage-main.js"
    );
    assert_eq!(normalize_prompt_preset("dev"), "dev");
    assert_eq!(normalize_prompt_preset("DEV"), "dev");
    assert_eq!(normalize_prompt_preset("general"), "general");
    assert_eq!(normalize_prompt_preset("unknown"), "general");

    let k1 = resolve_cdp_profile_key("Google Chrome", &["Profile 1".to_string()], "gemini.google.com:u0");
    let k2 = resolve_cdp_profile_key("Google Chrome", &["Profile 2".to_string()], "gemini.google.com:u0");
    assert_ne!(k1, k2);
    assert!(k1.starts_with("profile:profile_1:"));
    assert!(k2.starts_with("profile:profile_2:"));

    let k_explicit = resolve_cdp_profile_key("Google Chrome", &["Profile 1".to_string()], "profile:work");
    assert_eq!(k_explicit, "profile:work");
}

#[test]
fn multi_instance_user_data_dir_parsing_and_stale_owner_validation() {
    let args1 = vec![
        "chrome.exe".to_string(),
        "--user-data-dir=C:\\Profiles\\Demo\\ChromeWork".to_string(),
        "--remote-debugging-port=9225".to_string(),
    ];
    assert_eq!(
        crate::platform::parse_user_data_dir_from_args(&args1),
        Some(PathBuf::from(r"C:\Profiles\Demo\ChromeWork"))
    );
    let args2 = vec![
        "brave.exe".to_string(),
        "--user-data-dir".to_string(),
        "\"D:\\Profiles\\Brave Alt\"".to_string(),
    ];
    assert_eq!(
        crate::platform::parse_user_data_dir_from_args(&args2),
        Some(PathBuf::from(r"D:\Profiles\Brave Alt"))
    );
    assert_eq!(crate::platform::parse_user_data_dir_from_args(&["chrome.exe".into()]), None);

    // Reject stale DevToolsActivePort ports now owned by unrelated processes or different browser families
    assert!(process_name_matches_expected_browser("chrome", "Chrome"));
    assert!(process_name_matches_expected_browser("brave.exe", "Brave (AI Studio)"));
    assert!(process_name_matches_expected_browser("msedge", "Edge"));
    assert!(!process_name_matches_expected_browser("node", "Chrome"));
    assert!(!process_name_matches_expected_browser("brave", "Chrome"));
    assert!(!process_name_matches_expected_browser("chrome", "Brave"));
    assert!(process_name_matches_expected_browser("brave", "AI Studio Window"));

    // PID-targeted Windows CDP approver script checks targetPid and IsEnabled
    let s_pid = build_windows_cdp_approver_script_for_pid("Chrome", Some(23124));
    assert!(s_pid.contains("$targetPid=[int]23124;"));
    assert!(s_pid.contains("$cb.Current.IsEnabled"));
    assert!(s_pid.contains("^chrome$"));
}

#[tokio::test]
async fn cdp_bridge_single_owner_raw_proxy_and_injection_verifier_self_heal() {
    use std::sync::atomic::AtomicUsize;
    let listener = TcpListener::bind(format!("{LOOPBACK_HOST}:0")).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let accepts = Arc::new(AtomicUsize::new(0));
    let accepts_srv = accepts.clone();
    let (reinject_tx, reinject_rx) = tokio::sync::oneshot::channel::<bool>();

    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        accepts_srv.fetch_add(1, Ordering::SeqCst);
        let mut buf = [0u8; 2048];
        let _ = sock.read(&mut buf).await.unwrap();
        let resp = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: mock\r\n\r\n";
        sock.write_all(resp.as_bytes()).await.unwrap();

        let m1: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
        assert_eq!(m1["method"], "Target.getTargets");
        let mock_tab_url = format!("https://{GEMINI_WEB_HOST}/app/test-verify");
        write_ws_server_text(
            &mut sock,
            &json!({
                "id": m1["id"],
                "result": {
                    "targetInfos": [{
                        "targetId": "T-VER",
                        "type": "page",
                        "title": "Gemini Verify",
                        "url": mock_tab_url
                    }]
                }
            })
            .to_string(),
        )
        .await;

        let m2: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
        assert_eq!(m2["method"], "Target.attachToTarget");
        write_ws_server_text(
            &mut sock,
            &json!({ "id": m2["id"], "result": { "sessionId": "S-VER" } }).to_string(),
        )
        .await;

        let mut initial_eval_id = 0u64;
        for _ in 0..7 {
            let m: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
            if m["method"] == "Runtime.evaluate" {
                initial_eval_id = m["id"].as_u64().unwrap_or(0);
            }
        }
        assert!(initial_eval_id > 0);
        // Simulate initial Runtime.evaluate throwing an exception -> bridge verifier must self-heal
        write_ws_server_text(
            &mut sock,
            &json!({
                "id": initial_eval_id,
                "result": { "exceptionDetails": { "text": "Transient CSP race" } }
            })
            .to_string(),
        )
        .await;

        let mut reinject_tx_opt = Some(reinject_tx);
        loop {
            let raw = read_ws_client_text(&mut sock).await;
            if raw.is_empty() {
                break;
            }
            let Ok(m) = serde_json::from_str::<Value>(&raw) else { continue; };
            let id = m["id"].as_u64().unwrap_or(0);
            let method = m["method"].as_str().unwrap_or("");
            if method == "Runtime.evaluate" {
                let expr = m["params"]["expression"].as_str().unwrap_or("");
                let return_by_value = m["params"]["returnByValue"].as_bool().unwrap_or(false);
                if return_by_value && expr.contains("__reboundCdpTick") {
                    write_ws_server_text(
                        &mut sock,
                        &json!({ "id": id, "result": { "result": { "type": "boolean", "value": true } } }).to_string(),
                    )
                    .await;
                } else if expr.contains("ReboundAutoContinue") {
                    write_ws_server_text(
                        &mut sock,
                        &json!({ "id": id, "result": { "result": { "type": "undefined" } } }).to_string(),
                    )
                    .await;
                    if let Some(tx) = reinject_tx_opt.take() {
                        let _ = tx.send(true);
                    }
                } else if expr.contains("trigger-chooser") {
                    // Emit event BEFORE reply to prove single-owner proxy captures early events
                    write_ws_server_text(
                        &mut sock,
                        &json!({
                            "sessionId": "S-EXT",
                            "method": "Page.fileChooserOpened",
                            "params": { "backendNodeId": 999, "mode": "selectSingle" }
                        })
                        .to_string(),
                    )
                    .await;
                    write_ws_server_text(
                        &mut sock,
                        &json!({ "id": id, "result": { "result": { "value": { "found": true } } } }).to_string(),
                    )
                    .await;
                }
            } else if method == "Browser.getVersion" {
                write_ws_server_text(
                    &mut sock,
                    &json!({ "id": id, "result": { "product": "MockChrome/136" } }).to_string(),
                )
                .await;
            } else if method == "Runtime.addBinding" {
                write_ws_server_text(&mut sock, &json!({ "id": id, "result": {} }).to_string()).await;
            }
        }
    });

    let mgr = AiStudioManager::default();
    let st = mgr
        .start_with_endpoint(
            CdpEndpoint {
                browser: "MockChrome".to_string(),
                port,
                ws_path: "/devtools/browser/mock-verify".to_string(),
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
    assert_eq!(st["connected"], true);
    assert!(mgr.has_connected_port(port));
    let connected_list = mgr.list_connected_cdp_browsers();
    assert_eq!(connected_list.len(), 1);
    assert_eq!(connected_list[0]["port"], port);
    assert_eq!(mgr.resolve_connected_port(Some(port), None), Some(port));
    assert_eq!(mgr.resolve_connected_port(None, Some("chrome")), Some(port));
    assert_eq!(mgr.resolve_connected_port(None, Some("brave")), None);

    // Wait for self-healing reinjection to complete and verify verifiedTabs == 1
    let did_reinject = tokio::time::timeout(Duration::from_secs(3), reinject_rx)
        .await
        .unwrap()
        .unwrap();
    assert!(did_reinject, "bridge verifier must re-inject when initial Runtime.evaluate fails");
    tokio::time::sleep(Duration::from_millis(80)).await;
    let st_verified = mgr.status_json().await;
    assert_eq!(st_verified["verifiedTabs"], 1);

    // Send raw CDP commands over the single owned WebSocket (plain + wait_for_event)
    let ver = mgr
        .send_raw_cdp_command(
            Some(port),
            None,
            "Browser.getVersion".to_string(),
            json!({}),
            None,
            Duration::from_secs(3),
        )
        .await
        .unwrap();
    assert_eq!(ver["product"], "MockChrome/136");

    let with_ev = mgr
        .send_raw_cdp_command(
            Some(port),
            Some("S-EXT".to_string()),
            "Runtime.evaluate".to_string(),
            json!({ "expression": "trigger-chooser" }),
            Some(("S-EXT".to_string(), "Page.fileChooserOpened".to_string())),
            Duration::from_secs(3),
        )
        .await
        .unwrap();
    assert_eq!(with_ev["event"]["params"]["backendNodeId"], 999);
    assert_eq!(with_ev["result"]["result"]["value"]["found"], true);
    assert_eq!(accepts.load(Ordering::SeqCst), 1, "single owned WebSocket must be reused with zero extra handshakes");

    mgr.disconnect();
}

#[test]
fn cdp_prompt_spam_guards_and_approver_focus_activation_fix() {
    // 1. Third-party automation browsers (bladebro, chercheur-chrome, headless, playwright) must be excluded
    assert!(crate::platform::is_third_party_automation_chromium_args(&[
        "chrome.exe".into(),
        "--disable-extensions".into(),
        "--user-data-dir=C:/Profiles/bladebro/claude\\profiles\\sess-13196".into(),
    ]));
    assert!(crate::platform::is_third_party_automation_chromium_args(&[
        "chrome.exe".into(),
        "--user-data-dir=C:/Profiles/chercheur-chrome".into(),
        "--remote-debugging-port=9225".into(),
    ]));
    assert!(crate::platform::is_third_party_automation_chromium_args(&[
        "chrome.exe".into(),
        "--headless=new".into(),
    ]));
    assert!(crate::platform::is_third_party_automation_chromium_args(&[
        "chrome.exe".into(),
        "--user-data-dir=C:\\Profiles\\Demo\\.chrome-agent\\profile-29".into(),
        "--remote-debugging-port=9224".into(),
    ]));
    assert!(crate::platform::is_third_party_automation_chromium_args(&[
        "chrome.exe".into(),
        "--disable-blink-features=AutomationControlled".into(),
    ]));
    assert!(crate::platform::is_third_party_automation_chromium_args(&[
        "chrome.exe".into(),
        "--remote-debugging-pipe".into(),
    ]));
    // User's own Chrome/Brave & rebound-mcp's dedicated aistudio-browser are NEVER excluded
    assert!(!crate::platform::is_third_party_automation_chromium_args(&[
        "chrome.exe".into(),
    ]));
    assert!(!crate::platform::is_third_party_automation_chromium_args(&[
        "chrome.exe".into(),
        "--user-data-dir=C:\\Profiles\\Demo\\AppData\\Local\\Google\\Chrome\\User Data".into(),
    ]));
    assert!(!crate::platform::is_third_party_automation_chromium_args(&[
        "chrome.exe".into(),
        "--user-data-dir=C:\\Profiles\\Demo\\easy-mcp\\aistudio-browser".into(),
    ]));

    // 2. Strict single-owner rule: never open a direct prompted DevToolsActivePort WS when UI is live & unconnected
    assert!(should_refuse_direct_prompted_cdp_when_ui_live("DevToolsActivePort", true, false));
    assert!(!should_refuse_direct_prompted_cdp_when_ui_live("DevToolsActivePort", true, true));
    assert!(!should_refuse_direct_prompted_cdp_when_ui_live("DevToolsActivePort", false, false));
    assert!(!should_refuse_direct_prompted_cdp_when_ui_live("http:9225", true, false));

    // 3. Prompted watcher failure circuit-breaks for 24h (no 12s/30s infinite modal loop)
    assert!(is_cdp_handshake_rejection(
        "Timed out waiting for Chrome/Edge/Brave to approve remote debugging or attach to AI Studio."
    ));
    assert_eq!(watcher_failure_backoff_secs("DevToolsActivePort", "timeout"), 86_400);
    assert!(watcher_failure_backoff_secs("http:9225", "connection refused") < 600);

    // 4. Windows CDP approver uses background-first Invoke + real modal HWND PostClick + lazy Win32,
    //    script-scoped prevFg/wasIconic restoration ONLY on dismissal/finally (never inside retry loop),
    //    and focuses the real modal HWND ($dlgHwnd) instead of the disabled parent window.
    let s = build_windows_cdp_approver_script_for_pid("Chrome", Some(23124));
    assert!(s.contains("Get-ModalHwnd"));
    assert!(s.contains("PostClick-Button"));
    assert!(s.contains("Ensure-Win32"));
    assert!(s.contains("Focus-CdpWindow $dlgHwnd $wHwnd"));
    assert!(s.contains("$script:prevFg"));
    assert!(s.contains("$script:wasIconic"));
    assert!(s.contains("AddSeconds(20)"));
    assert!(s.contains("SwitchToThisWindow"));
    assert!(s.contains("IsIconic"));
    assert!(s.contains("ShowWindow"));
    assert!(s.contains("AttachThreadInput"));
    assert!(s.contains("Start-Sleep -Milliseconds 560"));
    assert!(s.contains("Restore-PrevWindow"));
    // Only the prompt of the browser we asked, never another one's; in front only while the user is at rest.
    assert!(s.contains("if($targetPid -gt 0 -and $pid0 -ne $targetPid){continue}"));
    assert!(s.contains("elseif($attempts -eq 2 -or -not (User-AtRest))"));
    assert!(s.contains("finally{{Restore-PrevWindow;}}") || s.contains("finally{Restore-PrevWindow;}"));
    assert!(!s.contains("Start-Sleep -Milliseconds 40; try{[void][ReboundCdpWin32]::SetForegroundWindow($prevFg)}"));
}

#[test]
fn notify_agent_ask_honors_toggle_and_deduplicates() {
    let empty = serde_json::Map::new();
    assert!(parse_agent_ask_notif_from_ui_prefs(&empty));

    let mut ask_off = serde_json::Map::new();
    ask_off.insert("notifSound".into(), json!(true));
    ask_off.insert("notifOnAgentAsk".into(), json!(false));
    assert!(!parse_agent_ask_notif_from_ui_prefs(&ask_off));

    let mut master_off = serde_json::Map::new();
    master_off.insert("notifSound".into(), json!(false));
    master_off.insert("notifOnAgentAsk".into(), json!(true));
    assert!(!parse_agent_ask_notif_from_ui_prefs(&master_off));

    let mut both_on = serde_json::Map::new();
    both_on.insert("notifSound".into(), json!(true));
    both_on.insert("notifOnAgentAsk".into(), json!(true));
    assert!(parse_agent_ask_notif_from_ui_prefs(&both_on));

    let captured: Arc<Mutex<Vec<AgentAskEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let cap_clone = captured.clone();
    set_ask_notifier(move |ev| {
        cap_clone.lock().unwrap().push(ev);
    });

    let uniq = format!("ask-test-{}", crate::config::random_hex(6));
    let msg = json!({
        "type": "NOTIFY_AGENT_ASK",
        "source": "Gemini Web",
        "chatTitle": "Refactor settings",
        "turnKey": uniq,
        "reason": "ask",
        "snippet": "Which option do you prefer?"
    });

    // Disabled -> never fires
    let resp_disabled = handle_notify_agent_ask(&msg, Some(false));
    assert_eq!(resp_disabled["sent"], json!(false));
    assert_eq!(resp_disabled["reason"], json!("disabled"));
    assert!(captured.lock().unwrap().is_empty());

    // Enabled -> fires once
    let resp_sent = handle_notify_agent_ask(&msg, Some(true));
    assert_eq!(resp_sent["sent"], json!(true));
    assert_eq!(captured.lock().unwrap().len(), 1);
    assert_eq!(captured.lock().unwrap()[0].source, "Gemini Web");
    assert_eq!(captured.lock().unwrap()[0].chat_title, "Refactor settings");
    assert_eq!(captured.lock().unwrap()[0].snippet, "Which option do you prefer?");

    // Duplicate turnKey within window -> deduplicated
    let resp_dup = handle_notify_agent_ask(&msg, Some(true));
    assert_eq!(resp_dup["sent"], json!(false));
    assert_eq!(resp_dup["reason"], json!("duplicate"));
    assert_eq!(captured.lock().unwrap().len(), 1);

    clear_ask_notifier();
}

#[test]
fn hide_remote_debugging_banner_defaults_off_and_builds_safe_args_and_script() {
    assert!(!AiStudioPrefs::default().hide_remote_debugging_banner);

    let prof = PathBuf::from("/tmp/rebound-test-profile");
    let args_off = build_dedicated_browser_args(&prof, 9222, false);
    assert!(!args_off.iter().any(|a| a == "--disable-infobars"));
    assert!(!args_off.iter().any(|a| a == "--silent-debugger-extension-api"));

    let args_on = build_dedicated_browser_args(&prof, 9222, true);
    assert!(args_on.iter().any(|a| a == "--disable-infobars"));
    assert!(args_on.iter().any(|a| a == "--silent-debugger-extension-api"));

    let script = build_windows_hide_banner_script_for_pid("chrome", Some(4321));
    assert!(script.contains("$targetPid=[int]4321;"));
    assert!(script.contains("^chrome$"));
    assert!(script.contains("$reIbContainer='^(InfoBarContainerView|BraveInfoBarContainerView)$';"));
    assert!(script.contains("ConfirmInfoBarWithNormalLabel"));
    assert!(script.contains("BraveConfirmInfoBar"));
    assert!(script.contains("$cls -notmatch $reIbContainer"));
    assert!(script.contains("PostClick-Silent"));
    assert!(script.contains("logiciel de test automatis"));
    assert!(script.contains("$reDanger="));
    assert!(script.contains("$reClose="));
    assert!(script.contains("$ct -eq $docType"));
    assert!(script.contains("$singlePass=$false;"));

    let fast = build_windows_hide_banner_script_with_timeout("auto", None, 1);
    assert!(fast.contains("$singlePass=$true;"));
    assert!(fast.contains("AddSeconds(1)"));
}

#[test]
fn watcher_skips_discovery_when_all_wanted_browsers_active_and_throttles_backoff() {
    for tick in 0..12 {
        assert!(
            !should_watcher_run_discovery(true, false, tick),
            "must skip CDP discovery when all wanted browsers already have active slots"
        );
        assert!(
            !should_watcher_run_discovery(true, true, tick),
            "must skip CDP discovery even with unrelated backoff when all wanted browsers are active"
        );
    }
    assert!(should_watcher_run_discovery(false, false, 1));
    assert!(!should_watcher_run_discovery(false, true, 1));
    assert!(!should_watcher_run_discovery(false, true, 2));
    assert!(should_watcher_run_discovery(false, true, 3));
}

#[tokio::test]
async fn devtools_active_port_never_auto_reconnects_or_background_attaches_and_extension_bridge_works() {
    // 1. Prompted DevToolsActivePort must NEVER silently auto-reconnect, background-attach,
    //    or fall back to a direct serve->browser WebSocket (even during UI restarts).
    assert!(!should_auto_reconnect_cdp_slot("DevToolsActivePort", true));
    assert!(!should_auto_reconnect_cdp_slot("DevToolsActivePort", false));
    assert!(should_auto_reconnect_cdp_slot("http:9229", true));
    assert!(!should_auto_reconnect_cdp_slot("http:9229", false));
    assert!(!should_background_attach_cdp_endpoint("DevToolsActivePort"));
    assert!(should_background_attach_cdp_endpoint("http:9229"));
    assert!(should_refuse_direct_prompted_cdp("DevToolsActivePort", false, false));
    assert!(!should_refuse_direct_prompted_cdp("DevToolsActivePort", true, false));
    assert!(!should_refuse_direct_prompted_cdp("DevToolsActivePort", false, true));
    assert!(!should_refuse_direct_prompted_cdp("http:9229", false, false));
    assert!(crate::platform::is_third_party_automation_chromium_args(&[
        "msedge.exe".into(),
        "--user-data-dir=C:/Temp/rebound-ui-qa-abc/browser-profile".into(),
    ]));

    // 2. Extension bridge heartbeat registers tabs without CDP & powers open_surface_tab
    let mgr = AiStudioManager::default();
    let http = reqwest::Client::new();
    let hb = mgr
        .handle_extension_heartbeat(
            http.clone(),
            json!({
                "clientId": "ext-test-chrome",
                "browser": "Chrome",
                "version": "3.55.0",
                "tabs": [
                    { "tabId": 101, "title": "Gemini", "url": "https://gemini.google.com/u/1/app/abc", "active": true },
                    { "tabId": 102, "title": "DeepSeek", "url": "https://chat.deepseek.com/a/chat/s/123", "active": false }
                ]
            }),
        )
        .await;
    assert_eq!(hb["ok"], json!(true));
    assert!(mgr.has_live_extension_for_family("chrome"));
    assert!(!mgr.has_live_extension_for_family("brave"));

    let st = mgr.status_json().await;
    assert_eq!(st["connected"], json!(true));
    assert_eq!(st["transport"], json!("extension"));
    assert_eq!(st["attachedTabs"], json!(2));
    assert_eq!(st["extensionClients"].as_array().map(|a| a.len()), Some(1));

    let opened = mgr.open_surface_tab("chat", None).await.expect("open_surface_tab via extension");
    assert_eq!(opened["ok"], json!(true));
    assert_eq!(opened["transport"], json!("extension"));

    let hb2 = mgr
        .handle_extension_heartbeat(
            http.clone(),
            json!({
                "clientId": "ext-test-chrome",
                "browser": "Chrome",
                "version": "3.55.0",
                "tabs": []
            }),
        )
        .await;
    let cmds = hb2["commands"].as_array().expect("commands array");
    assert_eq!(cmds.len(), 1);
    assert_eq!(cmds[0]["type"], json!("OPEN_TAB"));

    // 3. Extension RPC handles non-CDP calls cleanly
    let prefs_resp = mgr
        .handle_extension_rpc(
            http,
            json!({ "type": "GET_AUTOCONTINUE_PROFILE_PREFS", "profileKey": "default", "browser": "Chrome" }),
        )
        .await;
    assert_eq!(prefs_resp["ok"], json!(true));
    assert!(prefs_resp["promptPreset"].is_string());

    // 4. Disconnecting an extension-linked browser removes it from live extension clients
    mgr.disconnect_browser("ext:ext-test-chrome");
    assert!(!mgr.has_live_extension_for_family("chrome"));
}

#[tokio::test]
async fn extension_sse_stream_pushes_commands_and_resolves_replies() {
    let mgr = AiStudioManager::default();
    let (stream_id, mut rx) = mgr.register_extension_stream("ext-sse-1", "Brave", "3.56.0");
    assert!(mgr.has_live_extension_stream(Some("brave")));
    assert!(mgr.has_live_extension_for_family("brave"));

    let mgr_reply = mgr.clone();
    let worker = tokio::spawn(async move {
        let cmd = rx.recv().await.expect("expected pushed command");
        let id = cmd["id"].as_str().unwrap().to_string();
        assert_eq!(cmd["type"], json!("EXT_LIST_TABS"));
        mgr_reply.resolve_extension_reply(json!({
            "id": id,
            "ok": true,
            "result": { "tabs": [{ "targetId": "ext:ext-sse-1:7", "url": "https://gemini.google.com/app" }] }
        }));
    });

    let reply = mgr
        .send_extension_command(
            Some("brave"),
            json!({ "type": "EXT_LIST_TABS", "supportedOnly": true }),
            Duration::from_secs(2),
        )
        .await
        .expect("expected fast SSE reply");
    worker.await.unwrap();
    assert_eq!(reply["tabs"][0]["targetId"], json!("ext:ext-sse-1:7"));

    mgr.unregister_extension_stream("ext-sse-1", stream_id);
    assert!(!mgr.has_live_extension_stream(Some("brave")));
}

#[tokio::test]
async fn extension_sync_dirs_status_fields_and_web_writes_override_gate() {
    let dirs = collect_extension_sync_dirs(None, false);
    assert!(
        dirs.iter().any(|d| *d == managed_extension_dir()),
        "collect_extension_sync_dirs must always include managed_extension_dir"
    );

    let mgr = AiStudioManager::default();
    let st = mgr.status_json().await;
    assert!(
        st["extensionDir"].as_str().map(|s| !s.is_empty()).unwrap_or(false),
        "status_json must expose extensionDir"
    );
    assert!(
        st["extensionBridgeReady"].is_boolean(),
        "status_json must expose extensionBridgeReady boolean"
    );

    // D-0006 stays enforced by default when web_tools_active=true, and is only lifted when
    // allow_web_writes=true AND effective_mode is full_auto/auto.
    assert!(check_backend_mode_gate("full_auto", "write_file", false, true).is_err());
    let eff_full_allow = true && !(true && matches!("full_auto", "auto" | "full_auto"));
    assert!(check_backend_mode_gate("full_auto", "write_file", false, eff_full_allow).is_ok());
    let eff_read_allow = true && !(true && matches!("read_auto", "auto" | "full_auto"));
    assert!(check_backend_mode_gate("read_auto", "write_file", false, eff_read_allow).is_err());
}

#[test]
fn reconnect_selection_refuses_devtools_active_port_and_classifies_cdp_errors() {
    let cur = CdpEndpoint {
        browser: "Chrome".to_string(),
        port: 9222,
        ws_path: "/devtools/browser/cur".to_string(),
        source: "http:9222".to_string(),
        pid: Some(100),
        profiles: Vec::new(),
        window_titles: Vec::new(),
    };
    let prompted_only = vec![CdpEndpoint {
        browser: "Chrome".to_string(),
        port: 9224,
        ws_path: "/devtools/browser/prompted".to_string(),
        source: "DevToolsActivePort".to_string(),
        pid: Some(200),
        profiles: Vec::new(),
        window_titles: Vec::new(),
    }];
    assert!(
        select_reconnect_cdp_endpoint(&prompted_only, &cur, "chrome", |_| false).is_none(),
        "reconnecting slot must NEVER switch over to a prompted DevToolsActivePort endpoint"
    );

    let mixed = vec![
        prompted_only[0].clone(),
        CdpEndpoint {
            browser: "Chrome".to_string(),
            port: 9225,
            ws_path: "/devtools/browser/http-next".to_string(),
            source: "http:9225".to_string(),
            pid: Some(300),
            profiles: Vec::new(),
            window_titles: Vec::new(),
        },
    ];
    let picked = select_reconnect_cdp_endpoint(&mixed, &cur, "chrome", |_| false)
        .expect("should pick promptless http endpoint");
    assert_eq!(picked.port, 9225);

    assert!(is_cdp_session_dead_error(&json!({
        "error": { "code": -32001, "message": "Session with given id not found." }
    })));
    assert!(is_cdp_session_dead_error(&json!({
        "error": { "code": -32000, "message": "Target closed" }
    })));
    assert!(!is_cdp_session_dead_error(&json!({
        "error": { "code": -32000, "message": "Cannot find default execution context" }
    })));
    assert!(is_cdp_missing_context_error(&json!({
        "error": { "code": -32000, "message": "Cannot find default execution context" }
    })));
}

#[tokio::test]
async fn cdp_bridge_rescans_new_profile_tabs_and_recovers_missing_execution_context() {
    let listener = TcpListener::bind(format!("{LOOPBACK_HOST}:0")).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (ctx_recovered_tx, ctx_recovered_rx) = tokio::sync::oneshot::channel::<bool>();
    let (prof2_attached_tx, prof2_attached_rx) = tokio::sync::oneshot::channel::<bool>();

    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let _ = sock.read(&mut buf).await.unwrap();
        let resp = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: mock\r\n\r\n";
        sock.write_all(resp.as_bytes()).await.unwrap();

        // 1. Initial Target.getTargets returns only tab 1 (from Profile 1)
        let m1: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
        assert_eq!(m1["method"], "Target.getTargets");
        let url1 = format!("https://{GEMINI_WEB_HOST}/app/prof1");
        let url2 = format!("https://{GEMINI_WEB_HOST}/app/prof2-late");
        write_ws_server_text(
            &mut sock,
            &json!({
                "id": m1["id"],
                "result": {
                    "targetInfos": [{
                        "targetId": "T-PROF1",
                        "type": "page",
                        "title": "Profile 1 Gemini",
                        "url": url1
                    }]
                }
            })
            .to_string(),
        )
        .await;

        let m2: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
        assert_eq!(m2["method"], "Target.attachToTarget");
        write_ws_server_text(
            &mut sock,
            &json!({ "id": m2["id"], "result": { "sessionId": "S-PROF1" } }).to_string(),
        )
        .await;

        let mut initial_eval_id = 0u64;
        for _ in 0..7 {
            let m: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
            if m["method"] == "Runtime.evaluate" {
                initial_eval_id = m["id"].as_u64().unwrap_or(0);
            }
        }
        assert!(initial_eval_id > 0);

        // Simulate lazy/restored profile tab missing default execution context on first inject
        write_ws_server_text(
            &mut sock,
            &json!({
                "id": initial_eval_id,
                "error": { "code": -32000, "message": "Cannot find default execution context" }
            })
            .to_string(),
        )
        .await;

        // Shortly after, emit Runtime.executionContextCreated (isDefault: true) -> bridge must inject immediately
        tokio::time::sleep(Duration::from_millis(80)).await;
        write_ws_server_text(
            &mut sock,
            &json!({
                "sessionId": "S-PROF1",
                "method": "Runtime.executionContextCreated",
                "params": {
                    "context": {
                        "id": 2,
                        "auxData": { "isDefault": true }
                    }
                }
            })
            .to_string(),
        )
        .await;

        let mut ctx_tx = Some(ctx_recovered_tx);
        let mut prof2_tx = Some(prof2_attached_tx);
        loop {
            let raw = read_ws_client_text(&mut sock).await;
            if raw.is_empty() {
                break;
            }
            let Ok(m) = serde_json::from_str::<Value>(&raw) else { continue; };
            let id = m["id"].as_u64().unwrap_or(0);
            let method = m["method"].as_str().unwrap_or("");
            let sid = m["sessionId"].as_str().unwrap_or("");
            if method == "Runtime.evaluate" {
                let expr = m["params"]["expression"].as_str().unwrap_or("");
                let return_by_value = m["params"]["returnByValue"].as_bool().unwrap_or(false);
                if return_by_value && expr.contains("__reboundCdpTick") {
                    write_ws_server_text(
                        &mut sock,
                        &json!({ "id": id, "result": { "result": { "type": "boolean", "value": true } } }).to_string(),
                    )
                    .await;
                } else if expr.contains("ReboundAutoContinue") {
                    write_ws_server_text(
                        &mut sock,
                        &json!({ "id": id, "result": { "result": { "type": "undefined" } } }).to_string(),
                    )
                    .await;
                    if sid == "S-PROF1" {
                        if let Some(tx) = ctx_tx.take() {
                            let _ = tx.send(true);
                        }
                    } else if sid == "S-PROF2" {
                        if let Some(tx) = prof2_tx.take() {
                            let _ = tx.send(true);
                        }
                    }
                }
            } else if method == "Target.getTargets" {
                // Periodic rescan discovers a 2nd profile tab that never emitted Target.targetCreated
                write_ws_server_text(
                    &mut sock,
                    &json!({
                        "id": id,
                        "result": {
                            "targetInfos": [
                                {
                                    "targetId": "T-PROF1",
                                    "type": "page",
                                    "title": "Profile 1 Gemini",
                                    "url": url1
                                },
                                {
                                    "targetId": "T-PROF2",
                                    "type": "page",
                                    "title": "Profile 2 Gemini",
                                    "url": url2
                                }
                            ]
                        }
                    })
                    .to_string(),
                )
                .await;
            } else if method == "Target.attachToTarget" {
                let tid = m["params"]["targetId"].as_str().unwrap_or("");
                let new_sid = if tid == "T-PROF2" { "S-PROF2" } else { "S-OTHER" };
                write_ws_server_text(
                    &mut sock,
                    &json!({ "id": id, "result": { "sessionId": new_sid } }).to_string(),
                )
                .await;
            }
        }
    });

    let mgr = AiStudioManager::default();
    let ep = CdpEndpoint {
        browser: "MockChrome".to_string(),
        port,
        ws_path: "/devtools/browser/mock-rescan".to_string(),
        source: format!("http:{port}"),
        pid: None,
        profiles: Vec::new(),
        window_titles: Vec::new(),
    };
    mgr.start_with_endpoint(ep, false, true, false, "chrome".to_string(), Some(port))
        .await
        .expect("bridge should connect");

    let recovered = tokio::time::timeout(Duration::from_secs(3), ctx_recovered_rx)
        .await
        .expect("timeout waiting for executionContextCreated injection")
        .unwrap_or(false);
    assert!(recovered, "tab must inject immediately upon Runtime.executionContextCreated");

    let prof2_ok = tokio::time::timeout(Duration::from_secs(8), prof2_attached_rx)
        .await
        .expect("timeout waiting for periodic Target.getTargets rescan to attach Profile 2 tab")
        .unwrap_or(false);
    assert!(prof2_ok, "newly opened profile tab must auto-attach via periodic Target.getTargets rescan");

    mgr.disconnect();
}

#[test]
fn integration_surfaces_and_disconnect_auto_or_all_clear_state() {
    assert_eq!(
        build_aistudio_surface_url("chat", "/u/2", None),
        format!("https://{AISTUDIO_HOST}/u/2/prompts/new_chat")
    );
    assert_eq!(
        build_aistudio_surface_url("gemini", "/u/1", None),
        format!("https://{GEMINI_WEB_HOST}/u/1/app")
    );
    assert_eq!(
        build_aistudio_surface_url("claude", "/u/1", None),
        format!("https://{CLAUDE_WEB_HOST}/new")
    );
    assert_eq!(
        build_aistudio_surface_url("deepseek", "", None),
        format!("https://{DEEPSEEK_WEB_HOST}/")
    );
    assert_eq!(
        build_aistudio_surface_url("qwen", "", None),
        format!("https://{QWEN_WEB_HOST}/")
    );

    let mgr = AiStudioManager::default();
    let (_sid1, _rx1) = mgr.register_extension_stream("cli-auto-test", "Chrome", "3.58.3");
    assert!(mgr.has_live_extension_for_family("auto"));

    // Disconnecting with "auto" must actually disconnect all clients (previously matched nothing)
    mgr.disconnect_browser("auto");
    assert!(!mgr.has_live_extension_for_family("auto"));

    let (_sid2, _rx2) = mgr.register_extension_stream("cli-all-test", "Brave", "3.58.3");
    assert!(mgr.has_live_extension_for_family("brave"));
    mgr.disconnect_browser("all");
    assert!(!mgr.has_live_extension_for_family("brave"));

    // Dropped SSE receiver must immediately report streamConnected=false (never stay stuck "Extension live")
    let (_sid, rx) = mgr.register_extension_stream("cli-sse-drop", "Chrome", "3.58.3");
    assert!(mgr.has_live_extension_stream(Some("cli-sse-drop")));
    drop(rx);
    assert!(!mgr.has_live_extension_stream(Some("cli-sse-drop")));
}

#[tokio::test]
async fn firefox_extension_sync_and_tampermonkey_userscript_bridge_work() {
    let tmp = std::env::temp_dir().join(format!(
        "rebound-ff-tm-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let written = sync_unpacked_firefox_extension_to(&tmp).expect("sync Firefox extension");
    assert!(written >= 10, "expected all extension assets synced, got {written}");
    let ff_manifest: Value =
        serde_json::from_str(&fs::read_to_string(tmp.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(ff_manifest["manifest_version"].as_u64(), Some(3));
    assert_eq!(
        ff_manifest["browser_specific_settings"]["gecko"]["id"].as_str(),
        Some("rebound-mcp-bridge@rebound-mcp.local")
    );
    let bg_scripts: Vec<&str> = ff_manifest["background"]["scripts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(bg_scripts, vec!["protocol.js", "background.js"]);
    let perms: Vec<&str> = ff_manifest["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(
        !perms.contains(&"contentSettings"),
        "Firefox MV3 manifest must omit Chrome-only contentSettings permission"
    );
    let _ = fs::remove_dir_all(&tmp);

    // Browser family normalization for Gecko & Tampermonkey clients
    assert_eq!(normalize_browser_family("Firefox"), "firefox");
    assert_eq!(normalize_browser_family("Firefox (Tampermonkey)"), "firefox");
    assert_eq!(normalize_browser_family("LibreWolf (Tampermonkey)"), "librewolf");
    assert_eq!(normalize_browser_family("Waterfox"), "waterfox");
    assert_eq!(normalize_browser_family("Zen (Tampermonkey)"), "zen");

    // Standalone Tampermonkey userscript generation (CSP-safe, zero eval, full embedded bridge)
    let script = build_tampermonkey_userscript(9490, "abc123def4567890abc123def4567890");
    assert!(script.starts_with("// ==UserScript=="));
    assert!(script.contains("// @grant        GM_xmlhttpRequest"));
    assert!(script.contains("// @connect      127.0.0.1"));
    assert!(script.contains("const DEFAULT_UI_PORT = 9490;"));
    assert!(script.contains("\"abc123def4567890abc123def4567890\""));
    assert!(script.contains("window.__reboundCdpSend = function"));
    assert!(script.contains("/api/ext/rpc"));
    assert!(script.contains("/api/ext/heartbeat"));
    assert!(script.contains("ReboundProtocol"));
    assert!(script.contains("ReboundChatAgent"));
    assert!(script.contains("ReboundAiStudioPower"));
    assert!(script.contains("ReboundAutoContinue"));
    assert!(
        !script.contains("eval("),
        "Tampermonkey userscript must remain CSP/Trusted-Types safe with zero eval()"
    );

    // Extension/Tampermonkey RPC handler now serves full LocalMcpBridge state & SLEEP_MS
    let mgr = AiStudioManager::default();
    let client = reqwest::Client::new();
    let state_res = mgr
        .handle_extension_rpc(
            client.clone(),
            json!({ "type": "GET_STATE", "tabSessionId": "tm_tab_test" }),
        )
        .await;
    assert_eq!(state_res["ok"].as_bool(), Some(true));
    assert!(state_res["state"]["projects"].is_array());
    let sleep_res = mgr
        .handle_extension_rpc(client, json!({ "type": "SLEEP_MS", "ms": 0 }))
        .await;
    assert_eq!(sleep_res["ok"].as_bool(), Some(true));
}

#[test]
fn multi_profile_watcher_detects_new_chromium_instances_and_promptless_http_with_extension() {
    // Prompted DevToolsActivePort stays blocked unless BOTH per-browser Auto-link AND
    // auto-approve are enabled (and no live extension serves that browser family);
    // promptless http:<port> endpoints may attach even when another Chrome profile runs the extension.
    assert!(!should_watcher_attach_endpoint("DevToolsActivePort", false, false, false));
    assert!(!should_watcher_attach_endpoint("DevToolsActivePort", false, true, false));
    assert!(!should_watcher_attach_endpoint("DevToolsActivePort", false, false, true));
    assert!(!should_watcher_attach_endpoint("DevToolsActivePort", true, true, true));
    assert!(should_watcher_attach_endpoint("DevToolsActivePort", false, true, true));
    assert!(should_watcher_attach_endpoint("http:9222", false, false, false));
    assert!(should_watcher_attach_endpoint("http:9222", true, false, false));

    // Even then the browser is asked for its owner's first everyday window only, and at a quiet moment.
    assert_eq!(choose_background_prompt(false, true, true), PromptChoice::Ask);
    assert_eq!(choose_background_prompt(false, true, false), PromptChoice::Later);
    assert_eq!(choose_background_prompt(true, true, true), PromptChoice::Never);
    assert_eq!(choose_background_prompt(false, false, true), PromptChoice::Never);
    let everyday = |args: &[&str]| {
        crate::platform::is_everyday_chromium_args(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    };
    assert!(everyday(&["chrome.exe", "--profile-directory=Profile 29"]));
    assert!(everyday(&["chrome.exe", r"--user-data-dir=C:\Profiles\Demo\AppData\Local\Google\Chrome\User Data"]));
    assert!(!everyday(&["chrome.exe", r"--user-data-dir=D:\agents\second-browser"]));

    let mut prefs = AiStudioPrefs::default();
    prefs.persistent = true;
    prefs.browser = "chrome".to_string();
    prefs.auto_link_browsers = vec!["chrome".to_string()];

    let skip_ports: HashSet<u16> = [9222].into_iter().collect();
    let active_pids: HashSet<u32> = [1001].into_iter().collect();
    let backoff: HashSet<String> = ["pid:3003".to_string()].into_iter().collect();

    // Only already-attached or backed-off or unwanted browsers -> false
    let only_known = vec![
        (9222u16, 1001u32, "Chrome".to_string()),
        (9225u16, 3003u32, "Chrome".to_string()),
        (9226u16, 4004u32, "Brave".to_string()),
    ];
    assert!(!has_unattached_wanted_chromium_listener(
        &only_known,
        &skip_ports,
        &active_pids,
        &backoff,
        &prefs,
    ));

    // A second Chrome profile instance opens on a new port/PID -> true
    let with_new_profile = vec![
        (9222u16, 1001u32, "Chrome".to_string()),
        (9229u16, 2002u32, "Chrome".to_string()),
    ];
    assert!(has_unattached_wanted_chromium_listener(
        &with_new_profile,
        &skip_ports,
        &active_pids,
        &backoff,
        &prefs,
    ));
}

#[test]
fn muting_ask_mode_keeps_account_risk_alerts() {
    let prefs = |v: serde_json::Value| v.as_object().cloned().unwrap();
    let ask_off = prefs(json!({ "notifOnAgentAsk": false }));
    assert!(!agent_notif_enabled_for(&ask_off, "ask"));
    assert!(agent_notif_enabled_for(&ask_off, "account_suspended"));
    assert!(!agent_notif_enabled_for(&prefs(json!({ "notifSound": false })), "account_suspended"));
}

#[test]
fn auto_link_devtools_active_port_requires_opt_in_and_respects_manual_unlink_backoff() {
    // 1. Startup target must use "auto" when autoLinkBrowsers is populated so all checked
    //    browsers (not only the last selected `prefs.browser`) are considered.
    let mut prefs = AiStudioPrefs::default();
    prefs.browser = "brave".to_string();
    prefs.auto_link_browsers = vec!["chrome".to_string(), "brave".to_string()];
    assert_eq!(startup_connect_browser_target(&prefs), "auto");
    prefs.auto_link_browsers.clear();
    assert_eq!(startup_connect_browser_target(&prefs), "brave");

    // 2. Manual Unlink (`disconnect_browser`) on a DevToolsActivePort slot must impose a 24h
    //    per-PID backoff so the watcher never re-attaches (and re-prompts) the unlinked PID,
    //    whereas a promptless HTTP slot keeps the short 60s cooldown.
    let mgr = AiStudioManager::default();
    {
        let mut map = mgr.connections.lock().unwrap();
        map.insert(
            "pid:14416".to_string(),
            BrowserConnSlot {
                key: "pid:14416".to_string(),
                family: "chrome".to_string(),
                source: "DevToolsActivePort".to_string(),
                cdp_port: 9224,
                pid: Some(14416),
                stop: Arc::new(StopSignal::default()),
                done: Arc::new(Notify::new()),
                status: Arc::new(Mutex::new(AiStudioStatus {
                    running: true,
                    connected: true,
                    phase: "connected".to_string(),
                    ..Default::default()
                })),
                ctrl_tx: Arc::new(Mutex::new(None)),
            },
        );
        map.insert(
            "pid:22222".to_string(),
            BrowserConnSlot {
                key: "pid:22222".to_string(),
                family: "brave".to_string(),
                source: "http:9229".to_string(),
                cdp_port: 9229,
                pid: Some(22222),
                stop: Arc::new(StopSignal::default()),
                done: Arc::new(Notify::new()),
                status: Arc::new(Mutex::new(AiStudioStatus {
                    running: true,
                    connected: true,
                    phase: "connected".to_string(),
                    ..Default::default()
                })),
                ctrl_tx: Arc::new(Mutex::new(None)),
            },
        );
    }

    mgr.disconnect_browser("chrome");
    mgr.disconnect_browser("brave");

    let now = Instant::now();
    let backoff = mgr.failed_backoff.lock().unwrap();
    let chrome_rem = backoff
        .get("pid:14416")
        .expect("DevToolsActivePort unlink must record backoff")
        .saturating_duration_since(now)
        .as_secs();
    let brave_rem = backoff
        .get("pid:22222")
        .expect("HTTP unlink must record short backoff")
        .saturating_duration_since(now)
        .as_secs();
    assert!(
        chrome_rem > 3600,
        "DevToolsActivePort manual unlink backoff must be 24h (got {chrome_rem}s)"
    );
    assert!(
        brave_rem <= 60,
        "HTTP manual unlink backoff must stay <= 60s (got {brave_rem}s)"
    );
}

#[tokio::test]
async fn strict_extension_targeting_and_http_cdp_browser_label_preservation() {
    // 1. resolve_http_cdp_browser_label never lets Chromium's generic "Chrome" /json/version
    //    overwrite the actual Brave/Edge/Vivaldi process or specific hint label.
    assert_eq!(
        resolve_http_cdp_browser_label("Chromium", Some("Brave"), Some("Chrome")),
        "Brave"
    );
    assert_eq!(
        resolve_http_cdp_browser_label("Brave", None, Some("Chrome")),
        "Brave"
    );
    assert_eq!(
        resolve_http_cdp_browser_label("Chromium", None, Some("Chrome")),
        "Chrome"
    );

    // 2. has_live_extension_stream and send_extension_command / enqueue_extension_command MUST
    //    fail closed when an explicit browser family or clientId is requested and only another
    //    browser's extension is connected.
    let mgr = AiStudioManager::default();
    let (_sid, _rx_chrome) = mgr.register_extension_stream("ext-chrome-only", "Chrome", "3.63.7");
    assert!(mgr.has_live_extension_stream(Some("chrome")));
    assert!(mgr.has_live_extension_stream(Some("auto")));
    assert!(mgr.has_live_extension_stream(None));
    assert!(
        !mgr.has_live_extension_stream(Some("brave")),
        "explicit Brave stream check must NOT match Chrome extension"
    );
    assert!(
        !mgr.has_live_extension_stream(Some("ext-missing-id")),
        "explicit missing clientId must NOT match Chrome extension"
    );
    assert!(
        !mgr.enqueue_extension_command(Some("brave"), json!({ "type": "OPEN_TAB" })),
        "enqueue_extension_command(Some('brave')) must refuse Chrome fallback"
    );
    let err = mgr
        .send_extension_command(
            Some("brave"),
            json!({ "type": "EXT_LIST_TABS" }),
            Duration::from_millis(600),
        )
        .await
        .expect_err("send_extension_command(Some('brave')) must fail closed");
    assert!(err.to_string().contains("No connected"));

    // 3. open_surface_tab must honor selected_browser="brave" via its live CDP slot even when
    //    Chrome has an active extension stream.
    let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<CdpControlCmd>();
    {
        mgr.status.lock().unwrap().selected_browser = "brave".to_string();
        let mut conns = mgr.connections.lock().unwrap();
        conns.insert(
            "pid:7777".to_string(),
            BrowserConnSlot {
                key: "pid:7777".to_string(),
                family: "brave".to_string(),
                source: "http:50498".to_string(),
                cdp_port: 50498,
                pid: Some(7777),
                stop: Arc::new(StopSignal::default()),
                done: Arc::new(Notify::new()),
                status: Arc::new(Mutex::new(AiStudioStatus {
                    running: true,
                    connected: true,
                    phase: "connected".to_string(),
                    browser: "Brave".to_string(),
                    cdp_port: 50498,
                    ..Default::default()
                })),
                ctrl_tx: Arc::new(Mutex::new(Some(ctrl_tx))),
            },
        );
    }

    let responder = tokio::spawn(async move {
        if let Some(CdpControlCmd::OpenTab(req)) = ctrl_rx.recv().await {
            if let Some(reply) = req.reply {
                let _ = reply.send(Ok(json!({ "ok": true, "transport": "cdp", "browser": "Brave" })));
            }
        }
    });
    let opened = mgr
        .open_surface_tab("gemini", None)
        .await
        .expect("open_surface_tab must route to Brave CDP slot");
    responder.await.unwrap();
    assert_eq!(opened["transport"], json!("cdp"));
    assert_eq!(opened["browser"], json!("Brave"));
}
