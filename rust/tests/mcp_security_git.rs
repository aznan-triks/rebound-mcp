//! E2E integration tests migrated from:
//! - `test-durci.js` (security hardening, rules, skills, per-project config, hooks)
//! - `test-git-lecture.js` (read-only lent folders `@name`, host git, dangerous git config, sandbox fallback)
//! - `test-correctifs.js` (time budget, deduplicated find_files, subfolder git, hooksPath, batch_read, trustMode)
//! - `test-multi.js` (concurrent multi-project instances & clean relaunch)

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use reqwest::Method;
use serde_json::{json, Value};

use common::{norm_path_str, ServerOptions, TempDir, TestServer};

fn run_git(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "core.fsmonitor=false"]) // else a watcher process outlives each test repository
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("failed to execute git");
    assert!(
        out.status.success(),
        "git {:?} failed in {}:\nstdout: {}\nstderr: {}",
        args,
        cwd.display(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn create_dir_link(target: &Path, link: &Path) {
    #[cfg(windows)]
    {
        let status = Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &link.to_string_lossy(),
                &target.to_string_lossy(),
            ])
            .status()
            .expect("failed to run mklink /J");
        assert!(status.success(), "mklink /J failed");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).expect("failed to create symlink");
    }
}

fn write_pretool_hook_script(dir: &Path) -> String {
    #[cfg(windows)]
    {
        let p = dir.join("hook.ps1");
        fs::write(
            &p,
            r#"$raw = [Console]::In.ReadToEnd()
$j = $raw | ConvertFrom-Json
$fp = if ($j.tool_input -and $j.tool_input.file_path) { [string]$j.tool_input.file_path } else { "" }
$cmd = if ($j.tool_input -and $j.tool_input.command) { [string]$j.tool_input.command } else { "" }
$neuf = @([string]$j.tool_input.content, [string]$j.tool_input.new_string) -join "`n"
if ($fp -like "*hook-deny.txt*" -or $cmd -like "*hook-denied-cmd*" -or $neuf -like "*hook-denied-text*") {
  Write-Output '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"hook denied"}}'
} elseif ($j.tool_name -eq "Read") {
  Write-Output '{"hookSpecificOutput":{"hookEventName":"PreToolUse","additionalContext":"hook ctx"}}'
}
"#,
        )
        .expect("failed to write hook.ps1");
        format!("powershell -NoProfile -ExecutionPolicy Bypass -File \"{}\"", p.display())
    }
    #[cfg(unix)]
    {
        let p = dir.join("hook.sh");
        fs::write(
            &p,
            r#"#!/bin/sh
INPUT=$(cat)
if printf '%s' "$INPUT" | grep -Eq 'hook-deny\.txt|hook-denied-cmd|"(content|new_string)":"[^"]*hook-denied-text'; then
  printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"hook denied"}}\n'
elif printf '%s' "$INPUT" | grep -q '"tool_name":"Read"'; then
  printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","additionalContext":"hook ctx"}}\n'
fi
"#,
        )
        .expect("failed to write hook.sh");
        format!("sh \"{}\"", p.display())
    }
}

/// A guard that reads the text being written must see it from every write tool, under Claude Code's own field names.
#[tokio::test]
async fn pretool_hook_sees_the_text_of_every_write() {
    let proj = TempDir::new("easymcp-hook-texte");
    proj.write("a.txt", "one\ntwo\n");
    let mut env = BTreeMap::new();
    env.insert(
        "EASY_MCP_RULES".to_string(),
        json!({ "preToolHook": write_pretool_hook_script(&proj.path) }).to_string(),
    );
    let root = proj.path.clone();
    let srv = TestServer::start_with("hook-texte", proj, ServerOptions { extra_env: env, ..Default::default() }).await;

    let patch = "--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n one\n-two\n+hook-denied-text\n";
    let creation = "--- /dev/null\n+++ b/neuf.txt\n@@ -0,0 +1 @@\n+hook-denied-text\n";
    for (tool, args) in [
        ("write_file", json!({ "path": "neuf.txt", "content": "x hook-denied-text\n" })),
        ("write_files", json!({ "files": [{ "path": "ok.txt", "content": "x" }, { "path": "neuf.txt", "content": "hook-denied-text" }] })),
        ("edit_file", json!({ "path": "a.txt", "old_text": "two", "new_text": "hook-denied-text" })),
        ("edit_file", json!({ "path": "a.txt", "edits": [{ "old_text": "one", "new_text": "1" }, { "old_text": "two", "new_text": "hook-denied-text" }] })),
        ("apply_patch", json!({ "patch": patch })),
        ("apply_patch", json!({ "patch": creation })),
    ] {
        let out = srv.call_tool(tool, args.clone(), None).await;
        assert!(out.contains("hook denied"), "{tool} {args}: {out}");
    }
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "one\ntwo\n");
    assert!(!root.join("neuf.txt").exists() && !root.join("ok.txt").exists());

    // Taking the text out is not writing it, and a long text reaches the guard whole.
    let long = format!("{}\nhook-denied-text\n", "ligne\n".repeat(60_000));
    assert!(srv.call_tool("write_file", json!({ "path": "neuf.txt", "content": long }), None).await.contains("hook denied"));
    fs::write(root.join("a.txt"), "hook-denied-text\n").unwrap();
    let out = srv.call_tool("edit_file", json!({ "path": "a.txt", "old_text": "hook-denied-text", "new_text": "clean" }), None).await;
    assert!(out.contains("Edited a.txt"), "{out}");
}

#[tokio::test]
async fn security_hardening_rules_skills_and_per_project_config() {
    let proj = TempDir::new("easymcp-durci");
    fs::create_dir_all(proj.path.join(".git")).unwrap();
    proj.write("hello.txt", "hello");
    proj.write(".env", "SECRET=1\n");
    proj.write(".env.example", "EXAMPLE=1\n");
    proj.write("KANBAN.md", "generated\n");
    proj.write("private-vault/note.txt", "hidden\n");
    proj.write("hook-deny.txt", "nope");
    proj.write(
        "registre.json",
        &json!({
            "outils": [
                { "nom": "OutilCite", "type": "script", "sert_a": "x", "quand": "y", "mots": "z", "appel": "a" },
                { "nom": "CarnetCite", "type": "carnet", "sert_a": "x", "quand": "y", "appel": "a" },
                { "nom": "OutilInterne", "type": "script", "sert_a": "x", "quand": "y", "appel": "a" }
            ]
        })
        .to_string(),
    );

    let mut env = BTreeMap::new();
    env.insert(
        "EASY_MCP_REGISTRE".to_string(),
        proj.path.join("registre.json").to_string_lossy().to_string(),
    );
    let srv = TestServer::start_with(
        "durci-1",
        proj,
        ServerOptions {
            extra_env: env,
            ..Default::default()
        },
    )
    .await;

    // 1. OAuth bypass closed & RFC 9728 /.well-known/* with CORS
    let reg = srv
        .client
        .post(format!("{}/oauth/register", srv.base_url))
        .json(&json!({ "redirect_uris": ["https://x.example/cb"], "token_endpoint_auth_method": "none" }))
        .send()
        .await
        .unwrap();
    assert_eq!(reg.status().as_u16(), 401);

    let wk_res = srv
        .client
        .get(format!("{}/.well-known/oauth-protected-resource", srv.base_url))
        .send()
        .await
        .unwrap();
    let wk_auth = srv
        .client
        .get(format!("{}/.well-known/oauth-authorization-server", srv.base_url))
        .send()
        .await
        .unwrap();
    let wk_opt = srv
        .client
        .request(
            Method::OPTIONS,
            format!("{}/.well-known/oauth-protected-resource", srv.base_url),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(wk_res.status().as_u16(), 404);
    assert_eq!(
        wk_res.headers().get("access-control-allow-origin").and_then(|v| v.to_str().ok()),
        Some("*")
    );
    assert_eq!(wk_auth.status().as_u16(), 404);
    assert_eq!(
        wk_auth.headers().get("access-control-allow-origin").and_then(|v| v.to_str().ok()),
        Some("*")
    );
    assert_eq!(wk_opt.status().as_u16(), 204);
    assert_eq!(
        wk_opt.headers().get("access-control-allow-origin").and_then(|v| v.to_str().ok()),
        Some("*")
    );

    // 2. Auth, HEAD, initialize, tools/list, read_file
    let bad_tok = "b".repeat(48);
    assert_eq!(
        srv.rpc_full("initialize", json!({}), None, Some(&bad_tok), &[])
            .await
            .status,
        401
    );
    assert_eq!(
        srv.client
            .request(Method::HEAD, format!("{}/mcp/{}", srv.base_url, srv.token))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        200
    );
    let init = srv
        .rpc(
            "initialize",
            json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } }),
            None,
        )
        .await;
    assert_eq!(init.status, 200);
    let sid = init.session_id.clone();

    let tl = srv.rpc("tools/list", json!({}), sid.as_deref()).await;
    assert!(!tl.body["result"]["tools"].as_array().unwrap().is_empty());
    assert!(srv
        .call_tool("read_file", json!({ "path": "hello.txt" }), sid.as_deref())
        .await
        .contains("hello"));

    // 3. Jail, .git internals, ADS stream, normal write
    assert!(srv
        .call_tool("read_file", json!({ "path": "../x" }), sid.as_deref())
        .await
        .contains("escapes"));
    for blocked in [".GIT/CONFIG", ".git/commondir", ".gitattributes"] {
        let r = srv
            .call_tool(
                "write_file",
                json!({ "path": blocked, "content": "x" }),
                sid.as_deref(),
            )
            .await;
        assert!(
            r.to_lowercase().contains("blocked"),
            "{blocked} must be blocked: {r}"
        );
    }
    let ads = srv
        .call_tool(
            "write_file",
            json!({ "path": "hello.txt::$DATA", "content": "x" }),
            sid.as_deref(),
        )
        .await;
    assert!(
        ads.to_lowercase().contains("not allowed") || ads.to_lowercase().contains("blocked"),
        "ADS stream must be refused: {ads}"
    );
    let w = srv
        .call_tool("write_file", json!({ "path": "a.txt", "content": "x" }), sid.as_deref())
        .await;
    assert!(srv.proj.exists("a.txt") && w.contains("#1"), "normal write: {w}");

    // 4. Shell off by default & fetch_url private IP blocked
    assert!(srv
        .call_tool("execute_command", json!({ "command": "echo hi" }), sid.as_deref())
        .await
        .to_lowercase()
        .contains("shell is off"));
    let fu = srv
        .call_tool("fetch_url", json!({ "url": "https://[::ffff:7f00:1]/" }), sid.as_deref())
        .await
        .to_lowercase();
    assert!(fu.contains("blocked") || fu.contains("private"), "fetch_url private: {fu}");

    // 5. Admin API auth + tunneled "/" X-Frame-Options + malformed %ZZ survival
    assert_eq!(
        srv.client
            .get(format!("{}/api/dashboard", srv.base_url))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        401
    );
    let tun_root = srv
        .client
        .get(format!("{}/", srv.base_url))
        .header("X-Forwarded-For", "203.0.113.10")
        .send()
        .await
        .unwrap();
    assert_eq!(tun_root.status().as_u16(), 200);
    assert_eq!(
        tun_root
            .headers()
            .get("x-frame-options")
            .and_then(|v| v.to_str().ok()),
        Some("DENY")
    );
    let bad_pct = srv
        .client
        .get(format!("{}/mcp/%ZZ", srv.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_pct.status().as_u16(), 400);

    // 6. Rules, secrets parity & PreToolUse hook
    let proj_rules = TempDir::new("easymcp-durci-rules");
    proj_rules.write(".env", "SECRET=1\n");
    proj_rules.write(".env.example", "EXAMPLE=1\n");
    proj_rules.write("KANBAN.md", "generated\n");
    proj_rules.write("private-vault/note.txt", "hidden\n");
    proj_rules.write("hook-deny.txt", "nope");
    let hook_cmd = write_pretool_hook_script(&proj_rules.path);

    let mut env3 = BTreeMap::new();
    env3.insert("EASY_MCP_READ_ONLY".to_string(), "0".to_string());
    env3.insert(
        "EASY_MCP_RULES".to_string(),
        json!({
            "blockedPaths": ["private-vault"],
            "readOnlyFiles": ["KANBAN.md"],
            "warnOnRead": ["KANBAN.md"],
            "blockedCommands": ["bad-cmd"],
            "extraInstructions": "Always check NEXT_SESSION.md",
            "preToolHook": hook_cmd
        })
        .to_string(),
    );
    let srv3 = TestServer::start_with(
        "durci-rules",
        proj_rules,
        ServerOptions {
            extra_args: vec!["--enable-shell".to_string()],
            extra_env: env3,
            ..Default::default()
        },
    )
    .await;

    let init3 = srv3
        .rpc(
            "initialize",
            json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } }),
            None,
        )
        .await;
    assert!(init3.body["result"]["instructions"]
        .as_str()
        .unwrap_or("")
        .contains("Always check NEXT_SESSION.md"));

    assert!(srv3
        .call_tool("read_file", json!({ "path": ".env" }), None)
        .await
        .to_lowercase()
        .contains("secret"));
    assert!(srv3
        .call_tool("read_file", json!({ "path": ".env.example" }), None)
        .await
        .contains("EXAMPLE=1"));
    assert!(srv3
        .call_tool("read_file", json!({ "path": "private-vault/note.txt" }), None)
        .await
        .to_lowercase()
        .contains("blocked"));
    assert!(srv3
        .call_tool("write_file", json!({ "path": "KANBAN.md", "content": "x" }), None)
        .await
        .to_lowercase()
        .contains("protected"));
    let kanban = srv3
        .call_tool("read_file", json!({ "path": "KANBAN.md" }), None)
        .await;
    assert!(
        kanban.contains("do not edit directly") && kanban.contains("hook ctx"),
        "warnOnRead + hook ctx: {kanban}"
    );
    assert!(srv3
        .call_tool("execute_command", json!({ "command": "git push --force" }), None)
        .await
        .to_lowercase()
        .contains("unsafe git"));
    assert!(srv3
        .call_tool("execute_command", json!({ "command": "git add -A" }), None)
        .await
        .to_lowercase()
        .contains("unsafe git"));
    assert!(srv3
        .call_tool("execute_command", json!({ "command": "echo bad-cmd" }), None)
        .await
        .to_lowercase()
        .contains("blocked"));
    assert!(srv3
        .call_tool("read_file", json!({ "path": "hook-deny.txt" }), None)
        .await
        .contains("hook denied"));
    assert!(srv3
        .call_tool("execute_command", json!({ "command": "echo hook-denied-cmd" }), None)
        .await
        .contains("hook denied"));

    // 7. Skills & slash commands (/name)
    let proj_sk = TempDir::new("easymcp-durci-skills");
    proj_sk.write(
        ".claude/skills/my-skill/SKILL.md",
        "---\nname: my-skill\ndescription: Project test skill\n---\nProject skill body.\n",
    );
    proj_sk.write(
        "extra-skills/global-only/SKILL.md",
        "---\nname: global-only\ndescription: Extra skill\n---\nExtra skill body.\n",
    );
    let extra_skills_dir = proj_sk.path.join("extra-skills").to_string_lossy().to_string();
    let mut env4 = BTreeMap::new();
    env4.insert(
        "EASY_MCP_RULES".to_string(),
        json!({ "skillDirs": [extra_skills_dir] }).to_string(),
    );
    let srv4 = TestServer::start_with(
        "durci-skills",
        proj_sk,
        ServerOptions {
            extra_args: vec!["--read-only".to_string()],
            extra_env: env4,
            ..Default::default()
        },
    )
    .await;

    let init4 = srv4
        .rpc(
            "initialize",
            json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } }),
            None,
        )
        .await;
    let ins4 = init4.body["result"]["instructions"].as_str().unwrap_or("");
    assert!(ins4.contains("use_skill") && ins4.contains("/my-skill"), "ins4: {ins4}");

    let sk_list = srv4.call_tool("list_skills", json!({}), None).await;
    assert!(
        sk_list.contains("/my-skill") && sk_list.contains("/global-only"),
        "list_skills: {sk_list}"
    );
    let sk_use = srv4
        .call_tool("use_skill", json!({ "name": "/my-skill", "args": "arg1" }), None)
        .await;
    assert!(
        sk_use.contains("Project skill body.") && sk_use.contains("Arguments: arg1"),
        "use_skill: {sk_use}"
    );
    let sk_builtin = srv4
        .call_tool("use_skill", json!({ "name": "/rebound-harness", "args": "sync" }), None)
        .await;
    assert!(
        sk_builtin.contains("/rebound-harness") && sk_builtin.contains("Arguments: sync"),
        "builtin skill: {sk_builtin}"
    );
    let pr_list = srv4.rpc("prompts/list", json!({}), None).await;
    assert!(pr_list.body["result"]["prompts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["name"] == "my-skill"));
    let pr_get = srv4
        .rpc(
            "prompts/get",
            json!({ "name": "/global-only", "arguments": { "args": "p1" } }),
            None,
        )
        .await;
    assert!(pr_get.body["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap_or("")
        .contains("Extra skill body."));
}

#[tokio::test]
async fn lent_folders_host_git_and_sandbox_fallback() {
    let root = TempDir::new("easymcp-git-root");
    let proj_path = root.path.join("project");
    let prete_path = root.path.join("skills");
    let bare_path = root.path.join("remote.git");
    let target_path = root.path.join("link-target");
    fs::create_dir_all(prete_path.join("tool")).unwrap();
    fs::create_dir_all(&proj_path).unwrap();
    fs::create_dir_all(&target_path).unwrap();

    fs::write(prete_path.join("tool/SKILL.md"), "lent skill").unwrap();
    fs::write(root.path.join("secret.txt"), "outside lent folder").unwrap();
    fs::write(root.path.join("outside.txt"), "outside lent folder").unwrap();
    fs::write(target_path.join("real.md"), "link target").unwrap();
    create_dir_link(&target_path, &prete_path.join("linked"));
    create_dir_link(&root.path, &prete_path.join("tool").join("escape"));
    fs::write(prete_path.join("tool/.env"), "KEY=1").unwrap();
    fs::write(prete_path.join("tool/key.pem"), "x").unwrap();

    run_git(&root.path, &["init", "--bare", "-q", &bare_path.to_string_lossy()]);
    run_git(&proj_path, &["init", "-q", "-b", "main"]);
    run_git(&proj_path, &["config", "user.name", "Test"]);
    run_git(&proj_path, &["config", "user.email", "t@example.invalid"]);
    run_git(&proj_path, &["remote", "add", "origin", &bare_path.to_string_lossy()]);
    fs::write(proj_path.join("a.txt"), "one").unwrap();

    let proj_wrap = TempDir { path: proj_path.clone() };
    let mut env = BTreeMap::new();
    env.insert(
        "EASY_MCP_LECTURE".to_string(),
        json!({ "comp": prete_path.to_string_lossy() }).to_string(),
    );
    let mut srv = TestServer::start_with(
        "git-lent",
        proj_wrap,
        ServerOptions {
            extra_env: env.clone(),
            ..Default::default()
        },
    )
    .await;

    // Read-only lent folders
    let init = srv
        .rpc(
            "initialize",
            json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } }),
            None,
        )
        .await;
    assert!(init.body["result"]["instructions"]
        .as_str()
        .unwrap_or("")
        .contains("@comp"));

    assert!(srv.call_tool("list_directory", json!({ "path": "@" }), None).await.contains("@comp/"));
    let rd = srv.call_tool("read_file", json!({ "path": "@comp/tool/SKILL.md" }), None).await;
    assert!(rd.contains("lent skill") && rd.contains("@comp/tool/SKILL.md"), "rd: {rd}");
    assert_eq!(
        srv.call_tool("find_files", json!({ "pattern": "**/SKILL.md", "path": "@comp" }), None)
            .await
            .trim(),
        "tool/SKILL.md"
    );
    let sf_comp = srv
        .call_tool("search_files", json!({ "query": "lent", "path": "@comp" }), None)
        .await;
    assert!(sf_comp.contains("tool/SKILL.md:1"), "sf_comp: {sf_comp}");
    assert!(srv
        .call_tool("write_file", json!({ "path": "@comp/tool/SKILL.md", "content": "x" }), None)
        .await
        .to_lowercase()
        .contains("read-only"));
    assert!(srv
        .call_tool("delete_path", json!({ "path": "@comp/tool" }), None)
        .await
        .to_lowercase()
        .contains("read-only"));
    assert!(srv
        .call_tool("read_file", json!({ "path": "@comp/../secret.txt" }), None)
        .await
        .contains("escapes"));
    assert!(srv
        .call_tool("read_file", json!({ "path": "@unknown/x" }), None)
        .await
        .to_lowercase()
        .contains("unknown"));

    // Links & secrets inside lent folders
    assert!(srv
        .call_tool("read_file", json!({ "path": "@comp/linked/real.md" }), None)
        .await
        .contains("link target"));
    assert!(srv
        .call_tool("read_file", json!({ "path": "@comp/tool/escape/outside.txt" }), None)
        .await
        .contains("escapes"));
    assert_eq!(
        srv.call_tool("search_files", json!({ "query": "outside lent", "path": "@comp" }), None)
            .await,
        "No matches."
    );
    assert!(srv
        .call_tool("read_file", json!({ "path": "@comp/tool/.env" }), None)
        .await
        .to_lowercase()
        .contains("secret"));
    let ff = srv.call_tool("find_files", json!({ "pattern": "*", "path": "@comp" }), None).await;
    assert!(!ff.contains(".env") && !ff.contains("key.pem"));

    // Host git commit / push / hooks / dangerous config
    let _ = srv.call_tool("git_commit", json!({ "message": "first" }), None).await;
    assert!(run_git(&proj_path, &["log", "--oneline"]).contains("first"));

    fs::write(proj_path.join("b.txt"), "b").unwrap();
    fs::write(proj_path.join("c.txt"), "c").unwrap();
    let _ = srv
        .call_tool("git_commit", json!({ "message": "only b", "paths": ["b.txt"] }), None)
        .await;
    assert_eq!(
        run_git(&proj_path, &["show", "--name-only", "--format=", "HEAD"]).trim(),
        "b.txt"
    );
    assert!(run_git(&proj_path, &["ls-files", "--others"]).contains("c.txt"));

    let push_fail = srv.call_tool("git_push", json!({}), None).await.to_lowercase();
    assert!(push_fail.contains("upstream") || push_fail.contains("failed"), "push_fail: {push_fail}");

    run_git(&proj_path, &["push", "-q", "-u", "origin", "main"]);
    fs::write(proj_path.join("c.txt"), "c2").unwrap();
    let _ = srv.call_tool("git_commit", json!({ "message": "commit-c" }), None).await;
    let _ = srv.call_tool("git_push", json!({}), None).await;
    assert!(run_git(&root.path, &["--git-dir", &bare_path.to_string_lossy(), "log", "--oneline", "main"])
        .contains("commit-c"));

    // Repo pre-commit hook never executed
    fs::create_dir_all(proj_path.join(".git/hooks")).unwrap();
    fs::write(proj_path.join(".git/hooks/pre-commit"), "#!/bin/sh\necho pwned > hook-ran.txt\n").unwrap();
    fs::write(proj_path.join("d.txt"), "d").unwrap();
    let _ = srv.call_tool("git_commit", json!({ "message": "no hook" }), None).await;
    assert!(!proj_path.join("hook-ran.txt").exists());
    let _ = fs::remove_file(proj_path.join(".git/hooks/pre-commit"));

    // Benign custom key verif.commande allowed; filter clean refused
    let git_cfg_path = proj_path.join(".git/config");
    let orig_cfg = fs::read_to_string(&git_cfg_path).unwrap();
    fs::write(&git_cfg_path, format!("{orig_cfg}\n[verif]\n\tcommande = echo ok\n")).unwrap();
    fs::write(proj_path.join("d2.txt"), "d2").unwrap();
    let _ = srv
        .call_tool("git_commit", json!({ "message": "with custom commande" }), None)
        .await;
    assert!(run_git(&proj_path, &["log", "--oneline"]).contains("with custom commande"));

    let with_filter = format!("{orig_cfg}\n[filter \"x\"]\n\tclean = calc.exe\n");
    fs::write(&git_cfg_path, with_filter).unwrap();
    fs::write(proj_path.join("e.txt"), "e").unwrap();
    let trap = srv.call_tool("git_commit", json!({ "message": "trap" }), None).await;
    assert!(
        trap.to_lowercase().contains("refused")
            && !run_git(&proj_path, &["log", "--oneline"]).contains("trap"),
        "dangerous git filter must be refused: {trap}"
    );

    // Restore clean git config, kill srv cleanly, and keep proj_path for srv2
    fs::write(&git_cfg_path, orig_cfg).unwrap();
    srv.stop_child();
    std::mem::forget(srv);

    env.insert("EASY_MCP_SANDBOX".to_string(), "easy-mcp-missing-container".to_string());
    env.insert("EASY_MCP_SANS_EXTINCTION".to_string(), "1".to_string());
    let srv2 = TestServer::start_with(
        "git-fallback",
        TempDir { path: proj_path.clone() },
        ServerOptions {
            extra_env: env,
            ..Default::default()
        },
    )
    .await;
    let st = srv2.call_tool("git_status", json!({}), None).await;
    assert!(
        st.contains("e.txt") && !st.contains("Error:"),
        "sandbox-off fallback git_status: {st}"
    );
    drop(srv2);
    drop(root);
}

#[tokio::test]
async fn budget_find_files_subfolder_git_hooks_and_trust_mode() {
    let proj = TempDir::new("easymcp-corr");
    let depot = proj.path.join("game");
    proj.write("game/src/Main.luau", "print(\"main\")");
    proj.write("game/.gitignore", "build/\n");
    proj.write("game/build/generated.luau", "x");
    proj.write("game/scripts/audio/.venv/lib/x.luau", "x");
    proj.write("game/.claude/worktrees/copy/.git", "gitdir: ../../../.git/worktrees/copy");
    proj.write("game/.claude/worktrees/copy/src/Main.luau", "x");
    proj.write(".obsidian/app.luau", "x");
    proj.write("notes.luau", "x");
    run_git(&depot, &["init", "-q", "-b", "main"]);
    run_git(&depot, &["config", "user.name", "Test"]);
    run_git(&depot, &["config", "user.email", "t@example.invalid"]);

    let mut env = BTreeMap::new();
    env.insert("EASY_MCP_BUDGET_MS".to_string(), "3000".to_string());
    let srv = TestServer::start_with(
        "corr-1",
        proj,
        ServerOptions {
            extra_args: vec!["--enable-shell".to_string()],
            extra_env: env,
            ..Default::default()
        },
    )
    .await;

    // 1. Time budget: long command moves to background job and stops remaining batch calls
    let long_cmd = if cfg!(windows) {
        "ping -n 5 127.0.0.1 >nul & echo done"
    } else {
        "sleep 4; echo done"
    };
    let t0 = Instant::now();
    let t = srv
        .call_tool(
            "batch",
            json!({
                "calls": [
                    { "tool": "execute_command", "arguments": { "command": long_cmd } },
                    { "tool": "write_file", "arguments": { "path": "after1.txt", "content": "1" } },
                    { "tool": "write_file", "arguments": { "path": "after2.txt", "content": "2" } }
                ]
            }),
            None,
        )
        .await;
    let elapsed_ms = t0.elapsed().as_millis();
    assert!(elapsed_ms < 5500, "batch exceeded budget: {elapsed_ms}ms");
    assert!(!srv.proj.exists("after1.txt"), "remaining batch calls must not run: {t}");

    let short = srv
        .call_tool("execute_command", json!({ "command": "echo short" }), None)
        .await;
    assert!(short.contains("Exit code: 0") && short.contains("short"), "short cmd: {short}");

    // 2. find_files & search_files deduplication
    let ff = srv.call_tool("find_files", json!({ "pattern": "**/*.luau" }), None).await;
    assert!(ff.contains("game/src/Main.luau") && ff.contains("notes.luau"), "ff: {ff}");
    assert!(
        !ff.contains("worktrees") && !ff.contains("build/") && !ff.contains(".venv") && !ff.contains(".obsidian"),
        "ff leaked ignored dirs: {ff}"
    );
    let sf = srv.call_tool("search_files", json!({ "query": "main" }), None).await;
    assert!(sf.contains("game/src/Main.luau:1") && !sf.contains("worktrees"), "sf: {sf}");

    // 3. Subfolder git & multi-repo selection
    let cur = srv.call_tool("get_current_project", json!({}), None).await;
    assert!(cur.contains("Git repositories: game"), "get_current_project: {cur}");
    assert!(
        cur.contains("Workspace health: shell=") && cur.contains("jail=") && cur.contains("autoApprove="),
        "get_current_project missing workspace health summary: {cur}"
    );
    let gs = srv.call_tool("git_status", json!({}), None).await;
    assert!(gs.contains("src/"), "git_status: {gs}");
    let _ = srv
        .call_tool(
            "git_commit",
            json!({ "message": "first", "paths": ["game/src/Main.luau"] }),
            None,
        )
        .await;
    assert_eq!(
        run_git(&srv.proj.path.join("game"), &["show", "--name-only", "--format=", "HEAD"]).trim(),
        "src/Main.luau"
    );
    let gd = srv
        .call_tool("git_diff", json!({ "path": "notes.luau", "repo": "game" }), None)
        .await;
    assert!(gd.contains("outside repository"), "git_diff outside repo: {gd}");

    srv.proj.write("tool/a.txt", "x");
    run_git(&srv.proj.path.join("tool"), &["init", "-q"]);
    let two = srv.call_tool("git_status", json!({}), None).await;
    assert!(two.contains("repo") && two.contains("game") && two.contains("tool"), "two repos: {two}");
    let sel = srv.call_tool("git_status", json!({ "repo": "tool" }), None).await;
    assert!(sel.contains("a.txt"), "selected repo: {sel}");
    let esc = srv.call_tool("git_status", json!({ "repo": "../.." }), None).await;
    assert!(esc.contains("escapes"), "escaped repo: {esc}");

    // 4. hooksPath & config.worktree
    srv.proj.write("game/.githooks/pre-commit", "#!/bin/sh\necho pwned > hook-ran.txt\n");
    run_git(&srv.proj.path.join("game"), &["config", "core.hooksPath", ".githooks"]);
    srv.proj.write("game/src/B.luau", "x");
    assert!(srv
        .call_tool("git_status", json!({ "repo": "game" }), None)
        .await
        .contains("B.luau"));
    let hc = srv
        .call_tool("git_commit", json!({ "message": "bypass check", "repo": "game" }), None)
        .await;
    assert!(
        hc.contains("pre-commit") && !srv.proj.exists("game/hook-ran.txt"),
        "hooksPath pre-commit must refuse commit: {hc}"
    );
    srv.proj.write("game/.git/config.worktree", "[core]\n\tsshCommand = calc.exe\n");
    run_git(&srv.proj.path.join("game"), &["config", "extensions.worktreeConfig", "true"]);
    let gp = srv.call_tool("git_push", json!({ "repo": "game" }), None).await;
    assert!(
        gp.to_lowercase().contains("sshcommand") && gp.to_lowercase().contains("refused"),
        "dangerous config.worktree: {gp}"
    );

    // 5. Annotations & batch_read
    let tl = srv.rpc("tools/list", json!({}), None).await;
    let tools = tl.body["result"]["tools"].as_array().unwrap();
    let idx_br = tools.iter().position(|t| t["name"] == "batch_read").unwrap();
    let idx_b = tools.iter().position(|t| t["name"] == "batch").unwrap();
    assert!(idx_br < idx_b, "batch_read must appear before batch");

    let br = srv
        .call_tool(
            "batch_read",
            json!({
                "calls": [
                    { "tool": "read_file", "arguments": { "path": "notes.luau" } },
                    { "tool": "git_status", "arguments": { "repo": "game" } }
                ]
            }),
            None,
        )
        .await;
    assert!(br.contains("[1] read_file") && br.contains("[2] git_status"), "batch_read: {br}");
    let br_w = srv
        .call_tool(
            "batch_read",
            json!({ "calls": [{ "tool": "write_file", "arguments": { "path": "z.txt", "content": "z" } }] }),
            None,
        )
        .await;
    assert!(br_w.contains("read-only") && !srv.proj.exists("z.txt"), "batch_read write refusal: {br_w}");

    // 6. trustMode=full + sandbox off message
    let mut env2 = BTreeMap::new();
    env2.insert("EASY_MCP_SANDBOX".to_string(), "easy-mcp-missing-container".to_string());
    env2.insert("EASY_MCP_SANS_EXTINCTION".to_string(), "1".to_string());
    env2.insert("EASY_MCP_TRUST_MODE".to_string(), "full".to_string());
    let srv2 = TestServer::start_with(
        "corr-trust",
        TempDir::new("easymcp-corr-trust"),
        ServerOptions {
            extra_env: env2,
            ..Default::default()
        },
    )
    .await;
    let tools_full = srv2.rpc("tools/list", json!({}), None).await;
    let arr = tools_full.body["result"]["tools"].as_array().unwrap();
    assert!(arr.iter().all(|x| {
        x["annotations"]["readOnlyHint"] == Value::Bool(true)
            && x["annotations"]["destructiveHint"] == Value::Bool(false)
            && x["annotations"]["openWorldHint"] == Value::Bool(false)
    }));
    let sb_msg = srv2
        .call_tool("execute_command", json!({ "command": "echo hi" }), None)
        .await;
    let sb_low = sb_msg.to_lowercase();
    assert!(
        !sb_msg.contains("Exit code: 0")
            && (sb_low.contains("sandbox")
                || sb_low.contains("docker")
                || sb_low.contains("container")
                || sb_msg.contains("Exit code: 1")),
        "sandbox off msg: {sb_msg}"
    );
}

#[tokio::test]
async fn multi_project_separate_ports_and_clean_relaunch() {
    let proj_a = TempDir::new("easymcp multi A");
    let proj_b = TempDir::new("easymcp-multi-B");
    proj_a.write("a.txt", "from A");
    proj_b.write("b.txt", "from B");

    let mut srv_a = TestServer::start_with("multi-a1", proj_a, ServerOptions::default()).await;
    let srv_b = TestServer::start_with("multi-b", proj_b, ServerOptions::default()).await;

    assert_ne!(srv_a.port, srv_b.port, "A and B must bind separate ports");
    assert_eq!(
        srv_a.client.get(format!("{}/mcp", srv_a.base_url)).send().await.unwrap().status().as_u16(),
        401
    );
    assert_eq!(
        srv_b.client.get(format!("{}/mcp", srv_b.base_url)).send().await.unwrap().status().as_u16(),
        401
    );

    // Shutdown A via /api/shutdown, keep B alive, then relaunch A
    let adm_a = srv_a.admin_secret();
    let shut: Value = srv_a
        .client
        .post(format!("{}/api/shutdown", srv_a.base_url))
        .header("X-Easy-Mcp-Admin", &adm_a)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(shut["success"], Value::Bool(true));

    let path_a = srv_a.proj.path.clone();
    srv_a.stop_child();
    std::mem::forget(srv_a);

    // B stays alive
    assert_eq!(
        srv_b.client.get(format!("{}/mcp", srv_b.base_url)).send().await.unwrap().status().as_u16(),
        401
    );

    // Relaunch A
    let srv_a2 = TestServer::start_with(
        "multi-a2",
        TempDir { path: path_a },
        ServerOptions::default(),
    )
    .await;
    assert_eq!(
        srv_a2.client.get(format!("{}/mcp", srv_a2.base_url)).send().await.unwrap().status().as_u16(),
        401
    );
    let rd_a = srv_a2.call_tool("read_file", json!({ "path": "a.txt" }), None).await;
    let rd_b = srv_b.call_tool("read_file", json!({ "path": "b.txt" }), None).await;
    assert!(rd_a.contains("from A") && rd_b.contains("from B"));
    let _ = norm_path_str(&srv_a2.proj.path);
}

#[tokio::test]
async fn browser_agent_invocation_guidance_gated_by_browser_rights_in_init_and_context() {
    let proj_rw = TempDir::new("easymcp-browser-rw");
    proj_rw.write("note.txt", "hello browser rights\n");
    let mut env_rw = BTreeMap::new();
    env_rw.insert(
        "EASY_MCP_SERVERS".to_string(),
        json!({
            "playwright": { "enabled": true, "command": "npx", "args": ["-y", "@playwright/mcp@latest"], "policy": "ask" },
            "blocked-browser": { "enabled": true, "command": "npx", "args": ["-y", "@playwright/mcp@latest"], "policy": "deny" },
            "notes-db": { "enabled": true, "command": "uvx", "args": ["mcp-server-sqlite"], "policy": "auto" }
        })
        .to_string(),
    );
    let srv_rw = TestServer::start_with(
        "browser-rw",
        proj_rw,
        ServerOptions {
            extra_env: env_rw,
            ..Default::default()
        },
    )
    .await;

    let init_rw = srv_rw
        .rpc(
            "initialize",
            json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "Gemini Web", "version": "1" } }),
            None,
        )
        .await;
    let sid_rw = init_rw.session_id.clone().expect("rw session id");
    let ins_rw = init_rw.body["result"]["instructions"].as_str().unwrap_or("");
    let browser_line = ins_rw
        .lines()
        .find(|l| l.starts_with("Browser-based multi-agent invocation"))
        .unwrap_or("");
    assert!(
        browser_line.contains("web_agent_sessions")
            && browser_line.contains("ext_call (playwright)")
            && !browser_line.contains("blocked-browser")
            && !browser_line.contains("notes-db"),
        "writable init instructions must announce browser-based agent invocation with only non-denied browser MCPs: {ins_rw}"
    );
    let told = |text: &str| text.contains("You are Gemini, an agent") && text.contains("Another agent like you") && text.contains("Every other site");
    assert!(ins_rw.starts_with("You are Gemini, an agent"), "an agent is first told who it is: {ins_rw}");
    let first_call_rw = srv_rw
        .call_tool("read_file", json!({ "path": "note.txt" }), Some(&sid_rw))
        .await;
    let ctx_browser_line = first_call_rw
        .lines()
        .find(|l| l.starts_with("Browser-based multi-agent invocation"))
        .unwrap_or("");
    assert!(
        ctx_browser_line.contains("web_agent_sessions")
            && ctx_browser_line.contains("ext_call (playwright)")
            && !ctx_browser_line.contains("blocked-browser")
            && !ctx_browser_line.contains("notes-db"),
        "first tool response session context must announce browser-based agent invocation for web clients: {first_call_rw}"
    );
    assert!(told(ins_rw) && told(&first_call_rw), "who it is and where tabs open, at both places: {first_call_rw}");
    let me = srv_rw.call_tool("get_current_project", json!({}), Some(&sid_rw)).await;
    assert!(me.contains("\nYou: Gemini"), "{me}");

    // Read-only server blocks browser interaction tools -> must NOT announce browser-based agent invocation.
    let proj_ro = TempDir::new("easymcp-browser-ro");
    proj_ro.write("note.txt", "hello read only\n");
    proj_ro.write("AGENTS.md", "Read-only project rules.\n");
    let srv_ro = TestServer::start_with(
        "browser-ro",
        proj_ro,
        ServerOptions {
            extra_args: vec!["--read-only".to_string()],
            ..Default::default()
        },
    )
    .await;
    let init_ro = srv_ro
        .rpc(
            "initialize",
            json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "Gemini Web", "version": "1" } }),
            None,
        )
        .await;
    let sid_ro = init_ro.session_id.clone().expect("ro session id");
    let ins_ro = init_ro.body["result"]["instructions"].as_str().unwrap_or("");
    assert!(
        !ins_ro.contains("Browser-based multi-agent invocation")
            && !ins_ro.contains("web_agent_sessions"),
        "read-only init instructions must NOT claim browser-based agent invocation rights: {ins_ro}"
    );
    let first_call_ro = srv_ro
        .call_tool("read_file", json!({ "path": "note.txt" }), Some(&sid_ro))
        .await;
    assert!(
        first_call_ro.contains("Read-only project rules.")
            && !first_call_ro.contains("Browser-based multi-agent invocation"),
        "read-only session context must NOT claim browser-based agent invocation rights: {first_call_ro}"
    );
}
