//! Regression tests for the medium and low severity server defects of the 2026-12-31 audit.

mod common;

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use common::{easy_mcp_bin, ServerOptions, TempDir, TestServer};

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
    git(&proj.path, &["config", "core.autocrlf", "false"]);
    proj.write("code.txt", "main\n");
    git(&proj.path, &["add", "."]);
    git(&proj.path, &["commit", "-q", "-m", "init"]);
    proj
}

async fn start(prefix: &str, config: Value, args: &[&str]) -> TestServer {
    start_in(prefix, TempDir::new(&format!("{prefix}-proj")), config, args).await
}

async fn start_in(prefix: &str, proj: TempDir, config: Value, args: &[&str]) -> TestServer {
    let opts = ServerOptions {
        config: Some(config.to_string().into_bytes()),
        extra_args: args.iter().map(|a| a.to_string()).collect(),
        ..Default::default()
    };
    TestServer::start_with(prefix, proj, opts).await
}

fn long_command() -> &'static str {
    if cfg!(windows) { "ping -n 60 127.0.0.1" } else { "sleep 60" }
}

fn link_dir(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let made = Command::new("cmd").args(["/c", "mklink", "/J"]).args([link, target].map(|p| p.to_string_lossy().replace('/', "\\"))).output().unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    }
}

#[tokio::test]
async fn m1_safe_mode_asks_for_folders_around_the_users_own() {
    let srv = start("m1", json!({ "rules": { "autoApproveRequests": "safe" } }), &[]).await;
    let private = srv.home.path.join("AppData/Local/App");
    fs::create_dir_all(&private).unwrap();
    let docs = TempDir::new("m1-docs");
    let ask = |p: &Path| json!({ "kind": "folder", "target": p.to_string_lossy(), "reason": "x" });
    for folder in [srv.home.path.parent().unwrap().to_path_buf(), private] {
        let out = srv.call_tool("request_access", ask(&folder), None).await;
        assert!(out.contains("\"pending\""), "{}: {out}", folder.display());
    }
    let out = srv.call_tool("request_access", ask(&docs.path), None).await;
    assert!(out.contains("autoApproved"), "{out}");
}

#[tokio::test]
async fn m2_what_the_user_grants_stays_in_its_project() {
    let srv = start("m2", json!({ "rules": { "readOnlyFiles": ["LOCKED.md"] } }), &[]).await;
    let ask = |t: &str| json!({ "kind": "read_only_override", "target": t, "reason": "x" });
    let _ = srv.call_tool("request_access", ask("LOCKED.md"), None).await;
    srv.admin("/api/access-requests/decide", Some(json!({ "id": "req-1", "decision": "session" }))).await;
    let write = json!({ "path": "LOCKED.md", "content": "x" });
    assert!(srv.call_tool("write_file", write.clone(), None).await.contains("Wrote"));
    let _ = srv.call_tool("request_access", ask("other.md"), None).await;

    let other = TempDir::new("m2-other");
    srv.admin("/api/set-project", Some(json!({ "path": other.path.to_string_lossy() }))).await;
    let out = srv.call_tool("write_file", write, None).await;
    assert!(out.contains("Protected file") && !other.exists("LOCKED.md"), "{out}");
    let late = srv.admin("/api/access-requests/decide", Some(json!({ "id": "req-2", "decision": "always" }))).await;
    assert!(late["error"].as_str().unwrap_or("").contains("not found"), "{late}");
    let _ = srv.call_tool("request_access", ask("third.md"), None).await;
    assert!(srv.call_tool("check_access_request", json!({ "id": "req-3" }), None).await.contains("third.md"));
}

#[tokio::test]
async fn m3_studio_keeps_the_line_endings_of_the_file() {
    let srv = start("m3", json!({}), &[]).await;
    srv.proj.write("win.txt", "a\r\nb\r\n");
    srv.proj.write("unix.txt", "a\nb\n");
    for (file, wanted) in [("win.txt", "a\r\nc\r\n"), ("unix.txt", "a\nc\n")] {
        let saved = srv.admin("/api/studio-write", Some(json!({ "path": file, "content": "a\nc\n" }))).await;
        assert_eq!(saved["ok"], true, "{saved}");
        assert_eq!(srv.proj.read(file), wanted);
        // The answer lets the next save through.
        let again = json!({ "path": file, "content": "a\nc\n", "expectedHash": saved["hash"] });
        assert_eq!(srv.admin("/api/studio-write", Some(again)).await["ok"], true);
    }
}

#[tokio::test]
async fn m4_studio_refuses_to_damage_text_that_is_not_utf8() {
    let srv = start("m4", json!({}), &[]).await;
    let bytes = b"caf\xE9\n".to_vec();
    fs::write(srv.proj.path.join("old.txt"), &bytes).unwrap();
    for force in [false, true] {
        let body = json!({ "path": "old.txt", "content": "caf\u{fffd}\n!", "force": force });
        let saved = srv.admin("/api/studio-write", Some(body)).await;
        assert!(saved["ok"] == false && saved["error"].as_str().unwrap_or("").contains("UTF-8"), "{saved}");
    }
    assert_eq!(fs::read(srv.proj.path.join("old.txt")).unwrap(), bytes);
}

/// A language server that reports on a file two seconds after it is opened or changed, and at once on another one.
const SLOW_LSP: &str = r#"
let buf = Buffer.alloc(0);
const send = (m) => { const s = JSON.stringify(m); process.stdout.write(`Content-Length: ${Buffer.byteLength(s)}\r\n\r\n${s}`); };
const report = (uri, version, message) => send({ jsonrpc: '2.0', method: 'textDocument/publishDiagnostics', params: { uri, version,
  diagnostics: [{ range: { start: { line: 0, character: 0 }, end: { line: 0, character: 1 } }, severity: 1, message }] } });
process.stdin.on('data', (d) => {
  buf = Buffer.concat([buf, d]);
  for (;;) {
    const at = buf.indexOf('\r\n\r\n');
    if (at < 0) return;
    const len = Number(/Content-Length: (\d+)/i.exec(buf.subarray(0, at).toString())[1]);
    if (buf.length < at + 4 + len) return;
    const m = JSON.parse(buf.subarray(at + 4, at + 4 + len).toString());
    buf = buf.subarray(at + 4 + len);
    if (m.method === 'initialize') send({ jsonrpc: '2.0', id: m.id, result: { capabilities: {} } });
    else if (m.method === 'shutdown') send({ jsonrpc: '2.0', id: m.id, result: null });
    else if (m.method === 'exit') process.exit(0);
    else if (m.method === 'textDocument/didOpen' || m.method === 'textDocument/didChange') {
      const doc = m.params.textDocument;
      const text = m.method.endsWith('Open') ? doc.text : m.params.contentChanges[0].text;
      report('file:///elsewhere.zzz', 1, 'elsewhere');
      if (text.includes('silent')) continue;
      if (doc.version > 1) report(doc.uri, doc.version - 1, 'late report about the old text');
      setTimeout(() => report(doc.uri, doc.version, 'problem in ' + text.trim()), 2000);
    }
  }
});
"#;

#[tokio::test]
async fn m5_diagnostics_wait_for_the_file_and_never_pretend() {
    let proj = TempDir::new("m5-proj");
    proj.write("lsp.js", SLOW_LSP);
    proj.write("a.zzz", "first");
    let script = proj.path.join("lsp.js").to_string_lossy().into_owned();
    let config = json!({ "lspServers": { "slow": { "command": "node", "args": [script], "extensions": ["zzz"] } } });
    let srv = start_in("m5", proj, config, &[]).await;
    let ask = json!({ "action": "diagnostics", "path": "a.zzz" });
    let out = srv.call_tool("code_intel", ask.clone(), None).await;
    assert!(out.contains("problem in first"), "{out}");
    srv.proj.write("a.zzz", "second");
    let out = srv.call_tool("code_intel", ask.clone(), None).await;
    assert!(out.contains("problem in second") && !out.contains("old text"), "{out}");
    srv.proj.write("a.zzz", "silent");
    let out = srv.call_tool("code_intel", ask, None).await;
    assert!(out.contains("no answer yet") && !out.contains("0 diagnostics"), "{out}");
}

#[tokio::test]
async fn m8_a_patch_can_change_the_same_file_twice() {
    let srv = start("m8", json!({}), &[]).await;
    let lines: Vec<String> = (1..=20).map(|i| format!("line {i}\n")).collect();
    srv.proj.write("a.txt", &lines.concat());
    let head = "--- a/a.txt\n+++ b/a.txt\n";
    let patch = format!("{head}@@ -1,1 +1,1 @@\n-line 1\n+first\n{head}@@ -20,1 +20,1 @@\n-line 20\n+last\n");
    let out = srv.call_tool("apply_patch", json!({ "patch": patch }), None).await;
    let text = srv.proj.read("a.txt");
    assert!(text.starts_with("first\n") && text.ends_with("last\n"), "{out}: {text}");
    let _ = srv.call_tool("undo_change", json!({}), None).await;
    assert_eq!(srv.proj.read("a.txt"), lines.concat());
}

#[tokio::test]
async fn m9_one_bad_rule_does_not_switch_off_the_others() {
    let config = json!({ "rules": { "blockedPaths": "private", "readOnlyFiles": ["LOCKED.md"] } });
    let srv = start("m9", config, &[]).await;
    srv.proj.write("LOCKED.md", "x");
    let out = srv.call_tool("write_file", json!({ "path": "a.txt", "content": "x" }), None).await;
    assert!(out.contains("blockedPaths") && !srv.proj.exists("a.txt"), "{out}");
    let out = srv.call_tool("write_file", json!({ "path": "LOCKED.md", "content": "y" }), None).await;
    assert!(!out.contains("Wrote") && srv.proj.read("LOCKED.md") == "x", "{out}");

    // Repaired: writing is open again without a restart.
    let good = json!({ "rules": { "readOnlyFiles": ["LOCKED.md"] } });
    fs::write(srv.home.path.join(".easy-mcp/config.json"), good.to_string()).unwrap();
    let out = srv.call_tool("write_file", json!({ "path": "a.txt", "content": "x" }), None).await;
    assert!(out.contains("Wrote"), "{out}");
}

fn alive(pid: &str) -> bool {
    if cfg!(windows) {
        let out = Command::new("tasklist").args(["/NH", "/FI", &format!("PID eq {pid}")]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).contains(pid)
    } else {
        Command::new("kill").args(["-0", pid]).output().unwrap().status.success()
    }
}

#[tokio::test]
async fn m11_stopping_the_server_stops_its_jobs() {
    let mut srv = start("m11", json!({}), &["--enable-shell"]).await;
    let out = srv.call_tool("start_job", json!({ "command": long_command() }), None).await;
    let after = out.split("pid ").nth(1).unwrap_or_else(|| panic!("no pid in {out}"));
    let pid: String = after.trim_start_matches("Some(").chars().take_while(char::is_ascii_digit).collect();
    assert!(!pid.is_empty() && alive(&pid), "{out}");
    srv.admin("/api/shutdown", Some(json!({}))).await;
    srv.child.wait().unwrap();
    let left = alive(&pid);
    if left && cfg!(windows) {
        let _ = Command::new("taskkill").args(["/PID", &pid, "/T", "/F"]).output();
    }
    assert!(!left, "job {pid} outlived the server");
}

/// Read from the source: running the old code would have stopped the developer's own Docker and WSL.
#[test]
fn m12_stopping_the_sandbox_leaves_docker_and_wsl_running() {
    let src = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/sandbox.rs")).unwrap();
    let src = src.replace("\r\n", "\n");
    let body = &src[src.find("pub async fn stop_sandbox(").unwrap()..];
    let body = &body[..body.find("\n}").unwrap()];
    for forbidden in ["--shutdown", "taskkill", "\"desktop\""] {
        assert!(!body.contains(forbidden), "stop_sandbox still uses {forbidden}");
    }
}

#[tokio::test]
async fn m13_a_push_that_hangs_does_not_hold_the_call() {
    let proj = git_repo("m13");
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("git://127.0.0.1:{}/x", silent.local_addr().unwrap().port());
    git(&proj.path, &["remote", "add", "origin", &url]);
    git(&proj.path, &["config", "push.default", "current"]);
    let srv = start_in("m13", proj, json!({}), &[]).await;
    let begun = Instant::now();
    let (push, status) = tokio::join!(srv.call_tool("git_push", json!({}), None), async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        srv.call_tool("git_status", json!({}), None).await
    });
    assert!(push.contains("still running") && begun.elapsed() < Duration::from_secs(45), "{push}");
    assert!(status.contains("##"), "{status}");
}

#[tokio::test]
async fn m14_a_search_says_what_it_left_out() {
    let srv = start("m14", json!({}), &[]).await;
    srv.proj.write("big.log", &format!("{}\nneedle\n", "x".repeat(3 * 1024 * 1024)));
    let out = srv.call_tool("search_files", json!({ "query": "needle" }), None).await;
    assert!(out.contains("Incomplete") && out.contains("big.log"), "{out}");
    for i in 0..1005 {
        srv.proj.write(&format!("many/{i}.txt"), "word");
    }
    let out = srv.call_tool("find_files", json!({ "pattern": "*.txt" }), None).await;
    assert!(out.contains("Incomplete"), "{}", &out[out.len().saturating_sub(200)..]);
    let out = srv.call_tool("search_files", json!({ "query": "word", "max_results": 5 }), None).await;
    assert!(out.contains("stopped at 5 results"), "{out}");
    let out = srv.call_tool("search_files", json!({ "query": "word", "path": "many", "glob": "1.txt" }), None).await;
    assert!(out.contains("1.txt:1") && !out.contains("Incomplete"), "{out}");
}

#[tokio::test]
async fn m15_git_diff_hides_protected_files() {
    let proj = git_repo("m15");
    proj.write(".env", "KEY=old\n");
    proj.write("private/a.txt", "old\n");
    git(&proj.path, &["add", "-f", "."]);
    git(&proj.path, &["commit", "-q", "-m", "tracked"]);
    proj.write(".env", "KEY=hunter2\n");
    proj.write("private/a.txt", "classified\n");
    proj.write("code.txt", "visible\n");
    let srv = start_in("m15", proj, json!({ "rules": { "blockedPaths": ["private"] } }), &[]).await;
    let out = srv.call_tool("git_diff", json!({}), None).await;
    assert!(out.contains("+visible") && !out.contains("hunter2") && !out.contains("classified"), "{out}");
    assert!(out.contains("not shown") && out.contains(".env"), "{out}");
    let out = srv.call_tool("git_diff", json!({ "path": ".env" }), None).await;
    assert!(!out.contains("hunter2"), "{out}");
    let out = srv.call_tool("git_diff", json!({ "path": "code.txt" }), None).await;
    assert!(out.contains("+visible") && !out.contains("not shown"), "{out}");
}

#[tokio::test]
async fn m16_a_slow_hook_is_stopped_and_cannot_hold_a_write() {
    let proj = TempDir::new("m16-proj");
    // Stopped after 1 s; ending a whole process tree takes Windows several seconds on a busy computer.
    let slow = if cfg!(windows) { "ping -n 13 127.0.0.1 >nul & echo late>late.txt" } else { "sleep 12; echo late > late.txt" };
    let hook = json!([{ "matcher": "Write", "hooks": [{ "type": "command", "command": slow, "timeout": 1 }] }]);
    proj.write(".claude/settings.json", &json!({ "hooks": { "PostToolUse": hook } }).to_string());
    let srv = start_in("m16", proj, json!({}), &[]).await;
    // The hook gets the list of files: this one is longer than the pipe it never reads.
    let files: Vec<Value> = (0..700).map(|i| json!({ "path": format!("{}{i}.txt", "f".repeat(110)), "content": "x" })).collect();
    let begun = Instant::now();
    let out = srv.call_tool("write_files", json!({ "files": files }), None).await;
    let hook_time = out.contains("timed out");
    assert!(hook_time, "{:?} {}", begun.elapsed(), out.chars().take(300).collect::<String>());
    assert!(begun.elapsed() < Duration::from_secs(11), "stopping it took {:?}", begun.elapsed());
    tokio::time::sleep(Duration::from_secs(14).saturating_sub(begun.elapsed())).await;
    assert!(!srv.proj.exists("late.txt"), "the hook went on after its time limit");
}

/// Unix only: on Windows a file link needs a privilege the test cannot count on.
#[cfg(unix)]
#[tokio::test]
async fn b1_a_link_to_a_missing_file_outside_is_refused() {
    let srv = start("b1", json!({}), &[]).await;
    let outside = TempDir::new("b1-outside");
    std::os::unix::fs::symlink(outside.path.join("new.txt"), srv.proj.path.join("link.txt")).unwrap();
    let out = srv.call_tool("write_file", json!({ "path": "link.txt", "content": "x" }), None).await;
    assert!(out.contains("escapes") && !outside.exists("new.txt"), "{out}");
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(files_under(&path));
        } else {
            out.push(path);
        }
    }
    out
}

#[tokio::test]
async fn b2_the_history_keeps_links_as_links() {
    let srv = start("b2", json!({}), &[]).await;
    let outside = TempDir::new("b2-outside");
    outside.write("theirs.txt", "outside");
    srv.proj.write("dir/mine.txt", "mine");
    link_dir(&outside.path, &srv.proj.path.join("dir/link"));
    let is_link = |p: &str| srv.proj.path.join(p).symlink_metadata().is_ok_and(|m| m.file_type().is_symlink());

    let out = srv.call_tool("delete_path", json!({ "path": "dir" }), None).await;
    assert!(out.contains("Deleted") && outside.read("theirs.txt") == "outside", "{out}");
    let out = srv.call_tool("undo_change", json!({}), None).await;
    assert!(srv.proj.exists("dir/mine.txt") && srv.proj.read("dir/mine.txt") == "mine", "{out}");
    assert!(is_link("dir/link"), "the link came back as a folder");
    assert_eq!(srv.proj.read("dir/link/theirs.txt"), "outside");
}

#[tokio::test]
async fn b3_accents_survive_long_output() {
    let srv = start("b3", json!({}), &["--enable-shell"]).await;
    let text = format!("x{}", "\u{e9}".repeat(20_000));
    srv.proj.write("long.txt", &text);
    let cmd = if cfg!(windows) { "type long.txt" } else { "cat long.txt" };
    let _ = srv.call_tool("start_job", json!({ "command": cmd }), None).await;
    let mut out = String::new();
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        out.push_str(&srv.call_tool("job_status", json!({ "id": "job-1" }), None).await);
        if out.contains("exit") {
            break;
        }
    }
    let odd: Vec<char> = out.chars().filter(|c| !c.is_ascii() && *c != '\u{e9}' && !"—…".contains(*c)).take(5).collect();
    assert!(out.contains('\u{e9}') && odd.is_empty(), "{odd:?}");
}

#[tokio::test]
async fn b4_stopping_a_finished_job_keeps_its_result() {
    let srv = start("b4", json!({}), &["--enable-shell"]).await;
    let _ = srv.call_tool("start_job", json!({ "command": "echo done" }), None).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let out = srv.call_tool("stop_job", json!({ "id": "job-1" }), None).await;
    assert!(out.contains("already ended"), "{out}");
    let out = srv.call_tool("list_jobs", json!({}), None).await;
    assert!(out.contains("[exited]"), "{out}");
}

#[tokio::test]
async fn b5_a_commit_leaves_new_secrets_out() {
    let srv = start_in("b5", git_repo("b5"), json!({}), &[]).await;
    srv.proj.write(".env", "KEY=hunter2\n");
    srv.proj.write("sub/server.pem", "x\n");
    srv.proj.write("new.txt", "x\n");
    let out = srv.call_tool("git_commit", json!({ "message": "work" }), None).await;
    let tracked = git(&srv.proj.path, &["ls-files"]);
    assert!(tracked.contains("new.txt") && !tracked.contains(".env") && !tracked.contains("server.pem"), "{out}: {tracked}");
    assert!(out.contains("Not committed") && out.contains(".env"), "{out}");
    for paths in [json!([".env"]), json!(["sub"])] {
        let _ = srv.call_tool("git_commit", json!({ "message": "more", "paths": paths }), None).await;
    }
    let tracked = git(&srv.proj.path, &["ls-files"]);
    assert!(!tracked.contains(".env") && !tracked.contains("server.pem"), "{tracked}");
}

#[tokio::test]
async fn b6_read_only_mode_creates_no_worktree() {
    let srv = start_in("b6", git_repo("b6"), json!({}), &["--read-only"]).await;
    let s = srv.session("Agent").await;
    let enter = json!({ "action": "enter", "name": "task" });
    let out = srv.call_tool("manage_worktree", enter.clone(), Some(&s)).await;
    assert!(out.contains("Read-only") && !srv.proj.exists(".rebound-worktrees"), "{out}");
    let calls = json!({ "calls": [{ "tool": "manage_worktree", "arguments": enter }] });
    let out = srv.call_tool("batch_read", calls, Some(&s)).await;
    assert!(!srv.proj.exists(".rebound-worktrees"), "{out}");
    let out = srv.call_tool("manage_worktree", json!({ "action": "status" }), Some(&s)).await;
    assert!(out.contains("main working tree"), "{out}");
}

#[tokio::test]
async fn b7_and_b8_edits_never_mix_line_endings() {
    let srv = start("b7", json!({}), &[]).await;
    srv.proj.write("win.txt", "a\r\nb\r\nc\r\n");
    let _ = srv.call_tool("edit_file", json!({ "path": "win.txt", "old_text": "b", "new_text": "b1\nb2" }), None).await;
    assert_eq!(srv.proj.read("win.txt"), "a\r\nb1\r\nb2\r\nc\r\n");

    srv.proj.write("mixed.txt", "a\nb\r\nc\nd\n");
    let patch = "--- a/mixed.txt\n+++ b/mixed.txt\n@@ -1,4 +1,5 @@\n a\n-b\n+B\n+B2\n c\n d\n";
    let out = srv.call_tool("apply_patch", json!({ "patch": patch }), None).await;
    assert_eq!(srv.proj.read("mixed.txt"), "a\nB\r\nB2\r\nc\nd\n", "{out}");
    srv.proj.write("end.txt", "a\r\nb");
    let patch = "--- a/end.txt\n+++ b/end.txt\n@@ -1,2 +1,3 @@\n a\n b\n+c\n";
    let _ = srv.call_tool("apply_patch", json!({ "patch": patch }), None).await;
    assert_eq!(srv.proj.read("end.txt"), "a\r\nb\r\nc");
}

#[tokio::test]
async fn b9_set_project_applies_the_settings_of_the_new_project() {
    let other = TempDir::new("b9-other");
    let key = common::norm_path_str(&fs::canonicalize(&other.path).unwrap());
    let config = json!({ "projects": { key: { "readOnly": true, "disableShell": true } }, "disableShell": false });
    let srv = start("b9", config, &["--dangerously-skip-jail"]).await;
    let out = srv.call_tool("set_project", json!({ "path": other.path.to_string_lossy() }), None).await;
    let write = srv.call_tool("write_file", json!({ "path": "a.txt", "content": "x" }), None).await;
    assert!(write.contains("Read-only") && !other.exists("a.txt"), "{out} / {write}");
    let run = srv.call_tool("execute_command", json!({ "command": "echo ran" }), None).await;
    assert!(!run.contains("ran\n") && !run.contains("exit 0"), "{run}");
}

#[tokio::test]
async fn b10_an_approval_that_cannot_be_saved_says_so() {
    let srv = start("b10", json!({}), &[]).await;
    let docs = TempDir::new("b10-docs");
    let ask = json!({ "kind": "folder", "target": docs.path.to_string_lossy(), "reason": "x" });
    let _ = srv.call_tool("request_access", ask, None).await;
    let file = srv.home.path.join(".easy-mcp/config.json");
    fs::write(&file, "{ broken").unwrap();
    let decided = srv.admin("/api/access-requests/decide", Some(json!({ "id": "req-1", "decision": "always" }))).await;
    assert!(decided["success"] == false && decided["error"].as_str().unwrap_or("").contains("not saved"), "{decided}");
    let tunnel = srv.admin("/api/set-tunnel", Some(json!({ "mode": "none" }))).await;
    assert!(tunnel["error"].as_str().unwrap_or("").contains("not saved"), "{tunnel}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "{ broken");
}

#[tokio::test]
async fn b11_a_damaged_plan_file_is_kept() {
    let srv = start("b11", json!({}), &[]).await;
    let plan = json!({ "action": "set", "goal": "g", "steps": [{ "id": "1", "title": "t", "status": "pending" }] });
    let out = srv.call_tool("plan_manage", plan.clone(), None).await;
    let history = srv.home.path.join(".easy-mcp/historique");
    let file = files_under(&history).into_iter().find(|p| p.ends_with("plans.json")).unwrap_or_else(|| panic!("no plans.json: {out}"));
    let damaged = "{ \"goal\": \"a week of plans\"";
    fs::write(&file, damaged).unwrap();
    let other = TempDir::new("b11-other");
    for dir in [&other.path, &srv.proj.path] {
        srv.admin("/api/set-project", Some(json!({ "path": dir.to_string_lossy() }))).await;
    }
    let _ = srv.call_tool("plan_manage", plan, None).await;
    let kept = files_under(&history).iter().any(|p| fs::read_to_string(p).is_ok_and(|t| t == damaged));
    assert!(kept, "the damaged plans were overwritten");
}

struct Ui {
    child: Child,
    base: String,
    token: String,
}

impl Ui {
    fn start(home: &Path) -> Self {
        let mut cmd = Command::new(easy_mcp_bin());
        cmd.args(["ui", "--no-browser"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        for name in ["REBOUND_MCP_HOME", "EASY_MCP_HOME", "REBOUND_MCP_DEBUG", "EASY_MCP_DEBUG"] {
            cmd.env_remove(name);
        }
        for name in ["HOME", "USERPROFILE", "XDG_DATA_HOME", "XDG_CONFIG_HOME", "LOCALAPPDATA", "APPDATA"] {
            cmd.env(name, home);
        }
        let mut child = cmd.env("EASY_MCP_NO_TS_BOUNCE", "1").spawn().unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        let url = url::Url::parse(line.trim()).expect("no UI address");
        let token = url.query_pairs().find(|(k, _)| k == "t").expect("no UI token").1.to_string();
        let base = format!("http://127.0.0.1:{}", url.port().unwrap());
        Self { child, base, token }
    }

    async fn post(&self, path: &str, body: Value) -> Value {
        let req = reqwest::Client::new().post(format!("{}{path}", self.base)).header("X-Token", &self.token);
        req.json(&body).send().await.unwrap().json().await.unwrap()
    }
}

impl Drop for Ui {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[tokio::test]
async fn sup_m10_moving_the_data_folder_takes_everything_along() {
    let home = TempDir::new("supm10-home");
    let ui = Ui::start(&home.path);
    let files = [
        "ext-token",
        "update-prefs.json",
        "account-guard.json",
        "recordings/film-1/meta.json",
        "transcripts/session-a.jsonl",
        "historique/0123456789abcdef/sessions/s.json",
    ];
    for f in files {
        home.write(&format!(".easy-mcp/{f}"), "kept");
    }
    let target = home.path.join("moved");
    let out = ui.post("/api/data-dir", json!({ "path": target.to_string_lossy(), "migrate": true })).await;
    assert_eq!(out["ok"], true, "{out}");
    for f in files {
        assert_eq!(fs::read_to_string(target.join(f)).unwrap_or_default(), "kept", "{f}");
    }
}

#[tokio::test]
async fn sup_m11_a_damaged_project_list_is_never_overwritten() {
    let home = TempDir::new("supm11-home");
    let damaged = "[{ \"id\": \"one\", \"slug\": \"public-link\", ";
    home.write(".easy-mcp/permanent-instances.json", damaged);
    let ui = Ui::start(&home.path);
    let dir = TempDir::new("supm11-dir");
    let add = json!({ "nom": "ajouter-permanente", "dossier": dir.path.to_string_lossy(), "slug": "x", "demarrer": false });
    let out = ui.post("/api/action", add).await;
    assert!(out["ok"] == false && out["message"].as_str().unwrap_or("").contains("permanent-instances.json"), "{out}");
    assert_eq!(home.read(".easy-mcp/permanent-instances.json"), damaged);
}
