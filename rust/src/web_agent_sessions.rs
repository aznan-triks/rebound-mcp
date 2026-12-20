use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};

use crate::aistudio::ws::{connect_loopback_ws, WsEvent, WsReader, WsWriter};
use crate::aistudio::{discover_cdp_endpoints, probe_http_cdp_port, CdpEndpoint};

pub const MAX_CONCURRENT_CHILDREN: usize = 3;
pub const MAX_SPAWN_DEPTH: u8 = 1;
pub const DEFAULT_EFFORT: &str = "high";

const HTTPS_SCHEME: &str = "https";
const GEMINI_HOST: &str = "gemini.google.com";
const CLAUDE_HOST: &str = "claude.ai";
const AISTUDIO_HOST: &str = "aistudio.google.com";
const CHATGPT_HOST: &str = "chatgpt.com";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebSurfaceKind {
    GeminiWeb,
    ClaudeWeb,
    AiStudio,
    ChatGpt,
}

impl WebSurfaceKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::GeminiWeb => "gemini_web",
            Self::ClaudeWeb => "claude_web",
            Self::AiStudio => "ai_studio",
            Self::ChatGpt => "chatgpt",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "gemini" | "gemini_web" | "gemini-web" | "gemini.google.com" => Some(Self::GeminiWeb),
            "claude" | "claude_web" | "claude-web" | "claude.ai" => Some(Self::ClaudeWeb),
            "aistudio" | "ai_studio" | "ai-studio" | "aistudio.google.com" => Some(Self::AiStudio),
            "chatgpt" | "chatgpt.com" | "openai" => Some(Self::ChatGpt),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CdpTab {
    pub target_id: String,
    pub title: String,
    pub url: String,
    pub surface: Option<WebSurfaceKind>,
}

#[derive(Debug, Clone)]
pub struct SpawnedChild {
    pub target_id: String,
    pub surface: WebSurfaceKind,
    pub url: String,
    pub model: String,
    pub effort: String,
    pub cdp_port: u16,
    pub parent_session: String,
    pub depth: u8,
    pub role: String,
    pub created_at_ms: u64,
}

#[derive(Default)]
pub struct WebSessionRegistry {
    children: HashMap<String, SpawnedChild>,
}

impl WebSessionRegistry {
    pub fn can_spawn(&self, depth: u8) -> Result<()> {
        if depth >= MAX_SPAWN_DEPTH {
            bail!(
                "Spawn depth limit reached (depth={depth}, max={MAX_SPAWN_DEPTH}): child web sessions cannot spawn grandchildren."
            );
        }
        if self.children.len() >= MAX_CONCURRENT_CHILDREN {
            let ids: Vec<String> = self.children.keys().cloned().collect();
            bail!(
                "Concurrent child web session limit reached ({}/{}). Close an existing child tab first (active: {}).",
                self.children.len(),
                MAX_CONCURRENT_CHILDREN,
                ids.join(", ")
            );
        }
        Ok(())
    }

    pub fn register(&mut self, child: SpawnedChild) {
        self.children.insert(child.target_id.clone(), child);
    }

    pub fn update_config(&mut self, target_id: &str, model: Option<&str>, effort: Option<&str>) {
        if let Some(c) = self.children.get_mut(target_id) {
            if let Some(m) = model.filter(|s| !s.trim().is_empty()) {
                c.model = m.trim().to_string();
            }
            if let Some(e) = effort.filter(|s| !s.trim().is_empty()) {
                c.effort = e.trim().to_string();
            }
        }
    }

    pub fn remove(&mut self, target_id: &str) -> Option<SpawnedChild> {
        self.children.remove(target_id)
    }

    pub fn contains(&self, target_id: &str) -> bool {
        self.children.contains_key(target_id)
    }

    pub fn prune_closed(&mut self, open_target_ids: &[String]) {
        self.children
            .retain(|tid, _| open_target_ids.iter().any(|o| o == tid));
    }

    pub fn list(&self) -> Vec<SpawnedChild> {
        let mut out: Vec<SpawnedChild> = self.children.values().cloned().collect();
        out.sort_by_key(|c| c.created_at_ms);
        out
    }
}

fn registry() -> &'static Mutex<WebSessionRegistry> {
    static REG: OnceLock<Mutex<WebSessionRegistry>> = OnceLock::new();
    REG.get_or_init(|| Mutex::new(WebSessionRegistry::default()))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn detect_surface_kind(url: &str) -> Option<WebSurfaceKind> {
    let low = url.to_ascii_lowercase();
    if low.contains(AISTUDIO_HOST) {
        Some(WebSurfaceKind::AiStudio)
    } else if low.contains(GEMINI_HOST) {
        Some(WebSurfaceKind::GeminiWeb)
    } else if low.contains(CLAUDE_HOST) {
        Some(WebSurfaceKind::ClaudeWeb)
    } else if low.contains(CHATGPT_HOST) {
        Some(WebSurfaceKind::ChatGpt)
    } else {
        None
    }
}

pub fn extract_google_account_prefix(url: &str) -> String {
    let low = url.to_ascii_lowercase();
    if let Some(idx) = low.find("/u/") {
        let after = &url[idx + 3..];
        let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            return format!("/u/{digits}");
        }
    }
    String::new()
}

pub fn normalize_effort(raw: Option<&str>) -> Result<String> {
    let eff = raw.unwrap_or(DEFAULT_EFFORT).trim().to_ascii_lowercase();
    match eff.as_str() {
        "" | "high" | "max" | "xhigh" => Ok(if eff.is_empty() {
            DEFAULT_EFFORT.to_string()
        } else {
            eff
        }),
        "medium" | "low" => Ok(eff),
        other => bail!("Invalid effort '{other}' (expected: high, max, xhigh, medium, low)"),
    }
}

pub fn is_high_effort_label(label: &str) -> bool {
    let low = label.trim().to_ascii_lowercase();
    low.contains("high")
        || low.contains("xhigh")
        || low.contains("max")
        || low.contains("extended")
        || low.contains("deep")
        || low.contains("pro")
        || low.contains("thinking")
        || low.contains("on")
        || low == "true"
}

pub fn build_new_chat_url(
    surface: WebSurfaceKind,
    account_prefix: &str,
    model: Option<&str>,
) -> String {
    let acct = if account_prefix.starts_with("/u/") {
        account_prefix.trim_end_matches('/')
    } else {
        ""
    };
    match surface {
        WebSurfaceKind::GeminiWeb => format!("{HTTPS_SCHEME}://{GEMINI_HOST}{acct}/app"),
        WebSurfaceKind::ClaudeWeb => format!("{HTTPS_SCHEME}://{CLAUDE_HOST}/new"),
        WebSurfaceKind::AiStudio => {
            let base = format!("{HTTPS_SCHEME}://{AISTUDIO_HOST}{acct}/prompts/new_chat");
            if let Some(m) = model.map(str::trim).filter(|s| !s.is_empty()) {
                let safe: String = m
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                    .collect();
                if !safe.is_empty() {
                    return format!("{base}?model={safe}");
                }
            }
            base
        }
        WebSurfaceKind::ChatGpt => format!("{HTTPS_SCHEME}://{CHATGPT_HOST}/"),
    }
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
                bail!("CDP '{method}' timed out after {} ms", timeout.as_millis());
            }
            let ev = tokio::time::timeout(rem, self.rx.next_event())
                .await
                .with_context(|| format!("CDP '{method}' timed out"))??;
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
                    if v.get("method").is_some() && self.queued_events.len() < 128 {
                        self.queued_events.push_back(v);
                    }
                }
            }
        }
    }

    async fn eval_json(
        &mut self,
        session_id: &str,
        expression: &str,
        timeout: Duration,
    ) -> Result<Value> {
        let res = self
            .send_cmd(
                Some(session_id),
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "returnByValue": true,
                    "awaitPromise": true,
                }),
                timeout,
            )
            .await?;
        if let Some(exc) = res.get("exceptionDetails") {
            let txt = exc
                .pointer("/exception/description")
                .or_else(|| exc.get("text"))
                .and_then(|v| v.as_str())
                .unwrap_or("JS evaluation error");
            bail!("Tab script failed: {txt}");
        }
        Ok(res
            .pointer("/result/value")
            .cloned()
            .unwrap_or_else(|| json!({})))
    }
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
            "No running Chromium CDP profile found. Enable chrome://inspect/#remote-debugging in the active Chrome profile (or connect rebound-mcp AI Studio bridge) and retry."
        );
    }
    Ok(eps)
}

async fn list_page_tabs(cdp: &mut CdpClient, timeout: Duration) -> Result<Vec<CdpTab>> {
    let res = cdp.send_cmd(None, "Target.getTargets", json!({}), timeout).await?;
    let mut tabs = Vec::new();
    if let Some(arr) = res.get("targetInfos").and_then(|v| v.as_array()) {
        for t in arr {
            if t.get("type").and_then(|v| v.as_str()) != Some("page") {
                continue;
            }
            let target_id = t
                .get("targetId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if target_id.is_empty() {
                continue;
            }
            let url = t
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let surface = detect_surface_kind(&url);
            tabs.push(CdpTab {
                target_id,
                title: t
                    .get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                url,
                surface,
            });
        }
    }
    Ok(tabs)
}

async fn attach_tab(cdp: &mut CdpClient, target_id: &str, timeout: Duration) -> Result<String> {
    let res = cdp
        .send_cmd(
            None,
            "Target.attachToTarget",
            json!({ "targetId": target_id, "flatten": true }),
            timeout,
        )
        .await?;
    let sid = res
        .get("sessionId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if sid.is_empty() {
        bail!("Failed to obtain CDP sessionId for target '{target_id}'");
    }
    let _ = cdp
        .send_cmd(
            Some(&sid),
            "Emulation.setFocusEmulationEnabled",
            json!({ "enabled": true }),
            Duration::from_secs(2),
        )
        .await;
    Ok(sid)
}

fn find_target_tab<'a>(
    tabs: &'a [CdpTab],
    target_id: Option<&str>,
    url_contains: Option<&str>,
    title: Option<&str>,
    surface_filter: Option<WebSurfaceKind>,
) -> Result<&'a CdpTab> {
    if let Some(tid) = target_id.filter(|s| !s.trim().is_empty()) {
        return tabs
            .iter()
            .find(|t| t.target_id == tid)
            .ok_or_else(|| anyhow!("Tab target_id '{tid}' not found in active browser profile"));
    }
    let uq = url_contains.map(|s| s.to_ascii_lowercase());
    let tq = title.map(|s| s.to_ascii_lowercase());
    let matches: Vec<&CdpTab> = tabs
        .iter()
        .filter(|t| {
            if let Some(sf) = surface_filter {
                if t.surface != Some(sf) {
                    return false;
                }
            } else if uq.is_none() && tq.is_none() && t.surface.is_none() {
                return false;
            }
            if let Some(ref u) = uq {
                if !t.url.to_ascii_lowercase().contains(u) {
                    return false;
                }
            }
            if let Some(ref tt) = tq {
                if !t.title.to_ascii_lowercase().contains(tt) {
                    return false;
                }
            }
            true
        })
        .collect();
    if let Some(first) = matches.first() {
        Ok(*first)
    } else {
        bail!("No matching web AI chat tab found in the active Chromium profile.")
    }
}

fn js_inspect_tab_script(surface: WebSurfaceKind, max_chars: usize) -> String {
    let surf = surface.as_str();
    format!(
        r#"(function() {{
  const surface = {surf:?};
  const maxChars = {max_chars};
  const norm = (s) => String(s || '').replace(/\s+/g, ' ').trim();
  const isVisible = (el) => {{
    if (!el || !el.getBoundingClientRect) return false;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return false;
    const cs = getComputedStyle(el);
    return cs.display !== 'none' && cs.visibility !== 'hidden';
  }};

  let model = '';
  let effort = '';
  let streaming = false;
  let assistantTexts = [];

  if (surface === 'gemini_web') {{
    const modelBtn = document.querySelector('[data-test-id="bard-mode-menu-button"], button[aria-label*="model" i], button[aria-label*="mode" i], .input-area-switch button');
    if (modelBtn) model = norm(modelBtn.innerText || modelBtn.getAttribute('aria-label'));
    const effortEl = document.querySelector('[data-effort], #gemini-effort-slider-pill, [aria-label*="thinking" i], [aria-label*="effort" i], [title*="effort" i]');
    if (effortEl) effort = norm(effortEl.getAttribute('data-effort') || effortEl.innerText || effortEl.getAttribute('aria-label'));
    if (!effort && /thinking|pro|deep/i.test(model)) effort = 'high';
    const stopBtn = Array.from(document.querySelectorAll('button')).find(b => isVisible(b) && /\b(stop|cancel)\b/i.test(norm(b.getAttribute('aria-label') || b.innerText)));
    streaming = Boolean(stopBtn);
    const nodes = document.querySelectorAll('model-response, message-content, [data-message-author-role="model"], .model-response-text');
    for (const n of nodes) {{
      const t = norm(n.innerText);
      if (t) assistantTexts.push(t);
    }}
  }} else if (surface === 'claude_web') {{
    const modelBtn = document.querySelector('[data-testid="model-selector-dropdown"], button[aria-label*="model" i]');
    if (modelBtn) model = norm(modelBtn.innerText || modelBtn.getAttribute('aria-label'));
    const extBtn = Array.from(document.querySelectorAll('button')).find(b => /extended|thinking|effort/i.test(norm(b.innerText || b.getAttribute('aria-label'))));
    if (extBtn) {{
      const pressed = extBtn.getAttribute('aria-pressed') || extBtn.getAttribute('data-state') || '';
      effort = norm((extBtn.innerText || extBtn.getAttribute('aria-label') || '') + ' ' + pressed);
    }}
    const stopBtn = document.querySelector('button[aria-label*="Stop" i], button[data-testid="stop-button"]');
    streaming = Boolean(stopBtn && isVisible(stopBtn));
    const nodes = document.querySelectorAll('[data-is-streaming], .font-claude-response, .font-claude-message');
    for (const n of nodes) {{
      const t = norm(n.innerText);
      if (t) assistantTexts.push(t);
    }}
  }} else if (surface === 'ai_studio') {{
    const modelBtn = document.querySelector('[data-test-id="model-selector"], .model-selector-card, button[aria-label*="model" i]');
    if (modelBtn) model = norm(modelBtn.innerText || modelBtn.getAttribute('aria-label'));
    const thinkEl = document.querySelector('[data-test-id="thinking-level-select"], [aria-label*="thinking" i]');
    if (thinkEl) effort = norm(thinkEl.innerText || thinkEl.value || thinkEl.getAttribute('aria-label'));
    const stopBtn = Array.from(document.querySelectorAll('button')).find(b => isVisible(b) && /\bstop\b/i.test(norm(b.innerText || b.getAttribute('aria-label'))));
    streaming = Boolean(stopBtn);
    const nodes = document.querySelectorAll('ms-chat-turn[data-turn-role="Model"], .model-prompt-container');
    for (const n of nodes) {{
      const t = norm(n.innerText);
      if (t) assistantTexts.push(t);
    }}
  }} else {{
    const modelBtn = document.querySelector('[data-testid="model-switcher-dropdown-button"], button[aria-label*="Model" i]');
    if (modelBtn) model = norm(modelBtn.innerText || modelBtn.getAttribute('aria-label'));
    const stopBtn = document.querySelector('[data-testid="stop-button"], button[aria-label*="Stop" i]');
    streaming = Boolean(stopBtn && isVisible(stopBtn));
    const nodes = document.querySelectorAll('[data-message-author-role="assistant"]');
    for (const n of nodes) {{
      const t = norm(n.innerText);
      if (t) assistantTexts.push(t);
    }}
  }}

  const lastReply = assistantTexts.length ? assistantTexts[assistantTexts.length - 1] : '';
  const status = document.readyState !== 'complete'
    ? 'loading'
    : streaming
      ? 'streaming'
      : assistantTexts.length > 0
        ? 'done'
        : 'idle';
  return {{
    surface,
    url: location.href,
    title: document.title,
    status,
    model,
    effort,
    messageCount: assistantTexts.length,
    lastReply: lastReply.slice(0, maxChars),
    preview: lastReply.slice(0, 280),
  }};
}})()"#
    )
}

fn js_configure_tab_script(
    surface: WebSurfaceKind,
    model: Option<&str>,
    effort: &str,
) -> String {
    let surf = surface.as_str();
    let want_model = model.unwrap_or("").trim();
    format!(
        r#"(async function() {{
  const surface = {surf:?};
  const wantModel = {want_model:?};
  const wantEffort = {effort:?};
  const sleep = (ms) => new Promise(r => setTimeout(r, ms));
  const norm = (s) => String(s || '').replace(/\s+/g, ' ').trim();
  const isVisible = (el) => {{
    if (!el || !el.getBoundingClientRect) return false;
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0 && getComputedStyle(el).display !== 'none';
  }};
  const actions = [];

  async function clickMatchingOption(needle) {{
    const q = needle.toLowerCase();
    const items = Array.from(document.querySelectorAll('[role="menuitem"], [role="menuitemradio"], [role="option"], mat-option, button, li'));
    const hit = items.find(el => isVisible(el) && norm(el.innerText || el.getAttribute('aria-label')).toLowerCase().includes(q));
    if (!hit) return false;
    hit.click();
    await sleep(250);
    return true;
  }}

  if (wantModel) {{
    let trigger = null;
    if (surface === 'gemini_web') {{
      trigger = document.querySelector('[data-test-id="bard-mode-menu-button"], button[aria-label*="model" i], button[aria-label*="mode" i], .input-area-switch button');
    }} else if (surface === 'claude_web') {{
      trigger = document.querySelector('[data-testid="model-selector-dropdown"], button[aria-label*="model" i]');
    }} else if (surface === 'ai_studio') {{
      trigger = document.querySelector('[data-test-id="model-selector"], .model-selector-card, button[aria-label*="model" i]');
    }} else {{
      trigger = document.querySelector('[data-testid="model-switcher-dropdown-button"], button[aria-label*="Model" i]');
    }}
    if (trigger && isVisible(trigger)) {{
      const cur = norm(trigger.innerText || trigger.getAttribute('aria-label'));
      if (!cur.toLowerCase().includes(wantModel.toLowerCase())) {{
        trigger.click();
        await sleep(300);
        const picked = await clickMatchingOption(wantModel);
        actions.push(picked ? 'model_selected:' + wantModel : 'model_option_not_found:' + wantModel);
      }} else {{
        actions.push('model_already_active:' + cur);
      }}
    }} else {{
      actions.push('model_selector_not_found');
    }}
  }}

  const wantHigh = /^(high|max|xhigh)$/i.test(wantEffort);
  if (surface === 'gemini_web') {{
    const sliderPill = document.querySelector('[data-effort], #gemini-effort-slider-pill, [aria-label*="effort" i], [title*="effort" i]');
    if (sliderPill && isVisible(sliderPill)) {{
      const curEff = norm(sliderPill.getAttribute('data-effort') || sliderPill.innerText);
      if (!curEff.toLowerCase().includes(wantEffort.toLowerCase())) {{
        sliderPill.click();
        await sleep(250);
        const picked = await clickMatchingOption(wantEffort) || (wantHigh && (await clickMatchingOption('high') || await clickMatchingOption('max')));
        actions.push(picked ? 'effort_selected:' + wantEffort : 'effort_control_seen:' + curEff);
      }} else {{
        actions.push('effort_already_active:' + curEff);
      }}
    }} else {{
      actions.push('effort_uses_native_mode');
    }}
  }} else if (surface === 'claude_web') {{
    const extBtn = Array.from(document.querySelectorAll('button')).find(b => isVisible(b) && /extended|thinking|effort/i.test(norm(b.innerText || b.getAttribute('aria-label'))));
    if (extBtn) {{
      const pressed = (extBtn.getAttribute('aria-pressed') || extBtn.getAttribute('data-state') || '').toLowerCase();
      const isOn = pressed === 'true' || pressed === 'on' || pressed === 'checked';
      if (wantHigh && !isOn) {{
        extBtn.click();
        await sleep(250);
        actions.push('claude_extended_thinking_enabled');
      }} else {{
        actions.push('claude_thinking_state:' + (isOn ? 'on' : pressed || 'observed'));
      }}
    }} else {{
      actions.push('claude_effort_control_not_found');
    }}
  }} else if (surface === 'ai_studio') {{
    const thinkSel = document.querySelector('[data-test-id="thinking-level-select"], [aria-label*="thinking" i]');
    if (thinkSel && isVisible(thinkSel)) {{
      thinkSel.click();
      await sleep(250);
      const picked = await clickMatchingOption(wantEffort) || (wantHigh && (await clickMatchingOption('high') || await clickMatchingOption('xhigh')));
      actions.push(picked ? 'aistudio_thinking_selected:' + wantEffort : 'aistudio_thinking_unchanged');
    }} else {{
      actions.push('aistudio_thinking_control_not_found');
    }}
  }}

  return {{ ok: true, actions }};
}})()"#
    )
}

fn js_focus_composer_script() -> &'static str {
    r#"(function() {
  const isVisible = (el) => {
    if (!el || !el.getBoundingClientRect) return false;
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0 && getComputedStyle(el).display !== 'none';
  };
  const selectors = [
    'div.ql-editor[contenteditable="true"]',
    '[data-lexical-editor="true"][contenteditable="true"]',
    'div.ProseMirror[contenteditable="true"]',
    '[role="textbox"][contenteditable="true"]',
    'textarea[aria-label*="prompt" i]',
    'textarea[placeholder]',
    'textarea'
  ];
  for (const sel of selectors) {
    const el = document.querySelector(sel);
    if (el && isVisible(el)) {
      el.focus();
      return { ok: true, selector: sel, tag: el.tagName };
    }
  }
  return { ok: false, error: 'Composer input not found or not visible' };
})()"#
}

fn js_submit_composer_script(expected_prefix: &str) -> String {
    let prefix: String = expected_prefix.chars().take(48).collect();
    format!(
        r#"(function() {{
  const expected = {prefix:?};
  const norm = (s) => String(s || '').replace(/\s+/g, ' ').trim();
  const isVisible = (el) => {{
    if (!el || !el.getBoundingClientRect) return false;
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0 && getComputedStyle(el).display !== 'none';
  }};
  const composer = document.querySelector('div.ql-editor[contenteditable="true"], [data-lexical-editor="true"][contenteditable="true"], div.ProseMirror[contenteditable="true"], [role="textbox"][contenteditable="true"], textarea');
  const curText = composer ? norm(composer.value !== undefined ? composer.value : composer.innerText) : '';
  const textConfirmed = expected ? curText.includes(norm(expected).slice(0, 24)) : curText.length > 0;
  if (!textConfirmed) {{
    return {{ ok: false, textConfirmed: false, reason: 'Prompt text not confirmed in composer before submit' }};
  }}
  const isDictate = (b) => {{
    const label = norm((b.getAttribute('aria-label') || '') + ' ' + (b.innerText || '') + ' ' + (b.getAttribute('title') || '')).toLowerCase();
    return /dictat|microphone|voice|speech/.test(label) || b.getAttribute('aria-pressed') !== null;
  }};
  const sendSelectors = [
    'button[aria-label*="Send" i]',
    'button[data-testid="send-button"]',
    'button.send-button',
    'button[type="submit"]'
  ];
  for (const sel of sendSelectors) {{
    const btns = Array.from(document.querySelectorAll(sel));
    const btn = btns.find(b => isVisible(b) && !b.disabled && b.getAttribute('aria-disabled') !== 'true' && !isDictate(b));
    if (btn) {{
      btn.click();
      return {{ ok: true, method: 'click', textConfirmed: true, selector: sel }};
    }}
  }}
  return {{ ok: true, method: 'need_enter', textConfirmed: true }};
}})()"#
    )
}

async fn send_prompt_to_tab(
    cdp: &mut CdpClient,
    session_id: &str,
    prompt: &str,
    timeout: Duration,
) -> Result<Value> {
    let focus = cdp
        .eval_json(session_id, js_focus_composer_script(), timeout)
        .await?;
    if focus.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        let err = focus
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("composer not found");
        bail!("Cannot inject prompt: {err}");
    }
    cdp.send_cmd(
        Some(session_id),
        "Input.insertText",
        json!({ "text": prompt }),
        timeout,
    )
    .await?;
    tokio::time::sleep(Duration::from_millis(180)).await;

    let sub = cdp
        .eval_json(session_id, &js_submit_composer_script(prompt), timeout)
        .await?;
    if sub.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        let reason = sub
            .get("reason")
            .and_then(|v| v.as_str())
            .unwrap_or("submit failed");
        bail!("{reason}");
    }
    if sub.get("method").and_then(|v| v.as_str()) == Some("need_enter") {
        let _ = cdp
            .send_cmd(
                Some(session_id),
                "Input.dispatchKeyEvent",
                json!({
                    "type": "keyDown",
                    "key": "Enter",
                    "code": "Enter",
                    "windowsVirtualKeyCode": 13,
                    "nativeVirtualKeyCode": 13
                }),
                Duration::from_secs(2),
            )
            .await;
        let _ = cdp
            .send_cmd(
                Some(session_id),
                "Input.dispatchKeyEvent",
                json!({
                    "type": "keyUp",
                    "key": "Enter",
                    "code": "Enter",
                    "windowsVirtualKeyCode": 13,
                    "nativeVirtualKeyCode": 13
                }),
                Duration::from_secs(2),
            )
            .await;
    }
    Ok(sub)
}

pub async fn execute_web_agent_sessions(
    args: &Value,
    caller_session_id: &str,
    budget: Duration,
) -> Result<String> {
    let action = args
        .get("action")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("Missing 'action' (expected: detect_surface, list, spawn, configure, send, status, read, close)")?
        .to_ascii_lowercase();

    let cdp_port = args
        .get("cdp_port")
        .and_then(|v| v.as_u64())
        .and_then(|p| u16::try_from(p).ok())
        .filter(|&p| p > 0);
    let target_id = args.get("target_id").and_then(|v| v.as_str()).map(str::trim);
    let url_contains = args.get("url_contains").and_then(|v| v.as_str()).map(str::trim);
    let title = args.get("title").and_then(|v| v.as_str()).map(str::trim);
    let surface_arg = args
        .get("surface")
        .and_then(|v| v.as_str())
        .and_then(WebSurfaceKind::parse);
    let model_arg = args
        .get("model")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let effort_arg = normalize_effort(args.get("effort").and_then(|v| v.as_str()))?;
    let require_max_effort = args
        .get("require_max_effort")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let step_timeout = budget.min(Duration::from_secs(8)).max(Duration::from_secs(2));

    let endpoints = resolve_cdp_endpoints(cdp_port).await?;
    let ep = &endpoints[0];
    let mut cdp = CdpClient::connect(ep.port, &ep.ws_path).await?;
    let tabs = list_page_tabs(&mut cdp, step_timeout).await?;

    let open_ids: Vec<String> = tabs.iter().map(|t| t.target_id.clone()).collect();
    registry().lock().unwrap().prune_closed(&open_ids);

    match action.as_str() {
        "detect_surface" | "list" => {
            let web_tabs: Vec<Value> = tabs
                .iter()
                .filter(|t| t.surface.is_some())
                .map(|t| {
                    let acct = extract_google_account_prefix(&t.url);
                    json!({
                        "targetId": t.target_id,
                        "surface": t.surface.map(|s| s.as_str()).unwrap_or(""),
                        "accountPrefix": acct,
                        "title": t.title,
                        "url": t.url,
                        "isSpawnedChild": registry().lock().unwrap().contains(&t.target_id),
                    })
                })
                .collect();

            let mut active_inspection = Value::Null;
            if action == "detect_surface" {
                if let Ok(tab) = find_target_tab(&tabs, target_id, url_contains, title, surface_arg) {
                    if let Some(surf) = tab.surface {
                        if let Ok(sid) = attach_tab(&mut cdp, &tab.target_id, step_timeout).await {
                            if let Ok(info) = cdp
                                .eval_json(&sid, &js_inspect_tab_script(surf, 280), step_timeout)
                                .await
                            {
                                active_inspection = info;
                            }
                        }
                    }
                }
            }

            let children: Vec<Value> = registry()
                .lock()
                .unwrap()
                .list()
                .into_iter()
                .map(|c| {
                    json!({
                        "targetId": c.target_id,
                        "surface": c.surface.as_str(),
                        "role": c.role,
                        "model": c.model,
                        "effort": c.effort,
                        "depth": c.depth,
                        "cdpPort": c.cdp_port,
                        "parentSession": c.parent_session,
                        "url": c.url,
                    })
                })
                .collect();

            let out = json!({
                "ok": true,
                "action": action,
                "browser": ep.browser,
                "cdpPort": ep.port,
                "webOrchestrationAvailable": !web_tabs.is_empty(),
                "limits": {
                    "maxConcurrentChildren": MAX_CONCURRENT_CHILDREN,
                    "maxDepth": MAX_SPAWN_DEPTH,
                    "defaultEffort": DEFAULT_EFFORT,
                },
                "activeTab": active_inspection,
                "openWebAiTabs": web_tabs,
                "spawnedChildren": children,
            });
            Ok(serde_json::to_string_pretty(&out)?)
        }

        "spawn" => {
            let depth = args.get("parent_depth").and_then(|v| v.as_u64()).unwrap_or(0) as u8;
            registry().lock().unwrap().can_spawn(depth)?;

            let parent_tab = find_target_tab(&tabs, target_id, url_contains, title, surface_arg).ok();
            let surface = surface_arg
                .or_else(|| parent_tab.and_then(|t| t.surface))
                .unwrap_or(WebSurfaceKind::GeminiWeb);
            let acct_prefix = args
                .get("account_prefix")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| s.starts_with("/u/"))
                .map(String::from)
                .or_else(|| parent_tab.map(|t| extract_google_account_prefix(&t.url)))
                .unwrap_or_default();

            let new_url = build_new_chat_url(surface, &acct_prefix, model_arg);
            let created = cdp
                .send_cmd(None, "Target.createTarget", json!({ "url": new_url }), step_timeout)
                .await?;
            let new_tid = created
                .get("targetId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if new_tid.is_empty() {
                bail!("Target.createTarget returned an empty targetId");
            }

            let role = args
                .get("role")
                .and_then(|v| v.as_str())
                .unwrap_or("worker")
                .trim()
                .to_string();

            registry().lock().unwrap().register(SpawnedChild {
                target_id: new_tid.clone(),
                surface,
                url: new_url.clone(),
                model: model_arg.unwrap_or("").to_string(),
                effort: effort_arg.clone(),
                cdp_port: ep.port,
                parent_session: caller_session_id.to_string(),
                depth: depth + 1,
                role: role.clone(),
                created_at_ms: now_ms(),
            });

            let seed_prompt = args
                .get("prompt")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());

            let mut config_result = Value::Null;
            let mut send_result = Value::Null;
            if model_arg.is_some() || seed_prompt.is_some() {
                tokio::time::sleep(Duration::from_millis(1200)).await;
                if let Ok(sid) = attach_tab(&mut cdp, &new_tid, step_timeout).await {
                    if let Ok(cfg) = cdp
                        .eval_json(
                            &sid,
                            &js_configure_tab_script(surface, model_arg, &effort_arg),
                            step_timeout,
                        )
                        .await
                    {
                        config_result = cfg;
                    }
                    if let Some(p) = seed_prompt {
                        match send_prompt_to_tab(&mut cdp, &sid, p, step_timeout).await {
                            Ok(sr) => send_result = sr,
                            Err(e) => {
                                send_result = json!({
                                    "ok": false,
                                    "pending": true,
                                    "note": format!("Tab opened in same Chrome profile; call web_agent_sessions(action='configure'/'send', target_id='{new_tid}') once page finishes loading ({e})")
                                });
                            }
                        }
                    }
                }
            }

            let out = json!({
                "ok": true,
                "action": "spawn",
                "targetId": new_tid,
                "surface": surface.as_str(),
                "url": new_url,
                "accountPrefix": acct_prefix,
                "role": role,
                "requestedModel": model_arg.unwrap_or(""),
                "requestedEffort": effort_arg,
                "depth": depth + 1,
                "cdpPort": ep.port,
                "configure": config_result,
                "send": send_result,
            });
            Ok(serde_json::to_string_pretty(&out)?)
        }

        "configure" => {
            let tab = find_target_tab(&tabs, target_id, url_contains, title, surface_arg)?;
            let surf = tab.surface.unwrap_or(WebSurfaceKind::GeminiWeb);
            let sid = attach_tab(&mut cdp, &tab.target_id, step_timeout).await?;
            let res = cdp
                .eval_json(
                    &sid,
                    &js_configure_tab_script(surf, model_arg, &effort_arg),
                    step_timeout,
                )
                .await?;
            let state = cdp
                .eval_json(&sid, &js_inspect_tab_script(surf, 200), step_timeout)
                .await?;
            let observed_effort = state.get("effort").and_then(|v| v.as_str()).unwrap_or("");
            let effort_ok = !require_max_effort
                || observed_effort.is_empty()
                || is_high_effort_label(observed_effort);
            registry()
                .lock()
                .unwrap()
                .update_config(&tab.target_id, model_arg, Some(&effort_arg));
            let out = json!({
                "ok": effort_ok,
                "action": "configure",
                "targetId": tab.target_id,
                "surface": surf.as_str(),
                "requestedModel": model_arg.unwrap_or(""),
                "requestedEffort": effort_arg,
                "effortGuardPassed": effort_ok,
                "details": res,
                "observed": state,
            });
            Ok(serde_json::to_string_pretty(&out)?)
        }

        "send" => {
            let prompt = args
                .get("prompt")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("Missing 'prompt' for action='send'")?;
            let tab = find_target_tab(&tabs, target_id, url_contains, title, surface_arg)?;
            let surf = tab.surface.unwrap_or(WebSurfaceKind::GeminiWeb);
            let sid = attach_tab(&mut cdp, &tab.target_id, step_timeout).await?;

            if model_arg.is_some() || require_max_effort {
                let _ = cdp
                    .eval_json(
                        &sid,
                        &js_configure_tab_script(surf, model_arg, &effort_arg),
                        step_timeout,
                    )
                    .await;
                if require_max_effort {
                    let st = cdp
                        .eval_json(&sid, &js_inspect_tab_script(surf, 120), step_timeout)
                        .await?;
                    let eff = st.get("effort").and_then(|v| v.as_str()).unwrap_or("");
                    if !eff.is_empty() && !is_high_effort_label(eff) {
                        bail!(
                            "Effort guard refused send on target '{}': observed effort '{}' is below required high/max effort. Re-run configure or pass require_max_effort=false.",
                            tab.target_id,
                            eff
                        );
                    }
                }
            }

            let sent = send_prompt_to_tab(&mut cdp, &sid, prompt, step_timeout).await?;
            let out = json!({
                "ok": true,
                "action": "send",
                "targetId": tab.target_id,
                "surface": surf.as_str(),
                "promptChars": prompt.chars().count(),
                "submit": sent,
            });
            Ok(serde_json::to_string_pretty(&out)?)
        }

        "status" | "read" => {
            let tab = find_target_tab(&tabs, target_id, url_contains, title, surface_arg)?;
            let surf = tab.surface.unwrap_or(WebSurfaceKind::GeminiWeb);
            let max_chars = args
                .get("max_chars")
                .and_then(|v| v.as_u64())
                .map(|n| (n as usize).clamp(200, 64_000))
                .unwrap_or(if action == "read" { 16_000 } else { 400 });
            let sid = attach_tab(&mut cdp, &tab.target_id, step_timeout).await?;
            let mut info = cdp
                .eval_json(&sid, &js_inspect_tab_script(surf, max_chars), step_timeout)
                .await?;
            if let Some(obj) = info.as_object_mut() {
                obj.insert("ok".into(), json!(true));
                obj.insert("action".into(), json!(action));
                obj.insert("targetId".into(), json!(tab.target_id));
            }
            Ok(serde_json::to_string_pretty(&info)?)
        }

        "close" => {
            let tid = target_id
                .filter(|s| !s.is_empty())
                .context("Missing 'target_id' for action='close'")?;
            let force = args.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
            let tracked = registry().lock().unwrap().contains(tid);
            if !tracked && !force {
                bail!(
                    "Refused to close untracked tab '{tid}' without force=true (only child tabs spawned by web_agent_sessions are closed by default)."
                );
            }
            let closed = cdp
                .send_cmd(None, "Target.closeTarget", json!({ "targetId": tid }), step_timeout)
                .await?;
            registry().lock().unwrap().remove(tid);
            let out = json!({
                "ok": true,
                "action": "close",
                "targetId": tid,
                "result": closed,
            });
            Ok(serde_json::to_string_pretty(&out)?)
        }

        other => bail!(
            "Invalid web_agent_sessions action '{other}' (expected: detect_surface, list, spawn, configure, send, status, read, close)"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_detection_and_account_prefix_urls() {
        let g_url = format!("{HTTPS_SCHEME}://{GEMINI_HOST}/u/3/app/abc123");
        let c_url = format!("{HTTPS_SCHEME}://{CLAUDE_HOST}/chat/1234");
        let a_url = format!("{HTTPS_SCHEME}://{AISTUDIO_HOST}/u/1/prompts/new_chat");
        assert_eq!(detect_surface_kind(&g_url), Some(WebSurfaceKind::GeminiWeb));
        assert_eq!(detect_surface_kind(&c_url), Some(WebSurfaceKind::ClaudeWeb));
        assert_eq!(detect_surface_kind(&a_url), Some(WebSurfaceKind::AiStudio));
        assert_eq!(detect_surface_kind("example.com"), None);

        let acct = extract_google_account_prefix(&g_url);
        assert_eq!(acct, "/u/3");
        assert_eq!(
            build_new_chat_url(WebSurfaceKind::GeminiWeb, &acct, None),
            format!("{HTTPS_SCHEME}://{GEMINI_HOST}/u/3/app")
        );
        assert_eq!(
            build_new_chat_url(WebSurfaceKind::ClaudeWeb, "/u/3", None),
            format!("{HTTPS_SCHEME}://{CLAUDE_HOST}/new")
        );
        assert_eq!(
            build_new_chat_url(WebSurfaceKind::AiStudio, "/u/1", Some("gemini-4-pro")),
            format!("{HTTPS_SCHEME}://{AISTUDIO_HOST}/u/1/prompts/new_chat?model=gemini-4-pro")
        );
    }

    #[test]
    fn effort_normalization_and_max_guard() {
        assert_eq!(normalize_effort(None).unwrap(), "high");
        assert_eq!(normalize_effort(Some("max")).unwrap(), "max");
        assert_eq!(normalize_effort(Some("xhigh")).unwrap(), "xhigh");
        assert!(normalize_effort(Some("turbo")).is_err());

        assert!(is_high_effort_label("High"));
        assert!(is_high_effort_label("xhigh"));
        assert!(is_high_effort_label("Extended thinking on"));
        assert!(!is_high_effort_label("low"));
        assert!(!is_high_effort_label("off"));
    }

    #[test]
    fn registry_enforces_depth_and_concurrency_caps() {
        let mut reg = WebSessionRegistry::default();
        assert!(reg.can_spawn(0).is_ok());
        assert!(reg.can_spawn(1).is_err());

        for i in 0..MAX_CONCURRENT_CHILDREN {
            assert!(reg.can_spawn(0).is_ok());
            reg.register(SpawnedChild {
                target_id: format!("t-{i}"),
                surface: WebSurfaceKind::GeminiWeb,
                url: format!("{HTTPS_SCHEME}://{GEMINI_HOST}/app"),
                model: "Pro".into(),
                effort: "high".into(),
                cdp_port: 9222,
                parent_session: "s0".into(),
                depth: 1,
                role: "worker".into(),
                created_at_ms: i as u64,
            });
        }
        assert!(reg.can_spawn(0).is_err());
        assert!(reg.remove("t-0").is_some());
        assert!(reg.can_spawn(0).is_ok());
    }
}
