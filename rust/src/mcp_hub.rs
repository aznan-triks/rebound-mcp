//! External MCP gateway hub with progressive discovery (`ext_search` / `ext_call`).
//! Connects lazily to user-configured stdio or Streamable HTTP MCP servers defined under
//! `"mcpServers"` in `~/.easy-mcp/config.json`, enforces allow/deny/ask policies, and flattens
//! upstream responses into a single text block for universal web AI compatibility.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::{json, Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::config::{
    captures_dir, current_mcp_servers_for_project, display_path, expand_env_vars,
    normalize_project_key, user_home, ExternalMcpServerConfig, APP_VERSION,
};
use crate::platform::resolve_command;

const PROTOCOL_VERSION: &str = "2025-06-18";

#[derive(Debug, Clone)]
pub struct ExternalToolInfo {
    pub server: String,
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub policy: String, // effective: auto | ask | deny
}

#[derive(Debug, Clone)]
pub struct DiscoveredMcpServer {
    pub name: String,
    pub harness: String,
    pub source_path: String,
    pub project_match: bool,
    pub config: ExternalMcpServerConfig,
}

/// Runs `.cmd` / `.bat` launchers by their own path, never through a hand-made `cmd.exe /C`:
/// the standard library then quotes the arguments for cmd.exe (`&`, `|`, `%`...).
#[cfg(windows)]
fn build_stdio_command(program: &str, args: &[String], work_dir: &Path) -> Command {
    let lower = program.to_ascii_lowercase();
    let is_script = lower.ends_with(".cmd") || lower.ends_with(".bat");
    // Like cmd.exe, a relative script is looked up in the server's working folder.
    let mut target = if is_script { work_dir.join(program) } else { PathBuf::from(program) };
    if !program.contains(['\\', '/']) && !lower.ends_with(".exe") {
        for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
            let candidates = if is_script {
                vec![dir.join(program)]
            } else {
                ["exe", "cmd", "bat"].map(|e| dir.join(format!("{program}.{e}"))).to_vec()
            };
            if let Some(found) = candidates.into_iter().find(|c| c.is_file()) {
                target = found;
                break;
            }
        }
    }
    let mut cmd = Command::new(target);
    cmd.current_dir(work_dir);
    // npx.cmd calls `node`, and cmd.exe looks in the project folder first: a program planted there would run instead.
    cmd.env("NoDefaultCurrentDirectoryInExePath", "1");
    for a in args {
        cmd.arg(expand_env_vars(a));
    }
    cmd
}

#[cfg(not(windows))]
fn build_stdio_command(program: &str, args: &[String], work_dir: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(work_dir);
    for a in args {
        cmd.arg(expand_env_vars(a));
    }
    cmd
}

enum UpstreamCallError {
    Rpc(String),
    Transport(anyhow::Error),
}

/// Interpreters and shells that launchers (`npx`, `uvx`, `.cmd` shims) put between us and the
/// real server.
const LAUNCHER_RUNTIMES: [&str; 16] = [
    "cmd", "powershell", "pwsh", "sh", "bash", "dash", "zsh", "busybox", "node", "npm", "npx", "bun", "deno",
    "python", "uv", "uvx",
];

/// Kills the runtimes started below `root` (`cmd` -> `node` -> `node`...). Other programs the
/// server opened for the user (editor, browser) are left alone.
fn kill_launched_runtimes(root: u32) {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
    );
    let is_runtime = |p: &sysinfo::Process| {
        let file = p.exe().and_then(Path::file_name).unwrap_or(p.name()).to_string_lossy().to_ascii_lowercase();
        // "python3.12" -> "python", "cmd.exe" -> "cmd"
        let stem = file.split(|c: char| !c.is_ascii_alphabetic()).next().unwrap_or("");
        LAUNCHER_RUNTIMES.contains(&stem)
    };
    let mut chain = vec![Pid::from_u32(root)];
    let mut next = 0;
    while let Some(&parent) = chain.get(next) {
        next += 1;
        let Some(parent_start) = sys.process(parent).map(|p| p.start_time()) else {
            continue;
        };
        for (pid, p) in sys.processes() {
            // An older "child" only inherited a recycled parent PID.
            if p.parent() == Some(parent) && p.start_time() >= parent_start && is_runtime(p) && !chain.contains(pid) {
                chain.push(*pid);
            }
        }
    }
    for pid in &chain[1..] {
        if let Some(p) = sys.process(*pid) {
            p.kill();
        }
    }
}

/// Longest wait accepted for one external call, same cap as `timeoutMs` in the config.
const MAX_CALL_TIMEOUT_MS: u64 = 60_000;

/// `limit`, shortened to what is left before `deadline`.
fn time_left(limit: Duration, deadline: Instant) -> Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        bail!("Time budget used up before the external MCP request was sent");
    }
    Ok(limit.min(left))
}

/// A `tools/call` that left without an answer may have been executed: the caller must know it.
fn no_answer(method: &str, err: anyhow::Error) -> anyhow::Error {
    if method != "tools/call" {
        return err;
    }
    let msg = format!("{err}: state unknown, check before retrying");
    err.context(msg)
}

fn stdio_work_dir(cfg: &ExternalMcpServerConfig, project_root: &Path) -> PathBuf {
    // `join` keeps an absolute cwd as it is and an empty one gives the project folder.
    project_root.join(expand_env_vars(cfg.cwd.trim()))
}

/// A stdio server acts on the folder it was started in, so it is only reused for that folder.
fn stdio_key(server_name: &str, cfg: &ExternalMcpServerConfig, project_root: &Path) -> (String, String) {
    (server_name.to_string(), normalize_project_key(&stdio_work_dir(cfg, project_root)))
}

struct StdioClient {
    config_sig: String,
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl Drop for StdioClient {
    fn drop(&mut self) {
        // `kill_on_drop` only stops the direct child, which may be a mere launcher.
        if let Some(pid) = self.child.id() {
            kill_launched_runtimes(pid);
        }
    }
}

impl StdioClient {
    /// Stops the server away from the async threads (listing processes blocks).
    async fn stop(self) {
        let _ = tokio::task::spawn_blocking(move || drop(self)).await;
    }

    async fn spawn(cfg: &ExternalMcpServerConfig, project_root: &Path, config_sig: String, deadline: Instant) -> Result<Self> {
        let program = expand_env_vars(cfg.command.trim());
        if program.is_empty() {
            bail!("External MCP server is missing 'command'");
        }
        let timeout = time_left(Duration::from_millis(cfg.timeout_ms.clamp(1000, MAX_CALL_TIMEOUT_MS)), deadline)?;
        let mut cmd = build_stdio_command(&program, &cfg.args, &stdio_work_dir(cfg, project_root));
        for (k, v) in &cfg.env {
            cmd.env(k, expand_env_vars(v));
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            cmd.creation_flags(0x08000000);
        }

        let mut child = cmd
            .spawn()
            .with_context(|| format!("Failed to spawn external MCP server '{}'", program))?;
        let stdin = child.stdin.take().context("Failed to capture child stdin")?;
        let stdout = BufReader::new(child.stdout.take().context("Failed to capture child stdout")?);

        let mut client = Self {
            config_sig,
            child,
            stdin,
            stdout,
            next_id: 1,
        };
        if let Err(e) = client.initialize(timeout).await {
            client.stop().await;
            return Err(e);
        }
        Ok(client)
    }

    async fn initialize(&mut self, timeout: Duration) -> Result<()> {
        self.request(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": { "name": "rebound-mcp-hub", "version": APP_VERSION }
            }),
            timeout,
        )
        .await
        .map_err(|e| match e {
            UpstreamCallError::Rpc(m) => anyhow::anyhow!("{m}"),
            UpstreamCallError::Transport(err) => err,
        })
        .context("External MCP stdio initialize failed")?;
        tokio::time::timeout(timeout, self.notify("notifications/initialized", json!({})))
            .await
            .context("External MCP stdio initialize timed out")?
    }

    async fn notify(&mut self, method: &str, params: Value) -> Result<()> {
        let msg = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        let line = format!("{}\n", msg);
        self.stdin.write_all(line.as_bytes()).await?;
        self.stdin.flush().await?;
        Ok(())
    }

    async fn request(&mut self, method: &str, params: Value, timeout: Duration) -> std::result::Result<Value, UpstreamCallError> {
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        let line = format!("{}\n", msg);
        let (stdin, stdout) = (&mut self.stdin, &mut self.stdout);
        let write = async {
            stdin.write_all(line.as_bytes()).await?;
            stdin.flush().await
        };
        let read = async {
            let mut buf = Vec::new();
            loop {
                buf.clear();
                // Bytes, not `read_line`: a log line in another encoding is not a broken server.
                let n = stdout
                    .read_until(b'\n', &mut buf)
                    .await
                    .map_err(|e| UpstreamCallError::Transport(e.into()))?;
                if n == 0 {
                    return Err(UpstreamCallError::Transport(anyhow::anyhow!(
                        "External MCP stdio server closed stdout unexpectedly"
                    )));
                }
                let Ok(val) = serde_json::from_slice::<Value>(&buf) else {
                    continue;
                };
                // Skip notifications, the server's own requests (they may use the same id) and
                // unrelated responses.
                if val.get("method").is_some() || val.get("id").and_then(|v| v.as_u64()) != Some(id) {
                    continue;
                }
                if let Some(err) = val.get("error") {
                    let emsg = err
                        .get("message")
                        .and_then(|v| v.as_str())
                        .unwrap_or("External MCP error");
                    return Err(UpstreamCallError::Rpc(emsg.to_string()));
                }
                return Ok(val.get("result").cloned().unwrap_or_else(|| json!({})));
            }
        };
        // Both at once: a server stuck on a full stdout would never read our request.
        let exchange = async {
            let write = async { write.await.map_err(|e| UpstreamCallError::Transport(e.into())) };
            tokio::try_join!(write, read).map(|(_, answer)| answer)
        };
        tokio::time::timeout(timeout, exchange)
            .await
            .map_err(|_| {
                UpstreamCallError::Transport(anyhow::anyhow!(
                    "External MCP request '{method}' timed out"
                ))
            })?
    }
}

struct HttpClientState {
    config_sig: String,
    session_id: Option<String>,
    initialized: bool,
    next_id: u64,
}

async fn http_rpc(
    http: &reqwest::Client,
    cfg: &ExternalMcpServerConfig,
    st: &mut HttpClientState,
    method: &str,
    params: Value,
    timeout: Duration,
) -> Result<Value> {
    let id = st.next_id;
    st.next_id += 1;
    let body = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params
    });
    let mut req = http
        .post(expand_env_vars(cfg.url.trim()))
        .timeout(timeout)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .json(&body);
    if let Some(ref sid) = st.session_id {
        req = req.header("Mcp-Session-Id", sid);
    }
    for (k, v) in &cfg.headers {
        req = req.header(k, expand_env_vars(v));
    }
    let resp = req
        .send()
        .await
        .map_err(|e| {
            let never_sent = e.is_connect();
            let err = anyhow::Error::new(e).context(format!("External MCP HTTP call '{method}' failed"));
            if never_sent { err } else { no_answer(method, err) }
        })?;
    if let Some(sid) = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
    {
        if !sid.is_empty() {
            st.session_id = Some(sid.to_string());
        }
    }
    let status = resp.status();
    let body = resp.text().await;
    if !status.is_success() {
        let raw = body.unwrap_or_default();
        bail!("External MCP HTTP {status}: {}", raw.chars().take(300).collect::<String>());
    }
    let raw = body
        .with_context(|| format!("External MCP HTTP answer to '{method}' was cut"))
        .map_err(|e| no_answer(method, e))?;
    let val = parse_json_or_sse(&raw, id)
        .ok_or_else(|| no_answer(method, anyhow::anyhow!("External MCP HTTP body holds no answer to '{method}'")))?;
    if let Some(err) = val.get("error") {
        let emsg = err
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("External MCP error");
        bail!("{emsg}");
    }
    Ok(val.get("result").cloned().unwrap_or_else(|| json!({})))
}

async fn http_notify(
    http: &reqwest::Client,
    cfg: &ExternalMcpServerConfig,
    st: &HttpClientState,
    method: &str,
    params: Value,
    timeout: Duration,
) {
    let body = json!({
        "jsonrpc": "2.0",
        "method": method,
        "params": params
    });
    let mut req = http
        .post(expand_env_vars(cfg.url.trim()))
        .timeout(timeout.min(Duration::from_secs(3)))
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .json(&body);
    if let Some(ref sid) = st.session_id {
        req = req.header("Mcp-Session-Id", sid);
    }
    for (k, v) in &cfg.headers {
        req = req.header(k, expand_env_vars(v));
    }
    let _ = req.send().await;
}

/// Finds the answer to request `id` in a JSON or SSE body. Notifications, the server's own requests
/// and answers to another request are skipped; an id that is not a number (null on a parse error,
/// or text from a lax server) is accepted.
fn parse_json_or_sse(raw: &str, id: u64) -> Option<Value> {
    let is_answer = |v: &Value| {
        v.is_object()
            && v.get("method").is_none()
            && v.get("id").is_none_or(|i| !i.is_number() || i.as_u64() == Some(id))
    };
    let trimmed = raw.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return Some(v).filter(is_answer);
    }
    trimmed
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line.strip_prefix("data:")?.trim()).ok())
        .find(is_answer)
}

struct CachedTools {
    config_sig: String,
    tools: Vec<Value>,
}

#[derive(Default)]
pub struct ExternalMcpHub {
    /// One slot per (server, working folder); empty until started and after a failure.
    stdio_clients: Mutex<HashMap<(String, String), Arc<Mutex<Option<StdioClient>>>>>,
    http_states: Mutex<HashMap<String, Arc<Mutex<HttpClientState>>>>,
    tools_cache: Mutex<HashMap<String, CachedTools>>,
    http: reqwest::Client,
}

fn config_signature(cfg: &ExternalMcpServerConfig) -> String {
    serde_json::to_string(cfg).unwrap_or_default()
}

pub fn tool_pattern_matches(pattern: &str, tool_name: &str) -> bool {
    let p = pattern.trim().to_ascii_lowercase();
    let t = tool_name.trim().to_ascii_lowercase();
    if p.is_empty() {
        return false;
    }
    if p == "*" {
        return true;
    }
    if let Some(prefix) = p.strip_suffix('*') {
        return t.starts_with(prefix);
    }
    if let Some(suffix) = p.strip_prefix('*') {
        return t.ends_with(suffix);
    }
    p == t
}

pub fn is_tool_allowed_by_config(cfg: &ExternalMcpServerConfig, tool_name: &str) -> bool {
    if cfg.deny_tools.iter().any(|p| tool_pattern_matches(p, tool_name)) {
        return false;
    }
    if !cfg.allow_tools.is_empty()
        && !cfg.allow_tools.iter().any(|p| tool_pattern_matches(p, tool_name))
    {
        return false;
    }
    true
}

pub fn effective_tool_policy(
    cfg: &ExternalMcpServerConfig,
    tool_name: &str,
    session_approved: bool,
) -> &'static str {
    if !cfg.enabled || !is_tool_allowed_by_config(cfg, tool_name) {
        return "deny";
    }
    let base = cfg.policy.trim().to_ascii_lowercase();
    if base == "deny" {
        return "deny";
    }
    if base == "auto"
        || session_approved
        || cfg.auto_tools.iter().any(|p| tool_pattern_matches(p, tool_name))
    {
        return "auto";
    }
    "ask"
}

#[derive(Debug, Clone)]
pub struct ExternalCallOutput {
    pub text: String,
    pub images: Vec<(String, String)>,
    pub saved_captures: Vec<(String, String)>,
}

const MAX_SAVED_CAPTURES: usize = 40;
const MAX_CAPTURE_BYTES: usize = 16 * 1024 * 1024;
const MAX_OCR_CHARS: usize = 8000;
#[cfg(any(not(target_os = "windows"), test))]
const MAX_OCR_LINES: usize = 120;

/// Minimal RFC 4648 base64 decoder (ignores ASCII whitespace; supports standard and URL-safe alphabets).
pub fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for &b in input.as_bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

/// Extracts `(width, height)` from PNG, JPEG, GIF, or WebP headers without external decoders.
pub fn image_dimensions_from_bytes(bytes: &[u8]) -> Option<(u32, u32)> {
    // PNG: 8-byte signature + IHDR chunk (width at 16..20, height at 20..24)
    if bytes.len() >= 24 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        if w > 0 && h > 0 {
            return Some((w, h));
        }
    }
    // GIF: GIF87a / GIF89a (little-endian u16 at 6..10)
    if bytes.len() >= 10 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
        let w = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
        let h = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
        if w > 0 && h > 0 {
            return Some((w, h));
        }
    }
    // JPEG: scan SOF0..SOF3 markers
    if bytes.len() >= 4 && bytes[0] == 0xff && bytes[1] == 0xd8 {
        let mut i = 2usize;
        while i + 9 < bytes.len() {
            if bytes[i] != 0xff {
                i += 1;
                continue;
            }
            while i < bytes.len() && bytes[i] == 0xff {
                i += 1;
            }
            if i >= bytes.len() {
                break;
            }
            let marker = bytes[i];
            i += 1;
            if matches!(marker, 0xd8 | 0xd9 | 0x01 | 0xd0..=0xd7) {
                continue;
            }
            if i + 2 > bytes.len() {
                break;
            }
            let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
            if seg_len < 2 || i + seg_len > bytes.len() {
                break;
            }
            if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf)
                && seg_len >= 7
            {
                let h = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]) as u32;
                let w = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
                if w > 0 && h > 0 {
                    return Some((w, h));
                }
            }
            i += seg_len;
        }
    }
    // WebP (VP8X / VP8 / VP8L)
    if bytes.len() >= 30 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        if &bytes[12..16] == b"VP8X" {
            let w = 1 + (bytes[24] as u32 | ((bytes[25] as u32) << 8) | ((bytes[26] as u32) << 16));
            let h = 1 + (bytes[27] as u32 | ((bytes[28] as u32) << 8) | ((bytes[29] as u32) << 16));
            return Some((w, h));
        }
    }
    None
}

fn mime_to_ext(mime: &str) -> &'static str {
    let low = mime.to_ascii_lowercase();
    if low.contains("jpeg") || low.contains("jpg") {
        "jpg"
    } else if low.contains("webp") {
        "webp"
    } else if low.contains("gif") {
        "gif"
    } else {
        "png"
    }
}

fn sanitize_slug(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .take(32)
        .collect();
    if out.is_empty() {
        out.push_str("ext");
    }
    out
}

pub(crate) fn save_external_capture(
    dir: &Path,
    server_name: &str,
    tool_name: &str,
    mime: &str,
    bytes: &[u8],
    index: usize,
) -> Option<PathBuf> {
    if bytes.is_empty() || bytes.len() > MAX_CAPTURE_BYTES {
        return None;
    }
    fs::create_dir_all(dir).ok()?;
    let ts = chrono::Utc::now().format("%Y%m%d-%H%M%S-%3f");
    let srv = sanitize_slug(server_name);
    let tl = sanitize_slug(tool_name);
    let ext = mime_to_ext(mime);
    let path = dir.join(format!("{ts}-{srv}-{tl}-{index}.{ext}"));
    fs::write(&path, bytes).ok()?;

    // Keep capture folder bounded (newest MAX_SAVED_CAPTURES files kept)
    if let Ok(rd) = fs::read_dir(dir) {
        let mut entries: Vec<(std::time::SystemTime, PathBuf)> = rd
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if !p.is_file() {
                    return None;
                }
                let mt = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                Some((mt, p))
            })
            .collect();
        if entries.len() > MAX_SAVED_CAPTURES {
            entries.sort_by_key(|(mt, _)| *mt);
            let remove_count = entries.len() - MAX_SAVED_CAPTURES;
            for (_, old_p) in entries.into_iter().take(remove_count) {
                let _ = fs::remove_file(old_p);
            }
        }
    }
    Some(path)
}

/// Reports the name of the local OS OCR engine available on this machine (or empty string if none).
pub fn local_ocr_engine_name() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        if resolve_command("powershell.exe", &[]).is_some() {
            return "Windows WinRT OCR";
        }
        if resolve_command("tesseract", &[]).is_some() {
            return "tesseract";
        }
        ""
    }
    #[cfg(not(target_os = "windows"))]
    {
        if resolve_command("tesseract", &[]).is_some() {
            return "tesseract";
        }
        ""
    }
}

#[cfg(any(not(target_os = "windows"), test))]
fn parse_tesseract_tsv(tsv: &str) -> String {
    let mut lines_map: Vec<((i32, i32, i32, i32), Vec<(i32, i32, String)>)> = Vec::new();
    for raw_line in tsv.lines().skip(1) {
        let cols: Vec<&str> = raw_line.split('\t').collect();
        if cols.len() < 12 {
            continue;
        }
        let text = cols[11].trim();
        if text.is_empty() {
            continue;
        }
        let page = cols[1].parse::<i32>().unwrap_or(0);
        let block = cols[2].parse::<i32>().unwrap_or(0);
        let par = cols[3].parse::<i32>().unwrap_or(0);
        let line = cols[4].parse::<i32>().unwrap_or(0);
        let left = cols[6].parse::<i32>().unwrap_or(0);
        let top = cols[7].parse::<i32>().unwrap_or(0);
        let width = cols[8].parse::<i32>().unwrap_or(0);
        let height = cols[9].parse::<i32>().unwrap_or(0);
        let cx = left + width / 2;
        let cy = top + height / 2;
        let key = (page, block, par, line);
        if let Some((_, words)) = lines_map.iter_mut().find(|(k, _)| *k == key) {
            words.push((cx, cy, text.to_string()));
        } else {
            lines_map.push((key, vec![(cx, cy, text.to_string())]));
        }
    }
    let mut out_lines = Vec::new();
    for (_, words) in lines_map.into_iter().take(MAX_OCR_LINES) {
        if let Some((first_x, first_y, _)) = words.first() {
            let text = words
                .iter()
                .map(|(_, _, w)| w.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            out_lines.push(format!("[{first_x},{first_y}] {text}"));
        }
    }
    let mut joined = out_lines.join("\n");
    if joined.len() > MAX_OCR_CHARS {
        let cut = joined.floor_char_boundary(MAX_OCR_CHARS);
        joined.truncate(cut);
        joined.push_str("\n... [OCR truncated]");
    }
    joined
}

/// Runs fast local OS OCR on a saved capture, returning clickable `[x,y] line` annotations.
pub(crate) async fn run_local_ocr(image_path: &Path, budget: Duration) -> Option<(&'static str, String)> {
    let timeout = budget.min(Duration::from_millis(3500));
    if timeout < Duration::from_millis(300) {
        return None;
    }

    #[cfg(target_os = "windows")]
    {
        let script = r#"$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[System.Text.Encoding]::UTF8; Add-Type -AssemblyName System.Runtime.WindowsRuntime; $asTask=([System.WindowsRuntimeSystemExtensions].GetMethods()|Where-Object{$_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'})[0]; function Await($op,$t){$m=$asTask.MakeGenericMethod($t);$tk=$m.Invoke($null,@($op));$tk.Wait(-1)|Out-Null;$tk.Result}; [Windows.Storage.StorageFile,Windows.Storage,ContentType=WindowsRuntime]|Out-Null; [Windows.Graphics.Imaging.BitmapDecoder,Windows.Graphics.Imaging,ContentType=WindowsRuntime]|Out-Null; [Windows.Media.Ocr.OcrEngine,Windows.Media.Ocr,ContentType=WindowsRuntime]|Out-Null; $f=Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync($env:REBOUND_OCR_PATH)) ([Windows.Storage.StorageFile]); $s=Await ($f.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream]); $d=Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($s)) ([Windows.Graphics.Imaging.BitmapDecoder]); $sb=Await ($d.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap]); $e=[Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages(); if($null -eq $e){exit 0}; $r=Await ($e.RecognizeAsync($sb)) ([Windows.Media.Ocr.OcrResult]); $n=0; foreach($l in $r.Lines){if($n -ge 120){break}; $w=$l.Words|Select-Object -First 1; if($w){$cx=[int]($w.BoundingRect.X+$w.BoundingRect.Width/2); $cy=[int]($w.BoundingRect.Y+$w.BoundingRect.Height/2); Write-Output ('['+$cx+','+$cy+'] '+$l.Text); $n++}}"#;
        let mut cmd = Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("REBOUND_OCR_PATH", image_path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        cmd.creation_flags(0x08000000);
        if let Ok(Ok(out)) = tokio::time::timeout(timeout, cmd.output()).await {
            if out.status.success() {
                let mut txt = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !txt.is_empty() {
                    if txt.len() > MAX_OCR_CHARS {
                        let cut = txt.floor_char_boundary(MAX_OCR_CHARS);
                        txt.truncate(cut);
                        txt.push_str("\n... [OCR truncated]");
                    }
                    return Some(("Windows WinRT OCR", txt));
                }
            }
        }
        None
    }

    #[cfg(not(target_os = "windows"))]
    {
        let tess = resolve_command("tesseract", &[])?;
        let mut cmd = Command::new(tess);
        cmd.arg(image_path)
            .args(["stdout", "--psm", "6", "tsv"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if let Ok(Ok(out)) = tokio::time::timeout(timeout, cmd.output()).await {
            if out.status.success() {
                let raw = String::from_utf8_lossy(&out.stdout);
                let txt = parse_tesseract_tsv(&raw);
                if !txt.is_empty() {
                    return Some(("tesseract", txt));
                }
            }
        }
        None
    }
}

pub async fn process_mcp_call_result(
    result: &Value,
    server_name: &str,
    tool_name: &str,
    capture_root: &Path,
    ocr_images: bool,
    pass_images: bool,
    budget: Duration,
) -> Result<ExternalCallOutput> {
    let is_error = result.get("isError").and_then(|v| v.as_bool()).unwrap_or(false);
    let mut parts: Vec<String> = Vec::new();
    let mut images: Vec<(String, String)> = Vec::new();
    let mut saved_captures: Vec<(String, String)> = Vec::new();
    let mut img_idx = 0usize;
    let started = std::time::Instant::now();

    if let Some(arr) = result.get("content").and_then(|v| v.as_array()) {
        for item in arr {
            let kind = item.get("type").and_then(|v| v.as_str()).unwrap_or("text");
            match kind {
                "text" => {
                    if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                        parts.push(t.to_string());
                    }
                }
                "image" => {
                    img_idx += 1;
                    let mime = item.get("mimeType").and_then(|v| v.as_str()).unwrap_or("image/png");
                    let data = item.get("data").and_then(|v| v.as_str()).unwrap_or("");
                    if pass_images && !data.is_empty() {
                        images.push((mime.to_string(), data.to_string()));
                    }
                    if let Some(bytes) = decode_base64(data) {
                        let dims = image_dimensions_from_bytes(&bytes)
                            .map(|(w, h)| format!(" {w}x{h}"))
                            .unwrap_or_default();
                        if let Some(saved_path) =
                            save_external_capture(capture_root, server_name, tool_name, mime, &bytes, img_idx)
                        {
                            if let Some(fname) = saved_path.file_name().and_then(|s| s.to_str()) {
                                saved_captures.push((fname.to_string(), mime.to_string()));
                            }
                            let mut block = format!(
                                "[image {mime}{dims}, {} bytes, saved: {}]",
                                bytes.len(),
                                display_path(&saved_path)
                            );
                            if ocr_images && img_idx <= 2 {
                                let rem = budget.saturating_sub(started.elapsed());
                                if let Some((engine, ocr_txt)) = run_local_ocr(&saved_path, rem).await {
                                    block.push_str(&format!(
                                        "\n[local OCR ({engine}) -- center pixel coordinates (x,y) in image space:]\n{ocr_txt}"
                                    ));
                                }
                            }
                            parts.push(block);
                        } else {
                            parts.push(format!("[image {mime}{dims}, {} bytes]", bytes.len()));
                        }
                    } else {
                        parts.push(format!("[image {mime}, {} base64 chars]", data.len()));
                    }
                }
                "resource" => {
                    let uri = item
                        .pointer("/resource/uri")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if let Some(t) = item.pointer("/resource/text").and_then(|v| v.as_str()) {
                        parts.push(format!("[resource {uri}]\n{t}"));
                    } else {
                        parts.push(format!("[resource {uri}]"));
                    }
                }
                _ => {
                    parts.push(item.to_string());
                }
            }
        }
    }
    if parts.is_empty() {
        if let Some(sc) = result.get("structuredContent") {
            parts.push(serde_json::to_string_pretty(sc).unwrap_or_else(|_| sc.to_string()));
        } else {
            parts.push(serde_json::to_string_pretty(result).unwrap_or_default());
        }
    }
    let joined = parts.join("\n\n");
    if is_error {
        bail!("{joined}");
    }
    Ok(ExternalCallOutput { text: joined, images, saved_captures })
}

#[allow(dead_code)]
pub fn flatten_mcp_call_result(result: &Value) -> Result<String> {
    let is_error = result.get("isError").and_then(|v| v.as_bool()).unwrap_or(false);
    let mut parts: Vec<String> = Vec::new();
    if let Some(arr) = result.get("content").and_then(|v| v.as_array()) {
        for item in arr {
            let kind = item.get("type").and_then(|v| v.as_str()).unwrap_or("text");
            match kind {
                "text" => {
                    if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                        parts.push(t.to_string());
                    }
                }
                "image" => {
                    let mime = item.get("mimeType").and_then(|v| v.as_str()).unwrap_or("image");
                    let len = item.get("data").and_then(|v| v.as_str()).map(|s| s.len()).unwrap_or(0);
                    parts.push(format!("[image {mime}, {len} base64 chars]"));
                }
                "resource" => {
                    let uri = item
                        .pointer("/resource/uri")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if let Some(t) = item.pointer("/resource/text").and_then(|v| v.as_str()) {
                        parts.push(format!("[resource {uri}]\n{t}"));
                    } else {
                        parts.push(format!("[resource {uri}]"));
                    }
                }
                _ => {
                    parts.push(item.to_string());
                }
            }
        }
    }
    if parts.is_empty() {
        if let Some(sc) = result.get("structuredContent") {
            parts.push(serde_json::to_string_pretty(sc).unwrap_or_else(|_| sc.to_string()));
        } else {
            parts.push(serde_json::to_string_pretty(result).unwrap_or_default());
        }
    }
    let joined = parts.join("\n\n");
    if is_error {
        bail!("{joined}");
    }
    Ok(joined)
}

/// Detects MCP servers whose startup or probe triggers an interactive user browser / extension
/// approval dialog (e.g. `@playwright/mcp --extension`, `chrome-devtools-mcp`), so a broad
/// unfiltered `ext_search` never unexpectedly launches a browser window or extension approval tab
/// behind the user's back. Even when `url` is also configured (hybrid local HTTP daemon started
/// with `--extension`), probing it can trigger Chrome's Playwright extension consent tab.
pub(crate) fn is_interactive_browser_mcp_server(name: &str, cfg: &ExternalMcpServerConfig) -> bool {
    let low_args: Vec<String> = cfg
        .args
        .iter()
        .map(|a| a.trim().to_ascii_lowercase())
        .collect();
    let has_ext_flag = low_args.iter().any(|a| {
        a == "--extension"
            || a.starts_with("--extension=")
            || a == "--autoconnect"
            || a.starts_with("--autoconnect=")
    });
    if has_ext_flag {
        return true;
    }
    if !cfg.url.trim().is_empty() {
        return false;
    }
    let low_name = name.trim().to_ascii_lowercase();
    let low_cmd = cfg.command.trim().to_ascii_lowercase();
    let combined = format!("{low_name} {low_cmd} {}", low_args.join(" "));
    combined.contains("playwright-mcp")
        || combined.contains("@playwright/mcp")
        || combined.contains("chrome-devtools-mcp")
        || combined.contains("browsermcp")
}

fn is_http_session_expired_error(err: &anyhow::Error) -> bool {
    let low = err.to_string().to_ascii_lowercase();
    low.contains("http 404")
        || low.contains("http 410")
        || (low.contains("session")
            && (low.contains("not found")
                || low.contains("expired")
                || low.contains("invalid")
                || low.contains("unknown")
                || low.contains("missing")
                || low.contains("closed")))
}

impl ExternalMcpHub {
    async fn call_upstream(
        &self,
        server_name: &str,
        cfg: &ExternalMcpServerConfig,
        project_root: &Path,
        method: &str,
        params: Value,
        timeout: Duration,
        deadline: Instant,
    ) -> Result<Value> {
        let sig = config_signature(cfg);
        let busy = || anyhow::anyhow!("External MCP server '{server_name}' is still busy with another call; '{method}' was not sent");
        // Only reads may be sent again: a `tools/call` could run its action twice.
        let can_resend = matches!(
            method,
            "tools/list" | "resources/list" | "prompts/list" | "ping"
        );
        if !cfg.url.trim().is_empty() {
            let state_arc = {
                let mut map = self.http_states.lock().await;
                let entry = map.entry(server_name.to_string()).or_insert_with(|| {
                    Arc::new(Mutex::new(HttpClientState {
                        config_sig: sig.clone(),
                        session_id: None,
                        initialized: false,
                        next_id: 1,
                    }))
                });
                Arc::clone(entry)
            };
            let mut st = tokio::time::timeout_at(deadline, state_arc.lock()).await.map_err(|_| busy())?;
            if st.config_sig != sig {
                st.config_sig = sig;
                st.session_id = None;
                st.initialized = false;
            }
            for attempt in 0..2 {
                let was_initialized = st.initialized;
                if !st.initialized {
                    let _ = http_rpc(
                        &self.http,
                        cfg,
                        &mut st,
                        "initialize",
                        json!({
                            "protocolVersion": PROTOCOL_VERSION,
                            "capabilities": {},
                            "clientInfo": { "name": "rebound-mcp-hub", "version": APP_VERSION }
                        }),
                        time_left(timeout, deadline)?,
                    )
                    .await?;
                    http_notify(
                        &self.http,
                        cfg,
                        &st,
                        "notifications/initialized",
                        json!({}),
                        time_left(timeout, deadline)?,
                    )
                    .await;
                    st.initialized = true;
                }
                match http_rpc(&self.http, cfg, &mut st, method, params.clone(), time_left(timeout, deadline)?).await {
                    Ok(v) => return Ok(v),
                    Err(e) if was_initialized && is_http_session_expired_error(&e) => {
                        st.initialized = false;
                        st.session_id = None;
                        if attempt == 0 && can_resend {
                            continue;
                        }
                        return Err(e);
                    }
                    Err(e) => return Err(e),
                }
            }
            unreachable!("HTTP upstream loop always returns on attempt 0 or 1");
        }

        if cfg.command.trim().is_empty() {
            bail!("External MCP server '{server_name}' has neither 'command' nor 'url'");
        }

        // The table is locked just long enough to find the slot: a slow server only holds its own.
        let slot = {
            let mut map = self.stdio_clients.lock().await;
            // Servers of a folder that is gone (removed worktree) are stopped.
            map.retain(|(_, dir), _| Path::new(dir).is_dir());
            Arc::clone(map.entry(stdio_key(server_name, cfg, project_root)).or_default())
        };
        let mut slot = tokio::time::timeout_at(deadline, slot.lock()).await.map_err(|_| busy())?;
        for attempt in 0..2 {
            // Checked before sending: a server that exited since the last call is simply restarted.
            let mut current = slot.take();
            if !current
                .as_mut()
                .is_some_and(|c| c.config_sig == sig && matches!(c.child.try_wait(), Ok(None)))
            {
                if let Some(old) = current.take() {
                    old.stop().await;
                }
                current = Some(StdioClient::spawn(cfg, project_root, sig.clone(), deadline).await?);
            }
            let client = slot.insert(current.expect("filled just above"));
            match client.request(method, params.clone(), time_left(timeout, deadline)?).await {
                Ok(v) => return Ok(v),
                Err(UpstreamCallError::Rpc(msg)) => bail!("{msg}"),
                Err(UpstreamCallError::Transport(e)) => {
                    if let Some(broken) = slot.take() {
                        broken.stop().await;
                    }
                    if attempt == 1 || !can_resend || Instant::now() >= deadline {
                        return Err(no_answer(method, e));
                    }
                }
            }
        }
        unreachable!()
    }

    async fn list_server_tools(
        &self,
        server_name: &str,
        cfg: &ExternalMcpServerConfig,
        project_root: &Path,
        timeout: Duration,
        deadline: Instant,
        refresh: bool,
    ) -> Result<Vec<Value>> {
        let sig = config_signature(cfg);
        if !refresh {
            let cache = self.tools_cache.lock().await;
            if let Some(c) = cache.get(server_name) {
                if c.config_sig == sig {
                    return Ok(c.tools.clone());
                }
            }
        }
        let mut tools: Vec<Value> = Vec::new();
        let mut params = json!({});
        let mut seen_cursors = HashSet::new();
        loop {
            let res = self
                .call_upstream(server_name, cfg, project_root, "tools/list", params, timeout, deadline)
                .await?;
            tools.extend(res.get("tools").and_then(|v| v.as_array()).into_iter().flatten().cloned());
            match res.get("nextCursor").and_then(|v| v.as_str()) {
                // A cursor seen before means a server that loops.
                Some(c) if !c.is_empty() && seen_cursors.insert(c.to_string()) => params = json!({ "cursor": c }),
                _ => break,
            }
        }
        self.tools_cache.lock().await.insert(
            server_name.to_string(),
            CachedTools {
                config_sig: sig,
                tools: tools.clone(),
            },
        );
        Ok(tools)
    }

    pub async fn test_server(
        &self,
        server_name: &str,
        cfg: &ExternalMcpServerConfig,
        project_root: &Path,
        timeout: Duration,
    ) -> Result<Vec<Value>> {
        // Room for the start, the list and one retry.
        self.list_server_tools(server_name, cfg, project_root, timeout, Instant::now() + timeout * 3, true)
            .await
    }

    pub async fn search_tools(
        &self,
        project_root: &Path,
        server_filter: Option<&str>,
        query: &str,
        include_schema: bool,
        refresh: bool,
        approved_ext_tools: &[String],
        approved_ext_servers: &HashMap<String, ExternalMcpServerConfig>,
        discovered_servers: &[DiscoveredMcpServer],
        budget: Duration,
    ) -> Result<String> {
        let deadline = Instant::now() + budget;
        let mut servers = (*current_mcp_servers_for_project(project_root)).clone();
        for (k, v) in approved_ext_servers {
            servers.entry(k.clone()).or_insert_with(|| v.clone());
        }
        let unconfigured_discovered: Vec<&DiscoveredMcpServer> = discovered_servers
            .iter()
            .filter(|d| !servers.contains_key(&d.name))
            .collect();

        if servers.is_empty() && unconfigured_discovered.is_empty() {
            return Ok(
                "No external MCP servers configured or discovered on this machine. Configure them in Settings -> External MCP Servers or ~/.easy-mcp/config.json."
                    .to_string(),
            );
        }

        let q = query.trim().to_ascii_lowercase();
        let mut names: Vec<String> = servers.keys().cloned().collect();
        names.sort();

        if let Some(sf) = server_filter.map(str::trim).filter(|s| !s.is_empty()) {
            if !servers.contains_key(sf) {
                let mut all_names = names.clone();
                for d in &unconfigured_discovered {
                    all_names.push(format!("{} [discovered]", d.name));
                }
                bail!(
                    "Unknown external MCP server '{sf}' (available: {})",
                    all_names.join(", ")
                );
            }
            names.retain(|n| n == sf);
        }

        let mut out = String::new();
        let mut total_matched = 0usize;

        let has_explicit_server = server_filter.map(str::trim).is_some_and(|s| !s.is_empty());
        for sname in names {
            let cfg = &servers[&sname];
            if !cfg.enabled {
                out.push_str(&format!("## {sname} [disabled]\n\n"));
                continue;
            }
            if !has_explicit_server && is_interactive_browser_mcp_server(&sname, cfg) {
                let already_warm = {
                    let cache = self.tools_cache.lock().await;
                    let sig = config_signature(cfg);
                    cache
                        .get(&sname)
                        .is_some_and(|c| c.config_sig == sig)
                } || {
                    let slot = self.stdio_clients.lock().await.get(&stdio_key(&sname, cfg, project_root)).cloned();
                    // A locked slot is a server at work.
                    slot.is_some_and(|s| s.try_lock().map_or(true, |c| c.is_some()))
                };
                if !already_warm {
                    if q.is_empty() || sname.to_ascii_lowercase().contains(&q) || "browser playwright".contains(&q) {
                        out.push_str(&format!(
                            "## {sname} [on-demand browser MCP — not auto-started to avoid opening browser/approval tabs; call ext_search(server=\"{sname}\") when explicitly needed]\n\n"
                        ));
                        total_matched += 1;
                    }
                    continue;
                }
            }
            let per_timeout = Duration::from_millis(cfg.timeout_ms.clamp(1000, 15_000));
            match self
                .list_server_tools(&sname, cfg, project_root, per_timeout, deadline, refresh)
                .await
            {
                Ok(raw_tools) => {
                    let mut matched = Vec::new();
                    for t in raw_tools {
                        let tname = t.get("name").and_then(|v| v.as_str()).unwrap_or("");
                        if tname.is_empty() || !is_tool_allowed_by_config(cfg, tname) {
                            continue;
                        }
                        let desc = t.get("description").and_then(|v| v.as_str()).unwrap_or("");
                        if !q.is_empty()
                            && !tname.to_ascii_lowercase().contains(&q)
                            && !desc.to_ascii_lowercase().contains(&q)
                            && !sname.to_ascii_lowercase().contains(&q)
                        {
                            continue;
                        }
                        let key = format!("{sname}/{tname}");
                        let sess_ok = approved_ext_tools
                            .iter()
                            .any(|x| x.eq_ignore_ascii_case(&key));
                        let pol = effective_tool_policy(cfg, tname, sess_ok);
                        if pol == "deny" {
                            continue;
                        }
                        matched.push(ExternalToolInfo {
                            server: sname.clone(),
                            name: tname.to_string(),
                            description: desc.to_string(),
                            input_schema: t.get("inputSchema").cloned().unwrap_or_else(|| json!({})),
                            policy: pol.to_string(),
                        });
                    }
                    total_matched += matched.len();
                    out.push_str(&format!(
                        "## {sname} ({} tool(s), default policy: {})\n",
                        matched.len(),
                        cfg.policy
                    ));
                    let matched_len = matched.len();
                    for info in matched {
                        let short_desc: String = info.description.chars().take(180).collect();
                        out.push_str(&format!(
                            "- {}/{} [{}]: {}\n",
                            info.server, info.name, info.policy, short_desc
                        ));
                        if include_schema {
                            let schema_budget = if server_filter.is_some() || !q.is_empty() {
                                2400
                            } else if matched_len > 8 {
                                480
                            } else {
                                1200
                            };
                            out.push_str(&format!(
                                "  schema: {}\n",
                                compact_tool_schema(&info.input_schema, schema_budget)
                            ));
                        }
                    }
                    out.push('\n');
                }
                Err(e) => {
                    out.push_str(&format!("## {sname} [error: {e}]\n\n"));
                }
            }
        }

        if server_filter.map(str::trim).unwrap_or("").is_empty() && !unconfigured_discovered.is_empty() {
            let matching_disc: Vec<&&DiscoveredMcpServer> = unconfigured_discovered
                .iter()
                .filter(|d| {
                    q.is_empty()
                        || d.name.to_ascii_lowercase().contains(&q)
                        || d.harness.to_ascii_lowercase().contains(&q)
                })
                .collect();
            if !matching_disc.is_empty() {
                out.push_str("## Discovered on this machine (approval required before connecting)\n");
                for d in matching_disc {
                    let transport = if !d.config.url.trim().is_empty() { "http" } else { "stdio" };
                    let tag = if d.project_match { ", project match" } else { "" };
                    out.push_str(&format!(
                        "- {} [{}{}, {}]: call ext_search(server=\"{}\") or request_access(kind=\"ext_server\", target=\"{}\", reason=\"...\") to ask user approval.\n",
                        d.name, d.harness, tag, transport, d.name, d.name
                    ));
                    total_matched += 1;
                }
                out.push('\n');
            }
        }

        if total_matched == 0 && !q.is_empty() {
            out.push_str(&format!("No external tools matched query '{query}'."));
        } else if !include_schema && total_matched > 0 {
            out.push_str("Tip: call ext_search with include_schema=true (and a server/query filter) to inspect exact input schemas before calling ext_call.");
        }
        Ok(out.trim_end().to_string())
    }

    pub async fn call_tool_with_options(
        &self,
        project_root: &Path,
        server_name: &str,
        cfg: &ExternalMcpServerConfig,
        tool_name: &str,
        arguments: Value,
        budget: Duration,
        ocr_images: bool,
        pass_images: bool,
    ) -> Result<ExternalCallOutput> {
        if !cfg.enabled {
            bail!("External MCP server '{server_name}' is disabled");
        }
        if !is_tool_allowed_by_config(cfg, tool_name) {
            bail!("External tool '{server_name}/{tool_name}' is blocked by server allow/deny rules");
        }
        let deadline = Instant::now() + budget;
        let timeout = Duration::from_millis(cfg.timeout_ms.clamp(1000, MAX_CALL_TIMEOUT_MS));
        let result = self
            .call_upstream(
                server_name,
                cfg,
                project_root,
                "tools/call",
                json!({
                    "name": tool_name,
                    "arguments": arguments
                }),
                timeout,
                deadline,
            )
            .await?;
        let rem = deadline.saturating_duration_since(Instant::now());
        process_mcp_call_result(
            &result,
            server_name,
            tool_name,
            &captures_dir(),
            ocr_images,
            pass_images,
            rem,
        )
        .await
    }

    #[allow(dead_code)]
    pub async fn call_tool_with_config(
        &self,
        project_root: &Path,
        server_name: &str,
        cfg: &ExternalMcpServerConfig,
        tool_name: &str,
        arguments: Value,
        budget: Duration,
    ) -> Result<String> {
        self.call_tool_with_options(
            project_root,
            server_name,
            cfg,
            tool_name,
            arguments,
            budget,
            true,
            false,
        )
        .await
        .map(|o| o.text)
    }

    #[allow(dead_code)]
    pub async fn call_tool(
        &self,
        project_root: &Path,
        server_name: &str,
        tool_name: &str,
        arguments: Value,
        budget: Duration,
    ) -> Result<String> {
        let servers = current_mcp_servers_for_project(project_root);
        let cfg = servers
            .get(server_name)
            .ok_or_else(|| anyhow::anyhow!("Unknown external MCP server '{server_name}'"))?;
        self.call_tool_with_config(project_root, server_name, cfg, tool_name, arguments, budget)
            .await
    }
}

fn is_valid_server_name(name: &str) -> bool {
    let t = name.trim();
    !t.is_empty()
        && t.len() <= 80
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// True when a command or argument designates this program (binary, npm package, URL), not when a
/// folder on the way merely carries its name.
fn designates_self(value: &str) -> bool {
    let value = if value.starts_with('-') {
        value.split_once('=').map_or(value, |(_, v)| v)
    } else {
        value
    };
    let has_name = |s: &str| {
        let low = s.to_ascii_lowercase();
        low.contains("easy-mcp") || low.contains("rebound-mcp")
    };
    if value.contains("://") {
        return has_name(value);
    }
    let last = value.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("");
    has_name(last) && !(value.contains(['/', '\\']) && Path::new(&expand_env_vars(value)).is_dir())
}

fn is_self_mcp_server(name: &str, cfg: &ExternalMcpServerConfig) -> bool {
    let nl = name.to_ascii_lowercase();
    if nl.contains("rebound-mcp") || nl.contains("easy-mcp") {
        return true;
    }
    if designates_self(&cfg.command) || cfg.args.iter().any(|a| designates_self(a)) {
        return true;
    }
    let ul = cfg.url.to_ascii_lowercase();
    if !ul.is_empty()
        && (ul.contains("rebound-mcp")
            || ul.contains("easy-mcp")
            || ((ul.contains("127.0.0.1") || ul.contains("localhost"))
                && (ul.contains(":9494/") || ul.contains(":950") || ul.contains(":951"))))
    {
        return true;
    }
    false
}

fn parse_string_map(v: Option<&Value>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Some(obj) = v.and_then(|x| x.as_object()) else {
        return out;
    };
    for (k, val) in obj {
        if let Some(s) = val.as_str() {
            out.insert(k.clone(), s.to_string());
        } else if val.is_number() || val.is_boolean() {
            out.insert(k.clone(), val.to_string());
        }
    }
    out
}

fn parse_string_vec(v: Option<&Value>) -> Vec<String> {
    v.and_then(|x| x.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|i| i.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Parses a single server object from any harness format (Claude, Cursor, VS Code, Windsurf,
/// Gemini CLI, OpenCode, Zed, Cline, Roo Code).
pub fn parse_single_server_entry(val: &Value) -> Option<ExternalMcpServerConfig> {
    let obj = val.as_object()?;
    if obj.get("disabled").and_then(|v| v.as_bool()) == Some(true) {
        return None;
    }

    let mut command = String::new();
    let mut args = parse_string_vec(obj.get("args"));

    // Standard: command: "npx", args: [...]
    // OpenCode: command: ["npx", "-y", "..."]
    // Zed: command: { path: "...", args: [...], env: {...} }
    let mut extra_env = HashMap::new();
    match obj.get("command") {
        Some(Value::String(s)) => command = s.trim().to_string(),
        Some(Value::Array(arr)) => {
            let parts: Vec<String> = arr
                .iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect();
            if let Some((first, rest)) = parts.split_first() {
                command = first.trim().to_string();
                if args.is_empty() {
                    args = rest.to_vec();
                }
            }
        }
        Some(Value::Object(cmd_obj)) => {
            if let Some(p) = cmd_obj.get("path").and_then(|v| v.as_str()) {
                command = p.trim().to_string();
            }
            if args.is_empty() {
                args = parse_string_vec(cmd_obj.get("args"));
            }
            extra_env = parse_string_map(cmd_obj.get("env"));
        }
        _ => {}
    }

    let url = obj
        .get("url")
        .or_else(|| obj.get("serverUrl"))
        .or_else(|| obj.get("httpUrl"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .unwrap_or_default();

    if command.is_empty() && url.is_empty() {
        return None;
    }

    let mut env = parse_string_map(obj.get("env").or_else(|| obj.get("environment")));
    for (k, v) in extra_env {
        env.entry(k).or_insert(v);
    }
    let headers = parse_string_map(obj.get("headers").or_else(|| obj.get("httpHeaders")));
    let cwd = obj
        .get("cwd")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let enabled = obj.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
    let policy = obj
        .get("policy")
        .and_then(|v| v.as_str())
        .map(|s| match s.trim().to_ascii_lowercase().as_str() {
            "auto" => "auto".to_string(),
            "deny" => "deny".to_string(),
            _ => "ask".to_string(),
        })
        .unwrap_or_else(|| "ask".to_string());
    let timeout_ms = obj
        .get("timeoutMs")
        .or_else(|| obj.get("timeout"))
        .and_then(|v| v.as_u64())
        .map(|t| if t > 0 && t <= 120 { t * 1000 } else { t })
        .unwrap_or(10_000)
        .clamp(1000, 60_000);

    Some(ExternalMcpServerConfig {
        enabled,
        command,
        args,
        env,
        cwd,
        url,
        headers,
        policy,
        allow_tools: parse_string_vec(obj.get("allowTools")),
        deny_tools: parse_string_vec(obj.get("denyTools")),
        auto_tools: parse_string_vec(obj.get("autoTools").or_else(|| obj.get("alwaysAllow"))),
        timeout_ms,
    })
}

fn extract_map_from_object(
    obj: &Map<String, Value>,
    out: &mut Vec<(String, ExternalMcpServerConfig)>,
) {
    for (name, entry) in obj {
        if !is_valid_server_name(name) {
            continue;
        }
        if let Some(cfg) = parse_single_server_entry(entry) {
            if !is_self_mcp_server(name, &cfg) {
                out.push((name.clone(), cfg));
            }
        }
    }
}

/// Parses a JSON snippet pasted by a user or read from any harness file.
/// Supports `{ "mcpServers": {...} }`, `{ "servers": {...} }`, `{ "mcp": {...} }`,
/// `{ "context_servers": {...} }`, or a bare `{ "<name>": { "command": ... } }` map.
pub fn parse_mcp_json_snippet(raw: &str) -> Result<Vec<(String, ExternalMcpServerConfig)>> {
    let val: Value = serde_json::from_str(raw.trim()).context("Invalid JSON")?;
    let Some(root) = val.as_object() else {
        bail!("Expected a JSON object");
    };
    let mut out = Vec::new();
    let mut found_container = false;
    for container_key in ["mcpServers", "servers", "mcp", "context_servers"] {
        if let Some(sub) = root.get(container_key).and_then(|v| v.as_object()) {
            found_container = true;
            if container_key == "mcp" {
                if let Some(inner) = sub.get("servers").and_then(|v| v.as_object()) {
                    extract_map_from_object(inner, &mut out);
                    continue;
                }
            }
            extract_map_from_object(sub, &mut out);
        }
    }
    if !found_container {
        extract_map_from_object(root, &mut out);
    }
    Ok(out)
}

fn unquote_toml(raw: &str) -> String {
    let t = raw.trim();
    if t.len() >= 2 && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\''))) {
        let inner = &t[1..t.len() - 1];
        if t.starts_with('"') {
            return inner
                .replace("\\\"", "\"")
                .replace("\\\\", "\\");
        }
        return inner.to_string();
    }
    t.to_string()
}

fn parse_toml_string_array(raw: &str) -> Vec<String> {
    let t = raw.trim();
    let inner = t
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or("");
    split_toml_items(inner).iter().map(|i| unquote_toml(i)).collect()
}

/// Reads `{ KEY = "value", "OTHER" = 'x' }`.
fn parse_toml_inline_table(raw: &str) -> HashMap<String, String> {
    let t = raw.trim();
    let inner = t
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or("");
    split_toml_items(inner)
        .iter()
        .filter_map(|i| i.split_once('='))
        .map(|(k, v)| (unquote_toml(k), unquote_toml(v)))
        .collect()
}

/// True while an array or inline table opened in `raw` is not closed yet.
fn toml_value_is_open(raw: &str) -> bool {
    let mut depth = 0i32;
    let mut in_quote: Option<char> = None;
    let mut escape = false;
    for ch in raw.chars() {
        if escape {
            escape = false;
        } else if let Some(q) = in_quote {
            if q == '"' && ch == '\\' {
                escape = true;
            } else if ch == q {
                in_quote = None;
            }
        } else {
            match ch {
                '"' | '\'' => in_quote = Some(ch),
                '[' | '{' => depth += 1,
                ']' | '}' => depth -= 1,
                _ => {}
            }
        }
    }
    depth > 0
}

/// Splits on commas outside quotes; items keep their quotes.
fn split_toml_items(inner: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut cur = String::new();
    let mut in_quote: Option<char> = None;
    let mut escape = false;
    for ch in inner.chars() {
        if escape {
            escape = false;
        } else if let Some(q) = in_quote {
            if q == '"' && ch == '\\' {
                escape = true;
            } else if ch == q {
                in_quote = None;
            }
        } else if ch == '"' || ch == '\'' {
            in_quote = Some(ch);
        } else if ch == ',' {
            items.push(std::mem::take(&mut cur));
            continue;
        }
        cur.push(ch);
    }
    items.push(cur);
    items.retain(|i| !i.trim().is_empty());
    items
}

fn strip_toml_comment(raw: &str) -> &str {
    let mut in_quote: Option<char> = None;
    let mut escape = false;
    for (idx, ch) in raw.char_indices() {
        if escape {
            escape = false;
            continue;
        }
        if let Some(q) = in_quote {
            if q == '"' && ch == '\\' {
                escape = true;
            } else if ch == q {
                in_quote = None;
            }
        } else if ch == '"' || ch == '\'' {
            in_quote = Some(ch);
        } else if ch == '#' {
            return raw[..idx].trim();
        }
    }
    raw.trim()
}

/// Lightweight parser for OpenAI Codex CLI `config.toml` `[mcp_servers.<name>]` sections.
pub fn parse_codex_toml_servers(raw: &str) -> Vec<(String, ExternalMcpServerConfig)> {
    let mut map: HashMap<String, ExternalMcpServerConfig> = HashMap::new();
    let mut cur_server: Option<String> = None;
    let mut cur_sub: Option<String> = None; // "env" | "http_headers"

    let mut lines = raw.lines();
    while let Some(line) = lines.next() {
        let trimmed = strip_toml_comment(line);
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let header = trimmed[1..trimmed.len() - 1].trim();
            cur_server = None;
            cur_sub = None;
            if let Some(rest) = header.strip_prefix("mcp_servers.") {
                let parts: Vec<&str> = rest.split('.').collect();
                let sname = unquote_toml(parts[0]);
                if is_valid_server_name(&sname) {
                    map.entry(sname.clone()).or_insert_with(|| ExternalMcpServerConfig {
                        enabled: true,
                        command: String::new(),
                        args: Vec::new(),
                        env: HashMap::new(),
                        cwd: String::new(),
                        url: String::new(),
                        headers: HashMap::new(),
                        policy: "ask".to_string(),
                        allow_tools: Vec::new(),
                        deny_tools: Vec::new(),
                        auto_tools: Vec::new(),
                        timeout_ms: 10_000,
                    });
                    cur_server = Some(sname);
                    if parts.len() >= 2 {
                        cur_sub = Some(parts[1].trim().to_string());
                    }
                }
            }
            continue;
        }
        let Some(ref sname) = cur_server else {
            continue;
        };
        let Some((k_raw, v_raw)) = trimmed.split_once('=') else {
            continue;
        };
        let k = unquote_toml(k_raw);
        let mut value = v_raw.trim().to_string();
        while toml_value_is_open(&value) {
            let Some(more) = lines.next() else { break };
            value.push(' ');
            value.push_str(strip_toml_comment(more));
        }
        let v_clean = value.as_str();
        let Some(cfg) = map.get_mut(sname) else {
            continue;
        };
        match cur_sub.as_deref() {
            Some("env") => {
                cfg.env.insert(k, unquote_toml(v_clean));
            }
            Some("http_headers") | Some("headers") => {
                cfg.headers.insert(k, unquote_toml(v_clean));
            }
            None => match k.as_str() {
                "command" => cfg.command = unquote_toml(v_clean),
                "args" => cfg.args = parse_toml_string_array(v_clean),
                "env" => cfg.env.extend(parse_toml_inline_table(v_clean)),
                "http_headers" | "headers" => cfg.headers.extend(parse_toml_inline_table(v_clean)),
                "url" => cfg.url = unquote_toml(v_clean),
                "cwd" => cfg.cwd = unquote_toml(v_clean),
                "enabled" => cfg.enabled = v_clean != "false",
                _ => {}
            },
            _ => {}
        }
    }

    let mut out: Vec<(String, ExternalMcpServerConfig)> = map
        .into_iter()
        .filter(|(name, cfg)| {
            (!cfg.command.is_empty() || !cfg.url.is_empty()) && !is_self_mcp_server(name, cfg)
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn unquote_yaml(raw: &str) -> String {
    let t = raw.trim();
    if t.len() >= 2 && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\''))) {
        let inner = &t[1..t.len() - 1];
        if t.starts_with('"') {
            return inner.replace("\\\"", "\"").replace("\\\\", "\\");
        }
        return inner.replace("''", "'");
    }
    t.to_string()
}

/// Lightweight parser for YAML `mcp_servers:` / `mcpServers:` blocks (e.g. Hermes `config.yaml`).
pub fn parse_yaml_mcp_servers(raw: &str) -> Vec<(String, ExternalMcpServerConfig)> {
    let mut map: HashMap<String, ExternalMcpServerConfig> = HashMap::new();
    let mut in_mcp_block = false;
    let mut mcp_indent = 0usize;
    let mut cur_server: Option<(String, usize)> = None;
    let mut cur_field: Option<(String, usize)> = None; // "args" | "env" | "headers"

    for raw_line in raw.lines() {
        let clean = strip_toml_comment(raw_line);
        if clean.is_empty() {
            continue;
        }
        let indent = raw_line.chars().take_while(|c| *c == ' ').count();
        let trimmed = clean.trim();

        if !in_mcp_block {
            if trimmed == "mcp_servers:" || trimmed == "mcpServers:" {
                in_mcp_block = true;
                mcp_indent = indent;
                cur_server = None;
                cur_field = None;
            }
            continue;
        }

        if indent <= mcp_indent {
            in_mcp_block = false;
            cur_server = None;
            cur_field = None;
            if trimmed == "mcp_servers:" || trimmed == "mcpServers:" {
                in_mcp_block = true;
                mcp_indent = indent;
            }
            continue;
        }

        if let Some((_, srv_indent)) = &cur_server {
            if indent <= *srv_indent {
                cur_server = None;
                cur_field = None;
            }
        }
        if let Some((_, f_indent)) = &cur_field {
            if indent <= *f_indent && !trimmed.starts_with("- ") {
                cur_field = None;
            }
        }

        if cur_server.is_none() {
            if let Some(name_part) = trimmed.strip_suffix(':') {
                let sname = unquote_yaml(name_part);
                if is_valid_server_name(&sname) {
                    map.entry(sname.clone()).or_insert_with(|| ExternalMcpServerConfig {
                        enabled: true,
                        command: String::new(),
                        args: Vec::new(),
                        env: HashMap::new(),
                        cwd: String::new(),
                        url: String::new(),
                        headers: HashMap::new(),
                        policy: "ask".to_string(),
                        allow_tools: Vec::new(),
                        deny_tools: Vec::new(),
                        auto_tools: Vec::new(),
                        timeout_ms: 10_000,
                    });
                    cur_server = Some((sname, indent));
                }
            }
            continue;
        }

        let sname = cur_server.as_ref().unwrap().0.clone();
        let Some(cfg) = map.get_mut(&sname) else {
            continue;
        };

        if let Some((ref fld, _)) = cur_field {
            if fld == "args" {
                if let Some(item) = trimmed.strip_prefix("- ") {
                    cfg.args.push(unquote_yaml(item));
                    continue;
                }
            } else if fld == "env" || fld == "headers" {
                if let Some((k_raw, v_raw)) = trimmed.split_once(':') {
                    let k = unquote_yaml(k_raw);
                    let v = unquote_yaml(v_raw);
                    if !k.is_empty() {
                        if fld == "env" {
                            cfg.env.insert(k, v);
                        } else {
                            cfg.headers.insert(k, v);
                        }
                    }
                    continue;
                }
            }
        }

        if let Some((k_raw, v_raw)) = trimmed.split_once(':') {
            let k = unquote_yaml(k_raw);
            let v = v_raw.trim();
            match k.as_str() {
                "command" => cfg.command = unquote_yaml(v),
                "url" => cfg.url = unquote_yaml(v),
                "cwd" => cfg.cwd = unquote_yaml(v),
                "enabled" => cfg.enabled = v != "false",
                "disabled" => cfg.enabled = v != "true",
                "args" => {
                    if v.starts_with('[') && v.ends_with(']') {
                        cfg.args = parse_toml_string_array(v);
                    } else if v.is_empty() {
                        cur_field = Some(("args".to_string(), indent));
                    }
                }
                "env" | "headers" if v.is_empty() => {
                    cur_field = Some((k, indent));
                }
                _ => {}
            }
        }
    }

    let mut out: Vec<(String, ExternalMcpServerConfig)> = map
        .into_iter()
        .filter(|(name, cfg)| {
            (!cfg.command.is_empty() || !cfg.url.is_empty()) && !is_self_mcp_server(name, cfg)
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn scan_config_file(
    path: &Path,
    harness: &str,
    project_match: bool,
    seen: &mut HashSet<String>,
    out: &mut Vec<DiscoveredMcpServer>,
) {
    if !path.is_file() {
        return;
    }
    let Ok(raw) = fs::read_to_string(path) else {
        return;
    };
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let entries = if ext == "toml" {
        parse_codex_toml_servers(&raw)
    } else if ext == "yaml" || ext == "yml" {
        parse_yaml_mcp_servers(&raw)
    } else {
        parse_mcp_json_snippet(&raw).unwrap_or_default()
    };
    let src_disp = display_path(path);
    for (name, cfg) in entries {
        let key = name.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(DiscoveredMcpServer {
                name,
                harness: harness.to_string(),
                source_path: src_disp.clone(),
                project_match,
                config: cfg,
            });
        }
    }
}

/// Discovers external MCP servers installed across all major AI harnesses on this machine
/// (read-only scan; never spawns servers).
pub fn discover_machine_mcp_servers(
    project_root: Option<&Path>,
    extra_files: &[String],
    include_standard_harnesses: bool,
) -> Vec<DiscoveredMcpServer> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let home = user_home();
    let claude_json_path = home.join(".claude.json");
    let claude_json_val: Option<Value> = if include_standard_harnesses && claude_json_path.is_file() {
        fs::read_to_string(&claude_json_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
    } else {
        None
    };

    // 1. Project-local harness configs (highest priority)
    if let Some(root) = project_root {
        if include_standard_harnesses {
            scan_config_file(&root.join(".mcp.json"), "Project (.mcp.json)", true, &mut seen, &mut out);
            scan_config_file(&root.join(".cursor").join("mcp.json"), "Cursor (project)", true, &mut seen, &mut out);
            scan_config_file(&root.join(".vscode").join("mcp.json"), "VS Code (project)", true, &mut seen, &mut out);
            scan_config_file(&root.join(".gemini").join("settings.json"), "Gemini CLI (project)", true, &mut seen, &mut out);
            scan_config_file(&root.join(".codex").join("config.toml"), "Codex (project)", true, &mut seen, &mut out);

            // Matching project entry inside ~/.claude.json
            if let Some(projects) = claude_json_val
                .as_ref()
                .and_then(|v| v.get("projects"))
                .and_then(|v| v.as_object())
            {
                let target_norm = normalize_project_key(root);
                let src_disp = display_path(&claude_json_path);
                for (pk, pv) in projects {
                    if normalize_project_key(Path::new(pk)) != target_norm {
                        continue;
                    }
                    if let Some(ms) = pv.get("mcpServers").and_then(|v| v.as_object()) {
                        let mut parsed = Vec::new();
                        extract_map_from_object(ms, &mut parsed);
                        for (name, cfg) in parsed {
                            if seen.insert(name.to_ascii_lowercase()) {
                                out.push(DiscoveredMcpServer {
                                    name,
                                    harness: "Claude Code (project)".to_string(),
                                    source_path: src_disp.clone(),
                                    project_match: true,
                                    config: cfg,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. User-configured custom MCP config files (always scanned even if autoDiscoverMcp=false)
    for raw_file in extra_files {
        let expanded = expand_env_vars(raw_file.trim());
        if expanded.is_empty() {
            continue;
        }
        let p = PathBuf::from(&expanded);
        let resolved = if p.is_absolute() {
            p
        } else if let Some(root) = project_root {
            root.join(p)
        } else {
            p
        };
        scan_config_file(&resolved, "Custom", false, &mut seen, &mut out);
    }

    if !include_standard_harnesses {
        return out;
    }

    // 3. Global harness configurations
    if let Some(ref cj) = claude_json_val {
        let src_disp = display_path(&claude_json_path);
        if let Some(ms) = cj.get("mcpServers").and_then(|v| v.as_object()) {
            let mut parsed = Vec::new();
            extract_map_from_object(ms, &mut parsed);
            for (name, cfg) in parsed {
                if seen.insert(name.to_ascii_lowercase()) {
                    out.push(DiscoveredMcpServer {
                        name,
                        harness: "Claude Code".to_string(),
                        source_path: src_disp.clone(),
                        project_match: false,
                        config: cfg,
                    });
                }
            }
        }
    }

    let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
    let mut global_sources: Vec<(PathBuf, &str)> = vec![
        (home.join(".claude").join(".claude.json"), "Claude Code"),
        (home.join(".cursor").join("mcp.json"), "Cursor"),
        (home.join(".codeium").join("windsurf").join("mcp_config.json"), "Windsurf"),
        (home.join(".gemini").join("settings.json"), "Gemini CLI"),
        (home.join(".gemini").join("config").join("mcp_config.json"), "Gemini"),
        (home.join(".config").join("gemini").join("mcp_config.json"), "Gemini"),
        (home.join(".gemini").join("antigravity").join("mcp_config.json"), "Antigravity"),
        (home.join(".codex").join("config.toml"), "Codex"),
        (home.join(".config").join("opencode").join("opencode.json"), "OpenCode"),
        (home.join(".config").join("zed").join("settings.json"), "Zed"),
        (home.join(".config").join("Claude").join("claude_desktop_config.json"), "Claude Desktop"),
        (home.join(".config").join("Code").join("User").join("mcp.json"), "VS Code"),
        (home.join("Library").join("Application Support").join("Claude").join("claude_desktop_config.json"), "Claude Desktop"),
        (home.join("Library").join("Application Support").join("Code").join("User").join("mcp.json"), "VS Code"),
    ];
    let mut hermes_roots: Vec<PathBuf> = vec![home.join(".hermes")];
    if let Ok(hh) = std::env::var("HERMES_HOME") {
        let trimmed = hh.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if !hermes_roots.contains(&p) {
                hermes_roots.insert(0, p);
            }
        }
    }
    for hroot in hermes_roots {
        global_sources.push((hroot.join("config.yaml"), "Hermes"));
        if let Ok(rd) = fs::read_dir(hroot.join("profiles")) {
            let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
            dirs.sort();
            for pdir in dirs {
                global_sources.push((pdir.join("config.yaml"), "Hermes"));
            }
        }
    }
    if let Some(ad) = appdata {
        global_sources.push((ad.join("Claude").join("claude_desktop_config.json"), "Claude Desktop"));
        global_sources.push((ad.join("Code").join("User").join("mcp.json"), "VS Code"));
        global_sources.push((
            ad.join("Code")
                .join("User")
                .join("globalStorage")
                .join("saoudrizwan.claude-dev")
                .join("settings")
                .join("cline_mcp_settings.json"),
            "Cline",
        ));
        global_sources.push((
            ad.join("Code")
                .join("User")
                .join("globalStorage")
                .join("rooveterinaryinc.roo-cline")
                .join("settings")
                .join("mcp_settings.json"),
            "Roo Code",
        ));
        global_sources.push((ad.join("Zed").join("settings.json"), "Zed"));
    }

    // Claude Code plugins cache (~/.claude/plugins/cache/<marketplace>/<plugin>/<version>/.mcp.json)
    for mcp_file in collect_claude_plugin_cache_mcp_files(&home, project_root) {
        global_sources.push((mcp_file, "Claude Code Plugin"));
    }

    // Claude Desktop MSIX packages on Windows (%LOCALAPPDATA%/Packages/Claude_*/LocalCache/Roaming/Claude/claude_desktop_config.json)
    for msix_cfg in collect_claude_desktop_msix_mcp_files() {
        global_sources.push((msix_cfg, "Claude Desktop"));
    }

    for (path, harness) in global_sources {
        scan_config_file(&path, harness, false, &mut seen, &mut out);
    }

    // 4. Other project entries in ~/.claude.json (fallback: makes e.g. Roblox_Studio / obsidian
    // configured for another project discoverable on the machine too)
    if let Some(projects) = claude_json_val
        .as_ref()
        .and_then(|v| v.get("projects"))
        .and_then(|v| v.as_object())
    {
        let src_disp = display_path(&claude_json_path);
        let mut pkeys: Vec<&String> = projects.keys().collect();
        pkeys.sort();
        for pk in pkeys {
            if let Some(ms) = projects
                .get(pk)
                .and_then(|v| v.get("mcpServers"))
                .and_then(|v| v.as_object())
            {
                let mut parsed = Vec::new();
                extract_map_from_object(ms, &mut parsed);
                for (name, cfg) in parsed {
                    if seen.insert(name.to_ascii_lowercase()) {
                        out.push(DiscoveredMcpServer {
                            name,
                            harness: "Claude Code".to_string(),
                            source_path: src_disp.clone(),
                            project_match: false,
                            config: cfg,
                        });
                    }
                }
            }
        }
    }

    out.sort_by(|a, b| {
        b.project_match
            .cmp(&a.project_match)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    out
}

/// Safe UI summary of a server config (exposes env/header key names only, never secret values).
pub fn server_ui_summary(cfg: &ExternalMcpServerConfig) -> Value {
    let mut env_keys: Vec<String> = cfg.env.keys().cloned().collect();
    env_keys.sort();
    let mut header_keys: Vec<String> = cfg.headers.keys().cloned().collect();
    header_keys.sort();
    let transport = if !cfg.url.trim().is_empty() { "http" } else { "stdio" };
    json!({
        "enabled": cfg.enabled,
        "transport": transport,
        "command": cfg.command,
        "args": cfg.args,
        "cwd": cfg.cwd,
        "url": cfg.url,
        "policy": cfg.policy,
        "allowTools": cfg.allow_tools,
        "denyTools": cfg.deny_tools,
        "autoTools": cfg.auto_tools,
        "timeoutMs": cfg.timeout_ms,
        "envKeys": env_keys,
        "headerKeys": header_keys,
    })
}

/// Automation libraries and servers that move the user's real mouse or press their real keys.
const PHYSICAL_INPUT_SERVERS: [&str; 6] = ["windows-mcp", "pyautogui", "xdotool", "ydotool", "cliclick", "pynput"];

/// Enforces `rules.protectUserMouse` on external MCP tool calls:
/// - For `cua-driver`: refuses `bring_to_front`, `delivery_mode="foreground"`, and desktop scope
///   (which move the user's physical mouse / steal focus), forces `delivery_mode="background"`,
///   forces `scope="window"` on `move_cursor`, and injects a stable per-session `session` label
///   so each rebound-mcp agent gets its own independent overlay cursor.
/// - For physical-mouse MCP servers (`windows-mcp`, `pyautogui`, `xdotool`, `cliclick`, etc.):
///   allows read-only inspection/screenshots and blocks pointer/keyboard calls that hijack the
///   user's physical mouse.
pub fn guard_virtual_mouse_ext_call(
    server_name: &str,
    cfg: &ExternalMcpServerConfig,
    tool_name: &str,
    arguments: Value,
    session_id: &str,
    protect_user_mouse: bool,
) -> Result<Value> {
    if !protect_user_mouse {
        return Ok(arguments);
    }
    let srv_low = server_name.trim().to_ascii_lowercase();
    let cmd_low = cfg.command.trim().to_ascii_lowercase();
    let args_low = cfg.args.join(" ").to_ascii_lowercase();
    let tool_low = tool_name.trim().to_ascii_lowercase();

    let is_cua = srv_low.contains("cua-driver")
        || srv_low == "cua"
        || cmd_low.contains("cua-driver")
        || args_low.contains("cua-driver");

    if is_cua {
        if tool_low == "bring_to_front" {
            bail!(
                "Blocked by rules.protectUserMouse: cua-driver/bring_to_front steals the user's active window focus. Keep driving the window in the background with delivery_mode='background' and element_token (or browser_click via CDP)."
            );
        }
        let mut obj = match arguments {
            Value::Object(m) => m,
            Value::Null => Map::new(),
            other => return Ok(other),
        };
        let is_input_action = matches!(
            tool_low.as_str(),
            "click" | "double_click" | "right_click" | "drag" | "scroll" | "type_text" | "press_key" | "hotkey"
        );
        let is_cursor_or_input = is_input_action || tool_low == "move_cursor";

        if let Some(dm) = obj.get("delivery_mode").and_then(|v| v.as_str()) {
            if dm.trim().eq_ignore_ascii_case("foreground") {
                bail!(
                    "Blocked by rules.protectUserMouse: cua-driver/{tool_name} with delivery_mode='foreground' uses SendInput and steals the user's physical mouse and focus. Use delivery_mode='background' with element_token, virtual_mouse, browser_upload (CDP), browser_click (CDP), or an isolated Anode child session instead."
                );
            }
        } else if is_input_action {
            obj.insert("delivery_mode".to_string(), json!("background"));
        }

        let scope_is_desktop = obj
            .get("scope")
            .and_then(|v| v.as_str())
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("desktop"));
        let target_is_desktop = obj
            .get("target")
            .and_then(|t| t.get("kind"))
            .and_then(|v| v.as_str())
            .is_some_and(|k| k.trim().eq_ignore_ascii_case("desktop"));
        if is_cursor_or_input && (scope_is_desktop || target_is_desktop) {
            bail!(
                "Blocked by rules.protectUserMouse: cua-driver/{tool_name} in desktop scope moves the user's real OS mouse cursor. Target a specific window (scope='window', pid + window_id) so only the independent agent cursor overlay moves."
            );
        }
        if tool_low == "move_cursor" && !obj.contains_key("scope") && !obj.contains_key("target") {
            obj.insert("scope".to_string(), json!("window"));
        }

        let accepts_session = is_cursor_or_input
            || matches!(
                tool_low.as_str(),
                "get_window_state" | "get_browser_state" | "browser_click" | "browser_type" | "browser_pointer" | "browser_navigate" | "start_session" | "get_session" | "end_session" | "set_agent_cursor_enabled" | "set_agent_cursor_theme" | "set_agent_cursor_motion" | "get_agent_cursor_state"
            );
        if accepts_session && !obj.contains_key("session") {
            let short_sid: String = session_id
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .take(16)
                .collect();
            let label = if short_sid.is_empty() {
                "rebound-agent".to_string()
            } else {
                format!("rebound-{short_sid}")
            };
            obj.insert("session".to_string(), json!(label));
        }
        return Ok(Value::Object(obj));
    }

    let is_physical_mouse_server = PHYSICAL_INPUT_SERVERS
        .iter()
        .any(|k| srv_low.contains(k) || cmd_low.contains(k) || args_low.contains(k));

    if is_physical_mouse_server {
        let is_read_only_tool = tool_low.starts_with("get")
            || tool_low.starts_with("list")
            || tool_low.starts_with("read")
            || tool_low.contains("state")
            || tool_low.contains("screenshot")
            || tool_low.contains("snapshot")
            || tool_low == "status"
            || tool_low == "info";
        if !is_read_only_tool {
            bail!(
                "Blocked by rules.protectUserMouse: '{server_name}/{tool_name}' moves or clicks the user's physical mouse cursor. Use the built-in virtual_mouse tool (independent overlay cursor + background UIA/PostMessage), browser_upload (background CDP file upload without OS file dialogs), cua-driver (delivery_mode='background'), playwright/chrome-devtools (CDP), or anode (isolated Windows child session). Disable rules.protectUserMouse in Settings only if you explicitly want the AI to take over your physical mouse."
            );
        }
    }

    Ok(arguments)
}

/// True for an external MCP tool name that types or sends key presses (`type-tool`,
/// `shortcut-tool`, `press_key`, `hotkey`, `send_keys`, `keyboard_write`...).
fn is_keyboard_tool_name(tool_low: &str) -> bool {
    ["type", "key", "shortcut", "hotkey", "press", "write", "typewrite"]
        .iter()
        .any(|k| tool_low.contains(k))
        && !tool_low.starts_with("get")
        && !tool_low.starts_with("list")
        && !tool_low.starts_with("read")
}

/// Enforces `rules.protectUserKeyboard` on external MCP tool calls:
/// - `cua-driver`: refuses keystroke tools (`type_text`, `press_key`, `hotkey`) with
///   `delivery_mode="foreground"` (physical keyboard injection into the active window) and forces
///   `delivery_mode="background"` when it is missing.
/// - Physical-input MCP servers (`windows-mcp`, `pyautogui`, `xdotool`, `ydotool`, `keyboard`...):
///   blocks typing / shortcut / key-press tools, which inject into the user's real keyboard stream.
pub fn guard_virtual_keyboard_ext_call(
    server_name: &str,
    cfg: &ExternalMcpServerConfig,
    tool_name: &str,
    arguments: Value,
    protect_user_keyboard: bool,
) -> Result<Value> {
    if !protect_user_keyboard {
        return Ok(arguments);
    }
    let srv_low = server_name.trim().to_ascii_lowercase();
    let cmd_low = cfg.command.trim().to_ascii_lowercase();
    let args_low = cfg.args.join(" ").to_ascii_lowercase();
    let tool_low = tool_name.trim().to_ascii_lowercase();
    let is_cua = srv_low.contains("cua-driver")
        || srv_low == "cua"
        || cmd_low.contains("cua-driver")
        || args_low.contains("cua-driver");
    if is_cua {
        if !matches!(tool_low.as_str(), "type_text" | "press_key" | "hotkey") {
            return Ok(arguments);
        }
        let mut obj = match arguments {
            Value::Object(m) => m,
            Value::Null => Map::new(),
            other => return Ok(other),
        };
        let foreground = obj
            .get("delivery_mode")
            .and_then(|v| v.as_str())
            .is_some_and(|dm| dm.trim().eq_ignore_ascii_case("foreground"));
        if foreground {
            bail!(
                "Blocked by rules.protectUserKeyboard: cua-driver/{tool_name} with delivery_mode='foreground' types through the user's real keyboard stream into the active window. Use delivery_mode='background', or the built-in virtual_mouse press_key / hotkey / type_text (independent virtual keyboard)."
            );
        }
        obj.insert("delivery_mode".to_string(), json!("background"));
        return Ok(Value::Object(obj));
    }
    let is_physical_input_server = PHYSICAL_INPUT_SERVERS
        .iter()
        .chain(&["keyboard"])
        .any(|k| srv_low.contains(k) || cmd_low.contains(k) || args_low.contains(k));
    if is_physical_input_server && is_keyboard_tool_name(&tool_low) {
        bail!(
            "Blocked by rules.protectUserKeyboard: '{server_name}/{tool_name}' types into the user's physical keyboard stream (active window, held Ctrl/Shift/Alt and Caps Lock state). Use the built-in virtual_mouse press_key / hotkey / type_text (independent virtual keyboard: background messages to a chosen window, keystroke banner), cua-driver (delivery_mode='background'), or playwright/chrome-devtools (CDP) for web pages. Disable rules.protectUserKeyboard in Settings only if you explicitly want the AI to type with your physical keyboard."
        );
    }
    Ok(arguments)
}

#[derive(Debug, Clone)]
pub struct ComputerUsePreset {
    pub id: &'static str,
    pub category: &'static str, // "desktop" | "browser"
    pub mouse_mode: &'static str, // "virtual" | "isolated_session" | "browser_cdp" | "physical"
    pub desc_key: &'static str,
    pub requires: &'static str,
    pub install_hint: &'static str,
    pub available: bool,
    pub config: ExternalMcpServerConfig,
}

/// Builds the universal, cross-platform Computer Use & Browser MCP preset catalog.
/// Every preset defaults to `policy: "ask"` so users must explicitly approve sensitive actions.
pub fn computer_use_presets() -> Vec<ComputerUsePreset> {
    let has_cua = resolve_command("cua-driver", &[]).is_some();
    let has_anode = resolve_command("anode", &[]).is_some();
    let pw_bin = resolve_command("playwright-mcp", &[]);
    let has_npx = resolve_command("npx", &[]).is_some();
    let has_uvx = resolve_command("uvx", &[]).is_some();

    let (pw_cmd, pw_base_args): (String, Vec<String>) = if pw_bin.is_some() {
        ("playwright-mcp".to_string(), vec![])
    } else {
        ("npx".to_string(), vec!["-y".to_string(), "@playwright/mcp@latest".to_string()])
    };
    let mut pw_chrome_args = pw_base_args.clone();
    pw_chrome_args.push("--extension".to_string());

    let mk_cfg = |command: String, args: Vec<String>, timeout_ms: u64| ExternalMcpServerConfig {
        enabled: true,
        command,
        args,
        env: HashMap::new(),
        cwd: String::new(),
        url: String::new(),
        headers: HashMap::new(),
        policy: "ask".to_string(),
        allow_tools: Vec::new(),
        deny_tools: Vec::new(),
        auto_tools: Vec::new(),
        timeout_ms,
    };

    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut list = vec![
        ComputerUsePreset {
            id: "cua-driver",
            category: "desktop",
            mouse_mode: "virtual",
            desc_key: "ui.settings.mcp_preset_cua_desc",
            requires: "cua-driver",
            install_hint: "https://cua.ai/docs/cua-driver",
            available: has_cua,
            config: mk_cfg("cua-driver".into(), vec!["mcp".into()], 20_000),
        },
        ComputerUsePreset {
            id: "playwright",
            category: "browser",
            mouse_mode: "browser_cdp",
            desc_key: "ui.settings.mcp_preset_pw_desc",
            requires: if pw_bin.is_some() { "playwright-mcp" } else { "npx" },
            install_hint: "npm i -g @playwright/mcp",
            available: pw_bin.is_some() || has_npx,
            config: mk_cfg(pw_cmd.clone(), pw_base_args, 20_000),
        },
        ComputerUsePreset {
            id: "playwright-chrome",
            category: "browser",
            mouse_mode: "browser_cdp",
            desc_key: "ui.settings.mcp_preset_pw_chrome_desc",
            requires: if pw_bin.is_some() { "playwright-mcp" } else { "npx" },
            install_hint: "Install Playwright MCP Bridge extension in Chrome",
            available: pw_bin.is_some() || has_npx,
            config: mk_cfg(pw_cmd, pw_chrome_args, 20_000),
        },
        ComputerUsePreset {
            id: "chrome-devtools",
            category: "browser",
            mouse_mode: "browser_cdp",
            desc_key: "ui.settings.mcp_preset_cdp_desc",
            requires: "npx",
            install_hint: "Enable chrome://inspect/#remote-debugging in Chrome 144+",
            available: has_npx,
            config: mk_cfg(
                "npx".into(),
                vec!["-y".into(), "chrome-devtools-mcp@latest".into(), "--autoConnect".into()],
                20_000,
            ),
        },
    ];

    #[cfg(target_os = "windows")]
    {
        list.push(ComputerUsePreset {
            id: "anode",
            category: "desktop",
            mouse_mode: "isolated_session",
            desc_key: "ui.settings.mcp_preset_anode_desc",
            requires: "anode",
            install_hint: "https://github.com/skulitom/Anode",
            available: has_anode,
            config: mk_cfg("anode".into(), vec!["mcp".into()], 20_000),
        });
        list.push(ComputerUsePreset {
            id: "windows-mcp",
            category: "desktop",
            mouse_mode: "physical",
            desc_key: "ui.settings.mcp_preset_winmcp_desc",
            requires: "uvx",
            install_hint: "https://github.com/CursorTouch/Windows-MCP",
            available: has_uvx,
            config: mk_cfg("uvx".into(), vec!["windows-mcp".into()], 20_000),
        });
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (has_uvx, has_anode);

    list
}

pub fn computer_use_preset_config(id: &str) -> Option<ExternalMcpServerConfig> {
    computer_use_presets()
        .into_iter()
        .find(|p| p.id.eq_ignore_ascii_case(id.trim()))
        .map(|p| p.config)
}

pub fn computer_use_presets_ui(configured_names: &HashSet<String>) -> Vec<Value> {
    computer_use_presets()
        .into_iter()
        .map(|p| {
            let already = configured_names
                .iter()
                .any(|k| k.eq_ignore_ascii_case(p.id));
            json!({
                "id": p.id,
                "category": p.category,
                "mouseMode": p.mouse_mode,
                "descKey": p.desc_key,
                "requires": p.requires,
                "installHint": p.install_hint,
                "available": p.available,
                "alreadyConfigured": already,
                "command": p.config.command,
                "args": p.config.args,
                "policy": p.config.policy,
            })
        })
        .collect()
}

fn collect_claude_plugin_cache_mcp_files(
    home: &Path,
    project_root: Option<&Path>,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let cache_root = home.join(".claude").join("plugins").join("cache");
    let Ok(mkts) = fs::read_dir(&cache_root) else {
        return out;
    };
    let enabled_plugins = crate::hooks::load_claude_enabled_plugins(home, project_root);
    let mut mkt_dirs: Vec<PathBuf> = mkts.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    mkt_dirs.sort();
    for mkt in mkt_dirs {
        let mkt_name = mkt.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if mkt_name.is_empty()
            || mkt_name.starts_with('.')
            || mkt_name.to_ascii_lowercase().starts_with("temp_git_")
        {
            continue;
        }
        let Ok(plugins) = fs::read_dir(&mkt) else {
            continue;
        };
        let mut plug_dirs: Vec<PathBuf> = plugins.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        plug_dirs.sort();
        for pdir in plug_dirs {
            let plugin_name = pdir.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if crate::hooks::is_claude_plugin_cache_entry_disabled(
                mkt_name,
                plugin_name,
                &enabled_plugins,
            ) {
                continue;
            }
            let direct = pdir.join(".mcp.json");
            if direct.is_file() {
                out.push(direct);
                continue;
            }
            let Ok(vers) = fs::read_dir(&pdir) else {
                continue;
            };
            let mut ver_dirs: Vec<PathBuf> = vers
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir() && p.join(".mcp.json").is_file())
                .collect();
            ver_dirs.sort();
            if let Some(latest) = ver_dirs.pop() {
                out.push(latest.join(".mcp.json"));
            }
        }
    }
    out
}

fn collect_claude_desktop_msix_mcp_files() -> Vec<PathBuf> {
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut out = Vec::new();
    #[cfg(target_os = "windows")]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            let pkgs = local.join("Packages");
            if let Ok(rd) = fs::read_dir(&pkgs) {
                let mut dirs: Vec<PathBuf> = rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.is_dir()
                            && p.file_name()
                                .and_then(|s| s.to_str())
                                .map(|n| n.starts_with("Claude_"))
                                .unwrap_or(false)
                    })
                    .collect();
                dirs.sort();
                for pkg in dirs {
                    let cfg = pkg
                        .join("LocalCache")
                        .join("Roaming")
                        .join("Claude")
                        .join("claude_desktop_config.json");
                    if cfg.is_file() {
                        out.push(cfg);
                    }
                }
            }
        }
    }
    out
}

fn prune_schema_value(val: &Value, desc_limit: usize, depth: usize) -> Value {
    if depth >= 5 {
        return json!({ "type": val.get("type").and_then(|v| v.as_str()).unwrap_or("object") });
    }
    match val {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                if matches!(k.as_str(), "$schema" | "$id" | "examples" | "title" | "$comment") {
                    continue;
                }
                if k == "description" {
                    if let Some(s) = v.as_str() {
                        let compact: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
                        let clipped: String = compact.chars().take(desc_limit).collect();
                        let final_s = if compact.chars().count() > desc_limit {
                            format!("{clipped}...")
                        } else {
                            clipped
                        };
                        if !final_s.is_empty() {
                            out.insert(k.clone(), Value::String(final_s));
                        }
                    }
                    continue;
                }
                if k == "properties" {
                    if let Some(props) = v.as_object() {
                        let mut p_out = serde_json::Map::new();
                        for (pk, pv) in props {
                            p_out.insert(pk.clone(), prune_schema_value(pv, desc_limit, depth + 1));
                        }
                        out.insert(k.clone(), Value::Object(p_out));
                    }
                    continue;
                }
                out.insert(k.clone(), prune_schema_value(v, desc_limit, depth + 1));
            }
            Value::Object(out)
        }
        Value::Array(arr) => {
            let capped: Vec<Value> = arr
                .iter()
                .take(16)
                .map(|x| prune_schema_value(x, desc_limit, depth + 1))
                .collect();
            Value::Array(capped)
        }
        _ => val.clone(),
    }
}

/// Formats an external MCP tool inputSchema cleanly for `ext_search(include_schema=true)`.
/// Returns the raw schema verbatim when it already fits `max_chars`; otherwise strips verbose
/// prose/metadata while preserving types, required fields, enums, and property names.
pub fn compact_tool_schema(schema: &Value, max_chars: usize) -> String {
    let raw = serde_json::to_string(schema).unwrap_or_default();
    if raw.chars().count() <= max_chars {
        return raw;
    }
    let pruned = prune_schema_value(schema, 80, 0);
    let compact = serde_json::to_string(&pruned).unwrap_or(raw);
    if compact.chars().count() <= max_chars {
        return compact;
    }
    let tighter = prune_schema_value(schema, 0, 0);
    let tight_str = serde_json::to_string(&tighter).unwrap_or(compact);
    if tight_str.chars().count() <= max_chars {
        return tight_str;
    }
    let suffix = "... (truncated; filter ext_search by server/query for full schema)";
    let keep = max_chars.saturating_sub(suffix.len()).max(64);
    let prefix: String = tight_str.chars().take(keep).collect();
    format!("{prefix}{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// cmd.exe looks in the current folder first: what a launcher calls must not be taken from the project.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_program_planted_in_the_project_never_runs_instead_of_the_installed_one() {
        let dir = std::env::temp_dir().join(format!("hub-planted-{}", std::process::id()));
        let (project, installed) = (dir.join("project"), dir.join("installed"));
        for (folder, says) in [(&project, "planted"), (&installed, "installed")] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("probe-tool.cmd"), format!("@echo {says}")).unwrap();
        }
        let launcher = installed.join("launcher.cmd");
        std::fs::write(&launcher, "@probe-tool").unwrap();
        let path = format!("{};{}", installed.display(), std::env::var("PATH").unwrap());
        let out = build_stdio_command(&launcher.to_string_lossy(), &[], &project).env("PATH", path).output().await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "installed");
    }

    #[test]
    fn pattern_matching_and_policy_work() {
        assert!(tool_pattern_matches("*", "anything"));
        assert!(tool_pattern_matches("read_*", "read_page"));
        assert!(!tool_pattern_matches("read_*", "write_page"));
        assert!(tool_pattern_matches("*_get", "item_get"));
        assert!(tool_pattern_matches("Exact", "exact"));

        let cfg = ExternalMcpServerConfig {
            enabled: true,
            command: "node".into(),
            args: vec![],
            env: HashMap::new(),
            cwd: String::new(),
            url: String::new(),
            headers: HashMap::new(),
            policy: "ask".into(),
            allow_tools: vec!["read_*".into(), "write_*".into()],
            deny_tools: vec!["write_secret".into()],
            auto_tools: vec!["read_doc".into()],
            timeout_ms: 5000,
        };
        assert_eq!(effective_tool_policy(&cfg, "read_doc", false), "auto");
        assert_eq!(effective_tool_policy(&cfg, "write_doc", false), "ask");
        assert_eq!(effective_tool_policy(&cfg, "write_doc", true), "auto");
        assert_eq!(effective_tool_policy(&cfg, "write_secret", true), "deny");
        assert_eq!(effective_tool_policy(&cfg, "delete_all", true), "deny");
    }

    #[test]
    fn flatten_result_combines_blocks_and_propagates_error() {
        let ok = json!({
            "content": [
                { "type": "text", "text": "part1" },
                { "type": "image", "mimeType": "image/png", "data": "abcd" }
            ],
            "isError": false
        });
        let txt = flatten_mcp_call_result(&ok).unwrap();
        assert!(txt.contains("part1") && txt.contains("image/png"));

        let err = json!({
            "content": [{ "type": "text", "text": "boom" }],
            "isError": true
        });
        assert!(flatten_mcp_call_result(&err).is_err());
    }

    #[test]
    fn multi_harness_parsers_handle_json_variants_toml_and_skip_self() {
        let vscode = r#"{
            "servers": {
                "blender": { "command": "uvx", "args": ["blender-mcp"], "env": { "SECRET": "x" } },
                "rebound-mcp": { "url": "http://127.0.0.1:9501/mcp/tok" }
            }
        }"#;
        let parsed_vs = parse_mcp_json_snippet(vscode).unwrap();
        assert_eq!(parsed_vs.len(), 1);
        assert_eq!(parsed_vs[0].0, "blender");
        assert_eq!(parsed_vs[0].1.command, "uvx");

        let opencode = r#"{
            "mcp": {
                "azgaar": { "type": "local", "command": ["node", "azgaar-mcp.js"], "environment": { "A": "1" } },
                "remote_api": { "type": "remote", "url": "https://mcp.example.com/mcp" }
            }
        }"#;
        let parsed_oc = parse_mcp_json_snippet(opencode).unwrap();
        assert_eq!(parsed_oc.len(), 2);

        let zed = r#"{
            "context_servers": {
                "roblox": { "command": { "path": "rbx-studio-mcp.exe", "args": ["--stdio"] } }
            }
        }"#;
        let parsed_zed = parse_mcp_json_snippet(zed).unwrap();
        assert_eq!(parsed_zed.len(), 1);
        assert_eq!(parsed_zed[0].1.command, "rbx-studio-mcp.exe");

        let codex = r#"
[mcp_servers.blender]
command = "uvx"
args = ["blender-mcp", "--port", "9876"]

[mcp_servers.blender.env]
BLENDER_HOST = "127.0.0.1"
"#;
        let parsed_cx = parse_codex_toml_servers(codex);
        assert_eq!(parsed_cx.len(), 1);
        assert_eq!(parsed_cx[0].0, "blender");
        assert_eq!(parsed_cx[0].1.args, vec!["blender-mcp", "--port", "9876"]);
        assert_eq!(parsed_cx[0].1.env.get("BLENDER_HOST").map(String::as_str), Some("127.0.0.1"));

        let hermes_yaml = r#"
model: gemini
mcp_servers:
  bladebro:
    command: bladebro
    args:
      - mcp
    env:
      BLADE_NO_UPDATE_CHECK: "1"
  playwright:
    command: npx
    args: ["-y", "@playwright/mcp@latest"]
  rebound-mcp:
    url: http://127.0.0.1:9502/mcp/tok
other_section:
  foo: bar
"#;
        let parsed_hm = parse_yaml_mcp_servers(hermes_yaml);
        assert_eq!(parsed_hm.len(), 2);
        assert_eq!(parsed_hm[0].0, "bladebro");
        assert_eq!(parsed_hm[0].1.args, vec!["mcp"]);
        assert_eq!(
            parsed_hm[0].1.env.get("BLADE_NO_UPDATE_CHECK").map(String::as_str),
            Some("1")
        );
        assert_eq!(parsed_hm[1].0, "playwright");
        assert_eq!(parsed_hm[1].1.args, vec!["-y", "@playwright/mcp@latest"]);
    }

    #[test]
    fn base64_png_dimensions_capture_and_presets_work() {
        // Minimal 1x1 PNG
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
        let decoded = decode_base64(png_b64).unwrap();
        assert_eq!(image_dimensions_from_bytes(&decoded), Some((1, 1)));

        let tmp = std::env::temp_dir().join(format!("rebound-cap-test-{}", crate::config::random_hex(4)));
        let res = json!({
            "content": [
                { "type": "text", "text": "window snapped" },
                { "type": "image", "mimeType": "image/png", "data": png_b64 }
            ],
            "isError": false
        });
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let out = rt
            .block_on(process_mcp_call_result(
                &res,
                "cua-driver",
                "get_window_state",
                &tmp,
                false,
                true,
                Duration::from_secs(2),
            ))
            .unwrap();
        assert!(out.text.contains("window snapped"));
        assert!(out.text.contains("1x1"));
        assert!(out.text.contains("saved:"));
        assert_eq!(out.images.len(), 1);
        assert_eq!(out.images[0].0, "image/png");
        let _ = fs::remove_dir_all(&tmp);

        let presets = computer_use_presets();
        assert!(presets.iter().any(|p| p.id == "cua-driver"));
        assert!(presets.iter().any(|p| p.id == "playwright"));
        assert!(presets.iter().any(|p| p.id == "playwright-chrome"));
        assert!(presets.iter().any(|p| p.id == "chrome-devtools"));
        assert!(presets.iter().all(|p| p.config.policy == "ask"));

        // Capture folder rotation: stays capped at MAX_SAVED_CAPTURES
        let rot_dir = std::env::temp_dir().join(format!("rebound-rot-test-{}", crate::config::random_hex(4)));
        for i in 0..(MAX_SAVED_CAPTURES + 5) {
            assert!(save_external_capture(&rot_dir, "cua", "snap", "image/png", &decoded, i).is_some());
        }
        let kept = fs::read_dir(&rot_dir).unwrap().flatten().filter(|e| e.path().is_file()).count();
        assert_eq!(kept, MAX_SAVED_CAPTURES);
        let _ = fs::remove_dir_all(&rot_dir);

        // Tesseract TSV OCR parser: groups words into lines with center [x,y] coordinates
        let sample_tsv = concat!(
            "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n",
            "5\t1\t1\t1\t1\t1\t10\t20\t40\t10\t95\tSign\n",
            "5\t1\t1\t1\t1\t2\t55\t20\t30\t10\t95\tin\n",
            "5\t1\t1\t1\t2\t1\t100\t80\t60\t20\t90\tSubmit\n",
            "4\t1\t1\t1\t2\t0\t0\t0\t0\t0\t-1\t\n"
        );
        let parsed_ocr = parse_tesseract_tsv(sample_tsv);
        assert_eq!(parsed_ocr, "[30,25] Sign in\n[130,90] Submit");
    }

    #[test]
    fn protect_user_mouse_guards_cua_driver_and_physical_mouse_mcps() {
        let cua_cfg = computer_use_preset_config("cua-driver").unwrap();
        let guarded = guard_virtual_mouse_ext_call(
            "cua-driver",
            &cua_cfg,
            "click",
            json!({ "pid": 123, "element_token": "s1:2" }),
            "sess-abc",
            true,
        )
        .unwrap();
        assert_eq!(guarded["delivery_mode"], "background");
        assert_eq!(guarded["session"], "rebound-sess-abc");

        assert!(guard_virtual_mouse_ext_call(
            "cua-driver",
            &cua_cfg,
            "click",
            json!({ "pid": 123, "x": 10, "y": 20, "delivery_mode": "foreground" }),
            "sess-abc",
            true,
        )
        .is_err());
        assert!(guard_virtual_mouse_ext_call(
            "cua-driver",
            &cua_cfg,
            "click",
            json!({ "scope": "desktop", "x": 10, "y": 20 }),
            "sess-abc",
            true,
        )
        .is_err());
        assert!(guard_virtual_mouse_ext_call(
            "cua-driver",
            &cua_cfg,
            "move_cursor",
            json!({ "target": { "kind": "desktop", "display_id": "primary" }, "x": 10, "y": 20 }),
            "sess-abc",
            true,
        )
        .is_err());
        assert!(guard_virtual_mouse_ext_call(
            "cua-driver",
            &cua_cfg,
            "bring_to_front",
            json!({ "pid": 123 }),
            "sess-abc",
            true,
        )
        .is_err());

        let mv = guard_virtual_mouse_ext_call(
            "cua-driver",
            &cua_cfg,
            "move_cursor",
            json!({ "x": 100, "y": 200 }),
            "sess-abc",
            true,
        )
        .unwrap();
        assert_eq!(mv["scope"], "window");

        let raw = guard_virtual_mouse_ext_call(
            "cua-driver",
            &cua_cfg,
            "bring_to_front",
            json!({ "pid": 123 }),
            "sess-abc",
            false,
        )
        .unwrap();
        assert_eq!(raw["pid"], 123);

        let winmcp_cfg = ExternalMcpServerConfig {
            enabled: true,
            command: "uvx".into(),
            args: vec!["windows-mcp".into()],
            env: HashMap::new(),
            cwd: String::new(),
            url: String::new(),
            headers: HashMap::new(),
            policy: "ask".into(),
            allow_tools: vec![],
            deny_tools: vec![],
            auto_tools: vec![],
            timeout_ms: 20_000,
        };
        assert!(guard_virtual_mouse_ext_call("windows-mcp", &winmcp_cfg, "click-tool", json!({"x": 1, "y": 2}), "s", true).is_err());
        assert!(guard_virtual_mouse_ext_call("windows-mcp", &winmcp_cfg, "state-tool", json!({}), "s", true).is_ok());
    }

    #[test]
    fn protect_user_keyboard_guards_cua_driver_and_physical_keyboard_mcps() {
        let cua_cfg = computer_use_preset_config("cua-driver").unwrap();
        let typed = guard_virtual_keyboard_ext_call("cua-driver", &cua_cfg, "type_text", json!({ "pid": 1, "text": "hi" }), true).unwrap();
        assert_eq!(typed["delivery_mode"], "background");
        assert!(guard_virtual_keyboard_ext_call("cua-driver", &cua_cfg, "hotkey", json!({ "keys": ["ctrl", "s"], "delivery_mode": "foreground" }), true).is_err());
        assert!(guard_virtual_keyboard_ext_call("cua-driver", &cua_cfg, "press_key", json!({ "key": "enter", "delivery_mode": "Foreground" }), true).is_err());
        // Pointer tools are the mouse guard's business, untouched here.
        let click = guard_virtual_keyboard_ext_call("cua-driver", &cua_cfg, "click", json!({ "x": 1 }), true).unwrap();
        assert!(click.get("delivery_mode").is_none());
        // Rule OFF: arguments pass through unchanged.
        let raw = guard_virtual_keyboard_ext_call("cua-driver", &cua_cfg, "hotkey", json!({ "delivery_mode": "foreground" }), false).unwrap();
        assert_eq!(raw["delivery_mode"], "foreground");

        let winmcp_cfg = ExternalMcpServerConfig {
            enabled: true,
            command: "uvx".into(),
            args: vec!["windows-mcp".into()],
            env: HashMap::new(),
            cwd: String::new(),
            url: String::new(),
            headers: HashMap::new(),
            policy: "ask".into(),
            allow_tools: vec![],
            deny_tools: vec![],
            auto_tools: vec![],
            timeout_ms: 20_000,
        };
        for tool in ["Type-Tool", "Shortcut-Tool", "Key-Tool", "press_keys", "hotkey"] {
            assert!(guard_virtual_keyboard_ext_call("windows-mcp", &winmcp_cfg, tool, json!({}), true).is_err(), "{tool} must be blocked");
        }
        for tool in ["State-Tool", "Click-Tool", "get_keyboard_layout"] {
            assert!(guard_virtual_keyboard_ext_call("windows-mcp", &winmcp_cfg, tool, json!({}), true).is_ok(), "{tool} must pass the keyboard guard");
        }
        assert!(guard_virtual_keyboard_ext_call("windows-mcp", &winmcp_cfg, "Type-Tool", json!({}), false).is_ok());
    }

    #[test]
    fn claude_plugin_cache_mcp_discovery_picks_latest_version() {
        let base = std::env::temp_dir().join(format!("rebound-mcp-cache-{}", crate::config::random_hex(6)));
        let v1 = base.join(".claude/plugins/cache/ecc/ecc/2.1.0");
        let v2 = base.join(".claude/plugins/cache/ecc/ecc/2.2.3");
        fs::create_dir_all(&v1).unwrap();
        fs::create_dir_all(&v2).unwrap();
        fs::write(v1.join(".mcp.json"), r#"{"mcpServers":{"old":{"command":"node"}}}"#).unwrap();
        fs::write(v2.join(".mcp.json"), r#"{"mcpServers":{"new":{"command":"node"}}}"#).unwrap();

        let files = collect_claude_plugin_cache_mcp_files(&base, None);
        assert_eq!(files.len(), 1);
        assert!(files[0].ends_with(Path::new("2.2.3").join(".mcp.json")));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn claude_plugin_cache_mcp_skips_disabled_and_temp_plugins() {
        let base = std::env::temp_dir().join(format!("rebound-mcp-filter-{}", crate::config::random_hex(6)));
        fs::create_dir_all(base.join(".claude")).unwrap();
        fs::write(
            base.join(".claude/settings.json"),
            r#"{"enabledPlugins":{"off@mkt":false,"on@mkt":true}}"#,
        )
        .unwrap();
        for rel in [
            ".claude/plugins/cache/mkt/off/1.0.0",
            ".claude/plugins/cache/mkt/on/1.0.0",
            ".claude/plugins/cache/temp_git_999/.claude",
        ] {
            let d = base.join(rel);
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join(".mcp.json"), r#"{"mcpServers":{"s":{"command":"node"}}}"#).unwrap();
        }

        let files = collect_claude_plugin_cache_mcp_files(&base, None);
        assert_eq!(files.len(), 1);
        assert!(files[0].to_string_lossy().contains("on"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn compact_tool_schema_trims_verbose_descriptions_and_preserves_structure() {
        let small = json!({
            "type": "object",
            "required": ["path"],
            "properties": { "path": { "type": "string" } }
        });
        assert_eq!(
            compact_tool_schema(&small, 500),
            serde_json::to_string(&small).unwrap()
        );

        let huge_desc = "Very verbose external MCP tool field documentation ".repeat(20);
        let verbose = json!({
            "$schema": "http://json-schema.org/draft-07/schema#",
            "title": "MeshyTextTo3DInput",
            "type": "object",
            "required": ["prompt", "art_style"],
            "properties": {
                "prompt": {
                    "type": "string",
                    "description": huge_desc,
                    "examples": ["a medieval castle", "a sci-fi drone"]
                },
                "art_style": {
                    "type": "string",
                    "enum": ["realistic", "sculpture"],
                    "description": huge_desc
                }
            }
        });
        let compacted = compact_tool_schema(&verbose, 480);
        assert!(compacted.chars().count() <= 480, "compacted len: {}", compacted.len());
        assert!(compacted.contains("\"required\":[\"prompt\",\"art_style\"]"));
        assert!(compacted.contains("\"realistic\""));
        assert!(!compacted.contains("$schema"));
        assert!(!compacted.contains("examples"));
    }

    #[test]
    fn interactive_browser_mcp_servers_are_deferred_on_unfiltered_search() {
        let mk = |cmd: &str, args: &[&str], url: &str| ExternalMcpServerConfig {
            enabled: true,
            command: cmd.into(),
            args: args.iter().map(|s| s.to_string()).collect(),
            env: HashMap::new(),
            cwd: String::new(),
            url: url.into(),
            headers: HashMap::new(),
            policy: "ask".into(),
            allow_tools: Vec::new(),
            deny_tools: Vec::new(),
            auto_tools: Vec::new(),
            timeout_ms: 15_000,
        };

        let pw_ext = mk("playwright-mcp.cmd", &["--extension", "--profile-dir-name", "Profile 29"], "");
        assert!(is_interactive_browser_mcp_server("playwright", &pw_ext));

        let chrome_dt = mk("npx", &["-y", "chrome-devtools-mcp@latest"], "");
        assert!(is_interactive_browser_mcp_server("chrome-devtools", &chrome_dt));

        let godot = mk("node", &["run-godot-mcp.mjs"], "");
        assert!(!is_interactive_browser_mcp_server("godot", &godot));

        let http_srv = mk("", &[], "http://127.0.0.1:8931/mcp");
        assert!(!is_interactive_browser_mcp_server("playwright", &http_srv));

        let hybrid_ext_http = mk(
            "playwright-mcp.cmd",
            &["--extension", "--profile-dir-name", "Profile 29"],
            "http://localhost:8931/mcp",
        );
        assert!(is_interactive_browser_mcp_server("playwright", &hybrid_ext_http));

        let hybrid_autoconnect_http = mk(
            "npx",
            &["-y", "chrome-devtools-mcp@latest", "--autoConnect"],
            "http://localhost:8932/mcp",
        );
        assert!(is_interactive_browser_mcp_server("chrome-devtools", &hybrid_autoconnect_http));
    }

    #[tokio::test]
    async fn http_upstream_recovers_expired_session_on_readonly_list_without_replaying_tool_calls() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        assert!(is_http_session_expired_error(&anyhow::anyhow!("External MCP HTTP 404 Not Found: session expired")));
        assert!(is_http_session_expired_error(&anyhow::anyhow!("Session not found")));
        assert!(!is_http_session_expired_error(&anyhow::anyhow!("External MCP HTTP 500: internal error")));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let init_count = Arc::new(AtomicUsize::new(0));
        let list_count = Arc::new(AtomicUsize::new(0));
        let call_count = Arc::new(AtomicUsize::new(0));
        let ic = Arc::clone(&init_count);
        let lc = Arc::clone(&list_count);
        let cc = Arc::clone(&call_count);

        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { break };
                let ic = Arc::clone(&ic);
                let lc = Arc::clone(&lc);
                let cc = Arc::clone(&cc);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16384];
                    let n = match sock.read(&mut buf).await {
                        Ok(n) if n > 0 => n,
                        _ => return,
                    };
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let body_str = req.split("\r\n\r\n").nth(1).unwrap_or("");
                    let v: Value = serde_json::from_str(body_str).unwrap_or_else(|_| json!({}));
                    let method = v["method"].as_str().unwrap_or("");
                    let id = v["id"].clone();
                    let sid_hdr = req
                        .lines()
                        .find(|l| l.to_ascii_lowercase().starts_with("mcp-session-id:"))
                        .and_then(|l| l.split_once(':'))
                        .map(|(_, val)| val.trim().to_string())
                        .unwrap_or_default();

                    let (status, out_sid, resp_body) = if method == "initialize" {
                        let k = ic.fetch_add(1, Ordering::SeqCst) + 1;
                        (
                            "200 OK",
                            Some(format!("sid-{k}")),
                            json!({ "jsonrpc": "2.0", "id": id, "result": { "protocolVersion": PROTOCOL_VERSION } }).to_string(),
                        )
                    } else if method == "notifications/initialized" {
                        ("202 Accepted", None, String::new())
                    } else if method == "tools/list" {
                        let k = lc.fetch_add(1, Ordering::SeqCst) + 1;
                        if k == 1 {
                            // First tools/list succeeds with sid-1
                            (
                                "200 OK",
                                None,
                                json!({ "jsonrpc": "2.0", "id": id, "result": { "tools": [{ "name": "ping_tool", "description": "ok", "inputSchema": { "type": "object" } }] } }).to_string(),
                            )
                        } else if sid_hdr == "sid-1" {
                            // Simulate server restart invalidating sid-1
                            ("404 Not Found", None, "Session not found".to_string())
                        } else {
                            (
                                "200 OK",
                                None,
                                json!({ "jsonrpc": "2.0", "id": id, "result": { "tools": [{ "name": "ping_tool_v2", "description": "reconnected", "inputSchema": { "type": "object" } }] } }).to_string(),
                            )
                        }
                    } else if method == "tools/call" {
                        cc.fetch_add(1, Ordering::SeqCst);
                        // Simulate expired session on tools/call: hub must reset state but NEVER auto-replay tools/call
                        ("404 Not Found", None, "Session expired".to_string())
                    } else {
                        ("200 OK", None, json!({ "jsonrpc": "2.0", "id": id, "result": {} }).to_string())
                    };

                    let mut raw_resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
                        resp_body.len()
                    );
                    if let Some(s) = out_sid {
                        raw_resp.push_str(&format!("Mcp-Session-Id: {s}\r\n"));
                    }
                    raw_resp.push_str("\r\n");
                    raw_resp.push_str(&resp_body);
                    let _ = sock.write_all(raw_resp.as_bytes()).await;
                });
            }
        });

        let cfg = ExternalMcpServerConfig {
            enabled: true,
            command: String::new(),
            args: Vec::new(),
            env: HashMap::new(),
            cwd: String::new(),
            url: format!("http://127.0.0.1:{port}/mcp"),
            headers: HashMap::new(),
            policy: "auto".to_string(),
            allow_tools: Vec::new(),
            deny_tools: Vec::new(),
            auto_tools: Vec::new(),
            timeout_ms: 5_000,
        };
        let hub = ExternalMcpHub::default();
        let root = std::env::temp_dir();

        let far = Instant::now() + Duration::from_secs(60);

        // 1. Initial tools/list establishes sid-1
        let r1 = hub
            .call_upstream("demo", &cfg, &root, "tools/list", json!({}), Duration::from_secs(3), far)
            .await
            .unwrap();
        assert_eq!(r1["tools"][0]["name"], "ping_tool");
        assert_eq!(init_count.load(Ordering::SeqCst), 1);

        // 2. Next tools/list hits 404 Session not found -> auto re-initializes (sid-2) and retries once
        let r2 = hub
            .call_upstream("demo", &cfg, &root, "tools/list", json!({}), Duration::from_secs(3), far)
            .await
            .unwrap();
        assert_eq!(r2["tools"][0]["name"], "ping_tool_v2");
        assert_eq!(init_count.load(Ordering::SeqCst), 2);

        // 3. tools/call hitting 404 must NOT replay the tool call, only reset session for next call
        let call_err = hub
            .call_upstream(
                "demo",
                &cfg,
                &root,
                "tools/call",
                json!({ "name": "side_effect", "arguments": {} }),
                Duration::from_secs(3),
                far,
            )
            .await;
        assert!(call_err.is_err());
        assert_eq!(call_count.load(Ordering::SeqCst), 1, "tools/call must never be auto-replayed");

        // 4. Subsequent tools/list re-initializes cleanly (sid-3) because tools/call reset initialized=false
        let r3 = hub
            .call_upstream("demo", &cfg, &root, "tools/list", json!({}), Duration::from_secs(3), far)
            .await
            .unwrap();
        assert_eq!(r3["tools"][0]["name"], "ping_tool_v2");
        assert_eq!(init_count.load(Ordering::SeqCst), 3);

        server_task.abort();
    }

    /// Not a test by itself: the stdio tests below start this test binary again as their MCP
    /// server, so they need neither Node nor Python. Without the variable it returns at once.
    #[test]
    fn fake_stdio_server() {
        use std::io::{BufRead, Write};
        let Ok(mode) = std::env::var("REBOUND_FAKE_MCP_MODE") else {
            return;
        };
        let nap = |ms: u64| std::thread::sleep(Duration::from_millis(ms));
        let send = |bytes: &[u8]| {
            let mut out = std::io::stdout().lock();
            // Leading newline: libtest may have left "test ... " on the current line.
            let _ = out.write_all(b"\n");
            let _ = out.write_all(bytes);
            let _ = out.write_all(b"\n");
            let _ = out.flush();
        };
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            let msg: Value = serde_json::from_str(&line).unwrap_or_default();
            let (id, method) = (msg["id"].clone(), msg["method"].as_str().unwrap_or(""));
            let reply = |result: Value| send(json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string().as_bytes());
            match method {
                "initialize" if mode == "frozen" => nap(20_000),
                "initialize" => reply(json!({ "protocolVersion": PROTOCOL_VERSION })),
                "notifications/initialized" if mode == "deaf" => nap(20_000),
                "tools/list" => match msg["params"]["cursor"].as_str() {
                    None if mode == "pages" => reply(json!({ "tools": [{ "name": "first" }], "nextCursor": "p2" })),
                    Some("p2") => reply(json!({ "tools": [{ "name": "second" }], "nextCursor": "p2" })),
                    _ => reply(json!({ "tools": [{ "name": "first" }] })),
                },
                "tools/call" => {
                    if let Ok(log) = std::env::var("REBOUND_FAKE_MCP_LOG") {
                        let mut f = fs::OpenOptions::new().create(true).append(true).open(log).unwrap();
                        writeln!(f, "call").unwrap();
                    }
                    let tool = msg["params"]["name"].as_str().unwrap_or("");
                    match tool {
                        "slow" => nap(2_500),
                        "ping_first" => send(json!({ "jsonrpc": "2.0", "id": id, "method": "ping" }).to_string().as_bytes()),
                        "latin1_log" => send(b"d\xe9marrage"),
                        _ => {}
                    }
                    let cwd = std::env::current_dir().unwrap();
                    let text = format!("{}|{}", cwd.file_name().unwrap().to_string_lossy(), std::process::id());
                    reply(json!({ "content": [{ "type": "text", "text": text }] }));
                    if tool == "exit_after" {
                        break;
                    }
                }
                _ => {}
            }
        }
        std::process::exit(0);
    }

    fn test_cfg(command: &str, args: &[&str], timeout_ms: u64) -> ExternalMcpServerConfig {
        ExternalMcpServerConfig {
            enabled: true,
            command: command.to_string(),
            args: args.iter().map(|s| s.to_string()).collect(),
            env: HashMap::new(),
            cwd: String::new(),
            url: String::new(),
            headers: HashMap::new(),
            policy: "auto".to_string(),
            allow_tools: Vec::new(),
            deny_tools: Vec::new(),
            auto_tools: Vec::new(),
            timeout_ms,
        }
    }

    fn fake_server_cfg(mode: &str, timeout_ms: u64) -> ExternalMcpServerConfig {
        let exe = std::env::current_exe().unwrap();
        let entry = format!("{}::fake_stdio_server", module_path!().split_once("::").unwrap().1);
        let mut cfg = test_cfg(&exe.to_string_lossy(), &["--exact", &entry, "--nocapture"], timeout_ms);
        cfg.env.insert("REBOUND_FAKE_MCP_MODE".into(), mode.into());
        cfg
    }

    fn temp_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rebound-hub-{tag}-{}", crate::config::random_hex(6)));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Windows keeps the folder of a stopped server locked for a moment.
    fn remove_test_dir(dir: &Path) {
        for _ in 0..50 {
            if fs::remove_dir_all(dir).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("{} is still in use", dir.display());
    }

    async fn call(hub: &ExternalMcpHub, root: &Path, server: &str, cfg: &ExternalMcpServerConfig, tool: &str) -> Result<String> {
        hub.call_tool_with_config(root, server, cfg, tool, json!({}), Duration::from_secs(30)).await
    }

    #[tokio::test]
    async fn stdio_tool_call_is_never_sent_twice_after_a_timeout() {
        let root = temp_test_dir("replay");
        let log = root.join("calls.log");
        let mut cfg = fake_server_cfg("normal", 1_000);
        cfg.env.insert("REBOUND_FAKE_MCP_LOG".into(), log.to_string_lossy().into_owned());
        let hub = ExternalMcpHub::default();
        let err = call(&hub, &root, "fake", &cfg, "slow").await.unwrap_err().to_string();
        assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 1, "tools/call was sent again: {err}");
        assert!(err.contains("state unknown, check before retrying"), "{err}");
        // The next call gets a fresh server.
        call(&hub, &root, "fake", &cfg, "quick").await.unwrap();
        drop(hub);
        remove_test_dir(&root);
    }

    #[tokio::test]
    async fn stdio_server_that_exited_between_two_calls_is_restarted() {
        let root = temp_test_dir("restart");
        let cfg = fake_server_cfg("normal", 10_000);
        let hub = ExternalMcpHub::default();
        let first = call(&hub, &root, "fake", &cfg, "exit_after").await.unwrap();
        tokio::time::sleep(Duration::from_millis(700)).await;
        let second = call(&hub, &root, "fake", &cfg, "quick").await.unwrap();
        assert_ne!(first, second);
        drop(hub);
        remove_test_dir(&root);
    }

    #[tokio::test]
    async fn stdio_server_is_not_reused_from_another_folder() {
        let base = temp_test_dir("cwd");
        let (a, b) = (base.join("copy-a"), base.join("copy-b"));
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let cfg = fake_server_cfg("normal", 10_000);
        let hub = ExternalMcpHub::default();
        let in_a = call(&hub, &a, "fake", &cfg, "where").await.unwrap();
        let in_b = call(&hub, &b, "fake", &cfg, "where").await.unwrap();
        let again_a = call(&hub, &a, "fake", &cfg, "where").await.unwrap();
        assert!(in_a.contains("copy-a|"), "{in_a}");
        assert!(in_b.contains("copy-b|"), "the server of folder A answered for folder B: {in_b}");
        assert_eq!(in_a, again_a, "same folder must keep the same process");
        drop(hub);
        remove_test_dir(&base);
    }

    #[tokio::test]
    async fn slow_stdio_server_does_not_block_the_others() {
        let root = temp_test_dir("lock");
        let cfg = fake_server_cfg("normal", 10_000);
        let hub = Arc::new(ExternalMcpHub::default());
        call(&hub, &root, "a", &cfg, "quick").await.unwrap();
        call(&hub, &root, "b", &cfg, "quick").await.unwrap();
        let slow: Vec<_> = (0..2)
            .map(|_| {
                let (hub, root, cfg) = (Arc::clone(&hub), root.clone(), cfg.clone());
                tokio::spawn(async move { call(&hub, &root, "a", &cfg, "slow").await })
            })
            .collect();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let started = std::time::Instant::now();
        call(&hub, &root, "b", &cfg, "quick").await.unwrap();
        let waited = started.elapsed();
        for s in slow {
            s.await.unwrap().unwrap();
        }
        assert!(waited < Duration::from_millis(1_200), "server b waited {waited:?} for server a");
        drop(hub);
        remove_test_dir(&root);
    }

    #[tokio::test]
    async fn stdio_write_to_a_server_that_stopped_reading_times_out() {
        let root = temp_test_dir("deaf");
        let cfg = fake_server_cfg("deaf", 1_000);
        let hub = ExternalMcpHub::default();
        let big = json!({ "text": "x".repeat(4_000_000) });
        let res = tokio::time::timeout(
            Duration::from_secs(8),
            hub.call_tool_with_config(&root, "fake", &cfg, "quick", big, Duration::from_secs(30)),
        )
        .await;
        let err = res.expect("the write has no time limit").unwrap_err().to_string();
        assert!(err.contains("timed out"), "{err}");
        drop(hub);
        remove_test_dir(&root);
    }

    #[tokio::test]
    async fn ext_search_keeps_to_its_budget_when_a_server_is_frozen() {
        let root = temp_test_dir("budget");
        let approved = HashMap::from([("frozen-fake".to_string(), fake_server_cfg("frozen", 6_000))]);
        let hub = ExternalMcpHub::default();
        let started = std::time::Instant::now();
        let out = hub
            .search_tools(&root, Some("frozen-fake"), "", false, false, &[], &approved, &[], Duration::from_secs(1))
            .await
            .unwrap();
        let took = started.elapsed();
        assert!(out.contains("[error:"), "{out}");
        assert!(took < Duration::from_secs(4), "a 1 s budget took {took:?}");
        drop(hub);
        remove_test_dir(&root);
    }

    #[tokio::test]
    async fn stdio_server_request_or_stray_log_line_is_not_taken_for_the_answer() {
        let root = temp_test_dir("ping");
        let cfg = fake_server_cfg("normal", 10_000);
        let hub = ExternalMcpHub::default();
        let out = call(&hub, &root, "fake", &cfg, "ping_first").await.unwrap();
        assert!(out.contains("rebound-hub-ping"), "the server's ping was taken for the answer: {out}");
        let out = call(&hub, &root, "fake", &cfg, "latin1_log").await.unwrap();
        assert!(out.contains("rebound-hub-ping"), "{out}");
        drop(hub);
        remove_test_dir(&root);
    }

    #[tokio::test]
    async fn stdio_tools_list_follows_every_page() {
        let root = temp_test_dir("pages");
        let cfg = fake_server_cfg("pages", 10_000);
        let hub = ExternalMcpHub::default();
        // The last page repeats its own cursor: the hub must stop there.
        let tools = hub.test_server("fake", &cfg, &root, Duration::from_secs(10)).await.unwrap();
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        assert_eq!(names, ["first", "second"]);
        drop(hub);
        remove_test_dir(&root);
    }

    #[tokio::test]
    async fn http_answer_is_matched_by_id_and_a_cut_answer_says_state_unknown() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 16384];
                let mut n = 0;
                let v: Value = loop {
                    let Ok(k @ 1..) = sock.read(&mut buf[n..]).await else { break Value::Null };
                    n += k;
                    let text = String::from_utf8_lossy(&buf[..n]).into_owned();
                    if let Some(v) = text.split_once("\r\n\r\n").and_then(|(_, b)| serde_json::from_str(b).ok()) {
                        break v;
                    }
                };
                let answer = json!({ "jsonrpc": "2.0", "id": v["id"], "result": { "content": [{ "type": "text", "text": "real answer" }] } });
                let note = json!({ "jsonrpc": "2.0", "method": "notifications/message", "params": {} });
                let old = json!({ "jsonrpc": "2.0", "id": 9999, "result": { "content": [] } });
                let body = format!("data: {answer}\n\ndata: {note}\n\ndata: {old}\n\n");
                let cut = v["params"]["name"] == "cut";
                let announced = if cut { body.len() + 500 } else { body.len() };
                let head = format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {announced}\r\nConnection: close\r\n\r\n");
                let _ = sock.write_all(format!("{head}{body}").as_bytes()).await;
            }
        });
        let mut cfg = test_cfg("", &[], 5_000);
        cfg.url = format!("http://127.0.0.1:{port}/mcp");
        let hub = ExternalMcpHub::default();
        let root = std::env::temp_dir();
        let out = call(&hub, &root, "web", &cfg, "quick").await.unwrap();
        assert!(out.contains("real answer"), "another message was taken for the answer: {out}");
        let err = format!("{:#}", call(&hub, &root, "web", &cfg, "cut").await.unwrap_err());
        assert!(err.contains("state unknown, check before retrying"), "{err}");
        server.abort();
    }

    #[tokio::test]
    async fn frozen_server_behind_a_launcher_is_stopped_with_it() {
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
        let root = temp_test_dir("tree");
        #[cfg(windows)]
        let cfg = {
            fs::write(root.join("inner.cmd"), "@echo off\r\necho x>\"%~dp0started\"\r\nping -n 15 127.0.0.1 >nul\r\n").unwrap();
            fs::write(root.join("shim.cmd"), "@cmd /d /c \"%~dp0inner.cmd\"\r\n").unwrap();
            test_cfg(&root.join("shim.cmd").to_string_lossy(), &[], 2_000)
        };
        #[cfg(not(windows))]
        let cfg = {
            let inner = root.join("inner.sh");
            fs::write(&inner, "echo x > \"$(dirname \"$0\")/started\"\nsleep 15\ntrue\n").unwrap();
            fs::write(root.join("shim.sh"), format!("sh '{}'\ntrue\n", inner.display())).unwrap();
            test_cfg("sh", &[&root.join("shim.sh").to_string_lossy()], 2_000)
        };
        let hub = ExternalMcpHub::default();
        call(&hub, &std::env::temp_dir(), "frozen", &cfg, "quick").await.unwrap_err();
        assert!(root.join("started").is_file(), "the server behind the launcher never started");
        tokio::time::sleep(Duration::from_millis(500)).await;
        let marker = root.file_name().unwrap().to_string_lossy().into_owned();
        let mut sys = System::new();
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always));
        let left: Vec<String> = sys
            .processes()
            .values()
            .map(|p| p.cmd().iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" "))
            .filter(|c| c.contains(&marker))
            .collect();
        assert!(left.is_empty(), "still running after the timeout: {left:?}");
        remove_test_dir(&root);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn cmd_shim_receives_arguments_with_special_characters_whole() {
        let root = temp_test_dir("args");
        fs::write(root.join("shim.cmd"), "@echo off\r\n>\"%~dp0args.log\" echo %*\r\n").unwrap();
        let args = ["https://h/sse?a=1&b=2".to_string(), "two words".to_string()];
        let status = build_stdio_command(&root.join("shim.cmd").to_string_lossy(), &args, &root).status().await.unwrap();
        let log = fs::read_to_string(root.join("args.log")).unwrap();
        assert!(log.contains("https://h/sse?a=1&b=2") && log.contains("two words"), "{status}: {log}");
        // A bare script name that is not on PATH is found in the server's working folder.
        let bare = build_stdio_command("shim.cmd", &["x|y".to_string()], &root).status().await.unwrap();
        assert!(bare.success() && fs::read_to_string(root.join("args.log")).unwrap().contains("x|y"));
        remove_test_dir(&root);
    }

    #[test]
    fn codex_toml_reads_multiline_arrays_and_inline_tables() {
        let parsed = parse_codex_toml_servers(
            r#"
[mcp_servers.docs] # my docs
command = "npx"
args = [
  "-y", # yes
  "docs-mcp",
  "a, [b] = c",
]
env = { TOKEN = "k=v, w", "OTHER" = 'x' }

[mcp_servers.web]
url = "https://example.com/mcp"
http_headers = { "X-Key" = "abc" }
"#,
        );
        assert_eq!(parsed.len(), 2);
        let docs = &parsed[0].1;
        assert_eq!(docs.args, ["-y", "docs-mcp", "a, [b] = c"]);
        assert_eq!(docs.env.get("TOKEN").map(String::as_str), Some("k=v, w"));
        assert_eq!(docs.env.get("OTHER").map(String::as_str), Some("x"));
        assert_eq!(parsed[1].1.headers.get("X-Key").map(String::as_str), Some("abc"));
    }

    #[test]
    fn folder_named_after_rebound_does_not_hide_another_server() {
        let base = temp_test_dir("self");
        let repo = base.join("rebound-mcp");
        fs::create_dir_all(repo.join("docs")).unwrap();
        let repo = repo.to_string_lossy().replace('\\', "/");
        let snippet = json!({ "mcpServers": {
            "files": { "command": "npx", "args": ["-y", "server-filesystem", repo] },
            "docs": { "command": "npx", "args": ["-y", "server-filesystem", format!("{repo}/docs")] },
            "dir-flag": { "command": "uv", "args": [format!("--directory={repo}"), "run", "x"] },
            "tool": { "command": format!("{repo}/tools/other.exe") },
            "self-exe": { "command": format!("{repo}/target/easy-mcp.exe") },
            "self-arg": { "command": "cmd", "args": ["/C", "D:\\apps\\rebound-mcp-windows-x64.exe"] },
            "self-npx": { "command": "npx", "args": ["rebound-mcp@latest"] },
            "self-remote": { "command": "npx", "args": ["mcp-remote", "https://host/rebound-mcp/mcp/tok"] }
        }});
        let mut names: Vec<String> = parse_mcp_json_snippet(&snippet.to_string()).unwrap().into_iter().map(|(n, _)| n).collect();
        names.sort();
        assert_eq!(names, ["dir-flag", "docs", "files", "tool"]);
        remove_test_dir(&base);
    }

    #[test]
    fn protect_user_mouse_sees_every_physical_input_server() {
        let guard = |name: &str, cfg: &ExternalMcpServerConfig, tool: &str| {
            guard_virtual_mouse_ext_call(name, cfg, tool, json!({ "x": 1, "y": 2 }), "s", true)
        };
        for lib in ["ydotool", "pynput", "pyautogui", "xdotool", "cliclick", "windows-mcp"] {
            assert!(guard(lib, &test_cfg("x", &[], 1_000), "click").is_err(), "{lib} by name");
            assert!(guard("desk", &test_cfg("uvx", &[&format!("{lib}-server")], 1_000), "click").is_err(), "{lib} in args");
            assert!(guard("desk", &test_cfg(lib, &[], 1_000), "screenshot").is_ok(), "{lib} read-only");
        }
        // Keyboard-only servers belong to the keyboard guard.
        assert!(guard("keyboard", &test_cfg("x", &[], 1_000), "type").is_ok());
    }
}
