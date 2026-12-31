mod common;

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Query, State};
use axum::response::Html;
use axum::routing::get;
use axum::Router;
use serde::Deserialize;
use serde_json::json;

use common::{free_port, ServerOptions, TempDir, TestServer};

#[derive(Default)]
struct UploadEvents {
    static_uploads: Vec<(String, String)>,
    dynamic_uploads: Vec<(String, String)>,
}

#[derive(Deserialize)]
struct ReportQuery {
    kind: String,
    name: String,
    body: String,
}

const TEST_PAGE_HTML: &str = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>Rebound Upload Test Page</title></head>
<body>
  <h1>Background CDP Upload Test</h1>
  <input id="static-input" type="file" multiple />
  <button id="dynamic-btn" type="button">Upload to Colab</button>
  <script>
    async function report(kind, files) {
      const names = Array.from(files).map(f => f.name).join(',');
      const texts = [];
      for (const f of files) {
        texts.push(await f.text());
      }
      await fetch('/report?kind=' + encodeURIComponent(kind)
        + '&name=' + encodeURIComponent(names)
        + '&body=' + encodeURIComponent(texts.join('|')));
    }

    document.getElementById('static-input').addEventListener('change', (e) => {
      report('static', e.target.files);
    });

    // Simulates Google Colab / Google Drive: dynamically creates a detached <input type="file"> on click.
    document.getElementById('dynamic-btn').addEventListener('click', () => {
      const inp = document.createElement('input');
      inp.type = 'file';
      inp.addEventListener('change', (e) => {
        report('dynamic', e.target.files);
      });
      inp.click();
    });
  </script>
</body>
</html>
"#;

fn find_chromium_binary() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    #[cfg(target_os = "windows")]
    {
        for env_var in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"] {
            if let Ok(base) = std::env::var(env_var) {
                let b = PathBuf::from(base);
                candidates.push(b.join(r"Google\Chrome\Application\chrome.exe"));
                candidates.push(b.join(r"Microsoft\Edge\Application\msedge.exe"));
                candidates.push(b.join(r"BraveSoftware\Brave-Browser\Application\brave.exe"));
                candidates.push(b.join(r"Chromium\Application\chrome.exe"));
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        candidates.push(PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"));
        candidates.push(PathBuf::from("/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"));
        candidates.push(PathBuf::from("/Applications/Brave Browser.app/Contents/MacOS/Brave Browser"));
        candidates.push(PathBuf::from("/Applications/Chromium.app/Contents/MacOS/Chromium"));
    }
    #[cfg(target_os = "linux")]
    {
        for p in [
            "/usr/bin/chromium",
            "/usr/bin/chromium-browser",
            "/usr/bin/google-chrome",
            "/usr/bin/google-chrome-stable",
            "/usr/bin/microsoft-edge",
            "/usr/bin/brave-browser",
        ] {
            candidates.push(PathBuf::from(p));
        }
    }

    candidates.into_iter().find(|p| p.is_file())
}

struct BrowserGuard {
    child: Child,
    _profile: TempDir,
}

impl Drop for BrowserGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn proj_log_path(profile: &TempDir) -> PathBuf {
    profile.path.join("browser-stderr.log")
}

async fn wait_for_cdp_ready(port: u16, expected_url_part: &str) -> bool {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(500))
        .build()
        .unwrap();
    // A cold first launch on a CI runner can take far longer than on a developer machine.
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        if let Ok(resp) = client
            .get(format!("http://127.0.0.1:{port}/json/list"))
            .send()
            .await
        {
            if let Ok(val) = resp.json::<serde_json::Value>().await {
                if let Some(arr) = val.as_array() {
                    let loaded = arr.iter().any(|t| {
                        t.get("url")
                            .and_then(|u| u.as_str())
                            .is_some_and(|u| u.contains(expected_url_part))
                            && t.get("title")
                                .and_then(|s| s.as_str())
                                .is_some_and(|s| s.contains("Rebound Upload Test Page"))
                    });
                    if loaded {
                        return true;
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
    false
}

#[tokio::test]
async fn browser_upload_real_chromium_cdp_static_dynamic_and_security() {
    let proj = TempDir::new("browser-upload-proj");
    proj.write("docs/hello.txt", "hello-static-upload");
    proj.write("data/colab.csv", "col1,col2\n1,2\n");
    proj.write(".env", "API_KEY=supersecret");

    let srv = TestServer::start_with("browser-upload", proj, ServerOptions::default()).await;

    // Initialize MCP session
    let init = srv
        .rpc(
            "initialize",
            json!({
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": { "name": "cdp-upload-test", "version": "1.0" }
            }),
            None,
        )
        .await;
    assert_eq!(init.status, 200);
    let sid = init.session_id.as_deref();

    // 1. Security checks via MCP tool (work even without a browser)
    let env_res = srv
        .rpc(
            "tools/call",
            json!({
                "name": "browser_upload",
                "arguments": { "paths": [".env"], "cdp_port": 1 }
            }),
            sid,
        )
        .await;
    assert_eq!(
        env_res.body["result"]["isError"].as_bool(),
        Some(true),
        ".env upload must be rejected: {}",
        env_res.body
    );
    let env_msg = env_res.body["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("");
    assert!(
        env_msg.to_ascii_lowercase().contains("secret"),
        "expected secret file error, got: {env_msg}"
    );

    let trav_res = srv
        .rpc(
            "tools/call",
            json!({
                "name": "browser_upload",
                "arguments": { "paths": ["../outside.txt"], "cdp_port": 1 }
            }),
            sid,
        )
        .await;
    assert_eq!(
        trav_res.body["result"]["isError"].as_bool(),
        Some(true),
        "path traversal must be rejected: {}",
        trav_res.body
    );

    let abs_res = srv
        .rpc(
            "tools/call",
            json!({
                "name": "browser_upload",
                "arguments": { "paths": ["/etc/passwd"], "cdp_port": 1 }
            }),
            sid,
        )
        .await;
    assert_eq!(
        abs_res.body["result"]["isError"].as_bool(),
        Some(true),
        "absolute path must be rejected: {}",
        abs_res.body
    );

    // 2. Real headless Chromium CDP integration test (static + dynamic file chooser)
    let Some(chrome_bin) = find_chromium_binary() else {
        eprintln!("[skip] No Chromium/Chrome/Edge/Brave binary found for live CDP upload test.");
        return;
    };

    let events = Arc::new(Mutex::new(UploadEvents::default()));
    let app = Router::new()
        .route("/upload-test", get(|| async { Html(TEST_PAGE_HTML) }))
        .route(
            "/report",
            get(
                |State(st): State<Arc<Mutex<UploadEvents>>>, Query(q): Query<ReportQuery>| async move {
                    let mut g = st.lock().unwrap();
                    if q.kind == "static" {
                        g.static_uploads.push((q.name, q.body));
                    } else if q.kind == "dynamic" {
                        g.dynamic_uploads.push((q.name, q.body));
                    }
                    "ok"
                },
            ),
        )
        .with_state(events.clone());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http_port = listener.local_addr().unwrap().port();
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let cdp_port = free_port();
    let profile_dir = TempDir::new("chromium-cdp-upload-profile");
    let page_url = format!("http://127.0.0.1:{http_port}/upload-test");

    let browser_log = proj_log_path(&profile_dir);
    let child = Command::new(&chrome_bin)
        .arg("--headless=new")
        // CI Linux runners forbid the Chromium sandbox; this only loads our local test page.
        .args(if cfg!(target_os = "linux") { &["--no-sandbox", "--disable-dev-shm-usage"][..] } else { &[] })
        .arg("--disable-gpu")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-extensions")
        .arg(format!("--remote-debugging-port={cdp_port}"))
        .arg(format!("--user-data-dir={}", profile_dir.path.display()))
        .arg(&page_url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&browser_log).expect("browser log"))
        .spawn()
        .expect("failed to spawn headless Chromium");
    let _browser = BrowserGuard {
        child,
        _profile: profile_dir,
    };

    assert!(
        wait_for_cdp_ready(cdp_port, "/upload-test").await,
        "Headless Chromium ({}) did not load test page on CDP port {cdp_port}. Browser stderr:\n{}",
        chrome_bin.display(),
        std::fs::read_to_string(&browser_log).unwrap_or_default()
    );

    // 2a. Static <input type="file"> upload via DOM.setFileInputFiles
    let static_call = srv
        .rpc(
            "tools/call",
            json!({
                "name": "browser_upload",
                "arguments": {
                    "paths": ["docs/hello.txt"],
                    "url_contains": "/upload-test",
                    "selector": "#static-input",
                    "cdp_port": cdp_port
                }
            }),
            sid,
        )
        .await;
    assert_ne!(
        static_call.body["result"]["isError"].as_bool(),
        Some(true),
        "static browser_upload failed: {}",
        static_call.body
    );
    let static_txt = static_call.body["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("");
    assert!(
        static_txt.contains("static-input"),
        "expected static-input mode, got: {static_txt}"
    );

    // Wait briefly for browser fetch('/report?kind=static...')
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        if !events.lock().unwrap().static_uploads.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    {
        let g = events.lock().unwrap();
        assert_eq!(
            g.static_uploads,
            vec![("hello.txt".to_string(), "hello-static-upload".to_string())],
            "browser static <input type=file> did not receive expected file"
        );
    }

    // 2b. Dynamic file chooser upload (Colab/Drive pattern: detached input created on button click)
    let dyn_call = srv
        .rpc(
            "tools/call",
            json!({
                "name": "browser_upload",
                "arguments": {
                    "paths": ["data/colab.csv"],
                    "title": "Rebound Upload Test Page",
                    "trigger_text": "Upload to Colab",
                    "cdp_port": cdp_port
                }
            }),
            sid,
        )
        .await;
    assert_ne!(
        dyn_call.body["result"]["isError"].as_bool(),
        Some(true),
        "dynamic browser_upload failed: {}",
        dyn_call.body
    );
    let dyn_txt = dyn_call.body["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("");
    assert!(
        dyn_txt.contains("dynamic-file-chooser"),
        "expected dynamic-file-chooser mode, got: {dyn_txt}"
    );

    let deadline2 = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline2 {
        if !events.lock().unwrap().dynamic_uploads.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    {
        let g = events.lock().unwrap();
        assert_eq!(
            g.dynamic_uploads,
            vec![("colab.csv".to_string(), "col1,col2\n1,2\n".to_string())],
            "browser dynamic file chooser did not receive expected file"
        );
    }

    server_task.abort();
}
