//! E2E integration tests migrated from `test-rust.js` (harness, access requests,
//! Git worktree isolation, and sandbox CLI modes).

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use serde_json::{json, Value};

use common::{ServerOptions, TempDir, TestServer};

fn run_git(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "core.fsmonitor=false"]) // else a watcher process outlives each test repository
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("failed to execute git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

#[tokio::test]
async fn harness_idempotency_patch_plan_resources_and_access_requests() {
    let proj = TempDir::new("easymcp-harness");
    proj.write("hello.txt", "hello\n");
    proj.write("KANBAN.md", "generated\n");

    let mut env = BTreeMap::new();
    env.insert(
        "EASY_MCP_RULES".to_string(),
        json!({ "readOnlyFiles": ["KANBAN.md"] }).to_string(),
    );
    let srv = TestServer::start_with(
        "harness",
        proj,
        ServerOptions {
            extra_env: env,
            ..Default::default()
        },
    )
    .await;
    let init = srv
        .rpc(
            "initialize",
            json!({ "protocolVersion": "2025-11-25", "clientInfo": { "name": "HarnessBot" } }),
            None,
        )
        .await;
    let sid = init.session_id.expect("missing session id");
    let adm = srv.admin_secret();

    // 1. idempotency_key replay & argument conflict
    let w1 = srv
        .call_tool(
            "write_file",
            json!({ "path": "idem.txt", "content": "v1\n", "idempotency_key": "k-idem-1" }),
            Some(&sid),
        )
        .await;
    let w2 = srv
        .call_tool(
            "write_file",
            json!({ "path": "idem.txt", "content": "v1\n", "idempotency_key": "k-idem-1" }),
            Some(&sid),
        )
        .await;
    let w_conflict = srv
        .call_tool(
            "write_file",
            json!({ "path": "idem.txt", "content": "v2\n", "idempotency_key": "k-idem-1" }),
            Some(&sid),
        )
        .await;
    assert!(w1.contains("Wrote idem.txt"), "w1: {w1}");
    assert!(w2.contains("[idempotent replay: key=k-idem-1]"), "w2: {w2}");
    assert!(
        w_conflict.to_lowercase().contains("already used"),
        "w_conflict: {w_conflict}"
    );
    assert_eq!(srv.proj.read("idem.txt"), "v1\n");

    // 2. get_recent_calls ownership tags
    let recent = srv
        .call_tool("get_recent_calls", json!({ "limit": 10 }), Some(&sid))
        .await;
    assert!(
        recent.contains("write_file")
            && recent.contains("[this session]")
            && recent.contains("Sessions:"),
        "recent: {recent}"
    );

    // 3. apply_patch atomic multi-file edit + create, reverted in one undo_change
    let patch = [
        "--- a/idem.txt",
        "+++ b/idem.txt",
        "@@ -1,1 +1,2 @@",
        " v1",
        "+v2-patched",
        "--- /dev/null",
        "+++ b/patched-new.txt",
        "@@ -0,0 +1,2 @@",
        "+alpha",
        "+beta",
    ]
    .join("\n");
    let r_patch = srv
        .call_tool("apply_patch", json!({ "patch": patch }), Some(&sid))
        .await;
    assert!(
        r_patch.contains("Patched idem.txt")
            && r_patch.contains("Patched patched-new.txt")
            && srv.proj.read("idem.txt").contains("v2-patched")
            && srv.proj.read("patched-new.txt").contains("beta"),
        "apply_patch failed: {r_patch}"
    );
    let _ = srv.call_tool("undo_change", json!({}), Some(&sid)).await;
    assert_eq!(srv.proj.read("idem.txt"), "v1\n");
    assert!(!srv.proj.exists("patched-new.txt"));

    // 4. plan_manage + resources/list + resources/read
    let p_set = srv
        .call_tool(
            "plan_manage",
            json!({
                "action": "set",
                "goal": "Harness test",
                "steps": [{ "id": "1", "title": "Step one" }, { "id": "2", "title": "Step two" }]
            }),
            Some(&sid),
        )
        .await;
    let p_upd = srv
        .call_tool(
            "plan_manage",
            json!({ "action": "update", "step_id": "1", "status": "done", "note": "ok" }),
            Some(&sid),
        )
        .await;
    assert!(p_set.contains("Harness test") && p_upd.contains("[x] 1: Step one"));

    let res_list = srv.rpc("resources/list", json!({}), Some(&sid)).await;
    assert!(res_list.body["result"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["uri"] == "rebound://session/plan"));
    let res_read = srv
        .rpc(
            "resources/read",
            json!({ "uri": "rebound://session/plan" }),
            Some(&sid),
        )
        .await;
    let plan_txt = res_read.body["result"]["contents"][0]["text"]
        .as_str()
        .unwrap_or("");
    assert!(plan_txt.contains("Progress: 1/2 done"), "plan resource: {plan_txt}");

    // 5. tools/list stability across readOnly toggle + interact_job blocked when shell is off
    let tl_before = serde_json::to_string(&srv.rpc("tools/list", json!({}), Some(&sid)).await.body["result"]["tools"]).unwrap();
    let _ = srv
        .client
        .post(format!("{}/api/settings", srv.base_url))
        .header("X-Easy-Mcp-Admin", &adm)
        .json(&json!({ "readOnly": true }))
        .send()
        .await
        .unwrap();
    let tl_ro = serde_json::to_string(&srv.rpc("tools/list", json!({}), Some(&sid)).await.body["result"]["tools"]).unwrap();
    let _ = srv
        .client
        .post(format!("{}/api/settings", srv.base_url))
        .header("X-Easy-Mcp-Admin", &adm)
        .json(&json!({ "readOnly": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(tl_before, tl_ro, "tools/list must stay byte-identical across readOnly toggle");

    assert!(srv
        .call_tool("interact_job", json!({ "id": "job-1", "input": "hi\n" }), Some(&sid))
        .await
        .contains("Shell is off"));

    // 6. request_access dedup, session folder approval, read_only_override, autoApproveRequests safe/session
    let sess_dir = TempDir::new("easymcp-sessdir");
    sess_dir.write("ok.txt", "session-folder-ok");
    let req1: Value = serde_json::from_str(
        &srv.call_tool(
            "request_access",
            json!({ "kind": "folder", "target": sess_dir.path.to_string_lossy(), "reason": "read ref" }),
            Some(&sid),
        )
        .await,
    )
    .unwrap();
    let req2: Value = serde_json::from_str(
        &srv.call_tool(
            "request_access",
            json!({ "kind": "folder", "target": sess_dir.path.to_string_lossy(), "reason": "dup" }),
            Some(&sid),
        )
        .await,
    )
    .unwrap();
    assert_eq!(req1["requestId"], req2["requestId"]);

    let _ = srv
        .client
        .post(format!("{}/api/access-requests/decide", srv.base_url))
        .header("X-Easy-Mcp-Admin", &adm)
        .json(&json!({ "id": req1["requestId"], "decision": "session" }))
        .send()
        .await
        .unwrap();
    let at_list = srv.call_tool("list_directory", json!({ "path": "@" }), Some(&sid)).await;
    let alias = at_list
        .lines()
        .find_map(|l| {
            let start = l.find('@')?;
            let rest = &l[start + 1..];
            let end = rest.find('/')?;
            Some(rest[..end].to_string())
        })
        .expect("approved folder alias missing from @ listing");
    let sess_rd = srv
        .call_tool("read_file", json!({ "path": format!("@{alias}/ok.txt") }), Some(&sid))
        .await;
    assert!(sess_rd.contains("session-folder-ok"), "sess_rd: {sess_rd}");

    let req_ro: Value = serde_json::from_str(
        &srv.call_tool(
            "request_access",
            json!({ "kind": "read_only_override", "target": "KANBAN.md", "reason": "update" }),
            Some(&sid),
        )
        .await,
    )
    .unwrap();
    let _ = srv
        .client
        .post(format!("{}/api/access-requests/decide", srv.base_url))
        .header("X-Easy-Mcp-Admin", &adm)
        .json(&json!({ "id": req_ro["requestId"], "decision": "session" }))
        .send()
        .await
        .unwrap();
    let w_kanban = srv
        .call_tool(
            "write_file",
            json!({ "path": "KANBAN.md", "content": "updated-kanban\n" }),
            Some(&sid),
        )
        .await;
    assert!(w_kanban.contains("Wrote KANBAN.md"), "w_kanban: {w_kanban}");

    // Smart autoApproveRequests: safe vs session
    let auto_dir = TempDir::new("easymcp-autodir");
    let pending_rd: Value = serde_json::from_str(
        &srv.call_tool(
            "request_access",
            json!({ "kind": "ext_tool", "target": "demo/list_items", "reason": "inspect" }),
            Some(&sid),
        )
        .await,
    )
    .unwrap();
    let pending_wr: Value = serde_json::from_str(
        &srv.call_tool(
            "request_access",
            json!({ "kind": "ext_tool", "target": "demo/delete_item", "reason": "delete" }),
            Some(&sid),
        )
        .await,
    )
    .unwrap();

    let safe_res: Value = srv
        .client
        .post(format!("{}/api/settings", srv.base_url))
        .header("X-Easy-Mcp-Admin", &adm)
        .json(&json!({ "autoApproveRequests": "safe", "persist": false }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(safe_res["autoApproveRequests"], "safe");
    assert_eq!(safe_res["autoApprovedPending"], 1);

    let chk_rd: Value = serde_json::from_str(
        &srv.call_tool("check_access_request", json!({ "id": pending_rd["requestId"] }), Some(&sid))
            .await,
    )
    .unwrap();
    let chk_wr: Value = serde_json::from_str(
        &srv.call_tool("check_access_request", json!({ "id": pending_wr["requestId"] }), Some(&sid))
            .await,
    )
    .unwrap();
    assert_eq!(chk_rd["status"], "approved_session");
    assert_eq!(chk_wr["status"], "pending");

    let auto_folder: Value = serde_json::from_str(
        &srv.call_tool(
            "request_access",
            json!({ "kind": "folder", "target": auto_dir.path.to_string_lossy(), "reason": "ref" }),
            Some(&sid),
        )
        .await,
    )
    .unwrap();
    assert_eq!(auto_folder["status"], "approved_session");
    assert_eq!(auto_folder["autoApproved"], Value::Bool(true));

    let _ = srv
        .client
        .post(format!("{}/api/settings", srv.base_url))
        .header("X-Easy-Mcp-Admin", &adm)
        .json(&json!({ "autoApproveRequests": "session", "persist": false }))
        .send()
        .await
        .unwrap();
    let chk_wr_sess: Value = serde_json::from_str(
        &srv.call_tool("check_access_request", json!({ "id": pending_wr["requestId"] }), Some(&sid))
            .await,
    )
    .unwrap();
    assert_eq!(chk_wr_sess["status"], "approved_session");
}

#[tokio::test]
async fn git_worktree_isolation_parallel_sessions() {
    let proj = TempDir::new("easymcp-wt");
    proj.write("code.txt", "main-version\n");
    run_git(&proj.path, &["init", "-q"]);
    run_git(&proj.path, &["config", "user.name", "Test"]);
    run_git(&proj.path, &["config", "user.email", "test@example.com"]);
    run_git(&proj.path, &["add", "."]);
    run_git(&proj.path, &["commit", "-q", "-m", "init"]);

    let srv = TestServer::start_with(
        "wt",
        proj,
        ServerOptions {
            extra_args: vec!["--worktree-isolation".to_string()],
            ..Default::default()
        },
    )
    .await;

    let sa = srv
        .rpc(
            "initialize",
            json!({ "protocolVersion": "2025-11-25", "clientInfo": { "name": "AgentA" } }),
            None,
        )
        .await
        .session_id
        .unwrap();
    let sb = srv
        .rpc(
            "initialize",
            json!({ "protocolVersion": "2025-11-25", "clientInfo": { "name": "AgentB" } }),
            None,
        )
        .await
        .session_id
        .unwrap();
    let sc = srv
        .rpc(
            "initialize",
            json!({ "protocolVersion": "2025-11-25", "clientInfo": { "name": "AgentClean" } }),
            None,
        )
        .await
        .session_id
        .unwrap();

    let _ = srv
        .call_tool(
            "edit_file",
            json!({ "path": "code.txt", "old_text": "main-version", "new_text": "from-A" }),
            Some(&sa),
        )
        .await;
    let _ = srv
        .call_tool("git_commit", json!({ "message": "session A work" }), Some(&sa))
        .await;
    let _ = srv
        .call_tool(
            "edit_file",
            json!({ "path": "code.txt", "old_text": "main-version", "new_text": "from-B" }),
            Some(&sb),
        )
        .await;

    let read_a = srv.call_tool("read_file", json!({ "path": "code.txt" }), Some(&sa)).await;
    let read_b = srv.call_tool("read_file", json!({ "path": "code.txt" }), Some(&sb)).await;
    let read_c = srv.call_tool("read_file", json!({ "path": "code.txt" }), Some(&sc)).await;
    let cur_a = srv.call_tool("get_current_project", json!({}), Some(&sa)).await;

    assert_eq!(srv.proj.read("code.txt").trim(), "main-version");
    assert!(read_a.contains("from-A"));
    assert!(read_b.contains("from-B"));
    assert!(read_c.contains("main-version"));
    assert!(cur_a.contains("Session worktree: rebound/session-"), "cur_a: {cur_a}");

    let adm = srv.admin_secret();
    let wt_list: Value = srv
        .client
        .get(format!("{}/api/worktrees", srv.base_url))
        .header("X-Easy-Mcp-Admin", &adm)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(wt_list["enabled"], Value::Bool(true));
    assert_eq!(wt_list["worktrees"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn sandbox_bwrap_and_wsl_cli_modes() {
    // 1. Native Linux bubblewrap CLI mode (--sandbox-bwrap --sandbox-net none)
    let srv_bwrap = TestServer::start_with(
        "bwrap",
        TempDir::new("easymcp-bwrap"),
        ServerOptions {
            extra_args: vec![
                "--sandbox-bwrap".to_string(),
                "--sandbox-net".to_string(),
                "none".to_string(),
            ],
            ..Default::default()
        },
    )
    .await;
    let adm_b = srv_bwrap.admin_secret();
    let dash_b: Value = srv_bwrap
        .client
        .get(format!("{}/api/dashboard", srv_bwrap.base_url))
        .header("X-Easy-Mcp-Admin", &adm_b)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dash_b["sandbox"], Value::Bool(true));
    assert_eq!(dash_b["sandboxEngine"], "bwrap");
    assert_eq!(dash_b["disableShell"], Value::Bool(false));

    let sb = srv_bwrap
        .rpc(
            "initialize",
            json!({ "protocolVersion": "2025-11-25", "clientInfo": { "name": "BwrapTest" } }),
            None,
        )
        .await
        .session_id
        .unwrap();
    let tl_b = serde_json::to_string(&srv_bwrap.rpc("tools/list", json!({}), Some(&sb)).await.body).unwrap();
    assert!(!tl_b.contains("\"fetch_url\""));
    let ov_b = srv_bwrap
        .rpc(
            "resources/read",
            json!({ "uri": "rebound://project/overview" }),
            Some(&sb),
        )
        .await;
    assert!(ov_b.body["result"]["contents"][0]["text"]
        .as_str()
        .unwrap_or("")
        .contains("Sandbox: bwrap:linux (net=none)"));

    // 2. WSL bubblewrap CLI mode (--sandbox-wsl fake-bwrap --sandbox-wsl-net none)
    let srv_wsl = TestServer::start_with(
        "wsl",
        TempDir::new("easymcp-wsl"),
        ServerOptions {
            extra_args: vec![
                "--sandbox-wsl".to_string(),
                "fake-bwrap".to_string(),
                "--sandbox-wsl-net".to_string(),
                "none".to_string(),
            ],
            ..Default::default()
        },
    )
    .await;
    let adm_w = srv_wsl.admin_secret();
    let dash_w: Value = srv_wsl
        .client
        .get(format!("{}/api/dashboard", srv_wsl.base_url))
        .header("X-Easy-Mcp-Admin", &adm_w)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dash_w["sandbox"], Value::Bool(true));
    assert_eq!(dash_w["sandboxEngine"], "wsl-bwrap");
    assert_eq!(dash_w["disableShell"], Value::Bool(false));

    let sw = srv_wsl
        .rpc(
            "initialize",
            json!({ "protocolVersion": "2025-11-25", "clientInfo": { "name": "WslTest" } }),
            None,
        )
        .await
        .session_id
        .unwrap();
    let tl_w = serde_json::to_string(&srv_wsl.rpc("tools/list", json!({}), Some(&sw)).await.body).unwrap();
    assert!(!tl_w.contains("\"fetch_url\""));
    let ov_w = srv_wsl
        .rpc(
            "resources/read",
            json!({ "uri": "rebound://project/overview" }),
            Some(&sw),
        )
        .await;
    assert!(ov_w.body["result"]["contents"][0]["text"]
        .as_str()
        .unwrap_or("")
        .contains("Sandbox: wsl-bwrap:fake-bwrap (net=none)"));
}
