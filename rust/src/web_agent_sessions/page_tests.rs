//! The page scripts run for real, in a browser without a window and with a throwaway profile, on
//! local pages only. The extension copy (`background.js`) runs in the same page, its `chrome` API
//! and its network replaced: it can never reach the rebound-mcp of this computer.
use super::*;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

struct Page {
    cdp: CdpClient,
    sid: String,
    ep: CdpEndpoint,
    child: Child,
    profile: PathBuf,
}

impl Drop for Page {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

fn browser_binary() -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    for var in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"] {
        if let Ok(base) = std::env::var(var) {
            for exe in [
                r"Google\Chrome\Application\chrome.exe",
                r"Microsoft\Edge\Application\msedge.exe",
                r"BraveSoftware\Brave-Browser\Application\brave.exe",
            ] {
                found.push(PathBuf::from(&base).join(exe));
            }
        }
    }
    for p in [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
        "/usr/bin/google-chrome",
        "/usr/bin/google-chrome-stable",
    ] {
        found.push(PathBuf::from(p));
    }
    found.into_iter().find(|p| p.is_file())
}

const WAIT: Duration = Duration::from_secs(20);
/// The first browser of a freshly started computer takes its time (over 20 s seen on a build machine).
const START_WAIT: Duration = Duration::from_secs(90);
/// A page of its own: `about:blank` looks loaded before the browser really opens it, which then
/// wipes what the test has written (seen on a slow Mac).
const START: &str = "data:text/html,%3Ctitle%3Eready%3C/title%3E";

/// Port of a small web server for the tests: a page that loads keeps its address, while one that
/// could not be reached loses it a moment later.
fn local_site() -> u16 {
    static PORT: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
    *PORT.get_or_init(|| {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                std::thread::spawn(move || {
                    let _ = s.read(&mut [0u8; 4096]);
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 11\r\nConnection: close\r\n\r\n<p>site</p>");
                });
            }
        });
        port
    })
}

impl Page {
    /// `None` when no browser is installed.
    async fn open(html: &str) -> Option<Self> {
        let Some(exe) = browser_binary() else {
            eprintln!("[skip] No Chromium browser found for the page tests.");
            return None;
        };
        let profile = std::env::temp_dir().join(format!("rebound-page-{:016x}", rand::random::<u64>()));
        std::fs::create_dir_all(&profile).unwrap();
        let child = Command::new(exe)
            .args(["--headless=new", "--disable-gpu", "--no-first-run", "--no-default-browser-check"])
            .args(["--disable-extensions", "--remote-debugging-port=0", "--window-size=1200,900"])
            // Sites in `.test` are served here, no other is ever reached.
            .arg(format!("--host-resolver-rules=MAP *.test 127.0.0.1:{}, MAP * ~NOTFOUND", local_site()))
            .args(if cfg!(target_os = "linux") { &["--no-sandbox", "--disable-dev-shm-usage"][..] } else { &[] })
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg(START)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("browser");
        let started = Instant::now();
        let ep = loop {
            let raw = std::fs::read_to_string(profile.join("DevToolsActivePort")).unwrap_or_default();
            let mut lines = raw.lines();
            if let (Some(Ok(port)), Some(ws)) = (lines.next().map(str::parse::<u16>), lines.next()) {
                break CdpEndpoint {
                    browser: "Chrome".into(),
                    port,
                    ws_path: ws.to_string(),
                    source: "test".into(),
                    pid: None,
                    profiles: Vec::new(),
                    window_titles: Vec::new(),
                };
            }
            assert!(started.elapsed() < START_WAIT, "the browser did not start");
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        let mut cdp = CdpClient::connect_for_endpoint(&ep).await.unwrap();
        let tid = loop {
            let got = cdp.send_cmd(None, "Target.getTargets", json!({}), WAIT).await.unwrap();
            let page = got["targetInfos"].as_array().and_then(|a| a.iter().find(|t| t["type"] == "page").cloned());
            if let Some(t) = page {
                break t["targetId"].as_str().unwrap().to_string();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        let sid = attach_tab(&mut cdp, &tid, WAIT, true).await.unwrap();
        let mut page = Self { cdp, sid, ep, child, profile };
        // Four cold browsers at once: the page is as slow as the start, and a page asked too early can be lost, so ask again.
        let (started, mut asked) = (Instant::now(), Instant::now());
        loop {
            let seen = page.eval("document.title + document.readyState + ' ' + location.href").await;
            if seen.as_str().is_some_and(|s| s.starts_with("readycomplete ")) {
                break;
            }
            assert!(started.elapsed() < START_WAIT, "the first page did not load: {seen}");
            if asked.elapsed() > Duration::from_secs(10) {
                asked = Instant::now();
                let _ = page.cdp.send_cmd(Some(&page.sid), "Page.navigate", json!({ "url": START }), WAIT).await;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        page.eval(&format!("(() => {{ document.open(); document.write({}); document.close(); return 1; }})()", json!(html)))
            .await;
        for _ in 0..100 {
            if page.eval("document.readyState").await == "complete" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Some(page)
    }

    async fn eval(&mut self, js: &str) -> Value {
        self.cdp.eval_json(&self.sid, js, WAIT).await.unwrap()
    }

    /// Runs one command of the extension, on this page.
    async fn ext(&mut self, cmd: Value) -> Value {
        let source = [
            include_str!("../../../extensions/aistudio-bridge/protocol.js"),
            include_str!("../../../extensions/aistudio-bridge/background.js"),
        ]
        .join("\n;\n");
        let js = format!(
            r#"(async () => {{
  if (!globalThis.__run) {{
    const any = () => new Proxy(function () {{}}, {{ get: (t, k) => (k === 'then' ? undefined : any()), apply: () => Promise.resolve({{}}) }});
    const scripting = {{ executeScript: async s => [{{ result: globalThis.__noResult ? undefined : await s.func(...s.args) }}] }};
    const chrome = new Proxy({{}}, {{ get: (t, k) => (k === 'scripting' ? scripting : any()) }});
    const fetch = () => Promise.reject(new Error('offline'));
    const EventSource = function () {{ this.close = () => {{}}; this.addEventListener = () => {{}}; }};
    const importScripts = undefined;
    globalThis.__run = new Function('chrome', 'fetch', 'EventSource', 'importScripts', {} + '\nreturn handleExtensionBridgeCommand;')(chrome, fetch, EventSource, importScripts);
  }}
  try {{ return await globalThis.__run({}); }} catch (e) {{ return {{ ok: false, error: 'threw: ' + (e.stack || e) }}; }}
}})()"#,
            json!(source),
            cmd
        );
        self.eval(&js).await
    }

    /// The page as both transports read it.
    async fn read(&mut self, surface: WebSurfaceKind, max: usize) -> [Value; 2] {
        let cdp = self.eval(&js_inspect_tab_script(surface, max)).await;
        let ext = self
            .ext(json!({ "type": "EXT_READ_TAB", "tabId": 1, "surface": surface.as_str(), "maxChars": max }))
            .await;
        assert_eq!(ext["ok"], true, "{ext}");
        [cdp, ext["result"].clone()]
    }
}

#[tokio::test]
async fn an_answer_is_read_with_its_lines_and_its_end() {
    let long = "x".repeat(900);
    let html = format!(
        "<div class=\"font-claude-response\"><p>{long}</p><pre>def f():\n    return 1\n</pre><p>THE END \u{1F600}</p></div>"
    );
    let Some(mut page) = Page::open(&html).await else { return };
    for (from, got) in ["cdp", "extension"].iter().zip(page.read(WebSurfaceKind::ClaudeWeb, 300).await) {
        let reply = got["lastReply"].as_str().unwrap();
        assert!(reply.contains("def f():\n    return 1"), "{from} lost the lines: {reply:?}");
        assert!(reply.ends_with("THE END \u{1F600}"), "{from} lost the end: {reply:?}");
        assert!(reply.chars().count() <= 300, "{from}");
    }
}

#[tokio::test]
async fn a_chat_text_is_never_an_account_alert() {
    let said = "Your account has been suspended, what should I do now?";
    let html = format!(
        r#"<nav><div class="notice-item">{said}</div></nav>
        <div class="error-wrap"><div class="font-user-message">{said}</div></div>
        <div data-message-author-role="user"><div class="warning-text">{said}</div></div>
        <div class="banner-box"><div contenteditable="true">{said}</div></div>"#
    );
    let Some(mut page) = Page::open(&html).await else { return };
    for got in page.read(WebSurfaceKind::ClaudeWeb, 300).await {
        assert_eq!(got["accountRisk"], Value::Null, "{got}");
    }
    page.eval("(() => { const d = document.createElement('div'); d.setAttribute('role', 'alert'); d.textContent = 'Your account has been suspended.'; document.body.append(d); return 1; })()").await;
    for got in page.read(WebSurfaceKind::ClaudeWeb, 300).await {
        assert_eq!(got["accountRisk"]["kind"], "account_suspended", "a real notice is still seen: {got}");
    }
}

/// A chat page: `sent` counts the messages gone, `stops` the clicks on Stop.
fn chat(composer: &str, buttons: &str) -> String {
    format!(
        r#"<main style="height:300px"></main>
        <div class="ProseMirror" contenteditable="true" style="width:500px;height:60px">{composer}</div>{buttons}
        <script>window.sent = 0; window.stops = 0; const box = document.querySelector('.ProseMirror');
        function send() {{ window.sent++; box.textContent = ''; }}</script>"#
    )
}
const SEND: &str = r#"<button aria-label="Send message" style="width:60px;height:40px" onclick="send()">Go</button>"#;
const STOP: &str = r#"<button aria-label="Stop response" type="submit" style="width:60px;height:40px" onclick="window.stops++">X</button>"#;

/// Sends the same prompt by the two transports, each on a fresh page.
async fn send_both(html: &str) -> Option<Vec<(Result<Value, String>, Value)>> {
    let mut out = Vec::new();
    for ext in [false, true] {
        let mut page = Page::open(html).await?;
        let res = if ext {
            let r = page
                .ext(json!({ "type": "EXT_SEND_PROMPT", "tabId": 1, "surface": "claude_web", "prompt": "Please continue the work" }))
                .await;
            if r["ok"] == true { Ok(r) } else { Err(r["error"].to_string()) }
        } else {
            let sid = page.sid.clone();
            send_prompt_to_tab(&mut page.cdp, &sid, WebSurfaceKind::ClaudeWeb, "Please continue the work", WAIT)
                .await
                .map_err(|e| format!("{e:#}"))
        };
        let state = page.eval("({ sent, stops, text: box.innerText.trim() })").await;
        out.push((res, state));
    }
    Some(out)
}

#[tokio::test]
async fn a_prompt_is_sent_once_on_a_free_page() {
    let Some(got) = send_both(&chat("", SEND)).await else { return };
    for (res, state) in got {
        assert!(res.is_ok(), "{res:?}");
        assert_eq!(state["sent"], 1, "{state}");
    }
}

#[tokio::test]
async fn a_prompt_is_refused_while_the_chat_answers() {
    let Some(got) = send_both(&chat("", STOP)).await else { return };
    for (res, state) in got {
        let err = res.expect_err("the chat is busy");
        assert!(err.contains("still answering"), "{err}");
        assert_eq!(state, json!({ "sent": 0, "stops": 0, "text": "" }));
    }
}

#[tokio::test]
async fn a_draft_is_never_mixed_with_a_prompt() {
    let Some(got) = send_both(&chat("my own draft", SEND)).await else { return };
    for (res, state) in got {
        let err = res.expect_err("a draft is there");
        assert!(err.contains("composer_not_empty"), "{err}");
        assert_eq!(state, json!({ "sent": 0, "stops": 0, "text": "my own draft" }));
    }
}

#[tokio::test]
async fn a_prompt_left_in_the_box_is_not_reported_as_sent() {
    // The page starts an answer of its own and keeps the text.
    let busy = r#"<button aria-label="Send message" style="width:60px;height:40px" onclick="this.outerHTML=window.stopHtml">Go</button>"#;
    let html = chat("", busy) + &format!("<script>window.stopHtml = {};</script>", json!(STOP));
    let Some(got) = send_both(&html).await else { return };
    for (res, state) in got {
        assert!(res.is_err(), "{res:?}");
        assert_eq!(state["stops"], 0, "Stop is not a send button: {state}");
    }
}

#[tokio::test]
async fn files_only_go_to_the_input_that_was_asked_for() {
    let html = r#"<input type="file" id="other"><div class="ProseMirror" contenteditable="true">x</div>
        <script>window.drops = 0; document.addEventListener('drop', () => window.drops++);</script>"#;
    let Some(mut page) = Page::open(html).await else { return };
    let file = json!([{ "filename": "a.txt", "mimeType": "text/plain", "dataBase64": "YQ==" }]);
    let state = "({ drops, files: document.querySelector('#other') ? document.querySelector('#other').files.length : -1 })";
    let upload = |sel: &str, files: &Value| json!({ "type": "EXT_UPLOAD_FILES", "tabId": 1, "selector": sel, "files": files });

    for sel in ["#gone", ".ProseMirror"] {
        let res = page.ext(upload(sel, &file)).await;
        assert_eq!(res["ok"], false, "{sel}: {res}");
        assert_eq!(page.eval(state).await, json!({ "drops": 0, "files": 0 }), "{sel}");
    }
    let two = json!([file[0], file[0]]);
    assert_eq!(page.ext(upload("", &two)).await["ok"], false, "a single-file input");
    assert_eq!(page.ext(upload("#other", &file)).await["ok"], true);
    assert_eq!(page.eval(state).await["files"], 1);

    page.eval("(document.querySelector('#other').remove(), 1)").await;
    let res = page.ext(upload("", &file)).await;
    assert_eq!(res["ok"], false, "no input on the page: {res}");
    assert_eq!(page.eval(state).await["drops"], 0);
}

#[tokio::test]
async fn an_extension_script_without_a_result_is_an_error() {
    let Some(mut page) = Page::open(&chat("", SEND)).await else { return };
    // The browser gives no result when the tab closes or changes page meanwhile.
    page.eval("(globalThis.__noResult = true, 1)").await;
    for cmd in ["EXT_READ_TAB", "EXT_CONFIGURE_TAB", "EXT_SEND_PROMPT"] {
        let res = page.ext(json!({ "type": cmd, "tabId": 1, "surface": "claude_web", "prompt": "hello" })).await;
        assert_eq!(res["ok"], false, "{cmd}: {res}");
        assert!(res["error"].as_str().unwrap().len() > 20, "{cmd}: {res}");
    }
}

#[tokio::test]
async fn only_the_page_asked_for_is_taken_as_the_child() {
    let Some(mut page) = Page::open("<p>parent</p>").await else { return };
    let ep = page.ep.clone();
    let before: HashSet<String> =
        list_page_tabs(&mut page.cdp, &ep, WAIT).await.unwrap().into_iter().map(|t| t.target_id).collect();
    let wanted = "http://chat.test/app";
    let short = Duration::from_millis(1200);

    // The user opens a tab of their own at the same moment.
    page.cdp.send_cmd(None, "Target.createTarget", json!({ "url": "http://mine.test/" }), WAIT).await.unwrap();
    let got = poll_new_tab_after_open(&mut page.cdp, &ep, &before, "", wanted, short, WAIT).await;
    assert!(got.is_none(), "the user's tab was taken: {:?}", got.map(|t| t.url));

    let made = page.cdp.send_cmd(None, "Target.createTarget", json!({ "url": wanted }), WAIT).await.unwrap();
    let got = poll_new_tab_after_open(&mut page.cdp, &ep, &before, "", wanted, short, WAIT).await.expect("the child");
    assert_eq!(json!(got.target_id), made["targetId"]);
}

#[tokio::test]
async fn a_finished_request_leaves_no_session_on_the_tab() {
    let Some(mut page) = Page::open("<p>x</p>").await else { return };
    let made = page.cdp.send_cmd(None, "Target.createTarget", json!({ "url": "about:blank" }), WAIT).await.unwrap();
    let tid = made["targetId"].as_str().unwrap().to_string();
    // The shared connection stays open after a request: only an explicit detach frees the tab.
    let sid = attach_tab(&mut page.cdp, &tid, WAIT, true).await.unwrap();
    detach_tab(&mut page.cdp, &sid).await;
    let after = page.cdp.send_cmd(None, "Target.getTargets", json!({}), WAIT).await.unwrap();
    let info = after["targetInfos"].as_array().unwrap().iter().find(|t| t["targetId"] == tid.as_str()).unwrap().clone();
    assert_eq!(info["attached"], false, "{info}");
}

#[tokio::test]
async fn an_agent_tab_opens_in_the_profile_that_was_asked_for() {
    let Some(mut page) = Page::open("<p>the chat, in another profile</p>").await else { return };
    let ep = page.ep.clone();
    let made = page.cdp.send_cmd(None, "Target.createBrowserContext", json!({}), WAIT).await.unwrap();
    let agents = made["browserContextId"].as_str().unwrap().to_string();
    let site = "http://chat.test/prompts/new_chat";

    // Plays the browser asked to show a page in a profile, while the user opens the same site elsewhere.
    let (at, there) = (ep.clone(), agents.clone());
    let ask = |mark: &str| {
        let mark = mark.to_string();
        tokio::spawn(async move {
            let mut browser = CdpClient::connect_for_endpoint(&at).await.unwrap();
            browser.send_cmd(None, "Target.createTarget", json!({ "url": site }), WAIT).await.unwrap();
            let asked = json!({ "url": mark, "browserContextId": there });
            browser.send_cmd(None, "Target.createTarget", asked, WAIT).await.unwrap();
        });
        Ok(())
    };
    let (tid, ctx, how) = profiles::open(&mut page.cdp, &ep, "Profile 29", site, WAIT, ask).await.unwrap();
    assert_eq!((ctx.as_str(), how.as_str()), (agents.as_str(), "profile_launch"));
    // The list of tabs shows no address for a moment while the site takes the place of our page.
    let mut shown = String::new();
    for _ in 0..100 {
        let tabs = list_page_tabs(&mut page.cdp, &ep, WAIT).await.unwrap();
        shown = tabs.into_iter().find(|t| t.target_id == tid && t.browser_context_id == agents).map(|t| t.url).unwrap_or_default();
        if shown == site {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(shown, site);

    // The profile is known now: the next tab opens behind that page, the browser is not asked again.
    let again = |_: &str| panic!("the browser was asked again");
    let (second, ctx, how) = profiles::open(&mut page.cdp, &ep, "Profile 29", site, WAIT, again).await.unwrap();
    assert_ne!(second, tid);
    assert_eq!((ctx.as_str(), how.as_str()), (agents.as_str(), "profile_anchor_background"));
}

#[tokio::test]
async fn a_tab_that_cannot_open_in_its_profile_opens_nowhere() {
    let Some(mut page) = Page::open("<p>x</p>").await else { return };
    let ep = page.ep.clone();
    let before = list_page_tabs(&mut page.cdp, &ep, WAIT).await.unwrap().len();
    let refused = |_: &str| anyhow::bail!("no such program");
    let got = profiles::open(&mut page.cdp, &ep, "Profile 29", "https://aistudio.google.com/", WAIT, refused).await;
    assert!(got.unwrap_err().to_string().contains("no such program"));
    assert_eq!(list_page_tabs(&mut page.cdp, &ep, WAIT).await.unwrap().len(), before);
}

#[tokio::test]
async fn a_profile_that_does_not_exist_never_becomes_a_tab_beside_the_chat() {
    let Some(mut page) = Page::open("<p>the chat</p>").await else { return };
    let ep = page.ep.clone();
    // A browser that only shows our own start page is not taken for the user's.
    let chat = page.cdp.send_cmd(None, "Target.createTarget", json!({ "url": "http://chat.test/" }), WAIT).await.unwrap();
    let before = list_page_tabs(&mut page.cdp, &ep, WAIT).await.unwrap();
    let args = json!({
        "action": "spawn", "surface": "ai_studio", "profile": "Nobody here",
        "cdp_port": ep.port, "parent_target_id": chat["targetId"],
    });
    // A computer busy starting several browsers may not get their answer in time: ask again.
    let started = Instant::now();
    let err = loop {
        let got = execute_web_agent_sessions(&args, &WebSessionContext::default(), WAIT).await;
        let err = got.expect_err("the tab must not open").to_string();
        if !err.starts_with("No Chromium CDP endpoint") || started.elapsed() > START_WAIT {
            break err;
        }
    };
    assert!(err.contains("has a profile named 'Nobody here'"), "{err}");
    assert_eq!(list_page_tabs(&mut page.cdp, &ep, WAIT).await.unwrap().len(), before.len());
}
