use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
const EMBED_POWER_JS: &str = include_str!("../../extensions/aistudio-bridge/power.js");
const EMBED_CONTENT_JS: &str = include_str!("../../extensions/aistudio-bridge/content.js");
const EMBED_AUTOCONTINUE_JS: &str = include_str!("../../extensions/aistudio-bridge/autocontinue.js");

const EMBED_EXTENSION_FILES: &[(&str, &[u8])] = &[
    ("manifest.json", include_bytes!("../../extensions/aistudio-bridge/manifest.json")),
    ("background.js", include_bytes!("../../extensions/aistudio-bridge/background.js")),
    ("telemetry-main.js", include_bytes!("../../extensions/aistudio-bridge/telemetry-main.js")),
    ("protocol.js", include_bytes!("../../extensions/aistudio-bridge/protocol.js")),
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

/// Synchronizes the managed unpacked extension directory (and any non-git sibling
/// `<exe_dir>/extensions/aistudio-bridge` directory if it already exists) with the embedded assets.
pub fn sync_unpacked_extension_dir() -> PathBuf {
    let managed = managed_extension_dir();
    if let Err(e) = sync_unpacked_extension_to(&managed) {
        crate::debug_log::warn(
            "aistudio.ext",
            format!("failed to sync managed extension dir {}: {e}", managed.display()),
        );
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            let sibling = exe_dir.join("extensions").join("aistudio-bridge");
            // Never touch a live git development checkout.
            if sibling.is_dir() && !exe_dir.join(".git").exists() && sibling != managed {
                let _ = sync_unpacked_extension_to(&sibling);
            }
        }
    }
    managed
}

const AISTUDIO_HOST: &str = "aistudio.google.com";
const GEMINI_WEB_HOST: &str = "gemini.google.com";
const DEFAULT_LAUNCH_CDP_PORT: u16 = 9229;
static AISTUDIO_PREFS_REV: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CdpTargetKind {
    AiStudio,
    GeminiWeb,
}

fn classify_cdp_target_url(url: &str) -> Option<CdpTargetKind> {
    let low = url.to_ascii_lowercase();
    if low.contains(AISTUDIO_HOST) {
        Some(CdpTargetKind::AiStudio)
    } else if low.contains(GEMINI_WEB_HOST) {
        Some(CdpTargetKind::GeminiWeb)
    } else {
        None
    }
}

fn build_cdp_rpc_shim() -> &'static str {
    r#"(function() {
  if (!window.__reboundOnCdpTick) {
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
      const id = 'cdp_' + (seq++);
      const msgType = msg && msg.type ? String(msg.type) : '';
      const timeoutMs = msgType === 'EXECUTE_CALLS'
        ? 210000
        : (msgType === 'SLEEP_MS'
          ? Math.max(15000, (Number(msg && msg.ms) || 0) + 10000)
          : 30000);
      const finish = function(resp) {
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
        if (msg && msg.type === 'GET_GEMINI_SCHEMA' && resp && resp.ok && !resp.schemaJson && Array.isArray(resp.tools) && window.ReboundProtocol) {
          const decls = window.ReboundProtocol.toGeminiFunctionDeclarations(resp.tools, {
            projectNames: resp.projectNames || [],
            includeMetaTools: true,
          });
          resp.schemaJson = JSON.stringify(decls, null, 2);
          resp.count = decls.length;
        }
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
}

fn build_cdp_gemini_script() -> String {
    let shim = build_cdp_rpc_shim();
    format!("{shim}\n{EMBED_AUTOCONTINUE_JS}\n")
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
        if let Some(plan) = dash.get("plan").and_then(|v| v.as_object()) {
            if plan.get("hasPlan").and_then(|v| v.as_bool()).unwrap_or(false) {
                srv_has_plan = true;
                has_plan = true;
                srv_total_steps = plan.get("totalSteps").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                srv_done_steps = plan.get("doneSteps").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                srv_remaining_steps = plan.get("remainingSteps").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                srv_blocked_steps = plan.get("blockedSteps").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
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
        if let Some(sessions) = dash.get("sessions").and_then(|v| v.as_array()) {
            for s in sessions {
                if let Some(title) = s.get("title").and_then(|v| v.as_str()).map(str::trim).filter(|t| !t.is_empty()) {
                    if !session_titles.iter().any(|x| x.eq_ignore_ascii_case(title)) {
                        session_titles.push(title.to_string());
                    }
                }
                if let Some(focus) = s.get("autoFocus").and_then(|v| v.as_str()).map(str::trim).filter(|t| !t.is_empty()) {
                    if !session_titles.iter().any(|x| x.eq_ignore_ascii_case(focus)) {
                        session_titles.push(focus.to_string());
                    }
                }
                if let Some(client) = s.get("client").and_then(|v| v.as_str()).map(str::trim).filter(|c| !c.is_empty()) {
                    if !active_clients.iter().any(|x| x.eq_ignore_ascii_case(client)) {
                        active_clients.push(client.to_string());
                    }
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

        servers.push(json!({
            "port": srv_port,
            "name": srv_name,
            "folder": srv_folder,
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
            "sessionTitles": session_titles,
            "activeClients": active_clients,
        }));
    }

    servers.sort_by_key(|s| s.get("port").and_then(|v| v.as_u64()).unwrap_or(0));

    json!({
        "connectedServers": connected_servers,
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
        }
    }
}
const LOOPBACK_SCHEME: &str = "http";
const LOOPBACK_HOST: &str = "127.0.0.1";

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
    "batch",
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
        "gemini" => format!("https://{GEMINI_WEB_HOST}{acct}/app"),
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
    pos: usize,
}

enum WsEvent {
    Text(String),
    Ping(Vec<u8>),
    Closed,
}

impl WsReader {
    async fn read_exact_buffered(&mut self, n: usize) -> Result<Vec<u8>> {
        while self.buf.len().saturating_sub(self.pos) < n {
            if self.pos > 0 && self.pos == self.buf.len() {
                self.buf.clear();
                self.pos = 0;
            } else if self.pos >= 65_536 {
                self.buf.drain(..self.pos);
                self.pos = 0;
            }
            let mut tmp = [0u8; 32_768];
            let got = self.rx.read(&mut tmp).await?;
            if got == 0 {
                bail!("WebSocket EOF");
            }
            self.buf.extend_from_slice(&tmp[..got]);
        }
        let end = self.pos + n;
        let out = self.buf[self.pos..end].to_vec();
        self.pos = end;
        if self.pos == self.buf.len() {
            self.buf.clear();
            self.pos = 0;
        }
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
    Ok((WsReader { rx, buf: leftover, pos: 0 }, WsWriter { tx }))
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
    #[serde(default)]
    pub browser: String,
}

pub fn normalize_browser_family(raw: &str) -> String {
    let low = raw.trim().to_ascii_lowercase();
    if low.is_empty() || low == "auto" {
        return "auto".to_string();
    }
    if low.contains("brave") {
        return "brave".to_string();
    }
    if low.contains("edge") || low.contains("msedge") {
        return "edge".to_string();
    }
    if low.contains("vivaldi") {
        return "vivaldi".to_string();
    }
    if low.contains("chromium") {
        return "chromium".to_string();
    }
    if low.contains("chrome") {
        return "chrome".to_string();
    }
    low
}

pub fn endpoint_identity_key(ep: &CdpEndpoint) -> String {
    if let Some(pid) = ep.pid.filter(|&p| p > 0) {
        format!("pid:{pid}")
    } else {
        format!("port:{}", ep.port)
    }
}

pub fn deduplicate_cdp_endpoints(endpoints: Vec<CdpEndpoint>) -> Vec<CdpEndpoint> {
    let mut found = Vec::with_capacity(endpoints.len());
    let mut seen_ports: HashSet<u16> = HashSet::new();
    let mut seen_pids: HashSet<u32> = HashSet::new();
    for ep in endpoints {
        if !seen_ports.insert(ep.port) {
            continue;
        }
        if let Some(pid) = ep.pid.filter(|&p| p > 0) {
            if !seen_pids.insert(pid) {
                continue;
            }
        }
        found.push(ep);
    }
    found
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
        Duration::from_millis(120),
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
        .timeout(Duration::from_millis(220))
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
        .timeout(Duration::from_millis(220))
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
        .timeout(Duration::from_millis(220))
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
        .timeout(Duration::from_millis(350))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    // Probe preferred port, DevToolsActivePort entries, and fallback HTTP ports concurrently.
    let mut join_set: tokio::task::JoinSet<(usize, Option<CdpEndpoint>)> = tokio::task::JoinSet::new();
    let mut priority: usize = 0;

    if let Some(p) = preferred_port.filter(|&p| p > 0) {
        let idx = priority;
        priority += 1;
        let c = client.clone();
        join_set.spawn(async move { (idx, probe_http_cdp_port(&c, p, "Custom").await) });
    }

    for (browser, file_path) in candidate_devtools_active_port_files() {
        if let Ok(raw) = fs::read_to_string(&file_path) {
            if let Some((port, ws_path)) = parse_devtools_active_port(&raw) {
                let idx = priority;
                priority += 1;
                let c = client.clone();
                let browser_name = browser.to_string();
                join_set.spawn(async move {
                    if !tcp_port_open(port).await {
                        return (idx, None);
                    }
                    // If an HTTP CDP /json/version endpoint responds on this port with a different
                    // ws_path, the DevToolsActivePort file is stale (another app now owns the port).
                    // Note: chrome://inspect/#remote-debugging does not serve /json/version -> None -> valid.
                    if let Some(live_ws_path) = probe_http_ws_path(&c, port).await {
                        if live_ws_path != ws_path {
                            return (idx, None);
                        }
                    }
                    (
                        idx,
                        Some(CdpEndpoint {
                            browser: browser_name,
                            port,
                            ws_path,
                            source: "DevToolsActivePort".to_string(),
                            pid: listening_pid(port),
                            profiles: Vec::new(),
                            window_titles: Vec::new(),
                        }),
                    )
                });
            }
        }
    }

    for port in [9222u16, DEFAULT_LAUNCH_CDP_PORT, 9223] {
        let idx = priority;
        priority += 1;
        let c = client.clone();
        join_set.spawn(async move { (idx, probe_http_cdp_port(&c, port, "Chromium").await) });
    }

    let mut ranked: Vec<(usize, CdpEndpoint)> = Vec::new();
    while let Some(res) = join_set.join_next().await {
        if let Ok((idx, Some(ep))) = res {
            ranked.push((idx, ep));
        }
    }
    ranked.sort_by_key(|(idx, _)| *idx);

    deduplicate_cdp_endpoints(ranked.into_iter().map(|(_, ep)| ep).collect())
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
    #[serde(default)]
    pub auto_link_browsers: Vec<String>,
    #[serde(default = "default_bridge_mode")]
    pub mode: String,
    #[serde(default)]
    pub auto_inject: bool,
    /// Consecutive auto-execution turn cap; 0 = unlimited.
    #[serde(default = "default_max_consecutive_turns")]
    pub max_consecutive_turns: u32,
    #[serde(default = "default_turn_delay_ms")]
    pub turn_delay_ms: u64,
    #[serde(default = "default_result_budget_chars")]
    pub result_budget_chars: usize,
    #[serde(default = "default_context_warn_pct")]
    pub context_warn_pct: u8,
    #[serde(default = "default_context_critical_pct")]
    pub context_critical_pct: u8,
    #[serde(default = "default_true_bool")]
    pub auto_wrap_up_enabled: bool,
    #[serde(default = "default_auto_wrap_up_pct")]
    pub auto_wrap_up_pct: u8,
    #[serde(default = "default_true_bool")]
    pub auto_max_output: bool,
    #[serde(default = "default_true_bool")]
    pub auto_retry_errors: bool,
    #[serde(default = "default_true_bool")]
    pub virtual_cursor: bool,
    #[serde(default = "default_true_bool")]
    pub auto_submit_seed: bool,
    #[serde(default = "default_true_bool")]
    pub auto_pilot: bool,
    #[serde(default)]
    pub dynamic_thinking: bool,
    #[serde(default)]
    pub default_profile: String,
    #[serde(default)]
    pub custom_profiles: Vec<Value>,
}

fn default_bridge_mode() -> String {
    "full_auto".to_string()
}
fn default_max_consecutive_turns() -> u32 {
    25
}
fn default_turn_delay_ms() -> u64 {
    120
}
fn default_result_budget_chars() -> usize {
    220_000
}
fn default_context_warn_pct() -> u8 {
    60
}
fn default_context_critical_pct() -> u8 {
    80
}
fn default_auto_wrap_up_pct() -> u8 {
    90
}
fn default_true_bool() -> bool {
    true
}

impl Default for AiStudioPrefs {
    fn default() -> Self {
        Self {
            browser: "auto".to_string(),
            persistent: false,
            auto_approve_cdp_prompt: false,
            auto_link_browsers: Vec::new(),
            mode: default_bridge_mode(),
            auto_inject: false,
            max_consecutive_turns: default_max_consecutive_turns(),
            turn_delay_ms: default_turn_delay_ms(),
            result_budget_chars: default_result_budget_chars(),
            context_warn_pct: default_context_warn_pct(),
            context_critical_pct: default_context_critical_pct(),
            auto_wrap_up_enabled: true,
            auto_wrap_up_pct: default_auto_wrap_up_pct(),
            auto_max_output: true,
            auto_retry_errors: true,
            virtual_cursor: true,
            auto_submit_seed: true,
            auto_pilot: true,
            dynamic_thinking: false,
            default_profile: String::new(),
            custom_profiles: Vec::new(),
        }
    }
}

fn normalize_auto_link_list(items: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for raw in items {
        let fam = normalize_browser_family(raw);
        if fam.is_empty() || fam == "auto" {
            continue;
        }
        if seen.insert(fam.clone()) {
            out.push(fam);
        }
    }
    out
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
    let raw_auto_link: Vec<String> = obj
        .get("autoLinkBrowsers")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let auto_link_browsers = normalize_auto_link_list(&raw_auto_link);
    let mode = obj
        .get("mode")
        .and_then(|v| v.as_str())
        .filter(|m| matches!(*m, "full_auto" | "read_auto" | "manual"))
        .unwrap_or("full_auto")
        .to_string();
    let auto_inject = obj
        .get("autoInject")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let max_consecutive_turns = obj
        .get("maxConsecutiveTurns")
        .and_then(|v| v.as_u64())
        .map(|n| n.min(5000) as u32)
        .unwrap_or(25);
    let turn_delay_ms = obj
        .get("turnDelayMs")
        .and_then(|v| v.as_u64())
        .map(|n| n.min(30_000))
        .unwrap_or(120);
    let result_budget_chars = obj
        .get("resultBudgetChars")
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).clamp(32_000, 800_000))
        .unwrap_or(220_000);
    let context_warn_pct = obj
        .get("contextWarnPct")
        .and_then(|v| v.as_u64())
        .map(|n| n.clamp(20, 95) as u8)
        .unwrap_or(60);
    let context_critical_pct = obj
        .get("contextCriticalPct")
        .and_then(|v| v.as_u64())
        .map(|n| n.clamp((context_warn_pct as u64).saturating_add(5), 99) as u8)
        .unwrap_or(80u8.max(context_warn_pct.saturating_add(5).min(99)));
    let auto_wrap_up_enabled = obj
        .get("autoWrapUpEnabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let auto_wrap_up_pct = obj
        .get("autoWrapUpPct")
        .and_then(|v| v.as_u64())
        .map(|n| n.clamp(50, 99) as u8)
        .unwrap_or(90);
    let auto_max_output = obj
        .get("autoMaxOutput")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let auto_retry_errors = obj
        .get("autoRetryErrors")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let virtual_cursor = obj
        .get("virtualCursor")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let auto_submit_seed = obj
        .get("autoSubmitSeed")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let auto_pilot = obj
        .get("autoPilot")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let dynamic_thinking = obj
        .get("dynamicThinking")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let default_profile = obj
        .get("defaultProfile")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let custom_profiles = obj
        .get("customProfiles")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    AiStudioPrefs {
        browser,
        persistent,
        auto_approve_cdp_prompt,
        auto_link_browsers,
        mode,
        auto_inject,
        max_consecutive_turns,
        turn_delay_ms,
        result_budget_chars,
        context_warn_pct,
        context_critical_pct,
        auto_wrap_up_enabled,
        auto_wrap_up_pct,
        auto_max_output,
        auto_retry_errors,
        virtual_cursor,
        auto_submit_seed,
        auto_pilot,
        dynamic_thinking,
        default_profile,
        custom_profiles,
    }
}

impl AiStudioPrefs {
    /// Single source of truth for applying and clamping bridge setting patches
    /// (shared by both persisted `save_aistudio_bridge_patch` and runtime `BridgeSettings`).
    fn apply_bridge_patch(
        &mut self,
        patch_obj: &serde_json::Map<String, Value>,
    ) -> serde_json::Map<String, Value> {
        let mut cfg_patch = serde_json::Map::new();
        if let Some(m) = patch_obj.get("mode").and_then(|v| v.as_str()) {
            if matches!(m, "full_auto" | "read_auto" | "manual") {
                self.mode = m.to_string();
                cfg_patch.insert("aistudio.mode".to_string(), json!(self.mode));
            }
        }
        if let Some(ai) = patch_obj.get("autoInject").and_then(|v| v.as_bool()) {
            self.auto_inject = ai;
            cfg_patch.insert("aistudio.autoInject".to_string(), json!(self.auto_inject));
        }
        if let Some(mt) = patch_obj.get("maxConsecutiveTurns").and_then(|v| v.as_u64()) {
            // 0 = unlimited; non-zero clamped up to 5000 (no artificial 25 or 100 hardcap)
            self.max_consecutive_turns = mt.min(5000) as u32;
            cfg_patch.insert(
                "aistudio.maxConsecutiveTurns".to_string(),
                json!(self.max_consecutive_turns),
            );
        }
        if let Some(td) = patch_obj.get("turnDelayMs").and_then(|v| v.as_u64()) {
            self.turn_delay_ms = td.min(30_000);
            cfg_patch.insert("aistudio.turnDelayMs".to_string(), json!(self.turn_delay_ms));
        }
        if let Some(rb) = patch_obj.get("resultBudgetChars").and_then(|v| v.as_u64()) {
            self.result_budget_chars = (rb as usize).clamp(32_000, 800_000);
            cfg_patch.insert(
                "aistudio.resultBudgetChars".to_string(),
                json!(self.result_budget_chars),
            );
        }
        if let Some(cw) = patch_obj.get("contextWarnPct").and_then(|v| v.as_u64()) {
            self.context_warn_pct = cw.clamp(20, 95) as u8;
            if self.context_critical_pct <= self.context_warn_pct {
                self.context_critical_pct = (self.context_warn_pct + 5).min(99);
                cfg_patch.insert(
                    "aistudio.contextCriticalPct".to_string(),
                    json!(self.context_critical_pct),
                );
            }
            cfg_patch.insert(
                "aistudio.contextWarnPct".to_string(),
                json!(self.context_warn_pct),
            );
        }
        if let Some(cc) = patch_obj.get("contextCriticalPct").and_then(|v| v.as_u64()) {
            self.context_critical_pct =
                cc.clamp((self.context_warn_pct as u64).saturating_add(5), 99) as u8;
            cfg_patch.insert(
                "aistudio.contextCriticalPct".to_string(),
                json!(self.context_critical_pct),
            );
        }
        if let Some(aw) = patch_obj.get("autoWrapUpEnabled").and_then(|v| v.as_bool()) {
            self.auto_wrap_up_enabled = aw;
            cfg_patch.insert(
                "aistudio.autoWrapUpEnabled".to_string(),
                json!(self.auto_wrap_up_enabled),
            );
        }
        if let Some(awp) = patch_obj.get("autoWrapUpPct").and_then(|v| v.as_u64()) {
            self.auto_wrap_up_pct = awp.clamp(50, 99) as u8;
            cfg_patch.insert(
                "aistudio.autoWrapUpPct".to_string(),
                json!(self.auto_wrap_up_pct),
            );
        }
        if let Some(amo) = patch_obj.get("autoMaxOutput").and_then(|v| v.as_bool()) {
            self.auto_max_output = amo;
            cfg_patch.insert(
                "aistudio.autoMaxOutput".to_string(),
                json!(self.auto_max_output),
            );
        }
        if let Some(are) = patch_obj.get("autoRetryErrors").and_then(|v| v.as_bool()) {
            self.auto_retry_errors = are;
            cfg_patch.insert(
                "aistudio.autoRetryErrors".to_string(),
                json!(self.auto_retry_errors),
            );
        }
        if let Some(vc) = patch_obj.get("virtualCursor").and_then(|v| v.as_bool()) {
            self.virtual_cursor = vc;
            cfg_patch.insert(
                "aistudio.virtualCursor".to_string(),
                json!(self.virtual_cursor),
            );
        }
        if let Some(asb) = patch_obj.get("autoSubmitSeed").and_then(|v| v.as_bool()) {
            self.auto_submit_seed = asb;
            cfg_patch.insert(
                "aistudio.autoSubmitSeed".to_string(),
                json!(self.auto_submit_seed),
            );
        }
        if let Some(ap) = patch_obj.get("autoPilot").and_then(|v| v.as_bool()) {
            self.auto_pilot = ap;
            cfg_patch.insert("aistudio.autoPilot".to_string(), json!(self.auto_pilot));
        }
        if let Some(dt) = patch_obj.get("dynamicThinking").and_then(|v| v.as_bool()) {
            self.dynamic_thinking = dt;
            cfg_patch.insert(
                "aistudio.dynamicThinking".to_string(),
                json!(self.dynamic_thinking),
            );
        }
        if let Some(dp) = patch_obj.get("defaultProfile").and_then(|v| v.as_str()) {
            self.default_profile = dp.trim().chars().take(48).collect();
            cfg_patch.insert(
                "aistudio.defaultProfile".to_string(),
                json!(self.default_profile),
            );
        }
        if let Some(cp) = patch_obj.get("customProfiles").and_then(|v| v.as_array()) {
            self.custom_profiles = cp.iter().take(24).cloned().collect();
            cfg_patch.insert(
                "aistudio.customProfiles".to_string(),
                json!(self.custom_profiles),
            );
        }
        cfg_patch
    }

    fn bridge_settings_json(&self) -> Value {
        json!({
            "mode": self.mode,
            "autoInject": self.auto_inject,
            "maxConsecutiveTurns": self.max_consecutive_turns,
            "turnDelayMs": self.turn_delay_ms,
            "resultBudgetChars": self.result_budget_chars,
            "contextWarnPct": self.context_warn_pct,
            "contextCriticalPct": self.context_critical_pct,
            "autoWrapUpEnabled": self.auto_wrap_up_enabled,
            "autoWrapUpPct": self.auto_wrap_up_pct,
            "autoMaxOutput": self.auto_max_output,
            "autoRetryErrors": self.auto_retry_errors,
            "virtualCursor": self.virtual_cursor,
            "autoSubmitSeed": self.auto_submit_seed,
            "autoPilot": self.auto_pilot,
            "dynamicThinking": self.dynamic_thinking,
            "defaultProfile": self.default_profile,
            "customProfiles": self.custom_profiles,
        })
    }

    fn bridge_settings_sig(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            self.mode,
            self.auto_inject,
            self.max_consecutive_turns,
            self.turn_delay_ms,
            self.result_budget_chars,
            self.context_warn_pct,
            self.context_critical_pct,
            self.auto_wrap_up_enabled,
            self.auto_wrap_up_pct,
            self.auto_max_output,
            self.auto_retry_errors,
            self.virtual_cursor,
            self.auto_submit_seed,
            self.auto_pilot,
            self.dynamic_thinking,
            self.default_profile,
            self.custom_profiles.len()
        )
    }
}

pub fn save_aistudio_bridge_patch(patch_obj: &serde_json::Map<String, Value>) -> AiStudioPrefs {
    let mut cur = load_aistudio_prefs();
    let cfg_patch = cur.apply_bridge_patch(patch_obj);
    if !cfg_patch.is_empty() {
        let _ = crate::config::save_config_patch(cfg_patch);
        AISTUDIO_PREFS_REV.fetch_add(1, Ordering::Relaxed);
    }
    cur
}

pub fn save_aistudio_prefs(
    browser: Option<&str>,
    persistent: Option<bool>,
    auto_approve_cdp_prompt: Option<bool>,
    auto_link_browsers: Option<&[String]>,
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
    if let Some(list) = auto_link_browsers {
        cur.auto_link_browsers = normalize_auto_link_list(list);
    }
    let mut patch = serde_json::Map::new();
    patch.insert("aistudio.browser".to_string(), json!(cur.browser));
    patch.insert("aistudio.persistent".to_string(), json!(cur.persistent));
    patch.insert(
        "aistudio.autoApproveCdpPrompt".to_string(),
        json!(cur.auto_approve_cdp_prompt),
    );
    patch.insert(
        "aistudio.autoLinkBrowsers".to_string(),
        json!(cur.auto_link_browsers),
    );
    let _ = crate::config::save_config_patch(patch);
    cur
}

/// Builds the Windows UI Automation script that clicks "Allow" / "Autoriser"
/// ONLY on Chromium/Brave's remote-debugging confirmation modal ("Allow remote debugging?"),
/// identified by its unique "Turn off in settings" / "Desactiver dans les parametres" button
/// or dialog title inside a Chromium/Brave browser window.
/// Skips `ControlType.Document` (web DOM) and Chrome's `ConfirmInfoBarWithNormalLabel` /
/// `InfoBarContainerView` (which also displays a "Turn off in settings" button) so the scan
/// finishes in ~200ms and never gets trapped on the automation infobar.
/// Chromium ignores UIA `Invoke()` on unfocused security dialogs and during its initial
/// input-protection window, so this script focuses the Allow button, restores the user's
/// previous foreground window right after clicking, and retries until the dialog disappears.
pub fn build_windows_cdp_approver_script(browser_hint: &str) -> String {
    let fam = normalize_browser_family(browser_hint);
    let proc_filter = match fam.as_str() {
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
            "try{{Add-Type -TypeDefinition 'using System;using System.Runtime.InteropServices;public static class ReboundCdpWin32{{[DllImport(\"user32.dll\")]public static extern IntPtr GetForegroundWindow();[DllImport(\"user32.dll\")]public static extern bool SetForegroundWindow(IntPtr h);}}'}}catch{{}};",
            "$e=[char]0x00E9;$eg=[char]0x00E8;$a=[char]0x00E0;$o=[char]0x00F3;",
            "$reProc='{proc_filter}';",
            "$reOff=\"Turn off in settings|Open settings|D${{e}}sactiver dans les param${{eg}}tres|D${{e}}sactiver dans les r${{e}}glages|In den Einstellungen deaktivieren|Desactivar en la configuraci${{o}}n|Disattiva nelle impostazioni\";",
            "$reTitle=\"Allow remote debugging|remote debugging|Autoriser le d${{e}}bogage|D${{e}}bogage ${{a}} distance|D${{e}}bogage distant|Remote-Debugging|Permitir depuraci${{o}}n remota|Consentire il debug remoto\";",
            "$reAllow='^(Allow|Allow once|Autoriser|Autoriser une fois|Zulassen|Permitir|Consenti)$';",
            "$reSkipCls='^(ConfirmInfoBarWithNormalLabel|InfoBarContainerView)$';",
            "$root=[System.Windows.Automation.AutomationElement]::RootElement;",
            "$docType=[System.Windows.Automation.ControlType]::Document;",
            "$btnType=[System.Windows.Automation.ControlType]::Button;",
            "$walker=[System.Windows.Automation.TreeWalker]::ControlViewWalker;",
            "$procCache=@{{}};",
            "$deadline=[DateTime]::UtcNow.AddSeconds(24);",
            "$lastWins=0;$attempts=0;$lastPn='';$lastBtn='';$prevFg=[IntPtr]::Zero;",
            "function Find-ButtonsFast($node){{",
            "  $res=New-Object System.Collections.ArrayList;",
            "  $st=New-Object System.Collections.Stack;",
            "  $st.Push(@($node,0));",
            "  while($st.Count -gt 0){{",
            "    $it=$st.Pop();$el=$it[0];$d=$it[1];",
            "    if($d -gt 12){{continue}};",
            "    $ct=$el.Current.ControlType;",
            "    if($ct -eq $docType){{continue}};",
            "    $cls=$el.Current.ClassName;",
            "    if($cls -match $reSkipCls){{continue}};",
            "    if($ct -eq $btnType){{[void]$res.Add($el)}};",
            "    $ch=$walker.GetFirstChild($el);",
            "    while($ch -ne $null){{$st.Push(@($ch,($d+1)));$ch=$walker.GetNextSibling($ch)}};",
            "  }}",
            "  return $res;",
            "}}",
            "while([DateTime]::UtcNow -lt $deadline){{",
            "  $wins=$root.FindAll([System.Windows.Automation.TreeScope]::Children,[System.Windows.Automation.Condition]::TrueCondition);",
            "  $lastWins=0;$foundModal=$false;",
            "  foreach($w in $wins){{",
            "    $pid0=$w.Current.ProcessId;",
            "    if(-not $procCache.ContainsKey($pid0)){{",
            "      try{{$procCache[$pid0]=(Get-Process -Id $pid0 -ErrorAction Stop).ProcessName}}catch{{$procCache[$pid0]=''}};",
            "    }}",
            "    $pn=$procCache[$pid0];",
            "    if($pn -notmatch $reProc){{continue}};",
            "    $lastWins++;",
            "    $wHwnd=[IntPtr]$w.Current.NativeWindowHandle;",
            "    $anchors=New-Object System.Collections.ArrayList;",
            "    $st=New-Object System.Collections.Stack;",
            "    $st.Push(@($w,0));",
            "    while($st.Count -gt 0){{",
            "      $it=$st.Pop();$el=$it[0];$d=$it[1];",
            "      if($d -gt 14){{continue}};",
            "      $ct=$el.Current.ControlType;",
            "      if($ct -eq $docType){{continue}};",
            "      $cls=$el.Current.ClassName;",
            "      if($cls -match $reSkipCls){{continue}};",
            "      $nm=$el.Current.Name;",
            "      if(($nm -match $reTitle) -or (($ct -eq $btnType) -and ($nm -match $reOff))){{[void]$anchors.Add($el)}};",
            "      $ch=$walker.GetFirstChild($el);",
            "      while($ch -ne $null){{$st.Push(@($ch,($d+1)));$ch=$walker.GetNextSibling($ch)}};",
            "    }}",
            "    foreach($anchor in $anchors){{",
            "      $scope=$anchor;",
            "      for($lvl=0; $lvl -lt 7; $lvl++){{",
            "        if($lvl -gt 0){{",
            "          $p=$walker.GetParent($scope);",
            "          if($p -eq $null -or $p -eq $root){{break}};",
            "          $scope=$p;",
            "        }}",
            "        $cands=Find-ButtonsFast $scope;",
            "        foreach($cb in $cands){{",
            "          $bn=$cb.Current.Name;",
            "          if($bn -match $reAllow){{",
            "            $foundModal=$true;$lastPn=$pn;$lastBtn=$bn;",
            "            if($attempts -eq 0){{try{{$prevFg=[ReboundCdpWin32]::GetForegroundWindow()}}catch{{}}}};",
            "            $attempts++;",
            "            if(-not $cb.Current.HasKeyboardFocus){{try{{$cb.SetFocus()}}catch{{}}; Start-Sleep -Milliseconds 120; if(-not $cb.Current.HasKeyboardFocus -and $wHwnd -ne [IntPtr]::Zero){{try{{[void][ReboundCdpWin32]::SetForegroundWindow($wHwnd)}}catch{{}}; Start-Sleep -Milliseconds 60; try{{$cb.SetFocus()}}catch{{}}; Start-Sleep -Milliseconds 100;}}}};",
            "            $inv=$null;",
            "            $didInv=$false;",
            "            if($cb.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$inv)){{",
            "              try{{$inv.Invoke();$didInv=$true}}catch{{}};",
            "            }}",
            "            if((-not $didInv) -or ($attempts -ge 3)){{",
            "              try{{$cb.SetFocus(); Start-Sleep -Milliseconds 60; Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.SendKeys]::SendWait(' ');}}catch{{}};",
            "            }}",
            "            if($prevFg -ne [IntPtr]::Zero -and $prevFg -ne $wHwnd){{Start-Sleep -Milliseconds 40; try{{[void][ReboundCdpWin32]::SetForegroundWindow($prevFg)}}catch{{}}}};",
            "            break;",
            "          }}",
            "        }}",
            "        if($foundModal -or $scope -eq $w){{break}};",
            "      }}",
            "      if($foundModal){{break}};",
            "    }}",
            "    if($foundModal){{break}};",
            "  }}",
            "  if($attempts -gt 0 -and -not $foundModal){{",
            "    if($prevFg -ne [IntPtr]::Zero){{try{{[void][ReboundCdpWin32]::SetForegroundWindow($prevFg)}}catch{{}}}};",
            "    Write-Output ('APPROVED:'+$lastPn+':'+$lastBtn+':tries='+$attempts); exit 0;",
            "  }}",
            "  Start-Sleep -Milliseconds 180;",
            "}}",
            "Write-Output ('TIMEOUT:'+$lastWins+':tries='+$attempts);"
        ),
        proc_filter = proc_filter
    )
}

#[cfg(target_os = "windows")]
struct CdpApproverGuard {
    child: Arc<Mutex<Option<std::process::Child>>>,
    handle: Option<tokio::task::JoinHandle<()>>,
}

#[cfg(target_os = "windows")]
impl Drop for CdpApproverGuard {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.child.lock() {
            if let Some(mut ch) = slot.take() {
                let _ = ch.kill();
                let _ = ch.wait();
            }
        }
        if let Some(h) = self.handle.take() {
            h.abort();
        }
    }
}

#[cfg(not(target_os = "windows"))]
struct CdpApproverGuard;

#[cfg(target_os = "windows")]
fn spawn_cdp_prompt_auto_approver(browser_hint: &str) -> Option<CdpApproverGuard> {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let hint_owned = browser_hint.to_string();
    let script = build_windows_cdp_approver_script(browser_hint);
    let mut utf16 = Vec::with_capacity(script.len() * 2);
    for u in script.encode_utf16() {
        utf16.extend_from_slice(&u.to_le_bytes());
    }
    let encoded = base64_encode(&utf16);
    let mut spawned = match StdCommand::new("powershell.exe")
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
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            crate::debug_log::warn("aistudio.approver", format!("[{hint_owned}] spawn failed: {e}"));
            return None;
        }
    };
    let stdout = spawned.stdout.take();
    let child_arc = Arc::new(Mutex::new(Some(spawned)));
    let child_for_wait = child_arc.clone();
    let handle = tokio::task::spawn_blocking(move || {
        let mut out_str = String::new();
        if let Some(mut s) = stdout {
            let _ = s.read_to_string(&mut out_str);
        }
        if let Ok(mut slot) = child_for_wait.lock() {
            if let Some(mut ch) = slot.take() {
                let _ = ch.wait();
            }
        }
        let txt = out_str.trim();
        if !txt.is_empty() {
            if txt.starts_with("TIMEOUT:") {
                crate::debug_log::warn("aistudio.approver", format!("[{hint_owned}] {txt}"));
            } else {
                crate::debug_log::info("aistudio.approver", format!("[{hint_owned}] {txt}"));
            }
        }
    });
    Some(CdpApproverGuard {
        child: child_arc,
        handle: Some(handle),
    })
}

#[cfg(not(target_os = "windows"))]
fn spawn_cdp_prompt_auto_approver(_browser_hint: &str) -> Option<CdpApproverGuard> {
    None
}

pub fn clean_browser_window_title(raw: &str) -> String {
    let mut s = raw
        .replace(['\u{200b}', '\u{feff}'], "")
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

#[allow(dead_code)]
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

#[allow(dead_code)]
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

#[allow(dead_code)]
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
#[allow(dead_code)]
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
#[allow(dead_code)]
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
    icon_data_url: String,
    enabled: bool,
    connected: bool,
    session_id: String,
    tools: Vec<Value>,
    instructions: String,
    last_error: String,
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
    last_synced_title: String,
    tab_synced_titles: HashMap<(String, String), String>,
    tab_sessions: HashMap<(String, String), String>,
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

async fn connect_project_http(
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
            last_synced_title: String::new(),
            tab_synced_titles: HashMap::new(),
            tab_sessions: HashMap::new(),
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
        self.tab_synced_titles.retain(|(tab, _), _| tab != cdp_sid);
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

    fn state_version(&self) -> String {
        let mut list: Vec<&ConnectedProject> = self.projects.values().collect();
        list.sort_by_key(|p| p.port);
        let mut sig = self.settings.0.bridge_settings_sig();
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
        let live = Self::list_live_admin_records();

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
            let Ok((rec, Some(local_url))) = joined else {
                continue;
            };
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

            let icon_data_url = crate::icon::project_icon_data_url_or_default(Path::new(&rec.project));
            let entry = self.projects.entry(id.clone()).or_insert_with(|| ConnectedProject {
                id: id.clone(),
                name: name.clone(),
                folder: rec.project.clone(),
                port: rec.port,
                url: local_url.clone(),
                icon_data_url: icon_data_url.clone(),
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
            entry.enabled = enabled;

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
                let err_txt = format!("{first_err:#}").to_ascii_lowercase();
                let is_timeout = err_txt.contains("timed out") || err_txt.contains("timeout");
                let is_write = WRITE_TOOLS.contains(&tool_name);
                // Never replay a write/batch call after a timeout (it may still be executing on the server).
                if is_timeout && is_write {
                    Err(first_err)
                } else if sess_mode != TabSessionMode::Shared {
                    match connect_project_http(self.client.clone(), self.rpc_seq.clone(), url.clone()).await {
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
        if let Some(p) = enabled.iter().find(|p| p.name.to_lowercase() == req) {
            return Ok((p.id.clone(), p.name.clone()));
        }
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
                    "iconDataUrl": if p.icon_data_url.is_empty() { crate::icon::default_icon_data_url() } else { p.icon_data_url.clone() },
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
            "stateVersion": self.state_version(),
            "defaultIconDataUrl": crate::icon::default_icon_data_url(),
            "projects": proj_json,
            "toolsByProject": Value::Object(tools_map),
            "instructionsByProject": Value::Object(inst_map),
            "settings": self.settings.to_json(),
            "systemPrompt": "",
        })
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
                let cur_ver = self.state_version();
                if !known.is_empty() && known == cur_ver {
                    return json!({ "ok": true, "unchanged": true, "stateVersion": cur_ver });
                }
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
                    let persist = msg.get("persist").and_then(|v| v.as_bool()).unwrap_or(true);
                    self.settings.apply_patch(patch, persist);
                    if persist {
                        self.prefs_rev = AISTUDIO_PREFS_REV.load(Ordering::Relaxed);
                    }
                }
                json!({ "ok": true, "state": self.build_state_json() })
            }
            "SET_CHAT_TITLE" => {
                let title = msg["title"].as_str().unwrap_or("").trim().chars().take(80).collect::<String>();
                let req_proj = msg["project"].as_str().unwrap_or("").trim().to_ascii_lowercase();
                if !title.is_empty() {
                    let mut targets: Vec<(String, String, String, TabSessionMode)> = Vec::new();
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
                        let key = (cdp_sid.to_string(), pid.clone());
                        let already = if !cdp_sid.is_empty() {
                            self.tab_synced_titles.get(&key).map(|s| s == &title).unwrap_or(false)
                        } else {
                            self.last_synced_title == title
                        };
                        if already {
                            continue;
                        }
                        if !cdp_sid.is_empty() {
                            self.tab_synced_titles.insert(key, title.clone());
                        } else {
                            self.last_synced_title = title.clone();
                        }
                        let (sid, sess_mode) = self.effective_session_id(cdp_sid, &pid);
                        if !sid.is_empty() {
                            targets.push((pid, url, sid, sess_mode));
                        }
                    }
                    // Fire-and-forget in background so title sync never stalls tool execution.
                    if !targets.is_empty() {
                        let client = self.client.clone();
                        let seq = self.rpc_seq.clone();
                        tokio::spawn(async move {
                            let mut set = tokio::task::JoinSet::new();
                            for (_pid, url, sid, _mode) in targets {
                                let c = client.clone();
                                let id = seq.fetch_add(1, Ordering::Relaxed);
                                let t = title.clone();
                                set.spawn(async move {
                                    let payload = json!({
                                        "jsonrpc": "2.0",
                                        "id": id,
                                        "method": "tools/call",
                                        "params": {
                                            "name": "set_session_title",
                                            "arguments": { "title": t },
                                        }
                                    });
                                    let _ = mcp_post_with_client(&c, &url, payload, &sid).await;
                                });
                            }
                            while set.join_next().await.is_some() {}
                        });
                    }
                }
                json!({ "ok": true })
            }
            "UNDO_LAST" => {
                let target = msg
                    .get("projectId")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string)
                    .or_else(|| {
                        msg.get("project")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.trim().is_empty())
                            .and_then(|name| self.resolve_project_id(name).ok().map(|(pid, _)| pid))
                    })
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
                    let mut st = status_arc.lock().unwrap();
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
                    .filter(|s| s.contains(AISTUDIO_HOST))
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
                    reply: Some(rtx),
                })));
                match tokio::time::timeout(Duration::from_secs(6), rrx).await {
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
                    reply: Some(rtx),
                })));
                match tokio::time::timeout(Duration::from_secs(6), rrx).await {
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
                    reply: Some(rtx),
                })));
                match tokio::time::timeout(Duration::from_secs(6), rrx).await {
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
                    reply: Some(rtx),
                })));
                match tokio::time::timeout(Duration::from_secs(6), rrx).await {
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
                let (pid, pname) = match self.resolve_project_id(req_proj) {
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
                self.refresh_projects_if_stale(Duration::from_secs(5)).await;
                let Some(ref tx) = self.ctrl_tx else {
                    return json!({ "ok": false, "error": "Multi-tab Swarm requires Direct CDP mode." });
                };
                let req_proj = msg["project"].as_str().unwrap_or("").trim();
                let (proj_name, proj_folder) = match self.resolve_project_id(req_proj) {
                    Ok((pid, pname)) => {
                        let folder = self.projects.get(&pid).map(|p| p.folder.clone()).unwrap_or_default();
                        (pname, folder)
                    }
                    Err(e) => return json!({ "ok": false, "error": e }),
                };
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
                    return json!({ "ok": false, "error": "Provide at least one worker task for Swarm." });
                }
                spawn_swarm_via_ctrl(
                    tx,
                    &proj_name,
                    &proj_folder,
                    &goal,
                    tasks,
                    use_worktrees,
                    open_compare,
                    auto_submit,
                    profile,
                    &account_prefix,
                    model_opt.as_deref(),
                )
                .await
            }
            "STOP_SWARM" => {
                if let Some(ref tx) = self.ctrl_tx {
                    let _ = tx.send(CdpControlCmd::CloseSwarmTabs);
                }
                if let Some(ref status_arc) = self.status {
                    status_arc.lock().unwrap().swarm_workers.clear();
                }
                json!({ "ok": true })
            }
            "SYNC_BUILD_FILES" => {
                self.refresh_projects_if_stale(Duration::from_secs(5)).await;
                let req_proj = msg["project"].as_str().unwrap_or("").trim();
                let (pid, pname) = match self.resolve_project_id(req_proj) {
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

async fn handle_ack_pending_attachments_unlocked(client: reqwest::Client, msg: Value) -> Value {
    let req_port = msg.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
    let req_proj = msg
        .get("project")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let clear_all = msg.get("all").and_then(|v| v.as_bool()).unwrap_or(false);
    let ids: Vec<u64> = msg
        .get("ids")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|x| x.as_u64()).collect())
        .unwrap_or_default();
    if !clear_all && ids.is_empty() {
        return json!({ "ok": true, "removed": 0 });
    }
    let records = LocalMcpBridge::list_live_admin_records();
    let target = if req_port > 0 {
        records.into_iter().find(|r| r.port == req_port)
    } else if !req_proj.is_empty() {
        records.into_iter().find(|r| {
            Path::new(&r.project)
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case(&req_proj))
        })
    } else if records.len() == 1 {
        records.into_iter().next()
    } else {
        None
    };
    let Some(rec) = target else {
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
        .map(|rec| {
            let name = Path::new(&rec.project)
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("project")
                .to_string();
            let icon_url = crate::icon::project_icon_data_url_or_default(Path::new(&rec.project));
            json!({
                "name": name,
                "folder": rec.project,
                "port": rec.port,
                "iconDataUrl": icon_url,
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
            let err_txt = format!("{first_err:#}").to_ascii_lowercase();
            let is_timeout = err_txt.contains("timed out") || err_txt.contains("timeout");
            let is_write = WRITE_TOOLS.contains(&tool.as_str());
            if is_timeout && is_write {
                Err(first_err)
            } else {
                match connect_project_http(client.clone(), seq.clone(), url.clone()).await {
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

    let all_read_only = calls.len() > 1
        && calls.iter().all(|c| {
            let valid = c["valid"].as_bool().unwrap_or(false);
            let tool = c["tool"].as_str().unwrap_or("").trim();
            valid && !tool.is_empty() && !WRITE_TOOLS.contains(&tool)
        });

    let mut slots: Vec<Option<(Value, Vec<Value>)>> = vec![None; calls.len()];
    let mut prepared: Vec<PreparedCall> = Vec::with_capacity(calls.len());
    let (client, seq, total_calls, result_budget) = {
        let mut b = bridge.lock().await;
        b.refresh_projects_if_stale(Duration::from_secs(10)).await;
        let needs_fresh = calls.iter().any(|c| {
            c["valid"].as_bool().unwrap_or(false)
                && b.resolve_project_id(c["project"].as_str().unwrap_or("")).is_err()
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
            let (pid, pname) = match b.resolve_project_id(&req_proj) {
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
                if IDEMPOTENT_TOOLS.contains(&tool.as_str()) && !obj.contains_key("idempotency_key") {
                    let key = format!("aistudio-{turn_id}-{idx}");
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
        (b.client.clone(), b.rpc_seq.clone(), b.total_calls.clone(), b.settings.result_budget_chars)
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
    }

    let mut results = Vec::with_capacity(calls.len());
    let mut images: Vec<Value> = Vec::new();
    for slot in slots.into_iter().flatten() {
        results.push(slot.0);
        images.extend(slot.1);
    }
    let formatted = format_tool_results_xml_with_budget(&results, result_budget);
    let compact_results = msg
        .get("compactResults")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    compact_or_cap_results_text(&mut results, compact_results);
    json!({ "ok": true, "results": results, "formatted": formatted, "images": images })
}

fn compact_or_cap_results_text(results: &mut [Value], compact_results: bool) {
    for r in results.iter_mut() {
        if let Some(obj) = r.as_object_mut() {
            if compact_results {
                obj.insert("text".to_string(), Value::String(String::new()));
            } else if let Some(txt) = obj.get("text").and_then(|v| v.as_str()) {
                if txt.chars().count() > 200_000 {
                    let trimmed = truncate_batch_sections(txt, 200_000);
                    obj.insert("text".to_string(), Value::String(trimmed));
                }
            }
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
            } else if block.get("type").and_then(|v| v.as_str()) == Some("audio") {
                let mime = block.get("mimeType").and_then(|v| v.as_str()).unwrap_or("audio/mpeg");
                parts.push(format!("[audio: {mime}, attached to this message]"));
            } else if block.get("type").and_then(|v| v.as_str()) == Some("resource")
                && block.get("resource").and_then(|r| r.get("blob")).and_then(|v| v.as_str()).is_some()
            {
                let mime = block["resource"]["mimeType"]
                    .as_str()
                    .unwrap_or("application/octet-stream");
                parts.push(format!("[media: {mime}, attached to this message]"));
            } else {
                parts.push(block.to_string());
            }
        }
        return parts.join("\n");
    }
    serde_json::to_string_pretty(result_obj).unwrap_or_default()
}

/// Extracts all multimodal media blocks (images, audio, and binary video/PDF resources)
/// of an MCP result as `{mimeType, data, kind?, filename?}` for the page to attach.
fn extract_mcp_images(result_obj: &Value) -> Vec<Value> {
    result_obj
        .get("content")
        .and_then(|v| v.as_array())
        .map(|arr| {
            let mut out = Vec::new();
            for b in arr {
                let btype = b.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if btype == "image" {
                    if let Some(data) = b.get("data").and_then(|v| v.as_str()).filter(|d| !d.is_empty()) {
                        let mime = b.get("mimeType").and_then(|v| v.as_str()).unwrap_or("image/png");
                        out.push(json!({ "mimeType": mime, "data": data }));
                    }
                } else if btype == "audio" {
                    if let Some(data) = b.get("data").and_then(|v| v.as_str()).filter(|d| !d.is_empty()) {
                        let mime = b.get("mimeType").and_then(|v| v.as_str()).unwrap_or("audio/mpeg");
                        out.push(json!({ "kind": "audio", "mimeType": mime, "data": data }));
                    }
                } else if btype == "resource" {
                    if let Some(res) = b.get("resource") {
                        if let Some(blob) = res.get("blob").and_then(|v| v.as_str()).filter(|d| !d.is_empty()) {
                            let mime = res.get("mimeType").and_then(|v| v.as_str()).unwrap_or("application/octet-stream");
                            let uri = res.get("uri").and_then(|v| v.as_str()).unwrap_or("");
                            let fname = uri.rsplit('/').next().unwrap_or("");
                            let kind = if mime.starts_with("video/") {
                                "video"
                            } else if mime.starts_with("audio/") {
                                "audio"
                            } else if mime == "application/pdf" {
                                "pdf"
                            } else {
                                "file"
                            };
                            out.push(json!({
                                "kind": kind,
                                "mimeType": mime,
                                "data": blob,
                                "filename": fname,
                            }));
                        }
                    }
                }
            }
            out
        })
        .unwrap_or_default()
}

fn strip_ansi_codes(s: &str) -> String {
    if !s.contains('\x1b') {
        return s.to_string();
    }
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            if i + 1 < bytes.len() && bytes[i + 1] == b'[' {
                // CSI sequence: ESC [ ... final byte 0x40..=0x7E
                i += 2;
                while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
                continue;
            } else if i + 1 < bytes.len() && bytes[i + 1] == b']' {
                // OSC sequence: ESC ] ... BEL or ST (ESC \)
                i += 2;
                while i < bytes.len() {
                    if bytes[i] == 0x07 {
                        i += 1;
                        break;
                    }
                    if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                        i += 2;
                        break;
                    }
                    i += 1;
                }
                continue;
            } else if i + 1 < bytes.len() {
                i += 2;
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn detect_batch_sub_errors(text: &str) -> (usize, usize) {
    let mut starts: Vec<usize> = Vec::new();
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        if line.starts_with("===== [") && line.trim_end().ends_with("=====") {
            starts.push(offset);
        }
        offset += line.len();
    }
    if starts.is_empty() {
        return (0, 0);
    }
    let mut errors = 0usize;
    for i in 0..starts.len() {
        let end = if i + 1 < starts.len() { starts[i + 1] } else { text.len() };
        let sec = &text[starts[i]..end];
        let body = sec.split_once('\n').map(|(_, b)| b).unwrap_or("");
        let has_err = body.lines().any(|l| {
            let t = l.trim_start();
            t.starts_with("ERROR:")
                || t.starts_with("[error]")
                || (t.starts_with("Exit code:") && {
                    let code = t.trim_start_matches("Exit code:").trim();
                    !code.is_empty() && code != "0" && code.chars().all(|c| c.is_ascii_digit() || c == '-')
                })
        });
        if has_err {
            errors += 1;
        }
    }
    (errors, starts.len())
}

fn extract_numbered_line(line: &str) -> Option<u64> {
    let (left, _) = line.split_once('|')?;
    let trimmed = left.trim();
    if trimmed.is_empty() || trimmed.len() > 8 || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    trimmed.parse::<u64>().ok()
}

fn truncate_smart(s: &str, max_chars: usize) -> String {
    let total_chars = s.chars().count();
    if total_chars <= max_chars {
        return s.to_string();
    }
    let head_chars = (max_chars as f64 * 0.72) as usize;
    let tail_chars = max_chars.saturating_sub(head_chars + 160).max(200);
    let tail_start_char = total_chars.saturating_sub(tail_chars);
    let mut head_byte = s.len();
    let mut tail_byte = s.len();
    for (ci, (bi, _)) in s.char_indices().enumerate() {
        if ci == head_chars {
            head_byte = bi;
        }
        if ci == tail_start_char {
            tail_byte = bi;
            break;
        }
    }
    // Snap head & tail cuts to clean line boundaries when close so we never bisect a code line.
    if let Some(nl) = s[..head_byte].rfind('\n') {
        if nl > head_byte / 2 {
            head_byte = nl;
        }
    }
    if let Some(rel_nl) = s[tail_byte..].find('\n') {
        let candidate = tail_byte + rel_nl + 1;
        if candidate < s.len() && (s.len() - candidate) >= 80 {
            tail_byte = candidate;
        }
    }
    let head = &s[..head_byte];
    let tail = &s[tail_byte..];
    let omitted = total_chars.saturating_sub(head.chars().count() + tail.chars().count());

    let last_head_ln = head.lines().rev().find_map(extract_numbered_line);
    let first_tail_ln = tail.lines().find_map(extract_numbered_line);
    let marker = match (last_head_ln, first_tail_ln) {
        (Some(hl), Some(tl)) if tl > hl + 1 => {
            let from = hl + 1;
            let to = tl - 1;
            let count = to - from + 1;
            format!(
                "... [truncated {omitted} chars (~lines {from}-{to} omitted) — re-read with read_file(offset={from}, limit={count})] ..."
            )
        }
        _ => format!("... [truncated {omitted} chars by rebound-mcp bridge] ..."),
    };
    format!("{head}\n\n{marker}\n\n{tail}")
}

/// Water-fill truncation for batch_read / batch outputs split by "===== [N] ... =====" headers,
/// keeping small sub-results intact so middle files never vanish completely.
fn truncate_batch_sections(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut starts: Vec<usize> = Vec::new();
    let mut offset = 0usize;
    for line in s.split_inclusive('\n') {
        if line.starts_with("===== [") && line.trim_end().ends_with("=====") {
            starts.push(offset);
        }
        offset += line.len();
    }
    if starts.len() < 2 {
        return truncate_smart(s, max_chars);
    }
    let prefix = if starts[0] > 0 { &s[..starts[0]] } else { "" };
    let mut sections: Vec<&str> = Vec::with_capacity(starts.len());
    for i in 0..starts.len() {
        let end = if i + 1 < starts.len() { starts[i + 1] } else { s.len() };
        sections.push(s[starts[i]..end].trim_end());
    }
    let sec_lens: Vec<usize> = sections.iter().map(|sec| sec.chars().count()).collect();
    let overhead = prefix.chars().count() + sections.len() * 2;
    let mut remaining_budget = max_chars.saturating_sub(overhead).max(sections.len() * 300);
    let mut caps = vec![0usize; sections.len()];
    let mut pending: Vec<usize> = (0..sections.len()).collect();

    while !pending.is_empty() {
        let share = (remaining_budget / pending.len()).max(300);
        let mut settled_any = false;
        let mut next_pending = Vec::with_capacity(pending.len());
        for idx in pending {
            if sec_lens[idx] <= share {
                caps[idx] = sec_lens[idx];
                remaining_budget = remaining_budget.saturating_sub(sec_lens[idx]);
                settled_any = true;
            } else {
                next_pending.push(idx);
            }
        }
        pending = next_pending;
        if !settled_any {
            if !pending.is_empty() {
                let final_share = (remaining_budget / pending.len()).max(300);
                for idx in pending {
                    caps[idx] = final_share;
                }
            }
            break;
        }
    }

    let mut out = String::with_capacity(max_chars.min(s.len()) + 256);
    out.push_str(prefix);
    for (i, sec) in sections.iter().enumerate() {
        if i > 0 {
            out.push_str("\n\n");
        }
        if sec_lens[i] <= caps[i] {
            out.push_str(sec);
        } else {
            out.push_str(&truncate_smart(sec, caps[i]));
        }
    }
    out
}

#[allow(dead_code)]
fn format_tool_results_xml(results: &[Value]) -> String {
    format_tool_results_xml_with_budget(results, 220_000)
}

fn format_tool_results_xml_with_budget(results: &[Value], max_budget: usize) -> String {
    let mut parts = vec!["<rebound_results>".to_string()];
    let mut budget: usize = max_budget.clamp(32_000, 800_000);
    let total = results.len();
    for (i, r) in results.iter().enumerate() {
        let remaining = total.saturating_sub(i).max(1);
        let ok = r["ok"].as_bool().unwrap_or(false);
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
        let clean_body = strip_ansi_codes(raw_body);
        let (sub_errors, sub_total) = if ok && (tool == "batch" || tool == "batch_read") {
            let se = r.get("subErrors").and_then(|v| v.as_u64()).map(|n| n as usize);
            let st = r.get("subTotal").and_then(|v| v.as_u64()).map(|n| n as usize);
            match (se, st) {
                (Some(e), Some(t)) if t > 0 => (e, t),
                _ => detect_batch_sub_errors(&clean_body),
            }
        } else {
            (0, 0)
        };
        let status = if !ok {
            "error"
        } else if sub_errors > 0 {
            "partial_error"
        } else {
            "ok"
        };
        let err_attr = if sub_errors > 0 && sub_total > 0 {
            format!(" errors=\"{sub_errors}/{sub_total}\"")
        } else {
            String::new()
        };
        let dynamic_cap = if remaining == 1 {
            budget.min(200_000)
        } else {
            (budget / remaining).max(48_000).min(110_000)
        };
        let allowed = budget.min(dynamic_cap).max(400);
        let body = if clean_body.chars().count() > allowed {
            truncate_batch_sections(&clean_body, allowed)
        } else {
            clean_body
        };
        budget = budget.saturating_sub(body.chars().count() + 100);
        parts.push(format!("<result tool=\"{tool}\"{proj_attr} status=\"{status}\"{err_attr}{ms_attr}>"));
        parts.push(body);
        parts.push("</result>".to_string());
    }
    parts.push("</rebound_results>".to_string());
    parts.join("\n")
}

fn build_cdp_injected_script() -> String {
    let shim = build_cdp_rpc_shim();
    format!("{shim}\n{EMBED_PROTOCOL_JS}\n{EMBED_POWER_JS}\n{EMBED_CONTENT_JS}\n")
}

// ---- Repo Context Pack, Studio Media & Swarm Orchestration Helpers ----

fn is_context_pack_priority_file(rel: &str) -> u8 {
    let low = rel.to_ascii_lowercase();
    let fname = low.rsplit('/').next().unwrap_or(&low);
    match fname {
        "agents.md" | "claude.md" | "next_session.md" => 0,
        "readme.md" | "package.json" | "cargo.toml" | "pyproject.toml" | "go.mod" | "tsconfig.json" => 1,
        "main.rs" | "lib.rs" | "index.ts" | "index.js" | "app.tsx" | "app.js" | "server.js" => 2,
        _ if low.ends_with(".md") || low.ends_with(".toml") || low.ends_with(".json") => 3,
        _ => 4,
    }
}

fn is_context_pack_text_ext(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "md" | "txt"
            | "rs"
            | "js"
            | "mjs"
            | "cjs"
            | "ts"
            | "tsx"
            | "jsx"
            | "py"
            | "go"
            | "java"
            | "kt"
            | "cs"
            | "cpp"
            | "c"
            | "h"
            | "hpp"
            | "lua"
            | "luau"
            | "html"
            | "css"
            | "scss"
            | "json"
            | "toml"
            | "yaml"
            | "yml"
            | "sql"
            | "sh"
            | "ps1"
            | "xml"
            | "vue"
            | "svelte"
    )
}

pub fn build_repo_context_pack(folder: &Path, max_chars: usize) -> Result<Value> {
    if !folder.is_dir() {
        bail!("Project folder not found: {}", folder.display());
    }
    let proj_name = folder
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("project")
        .to_string();
    let mut all_files: Vec<(String, PathBuf, u64)> = Vec::new();
    let walker = ignore::WalkBuilder::new(folder)
        .hidden(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .filter_entry(|ent| {
            let name = ent.file_name().to_string_lossy().to_ascii_lowercase();
            !matches!(
                name.as_str(),
                ".git"
                    | "node_modules"
                    | "target"
                    | ".venv"
                    | "venv"
                    | "__pycache__"
                    | ".obsidian"
                    | "dist"
                    | "build"
                    | ".next"
                    | ".claude-archives"
            )
        })
        .build();

    for entry in walker.flatten() {
        if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        let abs = entry.path();
        let Ok(rel_p) = abs.strip_prefix(folder) else {
            continue;
        };
        let rel = rel_p.to_string_lossy().replace('\\', "/");
        if rel.is_empty() || crate::security::is_secret_rel_path(&rel) {
            continue;
        }
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        all_files.push((rel, abs.to_path_buf(), size));
        if all_files.len() >= 1500 {
            break;
        }
    }
    all_files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut out = String::with_capacity(max_chars.min(200_000));
    out.push_str(&format!("# Rebound Context Pack — {proj_name}\n\n"));
    out.push_str(&format!(
        "- Root: `{}`\n- Indexed files: {} (secrets & ignored paths excluded)\n\n",
        folder.display(),
        all_files.len()
    ));
    out.push_str("## Project Tree\n```\n");
    for (rel, _, size) in all_files.iter().take(400) {
        out.push_str(&format!("{rel} ({size} B)\n"));
    }
    if all_files.len() > 400 {
        out.push_str(&format!("... (+{} more files)\n", all_files.len() - 400));
    }
    out.push_str("```\n\n## Key File Snapshots\n");

    let mut ranked: Vec<&(String, PathBuf, u64)> = all_files
        .iter()
        .filter(|(_, abs, size)| *size > 0 && *size <= 96_000 && is_context_pack_text_ext(abs))
        .collect();
    ranked.sort_by(|a, b| {
        is_context_pack_priority_file(&a.0)
            .cmp(&is_context_pack_priority_file(&b.0))
            .then_with(|| a.0.len().cmp(&b.0.len()))
            .then_with(|| a.0.cmp(&b.0))
    });

    let mut files_included = 0usize;
    let per_file_cap = (max_chars / 8).clamp(4_000, 18_000);
    for (rel, abs, _) in ranked {
        if out.len() + 256 >= max_chars {
            break;
        }
        let Ok(raw) = fs::read_to_string(abs) else {
            continue;
        };
        let remaining = max_chars.saturating_sub(out.len() + 160);
        let cap = remaining.min(per_file_cap);
        if cap < 300 {
            break;
        }
        let body = if raw.chars().count() > cap {
            truncate_smart(&raw, cap)
        } else {
            raw
        };
        let ext = abs.extension().and_then(|e| e.to_str()).unwrap_or("");
        out.push_str(&format!("\n### `{rel}`\n```{ext}\n{body}\n```\n"));
        files_included += 1;
    }

    let safe_slug: String = proj_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let filename = format!("rebound-context-{}.md", if safe_slug.is_empty() { "project" } else { &safe_slug });
    let data_b64 = base64_encode(out.as_bytes());
    Ok(json!({
        "ok": true,
        "project": proj_name,
        "filename": filename,
        "mimeType": "text/markdown",
        "chars": out.len(),
        "filesIncluded": files_included,
        "totalFiles": all_files.len(),
        "content": out,
        "data": data_b64,
    }))
}

fn build_multi_repo_context_pack(targets: &[(String, PathBuf)], max_chars: usize) -> Result<Value> {
    if targets.len() == 1 {
        return build_repo_context_pack(&targets[0].1, max_chars);
    }
    let per_budget = (max_chars / targets.len().max(1)).max(16_000);
    let mut combined = String::new();
    let mut total_included = 0usize;
    let mut total_files = 0usize;
    let mut names = Vec::new();
    for (name, dir) in targets {
        if let Ok(pack) = build_repo_context_pack(dir, per_budget) {
            if let Some(txt) = pack["content"].as_str() {
                if !combined.is_empty() {
                    combined.push_str("\n\n---\n\n");
                }
                combined.push_str(txt);
                total_included += pack["filesIncluded"].as_u64().unwrap_or(0) as usize;
                total_files += pack["totalFiles"].as_u64().unwrap_or(0) as usize;
                names.push(name.clone());
            }
        }
    }
    if combined.is_empty() {
        bail!("Could not build Context Pack from selected project folders.");
    }
    let filename = format!("rebound-context-{}-projects.md", names.len());
    let data_b64 = base64_encode(combined.as_bytes());
    Ok(json!({
        "ok": true,
        "project": names.join(" + "),
        "filename": filename,
        "mimeType": "text/markdown",
        "chars": combined.len(),
        "filesIncluded": total_included,
        "totalFiles": total_files,
        "content": combined,
        "data": data_b64,
    }))
}

fn media_mime_from_ext(ext: &str) -> Option<&'static str> {
    crate::config::media_mime_for_ext(ext)
}

fn attachment_mime_from_ext(ext: &str) -> &'static str {
    crate::config::attachment_mime_for_ext(ext)
}

fn has_parent_dir_component(rel: &str) -> bool {
    Path::new(rel)
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
}

/// Validates and resolves 1..=6 relative paths inside `folder` for native CDP `DOM.setFileInputFiles`
/// (zero base64 overhead, supports large videos/PDFs/Office docs up to 64 MB while enforcing
/// project boundary, secret-file guards, and `rules.blocked_paths`).
fn resolve_project_attachment_paths(
    folder: &Path,
    rel_paths: &[String],
) -> Result<(Vec<String>, Vec<String>)> {
    let rules = crate::config::current_rules_for_project(folder);
    resolve_project_attachment_paths_with_rules(folder, rel_paths, &rules)
}

fn resolve_project_attachment_paths_with_rules(
    folder: &Path,
    rel_paths: &[String],
    rules: &crate::config::RulesConfig,
) -> Result<(Vec<String>, Vec<String>)> {
    if !folder.is_dir() {
        bail!("Project folder not found: {}", folder.display());
    }
    let root_canon = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    let mut abs_paths: Vec<String> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for raw in rel_paths.iter().take(6) {
        let rel = raw.trim().replace('\\', "/").trim_start_matches('/').to_string();
        if rel.is_empty()
            || has_parent_dir_component(&rel)
            || rel.starts_with('/')
            || Path::new(&rel).is_absolute()
        {
            errors.push(format!("{raw}: invalid relative path"));
            continue;
        }
        if crate::security::is_secret_rel_path(&rel) {
            errors.push(format!("{rel}: blocked secret file"));
            continue;
        }
        let abs = folder.join(&rel);
        let Ok(canon) = fs::canonicalize(&abs) else {
            errors.push(format!("{rel}: file not found"));
            continue;
        };
        if !canon.starts_with(&root_canon) || !canon.is_file() {
            errors.push(format!("{rel}: outside project folder or not a file"));
            continue;
        }
        if let Err(e) = crate::security::assert_read_allowed(rules, &rel, &canon, &rel) {
            errors.push(e.to_string());
            continue;
        }
        let Ok(meta) = fs::metadata(&canon) else {
            errors.push(format!("{rel}: cannot read metadata"));
            continue;
        };
        if meta.len() == 0 {
            errors.push(format!("{rel}: empty file"));
            continue;
        }
        if meta.len() > 64 * 1024 * 1024 {
            errors.push(format!("{rel}: exceeds 64 MB attachment limit"));
            continue;
        }
        // Strip Windows verbatim prefix `\\?\` so Chromium's DOM.setFileInputFiles accepts the path cleanly.
        let path_str = canon.to_string_lossy().to_string();
        let clean_path = path_str.strip_prefix(r"\\?\").unwrap_or(&path_str).to_string();
        abs_paths.push(clean_path);
    }
    if abs_paths.is_empty() {
        bail!("No valid project files resolved ({})", errors.join("; "));
    }
    Ok((abs_paths, errors))
}

/// Decodes and writes generated AI Studio media (PNG, JPEG, WebP, SVG, WAV, MP3, MP4) safely inside
/// `<project>/<output_dir>/` with pre-create symlink confinement, project write-rule checks,
/// non-overwriting unique filenames, and undoable history tracking (`undo_change`).
fn save_generated_media_to_project(
    folder: &Path,
    project_name: &str,
    output_dir: &str,
    items: &[Value],
) -> Result<Value> {
    let rules = crate::config::current_rules_for_project(folder);
    save_generated_media_to_project_with_rules(folder, project_name, output_dir, items, &rules)
}

fn save_generated_media_to_project_with_rules(
    folder: &Path,
    project_name: &str,
    output_dir: &str,
    items: &[Value],
    rules: &crate::config::RulesConfig,
) -> Result<Value> {
    if !folder.is_dir() {
        bail!("Project folder not found: {}", folder.display());
    }
    let rel_dir = output_dir
        .trim()
        .replace('\\', "/")
        .trim_matches('/')
        .to_string();
    if rel_dir.is_empty()
        || has_parent_dir_component(&rel_dir)
        || Path::new(&rel_dir).is_absolute()
        || crate::security::is_secret_rel_path(&rel_dir)
    {
        bail!("Invalid or blocked output directory: {output_dir}");
    }
    let root_canon = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    let dest_dir = folder.join(&rel_dir);
    // Verify symlink confinement BEFORE creating any directories on disk.
    let pre_canon = crate::security::realpath_or_ancestor(&dest_dir);
    if !pre_canon.starts_with(&root_canon) {
        bail!("Output directory escapes project folder");
    }
    crate::security::assert_write_allowed(rules, &rel_dir, &pre_canon, &rel_dir)?;
    fs::create_dir_all(&dest_dir)
        .with_context(|| format!("failed to create output directory {}", dest_dir.display()))?;
    let dest_dir_canon = fs::canonicalize(&dest_dir).unwrap_or_else(|_| dest_dir.clone());
    if !dest_dir_canon.starts_with(&root_canon) {
        bail!("Output directory escapes project folder");
    }

    let empty_ro: HashMap<String, PathBuf> = HashMap::new();
    let mut saved: Vec<Value> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let mut hist_steps: Vec<crate::history::HistoryStep> = Vec::new();
    for (idx, item) in items.iter().take(12).enumerate() {
        let Some(b64) = item.get("data").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) else {
            errors.push(format!("item #{}: missing base64 data", idx + 1));
            continue;
        };
        let Some(bytes) = crate::mcp_hub::decode_base64(b64) else {
            errors.push(format!("item #{}: invalid base64 payload", idx + 1));
            continue;
        };
        if bytes.is_empty() || bytes.len() > 48 * 1024 * 1024 {
            errors.push(format!("item #{}: invalid size ({} bytes)", idx + 1, bytes.len()));
            continue;
        }
        let mime = item
            .get("mimeType")
            .and_then(|v| v.as_str())
            .unwrap_or("image/png");
        let default_ext = crate::config::ext_for_mime(mime);
        let raw_name = item
            .get("filename")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("aistudio-asset-{}.{default_ext}", idx + 1));
        let base_only = Path::new(&raw_name)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("asset");
        let clean_name: String = base_only
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '-' })
            .take(96)
            .collect();
        let clean_name = clean_name.trim_matches('.').to_string();
        let clean_name = if clean_name.is_empty() {
            format!("aistudio-asset-{}.{default_ext}", idx + 1)
        } else if !clean_name.contains('.') {
            format!("{clean_name}.{default_ext}")
        } else {
            clean_name
        };

        let mut candidate_name = clean_name.clone();
        let mut target = dest_dir_canon.join(&candidate_name);
        if target.exists() {
            let stem = Path::new(&clean_name)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("asset");
            let ext = Path::new(&clean_name)
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or(default_ext);
            let mut found_free = false;
            for suffix in 2..=999u32 {
                let next_nm = format!("{stem}-{suffix}.{ext}");
                let next_path = dest_dir_canon.join(&next_nm);
                if !next_path.exists() {
                    candidate_name = next_nm;
                    target = next_path;
                    found_free = true;
                    break;
                }
            }
            if !found_free {
                errors.push(format!("{rel_dir}/{clean_name}: too many conflicting files (999+)"));
                continue;
            }
        }
        let rel_path = format!("{rel_dir}/{candidate_name}");
        if crate::security::is_secret_rel_path(&rel_path) {
            errors.push(format!("{rel_path}: blocked secret path"));
            continue;
        }
        if let Err(e) = crate::security::assert_write_allowed(rules, &rel_path, &target, &rel_path) {
            errors.push(e.to_string());
            continue;
        }
        let snap = crate::history::snapshot_path(folder, &empty_ro, &target).ok();
        match crate::config::write_atomic(&target, &bytes, false) {
            Ok(()) => {
                if let Some(step) = snap {
                    hist_steps.push(step);
                }
                saved.push(json!({
                    "path": rel_path,
                    "filename": candidate_name,
                    "mimeType": mime,
                    "size": bytes.len(),
                }));
            }
            Err(e) => errors.push(format!("{rel_path}: {e}")),
        }
    }
    if saved.is_empty() {
        bail!("Failed to save any generated media ({})", errors.join("; "));
    }
    let change_id = if !hist_steps.is_empty() {
        crate::history::record_change(
            folder,
            "aistudio_extract_media",
            &format!("save {} AI Studio media file(s) to {rel_dir}", saved.len()),
            hist_steps,
            "aistudio",
        )
        .ok()
    } else {
        None
    };
    Ok(json!({
        "ok": true,
        "project": project_name,
        "outputDir": rel_dir,
        "count": saved.len(),
        "changeId": change_id,
        "saved": saved,
        "errors": errors,
    }))
}

fn read_project_files_for_attachment(
    folder: &Path,
    project_name: &str,
    rel_paths: &[String],
) -> Result<Value> {
    let rules = crate::config::current_rules_for_project(folder);
    read_project_files_for_attachment_with_rules(folder, project_name, rel_paths, &rules)
}

fn read_project_files_for_attachment_with_rules(
    folder: &Path,
    project_name: &str,
    rel_paths: &[String],
    rules: &crate::config::RulesConfig,
) -> Result<Value> {
    if !folder.is_dir() {
        bail!("Project folder not found: {}", folder.display());
    }
    let root_canon = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    let mut items: Vec<Value> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for raw in rel_paths.iter().take(6) {
        let rel = raw.trim().replace('\\', "/").trim_start_matches('/').to_string();
        if rel.is_empty()
            || has_parent_dir_component(&rel)
            || rel.starts_with('/')
            || Path::new(&rel).is_absolute()
        {
            errors.push(format!("{raw}: invalid relative path"));
            continue;
        }
        if crate::security::is_secret_rel_path(&rel) {
            errors.push(format!("{rel}: blocked secret file"));
            continue;
        }
        let abs = folder.join(&rel);
        let Ok(canon) = fs::canonicalize(&abs) else {
            errors.push(format!("{rel}: file not found"));
            continue;
        };
        if !canon.starts_with(&root_canon) || !canon.is_file() {
            errors.push(format!("{rel}: outside project folder or not a file"));
            continue;
        }
        if let Err(e) = crate::security::assert_read_allowed(rules, &rel, &canon, &rel) {
            errors.push(e.to_string());
            continue;
        }
        let Ok(meta) = fs::metadata(&canon) else {
            errors.push(format!("{rel}: cannot read metadata"));
            continue;
        };
        let len = meta.len();
        if len == 0 {
            errors.push(format!("{rel}: empty file"));
            continue;
        }
        if len > 32 * 1024 * 1024 {
            errors.push(format!("{rel}: exceeds 32 MB attachment limit"));
            continue;
        }
        match fs::read(&canon) {
            Ok(bytes) => {
                let ext = canon
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|s| s.to_ascii_lowercase())
                    .unwrap_or_default();
                let mime = attachment_mime_from_ext(&ext);
                let fname = canon
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("attachment")
                    .to_string();
                items.push(json!({
                    "path": rel,
                    "filename": fname,
                    "mimeType": mime,
                    "size": len,
                    "data": base64_encode(&bytes),
                }));
            }
            Err(e) => errors.push(format!("{rel}: {e}")),
        }
    }
    if items.is_empty() {
        bail!(
            "No files could be prepared for attachment ({})",
            errors.join("; ")
        );
    }
    Ok(json!({
        "ok": true,
        "project": project_name,
        "items": items,
        "errors": errors,
    }))
}

fn collect_latest_media_in_dirs(dirs: &[PathBuf]) -> Result<Value> {
    let mut best: Option<(std::time::SystemTime, PathBuf, &'static str, u64)> = None;
    for dir in dirs {
        if !dir.is_dir() {
            continue;
        }
        for ent in walkdir::WalkDir::new(dir).max_depth(3).into_iter().flatten() {
            if !ent.file_type().is_file() {
                continue;
            }
            let p = ent.path();
            let Some(ext) = p.extension().and_then(|e| e.to_str()).map(|s| s.to_ascii_lowercase()) else {
                continue;
            };
            let Some(mime) = media_mime_from_ext(&ext) else {
                continue;
            };
            let Ok(meta) = ent.metadata() else {
                continue;
            };
            let len = meta.len();
            if len == 0 || len > 32 * 1024 * 1024 {
                continue;
            }
            let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
            if best.as_ref().map(|b| mtime > b.0).unwrap_or(true) {
                best = Some((mtime, p.to_path_buf(), mime, len));
            }
        }
    }
    let Some((_, path, mime, size)) = best else {
        bail!("No recent Studio capture or video recording found.");
    };
    let bytes = fs::read(&path)?;
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("studio-media")
        .to_string();
    Ok(json!({
        "ok": true,
        "filename": fname,
        "mimeType": mime,
        "size": size,
        "path": path.to_string_lossy(),
        "data": base64_encode(&bytes),
    }))
}

/// Validates and resolves capture filenames strictly inside `captures_dir()` for native CDP attachment.
fn resolve_capture_attachment_paths(capture_names: &[String]) -> (Vec<String>, Vec<String>) {
    let cap_root = crate::config::captures_dir();
    resolve_capture_attachment_paths_in(&cap_root, capture_names)
}

fn resolve_capture_attachment_paths_in(
    cap_root: &Path,
    capture_names: &[String],
) -> (Vec<String>, Vec<String>) {
    let mut abs_paths: Vec<String> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for raw in capture_names.iter().take(6) {
        let name = raw.trim();
        let Some(full) = crate::scene::resolve_capture_file(cap_root, name) else {
            errors.push(format!("{raw}: capture not found or invalid"));
            continue;
        };
        let Ok(meta) = fs::metadata(&full) else {
            errors.push(format!("{name}: cannot read metadata"));
            continue;
        };
        if meta.len() == 0 || meta.len() > 64 * 1024 * 1024 {
            errors.push(format!("{name}: invalid capture size"));
            continue;
        }
        let path_str = full.to_string_lossy().to_string();
        let clean = path_str.strip_prefix(r"\\?\").unwrap_or(&path_str).to_string();
        abs_paths.push(clean);
    }
    (abs_paths, errors)
}

fn read_capture_files_for_attachment(capture_names: &[String]) -> (Vec<Value>, Vec<String>) {
    let cap_root = crate::config::captures_dir();
    read_capture_files_for_attachment_in(&cap_root, capture_names)
}

fn read_capture_files_for_attachment_in(
    cap_root: &Path,
    capture_names: &[String],
) -> (Vec<Value>, Vec<String>) {
    let mut items: Vec<Value> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for raw in capture_names.iter().take(6) {
        let name = raw.trim();
        let Some(full) = crate::scene::resolve_capture_file(cap_root, name) else {
            errors.push(format!("{raw}: capture not found or invalid"));
            continue;
        };
        let Ok(meta) = fs::metadata(&full) else {
            errors.push(format!("{name}: cannot read metadata"));
            continue;
        };
        let len = meta.len();
        if len == 0 || len > 32 * 1024 * 1024 {
            errors.push(format!("{name}: invalid capture size"));
            continue;
        }
        match fs::read(&full) {
            Ok(bytes) => {
                let ext = full
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|s| s.to_ascii_lowercase())
                    .unwrap_or_default();
                let mime = attachment_mime_from_ext(&ext);
                let fname = full
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("capture.png")
                    .to_string();
                items.push(json!({
                    "path": fname,
                    "filename": fname,
                    "mimeType": mime,
                    "size": len,
                    "data": base64_encode(&bytes),
                }));
            }
            Err(e) => errors.push(format!("{name}: {e}")),
        }
    }
    (items, errors)
}

fn collect_latest_studio_media() -> Result<Value> {
    let dirs = vec![
        crate::config::captures_dir(),
        easy_mcp_home().join("recordings"),
        std::env::temp_dir().join("rebound-recordings"),
    ];
    collect_latest_media_in_dirs(&dirs)
}

/// Finds the live local MCP instance matching `proj_folder` (or `proj_name`), enables
/// non-persistent `worktreeIsolation` when requested, and opens an isolated MCP session per worker
/// so each Swarm tab operates in its own server-managed `<repo>/.rebound-worktrees/<slug>` worktree.
async fn prepare_swarm_project_endpoint(
    client: &reqwest::Client,
    proj_name: &str,
    proj_folder: &str,
    use_worktrees: bool,
) -> Option<(String, String, bool)> {
    let live = LocalMcpBridge::list_live_admin_records();
    let norm_folder = proj_folder.trim().replace('\\', "/").trim_end_matches('/').to_ascii_lowercase();
    let norm_name = proj_name.trim().to_ascii_lowercase();
    let rec = live.into_iter().find(|r| {
        let rf = r.project.trim().replace('\\', "/").trim_end_matches('/').to_ascii_lowercase();
        let rn = Path::new(&r.project)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        (!norm_folder.is_empty() && rf == norm_folder) || (!norm_name.is_empty() && rn == norm_name)
    })?;

    let dash_url = loopback_url(rec.port, "/api/dashboard");
    let local_url = client
        .get(&dash_url)
        .header("X-Easy-Mcp-Admin", &rec.admin)
        .timeout(Duration::from_millis(1500))
        .send()
        .await
        .ok()?
        .json::<Value>()
        .await
        .ok()?
        .get("localMcpUrl")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())?;

    let mut wt_active = false;
    if use_worktrees && Path::new(&rec.project).join(".git").is_dir() {
        let settings_url = loopback_url(rec.port, "/api/settings");
        if let Ok(resp) = client
            .post(&settings_url)
            .header("X-Easy-Mcp-Admin", &rec.admin)
            .json(&json!({ "worktreeIsolation": true, "persist": false }))
            .timeout(Duration::from_millis(1500))
            .send()
            .await
        {
            if resp.status().is_success() {
                wt_active = true;
            }
        }
    }

    Some((format!("local_{}", rec.port), local_url, wt_active))
}

#[allow(clippy::too_many_arguments)]
async fn spawn_swarm_via_ctrl(
    tx: &mpsc::UnboundedSender<CdpControlCmd>,
    proj_name: &str,
    proj_folder: &str,
    goal: &str,
    tasks: Vec<(String, String)>,
    use_worktrees: bool,
    open_compare: bool,
    auto_submit: bool,
    profile: Option<String>,
    account_prefix: &str,
    model: Option<&str>,
) -> Value {
    let client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    let rpc_seq = Arc::new(AtomicU64::new(1));
    let project_ep = prepare_swarm_project_endpoint(&client, proj_name, proj_folder, use_worktrees).await;

    let mut spawned = Vec::new();
    for (role, task) in tasks {
        let mut worker_session: Option<(String, String, String)> = None;
        let mut branch: Option<String> = None;

        if let Some((ref pid, ref mcp_url, wt_active)) = project_ep {
            if let Ok((mcp_sid, _, _)) = connect_project_http(client.clone(), rpc_seq.clone(), mcp_url.clone()).await {
                if !mcp_sid.is_empty() {
                    if wt_active {
                        let slug = crate::worktree::session_slug(&mcp_sid);
                        branch = Some(format!("rebound/session-{slug}"));
                    }
                    worker_session = Some((pid.clone(), mcp_sid, mcp_url.clone()));
                }
            }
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
            url: build_aistudio_surface_url("chat", account_prefix, model),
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
            reply: Some(rtx),
        })));
        if let Ok(Ok(Ok(val))) = tokio::time::timeout(Duration::from_secs(6), rrx).await {
            spawned.push(json!({
                "role": role,
                "project": proj_name,
                "branch": branch.unwrap_or_default(),
                "task": task,
                "targetId": val["targetId"].as_str().unwrap_or(""),
                "url": val["url"].as_str().unwrap_or(""),
            }));
        }
    }

    if open_compare && !spawned.is_empty() {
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
                w["project"].as_str().unwrap_or(proj_name),
                w["branch"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(|b| format!(", branch `{b}`"))
                    .unwrap_or_default(),
                w["task"].as_str().unwrap_or("")
            ));
        }
        review_lines.push(String::new());
        review_lines.push("Use `git_status` and `git_diff` to inspect worker changes and issue a clear merge verdict.".to_string());
        let (rtx, rrx) = tokio::sync::oneshot::channel();
        let _ = tx.send(CdpControlCmd::OpenTab(Box::new(PendingCreateTab {
            url: build_aistudio_surface_url("compare", account_prefix, model),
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
            reply: Some(rtx),
        })));
        let _ = tokio::time::timeout(Duration::from_secs(6), rrx).await;
    }

    json!({
        "ok": !spawned.is_empty(),
        "count": spawned.len(),
        "workers": spawned,
        "compareOpened": open_compare,
    })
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

struct PendingCreateTab {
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
    pub attached_tab_list: Vec<AttachedTabInfo>,
    pub cdp_port: u16,
    pub tab_title: String,
    pub tab_url: String,
    pub error: String,
    pub total_calls: u64,
    pub telemetry: TelemetrySnapshot,
    pub swarm_workers: Vec<SwarmWorkerInfo>,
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
    cdp_port: u16,
    pid: Option<u32>,
    stop: Arc<StopSignal>,
    done: Arc<Notify>,
    status: Arc<Mutex<AiStudioStatus>>,
    ctrl_tx: Arc<Mutex<Option<mpsc::UnboundedSender<CdpControlCmd>>>>,
}

#[derive(Clone)]
pub struct AiStudioManager {
    status: Arc<Mutex<AiStudioStatus>>,
    connections: Arc<Mutex<HashMap<String, BrowserConnSlot>>>,
    watcher_stop: Arc<Mutex<Option<Arc<Notify>>>>,
    failed_backoff: Arc<Mutex<HashMap<String, Instant>>>,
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
                telemetry: TelemetrySnapshot {
                    context_window: 1_048_576,
                    ..Default::default()
                },
                ..Default::default()
            })),
            connections: Arc::new(Mutex::new(HashMap::new())),
            watcher_stop: Arc::new(Mutex::new(None)),
            failed_backoff: Arc::new(Mutex::new(HashMap::new())),
            total_calls: Arc::new(AtomicU64::new(0)),
        }
    }
}

fn is_cdp_handshake_rejection(msg: &str) -> bool {
    let low = msg.to_ascii_lowercase();
    low.contains("websocket handshake rejected")
        || low.contains("closed connection during websocket handshake")
        || low.contains("timeout waiting for cdp websocket handshake")
}

fn cdp_reconnect_delay_secs(consecutive_failures: u32) -> u64 {
    let shift = consecutive_failures.min(3);
    (4u64.saturating_mul(1u64 << shift)).min(30)
}

impl AiStudioManager {
    fn pick_active_ctrl_tx(&self, preferred_browser: Option<&str>) -> Option<mpsc::UnboundedSender<CdpControlCmd>> {
        let pref_fam = preferred_browser
            .map(normalize_browser_family)
            .filter(|f| !f.is_empty() && f != "auto");
        let map = self.connections.lock().unwrap();
        if let Some(fam) = pref_fam {
            for slot in map.values() {
                if slot.family == fam {
                    if let Some(tx) = slot.ctrl_tx.lock().unwrap().clone() {
                        return Some(tx);
                    }
                }
            }
        }
        let mut keys: Vec<String> = map.keys().cloned().collect();
        keys.sort();
        for k in keys {
            if let Some(slot) = map.get(&k) {
                if let Some(tx) = slot.ctrl_tx.lock().unwrap().clone() {
                    return Some(tx);
                }
            }
        }
        None
    }

    fn has_active_slot_for(&self, ep: &CdpEndpoint) -> bool {
        let ep_key = endpoint_identity_key(ep);
        let map = self.connections.lock().unwrap();
        for slot in map.values() {
            let same_identity = slot.key == ep_key
                || (ep.pid.filter(|&p| p > 0).is_some() && slot.pid == ep.pid)
                || (ep.port > 0 && slot.cdp_port == ep.port);
            if same_identity {
                let st = slot.status.lock().unwrap();
                if st.running || st.connected || st.phase == "connecting" || st.phase == "reconnecting" {
                    return true;
                }
            }
        }
        false
    }

    fn all_wanted_browsers_have_active_slots(&self, prefs: &AiStudioPrefs) -> bool {
        let map = self.connections.lock().unwrap();
        let has_family = |fam: &str| -> bool {
            map.values().any(|slot| {
                if slot.family != fam {
                    return false;
                }
                let st = slot.status.lock().unwrap();
                st.running || st.connected || st.phase == "connecting" || st.phase == "reconnecting"
            })
        };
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
            let mut map = self.connections.lock().unwrap();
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
        let base = self.status.lock().unwrap().clone();
        let total_calls = self.total_calls.load(Ordering::Relaxed);
        let prefs = load_aistudio_prefs();
        let selected_browser = if base.selected_browser.is_empty() {
            prefs.browser.clone()
        } else {
            base.selected_browser.clone()
        };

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
        let mut latest_telemetry = base.telemetry.clone();
        let mut first_error = String::new();

        {
            let map = self.connections.lock().unwrap();
            let mut keys: Vec<String> = map.keys().cloned().collect();
            keys.sort();
            for k in keys {
                if let Some(slot) = map.get(&k) {
                    let st = slot.status.lock().unwrap().clone();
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
                        error: st.error.clone(),
                    });
                }
            }
        }

        let watcher_active = self.watcher_stop.lock().unwrap().is_some();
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
                "defaultProfile": prefs.default_profile,
                "customProfiles": prefs.custom_profiles,
            },
            "connectedBrowsers": connected_browsers,
            "attachedTabs": combined_tabs.len(),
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

    pub async fn open_surface_tab(&self, surface: &str, seed_prompt: Option<String>) -> Result<Value> {
        let (selected, acct_prefix) = {
            let st = self.status.lock().unwrap();
            let mut acct = extract_google_account_prefix(&st.tab_url);
            if acct.is_empty() {
                for tab in &st.attached_tab_list {
                    acct = extract_google_account_prefix(&tab.url);
                    if !acct.is_empty() {
                        break;
                    }
                }
            }
            (st.selected_browser.clone(), acct)
        };
        let tx = self
            .pick_active_ctrl_tx(Some(&selected))
            .ok_or_else(|| anyhow!("Connect the Direct CDP bridge first before opening AI Studio tabs."))?;
        let url = build_aistudio_surface_url(surface, &acct_prefix, None);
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
        tx.send(CdpControlCmd::OpenTab(Box::new(PendingCreateTab {
            url,
            seed_payload,
            role: None,
            project: None,
            branch: None,
            task: None,
            worker_session: None,
            reply: Some(rtx),
        })))
        .map_err(|_| anyhow!("AI Studio bridge channel closed."))?;
        match tokio::time::timeout(Duration::from_secs(6), rrx).await {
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
        let (selected, acct_prefix) = {
            let st = self.status.lock().unwrap();
            let mut acct = extract_google_account_prefix(&st.tab_url);
            if acct.is_empty() {
                for tab in &st.attached_tab_list {
                    acct = extract_google_account_prefix(&tab.url);
                    if !acct.is_empty() {
                        break;
                    }
                }
            }
            (st.selected_browser.clone(), acct)
        };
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
        Ok(spawn_swarm_via_ctrl(
            &tx,
            project_name,
            project_folder,
            goal,
            tasks,
            use_worktrees,
            open_compare,
            prefs.auto_submit_seed,
            prof,
            &acct_prefix,
            None,
        )
        .await)
    }

    pub fn stop_swarm(&self) -> Value {
        let mut closed = 0usize;
        let map = self.connections.lock().unwrap();
        for slot in map.values() {
            if let Some(tx) = slot.ctrl_tx.lock().unwrap().clone() {
                let _ = tx.send(CdpControlCmd::CloseSwarmTabs);
            }
            let mut st = slot.status.lock().unwrap();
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
        save_aistudio_bridge_patch(patch)
    }

    pub fn update_prefs(
        &self,
        browser: Option<&str>,
        persistent: Option<bool>,
        auto_approve_cdp_prompt: Option<bool>,
        auto_link_browsers: Option<&[String]>,
    ) -> AiStudioPrefs {
        let saved = save_aistudio_prefs(browser, persistent, auto_approve_cdp_prompt, auto_link_browsers);
        {
            let mut st = self.status.lock().unwrap();
            st.selected_browser = saved.browser.clone();
            st.persistent = saved.persistent;
            st.auto_approve_cdp_prompt = saved.auto_approve_cdp_prompt;
        }
        if saved.persistent || !saved.auto_link_browsers.is_empty() {
            self.ensure_auto_link_watcher();
        } else {
            self.stop_auto_link_watcher();
        }
        saved
    }

    fn stop_auto_link_watcher(&self) {
        if let Some(n) = self.watcher_stop.lock().unwrap().take() {
            n.notify_waiters();
        }
    }

    pub fn ensure_auto_link_watcher(&self) {
        let stop = {
            let mut slot = self.watcher_stop.lock().unwrap();
            if slot.is_some() {
                return;
            }
            let s = Arc::new(Notify::new());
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
            loop {
                tokio::select! {
                    _ = stop.notified() => break,
                    _ = tick.tick() => {}
                }
                let prefs = load_aistudio_prefs();
                if !prefs.persistent && prefs.auto_link_browsers.is_empty() {
                    break;
                }
                if mgr.all_wanted_browsers_have_active_slots(&prefs) {
                    continue;
                }
                let endpoints = discover_cdp_endpoints(None).await;
                let now = Instant::now();
                for ep in endpoints {
                    let fam = normalize_browser_family(&ep.browser);
                    let wanted = if !prefs.auto_link_browsers.is_empty() {
                        prefs.auto_link_browsers.iter().any(|b| b == &fam)
                    } else {
                        prefs.persistent && endpoint_matches_browser(&ep, &prefs.browser)
                    };
                    if !wanted {
                        continue;
                    }
                    if mgr.has_active_slot_for(&ep) {
                        continue;
                    }
                    let key = endpoint_identity_key(&ep);
                    let in_backoff = mgr
                        .failed_backoff
                        .lock()
                        .unwrap()
                        .get(&key)
                        .map(|until| *until > now)
                        .unwrap_or(false);
                    if in_backoff {
                        continue;
                    }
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
                        let wait_secs = if is_cdp_handshake_rejection(&e.to_string()) { 30 } else { 12 };
                        mgr.failed_backoff
                            .lock()
                            .unwrap()
                            .insert(key, Instant::now() + Duration::from_secs(wait_secs));
                    } else {
                        mgr.failed_backoff.lock().unwrap().remove(&key);
                    }
                }
            }
            let mut slot = mgr.watcher_stop.lock().unwrap();
            if let Some(cur) = slot.as_ref() {
                if Arc::ptr_eq(cur, &stop) {
                    *slot = None;
                }
            }
        });
    }

    pub fn disconnect_browser(&self, target: &str) {
        let wanted = target.trim().to_ascii_lowercase();
        if wanted.is_empty() {
            return;
        }
        let wanted_fam = normalize_browser_family(&wanted);
        let mut map = self.connections.lock().unwrap();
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
                self.failed_backoff
                    .lock()
                    .unwrap()
                    .insert(k, Instant::now() + Duration::from_secs(60));
            }
        }
    }

    pub fn disconnect(&self) {
        self.stop_auto_link_watcher();
        let slots: Vec<BrowserConnSlot> = {
            let mut map = self.connections.lock().unwrap();
            map.drain().map(|(_, s)| s).collect()
        };
        for slot in slots {
            slot.stop.cancel();
        }
        self.failed_backoff.lock().unwrap().clear();
        let mut st = self.status.lock().unwrap();
        st.running = false;
        st.connected = false;
        st.attached_tabs = 0;
        st.attached_tab_list.clear();
        st.swarm_workers.clear();
        st.phase = "idle".to_string();
        st.tab_title.clear();
        st.tab_url.clear();
        st.error.clear();
    }

    pub fn disconnect_and_clear_persistent(&self) {
        self.disconnect();
        let _ = save_aistudio_prefs(None, Some(false), None, None);
        let mut st = self.status.lock().unwrap();
        st.persistent = false;
    }

    pub fn start_persistent_background(&self) {
        let prefs = load_aistudio_prefs();
        if !prefs.persistent && prefs.auto_link_browsers.is_empty() {
            return;
        }
        self.ensure_auto_link_watcher();
        let mgr = self.clone();
        tokio::spawn(async move {
            let _ = mgr
                .connect_auto(
                    None,
                    Some(&prefs.browser),
                    false,
                    prefs.persistent,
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
        let saved = self.update_prefs(Some(pref_str), Some(persistent), auto_approve_cdp_prompt, None);
        let auto_approve = saved.auto_approve_cdp_prompt;
        self.failed_backoff.lock().unwrap().clear();

        let all_endpoints = discover_cdp_endpoints(preferred_port).await;
        let endpoints: Vec<CdpEndpoint> = if pref_str.eq_ignore_ascii_case("auto") {
            if !saved.auto_link_browsers.is_empty() {
                let filtered: Vec<CdpEndpoint> = all_endpoints
                    .iter()
                    .filter(|ep| saved.auto_link_browsers.contains(&normalize_browser_family(&ep.browser)))
                    .cloned()
                    .collect();
                if !filtered.is_empty() {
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
                }
                Err(e) => {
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
            let mut map = self.connections.lock().unwrap();
            let mut stale_keys = Vec::new();
            for (k, slot) in map.iter() {
                let same_identity = *k == key
                    || (ep.pid.filter(|&p| p > 0).is_some() && slot.pid == ep.pid)
                    || (ep.port > 0 && slot.cdp_port == ep.port);
                if same_identity {
                    let st = slot.status.lock().unwrap();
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
                        if !persistent || (is_prompted && is_cdp_handshake_rejection(&msg)) {
                            let mut st = status_arc.lock().unwrap();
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
                            let mut st = status_arc.lock().unwrap();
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

                if !persistent {
                    break;
                }
                if is_prompted && consecutive_failures >= 2 {
                    let mut st = status_arc.lock().unwrap();
                    st.running = false;
                    st.connected = false;
                    st.attached_tabs = 0;
                    st.phase = "idle".to_string();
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

                let found_next: CdpEndpoint;
                let mut wait_tries: u32 = 0;
                loop {
                    let delay = Duration::from_secs(cdp_reconnect_delay_secs(
                        consecutive_failures.saturating_add(wait_tries),
                    ));
                    tokio::select! {
                        _ = stop.cancelled() => {
                            let mut st = status_arc.lock().unwrap();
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
                        let st = status_arc.lock().unwrap();
                        if !st.running {
                            done_for_task.notify_waiters();
                            return;
                        }
                    }
                    let found = discover_cdp_endpoints(preferred_port).await;
                    if let Some(next_ep) = found
                        .into_iter()
                        .find(|e| normalize_browser_family(&e.browser) == family_for_task || endpoint_matches_browser(e, &selected_browser))
                    {
                        found_next = next_ep;
                        break;
                    }
                    wait_tries = wait_tries.saturating_add(1);
                }
                current_ep = found_next;
                let mut st = status_arc.lock().unwrap();
                st.browser = current_ep.browser.clone();
                st.cdp_port = current_ep.port;
            }

            {
                let mut map = connections_arc.lock().unwrap();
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

        match tokio::time::timeout(Duration::from_secs(30), ready_rx).await {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(e))) => Err(e),
            Ok(Err(_)) => Err(anyhow!("AI Studio bridge stopped unexpectedly.")),
            Err(_) => {
                stop_for_timeout.cancel();
                let mut map = self.connections.lock().unwrap();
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
    let approver = if auto_approve_cdp_prompt && ep.source == "DevToolsActivePort" {
        spawn_cdp_prompt_auto_approver(&ep.browser)
    } else {
        None
    };
    let ws_res = tokio::select! {
        _ = stop.cancelled() => Err(anyhow!("CDP bridge stopped while waiting for remote debugging approval.")),
        res = connect_loopback_ws(ep.port, &ep.ws_path) => res,
    };
    if ws_res.is_ok() && approver.is_some() {
        // Brief grace window so the approver finishes restoring the previous foreground window
        // and flushing its APPROVED log before its process is cleaned up.
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
    drop(approver);
    let (mut ws_rx, mut ws_tx) = ws_res?;
    let mut cdp_id: u64 = 1;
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
                                    let url = t["url"].as_str().unwrap_or("").to_string();
                                    if let Some(kind) = classify_cdp_target_url(&url) {
                                        let tid = t["targetId"].as_str().unwrap_or("").to_string();
                                        let default_title = match kind {
                                            CdpTargetKind::AiStudio => "Google AI Studio",
                                            CdpTargetKind::GeminiWeb => "Gemini Web",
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
            bail!("No open {AISTUDIO_HOST} or {GEMINI_WEB_HOST} tab found in {}.", ep.browser);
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
    let mut attached_sessions: HashMap<String, String> = HashMap::new(); // sessionId -> targetId
    let mut attached_tab_meta: HashMap<String, AttachedTabInfo> = HashMap::new(); // sessionId -> tab info
    let mut attached_targets: HashSet<String> = HashSet::new();
    let mut pending_attaches: HashMap<u64, (String, String, String, CdpTargetKind)> = HashMap::new();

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
            CdpTargetKind::GeminiWeb => &gemini_script,
        };
        let setup_cmds = vec![
            json!({ "id": next_id(), "sessionId": first_session_id, "method": "Page.enable", "params": {} }),
            json!({ "id": next_id(), "sessionId": first_session_id, "method": "Runtime.enable", "params": {} }),
            json!({ "id": next_id(), "sessionId": first_session_id, "method": "Emulation.setFocusEmulationEnabled", "params": { "enabled": true } }),
            json!({ "id": next_id(), "sessionId": first_session_id, "method": "Runtime.addBinding", "params": { "name": "__reboundCdpCall" } }),
            json!({ "id": next_id(), "sessionId": first_session_id, "method": "Page.addScriptToEvaluateOnNewDocument", "params": { "source": target_script } }),
            json!({ "id": next_id(), "sessionId": first_session_id, "method": "Runtime.evaluate", "params": { "expression": target_script, "silent": false } }),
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

    // Always enable live discovery of new or navigated AI Studio / Gemini Web tabs so multiple concurrent tabs attach automatically
    {
        let disc_id = next_id();
        let _ = ws_tx
            .send_text(&json!({ "id": disc_id, "method": "Target.setDiscoverTargets", "params": { "discover": true } }).to_string())
            .await;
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
    let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<CdpControlCmd>();
    *ctrl_slot.lock().unwrap() = Some(ctrl_tx.clone());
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
    let mut pending_eval_replies: HashMap<u64, (String, String, bool)> = HashMap::new(); // eval_id -> (session_id, req_id, is_fallback)
    enum PendingAttachStep {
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
    // even when Chromium clamps page setTimeout/setInterval to 1s-60s in inactive tabs.
    let mut bg_tick = tokio::time::interval_at(
        tokio::time::Instant::now() + Duration::from_millis(1200),
        Duration::from_millis(1200),
    );
    bg_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = stop.cancelled() => {
                let _ = ws_tx.send_close().await;
                break;
            }
            _ = bg_tick.tick() => {
                if !attached_sessions.is_empty() {
                    let sids: Vec<String> = attached_sessions.keys().cloned().collect();
                    let mut closed = false;
                    for sid in sids {
                        let cmd = json!({
                            "id": next_id(),
                            "sessionId": sid,
                            "method": "Runtime.evaluate",
                            "params": {
                                "expression": "window.__reboundCdpTick && window.__reboundCdpTick();",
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
                    CdpControlCmd::OpenTab(req_tab) => {
                        let cid = next_id();
                        let url = req_tab.url.clone();
                        pending_creates.insert(cid, *req_tab);
                        let req = json!({
                            "id": cid,
                            "method": "Target.createTarget",
                            "params": { "url": url }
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
                    CdpControlCmd::CloseSwarmTabs => {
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
                        status.lock().unwrap().swarm_workers.clear();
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
                    let dom_id = next_id();
                    pending_attach_steps.insert(
                        dom_id,
                        PendingAttachStep::GetDoc {
                            sid: ev_sid.clone(),
                            req_id,
                            files: resolved_files,
                            warnings,
                        },
                    );
                    let cmd = json!({
                        "id": dom_id,
                        "sessionId": ev_sid,
                        "method": "DOM.getDocument",
                        "params": { "depth": 1, "pierce": true }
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
                        let Ok(v) = serde_json::from_str::<Value>(&raw) else { continue; };

                        // Handle async replies for Target.createTarget & Target.attachToTarget
                        if let Some(resp_id) = v.get("id").and_then(|x| x.as_u64()) {
                            if let Some(pc) = pending_creates.remove(&resp_id) {
                                let tid = v["result"]["targetId"].as_str().unwrap_or("").to_string();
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
                                    status.lock().unwrap().swarm_workers.push(worker);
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
                                        swarm_cleanup_sessions.push((murl, msid));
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
                                        CdpTargetKind::GeminiWeb => &gemini_script,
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
                                        format!("window.__reboundPendingSeedPrompt = {seed_js};\nwindow.__reboundPendingSeedPayload = {payload_js};\n{target_script}")
                                    } else {
                                        target_script.clone()
                                    };
                                    cmds.push(json!({ "id": next_id(), "sessionId": sid, "method": "Page.addScriptToEvaluateOnNewDocument", "params": { "source": final_script } }));
                                    cmds.push(json!({ "id": next_id(), "sessionId": sid, "method": "Runtime.evaluate", "params": { "expression": final_script, "silent": false } }));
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
                                if let Some(detail) = err_detail {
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
                            } else if let Some(err) = v.get("error") {
                                eprintln!("[rebound-mcp][aistudio] CDP command #{resp_id} error: {err}");
                            } else if let Some(exc) = v.pointer("/result/exceptionDetails") {
                                eprintln!("[rebound-mcp][aistudio] CDP eval #{resp_id} exception: {exc}");
                            }
                            continue;
                        }

                        let method = v.get("method").and_then(|m| m.as_str()).unwrap_or("");
                        if method == "Target.targetCreated" || method == "Target.targetInfoChanged" {
                            let info = &v["params"]["targetInfo"];
                            if info["type"].as_str() == Some("page") {
                                let url = info["url"].as_str().unwrap_or("").to_string();
                                let tid = info["targetId"].as_str().unwrap_or("").to_string();
                                if let Some(kind) = classify_cdp_target_url(&url) {
                                    let default_title = match kind {
                                        CdpTargetKind::AiStudio => "Google AI Studio",
                                        CdpTargetKind::GeminiWeb => "Gemini Web",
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
                                            let changed = attached_tab_meta
                                                .get(sid)
                                                .map(|m| m.title != title || m.url != url)
                                                .unwrap_or(true);
                                            if changed {
                                                attached_tab_meta.insert(
                                                    sid.clone(),
                                                    AttachedTabInfo {
                                                        title,
                                                        url,
                                                        browser: ep.browser.clone(),
                                                    },
                                                );
                                                status.lock().unwrap().attached_tab_list =
                                                    attached_tab_meta.values().cloned().collect();
                                            }
                                        }
                                    }
                                }
                            }
                            continue;
                        }
                        if method == "Target.detachedFromTarget" {
                            if let Some(sid) = v["params"]["sessionId"].as_str() {
                                pending_eval_replies.retain(|_, (s, _, _)| s != sid);
                                pending_attach_steps.retain(|_, step| {
                                    let s = match step {
                                        PendingAttachStep::GetDoc { sid, .. }
                                        | PendingAttachStep::QueryInputs { sid, .. }
                                        | PendingAttachStep::SetFiles { sid, .. } => sid.as_str(),
                                    };
                                    s != sid
                                });
                                if let Ok(mut map) = tab_session_overrides.lock() {
                                    map.remove(sid);
                                }
                                let sid_owned = sid.to_string();
                                let b_clean = bridge.clone();
                                tokio::spawn(async move {
                                    b_clean.lock().await.cleanup_tab(&sid_owned);
                                });
                                if let Some(tid) = attached_sessions.remove(sid) {
                                    attached_tab_meta.remove(sid);
                                    attached_targets.remove(&tid);
                                    swarm_target_ids.remove(&tid);
                                    let mut st = status.lock().unwrap();
                                    st.attached_tabs = attached_sessions.len();
                                    st.attached_tab_list = attached_tab_meta.values().cloned().collect();
                                    st.swarm_workers.retain(|w| w.target_id != tid);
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
                                    let msg_type = msg.get("type").and_then(|t| t.as_str()).unwrap_or("");
                                    if msg_type == "SLEEP_MS" {
                                        let ms = msg.get("ms").and_then(|v| v.as_u64()).unwrap_or(50).clamp(1, 10_000);
                                        let tx = out_tx.clone();
                                        let eval_id = next_id();
                                        tokio::spawn(async move {
                                            tokio::time::sleep(Duration::from_millis(ms)).await;
                                            let id_js = serde_json::to_string(&req_id).unwrap_or_else(|_| "\"\"".to_string());
                                            let expr = format!(
                                                "window.__reboundCdpReply && window.__reboundCdpReply({id_js}, {{\"ok\":true}});"
                                            );
                                            let cmd = json!({
                                                "id": eval_id,
                                                "sessionId": ev_sid,
                                                "method": "Runtime.evaluate",
                                                "params": { "expression": expr, "silent": true }
                                            });
                                            let _ = tx.send(cmd.to_string());
                                        });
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
                                            let id_js = serde_json::to_string(&req_id).unwrap_or_else(|_| "\"\"".to_string());
                                            let expr = format!(
                                                "window.__reboundCdpReply && window.__reboundCdpReply({id_js}, {{\"ok\":true}});"
                                            );
                                            let cmd = json!({
                                                "id": eval_id,
                                                "sessionId": ev_sid,
                                                "method": "Runtime.evaluate",
                                                "params": { "expression": expr, "silent": true }
                                            });
                                            let _ = tx.send(cmd.to_string());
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
                                                    "type": "rawKeyDown",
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
                                            let id_js = serde_json::to_string(&req_id).unwrap_or_else(|_| "\"\"".to_string());
                                            let expr = format!(
                                                "window.__reboundCdpReply && window.__reboundCdpReply({id_js}, {{\"ok\":true}});"
                                            );
                                            let cmd = json!({
                                                "id": eval_id,
                                                "sessionId": ev_sid,
                                                "method": "Runtime.evaluate",
                                                "params": { "expression": expr, "silent": true }
                                            });
                                            let _ = tx.send(cmd.to_string());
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
                                        tokio::spawn(async move {
                                            if show_cursor {
                                                if let (Some(cx), Some(cy)) = (sx, sy) {
                                                    crate::virtual_mouse::animate_overlay_at(
                                                        cx,
                                                        cy,
                                                        "aistudio",
                                                        true,
                                                        button == "right",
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
                                            let id_js = serde_json::to_string(&req_id).unwrap_or_else(|_| "\"\"".to_string());
                                            let expr = format!(
                                                "window.__reboundCdpReply && window.__reboundCdpReply({id_js}, {{\"ok\":true}});"
                                            );
                                            let cmd = json!({
                                                "id": eval_id,
                                                "sessionId": ev_sid,
                                                "method": "Runtime.evaluate",
                                                "params": { "expression": expr, "silent": true }
                                            });
                                            let _ = tx.send(cmd.to_string());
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
                                        tokio::spawn(async move {
                                            if show_cursor {
                                                if let (Some(cx), Some(cy)) = (sx, sy) {
                                                    crate::virtual_mouse::animate_overlay_at(cx, cy, "aistudio", false, false);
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
                                            let id_js = serde_json::to_string(&req_id).unwrap_or_else(|_| "\"\"".to_string());
                                            let expr = format!(
                                                "window.__reboundCdpReply && window.__reboundCdpReply({id_js}, {{\"ok\":true}});"
                                            );
                                            let cmd = json!({
                                                "id": eval_id,
                                                "sessionId": ev_sid,
                                                "method": "Runtime.evaluate",
                                                "params": { "expression": expr, "silent": true }
                                            });
                                            let _ = tx.send(cmd.to_string());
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
                                        tokio::spawn(async move {
                                            if show_cursor {
                                                if let (Some(cx), Some(cy)) = (sx, sy) {
                                                    crate::virtual_mouse::animate_overlay_at(cx, cy, "aistudio", false, false);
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
                                            let id_js = serde_json::to_string(&req_id).unwrap_or_else(|_| "\"\"".to_string());
                                            let expr = format!(
                                                "window.__reboundCdpReply && window.__reboundCdpReply({id_js}, {{\"ok\":true}});"
                                            );
                                            let cmd = json!({
                                                "id": eval_id,
                                                "sessionId": ev_sid,
                                                "method": "Runtime.evaluate",
                                                "params": { "expression": expr, "silent": true }
                                            });
                                            let _ = tx.send(cmd.to_string());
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
                                            let key_down = json!({
                                                "id": down_id,
                                                "sessionId": ev_sid,
                                                "method": "Input.dispatchKeyEvent",
                                                "params": {
                                                    "type": "rawKeyDown",
                                                    "key": key,
                                                    "code": code,
                                                    "windowsVirtualKeyCode": vk,
                                                    "nativeVirtualKeyCode": vk,
                                                    "modifiers": modifiers
                                                }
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
                                            let id_js = serde_json::to_string(&req_id).unwrap_or_else(|_| "\"\"".to_string());
                                            let expr = format!(
                                                "window.__reboundCdpReply && window.__reboundCdpReply({id_js}, {{\"ok\":true}});"
                                            );
                                            let cmd = json!({
                                                "id": eval_id,
                                                "sessionId": ev_sid,
                                                "method": "Runtime.evaluate",
                                                "params": { "expression": expr, "silent": true }
                                            });
                                            let _ = tx.send(cmd.to_string());
                                        });
                                        continue;
                                    }
                                    if msg_type == "CDP_ATTACH_FILES" {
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
                                                match b.resolve_project_id(&req_proj) {
                                                    Ok((pid, _)) => b.projects.get(&pid).map(|p| PathBuf::from(&p.folder)),
                                                    Err(e) => {
                                                        warnings.push(e);
                                                        None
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
                                    tokio::spawn(async move {
                                        let msg_kind = msg.get("type").and_then(|t| t.as_str()).unwrap_or("");
                                        let resp = if msg_kind == "GET_AUTOCONTINUE_GROUND_TRUTH" {
                                            handle_ground_truth_unlocked(gt_c).await
                                        } else if msg_kind == "ACK_PENDING_ATTACHMENTS" {
                                            handle_ack_pending_attachments_unlocked(gt_c, msg).await
                                        } else if msg_kind == "EXECUTE_CALLS" {
                                            execute_calls_concurrent(b, ev_sid.clone(), msg).await
                                        } else {
                                            b.lock().await.handle_ui_msg_for_tab(&ev_sid, &msg).await
                                        };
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
        *ctrl_slot.lock().unwrap() = None;
        let mut st = status.lock().unwrap();
        st.connected = false;
        st.attached_tabs = 0;
        st.attached_tab_list.clear();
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

            // Read 7 setup commands (Page.enable, Runtime.enable, Emulation.setFocusEmulationEnabled, Runtime.addBinding, addScript, evaluate, Target.setDiscoverTargets)
            let mut saw_binding = false;
            let mut saw_inject = false;
            let mut saw_focus = false;
            let mut saw_discover = false;
            for _ in 0..7 {
                let m: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
                if m["method"] == "Emulation.setFocusEmulationEnabled" && m["params"]["enabled"] == true {
                    saw_focus = true;
                }
                if m["method"] == "Runtime.addBinding" && m["params"]["name"] == "__reboundCdpCall" {
                    saw_binding = true;
                }
                if m["method"] == "Target.setDiscoverTargets" && m["params"]["discover"] == true {
                    saw_discover = true;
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
            assert!(saw_focus && saw_binding && saw_inject && saw_discover);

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
            // Skip any background heartbeat (__reboundCdpTick) frames that may arrive first under load.
            let expr = loop {
                let reply_cmd: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
                let candidate = reply_cmd["params"]["expression"].as_str().unwrap_or("").to_string();
                if candidate.contains("__reboundCdpTick") {
                    continue;
                }
                break candidate;
            };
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

            // 3. Read 6 setup commands + Target.setDiscoverTargets
            let mut saw_discover = false;
            for _ in 0..7 {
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

            // 6. Expect 6 setup commands targeting S-TAB-2
            let mut saw_tab2_inject = false;
            for _ in 0..6 {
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
            let (sid, expr) = loop {
                let reply_cmd: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
                let candidate = reply_cmd["params"]["expression"].as_str().unwrap_or("").to_string();
                if candidate.contains("__reboundCdpTick") {
                    continue;
                }
                let s = reply_cmd["sessionId"].as_str().unwrap_or("").to_string();
                break (s, candidate);
            };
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
        assert!(s_chrome.contains("ControlType]::Document"));
        assert!(s_chrome.contains("ConfirmInfoBarWithNormalLabel"));
        assert!(s_chrome.contains("InfoBarContainerView"));
        assert!(s_chrome.contains("TIMEOUT:"));
        assert!(!s_chrome.contains("TreeScope]::Descendants"));
        let s_auto = build_windows_cdp_approver_script("auto");
        assert!(s_auto.contains("^(chrome|brave|msedge|vivaldi|chromium)$"));
    }

    #[test]
    fn windows_cdp_approver_script_fixes_depth_focus_retry_and_foreground_restore() {
        let s = build_windows_cdp_approver_script("chrome");
        // PowerShell comma operator binds tighter than '+': @($ch,$d+1) pushes a 3-element array with $d=0 forever
        assert!(
            !s.contains("$ch,$d+1"),
            "approver script must wrap ($d+1) in parentheses to avoid PowerShell comma precedence bug"
        );
        assert!(s.contains("($d+1)"));
        // Chromium ignores UIA InvokePattern on unfocused RemoteDebuggingDialog unless focused
        assert!(s.contains("HasKeyboardFocus"));
        assert!(s.contains("SetFocus()"));
        // Must save and restore previous foreground window when SetFocus is needed
        assert!(s.contains("GetForegroundWindow"));
        assert!(s.contains("SetForegroundWindow"));
        // Must NOT exit immediately on first Invoke() without verifying the modal closed
        assert!(
            !s.contains("$inv.Invoke(); Write-Output ('APPROVED:'+$pn+':'+$bn); exit 0;"),
            "approver script must verify the modal closed and retry across Chromium input-protection delay"
        );
        assert!(s.contains("APPROVED:"));
    }

    #[test]
    fn auto_link_watcher_skips_discovery_when_all_wanted_browsers_connected() {
        let mgr = AiStudioManager::default();
        let mut prefs = AiStudioPrefs::default();
        prefs.persistent = true;
        prefs.browser = "chrome".to_string();
        prefs.auto_link_browsers = vec!["chrome".to_string()];

        assert!(!mgr.all_wanted_browsers_have_active_slots(&prefs));

        // Insert an active Chrome slot
        {
            let mut map = mgr.connections.lock().unwrap();
            map.insert(
                "pid:1234".to_string(),
                BrowserConnSlot {
                    key: "pid:1234".to_string(),
                    family: "chrome".to_string(),
                    cdp_port: 9224,
                    pid: Some(1234),
                    stop: Arc::new(StopSignal::default()),
                    done: Arc::new(Notify::new()),
                    status: Arc::new(Mutex::new(AiStudioStatus {
                        running: true,
                        connected: true,
                        phase: "connected".to_string(),
                        ..Default::default()
                    })),
                    ctrl_tx: Arc::new(Mutex::new(None)),
                },
            );
        }

        assert!(mgr.all_wanted_browsers_have_active_slots(&prefs));

        // Adding brave to auto_link_browsers means not all wanted browsers are connected
        prefs.auto_link_browsers.push("brave".to_string());
        assert!(!mgr.all_wanted_browsers_have_active_slots(&prefs));

        // With empty auto_link_browsers and browser == "auto", never skip discovery
        prefs.auto_link_browsers.clear();
        prefs.browser = "auto".to_string();
        assert!(!mgr.all_wanted_browsers_have_active_slots(&prefs));
    }

    #[tokio::test]
    async fn attach_endpoint_slot_prevents_concurrent_duplicate_connections_and_cancels_hanging_handshake() {
        use std::sync::atomic::AtomicUsize;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepts = Arc::new(AtomicUsize::new(0));
        let accepts_srv = accepts.clone();
        // Mock server that holds TCP connections open without completing WebSocket handshake
        let srv = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((stream, _)) = listener.accept().await {
                accepts_srv.fetch_add(1, Ordering::SeqCst);
                held.push(stream);
            }
        });

        let mgr = AiStudioManager::default();
        let ep = CdpEndpoint {
            browser: "Chrome".to_string(),
            port,
            ws_path: "/devtools/browser/hanging".to_string(),
            source: "test".to_string(),
            pid: Some(99999),
            profiles: Vec::new(),
            window_titles: Vec::new(),
        };

        let mgr1 = mgr.clone();
        let ep1 = ep.clone();
        let h1 = tokio::spawn(async move {
            mgr1.attach_endpoint_slot(ep1, false, true, false, "chrome".to_string(), None).await
        });

        // Wait briefly so h1 reserves the slot and starts its handshake
        tokio::time::sleep(Duration::from_millis(120)).await;

        // Second concurrent attach for the exact same endpoint must short-circuit immediately
        // without opening a second TCP connection (no stacked Chrome approval modal).
        let r2 = tokio::time::timeout(
            Duration::from_secs(2),
            mgr.attach_endpoint_slot(ep.clone(), false, true, false, "chrome".to_string(), None),
        )
        .await
        .expect("second concurrent attach should return immediately");
        assert!(r2.is_ok());
        assert_eq!(accepts.load(Ordering::SeqCst), 1, "only one CDP handshake must be attempted");

        // Disconnecting must immediately cancel the hanging handshake via StopSignal
        mgr.disconnect();
        let r1 = tokio::time::timeout(Duration::from_secs(3), h1)
            .await
            .expect("hanging handshake should abort immediately on disconnect")
            .unwrap();
        assert!(r1.is_err());
        srv.abort();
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
            "18549292\t18628\tchrome\tWork (Main)\tTarget Chrome - Google Chrome\n",
            "31723580\t18628\tchrome\tAgent Profile\tGoogle AI Studio - Google Chrome\n",
            "199160\t18628\tchrome\tGuest\tPipeline Sheets - Google Chrome\n"
        );
        let wins = parse_windows_browser_probe_output(sample, &eps);
        assert_eq!(wins.len(), 3);
        assert_eq!(wins[0].profile, "Work (Main)");
        assert_eq!(wins[0].title, "Target Chrome");
        assert_eq!(wins[0].cdp_port, Some(9224));
        assert_eq!(wins[1].profile, "Agent Profile");
        assert_eq!(wins[2].profile, "Guest");

        enrich_endpoints_with_windows(&mut eps, &wins);
        assert_eq!(eps[0].profiles, vec!["Work (Main)", "Agent Profile", "Guest"]);
        assert_eq!(eps[0].window_titles.len(), 3);

        let focus_script = build_windows_focus_browser_script(Some(18549292), None, "chrome");
        assert!(focus_script.contains("18549292"));
        assert!(focus_script.contains("SetForegroundWindow"));
    }

    #[test]
    fn bridge_settings_default_disables_auto_inject() {
        let def = BridgeSettings::default();
        assert!(!def.auto_inject);
        assert_eq!(def.mode, "full_auto");
        assert_eq!(def.turn_delay_ms, 120);
    }

    #[test]
    fn truncate_batch_sections_preserves_small_subresults() {
        let batch = format!(
            "===== [1] read_file =====\nSMALL_ONE\n\n===== [2] read_file =====\n{}\n\n===== [3] read_file =====\nSMALL_MID\n\n===== [4] read_file =====\nSMALL_END",
            "X".repeat(5000)
        );
        let out = truncate_batch_sections(&batch, 1600);
        assert!(out.contains("SMALL_ONE"));
        assert!(out.contains("SMALL_MID"));
        assert!(out.contains("SMALL_END"));
        assert!(out.contains("truncated"));
        assert!(out.chars().count() < 2000);
    }

    #[test]
    fn format_tool_results_xml_scales_single_result_cap_above_36k() {
        let big = "Y".repeat(50_000);
        let xml = format_tool_results_xml(&[json!({
            "ok": true,
            "tool": "batch_read",
            "project": "demo",
            "ms": 42,
            "text": big
        })]);
        assert!(!xml.contains("truncated"), "single 50k result should fit inside 200k dynamic cap");
        assert!(xml.len() > 50_000);
    }

    #[test]
    fn ansi_stripping_line_aware_truncation_and_batch_partial_errors() {
        let dirty = "\x1b[2J\x1b[38;2;34;139;34mPASSED\x1b[0m 47/47";
        assert_eq!(strip_ansi_codes(dirty), "PASSED 47/47");

        let mut numbered = String::from("File: big.gd (300 lines)\n\n");
        for i in 1..=300 {
            numbered.push_str(&format!("{i:4} | var line_{i} = \"{}\"\n", "x".repeat(40)));
        }
        let trunc = truncate_smart(&numbered, 1800);
        assert!(trunc.contains("~lines "), "expected line range hint, got: {trunc}");
        assert!(trunc.contains("read_file(offset="));

        let batch_err = "===== [1] edit_file =====\nERROR: old_text not found\n\n===== [2] execute_command =====\nExit code: 105\nFailed\n\n===== [3] git_status =====\n## main";
        let (se, st) = detect_batch_sub_errors(batch_err);
        assert_eq!((se, st), (2, 3));

        let xml = format_tool_results_xml(&[json!({
            "ok": true,
            "tool": "batch",
            "project": "demo",
            "ms": 95,
            "text": format!("\x1b[31m{batch_err}\x1b[0m"),
        })]);
        assert!(xml.contains("status=\"partial_error\""));
        assert!(xml.contains("errors=\"2/3\""));
        assert!(!xml.contains('\x1b'));
    }

    #[test]
    fn per_tab_mcp_sessions_are_isolated_and_cleaned_up() {
        let total = Arc::new(AtomicU64::new(0));
        let mut bridge = LocalMcpBridge::new(total);
        bridge.update_session_id("tab-A", "local_9001", TabSessionMode::TabDedicated, "sid-A".into());
        bridge.update_session_id("tab-B", "local_9001", TabSessionMode::TabDedicated, "sid-B".into());
        assert_eq!(bridge.effective_session_id("tab-A", "local_9001").0, "sid-A");
        assert_eq!(bridge.effective_session_id("tab-B", "local_9001").0, "sid-B");
        bridge.cleanup_tab("tab-A");
        assert_eq!(bridge.effective_session_id("tab-A", "local_9001").0, "");
        assert_eq!(bridge.effective_session_id("tab-B", "local_9001").0, "sid-B");
    }

    #[tokio::test]
    async fn get_state_returns_unchanged_when_known_version_matches() {
        let total = Arc::new(AtomicU64::new(0));
        let mut bridge = LocalMcpBridge::new(total);
        bridge.last_refresh_at = Some(Instant::now());
        bridge.projects.insert(
            "local_9999".to_string(),
            ConnectedProject {
                id: "local_9999".to_string(),
                name: "demo".to_string(),
                folder: "C:/demo".to_string(),
                port: 9999,
                url: "http://127.0.0.1:9999/mcp/tok".to_string(),
                icon_data_url: String::new(),
                enabled: true,
                connected: true,
                session_id: "sid".to_string(),
                tools: vec![json!({"name": "read_file"})],
                instructions: String::new(),
                last_error: String::new(),
            },
        );
        let r1 = bridge.handle_ui_msg(&json!({ "type": "GET_STATE" })).await;
        let ver = r1["state"]["stateVersion"].as_str().unwrap_or("").to_string();
        assert!(!ver.is_empty());

        let r2 = bridge
            .handle_ui_msg(&json!({ "type": "GET_STATE", "knownVersion": ver }))
            .await;
        assert_eq!(r2["ok"], true);
        assert_eq!(r2["unchanged"], true);
        assert!(r2.get("state").is_none());

        bridge.settings.mode = "manual".to_string();
        let r3 = bridge
            .handle_ui_msg(&json!({ "type": "GET_STATE", "knownVersion": ver }))
            .await;
        assert_eq!(r3["ok"], true);
        assert!(r3.get("unchanged").is_none());
        assert_eq!(r3["state"]["settings"]["mode"], "manual");
    }

    #[test]
    fn sanitize_mcp_error_redacts_secret_tokens() {
        let raw = "error sending request for url (http://127.0.0.1:9502/mcp/99740925071f5c7f6c4b2caa1871091f6081b8ccb58ea462)";
        let clean = sanitize_mcp_error(raw);
        assert!(clean.contains("/mcp/[REDACTED]"));
        assert!(!clean.contains("99740925071f5c7f"));
    }

    #[test]
    fn classify_cdp_target_url_recognizes_aistudio_and_gemini_web() {
        assert_eq!(
            classify_cdp_target_url("https://aistudio.google.com/prompts/new_chat"),
            Some(CdpTargetKind::AiStudio)
        );
        assert_eq!(
            classify_cdp_target_url("https://gemini.google.com/app/abc123"),
            Some(CdpTargetKind::GeminiWeb)
        );
        assert_eq!(classify_cdp_target_url("https://example.com"), None);
    }

    #[tokio::test]
    async fn cdp_bridge_injects_autocontinue_into_gemini_web_tab() {
        let listener = TcpListener::bind(format!("{LOOPBACK_HOST}:0")).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<bool>();

        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await.unwrap();
            let resp = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: mock\r\n\r\n";
            sock.write_all(resp.as_bytes()).await.unwrap();

            let m1: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
            assert_eq!(m1["method"], "Target.getTargets");
            let mock_url = format!("https://{GEMINI_WEB_HOST}/app/session-1");
            write_ws_server_text(
                &mut sock,
                &json!({
                    "id": m1["id"],
                    "result": {
                        "targetInfos": [{
                            "targetId": "G1",
                            "type": "page",
                            "title": "Gemini",
                            "url": mock_url
                        }]
                    }
                })
                .to_string(),
            )
            .await;

            let m2: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
            assert_eq!(m2["method"], "Target.attachToTarget");
            write_ws_server_text(
                &mut sock,
                &json!({ "id": m2["id"], "result": { "sessionId": "S-GEM" } }).to_string(),
            )
            .await;

            // Expect 7 commands (Page.enable, Runtime.enable, Emulation.setFocusEmulationEnabled, Runtime.addBinding, Page.addScriptToEvaluateOnNewDocument, Runtime.evaluate, Target.setDiscoverTargets)
            let mut saw_autocontinue = false;
            let mut saw_binding = false;
            let mut saw_focus = false;
            let mut saw_discover = false;
            for _ in 0..7 {
                let m: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
                if m["method"] == "Emulation.setFocusEmulationEnabled" && m["params"]["enabled"] == true {
                    saw_focus = true;
                }
                if m["method"] == "Runtime.addBinding" && m["params"]["name"] == "__reboundCdpCall" {
                    saw_binding = true;
                }
                if m["method"] == "Target.setDiscoverTargets" && m["params"]["discover"] == true {
                    saw_discover = true;
                }
                if m["method"] == "Runtime.evaluate" {
                    let expr = m["params"]["expression"].as_str().unwrap_or("");
                    if expr.contains("ReboundAutoContinue") && expr.contains("__reboundCdpSend") && expr.contains("__reboundOnCdpTick") {
                        saw_autocontinue = true;
                    }
                }
            }
            // Verify unthrottled SLEEP_MS helper works via __reboundCdpCall without blocking
            write_ws_server_text(
                &mut sock,
                &json!({
                    "method": "Runtime.bindingCalled",
                    "sessionId": "S-GEM",
                    "params": {
                        "name": "__reboundCdpCall",
                        "payload": json!({ "id": "cdp_sleep", "msg": { "type": "SLEEP_MS", "ms": 10 } }).to_string()
                    }
                })
                .to_string(),
            )
            .await;
            let sleep_reply: Value = serde_json::from_str(&read_ws_client_text(&mut sock).await).unwrap();
            let sleep_ok = sleep_reply["params"]["expression"]
                .as_str()
                .unwrap_or("")
                .contains("__reboundCdpReply(\"cdp_sleep\"");
            let _ = done_tx.send(saw_focus && saw_autocontinue && saw_binding && saw_discover && sleep_ok);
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
        assert_eq!(st["attachedTabs"], 1);
        assert!(st["tabUrl"].as_str().unwrap_or("").contains(GEMINI_WEB_HOST));
        let ok = tokio::time::timeout(Duration::from_secs(3), done_rx)
            .await
            .unwrap()
            .unwrap();
        assert!(ok, "Gemini Web tab should receive ReboundAutoContinue + __reboundCdpCall ground-truth bridge");
        mgr.disconnect();
    }

    #[tokio::test]
    async fn autocontinue_ground_truth_aggregates_live_dashboard_state() {
        let l1 = TcpListener::bind(format!("{LOOPBACK_HOST}:0")).await.unwrap();
        let p1 = l1.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = l1.accept().await {
                let mut buf = [0u8; 2048];
                let _ = sock.read(&mut buf).await;
                let body = json!({
                    "port": p1,
                    "project": "D:/dev/rebound-mcp",
                    "sessions": [{ "title": "Debug AI Studio Bridge", "client": "Gemini Web" }],
                    "jobs": [{ "id": "job-1", "status": "running" }],
                    "activeCalls": [],
                    "pendingAccessRequests": [],
                    "plan": {
                        "hasPlan": true,
                        "totalSteps": 4,
                        "doneSteps": 2,
                        "remainingSteps": 2,
                        "blockedSteps": 0,
                        "nextStepTitle": "Upload remaining 4 files"
                    }
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let l2 = TcpListener::bind(format!("{LOOPBACK_HOST}:0")).await.unwrap();
        let p2 = l2.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = l2.accept().await {
                let mut buf = [0u8; 2048];
                let _ = sock.read(&mut buf).await;
                let body = json!({
                    "port": p2,
                    "project": "D:/dev/other-kit",
                    "sessions": [{ "title": "Menage et kit", "client": "Gemini Web" }],
                    "jobs": [],
                    "activeCalls": [{ "id": 9 }],
                    "pendingAccessRequests": [{ "id": "req-1", "kind": "folder", "target": "D:/extra" }],
                    "plan": { "hasPlan": false }
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let client = reqwest::Client::new();
        let gt = fetch_autocontinue_ground_truth(
            &client,
            vec![
                (loopback_url(p1, "/api/dashboard"), "tok1".to_string()),
                (loopback_url(p2, "/api/dashboard"), "tok2".to_string()),
            ],
        )
        .await;
        assert_eq!(gt["connectedServers"], 2);
        assert_eq!(gt["runningJobs"], 1);
        assert_eq!(gt["activeCalls"], 1);
        assert_eq!(gt["pendingAccessCount"], 1);
        assert_eq!(gt["pendingAccessSummary"], "folder: D:/extra");
        assert_eq!(gt["hasPlan"], true);
        assert_eq!(gt["totalSteps"], 4);
        assert_eq!(gt["doneSteps"], 2);
        assert_eq!(gt["remainingSteps"], 2);
        assert_eq!(gt["nextStepTitle"], "Upload remaining 4 files");
        let srvs = gt["servers"].as_array().expect("servers array");
        assert_eq!(srvs.len(), 2);
        let s1 = srvs.iter().find(|s| s["name"] == "rebound-mcp").expect("rebound-mcp server");
        let s2 = srvs.iter().find(|s| s["name"] == "other-kit").expect("other-kit server");
        assert_eq!(s1["nextStepTitle"], "Upload remaining 4 files");
        assert_eq!(s1["sessionTitles"][0], "Debug AI Studio Bridge");
        assert_eq!(s2["hasPlan"], false);
        assert_eq!(s2["nextStepTitle"], "");
        assert_eq!(s2["sessionTitles"][0], "Menage et kit");
    }

    #[test]
    fn repo_context_pack_excludes_secrets_and_prioritizes_key_files() {
        let base = std::env::temp_dir().join(format!("rebound-ctx-pack-{}", rand::random::<u32>()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("src")).unwrap();
        fs::write(base.join("AGENTS.md"), "# Agent Rules\nFollow tests.").unwrap();
        fs::write(base.join("README.md"), "# Demo Project").unwrap();
        fs::write(base.join("src").join("main.rs"), "fn main() { println!(\"hi\"); }").unwrap();
        fs::write(base.join(".env"), "API_KEY=SUPER_SECRET_NEVER_LEAK").unwrap();

        let pack = build_repo_context_pack(&base, 32_000).unwrap();
        assert_eq!(pack["ok"], true);
        let content = pack["content"].as_str().unwrap();
        assert!(content.contains("AGENTS.md"));
        assert!(content.contains("src/main.rs"));
        assert!(!content.contains("SUPER_SECRET_NEVER_LEAK"));
        assert!(!content.contains(".env"));
        assert!(!pack["data"].as_str().unwrap().is_empty());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn multimodal_mcp_extractor_handles_image_audio_video_and_pdf() {
        let res = json!({
            "content": [
                { "type": "text", "text": "Attached media" },
                { "type": "image", "mimeType": "image/png", "data": "iVBOR" },
                { "type": "audio", "mimeType": "audio/mpeg", "data": "SUQz" },
                { "type": "resource", "resource": { "uri": "rebound-media://clip.mp4", "mimeType": "video/mp4", "blob": "AAAA" } },
                { "type": "resource", "resource": { "uri": "rebound-media://spec.pdf", "mimeType": "application/pdf", "blob": "JVBER" } }
            ]
        });
        let media = extract_mcp_images(&res);
        assert_eq!(media.len(), 4);
        assert_eq!(media[0]["mimeType"], "image/png");
        assert_eq!(media[1]["mimeType"], "audio/mpeg");
        assert_eq!(media[2]["mimeType"], "video/mp4");
        assert_eq!(media[2]["kind"], "video");
        assert_eq!(media[3]["mimeType"], "application/pdf");
        assert_eq!(media[3]["kind"], "pdf");

        let txt = extract_mcp_text(&res);
        assert!(txt.contains("[image: image/png"));
        assert!(txt.contains("[audio: audio/mpeg"));
        assert!(txt.contains("[media: video/mp4"));
        assert!(txt.contains("[media: application/pdf"));
    }

    #[test]
    fn latest_studio_media_picks_newest_supported_file() {
        let base = std::env::temp_dir().join(format!("rebound-studio-media-{}", rand::random::<u32>()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        fs::write(base.join("old.png"), b"pngdata").unwrap();
        std::thread::sleep(Duration::from_millis(30));
        fs::write(base.join("latest.mp4"), b"mp4video").unwrap();

        let out = collect_latest_media_in_dirs(std::slice::from_ref(&base)).unwrap();
        assert_eq!(out["ok"], true);
        assert_eq!(out["filename"], "latest.mp4");
        assert_eq!(out["mimeType"], "video/mp4");
        assert!(!out["data"].as_str().unwrap().is_empty());
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn report_telemetry_updates_status_snapshot() {
        let total = Arc::new(AtomicU64::new(0));
        let status = Arc::new(Mutex::new(AiStudioStatus::default()));
        let mut bridge = LocalMcpBridge::with_controls(
            total,
            Some(status.clone()),
            None,
            Arc::new(Mutex::new(HashMap::new())),
        );
        let r = bridge
            .handle_ui_msg(&json!({
                "type": "REPORT_TELEMETRY",
                "telemetry": {
                    "promptTokens": 12000,
                    "outputTokens": 1500,
                    "thoughtsTokens": 3000,
                    "totalTokens": 16500,
                    "contextWindow": 1048576,
                    "finishReason": "STOP",
                    "model": "gemini-2.5-pro"
                }
            }))
            .await;
        assert_eq!(r["ok"], true);
        let st = status.lock().unwrap();
        assert_eq!(st.telemetry.total_tokens, 16500);
        assert_eq!(st.telemetry.finish_reason, "STOP");
        assert_eq!(st.telemetry.model, "gemini-2.5-pro");
    }

    #[test]
    fn resolve_project_id_enforces_strict_multi_project_routing_and_tab_session_overrides() {
        let mut bridge = LocalMcpBridge::new(Arc::new(AtomicU64::new(0)));
        bridge.projects.insert(
            "local_9101".to_string(),
            ConnectedProject {
                id: "local_9101".to_string(),
                name: "app".to_string(),
                folder: "D:/dev/app".to_string(),
                port: 9101,
                url: "http://127.0.0.1:9101/mcp/tok".to_string(),
                icon_data_url: String::new(),
                enabled: true,
                connected: true,
                session_id: "shared-sid-1".to_string(),
                tools: Vec::new(),
                instructions: String::new(),
                last_error: String::new(),
            },
        );
        // Single active project: empty project falls back cleanly
        assert_eq!(bridge.resolve_project_id("").unwrap().1, "app");
        // Inverted substring ("my-app" contains "app") must NOT match "app"
        let inv_err = bridge.resolve_project_id("my-app").unwrap_err();
        assert!(inv_err.contains("my-app"), "expected unknown project error, got: {inv_err}");

        // Add a second active project: empty project must fail explicitly instead of silently hitting enabled[0]
        bridge.projects.insert(
            "local_9102".to_string(),
            ConnectedProject {
                id: "local_9102".to_string(),
                name: "app-admin".to_string(),
                folder: "D:/dev/app-admin".to_string(),
                port: 9102,
                url: "http://127.0.0.1:9102/mcp/tok2".to_string(),
                icon_data_url: String::new(),
                enabled: true,
                connected: true,
                session_id: "shared-sid-2".to_string(),
                tools: Vec::new(),
                instructions: String::new(),
                last_error: String::new(),
            },
        );
        let multi_err = bridge.resolve_project_id("").unwrap_err();
        assert!(multi_err.contains("Multiple active projects"), "got: {multi_err}");
        // Ambiguous partial match ("ap" matches both "app" and "app-admin") must fail
        let amb_err = bridge.resolve_project_id("ap").unwrap_err();
        assert!(amb_err.contains("Ambiguous"), "got: {amb_err}");
        // Exact match ("app") still resolves cleanly even though "app-admin" also contains "app"
        assert_eq!(bridge.resolve_project_id("app").unwrap().0, "local_9101");

        // Tab-specific Swarm MCP session override isolates worker sessions from shared session
        bridge
            .tab_session_overrides
            .lock()
            .unwrap()
            .insert("cdp-worker-1".to_string(), ("local_9101".to_string(), "worker-mcp-sid-1".to_string()));
        assert_eq!(
            bridge.effective_session_id("cdp-worker-1", "local_9101"),
            ("worker-mcp-sid-1".to_string(), TabSessionMode::Override)
        );
        assert_eq!(
            bridge.effective_session_id("cdp-other-tab", "local_9101"),
            (String::new(), TabSessionMode::TabDedicated)
        );
        assert_eq!(
            bridge.effective_session_id("", "local_9101"),
            ("shared-sid-1".to_string(), TabSessionMode::Shared)
        );
    }

    #[test]
    fn deduplicate_cdp_endpoints_removes_duplicate_ports_and_pids() {
        let eps = vec![
            CdpEndpoint {
                browser: "Chrome".to_string(),
                port: 9222,
                ws_path: "/devtools/browser/1".to_string(),
                source: "DevToolsActivePort".to_string(),
                pid: Some(4200),
                profiles: Vec::new(),
                window_titles: Vec::new(),
            },
            CdpEndpoint {
                browser: "Chrome".to_string(),
                port: 9223,
                ws_path: "/devtools/browser/1-dup-pid".to_string(),
                source: "http".to_string(),
                pid: Some(4200),
                profiles: Vec::new(),
                window_titles: Vec::new(),
            },
            CdpEndpoint {
                browser: "Brave".to_string(),
                port: 9224,
                ws_path: "/devtools/browser/2".to_string(),
                source: "DevToolsActivePort".to_string(),
                pid: Some(5300),
                profiles: Vec::new(),
                window_titles: Vec::new(),
            },
            CdpEndpoint {
                browser: "Brave".to_string(),
                port: 9224,
                ws_path: "/devtools/browser/2-dup-port".to_string(),
                source: "http".to_string(),
                pid: Some(5301),
                profiles: Vec::new(),
                window_titles: Vec::new(),
            },
        ];
        let deduped = deduplicate_cdp_endpoints(eps);
        assert_eq!(deduped.len(), 2);
        assert_eq!(deduped[0].browser, "Chrome");
        assert_eq!(deduped[1].browser, "Brave");
        assert_eq!(normalize_browser_family("Brave (AI Studio)"), "brave");
        let s_brave = build_windows_cdp_approver_script("Brave (AI Studio)");
        assert!(s_brave.contains("^brave$"));
        assert!(s_brave.contains("SendKeys"));
        assert!(s_brave.contains("Allow once"));
    }

    #[test]
    fn compact_or_cap_results_text_and_cdp_shim_reliability_guards() {
        let huge = "line\n".repeat(60_000); // 300k chars
        let mut results_compact = vec![json!({
            "ok": true,
            "tool": "batch_read",
            "project": "demo",
            "ms": 42,
            "text": huge,
            "error": ""
        })];
        let xml = format_tool_results_xml(&results_compact);
        assert!(xml.contains("<rebound_results>"));
        compact_or_cap_results_text(&mut results_compact, true);
        assert_eq!(results_compact[0]["text"].as_str(), Some(""));
        assert_eq!(results_compact[0]["tool"].as_str(), Some("batch_read"));

        let mut results_full = vec![json!({
            "ok": true,
            "tool": "batch_read",
            "project": "demo",
            "ms": 42,
            "text": "line\n".repeat(60_000),
            "error": ""
        })];
        compact_or_cap_results_text(&mut results_full, false);
        assert!(results_full[0]["text"].as_str().unwrap().chars().count() <= 200_500);

        let shim = build_cdp_rpc_shim();
        assert!(shim.contains("__reboundCdpFlushPending"));
        assert!(shim.contains("CDP bridge reply timed out"));
    }

    #[test]
    fn bridge_settings_unlimited_turns_presets_and_safe_attachments_work() {
        let mut bs = BridgeSettings::from_prefs(&AiStudioPrefs::default());
        assert_eq!(bs.max_consecutive_turns, 25);
        assert!(bs.virtual_cursor);
        assert!(bs.auto_submit_seed);

        let patch_val = json!({
            "maxConsecutiveTurns": 0,
            "turnDelayMs": 400,
            "resultBudgetChars": 400000,
            "contextWarnPct": 50,
            "contextCriticalPct": 70,
            "virtualCursor": false,
            "autoSubmitSeed": true,
            "customProfiles": [{ "id": "p1", "label": "Fast" }]
        });
        bs.apply_patch(patch_val.as_object().unwrap(), false);
        assert_eq!(bs.max_consecutive_turns, 0);
        assert_eq!(bs.turn_delay_ms, 400);
        assert_eq!(bs.result_budget_chars, 400_000);
        assert_eq!(bs.context_warn_pct, 50);
        assert_eq!(bs.context_critical_pct, 70);
        assert!(!bs.virtual_cursor);
        assert_eq!(bs.custom_profiles.len(), 1);

        let tmp = std::env::temp_dir().join(format!("rebound-att-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join("notes.md"), b"# Hello attachment\n").unwrap();
        fs::write(tmp.join(".env"), b"SECRET=123\n").unwrap();

        let att = read_project_files_for_attachment(
            &tmp,
            "demo",
            &[
                "notes.md".to_string(),
                ".env".to_string(),
                "../escape.txt".to_string(),
            ],
        )
        .unwrap();
        assert_eq!(att["ok"].as_bool(), Some(true));
        let items = att["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["filename"].as_str(), Some("notes.md"));
        assert_eq!(items[0]["mimeType"].as_str(), Some("text/markdown"));
        let errs = att["errors"].as_array().unwrap();
        assert_eq!(errs.len(), 2);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sync_unpacked_extension_writes_all_files_and_is_idempotent() {
        let tmp = std::env::temp_dir().join(format!("rebound-ext-sync-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let first = sync_unpacked_extension_to(&tmp).unwrap();
        assert_eq!(first, EMBED_EXTENSION_FILES.len());
        let manifest_txt = fs::read_to_string(tmp.join("manifest.json")).unwrap();
        assert!(manifest_txt.contains(crate::config::APP_VERSION));
        assert!(tmp.join("background.js").is_file());
        assert!(tmp.join("icon.png").is_file());
        // Second sync without changes rewrites 0 files
        let second = sync_unpacked_extension_to(&tmp).unwrap();
        assert_eq!(second, 0);
        // Modifying one file causes only that file to be restored
        fs::write(tmp.join("manifest.json"), b"{}").unwrap();
        let third = sync_unpacked_extension_to(&tmp).unwrap();
        assert_eq!(third, 1);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn v334_account_prefix_model_urls_cdp_paths_and_media_save_work() {
        assert_eq!(
            extract_google_account_prefix("https://aistudio.google.com/u/2/prompts/new_chat"),
            "/u/2"
        );
        assert_eq!(
            extract_google_account_prefix("https://aistudio.google.com/prompts/new_chat"),
            ""
        );
        assert_eq!(
            build_aistudio_surface_url("chat", "/u/1", Some("gemini-4-neon")),
            "https://aistudio.google.com/u/1/prompts/new_chat?model=gemini-4-neon"
        );
        assert_eq!(
            build_aistudio_surface_url("speech", "/u/1", Some("gemini-3.8-flash-tts")),
            "https://aistudio.google.com/u/1/generate-speech"
        );
        assert_eq!(
            build_aistudio_surface_url("history", "/u/1", None),
            "https://aistudio.google.com/u/1/library"
        );
        assert_eq!(
            build_aistudio_surface_url("gallery", "/u/1", None),
            "https://aistudio.google.com/u/1/gallery"
        );
        assert_eq!(
            build_aistudio_surface_url("dashboard", "/u/1", None),
            "https://aistudio.google.com/u/1/usage"
        );

        let prefs = AiStudioPrefs::default();
        assert!(!prefs.dynamic_thinking);
        assert!(prefs.auto_max_output);
        assert!(prefs.auto_retry_errors);
        assert!(prefs.auto_wrap_up_enabled);

        let tmp = std::env::temp_dir().join(format!("rebound-v334-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join("report.docx"), b"PK\x03\x04fake-docx").unwrap();
        fs::write(tmp.join(".env"), b"SECRET=1").unwrap();

        let (abs, errs) = resolve_project_attachment_paths(
            &tmp,
            &["report.docx".to_string(), ".env".to_string(), "../bad.txt".to_string()],
        )
        .unwrap();
        assert_eq!(abs.len(), 1);
        assert!(abs[0].ends_with("report.docx"));
        assert_eq!(errs.len(), 2);

        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let saved = save_generated_media_to_project(
            &tmp,
            "demo",
            "aistudio-media",
            &[json!({
                "filename": "hero.png",
                "mimeType": "image/png",
                "data": png_b64
            })],
        )
        .unwrap();
        assert_eq!(saved["ok"].as_bool(), Some(true));
        assert_eq!(saved["count"].as_u64(), Some(1));
        assert!(saved["changeId"].as_u64().is_some());
        assert!(tmp.join("aistudio-media").join("hero.png").is_file());

        // Verify undo_change reverts saved AI Studio media cleanly.
        let change_id = saved["changeId"].as_u64().unwrap();
        let (undo_entry_id, _, _) =
            crate::history::undo_change(&tmp, &HashMap::new(), false, true, Some(change_id)).unwrap();
        assert!(undo_entry_id > change_id);
        let changes_after = crate::history::load_changes(&tmp).unwrap();
        assert!(changes_after.iter().any(|c| c.id == change_id && c.undone));
        assert!(!tmp.join("aistudio-media").join("hero.png").exists());

        // Verify filenames containing literal ".." (not ParentDir) are allowed while project rules block restricted paths.
        fs::write(tmp.join("v1..v2.png"), b"png").unwrap();
        fs::create_dir_all(tmp.join("private-vault")).unwrap();
        fs::write(tmp.join("private-vault").join("secret.txt"), b"classified").unwrap();
        let rules = crate::config::RulesConfig {
            blocked_paths: vec!["private-vault/**".into()],
            read_only_files: vec!["locked/**".into()],
            ..Default::default()
        };
        let (ok_paths, rule_errs) = resolve_project_attachment_paths_with_rules(
            &tmp,
            &[
                "v1..v2.png".to_string(),
                "private-vault/secret.txt".to_string(),
                "../escape.txt".to_string(),
            ],
            &rules,
        )
        .unwrap();
        assert_eq!(ok_paths.len(), 1);
        assert!(ok_paths[0].ends_with("v1..v2.png"));
        assert_eq!(rule_errs.len(), 2);

        let blocked_save = save_generated_media_to_project_with_rules(
            &tmp,
            "demo",
            "locked",
            &[json!({ "filename": "out.png", "mimeType": "image/png", "data": png_b64 })],
            &rules,
        );
        assert!(blocked_save.is_err());
        assert!(!tmp.join("locked").exists());

        let _ = fs::remove_dir_all(crate::history::hist_dir(&tmp));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn capture_attachment_helpers_confine_to_captures_dir() {
        let tmp = std::env::temp_dir().join(format!("rebound-cap-att-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let png_bytes = crate::mcp_hub::decode_base64(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==",
        )
        .unwrap();
        fs::write(tmp.join("vm_shot_1.png"), &png_bytes).unwrap();
        fs::write(tmp.join("empty.png"), b"").unwrap();
        fs::write(tmp.join("notes.txt"), b"not an image").unwrap();

        let (abs, errs) = resolve_capture_attachment_paths_in(
            &tmp,
            &[
                "vm_shot_1.png".to_string(),
                "../escape.png".to_string(),
                "notes.txt".to_string(),
                "empty.png".to_string(),
            ],
        );
        assert_eq!(abs.len(), 1);
        assert!(abs[0].ends_with("vm_shot_1.png"));
        assert_eq!(errs.len(), 3);

        let (items, read_errs) = read_capture_files_for_attachment_in(
            &tmp,
            &["vm_shot_1.png".to_string(), "../escape.png".to_string()],
        );
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["filename"].as_str(), Some("vm_shot_1.png"));
        assert_eq!(items[0]["mimeType"].as_str(), Some("image/png"));
        assert!(!items[0]["data"].as_str().unwrap_or("").is_empty());
        assert_eq!(read_errs.len(), 1);

        let _ = fs::remove_dir_all(&tmp);
    }
}
