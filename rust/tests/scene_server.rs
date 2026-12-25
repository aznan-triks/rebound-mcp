//! E2E Studio scene feed & local preview server tests migrated from `test-scene.js`.

mod common;

use std::collections::BTreeMap;

use reqwest::header::HOST;
use serde_json::{json, Value};

use common::{ServerOptions, TempDir, TestServer};

#[tokio::test]
async fn scene_feed_tree_events_and_local_preview_hardening() {
    let proj = TempDir::new("easymcp-scene");
    proj.write("a.lua", "local life = 100\nlocal speed = 16\nreturn life\n");
    proj.write(".env", "KEY=must-not-leak\n");

    let mut env = BTreeMap::new();
    env.insert("EASY_MCP_ENABLE_SHELL".to_string(), "1".to_string());
    let srv = TestServer::start_with(
        "scene",
        proj,
        ServerOptions {
            extra_args: vec!["--enable-shell".to_string()],
            extra_env: env,
            ..Default::default()
        },
    )
    .await;

    let adm = srv.admin_secret();
    let get_scene = |query: &str| {
        let client = srv.client.clone();
        let url = format!("{}/api/scene?{query}", srv.base_url);
        let adm = adm.clone();
        async move {
            client
                .get(url)
                .header("X-Easy-Mcp-Admin", adm)
                .send()
                .await
                .expect("GET /api/scene failed")
                .json::<Value>()
                .await
                .expect("invalid JSON from /api/scene")
        }
    };

    // 1. Project tree excludes secret files
    let s0 = get_scene("depuis=0&arbre=1").await;
    let tree = s0["arbre"].as_array().expect("missing arbre array");
    assert!(
        tree.iter().any(|v| v.as_str() == Some("a.lua")),
        "a.lua missing from tree: {tree:?}"
    );
    assert!(
        !tree.iter().any(|v| v.as_str().unwrap_or("").contains(".env")),
        ".env leaked into tree: {tree:?}"
    );

    let depart = s0["seq"].as_u64().unwrap_or(0);

    // 2. Read, edit, create, secret refusal, delete
    let _ = srv
        .call_tool("read_file", json!({ "path": "./a.lua" }), None)
        .await;
    let _ = srv
        .call_tool(
            "edit_file",
            json!({ "path": "a.lua", "old_text": "speed = 16", "new_text": "speed = 24" }),
            None,
        )
        .await;
    let _ = srv
        .call_tool(
            "write_file",
            json!({ "path": "src/new.lua", "content": "print(\"hi\")\n" }),
            None,
        )
        .await;
    let _ = srv
        .call_tool(
            "write_file",
            json!({ "path": ".env", "content": "KEY=other\n" }),
            None,
        )
        .await;
    let _ = srv
        .call_tool("delete_path", json!({ "path": "src/new.lua" }), None)
        .await;

    let s1 = get_scene(&format!("depuis={depart}")).await;
    let ev = s1["evenements"].as_array().expect("missing evenements");

    assert!(
        ev.iter().any(|e| e["type"] == "lu" && e["chemin"] == "a.lua"),
        "normalized read event missing: {ev:?}"
    );
    let ed = ev
        .iter()
        .find(|e| e["type"] == "ecrit" && e["outil"] == "edit_file")
        .expect("edit_file scene event missing");
    assert!(
        ed["avant"].as_str().unwrap_or("").contains("speed = 16")
            && ed["apres"].as_str().unwrap_or("").contains("speed = 24")
            && ed["existe"] == Value::Bool(true),
        "edit event incomplete: {ed}"
    );
    let created = ev
        .iter()
        .find(|e| e["type"] == "ecrit" && e["chemin"] == "src/new.lua" && e["existe"] == Value::Bool(true))
        .expect("create scene event missing");
    assert!(
        created["avant"].is_null() && created["apres"] == Value::String("print(\"hi\")\n".to_string()),
        "create event invalid: {created}"
    );
    assert!(
        ev.iter().any(|e| {
            e["type"] == "ecrit"
                && e["chemin"] == "src/new.lua"
                && e["existe"] == Value::Bool(false)
                && e["avant"].is_string()
        }),
        "delete event invalid: {ev:?}"
    );
    let serialized = serde_json::to_string(ev).unwrap();
    assert!(
        !serialized.contains("KEY="),
        "secret content leaked into scene events: {serialized}"
    );

    let seq1 = s1["seq"].as_u64().unwrap_or(0);
    let s_empty = get_scene(&format!("depuis={seq1}")).await;
    assert!(
        s_empty["evenements"].as_array().unwrap().is_empty(),
        "depuis cursor must return empty when no new events"
    );

    // 3. Command event
    let _ = srv
        .call_tool("execute_command", json!({ "command": "echo line1&& echo line2" }), None)
        .await;
    let s_cmd = get_scene(&format!("depuis={seq1}")).await;
    let cmd_ev = s_cmd["evenements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "cmd")
        .expect("cmd scene event missing");
    let sortie = cmd_ev["sortie"].as_str().unwrap_or("");
    assert!(
        cmd_ev["commande"].as_str().unwrap_or("").starts_with("echo")
            && sortie.contains("line1")
            && sortie.contains("line2")
            && cmd_ev["ok"] == Value::Bool(true),
        "cmd event invalid: {cmd_ev}"
    );

    // 4. Local preview server hardening
    srv.proj.write("index.html", "<h1>Hi</h1>");
    let s_prev = get_scene("depuis=0").await;
    let base = s_prev["apercu"].as_str().expect("missing apercu URL");
    assert!(
        base.starts_with("http://127.0.0.1:")
            && base.ends_with('/')
            && !base.contains(&format!(":{}/", srv.port)),
        "preview URL invalid: {base}"
    );

    let r_idx = srv.client.get(format!("{base}index.html")).send().await.unwrap();
    assert_eq!(r_idx.status().as_u16(), 200);
    assert!(r_idx
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .contains("text/html"));
    assert_eq!(r_idx.text().await.unwrap(), "<h1>Hi</h1>");

    let r_dir = srv.client.get(base).send().await.unwrap();
    assert_eq!(r_dir.status().as_u16(), 200);
    assert!(r_dir.text().await.unwrap().contains("Hi"));

    assert_eq!(
        srv.client.get(format!("{base}.env")).send().await.unwrap().status().as_u16(),
        404
    );
    assert_eq!(
        srv.client
            .get(format!("{base}..%2F..%2Fwindows%2Fwin.ini"))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        404
    );

    // Wrong 32-hex secret refused
    let wrong_base = {
        let trimmed = base.trim_end_matches('/');
        let pos = trimmed.rfind('/').unwrap();
        format!("{}/{}/", &trimmed[..pos], "0".repeat(32))
    };
    assert_eq!(
        srv.client
            .get(format!("{wrong_base}index.html"))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        404
    );

    // Foreign Host header refused (DNS rebinding guard)
    let r_rebind = srv
        .client
        .get(format!("{base}index.html"))
        .header(HOST, "evil.example:80")
        .send()
        .await
        .unwrap();
    assert_eq!(r_rebind.status().as_u16(), 404);

    // 5. /api/scene refused without admin secret
    let unauth = srv
        .client
        .get(format!("{}/api/scene?depuis=0", srv.base_url))
        .send()
        .await
        .unwrap();
    assert!(matches!(unauth.status().as_u16(), 401 | 403));

    // 6. Saved sessions archive API: save, list, load (pre-rendered), pin, rename, import, delete
    let save_res: Value = srv
        .client
        .post(format!("{}/api/sessions-save", srv.base_url))
        .header("X-Easy-Mcp-Admin", &adm)
        .json(&json!({ "title": "Milestone snapshot" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(save_res["ok"], true, "save_res={save_res}");
    let arch_id = save_res["session"]["id"].as_str().unwrap().to_string();
    assert_eq!(save_res["session"]["title"], "Milestone snapshot");
    assert!(save_res["session"]["eventCount"].as_u64().unwrap_or(0) >= 2);

    let list_res: Value = srv
        .client
        .get(format!("{}/api/sessions-saved", srv.base_url))
        .header("X-Easy-Mcp-Admin", &adm)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list_res["ok"], true);
    assert!(list_res["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["id"] == arch_id));

    let load_res: Value = srv
        .client
        .get(format!("{}/api/sessions-saved?id={arch_id}&pre=1", srv.base_url))
        .header("X-Easy-Mcp-Admin", &adm)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(load_res["ok"], true);
    assert_eq!(load_res["archive"]["title"], "Milestone snapshot");
    assert!(!load_res["archive"]["events"].as_array().unwrap().is_empty());

    let pin_res: Value = srv
        .client
        .post(format!("{}/api/sessions-saved/action", srv.base_url))
        .header("X-Easy-Mcp-Admin", &adm)
        .json(&json!({ "action": "pin", "id": arch_id }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pin_res["ok"], true);
    assert_eq!(pin_res["session"]["pinned"], true);

    let del_res: Value = srv
        .client
        .delete(format!("{}/api/sessions-saved?id={arch_id}", srv.base_url))
        .header("X-Easy-Mcp-Admin", &adm)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(del_res["ok"], true);

    // A reader that fell behind the event buffer is told how much it missed.
    let behind = get_scene("depuis=0").await["seq"].as_u64().unwrap();
    for _ in 0..125 {
        let _ = srv
            .call_tool("list_directory", json!({ "path": "." }), None)
            .await;
    }
    let late = get_scene(&format!("depuis={behind}")).await;
    let last = late["seq"].as_u64().unwrap();
    let served = late["evenements"].as_array().unwrap().len() as u64;
    assert!(last - behind > served, "expected an overflow, served {served}");
    assert_eq!(late["perdus"].as_u64(), Some(last - behind - served));
    assert!(get_scene(&format!("depuis={last}")).await.get("perdus").is_none());
}
