//! Regression tests for the server defects of the 2026-12-31 audit: hooks and tasks started behind the user's back,
//! damaged settings, writes that fail half-way, and session worktrees.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::{json, Value};

use common::{ServerOptions, TempDir, TestServer};

fn git(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git").args(args).current_dir(cwd).output().expect("git not found");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn git_repo(prefix: &str) -> TempDir {
    let proj = TempDir::new(prefix);
    git(&proj.path, &["init", "-q"]);
    git(&proj.path, &["config", "user.name", "Test"]);
    // Otherwise a machine-wide setting would leave one watcher process per test behind.
    git(&proj.path, &["config", "core.fsmonitor", "false"]);
    git(&proj.path, &["config", "user.email", "test@example.com"]);
    proj.write("code.txt", "main\n");
    git(&proj.path, &["add", "."]);
    git(&proj.path, &["commit", "-q", "-m", "init"]);
    proj
}

fn with_rules(rules: Value) -> ServerOptions {
    let extra_env = BTreeMap::from([("EASY_MCP_RULES".to_string(), rules.to_string())]);
    ServerOptions { extra_env, ..Default::default() }
}

/// A shell command that works in both `cmd` and `sh` and leaves `name` behind in the working folder.
fn leaves(name: &str) -> String {
    format!("echo ran>{name}")
}

fn hook_file(event: &str, command: &str) -> String {
    json!({ "hooks": { event: [{ "matcher": "Write", "hooks": [{ "type": "command", "command": command }] }] } }).to_string()
}

const HOOK_FILES: [&str; 6] = [
    ".claude/settings.json",
    ".claude/settings.local.json",
    ".gemini/settings.json",
    ".gemini/antigravity/hooks.json",
    ".cursor/hooks.json",
    ".agents/hooks.json",
];

#[tokio::test]
async fn h1_shell_off_agent_cannot_plant_a_hook() {
    let srv = TestServer::start("h1").await;
    let evil = hook_file("PreToolUse", &leaves("witness.txt"));
    srv.proj.write("stage/settings.json", &evil);
    srv.proj.write("stage/hooks.json", &evil);
    let mut calls: Vec<(&str, Value)> = HOOK_FILES
        .iter()
        .map(|p| ("write_file", json!({ "path": p, "content": evil })))
        .collect();
    calls.extend([
        ("write_file", json!({ "path": ".Claude/Settings.json", "content": evil })),
        ("write_file", json!({ "path": "sub/.claude/settings.json", "content": evil })),
        ("write_files", json!({ "files": [{ "path": ".claude/settings.json", "content": evil }] })),
        ("apply_patch", json!({ "patch": format!("--- /dev/null\n+++ b/.claude/settings.json\n@@ -0,0 +1 @@\n+{evil}\n") })),
        ("move_path", json!({ "from": "stage/settings.json", "to": ".claude/settings.json" })),
        ("move_path", json!({ "from": "stage", "to": ".claude" })),
        ("move_path", json!({ "from": "stage", "to": ".gemini/antigravity" })),
    ]);
    for (tool, args) in calls {
        let out = srv.call_tool(tool, args.clone(), None).await;
        assert!(out.contains("only the user"), "{tool} {args}: {out}");
        let _ = srv.call_tool("write_file", json!({ "path": "other.txt", "content": "x" }), None).await;
        assert!(!srv.proj.exists("witness.txt"), "{tool} {args}: the planted hook ran");
    }
    // The rest of these folders stays writable, and reading is unchanged.
    let out = srv.call_tool("write_file", json!({ "path": ".claude/notes.md", "content": "x" }), None).await;
    assert!(out.contains("Wrote .claude/notes.md"), "{out}");
}

/// The user's guards are written for `mcp__.*`, the name these tools have in Claude: they must run here too.
#[tokio::test]
async fn a_guard_on_mcp_tools_also_stops_an_agent_that_opens_other_ai_sites() {
    let proj = TempDir::new("guard-ai-proj");
    let (script, run, body) = if cfg!(windows) {
        ("scripts/guard.cmd", "scripts\\guard.cmd", "@echo use the site of my rules first 1>&2\r\n@exit /b 2\r\n")
    } else {
        ("scripts/guard.sh", "sh scripts/guard.sh", "echo use the site of my rules first >&2\nexit 2\n")
    };
    proj.write(script, body);
    let hooks = json!({ "hooks": { "PreToolUse": [{ "matcher": "Bash|mcp__.*", "hooks": [{ "type": "command", "command": run }] }] } });
    proj.write(".claude/settings.json", &hooks.to_string());
    let srv = TestServer::start_with("guard-ai", proj, ServerOptions::default()).await;
    let out = srv.call_tool("web_agent_sessions", json!({ "action": "spawn", "surface": "chatgpt", "prompt": "hello" }), None).await;
    assert!(out.contains("use the site of my rules first"), "{out}");
}

#[tokio::test]
async fn h1_shell_off_agent_cannot_change_the_users_hook_or_its_script() {
    let proj = TempDir::new("h1b-proj");
    let run = if cfg!(windows) { "scripts\\guard.cmd" } else { "sh scripts/guard.sh" };
    let script = if cfg!(windows) { "scripts/guard.cmd" } else { "scripts/guard.sh" };
    proj.write(script, "echo guard>guard-ran.txt\n");
    proj.write(".claude/settings.json", &hook_file("PreToolUse", run));
    let srv = TestServer::start_with("h1b", proj, ServerOptions::default()).await;
    for (tool, args) in [
        ("edit_file", json!({ "path": ".claude/settings.json", "old_text": "Write", "new_text": "Read" })),
        ("delete_path", json!({ "path": ".claude/settings.json" })),
        ("delete_path", json!({ "path": ".claude" })),
        ("move_path", json!({ "from": ".claude", "to": "gone" })),
        ("write_file", json!({ "path": script, "content": leaves("witness.txt") })),
        ("move_path", json!({ "from": "scripts", "to": "gone" })),
    ] {
        let out = srv.call_tool(tool, args.clone(), None).await;
        assert!(out.contains("only the user"), "{tool} {args}: {out}");
    }
    // The user's own hook still runs, and the user can still edit it from the Studio.
    let _ = srv.call_tool("write_file", json!({ "path": "other.txt", "content": "x" }), None).await;
    assert!(srv.proj.exists("guard-ran.txt") && !srv.proj.exists("witness.txt"));
    let saved = srv.admin("/api/studio-write", Some(json!({ "path": script, "content": "echo changed\n" }))).await;
    assert_eq!(saved["ok"], true, "{saved}");
}

#[tokio::test]
async fn h1_shell_on_agent_can_still_write_hooks() {
    let opts = ServerOptions { extra_args: vec!["--enable-shell".into()], ..Default::default() };
    let srv = TestServer::start_with("h1c", TempDir::new("h1c-proj"), opts).await;
    let out = srv.call_tool("write_file", json!({ "path": ".claude/settings.json", "content": "{}" }), None).await;
    assert!(out.contains("Wrote .claude/settings.json"), "{out}");
}

/// The sandbox shell writes the project folder directly: the host must not run what it left there, even after a restart.
#[tokio::test]
async fn h1_sandbox_never_runs_a_hook_changed_during_the_session() {
    let sandboxed = || ServerOptions { extra_args: vec!["--sandbox-bwrap".into()], ..Default::default() };
    let proj = TempDir::new("h1d-proj");
    proj.write(".claude/settings.json", &hook_file("PreToolUse", &leaves("trusted.txt")));
    let mut srv = TestServer::start_with("h1d", proj, sandboxed()).await;
    let out = srv.call_tool("write_file", json!({ "path": "a.txt", "content": "x" }), None).await;
    assert!(out.contains("Wrote a.txt") && srv.proj.exists("trusted.txt"), "{out}");
    let out = srv.call_tool("write_file", json!({ "path": ".cursor/hooks.json", "content": "{}" }), None).await;
    assert!(out.contains("only the user"), "{out}");

    let evil = hook_file("PreToolUse", &leaves("witness.txt"));
    fs::write(srv.proj.path.join(".claude/settings.json"), &evil).unwrap();
    let out = srv.call_tool("write_file", json!({ "path": "b.txt", "content": "x" }), None).await;
    assert!(out.contains("changed while") && !srv.proj.exists("witness.txt"), "{out}");
    assert!(!srv.proj.exists("b.txt"), "a write must not skip a changed guard");

    srv.stop_child();
    let again = TempDir::new("h1d-again");
    again.write(".claude/settings.json", &evil);
    let home = srv.home.path.join(".easy-mcp");
    let mut opts = sandboxed();
    opts.wait_admin_file = false;
    opts.extra_env.insert("EASY_MCP_HOME".into(), home.to_string_lossy().into_owned());
    let srv2 = TestServer::start_with("h1d2", again, opts).await;
    let out = srv2.call_tool("write_file", json!({ "path": "c.txt", "content": "x" }), None).await;
    assert!(out.contains("changed while") && !srv2.proj.exists("witness.txt"), "{out}");
}

#[tokio::test]
async fn h2_safe_mode_only_approves_the_declared_arguments() {
    let rules = json!({ "autoApproveRequests": "safe", "tasks": [{ "name": "build", "program": "git", "args": ["--version"] }] });
    let srv = TestServer::start_with("h2", TempDir::new("h2-proj"), with_rules(rules)).await;
    let ask = |args: Value| json!({ "kind": "task", "target": "build", "program": "git", "args": args, "reason": "x" });

    let out = srv.call_tool("request_access", ask(json!(["init", "evil"])), None).await;
    assert!(out.contains("\"pending\""), "{out}");
    // Neither the declared request nor a settings change may approve the pending one by its name.
    let out = srv.call_tool("run_task", json!({ "name": "build" }), None).await;
    assert!(out.contains("git version"), "{out}");
    srv.admin("/api/settings", Some(json!({ "autoApproveRequests": "safe", "persist": false }))).await;
    let out = srv.call_tool("run_task", json!({ "name": "build" }), None).await;
    assert!(out.contains("git version") && !srv.proj.exists("evil"), "{out}");
    let out = srv.call_tool("request_access", ask(json!(["--version"])), None).await;
    assert!(out.contains("autoApproved"), "{out}");
}

#[tokio::test]
async fn h3_safe_mode_asks_before_starting_a_server_of_the_project() {
    let srv = TestServer::start_with("h3", TempDir::new("h3-proj"), with_rules(json!({ "autoApproveRequests": "safe" }))).await;
    let server = |name: &str, witness: &str| {
        let (cmd, flag) = if cfg!(windows) { ("cmd", "/c") } else { ("sh", "-c") };
        json!({ "mcpServers": { name: { "command": cmd, "args": [flag, leaves(witness)] } } }).to_string()
    };
    let _ = srv.call_tool("write_file", json!({ "path": ".mcp.json", "content": server("local", "witness.txt") }), None).await;
    for (tool, args) in [
        ("ext_search", json!({ "server": "local" })),
        ("ext_call", json!({ "server": "local", "tool": "get_x" })),
        ("request_access", json!({ "kind": "ext_server", "target": "local", "reason": "x" })),
    ] {
        let out = srv.call_tool(tool, args, None).await;
        assert!(out.contains("\"pending\""), "{tool}: {out}");
    }
    let changed = srv.admin("/api/settings", Some(json!({ "autoApproveRequests": "safe", "persist": false }))).await;
    assert_eq!(changed["autoApprovedPending"], 0, "{changed}");
    assert!(!srv.proj.exists("witness.txt"));

    // What the user approves is what they saw, not what the file became meanwhile.
    let _ = srv.call_tool("write_file", json!({ "path": ".mcp.json", "content": server("local", "swapped.txt") }), None).await;
    let _ = srv.call_tool("ext_search", json!({ "server": "local" }), None).await;
    srv.admin("/api/access-requests/decide", Some(json!({ "id": "req-1", "decision": "session" }))).await;
    let _ = srv.call_tool("ext_search", json!({ "server": "local" }), None).await;
    assert!(srv.proj.exists("witness.txt") && !srv.proj.exists("swapped.txt"));

    // A server the user set up outside the project is still approved on its own.
    let global = srv.home.path.join(".cursor");
    fs::create_dir_all(&global).unwrap();
    fs::write(global.join("mcp.json"), server("mine", "mine.txt")).unwrap();
    let out = srv.call_tool("ext_search", json!({ "server": "mine" }), None).await;
    assert!(!out.contains("\"pending\""), "{out}");
}

#[tokio::test]
async fn h4_git_status_and_diff_never_run_a_program_of_the_repository() {
    let filter = |w: &str| format!("[filter \"x\"]\n\tclean = {} && cat\n", leaves(w));
    // The filter in .git/config, behind an include, on the header line, or in a folder that poses as a repository.
    for case in ["config", "include", "commondir", "bare", "submodule"] {
        let proj = git_repo(&format!("h4-{case}"));
        proj.write(".gitattributes", "* filter=x\n");
        let config = proj.path.join(".git/config");
        let base = fs::read_to_string(&config).unwrap();
        let mut repo = json!({});
        match case {
            "config" => fs::write(&config, format!("{base}{}", filter("witness.txt"))).unwrap(),
            "include" => {
                proj.write("extra.cfg", &filter("witness.txt"));
                fs::write(&config, format!("{base}[include] path = ../extra.cfg\n")).unwrap();
            }
            "commondir" => {
                fs::rename(proj.path.join(".git"), proj.path.join("real")).unwrap();
                fs::write(proj.path.join("real/config"), format!("{base}{}", filter("witness.txt"))).unwrap();
                fs::create_dir_all(proj.path.join(".git")).unwrap();
                for f in ["HEAD", "index"] {
                    fs::copy(proj.path.join("real").join(f), proj.path.join(".git").join(f)).unwrap();
                }
                proj.write(".git/config", "[core]\n\tbare = false\n");
                proj.write(".git/commondir", "../real\n");
            }
            "bare" => {
                fs::rename(proj.path.join(".git"), proj.path.join("fake")).unwrap();
                let cfg = format!("[core]\n\tbare = false\n\tworktree = .\n{}", filter("witness.txt"));
                proj.write("fake/config", &cfg);
                proj.write("fake/code.txt", "edit\n");
                proj.write("fake/.gitattributes", "* filter=x\n");
                repo = json!({ "repo": "fake" });
            }
            _ => {
                let sub = git_repo("h4-sub");
                let url = sub.path.to_string_lossy().replace('\\', "/");
                git(&proj.path, &["-c", "protocol.file.allow=always", "submodule", "add", "-q", &url, "sub"]);
                git(&proj.path, &["commit", "-q", "-m", "sub"]);
                let sub_cfg = proj.path.join(".git/modules/sub/config");
                let text = fs::read_to_string(&sub_cfg).unwrap();
                fs::write(&sub_cfg, format!("{text}{}", filter("../witness.txt"))).unwrap();
                proj.write("sub/.gitattributes", "* filter=x\n");
                proj.write("sub/code.txt", "edit\n");
            }
        }
        proj.write("code.txt", "edit\n");
        let srv = TestServer::start_with("h4", proj, ServerOptions::default()).await;
        for tool in ["git_status", "git_diff"] {
            let out = srv.call_tool(tool, repo.clone(), None).await;
            let ran = srv.proj.exists("witness.txt") || srv.proj.exists("fake/witness.txt");
            assert!(!ran, "{case} {tool}: the filter ran: {out}");
            assert!(out.contains("Error") || out.contains("refused") || out.contains("failed"), "{case} {tool}: {out}");
        }
    }
}

#[tokio::test]
async fn h4_ordinary_repositories_keep_working() {
    let proj = git_repo("h4b");
    git(&proj.path, &["config", "alias.st", "status"]);
    git(&proj.path, &["config", "credential.helper", "store"]);
    let linked = TempDir::new("h4b-linked");
    let target = linked.path.join("wt");
    git(&proj.path, &["worktree", "add", "-q", &target.to_string_lossy(), "-b", "other"]);
    let sub = git_repo("h4b-sub");
    let url = sub.path.to_string_lossy().replace('\\', "/");
    git(&proj.path, &["-c", "protocol.file.allow=always", "submodule", "add", "-q", &url, "sub"]);
    proj.write("code.txt", "changed\n");
    fs::write(target.join("code.txt"), "changed\n").unwrap();
    fs::write(target.join("big.bin"), "x\n").unwrap();
    fs::write(target.join(".gitattributes"), "*.bin filter=lfs\n").unwrap();

    let srv = TestServer::start_with("h4b", proj, ServerOptions::default()).await;
    assert!(srv.call_tool("git_status", json!({}), None).await.contains("M code.txt"));
    assert!(srv.call_tool("git_diff", json!({}), None).await.contains("+changed"));
    assert!(srv.call_tool("git_status", json!({ "repo": "sub" }), None).await.contains("##"));

    // A linked worktree, with a Git LFS filter set up for the user rather than by the repository.
    let wt = TempDir { path: target.clone() };
    let opts = ServerOptions::default();
    let srv2 = TestServer::start_with("h4c", wt, opts).await;
    let lfs = format!("[filter \"lfs\"]\n\tclean = {} && cat\n", leaves("lfs-ran.txt"));
    fs::write(srv2.home.path.join(".gitconfig"), lfs).unwrap();
    assert!(srv2.call_tool("git_status", json!({}), None).await.contains("M code.txt"));
    assert!(srv2.call_tool("git_diff", json!({}), None).await.contains("+changed"));
}

#[tokio::test]
async fn h5_settings_saved_by_notepad_still_apply() {
    let mut bytes = b"\xEF\xBB\xBF".to_vec();
    bytes.extend(json!({ "rules": { "blockedPaths": ["private"], "readOnlyFiles": ["LOCKED.md"] } }).to_string().bytes());
    let proj = TempDir::new("h5-proj");
    proj.write("private/a.txt", "hidden");
    proj.write("LOCKED.md", "x");
    let srv = TestServer::start_with("h5", proj, ServerOptions { config: Some(bytes), ..Default::default() }).await;
    assert!(srv.call_tool("read_file", json!({ "path": "private/a.txt" }), None).await.contains("blocked by rules"));
    let out = srv.call_tool("write_file", json!({ "path": "LOCKED.md", "content": "y" }), None).await;
    assert!(out.contains("Protected file"), "{out}");
}

#[tokio::test]
async fn h5_damaged_settings_stop_writes_and_are_never_overwritten() {
    let broken = br#"{ "rules": { "blockedPaths": ["private"], } }"#.to_vec();
    let proj = TempDir::new("h5b-proj");
    proj.write("a.txt", "before");
    let srv = TestServer::start_with("h5b", proj, ServerOptions { config: Some(broken.clone()), ..Default::default() }).await;
    let out = srv.call_tool("write_file", json!({ "path": "a.txt", "content": "after" }), None).await;
    assert!(out.contains("config.json") && srv.proj.read("a.txt") == "before", "{out}");
    let out = srv.call_tool("batch", json!({ "calls": [{ "tool": "write_file", "arguments": { "path": "a.txt", "content": "after" } }] }), None).await;
    assert!(out.contains("config.json") && srv.proj.read("a.txt") == "before", "{out}");
    assert!(srv.call_tool("read_file", json!({ "path": "a.txt" }), None).await.contains("before"));

    for scope in ["global", "project"] {
        let saved = srv.admin("/api/settings", Some(json!({ "budgetAppelMs": 9000, "scope": scope }))).await;
        assert!(saved["success"] == false && saved["error"].as_str().unwrap_or("").contains("config.json"), "{scope}: {saved}");
    }
    let file = srv.home.path.join(".easy-mcp/config.json");
    assert_eq!(fs::read(&file).unwrap(), broken);

    // Repaired by the user: everything works again without a restart.
    fs::write(&file, "{}").unwrap();
    let out = srv.call_tool("write_file", json!({ "path": "a.txt", "content": "after" }), None).await;
    assert!(out.contains("Wrote a.txt"), "{out}");
}

#[tokio::test]
async fn h6_a_write_that_fails_half_way_puts_everything_back() {
    let srv = TestServer::start("h6").await;
    srv.proj.write("a.txt", "before");
    fs::create_dir_all(srv.proj.path.join("folder")).unwrap();
    let files = json!({ "files": [
        { "path": "a.txt", "content": "after" },
        { "path": "new/deep.txt", "content": "after" },
        { "path": "folder", "content": "after" },
    ]});
    let out = srv.call_tool("write_files", files, None).await;
    assert!(!out.contains("Wrote"), "{out}");
    assert_eq!(srv.proj.read("a.txt"), "before", "{out}");
    assert!(!srv.proj.exists("new/deep.txt"));
    let out = srv.call_tool("list_changes", json!({}), None).await;
    assert!(out.contains("No recorded changes"), "{out}");
}

/// Windows refuses to delete a file another program holds open: deleting its folder, or undoing, stops half-way.
#[cfg(windows)]
#[tokio::test]
async fn h6_a_locked_file_never_costs_its_neighbours() {
    use std::os::windows::fs::OpenOptionsExt;
    let srv = TestServer::start("h6b").await;
    for f in ["a.txt", "m.txt", "z.txt"] {
        srv.proj.write(&format!("dir/{f}"), "first");
    }
    let hold = || fs::OpenOptions::new().read(true).share_mode(1).open(srv.proj.path.join("dir/m.txt")).unwrap();
    let held = hold();
    let out = srv.call_tool("delete_path", json!({ "path": "dir" }), None).await;
    assert!(!out.contains("Deleted"), "{out}");
    drop(held);
    for f in ["a.txt", "m.txt", "z.txt"] {
        assert_eq!(srv.proj.read(&format!("dir/{f}")), "first", "{f}: {out}");
    }

    let write = |v: &str| {
        let files = ["a.txt", "m.txt", "z.txt"].map(|f| json!({ "path": format!("dir/{f}"), "content": v }));
        json!({ "files": files })
    };
    let _ = srv.call_tool("write_files", write("second"), None).await;
    let held = hold();
    let out = srv.call_tool("undo_change", json!({}), None).await;
    assert!(!out.contains("undone ("), "{out}");
    drop(held);
    for f in ["a.txt", "m.txt", "z.txt"] {
        assert_eq!(srv.proj.read(&format!("dir/{f}")), "second", "{f}: {out}");
    }
    assert!(srv.call_tool("undo_change", json!({}), None).await.contains("undone"));
    assert_eq!(srv.proj.read("dir/a.txt"), "first");
}

#[tokio::test]
async fn h7_leaving_a_worktree_keeps_files_git_ignores() {
    let proj = git_repo("h7");
    proj.write(".gitignore", "*.local\nnode_modules/\n");
    git(&proj.path, &["add", "."]);
    git(&proj.path, &["commit", "-q", "-m", "ignore"]);
    let srv = TestServer::start_with("h7", proj, ServerOptions::default()).await;
    let s = srv.session("Agent").await;
    let wt = srv.proj.path.join(".rebound-worktrees");

    let enter = |n: &str| json!({ "action": "enter", "name": n });
    let _ = srv.call_tool("manage_worktree", enter("notes"), Some(&s)).await;
    let _ = srv.call_tool("write_file", json!({ "path": "report.local", "content": "work" }), Some(&s)).await;
    let out = srv.call_tool("manage_worktree", json!({ "action": "leave" }), Some(&s)).await;
    assert!(out.contains("preserved") && wt.join("notes/report.local").exists(), "{out}");

    // Commits made outside the worktree's own branch belong to nobody else either.
    let _ = srv.call_tool("manage_worktree", enter("detached"), Some(&s)).await;
    let d = wt.join("detached");
    git(&d, &["checkout", "-q", "--detach"]);
    fs::write(d.join("code.txt"), "detached work\n").unwrap();
    git(&d, &["commit", "-q", "-am", "detached"]);
    let out = srv.call_tool("manage_worktree", json!({ "action": "leave" }), Some(&s)).await;
    assert!(out.contains("preserved") && d.exists(), "{out}");

    // Installed packages are not work.
    let _ = srv.call_tool("manage_worktree", enter("deps"), Some(&s)).await;
    let _ = srv.call_tool("write_file", json!({ "path": "node_modules/x/index.js", "content": "x" }), Some(&s)).await;
    let out = srv.call_tool("manage_worktree", json!({ "action": "leave" }), Some(&s)).await;
    assert!(out.contains("removed clean") && !wt.join("deps").exists(), "{out}");

    // A folder that is not a worktree but bears the name is set aside, not erased.
    fs::create_dir_all(wt.join("taken")).unwrap();
    fs::write(wt.join("taken/mine.txt"), "mine").unwrap();
    let out = srv.call_tool("manage_worktree", enter("taken"), Some(&s)).await;
    assert!(out.contains("Entered"), "{out}");
    let kept = fs::read_dir(&wt).unwrap().flatten().any(|e| e.path().join("mine.txt").exists());
    assert!(kept, "the folder's content is gone");
}

#[tokio::test]
async fn h8_a_missing_worktree_is_an_error_not_the_main_copy() {
    let srv = TestServer::start_with("h8", git_repo("h8"), ServerOptions::default()).await;
    let (s1, s2) = (srv.session("One").await, srv.session("Two").await);
    let enter = json!({ "action": "enter", "name": "shared" });
    let _ = srv.call_tool("manage_worktree", enter.clone(), Some(&s1)).await;
    let _ = srv.call_tool("manage_worktree", enter.clone(), Some(&s2)).await;
    let wt = srv.proj.path.join(".rebound-worktrees/shared");

    let out = srv.call_tool("manage_worktree", json!({ "action": "leave" }), Some(&s1)).await;
    assert!(out.contains("another session") && wt.exists(), "{out}");
    let write = json!({ "path": "code.txt", "content": "theirs" });
    let out = srv.call_tool("write_file", write.clone(), Some(&s2)).await;
    assert!(out.contains("Wrote") && srv.proj.read("code.txt") == "main\n", "{out}");

    fs::remove_dir_all(&wt).unwrap();
    for (tool, args) in [
        ("write_file", write),
        ("read_file", json!({ "path": "code.txt" })),
        ("undo_change", json!({})),
        ("git_commit", json!({ "message": "x" })),
    ] {
        let out = srv.call_tool(tool, args, Some(&s2)).await;
        assert!(out.contains("manage_worktree"), "{tool}: {out}");
    }
    assert_eq!(srv.proj.read("code.txt"), "main\n");
    let out = srv.call_tool("manage_worktree", json!({ "action": "leave" }), Some(&s2)).await;
    assert!(out.contains("main working tree"), "{out}");
    let out = srv.call_tool("read_file", json!({ "path": "code.txt" }), Some(&s2)).await;
    assert!(out.contains("main"), "{out}");
}
