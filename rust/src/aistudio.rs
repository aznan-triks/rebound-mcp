use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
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
const EMBED_CHAT_AGENT_JS: &str = include_str!("../../extensions/aistudio-bridge/chat-agent.js");
const EMBED_POWER_JS: &str = include_str!("../../extensions/aistudio-bridge/power.js");
const EMBED_CONTENT_JS: &str = include_str!("../../extensions/aistudio-bridge/content.js");
const EMBED_AUTOCONTINUE_JS: &str = include_str!("../../extensions/aistudio-bridge/autocontinue.js");
const EMBED_OVERLAY_CSS: &str = include_str!("../../extensions/aistudio-bridge/overlay.css");
const EMBED_FIREFOX_MANIFEST_JSON: &[u8] =
    include_bytes!("../../extensions/aistudio-bridge/manifest.firefox.json");

const EMBED_EXTENSION_FILES: &[(&str, &[u8])] = &[
    ("manifest.json", include_bytes!("../../extensions/aistudio-bridge/manifest.json")),
    ("background.js", include_bytes!("../../extensions/aistudio-bridge/background.js")),
    ("telemetry-main.js", include_bytes!("../../extensions/aistudio-bridge/telemetry-main.js")),
    ("gemini-usage-main.js", include_bytes!("../../extensions/aistudio-bridge/gemini-usage-main.js")),
    ("protocol.js", include_bytes!("../../extensions/aistudio-bridge/protocol.js")),
    ("chat-agent.js", include_bytes!("../../extensions/aistudio-bridge/chat-agent.js")),
    ("power.js", include_bytes!("../../extensions/aistudio-bridge/power.js")),
    ("content.js", include_bytes!("../../extensions/aistudio-bridge/content.js")),
    ("autocontinue.js", include_bytes!("../../extensions/aistudio-bridge/autocontinue.js")),
    ("overlay.css", include_bytes!("../../extensions/aistudio-bridge/overlay.css")),
    ("popup.html", include_bytes!("../../extensions/aistudio-bridge/popup.html")),
    ("popup.js", include_bytes!("../../extensions/aistudio-bridge/popup.js")),
    ("icon.png", include_bytes!("../../extensions/aistudio-bridge/icon.png")),
];

/// Returns the managed unpacked extension directory inside `<easy_mcp_home>/extension/aistudio-bridge`.
/// Kept automatically synchronized with the embedded extension assets on every rebound-mcp startup
/// so Chrome/Brave unpacked installations pick up new versions automatically via `chrome.runtime.reload()`.
pub fn managed_extension_dir() -> PathBuf {
    easy_mcp_home().join("extension").join("aistudio-bridge")
}

/// Returns the managed Firefox MV3 unpacked extension directory inside
/// `<easy_mcp_home>/extension/aistudio-bridge-firefox` (contains Gecko-compatible `manifest.json`
/// with `background.scripts` and `browser_specific_settings.gecko`, no Chrome-only `contentSettings`).
pub fn managed_firefox_extension_dir() -> PathBuf {
    easy_mcp_home().join("extension").join("aistudio-bridge-firefox")
}

/// Idempotently writes all embedded extension files into `target_dir`, only rewriting files whose
/// contents changed (preserving mtimes for unchanged files). Returns the number of files updated.
pub fn sync_unpacked_extension_to(target_dir: &Path) -> Result<usize> {
    fs::create_dir_all(target_dir)
        .with_context(|| format!("failed to create extension dir {}", target_dir.display()))?;
    let mut updated = 0usize;
    for (name, bytes) in EMBED_EXTENSION_FILES {
        let dest = target_dir.join(name);
        let same = fs::read(&dest).map(|cur| cur.as_slice() == *bytes).unwrap_or(false);
        if !same {
            crate::config::write_atomic(&dest, bytes, false)?;
            updated += 1;
        }
    }
    Ok(updated)
}

/// Idempotently writes the Firefox MV3 extension package (with `manifest.firefox.json` placed
/// as `manifest.json`) into `target_dir`. Returns the number of files updated.
pub fn sync_unpacked_firefox_extension_to(target_dir: &Path) -> Result<usize> {
    fs::create_dir_all(target_dir)
        .with_context(|| format!("failed to create Firefox extension dir {}", target_dir.display()))?;
    let mut updated = 0usize;
    for (name, raw_bytes) in EMBED_EXTENSION_FILES {
        let bytes = if *name == "manifest.json" {
            EMBED_FIREFOX_MANIFEST_JSON
        } else {
            *raw_bytes
        };
        let dest = target_dir.join(name);
        let same = fs::read(&dest).map(|cur| cur.as_slice() == bytes).unwrap_or(false);
        if !same {
            crate::config::write_atomic(&dest, bytes, false)?;
            updated += 1;
        }
    }
    Ok(updated)
}

/// Synchronizes the managed Firefox MV3 unpacked extension directory and returns its path.
pub fn sync_unpacked_firefox_extension_dir() -> PathBuf {
    let dir = managed_firefox_extension_dir();
    if let Err(e) = sync_unpacked_firefox_extension_to(&dir) {
        crate::debug_log::warn(
            "aistudio.ext",
            format!("failed to sync Firefox extension dir {}: {e}", dir.display()),
        );
    }
    dir
}

/// Resolves all unpacked extension directories that should receive embedded asset sync
/// and ephemeral `bridge-local.json` updates (managed data dir, non-git sibling dir,
/// legacy default `~/.easy-mcp/extension/aistudio-bridge` if already present, and optional dev checkout).
pub(crate) fn collect_extension_sync_dirs(repo_root: Option<&Path>, include_dev: bool) -> Vec<PathBuf> {
    let managed = managed_extension_dir();
    let mut dirs: Vec<PathBuf> = vec![managed.clone()];
    let mut push_unique = |cand: PathBuf| {
        let norm = crate::config::display_path(&cand);
        if !dirs.iter().any(|d| crate::config::display_path(d).eq_ignore_ascii_case(&norm)) {
            dirs.push(cand);
        }
    };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            let sibling = exe_dir.join("extensions").join("aistudio-bridge");
            // Never touch a live git development checkout for asset sync.
            if sibling.is_dir() && !exe_dir.join(".git").exists() {
                push_unique(sibling);
            }
        }
    }
    let home_in_temp = easy_mcp_home().starts_with(std::env::temp_dir());
    if !home_in_temp {
        // When running with a portable/custom data dir (e.g. H:\...\data), also keep the legacy
        // default `~/.easy-mcp/extension/aistudio-bridge` folder synchronized if it already exists
        // so browser profiles that loaded the extension from the default path stay connected.
        let legacy_default = crate::config::default_easy_mcp_home()
            .join("extension")
            .join("aistudio-bridge");
        if legacy_default.join("manifest.json").is_file() {
            push_unique(legacy_default);
        }
        if include_dev && std::env::var("EASY_MCP_NO_EXT_DEV_SYNC").is_err() {
            if let Some(root) = repo_root {
                let dev_ext = root.join("extensions").join("aistudio-bridge");
                if dev_ext.join("manifest.json").is_file() {
                    push_unique(dev_ext);
                }
            }
        }
    }
    dirs
}

/// Synchronizes the managed unpacked extension directory (plus any non-git sibling
/// or legacy default extension directory if it already exists) with the embedded assets.
pub fn sync_unpacked_extension_dir() -> PathBuf {
    let managed = managed_extension_dir();
    for dir in collect_extension_sync_dirs(None, false) {
        if let Err(e) = sync_unpacked_extension_to(&dir) {
            crate::debug_log::warn(
                "aistudio.ext",
                format!("failed to sync extension dir {}: {e}", dir.display()),
            );
        }
    }
    let _ = sync_unpacked_firefox_extension_dir();
    managed
}

/// True for the sites rebound-mcp works in.
pub(crate) fn is_bridged_page(url: &str) -> bool {
    classify_cdp_target_url(url).is_some()
}

/// Content of `bridge-local.json`: where the extension finds this app.
fn bridge_config_bytes(ui_port: u16, ext_token: &str) -> Option<Vec<u8>> {
    serde_json::to_vec_pretty(&json!({
        "uiPort": ui_port,
        "extToken": ext_token.trim(),
        "version": env!("CARGO_PKG_VERSION"),
    }))
    .ok()
}

/// Writes the ephemeral local extension bridge bootstrap file (`bridge-local.json`)
/// containing the UI loopback port and a dedicated least-privilege `extToken` (never the UI admin token).
/// The file is NOT listed in `manifest.json`'s `web_accessible_resources`, so only the extension's
/// background script/service worker can read it via `chrome.runtime.getURL('bridge-local.json')`.
pub fn sync_extension_bridge_config(ui_port: u16, ext_token: &str, repo_root: &Path) {
    if ui_port == 0 || ext_token.trim().is_empty() {
        return;
    }
    firefox_package::sync_firefox_package(ui_port, ext_token);
    let Some(bytes) = bridge_config_bytes(ui_port, ext_token) else {
        return;
    };
    let mut dirs = collect_extension_sync_dirs(Some(repo_root), true);
    let ff_dir = managed_firefox_extension_dir();
    if ff_dir.is_dir() {
        dirs.push(ff_dir);
    }
    for dir in dirs {
        if dir.is_dir() {
            let _ = crate::config::write_atomic(&dir.join("bridge-local.json"), &bytes, false);
        }
    }
}

/// Removes runtime `bridge-local.json` bootstrap files on clean UI shutdown.
pub fn clear_extension_bridge_config(repo_root: &Path) {
    let mut dirs = collect_extension_sync_dirs(Some(repo_root), true);
    dirs.push(managed_firefox_extension_dir());
    for dir in dirs {
        let _ = fs::remove_file(dir.join("bridge-local.json"));
    }
}

/// Builds a self-contained, CSP/Trusted-Types-safe Tampermonkey / Violentmonkey userscript
/// (`rebound-mcp-bridge.user.js`) with zero `eval()` that connects Firefox, Chrome, Brave, Edge,
/// Zen, LibreWolf, or Safari tabs directly to the local rebound-mcp bridge via `GM_xmlhttpRequest`.
pub fn build_tampermonkey_userscript(ui_port: u16, ext_token: &str) -> String {
    let version = env!("CARGO_PKG_VERSION");
    let token_json = serde_json::to_string(ext_token.trim()).unwrap_or_else(|_| "\"\"".to_string());
    let css_json = serde_json::to_string(EMBED_OVERLAY_CSS).unwrap_or_else(|_| "\"\"".to_string());
    let mut out = String::with_capacity(
        EMBED_PROTOCOL_JS.len()
            + EMBED_CHAT_AGENT_JS.len()
            + EMBED_POWER_JS.len()
            + EMBED_CONTENT_JS.len()
            + EMBED_AUTOCONTINUE_JS.len()
            + 8192,
    );
    out.push_str(&format!(
        r#"// ==UserScript==
// @name         rebound-mcp Browser Bridge (AI Studio, Gemini, Claude, DeepSeek & Qwen)
// @namespace    https://github.com/aznan-triks/rebound-mcp
// @version      {version}
// @description  Connect Google AI Studio, Gemini Web, Claude.ai, DeepSeek, and Qwen to local rebound-mcp project folders (Full Auto, Auto-Continue, DeepThink 1-Shot, Account Shield) — works in Firefox, Chrome, Brave, Edge, Zen, LibreWolf, and Safari.
// @match        https://aistudio.google.com/*
// @match        https://gemini.google.com/*
// @match        https://claude.ai/*
// @match        https://chat.deepseek.com/*
// @match        https://chat.qwen.ai/*
// @run-at       document-idle
// @grant        GM_xmlhttpRequest
// @grant        GM_getValue
// @grant        GM_setValue
// @grant        GM_registerMenuCommand
// @grant        GM_addStyle
// @grant        GM_notification
// @connect      127.0.0.1
// @connect      localhost
// ==/UserScript==

(function () {{
  'use strict';

  const USERSCRIPT_VERSION = '{version}';
  const DEFAULT_UI_PORT = {ui_port};
  const DEFAULT_EXT_TOKEN = {token_json};
  const OVERLAY_CSS = {css_json};

  if (typeof window === 'undefined' || typeof document === 'undefined') return;
  if (window.__reboundUserscriptBooted) return;
  window.__reboundUserscriptBooted = true;
  window.__reboundUserscriptMode = true;

  function gmGet(key, fallback) {{
    try {{
      if (typeof GM_getValue === 'function') {{
        const v = GM_getValue(key, fallback);
        return v === undefined || v === null || v === '' ? fallback : v;
      }}
    }} catch {{ /* ignore */ }}
    try {{
      const raw = localStorage.getItem('rebound_tm_' + key);
      return raw ? JSON.parse(raw) : fallback;
    }} catch {{
      return fallback;
    }}
  }}

  function gmSet(key, val) {{
    try {{
      if (typeof GM_setValue === 'function') {{
        GM_setValue(key, val);
        return;
      }}
    }} catch {{ /* ignore */ }}
    try {{
      localStorage.setItem('rebound_tm_' + key, JSON.stringify(val));
    }} catch {{ /* ignore */ }}
  }}

  // Refresh stored defaults whenever a freshly generated userscript with a newer port/token is installed.
  let uiPort = Number(gmGet('uiPort', DEFAULT_UI_PORT)) || DEFAULT_UI_PORT;
  let extToken = String(gmGet('extToken', DEFAULT_EXT_TOKEN) || DEFAULT_EXT_TOKEN).trim();
  const lastInstalledPort = Number(gmGet('installedUiPort', 0)) || 0;
  const lastInstalledToken = String(gmGet('installedExtToken', '') || '').trim();
  if (DEFAULT_UI_PORT > 0 && DEFAULT_UI_PORT !== lastInstalledPort) {{
    uiPort = DEFAULT_UI_PORT;
    gmSet('uiPort', uiPort);
    gmSet('installedUiPort', DEFAULT_UI_PORT);
  }}
  if (DEFAULT_EXT_TOKEN && DEFAULT_EXT_TOKEN !== lastInstalledToken) {{
    extToken = DEFAULT_EXT_TOKEN;
    gmSet('extToken', extToken);
    gmSet('installedExtToken', DEFAULT_EXT_TOKEN);
  }}

  function getClientId() {{
    let id = String(gmGet('clientId', '') || '').trim();
    if (!id) {{
      id = 'tm_' + Date.now().toString(36) + '_' + Math.random().toString(16).slice(2, 10);
      gmSet('clientId', id);
    }}
    return id;
  }}

  function getTabSessionId() {{
    try {{
      let sid = sessionStorage.getItem('rebound_tm_tab_sid');
      if (!sid) {{
        sid = 'tm_tab_' + Date.now().toString(36) + '_' + Math.random().toString(16).slice(2, 8);
        sessionStorage.setItem('rebound_tm_tab_sid', sid);
      }}
      return sid;
    }} catch {{
      return 'tm_tab_default';
    }}
  }}

  function detectUserscriptBrowserName() {{
    try {{
      const ua = String((navigator && navigator.userAgent) || '');
      if (/\bLibreWolf\//i.test(ua)) return 'LibreWolf (Tampermonkey)';
      if (/\bWaterfox\//i.test(ua)) return 'Waterfox (Tampermonkey)';
      if (/\bZen\//i.test(ua)) return 'Zen (Tampermonkey)';
      if (/\bFirefox\//i.test(ua)) return 'Firefox (Tampermonkey)';
      if (/\bEdg\//.test(ua)) return 'Edge (Tampermonkey)';
      if (/\bVivaldi\//.test(ua)) return 'Vivaldi (Tampermonkey)';
      if (/\bOPR\//.test(ua)) return 'Opera (Tampermonkey)';
      if (/\bSafari\//.test(ua) && !/\bChrome\//.test(ua)) return 'Safari (Tampermonkey)';
    }} catch {{ /* ignore */ }}
    return 'Chrome (Tampermonkey)';
  }}

  function gmPostJson(path, payload, timeoutMs) {{
    const port = Number(uiPort) || DEFAULT_UI_PORT;
    const tok = String(extToken || DEFAULT_EXT_TOKEN).trim();
    if (!port || !tok) {{
      return Promise.resolve({{ ok: false, error: 'rebound-mcp UI port or bridge token is not configured.' }});
    }}
    const url = 'http://127.0.0.1:' + port + path;
    const bodyStr = JSON.stringify(payload || {{}});
    const limitMs = Math.max(2000, Number(timeoutMs) || 30000);
    if (typeof GM_xmlhttpRequest === 'function') {{
      return new Promise(resolve => {{
        try {{
          GM_xmlhttpRequest({{
            method: 'POST',
            url,
            headers: {{
              'Content-Type': 'application/json',
              'X-Ext-Token': tok,
            }},
            data: bodyStr,
            timeout: limitMs,
            onload: resp => {{
              try {{
                const parsed = JSON.parse(resp.responseText || '{{}}');
                resolve(parsed);
              }} catch {{
                resolve({{ ok: false, error: 'Invalid JSON from rebound-mcp (' + resp.status + ')' }});
              }}
            }},
            onerror: () => resolve({{ ok: false, error: 'Cannot reach rebound-mcp on 127.0.0.1:' + port }}),
            ontimeout: () => resolve({{ ok: false, error: 'rebound-mcp request timed out (' + limitMs + 'ms)' }}),
          }});
        }} catch (err) {{
          resolve({{ ok: false, error: String(err && err.message ? err.message : err) }});
        }}
      }});
    }}
    return fetch(url, {{
      method: 'POST',
      headers: {{
        'Content-Type': 'application/json',
        'X-Ext-Token': tok,
      }},
      body: bodyStr,
    }})
      .then(r => r.json())
      .catch(err => ({{ ok: false, error: String(err && err.message ? err.message : err) }}));
  }}

  if (typeof GM_registerMenuCommand === 'function') {{
    try {{
      GM_registerMenuCommand('rebound-mcp: Set UI Port (current: ' + uiPort + ')', () => {{
        const val = prompt('rebound-mcp UI local port (127.0.0.1):', String(uiPort));
        const n = parseInt(String(val || '').trim(), 10);
        if (Number.isFinite(n) && n > 0 && n <= 65535) {{
          uiPort = n;
          gmSet('uiPort', uiPort);
          alert('rebound-mcp UI port saved: ' + uiPort + '. Reload this tab if needed.');
        }}
      }});
      GM_registerMenuCommand('rebound-mcp: Set Bridge Token', () => {{
        const val = prompt('rebound-mcp bridge token (X-Ext-Token from rebound-mcp):', extToken);
        const clean = String(val || '').trim();
        if (clean.length >= 16) {{
          extToken = clean;
          gmSet('extToken', extToken);
          alert('rebound-mcp bridge token saved.');
        }}
      }});
      GM_registerMenuCommand('rebound-mcp: Test Connection', async () => {{
        const r = await gmPostJson('/api/ext/rpc', {{ type: 'GET_STATE', tabSessionId: getTabSessionId() }}, 6000);
        if (r && r.ok && r.state) {{
          const count = Array.isArray(r.state.projects) ? r.state.projects.length : 0;
          alert('Connected to rebound-mcp on 127.0.0.1:' + uiPort + ' (' + count + ' project(s)).');
        }} else {{
          alert('Connection failed on 127.0.0.1:' + uiPort + ': ' + ((r && r.error) || 'unknown error'));
        }}
      }});
    }} catch {{ /* ignore menu registration errors */ }}
  }}

  {BRIDGE_REPLY_ENRICH_JS}
    // Install the unified bridge transport used by content.js and autocontinue.js (zero eval, full RPC).
  window.__reboundCdpSend = function (msg) {{
    const kind = String((msg && msg.type) || '');
    if (kind === 'SLEEP_MS') {{
      const waitMs = Math.max(0, Math.min(60000, Number(msg.ms || 0) || 0));
      return new Promise(resolve => setTimeout(() => resolve({{ ok: true }}), waitMs));
    }}
    if (/^CDP_/.test(kind)) {{
      return Promise.resolve({{ ok: false, error: 'CDP input is not available in Tampermonkey userscript mode.' }});
    }}
    const enriched = Object.assign({{}}, msg || {{}}, {{
      tabSessionId: getTabSessionId(),
      browser: detectUserscriptBrowserName(),
    }});
    const timeoutMs = kind === 'EXECUTE_CALLS' ? 210000 : 30000;
    return gmPostJson('/api/ext/rpc', enriched, timeoutMs).then(resp => enrichBridgeReply(kind, resp));
    }};

  function sendUserscriptHeartbeat() {{
    const payload = {{
      clientId: getClientId(),
      browser: detectUserscriptBrowserName(),
      version: USERSCRIPT_VERSION,
      acceptsCommands: false,
      tabs: [{{
        tabId: 1,
        title: String(document.title || location.hostname || 'Tab').slice(0, 140),
        url: String(location.href || ''),
        active: !document.hidden,
      }}],
    }};
    gmPostJson('/api/ext/heartbeat', payload, 5000).catch(() => {{}});
  }}
  sendUserscriptHeartbeat();
  setInterval(sendUserscriptHeartbeat, 20000);

  if (OVERLAY_CSS) {{
    try {{
      if (typeof GM_addStyle === 'function') {{
        GM_addStyle(OVERLAY_CSS);
      }} else {{
        const st = document.createElement('style');
        st.textContent = OVERLAY_CSS;
        (document.head || document.documentElement).appendChild(st);
      }}
    }} catch {{ /* ignore */ }}
  }}

  function syncSandboxGlobals() {{
    if (typeof globalThis !== 'undefined' && typeof window !== 'undefined' && globalThis !== window) {{
      if (globalThis.ReboundProtocol && !window.ReboundProtocol) window.ReboundProtocol = globalThis.ReboundProtocol;
      if (globalThis.ReboundChatAgent && !window.ReboundChatAgent) window.ReboundChatAgent = globalThis.ReboundChatAgent;
      if (globalThis.ReboundAiStudioPower && !window.ReboundAiStudioPower) window.ReboundAiStudioPower = globalThis.ReboundAiStudioPower;
      if (globalThis.ReboundAutoContinue && !window.ReboundAutoContinue) window.ReboundAutoContinue = globalThis.ReboundAutoContinue;
    }}
  }}

  const host = String((location && location.hostname) || '').toLowerCase();
  const isAiStudio = host === 'aistudio.google.com';
  const isGeminiOrClaude = host === 'gemini.google.com' || host === 'claude.ai';
  const isChatAgent = host === 'chat.deepseek.com' || host === 'chat.qwen.ai';

  // ---- Embedded module: protocol.js (AI Studio + DeepSeek + Qwen) ----
  if (isAiStudio || isChatAgent) {{
"#
    ));
    out.push_str(EMBED_PROTOCOL_JS);
    out.push_str("\n    syncSandboxGlobals();\n  }\n\n  // ---- Embedded module: power.js & content.js (Google AI Studio) ----\n  if (isAiStudio) {\n");
    out.push_str(EMBED_POWER_JS);
    out.push_str("\n    syncSandboxGlobals();\n");
    out.push_str(EMBED_CONTENT_JS);
    out.push_str("\n    syncSandboxGlobals();\n  }\n\n  // ---- Embedded module: chat-agent.js (DeepSeek & Qwen) ----\n  if (isChatAgent) {\n");
    out.push_str(EMBED_CHAT_AGENT_JS);
    out.push_str("\n    syncSandboxGlobals();\n  }\n\n  // ---- Embedded module: autocontinue.js (Gemini, Claude, DeepSeek & Qwen) ----\n  if (isGeminiOrClaude || isChatAgent) {\n");
    out.push_str(EMBED_AUTOCONTINUE_JS);
    out.push_str("\n    syncSandboxGlobals();\n  }\n})();\n");
    out
}

const AISTUDIO_HOST: &str = "aistudio.google.com";
const GEMINI_WEB_HOST: &str = "gemini.google.com";
const CLAUDE_WEB_HOST: &str = "claude.ai";
const DEEPSEEK_WEB_HOST: &str = "chat.deepseek.com";
const QWEN_WEB_HOST: &str = "chat.qwen.ai";

/// The sites whose pages receive the script of rebound-mcp: name, and address of a new chat.
pub(crate) const BRIDGED_SITES: [(&str, &str); 5] = [
    ("Gemini", "https://gemini.google.com/app"),
    ("Claude", "https://claude.ai/new"),
    ("AI Studio", "https://aistudio.google.com/prompts/new_chat"),
    ("DeepSeek", "https://chat.deepseek.com/"),
    ("Qwen", "https://chat.qwen.ai/"),
];

/// Name of the site of a page, when it is one of them.
pub(crate) fn bridged_site(url: &str) -> Option<&'static str> {
    let kind = classify_cdp_target_url(url)?;
    BRIDGED_SITES.iter().find(|(_, home)| classify_cdp_target_url(home) == Some(kind)).map(|(name, _)| *name)
}
const DEFAULT_LAUNCH_CDP_PORT: u16 = 9229;
static AISTUDIO_PREFS_REV: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentAskEvent {
    pub source: String,
    pub chat_title: String,
    pub reason: String,
    pub snippet: String,
}

type AskNotifier = Arc<dyn Fn(AgentAskEvent) + Send + Sync>;

fn ask_notifier_slot() -> &'static Mutex<Option<AskNotifier>> {
    static SLOT: OnceLock<Mutex<Option<AskNotifier>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// Registers a UI callback invoked whenever a connected web agent enters Ask mode
/// (`[REBOUND_ASK]`, waiting for user input, or manual tool approval).
pub fn set_ask_notifier<F>(handler: F)
where
    F: Fn(AgentAskEvent) + Send + Sync + 'static,
{
    *ask_notifier_slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(handler));
}

#[cfg(test)]
pub fn clear_ask_notifier() {
    *ask_notifier_slot().lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn ask_notif_dedup() -> &'static Mutex<HashMap<String, Instant>> {
    static DEDUP: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    DEDUP.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn handle_notify_agent_ask(msg: &Value, enabled_override: Option<bool>) -> Value {
    let reason = msg
        .get("reason")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("ask")
        .chars()
        .take(32)
        .collect::<String>();
    if !enabled_override.unwrap_or_else(|| is_agent_ask_notif_enabled(&reason)) {
        return json!({ "ok": true, "sent": false, "reason": "disabled" });
    }
    let source = msg
        .get("source")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Web Agent")
        .chars()
        .take(64)
        .collect::<String>();
    let chat_title = msg
        .get("chatTitle")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .chars()
        .take(96)
        .collect::<String>();
    let snippet = msg
        .get("snippet")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .chars()
        .take(220)
        .collect::<String>();
    let turn_key = msg
        .get("turnKey")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .chars()
        .take(160)
        .collect::<String>();

    let dedup_key = format!(
        "{}|{}|{}",
        source,
        if turn_key.is_empty() { snippet.as_str() } else { turn_key.as_str() },
        reason
    );
    {
        let mut map = ask_notif_dedup().lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        map.retain(|_, ts| now.duration_since(*ts) < Duration::from_secs(60));
        if map.contains_key(&dedup_key) {
            return json!({ "ok": true, "sent": false, "reason": "duplicate" });
        }
        if map.len() >= 64 {
            if let Some(oldest_k) = map
                .iter()
                .min_by_key(|(_, ts)| **ts)
                .map(|(k, _)| k.clone())
            {
                map.remove(&oldest_k);
            }
        }
        map.insert(dedup_key, now);
    }

    let ev = AgentAskEvent {
        source: source.clone(),
        chat_title: chat_title.clone(),
        reason: reason.clone(),
        snippet: snippet.clone(),
    };
    let cb = ask_notifier_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if let Some(handler) = cb {
        handler(ev);
    } else {
        // Only reachable before the UI has registered its translated handler.
        let body = if snippet.is_empty() { &chat_title } else { &snippet };
        let title = format!("rebound-mcp ({source})");
        crate::platform::record_notice(&title, body, "", &chat_title);
        crate::platform::send_os_notification(&title, body);
    }
    json!({ "ok": true, "sent": true })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CdpTargetKind {
    AiStudio,
    GeminiWeb,
    ClaudeWeb,
    DeepSeekWeb,
    QwenWeb,
}

/// Host of an `https` address on the default port, lowercased; `None` for anything else.
pub(crate) fn https_host(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url.trim()).ok()?;
    if parsed.scheme() != "https" || parsed.port().is_some() {
        return None;
    }
    parsed.host_str().map(str::to_string)
}

/// Compares the exact host: a tab classified here receives the bridge and may drive a project.
fn classify_cdp_target_url(url: &str) -> Option<CdpTargetKind> {
    match https_host(url)?.as_str() {
        AISTUDIO_HOST => Some(CdpTargetKind::AiStudio),
        GEMINI_WEB_HOST => Some(CdpTargetKind::GeminiWeb),
        CLAUDE_WEB_HOST => Some(CdpTargetKind::ClaudeWeb),
        DEEPSEEK_WEB_HOST => Some(CdpTargetKind::DeepSeekWeb),
        QWEN_WEB_HOST => Some(CdpTargetKind::QwenWeb),
        _ => None,
    }
}

/// True once a tab shows another site (a blank or still empty address is only a page being opened).
fn has_left_supported_site(url: &str) -> bool {
    let u = url.trim();
    !u.is_empty() && !u.starts_with("about:") && classify_cdp_target_url(u).is_none()
}

/// `Runtime.evaluate` handing a bridge reply to the document that asked, and to no other:
/// a page loaded since then has another `uniqueContextId`.
fn cdp_reply_cmd(eval_id: u64, sid: &str, context: &str, req_id: &str, payload: &Value) -> String {
    let id_js = serde_json::to_string(req_id).unwrap_or_else(|_| "\"\"".to_string());
    let resp_js = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_string());
    let expr = format!("window.__reboundCdpReply && window.__reboundCdpReply({id_js}, {resp_js});");
    let mut params = json!({ "expression": expr, "silent": true });
    if !context.is_empty() {
        params["uniqueContextId"] = json!(context);
    }
    json!({ "id": eval_id, "sessionId": sid, "method": "Runtime.evaluate", "params": params }).to_string()
}

/// Completes a bridge reply with what only the page can build (instructions, tool schema).
const BRIDGE_REPLY_ENRICH_JS: &str = r#"function enrichBridgeReply(kind, resp) {
  if (resp && resp.state && !resp.state.systemPrompt && resp.state.toolsByProject && window.ReboundProtocol) {
    const enabled = (resp.state.projects || []).filter(function(p) { return p.enabled && p.connected; });
    if (enabled.length) {
      const instOpts = {
        projects: enabled,
        toolsByProject: resp.state.toolsByProject,
        instructionsByProject: resp.state.instructionsByProject || {},
      };
      resp.state.instructionConfig = typeof window.ReboundProtocol.buildInstructionConfig === 'function'
        ? window.ReboundProtocol.buildInstructionConfig(instOpts)
        : null;
      resp.state.systemPrompt = window.ReboundProtocol.buildSystemInstructions(instOpts);
    }
  }
  if (kind === 'GET_GEMINI_SCHEMA' && resp && resp.ok && !resp.schemaJson && Array.isArray(resp.tools) && window.ReboundProtocol) {
    const decls = window.ReboundProtocol.toGeminiFunctionDeclarations(resp.tools, {
      projectNames: resp.projectNames || [],
      includeMetaTools: true,
    });
    resp.schemaJson = JSON.stringify(decls, null, 2);
    resp.count = decls.length;
  }
  return resp;
}"#;

fn build_cdp_rpc_shim() -> String {
    format!(
        "(function() {{\n{BRIDGE_REPLY_ENRICH_JS}\n{}",
        r#"  if (!window.__reboundOnCdpTick) {
    const tickHandlers = new Set();
    window.__reboundOnCdpTick = function(fn) {
      if (typeof fn !== 'function') return function() {};
      tickHandlers.add(fn);
      return function() { tickHandlers.delete(fn); };
    };
    window.__reboundCdpTick = function() {
      tickHandlers.forEach(function(fn) {
        try { fn(); } catch (e) {}
      });
    };
  }
  if (typeof window.__reboundCdpFlushPending === 'function') {
    window.__reboundCdpFlushPending('CDP session reattached');
  }
  if (window.__reboundCdpShimInstalled) return;
  window.__reboundCdpShimInstalled = true;
  let seq = 1;
  const docTag = Math.random().toString(36).slice(2, 10);
  const pending = new Map();
  window.__reboundCdpFlushPending = function(reason) {
    const entries = [...pending.entries()];
    pending.clear();
    for (let i = 0; i < entries.length; i++) {
      const entry = entries[i][1];
      if (entry.timer) clearTimeout(entry.timer);
      try { entry.resolve({ ok: false, error: reason || 'CDP session reset' }); } catch (e) {}
    }
  };
  window.__reboundCdpReply = function(id, payload) {
    const entry = pending.get(id);
    if (entry) {
      pending.delete(id);
      if (entry.timer) clearTimeout(entry.timer);
      entry.finish(payload);
    }
  };
  window.__reboundCdpSend = function(msg) {
    return new Promise(function(resolve) {
      const id = 'cdp_' + docTag + '_' + (seq++);
      const msgType = msg && msg.type ? String(msg.type) : '';
      const timeoutMs = msgType === 'EXECUTE_CALLS'
        ? 210000
        : (msgType === 'SLEEP_MS'
          ? Math.max(15000, (Number(msg && msg.ms) || 0) + 10000)
          : 30000);
      const finish = function(resp) {
        enrichBridgeReply(msgType, resp);
        resolve(resp);
      };
      const timer = setTimeout(function() {
        if (!pending.has(id)) return;
        pending.delete(id);
        resolve({ ok: false, error: 'CDP bridge reply timed out (' + (msgType || 'rpc') + ')' });
      }, timeoutMs);
      pending.set(id, { finish: finish, resolve: resolve, timer: timer });
      try {
        window.__reboundCdpCall(JSON.stringify({ id: id, msg: msg }));
      } catch (err) {
        clearTimeout(timer);
        pending.delete(id);
        resolve({ ok: false, error: String(err) });
      }
    });
  };
})();
"#
    )
}

fn build_cdp_gemini_script() -> String {
    let shim = build_cdp_rpc_shim();
    format!("{shim}\n{EMBED_AUTOCONTINUE_JS}\n")
}

fn build_cdp_chat_agent_script() -> String {
    let shim = build_cdp_rpc_shim();
    format!("{shim}\n{EMBED_PROTOCOL_JS}\n{EMBED_CHAT_AGENT_JS}\n{EMBED_AUTOCONTINUE_JS}\n")
}

#[allow(dead_code)]
fn build_cdp_deepseek_script() -> String {
    build_cdp_chat_agent_script()
}

async fn fetch_autocontinue_ground_truth(
    client: &reqwest::Client,
    endpoints: Vec<(String, String)>,
) -> Value {
    let mut set: tokio::task::JoinSet<Option<Value>> = tokio::task::JoinSet::new();
    for (dash_url, admin_secret) in endpoints {
        let c = client.clone();
        set.spawn(async move {
            let resp = c
                .get(&dash_url)
                .header("X-Easy-Mcp-Admin", &admin_secret)
                .timeout(Duration::from_millis(700))
                .send()
                .await
                .ok()?;
            if !resp.status().is_success() {
                return None;
            }
            resp.json::<Value>().await.ok()
        });
    }

    let mut connected_servers = 0usize;
    let mut running_jobs = 0usize;
    let mut active_calls = 0usize;
    let mut pending_access_count = 0usize;
    let mut pending_access_summary = String::new();
    let mut pending_attachments_count = 0usize;
    let mut has_plan = false;
    let mut total_steps = 0usize;
    let mut done_steps = 0usize;
    let mut remaining_steps = 0usize;
    let mut blocked_steps = 0usize;
    let mut next_step_title = String::new();
    let mut plan_updated_at_ms = 0u64;
    let mut plan_session_id = String::new();
    let mut plan_session_title = String::new();
    let mut plan_goal = String::new();
    let mut servers: Vec<Value> = Vec::new();

    while let Some(joined) = set.join_next().await {
        let Ok(Some(dash)) = joined else {
            continue;
        };
        connected_servers += 1;
        let srv_jobs = dash
            .get("jobs")
            .and_then(|v| v.as_array())
            .map(|jobs| {
                jobs.iter()
                    .filter(|j| j.get("status").and_then(|s| s.as_str()) == Some("running"))
                    .count()
            })
            .unwrap_or(0);
        running_jobs += srv_jobs;

        let srv_calls = dash
            .get("activeCalls")
            .and_then(|v| v.as_array())
            .map(|c| c.len())
            .unwrap_or(0);
        active_calls += srv_calls;

        let mut srv_pending_count = 0usize;
        let mut srv_pending_summary = String::new();
        if let Some(reqs) = dash.get("pendingAccessRequests").and_then(|v| v.as_array()) {
            srv_pending_count = reqs.len();
            pending_access_count += srv_pending_count;
            if let Some(first) = reqs.first() {
                let kind = first.get("kind").and_then(|v| v.as_str()).unwrap_or("access");
                let target = first.get("target").and_then(|v| v.as_str()).unwrap_or("");
                srv_pending_summary = if target.is_empty() {
                    kind.to_string()
                } else {
                    format!("{kind}: {target}")
                };
                if pending_access_summary.is_empty() {
                    pending_access_summary = srv_pending_summary.clone();
                }
            }
        }

        let mut srv_has_plan = false;
        let mut srv_total_steps = 0usize;
        let mut srv_done_steps = 0usize;
        let mut srv_remaining_steps = 0usize;
        let mut srv_blocked_steps = 0usize;
        let mut srv_next_step = String::new();
        let mut srv_plan_updated_at_ms = 0u64;
        let mut srv_plan_session_id = String::new();
        let mut srv_plan_session_title = String::new();
        let mut srv_plan_goal = String::new();
        let mut srv_plan_scopes: Vec<Value> = Vec::new();
        if let Some(plan) = dash.get("plan").and_then(|v| v.as_object()) {
            if plan.get("hasPlan").and_then(|v| v.as_bool()).unwrap_or(false) {
                srv_has_plan = true;
                has_plan = true;
                srv_total_steps = plan.get("totalSteps").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                srv_done_steps = plan.get("doneSteps").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                srv_remaining_steps = plan.get("remainingSteps").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                srv_blocked_steps = plan.get("blockedSteps").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                srv_plan_updated_at_ms = plan.get("updatedAtMs").and_then(|v| v.as_u64()).unwrap_or(0);
                srv_plan_session_id = plan.get("sessionId").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                srv_plan_session_title = plan.get("sessionTitle").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                srv_plan_goal = plan.get("goal").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                if let Some(sc) = plan.get("scopes").and_then(|v| v.as_array()) {
                    srv_plan_scopes = sc.clone();
                }
                if srv_plan_updated_at_ms > plan_updated_at_ms {
                    plan_updated_at_ms = srv_plan_updated_at_ms;
                }
                if plan_session_id.is_empty() && !srv_plan_session_id.is_empty() {
                    plan_session_id = srv_plan_session_id.clone();
                }
                if plan_session_title.is_empty() && !srv_plan_session_title.is_empty() {
                    plan_session_title = srv_plan_session_title.clone();
                }
                if plan_goal.is_empty() && !srv_plan_goal.is_empty() {
                    plan_goal = srv_plan_goal.clone();
                }
                total_steps += srv_total_steps;
                done_steps += srv_done_steps;
                remaining_steps += srv_remaining_steps;
                blocked_steps += srv_blocked_steps;
                if let Some(nxt) = plan.get("nextStepTitle").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                    srv_next_step = nxt.to_string();
                    if next_step_title.is_empty() {
                        next_step_title = srv_next_step.clone();
                    }
                }
            }
        }

        let mut session_titles: Vec<String> = Vec::new();
        let mut active_clients: Vec<String> = Vec::new();
        let mut srv_sessions: Vec<Value> = Vec::new();
        let dash_jobs = dash.get("jobs").and_then(|v| v.as_array());
        let dash_calls = dash.get("activeCalls").and_then(|v| v.as_array());
        let dash_reqs = dash.get("pendingAccessRequests").and_then(|v| v.as_array());
        if let Some(sessions) = dash.get("sessions").and_then(|v| v.as_array()) {
            for s in sessions {
                let s_id = s.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
                let s_title = s.get("title").and_then(|v| v.as_str()).map(str::trim).unwrap_or("");
                let s_focus = s.get("autoFocus").and_then(|v| v.as_str()).map(str::trim).unwrap_or("");
                let s_client = s.get("client").and_then(|v| v.as_str()).map(str::trim).unwrap_or("");
                let s_label = s.get("label").and_then(|v| v.as_str()).map(str::trim).unwrap_or("");
                if !s_title.is_empty() && !session_titles.iter().any(|x| x.eq_ignore_ascii_case(s_title)) {
                    session_titles.push(s_title.to_string());
                }
                if !s_focus.is_empty() && !session_titles.iter().any(|x| x.eq_ignore_ascii_case(s_focus)) {
                    session_titles.push(s_focus.to_string());
                }
                if !s_client.is_empty() && !active_clients.iter().any(|x| x.eq_ignore_ascii_case(s_client)) {
                    active_clients.push(s_client.to_string());
                }
                let s_running_jobs = if !s_id.is_empty() {
                    dash_jobs
                        .map(|jobs| {
                            jobs.iter()
                                .filter(|j| {
                                    j.get("status").and_then(|v| v.as_str()) == Some("running")
                                        && j.get("sessionId").and_then(|v| v.as_str()) == Some(s_id)
                                })
                                .count()
                        })
                        .unwrap_or(0)
                } else {
                    0
                };
                let s_active_calls = if !s_id.is_empty() {
                    let from_calls = dash_calls
                        .map(|calls| {
                            calls
                                .iter()
                                .filter(|c| c.get("sessionId").and_then(|v| v.as_str()) == Some(s_id))
                                .count()
                        })
                        .unwrap_or(0);
                    let from_sess = s.get("active").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                    from_calls.max(from_sess)
                } else {
                    s.get("active").and_then(|v| v.as_u64()).unwrap_or(0) as usize
                };
                let mut s_pending_access = 0usize;
                let mut s_pending_summary = String::new();
                if !s_id.is_empty() {
                    if let Some(reqs) = dash_reqs {
                        for r in reqs {
                            if r.get("sessionId").and_then(|v| v.as_str()) == Some(s_id) {
                                s_pending_access += 1;
                                if s_pending_summary.is_empty() {
                                    let kind = r.get("kind").and_then(|v| v.as_str()).unwrap_or("access");
                                    let target = r.get("target").and_then(|v| v.as_str()).unwrap_or("");
                                    s_pending_summary = if target.is_empty() {
                                        kind.to_string()
                                    } else {
                                        format!("{kind}: {target}")
                                    };
                                }
                            }
                        }
                    }
                }
                if !s_id.is_empty() || !s_title.is_empty() || !s_focus.is_empty() {
                    srv_sessions.push(json!({
                        "id": s_id,
                        "title": s_title,
                        "autoFocus": s_focus,
                        "label": s_label,
                        "client": s_client,
                        "runningJobs": s_running_jobs,
                        "activeCalls": s_active_calls,
                        "pendingAccessCount": s_pending_access,
                        "pendingAccessSummary": s_pending_summary,
                    }));
                }
            }
        }

        let srv_pending_attachments: Vec<Value> = dash
            .get("pendingAttachments")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        pending_attachments_count += srv_pending_attachments.len();

        let srv_folder = dash
            .get("project")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let srv_name = Path::new(&srv_folder)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("")
            .to_string();
        let srv_port = dash.get("port").and_then(|v| v.as_u64()).unwrap_or(0);
        let srv_trust_mode = dash
            .get("trustMode")
            .and_then(|v| v.as_str())
            .map(crate::config::normalize_trust_mode)
            .unwrap_or_else(crate::config::current_trust_mode);

        servers.push(json!({
            "port": srv_port,
            "name": srv_name,
            "folder": srv_folder,
            "trustMode": srv_trust_mode,
            "runningJobs": srv_jobs,
            "activeCalls": srv_calls,
            "pendingAccessCount": srv_pending_count,
            "pendingAccessSummary": srv_pending_summary,
            "pendingAttachments": srv_pending_attachments,
            "hasPlan": srv_has_plan,
            "totalSteps": srv_total_steps,
            "doneSteps": srv_done_steps,
            "remainingSteps": srv_remaining_steps,
            "blockedSteps": srv_blocked_steps,
            "nextStepTitle": srv_next_step,
            "planUpdatedAtMs": srv_plan_updated_at_ms,
            "planSessionId": srv_plan_session_id,
            "planSessionTitle": srv_plan_session_title,
            "planGoal": srv_plan_goal,
            "planScopes": srv_plan_scopes,
            "sessions": srv_sessions,
            "sessionTitles": session_titles,
            "activeClients": active_clients,
        }));
    }

    servers.sort_by_key(|s| s.get("port").and_then(|v| v.as_u64()).unwrap_or(0));
    let global_trust_mode = crate::config::current_trust_mode();

    json!({
        "connectedServers": connected_servers,
        "trustMode": global_trust_mode,
        "runningJobs": running_jobs,
        "activeCalls": active_calls,
        "pendingAccessCount": pending_access_count,
        "pendingAccessSummary": pending_access_summary,
        "pendingAttachmentsCount": pending_attachments_count,
        "hasPlan": has_plan,
        "totalSteps": total_steps,
        "doneSteps": done_steps,
        "remainingSteps": remaining_steps,
        "blockedSteps": blocked_steps,
        "nextStepTitle": next_step_title,
        "planUpdatedAtMs": plan_updated_at_ms,
        "planSessionId": plan_session_id,
        "planSessionTitle": plan_session_title,
        "planGoal": plan_goal,
        "servers": servers,
    })
}

fn enrich_ground_truth_servers(gt: &mut Value, projects_meta: &[Value]) {
    let Some(servers) = gt.get_mut("servers").and_then(|v| v.as_array_mut()) else {
        return;
    };
    for srv in servers.iter_mut() {
        let srv_port = srv.get("port").and_then(|v| v.as_u64()).unwrap_or(0);
        let srv_folder = srv.get("folder").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let meta = projects_meta.iter().find(|p| {
            (srv_port > 0 && p.get("port").and_then(|v| v.as_u64()) == Some(srv_port))
                || (!srv_folder.is_empty()
                    && p.get("folder")
                        .and_then(|v| v.as_str())
                        .is_some_and(|f| f.eq_ignore_ascii_case(&srv_folder)))
        });
        if let (Some(obj), Some(m)) = (srv.as_object_mut(), meta) {
            if obj.get("name").and_then(|v| v.as_str()).unwrap_or("").is_empty() {
                if let Some(nm) = m.get("name").cloned() {
                    obj.insert("name".to_string(), nm);
                }
            }
            if obj.get("folder").and_then(|v| v.as_str()).unwrap_or("").is_empty() {
                if let Some(fld) = m.get("folder").cloned() {
                    obj.insert("folder".to_string(), fld);
                }
            }
            if let Some(icon) = m.get("iconDataUrl").cloned() {
                obj.insert("iconDataUrl".to_string(), icon);
            }
            if let Some(custom) = m.get("hasCustomIcon").cloned() {
                obj.insert("hasCustomIcon".to_string(), custom);
            }
        }
    }
}
const LOOPBACK_SCHEME: &str = "http";
const LOOPBACK_HOST: &str = "127.0.0.1";

/// Determines whether a failed MCP tool call is safe to reconnect & retry.
/// - Pure read-only tools can always retry.
/// - Idempotent write tools (protected by `idempotency_key`) can retry except on timeout.
/// - Non-idempotent side-effect tools (`execute_command`, `git_push`, `undo_change`, `start_job`,
///   `virtual_mouse`, etc.) may ONLY retry when the server rejected the session before executing.
fn should_retry_mcp_error(tool_name: &str, err_msg: &str) -> bool {
    let low = err_msg.to_ascii_lowercase();
    let is_timeout = low.contains("timed out") || low.contains("timeout");
    if !crate::tools::is_side_effect_tool(tool_name) {
        return true;
    }
    if is_timeout {
        return false;
    }
    if crate::tools::is_idempotent_tool(tool_name) {
        return true;
    }
    low.contains("http 404")
        || low.contains("session not found")
        || low.contains("invalid session")
        || low.contains("not initialized")
        || low.contains("unknown session")
}

/// Backend enforcement of bridge execution mode (`auto` | `read_auto` | `manual`)
/// and D-0006 web-tool safety guard (when Google Search / URL Context / Maps is active,
/// side-effect tools require explicit user approval even in `auto` / `full_auto` mode).
fn check_backend_mode_gate(
    mode: &str,
    tool_name: &str,
    user_approved: bool,
    web_tools_active: bool,
) -> Result<(), String> {
    if user_approved {
        return Ok(());
    }
    let m = mode.trim();
    if m == "manual" {
        return Err(format!(
            "Blocked by backend mode 'manual': '{tool_name}' requires explicit user approval"
        ));
    }
    if m == "read_auto" && crate::tools::is_side_effect_tool(tool_name) {
        return Err(format!(
            "Blocked by backend mode 'read_auto': side-effect tool '{tool_name}' requires explicit user approval"
        ));
    }
    if web_tools_active && crate::tools::is_side_effect_tool(tool_name) {
        return Err(format!(
            "Blocked by web-tool safety guard: side-effect tool '{tool_name}' requires explicit user approval while Search/URL Context/Maps is active"
        ));
    }
    Ok(())
}

fn loopback_url(port: u16, path: &str) -> String {
    format!("{LOOPBACK_SCHEME}://{LOOPBACK_HOST}:{port}{path}")
}

fn aistudio_new_chat_url() -> String {
    format!("https://{AISTUDIO_HOST}/prompts/new_chat")
}

/// Extracts an optional `/u/<N>` Google multi-account prefix from an AI Studio or Gemini URL
/// so newly opened Handoff, Swarm, Surface, and Media tabs stay on the caller's Google account.
fn extract_google_account_prefix(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let path = if let Ok(parsed) = url::Url::parse(trimmed) {
        parsed.path().to_string()
    } else {
        trimmed.to_string()
    };
    if let Some(rest) = path.strip_prefix("/u/") {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() && digits.len() <= 2 {
            return format!("/u/{digits}");
        }
    }
    String::new()
}

fn first_google_account_prefix<'a>(urls: impl Iterator<Item = &'a String>) -> String {
    urls.filter(|u| https_host(u).is_some_and(|h| h.ends_with(".google.com")))
        .map(|u| extract_google_account_prefix(u))
        .next()
        .unwrap_or_default()
}

fn sanitize_model_query_id(raw: &str) -> Option<String> {
    let clean: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '-' | '_' | '.'))
        .take(64)
        .collect();
    if clean.is_empty() {
        None
    } else {
        Some(clean)
    }
}

fn build_aistudio_surface_url(surface: &str, account_prefix: &str, model: Option<&str>) -> String {
    let acct = if account_prefix.starts_with("/u/") {
        account_prefix
    } else {
        ""
    };
    let model_q = model
        .and_then(sanitize_model_query_id)
        .map(|m| format!("model={m}"));
    match surface {
        "build" | "apps" | "my_apps" => format!("https://{AISTUDIO_HOST}{acct}/apps"),
        "live" => format!("https://{AISTUDIO_HOST}{acct}/live"),
        "speech" | "tts" => format!("https://{AISTUDIO_HOST}{acct}/generate-speech"),
        "agents" => format!("https://{AISTUDIO_HOST}{acct}/agent-dashboard"),
        "history" | "library" => format!("https://{AISTUDIO_HOST}{acct}/library"),
        "gallery" => format!("https://{AISTUDIO_HOST}{acct}/gallery"),
        "dashboard" | "usage" => format!("https://{AISTUDIO_HOST}{acct}/usage"),
        "gemini" | "gemini_web" => format!("https://{GEMINI_WEB_HOST}{acct}/app"),
        "claude" | "claude_web" => format!("https://{CLAUDE_WEB_HOST}/new"),
        "deepseek" | "deepseek_web" => format!("https://{DEEPSEEK_WEB_HOST}/"),
        "qwen" | "qwen_web" => format!("https://{QWEN_WEB_HOST}/"),
        "compare" => match model_q {
            Some(mq) => format!("https://{AISTUDIO_HOST}{acct}/prompts/new_chat?compare=true&{mq}"),
            None => format!("https://{AISTUDIO_HOST}{acct}/prompts/new_chat?compare=true"),
        },
        _ => match model_q {
            Some(mq) => format!("https://{AISTUDIO_HOST}{acct}/prompts/new_chat?{mq}"),
            None => format!("https://{AISTUDIO_HOST}{acct}/prompts/new_chat"),
        },
    }
}

pub(crate) mod ws;
use ws::*;
mod browser_link;
mod firefox_package;
mod shown_tabs;
pub(crate) use shown_tabs::*;
pub use firefox_package::{build_firefox_package, firefox_package_path};
pub use browser_link::run_browser_link;

mod discovery;
pub use discovery::*;

mod prefs;
pub use prefs::*;
pub mod account_guard;
pub use account_guard::*;
mod windows_cdp;
pub use windows_cdp::*;

// ---- Local MCP Auto-Discovery & Session Hub (Zero Copy-Paste) ----

#[derive(Debug, Clone)]
struct ConnectedProject {
    id: String,
    name: String,
    folder: String,
    port: u16,
    url: String,
    icon_data_url: String,
    has_custom_icon: bool,
    enabled: bool,
    connected: bool,
    session_id: String,
    tools: Vec<Value>,
    instructions: String,
    last_error: String,
}

/// Folder name of a project, the name users know it by.
fn folder_name(folder: &str) -> String {
    Path::new(folder)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("project")
        .to_string()
}

/// Name shown for each running project, in the same order: two folders with the same name get
/// their parent folder (or their port) added, so a name sent back by a page means one project only.
fn display_names(records: &[AdminRecord]) -> Vec<String> {
    let parent = |r: &AdminRecord| {
        Path::new(&r.project)
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string()
    };
    records
        .iter()
        .map(|r| {
            let name = folder_name(&r.project);
            let twins: Vec<&AdminRecord> = records
                .iter()
                .filter(|o| o.port != r.port && folder_name(&o.project).eq_ignore_ascii_case(&name))
                .collect();
            let own = parent(r);
            if twins.is_empty() {
                name
            } else if !own.is_empty() && twins.iter().all(|o| !parent(o).eq_ignore_ascii_case(&own)) {
                format!("{name} ({own})")
            } else {
                format!("{name} (port {})", r.port)
            }
        })
        .collect()
}

/// Runtime wrapper over `AiStudioPrefs` (A1: single source of truth — zero duplicated setting fields).
struct BridgeSettings(AiStudioPrefs);

impl std::ops::Deref for BridgeSettings {
    type Target = AiStudioPrefs;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for BridgeSettings {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Default for BridgeSettings {
    fn default() -> Self {
        Self::from_prefs(&load_aistudio_prefs())
    }
}

impl BridgeSettings {
    fn from_prefs(p: &AiStudioPrefs) -> Self {
        Self(p.clone())
    }

    fn apply_patch(&mut self, patch: &serde_json::Map<String, Value>, persist: bool) {
        let _ = self.0.apply_bridge_patch(patch);
        if persist {
            let _ = save_aistudio_bridge_patch(patch);
        }
    }

    fn to_json(&self) -> Value {
        self.0.bridge_settings_json()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabSessionMode {
    Override,
    TabDedicated,
    Shared,
}

struct LocalMcpBridge {
    client: reqwest::Client,
    projects: HashMap<String, ConnectedProject>,
    disabled_ids: HashSet<String>,
    settings: BridgeSettings,
    prefs_rev: u64,
    rpc_seq: Arc<AtomicU64>,
    tab_titles: HashMap<String, (String, String)>, // tab -> (chat title, project asked)
    tab_synced_titles: HashMap<(String, String), String>,
    tab_sessions: HashMap<(String, String), String>,
    tab_settings_overrides: HashMap<String, serde_json::Map<String, Value>>,
    last_refresh_at: Option<Instant>,
    total_calls: Arc<AtomicU64>,
    status: Option<Arc<Mutex<AiStudioStatus>>>,
    ctrl_tx: Option<mpsc::UnboundedSender<CdpControlCmd>>,
    tab_session_overrides: Arc<Mutex<HashMap<String, (String, String)>>>,
}

async fn mcp_post_with_client(
    client: &reqwest::Client,
    url: &str,
    body: Value,
    session_id: &str,
) -> Result<(String, Value)> {
    let mut req = client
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
        bail!(
            "HTTP {}: {}",
            status.as_u16(),
            text.chars().take(240).collect::<String>()
        );
    }
    let parsed = parse_sse_or_json(&text)?;
    Ok((next_sid, parsed))
}

/// Opening a session is quick; a server that does not answer must not hold up the other tabs.
const CONNECT_PROJECT_TIMEOUT: Duration = Duration::from_secs(10);

async fn connect_project_http(
    client: reqwest::Client,
    rpc_seq: Arc<AtomicU64>,
    url: String,
) -> Result<(String, Vec<Value>, String)> {
    tokio::time::timeout(CONNECT_PROJECT_TIMEOUT, open_project_session(client, rpc_seq, url))
        .await
        .unwrap_or_else(|_| {
            Err(anyhow!("The project server did not answer within {} s.", CONNECT_PROJECT_TIMEOUT.as_secs()))
        })
}

/// Worktree a Swarm worker session must stay in (session id -> worktree name).
fn worker_worktrees() -> &'static Mutex<HashMap<String, String>> {
    static MAP: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

async fn enter_worktree(
    client: &reqwest::Client,
    rpc_seq: &Arc<AtomicU64>,
    url: &str,
    sid: &str,
    name: &str,
) -> Result<()> {
    let body = json!({
        "jsonrpc": "2.0",
        "id": rpc_seq.fetch_add(1, Ordering::Relaxed),
        "method": "tools/call",
        "params": { "name": "manage_worktree", "arguments": { "action": "enter", "name": name } }
    });
    let (_, reply) = mcp_post_with_client(client, url, body, sid).await?;
    if let Some(err) = reply.get("error") {
        bail!("{}", err["message"].as_str().unwrap_or("manage_worktree failed"));
    }
    if reply["result"]["isError"].as_bool().unwrap_or(false) {
        bail!("{}", sanitize_mcp_error(&extract_mcp_text(&reply["result"])));
    }
    worker_worktrees()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(sid.to_string(), name.to_string());
    Ok(())
}

/// Opens the MCP session of one Swarm worker, isolated in its own worktree when asked: only this
/// session is isolated, every other session of the project keeps writing in the project folder.
async fn open_swarm_worker_session(
    client: &reqwest::Client,
    rpc_seq: &Arc<AtomicU64>,
    url: &str,
    isolate: bool,
) -> Result<(String, Option<String>)> {
    let (sid, _, _) = connect_project_http(client.clone(), rpc_seq.clone(), url.to_string()).await?;
    if sid.is_empty() {
        bail!("The project server gave no session.");
    }
    if !isolate {
        return Ok((sid, None));
    }
    let slug = crate::worktree::session_slug(&sid);
    enter_worktree(client, rpc_seq, url, &sid, &slug).await?;
    Ok((sid, Some(slug)))
}

/// New session replacing `old_sid`; a worker goes back to its worktree before anything is written.
async fn reconnect_project_http(
    client: reqwest::Client,
    rpc_seq: Arc<AtomicU64>,
    url: String,
    old_sid: &str,
) -> Result<(String, Vec<Value>, String)> {
    let fresh = connect_project_http(client.clone(), rpc_seq.clone(), url.clone()).await?;
    let worktree = worker_worktrees()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(old_sid)
        .cloned();
    if let Some(name) = worktree {
        enter_worktree(&client, &rpc_seq, &url, &fresh.0, &name).await?;
    }
    Ok(fresh)
}

async fn open_project_session(
    client: reqwest::Client,
    rpc_seq: Arc<AtomicU64>,
    url: String,
) -> Result<(String, Vec<Value>, String)> {
    let init_id = rpc_seq.fetch_add(1, Ordering::Relaxed);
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
    let (sid, body) = mcp_post_with_client(&client, &url, init_body, "").await?;
    if let Some(err) = body.get("error") {
        bail!("{}", err["message"].as_str().unwrap_or("initialize error"));
    }
    let instructions = body["result"]["instructions"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let _ = mcp_post_with_client(
        &client,
        &url,
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized", "params": {} }),
        &sid,
    )
    .await;
    let list_id = rpc_seq.fetch_add(1, Ordering::Relaxed);
    let (sid2, list_body) = mcp_post_with_client(
        &client,
        &url,
        json!({ "jsonrpc": "2.0", "id": list_id, "method": "tools/list", "params": {} }),
        &sid,
    )
    .await?;
    let tools = list_body["result"]["tools"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    Ok((sid2, tools, instructions))
}

fn sanitize_mcp_error(msg: &str) -> String {
    let mut out = String::with_capacity(msg.len());
    let mut rest = msg;
    while let Some(idx) = rest.find("/mcp/") {
        out.push_str(&rest[..idx + 5]);
        out.push_str("[REDACTED]");
        let after = &rest[idx + 5..];
        let skip = after
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
            .unwrap_or(after.len());
        rest = &after[skip..];
    }
    out.push_str(rest);
    out
}

impl LocalMcpBridge {
    #[cfg(test)]
    fn new(total_calls: Arc<AtomicU64>) -> Self {
        Self::with_controls(total_calls, None, None, Arc::new(Mutex::new(HashMap::new())))
    }

    fn with_controls(
        total_calls: Arc<AtomicU64>,
        status: Option<Arc<Mutex<AiStudioStatus>>>,
        ctrl_tx: Option<mpsc::UnboundedSender<CdpControlCmd>>,
        tab_session_overrides: Arc<Mutex<HashMap<String, (String, String)>>>,
    ) -> Self {
        let client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(5))
            .pool_max_idle_per_host(8)
            .timeout(Duration::from_secs(180))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            client,
            projects: HashMap::new(),
            disabled_ids: HashSet::new(),
            settings: BridgeSettings::default(),
            prefs_rev: AISTUDIO_PREFS_REV.load(Ordering::Relaxed),
            rpc_seq: Arc::new(AtomicU64::new(1)),
            tab_titles: HashMap::new(),
            tab_synced_titles: HashMap::new(),
            tab_sessions: HashMap::new(),
            tab_settings_overrides: HashMap::new(),
            last_refresh_at: None,
            total_calls,
            status,
            ctrl_tx,
            tab_session_overrides,
        }
    }

    fn cleanup_tab(&mut self, cdp_sid: &str) {
        if cdp_sid.is_empty() {
            return;
        }
        self.tab_sessions.retain(|(tab, _), _| tab != cdp_sid);
        self.tab_titles.remove(cdp_sid);
        self.tab_synced_titles.retain(|(tab, _), _| tab != cdp_sid);
        self.tab_settings_overrides.remove(cdp_sid);
    }

    /// Sends the chat title of a tab to the sessions that do not have it yet, in the background.
    /// Without a session yet nothing is marked as sent: the first tool call sends it.
    fn sync_chat_title(&mut self, cdp_sid: &str) {
        let Some((title, req_proj)) = self.tab_titles.get(cdp_sid).cloned() else {
            return;
        };
        let matching: Vec<(String, String)> = self
            .projects
            .values()
            .filter(|p| {
                p.enabled
                    && p.connected
                    && (req_proj.is_empty() || p.name.to_ascii_lowercase() == req_proj)
                    && p.tools.iter().any(|t| t["name"] == "set_session_title")
            })
            .map(|p| (p.id.clone(), p.url.clone()))
            .collect();
        for (pid, url) in matching {
            let (sid, _) = self.effective_session_id(cdp_sid, &pid);
            let key = (cdp_sid.to_string(), pid);
            if sid.is_empty() || self.tab_synced_titles.get(&key) == Some(&title) {
                continue;
            }
            self.tab_synced_titles.insert(key, title.clone());
            let client = self.client.clone();
            let payload = json!({
                "jsonrpc": "2.0",
                "id": self.rpc_seq.fetch_add(1, Ordering::Relaxed),
                "method": "tools/call",
                "params": { "name": "set_session_title", "arguments": { "title": title } }
            });
            tokio::spawn(async move {
                let _ = mcp_post_with_client(&client, &url, payload, &sid).await;
            });
        }
    }

    fn effective_settings_for_tab(&self, cdp_sid: &str) -> BridgeSettings {
        let mut eff = BridgeSettings::from_prefs(&self.settings.0);
        if !cdp_sid.is_empty() {
            if let Some(ov) = self.tab_settings_overrides.get(cdp_sid) {
                eff.apply_patch(ov, false);
            }
        }
        eff
    }

    fn effective_session_id(&self, cdp_sid: &str, proj_id: &str) -> (String, TabSessionMode) {
        if !cdp_sid.is_empty() {
            if let Ok(map) = self.tab_session_overrides.lock() {
                if let Some((bound_pid, bound_sid)) = map.get(cdp_sid) {
                    if bound_pid == proj_id && !bound_sid.is_empty() {
                        return (bound_sid.clone(), TabSessionMode::Override);
                    }
                }
            }
            let dedicated = self
                .tab_sessions
                .get(&(cdp_sid.to_string(), proj_id.to_string()))
                .cloned()
                .unwrap_or_default();
            return (dedicated, TabSessionMode::TabDedicated);
        }
        let shared = self
            .projects
            .get(proj_id)
            .map(|p| p.session_id.clone())
            .unwrap_or_default();
        (shared, TabSessionMode::Shared)
    }

    fn update_session_id(&mut self, cdp_sid: &str, proj_id: &str, mode: TabSessionMode, new_sid: String) {
        if new_sid.is_empty() {
            return;
        }
        if let Some(status) = self.status.as_ref().filter(|_| !cdp_sid.is_empty()) {
            status.lock().unwrap_or_else(|e| e.into_inner()).page_agents.insert(cdp_sid.to_string(), new_sid.clone());
        }
        match mode {
            TabSessionMode::Override if !cdp_sid.is_empty() => {
                if let Ok(mut map) = self.tab_session_overrides.lock() {
                    map.insert(cdp_sid.to_string(), (proj_id.to_string(), new_sid));
                }
            }
            TabSessionMode::TabDedicated if !cdp_sid.is_empty() => {
                self.tab_sessions
                    .insert((cdp_sid.to_string(), proj_id.to_string()), new_sid);
            }
            _ => {
                if let Some(p) = self.projects.get_mut(proj_id) {
                    p.session_id = new_sid;
                }
            }
        }
    }

    fn state_version_for_tab(&self, cdp_sid: &str) -> String {
        let mut list: Vec<&ConnectedProject> = self.projects.values().collect();
        list.sort_by_key(|p| p.port);
        let eff_settings = self.effective_settings_for_tab(cdp_sid);
        let mut sig = eff_settings.0.bridge_settings_sig();
        for p in list {
            sig.push_str(&format!(
                ";{}:{}:{}:{}:{}:{}:{}:{}",
                p.id,
                p.name,
                p.folder,
                p.enabled,
                p.connected,
                p.tools.len(),
                p.instructions.len(),
                p.last_error
            ));
        }
        // FNV-1a 64-bit hex fingerprint
        let mut h: u64 = 0xcbf29ce484222325;
        for b in sig.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        format!("{h:016x}")
    }

    async fn refresh_projects_if_stale(&mut self, max_age: Duration) {
        if !self.projects.is_empty() {
            if let Some(t) = self.last_refresh_at {
                if t.elapsed() < max_age {
                    return;
                }
            }
        }
        self.refresh_projects(false).await;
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
        self.refresh_projects_from(Self::list_live_admin_records(), force_reconnect).await;
    }

    async fn refresh_projects_from(&mut self, live: Vec<AdminRecord>, force_reconnect: bool) {
        let names: HashMap<u16, String> =
            live.iter().map(|r| r.port).zip(display_names(&live)).collect();

        // Fetch /api/dashboard for all live instances concurrently.
        let mut dash_set: tokio::task::JoinSet<(AdminRecord, Option<String>)> = tokio::task::JoinSet::new();
        for rec in live {
            let client = self.client.clone();
            dash_set.spawn(async move {
                let dash_url = loopback_url(rec.port, "/api/dashboard");
                let local_url = match client
                    .get(&dash_url)
                    .header("X-Easy-Mcp-Admin", &rec.admin)
                    .timeout(Duration::from_millis(1200))
                    .send()
                    .await
                {
                    Ok(resp) => resp
                        .json::<Value>()
                        .await
                        .ok()
                        .and_then(|val| val["localMcpUrl"].as_str().map(|s| s.trim().to_string()))
                        .filter(|s| !s.is_empty()),
                    Err(_) => None,
                };
                (rec, local_url)
            });
        }

        let mut live_ids = HashSet::new();
        let mut to_connect: Vec<(String, String)> = Vec::new();

        while let Some(joined) = dash_set.join_next().await {
            let Ok((rec, answered)) = joined else {
                continue;
            };
            let name = names.get(&rec.port).cloned().unwrap_or_else(|| folder_name(&rec.project));
            let id = format!("local_{}", rec.port);
            // A running server that does not answer stays listed: dropping it would make the only
            // other project the implicit target of the next call.
            if answered.is_none() && listening_pid(rec.port) != Some(rec.pid) {
                continue;
            }
            let frozen = answered.is_none();
            let local_url = answered
                .or_else(|| self.projects.get(&id).map(|p| p.url.clone()))
                .unwrap_or_default();
            live_ids.insert(id.clone());
            let enabled = !self.disabled_ids.contains(&id);

            let needs_connect = match self.projects.get(&id) {
                Some(p) => force_reconnect || !p.connected || p.url != local_url || p.tools.is_empty(),
                None => true,
            };

            let (icon_data_url, has_custom_icon) =
                crate::icon::project_icon_data_url_with_flag(Path::new(&rec.project));
            let entry = self.projects.entry(id.clone()).or_insert_with(|| ConnectedProject {
                id: id.clone(),
                name: name.clone(),
                folder: rec.project.clone(),
                port: rec.port,
                url: local_url.clone(),
                icon_data_url: icon_data_url.clone(),
                has_custom_icon,
                enabled,
                connected: false,
                session_id: String::new(),
                tools: Vec::new(),
                instructions: String::new(),
                last_error: String::new(),
            });
            entry.name = name;
            entry.folder = rec.project;
            entry.url = local_url.clone();
            entry.icon_data_url = icon_data_url;
            entry.has_custom_icon = has_custom_icon;
            entry.enabled = enabled;
            if frozen {
                entry.connected = false;
                entry.last_error = "The project server is running but does not answer.".to_string();
                continue;
            }

            if enabled && needs_connect {
                to_connect.push((id, local_url));
            }
        }
        self.projects.retain(|k, _| live_ids.contains(k));

        // Connect all newly discovered or stale projects in parallel.
        if !to_connect.is_empty() {
            let mut conn_set: tokio::task::JoinSet<(String, Result<(String, Vec<Value>, String)>)> =
                tokio::task::JoinSet::new();
            for (id, url) in to_connect {
                let c = self.client.clone();
                let seq = self.rpc_seq.clone();
                conn_set.spawn(async move { (id, connect_project_http(c, seq, url).await) });
            }
            while let Some(res) = conn_set.join_next().await {
                if let Ok((id, outcome)) = res {
                    if let Some(p) = self.projects.get_mut(&id) {
                        match outcome {
                            Ok((sid, tools, instructions)) => {
                                p.session_id = sid;
                                p.tools = tools;
                                p.instructions = instructions;
                                p.connected = true;
                                p.last_error.clear();
                            }
                            Err(e) => {
                                p.connected = false;
                                p.last_error = e.to_string();
                            }
                        }
                    }
                }
            }
        }
        self.last_refresh_at = Some(Instant::now());
    }

    async fn mcp_post(&self, url: &str, body: Value, session_id: &str) -> Result<(String, Value)> {
        mcp_post_with_client(&self.client, url, body, session_id).await
    }

    async fn connect_project(&mut self, id: &str) {
        let Some(url) = self.projects.get(id).map(|p| p.url.clone()) else {
            return;
        };
        let outcome = connect_project_http(self.client.clone(), self.rpc_seq.clone(), url).await;
        if let Some(p) = self.projects.get_mut(id) {
            match outcome {
                Ok((sid, tools, instructions)) => {
                    p.session_id = sid;
                    p.tools = tools;
                    p.instructions = instructions;
                    p.connected = true;
                    p.last_error.clear();
                }
                Err(e) => {
                    p.connected = false;
                    p.last_error = e.to_string();
                }
            }
        }
    }

    async fn call_tool_for_tab(
        &mut self,
        cdp_sid: &str,
        proj_id: &str,
        tool_name: &str,
        args: Value,
    ) -> (bool, u64, String, String) {
        let (ok, ms, text, error, _images) = self
            .call_tool_rich_for_tab(cdp_sid, proj_id, tool_name, args)
            .await;
        (ok, ms, text, error)
    }

    /// Same as `call_tool_for_tab`, plus the image blocks of the result (`{mimeType, data}`), attached to the AI Studio reply.
    async fn call_tool_rich_for_tab(
        &mut self,
        cdp_sid: &str,
        proj_id: &str,
        tool_name: &str,
        args: Value,
    ) -> (bool, u64, String, String, Vec<Value>) {
        let t0 = Instant::now();
        let url = match self.projects.get(proj_id) {
            Some(p) if p.connected => p.url.clone(),
            Some(_) => {
                self.connect_project(proj_id).await;
                match self.projects.get(proj_id) {
                    Some(p) if p.connected => p.url.clone(),
                    Some(p) => return (false, 0, String::new(), format!("Disconnected: {}", p.last_error), Vec::new()),
                    None => return (false, 0, String::new(), "Project not found".to_string(), Vec::new()),
                }
            }
            None => return (false, 0, String::new(), "Project not found".to_string(), Vec::new()),
        };
        let (mut sid, sess_mode) = self.effective_session_id(cdp_sid, proj_id);
        if sid.is_empty() && sess_mode == TabSessionMode::TabDedicated {
            if let Ok((new_sid, _, _)) =
                connect_project_http(self.client.clone(), self.rpc_seq.clone(), url.clone()).await
            {
                self.update_session_id(cdp_sid, proj_id, sess_mode, new_sid.clone());
                sid = new_sid;
            }
        }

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
            Err(first_err) => {
                let err_txt = format!("{first_err:#}");
                if !should_retry_mcp_error(tool_name, &err_txt) {
                    Err(first_err)
                } else if sess_mode != TabSessionMode::Shared {
                    match reconnect_project_http(self.client.clone(), self.rpc_seq.clone(), url.clone(), &sid).await {
                        Ok((sid2, _, _)) => {
                            self.update_session_id(cdp_sid, proj_id, sess_mode, sid2.clone());
                            self.mcp_post(&url, payload, &sid2).await
                        }
                        Err(e) => Err(e),
                    }
                } else {
                    self.connect_project(proj_id).await;
                    let sid2 = self.projects.get(proj_id).map(|p| p.session_id.clone()).unwrap_or_default();
                    self.mcp_post(&url, payload, &sid2).await
                }
            }
        };
        let ms = t0.elapsed().as_millis() as u64;
        self.total_calls.fetch_add(1, Ordering::Relaxed);

        match res {
            Ok((next_sid, body)) => {
                if !next_sid.is_empty() {
                    self.update_session_id(cdp_sid, proj_id, sess_mode, next_sid);
                }
                if let Some(err) = body.get("error") {
                    let msg = sanitize_mcp_error(err["message"].as_str().unwrap_or("MCP error"));
                    return (false, ms, String::new(), msg, Vec::new());
                }
                let result_obj = &body["result"];
                let is_err = result_obj["isError"].as_bool().unwrap_or(false);
                let text = extract_mcp_text(result_obj);
                if is_err {
                    (false, ms, String::new(), sanitize_mcp_error(&text), Vec::new())
                } else {
                    (true, ms, text, String::new(), extract_mcp_images(result_obj))
                }
            }
            Err(e) => (false, ms, String::new(), sanitize_mcp_error(&e.to_string()), Vec::new()),
        }
    }

    fn resolve_project_id(&self, requested_name: &str) -> Result<(String, String), String> {
        self.resolve_project_id_for_tool(requested_name, true)
    }

    fn resolve_project_id_for_tool(
        &self,
        requested_name: &str,
        allow_partial: bool,
    ) -> Result<(String, String), String> {
        let mut enabled: Vec<&ConnectedProject> = self.projects.values().filter(|p| p.enabled).collect();
        enabled.sort_by_key(|p| p.port);
        if enabled.is_empty() {
            return Err("No active rebound-mcp project running.".to_string());
        }
        let req = requested_name.trim().to_lowercase();
        if req.is_empty() {
            if enabled.len() == 1 {
                return Ok((enabled[0].id.clone(), enabled[0].name.clone()));
            }
            let names: Vec<&str> = enabled.iter().map(|p| p.name.as_str()).collect();
            return Err(format!(
                "Multiple active projects ({}). Specify \"project\" explicitly.",
                names.join(", ")
            ));
        }
        for by_folder in [false, true] {
            let exact: Vec<&&ConnectedProject> = enabled
                .iter()
                .filter(|p| if by_folder { folder_name(&p.folder).to_lowercase() == req } else { p.name.to_lowercase() == req })
                .collect();
            match exact.as_slice() {
                [] => {}
                [p] => return Ok((p.id.clone(), p.name.clone())),
                many => {
                    let choices: Vec<String> = many.iter().map(|p| format!("{} [{}]", p.name, p.folder)).collect();
                    return Err(format!(
                        "Several active projects are named \"{requested_name}\": {}. Use the full name shown in the list.",
                        choices.join(", ")
                    ));
                }
            }
        }
        if allow_partial {
            let partials: Vec<&ConnectedProject> = enabled
                .iter()
                .copied()
                .filter(|p| p.name.to_lowercase().contains(&req))
                .collect();
            if partials.len() == 1 {
                return Ok((partials[0].id.clone(), partials[0].name.clone()));
            }
            if partials.len() > 1 {
                let names: Vec<&str> = partials.iter().map(|p| p.name.as_str()).collect();
                return Err(format!(
                    "Ambiguous project \"{requested_name}\" matches: {}",
                    names.join(", ")
                ));
            }
        }
        let names: Vec<&str> = enabled.iter().map(|p| p.name.as_str()).collect();
        Err(format!("Unknown project \"{requested_name}\". Active projects: {}", names.join(", ")))
    }

    /// Project named by a page message, or the only active one; never an arbitrary pick.
    fn project_for_msg(&self, msg: &Value, allow_partial: bool) -> Result<ConnectedProject, String> {
        let pid = match msg["projectId"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => id.to_string(),
            None => {
                self.resolve_project_id_for_tool(msg["project"].as_str().unwrap_or(""), allow_partial)?
                    .0
            }
        };
        self.projects
            .get(&pid)
            .cloned()
            .ok_or_else(|| format!("Project {pid} is no longer running."))
    }

    fn build_state_json_for_tab(&self, cdp_sid: &str) -> Value {
        let mut list: Vec<&ConnectedProject> = self.projects.values().collect();
        list.sort_by_key(|p| p.port);
        let eff_settings = self.effective_settings_for_tab(cdp_sid);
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
                    "iconDataUrl": if p.icon_data_url.is_empty() { crate::icon::default_icon_data_url() } else { p.icon_data_url.clone() },
                    "hasCustomIcon": p.has_custom_icon,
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
            "stateVersion": self.state_version_for_tab(cdp_sid),
            "defaultIconDataUrl": crate::icon::default_icon_data_url(),
            "projects": proj_json,
            "toolsByProject": Value::Object(tools_map),
            "instructionsByProject": Value::Object(inst_map),
            "settings": eff_settings.to_json(),
            "systemPrompt": "",
        })
    }

    /// Reads a `SPAWN_SWARM` message; the launch itself runs without the bridge lock.
    async fn swarm_request(
        &mut self,
        cdp_sid: &str,
        msg: &Value,
    ) -> Result<(mpsc::UnboundedSender<CdpControlCmd>, SwarmRequest), String> {
        self.refresh_projects_if_stale(Duration::from_secs(5)).await;
        let Some(tx) = self.ctrl_tx.clone() else {
            return Err("Multi-tab Swarm requires Direct CDP mode.".to_string());
        };
        let req_proj = msg["project"].as_str().unwrap_or("").trim();
        let (pid, proj_name) = self.resolve_project_id_for_tool(req_proj, false)?;
        let proj_folder = self.projects.get(&pid).map(|p| p.folder.clone()).unwrap_or_default();
        let goal = msg["goal"].as_str().unwrap_or("").trim().to_string();
        let use_worktrees = msg["useWorktrees"].as_bool().unwrap_or(true);
        let open_compare = msg["openCompare"].as_bool().unwrap_or(false);
        let auto_submit = msg
            .get("autoSubmit")
            .and_then(|v| v.as_bool())
            .unwrap_or(self.settings.auto_submit_seed);
        let profile = msg
            .get("profile")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                if self.settings.default_profile.is_empty() {
                    None
                } else {
                    Some(self.settings.default_profile.clone())
                }
            });
        let raw_tasks = msg["tasks"].as_array().cloned().unwrap_or_default();
        let mut tasks: Vec<(String, String)> = Vec::new();
        for (idx, item) in raw_tasks.iter().take(10).enumerate() {
            if let Some(s) = item.as_str() {
                if !s.trim().is_empty() {
                    tasks.push((format!("Worker-{}", idx + 1), s.trim().to_string()));
                }
            } else if let Some(obj) = item.as_object() {
                let t = obj.get("task").and_then(|v| v.as_str()).unwrap_or("").trim();
                if !t.is_empty() {
                    let role = obj
                        .get("role")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("Worker-{}", idx + 1));
                    tasks.push((role, t.to_string()));
                }
            }
        }
        let account_prefix = msg
            .get("sourceUrl")
            .and_then(|v| v.as_str())
            .map(extract_google_account_prefix)
            .unwrap_or_default();
        let model_opt = msg
            .get("model")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if tasks.is_empty() {
            return Err("Provide at least one worker task for Swarm.".to_string());
        }
        let req = SwarmRequest {
            proj_name,
            proj_folder,
            goal,
            tasks,
            use_worktrees,
            open_compare,
            auto_submit,
            profile,
            account_prefix,
            model: model_opt,
            opener: cdp_sid.to_string(),
        };
        Ok((tx, req))
    }

    #[cfg(test)]
    async fn handle_ui_msg(&mut self, msg: &Value) -> Value {
        self.handle_ui_msg_for_tab("", msg).await
    }

    async fn handle_ui_msg_for_tab(&mut self, cdp_sid: &str, msg: &Value) -> Value {
        let kind = msg.get("type").and_then(|v| v.as_str()).unwrap_or("");
        match kind {
            "GET_STATE" => {
                self.refresh_projects_if_stale(Duration::from_secs(2)).await;
                let rev = AISTUDIO_PREFS_REV.load(Ordering::Relaxed);
                if rev != self.prefs_rev {
                    self.settings = BridgeSettings::from_prefs(&load_aistudio_prefs());
                    self.prefs_rev = rev;
                }
                let known = msg.get("knownVersion").and_then(|v| v.as_str()).unwrap_or("");
                let cur_ver = self.state_version_for_tab(cdp_sid);
                if !known.is_empty() && known == cur_ver {
                    return json!({ "ok": true, "unchanged": true, "stateVersion": cur_ver });
                }
                json!({ "ok": true, "state": self.build_state_json_for_tab(cdp_sid) })
            }
            "CONNECT_ALL" => {
                self.refresh_projects(true).await;
                json!({ "ok": true, "state": self.build_state_json_for_tab(cdp_sid) })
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
                json!({ "ok": true, "state": self.build_state_json_for_tab(cdp_sid) })
            }
            "SET_SETTINGS" => {
                if let Some(patch) = msg.get("patch").and_then(|v| v.as_object()) {
                    let persist = msg.get("persist").and_then(|v| v.as_bool()).unwrap_or(true);
                    if persist || cdp_sid.is_empty() {
                        self.settings.apply_patch(patch, persist);
                        if persist {
                            self.prefs_rev = AISTUDIO_PREFS_REV.load(Ordering::Relaxed);
                            if !cdp_sid.is_empty() {
                                if let Some(ov) = self.tab_settings_overrides.get_mut(cdp_sid) {
                                    for k in patch.keys() {
                                        ov.remove(k);
                                    }
                                    if ov.is_empty() {
                                        self.tab_settings_overrides.remove(cdp_sid);
                                    }
                                }
                            }
                        }
                    } else {
                        let entry = self
                            .tab_settings_overrides
                            .entry(cdp_sid.to_string())
                            .or_default();
                        for (k, v) in patch {
                            entry.insert(k.clone(), v.clone());
                        }
                    }
                }
                json!({ "ok": true, "state": self.build_state_json_for_tab(cdp_sid) })
            }
            "SET_CHAT_TITLE" => {
                let title = msg["title"].as_str().unwrap_or("").trim().chars().take(80).collect::<String>();
                let req_proj = msg["project"].as_str().unwrap_or("").trim().to_ascii_lowercase();
                if !title.is_empty() {
                    self.tab_titles.insert(cdp_sid.to_string(), (title, req_proj));
                    self.sync_chat_title(cdp_sid);
                }
                json!({ "ok": true })
            }
            "UNDO_LAST" => {
                self.refresh_projects_if_stale(Duration::from_secs(5)).await;
                let (pid, pname) = match self.project_for_msg(msg, false) {
                    Ok(p) => (p.id, p.name),
                    Err(e) => return json!({ "ok": false, "error": e }),
                };
                let (ok, ms, text, error) = self.call_tool_for_tab(cdp_sid, &pid, "undo_change", json!({})).await;
                json!({ "ok": ok, "project": pname, "ms": ms, "text": text, "error": error })
            }
            "GET_GEMINI_SCHEMA" => {
                self.refresh_projects_if_stale(Duration::from_secs(5)).await;
                let wanted: Option<HashSet<String>> = msg
                    .get("projectIds")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(str::to_string))
                            .collect()
                    })
                    .filter(|s: &HashSet<String>| !s.is_empty());
                let mut selected: Vec<&ConnectedProject> = self
                    .projects
                    .values()
                    .filter(|p| {
                        p.enabled
                            && p.connected
                            && wanted.as_ref().map(|w| w.contains(&p.id)).unwrap_or(true)
                    })
                    .collect();
                selected.sort_by_key(|p| p.port);
                if selected.is_empty() {
                    return json!({ "ok": false, "error": "No connected project." });
                }
                let project_names: Vec<String> = selected.iter().map(|p| p.name.clone()).collect();
                let mut seen_names: HashSet<String> = HashSet::new();
                let mut merged_tools: Vec<Value> = Vec::new();
                for p in selected {
                    for t in &p.tools {
                        let nm = t["name"].as_str().unwrap_or("").to_string();
                        if !nm.is_empty() && seen_names.insert(nm) {
                            merged_tools.push(t.clone());
                        }
                    }
                }
                json!({
                    "ok": true,
                    "tools": merged_tools,
                    "projectNames": project_names,
                    "count": merged_tools.len(),
                })
            }
            "BUILD_CONTEXT_PACK" => {
                self.refresh_projects_if_stale(Duration::from_secs(5)).await;
                let max_chars = msg
                    .get("maxChars")
                    .and_then(|v| v.as_u64())
                    .map(|n| (n as usize).clamp(16_000, 400_000))
                    .unwrap_or(180_000);
                let wanted_ids: Option<HashSet<String>> = msg
                    .get("projectIds")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                    .filter(|s: &HashSet<String>| !s.is_empty());
                let mut targets: Vec<(String, PathBuf)> = self
                    .projects
                    .values()
                    .filter(|p| {
                        p.enabled
                            && p.connected
                            && !p.folder.is_empty()
                            && wanted_ids.as_ref().map(|w| w.contains(&p.id)).unwrap_or(true)
                    })
                    .map(|p| (p.name.clone(), PathBuf::from(&p.folder)))
                    .collect();
                targets.sort_by(|a, b| a.0.cmp(&b.0));
                if targets.is_empty() {
                    return json!({ "ok": false, "error": "No connected project selected for Context Pack." });
                }
                let res = tokio::task::spawn_blocking(move || build_multi_repo_context_pack(&targets, max_chars))
                    .await
                    .unwrap_or_else(|e| Err(anyhow!("Context Pack task failed: {e}")));
                match res {
                    Ok(v) => v,
                    Err(e) => json!({ "ok": false, "error": e.to_string() }),
                }
            }
            "GET_LATEST_STUDIO_MEDIA" => {
                let res = tokio::task::spawn_blocking(collect_latest_studio_media)
                    .await
                    .unwrap_or_else(|e| Err(anyhow!("Studio media lookup failed: {e}")));
                match res {
                    Ok(v) => v,
                    Err(e) => json!({ "ok": false, "error": e.to_string() }),
                }
            }
            "REPORT_TELEMETRY" => {
                if let Some(ref status_arc) = self.status {
                    let mut st = status_arc.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(t) = msg.get("telemetry") {
                        let snap = TelemetrySnapshot {
                            prompt_tokens: t["promptTokens"].as_u64().unwrap_or(st.telemetry.prompt_tokens),
                            output_tokens: t["outputTokens"].as_u64().unwrap_or(st.telemetry.output_tokens),
                            thoughts_tokens: t["thoughtsTokens"].as_u64().unwrap_or(st.telemetry.thoughts_tokens),
                            total_tokens: t["totalTokens"].as_u64().unwrap_or(st.telemetry.total_tokens),
                            context_window: t["contextWindow"].as_u64().filter(|&n| n > 0).unwrap_or(1_048_576),
                            finish_reason: t["finishReason"].as_str().unwrap_or(&st.telemetry.finish_reason).to_string(),
                            model: t["model"].as_str().unwrap_or(&st.telemetry.model).to_string(),
                            updated_at_ms: chrono::Utc::now().timestamp_millis() as u64,
                        };
                        st.telemetry = snap;
                    }
                }
                json!({ "ok": true })
            }
            "LIST_PROJECT_FILES" => {
                self.refresh_projects_if_stale(Duration::from_secs(5)).await;
                let limit = msg
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .map(|n| (n as usize).clamp(20, 600))
                    .unwrap_or(400);
                let (proj_name, folder) = match self.project_for_msg(msg, true) {
                    Ok(p) => (p.name, PathBuf::from(p.folder)),
                    Err(e) => return json!({ "ok": false, "files": [], "error": e }),
                };
                let res = tokio::task::spawn_blocking(move || {
                    let mut files = Vec::new();
                    let skip_dirs = [".git", "node_modules", "target", ".rebound-worktrees", "dist", "build", ".next", "__pycache__", ".venv", "venv"];
                    for entry in walkdir::WalkDir::new(&folder)
                        .max_depth(6)
                        .into_iter()
                        .filter_entry(|e| {
                            if e.depth() == 0 {
                                return true;
                            }
                            let name = e.file_name().to_string_lossy();
                            !(e.file_type().is_dir() && skip_dirs.iter().any(|s| name.eq_ignore_ascii_case(s)))
                        })
                        .flatten()
                    {
                        if entry.file_type().is_file() {
                            if let Ok(rel) = entry.path().strip_prefix(&folder) {
                                files.push(rel.to_string_lossy().replace('\\', "/"));
                                if files.len() >= limit {
                                    break;
                                }
                            }
                        }
                    }
                    files.sort();
                    files
                })
                .await
                .unwrap_or_default();
                json!({ "ok": true, "project": proj_name, "files": res })
            }
            "GET_HANDOFF_SNAPSHOT" => {
                self.refresh_projects_if_stale(Duration::from_secs(5)).await;
                let proj = match self.project_for_msg(msg, true) {
                    Ok(p) => p,
                    Err(e) => return json!({ "ok": false, "error": e }),
                };
                let (sid, _mode) = self.effective_session_id(cdp_sid, &proj.id);
                let client = self.client.clone();
                let url = proj.url.clone();
                let folder = PathBuf::from(&proj.folder);
                let seq = self.rpc_seq.clone();
                let plan_fut = async move {
                    let id = seq.fetch_add(1, Ordering::Relaxed);
                    let payload = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "method": "tools/call",
                        "params": { "name": "plan_manage", "arguments": { "action": "get" } }
                    });
                    match mcp_post_with_client(&client, &url, payload, &sid).await {
                        Ok((_, v)) => extract_mcp_text(&v["result"]),
                        Err(_) => String::new(),
                    }
                };
                let git_fut = tokio::task::spawn_blocking(move || {
                    let run_git = |args: &[&str]| -> String {
                        // Same checks as the git tools: a project's settings cannot start a program here.
                        crate::security::run_host_git(&folder, args, false)
                            .map(|o| o.trim().to_string())
                            .unwrap_or_default()
                    };
                    (run_git(&["status", "--short", "--branch"]), run_git(&["diff", "--stat"]))
                });
                let (plan_txt, git_res) = tokio::join!(plan_fut, git_fut);
                let (git_status, git_diff_stat) = git_res.unwrap_or_default();
                json!({
                    "ok": true,
                    "project": proj.name,
                    "folder": proj.folder,
                    "plan": plan_txt,
                    "gitStatus": git_status,
                    "gitDiffStat": git_diff_stat,
                })
            }
            "BUILD_ONESHOT_PACK" => {
                self.refresh_projects_if_stale(Duration::from_secs(5)).await;
                let proj = match self.project_for_msg(msg, true) {
                    Ok(p) => p,
                    Err(e) => return json!({ "ok": false, "error": e }),
                };
                let (sid, _mode) = self.effective_session_id(cdp_sid, &proj.id);
                let mut unique_paths: Vec<String> = Vec::new();
                if let Some(arr) = msg.get("paths").and_then(|v| v.as_array()) {
                    for raw in arr {
                        let clean = raw
                            .as_str()
                            .unwrap_or("")
                            .trim()
                            .trim_start_matches('@')
                            .to_string();
                        if !clean.is_empty()
                            && !unique_paths.iter().any(|p| p.eq_ignore_ascii_case(&clean))
                            && unique_paths.len() < 8
                        {
                            unique_paths.push(clean);
                        }
                    }
                }
                let client = self.client.clone();
                let url = proj.url.clone();
                let folder = PathBuf::from(&proj.folder);
                let seq = self.rpc_seq.clone();
                let sid_plan = sid.clone();
                let client_plan = client.clone();
                let url_plan = url.clone();
                let seq_plan = seq.clone();
                let plan_fut = async move {
                    let id = seq_plan.fetch_add(1, Ordering::Relaxed);
                    let payload = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "method": "tools/call",
                        "params": { "name": "plan_manage", "arguments": { "action": "get" } }
                    });
                    match mcp_post_with_client(&client_plan, &url_plan, payload, &sid_plan).await {
                        Ok((_, v)) => extract_mcp_text(&v["result"]),
                        Err(_) => String::new(),
                    }
                };
                let git_fut = tokio::task::spawn_blocking(move || {
                    let run_git = |args: &[&str]| -> String {
                        // Same checks as the git tools: a project's settings cannot start a program here.
                        crate::security::run_host_git(&folder, args, false)
                            .map(|o| o.trim().to_string())
                            .unwrap_or_default()
                    };
                    let rules = crate::config::current_rules_for_project(&folder);
                    let diff_txt = readable_git_diff(&run_git(&["diff"]), &folder, &rules)
                        .lines()
                        .take(80)
                        .collect::<Vec<_>>()
                        .join("\n");
                    (run_git(&["status", "--short", "--branch"]), diff_txt)
                });
                let files_fut = async move {
                    let mut ok_files: Vec<Value> = Vec::new();
                    let mut failed_files: Vec<Value> = Vec::new();
                    for path in unique_paths {
                        let id = seq.fetch_add(1, Ordering::Relaxed);
                        let payload = json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "method": "tools/call",
                            "params": {
                                "name": "read_file",
                                "arguments": { "path": path, "offset": 1, "limit": 220 }
                            }
                        });
                        match mcp_post_with_client(&client, &url, payload, &sid).await {
                            Ok((_, v)) => {
                                let is_err = v["result"]["isError"].as_bool().unwrap_or(false)
                                    || v.get("error").is_some();
                                let txt = extract_mcp_text(&v["result"]);
                                if is_err || txt.is_empty() {
                                    failed_files.push(json!({
                                        "path": path,
                                        "error": if txt.is_empty() { "read failed" } else { txt.as_str() }
                                    }));
                                } else {
                                    ok_files.push(json!({
                                        "path": path,
                                        "ok": true,
                                        "content": txt
                                    }));
                                }
                            }
                            Err(e) => {
                                failed_files.push(json!({
                                    "path": path,
                                    "error": sanitize_mcp_error(&e.to_string())
                                }));
                            }
                        }
                    }
                    (ok_files, failed_files)
                };
                let (plan_txt, git_res, (ok_files, failed_files)) =
                    tokio::join!(plan_fut, git_fut, files_fut);
                let (git_status, git_diff_stat) = git_res.unwrap_or_default();
                json!({
                    "ok": true,
                    "project": proj.name,
                    "folder": proj.folder,
                    "plan": plan_txt,
                    "gitStatus": git_status,
                    "gitDiffStat": git_diff_stat,
                    "files": ok_files,
                    "failedFiles": failed_files,
                })
            }
            "OPEN_HANDOFF_TAB" => {
                let prompt = msg["prompt"].as_str().unwrap_or("").to_string();
                let auto_submit = msg
                    .get("autoSubmit")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(self.settings.auto_submit_seed);
                let profile = msg
                    .get("profile")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| {
                        if self.settings.default_profile.is_empty() {
                            None
                        } else {
                            Some(self.settings.default_profile.clone())
                        }
                    });
                let inject_instructions = msg
                    .get("injectInstructions")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let account_prefix = msg
                    .get("sourceUrl")
                    .and_then(|v| v.as_str())
                    .map(extract_google_account_prefix)
                    .unwrap_or_default();
                let model_opt = msg.get("model").and_then(|v| v.as_str());
                let url = msg
                    .get("url")
                    .and_then(|v| v.as_str())
                    .filter(|s| {
                        matches!(
                            classify_cdp_target_url(s),
                            Some(CdpTargetKind::AiStudio | CdpTargetKind::DeepSeekWeb | CdpTargetKind::QwenWeb)
                        )
                    })
                    .map(str::to_string)
                    .unwrap_or_else(|| build_aistudio_surface_url("chat", &account_prefix, model_opt));
                let Some(ref tx) = self.ctrl_tx else {
                    return json!({ "ok": false, "error": "CDP tab orchestration is only available in Direct CDP mode." });
                };
                let (rtx, rrx) = tokio::sync::oneshot::channel();
                let seed_payload = if prompt.trim().is_empty() {
                    None
                } else {
                    Some(SeedTabPayload {
                        prompt,
                        auto_submit,
                        profile,
                        inject_instructions,
                        media_task: None,
                    })
                };
                let _ = tx.send(CdpControlCmd::OpenTab(Box::new(PendingCreateTab {
                    url,
                    seed_payload,
                    role: None,
                    project: None,
                    branch: None,
                    task: None,
                    worker_session: None,
                    opener: cdp_sid.to_string(),
                    reply: Some(rtx),
                    ..Default::default()
                    })));
                match tokio::time::timeout(OPEN_TAB_TIMEOUT, rrx).await {
                    Ok(Ok(Ok(v))) => v,
                    Ok(Ok(Err(e))) => json!({ "ok": false, "error": e.to_string() }),
                    _ => json!({ "ok": false, "error": "Timed out opening new AI Studio tab." }),
                }
            }
            "OPEN_COMPARE_TAB" => {
                let prompt = msg["prompt"].as_str().unwrap_or("").to_string();
                let auto_submit = msg
                    .get("autoSubmit")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(self.settings.auto_submit_seed);
                let account_prefix = msg
                    .get("sourceUrl")
                    .and_then(|v| v.as_str())
                    .map(extract_google_account_prefix)
                    .unwrap_or_default();
                let model_opt = msg.get("model").and_then(|v| v.as_str());
                let url = build_aistudio_surface_url("compare", &account_prefix, model_opt);
                let Some(ref tx) = self.ctrl_tx else {
                    return json!({ "ok": false, "error": "CDP tab orchestration is only available in Direct CDP mode." });
                };
                let (rtx, rrx) = tokio::sync::oneshot::channel();
                let seed_payload = if prompt.trim().is_empty() {
                    None
                } else {
                    Some(SeedTabPayload {
                        prompt,
                        auto_submit,
                        profile: None,
                        inject_instructions: true,
                        media_task: None,
                    })
                };
                let _ = tx.send(CdpControlCmd::OpenTab(Box::new(PendingCreateTab {
                    url,
                    seed_payload,
                    role: Some("Compare / Reviewer".to_string()),
                    project: None,
                    branch: None,
                    task: Some("Compare & review".to_string()),
                    worker_session: None,
                    opener: cdp_sid.to_string(),
                    reply: Some(rtx),
                    ..Default::default()
                    })));
                match tokio::time::timeout(OPEN_TAB_TIMEOUT, rrx).await {
                    Ok(Ok(Ok(v))) => v,
                    Ok(Ok(Err(e))) => json!({ "ok": false, "error": e.to_string() }),
                    _ => json!({ "ok": false, "error": "Timed out opening Compare tab." }),
                }
            }
            "OPEN_SURFACE_TAB" => {
                let surface = msg["surface"].as_str().unwrap_or("chat");
                let prompt = msg
                    .get("prompt")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let auto_submit = msg
                    .get("autoSubmit")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let account_prefix = msg
                    .get("sourceUrl")
                    .and_then(|v| v.as_str())
                    .map(extract_google_account_prefix)
                    .unwrap_or_default();
                let model_opt = msg.get("model").and_then(|v| v.as_str());
                let url = build_aistudio_surface_url(surface, &account_prefix, model_opt);
                let Some(ref tx) = self.ctrl_tx else {
                    return json!({ "ok": false, "error": "Direct CDP mode required to open surface tabs." });
                };
                let (rtx, rrx) = tokio::sync::oneshot::channel();
                let seed_payload = prompt.map(|p| SeedTabPayload {
                    prompt: p,
                    auto_submit,
                    profile: None,
                    inject_instructions: false,
                    media_task: None,
                });
                let _ = tx.send(CdpControlCmd::OpenTab(Box::new(PendingCreateTab {
                    url,
                    seed_payload,
                    role: None,
                    project: None,
                    branch: None,
                    task: None,
                    worker_session: None,
                    opener: cdp_sid.to_string(),
                    reply: Some(rtx),
                    ..Default::default()
                    })));
                match tokio::time::timeout(OPEN_TAB_TIMEOUT, rrx).await {
                    Ok(Ok(Ok(v))) => v,
                    Ok(Ok(Err(e))) => json!({ "ok": false, "error": e.to_string() }),
                    _ => json!({ "ok": false, "error": "Timed out opening AI Studio surface tab." }),
                }
            }
            "SPAWN_MEDIA_WORKER" => {
                let Some(ref tx) = self.ctrl_tx else {
                    return json!({ "ok": false, "error": "Media worker tabs require Direct CDP mode." });
                };
                let kind = msg["kind"].as_str().unwrap_or("image").trim().to_ascii_lowercase();
                let prompt = msg["prompt"].as_str().unwrap_or("").trim().to_string();
                if prompt.is_empty() {
                    return json!({ "ok": false, "error": "Missing required media generation prompt." });
                }
                let default_model = match kind.as_str() {
                    "audio" | "tts" | "speech" => "gemini-3.8-flash-tts",
                    "music" => "lyria-3.5",
                    "video" => "gemini-omni-1.2-flash",
                    _ => "gemini-nano-banana-3",
                };
                let model = msg
                    .get("model")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(default_model);
                let surface = if matches!(kind.as_str(), "audio" | "tts" | "speech") && model.contains("tts") {
                    "speech"
                } else {
                    "chat"
                };
                let account_prefix = msg
                    .get("sourceUrl")
                    .and_then(|v| v.as_str())
                    .map(extract_google_account_prefix)
                    .unwrap_or_default();
                let url = build_aistudio_surface_url(surface, &account_prefix, Some(model));
                let media_task = json!({
                    "kind": kind,
                    "model": model,
                    "project": msg["project"].as_str().unwrap_or(""),
                    "outputDir": msg["outputDir"].as_str().unwrap_or("aistudio-media"),
                    "filenamePrefix": msg["filenamePrefix"].as_str().unwrap_or("aistudio-gen"),
                    "aspectRatio": msg["aspectRatio"].as_str().unwrap_or(""),
                    "imageSize": msg["imageSize"].as_str().unwrap_or(""),
                    "referencePaths": msg.get("referencePaths").cloned().unwrap_or_else(|| json!([])),
                });
                let (rtx, rrx) = tokio::sync::oneshot::channel();
                let _ = tx.send(CdpControlCmd::OpenTab(Box::new(PendingCreateTab {
                    url: url.clone(),
                    seed_payload: Some(SeedTabPayload {
                        prompt,
                        auto_submit: true,
                        profile: None,
                        inject_instructions: false,
                        media_task: Some(media_task),
                    }),
                    role: Some(format!("Media ({kind})")),
                    project: msg["project"].as_str().map(str::to_string),
                    branch: None,
                    task: Some(format!("Generate {kind} via {model}")),
                    worker_session: None,
                    opener: cdp_sid.to_string(),
                    reply: Some(rtx),
                    ..Default::default()
                    })));
                match tokio::time::timeout(OPEN_TAB_TIMEOUT, rrx).await {
                    Ok(Ok(Ok(mut v))) => {
                        if let Some(obj) = v.as_object_mut() {
                            obj.insert("model".to_string(), json!(model));
                            obj.insert("kind".to_string(), json!(kind));
                            obj.insert("url".to_string(), json!(url));
                        }
                        v
                    }
                    Ok(Ok(Err(e))) => json!({ "ok": false, "error": e.to_string() }),
                    _ => json!({ "ok": false, "error": "Timed out opening media generation worker tab." }),
                }
            }
            "SAVE_GENERATED_MEDIA" => {
                self.refresh_projects_if_stale(Duration::from_secs(5)).await;
                let req_proj = msg["project"].as_str().unwrap_or("").trim();
                let (pid, pname) = match self.resolve_project_id_for_tool(req_proj, false) {
                    Ok(v) => v,
                    Err(e) => return json!({ "ok": false, "error": e }),
                };
                let folder = self
                    .projects
                    .get(&pid)
                    .map(|p| PathBuf::from(&p.folder))
                    .unwrap_or_default();
                let output_dir = msg["outputDir"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("aistudio-media")
                    .to_string();
                let items = msg
                    .get("items")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                if items.is_empty() {
                    return json!({ "ok": false, "error": "No media items provided to save." });
                }
                let res = tokio::task::spawn_blocking(move || {
                    save_generated_media_to_project(&folder, &pname, &output_dir, &items)
                })
                .await
                .unwrap_or_else(|e| Err(anyhow!("Media save task failed: {e}")));
                match res {
                    Ok(v) => v,
                    Err(e) => json!({ "ok": false, "error": e.to_string() }),
                }
            }
            "READ_PROJECT_FILES_FOR_ATTACH" => {
                self.refresh_projects_if_stale(Duration::from_secs(5)).await;
                let req_proj = msg["project"].as_str().unwrap_or("").trim();
                let include_studio = msg
                    .get("includeLatestStudioMedia")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let paths: Vec<String> = msg
                    .get("paths")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                            .filter(|s| !s.is_empty())
                            .take(6)
                            .collect()
                    })
                    .unwrap_or_default();
                let capture_paths: Vec<String> = msg
                    .get("capturePaths")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                            .filter(|s| !s.is_empty())
                            .take(6)
                            .collect()
                    })
                    .unwrap_or_default();
                if paths.is_empty() && capture_paths.is_empty() && !include_studio {
                    return json!({ "ok": false, "error": "Provide at least one relative file path or capture to attach." });
                }
                let resolved_proj = if !paths.is_empty() {
                    match self.resolve_project_id(req_proj) {
                        Ok((pid, pname)) => {
                            let folder = self
                                .projects
                                .get(&pid)
                                .map(|p| PathBuf::from(&p.folder))
                                .unwrap_or_default();
                            Ok(Some((folder, pname)))
                        }
                        Err(e) => Err(e),
                    }
                } else {
                    Ok(None)
                };
                let (folder_opt, pname_opt, early_err) = match resolved_proj {
                    Ok(Some((f, n))) => (Some(f), Some(n), None),
                    Ok(None) => (None, None, None),
                    Err(e) => (None, None, Some(e)),
                };
                if let Some(e) = early_err {
                    if capture_paths.is_empty() && !include_studio {
                        return json!({ "ok": false, "error": e });
                    }
                }
                let res = tokio::task::spawn_blocking(move || {
                    let mut items: Vec<Value> = Vec::new();
                    let mut errors: Vec<String> = Vec::new();
                    let mut proj_label = pname_opt.unwrap_or_default();
                    if let Some(folder) = folder_opt {
                        match read_project_files_for_attachment(&folder, &proj_label, &paths) {
                            Ok(v) => {
                                if let Some(arr) = v.get("items").and_then(|x| x.as_array()) {
                                    items.extend(arr.iter().cloned());
                                }
                                if let Some(errs) = v.get("errors").and_then(|x| x.as_array()) {
                                    errors.extend(errs.iter().filter_map(|x| x.as_str().map(str::to_string)));
                                }
                                if proj_label.is_empty() {
                                    proj_label = v["project"].as_str().unwrap_or("").to_string();
                                }
                            }
                            Err(e) => {
                                let msg = e.to_string();
                                let inner = msg
                                    .strip_prefix("No files could be prepared for attachment (")
                                    .and_then(|s| s.strip_suffix(')'))
                                    .unwrap_or(&msg);
                                errors.push(inner.to_string());
                            }
                        }
                    }
                    if !capture_paths.is_empty() {
                        let (cap_items, cap_errs) = read_capture_files_for_attachment(&capture_paths);
                        items.extend(cap_items);
                        errors.extend(cap_errs);
                    }
                    if include_studio {
                        match collect_latest_studio_media() {
                            Ok(sm) => {
                                if let Some(data) = sm["data"].as_str().filter(|s| !s.is_empty()) {
                                    items.push(json!({
                                        "path": sm["filename"].as_str().unwrap_or("studio-media"),
                                        "filename": sm["filename"].as_str().unwrap_or("studio-media"),
                                        "mimeType": sm["mimeType"].as_str().unwrap_or("image/png"),
                                        "size": sm["size"].as_u64().unwrap_or(0),
                                        "data": data,
                                    }));
                                }
                            }
                            Err(e) => errors.push(e.to_string()),
                        }
                    }
                    items.truncate(6);
                    if items.is_empty() {
                        bail!(
                            "No files could be prepared for attachment ({})",
                            errors.join("; ")
                        );
                    }
                    Ok(json!({
                        "ok": true,
                        "project": proj_label,
                        "items": items,
                        "errors": errors,
                    }))
                })
                .await
                .unwrap_or_else(|e| Err(anyhow!("Attachment read task failed: {e}")));
                match res {
                    Ok(v) => v,
                    Err(e) => json!({ "ok": false, "error": e.to_string() }),
                }
            }
            "SPAWN_SWARM" => {
                match self.swarm_request(cdp_sid, msg).await {
                    Ok((tx, req)) => req.run(&tx).await,
                    Err(e) => json!({ "ok": false, "error": e }),
                }
            }
            "STOP_SWARM" => {
                note_swarm_stop();
                if let Some(ref tx) = self.ctrl_tx {
                    let _ = tx.send(CdpControlCmd::CloseSwarmTabs);
                }
                if let Some(ref status_arc) = self.status {
                    status_arc.lock().unwrap_or_else(|e| e.into_inner()).swarm_workers.clear();
                }
                json!({ "ok": true })
            }
            "SYNC_BUILD_FILES" => {
                self.refresh_projects_if_stale(Duration::from_secs(5)).await;
                let req_proj = msg["project"].as_str().unwrap_or("").trim();
                let (pid, pname) = match self.resolve_project_id_for_tool(req_proj, false) {
                    Ok(v) => v,
                    Err(e) => return json!({ "ok": false, "error": e }),
                };
                let files = msg["files"].as_array().cloned().unwrap_or_default();
                if files.is_empty() {
                    return json!({ "ok": false, "error": "No files detected to sync." });
                }
                let args = json!({ "files": files });
                let (ok, ms, text, error) = self.call_tool_for_tab(cdp_sid, &pid, "write_files", args).await;
                json!({ "ok": ok, "project": pname, "ms": ms, "count": files.len(), "text": text, "error": error })
            }
            _ => json!({ "ok": false, "error": format!("Unknown message type: {kind}") }),
        }
    }
}

/// Handles a page message; a Swarm launch lasts long and must not hold the bridge lock, or its
/// own stop button would wait for the end.
async fn handle_page_msg(bridge: Arc<tokio::sync::Mutex<LocalMcpBridge>>, cdp_sid: &str, msg: &Value) -> Value {
    if msg["type"] == "SPAWN_SWARM" {
        let request = bridge.lock().await.swarm_request(cdp_sid, msg).await;
        return match request {
            Ok((tx, req)) => req.run(&tx).await,
            Err(e) => json!({ "ok": false, "error": e }),
        };
    }
    bridge.lock().await.handle_ui_msg_for_tab(cdp_sid, msg).await
}

fn resolve_live_admin_record_for_msg(msg: &Value) -> Option<AdminRecord> {
    pick_admin_record(LocalMcpBridge::list_live_admin_records(), msg)
}

/// Server meant by a message (port, else name, else the only one); `None` when several fit.
fn pick_admin_record(records: Vec<AdminRecord>, msg: &Value) -> Option<AdminRecord> {
    let port = msg["port"].as_u64().unwrap_or(0);
    let name = msg["project"].as_str().unwrap_or("").trim().to_lowercase();
    let shown = display_names(&records);
    let only = |fits: &dyn Fn(usize, &AdminRecord) -> bool| {
        let hits: Vec<usize> = (0..records.len()).filter(|&i| fits(i, &records[i])).collect();
        (hits.len() == 1).then(|| hits[0])
    };
    let hit = if port > 0 {
        only(&|_, r| u64::from(r.port) == port)
    } else if name.is_empty() {
        only(&|_, _| true)
    } else {
        only(&|i, _| shown[i].to_lowercase() == name)
            .or_else(|| only(&|_, r| folder_name(&r.project).to_lowercase() == name))
    }?;
    records.into_iter().nth(hit)
}

async fn handle_claim_pending_attachments_unlocked(
    client: reqwest::Client,
    msg: Value,
    default_claimer: &str,
) -> Value {
    let ids: Vec<u64> = msg
        .get("ids")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|x| x.as_u64()).collect())
        .unwrap_or_default();
    if ids.is_empty() {
        return json!({ "ok": true, "claimed": [], "claimedIds": [] });
    }
    let Some(rec) = resolve_live_admin_record_for_msg(&msg) else {
        return json!({ "ok": false, "error": "No matching live rebound-mcp server for attachment claim." });
    };
    let claimer = msg
        .get("claimer")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_claimer);
    let session_id = msg.get("sessionId").and_then(|v| v.as_str()).unwrap_or("");
    let lease_sec = msg.get("leaseSec").and_then(|v| v.as_i64()).unwrap_or(90);
    let url = loopback_url(rec.port, "/api/attachments/claim");
    match client
        .post(&url)
        .header("X-Easy-Mcp-Admin", &rec.admin)
        .json(&json!({
            "ids": ids,
            "claimer": claimer,
            "sessionId": session_id,
            "leaseSec": lease_sec,
        }))
        .timeout(Duration::from_millis(1200))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => resp
            .json::<Value>()
            .await
            .unwrap_or_else(|_| json!({ "ok": false, "error": "Invalid claim response JSON" })),
        Ok(resp) => json!({ "ok": false, "error": format!("Claim HTTP {}", resp.status()) }),
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    }
}

async fn handle_release_pending_attachments_unlocked(
    client: reqwest::Client,
    msg: Value,
    default_claimer: &str,
) -> Value {
    let ids: Vec<u64> = msg
        .get("ids")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|x| x.as_u64()).collect())
        .unwrap_or_default();
    if ids.is_empty() {
        return json!({ "ok": true, "released": 0 });
    }
    let Some(rec) = resolve_live_admin_record_for_msg(&msg) else {
        return json!({ "ok": false, "error": "No matching live rebound-mcp server for attachment release." });
    };
    let claimer = msg
        .get("claimer")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_claimer);
    let url = loopback_url(rec.port, "/api/attachments/release");
    match client
        .post(&url)
        .header("X-Easy-Mcp-Admin", &rec.admin)
        .json(&json!({ "ids": ids, "claimer": claimer }))
        .timeout(Duration::from_millis(1200))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => resp
            .json::<Value>()
            .await
            .unwrap_or_else(|_| json!({ "ok": true, "released": 0 })),
        Ok(resp) => json!({ "ok": false, "error": format!("Release HTTP {}", resp.status()) }),
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    }
}

async fn handle_ack_pending_attachments_unlocked(client: reqwest::Client, msg: Value) -> Value {
    let clear_all = msg.get("all").and_then(|v| v.as_bool()).unwrap_or(false);
    let ids: Vec<u64> = msg
        .get("ids")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|x| x.as_u64()).collect())
        .unwrap_or_default();
    if !clear_all && ids.is_empty() {
        return json!({ "ok": true, "removed": 0 });
    }
    let Some(rec) = resolve_live_admin_record_for_msg(&msg) else {
        return json!({ "ok": false, "error": "No matching live rebound-mcp server for attachment ack." });
    };
    let url = loopback_url(rec.port, "/api/attachments/ack");
    match client
        .post(&url)
        .header("X-Easy-Mcp-Admin", &rec.admin)
        .json(&json!({ "ids": ids, "all": clear_all }))
        .timeout(Duration::from_millis(1200))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => resp
            .json::<Value>()
            .await
            .unwrap_or_else(|_| json!({ "ok": true, "removed": ids.len() })),
        Ok(resp) => json!({ "ok": false, "error": format!("Ack HTTP {}", resp.status()) }),
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    }
}

async fn handle_ground_truth_unlocked(client: reqwest::Client) -> Value {
    let records = LocalMcpBridge::list_live_admin_records();
    let projects_meta: Vec<Value> = records
        .iter()
        .zip(display_names(&records))
        .map(|(rec, name)| {
            let (icon_url, has_custom_icon) =
                crate::icon::project_icon_data_url_with_flag(Path::new(&rec.project));
            json!({
                "name": name,
                "folder": rec.project,
                "port": rec.port,
                "iconDataUrl": icon_url,
                "hasCustomIcon": has_custom_icon,
            })
        })
        .collect();
    let endpoints: Vec<(String, String)> = records
        .into_iter()
        .map(|rec| (loopback_url(rec.port, "/api/dashboard"), rec.admin))
        .collect();
    let mut gt = fetch_autocontinue_ground_truth(&client, endpoints).await;
    enrich_ground_truth_servers(&mut gt, &projects_meta);
    if let Some(obj) = gt.as_object_mut() {
        obj.insert("projects".to_string(), Value::Array(projects_meta));
        obj.insert(
            "defaultIconDataUrl".to_string(),
            Value::String(crate::icon::default_icon_data_url()),
        );
    }
    json!({ "ok": true, "groundTruth": gt })
}

#[allow(clippy::too_many_arguments)]
async fn run_single_mcp_call_unlocked(
    client: reqwest::Client,
    seq: Arc<AtomicU64>,
    total_calls: Arc<AtomicU64>,
    url: String,
    mut sid: String,
    sess_mode: TabSessionMode,
    pname: String,
    tool: String,
    args: Value,
) -> (Option<String>, Value, Vec<Value>) {
    let t0 = Instant::now();
    let mut updated_sid: Option<String> = None;
    if sid.is_empty() && sess_mode == TabSessionMode::TabDedicated {
        if let Ok((fresh_sid, _, _)) =
            connect_project_http(client.clone(), seq.clone(), url.clone()).await
        {
            updated_sid = Some(fresh_sid.clone());
            sid = fresh_sid;
        }
    }
    let call_id = seq.fetch_add(1, Ordering::Relaxed);
    let payload = json!({
        "jsonrpc": "2.0",
        "id": call_id,
        "method": "tools/call",
        "params": {
            "name": tool,
            "arguments": args,
        }
    });
    let res = match mcp_post_with_client(&client, &url, payload.clone(), &sid).await {
        Ok(v) => Ok(v),
        Err(first_err) => {
            let err_txt = format!("{first_err:#}");
            if !should_retry_mcp_error(&tool, &err_txt) {
                Err(first_err)
            } else {
                match reconnect_project_http(client.clone(), seq.clone(), url.clone(), &sid).await {
                    Ok((sid2, _, _)) => {
                        updated_sid = Some(sid2.clone());
                        mcp_post_with_client(&client, &url, payload, &sid2).await
                    }
                    Err(e) => Err(e),
                }
            }
        }
    };
    let ms = t0.elapsed().as_millis() as u64;
    total_calls.fetch_add(1, Ordering::Relaxed);
    match res {
        Ok((next_sid, body)) => {
            if !next_sid.is_empty() {
                updated_sid = Some(next_sid);
            }
            if let Some(err) = body.get("error") {
                let msg = sanitize_mcp_error(err["message"].as_str().unwrap_or("MCP error"));
                return (
                    updated_sid,
                    json!({
                        "ok": false,
                        "tool": tool,
                        "project": pname,
                        "ms": ms,
                        "text": "",
                        "error": msg,
                    }),
                    Vec::new(),
                );
            }
            let result_obj = &body["result"];
            let is_err = result_obj["isError"].as_bool().unwrap_or(false);
            let text = extract_mcp_text(result_obj);
            let imgs = if is_err {
                Vec::new()
            } else {
                extract_mcp_images(result_obj)
            };
            let (sub_errors, sub_total) = if !is_err && (tool == "batch" || tool == "batch_read") {
                detect_batch_sub_errors(&text)
            } else {
                (0, 0)
            };
            (
                updated_sid,
                json!({
                    "ok": !is_err,
                    "tool": tool,
                    "project": pname,
                    "ms": ms,
                    "text": if is_err { "" } else { text.as_str() },
                    "error": if is_err { sanitize_mcp_error(&text) } else { String::new() },
                    "subErrors": sub_errors,
                    "subTotal": sub_total,
                }),
                imgs,
            )
        }
        Err(e) => (
            updated_sid,
            json!({
                "ok": false,
                "tool": tool,
                "project": pname,
                "ms": ms,
                "text": "",
                "error": sanitize_mcp_error(&e.to_string()),
            }),
            Vec::new(),
        ),
    }
}

/// Runs `EXECUTE_CALLS` without holding `bridge.lock()` during MCP HTTP I/O so multiple
/// AI Studio & Gemini Web tabs execute concurrently without blocking each other.
async fn execute_calls_concurrent(
    bridge: Arc<tokio::sync::Mutex<LocalMcpBridge>>,
    cdp_sid: String,
    msg: Value,
) -> Value {
    struct PreparedCall {
        idx: usize,
        pid: String,
        pname: String,
        url: String,
        sid: String,
        sess_mode: TabSessionMode,
        tool: String,
        args: Value,
    }

    let calls = msg
        .get("calls")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let turn_id = msg
        .get("turnId")
        .and_then(|v| v.as_str())
        .unwrap_or("0")
        .to_string();

    // Two conversations can produce the same first call: each has its own keys. The page sends the
    // conversation (stable across reloads); without it the tab session stands for it.
    let conversation = msg["conversationId"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&cdp_sid);
    let conversation = crate::security::sha256_hex(conversation)[..12].to_string();

    let user_approved = msg
        .get("userApproved")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let web_tools_active = msg
        .get("webToolsActive")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let allow_web_writes = msg
        .get("allowWebWrites")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let mode_override = msg
        .get("modeOverride")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|m| matches!(*m, "full_auto" | "auto" | "read_auto" | "manual"))
        .map(str::to_string);

    let all_read_only = calls.len() > 1
        && calls.iter().all(|c| {
            let valid = c["valid"].as_bool().unwrap_or(false);
            let tool = c["tool"].as_str().unwrap_or("").trim();
            valid && !tool.is_empty() && !crate::tools::is_side_effect_tool(tool)
        });

    let mut slots: Vec<Option<(Value, Vec<Value>)>> = vec![None; calls.len()];
    let mut prepared: Vec<PreparedCall> = Vec::with_capacity(calls.len());
    let (client, seq, total_calls, result_budget) = {
        let mut b = bridge.lock().await;
        let effective_mode = mode_override
            .clone()
            .unwrap_or_else(|| b.effective_settings_for_tab(&cdp_sid).mode.clone());
        let effective_web_tools_active = web_tools_active
            && !(allow_web_writes && matches!(effective_mode.as_str(), "auto" | "full_auto"));
        b.refresh_projects_if_stale(Duration::from_secs(10)).await;
        let needs_fresh = calls.iter().any(|c| {
            let t = c["tool"].as_str().unwrap_or("").trim();
            let allow_partial = !crate::tools::is_side_effect_tool(t);
            c["valid"].as_bool().unwrap_or(false)
                && b.resolve_project_id_for_tool(c["project"].as_str().unwrap_or(""), allow_partial).is_err()
        });
        if needs_fresh {
            b.refresh_projects(false).await;
        }
        for (idx, call) in calls.iter().enumerate() {
            let valid = call["valid"].as_bool().unwrap_or(false);
            let tool = call["tool"].as_str().unwrap_or("").trim().to_string();
            let req_proj = call["project"].as_str().unwrap_or("").trim().to_string();
            if !valid || tool.is_empty() {
                slots[idx] = Some((
                    json!({
                        "ok": false,
                        "tool": if tool.is_empty() { "parse_error" } else { tool.as_str() },
                        "project": req_proj,
                        "ms": 0,
                        "text": "",
                        "error": call["error"].as_str().unwrap_or("Invalid call"),
                    }),
                    Vec::new(),
                ));
                continue;
            }
            // Set by the page on a write call followed by text: it may only be quoted.
            let quoted = !user_approved && call["needsApproval"] == true;
            let gate = if quoted {
                Err(format!("Not run: text follows the <rebound_call>, so '{tool}' may be a quoted example and requires explicit user approval. To run it, end the reply right after </rebound_call>."))
            } else {
                check_backend_mode_gate(&effective_mode, &tool, user_approved, effective_web_tools_active)
            };
            if let Err(gate_err) = gate {
                slots[idx] = Some((
                    json!({
                        "ok": false,
                        "tool": tool,
                        "project": req_proj,
                        "ms": 0,
                        "text": "",
                        "error": gate_err,
                    }),
                    Vec::new(),
                ));
                continue;
            }
            let allow_partial = !crate::tools::is_side_effect_tool(&tool);
            let (pid, pname) = match b.resolve_project_id_for_tool(&req_proj, allow_partial) {
                Ok(v) => v,
                Err(e) => {
                    slots[idx] = Some((
                        json!({
                            "ok": false,
                            "tool": tool,
                            "project": req_proj,
                            "ms": 0,
                            "text": "",
                            "error": e,
                        }),
                        Vec::new(),
                    ));
                    continue;
                }
            };
            let connected = b.projects.get(&pid).map(|p| p.connected).unwrap_or(false);
            if !connected {
                b.connect_project(&pid).await;
            }
            let Some((url, connected_now, last_err)) = b
                .projects
                .get(&pid)
                .map(|p| (p.url.clone(), p.connected, p.last_error.clone()))
            else {
                slots[idx] = Some((
                    json!({
                        "ok": false,
                        "tool": tool,
                        "project": pname,
                        "ms": 0,
                        "text": "",
                        "error": "Project not found",
                    }),
                    Vec::new(),
                ));
                continue;
            };
            if !connected_now {
                slots[idx] = Some((
                    json!({
                        "ok": false,
                        "tool": tool,
                        "project": pname,
                        "ms": 0,
                        "text": "",
                        "error": format!("Disconnected: {last_err}"),
                    }),
                    Vec::new(),
                ));
                continue;
            }
            let (sid, sess_mode) = b.effective_session_id(&cdp_sid, &pid);
            let mut args = call.get("arguments").cloned().unwrap_or_else(|| json!({}));
            if let Some(obj) = args.as_object_mut() {
                if crate::tools::is_idempotent_tool(&tool) && !obj.contains_key("idempotency_key") {
                    let key = format!("aistudio-{conversation}-{turn_id}-{idx}");
                    obj.insert("idempotency_key".to_string(), Value::String(key));
                }
            }
            prepared.push(PreparedCall {
                idx,
                pid,
                pname,
                url,
                sid,
                sess_mode,
                tool,
                args,
            });
        }
        let tab_budget = b.effective_settings_for_tab(&cdp_sid).result_budget_chars;
        (b.client.clone(), b.rpc_seq.clone(), b.total_calls.clone(), tab_budget)
    }; // bridge lock dropped BEFORE any MCP tool HTTP I/O!

    let mut session_updates: Vec<(String, TabSessionMode, String)> = Vec::new();
    if all_read_only {
        let mut join_set: tokio::task::JoinSet<(usize, String, TabSessionMode, Option<String>, Value, Vec<Value>)> =
            tokio::task::JoinSet::new();
        for p in prepared {
            let c = client.clone();
            let s = seq.clone();
            let tc = total_calls.clone();
            join_set.spawn(async move {
                let (new_sid, val, imgs) = run_single_mcp_call_unlocked(
                    c,
                    s,
                    tc,
                    p.url,
                    p.sid,
                    p.sess_mode,
                    p.pname,
                    p.tool,
                    p.args,
                )
                .await;
                (p.idx, p.pid, p.sess_mode, new_sid, val, imgs)
            });
        }
        while let Some(joined) = join_set.join_next().await {
            if let Ok((idx, pid, sess_mode, new_sid, val, imgs)) = joined {
                if let Some(ns) = new_sid {
                    session_updates.push((pid, sess_mode, ns));
                }
                slots[idx] = Some((val, imgs));
            }
        }
    } else {
        let mut local_sids: HashMap<String, String> = HashMap::new();
        for p in prepared {
            let effective_sid = local_sids.get(&p.pid).cloned().unwrap_or(p.sid);
            let (new_sid, val, imgs) = run_single_mcp_call_unlocked(
                client.clone(),
                seq.clone(),
                total_calls.clone(),
                p.url,
                effective_sid,
                p.sess_mode,
                p.pname,
                p.tool,
                p.args,
            )
            .await;
            if let Some(ns) = new_sid {
                local_sids.insert(p.pid.clone(), ns.clone());
                session_updates.push((p.pid, p.sess_mode, ns));
            }
            slots[p.idx] = Some((val, imgs));
        }
    }

    if !session_updates.is_empty() {
        let mut b = bridge.lock().await;
        for (pid, sess_mode, ns) in session_updates {
            b.update_session_id(&cdp_sid, &pid, sess_mode, ns);
        }
        b.sync_chat_title(&cdp_sid);
    }

    let mut results = Vec::with_capacity(calls.len());
    let mut images: Vec<Value> = Vec::new();
    for slot in slots.into_iter().flatten() {
        results.push(slot.0);
        images.extend(slot.1);
    }
    let requested_budget = msg
        .get("maxTotalChars")
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).clamp(4_000, 800_000));
    let effective_budget = requested_budget.unwrap_or(result_budget);
    let formatted = format_tool_results_xml_with_budget(&results, effective_budget);
    let compact_results = msg
        .get("compactResults")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    compact_or_cap_results_text(&mut results, compact_results);
    json!({ "ok": true, "results": results, "formatted": formatted, "images": images })
}

mod formatting;
use formatting::*;

fn build_cdp_injected_script() -> String {
    let shim = build_cdp_rpc_shim();
    format!("{shim}\n{EMBED_PROTOCOL_JS}\n{EMBED_POWER_JS}\n{EMBED_CONTENT_JS}\n")
}

mod context_media;
pub use context_media::*;

static SWARM_STOPS: AtomicU64 = AtomicU64::new(0);

/// Tells the launches under way to open no other worker.
fn note_swarm_stop() {
    SWARM_STOPS.fetch_add(1, Ordering::SeqCst);
}

/// Server of the project a Swarm was asked for: its exact folder, or its name when no folder is given.
fn pick_swarm_record(live: Vec<AdminRecord>, proj_name: &str, proj_folder: &str) -> Result<AdminRecord> {
    let norm = |s: &str| s.trim().replace('\\', "/").trim_end_matches('/').to_lowercase();
    let folder = norm(proj_folder);
    if folder.is_empty() {
        return pick_admin_record(live, &json!({ "project": proj_name }))
            .ok_or_else(|| anyhow!("No single running project is named \"{proj_name}\"."));
    }
    live.into_iter()
        .find(|r| norm(&r.project) == folder)
        .ok_or_else(|| anyhow!("The project server of {proj_folder} is not running."))
}

/// Server a Swarm works on, and whether each worker gets its own worktree there.
struct SwarmEndpoint {
    client: reqwest::Client,
    rpc_seq: Arc<AtomicU64>,
    project_id: String,
    url: String,
    isolate: bool,
}

async fn prepare_swarm_project_endpoint(
    client: reqwest::Client,
    proj_name: &str,
    proj_folder: &str,
    use_worktrees: bool,
) -> Result<SwarmEndpoint> {
    let rec = pick_swarm_record(LocalMcpBridge::list_live_admin_records(), proj_name, proj_folder)?;
    let dash_url = loopback_url(rec.port, "/api/dashboard");
    let dash = client
        .get(&dash_url)
        .header("X-Easy-Mcp-Admin", &rec.admin)
        .timeout(Duration::from_millis(1500))
        .send()
        .await
        .map_err(|_| anyhow!("The project server does not answer."))?
        .json::<Value>()
        .await?;
    let url = dash["localMcpUrl"].as_str().unwrap_or("").trim().to_string();
    if url.is_empty() {
        bail!("The project server gave no address.");
    }
    Ok(SwarmEndpoint {
        client,
        rpc_seq: Arc::new(AtomicU64::new(1)),
        project_id: format!("local_{}", rec.port),
        url,
        isolate: use_worktrees && Path::new(&rec.project).join(".git").is_dir(),
    })
}

#[derive(Default)]
struct SwarmRequest {
    proj_name: String,
    proj_folder: String,
    goal: String,
    tasks: Vec<(String, String)>,
    use_worktrees: bool,
    open_compare: bool,
    auto_submit: bool,
    profile: Option<String>,
    account_prefix: String,
    model: Option<String>,
    opener: String,
}

impl SwarmRequest {
    async fn run(self, tx: &mpsc::UnboundedSender<CdpControlCmd>) -> Value {
        let client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let wants_isolation = self.use_worktrees && Path::new(&self.proj_folder).join(".git").is_dir();
        let stops = SWARM_STOPS.load(Ordering::SeqCst);
        let endpoint = match prepare_swarm_project_endpoint(
            client,
            &self.proj_name,
            &self.proj_folder,
            self.use_worktrees,
        )
        .await
        {
            Ok(ep) => Some(ep),
            // Isolation was asked for: workers would share the project folder without it.
            Err(e) if wants_isolation => return json!({ "ok": false, "error": format!("Swarm not started: {e}") }),
            Err(_) => None,
        };
        if SWARM_STOPS.load(Ordering::SeqCst) != stops {
            return json!({ "ok": false, "error": "Swarm stopped before it started." });
        }
        self.launch(tx, endpoint).await
    }

    async fn launch(self, tx: &mpsc::UnboundedSender<CdpControlCmd>, endpoint: Option<SwarmEndpoint>) -> Value {
        let SwarmRequest {
            proj_name,
            goal,
            tasks,
            open_compare,
            auto_submit,
            profile,
            account_prefix,
            model,
            opener,
            ..
        } = self;
        let model = model.as_deref();
        let stops = SWARM_STOPS.load(Ordering::SeqCst);
        let stopped = || SWARM_STOPS.load(Ordering::SeqCst) != stops;
        let mut errors: Vec<String> = Vec::new();

        let mut spawned = Vec::new();
        for (role, task) in tasks {
            let mut worker_session: Option<(String, String, String)> = None;
            let mut branch: Option<String> = None;

            if stopped() {
                errors.push("Swarm stopped: the remaining workers were not opened.".to_string());
                break;
            }
            if let Some(ref ep) = endpoint {
                match open_swarm_worker_session(&ep.client, &ep.rpc_seq, &ep.url, ep.isolate).await {
                    Ok((mcp_sid, slug)) => {
                        branch = slug.map(|s| format!("rebound/{s}"));
                        worker_session = Some((ep.project_id.clone(), mcp_sid, ep.url.clone()));
                    }
                    Err(e) => {
                        errors.push(format!("{role} not opened: {e}"));
                        continue;
                    }
                }
            }
            if stopped() {
                errors.push("Swarm stopped: the remaining workers were not opened.".to_string());
                break;
            }

            let branch_line = branch
            .as_ref()
            .map(|b| format!("- Isolated git worktree branch: `{b}` (routed automatically by rebound-mcp for this tab's MCP session)\n"))
            .unwrap_or_default();
            let goal_block = if goal.is_empty() {
                String::new()
            } else {
                format!("\n## Overall objective\n{goal}\n")
            };
            let prompt = format!(
                "# Rebound Swarm Worker — {role}\n\n- Target project: **{proj_name}**\n{branch_line}{goal_block}\n## Your assigned task\n{task}\n\n## Swarm discipline\n1. Stay within your assigned scope.\n2. Verify your changes with tests before finishing.\n3. End with a short summary of changed files and verification results."
            );
            let (rtx, rrx) = tokio::sync::oneshot::channel();
            let _ = tx.send(CdpControlCmd::OpenTab(Box::new(PendingCreateTab {
                url: build_aistudio_surface_url("chat", &account_prefix, model),
                seed_payload: Some(SeedTabPayload {
                    prompt,
                    auto_submit,
                    profile: profile.clone(),
                    inject_instructions: true,
                    media_task: None,
                }),
                role: Some(role.clone()),
                project: Some(proj_name.to_string()),
                branch: branch.clone(),
                task: Some(task.clone()),
                worker_session,
                opener: opener.clone(),
                reply: Some(rtx),
                ..Default::default()
            })));
            let opened = match tokio::time::timeout(OPEN_TAB_TIMEOUT, rrx).await {
                Ok(Ok(res)) => res,
                _ => Err(anyhow!("no answer from the browser, check whether its tab is open")),
            };
            match opened {
                Err(e) => errors.push(format!("{role}: {e}")),
                Ok(val) => spawned.push(json!({
                "role": role,
                "project": proj_name,
                "branch": branch.unwrap_or_default(),
                "task": task,
                "targetId": val["targetId"].as_str().unwrap_or(""),
                "url": val["url"].as_str().unwrap_or(""),
                })),
            }
        }

        let open_compare = open_compare && !spawned.is_empty() && !stopped();
        if open_compare {
            let mut review_lines = vec![
                "# Rebound Swarm Reviewer / Compare".to_string(),
                String::new(),
                if goal.is_empty() {
                    "Compare and review the parallel worker changes below.".to_string()
                } else {
                    format!("Overall objective: {goal}")
                },
                String::new(),
                "## Active Workers".to_string(),
            ];
            for w in &spawned {
                review_lines.push(format!(
                    "- **{}** ({}{}) — {}",
                    w["role"].as_str().unwrap_or("Worker"),
                    w["project"].as_str().unwrap_or(&proj_name),
                    w["branch"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(|b| format!(", branch `{b}`"))
                        .unwrap_or_default(),
                    w["task"].as_str().unwrap_or("")
                ));
            }
            review_lines.push(String::new());
            review_lines.push(
                "Use `git_status` and `git_diff` to inspect worker changes and issue a clear merge verdict."
                    .to_string(),
            );
            let (rtx, rrx) = tokio::sync::oneshot::channel();
            let _ = tx.send(CdpControlCmd::OpenTab(Box::new(PendingCreateTab {
                url: build_aistudio_surface_url("compare", &account_prefix, model),
                seed_payload: Some(SeedTabPayload {
                    prompt: review_lines.join("\n"),
                    auto_submit: false,
                    profile: None,
                    inject_instructions: true,
                    media_task: None,
                }),
                role: Some("Reviewer (Compare)".to_string()),
                project: Some(proj_name.to_string()),
                branch: None,
                task: Some("Review & merge verdict".to_string()),
                worker_session: None,
                opener,
                reply: Some(rtx),
                ..Default::default()
            })));
            let _ = tokio::time::timeout(OPEN_TAB_TIMEOUT, rrx).await;
        }

        let mut out = json!({
        "ok": !spawned.is_empty(),
        "count": spawned.len(),
        "workers": spawned,
        "compareOpened": open_compare,
        });
        if !errors.is_empty() {
            out["error"] = json!(errors.join(" "));
        }
        out
    }
}

// ---- Public Manager for UI & CLI ----

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelemetrySnapshot {
    pub prompt_tokens: u64,
    pub output_tokens: u64,
    pub thoughts_tokens: u64,
    pub total_tokens: u64,
    pub context_window: u64,
    pub finish_reason: String,
    pub model: String,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwarmWorkerInfo {
    pub id: String,
    pub role: String,
    pub project: String,
    pub branch: String,
    pub task: String,
    pub status: String,
    pub target_id: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SeedTabPayload {
    prompt: String,
    auto_submit: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    profile: Option<String>,
    inject_instructions: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    media_task: Option<Value>,
}

/// How long a page or the app waits for a tab to open (the second try in the same profile included).
const OPEN_TAB_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Default)]
struct PendingCreateTab {
    /// CDP session of the page that asked (empty: the app itself). The new tab opens in its profile.
    opener: String,
    /// Browser profile the tab must open in; empty when the browser does not tell.
    profile_ctx: String,
    /// The user clicked for it: the tab shows itself. Otherwise it opens behind, without a sound.
    in_front: bool,
    clicked_at: Option<Instant>,
    url: String,
    seed_payload: Option<SeedTabPayload>,
    role: Option<String>,
    project: Option<String>,
    branch: Option<String>,
    task: Option<String>,
    worker_session: Option<(String, String, String)>,
    reply: Option<tokio::sync::oneshot::Sender<Result<Value>>>,
}

enum CdpControlCmd {
    OpenTab(Box<PendingCreateTab>),
    CloseSwarmTabs,
    SendRaw {
        session_id: Option<String>,
        method: String,
        params: Value,
        wait_for_event: Option<(String, String)>,
        reply: tokio::sync::oneshot::Sender<Result<Value>>,
    },
    /// Sent as is, nobody waits for the answer.
    Notify { session_id: Option<String>, method: String, params: Value },
    /// Every event of this session also goes to `events`, which closes when the session ends.
    Listen { session_id: String, events: mpsc::UnboundedSender<Value> },
}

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
    pub verified_tabs: usize,
    pub attached_tab_list: Vec<AttachedTabInfo>,
    /// Tabs where the script of rebound-mcp runs: tab -> protocol session.
    #[serde(skip)]
    pub injected: HashMap<String, String>,
    /// Protocol session -> MCP session its page last called a tool with.
    #[serde(skip)]
    pub page_agents: HashMap<String, String>,
    pub cdp_port: u16,
    pub tab_title: String,
    pub tab_url: String,
    pub error: String,
    pub total_calls: u64,
    pub telemetry: TelemetrySnapshot,
    pub swarm_workers: Vec<SwarmWorkerInfo>,
}

impl AiStudioStatus {
    /// The tabs linked now. One that was closed or went to another site is no longer an injected one.
    fn keep_tabs(&mut self, tabs: &HashMap<String, AttachedTabInfo>, sessions: &HashMap<String, String>) {
        self.attached_tab_list = tabs.values().cloned().collect();
        self.injected.retain(|_, sid| sessions.contains_key(sid));
        self.page_agents.retain(|sid, _| sessions.contains_key(sid));
    }

    fn mark_injected(&mut self, sid: &str, sessions: &HashMap<String, String>) {
        if let Some(tab) = sessions.get(sid) {
            self.injected.insert(tab.clone(), sid.to_string());
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedBrowserInfo {
    pub key: String,
    pub browser: String,
    pub family: String,
    pub cdp_port: u16,
    pub pid: Option<u32>,
    pub running: bool,
    pub connected: bool,
    pub phase: String,
    pub attached_tabs: usize,
    pub verified_tabs: usize,
    pub error: String,
}

#[derive(Default)]
struct StopSignal {
    cancelled: AtomicBool,
    notify: Notify,
}

impl StopSignal {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    async fn cancelled(&self) {
        let notified = self.notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if self.is_cancelled() {
            return;
        }
        notified.await;
    }
}

#[derive(Clone)]
struct BrowserConnSlot {
    key: String,
    family: String,
    source: String,
    cdp_port: u16,
    pid: Option<u32>,
    stop: Arc<StopSignal>,
    done: Arc<Notify>,
    status: Arc<Mutex<AiStudioStatus>>,
    ctrl_tx: Arc<Mutex<Option<mpsc::UnboundedSender<CdpControlCmd>>>>,
}

const EXT_CLIENT_TTL: Duration = Duration::from_secs(45);

#[derive(Debug, Clone)]
struct ExtensionClientState {
    client_id: String,
    browser: String,
    family: String,
    version: String,
    tabs: Vec<AttachedTabInfo>,
    last_seen: Instant,
    pending_commands: Vec<Value>,
    accepts_commands: bool, // the Tampermonkey script reports its tabs but runs no command
    stream_id: u64,
    push_tx: Option<mpsc::UnboundedSender<Value>>,
    }

    /// The command reached the browser but nothing says whether it ran: never send it again by itself.
    #[derive(Debug)]
    struct UnknownOutcome(String);

    impl std::fmt::Display for UnknownOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
    }

    impl std::error::Error for UnknownOutcome {}

    pub(crate) fn is_unknown_outcome(err: &anyhow::Error) -> bool {
    err.downcast_ref::<UnknownOutcome>().is_some()
    }

impl ExtensionClientState {
    fn has_live_stream(&self) -> bool {
        self.push_tx.as_ref().is_some_and(|tx| !tx.is_closed())
    }

    fn is_alive(&self, now: Instant) -> bool {
        self.has_live_stream() || now.duration_since(self.last_seen) < EXT_CLIENT_TTL
    }

    /// Hands a command over now, or keeps it for the next contact; false when it can do neither.
    fn deliver(&mut self, cmd: Value) -> bool {
        if let Some(ref tx) = self.push_tx {
            if tx.send(cmd.clone()).is_ok() {
                return true;
            }
            self.push_tx = None;
        }
        if self.pending_commands.len() >= 32 {
            return false;
        }
        self.pending_commands.push(cmd);
        true
    }
}

#[derive(Clone)]
pub struct AiStudioManager {
    status: Arc<Mutex<AiStudioStatus>>,
    connections: Arc<Mutex<HashMap<String, BrowserConnSlot>>>,
    ext_clients: Arc<Mutex<HashMap<String, ExtensionClientState>>>,
    ext_pending_replies: Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<Result<Value>>>>>,
    ext_seq: Arc<AtomicU64>,
    ext_mcp_bridge: Arc<tokio::sync::Mutex<LocalMcpBridge>>,
    watcher_stop: Arc<Mutex<Option<Arc<StopSignal>>>>,
    failed_backoff: Arc<Mutex<HashMap<String, Instant>>>,
    total_calls: Arc<AtomicU64>,
}

impl Default for AiStudioManager {
    fn default() -> Self {
        let prefs = load_aistudio_prefs();
        let total_calls = Arc::new(AtomicU64::new(0));
        let status = Arc::new(Mutex::new(AiStudioStatus {
            phase: "idle".to_string(),
            selected_browser: prefs.browser,
            persistent: prefs.persistent,
            auto_approve_cdp_prompt: prefs.auto_approve_cdp_prompt,
            telemetry: TelemetrySnapshot {
                context_window: 1_048_576,
                ..Default::default()
            },
            ..Default::default()
        }));
        let ext_mcp_bridge = Arc::new(tokio::sync::Mutex::new(LocalMcpBridge::with_controls(
            total_calls.clone(),
            Some(status.clone()),
            None,
            Arc::new(Mutex::new(HashMap::new())),
        )));
        Self {
            status,
            connections: Arc::new(Mutex::new(HashMap::new())),
            ext_clients: Arc::new(Mutex::new(HashMap::new())),
            ext_pending_replies: Arc::new(Mutex::new(HashMap::new())),
            ext_seq: Arc::new(AtomicU64::new(1)),
            ext_mcp_bridge,
            watcher_stop: Arc::new(Mutex::new(None)),
            failed_backoff: Arc::new(Mutex::new(HashMap::new())),
            total_calls,
        }
    }
}

/// Prompted `DevToolsActivePort` connections trigger Chromium's "Allow remote debugging?" modal
/// on EVERY new WebSocket handshake — never auto-reconnect them silently after a drop.
pub(crate) fn should_auto_reconnect_cdp_slot(ep_source: &str, persistent: bool) -> bool {
    persistent && ep_source != "DevToolsActivePort"
}

/// Background watchers and startup auto-connect MUST NEVER open a prompted `DevToolsActivePort`
/// connection (only promptless `--remote-debugging-port` HTTP endpoints may auto-attach in background).
pub(crate) fn should_background_attach_cdp_endpoint(ep_source: &str) -> bool {
    ep_source != "DevToolsActivePort"
}

/// Selects the next promptless CDP endpoint for a reconnecting persistent slot, strictly refusing
/// prompted `DevToolsActivePort` endpoints so a closed HTTP browser can never silently switch over
/// to Chrome/Brave's main profile and trigger "Allow remote debugging?" popups.
pub(crate) fn select_reconnect_cdp_endpoint(
    found: &[CdpEndpoint],
    current_ep: &CdpEndpoint,
    family_for_task: &str,
    is_owned_by_other: impl Fn(&CdpEndpoint) -> bool,
) -> Option<CdpEndpoint> {
    let available: Vec<&CdpEndpoint> = found
        .iter()
        .filter(|e| should_background_attach_cdp_endpoint(&e.source) && !is_owned_by_other(e))
        .collect();
    available
        .iter()
        .find(|e| {
            (current_ep.pid.filter(|&p| p > 0).is_some() && e.pid == current_ep.pid)
                || (current_ep.port > 0 && e.port == current_ep.port)
        })
        .or_else(|| {
            available
                .iter()
                .find(|e| normalize_browser_family(&e.browser) == family_for_task)
        })
        .copied()
        .cloned()
}

pub(crate) fn is_cdp_session_dead_error(v: &Value) -> bool {
    let msg = v
        .pointer("/error/message")
        .and_then(|m| m.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if msg.is_empty() {
        return false;
    }
    msg.contains("session with given id not found")
        || msg.contains("target closed")
        || msg.contains("no target with given id")
        || msg.contains("target with given id not found")
        || msg.contains("inspected target navigated or closed")
        || msg.contains("detached while handling command")
}

pub(crate) fn is_cdp_missing_context_error(v: &Value) -> bool {
    let msg = v
        .pointer("/error/message")
        .and_then(|m| m.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if msg.is_empty() {
        return false;
    }
    msg.contains("cannot find default execution context")
        || msg.contains("execution context was destroyed")
}

fn cdp_default_title_for_kind(kind: CdpTargetKind) -> &'static str {
    match kind {
        CdpTargetKind::AiStudio => "Google AI Studio",
        CdpTargetKind::GeminiWeb => "Gemini Web",
        CdpTargetKind::ClaudeWeb => "Claude.ai",
        CdpTargetKind::DeepSeekWeb => "DeepSeek",
        CdpTargetKind::QwenWeb => "Qwen",
    }
}

fn is_cdp_handshake_rejection(msg: &str) -> bool {
    let low = msg.to_ascii_lowercase();
    low.contains("websocket handshake rejected")
        || low.contains("closed connection during websocket handshake")
        || low.contains("timeout waiting for cdp websocket handshake")
        || low.contains("approve remote debugging")
        || low.contains("timed out waiting for chrome/edge/brave")
}

fn watcher_failure_backoff_secs(ep_source: &str, err_msg: &str) -> u64 {
    if ep_source == "DevToolsActivePort" {
        // Circuit-break prompted endpoints for 24h (until manual Connect clears backoff or browser PID changes)
        // so Chrome/Brave NEVER get spammed with repeated remote-debugging modals.
        86_400
    } else if is_cdp_handshake_rejection(err_msg) {
        120
    } else {
        45
    }
}

/// Decides whether the background auto-link watcher may attach to `ep_source`.
/// - Promptless `--remote-debugging-port` (`http:<port>`) endpoints MAY still attach even when
///   another profile of the same browser family runs the unpacked extension (because Chromium
///   extensions are strictly per-profile and cannot inject into newly opened profiles).
/// - Prompted `DevToolsActivePort` (`chrome://inspect/#remote-debugging`) endpoints stay blocked
///   by default (anti-modal rule) and are ONLY permitted in the background watcher when the user
///   explicitly opted into BOTH per-browser Auto-link (`autoLinkBrowsers`) AND auto-approving the
///   CDP prompt (`autoApproveCdpPrompt`), and no unpacked extension is already serving that family.
///   Combined with 24h per-PID backoff on failure, drop, or manual Unlink, this allows at most one
///   automatic background attach per browser PID (zero modal spam). Which browser may ask, and when,
///   is decided by `choose_background_prompt`.
pub(crate) fn should_watcher_attach_endpoint(
    ep_source: &str,
    has_live_ext: bool,
    explicitly_auto_linked: bool,
    auto_approve_cdp_prompt: bool,
) -> bool {
    if should_background_attach_cdp_endpoint(ep_source) {
        return ep_source.starts_with("http:") || !has_live_ext;
    }
    explicitly_auto_linked && auto_approve_cdp_prompt && !has_live_ext
}

/// Target browser selector used by `start_persistent_background()` so explicitly checked
/// `autoLinkBrowsers` (e.g. Chrome + Brave) are all considered at startup instead of being
/// narrowed down to whichever single browser was last stored in `prefs.browser`.
pub(crate) fn startup_connect_browser_target(prefs: &AiStudioPrefs) -> &str {
    if !prefs.auto_link_browsers.is_empty() {
        "auto"
    } else {
        prefs.browser.as_str()
    }
}

/// Checks (purely from the kernel loopback listener list, zero TCP connects) whether any
/// newly opened Chromium instance belonging to a wanted browser family is listening on a
/// port/PID not yet attached or backed off.
pub(crate) fn has_unattached_wanted_chromium_listener(
    listeners: &[(u16, u32, String)],
    skip_ports: &HashSet<u16>,
    active_pids: &HashSet<u32>,
    backoff_keys: &HashSet<String>,
    prefs: &AiStudioPrefs,
) -> bool {
    let pref_fam = normalize_browser_family(&prefs.browser);
    for (port, pid, label) in listeners {
        if *port == 0 || skip_ports.contains(port) {
            continue;
        }
        if *pid > 0 && active_pids.contains(pid) {
            continue;
        }
        let key = if *pid > 0 {
            format!("pid:{pid}")
        } else {
            format!("port:{port}")
        };
        if backoff_keys.contains(&key) {
            continue;
        }
        let fam = normalize_browser_family(label);
        let wanted = if !prefs.auto_link_browsers.is_empty() {
            prefs.auto_link_browsers.iter().any(|b| b == &fam)
        } else {
            prefs.persistent && (pref_fam.is_empty() || pref_fam == "auto" || pref_fam == fam)
        };
        if wanted {
            return true;
        }
    }
    false
}

/// Commands after which Chromium brings its window in front of whatever the user is doing.
/// (`userGesture`: a click played in a page, which opens a tab the way the user would.)
fn raises_browser(method: &str, params: &Value) -> bool {
    matches!(method, "Target.createTarget" | "Target.activateTarget" | "Page.bringToFront")
        || (method == "Runtime.evaluate" && params["userGesture"] == true)
}

/// A tab opened for an agent stays behind unless the agent says otherwise.
fn stay_in_background(method: &str, params: &mut Value) {
    if method == "Target.createTarget" && params.is_object() && params.get("background").is_none() {
        params["background"] = json!(true);
    }
}

/// Agents drive the browser; the user keeps the window they are working in.
fn keep_browser_behind(ep: &CdpEndpoint) {
    use crate::focus_guard::{guard_for, Whose};
    guard_for(ep.pid.filter(|p| *p > 0).map_or(Whose::AnyBrowser, Whose::Pid), Duration::from_millis(1500));
}

/// What the background watcher does about a browser that would ask its owner.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PromptChoice {
    Ask,
    /// Not now: the user is at the keyboard, or something is full screen.
    Later,
    /// Not this one: this browser is already linked, or it is not the user's everyday one.
    Never,
}

pub(crate) fn choose_background_prompt(family_linked: bool, everyday_browser: bool, user_at_rest: bool) -> PromptChoice {
    if family_linked || !everyday_browser {
        PromptChoice::Never
    } else if !user_at_rest {
        PromptChoice::Later
    } else {
        PromptChoice::Ask
    }
}

fn should_watcher_run_discovery(
    all_wanted_active: bool,
    has_backoff: bool,
    tick_count: u64,
) -> bool {
    if all_wanted_active {
        return false;
    }
    if has_backoff {
        return tick_count % 3 == 0;
    }
    true
}

fn cdp_reconnect_delay_secs(consecutive_failures: u32) -> u64 {
    let shift = consecutive_failures.min(3);
    (4u64.saturating_mul(1u64 << shift)).min(30)
}

impl AiStudioManager {
    pub fn has_live_extension_stream(&self, target: Option<&str>) -> bool {
        let map = self.ext_clients.lock().unwrap_or_else(|e| e.into_inner());
        let raw = target
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"));
        if let Some(t) = raw {
            let bare = t.strip_prefix("ext:").unwrap_or(t);
            let fam = normalize_browser_family(bare);
            if map.get(bare).is_some_and(ExtensionClientState::has_live_stream) {
                return true;
            }
            if !fam.is_empty()
                && fam != "auto"
                && map.values().any(|c| c.family == fam && c.has_live_stream())
            {
                return true;
            }
            // Explicit non-"auto" clientId or browser family: never fall back to another browser.
            return false;
        }
        map.values().any(ExtensionClientState::has_live_stream)
    }

    pub fn has_live_extension_for_family(&self, family: &str) -> bool {
        let fam = normalize_browser_family(family);
        let now = Instant::now();
        let map = self.ext_clients.lock().unwrap_or_else(|e| e.into_inner());
        map.values().any(|c| {
            c.is_alive(now)
                && (fam.is_empty() || fam == "auto" || c.family == fam)
        })
    }

    pub fn list_extension_clients(&self) -> Vec<Value> {
        let now = Instant::now();
        let mut map = self.ext_clients.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, c| c.is_alive(now));
        let mut keys: Vec<String> = map.keys().cloned().collect();
        keys.sort();
        keys.into_iter()
            .filter_map(|k| {
                let c = map.get(&k)?;
                Some(json!({
                    "clientId": c.client_id,
                    "browser": c.browser,
                    "family": c.family,
                    "version": c.version,
                    "streamConnected": c.has_live_stream(),
                    "tabs": c.tabs.len(),
                }))
            })
            .collect()
    }

    pub fn register_extension_stream(
        &self,
        client_id: &str,
        browser: &str,
        version: &str,
    ) -> (u64, mpsc::UnboundedReceiver<Value>) {
        let cid: String = client_id
            .trim()
            .chars()
            .take(64)
            .collect();
        let cid = if cid.is_empty() { "default".to_string() } else { cid };
        let br: String = browser.trim().chars().take(40).collect();
        let br = if br.is_empty() { "Chrome".to_string() } else { br };
        let fam = normalize_browser_family(&br);
        let ver: String = version.trim().chars().take(32).collect();
        let stream_id = self.ext_seq.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::unbounded_channel();
        let now = Instant::now();
        let mut map = self.ext_clients.lock().unwrap_or_else(|e| e.into_inner());
        let entry = map
            .entry(cid.clone())
            .or_insert_with(|| ExtensionClientState {
                client_id: cid,
                browser: br.clone(),
                family: fam.clone(),
                version: ver.clone(),
                tabs: Vec::new(),
                last_seen: now,
                pending_commands: Vec::new(),
                accepts_commands: true,
                stream_id,
                push_tx: None,
                });
                entry.accepts_commands = true;
        entry.browser = br;
        entry.family = fam;
        if !ver.is_empty() {
            entry.version = ver;
        }
        entry.last_seen = now;
        entry.stream_id = stream_id;
        for queued in std::mem::take(&mut entry.pending_commands) {
            let _ = tx.send(queued);
        }
        entry.push_tx = Some(tx);
        (stream_id, rx)
    }

    pub fn touch_extension_stream(&self, client_id: &str, stream_id: u64) {
        let mut map = self.ext_clients.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = map.get_mut(client_id) {
            if c.stream_id == stream_id {
                c.last_seen = Instant::now();
            }
        }
    }

    pub fn unregister_extension_stream(&self, client_id: &str, stream_id: u64) {
        let mut map = self.ext_clients.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = map.get_mut(client_id) {
            if c.stream_id == stream_id {
                c.push_tx = None;
                c.last_seen = Instant::now();
            }
        }
    }

    fn pick_extension_client_key<'a>(
        map: &'a HashMap<String, ExtensionClientState>,
        target: Option<&str>,
    ) -> Option<String> {
        let raw = target.map(str::trim).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"));
        if let Some(t) = raw {
            let bare = t.strip_prefix("ext:").unwrap_or(t);
            if let Some(c) = map.get(bare) {
                return c.accepts_commands.then(|| bare.to_string());
            }
            let fam = normalize_browser_family(bare);
            if !fam.is_empty() && fam != "auto" {
                if let Some((k, _)) = map
                    .iter()
                    .filter(|(_, c)| c.family == fam && c.accepts_commands)
                    .max_by_key(|(_, c)| (c.has_live_stream(), c.last_seen))
                {
                    return Some(k.clone());
                }
            }
            // Explicit target (clientId or browser family) did not match: refuse silent cross-browser hijack.
            return None;
        }
        map.iter()
            .filter(|(_, c)| c.accepts_commands)
            .max_by_key(|(_, c)| (c.has_live_stream(), c.last_seen))
            .map(|(k, _)| k.clone())
    }

    pub fn enqueue_extension_command(&self, preferred_browser: Option<&str>, cmd: Value) -> bool {
        let now = Instant::now();
        let mut map = self.ext_clients.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, c| c.is_alive(now));
        Self::pick_extension_client_key(&map, preferred_browser)
            .and_then(|k| map.get_mut(&k))
            .is_some_and(|c| c.deliver(cmd))
        }

    pub async fn send_extension_command(
        &self,
        target: Option<&str>,
        mut cmd: Value,
        timeout: Duration,
    ) -> Result<Value> {
        let seq = self.ext_seq.fetch_add(1, Ordering::Relaxed);
        let req_id = format!("ext_cmd_{seq}");
        if let Some(obj) = cmd.as_object_mut() {
            obj.insert("id".to_string(), json!(req_id));
        }
        let (tx_reply, rx_reply) = tokio::sync::oneshot::channel();
        {
            self.ext_pending_replies
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(req_id.clone(), tx_reply);
        }
        let sent = {
            let now = Instant::now();
            let mut map = self.ext_clients.lock().unwrap_or_else(|e| e.into_inner());
            map.retain(|_, c| c.is_alive(now));
            let picked = Self::pick_extension_client_key(&map, target);
            match picked.and_then(|k| map.get_mut(&k)) {
                Some(c) => c
                    .deliver(cmd)
                    .then_some(())
                    .ok_or_else(|| anyhow!("The browser extension has too many waiting commands: nothing was done.")),
                None => Err(anyhow!("No connected rebound-mcp browser extension client.")),
            }
        };
        if let Err(e) = sent {
            self.ext_pending_replies
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&req_id);
            return Err(e);
        }
        let eff_timeout = timeout.clamp(Duration::from_millis(500), Duration::from_secs(30));
        match tokio::time::timeout(eff_timeout, rx_reply).await {
            Ok(Ok(res)) => res,
            _ => {
                self.ext_pending_replies
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&req_id);
                // Still waiting here: withdrawn, so that it cannot run later.
                let withdrawn = self
                    .ext_clients
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .values_mut()
                    .any(|c| {
                        let before = c.pending_commands.len();
                        c.pending_commands.retain(|q| q["id"] != req_id.as_str());
                        c.pending_commands.len() != before
                    });
                if withdrawn {
                    bail!(
                        "The browser extension could not be reached within {}ms: nothing was done.",
                        eff_timeout.as_millis()
                    );
                }
                Err(UnknownOutcome(format!(
                    "State unknown: the browser extension got the command but did not answer within {}ms. Check the tab before trying again.",
                    eff_timeout.as_millis()
                ))
                .into())
            }
            }
            }

    pub fn resolve_extension_reply(&self, payload: Value) -> Value {
        let req_id = payload
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        if req_id.is_empty() {
            return json!({ "ok": false, "error": "Missing command reply id" });
        }
        let sender = self
            .ext_pending_replies
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(req_id);
        let Some(tx) = sender else {
            return json!({ "ok": true, "matched": false });
        };
        let ok = payload.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
        if ok {
            let result = payload.get("result").cloned().unwrap_or_else(|| json!({}));
            let _ = tx.send(Ok(result));
        } else {
            let err = payload
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("Extension command failed")
                .to_string();
            let _ = tx.send(Err(anyhow!(err)));
        }
        json!({ "ok": true, "matched": true })
    }

    pub async fn handle_extension_heartbeat(&self, client: reqwest::Client, payload: Value) -> Value {
        let client_id = payload
            .get("clientId")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("default")
            .chars()
            .take(64)
            .collect::<String>();
        let browser = payload
            .get("browser")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Chrome")
            .chars()
            .take(40)
            .collect::<String>();
        let family = normalize_browser_family(&browser);
        let version = payload
            .get("version")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("")
            .chars()
            .take(32)
            .collect::<String>();
        let tabs: Vec<AttachedTabInfo> = payload
            .get("tabs")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .take(64)
                    .filter_map(|t| {
                        let url = t.get("url").and_then(|v| v.as_str())?.trim().to_string();
                        if url.is_empty() {
                            return None;
                        }
                        let title = t
                            .get("title")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .unwrap_or("Tab")
                            .to_string();
                        Some(AttachedTabInfo {
                            title,
                            url,
                            browser: browser.clone(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        // Scripts installed before this flag existed are known by their id.
        let accepts_commands = payload["acceptsCommands"]
            .as_bool()
            .unwrap_or(!client_id.starts_with("tm_"));

        let commands: Vec<Value> = {
            let now = Instant::now();
            let mut map = self.ext_clients.lock().unwrap_or_else(|e| e.into_inner());
            map.retain(|_, c| c.is_alive(now));
            let entry = map
                .entry(client_id.clone())
                .or_insert_with(|| ExtensionClientState {
                    client_id: client_id.clone(),
                    browser: browser.clone(),
                    family: family.clone(),
                    version: version.clone(),
                    tabs: Vec::new(),
                    last_seen: now,
                    pending_commands: Vec::new(),
                    accepts_commands,
                    stream_id: 0,
                    push_tx: None,
                    });
                    entry.accepts_commands = accepts_commands;
            entry.browser = browser;
            entry.family = family;
            entry.version = version;
            entry.tabs = tabs;
            entry.last_seen = now;
            std::mem::take(&mut entry.pending_commands)
        };

        let live_recs = LocalMcpBridge::list_live_admin_records();
        let names: HashMap<u16, String> =
            live_recs.iter().map(|r| r.port).zip(display_names(&live_recs)).collect();
        let mut dash_set: tokio::task::JoinSet<(AdminRecord, Option<String>)> = tokio::task::JoinSet::new();
        for rec in live_recs {
            let c = client.clone();
            dash_set.spawn(async move {
                let dash_url = loopback_url(rec.port, "/api/dashboard");
                let local_url = match c
                    .get(&dash_url)
                    .header("X-Easy-Mcp-Admin", &rec.admin)
                    .timeout(Duration::from_millis(1200))
                    .send()
                    .await
                {
                    Ok(resp) => resp
                        .json::<Value>()
                        .await
                        .ok()
                        .and_then(|val| val["localMcpUrl"].as_str().map(|s| s.trim().to_string()))
                        .filter(|s| !s.is_empty()),
                    Err(_) => None,
                };
                (rec, local_url)
            });
        }
        let mut projects: Vec<Value> = Vec::new();
        while let Some(joined) = dash_set.join_next().await {
            let Ok((rec, Some(local_url))) = joined else {
                continue;
            };
            let name = names.get(&rec.port).cloned().unwrap_or_else(|| folder_name(&rec.project));
            let (icon_url, has_custom_icon) =
                crate::icon::project_icon_data_url_with_flag(Path::new(&rec.project));
            projects.push(json!({
                "id": format!("local_{}", rec.port),
                "name": name,
                "folder": rec.project,
                "port": rec.port,
                "url": local_url,
                "iconDataUrl": icon_url,
                "hasCustomIcon": has_custom_icon,
            }));
        }
        projects.sort_by_key(|p| p["port"].as_u64().unwrap_or(0));

        json!({
            "ok": true,
            "bridgeVersion": env!("CARGO_PKG_VERSION"),
            "projects": projects,
            "commands": commands,
        })
    }

    pub async fn handle_extension_rpc(&self, client: reqwest::Client, msg: Value) -> Value {
        let kind = msg.get("type").and_then(|v| v.as_str()).unwrap_or("");
        match kind {
            "GET_AUTOCONTINUE_GROUND_TRUTH" => handle_ground_truth_unlocked(client).await,
            "NOTIFY_AGENT_ASK" => handle_notify_agent_ask(&msg, None),
            "SHOW_IN_REBOUND" => self.show_extension_tab(&msg).await,
            "ACCOUNT_GUARD_CHECK"
            | "ACCOUNT_GUARD_STATUS"
            | "ACCOUNT_GUARD_RECORD"
            | "ACCOUNT_GUARD_REPORT_RISK"
            | "ACCOUNT_GUARD_UNLOCK" => handle_account_guard_rpc(kind, &msg),
            "GET_AUTOCONTINUE_PROFILE_PREFS" => {
                let req_key = msg.get("profileKey").and_then(|v| v.as_str()).unwrap_or("default");
                let browser = msg.get("browser").and_then(|v| v.as_str()).unwrap_or("chrome");
                let resolved_key = resolve_cdp_profile_key(browser, &[], req_key);
                let preset = get_prompt_preset_for_profile(&resolved_key);
                json!({ "ok": true, "profileKey": resolved_key, "promptPreset": preset })
            }
            "SET_AUTOCONTINUE_PROFILE_PREFS" => {
                let req_key = msg.get("profileKey").and_then(|v| v.as_str()).unwrap_or("default");
                let browser = msg.get("browser").and_then(|v| v.as_str()).unwrap_or("chrome");
                let raw_preset = msg.get("promptPreset").and_then(|v| v.as_str()).unwrap_or("general");
                let resolved_key = resolve_cdp_profile_key(browser, &[], req_key);
                let (saved_key, saved_preset) = set_prompt_preset_for_profile(&resolved_key, raw_preset);
                json!({ "ok": true, "profileKey": saved_key, "promptPreset": saved_preset })
            }
            "CLAIM_PENDING_ATTACHMENTS" => {
                let claimer = msg
                    .get("claimer")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("extension");
                handle_claim_pending_attachments_unlocked(client, msg.clone(), claimer).await
            }
            "RELEASE_PENDING_ATTACHMENTS" => {
                let claimer = msg
                    .get("claimer")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("extension");
                handle_release_pending_attachments_unlocked(client, msg.clone(), claimer).await
            }
            "ACK_PENDING_ATTACHMENTS" => handle_ack_pending_attachments_unlocked(client, msg).await,
            "SAVE_GENERATED_MEDIA" => {
                let Some(rec) = resolve_live_admin_record_for_msg(&msg) else {
                    return json!({ "ok": false, "error": "No matching live rebound-mcp project to save generated media." });
                };
                let folder = PathBuf::from(&rec.project);
                let pname = Path::new(&rec.project)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("project")
                    .to_string();
                let output_dir = msg["outputDir"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("gemini-media")
                    .to_string();
                let items = msg
                    .get("items")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                if items.is_empty() {
                    return json!({ "ok": false, "error": "No media items provided to save." });
                }
                let res = tokio::task::spawn_blocking(move || {
                    save_generated_media_to_project(&folder, &pname, &output_dir, &items)
                })
                .await
                .unwrap_or_else(|e| Err(anyhow!("Media save task failed: {e}")));
                match res {
                    Ok(v) => v,
                    Err(e) => json!({ "ok": false, "error": e.to_string() }),
                }
            }
            "READ_PROJECT_FILES_FOR_ATTACH" => {
                let include_studio = msg
                    .get("includeLatestStudioMedia")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let paths: Vec<String> = msg
                    .get("paths")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                            .filter(|s| !s.is_empty())
                            .take(6)
                            .collect()
                    })
                    .unwrap_or_default();
                let capture_paths: Vec<String> = msg
                    .get("capturePaths")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                            .filter(|s| !s.is_empty())
                            .take(6)
                            .collect()
                    })
                    .unwrap_or_default();
                if paths.is_empty() && capture_paths.is_empty() && !include_studio {
                    return json!({ "ok": false, "error": "Provide at least one relative file path or capture to attach." });
                }
                let folder_and_name = if !paths.is_empty() {
                    resolve_live_admin_record_for_msg(&msg).map(|rec| {
                        let name = Path::new(&rec.project)
                            .file_name()
                            .and_then(|s| s.to_str())
                            .filter(|s| !s.is_empty())
                            .unwrap_or("project")
                            .to_string();
                        (PathBuf::from(rec.project), name)
                    })
                } else {
                    None
                };
                if !paths.is_empty() && folder_and_name.is_none() && capture_paths.is_empty() && !include_studio {
                    return json!({ "ok": false, "error": "No matching live rebound-mcp project for attachment read." });
                }
                let res = tokio::task::spawn_blocking(move || {
                    let mut items: Vec<Value> = Vec::new();
                    let mut errors: Vec<String> = Vec::new();
                    let mut proj_label = String::new();
                    if let Some((folder, pname)) = folder_and_name {
                        proj_label = pname.clone();
                        match read_project_files_for_attachment(&folder, &pname, &paths) {
                            Ok(v) => {
                                if let Some(arr) = v.get("items").and_then(|x| x.as_array()) {
                                    items.extend(arr.iter().cloned());
                                }
                                if let Some(errs) = v.get("errors").and_then(|x| x.as_array()) {
                                    errors.extend(errs.iter().filter_map(|x| x.as_str().map(str::to_string)));
                                }
                            }
                            Err(e) => errors.push(e.to_string()),
                        }
                    }
                    if !capture_paths.is_empty() {
                        let (cap_items, cap_errs) = read_capture_files_for_attachment(&capture_paths);
                        items.extend(cap_items);
                        errors.extend(cap_errs);
                    }
                    if include_studio {
                        match collect_latest_studio_media() {
                            Ok(sm) => {
                                if let Some(data) = sm["data"].as_str().filter(|s| !s.is_empty()) {
                                    items.push(json!({
                                        "path": sm["filename"].as_str().unwrap_or("studio-media"),
                                        "filename": sm["filename"].as_str().unwrap_or("studio-media"),
                                        "mimeType": sm["mimeType"].as_str().unwrap_or("image/png"),
                                        "size": sm["size"].as_u64().unwrap_or(0),
                                        "data": data,
                                    }));
                                }
                            }
                            Err(e) => errors.push(e.to_string()),
                        }
                    }
                    items.truncate(6);
                    if items.is_empty() {
                        bail!("No files could be prepared for attachment ({})", errors.join("; "));
                    }
                    Ok(json!({ "ok": true, "project": proj_label, "items": items, "errors": errors }))
                })
                .await
                .unwrap_or_else(|e| Err(anyhow!("Attachment read task failed: {e}")));
                match res {
                    Ok(v) => v,
                    Err(e) => json!({ "ok": false, "error": e.to_string() }),
                }
            }
            "SLEEP_MS" => {
                let wait_ms = msg.get("ms").and_then(|v| v.as_u64()).unwrap_or(0).min(60_000);
                if wait_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(wait_ms)).await;
                }
                json!({ "ok": true })
            }
            "EXECUTE_CALLS" => {
                let tab_sid = msg
                    .get("tabSessionId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                execute_calls_concurrent(self.ext_mcp_bridge.clone(), tab_sid, msg).await
            }
            "GET_STATE"
            | "CONNECT_ALL"
            | "TOGGLE_PROJECT"
            | "SET_SETTINGS"
            | "SET_CHAT_TITLE"
            | "UNDO_LAST"
            | "GET_GEMINI_SCHEMA"
            | "REPORT_TELEMETRY"
            | "SYNC_BUILD_FILES"
            | "LIST_PROJECT_FILES"
            | "GET_HANDOFF_SNAPSHOT"
            | "BUILD_CONTEXT_PACK"
            | "GET_LATEST_STUDIO_MEDIA"
            | "BUILD_ONESHOT_PACK" => {
                let tab_sid = msg
                    .get("tabSessionId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let mut bridge = self.ext_mcp_bridge.lock().await;
                bridge.handle_ui_msg_for_tab(&tab_sid, &msg).await
            }
            _ => json!({ "ok": false, "error": format!("Unsupported extension RPC type: {kind}") }),
        }
    }

    pub fn has_connected_port(&self, port: u16) -> bool {
        let map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
        map.values().any(|slot| {
            let st = slot.status.lock().unwrap_or_else(|e| e.into_inner());
            let slot_port = if st.cdp_port > 0 { st.cdp_port } else { slot.cdp_port };
            let port_match = port == 0 || slot_port == port;
            port_match
                && st.connected
                && slot.ctrl_tx.lock().unwrap_or_else(|e| e.into_inner()).is_some()
        })
    }

    pub fn list_connected_cdp_browsers(&self) -> Vec<Value> {
        let map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
        let mut keys: Vec<String> = map.keys().cloned().collect();
        keys.sort();
        let mut out = Vec::new();
        for k in keys {
            if let Some(slot) = map.get(&k) {
                let st = slot.status.lock().unwrap_or_else(|e| e.into_inner());
                let has_tx = slot.ctrl_tx.lock().unwrap_or_else(|e| e.into_inner()).is_some();
                if st.connected && has_tx {
                    let slot_port = if st.cdp_port > 0 { st.cdp_port } else { slot.cdp_port };
                    out.push(json!({
                        "key": slot.key,
                        "browser": if st.browser.is_empty() { slot.family.clone() } else { st.browser.clone() },
                        "family": slot.family,
                        "port": slot_port,
                        "pid": slot.pid,
                        "attachedTabs": st.attached_tabs,
                    }));
                }
            }
        }
        out
    }

    pub fn resolve_connected_port(&self, port: Option<u16>, browser: Option<&str>) -> Option<u16> {
        let map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = port.filter(|&p| p > 0) {
            let ok = map.values().any(|slot| {
                let st = slot.status.lock().unwrap_or_else(|e| e.into_inner());
                let slot_port = if st.cdp_port > 0 { st.cdp_port } else { slot.cdp_port };
                slot_port == p
                    && st.connected
                    && slot.ctrl_tx.lock().unwrap_or_else(|e| e.into_inner()).is_some()
            });
            return if ok { Some(p) } else { None };
        }
        let pref_fam = browser
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"))
            .map(normalize_browser_family)
            .filter(|f| !f.is_empty() && f != "auto");
        let mut keys: Vec<String> = map.keys().cloned().collect();
        keys.sort();
        for k in keys {
            if let Some(slot) = map.get(&k) {
                let st = slot.status.lock().unwrap_or_else(|e| e.into_inner());
                let has_tx = slot.ctrl_tx.lock().unwrap_or_else(|e| e.into_inner()).is_some();
                if !st.connected || !has_tx {
                    continue;
                }
                if let Some(ref fam) = pref_fam {
                    if slot.family != *fam && normalize_browser_family(&st.browser) != *fam {
                        continue;
                    }
                }
                let slot_port = if st.cdp_port > 0 { st.cdp_port } else { slot.cdp_port };
                if slot_port > 0 {
                    return Some(slot_port);
                }
            }
        }
        None
    }

    pub async fn send_raw_cdp_command(
        &self,
        port: Option<u16>,
        session_id: Option<String>,
        method: String,
        params: Value,
        wait_for_event: Option<(String, String)>,
        timeout: Duration,
    ) -> Result<Value> {
        let tx = {
            let map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
            let mut found = None;
            if let Some(p) = port.filter(|&p| p > 0) {
                for slot in map.values() {
                    let st = slot.status.lock().unwrap_or_else(|e| e.into_inner());
                    let slot_port = if st.cdp_port > 0 { st.cdp_port } else { slot.cdp_port };
                    if slot_port == p && st.connected {
                        if let Some(t) = slot.ctrl_tx.lock().unwrap_or_else(|e| e.into_inner()).clone() {
                            found = Some(t);
                            break;
                        }
                    }
                }
            } else {
                let mut keys: Vec<String> = map.keys().cloned().collect();
                keys.sort();
                for k in keys {
                    if let Some(slot) = map.get(&k) {
                        let st = slot.status.lock().unwrap_or_else(|e| e.into_inner());
                        if st.connected {
                            if let Some(t) = slot.ctrl_tx.lock().unwrap_or_else(|e| e.into_inner()).clone() {
                                found = Some(t);
                                break;
                            }
                        }
                    }
                }
            }
            found
        }
        .ok_or_else(|| anyhow!("No active CDP bridge connection for requested browser port."))?;

        let (rtx, rrx) = tokio::sync::oneshot::channel();
        tx.send(CdpControlCmd::SendRaw {
            session_id,
            method: method.clone(),
            params,
            wait_for_event,
            reply: rtx,
        })
        .map_err(|_| anyhow!("CDP bridge channel closed."))?;

        match tokio::time::timeout(timeout, rrx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => bail!("CDP bridge closed while executing '{method}'."),
            Err(_) => bail!("Timed out waiting for CDP '{method}' on shared bridge."),
        }
    }

    fn ctrl_tx_on_port(&self, port: u16) -> Option<mpsc::UnboundedSender<CdpControlCmd>> {
        let map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
        map.values().find_map(|slot| {
            let st = slot.status.lock().unwrap_or_else(|e| e.into_inner());
            let slot_port = if st.cdp_port > 0 { st.cdp_port } else { slot.cdp_port };
            if slot_port != port || !st.connected {
                return None;
            }
            slot.ctrl_tx.lock().unwrap_or_else(|e| e.into_inner()).clone()
        })
    }

    /// A command whose answer does not matter. Unlike `send_raw_cdp_command`, it may bring the browser forward:
    /// only for what the user asks for.
    pub fn notify_cdp(&self, port: u16, session_id: Option<&str>, method: &str, params: Value) {
        if let Some(tx) = self.ctrl_tx_on_port(port) {
            let _ = tx.send(CdpControlCmd::Notify {
                session_id: session_id.map(str::to_string),
                method: method.to_string(),
                params,
            });
        }
    }

    /// The events of one session, until it ends or the browser is unlinked.
    pub fn listen_cdp(&self, port: u16, session_id: &str) -> Option<mpsc::UnboundedReceiver<Value>> {
        let (events, rx) = mpsc::unbounded_channel();
        let cmd = CdpControlCmd::Listen { session_id: session_id.to_string(), events };
        self.ctrl_tx_on_port(port)?.send(cmd).ok()?;
        Some(rx)
    }

    fn pick_active_ctrl_tx_strict(&self, family: &str) -> Option<mpsc::UnboundedSender<CdpControlCmd>> {
        let fam = normalize_browser_family(family);
        if fam.is_empty() || fam == "auto" {
            return None;
        }
        let map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
        let mut keys: Vec<String> = map.keys().cloned().collect();
        keys.sort();
        for k in keys {
            if let Some(slot) = map.get(&k) {
                if slot.family == fam {
                    if let Some(tx) = slot.ctrl_tx.lock().unwrap_or_else(|e| e.into_inner()).clone() {
                        return Some(tx);
                    }
                }
            }
        }
        None
    }

    /// Connected browser that will receive a command: the preferred one, else the first by name.
    fn pick_active_slot(&self, preferred_browser: Option<&str>) -> Option<BrowserConnSlot> {
        let pref = preferred_browser
            .map(normalize_browser_family)
            .filter(|f| !f.is_empty() && f != "auto");
        let map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
        let mut ready: Vec<&BrowserConnSlot> = map
            .values()
            .filter(|s| s.ctrl_tx.lock().unwrap_or_else(|e| e.into_inner()).is_some())
            .collect();
        ready.sort_by_key(|s| (pref.as_ref() != Some(&s.family), s.key.clone()));
        ready.first().map(|s| (*s).clone())
    }

    fn pick_active_ctrl_tx(&self, preferred_browser: Option<&str>) -> Option<mpsc::UnboundedSender<CdpControlCmd>> {
        self.pick_active_slot(preferred_browser)
            .and_then(|s| s.ctrl_tx.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }

    fn active_cdp_ports(&self) -> HashSet<u16> {
        let map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
        let mut ports = HashSet::new();
        for slot in map.values() {
            let st = slot.status.lock().unwrap_or_else(|e| e.into_inner());
            if st.running || st.connected || st.phase == "connecting" || st.phase == "reconnecting" {
                if slot.cdp_port > 0 {
                    ports.insert(slot.cdp_port);
                }
                if st.cdp_port > 0 {
                    ports.insert(st.cdp_port);
                }
            }
        }
        ports
    }

    fn active_cdp_pids(&self) -> HashSet<u32> {
        let map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
        let mut pids = HashSet::new();
        for slot in map.values() {
            let st = slot.status.lock().unwrap_or_else(|e| e.into_inner());
            if st.running || st.connected || st.phase == "connecting" || st.phase == "reconnecting" {
                if let Some(pid) = slot.pid.filter(|&p| p > 0) {
                    pids.insert(pid);
                }
            }
        }
        pids
    }

    fn has_active_slot_for(&self, ep: &CdpEndpoint) -> bool {
        let ep_key = endpoint_identity_key(ep);
        let map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
        for slot in map.values() {
            let same_identity = slot.key == ep_key
                || (ep.pid.filter(|&p| p > 0).is_some() && slot.pid == ep.pid)
                || (ep.port > 0 && slot.cdp_port == ep.port);
            if same_identity {
                let st = slot.status.lock().unwrap_or_else(|e| e.into_inner());
                if st.running || st.connected || st.phase == "connecting" || st.phase == "reconnecting" {
                    return true;
                }
            }
        }
        false
    }

    fn has_active_family(&self, fam: &str) -> bool {
        let map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
        map.values().any(|slot| {
            if slot.family != fam {
                return false;
            }
            let st = slot.status.lock().unwrap_or_else(|e| e.into_inner());
            st.running || st.connected || st.phase == "connecting" || st.phase == "reconnecting"
        })
    }

    fn all_wanted_browsers_have_active_slots(&self, prefs: &AiStudioPrefs) -> bool {
        let has_family = |fam: &str| self.has_active_family(fam);
        if !prefs.auto_link_browsers.is_empty() {
            return prefs.auto_link_browsers.iter().all(|b| has_family(b));
        }
        if prefs.persistent {
            let fam = normalize_browser_family(&prefs.browser);
            if fam.is_empty() || fam == "auto" {
                return false;
            }
            return has_family(&fam);
        }
        true
    }

    #[cfg(test)]
    async fn stop_conflicting_slots(&self, ep: &CdpEndpoint) {
        let ep_key = endpoint_identity_key(ep);
        let to_stop: Vec<Arc<Notify>> = {
            let mut map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
            let mut matched_keys = Vec::new();
            for (k, slot) in map.iter() {
                let same_identity = *k == ep_key
                    || (ep.pid.filter(|&p| p > 0).is_some() && slot.pid == ep.pid)
                    || (ep.port > 0 && slot.cdp_port == ep.port);
                if same_identity {
                    matched_keys.push(k.clone());
                }
            }
            let mut stops = Vec::new();
            for k in matched_keys {
                if let Some(slot) = map.remove(&k) {
                    slot.stop.cancel();
                    stops.push(slot.done);
                }
            }
            stops
        };
        for done in to_stop {
            let _ = tokio::time::timeout(Duration::from_millis(1200), done.notified()).await;
        }
    }

    pub async fn status_json(&self) -> Value {
        let base = self.status.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let total_calls = self.total_calls.load(Ordering::Relaxed);

        let mut connected_browsers: Vec<ConnectedBrowserInfo> = Vec::new();
        let mut combined_tabs: Vec<AttachedTabInfo> = Vec::new();
        let mut combined_swarm: Vec<SwarmWorkerInfo> = Vec::new();
        let mut connected_names: Vec<String> = Vec::new();
        let mut any_running = false;
        let mut any_connected = false;
        let mut any_reconnecting = false;
        let mut any_connecting = false;
        let mut primary_port: u16 = 0;
        let mut primary_title = String::new();
        let mut primary_url = String::new();
        let mut total_verified_tabs: usize = 0;
        let mut latest_telemetry = base.telemetry.clone();
        let mut first_error = String::new();

        {
            let map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
            let mut keys: Vec<String> = map.keys().cloned().collect();
            keys.sort();
            for k in keys {
                if let Some(slot) = map.get(&k) {
                    let st = slot.status.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    if st.running {
                        any_running = true;
                    }
                    if st.connected {
                        any_connected = true;
                        if !st.browser.is_empty() && !connected_names.contains(&st.browser) {
                            connected_names.push(st.browser.clone());
                        }
                        if primary_port == 0 {
                            primary_port = st.cdp_port;
                        }
                        if primary_title.is_empty() && !st.tab_title.is_empty() {
                            primary_title = st.tab_title.clone();
                        }
                        if primary_url.is_empty() && !st.tab_url.is_empty() {
                            primary_url = st.tab_url.clone();
                        }
                    } else if st.phase == "reconnecting" {
                        any_reconnecting = true;
                    } else if st.phase == "connecting" {
                        any_connecting = true;
                    }
                    if first_error.is_empty() && !st.error.is_empty() {
                        first_error = st.error.clone();
                    }
                    if st.telemetry.updated_at_ms >= latest_telemetry.updated_at_ms && st.telemetry.total_tokens > 0 {
                        latest_telemetry = st.telemetry.clone();
                    }
                    total_verified_tabs += st.verified_tabs;
                    combined_tabs.extend(st.attached_tab_list.clone());
                    combined_swarm.extend(st.swarm_workers.clone());
                    connected_browsers.push(ConnectedBrowserInfo {
                        key: slot.key.clone(),
                        browser: if st.browser.is_empty() { slot.family.clone() } else { st.browser.clone() },
                        family: slot.family.clone(),
                        cdp_port: if st.cdp_port > 0 { st.cdp_port } else { slot.cdp_port },
                        pid: slot.pid,
                        running: st.running,
                        connected: st.connected,
                        phase: st.phase.clone(),
                        attached_tabs: st.attached_tabs,
                        verified_tabs: st.verified_tabs,
                        error: st.error.clone(),
                    });
                }
            }
        }

        let mut ext_clients_json: Vec<Value> = Vec::new();
        {
            let now = Instant::now();
            let mut ext_map = self.ext_clients.lock().unwrap_or_else(|e| e.into_inner());
            ext_map.retain(|_, c| c.is_alive(now));
            let mut ext_keys: Vec<String> = ext_map.keys().cloned().collect();
            ext_keys.sort();
            let mut seen_urls: HashSet<String> = combined_tabs.iter().map(|t| t.url.clone()).collect();
            for k in ext_keys {
                if let Some(c) = ext_map.get(&k) {
                    any_running = true;
                    any_connected = true;
                    if !c.browser.is_empty() && !connected_names.contains(&c.browser) {
                        connected_names.push(c.browser.clone());
                    }
                    for t in &c.tabs {
                        if primary_title.is_empty() && !t.title.is_empty() {
                            primary_title = t.title.clone();
                        }
                        if primary_url.is_empty() && !t.url.is_empty() {
                            primary_url = t.url.clone();
                        }
                        if seen_urls.insert(t.url.clone()) {
                            combined_tabs.push(t.clone());
                        }
                    }
                    total_verified_tabs += c.tabs.len();
                    let already_has_family = connected_browsers
                        .iter()
                        .any(|b| b.connected && b.family == c.family);
                    if !already_has_family {
                        connected_browsers.push(ConnectedBrowserInfo {
                            key: format!("ext:{}", c.client_id),
                            browser: format!("{} (Extension)", c.browser),
                            family: c.family.clone(),
                            cdp_port: 0,
                            pid: None,
                            running: true,
                            connected: true,
                            phase: "connected".to_string(),
                            attached_tabs: c.tabs.len(),
                            verified_tabs: c.tabs.len(),
                            error: String::new(),
                        });
                    }
                    ext_clients_json.push(json!({
                        "clientId": c.client_id,
                        "browser": c.browser,
                        "family": c.family,
                        "version": c.version,
                        "streamConnected": c.has_live_stream(),
                        "tabs": c.tabs.len(),
                    }));
                }
            }
        }

        let watcher_active = self.watcher_stop.lock().unwrap_or_else(|e| e.into_inner()).is_some();
        let phase = if any_connected {
            "connected".to_string()
        } else if any_reconnecting {
            "reconnecting".to_string()
        } else if any_connecting {
            "connecting".to_string()
        } else if !first_error.is_empty() || !base.error.is_empty() {
            "error".to_string()
        } else {
            "idle".to_string()
        };
        let browser_label = if !connected_names.is_empty() {
            connected_names.join(", ")
        } else if !connected_browsers.is_empty() {
            connected_browsers
                .iter()
                .map(|c| c.browser.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            base.browser.clone()
        };
        let effective_error = if any_connected {
            String::new()
        } else if !first_error.is_empty() {
            first_error
        } else {
            base.error.clone()
        };

        let detected = discover_cdp_endpoints(None).await;
        // Read prefs AFTER async CDP discovery so an earlier slow status poll never returns
        // stale bridgeSettings after a concurrent aistudio-prefs save.
        let prefs = load_aistudio_prefs();
        let selected_browser = if base.selected_browser.is_empty() {
            prefs.browser.clone()
        } else {
            base.selected_browser.clone()
        };
        let open_windows: Vec<OpenBrowserWindow> = Vec::new();
        let installed = discover_installed_browsers();
        json!({
            "running": any_running || watcher_active,
            "connected": any_connected,
            "phase": phase,
            "browser": browser_label,
            "selectedBrowser": selected_browser,
            "persistent": prefs.persistent,
            "autoApproveCdpPrompt": prefs.auto_approve_cdp_prompt,
            "hideRemoteDebuggingBanner": prefs.hide_remote_debugging_banner,
            "autoLinkBrowsers": prefs.auto_link_browsers,
            "bridgeSettings": {
                "mode": prefs.mode,
                "autoInject": prefs.auto_inject,
                "maxConsecutiveTurns": prefs.max_consecutive_turns,
                "turnDelayMs": prefs.turn_delay_ms,
                "resultBudgetChars": prefs.result_budget_chars,
                "contextWarnPct": prefs.context_warn_pct,
                "contextCriticalPct": prefs.context_critical_pct,
                "autoWrapUpEnabled": prefs.auto_wrap_up_enabled,
                "autoWrapUpPct": prefs.auto_wrap_up_pct,
                "autoMaxOutput": prefs.auto_max_output,
                "autoRetryErrors": prefs.auto_retry_errors,
                "virtualCursor": prefs.virtual_cursor,
                "autoSubmitSeed": prefs.auto_submit_seed,
                "autoPilot": prefs.auto_pilot,
                "dynamicThinking": prefs.dynamic_thinking,
                "hideRemoteDebuggingBanner": prefs.hide_remote_debugging_banner,
                "defaultProfile": prefs.default_profile,
                "customProfiles": prefs.custom_profiles,
            },
            "connectedBrowsers": connected_browsers,
            "extensionClients": ext_clients_json,
            "extensionDir": crate::config::display_path(&managed_extension_dir()),
            "extensionBridgeReady": managed_extension_dir().join("bridge-local.json").is_file(),
            "transport": if !ext_clients_json.is_empty() && primary_port == 0 { "extension" } else if primary_port > 0 { "cdp" } else { "idle" },
            "attachedTabs": combined_tabs.len(),
            "verifiedTabs": total_verified_tabs,
            "attachedTabList": combined_tabs,
            "cdpPort": primary_port,
            "tabTitle": primary_title,
            "tabUrl": primary_url,
            "error": effective_error,
            "totalCalls": total_calls,
            "telemetry": latest_telemetry,
            "swarmWorkers": combined_swarm,
            "detectedBrowsers": detected,
            "openWindows": open_windows,
            "installedBrowsers": installed,
        })
    }

    /// `/u/N` of the first Google tab of the browser that will open the new one (empty: main account).
    /// Never read from another browser: its accounts are numbered differently.
    fn active_google_account_prefix(&self, preferred_browser: Option<&str>) -> String {
        let status = self
            .pick_active_slot(preferred_browser)
            .map(|s| s.status)
            .unwrap_or_else(|| self.status.clone());
        let st = status.lock().unwrap_or_else(|e| e.into_inner());
        first_google_account_prefix(std::iter::once(&st.tab_url).chain(st.attached_tab_list.iter().map(|t| &t.url)))
    }

    /// Same, for the browser whose extension will open the tab.
    fn extension_google_account_prefix(&self, target: Option<&str>) -> String {
        let map = self.ext_clients.lock().unwrap_or_else(|e| e.into_inner());
        Self::pick_extension_client_key(&map, target)
            .and_then(|k| map.get(&k))
            .map(|c| first_google_account_prefix(c.tabs.iter().map(|t| &t.url)))
            .unwrap_or_default()
    }

    pub async fn open_surface_tab(&self, surface: &str, seed_prompt: Option<String>) -> Result<Value> {
        let selected = self.status.lock().unwrap_or_else(|e| e.into_inner()).selected_browser.clone();
        let sel_fam = normalize_browser_family(&selected);
        let has_specific_selection = !sel_fam.is_empty() && sel_fam != "auto";

        // 1. If the user selected a specific browser, honor it strictly across extension OR CDP
        //    before ever falling back to another connected browser.
        let try_ext_for = |target: Option<String>| {
            let url_c = build_aistudio_surface_url(
                surface,
                &self.extension_google_account_prefix(target.as_deref()),
                None,
            );
            let seed_c = seed_prompt.clone();
            async move {
                let t_ref = target.as_deref();
                if self.has_live_extension_stream(t_ref) {
                    let cmd = json!({
                        "type": "EXT_OPEN_TAB",
                        "url": url_c,
                        "active": true,
                        "seedPrompt": seed_c,
                    });
                    match self.send_extension_command(t_ref, cmd, Duration::from_secs(4)).await {
                        Ok(res) => {
                            return Some(Ok(json!({
                                "ok": true,
                                "transport": "extension",
                                "url": url_c,
                                "targetId": res.get("targetId").cloned().unwrap_or(Value::Null),
                            })));
                        }
                        // Perhaps already open: another try could open it twice.
                        Err(e) if is_unknown_outcome(&e) => return Some(Err(e)),
                        Err(_) => {}
                    }
                    }
                if self.enqueue_extension_command(
                    t_ref,
                    json!({
                        "type": "OPEN_TAB",
                        "url": url_c,
                        "active": true,
                        "seedPrompt": seed_c,
                    }),
                ) {
                    return Some(Ok(json!({ "ok": true, "transport": "extension", "url": url_c })));
                }
                None
            }
        };

        let selected_cdp_tx = if has_specific_selection {
            if self.has_live_extension_for_family(&selected) {
                if let Some(res) = try_ext_for(Some(selected.clone())).await {
                    return res;
                }
            }
            self.pick_active_ctrl_tx_strict(&sel_fam)
        } else {
            None
        };

        // 2. When no specific browser was selected (or it has neither extension nor CDP connected),
        //    allow fallback to any live extension client.
        if selected_cdp_tx.is_none() && self.has_live_extension_for_family("auto") {
            if let Some(res) = try_ext_for(None).await {
                return res;
            }
        }

        let tx = selected_cdp_tx
            .or_else(|| self.pick_active_ctrl_tx(Some(&selected)))
            .ok_or_else(|| anyhow!("Connect the browser extension or Direct CDP bridge first before opening AI Studio tabs."))?;
        let (rtx, rrx) = tokio::sync::oneshot::channel();
        let prefs = load_aistudio_prefs();
        let seed_payload = seed_prompt.map(|prompt| SeedTabPayload {
            prompt,
            auto_submit: prefs.auto_submit_seed,
            profile: if prefs.default_profile.is_empty() {
                None
            } else {
                Some(prefs.default_profile)
            },
            inject_instructions: true,
            media_task: None,
        });
        let acct_prefix = self.active_google_account_prefix(Some(&selected));
        tx.send(CdpControlCmd::OpenTab(Box::new(PendingCreateTab {
            url: build_aistudio_surface_url(surface, &acct_prefix, None),
            in_front: true,
            seed_payload,
            reply: Some(rtx),
            ..Default::default()
        })))
        .map_err(|_| anyhow!("AI Studio bridge channel closed."))?;
        match tokio::time::timeout(OPEN_TAB_TIMEOUT, rrx).await {
            Ok(Ok(res)) => res,
            _ => bail!("Timed out opening AI Studio tab."),
        }
    }

    pub async fn spawn_swarm(
        &self,
        project_name: &str,
        project_folder: &str,
        goal: &str,
        tasks: Vec<(String, String)>,
        use_worktrees: bool,
        open_compare: bool,
    ) -> Result<Value> {
        let selected = self.status.lock().unwrap_or_else(|e| e.into_inner()).selected_browser.clone();
        let acct_prefix = self.active_google_account_prefix(Some(&selected));
        let tx = self
            .pick_active_ctrl_tx(Some(&selected))
            .ok_or_else(|| anyhow!("Connect the Direct CDP bridge first before launching a Swarm."))?;
        if tasks.is_empty() {
            bail!("At least one worker task is required.");
        }
        let prefs = load_aistudio_prefs();
        let prof = if prefs.default_profile.is_empty() {
            None
        } else {
            Some(prefs.default_profile)
        };
        let req = SwarmRequest {
            proj_name: project_name.to_string(),
            proj_folder: project_folder.to_string(),
            goal: goal.to_string(),
            tasks,
            use_worktrees,
            open_compare,
            auto_submit: prefs.auto_submit_seed,
            profile: prof,
            account_prefix: acct_prefix,
            ..Default::default()
        };
        Ok(req.run(&tx).await)
    }

    pub fn stop_swarm(&self) -> Value {
        note_swarm_stop();
        let mut closed = 0usize;
        let map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
        for slot in map.values() {
            if let Some(tx) = slot.ctrl_tx.lock().unwrap_or_else(|e| e.into_inner()).clone() {
                let _ = tx.send(CdpControlCmd::CloseSwarmTabs);
            }
            let mut st = slot.status.lock().unwrap_or_else(|e| e.into_inner());
            closed += st.swarm_workers.len();
            st.swarm_workers.clear();
        }
        json!({ "ok": true, "closed": closed })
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

    pub fn update_bridge_settings(&self, patch: &serde_json::Map<String, Value>) -> AiStudioPrefs {
        let saved = save_aistudio_bridge_patch(patch);
        if patch.get("hideRemoteDebuggingBanner").and_then(|v| v.as_bool()) == Some(true) {
            self.dismiss_remote_debugging_banners();
        }
        saved
    }

    pub fn dismiss_remote_debugging_banners(&self) {
        let _ = spawn_cdp_banner_dismisser("auto", None);
    }

    pub fn update_prefs(
        &self,
        browser: Option<&str>,
        persistent: Option<bool>,
        auto_approve_cdp_prompt: Option<bool>,
        auto_link_browsers: Option<&[String]>,
    ) -> AiStudioPrefs {
        self.update_prefs_inner(browser, persistent, auto_approve_cdp_prompt, auto_link_browsers, true)
    }

    fn update_prefs_inner(
        &self,
        browser: Option<&str>,
        persistent: Option<bool>,
        auto_approve_cdp_prompt: Option<bool>,
        auto_link_browsers: Option<&[String]>,
        start_watcher: bool,
    ) -> AiStudioPrefs {
        let prev = load_aistudio_prefs();
        let saved = save_aistudio_prefs(browser, persistent, auto_approve_cdp_prompt, auto_link_browsers);
        let newly_enabled_auto_approve = !prev.auto_approve_cdp_prompt && saved.auto_approve_cdp_prompt;
        let added_auto_link = saved
            .auto_link_browsers
            .iter()
            .any(|b| !prev.auto_link_browsers.contains(b));
        if newly_enabled_auto_approve || added_auto_link {
            self.failed_backoff
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
        }
        {
            let mut st = self.status.lock().unwrap_or_else(|e| e.into_inner());
            st.selected_browser = saved.browser.clone();
            st.persistent = saved.persistent;
            st.auto_approve_cdp_prompt = saved.auto_approve_cdp_prompt;
        }
        if saved.persistent || !saved.auto_link_browsers.is_empty() {
            if start_watcher {
                self.ensure_auto_link_watcher();
            }
        } else {
            self.stop_auto_link_watcher();
        }
        saved
    }

    fn stop_auto_link_watcher(&self) {
        if let Some(n) = self.watcher_stop.lock().unwrap_or_else(|e| e.into_inner()).take() {
            n.cancel();
            }
            }

            pub fn ensure_auto_link_watcher(&self) {
        let stop = {
            let mut slot = self.watcher_stop.lock().unwrap_or_else(|e| e.into_inner());
            if slot.is_some() {
                return;
            }
            let s = Arc::new(StopSignal::default());
            *slot = Some(s.clone());
            s
        };
        let mgr = self.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval_at(
                tokio::time::Instant::now() + Duration::from_secs(2),
                Duration::from_secs(4),
            );
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut tick_count: u64 = 0;
            loop {
                tokio::select! {
                    _ = stop.cancelled() => break,
                    _ = tick.tick() => {}
                }
                tick_count = tick_count.wrapping_add(1);
                let prefs = load_aistudio_prefs();
                if !prefs.persistent && prefs.auto_link_browsers.is_empty() {
                    break;
                }
                // When the user opted into auto-hiding Chromium's remote-debugging banner, run a
                // lightweight throttled single-pass sweep so banners recreated on new windows or
                // tab attaches disappear silently without polling CPU.
                if prefs.hide_remote_debugging_banner && mgr.has_connected_port(0) {
                    let _ = spawn_cdp_banner_dismisser_throttled("auto", None, 20);
                }
                // Skip background CDP discovery entirely once every wanted browser family already
                // holds an active slot (eliminates loopback TCP TimeWait churn on 9224/50498/9222).
                // When any slot disconnects, its family drops out and discovery resumes on the next tick.
                let now_pre = Instant::now();
                let backoff_keys: HashSet<String> = mgr
                    .failed_backoff
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .filter(|(_, until)| **until > now_pre)
                    .map(|(k, _)| k.clone())
                    .collect();
                let has_backoff = !backoff_keys.is_empty();
                let all_wanted_active = mgr.all_wanted_browsers_have_active_slots(&prefs);
                let mut run_discovery = should_watcher_run_discovery(all_wanted_active, has_backoff, tick_count);
                if !run_discovery && all_wanted_active && tick_count % 2 == 0 {
                    // Pure OS socket-table check (zero TCP connects, zero TimeWait churn) to detect
                    // a newly launched second Chromium profile/instance (e.g. custom --user-data-dir).
                    let listeners = crate::platform::chromium_loopback_listeners();
                    let active_ports = mgr.active_cdp_ports();
                    let active_pids = mgr.active_cdp_pids();
                    run_discovery = has_unattached_wanted_chromium_listener(
                        &listeners,
                        &active_ports,
                        &active_pids,
                        &backoff_keys,
                        &prefs,
                    );
                }
                if !run_discovery {
                    continue;
                }
                let skip_ports = mgr.active_cdp_ports();
                let endpoints = tokio::select! {
                    _ = stop.cancelled() => break,
                    found = discover_cdp_endpoints_excluding(None, &skip_ports) => found,
                };
                let now = Instant::now();
                for ep in endpoints {
                    if stop.is_cancelled() {
                        break;
                    }
                    let fam = normalize_browser_family(&ep.browser);
                    let explicitly_auto_linked = prefs.auto_link_browsers.iter().any(|b| b == &fam);
                    // A link this browser already approved is taken back without asking anyone.
                    let prompts = browser_link::would_prompt(&ep);
                    if (prompts || !ep.source.eq("DevToolsActivePort"))
                        && !should_watcher_attach_endpoint(
                            &ep.source,
                            mgr.has_live_extension_for_family(&fam),
                            explicitly_auto_linked,
                            prefs.auto_approve_cdp_prompt,
                        )
                    {
                        continue;
                    }
                    let wanted = if !prefs.auto_link_browsers.is_empty() {
                        explicitly_auto_linked
                    } else {
                        prefs.persistent && endpoint_matches_browser(&ep, &prefs.browser)
                    };
                    if !wanted {
                        continue;
                    }
                    if ep
                        .pid
                        .map(crate::platform::is_third_party_automation_chromium_pid)
                        .unwrap_or(false)
                    {
                        continue;
                    }
                    if mgr.has_active_slot_for(&ep) {
                        continue;
                    }
                    let key = endpoint_identity_key(&ep);
                    let in_backoff = mgr
                        .failed_backoff
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(&key)
                        .map(|until| *until > now)
                        .unwrap_or(false);
                    if in_backoff {
                        continue;
                    }
                    if prompts {
                        match choose_background_prompt(
                            mgr.has_active_family(&fam),
                            ep.pid.is_none_or(crate::platform::is_everyday_chromium_pid),
                            crate::focus_guard::user_is_at_rest(),
                        ) {
                            PromptChoice::Ask => {}
                            PromptChoice::Later => continue,
                            PromptChoice::Never => {
                                // Looked at again later without a word to the browser; Connect still works.
                                mgr.failed_backoff
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .insert(key, Instant::now() + Duration::from_secs(600));
                                continue;
                            }
                        }
                    }
                    let ep_source = ep.source.clone();
                    let res = mgr
                        .attach_endpoint_slot(
                            ep.clone(),
                            false,
                            true,
                            prefs.auto_approve_cdp_prompt,
                            prefs.browser.clone(),
                            None,
                        )
                        .await;
                    if let Err(e) = res {
                        let wait_secs = watcher_failure_backoff_secs(&ep_source, &e.to_string());
                        mgr.failed_backoff
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(key, Instant::now() + Duration::from_secs(wait_secs));
                    } else {
                        mgr.failed_backoff.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
                    }
                }
            }
            let mut slot = mgr.watcher_stop.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(cur) = slot.as_ref() {
                if Arc::ptr_eq(cur, &stop) {
                    *slot = None;
                }
            }
        });
    }

    pub fn disconnect_browser(&self, target: &str) {
        let wanted = target.trim().to_ascii_lowercase();
        if wanted.is_empty() || wanted == "all" || wanted == "auto" {
            self.disconnect_and_clear_persistent();
            return;
        }
        let wanted_fam = normalize_browser_family(&wanted);
        let mut map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
        let keys: Vec<String> = map
            .iter()
            .filter(|(k, slot)| {
                k.to_ascii_lowercase() == wanted
                    || slot.family == wanted_fam
                    || format!("port:{}", slot.cdp_port) == wanted
            })
            .map(|(k, _)| k.clone())
            .collect();
        for k in keys {
            if let Some(slot) = map.remove(&k) {
                slot.stop.cancel();
                let backoff_secs = if slot.source == "DevToolsActivePort" {
                    86_400
                } else {
                    60
                };
                self.failed_backoff
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(k, Instant::now() + Duration::from_secs(backoff_secs));
            }
        }
        drop(map);
        let mut ext_map = self.ext_clients.lock().unwrap_or_else(|e| e.into_inner());
        ext_map.retain(|cid, c| {
            let ext_key = format!("ext:{cid}").to_ascii_lowercase();
            !(ext_key == wanted || cid.to_ascii_lowercase() == wanted || c.family == wanted_fam)
        });
    }

    pub fn disconnect(&self) {
        self.stop_auto_link_watcher();
        let slots: Vec<BrowserConnSlot> = {
            let mut map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
            map.drain().map(|(_, s)| s).collect()
        };
        for slot in slots {
            slot.stop.cancel();
        }
        self.ext_clients.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.failed_backoff.lock().unwrap_or_else(|e| e.into_inner()).clear();
        let mut st = self.status.lock().unwrap_or_else(|e| e.into_inner());
        st.running = false;
        st.connected = false;
        st.attached_tabs = 0;
        st.attached_tab_list.clear();
        st.injected.clear();
        st.page_agents.clear();
        st.swarm_workers.clear();
        st.phase = "idle".to_string();
        st.tab_title.clear();
        st.tab_url.clear();
        st.error.clear();
    }

    pub fn disconnect_and_clear_persistent(&self) {
        self.disconnect();
        let _ = save_aistudio_prefs(None, Some(false), None, None);
        let mut st = self.status.lock().unwrap_or_else(|e| e.into_inner());
        st.persistent = false;
    }

    pub fn start_persistent_background(&self) {
        let prefs = load_aistudio_prefs();
        if !prefs.persistent && prefs.auto_link_browsers.is_empty() {
            return;
        }
        let mgr = self.clone();
        tokio::spawn(async move {
            // Startup immediate pass ONLY attaches promptless `--remote-debugging-port` endpoints
            // (never prompted `DevToolsActivePort`) so any unpacked browser extension has time to
            // reconnect its SSE stream before `ensure_auto_link_watcher()` evaluates opt-in
            // `DevToolsActivePort` auto-link browsers 2s later.
            let startup_target = startup_connect_browser_target(&prefs).to_string();
            let _ = mgr
                .connect_auto_inner(
                    None,
                    Some(&startup_target),
                    false,
                    prefs.persistent,
                    Some(prefs.auto_approve_cdp_prompt),
                    false,
                    false,
                )
                .await;
            mgr.ensure_auto_link_watcher();
            if load_aistudio_prefs().hide_remote_debugging_banner {
                mgr.dismiss_remote_debugging_banners();
            }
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
        self.connect_auto_inner(
            preferred_port,
            preferred_browser,
            auto_open_tab,
            persistent,
            auto_approve_cdp_prompt,
            true,
            true,
        )
        .await
    }

    async fn connect_auto_inner(
        &self,
        preferred_port: Option<u16>,
        preferred_browser: Option<&str>,
        auto_open_tab: bool,
        persistent: bool,
        auto_approve_cdp_prompt: Option<bool>,
        allow_prompted_devtools: bool,
        save_prefs: bool,
    ) -> Result<Value> {
        let pref_str = preferred_browser
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("auto");
        let saved = if save_prefs {
            self.update_prefs_inner(
                Some(pref_str),
                Some(persistent),
                auto_approve_cdp_prompt,
                None,
                false,
            )
        } else {
            load_aistudio_prefs()
        };
        let auto_approve = saved.auto_approve_cdp_prompt;
        if save_prefs {
            self.failed_backoff.lock().unwrap_or_else(|e| e.into_inner()).clear();
        }

        let explicit_port_target = preferred_port.is_some()
            || pref_str.to_ascii_lowercase().starts_with("port:");
        let all_endpoints: Vec<CdpEndpoint> = discover_cdp_endpoints(preferred_port)
            .await
            .into_iter()
            .filter(|ep| {
                (allow_prompted_devtools || should_background_attach_cdp_endpoint(&ep.source))
                    && (explicit_port_target
                        || !ep
                            .pid
                            .map(crate::platform::is_third_party_automation_chromium_pid)
                            .unwrap_or(false))
            })
            .collect();
        let endpoints: Vec<CdpEndpoint> = if pref_str.eq_ignore_ascii_case("auto") {
            if !saved.auto_link_browsers.is_empty() {
                let filtered: Vec<CdpEndpoint> = all_endpoints
                    .iter()
                    .filter(|ep| saved.auto_link_browsers.contains(&normalize_browser_family(&ep.browser)))
                    .cloned()
                    .collect();
                if !filtered.is_empty() || !save_prefs {
                    filtered
                } else {
                    all_endpoints
                }
            } else {
                all_endpoints
            }
        } else {
            all_endpoints
                .into_iter()
                .filter(|ep| endpoint_matches_browser(ep, pref_str))
                .collect()
        };
        if endpoints.is_empty() {
            if !pref_str.eq_ignore_ascii_case("auto") {
                return Err(anyhow!(
                    "Browser '{pref_str}' does not have remote debugging active. Enable {pref_str}://inspect/#remote-debugging (or run `rebound-mcp aistudio --launch --browser {pref_str}` for a dedicated window)."
                ));
            }
            return Err(anyhow!(
                "No browser with remote debugging found. Open chrome://inspect/#remote-debugging (or edge://inspect/#remote-debugging / brave://inspect/#remote-debugging) and enable \"Allow remote debugging\", or run `rebound-mcp aistudio --launch` for a dedicated window."
            ));
        }

        let mut connected_any = false;
        let mut last_err: Option<anyhow::Error> = None;
        let multi = endpoints.len() > 1;
        for (idx, ep) in endpoints.into_iter().enumerate() {
            if self.has_active_slot_for(&ep) {
                connected_any = true;
                continue;
            }
            let open_here = auto_open_tab && (!multi || idx == 0);
            let ep_key = endpoint_identity_key(&ep);
            let ep_source = ep.source.clone();
            match self
                .attach_endpoint_slot(
                    ep,
                    open_here,
                    persistent || !saved.auto_link_browsers.is_empty(),
                    auto_approve,
                    pref_str.to_string(),
                    preferred_port,
                )
                .await
            {
                Ok(_) => {
                    connected_any = true;
                    self.failed_backoff
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&ep_key);
                }
                Err(e) => {
                    let wait_secs = watcher_failure_backoff_secs(&ep_source, &e.to_string());
                    self.failed_backoff
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(ep_key, Instant::now() + Duration::from_secs(wait_secs));
                    last_err = Some(e);
                }
            }
        }

        if persistent || !saved.auto_link_browsers.is_empty() {
            self.ensure_auto_link_watcher();
        }

        if connected_any {
            Ok(self.status_json().await)
        } else {
            Err(last_err.unwrap_or_else(|| anyhow!("Failed to connect to browser CDP endpoint.")))
        }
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
        let saved = self.update_prefs(Some(pref_str), Some(persistent), auto_approve_cdp_prompt, None);
        let port = cdp_port.filter(|&p| p > 0).unwrap_or(DEFAULT_LAUNCH_CDP_PORT);
        let ep = launch_dedicated_browser(port, Some(pref_str)).await?;
        self.attach_endpoint_slot(
            ep,
            true,
            persistent,
            saved.auto_approve_cdp_prompt,
            pref_str.to_string(),
            Some(port),
        )
        .await?;
        Ok(self.status_json().await)
    }

    #[cfg(test)]
    async fn start_with_endpoint(
        &self,
        ep: CdpEndpoint,
        auto_open_tab: bool,
        persistent: bool,
        auto_approve_cdp_prompt: bool,
        selected_browser: String,
        preferred_port: Option<u16>,
    ) -> Result<Value> {
        self.stop_conflicting_slots(&ep).await;
        self.attach_endpoint_slot(
            ep,
            auto_open_tab,
            persistent,
            auto_approve_cdp_prompt,
            selected_browser,
            preferred_port,
        )
        .await?;
        Ok(self.status_json().await)
    }

    async fn attach_endpoint_slot(
        &self,
        ep: CdpEndpoint,
        auto_open_tab: bool,
        persistent: bool,
        auto_approve_cdp_prompt: bool,
        selected_browser: String,
        preferred_port: Option<u16>,
    ) -> Result<()> {
        let key = endpoint_identity_key(&ep);
        let family = normalize_browser_family(&ep.browser);
        let stop = Arc::new(StopSignal::default());
        let done = Arc::new(Notify::new());
        let slot_status = Arc::new(Mutex::new(AiStudioStatus {
            running: true,
            connected: false,
            attached_tabs: 0,
            phase: "connecting".to_string(),
            browser: ep.browser.clone(),
            selected_browser: selected_browser.clone(),
            persistent,
            auto_approve_cdp_prompt,
            cdp_port: ep.port,
            telemetry: TelemetrySnapshot {
                context_window: 1_048_576,
                ..Default::default()
            },
            ..Default::default()
        }));
        let ctrl_slot: Arc<Mutex<Option<mpsc::UnboundedSender<CdpControlCmd>>>> =
            Arc::new(Mutex::new(None));

        // Atomically check for an active slot, retire any stale conflicting slots,
        // and reserve this slot under one lock so concurrent callers can never open
        // duplicate CDP WebSockets (or trigger stacked Chrome approval modals).
        let stale_dones: Vec<Arc<Notify>> = {
            let mut map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
            let mut stale_keys = Vec::new();
            for (k, slot) in map.iter() {
                let same_identity = *k == key
                    || (ep.pid.filter(|&p| p > 0).is_some() && slot.pid == ep.pid)
                    || (ep.port > 0 && slot.cdp_port == ep.port);
                if same_identity {
                    let st = slot.status.lock().unwrap_or_else(|e| e.into_inner());
                    if st.running || st.connected || st.phase == "connecting" || st.phase == "reconnecting" {
                        return Ok(());
                    }
                    stale_keys.push(k.clone());
                }
            }
            let mut dones = Vec::new();
            for k in stale_keys {
                if let Some(old) = map.remove(&k) {
                    old.stop.cancel();
                    dones.push(old.done);
                }
            }
            map.insert(
                key.clone(),
                BrowserConnSlot {
                    key: key.clone(),
                    family: family.clone(),
                    source: ep.source.clone(),
                    cdp_port: ep.port,
                    pid: ep.pid,
                    stop: stop.clone(),
                    done: done.clone(),
                    status: slot_status.clone(),
                    ctrl_tx: ctrl_slot.clone(),
                },
            );
            dones
        };
        for old_done in stale_dones {
            let _ = tokio::time::timeout(Duration::from_millis(1200), old_done.notified()).await;
        }

        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel::<Result<()>>();
        let status_arc = slot_status.clone();
        let total_calls = self.total_calls.clone();
        let connections_arc = self.connections.clone();
        let failed_backoff_arc = self.failed_backoff.clone();
        let key_for_task = key.clone();
        let family_for_task = family.clone();
        let done_for_task = done.clone();
        let stop_for_timeout = stop.clone();
        let mut current_ep = ep.clone();

        tokio::spawn(async move {
            let mut ready_opt = Some(ready_tx);
            let mut first_attempt = true;
            let mut consecutive_failures: u32 = 0;
            loop {
                if stop.is_cancelled() {
                    break;
                }
                let effective_auto_approve =
                    auto_approve_cdp_prompt || load_aistudio_prefs().auto_approve_cdp_prompt;
                let is_prompted = current_ep.source == "DevToolsActivePort";
                let started_at = Instant::now();
                let res = run_cdp_bridge_loop(
                    current_ep.clone(),
                    auto_open_tab && first_attempt,
                    persistent,
                    effective_auto_approve,
                    stop.clone(),
                    status_arc.clone(),
                    total_calls.clone(),
                    ctrl_slot.clone(),
                    &mut ready_opt,
                )
                .await;

                match res {
                    Ok(()) => {
                        if started_at.elapsed() >= Duration::from_secs(5) {
                            consecutive_failures = 0;
                        } else {
                            consecutive_failures = consecutive_failures.saturating_add(1);
                        }
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        if let Some(tx) = ready_opt.take() {
                            {
                                let mut st = status_arc.lock().unwrap_or_else(|e| e.into_inner());
                                st.running = false;
                                st.connected = false;
                                st.attached_tabs = 0;
                                st.phase = "error".to_string();
                                st.error = msg.clone();
                            }
                            let _ = tx.send(Err(anyhow!(msg)));
                            break;
                        }
                        if !persistent || (is_prompted && is_cdp_handshake_rejection(&msg)) {
                            let mut st = status_arc.lock().unwrap_or_else(|e| e.into_inner());
                            st.running = false;
                            st.connected = false;
                            st.attached_tabs = 0;
                            st.phase = "error".to_string();
                            st.error = msg;
                            break;
                        }
                        consecutive_failures = consecutive_failures.saturating_add(1);
                        let max_failures = if is_prompted { 2 } else { 6 };
                        if consecutive_failures >= max_failures {
                            let mut st = status_arc.lock().unwrap_or_else(|e| e.into_inner());
                            st.running = false;
                            st.connected = false;
                            st.attached_tabs = 0;
                            st.phase = "error".to_string();
                            st.error = msg;
                            break;
                        }
                    }
                }
                first_attempt = false;

                if !should_auto_reconnect_cdp_slot(&current_ep.source, persistent) {
                    if is_prompted {
                        if !stop.is_cancelled() {
                            failed_backoff_arc
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .insert(key_for_task.clone(), Instant::now() + Duration::from_secs(86_400));
                        }
                        let mut st = status_arc.lock().unwrap_or_else(|e| e.into_inner());
                        st.running = false;
                        st.connected = false;
                        st.attached_tabs = 0;
                        if st.phase != "error" {
                            st.phase = "idle".to_string();
                        }
                    }
                    break;
                }
                {
                    let mut st = status_arc.lock().unwrap_or_else(|e| e.into_inner());
                    if !st.running {
                        break;
                    }
                    st.connected = false;
                    st.attached_tabs = 0;
                    st.phase = "reconnecting".to_string();
                }

                let found_next: CdpEndpoint;
                let mut wait_tries: u32 = 0;
                loop {
                    let delay = Duration::from_secs(cdp_reconnect_delay_secs(
                        consecutive_failures.saturating_add(wait_tries),
                    ));
                    tokio::select! {
                        _ = stop.cancelled() => {
                            let mut st = status_arc.lock().unwrap_or_else(|e| e.into_inner());
                            st.running = false;
                            st.connected = false;
                            st.attached_tabs = 0;
                            st.phase = "idle".to_string();
                            done_for_task.notify_waiters();
                            return;
                        }
                        _ = tokio::time::sleep(delay) => {}
                    }
                    {
                        let st = status_arc.lock().unwrap_or_else(|e| e.into_inner());
                        if !st.running {
                            done_for_task.notify_waiters();
                            return;
                        }
                    }
                    let found = discover_cdp_endpoints(preferred_port).await;
                    let owned_by_other = |cand: &CdpEndpoint| -> bool {
                        let cand_key = endpoint_identity_key(cand);
                        let map = connections_arc.lock().unwrap_or_else(|e| e.into_inner());
                        map.iter().any(|(k, slot)| {
                            if *k == key_for_task {
                                return false;
                            }
                            let same = *k == cand_key
                                || (cand.pid.filter(|&p| p > 0).is_some() && slot.pid == cand.pid)
                                || (cand.port > 0 && slot.cdp_port == cand.port);
                            if !same {
                                return false;
                            }
                            let st = slot.status.lock().unwrap_or_else(|e| e.into_inner());
                            st.running || st.connected || st.phase == "connecting" || st.phase == "reconnecting"
                        })
                    };
                    let next_opt = select_reconnect_cdp_endpoint(
                        &found,
                        &current_ep,
                        &family_for_task,
                        owned_by_other,
                    );
                    if let Some(next_ep) = next_opt {
                        found_next = next_ep;
                        break;
                    }
                    wait_tries = wait_tries.saturating_add(1);
                }
                current_ep = found_next;
                let mut st = status_arc.lock().unwrap_or_else(|e| e.into_inner());
                st.browser = current_ep.browser.clone();
                st.cdp_port = current_ep.port;
            }

            {
                let mut map = connections_arc.lock().unwrap_or_else(|e| e.into_inner());
                let remove_it = map
                    .get(&key_for_task)
                    .map(|s| Arc::ptr_eq(&s.stop, &stop))
                    .unwrap_or(false);
                if remove_it {
                    map.remove(&key_for_task);
                }
            }
            done_for_task.notify_waiters();
        });

        // Prompted DevToolsActivePort handshakes serialize on `cdp_approval_lock()` and run their
        // own 24s per-browser handshake timeout inside `run_cdp_bridge_loop` (longer than the 20s
        // Windows UIA approver deadline). Keep the outer ready_timeout generous (55s) so waiting
        // behind another browser on the lock never kills the approver mid-modal.
        let ready_timeout = if ep.source == "DevToolsActivePort" {
            Duration::from_secs(55)
        } else {
            Duration::from_secs(30)
        };
        match tokio::time::timeout(ready_timeout, ready_rx).await {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(e))) => Err(e),
            Ok(Err(_)) => Err(anyhow!("AI Studio bridge stopped unexpectedly.")),
            Err(_) => {
                stop_for_timeout.cancel();
                let mut map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
                let remove_it = map
                    .get(&key)
                    .map(|s| Arc::ptr_eq(&s.stop, &stop_for_timeout))
                    .unwrap_or(false);
                if remove_it {
                    map.remove(&key);
                }
                Err(anyhow!(
                    "Timed out waiting for Chrome/Edge/Brave to approve remote debugging or attach to AI Studio."
                ))
            }
        }
    }
}

async fn run_cdp_bridge_loop(
    ep: CdpEndpoint,
    auto_open_tab: bool,
    persistent: bool,
    auto_approve_cdp_prompt: bool,
    stop: Arc<StopSignal>,
    status: Arc<Mutex<AiStudioStatus>>,
    total_calls: Arc<AtomicU64>,
    ctrl_slot: Arc<Mutex<Option<mpsc::UnboundedSender<CdpControlCmd>>>>,
    ready_tx: &mut Option<tokio::sync::oneshot::Sender<Result<()>>>,
) -> Result<()> {
    if stop.is_cancelled() {
        bail!("CDP bridge stopped before connecting.");
    }
    let approved = if ep.source == "DevToolsActivePort" { browser_link::rejoin(&ep).await } else { None };
    let ws_res = if let Some(pair) = approved {
        Ok(pair)
    } else if ep.source == "DevToolsActivePort" {
        // Serialize prompted handshakes & UIA modal approvals across browsers so simultaneous
        // Chrome + Brave connects never race SetForegroundWindow or UIA focus.
        let _approval_guard = tokio::select! {
            _ = stop.cancelled() => bail!("CDP bridge stopped while waiting for approval lock."),
            g = cdp_approval_lock().lock() => g,
        };
        if stop.is_cancelled() {
            bail!("CDP bridge stopped before connecting.");
        }
        let approver = if auto_approve_cdp_prompt {
            spawn_cdp_prompt_auto_approver(&ep.browser, ep.pid)
        } else {
            None
        };
        // The browser raises its window to ask. Nobody has to answer when the approver does it: the user
        // keeps their window (four times at most: as a last resort the approver needs the prompt in front).
        let _focus = approver.is_some().then(|| {
            use crate::focus_guard::{guard, Whose};
            let whose = ep.pid.filter(|p| *p > 0).map_or(Whose::AnyBrowser, Whose::Pid);
            guard(whose, Duration::from_millis(1500), Duration::from_secs(26), 4)
        });
        let res = tokio::select! {
            _ = stop.cancelled() => Err(anyhow!("CDP bridge stopped while waiting for remote debugging approval.")),
            res = tokio::time::timeout(Duration::from_secs(24), browser_link::open(&ep)) => {
                res.unwrap_or_else(|_| Err(anyhow!(
                    "Timeout waiting for CDP WebSocket handshake (if your browser displayed a remote-debugging approval dialog, click Allow and retry)"
                )))
            }
        };
        if res.is_ok() && approver.is_some() {
            // Brief grace window so the approver finishes restoring the previous foreground window
            // and flushing its APPROVED log before its process is cleaned up.
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
        drop(approver);
        res
    } else {
        tokio::select! {
            _ = stop.cancelled() => Err(anyhow!("CDP bridge stopped while waiting for remote debugging approval.")),
            res = connect_loopback_ws(ep.port, &ep.ws_path) => res,
        }
    };
    let (mut ws_rx, mut ws_tx) = ws_res?;
    if load_aistudio_prefs().hide_remote_debugging_banner {
        let _ = spawn_cdp_banner_dismisser(&ep.browser, ep.pid);
    }
    let mut cdp_id: u64 = browser_link::first_command_id();
    let mut next_id = || {
        let cur = cdp_id;
        cdp_id += 1;
        cur
    };

    // 1. Discover all open AI Studio and Gemini Web tabs via Target.getTargets
    let get_id = next_id();
    ws_tx
        .send_text(&json!({ "id": get_id, "method": "Target.getTargets", "params": {} }).to_string())
        .await?;

    let mut initial_targets: Vec<(String, String, String, CdpTargetKind)> = Vec::new();
    let mut target_contexts: HashMap<String, String> = HashMap::new(); // every known page -> its browser profile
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
                                if t["type"].as_str() == Some("page") {
                                    target_contexts.insert(
                                        t["targetId"].as_str().unwrap_or("").to_string(),
                                        t["browserContextId"].as_str().unwrap_or("").to_string(),
                                    );
                                    let url = t["url"].as_str().unwrap_or("").to_string();
                                    if let Some(kind) = classify_cdp_target_url(&url) {
                                        let tid = t["targetId"].as_str().unwrap_or("").to_string();
                                        let default_title = match kind {
                                            CdpTargetKind::AiStudio => "Google AI Studio",
                                            CdpTargetKind::GeminiWeb => "Gemini Web",
                                            CdpTargetKind::ClaudeWeb => "Claude.ai",
                                            CdpTargetKind::DeepSeekWeb => "DeepSeek",
                                            CdpTargetKind::QwenWeb => "Qwen",
                                        };
                                        let title = t["title"].as_str().unwrap_or(default_title).to_string();
                                        if !tid.is_empty() {
                                            initial_targets.push((tid, title, url, kind));
                                        }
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

    if initial_targets.is_empty() && !persistent {
        if !auto_open_tab {
            bail!("No open {AISTUDIO_HOST}, {GEMINI_WEB_HOST}, {CLAUDE_WEB_HOST}, {DEEPSEEK_WEB_HOST}, or {QWEN_WEB_HOST} tab found in {}.", ep.browser);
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
        initial_targets.push((created_tid, "Google AI Studio".to_string(), new_url, CdpTargetKind::AiStudio));
    } else if initial_targets.is_empty() && auto_open_tab {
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
        if !created_tid.is_empty() {
            initial_targets.push((created_tid, "Google AI Studio".to_string(), new_url, CdpTargetKind::AiStudio));
        }
    }

    let script = build_cdp_injected_script();
    let gemini_script = build_cdp_gemini_script();
    let chat_agent_script = build_cdp_chat_agent_script();
    let mut attached_sessions: HashMap<String, String> = HashMap::new(); // sessionId -> targetId
    let mut attached_tab_meta: HashMap<String, AttachedTabInfo> = HashMap::new(); // sessionId -> tab info
    let mut attached_targets: HashSet<String> = HashSet::new();
    let mut pending_attaches: HashMap<u64, (String, String, String, CdpTargetKind)> = HashMap::new();
    let mut session_kinds: HashMap<String, CdpTargetKind> = HashMap::new();
    let mut session_verified: HashMap<String, bool> = HashMap::new();
    let mut session_last_reinject: HashMap<String, Instant> = HashMap::new();
    let mut pending_inject_evals: HashMap<u64, (String, CdpTargetKind)> = HashMap::new();
    let mut pending_verify_ticks: HashMap<u64, String> = HashMap::new();

    // 2. Attach to the first supported tab synchronously (if one is open) so ready_tx confirms real injection
    let mut first_session_id = String::new();
    let mut first_title = String::new();
    let mut first_url = String::new();
    if !initial_targets.is_empty() {
        let (first_tid, ft, fu, first_kind) = initial_targets.remove(0);
        first_title = ft;
        first_url = fu;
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
                _ => bail!("Browser closed CDP connection while attaching to browser tab."),
            }
        }
        if first_session_id.is_empty() {
            bail!("Missing CDP sessionId after attaching to browser tab.");
        }

        // 3. Enable Page + Runtime + Focus Emulation (background tab reliability), register RPC binding, persist across reloads, and inject live script
        let target_script = match first_kind {
            CdpTargetKind::AiStudio => &script,
            CdpTargetKind::GeminiWeb | CdpTargetKind::ClaudeWeb => &gemini_script,
            CdpTargetKind::DeepSeekWeb | CdpTargetKind::QwenWeb => &chat_agent_script,
        };
        let first_eval_id = next_id();
        let setup_cmds = vec![
            json!({ "id": next_id(), "sessionId": first_session_id, "method": "Page.enable", "params": {} }),
            json!({ "id": next_id(), "sessionId": first_session_id, "method": "Runtime.enable", "params": {} }),
            json!({ "id": next_id(), "sessionId": first_session_id, "method": "Emulation.setFocusEmulationEnabled", "params": { "enabled": true } }),
            json!({ "id": next_id(), "sessionId": first_session_id, "method": "Runtime.addBinding", "params": { "name": "__reboundCdpCall" } }),
            json!({ "id": next_id(), "sessionId": first_session_id, "method": "Page.addScriptToEvaluateOnNewDocument", "params": { "source": target_script } }),
            json!({ "id": first_eval_id, "sessionId": first_session_id, "method": "Runtime.evaluate", "params": { "expression": target_script, "silent": false } }),
        ];
        pending_inject_evals.insert(first_eval_id, (first_session_id.clone(), first_kind));
        for cmd in setup_cmds {
            ws_tx.send_text(&cmd.to_string()).await?;
        }
        attached_sessions.insert(first_session_id.clone(), first_tid.clone());
        session_kinds.insert(first_session_id.clone(), first_kind);
        session_verified.insert(first_session_id.clone(), false);
        attached_tab_meta.insert(
            first_session_id.clone(),
            AttachedTabInfo {
                title: first_title.clone(),
                url: first_url.clone(),
                browser: ep.browser.clone(),
            },
        );
        attached_targets.insert(first_tid);
    }

    // Always attach to all already-open AI Studio / Gemini Web tabs in this browser (even when non-persistent)
    for (tid, title, url, kind) in initial_targets {
        if !attached_targets.contains(&tid) {
            attached_targets.insert(tid.clone());
            let aid = next_id();
            pending_attaches.insert(aid, (tid.clone(), title, url, kind));
            let _ = ws_tx
                .send_text(&json!({
                    "id": aid,
                    "method": "Target.attachToTarget",
                    "params": { "targetId": tid, "flatten": true }
                }).to_string())
                .await;
        }
    }

    // Always enable live discovery of new or navigated AI Studio / Gemini Web tabs so multiple concurrent tabs attach automatically.
    // Note: intentionally do NOT send `Browser.setDownloadBehavior` here — overriding it at browser level hijacks
    // Brave/Chrome's native download manager, disables "Ask where to save each file", and prevents opening downloads.
    {
        let disc_id = next_id();
        let _ = ws_tx
            .send_text(&json!({ "id": disc_id, "method": "Target.setDiscoverTargets", "params": { "discover": true } }).to_string())
            .await;
    }

    {
        let mut st = status.lock().unwrap_or_else(|e| e.into_inner());
        st.running = true;
        st.connected = true;
        st.attached_tabs = attached_sessions.len();
        st.keep_tabs(&attached_tab_meta, &attached_sessions);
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
    let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<CdpControlCmd>();
    *ctrl_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(ctrl_tx.clone());
    let tab_session_overrides: Arc<Mutex<HashMap<String, (String, String)>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let bridge = Arc::new(tokio::sync::Mutex::new(LocalMcpBridge::with_controls(
        total_calls,
        Some(status.clone()),
        Some(ctrl_tx.clone()),
        tab_session_overrides.clone(),
    )));
    let gt_client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    {
        let b = bridge.clone();
        tokio::spawn(async move {
            b.lock().await.refresh_projects(false).await;
        });
    }

    let mut pending_creates: HashMap<u64, PendingCreateTab> = HashMap::new();
    let mut pending_siblings: Vec<PendingCreateTab> = Vec::new(); // tabs asked by a click in their opener
    let mut cancelled_creates: HashSet<u64> = HashSet::new(); // asked before a Swarm stop, to close when they open
    let mut pending_eval_replies: HashMap<u64, (String, String, bool)> = HashMap::new(); // eval_id -> (session_id, req_id, is_fallback)
    // sessionId -> execution context id -> (origin, uniqueId): who is calling the binding
    let mut session_contexts: HashMap<String, HashMap<i64, (String, String)>> = HashMap::new();
    let mut left_site_sessions: HashSet<String> = HashSet::new(); // detached by us, not by the browser
    let mut delivered_seeds: HashMap<String, SeedTabPayload> = HashMap::new(); // targetId -> seed, for a tab coming back from a login page
    struct PendingRawEntry {
        wait_for_event: Option<(String, String)>, // (session_id, event_method)
        result: Option<Value>,
        event: Option<Value>,
        reply: tokio::sync::oneshot::Sender<Result<Value>>,
    }
    let mut pending_raw_cmds: HashMap<u64, PendingRawEntry> = HashMap::new();
    let mut listeners: HashMap<String, mpsc::UnboundedSender<Value>> = HashMap::new();
    enum PendingAttachStep {
        EvalInput { sid: String, req_id: String, files: Vec<String>, warnings: Vec<String> },
        DescribeInput { sid: String, req_id: String, files: Vec<String>, warnings: Vec<String> },
        GetDoc { sid: String, req_id: String, files: Vec<String>, warnings: Vec<String> },
        QueryInputs { sid: String, req_id: String, files: Vec<String>, warnings: Vec<String> },
        SetFiles { sid: String, req_id: String, count: usize, warnings: Vec<String> },
    }
    let mut pending_attach_steps: HashMap<u64, PendingAttachStep> = HashMap::new();
    let (attach_ready_tx, mut attach_ready_rx) =
        mpsc::unbounded_channel::<(String, String, Vec<String>, Vec<String>)>();
    let mut pending_seed_payloads: HashMap<String, SeedTabPayload> = HashMap::new(); // targetId -> seed payload
    let mut pending_worker_sessions: HashMap<String, (String, String, String)> = HashMap::new(); // targetId -> (proj_id, mcp_sid, mcp_url)
    let mut swarm_target_ids: HashSet<String> = HashSet::new();
    let mut swarm_cleanup_sessions: Vec<(String, String)> = Vec::new(); // (mcp_url, mcp_sid)

    // Unthrottled host-driven tick keeps background AI Studio & Gemini Web tabs responsive
    // even when Chromium clamps page setTimeout/setInterval to 1s-60s in inactive tabs, and
    // periodically rescans `Target.getTargets` on the ALREADY-OPEN WebSocket (zero new handshakes,
    // zero approval modals) so tabs from newly opened Chrome profiles or lazy-restored sessions
    // attach reliably even if `Target.targetCreated` was missed or initial attach raced.
    let mut bg_tick = tokio::time::interval_at(
        tokio::time::Instant::now() + Duration::from_millis(1200),
        Duration::from_millis(1200),
    );
    bg_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut bg_tick_count: u64 = 0;
    let mut pending_rescan_id: Option<u64> = None;
    let mut pending_rescan_sent_at: Option<Instant> = None;

    // A tab that left the supported sites loses the bridge at once. Its worker session and its
    // undelivered seed wait for its return (login pages redirect away and back).
    macro_rules! detach_left_tab {
        ($tid:expr) => {{
            let gone: Vec<String> = attached_sessions
                .iter()
                .filter(|(_, t)| **t == $tid)
                .map(|(s, _)| s.clone())
                .collect();
            for sid in gone {
                attached_sessions.remove(&sid);
                attached_tab_meta.remove(&sid);
                session_kinds.remove(&sid);
                session_verified.remove(&sid);
                session_last_reinject.remove(&sid);
                session_contexts.remove(&sid);
                attached_targets.remove(&$tid);
                if let Some((pid, msid)) = tab_session_overrides
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&sid)
                {
                    let murl = swarm_cleanup_sessions
                        .iter()
                        .find(|(_, s)| *s == msid)
                        .map(|(u, _)| u.clone())
                        .unwrap_or_default();
                    pending_worker_sessions.insert($tid.clone(), (pid, msid, murl));
                }
                if let Some(seed) = delivered_seeds.get(&$tid) {
                    pending_seed_payloads.insert($tid.clone(), seed.clone());
                }
                left_site_sessions.insert(sid.clone());
                let det = json!({ "id": next_id(), "method": "Target.detachFromTarget", "params": { "sessionId": sid } });
                let _ = ws_tx.send_text(&det.to_string()).await;
                let mut st = status.lock().unwrap_or_else(|e| e.into_inner());
                st.attached_tabs = attached_sessions.len();
                st.verified_tabs = session_verified.values().filter(|&&ok| ok).count();
                st.keep_tabs(&attached_tab_meta, &attached_sessions);
            }
        }};
    }

    loop {
        tokio::select! {
            _ = stop.cancelled() => {
                let _ = ws_tx.send_close().await;
                break;
            }
            _ = bg_tick.tick() => {
                bg_tick_count = bg_tick_count.wrapping_add(1);
                // Prune any timed-out / abandoned shared CDP proxy requests
                pending_raw_cmds.retain(|_, entry| !entry.reply.is_closed());
                for i in (0..pending_siblings.len()).rev() {
                    if pending_siblings[i].clicked_at.is_some_and(|t| t.elapsed() > Duration::from_secs(4)) {
                        if let Some(tx) = pending_siblings.remove(i).reply {
                            let _ = tx.send(Err(anyhow!("The browser did not open the tab in the same profile: nothing was sent.")));
                        }
                    }
                }
                if pending_rescan_id.is_some()
                    && pending_rescan_sent_at
                        .map(|t| t.elapsed() >= Duration::from_secs(12))
                        .unwrap_or(true)
                {
                    pending_rescan_id = None;
                    pending_rescan_sent_at = None;
                }
                if bg_tick_count % 4 == 0 && pending_rescan_id.is_none() {
                    let rid = next_id();
                    pending_rescan_id = Some(rid);
                    pending_rescan_sent_at = Some(Instant::now());
                    let rescan_cmd = json!({
                        "id": rid,
                        "method": "Target.getTargets",
                        "params": {}
                    });
                    if ws_tx.send_text(&rescan_cmd.to_string()).await.is_err() {
                        break;
                    }
                }
                if !attached_sessions.is_empty() {
                    let sids: Vec<String> = attached_sessions.keys().cloned().collect();
                    let mut closed = false;
                    for sid in sids {
                        let tick_id = next_id();
                        pending_verify_ticks.insert(tick_id, sid.clone());
                        if pending_verify_ticks.len() > 64 {
                            pending_verify_ticks.retain(|_, s| attached_sessions.contains_key(s));
                        }
                        let cmd = json!({
                            "id": tick_id,
                            "sessionId": sid,
                            "method": "Runtime.evaluate",
                            "params": {
                                "expression": "(() => { if (window.__reboundCdpTick) window.__reboundCdpTick(); if (window.ReboundAutoContinue && !window.__reboundAutoContinueMounted && document.readyState !== 'loading' && document.body) { try { window.ReboundAutoContinue.autoBoot(); } catch (e) {} } if (document.readyState === 'loading') { return Boolean(window.__reboundCdpShimInstalled && (window.ReboundAutoContinue || window.ReboundProtocol)); } return Boolean(window.__reboundCdpShimInstalled && (window.__reboundAutoContinueMounted || window.__reboundAiStudioBridgeLoaded)); })()",
                                "returnByValue": true,
                                "silent": true
                            }
                        });
                        if ws_tx.send_text(&cmd.to_string()).await.is_err() {
                            closed = true;
                            break;
                        }
                    }
                    if closed {
                        break;
                    }
                }
            }
            Some(ctrl_cmd) = ctrl_rx.recv() => {
                match ctrl_cmd {
                    CdpControlCmd::OpenTab(mut req_tab) => {
                        let profile_of = |sid: &str| {
                            attached_sessions.get(sid).and_then(|t| target_contexts.get(t)).cloned().unwrap_or_default()
                        };
                        if req_tab.opener.is_empty() {
                            // Asked by the app: the profile is known only when all the tabs share one.
                            let mut by_profile: HashMap<String, String> = HashMap::new();
                            for sid in attached_sessions.keys() {
                                by_profile.insert(profile_of(sid), sid.clone());
                            }
                            by_profile.remove("");
                            if by_profile.len() > 1 && req_tab.seed_payload.is_some() {
                                if let Some(tx) = req_tab.reply.take() {
                                    let _ = tx.send(Err(anyhow!(
                                        "Several browser profiles are connected: open it from the rebound-mcp panel of the right tab."
                                    )));
                                }
                                continue;
                            }
                            if by_profile.len() == 1 {
                                req_tab.opener = by_profile.into_values().next().unwrap_or_default();
                            }
                        }
                        req_tab.profile_ctx = profile_of(&req_tab.opener);
                        let cid = next_id();
                        let mut params = json!({ "url": req_tab.url });
                        if !req_tab.in_front {
                            params["background"] = json!(true);
                            keep_browser_behind(&ep);
                        }
                        if !req_tab.profile_ctx.is_empty() {
                            params["browserContextId"] = json!(req_tab.profile_ctx);
                        }
                        pending_creates.insert(cid, *req_tab);
                        let req = json!({
                            "id": cid,
                            "method": "Target.createTarget",
                            "params": params
                        });
                        if ws_tx.send_text(&req.to_string()).await.is_err() {
                            if let Some(pc) = pending_creates.remove(&cid) {
                                if let Some(tx) = pc.reply {
                                    let _ = tx.send(Err(anyhow!("CDP WebSocket closed.")));
                                }
                            }
                            break;
                        }
                    }
                    CdpControlCmd::SendRaw {
                        session_id,
                        method,
                        mut params,
                        wait_for_event,
                        reply,
                    } => {
                        if raises_browser(&method, &params) {
                            stay_in_background(&method, &mut params);
                            keep_browser_behind(&ep);
                        }
                        let cid = next_id();
                        let mut req = json!({
                            "id": cid,
                            "method": method,
                            "params": params
                        });
                        if let Some(sid) = session_id {
                            req["sessionId"] = json!(sid);
                        }
                        pending_raw_cmds.insert(
                            cid,
                            PendingRawEntry {
                                wait_for_event,
                                result: None,
                                event: None,
                                reply,
                            },
                        );
                        if ws_tx.send_text(&req.to_string()).await.is_err() {
                            if let Some(entry) = pending_raw_cmds.remove(&cid) {
                                let _ = entry.reply.send(Err(anyhow!("CDP WebSocket closed.")));
                            }
                            break;
                        }
                    }
                    CdpControlCmd::Notify { session_id, method, params } => {
                        let mut req = json!({ "id": next_id(), "method": method, "params": params });
                        if let Some(sid) = session_id {
                            req["sessionId"] = json!(sid);
                        }
                        if ws_tx.send_text(&req.to_string()).await.is_err() {
                            break;
                        }
                    }
                    CdpControlCmd::Listen { session_id, events } => {
                        listeners.insert(session_id, events);
                    }
                    CdpControlCmd::CloseSwarmTabs => {
                        pending_siblings.retain(|pc| pc.role.is_none());
                        cancelled_creates
                            .extend(pending_creates.iter().filter(|(_, pc)| pc.role.is_some()).map(|(id, _)| *id));
                        let targets: Vec<String> = swarm_target_ids.drain().collect();
                        for tid in targets {
                            let close_req = json!({
                                "id": next_id(),
                                "method": "Target.closeTarget",
                                "params": { "targetId": tid }
                            });
                            let _ = ws_tx.send_text(&close_req.to_string()).await;
                        }
                        if let Ok(mut map) = tab_session_overrides.lock() {
                            map.clear();
                        }
                        pending_worker_sessions.clear();
                        let to_close: Vec<(String, String)> = std::mem::take(&mut swarm_cleanup_sessions);
                        if !to_close.is_empty() {
                            tokio::spawn(async move {
                                let c = reqwest::Client::builder()
                                    .no_proxy()
                                    .timeout(Duration::from_secs(4))
                                    .build()
                                    .unwrap_or_else(|_| reqwest::Client::new());
                                for (url, sid) in to_close {
                                    let _ = c.delete(&url).header("Mcp-Session-Id", &sid).send().await;
                                }
                            });
                        }
                        status.lock().unwrap_or_else(|e| e.into_inner()).swarm_workers.clear();
                    }
                }
            }
            Some((ev_sid, req_id, resolved_files, warnings)) = attach_ready_rx.recv() => {
                if !attached_sessions.contains_key(&ev_sid) {
                    continue;
                }
                if resolved_files.is_empty() {
                    let id_js = serde_json::to_string(&req_id).unwrap_or_else(|_| "\"\"".to_string());
                    let resp_js = serde_json::to_string(&json!({
                        "ok": false,
                        "error": if warnings.is_empty() { "No files resolved for CDP attach.".to_string() } else { warnings.join("; ") }
                    }))
                    .unwrap_or_else(|_| "{}".to_string());
                    let expr = format!("window.__reboundCdpReply && window.__reboundCdpReply({id_js}, {resp_js});");
                    let cmd = json!({
                        "id": next_id(),
                        "sessionId": ev_sid,
                        "method": "Runtime.evaluate",
                        "params": { "expression": expr, "silent": true }
                    });
                    if ws_tx.send_text(&cmd.to_string()).await.is_err() {
                        break;
                    }
                } else {
                    // Pick the best <input type="file"> on the page (skipping webkitdirectory & camera capture,
                    // preferring image/video accept when uploading media on Angular Gemini and multiple/unrestricted
                    // accept on React/Base UI Gemini), with DOM.getDocument fallback.
                    let wants_media = resolved_files.iter().all(|p| {
                        let low = p.to_ascii_lowercase();
                        low.ends_with(".png")
                            || low.ends_with(".jpg")
                            || low.ends_with(".jpeg")
                            || low.ends_with(".webp")
                            || low.ends_with(".gif")
                            || low.ends_with(".mp4")
                            || low.ends_with(".webm")
                            || low.ends_with(".mov")
                    });
                    let eval_expr = format!(
                        r#"(() => {{
                            const wantsMedia = {wants_media};
                            const inputs = [...document.querySelectorAll('input[type="file"]')].filter(i => !i.hasAttribute('webkitdirectory') && !i.hasAttribute('capture'));
                            if (!inputs.length) return null;
                            const score = i => {{
                                const acc = String(i.accept || '').trim().toLowerCase();
                                let s = 0;
                                if (i.multiple) s += 10;
                                if (!acc || acc === '*' || acc.includes('*/*')) s += 8;
                                if (wantsMedia && (acc.includes('image/') || acc.includes('video/'))) s += 12;
                                if (!wantsMedia && (acc.includes('.pdf') || acc.includes('.txt'))) s += 6;
                                if (wantsMedia && acc && !acc.includes('image') && !acc.includes('video') && !acc.includes('*')) s -= 8;
                                return s;
                            }};
                            inputs.sort((a, b) => score(b) - score(a));
                            return inputs[0];
                        }})()"#
                    );
                    let eval_id = next_id();
                    pending_attach_steps.insert(
                        eval_id,
                        PendingAttachStep::EvalInput {
                            sid: ev_sid.clone(),
                            req_id,
                            files: resolved_files,
                            warnings,
                        },
                    );
                    let cmd = json!({
                        "id": eval_id,
                        "sessionId": ev_sid,
                        "method": "Runtime.evaluate",
                        "params": { "expression": eval_expr, "returnByValue": false, "silent": true }
                    });
                    if ws_tx.send_text(&cmd.to_string()).await.is_err() {
                        break;
                    }
                }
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
                        let Ok(mut v) = serde_json::from_str::<Value>(&raw) else { continue; };

                        // A tab opened by our click in its opener: from here on, the same as a created one.
                        let info = &v["params"]["targetInfo"];
                        let new_tid = info["targetId"].as_str().unwrap_or("").to_string();
                        if info["type"] == "page" && !new_tid.is_empty() {
                            let sibling = pending_siblings.iter().position(|pc| {
                                let kind = classify_cdp_target_url(&pc.url);
                                info["browserContextId"] == pc.profile_ctx.as_str()
                                    && !target_contexts.contains_key(&new_tid)
                                    && kind.is_some()
                                    && kind == classify_cdp_target_url(info["url"].as_str().unwrap_or(""))
                            });
                            if let Some(i) = sibling {
                                target_contexts.insert(new_tid.clone(), pending_siblings[i].profile_ctx.clone());
                                let cid = next_id();
                                pending_creates.insert(cid, pending_siblings.remove(i));
                                v = json!({ "id": cid, "result": { "targetId": new_tid } });
                            } else if pending_siblings.is_empty() {
                                target_contexts.insert(new_tid, info["browserContextId"].as_str().unwrap_or("").to_string());
                            }
                        }

                        // Handle async replies for Target.getTargets rescans, Target.createTarget & Target.attachToTarget
                        if let Some(resp_id) = v.get("id").and_then(|x| x.as_u64()) {
                            if pending_rescan_id == Some(resp_id) {
                                pending_rescan_id = None;
                                pending_rescan_sent_at = None;
                                if let Some(infos) = v.pointer("/result/targetInfos").and_then(|x| x.as_array()) {
                                    let mut live_page_tids: HashSet<String> = HashSet::new();
                                    let mut meta_changed = false;
                                    for info in infos {
                                        if info["type"].as_str() != Some("page") {
                                            continue;
                                        }
                                        let tid = info["targetId"].as_str().unwrap_or("").to_string();
                                        if tid.is_empty() {
                                            continue;
                                        }
                                        live_page_tids.insert(tid.clone());
                                        target_contexts.insert(
                                            tid.clone(),
                                            info["browserContextId"].as_str().unwrap_or("").to_string(),
                                        );
                                        let url = info["url"].as_str().unwrap_or("").to_string();
                                        let Some(kind) = classify_cdp_target_url(&url) else {
                                            if has_left_supported_site(&url) {
                                                detach_left_tab!(tid);
                                            }
                                            continue;
                                        };
                                        let title = info["title"]
                                            .as_str()
                                            .filter(|s| !s.trim().is_empty())
                                            .unwrap_or_else(|| cdp_default_title_for_kind(kind))
                                            .to_string();
                                        if !attached_targets.contains(&tid) {
                                            attached_targets.insert(tid.clone());
                                            let aid = next_id();
                                            pending_attaches.insert(aid, (tid.clone(), title, url, kind));
                                            let _ = ws_tx
                                                .send_text(&json!({
                                                    "id": aid,
                                                    "method": "Target.attachToTarget",
                                                    "params": { "targetId": tid, "flatten": true }
                                                }).to_string())
                                                .await;
                                        } else if let Some((sid, _)) = attached_sessions.iter().find(|(_, t)| **t == tid) {
                                            let sid_owned = sid.clone();
                                            let changed = attached_tab_meta
                                                .get(&sid_owned)
                                                .map(|m| m.title != title || m.url != url)
                                                .unwrap_or(true);
                                            if changed {
                                                attached_tab_meta.insert(
                                                    sid_owned.clone(),
                                                    AttachedTabInfo {
                                                        title,
                                                        url,
                                                        browser: ep.browser.clone(),
                                                    },
                                                );
                                                meta_changed = true;
                                            }
                                            if session_kinds.get(&sid_owned).copied() != Some(kind) {
                                                session_kinds.insert(sid_owned.clone(), kind);
                                                session_verified.insert(sid_owned.clone(), false);
                                                session_last_reinject.insert(sid_owned.clone(), Instant::now());
                                                let target_script = match kind {
                                                    CdpTargetKind::AiStudio => &script,
                                                    CdpTargetKind::GeminiWeb | CdpTargetKind::ClaudeWeb => &gemini_script,
                                                    CdpTargetKind::DeepSeekWeb | CdpTargetKind::QwenWeb => &chat_agent_script,
                                                };
                                                let bind_cmd = json!({ "id": next_id(), "sessionId": sid_owned, "method": "Runtime.addBinding", "params": { "name": "__reboundCdpCall" } });
                                                let doc_cmd = json!({ "id": next_id(), "sessionId": sid_owned, "method": "Page.addScriptToEvaluateOnNewDocument", "params": { "source": target_script } });
                                                let re_id = next_id();
                                                let eval_cmd = json!({ "id": re_id, "sessionId": sid_owned, "method": "Runtime.evaluate", "params": { "expression": target_script, "silent": false } });
                                                pending_inject_evals.insert(re_id, (sid_owned, kind));
                                                let _ = ws_tx.send_text(&bind_cmd.to_string()).await;
                                                let _ = ws_tx.send_text(&doc_cmd.to_string()).await;
                                                let _ = ws_tx.send_text(&eval_cmd.to_string()).await;
                                            }
                                        }
                                    }
                                    // Drop orphaned targetIds that vanished without Target.detachedFromTarget
                                    let session_tids: HashSet<String> = attached_sessions.values().cloned().collect();
                                    let pending_tids: HashSet<String> =
                                        pending_attaches.values().map(|(t, _, _, _)| t.clone()).collect();
                                    attached_targets.retain(|tid| {
                                        live_page_tids.contains(tid)
                                            || session_tids.contains(tid)
                                            || pending_tids.contains(tid)
                                    });
                                    if meta_changed {
                                        status.lock().unwrap_or_else(|e| e.into_inner()).keep_tabs(&attached_tab_meta, &attached_sessions);
                                    }
                                }
                                continue;
                            }
                            if let Some(mut pc) = pending_creates.remove(&resp_id) {
                                let tid = v["result"]["targetId"].as_str().unwrap_or("").to_string();
                                if cancelled_creates.remove(&resp_id) {
                                    if !tid.is_empty() {
                                        let close = json!({ "id": next_id(), "method": "Target.closeTarget", "params": { "targetId": tid } });
                                        let _ = ws_tx.send_text(&close.to_string()).await;
                                    }
                                    if let Some(tx) = pc.reply {
                                        let _ = tx.send(Err(anyhow!("Swarm stopped.")));
                                    }
                                    continue;
                                }
                                // Browsers may refuse the profile of an everyday window here; a link opened
                                // by the page itself stays in it.
                                if tid.is_empty() && !pc.profile_ctx.is_empty() && attached_sessions.contains_key(&pc.opener) {
                                    let click = json!({
                                        "id": next_id(),
                                        "sessionId": pc.opener,
                                        "method": "Runtime.evaluate",
                                        "params": {
                                            "expression": crate::web_agent_sessions::js_open_sibling_tab_script(&pc.url, true),
                                            "returnByValue": true,
                                            "userGesture": true
                                        }
                                    });
                                    if !pc.in_front {
                                        keep_browser_behind(&ep);
                                    }
                                    pc.clicked_at = Some(Instant::now());
                                    pending_siblings.push(pc);
                                    let _ = ws_tx.send_text(&click.to_string()).await;
                                    continue;
                                }
                                if tid.is_empty() {
                                    if let Some(tx) = pc.reply {
                                        let _ = tx.send(Err(anyhow!("Browser did not return targetId for new tab.")));
                                    }
                                    continue;
                                }
                                if let Some(seed) = pc.seed_payload {
                                    pending_seed_payloads.insert(tid.clone(), seed);
                                }
                                if let Some(ws) = pc.worker_session {
                                    pending_worker_sessions.insert(tid.clone(), ws);
                                }
                                if let Some(role) = pc.role {
                                    swarm_target_ids.insert(tid.clone());
                                    let worker = SwarmWorkerInfo {
                                        id: format!("w-{}", tid.chars().take(8).collect::<String>()),
                                        role,
                                        project: pc.project.unwrap_or_default(),
                                        branch: pc.branch.unwrap_or_default(),
                                        task: pc.task.unwrap_or_default(),
                                        status: "active".to_string(),
                                        target_id: tid.clone(),
                                        url: pc.url.clone(),
                                    };
                                    status.lock().unwrap_or_else(|e| e.into_inner()).swarm_workers.push(worker);
                                }
                                if let Some(kind) = classify_cdp_target_url(&pc.url) {
                                    if !attached_targets.contains(&tid) {
                                        attached_targets.insert(tid.clone());
                                        let aid = next_id();
                                        pending_attaches.insert(aid, (tid.clone(), "Google AI Studio".to_string(), pc.url.clone(), kind));
                                        let _ = ws_tx
                                            .send_text(&json!({
                                                "id": aid,
                                                "method": "Target.attachToTarget",
                                                "params": { "targetId": tid, "flatten": true }
                                            }).to_string())
                                            .await;
                                    }
                                }
                                if let Some(tx) = pc.reply {
                                    let _ = tx.send(Ok(json!({ "ok": true, "targetId": tid, "url": pc.url })));
                                }
                                continue;
                            }
                            if let Some((tid, title, url, kind)) = pending_attaches.remove(&resp_id) {
                                if let Some(sid) = v["result"]["sessionId"].as_str().filter(|s| !s.is_empty()) {
                                    attached_sessions.insert(sid.to_string(), tid.clone());
                                    if let Some((pid, msid, murl)) = pending_worker_sessions.remove(&tid) {
                                        if let Ok(mut map) = tab_session_overrides.lock() {
                                            map.insert(sid.to_string(), (pid, msid.clone()));
                                        }
                                        if !murl.is_empty() && !swarm_cleanup_sessions.iter().any(|(_, s)| *s == msid) {
                                            swarm_cleanup_sessions.push((murl, msid));
                                        }
                                    }
                                    attached_tab_meta.insert(
                                        sid.to_string(),
                                        AttachedTabInfo {
                                            title: title.clone(),
                                            url: url.clone(),
                                            browser: ep.browser.clone(),
                                        },
                                    );
                                    let target_script = match kind {
                                        CdpTargetKind::AiStudio => &script,
                                        CdpTargetKind::GeminiWeb | CdpTargetKind::ClaudeWeb => &gemini_script,
                                        CdpTargetKind::DeepSeekWeb | CdpTargetKind::QwenWeb => &chat_agent_script,
                                    };
                                    let mut cmds = vec![
                                        json!({ "id": next_id(), "sessionId": sid, "method": "Page.enable", "params": {} }),
                                        json!({ "id": next_id(), "sessionId": sid, "method": "Runtime.enable", "params": {} }),
                                        json!({ "id": next_id(), "sessionId": sid, "method": "Emulation.setFocusEmulationEnabled", "params": { "enabled": true } }),
                                        json!({ "id": next_id(), "sessionId": sid, "method": "Runtime.addBinding", "params": { "name": "__reboundCdpCall" } }),
                                    ];
                                    let final_script = if let Some(seed) = pending_seed_payloads.remove(&tid) {
                                        let seed_js = serde_json::to_string(&seed.prompt).unwrap_or_else(|_| "\"\"".to_string());
                                        let payload_js = serde_json::to_string(&seed).unwrap_or_else(|_| "null".to_string());
                                        delivered_seeds.insert(tid.clone(), seed.clone());
                                        format!("window.__reboundPendingSeedPrompt = {seed_js};\nwindow.__reboundPendingSeedPayload = {payload_js};\n{target_script}")
                                    } else {
                                        target_script.clone()
                                    };
                                    cmds.push(json!({ "id": next_id(), "sessionId": sid, "method": "Page.addScriptToEvaluateOnNewDocument", "params": { "source": final_script } }));
                                    let eval_inject_id = next_id();
                                    cmds.push(json!({ "id": eval_inject_id, "sessionId": sid, "method": "Runtime.evaluate", "params": { "expression": final_script, "silent": false } }));
                                    pending_inject_evals.insert(eval_inject_id, (sid.to_string(), kind));
                                    session_kinds.insert(sid.to_string(), kind);
                                    session_verified.insert(sid.to_string(), false);
                                    for c in cmds {
                                        let _ = ws_tx.send_text(&c.to_string()).await;
                                    }
                                    let mut st = status.lock().unwrap_or_else(|e| e.into_inner());
                                    st.attached_tabs = attached_sessions.len();
                                    st.keep_tabs(&attached_tab_meta, &attached_sessions);
                                    if !title.is_empty() {
                                        st.tab_title = title;
                                    }
                                    if !url.is_empty() {
                                        st.tab_url = url;
                                    }
                                } else {
                                    attached_targets.remove(&tid);
                                }
                            } else if let Some(step) = pending_attach_steps.remove(&resp_id) {
                                let mut reply_attach = |sid: &str, req_id: &str, payload: Value| -> String {
                                    let id_js = serde_json::to_string(req_id).unwrap_or_else(|_| "\"\"".to_string());
                                    let resp_js = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string());
                                    let expr = format!(
                                        "window.__reboundCdpReply && window.__reboundCdpReply({id_js}, {resp_js});"
                                    );
                                    json!({
                                        "id": next_id(),
                                        "sessionId": sid,
                                        "method": "Runtime.evaluate",
                                        "params": { "expression": expr, "silent": true }
                                    })
                                    .to_string()
                                };
                                match step {
                                    PendingAttachStep::EvalInput { sid, req_id, files, warnings } => {
                                        let obj_id = v.pointer("/result/result/objectId").and_then(|x| x.as_str()).unwrap_or("").to_string();
                                        if !obj_id.is_empty() {
                                            let desc_id = next_id();
                                            pending_attach_steps.insert(desc_id, PendingAttachStep::DescribeInput { sid: sid.clone(), req_id, files, warnings });
                                            let dcmd = json!({
                                                "id": desc_id,
                                                "sessionId": sid,
                                                "method": "DOM.describeNode",
                                                "params": { "objectId": obj_id }
                                            });
                                            let _ = ws_tx.send_text(&dcmd.to_string()).await;
                                        } else {
                                            let dom_id = next_id();
                                            pending_attach_steps.insert(dom_id, PendingAttachStep::GetDoc { sid: sid.clone(), req_id, files, warnings });
                                            let cmd = json!({
                                                "id": dom_id,
                                                "sessionId": sid,
                                                "method": "DOM.getDocument",
                                                "params": { "depth": 1, "pierce": true }
                                            });
                                            let _ = ws_tx.send_text(&cmd.to_string()).await;
                                        }
                                    }
                                    PendingAttachStep::DescribeInput { sid, req_id, files, warnings } => {
                                        let backend_id = v.pointer("/result/node/backendNodeId").and_then(|x| x.as_i64()).unwrap_or(0);
                                        if backend_id > 0 {
                                            let sid_cmd = next_id();
                                            let count = files.len();
                                            pending_attach_steps.insert(sid_cmd, PendingAttachStep::SetFiles { sid: sid.clone(), req_id, count, warnings });
                                            let scmd = json!({
                                                "id": sid_cmd,
                                                "sessionId": sid,
                                                "method": "DOM.setFileInputFiles",
                                                "params": { "backendNodeId": backend_id, "files": files }
                                            });
                                            let _ = ws_tx.send_text(&scmd.to_string()).await;
                                        } else {
                                            let dom_id = next_id();
                                            pending_attach_steps.insert(dom_id, PendingAttachStep::GetDoc { sid: sid.clone(), req_id, files, warnings });
                                            let cmd = json!({
                                                "id": dom_id,
                                                "sessionId": sid,
                                                "method": "DOM.getDocument",
                                                "params": { "depth": 1, "pierce": true }
                                            });
                                            let _ = ws_tx.send_text(&cmd.to_string()).await;
                                        }
                                    }
                                    PendingAttachStep::GetDoc { sid, req_id, files, warnings } => {
                                        let root_id = v.pointer("/result/root/nodeId").and_then(|x| x.as_u64()).unwrap_or(0);
                                        if root_id == 0 {
                                            let msg_s = reply_attach(&sid, &req_id, json!({ "ok": false, "error": "CDP DOM.getDocument returned no root node." }));
                                            let _ = ws_tx.send_text(&msg_s).await;
                                        } else {
                                            let qid = next_id();
                                            pending_attach_steps.insert(qid, PendingAttachStep::QueryInputs { sid: sid.clone(), req_id, files, warnings });
                                            let qcmd = json!({
                                                "id": qid,
                                                "sessionId": sid,
                                                "method": "DOM.querySelectorAll",
                                                "params": { "nodeId": root_id, "selector": "input[type=\"file\"]" }
                                            });
                                            let _ = ws_tx.send_text(&qcmd.to_string()).await;
                                        }
                                    }
                                    PendingAttachStep::QueryInputs { sid, req_id, files, warnings } => {
                                        let node_id = v
                                            .pointer("/result/nodeIds")
                                            .and_then(|x| x.as_array())
                                            .and_then(|arr| arr.iter().filter_map(|n| n.as_u64()).find(|&n| n > 0))
                                            .unwrap_or(0);
                                        if node_id == 0 {
                                            let msg_s = reply_attach(&sid, &req_id, json!({ "ok": false, "error": "No <input type=file> found in AI Studio page for native CDP attach." }));
                                            let _ = ws_tx.send_text(&msg_s).await;
                                        } else {
                                            let sid_cmd = next_id();
                                            let count = files.len();
                                            pending_attach_steps.insert(sid_cmd, PendingAttachStep::SetFiles { sid: sid.clone(), req_id, count, warnings });
                                            let scmd = json!({
                                                "id": sid_cmd,
                                                "sessionId": sid,
                                                "method": "DOM.setFileInputFiles",
                                                "params": { "nodeId": node_id, "files": files }
                                            });
                                            let _ = ws_tx.send_text(&scmd.to_string()).await;
                                        }
                                    }
                                    PendingAttachStep::SetFiles { sid, req_id, count, warnings } => {
                                        let payload = if let Some(err) = v.get("error") {
                                            json!({ "ok": false, "error": format!("CDP DOM.setFileInputFiles failed: {err}") })
                                        } else {
                                            json!({ "ok": true, "attached": count, "via": "cdp-native", "warnings": warnings })
                                        };
                                        let msg_s = reply_attach(&sid, &req_id, payload);
                                        let _ = ws_tx.send_text(&msg_s).await;
                                    }
                                }
                            } else if let Some((eval_sid, eval_req_id, is_fallback)) = pending_eval_replies.remove(&resp_id) {
                                let err_detail = if let Some(err) = v.get("error") {
                                    eprintln!("[rebound-mcp][aistudio] CDP reply eval #{resp_id} error: {err}");
                                    Some(format!("CDP reply error: {err}"))
                                } else if let Some(exc) = v.pointer("/result/exceptionDetails") {
                                    eprintln!("[rebound-mcp][aistudio] CDP reply eval #{resp_id} exception: {exc}");
                                    Some(format!("CDP reply exception: {exc}"))
                                } else {
                                    None
                                };
                                // The document that asked is gone: nobody is left to answer.
                                let asker_gone = v
                                    .pointer("/error/message")
                                    .and_then(|m| m.as_str())
                                    .is_some_and(|m| m.to_ascii_lowercase().contains("context"));
                                if let Some(detail) = err_detail.filter(|_| !asker_gone) {
                                    if !is_fallback && !eval_req_id.is_empty() {
                                        let fb_id = next_id();
                                        pending_eval_replies.insert(fb_id, (eval_sid.clone(), eval_req_id.clone(), true));
                                        let id_js = serde_json::to_string(&eval_req_id).unwrap_or_else(|_| "\"\"".to_string());
                                        let short_err: String = detail.chars().take(240).collect();
                                        let fb_js = serde_json::to_string(&json!({ "ok": false, "error": short_err }))
                                            .unwrap_or_else(|_| "{\"ok\":false,\"error\":\"CDP reply failed\"}".to_string());
                                        let fb_expr = format!(
                                            "window.__reboundCdpReply && window.__reboundCdpReply({id_js}, {fb_js});"
                                        );
                                        let fb_cmd = json!({
                                            "id": fb_id,
                                            "sessionId": eval_sid,
                                            "method": "Runtime.evaluate",
                                            "params": { "expression": fb_expr, "silent": true }
                                        });
                                        let _ = ws_tx.send_text(&fb_cmd.to_string()).await;
                                    }
                                }
                            } else if let Some(mut raw_entry) = pending_raw_cmds.remove(&resp_id) {
                                if let Some(err) = v.get("error") {
                                    let emsg = err
                                        .get("message")
                                        .and_then(|m| m.as_str())
                                        .unwrap_or("unknown CDP error");
                                    let _ = raw_entry.reply.send(Err(anyhow!("{emsg}")));
                                } else {
                                    let res = v.get("result").cloned().unwrap_or_else(|| json!({}));
                                    if raw_entry.wait_for_event.is_none() {
                                        let _ = raw_entry.reply.send(Ok(res));
                                    } else if let Some(ev) = raw_entry.event.take() {
                                        let _ = raw_entry.reply.send(Ok(json!({ "result": res, "event": ev })));
                                    } else {
                                        raw_entry.result = Some(res);
                                        pending_raw_cmds.insert(resp_id, raw_entry);
                                    }
                                }
                            } else if let Some((inj_sid, inj_kind)) = pending_inject_evals.remove(&resp_id) {
                                let has_err = v.get("error").is_some() || v.pointer("/result/exceptionDetails").is_some();
                                if has_err {
                                    if is_cdp_session_dead_error(&v) {
                                        if let Some(tid) = attached_sessions.remove(&inj_sid) {
                                            attached_tab_meta.remove(&inj_sid);
                                            attached_targets.remove(&tid);
                                            swarm_target_ids.remove(&tid);
                                            session_kinds.remove(&inj_sid);
                                            session_verified.remove(&inj_sid);
                                            session_last_reinject.remove(&inj_sid);
                                            let mut st = status.lock().unwrap_or_else(|e| e.into_inner());
                                            st.attached_tabs = attached_sessions.len();
                                            st.verified_tabs = session_verified.values().filter(|&&ok| ok).count();
                                            st.keep_tabs(&attached_tab_meta, &attached_sessions);
                                            st.swarm_workers.retain(|w| w.target_id != tid);
                                        }
                                    } else if is_cdp_missing_context_error(&v) {
                                        // Newly opened/restored profile tabs often lack a default execution context
                                        // until navigation finishes; defer cleanly to Runtime.executionContextCreated
                                        // or the next verify tick instead of spamming 0ms retries.
                                        crate::debug_log::info(
                                            "aistudio.verify",
                                            format!("[{}] waiting for default execution context on {inj_sid}", ep.browser),
                                        );
                                        session_verified.insert(inj_sid, false);
                                    } else {
                                        crate::debug_log::warn(
                                            "aistudio.verify",
                                            format!("[{}] initial script injection failed on {inj_sid}: {}", ep.browser, v),
                                        );
                                        session_verified.insert(inj_sid.clone(), false);
                                        let can_retry = session_last_reinject
                                            .get(&inj_sid)
                                            .map(|t| t.elapsed() >= Duration::from_secs(3))
                                            .unwrap_or(true);
                                        if can_retry && attached_sessions.contains_key(&inj_sid) {
                                            session_last_reinject.insert(inj_sid.clone(), Instant::now());
                                            let target_script = match inj_kind {
                                                CdpTargetKind::AiStudio => &script,
                                                CdpTargetKind::GeminiWeb | CdpTargetKind::ClaudeWeb => &gemini_script,
                                                CdpTargetKind::DeepSeekWeb | CdpTargetKind::QwenWeb => &chat_agent_script,
                                            };
                                            let bind_cmd = json!({ "id": next_id(), "sessionId": inj_sid, "method": "Runtime.addBinding", "params": { "name": "__reboundCdpCall" } });
                                            let re_id = next_id();
                                            let eval_cmd = json!({ "id": re_id, "sessionId": inj_sid, "method": "Runtime.evaluate", "params": { "expression": target_script, "silent": false } });
                                            pending_inject_evals.insert(re_id, (inj_sid, inj_kind));
                                            let _ = ws_tx.send_text(&bind_cmd.to_string()).await;
                                            let _ = ws_tx.send_text(&eval_cmd.to_string()).await;
                                        }
                                    }
                                } else {
                                    status.lock().unwrap_or_else(|e| e.into_inner()).mark_injected(&inj_sid, &attached_sessions);
                                    session_verified.insert(inj_sid, true);
                                }
                                let v_count = session_verified.values().filter(|&&ok| ok).count();
                                status.lock().unwrap_or_else(|e| e.into_inner()).verified_tabs = v_count;
                            } else if let Some(tick_sid) = pending_verify_ticks.remove(&resp_id) {
                                if is_cdp_session_dead_error(&v) {
                                    if let Some(tid) = attached_sessions.remove(&tick_sid) {
                                        attached_tab_meta.remove(&tick_sid);
                                        attached_targets.remove(&tid);
                                        swarm_target_ids.remove(&tid);
                                        session_kinds.remove(&tick_sid);
                                        session_verified.remove(&tick_sid);
                                        session_last_reinject.remove(&tick_sid);
                                        let mut st = status.lock().unwrap_or_else(|e| e.into_inner());
                                        st.attached_tabs = attached_sessions.len();
                                        st.verified_tabs = session_verified.values().filter(|&&ok| ok).count();
                                        st.keep_tabs(&attached_tab_meta, &attached_sessions);
                                        st.swarm_workers.retain(|w| w.target_id != tid);
                                    }
                                    continue;
                                }
                                if is_cdp_missing_context_error(&v) {
                                    let prev = session_verified.insert(tick_sid.clone(), false);
                                    if prev != Some(false) {
                                        let v_count = session_verified.values().filter(|&&ok| ok).count();
                                        status.lock().unwrap_or_else(|e| e.into_inner()).verified_tabs = v_count;
                                    }
                                    continue;
                                }
                                let verified_ok = v.get("error").is_none()
                                    && v.pointer("/result/exceptionDetails").is_none()
                                    && v.pointer("/result/result/value").and_then(|x| x.as_bool()) == Some(true);
                                if verified_ok {
                                    status.lock().unwrap_or_else(|e| e.into_inner()).mark_injected(&tick_sid, &attached_sessions);
                                }
                                let prev = session_verified.insert(tick_sid.clone(), verified_ok);
                                if prev != Some(verified_ok) {
                                    let v_count = session_verified.values().filter(|&&ok| ok).count();
                                    status.lock().unwrap_or_else(|e| e.into_inner()).verified_tabs = v_count;
                                }
                                // Self-heal if page navigated/reloaded and dropped injected globals
                                if !verified_ok && attached_sessions.contains_key(&tick_sid) {
                                    let can_retry = session_last_reinject
                                        .get(&tick_sid)
                                        .map(|t| t.elapsed() >= Duration::from_secs(3))
                                        .unwrap_or(true);
                                    if can_retry {
                                        if let Some(&kind) = session_kinds.get(&tick_sid) {
                                            session_last_reinject.insert(tick_sid.clone(), Instant::now());
                                            crate::debug_log::info(
                                                "aistudio.verify",
                                                format!("[{}] re-injecting missing bridge script on {tick_sid}", ep.browser),
                                            );
                                            let target_script = match kind {
                                                CdpTargetKind::AiStudio => &script,
                                                CdpTargetKind::GeminiWeb | CdpTargetKind::ClaudeWeb => &gemini_script,
                                                CdpTargetKind::DeepSeekWeb | CdpTargetKind::QwenWeb => &chat_agent_script,
                                            };
                                            let bind_cmd = json!({ "id": next_id(), "sessionId": tick_sid, "method": "Runtime.addBinding", "params": { "name": "__reboundCdpCall" } });
                                            let re_id = next_id();
                                            let eval_cmd = json!({ "id": re_id, "sessionId": tick_sid, "method": "Runtime.evaluate", "params": { "expression": target_script, "silent": false } });
                                            pending_inject_evals.insert(re_id, (tick_sid, kind));
                                            let _ = ws_tx.send_text(&bind_cmd.to_string()).await;
                                            let _ = ws_tx.send_text(&eval_cmd.to_string()).await;
                                        }
                                    }
                                }
                            } else if let Some(err) = v.get("error") {
                                eprintln!("[rebound-mcp][aistudio] CDP command #{resp_id} error: {err}");
                            } else if let Some(exc) = v.pointer("/result/exceptionDetails") {
                                eprintln!("[rebound-mcp][aistudio] CDP eval #{resp_id} exception: {exc}");
                            }
                            continue;
                        }

                        if !listeners.is_empty() {
                            if v["method"] == "Target.detachedFromTarget" {
                                listeners.remove(v["params"]["sessionId"].as_str().unwrap_or(""));
                            }
                            if let Some(events) = v["sessionId"].as_str().and_then(|sid| listeners.get(sid)) {
                                // Pictures are heavy and for the listener alone.
                                if v["method"] == "Page.screencastFrame" {
                                    let _ = events.send(v);
                                    continue;
                                }
                                let _ = events.send(v.clone());
                            }
                        }

                        let method = v.get("method").and_then(|m| m.as_str()).unwrap_or("");
                        // Match any shared CDP proxy command waiting for a specific event (e.g. Page.fileChooserOpened)
                        if !method.is_empty() && !pending_raw_cmds.is_empty() {
                            let ev_sid = v.get("sessionId").and_then(|s| s.as_str()).unwrap_or("");
                            let matched_id = pending_raw_cmds.iter().find_map(|(&cid, entry)| {
                                if let Some((ref want_sid, ref want_method)) = entry.wait_for_event {
                                    if entry.event.is_none() && want_method == method && want_sid == ev_sid {
                                        return Some(cid);
                                    }
                                }
                                None
                            });
                            if let Some(cid) = matched_id {
                                if let Some(mut entry) = pending_raw_cmds.remove(&cid) {
                                    if let Some(res) = entry.result.take() {
                                        let _ = entry.reply.send(Ok(json!({ "result": res, "event": v.clone() })));
                                    } else {
                                        entry.event = Some(v.clone());
                                        pending_raw_cmds.insert(cid, entry);
                                    }
                                }
                            }
                        }
                        if method == "Target.targetCreated" || method == "Target.targetInfoChanged" {
                            let info = &v["params"]["targetInfo"];
                            if info["type"].as_str() == Some("page") {
                                if method == "Target.targetCreated"
                                    && load_aistudio_prefs().hide_remote_debugging_banner
                                {
                                    let _ = spawn_cdp_banner_dismisser_throttled(&ep.browser, ep.pid, 8);
                                }
                                let url = info["url"].as_str().unwrap_or("").to_string();
                                let tid = info["targetId"].as_str().unwrap_or("").to_string();
                                if has_left_supported_site(&url) {
                                    detach_left_tab!(tid);
                                }
                                if let Some(kind) = classify_cdp_target_url(&url) {
                                    let default_title = match kind {
                                        CdpTargetKind::AiStudio => "Google AI Studio",
                                        CdpTargetKind::GeminiWeb => "Gemini Web",
                                        CdpTargetKind::ClaudeWeb => "Claude.ai",
                                        CdpTargetKind::DeepSeekWeb => "DeepSeek",
                                        CdpTargetKind::QwenWeb => "Qwen",
                                    };
                                    let title = info["title"].as_str().unwrap_or(default_title).to_string();
                                    if !tid.is_empty() && !attached_targets.contains(&tid) {
                                        attached_targets.insert(tid.clone());
                                        let aid = next_id();
                                        pending_attaches.insert(aid, (tid.clone(), title, url, kind));
                                        let _ = ws_tx
                                            .send_text(&json!({
                                                "id": aid,
                                                "method": "Target.attachToTarget",
                                                "params": { "targetId": tid, "flatten": true }
                                            }).to_string())
                                            .await;
                                    } else if !tid.is_empty() && method == "Target.targetInfoChanged" {
                                        if let Some((sid, _)) = attached_sessions.iter().find(|(_, t)| **t == tid) {
                                            let sid_owned = sid.clone();
                                            let changed = attached_tab_meta
                                                .get(&sid_owned)
                                                .map(|m| m.title != title || m.url != url)
                                                .unwrap_or(true);
                                            if changed {
                                                attached_tab_meta.insert(
                                                    sid_owned.clone(),
                                                    AttachedTabInfo {
                                                        title,
                                                        url,
                                                        browser: ep.browser.clone(),
                                                    },
                                                );
                                                status.lock().unwrap_or_else(|e| e.into_inner()).keep_tabs(&attached_tab_meta, &attached_sessions);
                                            }
                                            if session_kinds.get(&sid_owned).copied() != Some(kind) {
                                                session_kinds.insert(sid_owned.clone(), kind);
                                                session_verified.insert(sid_owned.clone(), false);
                                                session_last_reinject.insert(sid_owned.clone(), Instant::now());
                                                let target_script = match kind {
                                                    CdpTargetKind::AiStudio => &script,
                                                    CdpTargetKind::GeminiWeb | CdpTargetKind::ClaudeWeb => &gemini_script,
                                                    CdpTargetKind::DeepSeekWeb | CdpTargetKind::QwenWeb => &chat_agent_script,
                                                };
                                                let bind_cmd = json!({ "id": next_id(), "sessionId": sid_owned, "method": "Runtime.addBinding", "params": { "name": "__reboundCdpCall" } });
                                                let doc_cmd = json!({ "id": next_id(), "sessionId": sid_owned, "method": "Page.addScriptToEvaluateOnNewDocument", "params": { "source": target_script } });
                                                let re_id = next_id();
                                                let eval_cmd = json!({ "id": re_id, "sessionId": sid_owned, "method": "Runtime.evaluate", "params": { "expression": target_script, "silent": false } });
                                                pending_inject_evals.insert(re_id, (sid_owned, kind));
                                                let _ = ws_tx.send_text(&bind_cmd.to_string()).await;
                                                let _ = ws_tx.send_text(&doc_cmd.to_string()).await;
                                                let _ = ws_tx.send_text(&eval_cmd.to_string()).await;
                                            }
                                        }
                                    }
                                }
                            }
                            continue;
                        }
                        if method == "Runtime.executionContextsCleared" || method == "Runtime.executionContextDestroyed" {
                            let ev_sid = v.get("sessionId").and_then(|s| s.as_str()).unwrap_or("");
                            if method == "Runtime.executionContextsCleared" {
                                session_contexts.remove(ev_sid);
                            } else if let Some(map) = session_contexts.get_mut(ev_sid) {
                                map.remove(&v["params"]["executionContextId"].as_i64().unwrap_or(0));
                            }
                            continue;
                        }
                        if method == "Runtime.executionContextCreated" {
                            let ev_sid = v.get("sessionId").and_then(|s| s.as_str()).unwrap_or("");
                            if attached_sessions.contains_key(ev_sid) {
                                let ctx = &v["params"]["context"];
                                session_contexts.entry(ev_sid.to_string()).or_default().insert(
                                    ctx["id"].as_i64().unwrap_or(0),
                                    (
                                        ctx["origin"].as_str().unwrap_or("").to_string(),
                                        ctx["uniqueId"].as_str().unwrap_or("").to_string(),
                                    ),
                                );
                            }
                            let is_default = v
                                .pointer("/params/context/auxData/isDefault")
                                .and_then(|b| b.as_bool())
                                .unwrap_or(false);
                            if is_default
                                && !ev_sid.is_empty()
                                && attached_sessions.contains_key(ev_sid)
                                && session_verified.get(ev_sid).copied() != Some(true)
                            {
                                let can_retry = session_last_reinject
                                    .get(ev_sid)
                                    .map(|t| t.elapsed() >= Duration::from_millis(1500))
                                    .unwrap_or(true);
                                if can_retry {
                                    if let Some(&kind) = session_kinds.get(ev_sid) {
                                        let sid_owned = ev_sid.to_string();
                                        session_last_reinject.insert(sid_owned.clone(), Instant::now());
                                        let target_script = match kind {
                                            CdpTargetKind::AiStudio => &script,
                                            CdpTargetKind::GeminiWeb | CdpTargetKind::ClaudeWeb => &gemini_script,
                                            CdpTargetKind::DeepSeekWeb | CdpTargetKind::QwenWeb => &chat_agent_script,
                                        };
                                        let bind_cmd = json!({ "id": next_id(), "sessionId": sid_owned, "method": "Runtime.addBinding", "params": { "name": "__reboundCdpCall" } });
                                        let doc_cmd = json!({ "id": next_id(), "sessionId": sid_owned, "method": "Page.addScriptToEvaluateOnNewDocument", "params": { "source": target_script } });
                                        let re_id = next_id();
                                        let eval_cmd = json!({ "id": re_id, "sessionId": sid_owned, "method": "Runtime.evaluate", "params": { "expression": target_script, "silent": false } });
                                        pending_inject_evals.insert(re_id, (sid_owned, kind));
                                        let _ = ws_tx.send_text(&bind_cmd.to_string()).await;
                                        let _ = ws_tx.send_text(&doc_cmd.to_string()).await;
                                        let _ = ws_tx.send_text(&eval_cmd.to_string()).await;
                                    }
                                }
                            }
                            continue;
                        }
                        if method == "Target.targetDestroyed" {
                            if let Some(tid) = v["params"]["targetId"].as_str().filter(|s| !s.is_empty()) {
                                attached_targets.remove(tid);
                                swarm_target_ids.remove(tid);
                                delivered_seeds.remove(tid);
                                target_contexts.remove(tid);
                                pending_worker_sessions.remove(tid);
                                let dead_sids: Vec<String> = attached_sessions
                                    .iter()
                                    .filter(|(_, t)| t.as_str() == tid)
                                    .map(|(s, _)| s.clone())
                                    .collect();
                                if !dead_sids.is_empty() {
                                    for sid in dead_sids {
                                        session_contexts.remove(&sid);
                                        attached_sessions.remove(&sid);
                                        attached_tab_meta.remove(&sid);
                                        session_kinds.remove(&sid);
                                        session_verified.remove(&sid);
                                        session_last_reinject.remove(&sid);
                                    }
                                    let mut st = status.lock().unwrap_or_else(|e| e.into_inner());
                                    st.attached_tabs = attached_sessions.len();
                                    st.verified_tabs = session_verified.values().filter(|&&ok| ok).count();
                                    st.keep_tabs(&attached_tab_meta, &attached_sessions);
                                    st.swarm_workers.retain(|w| w.target_id != tid);
                                }
                            }
                            continue;
                        }
                        if method == "Target.detachedFromTarget" {
                            if let Some(sid) = v["params"]["sessionId"].as_str() {
                                pending_eval_replies.retain(|_, (s, _, _)| s != sid);
                                pending_attach_steps.retain(|_, step| {
                                    let s = match step {
                                        PendingAttachStep::EvalInput { sid, .. }
                                        | PendingAttachStep::DescribeInput { sid, .. }
                                        | PendingAttachStep::GetDoc { sid, .. }
                                        | PendingAttachStep::QueryInputs { sid, .. }
                                        | PendingAttachStep::SetFiles { sid, .. } => sid.as_str(),
                                    };
                                    s != sid
                                });
                                if let Ok(mut map) = tab_session_overrides.lock() {
                                    map.remove(sid);
                                }
                                session_contexts.remove(sid);
                                let left_site = left_site_sessions.remove(sid);
                                let sid_owned = sid.to_string();
                                let b_clean = bridge.clone();
                                tokio::spawn(async move {
                                    b_clean.lock().await.cleanup_tab(&sid_owned);
                                });
                                if let Some(tid) = attached_sessions.remove(sid) {
                                    attached_tab_meta.remove(sid);
                                    attached_targets.remove(&tid);
                                    swarm_target_ids.remove(&tid);
                                    session_kinds.remove(sid);
                                    session_verified.remove(sid);
                                    session_last_reinject.remove(sid);
                                    let mut st = status.lock().unwrap_or_else(|e| e.into_inner());
                                    st.attached_tabs = attached_sessions.len();
                                    st.verified_tabs = session_verified.values().filter(|&&ok| ok).count();
                                    st.keep_tabs(&attached_tab_meta, &attached_sessions);
                                    st.swarm_workers.retain(|w| w.target_id != tid);
                                }
                                if !persistent && !left_site && attached_sessions.is_empty() {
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
                                // The binding exists in every frame of the tab: only a document of a
                                // supported site may use it.
                                let caller = v["params"]["executionContextId"]
                                .as_i64()
                                .and_then(|id| session_contexts.get(&ev_sid)?.get(&id))
                                .filter(|(origin, _)| classify_cdp_target_url(origin).is_some());
                                let Some(reply_ctx) = caller
                                .filter(|_| attached_sessions.contains_key(&ev_sid))
                                .map(|(_, unique)| unique.clone())
                                else {
                                crate::debug_log::warn(
                                    "aistudio.binding",
                                    format!("[{}] refused a bridge call from a page outside the supported sites", ep.browser),
                                );
                                continue;
                                };
                                let payload_str = v["params"]["payload"].as_str().unwrap_or("");
                            if let Ok(req) = serde_json::from_str::<Value>(payload_str) {
                                let req_id = req["id"].as_str().unwrap_or("").to_string();
                                let msg = req["msg"].clone();
                                if !req_id.is_empty() {
                                    let msg_type = msg.get("type").and_then(|t| t.as_str()).unwrap_or("");
                                    if msg_type == "SLEEP_MS" {
                                        let ms = msg.get("ms").and_then(|v| v.as_u64()).unwrap_or(50).clamp(1, 10_000);
                                        let tx = out_tx.clone();
                                        let eval_id = next_id();
                                        tokio::spawn(async move {
                                            tokio::time::sleep(Duration::from_millis(ms)).await;
                                            let _ = tx.send(cdp_reply_cmd(eval_id, &ev_sid, &reply_ctx, &req_id, &json!({ "ok": true })));
                                        });
                                        continue;
                                    }
                                    if msg_type == "SHOW_IN_REBOUND" {
                                        let tab = attached_sessions.get(&ev_sid).map(String::as_str).unwrap_or("");
                                        let answer = answer_show_in_rebound(tab, msg["on"].as_bool());
                                        let _ = out_tx.send(cdp_reply_cmd(next_id(), &ev_sid, &reply_ctx, &req_id, &answer));
                                        continue;
                                    }
                                    if msg_type == "CDP_INSERT_TEXT" {
                                        let text = msg.get("text").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                        let tx = out_tx.clone();
                                        let ins_id = next_id();
                                        let eval_id = next_id();
                                        tokio::spawn(async move {
                                            let ins_cmd = json!({
                                                "id": ins_id,
                                                "sessionId": ev_sid,
                                                "method": "Input.insertText",
                                                "params": { "text": text }
                                            });
                                            let _ = tx.send(ins_cmd.to_string());
                                            tokio::time::sleep(Duration::from_millis(25)).await;
                                            let _ = tx.send(cdp_reply_cmd(eval_id, &ev_sid, &reply_ctx, &req_id, &json!({ "ok": true })));
                                        });
                                        continue;
                                    }
                                    if msg_type == "CDP_DISPATCH_ENTER" {
                                        let ctrl = msg.get("ctrlKey").and_then(|v| v.as_bool()).unwrap_or(false);
                                        let meta = msg.get("metaKey").and_then(|v| v.as_bool()).unwrap_or(false);
                                        let modifiers: u64 = (if ctrl { 2 } else { 0 }) | (if meta { 4 } else { 0 });
                                        let has_mod = ctrl || meta;
                                        let tx = out_tx.clone();
                                        let down_id = next_id();
                                        let up_id = next_id();
                                        let eval_id = next_id();
                                        tokio::spawn(async move {
                                            let key_down = json!({
                                                "id": down_id,
                                                "sessionId": ev_sid,
                                                "method": "Input.dispatchKeyEvent",
                                                "params": {
                                                    "type": if has_mod { "rawKeyDown" } else { "keyDown" },
                                                    "key": "Enter",
                                                    "code": "Enter",
                                                    "windowsVirtualKeyCode": 13,
                                                    "nativeVirtualKeyCode": 13,
                                                    "modifiers": modifiers,
                                                    "text": if has_mod { "" } else { "\r" },
                                                    "unmodifiedText": if has_mod { "" } else { "\r" }
                                                }
                                            });
                                            let key_up = json!({
                                                "id": up_id,
                                                "sessionId": ev_sid,
                                                "method": "Input.dispatchKeyEvent",
                                                "params": {
                                                    "type": "keyUp",
                                                    "key": "Enter",
                                                    "code": "Enter",
                                                    "windowsVirtualKeyCode": 13,
                                                    "nativeVirtualKeyCode": 13,
                                                    "modifiers": modifiers
                                                }
                                            });
                                            let _ = tx.send(key_down.to_string());
                                            let _ = tx.send(key_up.to_string());
                                            tokio::time::sleep(Duration::from_millis(30)).await;
                                            let _ = tx.send(cdp_reply_cmd(eval_id, &ev_sid, &reply_ctx, &req_id, &json!({ "ok": true })));
                                        });
                                        continue;
                                    }
                                    if msg_type == "CDP_CLICK_POINT" {
                                        let x = msg.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0);
                                        let y = msg.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0);
                                        let button = msg
                                            .get("button")
                                            .and_then(|v| v.as_str())
                                            .filter(|b| matches!(*b, "left" | "right" | "middle"))
                                            .unwrap_or("left")
                                            .to_string();
                                        let click_count = msg
                                            .get("clickCount")
                                            .and_then(|v| v.as_u64())
                                            .unwrap_or(1)
                                            .clamp(1, 2);
                                        let show_cursor = msg
                                            .get("showCursor")
                                            .and_then(|v| v.as_bool())
                                            .unwrap_or(false);
                                        let sx = msg.get("screenX").and_then(|v| v.as_f64()).map(|n| n.round() as i32);
                                        let sy = msg.get("screenY").and_then(|v| v.as_f64()).map(|n| n.round() as i32);
                                        let tx = out_tx.clone();
                                        let move_id = next_id();
                                        let down_id = next_id();
                                        let up_id = next_id();
                                        let down2_id = next_id();
                                        let up2_id = next_id();
                                        let eval_id = next_id();
                                        let browser_hint = ep.browser.clone();
                                        tokio::spawn(async move {
                                            if show_cursor {
                                                if let (Some(cx), Some(cy)) = (sx, sy) {
                                                    crate::virtual_mouse::animate_overlay_at(
                                                        cx,
                                                        cy,
                                                        "aistudio",
                                                        true,
                                                        button == "right",
                                                        Some(browser_hint.as_str()),
                                                    );
                                                }
                                            }
                                            let buttons_mask: u8 = match button.as_str() {
                                                "right" => 2,
                                                "middle" => 4,
                                                _ => 1,
                                            };
                                            let mv = json!({
                                                "id": move_id,
                                                "sessionId": ev_sid,
                                                "method": "Input.dispatchMouseEvent",
                                                "params": { "type": "mouseMoved", "x": x, "y": y, "button": "none", "buttons": 0, "clickCount": 0, "pointerType": "mouse" }
                                            });
                                            let down = json!({
                                                "id": down_id,
                                                "sessionId": ev_sid,
                                                "method": "Input.dispatchMouseEvent",
                                                "params": { "type": "mousePressed", "x": x, "y": y, "button": button, "buttons": buttons_mask, "clickCount": 1, "pointerType": "mouse" }
                                            });
                                            let up = json!({
                                                "id": up_id,
                                                "sessionId": ev_sid,
                                                "method": "Input.dispatchMouseEvent",
                                                "params": { "type": "mouseReleased", "x": x, "y": y, "button": button, "buttons": 0, "clickCount": 1, "pointerType": "mouse" }
                                            });
                                            let _ = tx.send(mv.to_string());
                                            tokio::time::sleep(Duration::from_millis(18)).await;
                                            let _ = tx.send(down.to_string());
                                            tokio::time::sleep(Duration::from_millis(16)).await;
                                            let _ = tx.send(up.to_string());
                                            if click_count == 2 {
                                                tokio::time::sleep(Duration::from_millis(24)).await;
                                                let down2 = json!({
                                                    "id": down2_id,
                                                    "sessionId": ev_sid,
                                                    "method": "Input.dispatchMouseEvent",
                                                    "params": { "type": "mousePressed", "x": x, "y": y, "button": button, "buttons": buttons_mask, "clickCount": 2, "pointerType": "mouse" }
                                                });
                                                let up2 = json!({
                                                    "id": up2_id,
                                                    "sessionId": ev_sid,
                                                    "method": "Input.dispatchMouseEvent",
                                                    "params": { "type": "mouseReleased", "x": x, "y": y, "button": button, "buttons": 0, "clickCount": 2, "pointerType": "mouse" }
                                                });
                                                let _ = tx.send(down2.to_string());
                                                tokio::time::sleep(Duration::from_millis(14)).await;
                                                let _ = tx.send(up2.to_string());
                                            }
                                            tokio::time::sleep(Duration::from_millis(22)).await;
                                            let _ = tx.send(cdp_reply_cmd(eval_id, &ev_sid, &reply_ctx, &req_id, &json!({ "ok": true })));
                                        });
                                        continue;
                                    }
                                    if msg_type == "CDP_MOVE_POINT" {
                                        let x = msg.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0);
                                        let y = msg.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0);
                                        let show_cursor = msg.get("showCursor").and_then(|v| v.as_bool()).unwrap_or(false);
                                        let sx = msg.get("screenX").and_then(|v| v.as_f64()).map(|n| n.round() as i32);
                                        let sy = msg.get("screenY").and_then(|v| v.as_f64()).map(|n| n.round() as i32);
                                        let tx = out_tx.clone();
                                        let move_id = next_id();
                                        let eval_id = next_id();
                                        let browser_hint = ep.browser.clone();
                                        tokio::spawn(async move {
                                            if show_cursor {
                                                if let (Some(cx), Some(cy)) = (sx, sy) {
                                                    crate::virtual_mouse::animate_overlay_at(cx, cy, "aistudio", false, false, Some(browser_hint.as_str()));
                                                }
                                            }
                                            let mv = json!({
                                                "id": move_id,
                                                "sessionId": ev_sid,
                                                "method": "Input.dispatchMouseEvent",
                                                "params": { "type": "mouseMoved", "x": x, "y": y, "button": "none", "clickCount": 0 }
                                            });
                                            let _ = tx.send(mv.to_string());
                                            tokio::time::sleep(Duration::from_millis(16)).await;
                                            let _ = tx.send(cdp_reply_cmd(eval_id, &ev_sid, &reply_ctx, &req_id, &json!({ "ok": true })));
                                        });
                                        continue;
                                    }
                                    if msg_type == "CDP_SCROLL_POINT" {
                                        let x = msg.get("x").and_then(|v| v.as_f64()).unwrap_or(300.0);
                                        let y = msg.get("y").and_then(|v| v.as_f64()).unwrap_or(300.0);
                                        let dx = msg.get("deltaX").and_then(|v| v.as_f64()).unwrap_or(0.0);
                                        let dy = msg.get("deltaY").and_then(|v| v.as_f64()).unwrap_or(360.0);
                                        let show_cursor = msg.get("showCursor").and_then(|v| v.as_bool()).unwrap_or(false);
                                        let sx = msg.get("screenX").and_then(|v| v.as_f64()).map(|n| n.round() as i32);
                                        let sy = msg.get("screenY").and_then(|v| v.as_f64()).map(|n| n.round() as i32);
                                        let tx = out_tx.clone();
                                        let wheel_id = next_id();
                                        let eval_id = next_id();
                                        let browser_hint = ep.browser.clone();
                                        tokio::spawn(async move {
                                            if show_cursor {
                                                if let (Some(cx), Some(cy)) = (sx, sy) {
                                                    crate::virtual_mouse::animate_overlay_at(cx, cy, "aistudio", false, false, Some(browser_hint.as_str()));
                                                }
                                            }
                                            let wheel = json!({
                                                "id": wheel_id,
                                                "sessionId": ev_sid,
                                                "method": "Input.dispatchMouseEvent",
                                                "params": { "type": "mouseWheel", "x": x, "y": y, "deltaX": dx, "deltaY": dy }
                                            });
                                            let _ = tx.send(wheel.to_string());
                                            tokio::time::sleep(Duration::from_millis(24)).await;
                                            let _ = tx.send(cdp_reply_cmd(eval_id, &ev_sid, &reply_ctx, &req_id, &json!({ "ok": true })));
                                        });
                                        continue;
                                    }
                                    if msg_type == "CDP_PRESS_KEY" {
                                        let key = msg.get("key").and_then(|v| v.as_str()).unwrap_or("Enter").to_string();
                                        let code = msg.get("code").and_then(|v| v.as_str()).unwrap_or(&key).to_string();
                                        let ctrl = msg.get("ctrlKey").and_then(|v| v.as_bool()).unwrap_or(false);
                                        let alt = msg.get("altKey").and_then(|v| v.as_bool()).unwrap_or(false);
                                        let meta = msg.get("metaKey").and_then(|v| v.as_bool()).unwrap_or(false);
                                        let shift = msg.get("shiftKey").and_then(|v| v.as_bool()).unwrap_or(false);
                                        let modifiers: u64 = (if alt { 1 } else { 0 })
                                            | (if ctrl { 2 } else { 0 })
                                            | (if meta { 4 } else { 0 })
                                            | (if shift { 8 } else { 0 });
                                        let vk = msg
                                            .get("windowsVirtualKeyCode")
                                            .and_then(|v| v.as_u64())
                                            .or_else(|| crate::virtual_mouse::map_key_name_to_vk(&key).map(u64::from))
                                            .unwrap_or(0);
                                        let tx = out_tx.clone();
                                        let down_id = next_id();
                                        let up_id = next_id();
                                        let eval_id = next_id();
                                        tokio::spawn(async move {
                                            let mut down_params = json!({
                                                "type": "rawKeyDown",
                                                "key": key,
                                                "code": code,
                                                "windowsVirtualKeyCode": vk,
                                                "nativeVirtualKeyCode": vk,
                                                "modifiers": modifiers
                                            });
                                            if (ctrl || meta) && key.eq_ignore_ascii_case("a") {
                                                down_params["commands"] = json!(["selectAll"]);
                                            } else if !ctrl && !meta && !alt && key.eq_ignore_ascii_case("backspace") {
                                                down_params["commands"] = json!(["deleteBackward"]);
                                            } else if !ctrl && !meta && !alt && key.eq_ignore_ascii_case("delete") {
                                                down_params["commands"] = json!(["deleteForward"]);
                                            }
                                            let key_down = json!({
                                                "id": down_id,
                                                "sessionId": ev_sid,
                                                "method": "Input.dispatchKeyEvent",
                                                "params": down_params
                                            });
                                            let key_up = json!({
                                                "id": up_id,
                                                "sessionId": ev_sid,
                                                "method": "Input.dispatchKeyEvent",
                                                "params": {
                                                    "type": "keyUp",
                                                    "key": key,
                                                    "code": code,
                                                    "windowsVirtualKeyCode": vk,
                                                    "nativeVirtualKeyCode": vk,
                                                    "modifiers": modifiers
                                                }
                                            });
                                            let _ = tx.send(key_down.to_string());
                                            let _ = tx.send(key_up.to_string());
                                            tokio::time::sleep(Duration::from_millis(24)).await;
                                            let _ = tx.send(cdp_reply_cmd(eval_id, &ev_sid, &reply_ctx, &req_id, &json!({ "ok": true })));
                                        });
                                        continue;
                                    }
                                    if msg_type == "CDP_ATTACH_FILES" {
                                        let req_port = msg.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
                                        let req_proj = msg["project"].as_str().unwrap_or("").trim().to_string();
                                        let include_studio = msg.get("includeLatestStudioMedia").and_then(|v| v.as_bool()).unwrap_or(false);
                                        let rel_paths: Vec<String> = msg
                                            .get("paths")
                                            .and_then(|v| v.as_array())
                                            .map(|arr| {
                                                arr.iter()
                                                    .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                                                    .filter(|s| !s.is_empty())
                                                    .take(6)
                                                    .collect()
                                            })
                                            .unwrap_or_default();
                                        let capture_paths: Vec<String> = msg
                                            .get("capturePaths")
                                            .and_then(|v| v.as_array())
                                            .map(|arr| {
                                                arr.iter()
                                                    .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                                                    .filter(|s| !s.is_empty())
                                                    .take(6)
                                                    .collect()
                                            })
                                            .unwrap_or_default();
                                        let b_clone = bridge.clone();
                                        let atx = attach_ready_tx.clone();
                                        let sid_owned = ev_sid.clone();
                                        tokio::spawn(async move {
                                            let mut warnings: Vec<String> = Vec::new();
                                            let folder_opt = if !rel_paths.is_empty() {
                                                let mut b = b_clone.lock().await;
                                                b.refresh_projects_if_stale(Duration::from_secs(5)).await;
                                                let by_port = if req_port > 0 {
                                                    b.projects.values().find(|p| p.port == req_port).map(|p| PathBuf::from(&p.folder))
                                                } else {
                                                    None
                                                };
                                                if by_port.is_some() {
                                                    by_port
                                                } else {
                                                    match b.resolve_project_id(&req_proj) {
                                                        Ok((pid, _)) => b.projects.get(&pid).map(|p| PathBuf::from(&p.folder)),
                                                        Err(e) => {
                                                            warnings.push(e);
                                                            None
                                                        }
                                                    }
                                                }
                                            } else {
                                                None
                                            };
                                            let (resolved_files, io_warnings) = tokio::task::spawn_blocking(move || {
                                                let mut files: Vec<String> = Vec::new();
                                                let mut warns: Vec<String> = Vec::new();
                                                if let Some(folder) = folder_opt {
                                                    match resolve_project_attachment_paths(&folder, &rel_paths) {
                                                        Ok((abs, errs)) => {
                                                            files.extend(abs);
                                                            warns.extend(errs);
                                                        }
                                                        Err(e) => warns.push(e.to_string()),
                                                    }
                                                }
                                                if !capture_paths.is_empty() {
                                                    let (cap_abs, cap_errs) = resolve_capture_attachment_paths(&capture_paths);
                                                    files.extend(cap_abs);
                                                    warns.extend(cap_errs);
                                                }
                                                if include_studio {
                                                    if let Ok(sm) = collect_latest_studio_media() {
                                                        if let Some(p) = sm["path"].as_str().filter(|s| !s.is_empty()) {
                                                            let clean = p.strip_prefix(r"\\?\").unwrap_or(p).to_string();
                                                            files.push(clean);
                                                        }
                                                    } else {
                                                        warns.push("No recent Studio media found.".to_string());
                                                    }
                                                }
                                                files.truncate(6);
                                                (files, warns)
                                            })
                                            .await
                                            .unwrap_or_else(|e| (Vec::new(), vec![format!("Attachment resolve task failed: {e}")]));
                                            warnings.extend(io_warnings);
                                            let _ = atx.send((sid_owned, req_id, resolved_files, warnings));
                                        });
                                        continue;
                                    }
                                    let b = bridge.clone();
                                    let gt_c = gt_client.clone();
                                    let tx = out_tx.clone();
                                    let eval_id = next_id();
                                    pending_eval_replies.insert(eval_id, (ev_sid.clone(), req_id.clone(), false));
                                    let ep_browser = ep.browser.clone();
                                    let ep_profiles = ep.profiles.clone();
                                    tokio::spawn(async move {
                                        let msg_kind = msg.get("type").and_then(|t| t.as_str()).unwrap_or("");
                                        let resp = if msg_kind == "GET_AUTOCONTINUE_GROUND_TRUTH" {
                                            handle_ground_truth_unlocked(gt_c).await
                                        } else if msg_kind == "NOTIFY_AGENT_ASK" {
                                            handle_notify_agent_ask(&msg, None)
                                        } else if msg_kind.starts_with("ACCOUNT_GUARD_") {
                                            let mut enriched = msg.clone();
                                            if let Some(obj) = enriched.as_object_mut() {
                                                let req_key = obj
                                                    .get("profileKey")
                                                    .and_then(|v| v.as_str())
                                                    .unwrap_or("default")
                                                    .to_string();
                                                let resolved = resolve_cdp_profile_key(&ep_browser, &ep_profiles, &req_key);
                                                obj.insert("profileKey".into(), json!(resolved));
                                            }
                                            handle_account_guard_rpc(msg_kind, &enriched)
                                        } else if msg_kind == "GET_AUTOCONTINUE_PROFILE_PREFS" {
                                            let req_key = msg.get("profileKey").and_then(|v| v.as_str()).unwrap_or("default");
                                            let resolved_key = resolve_cdp_profile_key(&ep_browser, &ep_profiles, req_key);
                                            let preset = get_prompt_preset_for_profile(&resolved_key);
                                            json!({ "ok": true, "profileKey": resolved_key, "promptPreset": preset })
                                        } else if msg_kind == "SET_AUTOCONTINUE_PROFILE_PREFS" {
                                            let req_key = msg.get("profileKey").and_then(|v| v.as_str()).unwrap_or("default");
                                            let raw_preset = msg.get("promptPreset").and_then(|v| v.as_str()).unwrap_or("general");
                                            let resolved_key = resolve_cdp_profile_key(&ep_browser, &ep_profiles, req_key);
                                            let (saved_key, saved_preset) = set_prompt_preset_for_profile(&resolved_key, raw_preset);
                                            json!({ "ok": true, "profileKey": saved_key, "promptPreset": saved_preset })
                                        } else if msg_kind == "CLAIM_PENDING_ATTACHMENTS" {
                                            let tab_claimer = format!("{}:{ev_sid}", ep_browser);
                                            handle_claim_pending_attachments_unlocked(gt_c, msg, &tab_claimer).await
                                        } else if msg_kind == "RELEASE_PENDING_ATTACHMENTS" {
                                            let tab_claimer = format!("{}:{ev_sid}", ep_browser);
                                            handle_release_pending_attachments_unlocked(gt_c, msg, &tab_claimer).await
                                        } else if msg_kind == "ACK_PENDING_ATTACHMENTS" {
                                            handle_ack_pending_attachments_unlocked(gt_c, msg).await
                                        } else if msg_kind == "EXECUTE_CALLS" {
                                            execute_calls_concurrent(b, ev_sid.clone(), msg).await
                                        } else {
                                            handle_page_msg(b, &ev_sid, &msg).await
                                            };
                                        let _ = tx.send(cdp_reply_cmd(eval_id, &ev_sid, &reply_ctx, &req_id, &resp));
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
        *ctrl_slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let mut st = status.lock().unwrap_or_else(|e| e.into_inner());
        st.connected = false;
        st.attached_tabs = 0;
        st.verified_tabs = 0;
        st.attached_tab_list.clear();
        st.injected.clear();
        st.page_agents.clear();
        st.swarm_workers.clear();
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


/// Standalone zero-popup CDP CLI multiplexer (`rebound-mcp cdp`).
/// Routes every command through the running `rebound-mcp ui` single-owner CDP proxy
/// (`/api/aistudio/cdp-command`) and NEVER opens a competing direct `DevToolsActivePort` WebSocket.
#[allow(clippy::too_many_arguments)]
pub async fn run_cdp_cli(
    browser: Option<String>,
    cdp_port: Option<u16>,
    list_browsers: bool,
    list_targets: bool,
    target_id: Option<String>,
    eval: Option<String>,
    method: Option<String>,
    params_json: Option<String>,
    session_id: Option<String>,
    timeout_ms: u64,
) -> Result<()> {
    let (ui_port, token) = ws::load_live_ui_proxy_target().ok_or_else(|| {
        anyhow!(
            "rebound-mcp UI is not running. Start rebound-mcp UI and connect your browser first so CDP commands multiplex over the single approved bridge (zero approval modals)."
        )
    })?;
    let eff_timeout_ms = timeout_ms.clamp(500, 30_000);
    let http = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_millis(800))
        .timeout(Duration::from_millis(eff_timeout_ms + 3000))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    let url = loopback_url(ui_port, "/api/aistudio/cdp-command");
    let browser_clean = browser
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"))
        .map(str::to_string);

    let call_proxy = |body: Value| {
        let http = http.clone();
        let url = url.clone();
        let token = token.clone();
        async move {
            let resp = http
                .post(&url)
                .header("X-Token", token.as_str())
                .json(&body)
                .send()
                .await
                .context("Failed to reach rebound-mcp UI CDP proxy")?;
            let val: Value = resp
                .json()
                .await
                .context("Invalid JSON returned by rebound-mcp UI CDP proxy")?;
            if val.get("ok").and_then(|v| v.as_bool()) != Some(true) {
                let err = val
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown UI CDP proxy error");
                bail!("{err}");
            }
            Ok::<Value, anyhow::Error>(val)
        }
    };

    if list_browsers {
        let val = call_proxy(json!({ "listBrowsers": true })).await?;
        println!("{}", serde_json::to_string_pretty(&val)?);
        return Ok(());
    }

    let mut base_req = serde_json::Map::new();
    if let Some(p) = cdp_port.filter(|&p| p > 0) {
        base_req.insert("port".into(), json!(p));
    }
    if let Some(ref br) = browser_clean {
        base_req.insert("browser".into(), json!(br));
    }
    base_req.insert("timeoutMs".into(), json!(eff_timeout_ms));

    if list_targets {
        let mut req = base_req.clone();
        req.insert("method".into(), json!("Target.getTargets"));
        req.insert("params".into(), json!({}));
        let val = call_proxy(Value::Object(req)).await?;
        println!("{}", serde_json::to_string_pretty(&val["result"])?);
        return Ok(());
    }

    let mut attached_sid: Option<String> = None;
    let effective_sid = if let Some(sid) = session_id.filter(|s| !s.trim().is_empty()) {
        Some(sid)
    } else if let Some(ref tid) = target_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let mut req = base_req.clone();
        req.insert("method".into(), json!("Target.attachToTarget"));
        req.insert("params".into(), json!({ "targetId": tid, "flatten": true }));
        let val = call_proxy(Value::Object(req)).await?;
        let sid = val
            .pointer("/result/sessionId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if sid.is_empty() {
            bail!("Target.attachToTarget did not return a sessionId for target '{tid}'");
        }
        attached_sid = Some(sid.clone());
        Some(sid)
    } else {
        None
    };

    let outcome: Result<Value> = if let Some(expr) = eval {
        let Some(ref sid) = effective_sid else {
            bail!("--eval requires --target-id <id> (or --session-id <sid>). Run `rebound-mcp cdp --list-targets` first.");
        };
        let mut req = base_req.clone();
        req.insert("sessionId".into(), json!(sid));
        req.insert("method".into(), json!("Runtime.evaluate"));
        req.insert(
            "params".into(),
            json!({
                "expression": expr,
                "returnByValue": true,
                "awaitPromise": true
            }),
        );
        let val = call_proxy(Value::Object(req)).await?;
        if let Some(exc) = val.pointer("/result/exceptionDetails") {
            let txt = exc
                .pointer("/exception/description")
                .or_else(|| exc.get("text"))
                .and_then(|v| v.as_str())
                .unwrap_or("JS evaluation exception");
            Err(anyhow!("CDP eval failed: {txt}"))
        } else {
            Ok(val
                .pointer("/result/result/value")
                .cloned()
                .unwrap_or(Value::Null))
        }
    } else if let Some(m) = method.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        let params_val: Value = match params_json.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => serde_json::from_str(raw).context("Invalid JSON in --params")?,
            None => json!({}),
        };
        let mut req = base_req.clone();
        if let Some(ref sid) = effective_sid {
            req.insert("sessionId".into(), json!(sid));
        }
        req.insert("method".into(), json!(m));
        req.insert("params".into(), params_val);
        let val = call_proxy(Value::Object(req)).await?;
        Ok(val.get("result").cloned().unwrap_or_else(|| json!({})))
    } else {
        Err(anyhow!(
            "Specify one action: --list-browsers, --list-targets, --eval <js> --target-id <id>, or --method <CDP.method> [--params <json>]"
        ))
    };

    if let Some(sid) = attached_sid {
        let mut det = base_req;
        det.insert("method".into(), json!("Target.detachFromTarget"));
        det.insert("params".into(), json!({ "sessionId": sid }));
        let _ = call_proxy(Value::Object(det)).await;
    }

    let res = outcome?;
    println!("{}", serde_json::to_string_pretty(&res)?);
    Ok(())
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod safety_tests;
