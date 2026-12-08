use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, Notify};

use crate::config::{easy_mcp_home, AdminRecord};
#[cfg(target_os = "linux")]
use crate::platform::command_exists;
use crate::platform::{is_process_alive, listening_pid};

const EMBED_PROTOCOL_JS: &str = include_str!("../../extensions/aistudio-bridge/protocol.js");
const EMBED_CONTENT_JS: &str = include_str!("../../extensions/aistudio-bridge/content.js");

const AISTUDIO_HOST: &str = "aistudio.google.com";
const DEFAULT_LAUNCH_CDP_PORT: u16 = 9229;
const LOOPBACK_SCHEME: &str = "http";
const LOOPBACK_HOST: &str = "127.0.0.1";

#[cfg(test)]
const WRITE_TOOLS: &[&str] = &[
    "write_file",
    "write_files",
    "edit_file",
    "apply_patch",
    "move_path",
    "delete_path",
    "undo_change",
    "execute_command",
    "start_job",
    "interact_job",
    "stop_job",
    "git_commit",
    "git_push",
    "run_task",
    "ext_call",
    "batch",
    "set_project",
];

const IDEMPOTENT_TOOLS: &[&str] = &[
    "write_file",
    "write_files",
    "edit_file",
    "apply_patch",
    "move_path",
    "delete_path",
    "git_commit",
    "run_task",
    "ext_call",
];

fn loopback_url(port: u16, path: &str) -> String {
    format!("{LOOPBACK_SCHEME}://{LOOPBACK_HOST}:{port}{path}")
}

fn aistudio_new_chat_url() -> String {
    format!("https://{AISTUDIO_HOST}/prompts/new_chat")
}

// ---- Minimal Loopback RFC 6455 WebSocket Client (zero extra crates) ----

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let mut i = 0;
    while i < bytes.len() {
        let b0 = bytes[i];
        let b1 = if i + 1 < bytes.len() { bytes[i + 1] } else { 0 };
        let b2 = if i + 2 < bytes.len() { bytes[i + 2] } else { 0 };
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if i + 1 < bytes.len() {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < bytes.len() {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

fn encode_ws_client_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mask: [u8; 4] = rand::random();
    let len = payload.len();
    let mut frame = Vec::with_capacity(14 + len);
    frame.push(0x80 | (opcode & 0x0f));
    if len < 126 {
        frame.push(0x80 | (len as u8));
    } else if len <= 65535 {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    frame.extend_from_slice(&mask);
    for (i, b) in payload.iter().enumerate() {
        frame.push(b ^ mask[i & 3]);
    }
    frame
}

struct WsWriter {
    tx: OwnedWriteHalf,
}

impl WsWriter {
    async fn send_text(&mut self, text: &str) -> Result<()> {
        let frame = encode_ws_client_frame(0x1, text.as_bytes());
        self.tx.write_all(&frame).await?;
        self.tx.flush().await?;
        Ok(())
    }

    async fn send_pong(&mut self, payload: &[u8]) -> Result<()> {
        let frame = encode_ws_client_frame(0xA, payload);
        self.tx.write_all(&frame).await?;
        self.tx.flush().await?;
        Ok(())
    }

    async fn send_close(&mut self) -> Result<()> {
        let frame = encode_ws_client_frame(0x8, &[]);
        let _ = self.tx.write_all(&frame).await;
        let _ = self.tx.flush().await;
        Ok(())
    }
}

struct WsReader {
    rx: OwnedReadHalf,
    buf: Vec<u8>,
}

enum WsEvent {
    Text(String),
    Ping(Vec<u8>),
    Closed,
}

impl WsReader {
    async fn read_exact_buffered(&mut self, n: usize) -> Result<Vec<u8>> {
        while self.buf.len() < n {
            let mut tmp = [0u8; 4096];
            let got = self.rx.read(&mut tmp).await?;
            if got == 0 {
                bail!("WebSocket EOF");
            }
            self.buf.extend_from_slice(&tmp[..got]);
        }
        let out = self.buf[..n].to_vec();
        self.buf.drain(..n);
        Ok(out)
    }

    async fn read_frame(&mut self) -> Result<(bool, u8, Vec<u8>)> {
        let h = self.read_exact_buffered(2).await?;
        let fin = (h[0] & 0x80) != 0;
        let opcode = h[0] & 0x0f;
        let masked = (h[1] & 0x80) != 0;
        let len_code = h[1] & 0x7f;
        let payload_len: usize = if len_code < 126 {
            len_code as usize
        } else if len_code == 126 {
            let b = self.read_exact_buffered(2).await?;
            u16::from_be_bytes([b[0], b[1]]) as usize
        } else {
            let b = self.read_exact_buffered(8).await?;
            let v = u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
            if v > 32 * 1024 * 1024 {
                bail!("WebSocket frame too large: {v}");
            }
            v as usize
        };
        let mask_key = if masked {
            let m = self.read_exact_buffered(4).await?;
            Some([m[0], m[1], m[2], m[3]])
        } else {
            None
        };
        let mut payload = self.read_exact_buffered(payload_len).await?;
        if let Some(m) = mask_key {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= m[i & 3];
            }
        }
        Ok((fin, opcode, payload))
    }

    async fn next_event(&mut self) -> Result<WsEvent> {
        let mut frag_buf: Vec<u8> = Vec::new();
        let mut in_frag = false;
        loop {
            let (fin, opcode, payload) = match self.read_frame().await {
                Ok(f) => f,
                Err(_) => return Ok(WsEvent::Closed),
            };
            match opcode {
                0x8 => return Ok(WsEvent::Closed),
                0x9 => return Ok(WsEvent::Ping(payload)),
                0xA => continue,
                0x1 | 0x2 => {
                    if fin {
                        let s = String::from_utf8_lossy(&payload).into_owned();
                        return Ok(WsEvent::Text(s));
                    }
                    frag_buf.clear();
                    frag_buf.extend_from_slice(&payload);
                    in_frag = true;
                }
                0x0 => {
                    if in_frag {
                        frag_buf.extend_from_slice(&payload);
                        if fin {
                            let s = String::from_utf8_lossy(&frag_buf).into_owned();
                            return Ok(WsEvent::Text(s));
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

async fn connect_loopback_ws(port: u16, ws_path: &str) -> Result<(WsReader, WsWriter)> {
    let addr = format!("{LOOPBACK_HOST}:{port}");
    let mut stream = tokio::time::timeout(Duration::from_secs(4), TcpStream::connect(&addr))
        .await
        .with_context(|| format!("Timeout connecting to CDP at {addr}"))??;
    let _ = stream.set_nodelay(true);

    let key_bytes: [u8; 16] = rand::random();
    let ws_key = base64_encode(&key_bytes);
    let clean_path = if ws_path.starts_with('/') {
        ws_path.to_string()
    } else {
        format!("/{ws_path}")
    };
    let req = format!(
        "GET {clean_path} HTTP/1.1\r\nHost: {LOOPBACK_HOST}:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {ws_key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).await?;
    stream.flush().await?;

    let mut header_buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    let header_end = loop {
        let n = tokio::time::timeout(Duration::from_secs(25), stream.read(&mut tmp))
            .await
            .context("Timeout waiting for CDP WebSocket handshake (if your browser displayed a remote-debugging approval dialog, click Allow and retry)")??;
        if n == 0 {
            bail!("CDP closed connection during WebSocket handshake");
        }
        header_buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = header_buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if header_buf.len() > 16384 {
            bail!("CDP WebSocket handshake header too large");
        }
    };
    let head_str = String::from_utf8_lossy(&header_buf[..header_end]);
    let status_line = head_str.lines().next().unwrap_or("");
    if !status_line.contains(" 101 ") {
        bail!("CDP WebSocket handshake rejected: {status_line}");
    }
    let leftover = header_buf[header_end..].to_vec();
    let (rx, tx) = stream.into_split();
    Ok((WsReader { rx, buf: leftover }, WsWriter { tx }))
}

// ---- Browser CDP Discovery & Dedicated Window Launcher ----

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CdpEndpoint {
    pub browser: String,
    pub port: u16,
    pub ws_path: String,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub window_titles: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenBrowserWindow {
    pub hwnd: u64,
    pub pid: u32,
    pub browser_id: String,
    pub browser_name: String,
    pub profile: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cdp_port: Option<u16>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachedTabInfo {
    pub title: String,
    pub url: String,
}

fn parse_devtools_active_port(content: &str) -> Option<(u16, String)> {
    let mut lines = content.lines().map(str::trim).filter(|l| !l.is_empty());
    let port: u16 = lines.next()?.parse().ok()?;
    let path = lines.next()?.to_string();
    if port == 0 || !path.starts_with('/') {
        return None;
    }
    Some((port, path))
}

fn candidate_devtools_active_port_files() -> Vec<(&'static str, PathBuf)> {
    let mut out = Vec::new();
    #[cfg(target_os = "windows")]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let base = PathBuf::from(local);
            out.push(("Chrome", base.join(r"Google\Chrome\User Data\DevToolsActivePort")));
            out.push(("Edge", base.join(r"Microsoft\Edge\User Data\DevToolsActivePort")));
            out.push(("Brave", base.join(r"BraveSoftware\Brave-Browser\User Data\DevToolsActivePort")));
            out.push(("Vivaldi", base.join(r"Vivaldi\User Data\DevToolsActivePort")));
            out.push(("Edge Beta", base.join(r"Microsoft\Edge Beta\User Data\DevToolsActivePort")));
            out.push(("Chrome Beta", base.join(r"Google\Chrome Beta\User Data\DevToolsActivePort")));
            out.push(("Chrome Canary", base.join(r"Google\Chrome SxS\User Data\DevToolsActivePort")));
            out.push(("Chromium", base.join(r"Chromium\User Data\DevToolsActivePort")));
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = dirs::home_dir() {
            let sup = home.join("Library/Application Support");
            out.push(("Chrome", sup.join("Google/Chrome/DevToolsActivePort")));
            out.push(("Edge", sup.join("Microsoft Edge/DevToolsActivePort")));
            out.push(("Brave", sup.join("BraveSoftware/Brave-Browser/DevToolsActivePort")));
            out.push(("Chromium", sup.join("Chromium/DevToolsActivePort")));
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(home) = dirs::home_dir() {
            let cfg = home.join(".config");
            out.push(("Chrome", cfg.join("google-chrome/DevToolsActivePort")));
            out.push(("Edge", cfg.join("microsoft-edge/DevToolsActivePort")));
            out.push(("Brave", cfg.join("BraveSoftware/Brave-Browser/DevToolsActivePort")));
            out.push(("Chromium", cfg.join("chromium/DevToolsActivePort")));
        }
    }
    for (label, folder) in [
        ("AI Studio Window", "aistudio-browser"),
        ("Brave (AI Studio)", "aistudio-browser-brave"),
        ("Edge (AI Studio)", "aistudio-browser-edge"),
        ("Vivaldi (AI Studio)", "aistudio-browser-vivaldi"),
        ("Chromium (AI Studio)", "aistudio-browser-chromium"),
    ] {
        out.push((label, easy_mcp_home().join(folder).join("DevToolsActivePort")));
    }
    out
}

async fn tcp_port_open(port: u16) -> bool {
    tokio::time::timeout(
        Duration::from_millis(250),
        TcpStream::connect(format!("{LOOPBACK_HOST}:{port}")),
    )
    .await
    .map(|r| r.is_ok())
    .unwrap_or(false)
}

fn is_likely_web_browser_targets(targets: &[Value]) -> bool {
    let pages: Vec<&str> = targets
        .iter()
        .filter(|t| t["type"].as_str() == Some("page"))
        .map(|t| t["url"].as_str().unwrap_or(""))
        .collect();
    if pages.is_empty() {
        return true;
    }
    pages.iter().any(|u| {
        let low = u.trim().to_ascii_lowercase();
        low.is_empty()
            || low.starts_with("http://")
            || low.starts_with("https://")
            || low.starts_with("chrome://")
            || low.starts_with("chrome-extension://")
            || low.starts_with("edge://")
            || low.starts_with("brave://")
            || low.starts_with("vivaldi://")
            || low.starts_with("about:")
            || low.starts_with("devtools://")
            || low.starts_with("file://")
    })
}

async fn probe_http_ws_path(client: &reqwest::Client, port: u16) -> Option<String> {
    let url = loopback_url(port, "/json/version");
    let resp = client
        .get(&url)
        .timeout(Duration::from_millis(350))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val: Value = resp.json().await.ok()?;
    let ws_url = val.get("webSocketDebuggerUrl").and_then(|v| v.as_str())?;
    let parsed = url::Url::parse(ws_url).ok()?;
    Some(parsed.path().to_string())
}

async fn probe_http_cdp_port(client: &reqwest::Client, port: u16, label: &str) -> Option<CdpEndpoint> {
    let url = loopback_url(port, "/json/version");
    let resp = client
        .get(&url)
        .timeout(Duration::from_millis(400))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val: Value = resp.json().await.ok()?;
    let ws_url = val.get("webSocketDebuggerUrl").and_then(|v| v.as_str())?;
    let parsed = url::Url::parse(ws_url).ok()?;
    // Skip embedded Electron/CEF apps (e.g. TeamSpeak tsui://) whose pages are not web browser tabs
    if let Ok(list_resp) = client
        .get(&loopback_url(port, "/json/list"))
        .timeout(Duration::from_millis(350))
        .send()
        .await
    {
        if list_resp.status().is_success() {
            if let Ok(Value::Array(targets)) = list_resp.json::<Value>().await {
                if !is_likely_web_browser_targets(&targets) {
                    return None;
                }
            }
        }
    }
    let browser = val
        .get("Browser")
        .and_then(|v| v.as_str())
        .map(|s| s.split('/').next().unwrap_or(label).to_string())
        .unwrap_or_else(|| label.to_string());
    let resolved_port = parsed.port().unwrap_or(port);
    Some(CdpEndpoint {
        browser,
        port: resolved_port,
        ws_path: parsed.path().to_string(),
        source: format!("http:{port}"),
        pid: listening_pid(resolved_port),
        profiles: Vec::new(),
        window_titles: Vec::new(),
    })
}

pub async fn discover_cdp_endpoints(preferred_port: Option<u16>) -> Vec<CdpEndpoint> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(600))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    let mut found = Vec::new();
    let mut seen_ports: HashSet<u16> = HashSet::new();

    if let Some(p) = preferred_port.filter(|&p| p > 0) {
        if let Some(ep) = probe_http_cdp_port(&client, p, "Custom").await {
            seen_ports.insert(ep.port);
            found.push(ep);
        }
    }

    for (browser, file_path) in candidate_devtools_active_port_files() {
        if let Ok(raw) = fs::read_to_string(&file_path) {
            if let Some((port, ws_path)) = parse_devtools_active_port(&raw) {
                if !seen_ports.contains(&port) && tcp_port_open(port).await {
                    // If an HTTP CDP /json/version endpoint responds on this port with a different
                    // ws_path, the DevToolsActivePort file is stale (another app now owns the port).
                    // Note: chrome://inspect/#remote-debugging does not serve /json/version -> None -> valid.
                    if let Some(live_ws_path) = probe_http_ws_path(&client, port).await {
                        if live_ws_path != ws_path {
                            continue;
                        }
                    }
                    seen_ports.insert(port);
                    found.push(CdpEndpoint {
                        browser: browser.to_string(),
                        port,
                        ws_path,
                        source: "DevToolsActivePort".to_string(),
                        pid: listening_pid(port),
                        profiles: Vec::new(),
                        window_titles: Vec::new(),
                    });
                }
            }
        }
    }

    for port in [9222u16, DEFAULT_LAUNCH_CDP_PORT, 9223] {
        if !seen_ports.contains(&port) {
            if let Some(ep) = probe_http_cdp_port(&client, port, "Chromium").await {
                seen_ports.insert(ep.port);
                found.push(ep);
            }
        }
    }

    found
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledBrowser {
    pub id: String,
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiStudioPrefs {
    pub browser: String,
    pub persistent: bool,
    #[serde(default)]
    pub auto_approve_cdp_prompt: bool,
}

impl Default for AiStudioPrefs {
    fn default() -> Self {
        Self {
            browser: "auto".to_string(),
            persistent: false,
            auto_approve_cdp_prompt: false,
        }
    }
}

pub fn load_aistudio_prefs() -> AiStudioPrefs {
    let cfg = crate::config::load_config();
    let Some(obj) = cfg.get("aistudio").and_then(|v| v.as_object()) else {
        return AiStudioPrefs::default();
    };
    let browser = obj
        .get("browser")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("auto")
        .to_string();
    let persistent = obj
        .get("persistent")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let auto_approve_cdp_prompt = obj
        .get("autoApproveCdpPrompt")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    AiStudioPrefs {
        browser,
        persistent,
        auto_approve_cdp_prompt,
    }
}

pub fn save_aistudio_prefs(
    browser: Option<&str>,
    persistent: Option<bool>,
    auto_approve_cdp_prompt: Option<bool>,
) -> AiStudioPrefs {
    let mut cur = load_aistudio_prefs();
    if let Some(b) = browser {
        let trimmed = b.trim();
        cur.browser = if trimmed.is_empty() {
            "auto".to_string()
        } else {
            trimmed.to_string()
        };
    }
    if let Some(p) = persistent {
        cur.persistent = p;
    }
    if let Some(a) = auto_approve_cdp_prompt {
        cur.auto_approve_cdp_prompt = a;
    }
    let mut patch = serde_json::Map::new();
    patch.insert("aistudio.browser".to_string(), json!(cur.browser));
    patch.insert("aistudio.persistent".to_string(), json!(cur.persistent));
    patch.insert(
        "aistudio.autoApproveCdpPrompt".to_string(),
        json!(cur.auto_approve_cdp_prompt),
    );
    let _ = crate::config::save_config_patch(patch);
    cur
}

/// Builds the Windows UI Automation script that clicks "Allow" / "Autoriser"
/// ONLY on Chromium's remote-debugging confirmation modal ("Allow remote debugging?"),
/// identified by its unique "Turn off in settings" / "Desactiver dans les parametres" button
/// or dialog title inside a Chromium browser window.
pub fn build_windows_cdp_approver_script(browser_hint: &str) -> String {
    let proc_filter = match browser_hint.trim().to_ascii_lowercase().as_str() {
        "chrome" | "chrome-beta" | "chrome-canary" | "chromium" => "^chrome$",
        "brave" => "^brave$",
        "edge" | "edge-beta" => "^msedge$",
        "vivaldi" => "^vivaldi$",
        _ => "^(chrome|brave|msedge|vivaldi|chromium)$",
    };
    format!(
        concat!(
            "$ErrorActionPreference='SilentlyContinue';",
            "Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes;",
            "$e=[char]0x00E9;$eg=[char]0x00E8;$a=[char]0x00E0;$o=[char]0x00F3;",
            "$reProc='{proc_filter}';",
            "$reOff=\"Turn off in settings|D${{e}}sactiver dans les param${{eg}}tres|In den Einstellungen deaktivieren|Desactivar en la configuraci${{o}}n|Disattiva nelle impostazioni\";",
            "$reTitle=\"Allow remote debugging|Autoriser le d${{e}}bogage ${{a}} distance|Remote-Debugging zulassen|Permitir depuraci${{o}}n remota|Consentire il debug remoto\";",
            "$reAllow='^(Allow|Autoriser|Zulassen|Permitir|Consenti)$';",
            "$root=[System.Windows.Automation.AutomationElement]::RootElement;",
            "$btnCond=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::Button);",
            "$walker=[System.Windows.Automation.TreeWalker]::ControlViewWalker;",
            "$deadline=[DateTime]::UtcNow.AddSeconds(14);",
            "while([DateTime]::UtcNow -lt $deadline){{",
            "  $wins=$root.FindAll([System.Windows.Automation.TreeScope]::Children,[System.Windows.Automation.Condition]::TrueCondition);",
            "  foreach($w in $wins){{",
            "    $pn=''; try{{$pn=(Get-Process -Id $w.Current.ProcessId).ProcessName}}catch{{}};",
            "    if($pn -notmatch $reProc){{continue}};",
            "    $btns=$w.FindAll([System.Windows.Automation.TreeScope]::Descendants,$btnCond);",
            "    $offBtn=$null;",
            "    foreach($b in $btns){{if($b.Current.Name -match $reOff){{$offBtn=$b;break}}}};",
            "    $scope=$null;",
            "    if($offBtn -ne $null){{",
            "      $p1=$walker.GetParent($offBtn); $p2=if($p1){{$walker.GetParent($p1)}}else{{$null}};",
            "      $scope=if($p2){{$p2}}elseif($p1){{$p1}}else{{$w}};",
            "    }} else {{",
            "      $all=$w.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition);",
            "      foreach($el in $all){{if($el.Current.Name -match $reTitle){{$p=$walker.GetParent($el);$scope=if($p){{$p}}else{{$w}};break}}}};",
            "    }}",
            "    if($scope -ne $null){{",
            "      $cands=$scope.FindAll([System.Windows.Automation.TreeScope]::Descendants,$btnCond);",
            "      foreach($cb in $cands){{",
            "        if($cb.Current.Name -match $reAllow){{",
            "          $inv=$null;",
            "          if($cb.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$inv)){{",
            "            $inv.Invoke(); Write-Output 'APPROVED'; exit 0;",
            "          }}",
            "        }}",
            "      }}",
            "    }}",
            "  }}",
            "  Start-Sleep -Milliseconds 150;",
            "}}"
        ),
        proc_filter = proc_filter
    )
}

#[cfg(target_os = "windows")]
fn spawn_cdp_prompt_auto_approver(browser_hint: &str) -> Option<tokio::task::JoinHandle<()>> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = build_windows_cdp_approver_script(browser_hint);
    let mut utf16 = Vec::with_capacity(script.len() * 2);
    for u in script.encode_utf16() {
        utf16.extend_from_slice(&u.to_le_bytes());
    }
    let encoded = base64_encode(&utf16);
    Some(tokio::task::spawn_blocking(move || {
        let _ = StdCommand::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Sta",
                "-EncodedCommand",
                &encoded,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }))
}

#[cfg(not(target_os = "windows"))]
fn spawn_cdp_prompt_auto_approver(_browser_hint: &str) -> Option<tokio::task::JoinHandle<()>> {
    None
}

pub fn clean_browser_window_title(raw: &str) -> String {
    let mut s = raw
        .replace('\u{200b}', "")
        .replace('\u{feff}', "")
        .trim()
        .to_string();
    for suffix in [
        " - Google Chrome",
        " - Google Chrome Beta",
        " - Google Chrome Canary",
        " - Brave",
        " - Microsoft Edge",
        " - Microsoft\u{200b} Edge",
        " - Vivaldi",
        " - Chromium",
    ] {
        if let Some(stripped) = s.strip_suffix(suffix) {
            s = stripped.trim().to_string();
            break;
        }
    }
    s
}

fn browser_meta_from_proc_name(proc_name: &str) -> (&'static str, &'static str) {
    match proc_name.trim().to_ascii_lowercase().as_str() {
        "chrome" => ("chrome", "Chrome"),
        "brave" => ("brave", "Brave"),
        "msedge" => ("edge", "Edge"),
        "vivaldi" => ("vivaldi", "Vivaldi"),
        "chromium" => ("chromium", "Chromium"),
        _ => ("chromium", "Chromium"),
    }
}

pub fn build_windows_list_browsers_script() -> String {
    concat!(
        "$ErrorActionPreference='SilentlyContinue';",
        "[Console]::OutputEncoding=[System.Text.Encoding]::UTF8;",
        "Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes;",
        "$root=[System.Windows.Automation.AutomationElement]::RootElement;",
        "$avatarCond=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ClassNameProperty,'AvatarToolbarButton');",
        "$wins=$root.FindAll([System.Windows.Automation.TreeScope]::Children,[System.Windows.Automation.Condition]::TrueCondition);",
        "foreach($w in $wins){",
        "  $pid2=[int]$w.Current.ProcessId;",
        "  $pn=''; try{$pn=(Get-Process -Id $pid2).ProcessName}catch{};",
        "  if($pn -notmatch '^(chrome|brave|msedge|vivaldi|chromium)$'){continue};",
        "  $hwnd=[int64]$w.Current.NativeWindowHandle;",
        "  $title=($w.Current.Name -replace \"[\\r\\n\\t]+\",' ').Trim();",
        "  if(-not $title){continue};",
        "  $prof='';",
        "  try{$av=$w.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$avatarCond); if($av -ne $null){$prof=($av.Current.Name -replace \"[\\r\\n\\t]+\",' ').Trim()}}catch{};",
        "  Write-Output \"$hwnd`t$pid2`t$pn`t$prof`t$title\";",
        "}"
    )
    .to_string()
}

pub fn parse_windows_browser_probe_output(raw: &str, endpoints: &[CdpEndpoint]) -> Vec<OpenBrowserWindow> {
    let mut out = Vec::new();
    let mut seen_hwnd = HashSet::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parts: Vec<&str> = trimmed.splitn(5, '\t').collect();
        if parts.len() < 5 {
            continue;
        }
        let Ok(hwnd) = parts[0].trim().parse::<u64>() else { continue; };
        let Ok(pid) = parts[1].trim().parse::<u32>() else { continue; };
        if hwnd == 0 || !seen_hwnd.insert(hwnd) {
            continue;
        }
        let (browser_id, browser_name) = browser_meta_from_proc_name(parts[2]);
        let profile = parts[3].trim().to_string();
        let title = clean_browser_window_title(parts[4]);
        let cdp_port = endpoints
            .iter()
            .find(|ep| ep.pid == Some(pid))
            .map(|ep| ep.port)
            .or_else(|| {
                let matching: Vec<&CdpEndpoint> = endpoints
                    .iter()
                    .filter(|ep| endpoint_matches_browser(ep, browser_id))
                    .collect();
                if matching.len() == 1 && matching[0].pid.is_none() {
                    Some(matching[0].port)
                } else {
                    None
                }
            });
        out.push(OpenBrowserWindow {
            hwnd,
            pid,
            browser_id: browser_id.to_string(),
            browser_name: browser_name.to_string(),
            profile,
            title,
            cdp_port,
        });
    }
    out
}

pub fn enrich_endpoints_with_windows(endpoints: &mut [CdpEndpoint], windows: &[OpenBrowserWindow]) {
    for ep in endpoints.iter_mut() {
        ep.profiles.clear();
        ep.window_titles.clear();
        let mut seen_p = HashSet::new();
        for w in windows {
            let matched = w.cdp_port == Some(ep.port)
                || (ep.pid.is_some() && ep.pid == Some(w.pid));
            if !matched {
                continue;
            }
            if !w.profile.is_empty() && seen_p.insert(w.profile.to_ascii_lowercase()) {
                ep.profiles.push(w.profile.clone());
            }
            if !w.title.is_empty() && ep.window_titles.len() < 6 {
                ep.window_titles.push(w.title.clone());
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub fn discover_open_browser_windows(endpoints: &[CdpEndpoint]) -> Vec<OpenBrowserWindow> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = build_windows_list_browsers_script();
    let mut utf16 = Vec::with_capacity(script.len() * 2);
    for u in script.encode_utf16() {
        utf16.extend_from_slice(&u.to_le_bytes());
    }
    let encoded = base64_encode(&utf16);
    let Ok(out) = StdCommand::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Sta",
            "-EncodedCommand",
            &encoded,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    parse_windows_browser_probe_output(&text, endpoints)
}

#[cfg(not(target_os = "windows"))]
pub fn discover_open_browser_windows(_endpoints: &[CdpEndpoint]) -> Vec<OpenBrowserWindow> {
    Vec::new()
}

pub fn build_windows_focus_browser_script(hwnd: Option<u64>, pid: Option<u32>, browser_hint: &str) -> String {
    let hwnd_val = hwnd.unwrap_or(0);
    let pid_val = pid.unwrap_or(0);
    let proc_filter = match browser_hint.trim().to_ascii_lowercase().as_str() {
        "chrome" | "chrome-beta" | "chrome-canary" | "chromium" => "^chrome$",
        "brave" => "^brave$",
        "edge" | "edge-beta" => "^msedge$",
        "vivaldi" => "^vivaldi$",
        _ => "^(chrome|brave|msedge|vivaldi|chromium)$",
    };
    format!(
        concat!(
            "$ErrorActionPreference='SilentlyContinue';",
            "[Console]::OutputEncoding=[System.Text.Encoding]::UTF8;",
            "Add-Type -TypeDefinition @'\n",
            "using System; using System.Runtime.InteropServices; using System.Text;\n",
            "public static class ReboundWinFocus {{\n",
            "  [DllImport(\"user32.dll\")] public static extern bool IsWindow(IntPtr h);\n",
            "  [DllImport(\"user32.dll\")] public static extern bool IsIconic(IntPtr h);\n",
            "  [DllImport(\"user32.dll\")] public static extern bool ShowWindow(IntPtr h, int cmd);\n",
            "  [DllImport(\"user32.dll\")] public static extern bool SetForegroundWindow(IntPtr h);\n",
            "  [DllImport(\"user32.dll\")] public static extern bool BringWindowToTop(IntPtr h);\n",
            "  [DllImport(\"user32.dll\")] public static extern bool FlashWindow(IntPtr h, bool invert);\n",
            "  [DllImport(\"user32.dll\")] public static extern IntPtr GetForegroundWindow();\n",
            "  [DllImport(\"user32.dll\")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);\n",
            "  [DllImport(\"user32.dll\")] public static extern bool AttachThreadInput(uint idAttach, uint idAttachTo, bool fAttach);\n",
            "  [DllImport(\"user32.dll\")] public static extern int GetWindowText(IntPtr h, StringBuilder sb, int max);\n",
            "  [DllImport(\"kernel32.dll\")] public static extern uint GetCurrentThreadId();\n",
            "}}\n",
            "'@;",
            "$target=[IntPtr]::Zero;",
            "$reqHwnd=[int64]{hwnd_val};",
            "$reqPid=[int]{pid_val};",
            "if($reqHwnd -gt 0){{ $cand=[IntPtr]$reqHwnd; if([ReboundWinFocus]::IsWindow($cand)){{$target=$cand}} }}",
            "if($target -eq [IntPtr]::Zero){{",
            "  Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes;",
            "  $root=[System.Windows.Automation.AutomationElement]::RootElement;",
            "  $wins=$root.FindAll([System.Windows.Automation.TreeScope]::Children,[System.Windows.Automation.Condition]::TrueCondition);",
            "  foreach($w in $wins){{",
            "    $wpid=[int]$w.Current.ProcessId;",
            "    if($reqPid -gt 0 -and $wpid -ne $reqPid){{continue}};",
            "    if($reqPid -eq 0){{ $pn=''; try{{$pn=(Get-Process -Id $wpid).ProcessName}}catch{{}}; if($pn -notmatch '{proc_filter}'){{continue}} }}",
            "    $h=[IntPtr][int64]$w.Current.NativeWindowHandle;",
            "    if([ReboundWinFocus]::IsWindow($h)){{$target=$h; break}}",
            "  }}",
            "}}",
            "if($target -eq [IntPtr]::Zero){{ Write-Output 'NOT_FOUND'; exit 1 }}",
            "if([ReboundWinFocus]::IsIconic($target)){{ [void][ReboundWinFocus]::ShowWindow($target, 9) }}",
            "$fg=[ReboundWinFocus]::GetForegroundWindow();",
            "$dummy=0; $fgTid=[ReboundWinFocus]::GetWindowThreadProcessId($fg,[ref]$dummy);",
            "$tTid=[ReboundWinFocus]::GetWindowThreadProcessId($target,[ref]$dummy);",
            "$curTid=[ReboundWinFocus]::GetCurrentThreadId();",
            "if($fgTid -ne $curTid){{ [void][ReboundWinFocus]::AttachThreadInput($curTid,$fgTid,$true) }}",
            "if($tTid -ne $curTid){{ [void][ReboundWinFocus]::AttachThreadInput($curTid,$tTid,$true) }}",
            "[void][ReboundWinFocus]::BringWindowToTop($target);",
            "[void][ReboundWinFocus]::SetForegroundWindow($target);",
            "[void][ReboundWinFocus]::FlashWindow($target,$true);",
            "if($fgTid -ne $curTid){{ [void][ReboundWinFocus]::AttachThreadInput($curTid,$fgTid,$false) }}",
            "if($tTid -ne $curTid){{ [void][ReboundWinFocus]::AttachThreadInput($curTid,$tTid,$false) }}",
            "$sb=New-Object System.Text.StringBuilder 512;",
            "[void][ReboundWinFocus]::GetWindowText($target,$sb,512);",
            "Write-Output (\"FOCUSED`t\" + $target.ToInt64() + \"`t\" + $sb.ToString());"
        ),
        hwnd_val = hwnd_val,
        pid_val = pid_val,
        proc_filter = proc_filter
    )
}

#[cfg(target_os = "windows")]
pub fn focus_browser_window_blocking(hwnd: Option<u64>, pid: Option<u32>, browser_hint: &str) -> Result<Value> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = build_windows_focus_browser_script(hwnd, pid, browser_hint);
    let mut utf16 = Vec::with_capacity(script.len() * 2);
    for u in script.encode_utf16() {
        utf16.extend_from_slice(&u.to_le_bytes());
    }
    let encoded = base64_encode(&utf16);
    let out = StdCommand::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Sta",
            "-EncodedCommand",
            &encoded,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .output()
        .context("Failed to focus browser window")?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout.lines() {
        if let Some(rest) = line.trim().strip_prefix("FOCUSED\t") {
            let parts: Vec<&str> = rest.splitn(2, '\t').collect();
            let h = parts.first().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
            let title = parts.get(1).map(|s| clean_browser_window_title(s)).unwrap_or_default();
            return Ok(json!({ "ok": true, "hwnd": h, "title": title }));
        }
    }
    bail!("No matching open browser window found.")
}

#[cfg(not(target_os = "windows"))]
pub fn focus_browser_window_blocking(_hwnd: Option<u64>, _pid: Option<u32>, _browser_hint: &str) -> Result<Value> {
    bail!("Focusing browser windows is currently supported on Windows.")
}

pub fn discover_installed_browsers() -> Vec<InstalledBrowser> {
    let mut out = Vec::new();
    let mut seen_ids: HashSet<&'static str> = HashSet::new();
    #[cfg(target_os = "windows")]
    {
        let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
        let candidates: Vec<(&'static str, &'static str, String)> = vec![
            ("chrome", "Chrome", r"C:\Program Files\Google\Chrome\Application\chrome.exe".to_string()),
            ("chrome", "Chrome", r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe".to_string()),
            ("chrome", "Chrome", format!(r"{local}\Google\Chrome\Application\chrome.exe")),
            ("brave", "Brave", r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe".to_string()),
            ("brave", "Brave", r"C:\Program Files (x86)\BraveSoftware\Brave-Browser\Application\brave.exe".to_string()),
            ("brave", "Brave", format!(r"{local}\BraveSoftware\Brave-Browser\Application\brave.exe")),
            ("edge", "Edge", r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe".to_string()),
            ("edge", "Edge", r"C:\Program Files\Microsoft\Edge\Application\msedge.exe".to_string()),
            ("edge", "Edge", format!(r"{local}\Microsoft\Edge\Application\msedge.exe")),
            ("vivaldi", "Vivaldi", format!(r"{local}\Vivaldi\Application\vivaldi.exe")),
            ("vivaldi", "Vivaldi", r"C:\Program Files\Vivaldi\Application\vivaldi.exe".to_string()),
            ("chromium", "Chromium", format!(r"{local}\Chromium\Application\chrome.exe")),
            ("chrome-beta", "Chrome Beta", r"C:\Program Files\Google\Chrome Beta\Application\chrome.exe".to_string()),
            ("chrome-canary", "Chrome Canary", format!(r"{local}\Google\Chrome SxS\Application\chrome.exe")),
            ("edge-beta", "Edge Beta", r"C:\Program Files (x86)\Microsoft\Edge Beta\Application\msedge.exe".to_string()),
        ];
        for (id, name, path) in candidates {
            if !path.is_empty() && !seen_ids.contains(id) && Path::new(&path).is_file() {
                seen_ids.insert(id);
                out.push(InstalledBrowser {
                    id: id.to_string(),
                    name: name.to_string(),
                    path,
                });
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let candidates = [
            ("chrome", "Chrome", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
            ("brave", "Brave", "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser"),
            ("edge", "Edge", "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"),
            ("vivaldi", "Vivaldi", "/Applications/Vivaldi.app/Contents/MacOS/Vivaldi"),
            ("chromium", "Chromium", "/Applications/Chromium.app/Contents/MacOS/Chromium"),
        ];
        for (id, name, path) in candidates {
            if !seen_ids.contains(id) && Path::new(path).is_file() {
                seen_ids.insert(id);
                out.push(InstalledBrowser {
                    id: id.to_string(),
                    name: name.to_string(),
                    path: path.to_string(),
                });
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        let candidates = [
            ("chrome", "Chrome", "google-chrome"),
            ("brave", "Brave", "brave-browser"),
            ("brave", "Brave", "brave"),
            ("edge", "Edge", "microsoft-edge"),
            ("vivaldi", "Vivaldi", "vivaldi"),
            ("chromium", "Chromium", "chromium"),
            ("chromium", "Chromium", "chromium-browser"),
        ];
        for (id, name, cmd) in candidates {
            if !seen_ids.contains(id) && command_exists(cmd) {
                seen_ids.insert(id);
                out.push(InstalledBrowser {
                    id: id.to_string(),
                    name: name.to_string(),
                    path: cmd.to_string(),
                });
            }
        }
    }
    out
}

pub fn endpoint_matches_browser(ep: &CdpEndpoint, preferred: &str) -> bool {
    let pref = preferred.trim().to_ascii_lowercase();
    if pref.is_empty() || pref == "auto" {
        return true;
    }
    if let Some(port_str) = pref.strip_prefix("port:") {
        if let Ok(p) = port_str.trim().parse::<u16>() {
            return ep.port == p;
        }
    }
    let b = ep.browser.trim().to_ascii_lowercase();
    if b == pref {
        return true;
    }
    match pref.as_str() {
        "chrome" => b == "chrome" || b == "google chrome",
        "brave" => b.contains("brave"),
        "edge" => b == "edge" || b == "msedge" || b.contains("microsoft edge"),
        "vivaldi" => b.contains("vivaldi"),
        "chromium" => b.contains("chromium"),
        "chrome-beta" => b == "chrome beta",
        "chrome-canary" => b == "chrome canary",
        "edge-beta" => b == "edge beta",
        "aistudio-window" | "dedicated" => b == "ai studio window",
        _ => b.contains(&pref),
    }
}

fn find_chromium_binary(preferred_browser: Option<&str>) -> Result<InstalledBrowser> {
    let installed = discover_installed_browsers();
    if installed.is_empty() {
        bail!("No Chrome, Edge, Brave, Vivaldi, or Chromium browser found on this machine.");
    }
    if let Some(pref) = preferred_browser.map(str::trim).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto")) {
        let low = pref.to_ascii_lowercase();
        if let Some(hit) = installed.iter().find(|b| {
            b.id.eq_ignore_ascii_case(&low)
                || b.name.eq_ignore_ascii_case(&low)
                || b.name.to_ascii_lowercase().contains(&low)
        }) {
            return Ok(hit.clone());
        }
        let avail: Vec<String> = installed.iter().map(|b| b.name.clone()).collect();
        bail!("Requested browser '{pref}' is not installed. Available: {}.", avail.join(", "));
    }
    Ok(installed.into_iter().next().unwrap())
}

pub async fn launch_dedicated_browser(cdp_port: u16, preferred_browser: Option<&str>) -> Result<CdpEndpoint> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(600))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    let pref_clean = preferred_browser
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"));

    if pref_clean.is_none() {
        if let Some(existing) = probe_http_cdp_port(&client, cdp_port, "AI Studio Window").await {
            return Ok(existing);
        }
    }

    let chosen = find_chromium_binary(pref_clean)?;
    if let Some(mut existing) = probe_http_cdp_port(&client, cdp_port, &chosen.name).await {
        if endpoint_matches_browser(&existing, &chosen.id) || existing.browser.eq_ignore_ascii_case("Chrome") {
            existing.browser = format!("{} (AI Studio)", chosen.name);
            return Ok(existing);
        }
    }

    let profile_sub = if chosen.id == "chrome" || pref_clean.is_none() {
        "aistudio-browser".to_string()
    } else {
        format!("aistudio-browser-{}", chosen.id)
    };
    let profile_dir = easy_mcp_home().join(profile_sub);
    let _ = fs::create_dir_all(&profile_dir);

    StdCommand::new(&chosen.path)
        .args([
            format!("--user-data-dir={}", profile_dir.display()),
            format!("--remote-debugging-port={cdp_port}"),
            "--no-first-run".to_string(),
            "--no-default-browser-check".to_string(),
            aistudio_new_chat_url(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("Failed to launch browser: {}", chosen.path))?;

    for _ in 0..35 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if let Some(mut ep) = probe_http_cdp_port(&client, cdp_port, &chosen.name).await {
            ep.browser = format!("{} (AI Studio)", chosen.name);
            return Ok(ep);
        }
    }
    bail!("Browser {} launched, but CDP port {cdp_port} did not become ready in time.", chosen.name);
}

// ---- Local MCP Auto-Discovery & Session Hub (Zero Copy-Paste) ----

#[derive(Debug, Clone)]
struct ConnectedProject {
    id: String,
    name: String,
    folder: String,
    port: u16,
    url: String,
    enabled: bool,
    connected: bool,
    session_id: String,
    tools: Vec<Value>,
    instructions: String,
    last_error: String,
}

struct BridgeSettings {
    mode: String,
    auto_inject: bool,
    max_consecutive_turns: u32,
    turn_delay_ms: u64,
}

impl Default for BridgeSettings {
    fn default() -> Self {
        Self {
            mode: "full_auto".to_string(),
            auto_inject: true,
            max_consecutive_turns: 25,
            turn_delay_ms: 650,
        }
    }
}

struct LocalMcpBridge {
    client: reqwest::Client,
    projects: HashMap<String, ConnectedProject>,
    disabled_ids: HashSet<String>,
    settings: BridgeSettings,
    rpc_seq: AtomicU64,
    last_synced_title: String,
    total_calls: Arc<AtomicU64>,
}

impl LocalMcpBridge {
    fn new(total_calls: Arc<AtomicU64>) -> Self {
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            client,
            projects: HashMap::new(),
            disabled_ids: HashSet::new(),
            settings: BridgeSettings::default(),
            rpc_seq: AtomicU64::new(1),
            last_synced_title: String::new(),
            total_calls,
        }
    }

    fn list_live_admin_records() -> Vec<AdminRecord> {
        let mut out = Vec::new();
        let dir = easy_mcp_home();
        if let Ok(rd) = fs::read_dir(&dir) {
            for ent in rd.flatten() {
                let fname = ent.file_name().to_string_lossy().into_owned();
                if fname.starts_with("admin-") && fname.ends_with(".json") {
                    if let Ok(txt) = fs::read_to_string(ent.path()) {
                        if let Ok(rec) = serde_json::from_str::<AdminRecord>(&txt) {
                            let alive = !rec.admin.is_empty()
                                && (is_process_alive(rec.pid)
                                    || listening_pid(rec.port) == Some(rec.pid));
                            if alive {
                                out.push(rec);
                            }
                        }
                    }
                }
            }
        }
        out.sort_by_key(|r| r.port);
        out
    }

    async fn refresh_projects(&mut self, force_reconnect: bool) {
        let live = Self::list_live_admin_records();
        let mut live_ids = HashSet::new();
        for rec in live {
            let dash_url = loopback_url(rec.port, "/api/dashboard");
            let Ok(resp) = self
                .client
                .get(&dash_url)
                .header("X-Easy-Mcp-Admin", &rec.admin)
                .timeout(Duration::from_secs(2))
                .send()
                .await
            else {
                continue;
            };
            let Ok(val) = resp.json::<Value>().await else {
                continue;
            };
            let local_url = val["localMcpUrl"].as_str().unwrap_or("").trim().to_string();
            if local_url.is_empty() {
                continue;
            }
            let name = Path::new(&rec.project)
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("project")
                .to_string();
            let id = format!("local_{}", rec.port);
            live_ids.insert(id.clone());
            let enabled = !self.disabled_ids.contains(&id);

            let needs_connect = match self.projects.get(&id) {
                Some(p) => force_reconnect || !p.connected || p.url != local_url || p.tools.is_empty(),
                None => true,
            };

            let entry = self.projects.entry(id.clone()).or_insert_with(|| ConnectedProject {
                id: id.clone(),
                name: name.clone(),
                folder: rec.project.clone(),
                port: rec.port,
                url: local_url.clone(),
                enabled,
                connected: false,
                session_id: String::new(),
                tools: Vec::new(),
                instructions: String::new(),
                last_error: String::new(),
            });
            entry.name = name;
            entry.folder = rec.project;
            entry.url = local_url;
            entry.enabled = enabled;

            if enabled && needs_connect {
                let id_clone = id.clone();
                self.connect_project(&id_clone).await;
            }
        }
        self.projects.retain(|k, _| live_ids.contains(k));
    }

    async fn mcp_post(&self, url: &str, body: Value, session_id: &str) -> Result<(String, Value)> {
        let mut req = self
            .client
            .post(url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream");
        if !session_id.is_empty() {
            req = req.header("Mcp-Session-Id", session_id);
        }
        let resp = req.json(&body).send().await?;
        let next_sid = resp
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
            .unwrap_or_else(|| session_id.to_string());
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            bail!("HTTP {}: {}", status.as_u16(), text.chars().take(240).collect::<String>());
        }
        let parsed = parse_sse_or_json(&text)?;
        Ok((next_sid, parsed))
    }

    async fn connect_project(&mut self, id: &str) {
        let Some(url) = self.projects.get(id).map(|p| p.url.clone()) else {
            return;
        };
        let init_id = self.rpc_seq.fetch_add(1, Ordering::Relaxed);
        let init_body = json!({
            "jsonrpc": "2.0",
            "id": init_id,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {
                    "name": "Google AI Studio",
                    "version": "1.0.0-direct"
                }
            }
        });
        match self.mcp_post(&url, init_body, "").await {
            Ok((sid, body)) => {
                if let Some(err) = body.get("error") {
                    if let Some(p) = self.projects.get_mut(id) {
                        p.connected = false;
                        p.last_error = err["message"].as_str().unwrap_or("initialize error").to_string();
                    }
                    return;
                }
                let instructions = body["result"]["instructions"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                let _ = self
                    .mcp_post(
                        &url,
                        json!({ "jsonrpc": "2.0", "method": "notifications/initialized", "params": {} }),
                        &sid,
                    )
                    .await;
                let list_id = self.rpc_seq.fetch_add(1, Ordering::Relaxed);
                match self
                    .mcp_post(
                        &url,
                        json!({ "jsonrpc": "2.0", "id": list_id, "method": "tools/list", "params": {} }),
                        &sid,
                    )
                    .await
                {
                    Ok((sid2, list_body)) => {
                        let tools = list_body["result"]["tools"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default();
                        if let Some(p) = self.projects.get_mut(id) {
                            p.session_id = sid2;
                            p.tools = tools;
                            p.instructions = instructions;
                            p.connected = true;
                            p.last_error.clear();
                        }
                    }
                    Err(e) => {
                        if let Some(p) = self.projects.get_mut(id) {
                            p.connected = false;
                            p.last_error = e.to_string();
                        }
                    }
                }
            }
            Err(e) => {
                if let Some(p) = self.projects.get_mut(id) {
                    p.connected = false;
                    p.last_error = e.to_string();
                }
            }
        }
    }

    async fn call_tool(&mut self, proj_id: &str, tool_name: &str, args: Value) -> (bool, u64, String, String) {
        let (ok, ms, text, error, _images) = self.call_tool_rich(proj_id, tool_name, args).await;
        (ok, ms, text, error)
    }

    /// Same as `call_tool`, plus the image blocks of the result (`{mimeType, data}`), attached to the AI Studio reply.
    async fn call_tool_rich(&mut self, proj_id: &str, tool_name: &str, args: Value) -> (bool, u64, String, String, Vec<Value>) {
        let t0 = Instant::now();
        let (url, sid) = match self.projects.get(proj_id) {
            Some(p) if p.connected => (p.url.clone(), p.session_id.clone()),
            Some(_) => {
                self.connect_project(proj_id).await;
                match self.projects.get(proj_id) {
                    Some(p) if p.connected => (p.url.clone(), p.session_id.clone()),
                    Some(p) => return (false, 0, String::new(), format!("Disconnected: {}", p.last_error), Vec::new()),
                    None => return (false, 0, String::new(), "Project not found".to_string(), Vec::new()),
                }
            }
            None => return (false, 0, String::new(), "Project not found".to_string(), Vec::new()),
        };

        let call_id = self.rpc_seq.fetch_add(1, Ordering::Relaxed);
        let payload = json!({
            "jsonrpc": "2.0",
            "id": call_id,
            "method": "tools/call",
            "params": {
                "name": tool_name,
                "arguments": args,
            }
        });
        let res = match self.mcp_post(&url, payload.clone(), &sid).await {
            Ok(v) => Ok(v),
            Err(_) => {
                self.connect_project(proj_id).await;
                let sid2 = self.projects.get(proj_id).map(|p| p.session_id.clone()).unwrap_or_default();
                self.mcp_post(&url, payload, &sid2).await
            }
        };
        let ms = t0.elapsed().as_millis() as u64;
        self.total_calls.fetch_add(1, Ordering::Relaxed);

        match res {
            Ok((next_sid, body)) => {
                if let Some(p) = self.projects.get_mut(proj_id) {
                    if !next_sid.is_empty() {
                        p.session_id = next_sid;
                    }
                }
                if let Some(err) = body.get("error") {
                    let msg = err["message"].as_str().unwrap_or("MCP error").to_string();
                    return (false, ms, String::new(), msg, Vec::new());
                }
                let result_obj = &body["result"];
                let is_err = result_obj["isError"].as_bool().unwrap_or(false);
                let text = extract_mcp_text(result_obj);
                if is_err {
                    (false, ms, String::new(), text, Vec::new())
                } else {
                    (true, ms, text, String::new(), extract_mcp_images(result_obj))
                }
            }
            Err(e) => (false, ms, String::new(), e.to_string(), Vec::new()),
        }
    }

    fn resolve_project_id(&self, requested_name: &str) -> Result<(String, String), String> {
        let mut enabled: Vec<&ConnectedProject> = self.projects.values().filter(|p| p.enabled).collect();
        enabled.sort_by_key(|p| p.port);
        if enabled.is_empty() {
            return Err("No active rebound-mcp project running.".to_string());
        }
        let req = requested_name.trim().to_lowercase();
        if req.is_empty() {
            return Ok((enabled[0].id.clone(), enabled[0].name.clone()));
        }
        if let Some(p) = enabled.iter().find(|p| p.name.to_lowercase() == req) {
            return Ok((p.id.clone(), p.name.clone()));
        }
        if let Some(p) = enabled
            .iter()
            .find(|p| p.name.to_lowercase().contains(&req) || req.contains(&p.name.to_lowercase()))
        {
            return Ok((p.id.clone(), p.name.clone()));
        }
        if enabled.len() == 1 {
            return Ok((enabled[0].id.clone(), enabled[0].name.clone()));
        }
        let names: Vec<&str> = enabled.iter().map(|p| p.name.as_str()).collect();
        Err(format!("Unknown project \"{requested_name}\". Active projects: {}", names.join(", ")))
    }

    fn build_state_json(&self) -> Value {
        let mut list: Vec<&ConnectedProject> = self.projects.values().collect();
        list.sort_by_key(|p| p.port);
        let mut tools_map = serde_json::Map::new();
        let mut inst_map = serde_json::Map::new();
        let proj_json: Vec<Value> = list
            .iter()
            .map(|p| {
                tools_map.insert(p.id.clone(), Value::Array(p.tools.clone()));
                inst_map.insert(p.id.clone(), Value::String(p.instructions.clone()));
                json!({
                    "id": p.id,
                    "name": p.name,
                    "folder": p.folder,
                    "port": p.port,
                    "enabled": p.enabled,
                    "connected": p.connected,
                    "connecting": false,
                    "toolCount": p.tools.len(),
                    "lastError": p.last_error,
                    "sessionId": p.session_id,
                })
            })
            .collect();

        json!({
            "transport": "cdp",
            "projects": proj_json,
            "toolsByProject": Value::Object(tools_map),
            "instructionsByProject": Value::Object(inst_map),
            "settings": {
                "mode": self.settings.mode,
                "autoInject": self.settings.auto_inject,
                "maxConsecutiveTurns": self.settings.max_consecutive_turns,
                "turnDelayMs": self.settings.turn_delay_ms,
            },
            "systemPrompt": "",
        })
    }

    async fn handle_ui_msg(&mut self, msg: &Value) -> Value {
        let kind = msg.get("type").and_then(|v| v.as_str()).unwrap_or("");
        match kind {
            "GET_STATE" => {
                self.refresh_projects(false).await;
                json!({ "ok": true, "state": self.build_state_json() })
            }
            "CONNECT_ALL" => {
                self.refresh_projects(true).await;
                json!({ "ok": true, "state": self.build_state_json() })
            }
            "TOGGLE_PROJECT" => {
                let pid = msg["projectId"].as_str().unwrap_or("");
                let en = msg["enabled"].as_bool().unwrap_or(true);
                if en {
                    self.disabled_ids.remove(pid);
                } else {
                    self.disabled_ids.insert(pid.to_string());
                }
                if let Some(p) = self.projects.get_mut(pid) {
                    p.enabled = en;
                }
                if en {
                    self.connect_project(pid).await;
                }
                json!({ "ok": true, "state": self.build_state_json() })
            }
            "SET_SETTINGS" => {
                if let Some(patch) = msg.get("patch").and_then(|v| v.as_object()) {
                    if let Some(m) = patch.get("mode").and_then(|v| v.as_str()) {
                        if matches!(m, "full_auto" | "read_auto" | "manual") {
                            self.settings.mode = m.to_string();
                        }
                    }
                    if let Some(ai) = patch.get("autoInject").and_then(|v| v.as_bool()) {
                        self.settings.auto_inject = ai;
                    }
                    if let Some(mt) = patch.get("maxConsecutiveTurns").and_then(|v| v.as_u64()) {
                        self.settings.max_consecutive_turns = mt.clamp(1, 100) as u32;
                    }
                    if let Some(td) = patch.get("turnDelayMs").and_then(|v| v.as_u64()) {
                        self.settings.turn_delay_ms = td.clamp(150, 10_000);
                    }
                }
                json!({ "ok": true, "state": self.build_state_json() })
            }
            "SET_CHAT_TITLE" => {
                let title = msg["title"].as_str().unwrap_or("").trim().chars().take(80).collect::<String>();
                if !title.is_empty() && title != self.last_synced_title {
                    self.last_synced_title = title.clone();
                    let ids: Vec<String> = self
                        .projects
                        .values()
                        .filter(|p| p.enabled && p.connected && p.tools.iter().any(|t| t["name"] == "set_session_title"))
                        .map(|p| p.id.clone())
                        .collect();
                    for id in ids {
                        let _ = self.call_tool(&id, "set_session_title", json!({ "title": title })).await;
                    }
                }
                json!({ "ok": true })
            }
            "UNDO_LAST" => {
                let target = msg
                    .get("projectId")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .or_else(|| {
                        self.projects
                            .values()
                            .find(|p| p.enabled && p.connected)
                            .map(|p| p.id.clone())
                    });
                let Some(pid) = target else {
                    return json!({ "ok": false, "error": "No active project to undo." });
                };
                let pname = self.projects.get(&pid).map(|p| p.name.clone()).unwrap_or_default();
                let (ok, ms, text, error) = self.call_tool(&pid, "undo_change", json!({})).await;
                json!({ "ok": ok, "project": pname, "ms": ms, "text": text, "error": error })
            }
            "GET_GEMINI_SCHEMA" => {
                self.refresh_projects(false).await;
                let first = self.projects.values().find(|p| p.enabled && p.connected);
                let Some(p) = first else {
                    return json!({ "ok": false, "error": "No connected project." });
                };
                json!({ "ok": true, "tools": p.tools, "count": p.tools.len() })
            }
            "EXECUTE_CALLS" => {
                self.refresh_projects(false).await;
                let calls = msg.get("calls").and_then(|v| v.as_array()).cloned().unwrap_or_default();
                let turn_id = msg.get("turnId").and_then(|v| v.as_str()).unwrap_or("0");
                let mut results = Vec::with_capacity(calls.len());
                let mut images: Vec<Value> = Vec::new();

                for (idx, call) in calls.iter().enumerate() {
                    let valid = call["valid"].as_bool().unwrap_or(false);
                    let tool = call["tool"].as_str().unwrap_or("").trim().to_string();
                    let req_proj = call["project"].as_str().unwrap_or("").trim().to_string();
                    if !valid || tool.is_empty() {
                        results.push(json!({
                            "ok": false,
                            "tool": if tool.is_empty() { "parse_error" } else { tool.as_str() },
                            "project": req_proj,
                            "ms": 0,
                            "text": "",
                            "error": call["error"].as_str().unwrap_or("Invalid call"),
                        }));
                        continue;
                    }
                    let (pid, pname) = match self.resolve_project_id(&req_proj) {
                        Ok(v) => v,
                        Err(e) => {
                            results.push(json!({
                                "ok": false,
                                "tool": tool,
                                "project": req_proj,
                                "ms": 0,
                                "text": "",
                                "error": e,
                            }));
                            continue;
                        }
                    };
                    let mut args = call.get("arguments").cloned().unwrap_or_else(|| json!({}));
                    if let Some(obj) = args.as_object_mut() {
                        if IDEMPOTENT_TOOLS.contains(&tool.as_str()) && !obj.contains_key("idempotency_key") {
                            let key = format!("aistudio-cdp-{turn_id}-{idx}");
                            obj.insert("idempotency_key".to_string(), Value::String(key));
                        }
                    }
                    let (ok, ms, text, error, imgs) = self.call_tool_rich(&pid, &tool, args).await;
                    images.extend(imgs);
                    results.push(json!({
                        "ok": ok,
                        "tool": tool,
                        "project": pname,
                        "ms": ms,
                        "text": text,
                        "error": error,
                    }));
                }

                let formatted = format_tool_results_xml(&results);
                json!({ "ok": true, "results": results, "formatted": formatted, "images": images })
            }
            _ => json!({ "ok": false, "error": format!("Unknown message type: {kind}") }),
        }
    }
}

fn parse_sse_or_json(text: &str) -> Result<Value> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(Value::Null);
    }
    if trimmed.starts_with("event:") || trimmed.starts_with("data:") {
        let mut last = Value::Null;
        for line in trimmed.lines() {
            if let Some(rest) = line.strip_prefix("data:") {
                let p = rest.trim();
                if p.is_empty() || p == "[DONE]" {
                    continue;
                }
                if let Ok(v) = serde_json::from_str::<Value>(p) {
                    last = v;
                }
            }
        }
        return Ok(last);
    }
    Ok(serde_json::from_str(trimmed)?)
}

fn extract_mcp_text(result_obj: &Value) -> String {
    if let Some(arr) = result_obj.get("content").and_then(|v| v.as_array()) {
        let mut parts = Vec::with_capacity(arr.len());
        for block in arr {
            if let Some(t) = block.get("text").and_then(|v| v.as_str()) {
                parts.push(t.to_string());
            } else if block.get("type").and_then(|v| v.as_str()) == Some("image") {
                let mime = block.get("mimeType").and_then(|v| v.as_str()).unwrap_or("image/png");
                parts.push(format!("[image: {mime}, attached to this message]"));
            } else {
                parts.push(block.to_string());
            }
        }
        return parts.join("\n");
    }
    serde_json::to_string_pretty(result_obj).unwrap_or_default()
}

/// Image blocks of an MCP result, as `{mimeType, data}` (base64) for the page to attach.
fn extract_mcp_images(result_obj: &Value) -> Vec<Value> {
    result_obj
        .get("content")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|b| b.get("type").and_then(|v| v.as_str()) == Some("image"))
                .filter_map(|b| {
                    let data = b.get("data").and_then(|v| v.as_str()).filter(|d| !d.is_empty())?;
                    let mime = b.get("mimeType").and_then(|v| v.as_str()).unwrap_or("image/png");
                    Some(json!({ "mimeType": mime, "data": data }))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn truncate_smart(s: &str, max_chars: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max_chars {
        return s.to_string();
    }
    let head_len = (max_chars as f64 * 0.72) as usize;
    let tail_len = max_chars.saturating_sub(head_len + 120).max(200);
    let omitted = chars.len().saturating_sub(head_len + tail_len);
    let head: String = chars[..head_len].iter().collect();
    let tail: String = chars[chars.len().saturating_sub(tail_len)..].iter().collect();
    format!("{head}\n\n... [truncated {omitted} chars by rebound-mcp bridge] ...\n\n{tail}")
}

fn format_tool_results_xml(results: &[Value]) -> String {
    let mut parts = vec!["<rebound_results>".to_string()];
    let mut budget: usize = 119_800;
    for r in results {
        let ok = r["ok"].as_bool().unwrap_or(false);
        let status = if ok { "ok" } else { "error" };
        let tool = r["tool"].as_str().unwrap_or("unknown").replace('"', "'");
        let proj = r["project"].as_str().unwrap_or("").replace('"', "'");
        let ms = r["ms"].as_u64();
        let proj_attr = if proj.is_empty() { String::new() } else { format!(" project=\"{proj}\"") };
        let ms_attr = ms.map(|m| format!(" ms=\"{m}\"")).unwrap_or_default();
        let raw_body = if ok {
            r["text"].as_str().unwrap_or("")
        } else {
            r["error"].as_str().unwrap_or("")
        };
        let allowed = budget.min(36_000).max(400);
        let body = truncate_smart(raw_body, allowed);
        budget = budget.saturating_sub(body.len() + 100);
        parts.push(format!("<result tool=\"{tool}\"{proj_attr} status=\"{status}\"{ms_attr}>"));
        parts.push(body);
        parts.push("</result>".to_string());
    }
    parts.push("</rebound_results>".to_string());
    parts.join("\n")
}

fn build_cdp_injected_script() -> String {
    let shim = r#"(function() {
  if (window.__reboundCdpShimInstalled) return;
  window.__reboundCdpShimInstalled = true;
  let seq = 1;
  const pending = new Map();
  window.__reboundCdpReply = function(id, payload) {
    const fn = pending.get(id);
    if (fn) {
      pending.delete(id);
      fn(payload);
    }
  };
  window.__reboundCdpSend = function(msg) {
    return new Promise(function(resolve) {
      const id = 'cdp_' + (seq++);
      pending.set(id, function(resp) {
        if (resp && resp.state && !resp.state.systemPrompt && resp.state.toolsByProject && window.ReboundProtocol) {
          const enabled = (resp.state.projects || []).filter(function(p) { return p.enabled && p.connected; });
          if (enabled.length) {
            resp.state.systemPrompt = window.ReboundProtocol.buildSystemInstructions({
              projects: enabled,
              toolsByProject: resp.state.toolsByProject,
              instructionsByProject: resp.state.instructionsByProject || {},
            });
          }
        }
        if (msg && msg.type === 'GET_GEMINI_SCHEMA' && resp && resp.ok && !resp.schemaJson && Array.isArray(resp.tools) && window.ReboundProtocol) {
          const decls = window.ReboundProtocol.toGeminiFunctionDeclarations(resp.tools);
          resp.schemaJson = JSON.stringify(decls, null, 2);
          resp.count = decls.length;
        }
        resolve(resp);
      });
      try {
        window.__reboundCdpCall(JSON.stringify({ id: id, msg: msg }));
      } catch (err) {
        pending.delete(id);
        resolve({ ok: false, error: String(err) });
      }
    });
  };
})();
"#;
    format!("{shim}\n{EMBED_PROTOCOL_JS}\n{EMBED_CONTENT_JS}\n")
}

// ---- Public Manager for UI & CLI ----

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiStudioStatus {
    pub running: bool,
    pub connected: bool,
    pub phase: String, // "idle" | "connecting" | "connected" | "reconnecting" | "error"
    pub browser: String,
    pub selected_browser: String,
    pub persistent: bool,
    pub auto_approve_cdp_prompt: bool,
    pub attached_tabs: usize,
    pub attached_tab_list: Vec<AttachedTabInfo>,
    pub cdp_port: u16,
    pub tab_title: String,
    pub tab_url: String,
    pub error: String,
    pub total_calls: u64,
}

#[derive(Clone)]
pub struct AiStudioManager {
    status: Arc<Mutex<AiStudioStatus>>,
    stop_notify: Arc<Mutex<Option<Arc<Notify>>>>,
    total_calls: Arc<AtomicU64>,
}

impl Default for AiStudioManager {
    fn default() -> Self {
        let prefs = load_aistudio_prefs();
        Self {
            status: Arc::new(Mutex::new(AiStudioStatus {
                phase: "idle".to_string(),
                selected_browser: prefs.browser,
                persistent: prefs.persistent,
                auto_approve_cdp_prompt: prefs.auto_approve_cdp_prompt,
                ..Default::default()
            })),
            stop_notify: Arc::new(Mutex::new(None)),
            total_calls: Arc::new(AtomicU64::new(0)),
        }
    }
}

impl AiStudioManager {
    pub async fn status_json(&self) -> Value {
        let mut st = self.status.lock().unwrap().clone();
        st.total_calls = self.total_calls.load(Ordering::Relaxed);
        let prefs = load_aistudio_prefs();
        if st.selected_browser.is_empty() {
            st.selected_browser = prefs.browser;
        }
        st.auto_approve_cdp_prompt = prefs.auto_approve_cdp_prompt;
        let mut detected = discover_cdp_endpoints(None).await;
        let det_for_probe = detected.clone();
        let open_windows = tokio::time::timeout(
            Duration::from_millis(3500),
            tokio::task::spawn_blocking(move || discover_open_browser_windows(&det_for_probe)),
        )
        .await
        .ok()
        .and_then(|r| r.ok())
        .unwrap_or_default();
        enrich_endpoints_with_windows(&mut detected, &open_windows);
        let installed = discover_installed_browsers();
        json!({
            "running": st.running,
            "connected": st.connected,
            "phase": st.phase,
            "browser": st.browser,
            "selectedBrowser": st.selected_browser,
            "persistent": st.persistent,
            "autoApproveCdpPrompt": st.auto_approve_cdp_prompt,
            "attachedTabs": st.attached_tabs,
            "attachedTabList": st.attached_tab_list,
            "cdpPort": st.cdp_port,
            "tabTitle": st.tab_title,
            "tabUrl": st.tab_url,
            "error": st.error,
            "totalCalls": st.total_calls,
            "detectedBrowsers": detected,
            "openWindows": open_windows,
            "installedBrowsers": installed,
        })
    }

    pub async fn focus_window(
        &self,
        hwnd: Option<u64>,
        browser: Option<&str>,
        cdp_port: Option<u16>,
    ) -> Result<Value> {
        let pref = browser.map(str::trim).unwrap_or("auto").to_string();
        let mut resolved_port = cdp_port.filter(|&p| p > 0);
        if resolved_port.is_none() {
            if let Some(p_str) = pref.to_ascii_lowercase().strip_prefix("port:") {
                resolved_port = p_str.trim().parse::<u16>().ok().filter(|&p| p > 0);
            }
        }
        let mut resolved_pid = resolved_port.and_then(listening_pid);
        if hwnd.is_none() && resolved_pid.is_none() {
            let eps = discover_cdp_endpoints(resolved_port).await;
            if let Some(hit) = eps.iter().find(|ep| endpoint_matches_browser(ep, &pref)) {
                resolved_pid = hit.pid.or_else(|| listening_pid(hit.port));
            }
        }
        tokio::task::spawn_blocking(move || focus_browser_window_blocking(hwnd, resolved_pid, &pref))
            .await
            .map_err(|e| anyhow!("Focus task failed: {e}"))?
    }

    pub fn update_prefs(
        &self,
        browser: Option<&str>,
        persistent: Option<bool>,
        auto_approve_cdp_prompt: Option<bool>,
    ) -> AiStudioPrefs {
        let saved = save_aistudio_prefs(browser, persistent, auto_approve_cdp_prompt);
        let mut st = self.status.lock().unwrap();
        st.selected_browser = saved.browser.clone();
        st.persistent = saved.persistent;
        st.auto_approve_cdp_prompt = saved.auto_approve_cdp_prompt;
        saved
    }

    pub fn disconnect(&self) {
        if let Some(n) = self.stop_notify.lock().unwrap().take() {
            n.notify_waiters();
        }
        let mut st = self.status.lock().unwrap();
        st.running = false;
        st.connected = false;
        st.attached_tabs = 0;
        st.attached_tab_list.clear();
        st.phase = "idle".to_string();
        st.tab_title.clear();
        st.tab_url.clear();
        st.error.clear();
    }

    pub fn disconnect_and_clear_persistent(&self) {
        self.disconnect();
        self.update_prefs(None, Some(false), None);
    }

    pub fn start_persistent_background(&self) {
        let prefs = load_aistudio_prefs();
        if !prefs.persistent {
            return;
        }
        let mgr = self.clone();
        tokio::spawn(async move {
            let _ = mgr
                .connect_auto(
                    None,
                    Some(&prefs.browser),
                    false,
                    true,
                    Some(prefs.auto_approve_cdp_prompt),
                )
                .await;
        });
    }

    pub async fn connect_auto(
        &self,
        preferred_port: Option<u16>,
        preferred_browser: Option<&str>,
        auto_open_tab: bool,
        persistent: bool,
        auto_approve_cdp_prompt: Option<bool>,
    ) -> Result<Value> {
        let pref_str = preferred_browser
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("auto");
        let saved = self.update_prefs(Some(pref_str), Some(persistent), auto_approve_cdp_prompt);
        let auto_approve = saved.auto_approve_cdp_prompt;

        let all_endpoints = discover_cdp_endpoints(preferred_port).await;
        let endpoints: Vec<CdpEndpoint> = if pref_str.eq_ignore_ascii_case("auto") {
            all_endpoints
        } else {
            all_endpoints
                .into_iter()
                .filter(|ep| endpoint_matches_browser(ep, pref_str))
                .collect()
        };
        if endpoints.is_empty() {
            if !pref_str.eq_ignore_ascii_case("auto") {
                return Err(anyhow!(
                    "Browser '{pref_str}' does not have remote debugging active. Enable {pref_str}://inspect/#remote-debugging (or click \"Open AI Studio window (1-click)\" with '{pref_str}' selected)."
                ));
            }
            return Err(anyhow!(
                "No browser with remote debugging found. Open chrome://inspect/#remote-debugging (or edge://inspect/#remote-debugging / brave://inspect/#remote-debugging) and enable \"Allow remote debugging\", or click \"Open AI Studio window (1-click)\"."
            ));
        }
        // When multiple browsers (Chrome, Edge, Brave...) expose CDP at once,
        // first try to attach to whichever browser already has an AI Studio tab open.
        if endpoints.len() > 1 {
            for ep in &endpoints {
                if let Ok(st) = self
                    .start_with_endpoint(
                        ep.clone(),
                        false,
                        persistent,
                        auto_approve,
                        pref_str.to_string(),
                        preferred_port,
                    )
                    .await
                {
                    return Ok(st);
                }
            }
        }
        let first = endpoints.into_iter().next().unwrap();
        self.start_with_endpoint(
            first,
            auto_open_tab,
            persistent,
            auto_approve,
            pref_str.to_string(),
            preferred_port,
        )
        .await
    }

    pub async fn launch_and_connect(
        &self,
        cdp_port: Option<u16>,
        preferred_browser: Option<&str>,
        persistent: bool,
        auto_approve_cdp_prompt: Option<bool>,
    ) -> Result<Value> {
        let pref_str = preferred_browser
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("auto");
        let saved = self.update_prefs(Some(pref_str), Some(persistent), auto_approve_cdp_prompt);
        let port = cdp_port.filter(|&p| p > 0).unwrap_or(DEFAULT_LAUNCH_CDP_PORT);
        let ep = launch_dedicated_browser(port, Some(pref_str)).await?;
        self.start_with_endpoint(
            ep,
            true,
            persistent,
            saved.auto_approve_cdp_prompt,
            pref_str.to_string(),
            Some(port),
        )
        .await
    }

    async fn start_with_endpoint(
        &self,
        ep: CdpEndpoint,
        auto_open_tab: bool,
        persistent: bool,
        auto_approve_cdp_prompt: bool,
        selected_browser: String,
        preferred_port: Option<u16>,
    ) -> Result<Value> {
        self.disconnect();
        let stop = Arc::new(Notify::new());
        *self.stop_notify.lock().unwrap() = Some(stop.clone());
        {
            let mut st = self.status.lock().unwrap();
            st.running = true;
            st.connected = false;
            st.attached_tabs = 0;
            st.phase = "connecting".to_string();
            st.browser = ep.browser.clone();
            st.selected_browser = selected_browser.clone();
            st.persistent = persistent;
            st.auto_approve_cdp_prompt = auto_approve_cdp_prompt;
            st.cdp_port = ep.port;
            st.error.clear();
        }

        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel::<Result<()>>();
        let status_arc = self.status.clone();
        let total_calls = self.total_calls.clone();
        let mut current_ep = ep.clone();
        tokio::spawn(async move {
            let mut ready_opt = Some(ready_tx);
            let mut first_attempt = true;
            loop {
                let effective_auto_approve =
                    auto_approve_cdp_prompt || load_aistudio_prefs().auto_approve_cdp_prompt;
                let res = run_cdp_bridge_loop(
                    current_ep.clone(),
                    auto_open_tab && first_attempt,
                    persistent,
                    effective_auto_approve,
                    stop.clone(),
                    status_arc.clone(),
                    total_calls.clone(),
                    &mut ready_opt,
                )
                .await;

                if let Err(e) = res {
                    let msg = e.to_string();
                    if let Some(tx) = ready_opt.take() {
                        {
                            let mut st = status_arc.lock().unwrap();
                            st.running = false;
                            st.connected = false;
                            st.attached_tabs = 0;
                            st.phase = "error".to_string();
                            st.error = msg.clone();
                        }
                        let _ = tx.send(Err(anyhow!(msg)));
                        break;
                    }
                    if !persistent {
                        let mut st = status_arc.lock().unwrap();
                        st.running = false;
                        st.connected = false;
                        st.attached_tabs = 0;
                        st.phase = "error".to_string();
                        st.error = msg;
                        break;
                    }
                }
                first_attempt = false;

                if !persistent {
                    break;
                }
                {
                    let mut st = status_arc.lock().unwrap();
                    if !st.running {
                        break;
                    }
                    st.connected = false;
                    st.attached_tabs = 0;
                    st.phase = "reconnecting".to_string();
                }

                // Wait 3s before re-discovering the target browser, or exit immediately if stopped.
                tokio::select! {
                    _ = stop.notified() => {
                        let mut st = status_arc.lock().unwrap();
                        st.running = false;
                        st.connected = false;
                        st.attached_tabs = 0;
                        st.phase = "idle".to_string();
                        break;
                    }
                    _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                }

                let found = discover_cdp_endpoints(preferred_port).await;
                if let Some(next_ep) = found.into_iter().find(|e| endpoint_matches_browser(e, &selected_browser)) {
                    current_ep = next_ep;
                    let mut st = status_arc.lock().unwrap();
                    st.browser = current_ep.browser.clone();
                    st.cdp_port = current_ep.port;
                }
            }
        });

        match tokio::time::timeout(Duration::from_secs(30), ready_rx).await {
            Ok(Ok(Ok(()))) => Ok(self.status_json().await),
            Ok(Ok(Err(e))) => Err(e),
            Ok(Err(_)) => Err(anyhow!("AI Studio bridge stopped unexpectedly.")),
            Err(_) => Err(anyhow!(
                "Timed out waiting for Chrome/Edge/Brave to approve remote debugging or attach to AI Studio."
            )),
        }
    }
}

async fn run_cdp_bridge_loop(
    ep: CdpEndpoint,
    auto_open_tab: bool,
    persistent: bool,
    auto_approve_cdp_prompt: bool,
    stop: Arc<Notify>,
    status: Arc<Mutex<AiStudioStatus>>,
    total_calls: Arc<AtomicU64>,
    ready_tx: &mut Option<tokio::sync::oneshot::Sender<Result<()>>>,
) -> Result<()> {
    let approver = if auto_approve_cdp_prompt && ep.source == "DevToolsActivePort" {
        spawn_cdp_prompt_auto_approver(&ep.browser)
    } else {
        None
    };
    let ws_res = connect_loopback_ws(ep.port, &ep.ws_path).await;
    if let Some(h) = approver {
        h.abort();
    }
    let (mut ws_rx, mut ws_tx) = ws_res?;
    let mut cdp_id: u64 = 1;
    let mut next_id = || {
        let cur = cdp_id;
        cdp_id += 1;
        cur
    };

    // 1. Discover all open AI Studio tabs via Target.getTargets
    let get_id = next_id();
    ws_tx
        .send_text(&json!({ "id": get_id, "method": "Target.getTargets", "params": {} }).to_string())
        .await?;

    let mut initial_targets: Vec<(String, String, String)> = Vec::new();
    let wait_targets_until = Instant::now() + Duration::from_secs(8);
    while Instant::now() < wait_targets_until {
        match tokio::time::timeout(Duration::from_secs(4), ws_rx.next_event()).await {
            Ok(Ok(WsEvent::Text(raw))) => {
                if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                    if v.get("id").and_then(|x| x.as_u64()) == Some(get_id) {
                        if let Some(err) = v.get("error") {
                            bail!("CDP Target.getTargets failed: {err}");
                        }
                        if let Some(infos) = v["result"]["targetInfos"].as_array() {
                            for t in infos {
                                if t["type"].as_str() == Some("page")
                                    && t["url"]
                                        .as_str()
                                        .map(|u| u.contains(AISTUDIO_HOST))
                                        .unwrap_or(false)
                                {
                                    let tid = t["targetId"].as_str().unwrap_or("").to_string();
                                    let title = t["title"].as_str().unwrap_or("Google AI Studio").to_string();
                                    let url = t["url"].as_str().unwrap_or("").to_string();
                                    if !tid.is_empty() {
                                        initial_targets.push((tid, title, url));
                                    }
                                }
                            }
                        }
                        break;
                    }
                }
            }
            Ok(Ok(WsEvent::Ping(p))) => {
                let _ = ws_tx.send_pong(&p).await;
            }
            _ => bail!("Browser closed CDP connection before listing tabs."),
        }
    }

    if initial_targets.is_empty() {
        if !auto_open_tab {
            bail!("No open {AISTUDIO_HOST} tab found in {}.", ep.browser);
        }
        let create_id = next_id();
        let new_url = aistudio_new_chat_url();
        ws_tx
            .send_text(
                &json!({
                    "id": create_id,
                    "method": "Target.createTarget",
                    "params": { "url": new_url }
                })
                .to_string(),
            )
            .await?;
        let created_tid = loop {
            match tokio::time::timeout(Duration::from_secs(5), ws_rx.next_event()).await {
                Ok(Ok(WsEvent::Text(raw))) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                        if v.get("id").and_then(|x| x.as_u64()) == Some(create_id) {
                            break v["result"]["targetId"].as_str().unwrap_or("").to_string();
                        }
                    }
                }
                Ok(Ok(WsEvent::Ping(p))) => {
                    let _ = ws_tx.send_pong(&p).await;
                }
                _ => bail!("Failed to open AI Studio tab via CDP."),
            }
        };
        if created_tid.is_empty() {
            bail!("Browser did not return a targetId for the new AI Studio tab.");
        }
        initial_targets.push((created_tid, "Google AI Studio".to_string(), new_url));
    }

    let script = build_cdp_injected_script();
    let mut attached_sessions: HashMap<String, String> = HashMap::new(); // sessionId -> targetId
    let mut attached_tab_meta: HashMap<String, AttachedTabInfo> = HashMap::new(); // sessionId -> tab info
    let mut attached_targets: HashSet<String> = HashSet::new();
    let mut pending_attaches: HashMap<u64, (String, String, String)> = HashMap::new();

    // 2. Attach to the first AI Studio tab synchronously so ready_tx confirms real injection
    let (first_tid, first_title, first_url) = initial_targets.remove(0);
    let attach_id = next_id();
    ws_tx
        .send_text(
            &json!({
                "id": attach_id,
                "method": "Target.attachToTarget",
                "params": { "targetId": first_tid, "flatten": true }
            })
            .to_string(),
        )
        .await?;

    let first_session_id;
    loop {
        match tokio::time::timeout(Duration::from_secs(5), ws_rx.next_event()).await {
            Ok(Ok(WsEvent::Text(raw))) => {
                if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                    if v.get("id").and_then(|x| x.as_u64()) == Some(attach_id) {
                        if let Some(err) = v.get("error") {
                            bail!("CDP Target.attachToTarget failed: {err}");
                        }
                        first_session_id = v["result"]["sessionId"].as_str().unwrap_or("").to_string();
                        break;
                    }
                }
            }
            Ok(Ok(WsEvent::Ping(p))) => {
                let _ = ws_tx.send_pong(&p).await;
            }
            _ => bail!("Browser closed CDP connection while attaching to AI Studio tab."),
        }
    }
    if first_session_id.is_empty() {
        bail!("Missing CDP sessionId after attaching to AI Studio tab.");
    }

    // 3. Enable Page + Runtime, register binding, persist across reloads, and inject live cockpit
    let setup_cmds = [
        json!({ "id": next_id(), "sessionId": first_session_id, "method": "Page.enable", "params": {} }),
        json!({ "id": next_id(), "sessionId": first_session_id, "method": "Runtime.enable", "params": {} }),
        json!({ "id": next_id(), "sessionId": first_session_id, "method": "Runtime.addBinding", "params": { "name": "__reboundCdpCall" } }),
        json!({ "id": next_id(), "sessionId": first_session_id, "method": "Page.addScriptToEvaluateOnNewDocument", "params": { "source": script } }),
        json!({ "id": next_id(), "sessionId": first_session_id, "method": "Runtime.evaluate", "params": { "expression": script, "silent": false } }),
    ];
    for cmd in setup_cmds {
        ws_tx.send_text(&cmd.to_string()).await?;
    }
    attached_sessions.insert(first_session_id.clone(), first_tid.clone());
    attached_tab_meta.insert(
        first_session_id.clone(),
        AttachedTabInfo {
            title: first_title.clone(),
            url: first_url.clone(),
        },
    );
    attached_targets.insert(first_tid.clone());

    // Enable live discovery of new or navigated AI Studio tabs when persistent mode is active
    if persistent {
        let disc_id = next_id();
        let _ = ws_tx
            .send_text(&json!({ "id": disc_id, "method": "Target.setDiscoverTargets", "params": { "discover": true } }).to_string())
            .await;
        // Attach to any other already-open AI Studio tabs in this browser
        for (tid, title, url) in initial_targets {
            if !attached_targets.contains(&tid) {
                attached_targets.insert(tid.clone());
                let aid = next_id();
                pending_attaches.insert(aid, (tid.clone(), title, url));
                let _ = ws_tx
                    .send_text(&json!({
                        "id": aid,
                        "method": "Target.attachToTarget",
                        "params": { "targetId": tid, "flatten": true }
                    }).to_string())
                    .await;
            }
        }
    }

    {
        let mut st = status.lock().unwrap();
        st.running = true;
        st.connected = true;
        st.attached_tabs = attached_sessions.len();
        st.attached_tab_list = attached_tab_meta.values().cloned().collect();
        st.phase = "connected".to_string();
        st.tab_title = first_title;
        st.tab_url = first_url;
        st.error.clear();
    }
    if let Some(tx) = ready_tx.take() {
        let _ = tx.send(Ok(()));
    }

    // 4. Event loop: forward Runtime.bindingCalled -> LocalMcpBridge -> window.__reboundCdpReply
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
    let bridge = Arc::new(tokio::sync::Mutex::new(LocalMcpBridge::new(total_calls)));
    {
        let b = bridge.clone();
        tokio::spawn(async move {
            b.lock().await.refresh_projects(false).await;
        });
    }

    loop {
        tokio::select! {
            _ = stop.notified() => {
                let _ = ws_tx.send_close().await;
                break;
            }
            Some(msg_str) = out_rx.recv() => {
                if ws_tx.send_text(&msg_str).await.is_err() {
                    break;
                }
            }
            ev = ws_rx.next_event() => {
                match ev {
                    Ok(WsEvent::Ping(p)) => {
                        if ws_tx.send_pong(&p).await.is_err() {
                            break;
                        }
                    }
                    Ok(WsEvent::Closed) | Err(_) => break,
                    Ok(WsEvent::Text(raw)) => {
                        let Ok(v) = serde_json::from_str::<Value>(&raw) else { continue; };

                        // Handle async Target.attachToTarget replies for newly opened AI Studio tabs
                        if let Some(resp_id) = v.get("id").and_then(|x| x.as_u64()) {
                            if let Some((tid, title, url)) = pending_attaches.remove(&resp_id) {
                                if let Some(sid) = v["result"]["sessionId"].as_str().filter(|s| !s.is_empty()) {
                                    attached_sessions.insert(sid.to_string(), tid);
                                    attached_tab_meta.insert(
                                        sid.to_string(),
                                        AttachedTabInfo {
                                            title: title.clone(),
                                            url: url.clone(),
                                        },
                                    );
                                    let cmds = [
                                        json!({ "id": next_id(), "sessionId": sid, "method": "Page.enable", "params": {} }),
                                        json!({ "id": next_id(), "sessionId": sid, "method": "Runtime.enable", "params": {} }),
                                        json!({ "id": next_id(), "sessionId": sid, "method": "Runtime.addBinding", "params": { "name": "__reboundCdpCall" } }),
                                        json!({ "id": next_id(), "sessionId": sid, "method": "Page.addScriptToEvaluateOnNewDocument", "params": { "source": script } }),
                                        json!({ "id": next_id(), "sessionId": sid, "method": "Runtime.evaluate", "params": { "expression": script, "silent": false } }),
                                    ];
                                    for c in cmds {
                                        let _ = ws_tx.send_text(&c.to_string()).await;
                                    }
                                    let mut st = status.lock().unwrap();
                                    st.attached_tabs = attached_sessions.len();
                                    st.attached_tab_list = attached_tab_meta.values().cloned().collect();
                                    if !title.is_empty() {
                                        st.tab_title = title;
                                    }
                                    if !url.is_empty() {
                                        st.tab_url = url;
                                    }
                                } else {
                                    attached_targets.remove(&tid);
                                }
                            }
                            continue;
                        }

                        let method = v.get("method").and_then(|m| m.as_str()).unwrap_or("");
                        if persistent && (method == "Target.targetCreated" || method == "Target.targetInfoChanged") {
                            let info = &v["params"]["targetInfo"];
                            if info["type"].as_str() == Some("page")
                                && info["url"]
                                    .as_str()
                                    .map(|u| u.contains(AISTUDIO_HOST))
                                    .unwrap_or(false)
                            {
                                let tid = info["targetId"].as_str().unwrap_or("").to_string();
                                if !tid.is_empty() && !attached_targets.contains(&tid) {
                                    attached_targets.insert(tid.clone());
                                    let title = info["title"].as_str().unwrap_or("Google AI Studio").to_string();
                                    let url = info["url"].as_str().unwrap_or("").to_string();
                                    let aid = next_id();
                                    pending_attaches.insert(aid, (tid.clone(), title, url));
                                    let _ = ws_tx
                                        .send_text(&json!({
                                            "id": aid,
                                            "method": "Target.attachToTarget",
                                            "params": { "targetId": tid, "flatten": true }
                                        }).to_string())
                                        .await;
                                }
                            }
                            continue;
                        }
                        if method == "Target.detachedFromTarget" {
                            if let Some(sid) = v["params"]["sessionId"].as_str() {
                                if let Some(tid) = attached_sessions.remove(sid) {
                                    attached_tab_meta.remove(sid);
                                    attached_targets.remove(&tid);
                                    let mut st = status.lock().unwrap();
                                    st.attached_tabs = attached_sessions.len();
                                    st.attached_tab_list = attached_tab_meta.values().cloned().collect();
                                }
                                if !persistent && attached_sessions.is_empty() {
                                    break;
                                }
                            }
                            continue;
                        }
                        if method == "Runtime.bindingCalled"
                            && v["params"]["name"].as_str() == Some("__reboundCdpCall")
                        {
                            let ev_sid = v
                                .get("sessionId")
                                .and_then(|s| s.as_str())
                                .filter(|s| !s.is_empty())
                                .unwrap_or(first_session_id.as_str())
                                .to_string();
                            let payload_str = v["params"]["payload"].as_str().unwrap_or("");
                            if let Ok(req) = serde_json::from_str::<Value>(payload_str) {
                                let req_id = req["id"].as_str().unwrap_or("").to_string();
                                let msg = req["msg"].clone();
                                if !req_id.is_empty() {
                                    let b = bridge.clone();
                                    let tx = out_tx.clone();
                                    let eval_id = next_id();
                                    tokio::spawn(async move {
                                        let resp = b.lock().await.handle_ui_msg(&msg).await;
                                        let id_js = serde_json::to_string(&req_id).unwrap_or_else(|_| "\"\"".to_string());
                                        let resp_js = serde_json::to_string(&resp).unwrap_or_else(|_| "{}".to_string());
                                        let expr = format!(
                                            "window.__reboundCdpReply && window.__reboundCdpReply({id_js}, {resp_js});"
                                        );
                                        let cmd = json!({
                                            "id": eval_id,
                                            "sessionId": ev_sid,
                                            "method": "Runtime.evaluate",
                                            "params": { "expression": expr, "silent": true }
                                        });
                                        let _ = tx.send(cmd.to_string());
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    {
        let mut st = status.lock().unwrap();
        st.connected = false;
        st.attached_tabs = 0;
        st.attached_tab_list.clear();
        if !persistent {
            st.running = false;
            if st.phase == "connected" {
                st.phase = "idle".to_string();
            }
        }
    }
    Ok(())
}

/// Standalone CLI entry point: `rebound-mcp aistudio [--cdp-port N] [--browser chrome|brave|edge|auto] [--launch] [--auto-approve-prompt]`
pub async fn run_cli(
    cdp_port: Option<u16>,
    browser: Option<String>,
    launch: bool,
    auto_approve_prompt: Option<bool>,
) -> Result<()> {
    let mgr = AiStudioManager::default();
    let st = if launch {
        println!("Launching dedicated browser window for Google AI Studio (zero extension, persistent)...");
        mgr.launch_and_connect(cdp_port, browser.as_deref(), true, auto_approve_prompt)
            .await?
    } else {
        println!("Connecting to open AI Studio tab via CDP (zero extension, persistent)...");
        mgr.connect_auto(cdp_port, browser.as_deref(), true, true, auto_approve_prompt)
            .await?
    };
    println!(
        "Connected: {} (CDP port {}) -> {} [{}]",
        st["browser"].as_str().unwrap_or("Browser"),
        st["cdpPort"].as_u64().unwrap_or(0),
        st["tabTitle"].as_str().unwrap_or("Google AI Studio"),
        st["tabUrl"].as_str().unwrap_or("")
    );
    println!("Persistent Full Auto bridge active across tabs & reloads. Press Ctrl+C to disconnect.");
    tokio::signal::ctrl_c().await?;
    mgr.disconnect();
    println!("Disconnected.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn parses_devtools_active_port_file() {
        let (p, path) = parse_devtools_active_port("9222\n/devtools/browser/abc-123\n").unwrap();
        assert_eq!(p, 9222);
        assert_eq!(path, "/devtools/browser/abc-123");
        assert!(parse_devtools_active_port("notaport\n/foo").is_none());
        assert!(parse_devtools_active_port("9222\nrelative").is_none());
    }

    #[test]
    fn encodes_ws_frames_for_small_and_medium_payloads() {
        let small = encode_ws_client_frame(0x1, b"hello");
        assert_eq!(small[0], 0x81);
        assert_eq!(small[1], 0x80 | 5);
        assert_eq!(small.len(), 2 + 4 + 5);

        let med_payload = vec![b'x'; 300];
        let med = encode_ws_client_frame(0x1, &med_payload);
        assert_eq!(med[0], 0x81);
        assert_eq!(med[1], 0x80 | 126);
        assert_eq!(u16::from_be_bytes([med[2], med[3]]), 300);
        assert_eq!(med.len(), 4 + 4 + 300);
    }

    #[test]
    fn tool_images_are_extracted_for_the_page() {
        let result = json!({ "content": [
            { "type": "text", "text": "Image: a.png" },
            { "type": "image", "mimeType": "image/png", "data": "iVBOR" },
            { "type": "image", "mimeType": "image/png", "data": "" }
        ]});
        let imgs = extract_mcp_images(&result);
        assert_eq!(imgs, vec![json!({ "mimeType": "image/png", "data": "iVBOR" })]);
        let text = extract_mcp_text(&result);
        assert!(text.contains("[image: image/png, attached to this message]"));
        assert!(!text.contains("iVBOR"), "base64 must not leak into the text reply");
        assert!(extract_mcp_images(&json!({ "content": "x" })).is_empty());
    }

    #[test]
    fn write_tools_list_and_xml_formatter_work() {
        assert!(WRITE_TOOLS.contains(&"edit_file"));
        assert!(!WRITE_TOOLS.contains(&"read_file"));
        let xml = format_tool_results_xml(&[json!({
            "ok": true,
            "tool": "read_file",
            "project": "demo",
            "ms": 14,
            "text": "hello world"
        })]);
        assert!(xml.contains("<rebound_results>"));
        assert!(xml.contains("<result tool=\"read_file\" project=\"demo\" status=\"ok\" ms=\"14\">"));
        assert!(xml.contains("hello world"));
    }

    async fn read_ws_client_text(stream: &mut TcpStream) -> String {
        let mut h = [0u8; 2];
        stream.read_exact(&mut h).await.unwrap();
        let masked = (h[1] & 0x80) != 0;
        let mut len = (h[1] & 0x7f) as usize;
        if len == 126 {
            let mut b = [0u8; 2];
            stream.read_exact(&mut b).await.unwrap();
            len = u16::from_be_bytes(b) as usize;
        } else if len == 127 {
            let mut b = [0u8; 8];
            stream.read_exact(&mut b).await.unwrap();
            len = u64::from_be_bytes(b) as usize;
        }
        let mut mask = [0u8; 4];
        if masked {
            stream.read_exact(&mut mask).await.unwrap();
        }
        let mut payload = vec![0u8; len];
        stream.read_exact(&mut payload).await.unwrap();
        if masked {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= mask[i & 3];
            }
        }
        String::from_utf8(payload).unwrap()
    }

    async fn write_ws_server_text(stream: &mut TcpStream, text: &str) {
        let bytes = text.as_bytes();
        let mut frame = Vec::with_capacity(10 + bytes.len());
        frame.push(0x81);
        if bytes.len() < 126 {
            frame.push(bytes.len() as u8);
        } else {
            frame.push(126);
            frame.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
        }
        frame.extend_from_slice(bytes);
        stream.write_all(&frame).await.unwrap();
        stream.flush().await.unwrap();
    }

    #[tokio::test]
    async fn cdp_bridge_attaches_injects_and_replies_to_binding_call() {
        let listener = TcpListener::bind(format!("{LOOPBACK_HOST}:0")).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel::<String>();

        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.contains("GET /devtools/browser/mock HTTP/1.1"));
            let resp = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: mock\r\n\r\n";
            sock.write_all(resp.as_bytes()).await.unwrap();

            // Expect Target.getTargets
            let m1: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
            assert_eq!(m1["method"], "Target.getTargets");
            let mock_tab_url = format!("https://{AISTUDIO_HOST}/prompts/123");
            write_ws_server_text(
                &mut sock,
                &json!({
                    "id": m1["id"],
                    "result": {
                        "targetInfos": [{
                            "targetId": "T1",
                            "type": "page",
                            "title": "My AI Studio Chat",
                            "url": mock_tab_url
                        }]
                    }
                })
                .to_string(),
            )
            .await;

            // Expect Target.attachToTarget
            let m2: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
            assert_eq!(m2["method"], "Target.attachToTarget");
            write_ws_server_text(
                &mut sock,
                &json!({ "id": m2["id"], "result": { "sessionId": "S-MOCK" } }).to_string(),
            )
            .await;

            // Read 5 setup commands (Page.enable, Runtime.enable, Runtime.addBinding, addScript, evaluate)
            let mut saw_binding = false;
            let mut saw_inject = false;
            for _ in 0..5 {
                let m: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
                if m["method"] == "Runtime.addBinding" && m["params"]["name"] == "__reboundCdpCall" {
                    saw_binding = true;
                }
                if m["method"] == "Runtime.evaluate"
                    && m["params"]["expression"]
                        .as_str()
                        .unwrap_or("")
                        .contains("ReboundProtocol")
                {
                    saw_inject = true;
                }
            }
            assert!(saw_binding && saw_inject);

            // Simulate page invoking __reboundCdpCall with GET_STATE
            write_ws_server_text(
                &mut sock,
                &json!({
                    "method": "Runtime.bindingCalled",
                    "sessionId": "S-MOCK",
                    "params": {
                        "name": "__reboundCdpCall",
                        "payload": json!({ "id": "cdp_1", "msg": { "type": "GET_STATE" } }).to_string()
                    }
                })
                .to_string(),
            )
            .await;

            // Expect Runtime.evaluate calling window.__reboundCdpReply("cdp_1", ...)
            let reply_cmd: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
            let expr = reply_cmd["params"]["expression"].as_str().unwrap_or("").to_string();
            let _ = reply_tx.send(expr);
        });

        let mgr = AiStudioManager::default();
        let st = mgr
            .start_with_endpoint(
                CdpEndpoint {
                    browser: "MockChrome".to_string(),
                    port,
                    ws_path: "/devtools/browser/mock".to_string(),
                    source: "test".to_string(),
                    pid: None,
                    profiles: Vec::new(),
                    window_titles: Vec::new(),
                },
                false,
                false,
                false,
                "auto".to_string(),
                None,
            )
            .await
            .unwrap();
        assert_eq!(st["connected"], true);
        assert_eq!(st["tabTitle"], "My AI Studio Chat");
        assert_eq!(st["attachedTabs"], 1);

        let reply_expr = tokio::time::timeout(Duration::from_secs(3), reply_rx)
            .await
            .unwrap()
            .unwrap();
        assert!(reply_expr.contains("__reboundCdpReply(\"cdp_1\""));
        assert!(reply_expr.contains("\"transport\":\"cdp\""));
        mgr.disconnect();
    }

    #[test]
    fn browser_endpoint_matching_supports_names_and_ports() {
        let ep_chrome = CdpEndpoint {
            browser: "Chrome".to_string(),
            port: 9224,
            ws_path: "/devtools/browser/1".to_string(),
            source: "DevToolsActivePort".to_string(),
            pid: Some(18628),
            profiles: Vec::new(),
            window_titles: Vec::new(),
        };
        let ep_brave = CdpEndpoint {
            browser: "Brave".to_string(),
            port: 9225,
            ws_path: "/devtools/browser/2".to_string(),
            source: "DevToolsActivePort".to_string(),
            pid: Some(22000),
            profiles: Vec::new(),
            window_titles: Vec::new(),
        };
        assert!(endpoint_matches_browser(&ep_chrome, "auto"));
        assert!(endpoint_matches_browser(&ep_chrome, "chrome"));
        assert!(!endpoint_matches_browser(&ep_chrome, "brave"));
        assert!(endpoint_matches_browser(&ep_brave, "brave"));
        assert!(endpoint_matches_browser(&ep_chrome, "port:9224"));
        assert!(!endpoint_matches_browser(&ep_brave, "port:9224"));
    }

    #[test]
    fn non_browser_embedded_targets_are_filtered_out() {
        let ts_targets = vec![json!({
            "type": "page",
            "title": "TeamSpeak Client UI",
            "url": "tsui://default/index.html#/connection8/channel1"
        })];
        assert!(!is_likely_web_browser_targets(&ts_targets));

        let chrome_targets = vec![json!({
            "type": "page",
            "title": "Google AI Studio",
            "url": "https://aistudio.google.com/prompts/new_chat"
        })];
        assert!(is_likely_web_browser_targets(&chrome_targets));

        let empty_targets: Vec<Value> = vec![];
        assert!(is_likely_web_browser_targets(&empty_targets));
    }

    #[tokio::test]
    async fn cdp_bridge_persistent_attaches_second_tab_dynamically() {
        let listener = TcpListener::bind(format!("{LOOPBACK_HOST}:0")).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tab2_reply_tx, tab2_reply_rx) = tokio::sync::oneshot::channel::<(String, String)>();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();

        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await.unwrap();
            let resp = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: mock\r\n\r\n";
            sock.write_all(resp.as_bytes()).await.unwrap();

            // 1. Target.getTargets -> 1 initial tab
            let m1: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
            assert_eq!(m1["method"], "Target.getTargets");
            let tab1_url = format!("https://{AISTUDIO_HOST}/prompts/chat1");
            write_ws_server_text(
                &mut sock,
                &json!({
                    "id": m1["id"],
                    "result": {
                        "targetInfos": [{
                            "targetId": "T1",
                            "type": "page",
                            "title": "Chat 1",
                            "url": tab1_url
                        }]
                    }
                })
                .to_string(),
            )
            .await;

            // 2. Attach to T1
            let m2: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
            assert_eq!(m2["method"], "Target.attachToTarget");
            write_ws_server_text(
                &mut sock,
                &json!({ "id": m2["id"], "result": { "sessionId": "S-TAB-1" } }).to_string(),
            )
            .await;

            // 3. Read 5 setup commands + Target.setDiscoverTargets
            let mut saw_discover = false;
            for _ in 0..6 {
                let m: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
                if m["method"] == "Target.setDiscoverTargets" && m["params"]["discover"] == true {
                    saw_discover = true;
                }
            }
            assert!(saw_discover);

            // 4. Emit Target.targetInfoChanged for a newly navigated 2nd AI Studio tab
            let tab2_url = format!("https://{AISTUDIO_HOST}/prompts/chat2");
            write_ws_server_text(
                &mut sock,
                &json!({
                    "method": "Target.targetInfoChanged",
                    "params": {
                        "targetInfo": {
                            "targetId": "T2",
                            "type": "page",
                            "title": "Chat 2",
                            "url": tab2_url
                        }
                    }
                })
                .to_string(),
            )
            .await;

            // 5. Expect Target.attachToTarget for T2
            let m_att2: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
            assert_eq!(m_att2["method"], "Target.attachToTarget");
            assert_eq!(m_att2["params"]["targetId"], "T2");
            write_ws_server_text(
                &mut sock,
                &json!({ "id": m_att2["id"], "result": { "sessionId": "S-TAB-2" } }).to_string(),
            )
            .await;

            // 6. Expect 5 setup commands targeting S-TAB-2
            let mut saw_tab2_inject = false;
            for _ in 0..5 {
                let m: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
                assert_eq!(m["sessionId"], "S-TAB-2");
                if m["method"] == "Page.addScriptToEvaluateOnNewDocument" {
                    saw_tab2_inject = true;
                }
            }
            assert!(saw_tab2_inject);

            // 7. Invoke __reboundCdpCall on S-TAB-2 and verify reply routes to S-TAB-2
            write_ws_server_text(
                &mut sock,
                &json!({
                    "method": "Runtime.bindingCalled",
                    "sessionId": "S-TAB-2",
                    "params": {
                        "name": "__reboundCdpCall",
                        "payload": json!({ "id": "cdp_tab2", "msg": { "type": "GET_STATE" } }).to_string()
                    }
                })
                .to_string(),
            )
            .await;
            let reply_cmd: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
            let sid = reply_cmd["sessionId"].as_str().unwrap_or("").to_string();
            let expr = reply_cmd["params"]["expression"].as_str().unwrap_or("").to_string();
            let _ = tab2_reply_tx.send((sid, expr));
            let _ = done_rx.await;
        });

        let mgr = AiStudioManager::default();
        let st = mgr
            .start_with_endpoint(
                CdpEndpoint {
                    browser: "MockChrome".to_string(),
                    port,
                    ws_path: "/devtools/browser/mock".to_string(),
                    source: "test".to_string(),
                    pid: None,
                    profiles: Vec::new(),
                    window_titles: Vec::new(),
                },
                false,
                true,
                false,
                "auto".to_string(),
                None,
            )
            .await
            .unwrap();
        assert_eq!(st["connected"], true);

        let (sid, expr) = tokio::time::timeout(Duration::from_secs(3), tab2_reply_rx)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(sid, "S-TAB-2");
        assert!(expr.contains("__reboundCdpReply(\"cdp_tab2\""));

        let st2 = mgr.status_json().await;
        assert_eq!(st2["attachedTabs"], 2);
        assert_eq!(st2["tabTitle"], "Chat 2");
        let _ = done_tx.send(());
        mgr.disconnect();
    }

    #[test]
    fn windows_cdp_approver_script_targets_specific_browser_and_unique_dialog() {
        let s_chrome = build_windows_cdp_approver_script("chrome");
        assert!(s_chrome.contains("^chrome$"));
        assert!(s_chrome.contains("Turn off in settings"));
        assert!(s_chrome.contains("InvokePattern"));
        assert!(s_chrome.contains("Autoriser"));
        let s_auto = build_windows_cdp_approver_script("auto");
        assert!(s_auto.contains("^(chrome|brave|msedge|vivaldi|chromium)$"));
    }

    #[test]
    fn parses_open_browser_windows_and_enriches_cdp_endpoints() {
        let mut eps = vec![CdpEndpoint {
            browser: "Chrome".to_string(),
            port: 9224,
            ws_path: "/devtools/browser/1".to_string(),
            source: "DevToolsActivePort".to_string(),
            pid: Some(18628),
            profiles: Vec::new(),
            window_titles: Vec::new(),
        }];
        let sample = concat!(
            "18549292\t18628\tchrome\tBig Nan (Nan)\tCible Chrome - Google Chrome\n",
            "31723580\t18628\tchrome\tTrois (Agent IA)\tGoogle AI Studio - Google Chrome\n",
            "199160\t18628\tchrome\tIlker\tPipeline Sheets - Google Chrome\n"
        );
        let wins = parse_windows_browser_probe_output(sample, &eps);
        assert_eq!(wins.len(), 3);
        assert_eq!(wins[0].profile, "Big Nan (Nan)");
        assert_eq!(wins[0].title, "Cible Chrome");
        assert_eq!(wins[0].cdp_port, Some(9224));
        assert_eq!(wins[1].profile, "Trois (Agent IA)");
        assert_eq!(wins[2].profile, "Ilker");

        enrich_endpoints_with_windows(&mut eps, &wins);
        assert_eq!(eps[0].profiles, vec!["Big Nan (Nan)", "Trois (Agent IA)", "Ilker"]);
        assert_eq!(eps[0].window_titles.len(), 3);

        let focus_script = build_windows_focus_browser_script(Some(18549292), None, "chrome");
        assert!(focus_script.contains("18549292"));
        assert!(focus_script.contains("SetForegroundWindow"));
    }
}
