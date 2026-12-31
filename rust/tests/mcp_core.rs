//! E2E integration tests migrated from:
//! - `test-batch.js`
//! - `test-historique.js`
//! - `test-compat-agents.js`
//! - `test-multisession.js`

mod common;

use futures_util::StreamExt;
use reqwest::Method;
use serde_json::{json, Value};

use common::{norm_path_str, ServerOptions, TempDir, TestServer};

#[tokio::test]
async fn batch_and_search_early_stop() {
    let proj = TempDir::new("easymcp-batch");
    proj.write("a.txt", "alpha\n");
    for i in 0..30 {
        proj.write(&format!("m{i}.txt"), &"key\n".repeat(10));
    }

    let srv = TestServer::start_with("batch", proj, ServerOptions::default()).await;

    let t = srv
        .call_tool(
            "batch",
            json!({
                "calls": [
                    { "tool": "read_file", "arguments": { "path": "a.txt" } },
                    { "tool": "write_file", "arguments": { "path": "b.txt", "content": "beta" } },
                    { "tool": "read_file", "arguments": { "path": "b.txt" } },
                    { "tool": "read_file", "arguments": { "path": "missing.txt" } },
                    { "tool": "list_directory", "arguments": {} }
                ]
            }),
            None,
        )
        .await;

    for n in 1..=5 {
        assert!(t.contains(&format!("[{n}]")), "missing [{n}] in: {t}");
    }
    let idx3 = t.find("[3] read_file =====").expect("missing [3] read_file");
    let idx4 = t.find("[4] read_file =====").expect("missing [4] read_file");
    assert!(
        t[idx3..idx4].contains("beta"),
        "read after write must see beta: {t}"
    );
    assert!(
        t.contains("[4] read_file =====\nERROR:") && t.contains("[5] list_directory"),
        "one error must not abort remaining calls: {t}"
    );

    let t = srv
        .call_tool(
            "batch",
            json!({
                "stop_on_error": true,
                "calls": [
                    { "tool": "nope" },
                    { "tool": "write_file", "arguments": { "path": "c.txt", "content": "x" } }
                ]
            }),
            None,
        )
        .await;
    assert!(
        t.contains("ERROR:") && !t.contains("[2]") && !srv.proj.exists("c.txt"),
        "stop_on_error must stop and skip remaining calls: {t}"
    );

    let t = srv
        .call_tool(
            "batch",
            json!({ "calls": [{ "tool": "batch", "arguments": { "calls": [] } }] }),
            None,
        )
        .await;
    assert!(
        t.to_lowercase().contains("nested batch"),
        "nested batch must be refused: {t}"
    );

    let t = srv
        .call_tool(
            "batch",
            json!({ "calls": [{ "tool": "write_file", "arguments": { "path": ".git/config", "content": "x" } }] }),
            None,
        )
        .await;
    assert!(
        t.contains("ERROR:") && !srv.proj.exists(".git/config"),
        ".git guard must apply inside batch: {t}"
    );

    let t = srv
        .call_tool(
            "batch",
            json!({ "calls": [{ "tool": "write_file", "arguments": { "path": "../outside.txt", "content": "x" } }] }),
            None,
        )
        .await;
    assert!(
        t.contains("ERROR:"),
        "folder jail must be enforced inside batch: {t}"
    );

    let too_many: Vec<Value> = (0..51).map(|_| json!({ "tool": "list_changes" })).collect();
    let t = srv
        .call_tool("batch", json!({ "calls": too_many }), None)
        .await;
    assert!(
        t.contains("at most 50 calls") || t.contains("Too many calls"),
        "more than 50 calls must be refused: {t}"
    );

    let t = srv.call_tool("search_files", json!({ "query": "key" }), None).await;
    assert!(
        t.lines().count() == 200 || (t.lines().count() == 201 && t.contains("stopped at 200 results")),
        "search_files must stop at 200 (lines={}): {}",
        t.lines().count(),
        &t[t.len().saturating_sub(200)..]
    );

    let t = srv.call_tool("list_changes", json!({}), None).await;
    assert!(t.contains("b.txt"), "batch write must be recorded in history: {t}");
}

#[tokio::test]
async fn history_undo_file_tools_and_dashboard_api() {
    let proj = TempDir::new("easymcp-hist");
    proj.write("a.txt", "one\ntwo\nfour\n");
    proj.write("src/x.js", "const A = 1;\nconst B = 2;\n");

    let srv = TestServer::start_with("hist", proj, ServerOptions::default()).await;

    let t = srv
        .call_tool("read_file", json!({ "path": "a.txt", "offset": 2, "limit": 1 }), None)
        .await;
    assert!(t.contains("2 | two") && !t.contains("four"), "read_file offset/limit: {t}");

    let t = srv
        .call_tool("write_file", json!({ "path": "a.txt", "content": "replaced" }), None)
        .await;
    assert!(t.contains("#1"), "write_file must return change #1: {t}");

    let t = srv.call_tool("undo_change", json!({}), None).await;
    assert_eq!(srv.proj.read("a.txt"), "one\ntwo\nfour\n", "undo_change: {t}");

    let t = srv.call_tool("undo_change", json!({ "id": 2 }), None).await;
    assert_eq!(srv.proj.read("a.txt"), "replaced", "undoing undo reapplies write: {t}");

    let t = srv.call_tool("undo_change", json!({ "id": 1 }), None).await;
    assert!(t.contains("already undone"), "already undone change refused: {t}");

    let _ = srv
        .call_tool("write_file", json!({ "path": "new/b.txt", "content": "b" }), None)
        .await;
    let t = srv.call_tool("undo_change", json!({}), None).await;
    assert!(!srv.proj.exists("new/b.txt"), "undo of creation removes file: {t}");

    let t = srv
        .call_tool(
            "edit_file",
            json!({
                "path": "src/x.js",
                "edits": [
                    { "old_text": "A = 1", "new_text": "A = 10" },
                    { "old_text": "B = 2", "new_text": "B = 20" }
                ]
            }),
            None,
        )
        .await;
    assert_eq!(
        srv.proj.read("src/x.js"),
        "const A = 10;\nconst B = 20;\n",
        "edit_file multiple edits: {t}"
    );

    let t = srv
        .call_tool(
            "edit_file",
            json!({
                "path": "src/x.js",
                "edits": [
                    { "old_text": "A = 10", "new_text": "A = 0" },
                    { "old_text": "missing", "new_text": "z" }
                ]
            }),
            None,
        )
        .await;
    assert!(
        t.contains("not found (edit 2)") && srv.proj.read("src/x.js").contains("A = 10"),
        "edit_file all-or-nothing: {t}"
    );

    let t = srv
        .call_tool(
            "edit_file",
            json!({ "path": "src/x.js", "old_text": "const", "new_text": "let", "replace_all": true }),
            None,
        )
        .await;
    assert_eq!(
        srv.proj.read("src/x.js"),
        "let A = 10;\nlet B = 20;\n",
        "edit_file replace_all: {t}"
    );

    srv.proj.write("win.txt", "alpha\r\n  beta\r\ngamma\r\n");
    let t = srv
        .call_tool(
            "edit_file",
            json!({ "path": "win.txt", "old_text": "alpha\n  beta", "new_text": "ALPHA\n  BETA" }),
            None,
        )
        .await;
    assert_eq!(
        srv.proj.read("win.txt"),
        "ALPHA\r\n  BETA\r\ngamma\r\n",
        "edit_file LF snippet in CRLF file: {t}"
    );

    let t = srv
        .call_tool(
            "edit_file",
            json!({ "path": "win.txt", "old_text": "BETA\nwrong", "new_text": "x" }),
            None,
        )
        .await;
    assert!(
        t.contains("near line 2") && srv.proj.read("win.txt").starts_with("ALPHA"),
        "edit_file not found names closest line: {t}"
    );

    let t = srv
        .call_tool("move_path", json!({ "from": "src", "to": "lib/src" }), None)
        .await;
    assert!(srv.proj.exists("lib/src/x.js") && !srv.proj.exists("src"), "move_path folder: {t}");

    let t = srv
        .call_tool("move_path", json!({ "from": "a.txt", "to": "lib/src/x.js" }), None)
        .await;
    assert!(t.contains("already exists"), "move_path refuses overwrite: {t}");

    let _ = srv.call_tool("undo_change", json!({}), None).await;
    assert!(srv.proj.exists("src/x.js") && !srv.proj.exists("lib/src"), "undo of move");

    let t = srv.call_tool("delete_path", json!({ "path": "src" }), None).await;
    assert!(!srv.proj.exists("src"), "delete_path folder: {t}");

    let _ = srv.call_tool("undo_change", json!({}), None).await;
    assert_eq!(
        srv.proj.read("src/x.js"),
        "let A = 10;\nlet B = 20;\n",
        "undo of delete restores folder and contents"
    );

    let t = srv.call_tool("delete_path", json!({ "path": "." }), None).await;
    assert!(t.contains("itself"), "delete_path refuses root: {t}");

    let t = srv.call_tool("delete_path", json!({ "path": "../x" }), None).await;
    assert!(t.contains("escapes"), "delete_path refuses outside project: {t}");

    let t = srv
        .call_tool("move_path", json!({ "from": "a.txt", "to": ".git/config" }), None)
        .await;
    assert!(t.to_lowercase().contains("blocked"), "move_path refuses .git: {t}");

    let t = srv.call_tool("list_changes", json!({}), None).await;
    assert!(
        t.contains("undone") && t.contains("delete src"),
        "list_changes lists and marks undone: {t}"
    );

    let t = srv.call_tool("find_files", json!({ "pattern": "**/*.js" }), None).await;
    assert_eq!(t.trim(), "src/x.js", "find_files **/*.js");

    let t = srv.call_tool("find_files", json!({ "pattern": "x.*" }), None).await;
    assert_eq!(t.trim(), "src/x.js", "find_files filename only");

    let t = srv
        .call_tool(
            "search_files",
            json!({ "query": "a\\s*=\\s*\\d+", "regex": true, "ignore_case": true, "glob": "*.js" }),
            None,
        )
        .await;
    assert!(t.contains("src/x.js:1:") && !t.contains("a.txt"), "search_files regex + glob: {t}");

    let t = srv.call_tool("search_files", json!({ "query": "(" }), None).await;
    assert_eq!(t, "No matches.", "search_files literal special char");

    // History stored outside shared project folder.
    let proj_entries: Vec<String> = std::fs::read_dir(&srv.proj.path)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert!(
        !proj_entries.iter().any(|n| n.contains("historique") || n.contains("easy-mcp")),
        "history leaked into project folder: {proj_entries:?}"
    );
    assert!(
        srv.home.path.join(".easy-mcp/historique").exists(),
        "history directory missing under HOME/.easy-mcp/historique"
    );

    // Dashboard & /api/undo via admin secret.
    let adm = srv.admin_secret();
    let _ = srv
        .call_tool("write_file", json!({ "path": "a.txt", "content": "from window" }), None)
        .await;
    let dash: Value = srv
        .client
        .get(format!("{}/api/dashboard", srv.base_url))
        .header("X-Easy-Mcp-Admin", &adm)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let last = &dash["changes"][0];
    assert!(
        last["summary"].as_str().unwrap_or("").contains("write a.txt")
            && last["undone"] == Value::Bool(false),
        "dashboard recent changes: {dash}"
    );

    let undo_resp: Value = srv
        .client
        .post(format!("{}/api/undo", srv.base_url))
        .header("X-Easy-Mcp-Admin", &adm)
        .json(&json!({ "id": last["id"] }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        undo_resp["success"] == Value::Bool(true) && srv.proj.read("a.txt") != "from window",
        "api/undo failed: {undo_resp}"
    );

    let refused = srv
        .client
        .post(format!("{}/api/undo", srv.base_url))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    let st = refused.status().as_u16();
    assert!(matches!(st, 401 | 403 | 404), "api/undo without secret must fail, got {st}");
}

#[tokio::test]
async fn agent_protocol_compatibility() {
    let srv = TestServer::start("compat").await;

    // 1. HEAD probe
    let head = srv
        .client
        .request(Method::HEAD, format!("{}/mcp/{}", srv.base_url, srv.token))
        .send()
        .await
        .unwrap();
    assert_eq!(head.status().as_u16(), 200);
    assert!(head.headers().get("mcp-protocol-version").is_some());

    // 2. CORS preflight
    let opt = srv
        .client
        .request(Method::OPTIONS, format!("{}/mcp", srv.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(opt.status().as_u16(), 204);
    let allow = opt
        .headers()
        .get("access-control-allow-headers")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();
    let expose = opt
        .headers()
        .get("access-control-expose-headers")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();
    assert!(allow.contains("x-api-key"), "allow headers: {allow}");
    assert!(expose.contains("mcp-protocol-version"), "expose headers: {expose}");

    // 3. Trailing slash + protocol version negotiation (2025-11-25)
    let init_resp = srv
        .client
        .post(format!("{}/mcp/{}/", srv.base_url, srv.token))
        .header("Accept", "application/json")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2025-11-25", "clientInfo": { "name": "ChatGPT" } }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(init_resp.status().as_u16(), 200);
    assert_eq!(
        init_resp
            .headers()
            .get("mcp-protocol-version")
            .and_then(|v| v.to_str().ok()),
        Some("2025-11-25")
    );
    let sid = init_resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .expect("missing mcp-session-id")
        .to_string();
    let init_json: Value = init_resp.json().await.unwrap();
    assert_eq!(init_json["result"]["protocolVersion"], "2025-11-25");

    // 4. Lowercase Authorization: bearer + x-api-key
    let bearer_resp = srv
        .client
        .post(format!("{}/mcp/", srv.base_url))
        .header("Authorization", format!("bearer {}", srv.token))
        .header("Mcp-Session-Id", &sid)
        .json(&json!({ "jsonrpc": "2.0", "id": 2, "method": "ping", "params": {} }))
        .send()
        .await
        .unwrap();
    assert_eq!(bearer_resp.status().as_u16(), 200);

    let api_key_resp = srv
        .client
        .post(format!("{}/mcp", srv.base_url))
        .header("x-api-key", &srv.token)
        .header("Mcp-Session-Id", &sid)
        .json(&json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {} }))
        .send()
        .await
        .unwrap();
    assert_eq!(api_key_resp.status().as_u16(), 200);
    let tools_json: Value = api_key_resp.json().await.unwrap();
    let first_tool = &tools_json["result"]["tools"][0];
    assert!(
        first_tool["annotations"]["title"].is_string(),
        "tool missing annotations.title: {first_tool}"
    );

    // 5. Standard MCP list/logging/cancelled endpoints
    for (method, key) in [
        ("resources/list", "resources"),
        ("resources/templates/list", "resourceTemplates"),
        ("prompts/list", "prompts"),
    ] {
        let r = srv.rpc(method, json!({}), Some(&sid)).await;
        assert!(
            r.body["result"][key].is_array(),
            "{method} must return array under {key}: {}",
            r.body
        );
    }

    let log_lvl = srv
        .rpc("logging/setLevel", json!({ "level": "info" }), Some(&sid))
        .await;
    assert!(log_lvl.body["result"].is_object() && log_lvl.body["error"].is_null());

    let notif = srv
        .client
        .post(format!("{}/mcp/{}", srv.base_url, srv.token))
        .header("Mcp-Session-Id", &sid)
        .json(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/cancelled",
            "params": { "requestId": 1 }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(notif.status().as_u16(), 202);

    // 6. POST with Accept: text/event-stream returns SSE message
    let sse_post = srv
        .client
        .post(format!("{}/mcp/{}", srv.base_url, srv.token))
        .header("Accept", "text/event-stream")
        .header("Mcp-Session-Id", &sid)
        .json(&json!({ "jsonrpc": "2.0", "id": 9, "method": "ping", "params": {} }))
        .send()
        .await
        .unwrap();
    let ct = sse_post
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let sse_text = sse_post.text().await.unwrap();
    assert!(
        ct.contains("text/event-stream") && sse_text.contains("event: message\ndata: "),
        "SSE POST response invalid (ct={ct}): {sse_text}"
    );

    // 7. GET /mcp with Mcp-Session-Id opens Streamable HTTP stream without legacy endpoint event
    let stream_resp = srv
        .client
        .get(format!("{}/mcp/{}", srv.base_url, srv.token))
        .header("Accept", "text/event-stream")
        .header("Mcp-Session-Id", &sid)
        .send()
        .await
        .unwrap();
    assert_eq!(stream_resp.status().as_u16(), 200);
    let mut stream = stream_resp.bytes_stream();
    let first_chunk = tokio::time::timeout(std::time::Duration::from_secs(3), stream.next())
        .await
        .expect("timed out waiting for SSE chunk")
        .expect("stream ended early")
        .expect("stream read error");
    let chunk_text = String::from_utf8_lossy(&first_chunk);
    assert!(
        chunk_text.contains(": connected") && !chunk_text.contains("event: endpoint"),
        "unexpected Streamable HTTP GET chunk: {chunk_text}"
    );
    drop(stream);

    // 8. DELETE /mcp cleans up session
    let del = srv
        .client
        .delete(format!("{}/mcp/{}", srv.base_url, srv.token))
        .header("Mcp-Session-Id", &sid)
        .send()
        .await
        .unwrap();
    assert_eq!(del.status().as_u16(), 200);

    // 9. Browser extension origin allowed on /mcp while cross-site web origins & admin routes are blocked
    let ext_init = srv
        .client
        .post(format!("{}/mcp/{}", srv.base_url, srv.token))
        .header("Accept", "application/json, text/event-stream")
        .header("Origin", "chrome-extension://abcdefghijklmnopabcdefghijklmnop")
        .header("Sec-Fetch-Site", "cross-site")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "initialize",
            "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "Google AI Studio", "version": "1.0.0" } }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(ext_init.status().as_u16(), 200);

    let web_blocked = srv
        .client
        .post(format!("{}/mcp/{}", srv.base_url, srv.token))
        .header("Origin", "https://evil.example")
        .header("Sec-Fetch-Site", "cross-site")
        .json(&json!({ "jsonrpc": "2.0", "id": 100, "method": "tools/list", "params": {} }))
        .send()
        .await
        .unwrap();
    assert_eq!(web_blocked.status().as_u16(), 403);

    let admin_blocked = srv
        .client
        .post(format!("{}/api/shutdown", srv.base_url))
        .header("Origin", "chrome-extension://abcdefghijklmnopabcdefghijklmnop")
        .header("Sec-Fetch-Site", "cross-site")
        .send()
        .await
        .unwrap();
    assert_eq!(admin_blocked.status().as_u16(), 403);
}

#[tokio::test]
async fn multisession_isolation_scene_dashboard_and_shutdown() {
    let srv = TestServer::start("multisession").await;

    let adm_info = srv.admin_info();
    let expected_proj = norm_path_str(&std::fs::canonicalize(&srv.proj.path).unwrap_or_else(|_| srv.proj.path.clone()));
    let got_proj = adm_info["project"]
        .as_str()
        .map(|s| s.replace('\\', "/"))
        .unwrap_or_default();
    assert!(
        got_proj.eq_ignore_ascii_case(&expected_proj)
            || got_proj.ends_with(srv.proj.path.file_name().unwrap().to_str().unwrap()),
        "admin project mismatch: got={got_proj} expected={expected_proj}"
    );
    assert_eq!(adm_info["sandbox"], Value::Bool(false));

    let init_a = srv
        .rpc(
            "initialize",
            json!({ "protocolVersion": "2025-03-26", "clientInfo": { "name": "ClientA" } }),
            None,
        )
        .await;
    let init_b = srv
        .rpc(
            "initialize",
            json!({ "protocolVersion": "2025-03-26", "clientInfo": { "name": "ClientB" } }),
            None,
        )
        .await;
    let sa = init_a.session_id.expect("missing session A");
    let sb = init_b.session_id.expect("missing session B");
    assert_ne!(sa, sb, "distinct session IDs required");

    let tools = srv.rpc("tools/list", json!({}), Some(&sa)).await;
    let batch_read = tools.body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "batch_read")
        .expect("batch_read missing");
    assert_eq!(batch_read["annotations"]["idempotentHint"], Value::Bool(true));

    let (_, _) = tokio::join!(
        srv.call_tool("write_file", json!({ "path": "fromA.txt", "content": "alpha" }), Some(&sa)),
        srv.call_tool("write_file", json!({ "path": "fromB.txt", "content": "beta" }), Some(&sb)),
    );

    let adm = srv.admin_secret();
    let sc_a: Value = srv
        .client
        .get(format!("{}/api/scene?depuis=0&session={sa}", srv.base_url))
        .header("X-Easy-Mcp-Admin", &adm)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let sc_b: Value = srv
        .client
        .get(format!("{}/api/scene?depuis=0&session={sb}", srv.base_url))
        .header("X-Easy-Mcp-Admin", &adm)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let sc_all: Value = srv
        .client
        .get(format!("{}/api/scene?depuis=0", srv.base_url))
        .header("X-Easy-Mcp-Admin", &adm)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let ev_a = sc_a["evenements"].as_array().unwrap();
    assert!(
        ev_a.iter().all(|e| e["sessionId"] == sa)
            && ev_a.iter().any(|e| e["chemin"] == "fromA.txt" && e["changeId"].as_i64().unwrap_or(0) > 0),
        "scene A invalid: {ev_a:?}"
    );
    let ev_b = sc_b["evenements"].as_array().unwrap();
    assert!(
        ev_b.iter().all(|e| e["sessionId"] == sb)
            && ev_b.iter().any(|e| e["chemin"] == "fromB.txt"),
        "scene B invalid: {ev_b:?}"
    );
    let ev_all = sc_all["evenements"].as_array().unwrap();
    assert!(
        ev_all.iter().any(|e| e["chemin"] == "fromA.txt")
            && ev_all.iter().any(|e| e["chemin"] == "fromB.txt"),
        "unfiltered scene missing events"
    );

    let dash_a: Value = srv
        .client
        .get(format!("{}/api/dashboard?session={sa}", srv.base_url))
        .header("X-Easy-Mcp-Admin", &adm)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let sessions = dash_a["sessions"].as_array().unwrap();
    assert!(
        sessions.len() >= 2
            && sessions.iter().any(|s| s["client"] == "ClientA")
            && sessions.iter().any(|s| s["client"] == "ClientB"),
        "dashboard sessions invalid: {sessions:?}"
    );
    assert!(
        dash_a["recentCalls"].as_array().unwrap().iter().all(|c| c["sessionId"] == sa)
            && dash_a["changes"].as_array().unwrap().iter().all(|c| c["sessionId"] == sa),
        "dashboard filtering failed: {dash_a}"
    );

    let shut: Value = srv
        .client
        .post(format!("{}/api/shutdown", srv.base_url))
        .header("X-Easy-Mcp-Admin", &adm)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(shut["success"], Value::Bool(true));
}
