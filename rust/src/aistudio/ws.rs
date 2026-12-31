use super::*;

// ---- Minimal Loopback RFC 6455 WebSocket Client (zero extra crates) ----

pub(crate) fn base64_encode(bytes: &[u8]) -> String {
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

pub(super) fn encode_ws_client_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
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

pub(crate) struct WsWriter {
    tx: OwnedWriteHalf,
}

impl WsWriter {
    pub(crate) async fn send_text(&mut self, text: &str) -> Result<()> {
        let frame = encode_ws_client_frame(0x1, text.as_bytes());
        self.tx.write_all(&frame).await?;
        self.tx.flush().await?;
        Ok(())
    }

    pub(crate) async fn send_pong(&mut self, payload: &[u8]) -> Result<()> {
        let frame = encode_ws_client_frame(0xA, payload);
        self.tx.write_all(&frame).await?;
        self.tx.flush().await?;
        Ok(())
    }

    pub(crate) async fn send_close(&mut self) -> Result<()> {
        let frame = encode_ws_client_frame(0x8, &[]);
        let _ = self.tx.write_all(&frame).await;
        let _ = self.tx.flush().await;
        Ok(())
    }
}

pub(crate) struct WsReader {
    rx: OwnedReadHalf,
    buf: Vec<u8>,
    pos: usize,
    frag_buf: Vec<u8>,
    in_frag: bool,
    goodbye: bool,
}

pub(crate) enum WsEvent {
    Text(String),
    Ping(Vec<u8>),
    Closed,
}

/// Both ends of an open WebSocket; `leftover` came right behind the handshake.
pub(super) fn ws_pair(stream: TcpStream, leftover: Vec<u8>) -> (WsReader, WsWriter) {
    let (rx, tx) = stream.into_split();
    let rx = WsReader { rx, buf: leftover, pos: 0, frag_buf: Vec::new(), in_frag: false, goodbye: false };
    (rx, WsWriter { tx })
}

impl WsReader {
    /// True when the other end closed on purpose (close frame), false when it just vanished.
    pub(super) fn said_goodbye(&self) -> bool {
        self.goodbye
    }

    /// Buffers at least `n` unread bytes and returns them without consuming them.
    async fn fill(&mut self, n: usize) -> Result<&[u8]> {
        while self.buf.len() - self.pos < n {
            if self.pos == self.buf.len() || self.pos >= 65_536 {
                self.buf.drain(..self.pos);
                self.pos = 0;
            }
            let mut tmp = vec![0u8; 32_768];
            let got = self.rx.read(&mut tmp).await?;
            if got == 0 {
                bail!("WebSocket EOF");
            }
            self.buf.extend_from_slice(&tmp[..got]);
        }
        Ok(&self.buf[self.pos..])
    }

    /// Cancel-safe (callers race it in `select!`): nothing is consumed before the whole frame is here.
    async fn read_frame(&mut self) -> Result<(bool, u8, Vec<u8>)> {
        let h = self.fill(2).await?;
        let fin = (h[0] & 0x80) != 0;
        let opcode = h[0] & 0x0f;
        let masked = (h[1] & 0x80) != 0;
        let len_code = h[1] & 0x7f;
        let mut head = 2;
        let payload_len: usize = if len_code < 126 {
            len_code as usize
        } else if len_code == 126 {
            let b = self.fill(4).await?;
            head = 4;
            u16::from_be_bytes([b[2], b[3]]) as usize
        } else {
            let b = self.fill(10).await?;
            head = 10;
            let v = u64::from_be_bytes([b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9]]);
            if v > 72 * 1024 * 1024 {
                bail!("WebSocket frame too large: {v}");
            }
            v as usize
        };
        let mask_len = if masked { 4 } else { 0 };
        let total = head + mask_len + payload_len;
        let frame = self.fill(total).await?;
        let mut payload = frame[head + mask_len..total].to_vec();
        if masked {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= frame[head + (i & 3)];
            }
        }
        self.pos += total;
        if self.pos == self.buf.len() {
            self.buf.clear();
            self.pos = 0;
        }
        Ok((fin, opcode, payload))
    }

    pub(crate) async fn next_event(&mut self) -> Result<WsEvent> {
        loop {
            let (fin, opcode, payload) = match self.read_frame().await {
                Ok(f) => f,
                Err(_) => {
                    self.frag_buf.clear();
                    self.in_frag = false;
                    return Ok(WsEvent::Closed);
                }
            };
            match opcode {
                0x8 => {
                    self.goodbye = true;
                    self.frag_buf.clear();
                    self.in_frag = false;
                    return Ok(WsEvent::Closed);
                }
                // RFC 6455 §5.4: control frames (Ping/Pong) may be injected in the middle of a fragmented message.
                0x9 => return Ok(WsEvent::Ping(payload)),
                0xA => continue,
                0x1 | 0x2 => {
                    if fin {
                        self.frag_buf.clear();
                        self.in_frag = false;
                        let s = String::from_utf8_lossy(&payload).into_owned();
                        return Ok(WsEvent::Text(s));
                    }
                    self.frag_buf.clear();
                    self.frag_buf.extend_from_slice(&payload);
                    self.in_frag = true;
                }
                0x0 => {
                    if self.in_frag {
                        if self.frag_buf.len().saturating_add(payload.len()) > 72 * 1024 * 1024 {
                            self.frag_buf.clear();
                            self.in_frag = false;
                            return Ok(WsEvent::Closed);
                        }
                        self.frag_buf.extend_from_slice(&payload);
                        if fin {
                            let bytes = std::mem::take(&mut self.frag_buf);
                            self.in_frag = false;
                            let s = String::from_utf8_lossy(&bytes).into_owned();
                            return Ok(WsEvent::Text(s));
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

pub(crate) async fn connect_loopback_ws(port: u16, ws_path: &str) -> Result<(WsReader, WsWriter)> {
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
    Ok(ws_pair(stream, header_buf[header_end..].to_vec()))
}

// ---- Single-Owner CDP Client (UI-owned proxy reuse + process-local pooled WS) ----

struct PooledDirectCdp {
    rx: WsReader,
    tx: WsWriter,
    next_id: u64,
    queued_events: std::collections::VecDeque<Value>,
}

fn shared_cdp_pool() -> &'static tokio::sync::Mutex<HashMap<(u16, String), PooledDirectCdp>> {
    static POOL: std::sync::OnceLock<tokio::sync::Mutex<HashMap<(u16, String), PooledDirectCdp>>> =
        std::sync::OnceLock::new();
    POOL.get_or_init(|| tokio::sync::Mutex::new(HashMap::new()))
}

fn prompted_cdp_cooldown() -> &'static std::sync::Mutex<HashMap<(u16, String), Instant>> {
    static COOL: std::sync::OnceLock<std::sync::Mutex<HashMap<(u16, String), Instant>>> =
        std::sync::OnceLock::new();
    COOL.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

pub(crate) fn should_refuse_direct_prompted_cdp_when_ui_live(
    ep_source: &str,
    ui_live: bool,
    ui_connected_port: bool,
) -> bool {
    ep_source == "DevToolsActivePort" && ui_live && !ui_connected_port
}

/// Hard safety gate: `rebound-mcp serve` must NEVER open a direct prompted `DevToolsActivePort`
/// WebSocket (even during a UI restart when `ui_live` transiently drops to false), unless the
/// operator explicitly sets `REBOUND_ALLOW_DIRECT_DEVTOOLS_CDP=1`.
pub(crate) fn should_refuse_direct_prompted_cdp(
    ep_source: &str,
    ui_connected_port: bool,
    allow_direct_env: bool,
) -> bool {
    ep_source == "DevToolsActivePort" && !ui_connected_port && !allow_direct_env
}

pub(crate) fn load_live_ui_proxy_target() -> Option<(u16, String)> {
    let raw = std::fs::read_to_string(crate::config::ui_server_file()).ok()?;
    let v: Value = serde_json::from_str(&raw).ok()?;
    let pid = v.get("pid").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    let port = v.get("port").and_then(|x| x.as_u64()).unwrap_or(0) as u16;
    let token = v.get("token").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    if pid == 0 || port == 0 || token.is_empty() || !crate::platform::is_process_alive(pid) {
        return None;
    }
    Some((port, token))
}

/// Probes live browser extension clients connected to `rebound-mcp ui` over real-time SSE.
pub(crate) async fn probe_ui_ext_clients() -> Option<Vec<Value>> {
    let (ui_port, token) = load_live_ui_proxy_target()?;
    let http = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_millis(500))
        .timeout(Duration::from_millis(1500))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    let url = loopback_url(ui_port, "/api/aistudio/ext-command");
    let resp = http
        .post(&url)
        .header("X-Token", &token)
        .json(&json!({ "probeOnly": true }))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val: Value = resp.json().await.ok()?;
    if val.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return None;
    }
    let clients = val
        .get("clients")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let live: Vec<Value> = clients
        .into_iter()
        .filter(|c| c.get("streamConnected").and_then(|v| v.as_bool()) == Some(true))
        .collect();
    if live.is_empty() {
        None
    } else {
        Some(live)
    }
}

fn unknown_outcome() -> anyhow::Error {
    UnknownOutcome("State unknown: the answer of the browser extension was lost. Check the tab before trying again.".to_string()).into()
}

/// Sends a real-time typed command to a connected browser extension client via `rebound-mcp ui`
/// (`/api/aistudio/ext-command`) and awaits the extension's reply — zero CDP, zero approval modals.
pub(crate) async fn send_ui_ext_command(
    target: Option<&str>,
    cmd: Value,
    timeout: Duration,
) -> Result<Value> {
    let Some((ui_port, token)) = load_live_ui_proxy_target() else {
        bail!("rebound-mcp UI is not running.");
    };
    let http = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_millis(600))
        .timeout(timeout + Duration::from_secs(2))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    let url = loopback_url(ui_port, "/api/aistudio/ext-command");
    let resp = http
        .post(&url)
        .header("X-Token", &token)
        .json(&json!({
            "target": target,
            "command": cmd,
            "timeoutMs": timeout.as_millis().clamp(500, 30_000) as u64,
        }))
        .send()
        .await
        .map_err(|e| {
            if e.is_connect() {
                anyhow!("rebound-mcp UI could not be reached: nothing was done.")
            } else {
                unknown_outcome()
            }
        })?;
    let val: Value = resp.json().await.map_err(|_| unknown_outcome())?;
    if val.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        let err = val
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown extension bridge error");
        if err.starts_with("State unknown") {
            return Err(UnknownOutcome(err.to_string()).into());
        }
        bail!("{err}");
    }
    Ok(val.get("result").cloned().unwrap_or_else(|| json!({})))
}

/// Reusable CDP command client shared by `browser_upload` and `web_agent_sessions`.
/// Priority order:
/// 1. Reuse the single CDP WebSocket already owned by `rebound-mcp ui` via loopback HTTP proxy
///    (`/api/aistudio/cdp-command`) — ZERO extra WebSocket handshakes and ZERO extra Chrome/Brave
///    "Allow remote debugging?" approval prompts.
/// 2. Reuse a process-local pooled WebSocket for `(port, ws_path)` so consecutive tool calls
///    in the same `rebound-mcp serve` process never re-open a fresh socket.
/// 3. Open a fresh direct WebSocket (serialized via `cdp_approval_lock()` with optional auto-approver
///    on `DevToolsActivePort`). Mock endpoints (`source == "test"`) always bypass proxy & pool.
pub(crate) enum CdpSessionClient {
    UiProxy {
        ui_port: u16,
        token: String,
        cdp_port: u16,
        http: reqwest::Client,
    },
    Direct {
        pool_key: Option<(u16, String)>,
        rx: WsReader,
        tx: WsWriter,
        next_id: u64,
        queued_events: std::collections::VecDeque<Value>,
        broken: bool,
    },
}

impl CdpSessionClient {
    pub(crate) async fn connect_for_endpoint(ep: &CdpEndpoint) -> Result<Self> {
        let allow_shared = ep.source != "test";
        let mut ui_live = false;
        let mut ui_probe_failed = false;
        if allow_shared {
            if let Some((ui_port, token)) = load_live_ui_proxy_target() {
                ui_live = true;
                ui_probe_failed = true;
                let http = reqwest::Client::builder()
                    .no_proxy()
                    .connect_timeout(Duration::from_millis(600))
                    .timeout(Duration::from_secs(18))
                    .build()
                    .unwrap_or_else(|_| reqwest::Client::new());
                let probe_url = loopback_url(ui_port, "/api/aistudio/cdp-command");
                for attempt in 0..3 {
                    if let Ok(resp) = http
                        .post(&probe_url)
                        .header("X-Token", &token)
                        .timeout(Duration::from_millis(1500))
                        .json(&json!({ "probeOnly": true, "port": ep.port }))
                        .send()
                        .await
                    {
                        if resp.status().is_success() {
                            if let Ok(val) = resp.json::<Value>().await {
                                if val.get("ok").and_then(|v| v.as_bool()) == Some(true) {
                                    if val.get("connected").and_then(|v| v.as_bool()) == Some(true) {
                                        return Ok(Self::UiProxy {
                                            ui_port,
                                            token,
                                            cdp_port: ep.port,
                                            http,
                                        });
                                    }
                                    ui_probe_failed = false;
                                    break;
                                }
                            }
                        }
                    }
                    if attempt < 2 {
                        tokio::time::sleep(Duration::from_millis(150)).await;
                    }
                }
            }

            // Strict single-owner rule: whenever rebound-mcp UI is alive and does NOT proxy this
            // prompted DevToolsActivePort browser (whether unconnected OR transiently unreachable),
            // NEVER open a competing direct WebSocket from `rebound-mcp serve` (which would spam
            // Chrome/Brave with "Allow remote debugging?" modals).
            if should_refuse_direct_prompted_cdp_when_ui_live(&ep.source, ui_live, false) {
                if ui_probe_failed {
                    bail!(
                        "rebound-mcp UI proxy did not respond for '{}' on port {} (DevToolsActivePort); refusing direct WebSocket fallback to prevent remote-debugging approval prompts.",
                        ep.browser,
                        ep.port
                    );
                }
                bail!(
                    "Browser '{}' on port {} (DevToolsActivePort) is not connected in rebound-mcp UI; skipping direct WebSocket to prevent remote-debugging approval prompts.",
                    ep.browser,
                    ep.port
                );
            }
            let allow_direct_env = std::env::var("REBOUND_ALLOW_DIRECT_DEVTOOLS_CDP")
                .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
                .unwrap_or(false);
            if should_refuse_direct_prompted_cdp(&ep.source, false, allow_direct_env) {
                bail!(
                    "Refusing direct DevToolsActivePort WebSocket for '{}' on port {} to prevent remote-debugging approval prompts (connect via rebound-mcp UI or launch the browser with --remote-debugging-port).",
                    ep.browser,
                    ep.port
                );
            }

            let key = (ep.port, ep.ws_path.clone());
            if let Some(pooled) = shared_cdp_pool().lock().await.remove(&key) {
                let mut candidate = Self::Direct {
                    pool_key: Some(key.clone()),
                    rx: pooled.rx,
                    tx: pooled.tx,
                    next_id: pooled.next_id,
                    queued_events: pooled.queued_events,
                    broken: false,
                };
                if candidate
                    .send_cmd(None, "Browser.getVersion", json!({}), Duration::from_millis(400))
                    .await
                    .is_ok()
                {
                    return Ok(candidate);
                }
                // Stale/closed pooled socket: drop it and reconnect cleanly below.
            }
        }

        let (rx, tx) = if allow_shared && ep.source == "DevToolsActivePort" {
            let cool_key = (ep.port, ep.ws_path.clone());
            {
                let map = prompted_cdp_cooldown().lock().unwrap_or_else(|e| e.into_inner());
                if let Some(until) = map.get(&cool_key) {
                    if *until > Instant::now() {
                        bail!(
                            "Browser '{}' on port {} recently timed out or rejected remote debugging; waiting in cooldown to avoid repeated approval popups.",
                            ep.browser,
                            ep.port
                        );
                    }
                }
            }
            let _guard = cdp_approval_lock().lock().await;
            let auto_approve = load_aistudio_prefs().auto_approve_cdp_prompt;
            let approver = if auto_approve {
                spawn_cdp_prompt_auto_approver(&ep.browser, ep.pid)
            } else {
                None
            };
            let res = tokio::time::timeout(
                Duration::from_secs(24),
                connect_loopback_ws(ep.port, &ep.ws_path),
            )
            .await
            .unwrap_or_else(|_| Err(anyhow!("Timeout waiting for CDP WebSocket handshake on prompted DevToolsActivePort.")));
            if res.is_ok() && approver.is_some() {
                tokio::time::sleep(Duration::from_millis(120)).await;
            }
            drop(approver);
            match res {
                Ok(pair) => {
                    prompted_cdp_cooldown()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&cool_key);
                    if load_aistudio_prefs().hide_remote_debugging_banner {
                        let _ = spawn_cdp_banner_dismisser(&ep.browser, ep.pid);
                    }
                    pair
                }
                Err(e) => {
                    prompted_cdp_cooldown()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(cool_key, Instant::now() + Duration::from_secs(600));
                    return Err(e);
                }
            }
        } else {
            connect_loopback_ws(ep.port, &ep.ws_path).await?
        };

        Ok(Self::Direct {
            pool_key: if allow_shared {
                Some((ep.port, ep.ws_path.clone()))
            } else {
                None
            },
            rx,
            tx,
            next_id: 1,
            queued_events: std::collections::VecDeque::new(),
            broken: false,
        })
    }

    pub(crate) async fn send_cmd(
        &mut self,
        session_id: Option<&str>,
        method: &str,
        mut params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        if matches!(self, Self::Direct { .. }) && raises_browser(method, &params) {
            stay_in_background(method, &mut params);
            crate::focus_guard::guard_for(crate::focus_guard::Whose::AnyBrowser, Duration::from_millis(1500));
        }
        match self {
            Self::UiProxy {
                ui_port,
                token,
                cdp_port,
                http,
            } => {
                let url = loopback_url(*ui_port, "/api/aistudio/cdp-command");
                let body = json!({
                    "port": *cdp_port,
                    "sessionId": session_id,
                    "method": method,
                    "params": params,
                    "timeoutMs": timeout.as_millis().min(30_000) as u64,
                });
                let resp = http
                    .post(&url)
                    .header("X-Token", token.as_str())
                    .timeout(timeout + Duration::from_secs(2))
                    .json(&body)
                    .send()
                    .await
                    .with_context(|| format!("UI CDP proxy request failed for '{method}'"))?;
                let val: Value = resp
                    .json()
                    .await
                    .with_context(|| format!("UI CDP proxy returned invalid JSON for '{method}'"))?;
                if val.get("ok").and_then(|v| v.as_bool()) != Some(true) {
                    let err = val
                        .get("error")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown UI CDP proxy error");
                    bail!("CDP '{method}' failed: {err}");
                }
                Ok(val.get("result").cloned().unwrap_or_else(|| json!({})))
            }
            Self::Direct {
                rx,
                tx,
                next_id,
                queued_events,
                broken,
                ..
            } => {
                let id = *next_id;
                *next_id += 1;
                let mut msg = json!({
                    "id": id,
                    "method": method,
                    "params": params,
                });
                if let Some(sid) = session_id {
                    msg["sessionId"] = json!(sid);
                }
                if let Err(e) = tx.send_text(&msg.to_string()).await {
                    *broken = true;
                    return Err(e);
                }

                let deadline = Instant::now() + timeout;
                loop {
                    let rem = deadline.saturating_duration_since(Instant::now());
                    if rem.is_zero() {
                        *broken = true;
                        bail!("CDP command '{method}' timed out after {} ms", timeout.as_millis());
                    }
                    let ev = match tokio::time::timeout(rem, rx.next_event()).await {
                        Ok(Ok(ev)) => ev,
                        Ok(Err(e)) => {
                            *broken = true;
                            return Err(e);
                        }
                        Err(_) => {
                            *broken = true;
                            bail!("CDP command '{method}' timed out");
                        }
                    };
                    match ev {
                        WsEvent::Ping(p) => {
                            let _ = tx.send_pong(&p).await;
                        }
                        WsEvent::Closed => {
                            *broken = true;
                            bail!("CDP WebSocket closed while waiting for '{method}'");
                        }
                        WsEvent::Text(txt) => {
                            let Ok(v) = serde_json::from_str::<Value>(&txt) else {
                                continue;
                            };
                            if v.get("id").and_then(|x| x.as_u64()) == Some(id) {
                                if let Some(err) = v.get("error") {
                                    let emsg = err
                                        .get("message")
                                        .and_then(|m| m.as_str())
                                        .unwrap_or("unknown CDP error");
                                    bail!("CDP '{method}' failed: {emsg}");
                                }
                                return Ok(v.get("result").cloned().unwrap_or_else(|| json!({})));
                            }
                            if v.get("method").is_some() && queued_events.len() < 256 {
                                queued_events.push_back(v);
                            }
                        }
                    }
                }
            }
        }
    }

    pub(crate) async fn send_cmd_and_wait_event(
        &mut self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
        event_session_id: &str,
        event_method: &str,
        cmd_timeout: Duration,
        event_timeout: Duration,
    ) -> Result<(Value, Value)> {
        match self {
            Self::UiProxy {
                ui_port,
                token,
                cdp_port,
                http,
            } => {
                let url = loopback_url(*ui_port, "/api/aistudio/cdp-command");
                let body = json!({
                    "port": *cdp_port,
                    "sessionId": session_id,
                    "method": method,
                    "params": params,
                    "timeoutMs": cmd_timeout.as_millis().min(30_000) as u64,
                    "waitForEvent": {
                        "sessionId": event_session_id,
                        "method": event_method,
                        "timeoutMs": event_timeout.as_millis().min(30_000) as u64,
                    }
                });
                let total_timeout = cmd_timeout + event_timeout + Duration::from_secs(2);
                let resp = http
                    .post(&url)
                    .header("X-Token", token.as_str())
                    .timeout(total_timeout)
                    .json(&body)
                    .send()
                    .await
                    .with_context(|| format!("UI CDP proxy request failed for '{method}'"))?;
                let val: Value = resp
                    .json()
                    .await
                    .with_context(|| format!("UI CDP proxy returned invalid JSON for '{method}'"))?;
                if val.get("ok").and_then(|v| v.as_bool()) != Some(true) {
                    let err = val
                        .get("error")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown UI CDP proxy error");
                    bail!("{err}");
                }
                let result = val.get("result").cloned().unwrap_or_else(|| json!({}));
                let event = val
                    .get("event")
                    .cloned()
                    .filter(|e| !e.is_null())
                    .ok_or_else(|| anyhow!("Timed out waiting for CDP event '{event_method}'"))?;
                Ok((result, event))
            }
            Self::Direct { .. } => {
                let cmd_res = self.send_cmd(session_id, method, params, cmd_timeout).await?;
                let ev = self
                    .wait_for_event_direct(event_session_id, event_method, event_timeout)
                    .await?;
                Ok((cmd_res, ev))
            }
        }
    }

    async fn wait_for_event_direct(
        &mut self,
        session_id: &str,
        method: &str,
        timeout: Duration,
    ) -> Result<Value> {
        let Self::Direct {
            rx,
            tx,
            queued_events,
            broken,
            ..
        } = self
        else {
            bail!("wait_for_event_direct called on UiProxy");
        };
        if let Some(pos) = queued_events.iter().position(|v| {
            v.get("method").and_then(|m| m.as_str()) == Some(method)
                && v.get("sessionId").and_then(|s| s.as_str()) == Some(session_id)
        }) {
            return Ok(queued_events.remove(pos).unwrap());
        }

        let deadline = Instant::now() + timeout;
        loop {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                bail!(
                    "Timed out after {} ms waiting for CDP event '{method}' (no file chooser opened)",
                    timeout.as_millis()
                );
            }
            let ev = match tokio::time::timeout(rem, rx.next_event()).await {
                Ok(Ok(ev)) => ev,
                Ok(Err(e)) => {
                    *broken = true;
                    return Err(e);
                }
                Err(_) => {
                    bail!("Timed out waiting for CDP event '{method}'");
                }
            };
            match ev {
                WsEvent::Ping(p) => {
                    let _ = tx.send_pong(&p).await;
                }
                WsEvent::Closed => {
                    *broken = true;
                    bail!("CDP WebSocket closed while waiting for '{method}'");
                }
                WsEvent::Text(txt) => {
                    let Ok(v) = serde_json::from_str::<Value>(&txt) else {
                        continue;
                    };
                    if v.get("method").and_then(|m| m.as_str()) == Some(method)
                        && v.get("sessionId").and_then(|s| s.as_str()) == Some(session_id)
                    {
                        return Ok(v);
                    }
                    if v.get("method").is_some() && queued_events.len() < 256 {
                        queued_events.push_back(v);
                    }
                }
            }
        }
    }

    pub(crate) async fn eval_json(
        &mut self,
        session_id: &str,
        expr: &str,
        timeout: Duration,
    ) -> Result<Value> {
        let res = self
            .send_cmd(
                Some(session_id),
                "Runtime.evaluate",
                json!({
                    "expression": expr,
                    "returnByValue": true,
                    "awaitPromise": true
                }),
                timeout,
            )
            .await?;
        if let Some(exc) = res.get("exceptionDetails") {
            let txt = exc
                .pointer("/exception/description")
                .or_else(|| exc.get("text"))
                .and_then(|v| v.as_str())
                .unwrap_or("JS evaluation exception");
            bail!("Tab script failed: {txt}");
        }
        Ok(res
            .pointer("/result/value")
            .cloned()
            .unwrap_or_else(|| json!({})))
    }

    pub(crate) async fn close(self) {
        if let Self::Direct {
            pool_key,
            rx,
            mut tx,
            next_id,
            mut queued_events,
            broken,
        } = self
        {
            if let (Some(key), false) = (pool_key, broken) {
                queued_events.clear();
                let mut pool = shared_cdp_pool().lock().await;
                if pool.len() >= 8 {
                    pool.clear();
                }
                pool.insert(
                    key,
                    PooledDirectCdp {
                        rx,
                        tx,
                        next_id,
                        queued_events,
                    },
                );
            } else {
                let _ = tx.send_close().await;
            }
        }
    }
}
