//! `web_agent_sessions` and `browser_upload` through the browser extension, from the MCP client to
//! the commands the browser receives. The app and the browser are played by the test: every tab is
//! named by its `ext:` id, so no browser of this computer is looked for.
mod common;

use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use common::{ServerOptions, TempDir, TestServer};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

type Answer = Arc<dyn Fn(&Value) -> Value + Send + Sync>;

#[derive(Clone)]
struct FakeApp {
    seen: Arc<Mutex<Vec<Value>>>,
    answer: Answer,
}

impl FakeApp {
    fn count(&self, kind: &str) -> usize {
        self.seen.lock().unwrap().iter().filter(|c| c["type"] == kind).count()
    }
}

/// One Gemini tab in one browser, unless the test answers otherwise.
fn usual(cmd: &Value) -> Value {
    let result = match cmd["type"].as_str().unwrap_or("") {
        "EXT_LIST_TABS" => json!({ "tabs": [{
            "targetId": "ext:c1:7", "browserContextId": "w1", "browser": "Chrome",
            "title": "Google Gemini", "url": "https://gemini.google.com/app/abc",
        }] }),
        "EXT_OPEN_TAB" => json!({ "targetId": "ext:c1:8", "browserContextId": "w1" }),
        "EXT_WAIT_READY" => json!({ "ready": true, "composerReady": true }),
        "EXT_SEND_PROMPT" => json!({ "ok": true, "submitVerified": true }),
        _ => json!({ "ok": true }),
    };
    json!({ "ok": true, "result": result })
}

async fn on_command(State(app): State<FakeApp>, Json(body): Json<Value>) -> Json<Value> {
    if body["probeOnly"] == true {
        return Json(json!({ "ok": true, "clients": [{ "clientId": "c1", "browser": "Chrome", "streamConnected": true }] }));
    }
    let cmd = body["command"].clone();
    app.seen.lock().unwrap().push(cmd.clone());
    Json((app.answer)(&cmd))
}

async fn start(name: &str, proj: TempDir, answer: impl Fn(&Value) -> Value + Send + Sync + 'static) -> (TestServer, FakeApp) {
    let app = FakeApp { seen: Arc::default(), answer: Arc::new(answer) };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let router = Router::new().route("/api/aistudio/ext-command", post(on_command)).with_state(app.clone());
    tokio::spawn(async move { axum::serve(listener, router).await });
    let srv = TestServer::start_with(name, proj, ServerOptions::default()).await;
    let record = json!({ "pid": std::process::id(), "port": port, "token": "test" }).to_string();
    srv.home.write("easy-mcp-interface.json", &record); // Windows
    srv.home.write("easy-mcp/easy-mcp-interface.json", &record); // Linux
    srv.home.write("Library/Application Support/easy-mcp/easy-mcp-interface.json", &record); // macOS
    (srv, app)
}

async fn call(srv: &TestServer, tool: &str, args: Value) -> (bool, String) {
    let r = srv.rpc("tools/call", json!({ "name": tool, "arguments": args }), None).await;
    let text = r.body["result"]["content"][0]["text"].as_str().map_or_else(|| r.body.to_string(), String::from);
    (r.body["result"]["isError"] == true, text)
}

fn failing(kind: &'static str, error: &'static str) -> impl Fn(&Value) -> Value + Send + Sync + 'static {
    move |cmd| {
        if cmd["type"] == kind { json!({ "ok": false, "error": error }) } else { usual(cmd) }
    }
}

const LOST: &str = "State unknown: the browser took the command but did not answer in time.";

#[tokio::test]
async fn a_prompt_perhaps_sent_is_told_and_never_sent_again() {
    let (srv, app) = start("ext-unknown", TempDir::new("ext-unknown"), failing("EXT_SEND_PROMPT", LOST)).await;
    let (err, text) = call(
        &srv,
        "web_agent_sessions",
        json!({ "action": "send", "target_id": "ext:c1:7", "force": true, "prompt": "hello" }),
    )
    .await;
    assert!(err && text.contains("State unknown"), "{text}");
    let (_, text) = call(
        &srv,
        "web_agent_sessions",
        json!({ "action": "spawn", "parent_target_id": "ext:c1:7", "prompt": "hello", "require_max_effort": false }),
    )
    .await;
    let out: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
    assert_eq!(out["send"]["submitUnknown"], true, "{out}");
    assert_eq!(out["send"]["pending"], false, "not presented as still to send: {out}");
    assert_eq!(app.count("EXT_SEND_PROMPT"), 2, "one per request");
}

#[tokio::test]
async fn a_prompt_is_not_sent_with_settings_that_failed() {
    let (srv, app) = start("ext-cfg", TempDir::new("ext-cfg"), |cmd| match cmd["type"].as_str() {
        Some("EXT_CONFIGURE_TAB") if cmd["effort"] == "max" => {
            json!({ "ok": true, "result": { "observedEffort": "Thinking off", "effortApplied": false } })
        }
        Some("EXT_CONFIGURE_TAB") => json!({ "ok": false, "error": "the tab gave no result" }),
        _ => usual(cmd),
    })
    .await;
    for (effort, why) in [("high", "Settings not confirmed"), ("max", "Effort guard refused")] {
        let args = json!({ "action": "send", "target_id": "ext:c1:7", "force": true, "prompt": "hello", "effort": effort });
        let (err, text) = call(&srv, "web_agent_sessions", args).await;
        assert!(err && text.contains(why), "{effort}: {text}");
    }
    assert_eq!(app.count("EXT_SEND_PROMPT"), 0);

    let args = json!({ "action": "configure", "target_id": "ext:c1:7", "force": true, "effort": "max", "require_max_effort": false });
    let (_, text) = call(&srv, "web_agent_sessions", args).await;
    let out: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
    assert_eq!(out["ok"], false, "an effort that was not applied is not a success: {out}");
}

#[tokio::test]
async fn an_auto_continue_setting_that_failed_is_told() {
    let gone = failing("EXT_CONFIGURE_TAB", "the tab gave no result");
    let (srv, _app) = start("ext-auto", TempDir::new("ext-auto"), gone).await;
    let args = json!({ "action": "send", "target_id": "ext:c1:7", "force": true, "prompt": "hello", "max_turns": 5 });
    let (err, text) = call(&srv, "web_agent_sessions", args).await;
    let out: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
    assert!(!err && out["promptSubmitted"] == true, "{out}");
    assert_eq!(out["autoContinue"]["ok"], false, "{out}");
    assert!(out["autoContinue"]["error"].as_str().unwrap().contains("no result"), "{out}");
}

#[tokio::test]
async fn a_child_already_closed_is_forgotten() {
    let (srv, app) = start("ext-close", TempDir::new("ext-close"), usual).await;
    let spawn = json!({ "action": "spawn", "parent_target_id": "ext:c1:7", "require_max_effort": false });
    let (err, text) = call(&srv, "web_agent_sessions", spawn).await;
    assert!(!err, "{text}");
    // The browser no longer lists the child: it was closed by hand.
    let (err, text) = call(&srv, "web_agent_sessions", json!({ "action": "close", "target_id": "ext:c1:8" })).await;
    assert_eq!(app.count("EXT_CLOSE_TAB"), 0);
    // The list already dropped it, or `close` does: never "tab not found" for ever.
    assert!(!err && text.contains("alreadyClosed"), "{text}");
}

#[tokio::test]
async fn an_unknown_surface_is_refused() {
    let (srv, app) = start("ext-surface", TempDir::new("ext-surface"), usual).await;
    let args = json!({ "action": "spawn", "parent_target_id": "ext:c1:7", "surface": "gemnii" });
    let (err, text) = call(&srv, "web_agent_sessions", args).await;
    assert!(err && text.contains("Unknown surface 'gemnii'"), "{text}");
    assert_eq!(app.count("EXT_OPEN_TAB"), 0);
}

#[tokio::test]
async fn an_account_alert_read_in_a_tab_stops_the_next_prompt() {
    let (srv, app) = start("ext-guard", TempDir::new("ext-guard"), |cmd| match cmd["type"].as_str() {
        Some("EXT_READ_TAB") => json!({ "ok": true, "result": {
            "status": "idle", "accountRisk": { "kind": "account_suspended", "reason": "banner" }
        } }),
        _ => usual(cmd),
    })
    .await;
    let (err, text) = call(&srv, "web_agent_sessions", json!({ "action": "status", "target_id": "ext:c1:7" })).await;
    assert!(!err, "{text}");
    let send = json!({ "action": "send", "target_id": "ext:c1:7", "force": true, "prompt": "hello" });
    let (err, text) = call(&srv, "web_agent_sessions", send).await;
    assert!(err, "{text}");
    assert_eq!(app.count("EXT_SEND_PROMPT"), 0);
}

#[tokio::test]
async fn files_too_large_or_perhaps_sent_are_told() {
    let proj = TempDir::new("ext-upload");
    proj.write("small.txt", "hello");
    for name in ["a.bin", "b.bin"] {
        proj.write(name, &"x".repeat(7 * 1024 * 1024));
    }
    let (srv, app) = start("ext-upload", proj, failing("EXT_UPLOAD_FILES", LOST)).await;
    let upload = |paths: Value| json!({ "paths": paths, "target_id": "ext:c1:7" });
    let (err, text) = call(&srv, "browser_upload", upload(json!(["a.bin", "b.bin"]))).await;
    assert!(err && text.contains("nothing was sent"), "{text}");
    assert_eq!(app.count("EXT_UPLOAD_FILES"), 0);
    let (err, text) = call(&srv, "browser_upload", upload(json!(["small.txt"]))).await;
    assert!(err && text.contains("State unknown"), "{text}");
    assert_eq!(app.count("EXT_UPLOAD_FILES"), 1);
}
