#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, Response};
use serde_json::{json, Value};

static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);
static RPC_COUNTER: AtomicU64 = AtomicU64::new(1);

pub struct TempDir {
    pub path: PathBuf,
}

impl TempDir {
    pub fn new(prefix: &str) -> Self {
        let n = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let path = std::env::temp_dir().join(format!("{prefix}-{pid}-{ts}-{n}"));
        fs::create_dir_all(&path).expect("failed to create temp dir");
        Self { path }
    }

    pub fn write(&self, rel: &str, content: &str) {
        let full = self.path.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("failed to create parent dir");
        }
        fs::write(&full, content).expect("failed to write temp file");
    }

    pub fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.path.join(rel)).expect("failed to read temp file")
    }

    pub fn exists(&self, rel: &str) -> bool {
        self.path.join(rel).exists()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        for _ in 0..10 {
            if fs::remove_dir_all(&self.path).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

pub fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("failed to bind ephemeral port");
    listener.local_addr().unwrap().port()
}

pub fn easy_mcp_bin() -> &'static str {
    env!("CARGO_BIN_EXE_easy-mcp")
}

pub struct RpcResult {
    pub status: u16,
    pub headers: HeaderMap,
    pub session_id: Option<String>,
    pub raw: String,
    pub body: Value,
}

pub struct TestServer {
    pub child: Child,
    pub port: u16,
    pub base_url: String,
    pub token: String,
    pub proj: TempDir,
    pub home: TempDir,
    pub client: Client,
}

pub struct ServerOptions {
    pub token: String,
    pub extra_args: Vec<String>,
    pub extra_env: BTreeMap<String, String>,
    pub wait_admin_file: bool,
    /// Raw bytes of `config.json`, written before the server starts.
    pub config: Option<Vec<u8>>,
}

impl Default for ServerOptions {
    fn default() -> Self {
        Self {
            token: "t".repeat(48),
            extra_args: Vec::new(),
            extra_env: BTreeMap::new(),
            wait_admin_file: true,
            config: None,
        }
    }
}

impl TestServer {
    pub async fn start_with(prefix: &str, proj: TempDir, opts: ServerOptions) -> Self {
        let home = TempDir::new(&format!("{prefix}-home"));
        let client = Client::builder()
            // Cold CI runners can take well over 15 s to start the first hook or shell.
            .timeout(Duration::from_secs(60))
            .build()
            .expect("failed to build reqwest client");
        let port = free_port();
        let child = Self::launch(port, &proj, &home, &opts);
        let base_url = format!("http://127.0.0.1:{port}");
        let mut srv = Self {
            child,
            port,
            base_url,
            token: opts.token.clone(),
            proj,
            home,
            client,
        };
        // A free port is only free until another test connects from it: the server then stops at once, so take another.
        for _ in 0..5 {
            if srv.wait_ready(opts.wait_admin_file).await {
                return srv;
            }
            srv.port = free_port();
            srv.base_url = format!("http://127.0.0.1:{}", srv.port);
            srv.child = Self::launch(srv.port, &srv.proj, &srv.home, &opts);
        }
        let said = fs::read_to_string(srv.home.path.join("server.err")).unwrap_or_default();
        panic!("the server keeps stopping by itself: {said}");
    }

    fn launch(port: u16, proj: &TempDir, home: &TempDir, opts: &ServerOptions) -> Child {
        let mut cmd = Command::new(easy_mcp_bin());
        cmd.arg("serve")
            .arg(&proj.path)
            .arg("--port")
            .arg(port.to_string())
            .arg("--no-tunnel")
            .arg("--no-open");
        for arg in &opts.extra_args {
            cmd.arg(arg);
        }

        let cfg_home = home.path.join(".easy-mcp");
        let _ = fs::create_dir_all(&cfg_home);
        if let Some(bytes) = &opts.config {
            fs::write(cfg_home.join("config.json"), bytes).expect("failed to write config.json");
        }
        cmd.env_remove("REBOUND_MCP_HOME")
            .env_remove("REBOUND_MCP_DEBUG")
            .env_remove("EASY_MCP_DEBUG")
            .env("EASY_MCP_HOME", &cfg_home)
            .env("EASY_MCP_TOKEN", &opts.token)
            .env("EASY_MCP_TUNNEL", "none")
            .env("HOME", &home.path)
            .env("USERPROFILE", &home.path)
            .env("LOCALAPPDATA", &home.path)
            .env("XDG_DATA_HOME", &home.path)
            .env("XDG_CONFIG_HOME", &home.path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(
                fs::File::create(home.path.join("server.err"))
                    .expect("failed to create server.err"),
            );

        for (k, v) in &opts.extra_env {
            cmd.env(k, v);
        }

        cmd.spawn().expect("failed to spawn easy-mcp binary")
    }

    pub async fn start(prefix: &str) -> Self {
        let proj = TempDir::new(&format!("{prefix}-proj"));
        Self::start_with(prefix, proj, ServerOptions::default()).await
    }

    /// `false` when the server stopped by itself.
    async fn wait_ready(&mut self, wait_admin: bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(45);
        let adm_path = self.admin_file_path();
        while Instant::now() < deadline {
            if self
                .child
                .try_wait()
                .expect("failed to look at the server")
                .is_some()
            {
                return false;
            }
            // Short: whoever took the port may never answer, and the server that stopped must still be seen.
            let ask = self
                .client
                .get(format!("{}/", self.base_url))
                .timeout(Duration::from_secs(5));
            if let Ok(resp) = ask.send().await {
                if resp.status().as_u16() > 0 && (!wait_admin || adm_path.exists()) {
                    return true;
                }
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        let said = fs::read_to_string(self.home.path.join("server.err")).unwrap_or_default();
        panic!(
            "easy-mcp server on port {} did not become ready: {said}",
            self.port
        );
    }

    pub fn admin_file_path(&self) -> PathBuf {
        self.home
            .path
            .join(".easy-mcp")
            .join(format!("admin-{}.json", self.port))
    }

    pub fn admin_info(&self) -> Value {
        let raw = fs::read_to_string(self.admin_file_path()).expect("failed to read admin file");
        serde_json::from_str(&raw).expect("invalid JSON in admin file")
    }

    pub fn admin_secret(&self) -> String {
        self.admin_info()["admin"]
            .as_str()
            .expect("admin secret missing")
            .to_string()
    }

    pub async fn rpc_full(
        &self,
        method: &str,
        params: Value,
        session_id: Option<&str>,
        token_override: Option<&str>,
        extra_headers: &[(&str, &str)],
    ) -> RpcResult {
        let tok = token_override.unwrap_or(&self.token);
        let id = RPC_COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut headers = HeaderMap::new();
        headers.insert(
            HeaderName::from_static("content-type"),
            HeaderValue::from_static("application/json"),
        );
        headers.insert(
            HeaderName::from_static("accept"),
            HeaderValue::from_static("application/json, text/event-stream"),
        );
        if let Some(sid) = session_id {
            if !sid.is_empty() {
                headers.insert(
                    HeaderName::from_static("mcp-session-id"),
                    HeaderValue::from_str(sid).unwrap(),
                );
            }
        }
        for (k, v) in extra_headers {
            headers.insert(
                HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }

        let resp = self
            .client
            .post(format!("{}/mcp/{}", self.base_url, tok))
            .headers(headers)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": method,
                "params": params
            }))
            .send()
            .await
            .expect("RPC HTTP request failed");

        parse_rpc_response(resp).await
    }

    pub async fn rpc(&self, method: &str, params: Value, session_id: Option<&str>) -> RpcResult {
        self.rpc_full(method, params, session_id, None, &[]).await
    }

    pub async fn call_tool(&self, name: &str, args: Value, session_id: Option<&str>) -> String {
        let r = self
            .rpc(
                "tools/call",
                json!({ "name": name, "arguments": args }),
                session_id,
            )
            .await;
        r.body["result"]["content"][0]["text"]
            .as_str()
            .map(|s| s.to_string())
            .unwrap_or_else(|| r.body.to_string())
    }

    /// Opens an MCP session and returns its id.
    pub async fn session(&self, client: &str) -> String {
        self.rpc(
            "initialize",
            json!({ "protocolVersion": "2025-11-25", "clientInfo": { "name": client } }),
            None,
        )
        .await
        .session_id
        .expect("no MCP session id")
    }

    /// Calls the admin API; `body` = None sends a GET.
    pub async fn admin(&self, path: &str, body: Option<Value>) -> Value {
        let url = format!("{}{path}", self.base_url);
        let req = match body {
            Some(b) => self.client.post(url).json(&b),
            None => self.client.get(url),
        };
        let resp = req
            .header("X-Easy-Mcp-Admin", self.admin_secret())
            .send()
            .await
            .expect("admin request failed");
        extract_json_payload(&resp.text().await.unwrap_or_default())
    }

    pub fn stop_child(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop_child();
    }
}

pub async fn parse_rpc_response(resp: Response) -> RpcResult {
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let session_id = headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let raw = resp.text().await.unwrap_or_default();
    let body = extract_json_payload(&raw);
    RpcResult {
        status,
        headers,
        session_id,
        raw,
        body,
    }
}

fn extract_json_payload(raw: &str) -> Value {
    if let Ok(v) = serde_json::from_str::<Value>(raw) {
        return v;
    }
    if let (Some(start), Some(end)) = (raw.find('{'), raw.rfind('}')) {
        if end >= start {
            if let Ok(v) = serde_json::from_str::<Value>(&raw[start..=end]) {
                return v;
            }
        }
    }
    Value::String(raw.to_string())
}

pub fn norm_path_str(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    s.strip_prefix("//?/").unwrap_or(&s).to_string()
}
