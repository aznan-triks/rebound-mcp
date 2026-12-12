//! E2E tests migrated from `test-rust.js` sections 1b & 4:
//! - Public MCP server icons (`/favicon.ico`, `/icon.png`, relative `/mcp/.../icon`,
//!   tunneled `/` discovery stub, `serverInfo.icons`, project `favicon.png` & `desktop.ini` override)
//! - Multi-agent concurrency stress (4 workers editing distinct lines of the same file simultaneously,
//!   monotonic history IDs, scene isolation, distinct chats for same client + `request_access`,
//!   and `/api/scene-capture` path traversal rejection)

mod common;

use std::collections::BTreeSet;
use std::fs;

use regex::Regex;
use serde_json::{json, Value};

use common::{ServerOptions, TempDir, TestServer};

#[tokio::test]
async fn public_icons_and_project_overrides() {
    let proj = TempDir::new("easymcp-icons");
    proj.write("hello.txt", "hello\n");
    let srv = TestServer::start_with("icons", proj, ServerOptions::default()).await;

    let init1 = srv
        .rpc(
            "initialize",
            json!({ "protocolVersion": "2025-11-25", "clientInfo": { "name": "AgentIcon1" } }),
            None,
        )
        .await;
    assert_eq!(init1.status, 200);
    let init_icons = init1.body["result"]["serverInfo"]["icons"]
        .as_array()
        .expect("missing serverInfo.icons");
    assert!(
        init_icons.iter().any(|ic| {
            ic["src"]
                .as_str()
                .is_some_and(|s| s.starts_with("data:image/png;base64,"))
        }),
        "default serverInfo.icons missing PNG data URI: {init_icons:?}"
    );

    let default_ico = srv
        .client
        .get(format!("{}/favicon.ico", srv.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(default_ico.status().as_u16(), 200);
    assert!(default_ico
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .contains("image/x-icon"));
    assert!(default_ico.bytes().await.unwrap().len() > 100);

    let default_png = srv
        .client
        .get(format!("{}/icon.png", srv.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(default_png.status().as_u16(), 200);
    assert!(default_png
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .contains("image/png"));
    let png_bytes = default_png.bytes().await.unwrap();
    assert_eq!(&png_bytes[..4], &[0x89, 0x50, 0x4e, 0x47]);

    assert_eq!(
        srv.client
            .get(format!("{}/mcp/favicon.ico", srv.base_url))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        200
    );
    let rel_tok_png = srv
        .client
        .get(format!("{}/mcp/{}/icon.png", srv.base_url, srv.token))
        .send()
        .await
        .unwrap();
    assert_eq!(rel_tok_png.status().as_u16(), 200);
    assert!(rel_tok_png
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .contains("image/png"));

    let tun_root = srv
        .client
        .get(format!("{}/", srv.base_url))
        .header("X-Forwarded-For", "203.0.113.10")
        .send()
        .await
        .unwrap();
    assert_eq!(tun_root.status().as_u16(), 200);
    assert!(tun_root
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .contains("text/html"));
    assert!(tun_root.text().await.unwrap().contains("rel=\"icon\""));

    // Project favicon.png override
    let custom_png = b"\x89PNG\r\n\x1a\ncustom-project-icon";
    fs::write(srv.proj.path.join("favicon.png"), custom_png).unwrap();
    let proj_fav = srv
        .client
        .get(format!("{}/favicon.ico", srv.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(proj_fav.status().as_u16(), 200);
    assert_eq!(proj_fav.bytes().await.unwrap().as_ref(), custom_png);

    // Windows desktop.ini SVG override
    let custom_svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\"></svg>";
    fs::write(srv.proj.path.join("folder-icon.svg"), custom_svg).unwrap();
    fs::write(
        srv.proj.path.join("desktop.ini"),
        "[.ShellClassInfo]\r\nIconResource=folder-icon.svg,0\r\n",
    )
    .unwrap();
    let ini_fav = srv
        .client
        .get(format!("{}/favicon.ico", srv.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(ini_fav.status().as_u16(), 200);
    assert!(ini_fav
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .contains("image/svg+xml"));
    assert_eq!(ini_fav.bytes().await.unwrap().as_ref(), custom_svg);

    let init_svg = srv
        .rpc(
            "initialize",
            json!({ "protocolVersion": "2025-11-25", "clientInfo": { "name": "AgentIcon2" } }),
            None,
        )
        .await;
    let svg_icons = init_svg.body["result"]["serverInfo"]["icons"]
        .as_array()
        .unwrap();
    assert!(svg_icons.iter().any(|ic| {
        ic["src"]
            .as_str()
            .is_some_and(|s| s.starts_with("data:image/svg+xml;base64,"))
    }));
}

#[tokio::test]
async fn multi_agent_concurrent_edits_chats_and_scene_capture() {
    let proj = TempDir::new("easymcp-stress");
    proj.write("hello.txt", "hello\n");
    proj.write("shared.txt", "line1: A\nline2: B\nline3: C\nline4: D\n");
    let srv = TestServer::start_with("stress", proj, ServerOptions::default()).await;

    // 4 concurrent workers
    let (a1, a2, a3, a4) = tokio::join!(
        srv.rpc("initialize", json!({ "protocolVersion": "2025-06-18", "clientInfo": { "name": "Worker-1" } }), None),
        srv.rpc("initialize", json!({ "protocolVersion": "2025-06-18", "clientInfo": { "name": "Worker-2" } }), None),
        srv.rpc("initialize", json!({ "protocolVersion": "2025-06-18", "clientInfo": { "name": "Worker-3" } }), None),
        srv.rpc("initialize", json!({ "protocolVersion": "2025-06-18", "clientInfo": { "name": "Worker-4" } }), None),
    );
    let sids = [
        a1.session_id.unwrap(),
        a2.session_id.unwrap(),
        a3.session_id.unwrap(),
        a4.session_id.unwrap(),
    ];
    let uniq_sids: BTreeSet<&str> = sids.iter().map(|s| s.as_str()).collect();
    assert_eq!(uniq_sids.len(), 4, "expected 4 distinct worker session IDs");

    let _ = tokio::join!(
        srv.call_tool("edit_file", json!({ "path": "shared.txt", "old_text": "line1: A", "new_text": "line1: A-edited" }), Some(&sids[0])),
        srv.call_tool("edit_file", json!({ "path": "shared.txt", "old_text": "line2: B", "new_text": "line2: B-edited" }), Some(&sids[1])),
        srv.call_tool("edit_file", json!({ "path": "shared.txt", "old_text": "line3: C", "new_text": "line3: C-edited" }), Some(&sids[2])),
        srv.call_tool("edit_file", json!({ "path": "shared.txt", "old_text": "line4: D", "new_text": "line4: D-edited" }), Some(&sids[3])),
        srv.call_tool("write_file", json!({ "path": "w0.txt", "content": "0" }), Some(&sids[0])),
        srv.call_tool("write_file", json!({ "path": "w1.txt", "content": "1" }), Some(&sids[1])),
        srv.call_tool("write_file", json!({ "path": "w2.txt", "content": "2" }), Some(&sids[2])),
        srv.call_tool("write_file", json!({ "path": "w3.txt", "content": "3" }), Some(&sids[3])),
    );

    let shared_after = srv.proj.read("shared.txt");
    assert!(
        shared_after.contains("line1: A-edited")
            && shared_after.contains("line2: B-edited")
            && shared_after.contains("line3: C-edited")
            && shared_after.contains("line4: D-edited"),
        "lost concurrent update in shared.txt:\n{shared_after}"
    );

    let changes = srv
        .call_tool("list_changes", json!({ "limit": 50 }), Some(&sids[0]))
        .await;
    let id_re = Regex::new(r"(?m)^#(\d+)").unwrap();
    let ids: Vec<u64> = id_re
        .captures_iter(&changes)
        .map(|c| c[1].parse::<u64>().unwrap())
        .collect();
    let uniq_ids: BTreeSet<u64> = ids.iter().copied().collect();
    assert_eq!(ids.len(), 8, "expected 8 recorded changes: {ids:?}");
    assert_eq!(uniq_ids.len(), 8, "history IDs must be unique: {ids:?}");

    // Scene isolation for Worker-1
    let adm = srv.admin_secret();
    let sc_w0: Value = srv
        .client
        .get(format!("{}/api/scene?depuis=0&session={}", srv.base_url, sids[0]))
        .header("X-Easy-Mcp-Admin", &adm)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let w0_ev = sc_w0["evenements"].as_array().unwrap();
    assert!(
        w0_ev.len() >= 2 && w0_ev.iter().all(|e| e["sessionId"] == sids[0]),
        "Worker-1 scene events not isolated: {w0_ev:?}"
    );

    // Distinct chats for same client name + plan_manage + set_session_title + request_access
    let chat_a = srv
        .rpc(
            "initialize",
            json!({ "protocolVersion": "2025-03-26", "clientInfo": { "name": "Gemini Web" } }),
            None,
        )
        .await
        .session_id
        .unwrap();
    let chat_b = srv
        .rpc(
            "initialize",
            json!({ "protocolVersion": "2025-03-26", "clientInfo": { "name": "Gemini Web" } }),
            None,
        )
        .await
        .session_id
        .unwrap();

    let _ = srv
        .call_tool(
            "plan_manage",
            json!({ "action": "set", "goal": "Chat A goal", "steps": [{ "title": "Step 1" }] }),
            Some(&chat_a),
        )
        .await;
    let _ = srv
        .call_tool(
            "set_session_title",
            json!({ "title": "Chat B discussion" }),
            Some(&chat_b),
        )
        .await;
    let _ = srv
        .call_tool("read_file", json!({ "path": "hello.txt" }), Some(&chat_b))
        .await;
    let _ = srv
        .call_tool(
            "request_access",
            json!({ "kind": "read_only_override", "target": "hello.txt", "reason": "test session link" }),
            Some(&chat_b),
        )
        .await;

    let sc_chats: Value = srv
        .client
        .get(format!("{}/api/scene?depuis=0", srv.base_url))
        .header("X-Easy-Mcp-Admin", &adm)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let sessions = sc_chats["sessions"].as_array().unwrap();
    let gem_sessions: Vec<&Value> = sessions
        .iter()
        .filter(|s| s["label"].as_str().unwrap_or("").starts_with("Gemini"))
        .collect();
    let sess_a = gem_sessions.iter().find(|s| s["id"] == chat_a).copied().expect("chatA missing");
    let sess_b = gem_sessions.iter().find(|s| s["id"] == chat_b).copied().expect("chatB missing");
    assert_eq!(sess_a["title"], "Chat A goal");
    assert_eq!(sess_b["title"], "Chat B discussion");
    assert!(sess_b["displayName"]
        .as_str()
        .unwrap_or("")
        .contains("Chat B discussion"));

    let req_b = sc_chats["accessRequests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["target"] == "hello.txt")
        .expect("chatB accessRequest missing");
    assert_eq!(req_b["sessionId"], chat_b);
    assert!(req_b["sessionDisplay"]
        .as_str()
        .unwrap_or("")
        .contains("Chat B discussion"));

    let all_ev = sc_chats["evenements"].as_array().unwrap();
    assert!(all_ev
        .iter()
        .any(|e| e["type"] == "meta" && e["zone"] == "plan" && e["outil"] == "plan_manage"));
    assert!(all_ev
        .iter()
        .any(|e| e["type"] == "lu" && e["zone"] == "project" && e["chemin"] == "hello.txt"));

    // Cleanly deny the access request
    let _ = srv
        .client
        .post(format!("{}/api/access-requests/decide", srv.base_url))
        .header("X-Easy-Mcp-Admin", &adm)
        .json(&json!({ "id": req_b["id"], "decision": "deny" }))
        .send()
        .await
        .unwrap();

    // /api/scene-capture rejects path traversal
    let cap_bad = srv
        .client
        .get(format!("{}/api/scene-capture?name=..%2Fsecret.png", srv.base_url))
        .header("X-Easy-Mcp-Admin", &adm)
        .send()
        .await
        .unwrap();
    assert_eq!(cap_bad.status().as_u16(), 404);
}
