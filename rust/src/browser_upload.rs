use std::collections::VecDeque;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use crate::aistudio::ws::{connect_loopback_ws, WsEvent, WsReader, WsWriter};
use crate::aistudio::{discover_cdp_endpoints, probe_http_cdp_port, CdpEndpoint};
use crate::config::RulesConfig;
use crate::security::resolve_browser_upload_paths;

#[derive(Debug, Clone)]
pub struct BrowserUploadOptions {
    pub paths: Vec<String>,
    pub url_contains: Option<String>,
    pub title: Option<String>,
    pub selector: Option<String>,
    pub trigger_selector: Option<String>,
    pub trigger_text: Option<String>,
    pub cdp_port: Option<u16>,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone)]
pub struct BrowserUploadResult {
    pub tab_title: String,
    pub tab_url: String,
    pub mode: String,
    pub uploaded_rel_paths: Vec<String>,
    pub cdp_port: u16,
}

#[derive(Debug, Clone)]
pub struct CdpTabInfo {
    pub target_id: String,
    pub title: String,
    pub url: String,
}

struct CdpClient {
    rx: WsReader,
    tx: WsWriter,
    next_id: u64,
    queued_events: VecDeque<Value>,
}

impl CdpClient {
    async fn connect(port: u16, ws_path: &str) -> Result<Self> {
        let (rx, tx) = connect_loopback_ws(port, ws_path).await?;
        Ok(Self {
            rx,
            tx,
            next_id: 1,
            queued_events: VecDeque::new(),
        })
    }

    async fn send_cmd(
        &mut self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let mut msg = json!({
            "id": id,
            "method": method,
            "params": params,
        });
        if let Some(sid) = session_id {
            msg["sessionId"] = json!(sid);
        }
        self.tx.send_text(&msg.to_string()).await?;

        let deadline = Instant::now() + timeout;
        loop {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                bail!("CDP command '{method}' timed out after {} ms", timeout.as_millis());
            }
            let ev = tokio::time::timeout(rem, self.rx.next_event())
                .await
                .with_context(|| format!("CDP command '{method}' timed out"))??;
            match ev {
                WsEvent::Ping(p) => {
                    let _ = self.tx.send_pong(&p).await;
                }
                WsEvent::Closed => {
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
                    if v.get("method").is_some() {
                        if self.queued_events.len() < 256 {
                            self.queued_events.push_back(v);
                        }
                    }
                }
            }
        }
    }

    async fn wait_for_event(
        &mut self,
        session_id: &str,
        method: &str,
        timeout: Duration,
    ) -> Result<Value> {
        if let Some(pos) = self.queued_events.iter().position(|v| {
            v.get("method").and_then(|m| m.as_str()) == Some(method)
                && v.get("sessionId").and_then(|s| s.as_str()) == Some(session_id)
        }) {
            return Ok(self.queued_events.remove(pos).unwrap());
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
            let ev = tokio::time::timeout(rem, self.rx.next_event())
                .await
                .with_context(|| format!("Timed out waiting for CDP event '{method}'"))??;
            match ev {
                WsEvent::Ping(p) => {
                    let _ = self.tx.send_pong(&p).await;
                }
                WsEvent::Closed => {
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
                    if v.get("method").is_some() && self.queued_events.len() < 256 {
                        self.queued_events.push_back(v);
                    }
                }
            }
        }
    }

    async fn close(mut self) {
        let _ = self.tx.send_close().await;
    }
}

pub fn parse_browser_upload_options(args: &Value) -> Result<BrowserUploadOptions> {
    let mut paths: Vec<String> = Vec::new();
    if let Some(arr) = args.get("paths").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(s) = item.as_str() {
                let t = s.trim();
                if !t.is_empty() {
                    paths.push(t.to_string());
                }
            }
        }
    } else if let Some(single) = args.get("path").and_then(|v| v.as_str()) {
        let t = single.trim();
        if !t.is_empty() {
            paths.push(t.to_string());
        }
    }
    if paths.is_empty() {
        bail!("Missing 'paths': provide at least one project-relative file path to upload");
    }

    let opt_str = |k: &str| -> Option<String> {
        args.get(k)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
    };

    let cdp_port = args
        .get("cdp_port")
        .and_then(|v| v.as_u64())
        .and_then(|p| u16::try_from(p).ok())
        .filter(|&p| p > 0);

    let timeout_ms = args
        .get("timeout_ms")
        .and_then(|v| v.as_u64())
        .unwrap_or(5000)
        .clamp(500, 12_000);

    Ok(BrowserUploadOptions {
        paths,
        url_contains: opt_str("url_contains"),
        title: opt_str("title"),
        selector: opt_str("selector"),
        trigger_selector: opt_str("trigger_selector"),
        trigger_text: opt_str("trigger_text"),
        cdp_port,
        timeout_ms,
    })
}

pub fn select_matching_tab<'a>(
    tabs: &'a [CdpTabInfo],
    url_contains: Option<&str>,
    title: Option<&str>,
) -> Result<&'a CdpTabInfo> {
    let url_q = url_contains.map(|s| s.to_ascii_lowercase());
    let title_q = title.map(|s| s.to_ascii_lowercase());

    let is_internal = |u: &str| -> bool {
        let low = u.to_ascii_lowercase();
        low.starts_with("devtools://")
            || low.starts_with("chrome-extension://")
            || low.starts_with("chrome://")
            || low.starts_with("edge://")
            || low.starts_with("brave://")
            || low == "about:blank"
    };

    let mut matches: Vec<&CdpTabInfo> = tabs
        .iter()
        .filter(|t| {
            if url_q.is_none() && title_q.is_none() && is_internal(&t.url) {
                return false;
            }
            if let Some(ref uq) = url_q {
                if !t.url.to_ascii_lowercase().contains(uq) {
                    return false;
                }
            }
            if let Some(ref tq) = title_q {
                if !t.title.to_ascii_lowercase().contains(tq) {
                    return false;
                }
            }
            true
        })
        .collect();

    if matches.is_empty() {
        let listed: Vec<String> = tabs
            .iter()
            .take(10)
            .map(|t| format!("  - \"{}\" ({})", t.title, t.url))
            .collect();
        let avail = if listed.is_empty() {
            "  (no open page tabs)".to_string()
        } else {
            listed.join("\n")
        };
        bail!(
            "No browser tab matched url_contains={:?} title={:?}. Open tabs:\n{avail}",
            url_contains.unwrap_or(""),
            title.unwrap_or("")
        );
    }

    if url_q.is_none() && title_q.is_none() && matches.len() > 1 {
        let listed: Vec<String> = matches
            .iter()
            .take(10)
            .map(|t| format!("  - \"{}\" ({})", t.title, t.url))
            .collect();
        bail!(
            "Multiple browser tabs are open ({}); specify 'url_contains' or 'title' to target the right tab:\n{}",
            matches.len(),
            listed.join("\n")
        );
    }

    Ok(matches.remove(0))
}

fn build_deep_query_helper_js() -> &'static str {
    r#"
function __reboundDeepQuery(selector) {
  function searchRoot(root) {
    if (!root) return null;
    try {
      const direct = root.querySelector(selector);
      if (direct) return direct;
    } catch (e) {}
    const all = root.querySelectorAll ? root.querySelectorAll('*') : [];
    for (const el of all) {
      if (el.shadowRoot) {
        const hit = searchRoot(el.shadowRoot);
        if (hit) return hit;
      }
      if (el.tagName === 'IFRAME') {
        try {
          if (el.contentDocument) {
            const hit = searchRoot(el.contentDocument);
            if (hit) return hit;
          }
        } catch (e) {}
      }
    }
    return null;
  }
  return searchRoot(document);
}
function __reboundDeepFindByText(needle) {
  const q = String(needle || '').trim().toLowerCase();
  if (!q) return null;
  function searchRoot(root) {
    if (!root) return null;
    const candidates = root.querySelectorAll
      ? root.querySelectorAll('button, [role="button"], label, a, input[type="button"], input[type="submit"], [tabindex]')
      : [];
    for (const el of candidates) {
      const txt = (el.innerText || el.textContent || '').trim().toLowerCase();
      const aria = (el.getAttribute && (el.getAttribute('aria-label') || el.getAttribute('title') || '') || '').trim().toLowerCase();
      if ((txt && txt.includes(q)) || (aria && aria.includes(q))) {
        return el;
      }
    }
    const all = root.querySelectorAll ? root.querySelectorAll('*') : [];
    for (const el of all) {
      if (el.shadowRoot) {
        const hit = searchRoot(el.shadowRoot);
        if (hit) return hit;
      }
      if (el.tagName === 'IFRAME') {
        try {
          if (el.contentDocument) {
            const hit = searchRoot(el.contentDocument);
            if (hit) return hit;
          }
        } catch (e) {}
      }
    }
    return null;
  }
  return searchRoot(document);
}
"#
}

async fn resolve_cdp_endpoints(explicit_port: Option<u16>) -> Result<Vec<CdpEndpoint>> {
    if let Some(port) = explicit_port {
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_millis(800))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        if let Some(ep) = probe_http_cdp_port(&client, port, "Explicit CDP").await {
            return Ok(vec![ep]);
        }
        // Fallback: check if DevToolsActivePort matches this explicit port.
        let eps: Vec<CdpEndpoint> = discover_cdp_endpoints(Some(port))
            .await
            .into_iter()
            .filter(|e| e.port == port)
            .collect();
        if !eps.is_empty() {
            return Ok(eps);
        }
        bail!("No Chromium CDP endpoint responded on 127.0.0.1:{port}");
    }

    let eps = discover_cdp_endpoints(None).await;
    if eps.is_empty() {
        bail!(
            "No Chromium CDP endpoint found. Enable chrome://inspect/#remote-debugging (or launch Chromium with --remote-debugging-port=9222) and retry."
        );
    }
    Ok(eps)
}

async fn list_page_tabs(cdp: &mut CdpClient, timeout: Duration) -> Result<Vec<CdpTabInfo>> {
    let res = cdp.send_cmd(None, "Target.getTargets", json!({}), timeout).await?;
    let mut tabs = Vec::new();
    if let Some(arr) = res.get("targetInfos").and_then(|v| v.as_array()) {
        for t in arr {
            if t.get("type").and_then(|v| v.as_str()) != Some("page") {
                continue;
            }
            let target_id = t.get("targetId").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if target_id.is_empty() {
                continue;
            }
            tabs.push(CdpTabInfo {
                target_id,
                title: t.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                url: t.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            });
        }
    }
    Ok(tabs)
}

async fn upload_via_file_chooser(
    cdp: &mut CdpClient,
    session_id: &str,
    trigger_selector: Option<&str>,
    trigger_text: Option<&str>,
    abs_files: &[String],
    timeout: Duration,
) -> Result<String> {
    let cmd_timeout = Duration::from_secs(4);
    cdp.send_cmd(
        Some(session_id),
        "Page.setInterceptFileChooserDialog",
        json!({ "enabled": true }),
        cmd_timeout,
    )
    .await
    .context("Failed to enable CDP Page.setInterceptFileChooserDialog")?;

    let helper = build_deep_query_helper_js();
    let click_expr = if let Some(sel) = trigger_selector {
        let sel_js = serde_json::to_string(sel)?;
        format!(
            "(() => {{ {helper} const el = __reboundDeepQuery({sel_js}); if (!el) return {{ found: false }}; el.click(); return {{ found: true, tag: el.tagName || '' }}; }})()"
        )
    } else if let Some(txt) = trigger_text {
        let txt_js = serde_json::to_string(txt)?;
        format!(
            "(() => {{ {helper} const el = __reboundDeepFindByText({txt_js}); if (!el) return {{ found: false }}; el.click(); return {{ found: true, tag: el.tagName || '' }}; }})()"
        )
    } else {
        let _ = cdp
            .send_cmd(
                Some(session_id),
                "Page.setInterceptFileChooserDialog",
                json!({ "enabled": false }),
                Duration::from_secs(2),
            )
            .await;
        bail!("Dynamic file chooser upload requires 'trigger_selector', 'trigger_text', or a clickable 'selector'");
    };

    let eval_res = cdp
        .send_cmd(
            Some(session_id),
            "Runtime.evaluate",
            json!({
                "expression": click_expr,
                "userGesture": true,
                "returnByValue": true,
                "awaitPromise": false,
            }),
            cmd_timeout,
        )
        .await;

    let mut outcome: Result<String> = (|| async {
        let eval_val = eval_res?;
        if let Some(exc) = eval_val.get("exceptionDetails") {
            bail!("Trigger click JS threw exception: {exc}");
        }
        let found = eval_val
            .pointer("/result/value/found")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if !found {
            bail!(
                "Trigger element not found on page (trigger_selector={:?}, trigger_text={:?})",
                trigger_selector.unwrap_or(""),
                trigger_text.unwrap_or("")
            );
        }

        let chooser_ev = cdp
            .wait_for_event(session_id, "Page.fileChooserOpened", timeout)
            .await?;
        let backend_node_id = chooser_ev
            .pointer("/params/backendNodeId")
            .and_then(|v| v.as_i64())
            .filter(|&id| id > 0)
            .context("CDP Page.fileChooserOpened did not include a valid backendNodeId")?;
        let chooser_mode = chooser_ev
            .pointer("/params/mode")
            .and_then(|v| v.as_str())
            .unwrap_or("selectSingle");
        if chooser_mode == "selectSingle" && abs_files.len() > 1 {
            bail!(
                "Target file chooser only accepts a single file (mode=selectSingle), but {} files were provided",
                abs_files.len()
            );
        }

        cdp.send_cmd(
            Some(session_id),
            "DOM.setFileInputFiles",
            json!({
                "backendNodeId": backend_node_id,
                "files": abs_files,
            }),
            cmd_timeout,
        )
        .await?;

        Ok(format!("dynamic-file-chooser ({chooser_mode})"))
    })()
    .await;

    // Always restore normal file chooser behavior before leaving the tab.
    let _ = cdp
        .send_cmd(
            Some(session_id),
            "Page.setInterceptFileChooserDialog",
            json!({ "enabled": false }),
            Duration::from_secs(2),
        )
        .await;

    if let Err(e) = &mut outcome {
        // Preserve original error without masking it.
        let _ = e;
    }
    outcome
}

async fn upload_static_input(
    cdp: &mut CdpClient,
    session_id: &str,
    object_id: &str,
    abs_files: &[String],
) -> Result<String> {
    let cmd_timeout = Duration::from_secs(4);
    let desc = cdp
        .send_cmd(
            Some(session_id),
            "DOM.describeNode",
            json!({ "objectId": object_id }),
            cmd_timeout,
        )
        .await?;
    let backend_node_id = desc
        .pointer("/node/backendNodeId")
        .and_then(|v| v.as_i64())
        .filter(|&id| id > 0)
        .context("CDP DOM.describeNode returned no backendNodeId for <input type=file>")?;

    cdp.send_cmd(
        Some(session_id),
        "DOM.setFileInputFiles",
        json!({
            "backendNodeId": backend_node_id,
            "files": abs_files,
        }),
        cmd_timeout,
    )
    .await?;

    Ok("static-input".to_string())
}

pub async fn execute_browser_upload_on_endpoint(
    ep: &CdpEndpoint,
    opts: &BrowserUploadOptions,
    resolved: &[(String, String)],
    remaining: Duration,
) -> Result<BrowserUploadResult> {
    let cmd_timeout = remaining.min(Duration::from_secs(4));
    let mut cdp = CdpClient::connect(ep.port, &ep.ws_path).await?;

    let tabs = list_page_tabs(&mut cdp, cmd_timeout).await?;
    let tab = select_matching_tab(&tabs, opts.url_contains.as_deref(), opts.title.as_deref())?.clone();

    let attach = cdp
        .send_cmd(
            None,
            "Target.attachToTarget",
            json!({ "targetId": tab.target_id, "flatten": true }),
            cmd_timeout,
        )
        .await?;
    let session_id = attach
        .get("sessionId")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .context("CDP Target.attachToTarget returned no sessionId")?
        .to_string();

    let abs_files: Vec<String> = resolved.iter().map(|(_, abs)| abs.clone()).collect();
    let rel_files: Vec<String> = resolved.iter().map(|(rel, _)| rel.clone()).collect();

    let upload_res: Result<String> = async {
        cdp.send_cmd(Some(&session_id), "DOM.enable", json!({}), cmd_timeout)
            .await?;
        cdp.send_cmd(Some(&session_id), "Page.enable", json!({}), cmd_timeout)
            .await?;

        let wait_timeout = Duration::from_millis(opts.timeout_ms).min(remaining);

        // Explicit dynamic trigger mode (e.g. Google Colab, Google Drive, React/Angular dropzones)
        if opts.trigger_selector.is_some() || opts.trigger_text.is_some() {
            return upload_via_file_chooser(
                &mut cdp,
                &session_id,
                opts.trigger_selector.as_deref(),
                opts.trigger_text.as_deref(),
                &abs_files,
                wait_timeout,
            )
            .await;
        }

        // Inspect target element (either explicit `selector` or default `input[type="file"]`)
        let target_selector = opts.selector.as_deref().unwrap_or("input[type=\"file\"]");
        let sel_js = serde_json::to_string(target_selector)?;
        let helper = build_deep_query_helper_js();

        let inspect_expr = format!(
            "(() => {{ {helper} const el = __reboundDeepQuery({sel_js}); if (!el) return {{ found: false }}; const tag = (el.tagName || '').toLowerCase(); const typ = (el.getAttribute && el.getAttribute('type') || '').toLowerCase(); return {{ found: true, isFileInput: tag === 'input' && typ === 'file', tag, typ }}; }})()"
        );
        let inspect = cdp
            .send_cmd(
                Some(&session_id),
                "Runtime.evaluate",
                json!({ "expression": inspect_expr, "returnByValue": true }),
                cmd_timeout,
            )
            .await?;

        let found = inspect
            .pointer("/result/value/found")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let is_file_input = inspect
            .pointer("/result/value/isFileInput")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        if !found {
            if opts.selector.is_some() {
                bail!("No element matched selector '{target_selector}' on tab \"{}\"", tab.title);
            }
            bail!(
                "No static <input type=\"file\"> found on tab \"{}\" ({}). For dynamic upload buttons (like Google Colab or Drive), pass 'trigger_selector' or 'trigger_text' to intercept the file chooser in the background.",
                tab.title,
                tab.url
            );
        }

        if !is_file_input {
            // Caller passed a clickable element in `selector`: seamlessly use dynamic file chooser interception.
            return upload_via_file_chooser(
                &mut cdp,
                &session_id,
                Some(target_selector),
                None,
                &abs_files,
                wait_timeout,
            )
            .await;
        }

        // Static <input type="file"> -> resolve RemoteObject -> backendNodeId -> DOM.setFileInputFiles
        let find_obj_expr = format!("(() => {{ {helper} return __reboundDeepQuery({sel_js}); }})()");
        let obj_res = cdp
            .send_cmd(
                Some(&session_id),
                "Runtime.evaluate",
                json!({ "expression": find_obj_expr, "returnByValue": false }),
                cmd_timeout,
            )
            .await?;
        let object_id = obj_res
            .pointer("/result/objectId")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .context("Failed to obtain CDP objectId for <input type=file>")?;

        upload_static_input(&mut cdp, &session_id, object_id, &abs_files).await
    }
    .await;

    let _ = cdp
        .send_cmd(
            None,
            "Target.detachFromTarget",
            json!({ "sessionId": session_id }),
            Duration::from_secs(2),
        )
        .await;
    cdp.close().await;

    let mode = upload_res?;
    Ok(BrowserUploadResult {
        tab_title: tab.title,
        tab_url: tab.url,
        mode,
        uploaded_rel_paths: rel_files,
        cdp_port: ep.port,
    })
}

pub async fn execute_browser_upload(
    args: &Value,
    project_root: &Path,
    rules: &RulesConfig,
    skip_jail: bool,
    remaining: Duration,
) -> Result<String> {
    let opts = parse_browser_upload_options(args)?;
    // Security check BEFORE touching any browser or CDP socket.
    let resolved = resolve_browser_upload_paths(project_root, rules, &opts.paths, skip_jail)?;

    let endpoints = resolve_cdp_endpoints(opts.cdp_port).await?;
    let mut last_err: Option<anyhow::Error> = None;

    for ep in &endpoints {
        match execute_browser_upload_on_endpoint(ep, &opts, &resolved, remaining).await {
            Ok(res) => {
                return Ok(format!(
                    "Uploaded {} file(s) in background via CDP ({}, port {}) — no OS file dialog opened, user mouse & focus untouched.\nTab: \"{}\" ({})\nFiles: {}",
                    res.uploaded_rel_paths.len(),
                    res.mode,
                    res.cdp_port,
                    res.tab_title,
                    res.tab_url,
                    res.uploaded_rel_paths.join(", ")
                ));
            }
            Err(e) => {
                last_err = Some(e);
            }
        }
    }

    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("browser_upload failed on all CDP endpoints")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn sha1_ws_accept(key: &str) -> String {
        // Minimal RFC 6455 test helper (we only need a valid HTTP 101 response; client doesn't check Sec-WebSocket-Accept).
        let _ = key;
        "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=".to_string()
    }

    fn encode_server_text_frame(text: &str) -> Vec<u8> {
        let payload = text.as_bytes();
        let len = payload.len();
        let mut frame = Vec::with_capacity(10 + len);
        frame.push(0x81);
        if len < 126 {
            frame.push(len as u8);
        } else if len <= 65535 {
            frame.push(126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        frame.extend_from_slice(payload);
        frame
    }

    async fn read_client_frame(stream: &mut tokio::net::TcpStream) -> Option<String> {
        let mut h = [0u8; 2];
        stream.read_exact(&mut h).await.ok()?;
        let opcode = h[0] & 0x0f;
        if opcode == 0x8 {
            return None;
        }
        let masked = (h[1] & 0x80) != 0;
        let len_code = h[1] & 0x7f;
        let len = if len_code < 126 {
            len_code as usize
        } else if len_code == 126 {
            let mut b = [0u8; 2];
            stream.read_exact(&mut b).await.ok()?;
            u16::from_be_bytes(b) as usize
        } else {
            let mut b = [0u8; 8];
            stream.read_exact(&mut b).await.ok()?;
            u64::from_be_bytes(b) as usize
        };
        let mask = if masked {
            let mut m = [0u8; 4];
            stream.read_exact(&mut m).await.ok()?;
            Some(m)
        } else {
            None
        };
        let mut buf = vec![0u8; len];
        stream.read_exact(&mut buf).await.ok()?;
        if let Some(m) = mask {
            for (i, b) in buf.iter_mut().enumerate() {
                *b ^= m[i & 3];
            }
        }
        Some(String::from_utf8_lossy(&buf).into_owned())
    }

    async fn accept_ws(listener: &TcpListener) -> tokio::net::TcpStream {
        let (mut s, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let _ = s.read(&mut buf).await.unwrap();
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
            sha1_ws_accept("test")
        );
        s.write_all(resp.as_bytes()).await.unwrap();
        s
    }

    #[test]
    fn select_matching_tab_filters_by_url_and_title_and_rejects_ambiguous() {
        let tabs = vec![
            CdpTabInfo {
                target_id: "t1".into(),
                title: "Colab Notebook".into(),
                url: "https://colab.research.google.com/drive/abc".into(),
            },
            CdpTabInfo {
                target_id: "t2".into(),
                title: "Google Drive".into(),
                url: "https://drive.google.com/drive/my-drive".into(),
            },
        ];
        assert!(select_matching_tab(&tabs, None, None).is_err());
        let m1 = select_matching_tab(&tabs, Some("colab.research"), None).unwrap();
        assert_eq!(m1.target_id, "t1");
        let m2 = select_matching_tab(&tabs, None, Some("google drive")).unwrap();
        assert_eq!(m2.target_id, "t2");
        assert!(select_matching_tab(&tabs, Some("nonexistent"), None).is_err());
    }

    #[tokio::test]
    async fn mock_cdp_static_and_dynamic_file_chooser_upload_flow() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        // Spawn mock CDP server handling a dynamic file chooser upload (emitting Page.fileChooserOpened BEFORE Runtime.evaluate reply!)
        let server = tokio::spawn(async move {
            let mut s = accept_ws(&listener).await;
            let mut saw_intercept_on = false;
            let mut saw_intercept_off = false;
            let mut uploaded_files: Vec<String> = Vec::new();
            while let Some(txt) = read_client_frame(&mut s).await {
                let v: Value = serde_json::from_str(&txt).unwrap();
                let id = v["id"].as_u64().unwrap();
                let method = v["method"].as_str().unwrap();
                let sid = v.get("sessionId").and_then(|x| x.as_str()).unwrap_or("");
                let reply = match method {
                    "Target.getTargets" => json!({
                        "id": id,
                        "result": {
                            "targetInfos": [{
                                "targetId": "tab-colab",
                                "type": "page",
                                "title": "My Colab",
                                "url": "https://colab.research.google.com/drive/123"
                            }]
                        }
                    }),
                    "Target.attachToTarget" => json!({ "id": id, "result": { "sessionId": "S-1" } }),
                    "DOM.enable" | "Page.enable" | "Target.detachFromTarget" => {
                        json!({ "id": id, "result": {} })
                    }
                    "Page.setInterceptFileChooserDialog" => {
                        if v["params"]["enabled"].as_bool() == Some(true) {
                            saw_intercept_on = true;
                        } else {
                            saw_intercept_off = true;
                        }
                        json!({ "id": id, "result": {} })
                    }
                    "Runtime.evaluate" => {
                        // Emit Page.fileChooserOpened BEFORE replying to Runtime.evaluate to test event buffering!
                        let ev = json!({
                            "sessionId": sid,
                            "method": "Page.fileChooserOpened",
                            "params": {
                                "frameId": "F-1",
                                "mode": "selectSingle",
                                "backendNodeId": 777
                            }
                        });
                        s.write_all(&encode_server_text_frame(&ev.to_string())).await.unwrap();
                        json!({
                            "id": id,
                            "result": { "result": { "type": "object", "value": { "found": true, "tag": "BUTTON" } } }
                        })
                    }
                    "DOM.setFileInputFiles" => {
                        assert_eq!(v["params"]["backendNodeId"].as_i64(), Some(777));
                        uploaded_files = v["params"]["files"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|x| x.as_str().unwrap().to_string())
                            .collect();
                        json!({ "id": id, "result": {} })
                    }
                    other => panic!("unexpected CDP method: {other}"),
                };
                s.write_all(&encode_server_text_frame(&reply.to_string())).await.unwrap();
            }
            (saw_intercept_on, saw_intercept_off, uploaded_files)
        });

        let ep = CdpEndpoint {
            browser: "MockChrome".into(),
            port,
            ws_path: "/devtools/browser/mock".into(),
            source: "test".into(),
            pid: None,
            profiles: vec![],
            window_titles: vec![],
        };
        let opts = BrowserUploadOptions {
            paths: vec!["data/sample.csv".into()],
            url_contains: Some("colab.research".into()),
            title: None,
            selector: None,
            trigger_selector: Some("#upload-btn".into()),
            trigger_text: None,
            cdp_port: Some(port),
            timeout_ms: 3000,
        };
        let resolved = vec![("data/sample.csv".into(), "D:/proj/data/sample.csv".into())];
        let res = execute_browser_upload_on_endpoint(&ep, &opts, &resolved, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(res.tab_title, "My Colab");
        assert!(res.mode.contains("dynamic-file-chooser"));
        assert_eq!(res.uploaded_rel_paths, vec!["data/sample.csv"]);

        let (on, off, files) = server.await.unwrap();
        assert!(on && off, "file chooser interception must be enabled then disabled");
        assert_eq!(files, vec!["D:/proj/data/sample.csv"]);
    }
}
