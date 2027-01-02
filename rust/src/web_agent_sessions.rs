use std::collections::{HashMap, HashSet};
use crate::mcp::conversation::conversation_key;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};

use crate::aistudio::normalize_browser_family;
use crate::aistudio::ws::{
    probe_ui_ext_clients, send_ui_ext_command, CdpSessionClient as CdpClient,
};
use crate::aistudio::{cdp_endpoints_on_port, discover_cdp_endpoints, CdpEndpoint};
use crate::config::RulesConfig;

mod identity;
mod profiles;
pub use identity::where_tabs_open;
pub use profiles::{agent_profile, page_profiles, profile_names};

pub const MAX_CONCURRENT_CHILDREN: usize = 3;
pub const MAX_SPAWN_DEPTH: u8 = 1;
pub const DEFAULT_EFFORT: &str = "high";
pub const DEFAULT_CHILD_MAX_TURNS: u32 = 8;
pub const MAX_PROMPT_CHARS: usize = 16_000;
pub const SOFT_PROMPT_WARN_CHARS: usize = 6_000;

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AutoContinueConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_turns: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_allow: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub continue_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_preset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_delay_sec: Option<u32>,
}

impl AutoContinueConfig {
    pub fn is_empty(&self) -> bool {
        self.enabled.is_none()
            && self.max_turns.is_none()
            && self.auto_allow.is_none()
            && self.continue_mode.is_none()
            && self.prompt_preset.is_none()
            && self.min_delay_sec.is_none()
    }

    pub fn to_js_payload(&self) -> Value {
        let mut obj = serde_json::Map::new();
        if let Some(v) = self.enabled {
            obj.insert("enabled".into(), json!(v));
        }
        if let Some(v) = self.max_turns {
            obj.insert("maxConsecutive".into(), json!(v));
            obj.insert("maxTurns".into(), json!(v));
        }
        if let Some(v) = self.auto_allow {
            obj.insert("autoAllow".into(), json!(v));
        }
        if let Some(ref v) = self.continue_mode {
            obj.insert("continueMode".into(), json!(v));
        }
        if let Some(ref v) = self.prompt_preset {
            obj.insert("promptPreset".into(), json!(v));
        }
        if let Some(v) = self.min_delay_sec {
            obj.insert("minDelaySec".into(), json!(v));
        }
        Value::Object(obj)
    }
}

pub fn parse_auto_continue_config(
    args: &Value,
    is_spawn: bool,
    has_seed_prompt: bool,
) -> Result<AutoContinueConfig> {
    let explicit_enabled = args.get("auto_continue").and_then(|v| v.as_bool());
    let max_turns = if let Some(raw) = args.get("max_turns") {
        if raw.is_null() {
            None
        } else if let Some(n) = raw.as_u64() {
            Some((n.min(5000)) as u32)
        } else {
            bail!("Invalid 'max_turns' (expected integer 0..5000 where 0 = unlimited)");
        }
    } else {
        None
    };
    let explicit_auto_allow = args.get("auto_allow").and_then(|v| v.as_bool());
    let continue_mode = if let Some(raw) = args
        .get("continue_mode")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let low = raw.to_ascii_lowercase();
        match low.as_str() {
            "until_done" | "cues_only" => Some(low),
            other => bail!("Invalid 'continue_mode' '{other}' (expected: until_done, cues_only)"),
        }
    } else {
        None
    };
    let prompt_preset = if let Some(raw) = args
        .get("prompt_preset")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let low = raw.to_ascii_lowercase();
        match low.as_str() {
            "general" | "dev" => Some(low),
            other => bail!("Invalid 'prompt_preset' '{other}' (expected: general, dev)"),
        }
    } else {
        None
    };
    let min_delay_sec = if let Some(raw) = args.get("min_delay_sec") {
        if raw.is_null() {
            None
        } else if let Some(n) = raw.as_u64() {
            Some((n.min(300)) as u32)
        } else {
            bail!("Invalid 'min_delay_sec' (expected integer 0..300)");
        }
    } else {
        None
    };

    let one_shot = args
        .get("one_shot")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let enabled = if one_shot {
        Some(false)
    } else if let Some(b) = explicit_enabled {
        Some(b)
    } else if is_spawn {
        if max_turns == Some(1) {
            // Single-turn task explicitly estimated at 1 turn -> no multi-turn auto-continuation needed.
            Some(false)
        } else if has_seed_prompt || max_turns.is_some() {
            // Autonomous worker spawned with a task or turn budget -> enable Auto-Continue by default.
            Some(true)
        } else {
            None
        }
    } else {
        None
    };

    let eff_max_turns = if one_shot {
        Some(1)
    } else if max_turns.is_some() {
        max_turns
    } else if is_spawn && enabled == Some(true) {
        Some(DEFAULT_CHILD_MAX_TURNS)
    } else {
        None
    };

    let eff_auto_allow = if one_shot {
        Some(false)
    } else if explicit_auto_allow.is_some() {
        explicit_auto_allow
    } else if is_spawn && enabled == Some(true) {
        Some(true)
    } else {
        None
    };

    Ok(AutoContinueConfig {
        enabled,
        max_turns: eff_max_turns,
        auto_allow: eff_auto_allow,
        continue_mode,
        prompt_preset,
        min_delay_sec,
    })
}

pub fn resolve_require_max_effort(effort: &str, explicit: Option<bool>) -> bool {
    if let Some(v) = explicit {
        return v;
    }
    matches!(effort, "high" | "max" | "xhigh")
}

fn browser_matches_filter(tab_browser: &str, filter: &str) -> bool {
    let fq = filter.trim().to_ascii_lowercase();
    if fq.is_empty() || fq == "auto" {
        return true;
    }
    let tb = tab_browser.trim().to_ascii_lowercase();
    if tb.contains(&fq) {
        return true;
    }
    let fam_f = normalize_browser_family(&fq);
    let fam_t = normalize_browser_family(&tb);
    !fam_f.is_empty() && fam_f != "auto" && fam_f == fam_t
}

const HTTPS_SCHEME: &str = "https";
const GEMINI_HOST: &str = "gemini.google.com";
const CLAUDE_HOST: &str = "claude.ai";
const AISTUDIO_HOST: &str = "aistudio.google.com";
const CHATGPT_HOST: &str = "chatgpt.com";
const DEEPSEEK_HOST: &str = "chat.deepseek.com";
const QWEN_HOST: &str = "chat.qwen.ai";

#[derive(Debug, Clone, Default)]
pub struct WebSessionContext {
    pub session_id: String,
    pub session_title: String,
    pub project_name: String,
    pub project_slug: String,
    pub client_name: String,
    pub foreground_browser: String,
    pub project_root: PathBuf,
    pub rules: RulesConfig,
    pub skip_jail: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebSurfaceKind {
    GeminiWeb,
    ClaudeWeb,
    AiStudio,
    ChatGpt,
    DeepSeek,
    Qwen,
}

impl WebSurfaceKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::GeminiWeb => "gemini_web",
            Self::ClaudeWeb => "claude_web",
            Self::AiStudio => "ai_studio",
            Self::ChatGpt => "chatgpt",
            Self::DeepSeek => "deepseek",
            Self::Qwen => "qwen",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "gemini" | "gemini_web" | "gemini-web" | "gemini.google.com" => Some(Self::GeminiWeb),
            "claude" | "claude_web" | "claude-web" | "claude.ai" => Some(Self::ClaudeWeb),
            "aistudio" | "ai_studio" | "ai-studio" | "aistudio.google.com" => Some(Self::AiStudio),
            "chatgpt" | "chatgpt.com" | "openai" => Some(Self::ChatGpt),
            "deepseek" | "deepseek_web" | "deepseek-web" | "chat.deepseek.com" => Some(Self::DeepSeek),
            "qwen" | "qwen_web" | "qwen-web" | "chat.qwen.ai" => Some(Self::Qwen),
            _ => None,
        }
    }

    pub fn from_client_name(client_name: &str) -> Option<Self> {
        let low = client_name.trim().to_ascii_lowercase();
        if low.is_empty() {
            return None;
        }
        if low.contains("aistudio") || low.contains("ai studio") {
            Some(Self::AiStudio)
        } else if low.contains("gemini") {
            Some(Self::GeminiWeb)
        } else if low.contains("claude") {
            Some(Self::ClaudeWeb)
        } else if low.contains("chatgpt") || low.contains("openai") {
            Some(Self::ChatGpt)
        } else if low.contains("deepseek") {
            Some(Self::DeepSeek)
        } else if low.contains("qwen") {
            Some(Self::Qwen)
        } else {
            None
        }
    }

    pub fn is_chat_agent_bridge(&self) -> bool {
        matches!(self, Self::DeepSeek | Self::Qwen)
    }
}

#[derive(Debug, Clone, Default)]
pub struct CdpTab {
    pub target_id: String,
    pub browser_context_id: String,
    pub title: String,
    pub url: String,
    pub surface: Option<WebSurfaceKind>,
    pub cdp_port: u16,
    pub browser: String,
    pub account_label: String,
    pub streaming: Option<bool>,
    pub visible: Option<bool>,
    pub has_focus: Option<bool>,
    pub mentions_project: bool,
    pub mcp_connector: String,
    pub match_score: i32,
}

#[derive(Debug, Clone)]
pub struct SpawnedChild {
    pub target_id: String,
    pub browser_context_id: String,
    pub surface: WebSurfaceKind,
    pub url: String,
    pub model: String,
    pub effort: String,
    pub auto_continue: Option<bool>,
    pub max_turns: Option<u32>,
    pub cdp_port: u16,
    pub parent_target_id: String,
    pub parent_session: String,
    pub depth: u8,
    pub role: String,
    pub created_at_ms: u64,
}

#[derive(Default)]
pub struct WebSessionRegistry {
    children: HashMap<String, SpawnedChild>,
    opening: usize, // spawns under way: they already count
}

/// Place kept for a child while its tab opens; given back if the spawn fails.
struct SpawnSlot {
    used: bool,
}

impl SpawnSlot {
    fn reserve(depth: u8) -> Result<Self> {
        let mut reg = registry().lock().unwrap();
        reg.can_spawn(depth)?;
        reg.opening += 1;
        Ok(Self { used: false })
    }

    fn register(mut self, child: SpawnedChild) {
        let mut reg = registry().lock().unwrap();
        self.used = true;
        reg.opening -= 1;
        reg.register(child);
    }
}

impl Drop for SpawnSlot {
    fn drop(&mut self) {
        if !self.used {
            registry().lock().unwrap().opening -= 1;
        }
    }
}

/// Depth of a new child: at least the one recorded for the tab it is opened from.
fn spawn_depth(args: &Value, parent: Option<&str>) -> u8 {
    let asked = args["parent_depth"].as_u64().unwrap_or(0).min(u64::from(u8::MAX)) as u8;
    let known = parent
        .and_then(|p| registry().lock().unwrap().get(p))
        .map_or(0, |c| c.depth);
    asked.max(known)
}

impl WebSessionRegistry {
    pub fn can_spawn(&self, depth: u8) -> Result<()> {
        if depth >= MAX_SPAWN_DEPTH {
            bail!(
                "Spawn depth limit reached (depth={depth}, max={MAX_SPAWN_DEPTH}): child web sessions cannot spawn grandchildren."
            );
        }
        if self.children.len() + self.opening >= MAX_CONCURRENT_CHILDREN {
            let ids: Vec<String> = self.children.keys().cloned().collect();
            bail!(
                "Concurrent child web session limit reached ({}/{}). Close an existing child tab first (active: {}).",
                self.children.len() + self.opening,
                MAX_CONCURRENT_CHILDREN,
                ids.join(", ")
            );
        }
        Ok(())
    }

    pub fn register(&mut self, child: SpawnedChild) {
        self.children.insert(child.target_id.clone(), child);
    }

    pub fn update_config(
        &mut self,
        target_id: &str,
        model: Option<&str>,
        effort: Option<&str>,
        auto_cfg: Option<&AutoContinueConfig>,
    ) {
        if let Some(c) = self.children.get_mut(target_id) {
            if let Some(m) = model.filter(|s| !s.trim().is_empty()) {
                c.model = m.trim().to_string();
            }
            if let Some(e) = effort.filter(|s| !s.trim().is_empty()) {
                c.effort = e.trim().to_string();
            }
            if let Some(ac) = auto_cfg {
                if let Some(en) = ac.enabled {
                    c.auto_continue = Some(en);
                }
                if let Some(mt) = ac.max_turns {
                    c.max_turns = Some(mt);
                }
            }
        }
    }

    pub fn remove(&mut self, target_id: &str) -> Option<SpawnedChild> {
        self.children.remove(target_id)
    }

    pub fn contains(&self, target_id: &str) -> bool {
        self.children.contains_key(target_id)
    }

    pub fn get(&self, target_id: &str) -> Option<SpawnedChild> {
        self.children.get(target_id).cloned()
    }

    pub fn id_set(&self) -> HashSet<String> {
        self.children.keys().cloned().collect()
    }

    /// Forgets the children whose tab is closed, among the browsers that really gave their tabs.
    pub fn prune_closed(
        &mut self,
        open_target_ids: &HashSet<String>,
        ext_clients: &HashSet<String>,
        cdp_ports: &HashSet<u16>,
    ) {
        self.children.retain(|tid, c| {
            open_target_ids.contains(tid)
                || match ext_client_id_from_target(tid) {
                    Some(cid) => !ext_clients.contains(&cid),
                    None => !cdp_ports.contains(&c.cdp_port),
                }
        });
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

/// The role asked for, numbered when a worker already has it: it is the name this agent signs its
/// calls with, so two workers never share one.
fn free_role(wanted: &str) -> String {
    let base = match wanted.trim() {
        "" => "worker",
        w => w,
    };
    let reg = registry().lock().unwrap();
    let taken = |name: &str| reg.children.values().any(|c| conversation_key(&c.role) == conversation_key(name));
    if !taken(base) {
        return base.to_string();
    }
    (2..).map(|n| format!("{base} {n}")).find(|name| !taken(name)).unwrap_or_default()
}

/// The tab rebound-mcp opened for this agent, if it did.
pub fn tab_of_agent(name: &str) -> Option<String> {
    let key = conversation_key(name);
    let reg = registry().lock().unwrap();
    let child = reg.children.values().find(|c| !key.is_empty() && conversation_key(&c.role) == key)?;
    Some(child.target_id.clone())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn detect_surface_kind(url: &str) -> Option<WebSurfaceKind> {
    let parsed = url::Url::parse(url).ok()?;
    if parsed.scheme() != "https" {
        return None;
    }
    let host = parsed.host_str()?;
    [
        (AISTUDIO_HOST, WebSurfaceKind::AiStudio),
        (GEMINI_HOST, WebSurfaceKind::GeminiWeb),
        (CLAUDE_HOST, WebSurfaceKind::ClaudeWeb),
        (CHATGPT_HOST, WebSurfaceKind::ChatGpt),
        (DEEPSEEK_HOST, WebSurfaceKind::DeepSeek),
        (QWEN_HOST, WebSurfaceKind::Qwen),
    ]
    .into_iter()
    .find(|(h, _)| host.strip_prefix("www.").unwrap_or(host) == *h)
    .map(|(_, surface)| surface)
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
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.query_pairs().find(|(k, _)| k == "authuser").map(|(_, v)| v.into_owned()))
        .filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()))
        .map(|n| format!("/u/{n}"))
        .unwrap_or_default()
}

/// Account Shield key of a tab: browser, site and account, like the key the page itself reports.
/// Never the window: it changes at every restart.
fn account_guard_profile(browser: &str, url: &str) -> String {
            let host = url::Url::parse(url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
    let account = extract_google_account_prefix(url);
    let account = account.strip_prefix("/u/").map_or("default".to_string(), |n| format!("u{n}"));
    format!("{}:{host}:{account}", normalize_browser_family(browser))
}

/// Google account of a new chat: the one asked for, else the parent tab's.
fn spawn_account_prefix(args: &Value, parent: Option<&CdpTab>) -> String {
    args["account_prefix"]
        .as_str()
        .map(str::trim)
        .filter(|s| s.starts_with("/u/"))
        .map(String::from)
        .or_else(|| parent.map(|t| extract_google_account_prefix(&t.url)))
        .unwrap_or_default()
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

pub fn is_junk_ui_token(raw: &str) -> bool {
    let low = raw.trim().to_ascii_lowercase();
    if low.is_empty() {
        return true;
    }
    matches!(
        low.as_str(),
        "more_vert"
            | "more_horiz"
            | "refresh"
            | "sync"
            | "menu"
            | "close"
            | "expand_more"
            | "expand_less"
            | "keyboard_arrow_down"
            | "keyboard_arrow_up"
            | "arrow_drop_down"
            | "settings"
            | "tune"
            | "add"
            | "mic"
            | "send"
            | "stop"
    ) || low.chars().all(|c| !c.is_ascii_alphanumeric())
}

pub fn is_high_effort_label(label: &str) -> bool {
    if is_junk_ui_token(label) {
        return false;
    }
    let low = label.to_lowercase();
    let has = |set: &[&str]| low.split(|c: char| !c.is_alphanumeric()).any(|w| set.contains(&w));
    !has(&["off", "false", "unchecked", "disabled", "low", "medium", "minimal"])
        && has(&["high", "xhigh", "max", "extended", "deep", "deepthink", "pro", "thinking", "neon", "on", "true"])
}

/// Effort to use for a `send` without any: the one the child was opened with, not the default.
fn send_effort(
    explicit: Option<&str>,
    default_effort: &str,
    require_default: bool,
    require_arg: Option<bool>,
    child: Option<&SpawnedChild>,
) -> (String, bool) {
    match child.map(|c| c.effort.as_str()).filter(|s| !s.is_empty()) {
        Some(eff) if explicit.is_none() => (eff.to_string(), resolve_require_max_effort(eff, require_arg)),
        _ => (default_effort.to_string(), require_default),
    }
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
        WebSurfaceKind::DeepSeek => format!("{HTTPS_SCHEME}://{DEEPSEEK_HOST}/"),
        WebSurfaceKind::Qwen => format!("{HTTPS_SCHEME}://{QWEN_HOST}/"),
    }
}

/// Validates and normalizes an outgoing prompt before injecting it into a web chat composer.
/// Enforces a hard upper bound (`MAX_PROMPT_CHARS`) to avoid freezing/truncating rich web editors
/// (Lexical, Quill, ProseMirror) and returns an optional conciseness warning above `SOFT_PROMPT_WARN_CHARS`.
pub fn validate_and_normalize_prompt(prompt: &str) -> Result<(String, Option<String>)> {
    let trimmed = prompt.trim();
    if trimmed.is_empty() {
        bail!("Prompt is empty.");
    }
    let normalized = trimmed.replace("\r\n", "\n");
    let mut collapsed = String::with_capacity(normalized.len());
    let mut consecutive_newlines = 0usize;
    for ch in normalized.chars() {
        if ch == '\n' {
            consecutive_newlines += 1;
            if consecutive_newlines <= 3 {
                collapsed.push(ch);
            }
        } else {
            consecutive_newlines = 0;
            collapsed.push(ch);
        }
    }
    let char_len = collapsed.chars().count();
    if char_len > MAX_PROMPT_CHARS {
        bail!(
            "Prompt too long ({char_len} chars, max {MAX_PROMPT_CHARS}). Keep delegated prompts concise: pass file paths/line ranges or write bulky context to a project file and instruct the worker to read it via batch_read."
        );
    }
    let warn = if char_len > SOFT_PROMPT_WARN_CHARS {
        Some(format!(
            "Prompt is fairly long ({char_len} chars; recommended <= {SOFT_PROMPT_WARN_CHARS}). Prefer passing file paths and goals rather than pasting large blocks."
        ))
    } else {
        None
    };
    Ok((collapsed, warn))
}

/// Reads and formats project-relative files into a compact inline context bundle for 1-shot
/// DeepThink/reasoning consultations, strictly enforcing project jail and secret-file rules.
pub fn build_bundle_context_block(
    ctx: &WebSessionContext,
    raw_paths: &[String],
    max_bundle_chars: usize,
) -> Result<(String, Vec<String>)> {
    if raw_paths.is_empty() {
        return Ok((String::new(), Vec::new()));
    }
    if ctx.project_root.as_os_str().is_empty() {
        bail!("bundle_paths requires an active project root");
    }
    let resolved = crate::security::resolve_browser_upload_paths(
        &ctx.project_root,
        &ctx.rules,
        raw_paths,
        ctx.skip_jail,
    )?;
    let budget = max_bundle_chars.max(600);
    let per_file_cap = (budget / resolved.len().max(1)).clamp(500, 5_000);
    let mut blocks = Vec::new();
    let mut bundled = Vec::new();
    let mut used_chars = 0usize;

    for (rel, abs) in resolved {
        let bytes = std::fs::read(&abs).with_context(|| format!("Failed to read bundled file: {rel}"))?;
        let text = String::from_utf8_lossy(&bytes);
        let mut snippet: String = text.chars().take(per_file_cap).collect();
        let was_truncated = text.chars().count() > per_file_cap;
        if was_truncated {
            snippet.push_str("\n... [truncated]");
        }
        let block = format!("=== FILE: {rel} ===\n```\n{snippet}\n```");
        let b_len = block.chars().count();
        if used_chars + b_len > budget && !blocks.is_empty() {
            break;
        }
        used_chars += b_len + 2;
        bundled.push(rel);
        blocks.push(block);
    }

    if blocks.is_empty() {
        return Ok((String::new(), Vec::new()));
    }
    Ok((
        format!(
            "[Pre-bundled project context ({} file(s)) — no extra file reads needed]\n\n{}",
            bundled.len(),
            blocks.join("\n\n")
        ),
        bundled,
    ))
}

/// Automatically arms spawned DeepSeek / Qwen workers with a compact inline `<rebound_call>`
/// tool protocol preamble scoped to the caller's project so they can use local MCP tools
/// on turn 1 without manual prompt injection.
pub fn arm_chat_agent_spawn_prompt(surface: WebSurfaceKind, prompt: &str, project_name: &str) -> String {
    let clean = prompt.trim();
    if !surface.is_chat_agent_bridge() || clean.is_empty() || clean.contains("<!-- REBOUND_MCP_START -->") {
        return clean.to_string();
    }
    let proj = project_name.trim();
    let proj_label = if proj.is_empty() { "project" } else { proj };
    format!(
        "<!-- REBOUND_MCP_START -->\n<!-- REBOUND_CHAT_ARMED:{proj_label} -->\n[rebound-mcp bridge active] Project: {proj_label}\nCall local tools by emitting ONE <rebound_call> block wrapping strict JSON inside a ```json fence, then STOP immediately (never invent <rebound_results>):\n<rebound_call>\n```json\n{{\"project\":\"{proj_label}\",\"tool\":\"batch_read\",\"arguments\":{{\"calls\":[{{\"tool\":\"list_directory\",\"arguments\":{{}}}}]}}}}\n```\n</rebound_call>\nThought-Bridge: Rebound reads your DeepThink/thinking trace live (it prefetches read-only <rebound_call> blocks drafted while thinking and can recover a forgotten call from thoughts with user approval on writes). Prefer visible reply for multi-turn calls.\nCore tools (*=req): batch_read(calls*); read_file(path*,offset,limit); search_files(query*,path,glob); find_files(pattern*,path); list_directory(path); edit_file(path*,old_text,new_text,edits); write_file(path*,content*); apply_patch(patch*); execute_command(command*); git_status(); git_diff(path); plan_manage(action*); batch(calls*). Call tool \"rebound_help\" with {{\"query\":\"<name>\"}} for more tools.\nRules: Always include \"project\":\"{proj_label}\". Group reads into batch_read & edits into batch. Read AGENTS.md first if present. When done, reply normally and end with [REBOUND_DONE] (or [REBOUND_ASK] if blocked).\n<!-- REBOUND_MCP_END -->\n\n{clean}"
    )
}

/// Prepares the initial prompt for a spawned worker across ALL supported surfaces:
/// 1. Enforces prompt length bounds (`validate_and_normalize_prompt`).
/// 2. Prepends a compact worker-autonomy banner so the child agent explicitly knows whether
///    Auto-Continue is active, its turn budget, and that hitting a per-turn tool-call cap
///    will be continued automatically (never emitting `[REBOUND_DONE]` on partial progress).
/// 3. In 1-shot DeepThink mode (`one_shot` or `auto_continue=false` + `max_turns=1`), explicitly
///    informs the model that Rebound reads BOTH its full thinking/reasoning trace (`lastThought`)
///    and its final reply (`lastReply`) with zero automated follow-up turns, and avoids injecting
///    multi-turn `<rebound_call>` ping-pong loops on DeepSeek/Qwen.
pub fn prepare_spawn_worker_prompt(
    surface: WebSurfaceKind,
    prompt: &str,
    project_name: &str,
    role: &str,
    auto_cfg: &AutoContinueConfig,
    one_shot: bool,
) -> Result<(String, Option<String>)> {
    let (clean, warn) = validate_and_normalize_prompt(prompt)?;
    let role_label = if role.trim().is_empty() { "worker" } else { role.trim() };
    let already_contextualized = clean.contains("[Rebound Worker")
        || clean.contains("<!-- REBOUND_WORKER_CTX -->");
    let is_single_turn = one_shot
        || (auto_cfg.enabled == Some(false) && auto_cfg.max_turns.unwrap_or(1) <= 1);
    let with_autonomy = if already_contextualized {
        clean
    } else if auto_cfg.enabled == Some(true) && !one_shot {
        let budget_label = match auto_cfg.max_turns {
            Some(0) => "unlimited".to_string(),
            Some(n) => format!("{n} turns"),
            None => format!("{DEFAULT_CHILD_MAX_TURNS} turns"),
        };
        format!(
            "[Rebound Worker ({role_label}) | Auto-Continue ON ({budget_label}): if you hit a per-turn tool-call limit, output a brief checkpoint WITHOUT [REBOUND_DONE]/[REBOUND_ASK] — you will be auto-continued automatically. Batch reads via batch_read & writes via batch. End with [REBOUND_DONE] only when completely done, [REBOUND_WAIT:30s] if waiting, or [REBOUND_ASK] if blocked.]\n\n{clean}"
        )
    } else if is_single_turn {
        let proj = project_name.trim();
        let proj_label = if proj.is_empty() { "project" } else { proj };
        let thought_action_note = if surface.is_chat_agent_bridge() {
            format!(
                " Zero automated chat replies will be sent back to this tab. If you want local changes applied without a chat loop, you may emit ONE <rebound_call> (apply_patch/edit_file/write_files/batch for project \"{proj_label}\") inside your thinking trace OR final reply — Rebound's Thought-Bridge reads it so the user/orchestrator can execute it locally with 0 reply."
            )
        } else {
            String::new()
        };
        format!(
            "[Rebound Worker ({role_label}) | 1-Shot DeepThink Mode (Auto-Continue OFF, 1 turn): Rebound reads BOTH your full thinking/reasoning trace and your final reply. Use your thinking trace freely for deep analysis, edge cases, and trade-offs, then deliver your complete verdict/patch in one response and end with [REBOUND_DONE].{thought_action_note}]\n\n{clean}"
        )
    } else {
        clean
    };
    // These sites call the tools themselves; on the others the bridge already knows its tab.
    let signs_its_calls = matches!(surface, WebSurfaceKind::GeminiWeb | WebSurfaceKind::ClaudeWeb | WebSurfaceKind::ChatGpt);
    let with_autonomy = if signs_its_calls {
        format!("[In every rebound-mcp tool call, pass conversation=\"{role_label}\".]\n{with_autonomy}")
    } else {
        with_autonomy
    };
    let final_prompt = if is_single_turn && surface.is_chat_agent_bridge() {
        with_autonomy
    } else {
        arm_chat_agent_spawn_prompt(surface, &with_autonomy, project_name)
    };
    Ok((final_prompt, warn))
}

/// Normalizes a raw Gemini Web MCP connector name (e.g. `"Rebound Mcp/video-of-trois"`,
/// `"@Rebound Mcp/easy-mcp"`, `"Connecting to Rebound Mcp/easy-mcp"`) into an `@...` mention
/// that Gemini Web's Quill inline-chip parser turns into an active `custom_mcp__...` tool chip.
pub fn normalize_gemini_mcp_mention(raw: &str) -> Option<String> {
    let mut s = raw.trim().replace('\u{FEFF}', "");
    s = s.trim_start_matches('@').trim().to_string();
    for prefix in ["connecting to ", "connect\u{00e9} \u{00e0} ", "connecte a "] {
        if s.to_ascii_lowercase().starts_with(prefix) {
            s = s[prefix.len()..].trim().to_string();
        }
    }
    let clean = s
        .trim_end_matches(|c: char| matches!(c, '.' | ',' | ';' | ':' | '!' | '?'))
        .trim();
    if clean.is_empty() {
        return None;
    }
    Some(format!("@{clean}"))
}

/// Builds an ordered, deduplicated list of `@Rebound Mcp/<name>` mention candidates for a
/// spawned Gemini Web worker: prefers the exact connector chip observed on the parent tab,
/// then falls back to `project_slug`, `project_name`, and the known `rebound-mcp` <-> `easy-mcp` alias.
pub fn build_gemini_mcp_mention_candidates(
    parent_connector: Option<&str>,
    project_slug: &str,
    project_name: &str,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut push_mention = |raw: &str| {
        if let Some(m) = normalize_gemini_mcp_mention(raw) {
            let key = m.to_ascii_lowercase();
            if seen.insert(key) {
                out.push(m);
            }
        }
    };

    // The parent tab may be bound to another project: its worker would then write there.
    if let Some(pc) = parent_connector.map(str::trim).filter(|s| !s.is_empty()) {
        if classify_mcp_connector_for_project(pc, project_slug, project_name) != ConnectorProjectMatch::OtherProject {
            push_mention(pc);
        }
    }
    let slug = project_slug.trim();
    if !slug.is_empty() {
        push_mention(&format!("Rebound Mcp/{slug}"));
    }
    let pname = project_name.trim();
    if !pname.is_empty() && !pname.eq_ignore_ascii_case(slug) {
        push_mention(&format!("Rebound Mcp/{pname}"));
    }
    if slug.eq_ignore_ascii_case("rebound-mcp") || pname.eq_ignore_ascii_case("rebound-mcp") {
        push_mention("Rebound Mcp/easy-mcp");
    } else if slug.eq_ignore_ascii_case("easy-mcp") || pname.eq_ignore_ascii_case("easy-mcp") {
        push_mention("Rebound Mcp/rebound-mcp");
    }
    out
}

/// Returns true if `prompt` already starts with a Gemini Web MCP `@mention` (such as
/// `@Rebound Mcp/<project>`), avoiding duplicate connector mentions.
pub fn prompt_has_leading_gemini_mcp_mention(prompt: &str) -> bool {
    let trimmed = prompt.trim_start();
    if !trimmed.starts_with('@') {
        return false;
    }
    let head_low: String = trimmed.chars().take(64).collect::<String>().to_ascii_lowercase();
    head_low.starts_with("@rebound mcp/")
        || head_low.starts_with("@rebound-mcp/")
        || head_low.starts_with("@easy-mcp/")
}

/// Strips a leading Gemini Web `@Rebound Mcp/<name>` mention from `prompt` so text-integrity
/// anchors verify the actual prompt body even after Quill converts `@Rebound Mcp/...` into an
/// inline chip (which strips `@` and wraps the chip text in `\uFEFF`).
pub fn strip_leading_gemini_mcp_mention(prompt: &str) -> &str {
    let trimmed = prompt.trim_start();
    let b = trimmed.as_bytes();
    let prefix_len = if b.len() >= 13
        && (b[..13].eq_ignore_ascii_case(b"@rebound mcp/")
            || b[..13].eq_ignore_ascii_case(b"@rebound-mcp/"))
    {
        13
    } else if b.len() >= 10 && b[..10].eq_ignore_ascii_case(b"@easy-mcp/") {
        10
    } else {
        return trimmed;
    };
    let rest = &trimmed[prefix_len..];
    let name_end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')))
        .unwrap_or(rest.len());
    rest[name_end..].trim_start()
}

/// Prepends the Gemini Web MCP `@mention` to `prompt` unless `one_shot` is true or the prompt
/// already carries a leading connector mention.
#[cfg(test)]
pub fn prepend_gemini_mcp_mention(
    surface: WebSurfaceKind,
    prompt: &str,
    connector_mention: Option<&str>,
    one_shot: bool,
) -> String {
    if surface != WebSurfaceKind::GeminiWeb || one_shot || prompt_has_leading_gemini_mcp_mention(prompt) {
        return prompt.to_string();
    }
    if let Some(m) = connector_mention.and_then(normalize_gemini_mcp_mention) {
        format!("{m} {prompt}")
    } else {
        prompt.to_string()
    }
}

pub fn is_blank_gemini_new_chat_url(url: &str) -> bool {
    let base = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .trim_end_matches('/');
    base.to_ascii_lowercase().ends_with("/app")
}

/// Extracts `(head_anchor, tail_anchor, min_expected_len)` from the normalized prompt body
/// (ignoring any leading Gemini `@Rebound Mcp/...` chip) so pre-submit checks detect truncation
/// or mid-prompt cursor-jump scrambling (head + tail + trailing order + length).
pub fn extract_prompt_verify_anchors(prompt: &str) -> (String, String, usize) {
    let body = strip_leading_gemini_mcp_mention(prompt);
    let mut norm = String::with_capacity(body.len());
    let mut prev_ws = true;
    for ch in body.chars() {
        if matches!(ch, '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}') {
            continue;
        }
        if ch.is_whitespace() {
            if !prev_ws {
                norm.push(' ');
                prev_ws = true;
            }
        } else {
            norm.push(ch);
            prev_ws = false;
        }
    }
    let norm = norm.trim();
    let total = norm.chars().count();
    let head: String = norm.chars().take(36).collect();
    let tail: String = if total > 48 {
        norm.chars()
            .rev()
            .take(36)
            .collect::<String>()
            .chars()
            .rev()
            .collect()
    } else {
        String::new()
    };
    let min_len = (total * 85) / 100;
    (head, tail, min_len)
}

/// Computes a high-signal `workerState` summary for `status` and `read` responses so orchestrators
/// can reliably tell whether a worker is still streaming, auto-continuing after a partial tool-call
/// cap, waiting for user input, blocked on account risk, or genuinely finished.
pub fn classify_worker_state(
    status: &str,
    streaming: bool,
    last_reply: &str,
    auto_continue: Option<&Value>,
    account_risk: Option<&Value>,
) -> &'static str {
    if account_risk.is_some_and(|v| v.is_object()) {
        return "account_risk";
    }
    if streaming || status == "streaming" {
        return "streaming";
    }
    if status == "loading" {
        return "loading";
    }
    if status == "unknown" {
        return "unknown";
    }
    let trimmed = last_reply.trim();
    let tail_chars: String = trimmed
        .chars()
        .rev()
        .take(240)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    let tail_low = tail_chars.to_ascii_lowercase();
    let ends_done = tail_low.ends_with("[rebound_done]")
        || tail_low.ends_with("[rebound_done].")
        || tail_low.ends_with("**[rebound_done]**");
    let ends_ask = tail_low.ends_with("[rebound_ask]")
        || tail_low.ends_with("[rebound_ask].")
        || tail_low.ends_with("**[rebound_ask]**");
    if ends_ask {
        return "needs_user_input";
    }
    if ends_done {
        return "done";
    }

    let full_low = trimmed.to_ascii_lowercase();
    let looks_partial_cap = full_low.contains("plafond d'appels")
        || full_low.contains("plafond d’appels")
        || full_low.contains("limite d'appels")
        || full_low.contains("limite d’appels")
        || full_low.contains("tool-call limit")
        || full_low.contains("tool call limit")
        || full_low.contains("partiel (");

    if let Some(ac) = auto_continue.and_then(|v| v.as_object()) {
        let ac_enabled = ac.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
        let ac_status = ac.get("status").and_then(|v| v.as_str()).unwrap_or("");
        let ac_reason = ac.get("statusReason").and_then(|v| v.as_str()).unwrap_or("");
        if ac_status == "safe_pending"
            || ["needs_user_input", "Waiting for your answer", "MCP approval needed"]
                .iter()
                .any(|r| ac_reason.contains(r))
        {
            return "needs_user_input";
        }
        if ac_reason.to_ascii_lowercase().contains("blocked") {
            return "stopped";
        }
        if matches!(ac_status, "done" | "wrap_up_done") && !looks_partial_cap {
            return "done";
        }
        if ac_enabled
            && matches!(
                ac_status,
                "waiting" | "cooldown" | "allowing" | "mcp_busy" | "awaiting_response" | "generating" | "running"
            )
        {
            return "auto_continuing";
        }
        if looks_partial_cap {
            return if ac_enabled { "auto_continuing" } else { "partial_tool_limit" };
        }
        if matches!(ac_status, "stopped" | "limit_reached" | "stagnated" | "quota_exhausted" | "model_downgraded") {
            return "stopped";
        }
    }
    if looks_partial_cap {
        return "partial_tool_limit";
    }
    if trimmed.is_empty() {
        "idle"
    } else {
        "ready"
    }
}

/// Hard safety invariant: if both parent and spawned child expose a Chromium `browserContextId`,
/// they MUST match so a child chat can never silently open in another Chrome profile.
pub fn verify_spawned_profile(parent_ctx: &str, child_ctx: &str) -> Result<()> {
    let p = parent_ctx.trim();
    let c = child_ctx.trim();
    if !p.is_empty() && !c.is_empty() && p != c {
        bail!(
            "Aborted spawn: Chromium opened the new tab in a different browser profile (expected browserContextId='{p}', got '{c}'). Closed the stray tab automatically."
        );
    }
    Ok(())
}

/// Hard safety invariant for mutating tab actions (`send`, `configure`):
/// by default only child tabs spawned by `web_agent_sessions` may be written to, and their
/// `cdp_port` / `browserContextId` must still match the recorded spawn origin. Targeting an
/// untracked existing user tab requires explicit `force=true`.
pub fn verify_write_target_allowed(
    tab: &CdpTab,
    tracked_child: Option<&SpawnedChild>,
    force: bool,
    action: &str,
) -> Result<()> {
    if let Some(child) = tracked_child {
        if child.cdp_port != 0 && tab.cdp_port != child.cdp_port {
            bail!(
                "Refused {action} on target '{}': tracked child belongs to cdp_port {}, but matched tab is on cdp_port {} ({}).",
                tab.target_id,
                child.cdp_port,
                tab.cdp_port,
                tab.browser
            );
        }
        let c_ctx = child.browser_context_id.trim();
        let t_ctx = tab.browser_context_id.trim();
        if !c_ctx.is_empty() && !t_ctx.is_empty() && c_ctx != t_ctx {
            bail!(
                "Refused {action} on target '{}': browserContextId mismatch (tracked '{}', matched '{}').",
                tab.target_id,
                c_ctx,
                t_ctx
            );
        }
        return Ok(());
    }
    if force {
        return Ok(());
    }
    bail!(
        "Refused {action} on untracked tab '{}' ({}, cdp_port={}, browserContextId='{}') without force=true. By default, '{action}' only targets child tabs spawned by web_agent_sessions to prevent cross-browser or cross-session leaks. Pass force=true with the exact target_id if you intentionally want to target an existing user tab.",
        tab.target_id,
        tab.browser,
        tab.cdp_port,
        tab.browser_context_id
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectorProjectMatch {
    None,
    CurrentProject,
    OtherProject,
}

/// Classifies an extracted Gemini MCP connector chip (e.g. `"Rebound Mcp/easy-mcp"` vs
/// `"Rebound Mcp/jeux-mobiles"`) against the current project slug/name.
pub fn classify_mcp_connector_for_project(
    mcp_connector: &str,
    project_slug: &str,
    project_name: &str,
) -> ConnectorProjectMatch {
    let raw = mcp_connector.trim().trim_start_matches('@').trim();
    if raw.is_empty() {
        return ConnectorProjectMatch::None;
    }
    let slug_part = raw
        .rsplit_once('/')
        .map(|(_, rhs)| rhs.trim())
        .unwrap_or(raw)
        .to_ascii_lowercase();
    if slug_part.is_empty() {
        return ConnectorProjectMatch::None;
    }
    let mut expected: HashSet<String> = HashSet::new();
    for cand in [project_slug, project_name] {
        let low = cand.trim().to_ascii_lowercase();
        if !low.is_empty() {
            expected.insert(low.clone());
            if low == "rebound-mcp" {
                expected.insert("easy-mcp".to_string());
            } else if low == "easy-mcp" {
                expected.insert("rebound-mcp".to_string());
            }
        }
    }
    if expected.is_empty() {
        return ConnectorProjectMatch::None;
    }
    if expected.contains(&slug_part) {
        ConnectorProjectMatch::CurrentProject
    } else {
        ConnectorProjectMatch::OtherProject
    }
}

/// Returns a stable per-browser identity key across both Extension (`ext:<clientId>`) and CDP
/// (`cdp:<port>`) tabs so cross-browser disambiguation never collapses extension tabs on `cdp_port=0`.
pub fn tab_browser_identity_key(tab: &CdpTab) -> String {
    if let Some(cid) = ext_client_id_from_target(&tab.target_id) {
        return format!("ext:{cid}");
    }
    if tab.cdp_port > 0 {
        return format!("cdp:{}", tab.cdp_port);
    }
    let fam = normalize_browser_family(&tab.browser);
    format!(
        "br:{}",
        if fam.is_empty() || fam == "auto" {
            "unknown"
        } else {
            fam.as_str()
        }
    )
}

fn normalize_url_for_dedup(raw: &str) -> String {
    let trimmed = raw.trim().split('#').next().unwrap_or("").trim();
    trimmed.trim_end_matches('/').to_ascii_lowercase()
}

fn is_generic_surface_landing_url(norm_url: &str) -> bool {
    norm_url.ends_with("/app")
        || norm_url.ends_with("/new")
        || norm_url.ends_with("/prompts/new_chat")
        || norm_url == format!("{HTTPS_SCHEME}://{CHATGPT_HOST}")
        || norm_url == format!("{HTTPS_SCHEME}://{DEEPSEEK_HOST}")
        || norm_url == format!("{HTTPS_SCHEME}://{QWEN_HOST}")
}

/// Merges live browser-extension tabs with CDP-discovered tabs so an extension loaded in one
/// browser or Chrome profile never hides open tabs in another browser (e.g. Brave) or another
/// Chrome profile. When both transports see the exact same tab, the extension copy wins.
pub fn merge_extension_and_cdp_tabs(ext_tabs: Vec<CdpTab>, cdp_tabs: Vec<CdpTab>) -> Vec<CdpTab> {
    let mut consumed_ext = vec![false; ext_tabs.len()];
    let mut merged = ext_tabs;
    for cdp_tab in cdp_tabs {
        let c_fam = normalize_browser_family(&cdp_tab.browser);
        let c_url = normalize_url_for_dedup(&cdp_tab.url);
        let c_title = cdp_tab.title.trim().to_ascii_lowercase();
        let generic = is_generic_surface_landing_url(&c_url);

        let dup_idx = merged
            .iter()
            .take(consumed_ext.len())
            .enumerate()
            .position(|(i, ext_tab)| {
                if consumed_ext[i] {
                    return false;
                }
                let e_fam = normalize_browser_family(&ext_tab.browser);
                if e_fam != c_fam {
                    return false;
                }
                let e_url = normalize_url_for_dedup(&ext_tab.url);
                if e_url != c_url {
                    return false;
                }
                if generic {
                // A home page looks the same in every profile: another account is another tab.
                    let e_title = ext_tab.title.trim().to_ascii_lowercase();
                let same = |a: &str, b: &str| a.is_empty() || b.is_empty() || a.eq_ignore_ascii_case(b);
                    e_title == c_title
                    && same(&ext_tab.account_label, &cdp_tab.account_label)
                    && same(&ext_tab.mcp_connector, &cdp_tab.mcp_connector)
                } else {
                    true
                }
            });

        if let Some(i) = dup_idx {
            consumed_ext[i] = true;
            // Enrich extension copy with CDP account/connector info if extension probe missed it.
            if merged[i].account_label.is_empty() && !cdp_tab.account_label.is_empty() {
                merged[i].account_label = cdp_tab.account_label;
            }
            if merged[i].mcp_connector.is_empty() && !cdp_tab.mcp_connector.is_empty() {
                merged[i].mcp_connector = cdp_tab.mcp_connector;
            }
            if !merged[i].mentions_project && cdp_tab.mentions_project {
                merged[i].mentions_project = true;
            }
            continue;
        }
        merged.push(cdp_tab);
    }
    merged
}

/// Refuses guessing a parent tab for `spawn` when multiple browsers or profiles have open AI tabs
/// and no explicit `parent_target_id` / `browser_context_id` was provided.
/// Cross-browser auto-selection requires a unique `mentions_project` winner with a clear score margin.
pub fn check_spawn_parent_ambiguity(
    flat_tabs: &[CdpTab],
    spawned_ids: &HashSet<String>,
    explicit_parent: Option<&str>,
    browser_filter: Option<&str>,
    browser_context_id: Option<&str>,
) -> Result<()> {
    if explicit_parent.is_some() || browser_context_id.is_some() {
        return Ok(());
    }
    let mut scored_ai: Vec<&CdpTab> = flat_tabs
        .iter()
        .filter(|t| {
            t.surface.is_some()
                && !spawned_ids.contains(&t.target_id)
                && browser_filter
                    .map(|bf| browser_matches_filter(&t.browser, bf))
                    .unwrap_or(true)
        })
        .collect();
    if scored_ai.len() <= 1 {
        return Ok(());
    }
    let distinct_browsers: HashSet<String> =
        scored_ai.iter().map(|t| tab_browser_identity_key(t)).collect();
    let distinct_profiles: HashSet<(String, &str)> = scored_ai
        .iter()
        .map(|t| (tab_browser_identity_key(t), t.browser_context_id.as_str()))
        .collect();

    let format_candidates = |list: &[&CdpTab]| -> String {
        list.iter()
            .take(10)
            .map(|t| {
                format!(
                    "  - \"{}\" ({}) [browser={}, cdp_port={}, browser_context_id={}, account=\"{}\", connector=\"{}\", mentions_project={}, score={}, target_id={}]",
                    t.title,
                    t.url,
                    t.browser,
                    t.cdp_port,
                    t.browser_context_id,
                    t.account_label,
                    t.mcp_connector,
                    t.mentions_project,
                    t.match_score,
                    t.target_id
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    scored_ai.sort_by(|a, b| b.match_score.cmp(&a.match_score));
    let top = scored_ai[0].match_score;
    let second = scored_ai.get(1).map(|t| t.match_score).unwrap_or(i32::MIN);

    if distinct_browsers.len() > 1 && browser_filter.is_none() {
        let project_hits = scored_ai.iter().filter(|t| t.mentions_project).count();
        let decisive_unique_project =
            project_hits == 1 && scored_ai[0].mentions_project && (top - second) >= 25;
        if !decisive_unique_project {
            bail!(
                "Refused ambiguous cross-browser spawn across {} open browsers ({} distinct profiles). Call web_agent_sessions(action='detect_surface') first and pass parent_target_id (or browser filter) so child chats never open in another browser:\n{}",
                distinct_browsers.len(),
                distinct_profiles.len(),
                format_candidates(&scored_ai)
            );
        }
        return Ok(());
    }

    if distinct_profiles.len() > 1 && (top < 40 || (top - second) < 20) {
        bail!(
            "Refused ambiguous spawn across {} distinct browser profiles (no single parent tab matched decisively). Call web_agent_sessions(action='detect_surface') first and pass parent_target_id:\n{}",
            distinct_profiles.len(),
            format_candidates(&scored_ai)
        );
    }
    Ok(())
}

/// Resolves the parent tab index for `action='spawn'` without ever filtering the parent by the
/// child's requested `surface`, and failing closed on missing explicit `parent_target_id` or
/// multi-browser ambiguity instead of silently falling back to browser 0.
#[allow(clippy::too_many_arguments)]
pub fn resolve_spawn_parent_index(
    flat_tabs: &[CdpTab],
    spawned_ids: &HashSet<String>,
    explicit_parent: Option<&str>,
    browser_filter: Option<&str>,
    browser_context_id: Option<&str>,
    url_contains: Option<&str>,
    title: Option<&str>,
    browser_count: usize,
) -> Result<Option<usize>> {
    if let Some(pid) = explicit_parent.map(str::trim).filter(|s| !s.is_empty()) {
        let idx = select_tab_index_with_policy(
            flat_tabs,
            Some(pid),
            browser_filter,
            browser_context_id,
            None,
            None,
            None,
            None,
            false,
        )?;
        return Ok(Some(idx));
    }

    check_spawn_parent_ambiguity(
        flat_tabs,
        spawned_ids,
        None,
        browser_filter,
        browser_context_id,
    )?;

    let parent_idx = select_tab_index_with_policy(
        flat_tabs,
        None,
        browser_filter,
        browser_context_id,
        url_contains,
        title,
        None,
        Some(spawned_ids),
        false,
    )
    .ok();

    let asked = [browser_context_id, url_contains, title];
    if parent_idx.is_none() && asked.iter().flatten().any(|s| !s.trim().is_empty()) {
        bail!(
            "No open AI tab matches browser_context_id={:?}, url_contains={:?}, title={:?}: nothing was opened. Call web_agent_sessions(action='detect_surface') and pass parent_target_id.",
            browser_context_id.unwrap_or(""),
            url_contains.unwrap_or(""),
            title.unwrap_or("")
        );
    }
    if parent_idx.is_none() && browser_count > 1 && browser_filter.is_none() {
        bail!(
            "Refused to guess which browser to open the child chat in ({browser_count} browsers are open and no parent AI tab matched). Call web_agent_sessions(action='detect_surface') first and pass parent_target_id or browser='<name>'."
        );
    }

    Ok(parent_idx)
}

fn token_overlap_score(haystack: &str, needle: &str) -> i32 {
    let h = haystack.to_ascii_lowercase();
    let n = needle.trim().to_ascii_lowercase();
    if n.is_empty() || h.is_empty() {
        return 0;
    }
    if h.contains(&n) {
        return 45;
    }
    let words: Vec<&str> = n
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.len() >= 4)
        .collect();
    if words.is_empty() {
        return 0;
    }
    let hits = words.iter().filter(|w| h.contains(**w)).count();
    if hits == 0 {
        return 0;
    }
    ((hits as i32) * 12).min(36)
}

/// Scores how likely `tab` is to be the caller's own active AI chat tab so multi-profile /
/// multi-browser setups (e.g. Chrome with 17 profiles + Brave) inherit the right profile.
pub fn score_parent_tab_candidate(
    tab: &CdpTab,
    ctx: &WebSessionContext,
    is_spawned_child: bool,
) -> i32 {
    let mut score: i32 = 0;
    if is_spawned_child {
        score -= 120;
    }
    if tab.surface.is_some() {
        score += 10;
    }
    if let Some(expected_surf) = WebSurfaceKind::from_client_name(&ctx.client_name) {
        if tab.surface == Some(expected_surf) {
            score += 25;
        }
    }
    if tab.mentions_project {
        score += 70;
    }
    match classify_mcp_connector_for_project(
        &tab.mcp_connector,
        &ctx.project_slug,
        &ctx.project_name,
    ) {
        ConnectorProjectMatch::CurrentProject => score += 85,
        ConnectorProjectMatch::OtherProject => score -= 65,
        ConnectorProjectMatch::None => {}
    }
    let fg_fam = normalize_browser_family(&ctx.foreground_browser);
    if !fg_fam.is_empty() && fg_fam != "auto" && normalize_browser_family(&tab.browser) == fg_fam {
        score += 15;
    }
    if tab.streaming == Some(true) {
        score += 35;
    }
    if tab.title.contains('\u{23f3}') {
        // Hourglass indicator from active streaming title
        score += 20;
    }
    if tab.visible == Some(true) {
        score += 10;
    }
    if tab.has_focus == Some(true) {
        score += 10;
    }
    score += token_overlap_score(&tab.title, &ctx.session_title);
    if !ctx.project_slug.is_empty() {
        score += token_overlap_score(&tab.title, &ctx.project_slug);
    }
    if !ctx.project_name.is_empty() && ctx.project_name != ctx.project_slug {
        score += token_overlap_score(&tab.title, &ctx.project_name);
    }
    score
}

pub fn select_best_tab_index(
    tabs: &[CdpTab],
    target_id: Option<&str>,
    browser_context_id: Option<&str>,
    url_contains: Option<&str>,
    title: Option<&str>,
    surface_filter: Option<WebSurfaceKind>,
    exclude_spawned: Option<&HashSet<String>>,
) -> Result<usize> {
    select_tab_index_with_policy(
        tabs,
        target_id,
        None,
        browser_context_id,
        url_contains,
        title,
        surface_filter,
        exclude_spawned,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn select_tab_index_with_policy(
    tabs: &[CdpTab],
    target_id: Option<&str>,
    browser_filter: Option<&str>,
    browser_context_id: Option<&str>,
    url_contains: Option<&str>,
    title: Option<&str>,
    surface_filter: Option<WebSurfaceKind>,
    exclude_spawned: Option<&HashSet<String>>,
    strict_unique: bool,
) -> Result<usize> {
    if let Some(tid) = target_id.filter(|s| !s.trim().is_empty()) {
        let idx = tabs
            .iter()
            .position(|t| t.target_id == tid)
            .ok_or_else(|| anyhow!("Tab target_id '{tid}' not found in any active Chromium profile"))?;
        if let Some(bf) = browser_filter.map(str::trim).filter(|s| !s.is_empty()) {
            if !browser_matches_filter(&tabs[idx].browser, bf) {
                bail!(
                    "Tab target_id '{tid}' belongs to browser '{}', not requested browser '{bf}'. Call action='list' to confirm the exact target_id.",
                    tabs[idx].browser
                );
            }
        }
        if let Some(cq) = browser_context_id.map(str::trim).filter(|s| !s.is_empty()) {
            if !tabs[idx].browser_context_id.is_empty() && tabs[idx].browser_context_id != cq {
                bail!(
                    "Tab target_id '{tid}' belongs to browserContextId '{}', not requested '{cq}'.",
                    tabs[idx].browser_context_id
                );
            }
        }
        return Ok(idx);
    }
    let bf_q = browser_filter.map(str::trim).filter(|s| !s.is_empty());
    let ctx_q = browser_context_id
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let uq = url_contains
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());
    let tq = title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());

    let mut candidates: Vec<(usize, i32)> = tabs
        .iter()
        .enumerate()
        .filter(|(_, t)| {
            if let Some(sp) = exclude_spawned {
                if sp.contains(&t.target_id) {
                    return false;
                }
            }
            if let Some(bf) = bf_q {
                if !browser_matches_filter(&t.browser, bf) {
                    return false;
                }
            }
            if let Some(cq) = ctx_q {
                if t.browser_context_id != cq {
                    return false;
                }
            }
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
        .map(|(idx, t)| (idx, t.match_score))
        .collect();

    if candidates.is_empty() {
        bail!("No matching web AI chat tab found in active Chromium profiles.");
    }
    candidates.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    if strict_unique && candidates.len() > 1 {
        let listed: Vec<String> = candidates
            .iter()
            .take(12)
            .map(|(idx, _)| {
                let t = &tabs[*idx];
                format!(
                    "  - \"{}\" ({}) [browser={}, cdp_port={}, browser_context_id={}, account=\"{}\", target_id={}]",
                    t.title,
                    t.url,
                    t.browser,
                    t.cdp_port,
                    t.browser_context_id,
                    t.account_label,
                    t.target_id
                )
            })
            .collect();
        bail!(
            "Refused ambiguous target: {} matching web AI tabs exist across active browsers/profiles. Pass exact 'target_id' (from detect_surface/list/spawn) so prompts or settings are never sent to the wrong tab:\n{}",
            candidates.len(),
            listed.join("\n")
        );
    }

    Ok(candidates[0].0)
}

async fn resolve_cdp_endpoints(explicit_port: Option<u16>) -> Result<Vec<CdpEndpoint>> {
    if let Some(port) = explicit_port {
        return cdp_endpoints_on_port(port).await;
    }

    let eps = discover_cdp_endpoints(None).await;
    if eps.is_empty() {
        bail!(
            "No running Chromium CDP profile found. Enable chrome://inspect/#remote-debugging in the active Chrome profile (or connect rebound-mcp AI Studio bridge) and retry."
        );
    }
    Ok(eps)
}

async fn list_page_tabs(
    cdp: &mut CdpClient,
    ep: &CdpEndpoint,
    timeout: Duration,
) -> Result<Vec<CdpTab>> {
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
            let browser_context_id = t
                .get("browserContextId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let url = t
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let surface = detect_surface_kind(&url);
            tabs.push(CdpTab {
                target_id,
                browser_context_id,
                title: t
                    .get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                url,
                surface,
                cdp_port: ep.port,
                browser: ep.browser.clone(),
                account_label: String::new(),
                streaming: None,
                visible: None,
                has_focus: None,
                mentions_project: false,
                mcp_connector: String::new(),
                match_score: 0,
            });
        }
    }
    Ok(tabs)
}

async fn attach_tab(
    cdp: &mut CdpClient,
    target_id: &str,
    timeout: Duration,
    emulate_focus: bool,
) -> Result<String> {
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
    if emulate_focus {
        let _ = cdp
            .send_cmd(
                Some(&sid),
                "Emulation.setFocusEmulationEnabled",
                json!({ "enabled": true }),
                Duration::from_secs(2),
            )
            .await;
    }
    Ok(sid)
}

/// Expression giving the account a page is signed in with, as the page writes it.
pub const ACCOUNT_LABEL_JS: &str = r#"(() => {
  const nodes = document.querySelectorAll('a[aria-label*="Google" i], button[aria-label*="Google" i], button[aria-label*="Account" i], button[aria-label*="Compte" i], [data-testid="user-menu-button"]');
  const labels = Array.from(nodes, el => String(el.getAttribute('aria-label') || el.innerText || '').replace(/\s+/g, ' ').trim());
  return (labels.find(l => l.includes('@')) || '').slice(0, 120);
})()"#;

fn js_caller_probe_script(surface: WebSurfaceKind, project_needles: &[String]) -> String {
    let surf = surface.as_str();
    let needles: Vec<String> = project_needles
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.len() >= 3)
        .collect();
    let needles_json = serde_json::to_string(&needles).unwrap_or_else(|_| "[]".to_string());
    format!(
        r#"(function() {{
  const surface = {surf:?};
  const needles = {needles_json};
  const norm = (s) => String(s || '').replace(/\s+/g, ' ').trim();
  const isVisible = (el) => {{
    if (!el || !el.getBoundingClientRect) return false;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return false;
    const cs = getComputedStyle(el);
    return cs.display !== 'none' && cs.visibility !== 'hidden';
  }};
  const accountLabel = {ACCOUNT_LABEL_JS};
  const isStopBtn = (b) => {{
    if (!isVisible(b)) return false;
    const lbl = norm((b.getAttribute('aria-label') || '') + ' ' + (b.innerText || '')).toLowerCase();
    if (!lbl || /stop\s*sequence|add\s*stop|clear\s*stop|s[e\u00e9]quence.*arr[e\u00ea]t/i.test(lbl)) return false;
    return /^(stop|cancel|arr\u00eater|annuler)(\s+(response|generating|generation|streaming|request|run|r\u00e9ponse|la\s+g\u00e9n\u00e9ration|la\s+r\u00e9ponse))?$/i.test(lbl)
      || /\b(stop\s+(generating|response|streaming|run|execution)|cancel\s+(generation|request|run)|arr\u00eater\s+(la\s+g\u00e9n\u00e9ration|la\s+r\u00e9ponse))\b/i.test(lbl);
  }};
  let streaming = false;
  if (surface === 'claude_web' || surface === 'chatgpt') {{
    const sb = document.querySelector('button[data-testid="stop-button"], button[aria-label*="Stop" i], button[aria-label*="Arr\u00eater" i]');
    streaming = Boolean(sb && isStopBtn(sb));
  }} else if (surface === 'deepseek') {{
    const sb = document.querySelector('button[aria-label*="Stop" i], button[aria-label*="Arr\u00eater" i], [role="button"][aria-label*="Stop" i], [data-is-streaming="true"], .ds-loading');
    streaming = Boolean(sb && isVisible(sb));
  }} else if (surface === 'qwen') {{
    const sb = document.querySelector('.message-input-right-button-stop, button[aria-label*="Stop" i], button[aria-label*="Arr\u00eater" i], [data-is-streaming="true"]');
    streaming = Boolean(sb && isVisible(sb));
  }} else {{
    const sb = Array.from(document.querySelectorAll('button')).find(isStopBtn);
    streaming = Boolean(sb);
  }}
  const sampleTurns = (turns) => {{
    const picked = turns.length <= 6 ? turns : turns.slice(0, 2).concat(turns.slice(-4));
    return picked.map(n => norm(n.innerText)).join(' ').slice(0, 5000).toLowerCase();
  }};
  let tailText = '';
  if (surface === 'gemini_web') {{
    const turns = Array.from(document.querySelectorAll('user-query, model-response'));
    tailText = sampleTurns(turns);
  }} else if (surface === 'claude_web') {{
    const turns = Array.from(document.querySelectorAll('[data-is-streaming], .font-claude-response, .font-user-message'));
    tailText = sampleTurns(turns);
  }} else if (surface === 'ai_studio') {{
    const turns = Array.from(document.querySelectorAll('ms-chat-turn'));
    tailText = sampleTurns(turns);
  }} else if (surface === 'deepseek') {{
    const turns = Array.from(document.querySelectorAll('[data-message-author-role], .ds-message, .ds-markdown'));
    tailText = sampleTurns(turns);
  }} else if (surface === 'qwen') {{
    const turns = Array.from(document.querySelectorAll('.response-message-content.phase-answer, .response-message-content, [class*="user-message"], [data-message-author-role]'));
    tailText = sampleTurns(turns);
  }} else {{
    const turns = Array.from(document.querySelectorAll('[data-message-author-role]'));
    tailText = sampleTurns(turns);
  }}
  const titleLow = String(document.title || '').toLowerCase();
  const mentionsProject = needles.some(n => tailText.includes(n) || titleLow.includes(n));
  let mcpConnector = '';
  if (surface === 'gemini_web') {{
    const normChip = (s) => String(s || '').replace(/[\u200B-\u200D\uFEFF]/g, '').replace(/\s+/g, ' ').replace(/^@+/, '').trim();
    const expandNeedles = new Set(needles);
    if (expandNeedles.has('rebound-mcp')) expandNeedles.add('easy-mcp');
    if (expandNeedles.has('easy-mcp')) expandNeedles.add('rebound-mcp');
    const needleArr = Array.from(expandNeedles);
    const chipCandidates = [];
    for (const el of Array.from(document.querySelectorAll('[data-at-mention-chip]'))) {{
      const name = normChip(el.getAttribute('data-doc-chip-title') || el.textContent);
      if (!name) continue;
      const tool = String(el.getAttribute('data-mention-tool-name') || '').trim();
      const low = name.toLowerCase();
      let score = 0;
      if (tool.startsWith('custom_mcp__')) score += 40;
      if (/^rebound[- ]mcp\//i.test(name)) score += 30;
      if (needleArr.some(n => low.includes(n))) score += 50;
      chipCandidates.push({{ name, score }});
    }}
    chipCandidates.sort((a, b) => b.score - a.score);
    if (chipCandidates.length && chipCandidates[0].score >= 30) {{
      mcpConnector = chipCandidates[0].name;
    }} else {{
      const rawText = String((document.body && document.body.innerText) || '').slice(0, 12000);
      const re = /(?:@Rebound[- ]Mcp\/|Connecting to Rebound Mcp\/|\bRebound Mcp\/)([A-Za-z0-9_.-]+)/gi;
      const found = [];
      let m;
      while ((m = re.exec(rawText)) !== null) {{
        const slug = String(m[1] || '').replace(/\.+$/, '').trim();
        if (slug) found.push(slug);
      }}
      const matched = found.find(s => needleArr.some(n => s.toLowerCase() === n));
      if (matched) mcpConnector = 'Rebound Mcp/' + matched;
      else if (found.length) mcpConnector = 'Rebound Mcp/' + found[0];
    }}
  }}
  return {{
    accountLabel,
    streaming,
    visible: document.visibilityState === 'visible',
    hasFocus: typeof document.hasFocus === 'function' ? document.hasFocus() : false,
    mentionsProject,
    mcpConnector
  }};
}})()"#
    )
}

pub(crate) fn js_open_sibling_tab_script(new_url: &str, background_modifier: bool) -> String {
    let bg = if background_modifier { "true" } else { "false" };
    format!(
        r#"(function() {{
  try {{
    const a = document.createElement('a');
    a.href = {new_url:?};
    a.target = '_blank';
    a.rel = 'noopener noreferrer';
    a.style.display = 'none';
    document.body.appendChild(a);
    if ({bg}) {{
      const isMac = /Mac|iPhone|iPad/i.test(navigator.platform || navigator.userAgent || '');
      a.dispatchEvent(new MouseEvent('click', {{
        bubbles: true,
        cancelable: true,
        view: window,
        ctrlKey: !isMac,
        metaKey: isMac
      }}));
    }} else {{
      a.click();
    }}
    a.remove();
    return {{ ok: true }};
  }} catch (e) {{
    return {{ ok: false, error: String(e && e.message || e) }};
  }}
}})()"#
    )
}

pub fn surface_expected_host(surface: WebSurfaceKind) -> &'static str {
    match surface {
        WebSurfaceKind::GeminiWeb => GEMINI_HOST,
        WebSurfaceKind::ClaudeWeb => CLAUDE_HOST,
        WebSurfaceKind::AiStudio => AISTUDIO_HOST,
        WebSurfaceKind::ChatGpt => CHATGPT_HOST,
        WebSurfaceKind::DeepSeek => DEEPSEEK_HOST,
        WebSurfaceKind::Qwen => QWEN_HOST,
    }
}

fn js_composer_ready_script(surface: WebSurfaceKind) -> String {
    let surf = surface.as_str();
    let expected_host = surface_expected_host(surface);
    format!(
        r#"(function() {{
  const surface = {surf:?};
  const expectedHost = {expected_host:?};
  const norm = (s) => String(s || '').replace(/\s+/g, ' ').trim();
  const isVisible = (el) => {{
    if (!el || !el.getBoundingClientRect) return false;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return false;
    const cs = getComputedStyle(el);
    return cs.display !== 'none' && cs.visibility !== 'hidden';
  }};
  const excluded = '#rebound-autocontinue-host, nav, aside, [role="dialog"], [role="alertdialog"]';
  const isExcluded = (el) => Boolean(el && el.closest && el.closest(excluded));
  const href = String(location.href || '');
  const urlMatched = href.toLowerCase().includes(expectedHost);
  const selectors = [
    'textarea.message-input-textarea',
    'div.ql-editor[contenteditable="true"]',
    '[data-lexical-editor="true"][contenteditable="true"]',
    'div.ProseMirror[contenteditable="true"]',
    '[role="textbox"][contenteditable="true"]',
    'textarea[aria-label*="prompt" i]',
    'textarea[placeholder]',
    'textarea'
  ];
  let composerEl = null;
  let composerSel = '';
  for (const sel of selectors) {{
    const matches = Array.from(document.querySelectorAll(sel)).filter(el => isVisible(el) && !isExcluded(el));
    if (matches.length) {{
      matches.sort((a, b) => b.getBoundingClientRect().bottom - a.getBoundingClientRect().bottom);
      composerEl = matches[0];
      composerSel = sel;
      break;
    }}
  }}
  let controlsReady = false;
  if (surface === 'gemini_web') {{
    controlsReady = Boolean(Array.from(document.querySelectorAll('[data-test-id="bard-mode-menu-button"], button.gm-pill-btn, button[aria-label*="mode picker" i], button[aria-label*="model" i], .input-area-switch button')).find(el => isVisible(el) && !el.closest('#rebound-autocontinue-host')));
  }} else if (surface === 'claude_web') {{
    controlsReady = Boolean(Array.from(document.querySelectorAll('[data-testid="model-selector-dropdown"], button[aria-label*="model" i]')).find(el => isVisible(el) && !el.closest('#rebound-autocontinue-host')))
      || Array.from(document.querySelectorAll('button')).some(b => isVisible(b) && !b.closest('#rebound-autocontinue-host') && /extended|thinking|effort/i.test(norm(b.innerText || b.getAttribute('aria-label'))));
  }} else if (surface === 'ai_studio') {{
    controlsReady = Boolean(Array.from(document.querySelectorAll('[data-test-id="model-selector"], .model-selector-card, button[aria-label*="model" i]')).find(el => isVisible(el) && !el.closest('#rebound-autocontinue-host')));
  }} else if (surface === 'deepseek') {{
    controlsReady = Array.from(document.querySelectorAll('button, [role="button"]')).some(b => isVisible(b) && !b.closest('#rebound-autocontinue-host') && /deepthink|r1|raisonnement|\u6df1\u5ea6\u601d\u8003/i.test(norm((b.innerText || '') + ' ' + (b.getAttribute('aria-label') || ''))));
  }} else if (surface === 'qwen') {{
    controlsReady = Boolean(Array.from(document.querySelectorAll('[class*="model-selector"] button, button[aria-label*="model" i], [class*="model-selector"]')).find(el => isVisible(el) && !el.closest('#rebound-autocontinue-host')))
      || Array.from(document.querySelectorAll('button, [role="button"]')).some(b => isVisible(b) && !b.closest('#rebound-autocontinue-host') && /\bthinking\b|think|raisonnement|\u6df1\u5ea6\u601d\u8003/i.test(norm((b.innerText || '') + ' ' + (b.getAttribute('aria-label') || ''))));
  }} else {{
    controlsReady = Boolean(Array.from(document.querySelectorAll('[data-testid="model-switcher-dropdown-button"], button[aria-label*="Model" i]')).find(el => isVisible(el) && !el.closest('#rebound-autocontinue-host')));
  }}
  const composerReady = Boolean(composerEl);
  const readyState = String(document.readyState || '');
  return {{
    ready: urlMatched && composerReady && readyState === 'complete',
    urlMatched,
    composerReady,
    controlsReady,
    selector: composerSel,
    readyState,
    url: href
  }};
}})()"#
    )
}

/// Page text that is never an account notice: the chat (both sides), the input box, the history.
/// The same list is in `background.js`.
const CHAT_TEXT_SELECTOR: &str = "user-query, .user-query-container, model-response, message-content, .model-response-text, .response-content, ms-chat-turn, .font-user-message, .font-claude-response, .font-claude-message, [data-is-streaming], [data-testid=\"user-message\"], [data-testid=\"user-prompt-bubble\"], .ds-markdown, .ds-message, [data-message-author-role], .response-message-content, .user-message, .chat-user-message, textarea, [contenteditable=\"true\"], nav, aside, bard-sidenav, mat-sidenav";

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
  const isOwnUi = (el) => Boolean(el && el.closest && el.closest('#rebound-autocontinue-host, #rebound-aistudio-host'));
  // Answers keep their lines: code is unusable without them.
  const keep = (s) => String(s || '').trim();
  const lastChars = (s, n) => Array.from(s).slice(-n).join('');
  const firstChars = (s, n) => Array.from(s).slice(0, n).join('');
  const chatText = {CHAT_TEXT_SELECTOR:?};
  const isChatText = (el) => Boolean((el.closest && el.closest(chatText)) || (el.querySelector && el.querySelector(chatText)));
  const isJunk = (s) => {{
    const low = norm(s).toLowerCase();
    if (!low) return true;
    if (/^(more_vert|more_horiz|refresh|sync|menu|close|expand_more|expand_less|keyboard_arrow_down|arrow_drop_down|settings|tune|add|mic|send|stop)$/.test(low)) return true;
    return !/[a-z0-9]/i.test(low);
  }};
  const firstVisible = (selectors, excludeFn) => {{
    for (const sel of selectors) {{
      const els = Array.from(document.querySelectorAll(sel));
      for (const el of els) {{
        if (!isVisible(el)) continue;
        if (excludeFn && excludeFn(el)) continue;
        return el;
      }}
    }}
    return null;
  }};
  const isStopBtn = (b) => {{
    if (!isVisible(b)) return false;
    const lbl = norm((b.getAttribute('aria-label') || '') + ' ' + (b.innerText || '')).toLowerCase();
    if (!lbl || /stop\s*sequence|add\s*stop|clear\s*stop|s[e\u00e9]quence.*arr[e\u00ea]t/i.test(lbl)) return false;
    return /^(stop|cancel|arr\u00eater|annuler)(\s+(response|generating|generation|streaming|request|run|r\u00e9ponse|la\s+g\u00e9n\u00e9ration|la\s+r\u00e9ponse))?$/i.test(lbl)
      || /\b(stop\s+(generating|response|streaming|run|execution)|cancel\s+(generation|request|run)|arr\u00eater\s+(la\s+g\u00e9n\u00e9ration|la\s+r\u00e9ponse))\b/i.test(lbl);
  }};

  let model = '';
  let effort = '';
  let streaming = false;
  let assistantTexts = [];
  let thoughtTexts = [];
  let accountLabel = '';
  const collectThoughts = (selectors) => {{
    for (const sel of selectors) {{
      const els = Array.from(document.querySelectorAll(sel));
      for (const el of els) {{
        if (isOwnUi(el)) continue;
        const clone = el.cloneNode(true);
        clone.querySelectorAll('button').forEach(x => x.remove());
        const t = String(clone.innerText || clone.textContent || '').trim();
        if (t && !thoughtTexts.includes(t)) thoughtTexts.push(t);
      }}
    }}
  }};

  const acctNodes = Array.from(document.querySelectorAll('a[aria-label*="Google" i], button[aria-label*="Google" i], button[aria-label*="Account" i], button[aria-label*="Compte" i]'));
  for (const el of acctNodes) {{
    const lbl = norm(el.getAttribute('aria-label') || el.innerText);
    if (/@/.test(lbl)) {{ accountLabel = lbl.slice(0, 120); break; }}
  }}

  if (surface === 'gemini_web') {{
    const isRefresh = (el) => /resync|refresh|reload/i.test(norm((el.getAttribute('aria-label') || '') + ' ' + (el.getAttribute('title') || '') + ' ' + (el.className || '')));
    const modelBtn = firstVisible([
      '[data-test-id="bard-mode-menu-button"]',
      'button.gm-pill-btn[aria-pressed="true"]',
      'button.gm-pill-btn.active',
      'button[aria-label*="mode picker" i]',
      'button[aria-label*="model" i]',
      '.input-area-switch button'
    ], isRefresh);
    if (modelBtn) {{
      const txt = norm(modelBtn.innerText);
      const aria = norm(modelBtn.getAttribute('aria-label'));
      model = !isJunk(txt) ? txt : (!isJunk(aria) ? aria : '');
    }}

    const effortBadge = firstVisible([
      '.gm-effort-badge',
      '#gemini-effort-slider-pill',
      '[data-effort]',
      'button[aria-label*="reasoning effort" i]',
      'button[aria-label*="thinking" i]'
    ], (el) => isRefresh(el) || /more_vert|more_horiz/i.test(norm(el.innerText)));
    if (effortBadge) {{
      const raw = norm(effortBadge.getAttribute('data-effort') || effortBadge.innerText || effortBadge.getAttribute('aria-label'));
      if (!isJunk(raw)) {{
        const m = raw.match(/\b(xhigh|max|high|medium|low|extended|deep)\b/i);
        effort = m ? m[1].toLowerCase() : raw;
      }}
    }}
    if (!effort && model) {{
      const m = model.match(/\b(xhigh|max|high|medium|low|thinking|pro|deep|neon)\b/i);
      if (m) effort = m[1].toLowerCase();
    }}

    const stopBtn = Array.from(document.querySelectorAll('button')).find(isStopBtn);
    streaming = Boolean(stopBtn);

    const respWrappers = Array.from(document.querySelectorAll('model-response'));
    if (respWrappers.length > 0) {{
      for (const r of respWrappers) {{
        const inner = r.querySelector('message-content') || r.querySelector('.markdown, .model-response-text');
        let t = keep(inner ? inner.innerText : r.innerText);
        t = t.replace(/^Gemini said\s*/i, '').trim();
        if (t && !/^Connecting to\b/i.test(t)) assistantTexts.push(t);
      }}
    }} else {{
      const nodes = document.querySelectorAll('message-content, [data-message-author-role="model"], .model-response-text');
      for (const n of nodes) {{
        const t = keep(n.innerText);
        if (t) assistantTexts.push(t);
      }}
    }}
    collectThoughts(['model-thoughts', '.thoughts-container', '.thought-panel']);
  }} else if (surface === 'claude_web') {{
    const modelBtn = firstVisible(['[data-testid="model-selector-dropdown"]', 'button[aria-label*="model" i]']);
    if (modelBtn) model = norm(modelBtn.innerText || modelBtn.getAttribute('aria-label'));
    const extBtn = Array.from(document.querySelectorAll('button')).find(b => isVisible(b) && /extended|thinking|effort/i.test(norm(b.innerText || b.getAttribute('aria-label'))));
    if (extBtn) {{
      const pressed = extBtn.getAttribute('aria-pressed') || extBtn.getAttribute('data-state') || '';
      effort = norm((extBtn.innerText || extBtn.getAttribute('aria-label') || '') + ' ' + pressed);
    }}
    const stopBtn = document.querySelector('button[aria-label*="Stop" i], button[aria-label*="Arr\u00eater" i], button[data-testid="stop-button"]');
    streaming = Boolean(stopBtn && isVisible(stopBtn));
    const nodes = document.querySelectorAll('[data-is-streaming], .font-claude-response, .font-claude-message');
    for (const n of nodes) {{
      const t = keep(n.innerText);
      if (t) assistantTexts.push(t);
    }}
    collectThoughts(['[data-testid*="thinking" i]', '[class*="thinking-content" i]', '[class*="thought-content" i]']);
  }} else if (surface === 'ai_studio') {{
    const modelBtn = firstVisible(['[data-test-id="model-selector"]', '.model-selector-card', 'button[aria-label*="model" i]']);
    if (modelBtn) model = norm(modelBtn.innerText || modelBtn.getAttribute('aria-label'));
    const thinkEl = firstVisible(['[data-test-id="thinking-level-select"]', '[aria-label*="thinking" i]']);
    if (thinkEl) effort = norm(thinkEl.innerText || thinkEl.value || thinkEl.getAttribute('aria-label'));
    const stopBtn = Array.from(document.querySelectorAll('button')).find(isStopBtn);
    streaming = Boolean(stopBtn);
    const nodes = document.querySelectorAll('ms-chat-turn[data-turn-role="Model"], .model-prompt-container');
    for (const n of nodes) {{
      const t = keep(n.innerText);
      if (t) assistantTexts.push(t);
    }}
    collectThoughts(['ms-thought-chunk', '[class*="thought-content" i]', '[class*="thinking-content" i]']);
  }} else if (surface === 'deepseek') {{
    model = 'DeepSeek';
    const dtBtn = Array.from(document.querySelectorAll('button, [role="button"]')).find(b => isVisible(b) && /deepthink|r1|raisonnement|\u6df1\u5ea6\u601d\u8003/i.test(norm((b.innerText || '') + ' ' + (b.getAttribute('aria-label') || ''))));
    if (dtBtn) {{
      const pressed = (dtBtn.getAttribute('aria-pressed') || dtBtn.getAttribute('data-state') || '').toLowerCase();
      const cls = String(dtBtn.className || '').toLowerCase();
      const isOn = pressed === 'true' || pressed === 'on' || /selected|active/.test(cls);
      effort = isOn ? 'DeepThink on' : 'DeepThink off';
    }}
    const stopBtn = document.querySelector('button[aria-label*="Stop" i], button[aria-label*="Arr\u00eater" i], [role="button"][aria-label*="Stop" i], [data-is-streaming="true"], .ds-loading');
    streaming = Boolean(stopBtn && isVisible(stopBtn));
    collectThoughts(['.ds-think-content', '.ds-thinking-content', '[data-testid="think-content"]']);
    const nodes = Array.from(document.querySelectorAll('.ds-markdown, [data-message-author-role="assistant"]'));
    for (const n of nodes) {{
      const clone = n.cloneNode(true);
      clone.querySelectorAll('.ds-think-content, .ds-thinking-content, [data-testid="think-content"], button').forEach(x => x.remove());
      const t = keep(clone.innerText || clone.textContent);
      if (t) assistantTexts.push(t);
    }}
  }} else if (surface === 'qwen') {{
    const modelBtn = firstVisible(['[class*="model-selector"] button', 'button[aria-label*="model" i]', '[class*="model-name"]']);
    model = modelBtn ? norm(modelBtn.innerText || modelBtn.getAttribute('aria-label')) : 'Qwen';
    const thinkBtn = Array.from(document.querySelectorAll('button, [role="button"]')).find(b => isVisible(b) && /\bthinking\b|think|raisonnement|\u6df1\u5ea6\u601d\u8003/i.test(norm((b.innerText || '') + ' ' + (b.getAttribute('aria-label') || ''))));
    if (thinkBtn) {{
      const pressed = (thinkBtn.getAttribute('aria-pressed') || thinkBtn.getAttribute('data-state') || '').toLowerCase();
      const cls = String(thinkBtn.className || '').toLowerCase();
      const isOn = pressed === 'true' || pressed === 'on' || /selected|active/.test(cls);
      effort = isOn ? 'Thinking on' : 'Thinking off';
    }}
    const stopBtn = document.querySelector('.message-input-right-button-stop, button[aria-label*="Stop" i], button[aria-label*="Arr\u00eater" i], [data-is-streaming="true"]');
    streaming = Boolean(stopBtn && isVisible(stopBtn));
    collectThoughts(['[class*="think-content"]', '[class*="thinking-content"]', '[data-testid="think-content"]']);
    const nodes = Array.from(document.querySelectorAll('.response-message-content.phase-answer, .response-message-content, [data-message-author-role="assistant"]'));
    for (const n of nodes) {{
      const clone = n.cloneNode(true);
      clone.querySelectorAll('.qwen-chat-thinking-status-card-title-text, [class*="thinking-status"], [class*="think-content"], button').forEach(x => x.remove());
      const t = keep(clone.innerText || clone.textContent);
      if (t) assistantTexts.push(t);
    }}
  }} else {{
    const modelBtn = firstVisible(['[data-testid="model-switcher-dropdown-button"]', 'button[aria-label*="Model" i]']);
    if (modelBtn) model = norm(modelBtn.innerText || modelBtn.getAttribute('aria-label'));
    const stopBtn = document.querySelector('[data-testid="stop-button"], button[aria-label*="Stop" i], button[aria-label*="Arr\u00eater" i]');
    streaming = Boolean(stopBtn && isVisible(stopBtn));
    const nodes = document.querySelectorAll('[data-message-author-role="assistant"]');
    for (const n of nodes) {{
      const t = keep(n.innerText);
      if (t) assistantTexts.push(t);
    }}
  }}

  let autoContinue = null;
  try {{
    if (window.__reboundAutoContinueControl && typeof window.__reboundAutoContinueControl.getState === 'function') {{
      autoContinue = window.__reboundAutoContinueControl.getState();
    }} else if (document.documentElement && document.documentElement.dataset && document.documentElement.dataset.reboundAcState) {{
      autoContinue = JSON.parse(document.documentElement.dataset.reboundAcState);
    }}
  }} catch (e) {{ autoContinue = null; }}

  let accountRisk = null;
  try {{
    const riskNodes = Array.from(document.querySelectorAll('[role="alert"], [role="dialog"], [role="alertdialog"], [class*="banner" i], [class*="warning" i], [class*="error" i], [class*="notice" i], [class*="suspend" i], [class*="captcha" i], iframe[src*="turnstile" i], iframe[src*="captcha" i], p, div'));
    for (const el of riskNodes) {{
      if (isOwnUi(el) || !isVisible(el)) continue;
      if (el.tagName === 'IFRAME') {{
        accountRisk = {{ kind: 'captcha_challenge', reason: 'CAPTCHA / Turnstile iframe detected', lockedUntilMs: 0, snippet: String(el.getAttribute('src') || 'captcha').slice(0, 140) }};
        break;
      }}
      if (isChatText(el)) continue;
      const raw = norm(el.innerText || el.textContent);
      if (!raw || raw.length < 12 || raw.length > 360) continue;
      const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
      if (/\b(?:votre\s+compte\s+a\s+ete\s+suspendu|compte\s+(?:suspendu|restreint|bloque|desactive)|infraction\s+aux?\s+politiques?\s+d['\u2019]utilisation|account\s+(?:has\s+been\s+)?(?:suspended|banned|disabled|restricted|locked|terminated)|violat(?:ed|ion\s+of)\s+(?:our\s+)?(?:usage\s+)?polic(?:y|ies)|terms\s+of\s+(?:use|service)\s+violation)\b/i.test(ascii) || /(?:\u8d26\u53f7\u5df2\u88ab(?:\u6682\u505c|\u5c01\u7981|\u9650\u5236)|\u8fdd\u53cd\u4f7f\u7528\u653f\u7b56)/.test(raw)) {{
        accountRisk = {{ kind: 'account_suspended', reason: 'Account suspension / policy violation banner', lockedUntilMs: 0, snippet: raw.slice(0, 180) }};
        break;
      }}
      if (/\b(?:verify\s+you\s+are\s+(?:a\s+)?human|human\s+verification|verifiez\s+que\s+vous\s+etes\s+(?:un\s+)?humain|complete\s+(?:the\s+)?(?:captcha|security\s+check)|cloudflare\s+turnstile|unusual\s+activity|activite\s+inhabituelle)\b/i.test(ascii)) {{
        const isUnusual = /\b(?:unusual\s+activity|activite\s+inhabituelle)\b/i.test(ascii);
        accountRisk = {{ kind: isUnusual ? 'unusual_activity' : 'captcha_challenge', reason: isUnusual ? 'Unusual activity warning' : 'Human verification / CAPTCHA', lockedUntilMs: 0, snippet: raw.slice(0, 180) }};
        break;
      }}
    }}
  }} catch (e) {{ accountRisk = null; }}

  const lastReply = assistantTexts.length ? assistantTexts[assistantTexts.length - 1] : '';
  const lastThought = thoughtTexts.length ? thoughtTexts[thoughtTexts.length - 1] : '';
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
    accountLabel,
    status,
    model,
    effort,
    autoContinue,
    accountRisk,
    messageCount: assistantTexts.length,
    lastReply: lastChars(lastReply, maxChars),
    preview: firstChars(lastReply, 280),
    thoughtChars: lastThought.length,
    lastThought: lastChars(lastThought, maxChars),
    thoughtPreview: firstChars(lastThought, 280),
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
  const escapeRe = (s) => String(s || '').replace(/[.*+?^${{}}()|[\]\\]/g, '\\$&');
  const isVisible = (el) => {{
    if (!el || !el.getBoundingClientRect) return false;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return false;
    const cs = getComputedStyle(el);
    return cs.display !== 'none' && cs.visibility !== 'hidden';
  }};
  const isOwnUi = (el) => Boolean(el && el.closest && el.closest('#rebound-autocontinue-host, #rebound-aistudio-host'));
  const isNavLink = (el) => Boolean(el && el.closest && el.closest('nav, aside, a[href]'));
  const firstVisible = (selectors, excludeFn) => {{
    for (const sel of selectors) {{
      const els = Array.from(document.querySelectorAll(sel));
      for (const el of els) {{
        if (!isVisible(el) || isOwnUi(el)) continue;
        if (excludeFn && excludeFn(el)) continue;
        return el;
      }}
    }}
    return null;
  }};
  const scoreOptionText = (label, needle) => {{
    const l = norm(label).toLowerCase();
    const q = norm(needle).toLowerCase();
    if (!l || !q) return 0;
    if (l === q) return 1000;
    const wb = new RegExp('\\b' + escapeRe(q) + '\\b', 'i');
    if (wb.test(l)) return 800 - Math.min(200, Math.abs(l.length - q.length));
    if (l.startsWith(q)) return 600 - Math.min(200, l.length);
    if (l.includes(q)) return 400 - Math.min(200, l.length);
    return 0;
  }};
  const pickBestOption = (needle, triggerEl) => {{
    const menuSelectors = [
      '[role="menu"] [role="menuitem"]',
      '[role="menu"] [role="menuitemradio"]',
      '[role="listbox"] [role="option"]',
      'mat-option',
      '[data-radix-popper-content-wrapper] button',
      '[data-radix-popper-content-wrapper] [role="menuitem"]',
      '[class*="popover" i] [role="option"]',
      '[class*="popover" i] button',
      '[class*="dropdown" i] [role="option"]',
      '[class*="dropdown" i] li',
      '[class*="dropdown" i] button',
      '[class*="menu" i] [role="option"]'
    ];
    const collectScored = (sels, skipNav) => {{
      const seen = new Set();
      const hits = [];
      for (const sel of sels) {{
        for (const el of Array.from(document.querySelectorAll(sel))) {{
          if (seen.has(el) || el === triggerEl || !isVisible(el) || isOwnUi(el)) continue;
          if (skipNav && isNavLink(el)) continue;
          const lbl = norm(el.innerText || el.getAttribute('aria-label') || el.textContent);
          const sc = scoreOptionText(lbl, needle);
          if (sc > 0) {{
            seen.add(el);
            hits.push({{ el, lbl, sc }});
          }}
        }}
      }}
      hits.sort((a, b) => b.sc - a.sc || a.lbl.length - b.lbl.length);
      return hits;
    }};
    let hits = collectScored(menuSelectors, false);
    if (!hits.length) {{
      hits = collectScored(['[role="menuitem"]', '[role="menuitemradio"]', '[role="option"]'], true);
    }}
    return hits.length ? hits[0] : null;
  }};
  const waitAndClickOption = async (needle, triggerEl, maxWaitMs) => {{
    const deadline = Date.now() + (maxWaitMs || 2200);
    while (Date.now() < deadline) {{
      const hit = pickBestOption(needle, triggerEl);
      if (hit) {{
        hit.el.click();
        await sleep(450);
        return hit.lbl;
      }}
      await sleep(150);
    }}
    return '';
  }};
  const dismissMenu = () => {{
    try {{
      document.dispatchEvent(new KeyboardEvent('keydown', {{ key: 'Escape', code: 'Escape', bubbles: true }}));
    }} catch (e) {{}}
  }};
  const getModelTrigger = () => {{
    const isRefresh = (el) => /resync|refresh|reload/i.test(norm((el.getAttribute('aria-label') || '') + ' ' + (el.getAttribute('title') || '') + ' ' + (el.className || '')));
    if (surface === 'gemini_web') {{
      return firstVisible(['[data-test-id="bard-mode-menu-button"]', 'button[aria-label*="mode picker" i]', 'button[aria-label*="model" i]', '.input-area-switch button'], isRefresh);
    }} else if (surface === 'claude_web') {{
      return firstVisible(['[data-testid="model-selector-dropdown"]', 'button[aria-label*="model" i]']);
    }} else if (surface === 'ai_studio') {{
      return firstVisible(['[data-test-id="model-selector"]', '.model-selector-card', 'button[aria-label*="model" i]']);
    }} else if (surface === 'deepseek') {{
      return null;
    }} else if (surface === 'qwen') {{
      return firstVisible(['[class*="model-selector"] button', 'button[aria-label*="model" i]', '[class*="model-selector"]']);
    }}
    return firstVisible(['[data-testid="model-switcher-dropdown-button"]', 'button[aria-label*="Model" i]']);
  }};
  const readTriggerLabel = (el) => el ? norm(el.innerText || el.getAttribute('aria-label') || el.textContent) : '';
  const actions = [];
  let modelSelectorFound = false;
  let modelOptionFound = false;
  let modelApplied = !wantModel;
  let modelVerified = !wantModel;
  let observedModel = '';

  if (wantModel) {{
    if (surface === 'deepseek') {{
      modelSelectorFound = true;
      modelOptionFound = true;
      modelApplied = true;
      modelVerified = true;
      observedModel = 'DeepSeek';
      actions.push('deepseek_no_model_dropdown');
    }} else {{
      let handledDirect = false;
      if (surface === 'gemini_web') {{
        const pills = Array.from(document.querySelectorAll('button.gm-pill-btn')).filter(el => isVisible(el) && !isOwnUi(el));
        const scoredPills = pills
          .map(p => ({{ el: p, lbl: norm((p.innerText || '') + ' ' + (p.getAttribute('title') || '')), sc: scoreOptionText(norm((p.innerText || '') + ' ' + (p.getAttribute('title') || '')), wantModel) }}))
          .filter(x => x.sc > 0)
          .sort((a, b) => b.sc - a.sc);
        if (scoredPills.length) {{
          const pill = scoredPills[0].el;
          modelSelectorFound = true;
          modelOptionFound = true;
          const isAlready = pill.getAttribute('aria-pressed') === 'true' || /\bactive\b/.test(String(pill.className || ''));
          if (!isAlready) {{
            pill.click();
            await sleep(400);
            actions.push('model_pill_clicked:' + norm(pill.innerText));
          }} else {{
            actions.push('model_pill_already_active:' + norm(pill.innerText));
          }}
          observedModel = norm(pill.innerText);
          modelApplied = true;
          modelVerified = pill.getAttribute('aria-pressed') === 'true' || /\bactive\b/.test(String(pill.className || '')) || observedModel.toLowerCase().includes(wantModel.toLowerCase());
          handledDirect = true;
        }}
      }}
      if (!handledDirect) {{
        const trigger = getModelTrigger();
        if (trigger) {{
          modelSelectorFound = true;
          const cur = readTriggerLabel(trigger);
          observedModel = cur;
          if (scoreOptionText(cur, wantModel) > 0) {{
            modelOptionFound = true;
            modelApplied = true;
            modelVerified = true;
            actions.push('model_already_active:' + cur);
          }} else {{
            trigger.click();
            const pickedLabel = await waitAndClickOption(wantModel, trigger, 2200);
            if (pickedLabel) {{
              modelOptionFound = true;
              const afterTrigger = getModelTrigger() || trigger;
              const afterLbl = readTriggerLabel(afterTrigger);
              observedModel = afterLbl || pickedLabel;
              const verifiedByTrigger = scoreOptionText(afterLbl, wantModel) > 0;
              modelVerified = verifiedByTrigger;
              modelApplied = true;
              actions.push(verifiedByTrigger ? ('model_selected_verified:' + afterLbl) : ('model_selected:' + pickedLabel));
            }} else {{
              dismissMenu();
              await sleep(150);
              modelApplied = false;
              modelVerified = false;
              actions.push('model_option_not_found:' + wantModel);
            }}
          }}
        }} else {{
          modelApplied = false;
          modelVerified = false;
          actions.push('model_selector_not_found');
        }}
      }}
    }}
  }} else {{
    const trigger = getModelTrigger();
    if (trigger) observedModel = readTriggerLabel(trigger);
  }}

  const wantHigh = /^(high|max|xhigh)$/i.test(wantEffort);
  const wantMaxExact = /^(max|xhigh)$/i.test(wantEffort);
  let effortControlFound = false;
  let effortApplied = true;
  let observedEffort = '';
  const readToggleOn = (btn) => {{
    const pressed = (btn.getAttribute('aria-pressed') || btn.getAttribute('data-state') || btn.getAttribute('aria-checked') || '').toLowerCase();
    const cls = String(btn.className || '').toLowerCase();
    return pressed === 'true' || pressed === 'on' || pressed === 'checked' || /\b(selected|active|is-active|checked)\b/.test(cls);
  }};

  if (surface === 'gemini_web') {{
    const badge = firstVisible(['.gm-effort-badge']);
    if (badge) {{
      effortControlFound = true;
      const matchesWant = (txt) => {{
        const low = norm(txt).toLowerCase();
        if (wantMaxExact) return /\b(max|xhigh)\b/.test(low);
        if (wantEffort.toLowerCase() === 'high') return /\bhigh\b/.test(low) && !/\b(xhigh|max)\b/.test(low);
        if (wantEffort.toLowerCase() === 'medium') return /\b(med|medium)\b/.test(low);
        if (wantEffort.toLowerCase() === 'low') return /\blow\b/.test(low);
        return low.includes(wantEffort.toLowerCase());
      }};
      let curEff = norm(badge.innerText || badge.getAttribute('aria-label'));
      if (matchesWant(curEff)) {{
        observedEffort = curEff;
        actions.push('effort_already_active:' + curEff);
      }} else {{
        let matched = false;
        for (let step = 0; step < 6; step++) {{
          badge.click();
          await sleep(280);
          curEff = norm(badge.innerText || badge.getAttribute('aria-label'));
          if (matchesWant(curEff)) {{
            matched = true;
            break;
          }}
        }}
        observedEffort = curEff;
        effortApplied = matched;
        actions.push(matched ? 'effort_cycled:' + curEff : 'effort_cycle_ended:' + curEff);
      }}
    }} else {{
      const sliderPill = firstVisible(['#gemini-effort-slider-pill', '[data-effort]']);
      if (sliderPill) {{
        effortControlFound = true;
        const curEff = norm(sliderPill.getAttribute('data-effort') || sliderPill.innerText);
        observedEffort = curEff;
        if (!curEff.toLowerCase().includes(wantEffort.toLowerCase())) {{
          sliderPill.click();
          const picked = await waitAndClickOption(wantEffort, sliderPill, 1500)
            || (wantMaxExact && (await waitAndClickOption('xhigh', sliderPill, 600) || await waitAndClickOption('max', sliderPill, 600)))
            || (wantHigh && await waitAndClickOption('high', sliderPill, 600));
          if (!picked) dismissMenu();
          effortApplied = Boolean(picked);
          observedEffort = norm(sliderPill.getAttribute('data-effort') || sliderPill.innerText) || picked || curEff;
          actions.push(picked ? 'effort_selected:' + wantEffort : 'effort_control_seen:' + curEff);
        }} else {{
          actions.push('effort_already_active:' + curEff);
        }}
      }} else {{
        actions.push('effort_uses_native_mode');
      }}
    }}
  }} else if (surface === 'claude_web') {{
    const extBtn = Array.from(document.querySelectorAll('button')).find(b => isVisible(b) && !isOwnUi(b) && /extended|thinking|effort/i.test(norm(b.innerText || b.getAttribute('aria-label'))));
    if (extBtn) {{
      effortControlFound = true;
      let isOn = readToggleOn(extBtn);
      if (wantHigh && !isOn) {{
        extBtn.click();
        await sleep(350);
        isOn = readToggleOn(extBtn);
        effortApplied = isOn;
        actions.push(isOn ? 'claude_extended_thinking_enabled' : 'claude_extended_thinking_toggle_unconfirmed');
      }} else if (!wantHigh && isOn) {{
        extBtn.click();
        await sleep(350);
        isOn = readToggleOn(extBtn);
        effortApplied = !isOn;
        actions.push(!isOn ? 'claude_extended_thinking_disabled' : 'claude_extended_thinking_disable_unconfirmed');
      }} else {{
        actions.push('claude_thinking_state:' + (isOn ? 'on' : 'off'));
      }}
      observedEffort = isOn ? 'Extended thinking on' : 'Extended thinking off';
    }} else {{
      actions.push('claude_effort_control_not_found');
    }}
  }} else if (surface === 'ai_studio') {{
    const thinkSel = firstVisible(['[data-test-id="thinking-level-select"]', '[aria-label*="thinking" i]']);
    if (thinkSel) {{
      effortControlFound = true;
      thinkSel.click();
      const picked = await waitAndClickOption(wantEffort, thinkSel, 1600)
        || (wantMaxExact && (await waitAndClickOption('xhigh', thinkSel, 600) || await waitAndClickOption('max', thinkSel, 600)))
        || (wantHigh && await waitAndClickOption('high', thinkSel, 600));
      if (!picked) dismissMenu();
      effortApplied = Boolean(picked);
      observedEffort = norm(thinkSel.innerText || thinkSel.value || thinkSel.getAttribute('aria-label')) || picked;
      actions.push(picked ? 'aistudio_thinking_selected:' + wantEffort : 'aistudio_thinking_unchanged');
    }} else {{
      actions.push('aistudio_thinking_control_not_found');
    }}
  }} else if (surface === 'deepseek') {{
    const dtBtn = Array.from(document.querySelectorAll('button, [role="button"]')).find(b => isVisible(b) && !isOwnUi(b) && /deepthink|r1|raisonnement|\u6df1\u5ea6\u601d\u8003/i.test(norm((b.innerText || '') + ' ' + (b.getAttribute('aria-label') || ''))));
    if (dtBtn) {{
      effortControlFound = true;
      let isOn = readToggleOn(dtBtn);
      if (wantHigh && !isOn) {{
        dtBtn.click();
        await sleep(350);
        isOn = readToggleOn(dtBtn);
        effortApplied = isOn;
        actions.push('deepseek_deepthink_enabled');
      }} else if (!wantHigh && isOn) {{
        dtBtn.click();
        await sleep(350);
        isOn = readToggleOn(dtBtn);
        effortApplied = !isOn;
        actions.push('deepseek_deepthink_disabled');
      }} else {{
        actions.push('deepseek_deepthink_state:' + (isOn ? 'on' : 'off'));
      }}
      observedEffort = isOn ? 'DeepThink on' : 'DeepThink off';
    }} else {{
      actions.push('deepseek_deepthink_control_not_found');
    }}
  }} else if (surface === 'qwen') {{
    const qtBtn = Array.from(document.querySelectorAll('button, [role="button"]')).find(b => isVisible(b) && !isOwnUi(b) && /\bthinking\b|think|raisonnement|\u6df1\u5ea6\u601d\u8003/i.test(norm((b.innerText || '') + ' ' + (b.getAttribute('aria-label') || ''))));
    if (qtBtn) {{
      effortControlFound = true;
      let isOn = readToggleOn(qtBtn);
      if (wantHigh && !isOn) {{
        qtBtn.click();
        await sleep(350);
        isOn = readToggleOn(qtBtn);
        effortApplied = isOn;
        actions.push('qwen_thinking_enabled');
      }} else if (!wantHigh && isOn) {{
        qtBtn.click();
        await sleep(350);
        isOn = readToggleOn(qtBtn);
        effortApplied = !isOn;
        actions.push('qwen_thinking_disabled');
      }} else {{
        actions.push('qwen_thinking_state:' + (isOn ? 'on' : 'off'));
      }}
      observedEffort = isOn ? 'Thinking on' : 'Thinking off';
    }} else {{
      actions.push('qwen_thinking_control_not_found');
    }}
  }}

  return {{
    ok: modelApplied && effortApplied,
    modelSelectorFound,
    modelOptionFound,
    modelApplied,
    modelVerified,
    observedModel,
    effortControlFound,
    effortApplied,
    observedEffort,
    actions
  }};
}})()"#
    )
}

pub fn js_configure_auto_continue_script(cfg: &AutoContinueConfig) -> String {
    let payload_json = serde_json::to_string(&cfg.to_js_payload()).unwrap_or_else(|_| "{}".to_string());
    format!(
        r#"(function() {{
  const cfg = {payload_json};
  const docRoot = document.documentElement;
  let directState = null;
  if (docRoot && docRoot.dataset) {{
    docRoot.dataset.reboundAcPendingConfig = JSON.stringify(cfg);
  }}
  if (window.__reboundAutoContinueControl && typeof window.__reboundAutoContinueControl.configure === 'function') {{
    try {{
      directState = window.__reboundAutoContinueControl.configure(cfg);
      if (docRoot && docRoot.dataset) delete docRoot.dataset.reboundAcPendingConfig;
    }} catch (e) {{}}
  }} else {{
    try {{
      document.dispatchEvent(new CustomEvent('rebound-autocontinue-configure', {{ detail: cfg }}));
    }} catch (e) {{}}
  }}
  let liveState = directState;
  if (!liveState && docRoot && docRoot.dataset && docRoot.dataset.reboundAcState) {{
    try {{ liveState = JSON.parse(docRoot.dataset.reboundAcState); }} catch (e) {{}}
  }}
  const pendingQueued = Boolean(docRoot && docRoot.dataset && docRoot.dataset.reboundAcPendingConfig);
  return {{
    ok: true,
    applied: Boolean(liveState) || pendingQueued,
    live: Boolean(liveState),
    pending: pendingQueued,
    requested: cfg,
    state: liveState
  }};
}})()"#
    )
}

fn js_focus_composer_script() -> &'static str {
    r#"(function() {
  const isVisible = (el) => {
    if (!el || !el.getBoundingClientRect) return false;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return false;
    const cs = getComputedStyle(el);
    return cs.display !== 'none' && cs.visibility !== 'hidden';
  };
  const excluded = '#rebound-autocontinue-host, nav, aside, [role="dialog"], [role="alertdialog"]';
  const selectors = [
    'textarea.message-input-textarea',
    'div.ql-editor[contenteditable="true"]',
    '[data-lexical-editor="true"][contenteditable="true"]',
    'div.ProseMirror[contenteditable="true"]',
    '[role="textbox"][contenteditable="true"]',
    'textarea[aria-label*="prompt" i]',
    'textarea[placeholder]',
    'textarea'
  ];
  for (const sel of selectors) {
    const matches = Array.from(document.querySelectorAll(sel)).filter(el => isVisible(el) && !(el.closest && el.closest(excluded)));
    if (matches.length) {
      matches.sort((a, b) => b.getBoundingClientRect().bottom - a.getBoundingClientRect().bottom);
      const target = matches[0];
      target.focus();
      try {
        if (target.tagName === 'TEXTAREA' || target.tagName === 'INPUT') {
          if (target.value) {
            const proto = target.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
            const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set;
            if (setter) setter.call(target, ''); else target.value = '';
            target.dispatchEvent(new Event('input', { bubbles: true }));
          }
        } else if ((target.innerText || target.textContent || '').replace(/[\u200B-\u200D\uFEFF\s]/g, '') || target.querySelector('[data-at-mention-chip]')) {
          const selection = window.getSelection && window.getSelection();
          if (selection) {
            const range = document.createRange();
            range.selectNodeContents(target);
            selection.removeAllRanges();
            selection.addRange(range);
          }
          try { document.execCommand('selectAll', false); } catch (e) {}
          try { document.execCommand('delete', false); } catch (e) {}
        }
      } catch (e) {}
      return { ok: true, selector: sel, tag: target.tagName };
    }
  }
  return { ok: false, error: 'Composer input not found or not visible' };
})()"#
}

fn js_check_composer_chip_script(expected_prompt: &str) -> String {
    let (head_anchor, tail_anchor, min_expected_len) = extract_prompt_verify_anchors(expected_prompt);
    format!(
        r#"(function() {{
  const headAnchor = {head_anchor:?};
  const tailAnchor = {tail_anchor:?};
  const minExpectedLen = {min_expected_len};
  const norm = (s) => String(s || '').replace(/[\u200B-\u200D\uFEFF]/g, '').replace(/\s+/g, ' ').trim();
  const isVisible = (el) => {{
    if (!el || !el.getBoundingClientRect) return false;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return false;
    const cs = getComputedStyle(el);
    return cs.display !== 'none' && cs.visibility !== 'hidden';
  }};
  const excluded = '#rebound-autocontinue-host, nav, aside, [role="dialog"], [role="alertdialog"]';
  const composerSelectors = [
    'div.ql-editor[contenteditable="true"]',
    '[data-lexical-editor="true"][contenteditable="true"]',
    'div.ProseMirror[contenteditable="true"]',
    '[role="textbox"][contenteditable="true"]',
    'textarea'
  ];
  let composer = null;
  for (const sel of composerSelectors) {{
    const matches = Array.from(document.querySelectorAll(sel)).filter(el => isVisible(el) && !(el.closest && el.closest(excluded)));
    if (matches.length) {{
      matches.sort((a, b) => b.getBoundingClientRect().bottom - a.getBoundingClientRect().bottom);
      composer = matches[0];
      break;
    }}
  }}
  if (!composer) return {{ ok: false, mentionChips: 0, textIntact: false }};
  const curText = norm(composer.value !== undefined ? composer.value : (composer.innerText || composer.textContent));
  const chips = Array.from(composer.querySelectorAll('[data-at-mention-chip]')).map(el => ({{
    name: norm(el.getAttribute('data-doc-chip-title') || el.textContent),
    tool: String(el.getAttribute('data-mention-tool-name') || '')
  }}));
  const headOk = !headAnchor || curText.includes(headAnchor);
  const tailOk = !tailAnchor || curText.includes(tailAnchor);
  const tailOrderOk = !tailAnchor || curText.endsWith(tailAnchor) || (curText.lastIndexOf(tailAnchor) >= Math.max(0, curText.length - tailAnchor.length - 8));
  const lenOk = minExpectedLen <= 0 || curText.length >= minExpectedLen;
  return {{
    ok: true,
    mentionChips: chips.length,
    chips,
    textIntact: headOk && tailOk && tailOrderOk && lenOk,
    headOk,
    tailOk,
    tailOrderOk,
    lenOk,
    observedLen: curText.length
  }};
}})()"#
    )
}

fn js_submit_composer_script(expected_prompt: &str) -> String {
    let (head_anchor, tail_anchor, min_expected_len) = extract_prompt_verify_anchors(expected_prompt);
    format!(
        r#"(function() {{
  const headAnchor = {head_anchor:?};
  const tailAnchor = {tail_anchor:?};
  const minExpectedLen = {min_expected_len};
  const norm = (s) => String(s || '').replace(/[\u200B-\u200D\uFEFF]/g, '').replace(/\s+/g, ' ').trim();
  const isVisible = (el) => {{
    if (!el || !el.getBoundingClientRect) return false;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return false;
    const cs = getComputedStyle(el);
    return cs.display !== 'none' && cs.visibility !== 'hidden';
  }};
  const excluded = '#rebound-autocontinue-host, nav, aside, [role="dialog"], [role="alertdialog"]';
  const composerSelectors = [
    'textarea.message-input-textarea',
    'div.ql-editor[contenteditable="true"]',
    '[data-lexical-editor="true"][contenteditable="true"]',
    'div.ProseMirror[contenteditable="true"]',
    '[role="textbox"][contenteditable="true"]',
    'textarea'
  ];
  let composer = null;
  for (const sel of composerSelectors) {{
    const matches = Array.from(document.querySelectorAll(sel)).filter(el => isVisible(el) && !(el.closest && el.closest(excluded)));
    if (matches.length) {{
      matches.sort((a, b) => b.getBoundingClientRect().bottom - a.getBoundingClientRect().bottom);
      composer = matches[0];
      break;
    }}
  }}
  if (!composer) {{
    return {{ ok: false, status: 'composer_missing', textConfirmed: false, reason: 'Composer not found before submit' }};
  }}
  const curText = norm(composer.value !== undefined ? composer.value : (composer.innerText || composer.textContent));
  const mentionChips = composer.querySelectorAll ? composer.querySelectorAll('[data-at-mention-chip]').length : 0;
  const headOk = !headAnchor || curText.includes(headAnchor);
  const tailOk = !tailAnchor || curText.includes(tailAnchor);
  const tailOrderOk = !tailAnchor || curText.endsWith(tailAnchor) || (curText.lastIndexOf(tailAnchor) >= Math.max(0, curText.length - tailAnchor.length - 8));
  const lenOk = minExpectedLen <= 0 || curText.length >= minExpectedLen;
  const textConfirmed = headOk && tailOk && tailOrderOk && lenOk;
  if (!textConfirmed) {{
    return {{
      ok: false,
      status: 'text_mismatch',
      textConfirmed: false,
      headOk,
      tailOk,
      tailOrderOk,
      lenOk,
      observedLen: curText.length,
      expectedMinLen: minExpectedLen,
      mentionChips,
      reason: !headOk
        ? 'Prompt head not confirmed in composer before submit'
        : (!tailOk || !tailOrderOk)
          ? 'Prompt tail missing or scrambled in composer before submit'
          : 'Prompt length truncated in composer before submit'
    }};
  }}
  const isExcludedControl = (b) => {{
    if (b.closest && b.closest(excluded)) return true;
    const label = norm((b.getAttribute('aria-label') || '') + ' ' + (b.innerText || '') + ' ' + (b.getAttribute('title') || '')).toLowerCase();
    return /\bstop\b|arr\u00eater|dictat|microphone|voice|speech|\bmicro\b|voix|deepthink|\bsearch\b|recherch|attach|upload|joindre|\u6df1\u5ea6\u601d\u8003|\u8054\u7f51\u641c\u7d22/.test(label) || b.getAttribute('aria-pressed') !== null;
  }};
  const sendSelectors = [
    '.message-input-right-button-send',
    'button[aria-label*="Send" i]',
    'button[aria-label*="Envoyer" i]',
    'button[data-testid="send-button"]',
    'button.send-button',
    'button[type="submit"]'
  ];
  let sawDisabledSend = false;
  for (const sel of sendSelectors) {{
    const btns = Array.from(document.querySelectorAll(sel));
    for (const b of btns) {{
      if (!isVisible(b) || isExcludedControl(b)) continue;
      if (b.disabled || b.getAttribute('aria-disabled') === 'true') {{
        sawDisabledSend = true;
        continue;
      }}
      b.click();
      return {{ ok: true, status: 'clicked', method: 'click', textConfirmed: true, mentionChips, selector: sel }};
    }}
  }}
  if (sawDisabledSend) {{
    return {{ ok: false, status: 'send_disabled', textConfirmed: true, mentionChips, reason: 'Send button is still disabled while page initializes' }};
  }}
  return {{ ok: true, status: 'need_enter', method: 'need_enter', textConfirmed: true, mentionChips }};
}})()"#
    )
}

fn js_verify_submitted_script(surface: WebSurfaceKind, expected_prompt: &str) -> String {
    let surf = surface.as_str();
    let (head_anchor, _, _) = extract_prompt_verify_anchors(expected_prompt);
    let prefix: String = head_anchor.chars().take(24).collect();
    format!(
        r#"(function() {{
  const surface = {surf:?};
  const prefix = {prefix:?};
  const norm = (s) => String(s || '').replace(/[\u200B-\u200D\uFEFF]/g, '').replace(/\s+/g, ' ').trim();
  const isVisible = (el) => {{
    if (!el || !el.getBoundingClientRect) return false;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return false;
    const cs = getComputedStyle(el);
    return cs.display !== 'none' && cs.visibility !== 'hidden';
  }};
  const excluded = '#rebound-autocontinue-host, nav, aside, [role="dialog"], [role="alertdialog"]';
  const composerSelectors = [
    'textarea.message-input-textarea',
    'div.ql-editor[contenteditable="true"]',
    '[data-lexical-editor="true"][contenteditable="true"]',
    'div.ProseMirror[contenteditable="true"]',
    '[role="textbox"][contenteditable="true"]',
    'textarea'
  ];
  let curText = '';
  for (const sel of composerSelectors) {{
    const matches = Array.from(document.querySelectorAll(sel)).filter(el => isVisible(el) && !(el.closest && el.closest(excluded)));
    if (matches.length) {{
      matches.sort((a, b) => b.getBoundingClientRect().bottom - a.getBoundingClientRect().bottom);
      curText = norm(matches[0].value !== undefined ? matches[0].value : matches[0].innerText);
      break;
    }}
  }}
  const stillInComposer = prefix ? curText.includes(norm(prefix)) : curText.length > 0;
  let streaming = false;
  if (surface === 'deepseek') {{
    streaming = Boolean(document.querySelector('button[aria-label*="Stop" i], button[aria-label*="Arr\u00eater" i], [data-is-streaming="true"], .ds-loading'));
  }} else if (surface === 'qwen') {{
    streaming = Boolean(document.querySelector('.message-input-right-button-stop, button[aria-label*="Stop" i], [data-is-streaming="true"]'));
  }} else {{
    const sb = document.querySelector('button[data-testid="stop-button"], button[aria-label*="Stop generating" i], button[aria-label*="Stop response" i], button[aria-label*="Arr\u00eater" i]');
    streaming = Boolean(sb && isVisible(sb));
  }}
  return {{
    submitted: !stillInComposer,
    stillInComposer,
    composerChars: curText.length,
    streaming
  }};
}})()"#
    )
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TabReadyReport {
    ready: bool,
    url_matched: bool,
    composer_ready: bool,
    controls_ready: bool,
    ready_state: String,
    elapsed_ms: u64,
}

async fn wait_for_tab_ready(
    cdp: &mut CdpClient,
    session_id: &str,
    surface: WebSurfaceKind,
    max_wait: Duration,
    step_timeout: Duration,
    wait_for_controls: bool,
) -> TabReadyReport {
    let start = Instant::now();
    let ready_js = js_composer_ready_script(surface);
    let mut last_url_matched = false;
    let mut last_composer = false;
    let mut last_controls = false;
    let mut last_ready_state = String::new();
    let mut composer_seen_at: Option<Instant> = None;
    let controls_grace = Duration::from_secs(6);

    while start.elapsed() < max_wait {
        if let Ok(val) = cdp
            .eval_json(session_id, &ready_js, step_timeout.min(Duration::from_secs(2)))
            .await
        {
            last_url_matched = val.get("urlMatched").and_then(|v| v.as_bool()).unwrap_or(false);
            last_composer = val.get("composerReady").and_then(|v| v.as_bool()).unwrap_or(false);
            last_controls = val.get("controlsReady").and_then(|v| v.as_bool()).unwrap_or(false);
            last_ready_state = val
                .get("readyState")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            if last_url_matched && last_composer {
                let seen_at = *composer_seen_at.get_or_insert_with(Instant::now);
                let controls_satisfied = !wait_for_controls || last_controls;
                let doc_complete = last_ready_state == "complete";
                if (doc_complete && controls_satisfied) || seen_at.elapsed() >= controls_grace {
                    // Brief hydration settle, then confirm composer is still mounted after SPA boot/redirect.
                    tokio::time::sleep(Duration::from_millis(800)).await;
                    if let Ok(confirm) = cdp
                        .eval_json(session_id, &ready_js, step_timeout.min(Duration::from_secs(2)))
                        .await
                    {
                        last_url_matched = confirm.get("urlMatched").and_then(|v| v.as_bool()).unwrap_or(last_url_matched);
                        last_composer = confirm.get("composerReady").and_then(|v| v.as_bool()).unwrap_or(last_composer);
                        last_controls = confirm.get("controlsReady").and_then(|v| v.as_bool()).unwrap_or(last_controls);
                        last_ready_state = confirm
                            .get("readyState")
                            .and_then(|v| v.as_str())
                            .unwrap_or(&last_ready_state)
                            .to_string();
                        if last_url_matched && last_composer {
                            return TabReadyReport {
                                ready: last_ready_state == "complete" || seen_at.elapsed() >= controls_grace,
                                url_matched: last_url_matched,
                                composer_ready: last_composer,
                                controls_ready: last_controls,
                                ready_state: last_ready_state,
                                elapsed_ms: start.elapsed().as_millis() as u64,
                            };
                        }
                    }
                    // Composer disappeared mid-hydration/redirect — continue waiting.
                    composer_seen_at = None;
                }
            } else {
                composer_seen_at = None;
            }
        }
        tokio::time::sleep(Duration::from_millis(350)).await;
    }

    TabReadyReport {
        ready: last_url_matched && last_composer && last_ready_state == "complete",
        url_matched: last_url_matched,
        composer_ready: last_composer,
        controls_ready: last_controls,
        ready_state: last_ready_state,
        elapsed_ms: start.elapsed().as_millis() as u64,
    }
}

async fn configure_tab_with_retries(
    cdp: &mut CdpClient,
    session_id: &str,
    surface: WebSurfaceKind,
    model_arg: Option<&str>,
    effort_arg: &str,
    max_wait: Duration,
    step_timeout: Duration,
) -> (Value, u32) {
    let script = js_configure_tab_script(surface, model_arg, effort_arg);
    let start = Instant::now();
    let max_attempts: u32 = 4;
    let mut attempts: u32 = 0;
    let mut last_cfg = json!({ "ok": false, "actions": ["configure_not_run"] });

    while attempts < max_attempts && start.elapsed() < max_wait {
        attempts += 1;
        if let Ok(cfg) = cdp.eval_json(session_id, &script, step_timeout).await {
            last_cfg = cfg;
            let model_ok = model_arg.is_none()
                || surface == WebSurfaceKind::DeepSeek
                || last_cfg.get("modelApplied").and_then(|v| v.as_bool()) == Some(true);
            let effort_found = last_cfg
                .get("effortControlFound")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let effort_ok = last_cfg
                .get("effortApplied")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let effort_retry_needed = !effort_ok || (!effort_found && attempts < 2);
            if model_ok && !effort_retry_needed {
                break;
            }
        }
        if attempts < max_attempts && start.elapsed() + Duration::from_millis(850) < max_wait {
            tokio::time::sleep(Duration::from_millis(850)).await;
        } else {
            break;
        }
    }

    (last_cfg, attempts)
}

async fn send_enter_key(cdp: &mut CdpClient, session_id: &str) {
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

async fn focus_and_insert_atomic(
    cdp: &mut CdpClient,
    session_id: &str,
    prompt: &str,
    timeout: Duration,
) -> Result<()> {
    let mut focused = false;
    let mut focus_err = String::from("composer not found");
    for attempt in 0..3 {
        match cdp.eval_json(session_id, js_focus_composer_script(), timeout).await {
            Ok(val) if val.get("ok").and_then(|v| v.as_bool()) == Some(true) => {
                focused = true;
                break;
            }
            Ok(val) => {
                focus_err = val
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or("composer not found")
                    .to_string();
            }
            Err(e) => {
                focus_err = e.to_string();
            }
        }
        if attempt < 2 {
            tokio::time::sleep(Duration::from_millis(350)).await;
        }
    }
    if !focused {
        bail!("Cannot inject prompt: {focus_err}");
    }

    // Single atomic Input.insertText avoids mid-prompt caret jumps in rich editors
    // (Gemini Web Quill inline-chips/linkification, Lexical, ProseMirror) that scramble text
    // when long prompts are split into multiple chunks.
    cdp.send_cmd(
        Some(session_id),
        "Input.insertText",
        json!({ "text": prompt }),
        timeout,
    )
    .await?;
    Ok(())
}

#[cfg(test)]
async fn send_prompt_to_tab(
    cdp: &mut CdpClient,
    session_id: &str,
    surface: WebSurfaceKind,
    prompt: &str,
    timeout: Duration,
) -> Result<Value> {
    send_prompt_to_tab_with_connectors(cdp, session_id, surface, prompt, &[], timeout).await
}

async fn send_prompt_to_tab_with_connectors(
    cdp: &mut CdpClient,
    session_id: &str,
    surface: WebSurfaceKind,
    prompt: &str,
    connector_candidates: &[String],
    timeout: Duration,
) -> Result<Value> {
    // A prompt typed while the chat answers stays in the box, and a draft there would be lost.
    let before = cdp
        .eval_json(session_id, &js_verify_submitted_script(surface, prompt), timeout)
        .await
        .unwrap_or(Value::Null);
    if before["streaming"] == true {
        bail!("The chat is still answering: nothing was sent. Wait until its status is no longer 'streaming'.");
    }
    if before["composerChars"].as_u64().unwrap_or(0) > 0 && before["stillInComposer"] == false {
        bail!("composer_not_empty: the input box already holds a draft: nothing was sent.");
    }

    let mut chosen_prompt = prompt.to_string();
    let mut chosen_connector: Option<String> = None;
    let mut connector_chip_verified: Option<bool> = None;

    if surface == WebSurfaceKind::GeminiWeb
        && !connector_candidates.is_empty()
        && !prompt_has_leading_gemini_mcp_mention(prompt)
    {
        let mut matched_chip = false;
        let check_js = js_check_composer_chip_script(prompt);
        for (idx, cand) in connector_candidates.iter().enumerate() {
            let candidate_prompt = format!("{cand} {prompt}");
            focus_and_insert_atomic(cdp, session_id, &candidate_prompt, timeout).await?;
            // Give Gemini Web's Quill inline-chip parser a brief moment to resolve @Rebound Mcp/...
            let mut chips = 0u64;
            for _ in 0..3 {
                tokio::time::sleep(Duration::from_millis(180)).await;
                if let Ok(chk) = cdp
                    .eval_json(session_id, &check_js, timeout.min(Duration::from_secs(2)))
                    .await
                {
                    chips = chk.get("mentionChips").and_then(|v| v.as_u64()).unwrap_or(0);
                    if chips > 0 {
                        break;
                    }
                }
            }
            if chips > 0 {
                chosen_prompt = candidate_prompt;
                chosen_connector = Some(cand.clone());
                connector_chip_verified = Some(true);
                matched_chip = true;
                break;
            }
            if idx == 0 {
                chosen_prompt = candidate_prompt;
                chosen_connector = Some(cand.clone());
            }
        }
        if !matched_chip {
            connector_chip_verified = Some(false);
            // If we tried fallback aliases and none matched, restore the primary candidate cleanly.
            if connector_candidates.len() > 1 {
                focus_and_insert_atomic(cdp, session_id, &chosen_prompt, timeout).await?;
                tokio::time::sleep(Duration::from_millis(180)).await;
            }
        }
    } else {
        focus_and_insert_atomic(cdp, session_id, &chosen_prompt, timeout).await?;
    }

    // Wait patiently for React/Angular state sync, full text integrity (head + tail + length),
    // and Send button activation. Retry atomic insertion once if the composer text was scrambled/truncated.
    let submit_start = Instant::now();
    let max_submit_wait = Duration::from_millis(4000);
    let submit_js = js_submit_composer_script(&chosen_prompt);
    let mut sub = json!({ "ok": false, "reason": "submit timed out" });
    let mut trigger_attempts: u32 = 0;
    let mut reinsert_done = false;

    while submit_start.elapsed() < max_submit_wait {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if let Ok(val) = cdp.eval_json(session_id, &submit_js, timeout).await {
            sub = val;
            let status = sub.get("status").and_then(|v| v.as_str()).unwrap_or("");
            if status == "clicked" {
                trigger_attempts += 1;
                break;
            }
            if status == "need_enter" && submit_start.elapsed() >= Duration::from_millis(1200) {
                trigger_attempts += 1;
                send_enter_key(cdp, session_id).await;
                break;
            }
            if status == "text_mismatch" && !reinsert_done && submit_start.elapsed() >= Duration::from_millis(750) {
                reinsert_done = true;
                let _ = focus_and_insert_atomic(cdp, session_id, &chosen_prompt, timeout).await;
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            // If text_mismatch or send_disabled or composer_missing, keep polling briefly for hydration.
        }
    }

    if trigger_attempts == 0 {
        let status = sub.get("status").and_then(|v| v.as_str()).unwrap_or("");
        if status == "need_enter" {
            trigger_attempts = 1;
            send_enter_key(cdp, session_id).await;
        } else {
            let reason = sub
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("submit failed");
            bail!("{reason}");
        }
    }

    // Verify submission actually took effect (composer cleared or streaming started); retry once if needed.
    let verify_js = js_verify_submitted_script(surface, &chosen_prompt);
    let mut submit_verified = false;
    let mut seen_after = false;
    for check_idx in 0..2 {
        tokio::time::sleep(Duration::from_millis(600)).await;
        if let Ok(v) = cdp
            .eval_json(session_id, &verify_js, timeout.min(Duration::from_secs(2)))
            .await
        {
            seen_after = true;
            if v.get("submitted").and_then(|x| x.as_bool()) == Some(true) {
                submit_verified = true;
                break;
            }
        }
        if check_idx == 0 {
            trigger_attempts += 1;
            if let Ok(retry_sub) = cdp.eval_json(session_id, &submit_js, timeout).await {
                if retry_sub.get("status").and_then(|x| x.as_str()) == Some("need_enter") {
                    send_enter_key(cdp, session_id).await;
                }
            } else {
                send_enter_key(cdp, session_id).await;
            }
        }
    }

    if let Some(obj) = sub.as_object_mut() {
        obj.insert("submitVerified".into(), json!(submit_verified));
        obj.insert("attempts".into(), json!(trigger_attempts));
        obj.insert("ok".into(), json!(submit_verified));
        if let Some(ref cm) = chosen_connector {
            obj.insert("connectorMention".into(), json!(cm));
        }
        if let Some(cv) = connector_chip_verified {
            obj.insert("connectorChipVerified".into(), json!(cv));
            if !cv {
                obj.insert(
                    "connectorWarning".into(),
                    json!("Gemini Web did not convert the @Rebound Mcp/... mention into an active MCP connector chip; verify that the connector is installed in this Google account."),
                );
            }
        }
    }
    if !submit_verified && !seen_after {
        bail!("State unknown: the page did not answer after the prompt was sent. Read the tab before sending again.");
    }
    if !submit_verified {
        bail!(
            "Prompt was inserted into composer but submission was NOT verified after {trigger_attempts} attempt(s) (composer did not clear and streaming did not start)."
        );
    }
    Ok(sub)
}

async fn poll_new_tab_after_open(
    cdp: &mut CdpClient,
    ep: &CdpEndpoint,
    before_ids: &HashSet<String>,
    parent_ctx: &str,
    new_url: &str,
    max_wait: Duration,
    step_timeout: Duration,
) -> Option<CdpTab> {
    let start = Instant::now();
    while start.elapsed() < max_wait {
        tokio::time::sleep(Duration::from_millis(120)).await;
        if let Ok(after_tabs) = list_page_tabs(cdp, ep, step_timeout.min(Duration::from_secs(2))).await {
            // The user may open a tab at the same moment: only the page asked for, in the parent's
            // profile (a click cannot leave it), is the child.
            let host = |u: &str| url::Url::parse(u).ok().and_then(|p| p.host_str().map(String::from));
            let child = after_tabs.into_iter().find(|t| {
                !before_ids.contains(&t.target_id)
                    && (parent_ctx.is_empty() || t.browser_context_id == parent_ctx)
                    && host(&t.url).is_some_and(|h| Some(&h) == host(new_url).as_ref() || h == "accounts.google.com")
            });
            if child.is_some() {
                return child;
            }
        }
    }
    None
}

/// Opens `url` in a tab behind an open page, in the same profile and window (a click cannot leave them).
async fn open_behind_page(
    cdp: &mut CdpClient,
    ep: &CdpEndpoint,
    page: &CdpTab,
    before_ids: &HashSet<String>,
    url: &str,
    step_timeout: Duration,
) -> Option<CdpTab> {
    let sid = attach_tab(cdp, &page.target_id, step_timeout, false).await.ok()?;
    let click = json!({ "expression": js_open_sibling_tab_script(url, true), "returnByValue": true, "userGesture": true });
    let _ = cdp.send_cmd(Some(&sid), "Runtime.evaluate", click, step_timeout).await;
    let within = Duration::from_millis(4000);
    let child = poll_new_tab_after_open(cdp, ep, before_ids, &page.browser_context_id, url, within, step_timeout).await;
    detach_tab(cdp, &sid).await;
    child
}

/// Opens a new tab inside the parent tab's EXACT Chromium profile & window.
/// Uses an in-page background Ctrl/Cmd+Click on `<a target="_blank" rel="noopener noreferrer">`
/// with `userGesture: true` because Chromium's `Target.createTarget` opens in the default profile
/// and rejects existing user-profile `browserContextId`s. Verifies `browserContextId` strictly
/// after creation and closes any stray tab immediately if a mismatch ever occurs.
async fn spawn_tab_in_parent_profile(
    cdp: &mut CdpClient,
    ep: &CdpEndpoint,
    parent_tab: Option<&CdpTab>,
    new_url: &str,
    step_timeout: Duration,
) -> Result<(String, String, String)> {
    let before_tabs = list_page_tabs(cdp, ep, step_timeout).await?;
    let before_ids: HashSet<String> = before_tabs.iter().map(|t| t.target_id.clone()).collect();
    let parent_ctx = parent_tab
        .map(|t| t.browser_context_id.as_str())
        .unwrap_or("");

    if let Some(parent) = parent_tab {
        // Attempt 1: background Ctrl/Cmd+Click inside the parent tab (keeps parent visible & same profile/window).
        if let Some(child) = open_behind_page(cdp, ep, parent, &before_ids, new_url, step_timeout).await {
            return Ok((child.target_id, child.browser_context_id, "parent_anchor_background".to_string()));
        }
        if let Ok(parent_sid) = attach_tab(cdp, &parent.target_id, step_timeout, false).await {
            // Attempt 2: plain anchor click inside the parent tab, then re-activate parent tab.
            let expr_fg = js_open_sibling_tab_script(new_url, false);
            let _ = cdp
                .send_cmd(
                    Some(&parent_sid),
                    "Runtime.evaluate",
                    json!({
                        "expression": expr_fg,
                        "returnByValue": true,
                        "userGesture": true
                    }),
                    step_timeout,
                )
                .await;
            detach_tab(cdp, &parent_sid).await;
            if let Some(child) = poll_new_tab_after_open(
                cdp,
                ep,
                &before_ids,
                parent_ctx,
                new_url,
                Duration::from_millis(1500),
                step_timeout,
            )
            .await
            {
                let _ = cdp
                    .send_cmd(
                        None,
                        "Target.activateTarget",
                        json!({ "targetId": parent.target_id }),
                        Duration::from_secs(2),
                    )
                    .await;
                if let Err(err) = verify_spawned_profile(parent_ctx, &child.browser_context_id) {
                    let _ = cdp
                        .send_cmd(
                            None,
                            "Target.closeTarget",
                            json!({ "targetId": child.target_id }),
                            Duration::from_secs(2),
                        )
                        .await;
                    return Err(err);
                }
                return Ok((
                    child.target_id,
                    child.browser_context_id,
                    "parent_anchor_click".to_string(),
                ));
            }
        }
    } else {
        // No parent tab: refuse to guess when multiple distinct Chrome profiles are open.
        let distinct_ctxs: HashSet<&str> = before_tabs
            .iter()
            .map(|t| t.browser_context_id.as_str())
            .filter(|s| !s.is_empty())
            .collect();
        if distinct_ctxs.len() > 1 {
            bail!(
                "Cannot determine which Chrome profile to open the child chat in ({} distinct Chrome profiles are open). Call web_agent_sessions(action='detect_surface') first and pass parent_target_id (or browser_context_id).",
                distinct_ctxs.len()
            );
        }
    }

    // Attempt 3: Target.createTarget fallback (with strict profile verification when parent_ctx is known).
    let created = if !parent_ctx.is_empty() {
        match cdp
            .send_cmd(
                None,
                "Target.createTarget",
                json!({ "url": new_url, "browserContextId": parent_ctx, "background": true }),
                step_timeout,
            )
            .await
        {
            Ok(v) => v,
            Err(_) => {
                cdp.send_cmd(
                    None,
                    "Target.createTarget",
                    json!({ "url": new_url, "background": true }),
                    step_timeout,
                )
                .await?
            }
        }
    } else {
        cdp.send_cmd(
            None,
            "Target.createTarget",
            json!({ "url": new_url, "background": true }),
            step_timeout,
        )
        .await?
    };

    let new_tid = created
        .get("targetId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if new_tid.is_empty() {
        bail!("Target.createTarget returned an empty targetId");
    }

    let mut actual_ctx = String::new();
    if let Ok(after_tabs) = list_page_tabs(cdp, ep, step_timeout.min(Duration::from_secs(3))).await {
        if let Some(found) = after_tabs.iter().find(|t| t.target_id == new_tid) {
            actual_ctx = found.browser_context_id.clone();
        }
    }
    if let Err(err) = verify_spawned_profile(parent_ctx, &actual_ctx) {
        let _ = cdp
            .send_cmd(
                None,
                "Target.closeTarget",
                json!({ "targetId": new_tid }),
                Duration::from_secs(2),
            )
            .await;
        return Err(err);
    }

    Ok((new_tid, actual_ctx, "cdp_create_target".to_string()))
}

struct ConnectedBrowser {
    ep: CdpEndpoint,
    cdp: CdpClient,
    tabs: Vec<CdpTab>,
    sessions: Vec<String>, // opened here, closed with the browser
}

/// Session on a tab, closed by `close_all_browsers`.
async fn open_session(
    browser: &mut ConnectedBrowser,
    target_id: &str,
    timeout: Duration,
    emulate_focus: bool,
) -> Result<String> {
    let sid = attach_tab(&mut browser.cdp, target_id, timeout, emulate_focus).await?;
    browser.sessions.push(sid.clone());
    Ok(sid)
}

/// The connection is shared and stays open: a session left on it would pile up on the tab.
async fn detach_tab(cdp: &mut CdpClient, sid: &str) {
    let _ = cdp
        .send_cmd(None, "Target.detachFromTarget", json!({ "sessionId": sid }), Duration::from_secs(2))
        .await;
}

async fn connect_all_endpoints(
    endpoints: &[CdpEndpoint],
    step_timeout: Duration,
) -> Result<Vec<ConnectedBrowser>> {
    let mut connected = Vec::new();
    let mut last_err: Option<anyhow::Error> = None;
    for ep in endpoints {
        match CdpClient::connect_for_endpoint(ep).await {
            Ok(mut c) => match list_page_tabs(&mut c, ep, step_timeout).await {
                Ok(tabs) => connected.push(ConnectedBrowser {
                    ep: ep.clone(),
                    cdp: c,
                    tabs,
                    sessions: Vec::new(),
                }),
                Err(e) => {
                    c.close().await;
                    last_err = Some(e);
                }
            },
            Err(e) => {
                last_err = Some(e);
            }
        }
    }
    if connected.is_empty() {
        return Err(last_err
            .unwrap_or_else(|| anyhow!("Failed to connect to any Chromium CDP endpoint.")));
    }
    Ok(connected)
}

async fn close_all_browsers(mut browsers: Vec<ConnectedBrowser>) {
    for mut b in browsers.drain(..) {
        for sid in &b.sessions {
            detach_tab(&mut b.cdp, sid).await;
        }
        b.cdp.close().await;
    }
}

async fn probe_web_tabs(
    browsers: &mut [ConnectedBrowser],
    ctx: &WebSessionContext,
    spawned_ids: &HashSet<String>,
    step_timeout: Duration,
    do_dom_probe: bool,
) {
    let mut needles = Vec::new();
    if !ctx.project_slug.is_empty() {
        needles.push(ctx.project_slug.clone());
    }
    if !ctx.project_name.is_empty() && ctx.project_name != ctx.project_slug {
        needles.push(ctx.project_name.clone());
    }

    // Round-robin DOM probing across all discovered browsers so a browser with many tabs
    // (e.g. Chrome) never starves another browser (e.g. Brave) past the probe cap.
    const MAX_DOM_PROBES: usize = 24;
    let probe_timeout = step_timeout.min(Duration::from_secs(2));
    if do_dom_probe {
        let mut per_browser_ai: Vec<Vec<usize>> = browsers
            .iter()
            .map(|b| {
                b.tabs
                    .iter()
                    .enumerate()
                    .filter_map(|(ti, t)| if t.surface.is_some() { Some(ti) } else { None })
                    .collect()
            })
            .collect();
        let max_len = per_browser_ai.iter().map(|v| v.len()).max().unwrap_or(0);
        let mut probed_count = 0usize;
        'outer: for round in 0..max_len {
            for (b_idx, idxs) in per_browser_ai.iter_mut().enumerate() {
                if round >= idxs.len() {
                    continue;
                }
                if probed_count >= MAX_DOM_PROBES {
                    break 'outer;
                }
                let t_idx = idxs[round];
                let Some(surf) = browsers[b_idx].tabs[t_idx].surface else {
                    continue;
                };
                probed_count += 1;
                let tid = browsers[b_idx].tabs[t_idx].target_id.clone();
                if let Ok(sid) = open_session(&mut browsers[b_idx], &tid, probe_timeout, false).await
                {
                    if let Ok(val) = browsers[b_idx]
                        .cdp
                        .eval_json(&sid, &js_caller_probe_script(surf, &needles), probe_timeout)
                        .await
                    {
                        let tab = &mut browsers[b_idx].tabs[t_idx];
                        if let Some(acct) = val.get("accountLabel").and_then(|v| v.as_str()) {
                            tab.account_label = acct.to_string();
                        }
                        tab.streaming = val.get("streaming").and_then(|v| v.as_bool());
                        tab.visible = val.get("visible").and_then(|v| v.as_bool());
                        tab.has_focus = val.get("hasFocus").and_then(|v| v.as_bool());
                        tab.mentions_project = val
                            .get("mentionsProject")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        if let Some(mc) = val.get("mcpConnector").and_then(|v| v.as_str()) {
                            tab.mcp_connector = mc.trim().to_string();
                            if classify_mcp_connector_for_project(
                                &tab.mcp_connector,
                                &ctx.project_slug,
                                &ctx.project_name,
                            ) == ConnectorProjectMatch::CurrentProject
                            {
                                tab.mentions_project = true;
                            }
                        }
                    }
                }
            }
        }
    }
    for b in browsers.iter_mut() {
        for tab in b.tabs.iter_mut() {
            let is_child = spawned_ids.contains(&tab.target_id);
            tab.match_score = score_parent_tab_candidate(tab, ctx, is_child);
        }
    }
}

fn ext_client_id_from_target(target_id: &str) -> Option<String> {
    let rest = target_id.strip_prefix("ext:")?;
    let (cid, _) = rest.split_once(':')?;
    if cid.is_empty() { None } else { Some(cid.to_string()) }
}

/// Without a named tab, the browsers of the extension AND of CDP are searched: an extension in one
/// (Chrome) must never hide the tabs of another (Brave) and make a doubtful target look certain.
fn needs_hybrid_scan(action: &str, cdp_port: Option<u16>, named_tab: Option<&str>) -> bool {
    cdp_port.is_none()
        && named_tab.is_none()
        && matches!(action, "detect_surface" | "list" | "spawn" | "configure" | "send" | "status" | "read")
}

/// Extension clients that really gave their tabs.
fn listed_clients(scanned: &[Value]) -> HashSet<String> {
    scanned.iter().filter_map(|s| s["clientId"].as_str().map(String::from)).collect()
}

/// Tabs to probe, one browser after the other so that none is left out by another with many tabs.
fn probe_order(tab_client: &[String]) -> Vec<usize> {
    let mut seen: HashMap<&str, usize> = HashMap::new();
    let mut order: Vec<(usize, usize)> = tab_client
        .iter()
        .enumerate()
        .map(|(i, cid)| {
            let rank = seen.entry(cid.as_str()).or_insert(0);
            *rank += 1;
            (*rank, i)
        })
        .collect();
    order.sort_unstable();
    order.into_iter().map(|(_, i)| i).take(24).collect()
}

async fn probe_extension_tabs(
    flat_tabs: &mut [CdpTab],
    tab_client: &[String],
    ctx: &WebSessionContext,
    needles: &[String],
    step_timeout: Duration,
) {
    for i in probe_order(tab_client) {
        let tab = &mut flat_tabs[i];
        let Ok(info) = send_ui_ext_command(
            Some(&tab_client[i]),
            json!({ "type": "EXT_PROBE_TAB", "targetId": tab.target_id, "needles": needles }),
            step_timeout.min(Duration::from_millis(1800)),
        )
        .await
        else {
            continue;
        };
        if let Some(lbl) = info["accountLabel"].as_str().filter(|s| !s.is_empty()) {
            tab.account_label = lbl.to_string();
        }
        tab.streaming = info["streaming"].as_bool();
        tab.visible = info["visible"].as_bool();
        tab.has_focus = info["hasFocus"].as_bool();
        tab.mentions_project = info["mentionsProject"].as_bool().unwrap_or(false);
        if let Some(mc) = info["mcpConnector"].as_str() {
            tab.mcp_connector = mc.trim().to_string();
            if classify_mcp_connector_for_project(&tab.mcp_connector, &ctx.project_slug, &ctx.project_name)
                == ConnectorProjectMatch::CurrentProject
            {
                tab.mentions_project = true;
            }
        }
    }
}

/// `close` of a child whose tab is already gone: only its record is left to remove.
fn forget_closed_child(tid: &str) -> Result<String> {
    registry().lock().unwrap().remove(tid);
    Ok(serde_json::to_string_pretty(&json!({
        "ok": true,
        "action": "close",
        "targetId": tid,
        "alreadyClosed": true,
    }))?)
}

#[allow(clippy::too_many_arguments)]
async fn try_execute_web_agent_sessions_via_extension(
    args: &Value,
    ctx: &WebSessionContext,
    action: &str,
    cdp_port: Option<u16>,
    target_id: Option<&str>,
    parent_target_id: Option<&str>,
    browser_filter: Option<&str>,
    browser_context_id: Option<&str>,
    url_contains: Option<&str>,
    title: Option<&str>,
    surface_arg: Option<WebSurfaceKind>,
    model_arg: Option<&str>,
    effort_explicit: Option<&str>,
    effort_arg: &str,
    require_max_effort: bool,
    auto_cfg: &AutoContinueConfig,
    budget: Duration,
) -> Option<Result<String>> {
    if cdp_port.is_some() {
        return None;
    }
    let explicit_ext_tid = target_id.is_some_and(|t| t.starts_with("ext:"))
        || parent_target_id.is_some_and(|t| t.starts_with("ext:"));
    let explicit_cdp_tid = target_id.is_some_and(|t| !t.starts_with("ext:"))
        || parent_target_id.is_some_and(|t| !t.starts_with("ext:"));
    if explicit_cdp_tid {
        return None;
    }
    let live_clients = probe_ui_ext_clients().await?;
    let step_timeout = budget.min(Duration::from_secs(6)).max(Duration::from_secs(1));
    let want_cid = target_id
        .or(parent_target_id)
        .and_then(ext_client_id_from_target);

    let mut matched_clients: Vec<(String, String)> = Vec::new();
    for c in &live_clients {
        let cid = c.get("clientId").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let browser = c.get("browser").and_then(|v| v.as_str()).unwrap_or("Chrome").to_string();
        if cid.is_empty() {
            continue;
        }
        if let Some(ref wc) = want_cid {
            if cid != *wc {
                continue;
            }
        }
        if let Some(bf) = browser_filter {
            if !browser_matches_filter(&browser, bf) {
                continue;
            }
        }
        matched_clients.push((cid, browser));
    }
    if matched_clients.is_empty() {
        return if explicit_ext_tid {
            Some(Err(anyhow!("Target extension client is no longer connected.")))
        } else {
            None
        };
    }

    let mut flat_tabs: Vec<CdpTab> = Vec::new();
    let mut tab_client: Vec<String> = Vec::new();
    let mut scanned: Vec<Value> = Vec::new();
    for (cid, browser) in &matched_clients {
        let list_res = match send_ui_ext_command(
            Some(cid),
            json!({ "type": "EXT_LIST_TABS", "supportedOnly": true }),
            step_timeout,
        )
        .await
        {
            Ok(v) => v,
            Err(_) => continue,
        };
        let tabs_arr = list_res
            .get("tabs")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        scanned.push(json!({
            "browser": browser,
            "clientId": cid,
            "transport": "extension",
            "pageCount": tabs_arr.len(),
        }));
        for t in tabs_arr {
            let tid = t.get("targetId").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let url = t.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if tid.is_empty() || url.is_empty() {
                continue;
            }
            flat_tabs.push(CdpTab {
                target_id: tid,
                browser_context_id: t
                    .get("browserContextId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                title: t.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                url: url.clone(),
                surface: detect_surface_kind(&url),
                cdp_port: 0,
                browser: t
                    .get("browser")
                    .and_then(|v| v.as_str())
                    .unwrap_or(browser.as_str())
                    .to_string(),
                account_label: String::new(),
                streaming: None,
                visible: None,
                has_focus: t.get("active").and_then(|v| v.as_bool()),
                mentions_project: false,
                mcp_connector: String::new(),
                match_score: 0,
            });
            tab_client.push(cid.clone());
        }
    }
    if scanned.is_empty() {
        return None;
    }

    let open_ids: HashSet<String> = flat_tabs.iter().map(|t| t.target_id.clone()).collect();
    // `close` must still know a child that was closed by hand.
    if action != "close" {
        registry()
            .lock()
            .unwrap()
            .prune_closed(&open_ids, &listed_clients(&scanned), &HashSet::new());
    }
    let spawned_ids = registry().lock().unwrap().id_set();

    let need_dom_probe = matches!(action, "detect_surface" | "list")
        || (action == "spawn" && parent_target_id.is_none() && target_id.is_none())
        || (target_id.is_none() && matches!(action, "configure" | "send" | "status" | "read"));

    let mut needles = Vec::new();
    if !ctx.project_slug.is_empty() {
        needles.push(ctx.project_slug.clone());
    }
    if !ctx.project_name.is_empty() && ctx.project_name != ctx.project_slug {
        needles.push(ctx.project_name.clone());
    }
    if need_dom_probe {
        probe_extension_tabs(&mut flat_tabs, &tab_client, ctx, &needles, step_timeout).await;
    }
    for tab in flat_tabs.iter_mut() {
        let is_child = spawned_ids.contains(&tab.target_id);
        tab.match_score = score_parent_tab_candidate(tab, ctx, is_child);
    }

    let result: Result<String> = async {
        match action {
            "detect_surface" | "list" => {
                let mut web_tabs: Vec<(i32, Value)> = flat_tabs
                    .iter()
                    .filter(|t| t.surface.is_some())
                    .map(|t| {
                        let acct = extract_google_account_prefix(&t.url);
                        let is_child = spawned_ids.contains(&t.target_id);
                        (
                            t.match_score,
                            json!({
                                "targetId": t.target_id,
                                "browserContextId": t.browser_context_id,
                                "browser": t.browser,
                                "cdpPort": 0,
                                "transport": "extension",
                                "surface": t.surface.map(|s| s.as_str()).unwrap_or(""),
                                "accountPrefix": acct,
                                "accountLabel": t.account_label,
                                "streaming": t.streaming,
                                "mentionsProject": t.mentions_project,
                                "mcpConnector": t.mcp_connector,
                                "matchScore": t.match_score,
                                "title": t.title,
                                "url": t.url,
                                "isSpawnedChild": is_child,
                            }),
                        )
                    })
                    .collect();
                web_tabs.sort_by(|a, b| b.0.cmp(&a.0));
                let web_tabs_json: Vec<Value> = web_tabs.into_iter().map(|(_, v)| v).collect();

                let rec_idx = select_tab_index_with_policy(
                    &flat_tabs,
                    parent_target_id.or(target_id),
                    browser_filter,
                    browser_context_id,
                    url_contains,
                    title,
                    surface_arg,
                    Some(&spawned_ids),
                    false,
                )
                .ok()
                .or_else(|| {
                    select_tab_index_with_policy(
                        &flat_tabs,
                        target_id,
                        browser_filter,
                        browser_context_id,
                        url_contains,
                        title,
                        surface_arg,
                        None,
                        false,
                    )
                    .ok()
                });
                let (rec_tid, rec_ctx, rec_browser) = rec_idx
                    .map(|i| {
                        (
                            flat_tabs[i].target_id.clone(),
                            flat_tabs[i].browser_context_id.clone(),
                            flat_tabs[i].browser.clone(),
                        )
                    })
                    .unwrap_or_else(|| (String::new(), String::new(), matched_clients[0].1.clone()));

                let children: Vec<Value> = registry()
                    .lock()
                    .unwrap()
                    .list()
                    .into_iter()
                    .map(|c| {
                        json!({
                            "targetId": c.target_id,
                            "browserContextId": c.browser_context_id,
                            "parentTargetId": c.parent_target_id,
                            "surface": c.surface.as_str(),
                            "role": c.role,
                            "model": c.model,
                            "effort": c.effort,
                            "autoContinue": c.auto_continue,
                            "maxTurns": c.max_turns,
                            "depth": c.depth,
                            "cdpPort": c.cdp_port,
                            "parentSession": c.parent_session,
                            "url": c.url,
                        })
                    })
                    .collect();

                Ok(serde_json::to_string_pretty(&json!({
                    "ok": true,
                    "action": action,
                    "you": identity::you(ctx, rec_idx.map(|i| (&flat_tabs[i], None))),
                    "transport": "extension",
                    "browser": rec_browser,
                    "cdpPort": 0,
                    "browsersScanned": scanned,
                    "recommendedParentTargetId": rec_tid,
                    "recommendedBrowserContextId": rec_ctx,
                    "webOrchestrationAvailable": !web_tabs_json.is_empty(),
                    "limits": {
                        "maxConcurrentChildren": MAX_CONCURRENT_CHILDREN,
                        "maxDepth": MAX_SPAWN_DEPTH,
                        "defaultEffort": DEFAULT_EFFORT,
                        "defaultChildMaxTurns": DEFAULT_CHILD_MAX_TURNS,
                    },
                    "workflowHint": "Real-time browser extension transport active (zero CDP, zero approval modal). Pass parent_target_id=recommendedParentTargetId on spawn, and exact target_id on configure/send/status/read/close.",
                    "openWebAiTabs": web_tabs_json,
                    "spawnedChildren": children,
                }))?)
            }
            "spawn" => {
                let explicit_parent = parent_target_id.or(target_id);
                let depth = spawn_depth(args, explicit_parent);
                let slot = SpawnSlot::reserve(depth)?;
                let parent_idx = resolve_spawn_parent_index(
                    &flat_tabs,
                    &spawned_ids,
                    explicit_parent,
                    browser_filter,
                    browser_context_id,
                    url_contains,
                    title,
                    matched_clients.len(),
                )?;
                let (cid, browser_name, parent_tab_opt) = match parent_idx {
                    Some(i) => (tab_client[i].clone(), flat_tabs[i].browser.clone(), Some(flat_tabs[i].clone())),
                    None => (matched_clients[0].0.clone(), matched_clients[0].1.clone(), None),
                };
                let surface = surface_arg
                    .or_else(|| parent_tab_opt.as_ref().and_then(|t| t.surface))
                    .unwrap_or(WebSurfaceKind::GeminiWeb);
                if let Some(profile) = profiles::wanted(args, surface, identity::site_of(&ctx.client_name)) {
                    return Err(profiles::refuse_extension_only(&profile));
                }
                let role = free_role(args.get("role").and_then(|v| v.as_str()).unwrap_or(""));
                let one_shot = args.get("one_shot").and_then(|v| v.as_bool()).unwrap_or(false);
                let bundle_paths: Vec<String> = args
                    .get("bundle_paths")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                let seed_prompt = args
                    .get("prompt")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let mut bundled_files: Vec<String> = Vec::new();
                let prepared_prompt = if let Some(p) = seed_prompt {
                    let combined = if !bundle_paths.is_empty() {
                        let avail = MAX_PROMPT_CHARS.saturating_sub(p.chars().count() + 900);
                        let (bundle_block, files) = build_bundle_context_block(ctx, &bundle_paths, avail)?;
                        bundled_files = files;
                        if bundle_block.is_empty() {
                            p.to_string()
                        } else {
                            format!("{p}\n\n{bundle_block}")
                        }
                    } else {
                        p.to_string()
                    };
                    Some(prepare_spawn_worker_prompt(
                        surface,
                        &combined,
                        &ctx.project_name,
                        &role,
                        auto_cfg,
                        one_shot,
                    )?)
                } else {
                    None
                };
                let acct_prefix = spawn_account_prefix(args, parent_tab_opt.as_ref());
                let guard_prof = account_guard_profile(&browser_name, &build_new_chat_url(surface, &acct_prefix, None));
                let active_on_surface = flat_tabs
                    .iter()
                    .filter(|t| {
                        t.surface == Some(surface)
                            && t.browser.eq_ignore_ascii_case(&browser_name)
                            && (spawned_ids.contains(&t.target_id) || t.streaming == Some(true))
                            && (parent_tab_opt
                                .as_ref()
                                .map(|p| p.browser_context_id.is_empty() || t.browser_context_id == p.browser_context_id)
                                .unwrap_or(true))
                    })
                    .count();
                crate::aistudio::check_account_guard_for_spawn_or_send(
                    surface.as_str(),
                    &guard_prof,
                    active_on_surface,
                    true,
                )?;
                let mut parent_connector = parent_tab_opt
                    .as_ref()
                    .map(|t| t.mcp_connector.trim().to_string())
                    .filter(|s| !s.is_empty());
                if surface == WebSurfaceKind::GeminiWeb
                    && !one_shot
                    && seed_prompt.is_some()
                    && parent_connector.is_none()
                {
                    if let Some(ref pt) = parent_tab_opt {
                        if pt.surface == Some(WebSurfaceKind::GeminiWeb) {
                            if let Ok(pinfo) = send_ui_ext_command(
                                Some(&cid),
                                json!({ "type": "EXT_PROBE_TAB", "targetId": pt.target_id, "needles": needles }),
                                step_timeout.min(Duration::from_millis(1800)),
                            )
                            .await
                            {
                                parent_connector = pinfo
                                    .get("mcpConnector")
                                    .and_then(|v| v.as_str())
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .map(String::from);
                            }
                        }
                    }
                }
                let connector_candidates = if surface == WebSurfaceKind::GeminiWeb
                    && !one_shot
                    && seed_prompt.is_some()
                {
                    build_gemini_mcp_mention_candidates(
                        parent_connector.as_deref(),
                        &ctx.project_slug,
                        &ctx.project_name,
                    )
                } else {
                    Vec::new()
                };
                let new_url = build_new_chat_url(surface, &acct_prefix, model_arg);
                let spawn_t0 = Instant::now();
                let rem_ext = || budget.saturating_sub(spawn_t0.elapsed());
                let opened = send_ui_ext_command(
                    Some(&cid),
                    json!({
                        "type": "EXT_OPEN_TAB",
                        "url": new_url,
                        "active": false,
                        "parentTargetId": parent_tab_opt.as_ref().map(|t| t.target_id.as_str()).unwrap_or(""),
                        "waitLoadMs": 7000,
                    }),
                    budget.min(Duration::from_secs(14)).max(Duration::from_secs(4)),
                )
                .await?;
                let new_tid = opened.get("targetId").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let child_ctx = opened.get("browserContextId").and_then(|v| v.as_str()).unwrap_or("").to_string();
                if new_tid.is_empty() {
                    bail!("Extension did not return targetId for spawned tab.");
                }
                let parent_tid_str = parent_tab_opt.as_ref().map(|t| t.target_id.clone()).unwrap_or_default();
                let parent_ctx_str = parent_tab_opt.as_ref().map(|t| t.browser_context_id.clone()).unwrap_or_default();
                slot.register(SpawnedChild {
                    target_id: new_tid.clone(),
                    browser_context_id: child_ctx.clone(),
                    surface,
                    url: new_url.clone(),
                    model: model_arg.unwrap_or("").to_string(),
                    effort: effort_arg.to_string(),
                    auto_continue: auto_cfg.enabled,
                    max_turns: auto_cfg.max_turns,
                    cdp_port: 0,
                    parent_target_id: parent_tid_str.clone(),
                    parent_session: ctx.session_id.clone(),
                    depth: depth + 1,
                    role: role.clone(),
                    created_at_ms: now_ms(),
                });

                let wait_ms = rem_ext()
                    .mul_f32(0.45)
                    .min(Duration::from_secs(16))
                    .max(Duration::from_secs(4))
                    .as_millis() as u64;
                let ready_res = send_ui_ext_command(
                    Some(&cid),
                    json!({
                        "type": "EXT_WAIT_READY",
                        "targetId": new_tid,
                        "surface": surface.as_str(),
                        "expectedHost": surface_expected_host(surface),
                        "maxWaitMs": wait_ms,
                        "waitForControls": model_arg.is_some() || effort_explicit.is_some() || require_max_effort,
                    }),
                    Duration::from_millis(wait_ms + 3000).min(Duration::from_secs(20)),
                )
                .await
                .unwrap_or_else(|e| json!({ "ready": false, "composerReady": false, "error": e.to_string() }));
                let composer_ready = ready_res
                    .get("composerReady")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);

                let cfg_res = if composer_ready
                    && (model_arg.is_some() || effort_explicit.is_some() || require_max_effort || !auto_cfg.is_empty())
                {
                    let cfg_timeout = rem_ext().min(Duration::from_secs(12)).max(Duration::from_secs(4));
                    send_ui_ext_command(
                        Some(&cid),
                        json!({
                            "type": "EXT_CONFIGURE_TAB",
                            "targetId": new_tid,
                            "surface": surface.as_str(),
                            "model": model_arg.unwrap_or(""),
                            "effort": effort_arg,
                            "configureModelEffort": model_arg.is_some() || effort_explicit.is_some() || require_max_effort,
                            "config": if auto_cfg.is_empty() { Value::Null } else { auto_cfg.to_js_payload() },
                        }),
                        cfg_timeout,
                    )
                    .await
                    .unwrap_or_else(|e| json!({ "ok": false, "error": e.to_string() }))
                } else if !auto_cfg.is_empty() {
                    send_ui_ext_command(
                        Some(&cid),
                        json!({
                            "type": "EXT_CONFIGURE_TAB",
                            "targetId": new_tid,
                            "surface": surface.as_str(),
                            "configureModelEffort": false,
                            "config": auto_cfg.to_js_payload(),
                        }),
                        step_timeout,
                    )
                    .await
                    .unwrap_or_else(|e| json!({ "ok": false, "error": e.to_string() }))
                } else {
                    Value::Null
                };
                let auto_res = cfg_res
                    .get("autoContinue")
                    .cloned()
                    .filter(|v| !v.is_null())
                    .unwrap_or_else(|| cfg_res.clone());
                let model_applied_out = model_arg.is_none()
                    || surface == WebSurfaceKind::DeepSeek
                    || cfg_res.get("modelApplied").and_then(|v| v.as_bool()) == Some(true);
                let model_verified_out = model_arg.is_none()
                    || surface == WebSurfaceKind::DeepSeek
                    || cfg_res.get("modelVerified").and_then(|v| v.as_bool()) == Some(true);
                let observed_effort = cfg_res
                    .get("observedEffort")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let effort_blocked = require_max_effort
                    && !observed_effort.is_empty()
                    && !is_junk_ui_token(observed_effort)
                    && !is_high_effort_label(observed_effort);

                let mut prompt_warning: Option<String> = None;
                let mut prompt_chars: usize = 0;
                let send_res = if let Some((effective_prompt, warn)) = prepared_prompt {
                    prompt_warning = warn;
                    prompt_chars = effective_prompt.chars().count();
                    if !composer_ready {
                        json!({
                            "ok": false,
                            "submitVerified": false,
                            "pending": true,
                            "pageNotReady": true,
                            "note": format!(
                                "Tab '{new_tid}' opened in same profile but composer did not finish loading within {}ms. Wait briefly and call web_agent_sessions(action='send', target_id='{new_tid}', prompt=...).",
                                ready_res.get("elapsedMs").and_then(|v| v.as_u64()).unwrap_or(wait_ms)
                            )
                        })
                    } else if !model_applied_out {
                        let obs_model = cfg_res.get("observedModel").and_then(|v| v.as_str()).unwrap_or("");
                        json!({
                            "ok": false,
                            "submitVerified": false,
                            "pending": true,
                            "modelGuardBlocked": true,
                            "requestedModel": model_arg.unwrap_or(""),
                            "observedModel": obs_model,
                            "note": format!(
                                "Model guard held prompt on '{new_tid}': requested model '{}' was not confirmed (observed: '{obs_model}'). Call configure/send with target_id='{new_tid}' or omit 'model'.",
                                model_arg.unwrap_or("")
                            )
                        })
                    } else if effort_blocked {
                        json!({
                            "ok": false,
                            "submitVerified": false,
                            "effortGuardBlocked": true,
                            "observedEffort": observed_effort,
                            "note": format!(
                                "Effort guard held prompt on '{new_tid}': observed effort '{observed_effort}' is below high/max. Pass effort='medium'/'low' or require_max_effort=false."
                            )
                        })
                    } else {
                        // A background tab is slow to type: a short limit would end before the send does.
                        let send_timeout = Duration::from_secs(14);
                        let ext_connectors: Vec<String> = if prompt_has_leading_gemini_mcp_mention(&effective_prompt) {
                            Vec::new()
                        } else {
                            connector_candidates.clone()
                        };
                        let res = send_ui_ext_command(
                            Some(&cid),
                            json!({
                                "type": "EXT_SEND_PROMPT",
                                "targetId": new_tid,
                                "surface": surface.as_str(),
                                "prompt": effective_prompt,
                                "connectorCandidates": ext_connectors,
                            }),
                            send_timeout,
                        )
                        .await
                        .unwrap_or_else(|e| {
                            let unknown = crate::aistudio::is_unknown_outcome(&e);
                            json!({
                                "ok": false,
                                "submitVerified": false,
                                "pending": !unknown,
                                "submitUnknown": unknown,
                                "error": e.to_string(),
                                "note": if unknown { "The prompt may have been sent: call action='status' on this tab before sending anything again." } else { "Nothing was sent." },
                            })
                        });
                        if res.get("submitVerified").and_then(|v| v.as_bool()) == Some(true) {
                            crate::aistudio::record_global_account_action(surface.as_str(), &guard_prof);
                        }
                        res
                    }
                } else {
                    Value::Null
                };
                let prompt_submitted = seed_prompt.is_some()
                    && send_res.get("submitVerified").and_then(|v| v.as_bool()) == Some(true);
                let connector_mention_out = send_res
                    .get("connectorMention")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let connector_chip_verified_out = send_res
                    .get("connectorChipVerified")
                    .and_then(|v| v.as_bool());
                let spawn_ok = seed_prompt.is_none() || prompt_submitted;
                Ok(serde_json::to_string_pretty(&json!({
                    "ok": spawn_ok,
                    "action": "spawn",
                    "transport": "extension",
                    "targetId": new_tid,
                    "parentTargetId": parent_tid_str,
                    "browserContextId": child_ctx,
                    "sameProfileVerified": !parent_ctx_str.is_empty() && parent_ctx_str == child_ctx,
                    "spawnMethod": "extension_tabs_create",
                    "browser": browser_name,
                    "cdpPort": 0,
                    "surface": surface.as_str(),
                    "url": new_url,
                    "accountPrefix": acct_prefix,
                    "role": role,
                    "requestedModel": model_arg.unwrap_or(""),
                    "requestedEffort": effort_arg,
                    "requireMaxEffort": require_max_effort,
                    "requestedAutoContinue": auto_cfg,
                    "autoContinue": auto_res,
                    "composerReady": composer_ready,
                    "pageReady": ready_res,
                    "modelApplied": model_applied_out,
                    "modelVerified": model_verified_out,
                    "promptSubmitted": prompt_submitted,
                    "promptChars": prompt_chars,
                    "promptWarning": prompt_warning,
                    "connectorMention": connector_mention_out,
                    "connectorChipVerified": connector_chip_verified_out,
                    "oneShot": one_shot,
                    "bundledFiles": bundled_files,
                    "configure": cfg_res,
                    "depth": depth + 1,
                    "send": send_res,
                }))?)
            }
            "configure" => {
                let force = args.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
                let idx = select_tab_index_with_policy(
                    &flat_tabs,
                    target_id,
                    browser_filter,
                    browser_context_id,
                    url_contains,
                    title,
                    surface_arg,
                    None,
                    true,
                )?;
                let tab = &flat_tabs[idx];
                let tracked_child = registry().lock().unwrap().get(&tab.target_id);
                verify_write_target_allowed(tab, tracked_child.as_ref(), force, "configure")?;
                let cid = &tab_client[idx];
                let surf = tab.surface.unwrap_or(WebSurfaceKind::GeminiWeb);
                let want_model_effort = model_arg.is_some() || effort_explicit.is_some() || auto_cfg.is_empty();
                let cfg_res = send_ui_ext_command(
                    Some(cid),
                    json!({
                        "type": "EXT_CONFIGURE_TAB",
                        "targetId": tab.target_id,
                        "surface": surf.as_str(),
                        "model": model_arg.unwrap_or(""),
                        "effort": effort_arg,
                        "configureModelEffort": want_model_effort,
                        "config": if auto_cfg.is_empty() { Value::Null } else { auto_cfg.to_js_payload() },
                    }),
                    budget.min(Duration::from_secs(12)).max(Duration::from_secs(4)),
                )
                .await?;
                let model_ok = model_arg.is_none()
                    || surf == WebSurfaceKind::DeepSeek
                    || cfg_res.get("modelApplied").and_then(|v| v.as_bool()) == Some(true);
                let observed_effort = cfg_res
                    .get("observedEffort")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let effort_applied = effort_explicit.is_none() || cfg_res["effortApplied"] != false;
                let effort_ok = effort_applied
                    && (!require_max_effort
                        || (model_arg.is_none() && effort_explicit.is_none() && !auto_cfg.is_empty())
                        || observed_effort.is_empty()
                        || is_junk_ui_token(observed_effort)
                        || is_high_effort_label(observed_effort));
                let auto_res = cfg_res
                    .get("autoContinue")
                    .cloned()
                    .filter(|v| !v.is_null())
                    .unwrap_or_else(|| cfg_res.clone());
                registry().lock().unwrap().update_config(
                    &tab.target_id,
                    model_arg,
                    effort_explicit.filter(|_| effort_applied).map(|_| effort_arg),
                    if auto_cfg.is_empty() { None } else { Some(auto_cfg) },
                );
                Ok(serde_json::to_string_pretty(&json!({
                    "ok": model_ok && effort_ok,
                    "action": "configure",
                    "transport": "extension",
                    "targetId": tab.target_id,
                    "browser": tab.browser,
                    "browserContextId": tab.browser_context_id,
                    "cdpPort": 0,
                    "surface": surf.as_str(),
                    "requestedModel": model_arg.unwrap_or(""),
                    "requestedEffort": effort_explicit.unwrap_or(""),
                    "requireMaxEffort": require_max_effort,
                    "modelApplied": model_ok,
                    "effortGuardPassed": effort_ok,
                    "requestedAutoContinue": auto_cfg,
                    "autoContinue": auto_res,
                    "details": cfg_res,
                }))?)
            }
            "send" => {
                let force = args.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
                let raw_prompt = args
                    .get("prompt")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .context("Missing 'prompt' for action='send'")?;
                let (prompt, prompt_warning) = validate_and_normalize_prompt(raw_prompt)?;
                let idx = select_tab_index_with_policy(
                    &flat_tabs,
                    target_id,
                    browser_filter,
                    browser_context_id,
                    url_contains,
                    title,
                    surface_arg,
                    None,
                    true,
                )?;
                let tab = &flat_tabs[idx];
                let tracked_child = registry().lock().unwrap().get(&tab.target_id);
                verify_write_target_allowed(tab, tracked_child.as_ref(), force, "send")?;
                let surf = tab.surface.unwrap_or(WebSurfaceKind::GeminiWeb);
                let surf_str = surf.as_str();
                let guard_prof = account_guard_profile(&tab.browser, &tab.url);
                crate::aistudio::check_account_guard_for_spawn_or_send(surf_str, &guard_prof, 0, false)?;
                let cid = &tab_client[idx];
                let auto_res = if model_arg.is_some() || effort_explicit.is_some() || !auto_cfg.is_empty() {
                    let cfg_res = send_ui_ext_command(
                        Some(cid),
                        json!({
                            "type": "EXT_CONFIGURE_TAB",
                            "targetId": tab.target_id,
                            "surface": surf_str,
                            "model": model_arg.unwrap_or(""),
                            "effort": effort_arg,
                            "configureModelEffort": model_arg.is_some() || effort_explicit.is_some(),
                            "config": if auto_cfg.is_empty() { Value::Null } else { auto_cfg.to_js_payload() },
                        }),
                        step_timeout,
                    )
                    .await;
                    let cfg_res = match cfg_res {
                        Ok(v) => v,
                        Err(e) if model_arg.is_some() || effort_explicit.is_some() => {
                            bail!("Settings not confirmed on target '{}', nothing was sent: {e}", tab.target_id)
                        }
                        Err(e) => json!({ "ok": false, "error": e.to_string() }),
                    };
                    let observed = cfg_res["observedEffort"].as_str().unwrap_or("");
                    if effort_explicit.is_some()
                        && require_max_effort
                        && !observed.is_empty()
                        && !is_junk_ui_token(observed)
                        && !is_high_effort_label(observed)
                    {
                        bail!(
                            "Effort guard refused send on target '{}': observed effort '{observed}' is below high/max. Pass effort='medium'/'low' or require_max_effort=false.",
                            tab.target_id
                        );
                    }
                    if let Some(m) = model_arg {
                        let model_ok = surf == WebSurfaceKind::DeepSeek
                            || cfg_res.get("modelApplied").and_then(|v| v.as_bool()) == Some(true);
                        if !model_ok {
                            bail!(
                                "Model guard refused send on target '{}': requested model '{m}' was not confirmed.",
                                tab.target_id
                            );
                        }
                    }
                    cfg_res
                } else {
                    Value::Null
                };
                let send_connectors: Vec<String> = if surf == WebSurfaceKind::GeminiWeb
                    && is_blank_gemini_new_chat_url(&tab.url)
                    && !prompt_has_leading_gemini_mcp_mention(&prompt)
                {
                    build_gemini_mcp_mention_candidates(None, &ctx.project_slug, &ctx.project_name)
                } else {
                    Vec::new()
                };
                let sent = send_ui_ext_command(
                    Some(cid),
                    json!({
                        "type": "EXT_SEND_PROMPT",
                        "targetId": tab.target_id,
                        "surface": surf_str,
                        "prompt": prompt,
                        "connectorCandidates": send_connectors,
                    }),
                    Duration::from_secs(14),
                )
                .await?;
                if sent.get("submitVerified").and_then(|v| v.as_bool()) != Some(true) {
                    let reason = sent
                        .get("error")
                        .or_else(|| sent.get("reason"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("composer did not clear and streaming did not start");
                    bail!(
                        "Prompt submission was NOT verified on target '{}': {reason}",
                        tab.target_id
                    );
                }
                crate::aistudio::record_global_account_action(surf_str, &guard_prof);
                Ok(serde_json::to_string_pretty(&json!({
                    "ok": true,
                    "action": "send",
                    "transport": "extension",
                    "targetId": tab.target_id,
                    "browser": tab.browser,
                    "browserContextId": tab.browser_context_id,
                    "cdpPort": 0,
                    "surface": surf_str,
                    "promptSubmitted": true,
                    "promptChars": prompt.chars().count(),
                    "promptWarning": prompt_warning,
                    "autoContinue": auto_res,
                    "submit": sent,
                }))?)
            }
            "status" | "read" => {
                let idx = select_tab_index_with_policy(
                    &flat_tabs,
                    target_id,
                    browser_filter,
                    browser_context_id,
                    url_contains,
                    title,
                    surface_arg,
                    None,
                    true,
                )?;
                let tab = &flat_tabs[idx];
                let cid = &tab_client[idx];
                let surf = tab.surface.unwrap_or(WebSurfaceKind::GeminiWeb);
                let max_chars = args
                    .get("max_chars")
                    .and_then(|v| v.as_u64())
                    .map(|n| (n as usize).clamp(200, 64_000))
                    .unwrap_or(if action == "read" { 16_000 } else { 400 });
                let mut info = send_ui_ext_command(
                    Some(cid),
                    json!({
                        "type": "EXT_READ_TAB",
                        "targetId": tab.target_id,
                        "surface": surf.as_str(),
                        "maxChars": max_chars,
                    }),
                    step_timeout,
                )
                .await?;
                if let Some(risk) = info.get("accountRisk").filter(|v| v.is_object()) {
                    let kind = risk.get("kind").and_then(|v| v.as_str()).unwrap_or("account_suspended");
                    let reason = risk.get("reason").and_then(|v| v.as_str()).unwrap_or("Account risk detected");
                    let until_ms = risk.get("lockedUntilMs").and_then(|v| v.as_u64()).unwrap_or(0);
                    let snippet = risk.get("snippet").and_then(|v| v.as_str()).unwrap_or("");
                    let guard_prof = account_guard_profile(&tab.browser, &tab.url);
                    let _ = crate::aistudio::report_global_account_risk(
                        surf.as_str(),
                        &guard_prof,
                        kind,
                        reason,
                        until_ms,
                        snippet,
                    );
                }
                let streaming = info.get("streaming").and_then(|v| v.as_bool()).unwrap_or(false);
                let status_str = info
                    .get("status")
                    .and_then(|v| v.as_str())
                    .unwrap_or(if streaming { "streaming" } else { "unknown" })
                    .to_string();
                let reply_str = info
                    .get("lastReply")
                    .or_else(|| info.get("lastResponse"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let ac_val = info
                    .get("autoContinue")
                    .or_else(|| info.get("autoState"))
                    .cloned();
                let risk_val = info.get("accountRisk").cloned();
                let worker_state = classify_worker_state(
                    &status_str,
                    streaming,
                    &reply_str,
                    ac_val.as_ref(),
                    risk_val.as_ref(),
                );
                let include_thought = args
                    .get("include_thought")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(action == "read");
                if let Some(obj) = info.as_object_mut() {
                    obj.insert("ok".into(), json!(true));
                    obj.insert("action".into(), json!(action));
                    obj.insert("transport".into(), json!("extension"));
                    obj.insert("targetId".into(), json!(tab.target_id));
                    obj.insert("browser".into(), json!(tab.browser));
                    obj.insert("browserContextId".into(), json!(tab.browser_context_id));
                    obj.insert("cdpPort".into(), json!(0));
                    obj.insert("surface".into(), json!(surf.as_str()));
                    obj.insert("workerState".into(), json!(worker_state));
                    if !include_thought {
                        obj.remove("lastThought");
                    }
                    if !obj.contains_key("autoContinue") {
                        if let Some(ac) = ac_val {
                            obj.insert("autoContinue".into(), ac);
                        }
                    }
                }
                Ok(serde_json::to_string_pretty(&info)?)
            }
            "close" => {
                let tid = target_id.context("Missing 'target_id' for action='close'")?;
                let force = args.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
                let tracked = registry().lock().unwrap().contains(tid);
                if !tracked && !force {
                    bail!(
                        "Refused to close untracked tab '{tid}' without force=true (only child tabs spawned by web_agent_sessions are closed by default)."
                    );
                }
                if tracked && !flat_tabs.iter().any(|t| t.target_id == tid) {
                    return forget_closed_child(tid);
                }
                let idx = select_best_tab_index(&flat_tabs, Some(tid), None, None, None, None, None)?;
                let cid = &tab_client[idx];
                let res = send_ui_ext_command(
                    Some(cid),
                    json!({ "type": "EXT_CLOSE_TAB", "targetId": tid }),
                    step_timeout,
                )
                .await?;
                registry().lock().unwrap().remove(tid);
                Ok(serde_json::to_string_pretty(&json!({
                    "ok": true,
                    "action": "close",
                    "transport": "extension",
                    "targetId": tid,
                    "result": res,
                }))?)
            }
            other => bail!(
                "Invalid web_agent_sessions action '{other}' (expected: detect_surface, list, spawn, configure, send, status, read, close)"
            ),
        }
    }
    .await;
    Some(result)
}

async fn collect_extension_tabs_snapshot(
    ctx: &WebSessionContext,
    browser_filter: Option<&str>,
    need_dom_probe: bool,
    step_timeout: Duration,
) -> Option<(Vec<CdpTab>, Vec<String>, Vec<Value>)> {
    let live_clients = probe_ui_ext_clients().await?;
    let mut matched_clients: Vec<(String, String)> = Vec::new();
    for c in &live_clients {
        let cid = c.get("clientId").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let browser = c.get("browser").and_then(|v| v.as_str()).unwrap_or("Chrome").to_string();
        if cid.is_empty() {
            continue;
        }
        if let Some(bf) = browser_filter {
            if !browser_matches_filter(&browser, bf) {
                continue;
            }
        }
        matched_clients.push((cid, browser));
    }
    if matched_clients.is_empty() {
        return None;
    }

    let mut flat_tabs: Vec<CdpTab> = Vec::new();
    let mut tab_client: Vec<String> = Vec::new();
    let mut scanned: Vec<Value> = Vec::new();
    for (cid, browser) in &matched_clients {
        let list_res = match send_ui_ext_command(
            Some(cid),
            json!({ "type": "EXT_LIST_TABS", "supportedOnly": true }),
            step_timeout,
        )
        .await
        {
            Ok(v) => v,
            Err(_) => continue,
        };
        let tabs_arr = list_res
            .get("tabs")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        scanned.push(json!({
            "browser": browser,
            "clientId": cid,
            "transport": "extension",
            "pageCount": tabs_arr.len(),
        }));
        for t in tabs_arr {
            let tid = t.get("targetId").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let url = t.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if tid.is_empty() || url.is_empty() {
                continue;
            }
            flat_tabs.push(CdpTab {
                target_id: tid,
                browser_context_id: t
                    .get("browserContextId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                title: t.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                url: url.clone(),
                surface: detect_surface_kind(&url),
                cdp_port: 0,
                browser: t
                    .get("browser")
                    .and_then(|v| v.as_str())
                    .unwrap_or(browser.as_str())
                    .to_string(),
                account_label: String::new(),
                streaming: None,
                visible: None,
                has_focus: t.get("active").and_then(|v| v.as_bool()),
                mentions_project: false,
                mcp_connector: String::new(),
                match_score: 0,
            });
            tab_client.push(cid.clone());
        }
    }
    if scanned.is_empty() {
        return None;
    }

    let mut needles = Vec::new();
    if !ctx.project_slug.is_empty() {
        needles.push(ctx.project_slug.clone());
    }
    if !ctx.project_name.is_empty() && ctx.project_name != ctx.project_slug {
        needles.push(ctx.project_name.clone());
    }
    if need_dom_probe {
        probe_extension_tabs(&mut flat_tabs, &tab_client, ctx, &needles, step_timeout).await;
    }
    Some((flat_tabs, tab_client, scanned))
}

pub async fn execute_web_agent_sessions(
    args: &Value,
    ctx: &WebSessionContext,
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
    let target_id = args
        .get("target_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let parent_target_id = args
        .get("parent_target_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let browser_filter = args
        .get("browser")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let browser_context_id = args
        .get("browser_context_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let url_contains = args
        .get("url_contains")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let title = args
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let surface_arg = args
        .get("surface")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            WebSurfaceKind::parse(s).ok_or_else(|| {
                anyhow!("Unknown surface '{s}' (expected: gemini_web, claude_web, ai_studio, chatgpt, deepseek, qwen).")
            })
        })
        .transpose()?;
    let model_arg = args
        .get("model")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let effort_explicit = args
        .get("effort")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let effort_arg = normalize_effort(effort_explicit)?;
    let require_max_effort = resolve_require_max_effort(
        &effort_arg,
        args.get("require_max_effort").and_then(|v| v.as_bool()),
    );
    let has_prompt_arg = args
        .get("prompt")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    let auto_cfg = parse_auto_continue_config(args, action == "spawn", has_prompt_arg)?;
    let step_timeout = budget.min(Duration::from_secs(8)).max(Duration::from_secs(2));

    let mut resolved_cdp_parent_tid: Option<String> = None;
    let mut resolved_cdp_target: Option<String> = None;

    // Fast-path extension-only execution when targeting an explicit `ext:` tab.
    // A tab wanted in another profile is out of reach of the extension: look at every browser.
    let elsewhere = action == "spawn" && profiles::may_choose(args);
    let needs_hybrid_scan = elsewhere || needs_hybrid_scan(&action, cdp_port, target_id.or(parent_target_id));

    if !needs_hybrid_scan {
        if let Some(ext_res) = try_execute_web_agent_sessions_via_extension(
            args,
            ctx,
            &action,
            cdp_port,
            target_id,
            parent_target_id,
            browser_filter,
            browser_context_id,
            url_contains,
            title,
            surface_arg,
            model_arg,
            effort_explicit,
            &effort_arg,
            require_max_effort,
            &auto_cfg,
            budget,
        )
        .await
        {
            return ext_res;
        }
    }

    let mut ext_snapshot: Option<(Vec<CdpTab>, Vec<String>, Vec<Value>)> = None;
    if needs_hybrid_scan {
        ext_snapshot = collect_extension_tabs_snapshot(
            ctx,
            browser_filter,
            true,
            step_timeout.min(Duration::from_secs(5)),
        )
        .await;
    }

    let tracked_cdp_port = if cdp_port.is_none()
        && matches!(
            action.as_str(),
            "configure" | "send" | "status" | "read" | "close"
        ) {
        target_id.and_then(|tid| {
            registry()
                .lock()
                .unwrap()
                .get(tid)
                .map(|c| c.cdp_port)
                .filter(|&p| p > 0)
        })
    } else {
        None
    };
    let cdp_endpoints_res = resolve_cdp_endpoints(cdp_port.or(tracked_cdp_port)).await;
    let mut endpoints = match cdp_endpoints_res {
        Ok(eps) => eps,
        Err(e) => {
            if ext_snapshot.is_some() {
                Vec::new()
            } else {
                return Err(e);
            }
        }
    };
    if let Some(bf) = browser_filter
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"))
    {
        let filtered: Vec<CdpEndpoint> = endpoints
            .iter()
            .filter(|ep| browser_matches_filter(&ep.browser, bf))
            .cloned()
            .collect();
        if filtered.is_empty() && ext_snapshot.is_none() {
            let avail: Vec<String> = endpoints
                .iter()
                .map(|ep| format!("{} (port {})", ep.browser, ep.port))
                .collect();
            bail!(
                "No running CDP browser matched browser='{bf}' (available: {}). Refusing to fall back to another browser.",
                if avail.is_empty() { "none".to_string() } else { avail.join(", ") }
            );
        }
        endpoints = filtered;
    }

    let mut browsers = if endpoints.is_empty() {
        Vec::new()
    } else {
        match connect_all_endpoints(&endpoints, step_timeout).await {
            Ok(b) => b,
            Err(e) => {
                if ext_snapshot.is_some() {
                    Vec::new()
                } else {
                    return Err(e);
                }
            }
        }
    };

    if browsers.is_empty() {
        if ext_snapshot.is_some() {
            if let Some(ext_res) = try_execute_web_agent_sessions_via_extension(
                args,
                ctx,
                &action,
                cdp_port,
                target_id,
                parent_target_id,
                browser_filter,
                browser_context_id,
                url_contains,
                title,
                surface_arg,
                model_arg,
                effort_explicit,
                &effort_arg,
                require_max_effort,
                &auto_cfg,
                budget,
            )
            .await
            {
                return ext_res;
            }
        }
        bail!("Failed to connect to any Chromium browser (extension or CDP).");
    }

    // Prune closed spawned children against BOTH extension and CDP open tabs so neither transport
    // accidentally evicts live children owned by the other.
    let mut all_open_ids: HashSet<String> = browsers
        .iter()
        .flat_map(|b| b.tabs.iter().map(|t| t.target_id.clone()))
        .collect();
    let mut ext_listed: HashSet<String> = HashSet::new();
    if let Some((ref etabs, _, ref scanned)) = ext_snapshot {
        all_open_ids.extend(etabs.iter().map(|t| t.target_id.clone()));
        ext_listed = listed_clients(scanned);
    }
    let cdp_listed: HashSet<u16> = browsers.iter().map(|b| b.ep.port).collect();
    if action != "close" {
        registry().lock().unwrap().prune_closed(&all_open_ids, &ext_listed, &cdp_listed);
    }
    let spawned_ids = registry().lock().unwrap().id_set();

    let need_dom_probe = matches!(action.as_str(), "detect_surface" | "list")
        || (action == "spawn" && parent_target_id.is_none() && target_id.is_none())
        || (target_id.is_none() && matches!(action.as_str(), "configure" | "send" | "status" | "read"));

    probe_web_tabs(&mut browsers, ctx, &spawned_ids, step_timeout, need_dom_probe).await;
    if matches!(action.as_str(), "detect_surface" | "list" | "spawn") {
        for b in &browsers {
            profiles::learn(&b.ep, &b.tabs);
        }
    }

    // Hybrid Extension + CDP dispatch when BOTH transports have live browsers.
    if let Some((mut ext_tabs, ext_clients, ext_scanned)) = ext_snapshot {
        let mut cdp_tabs_flat: Vec<CdpTab> = Vec::new();
        for b in &browsers {
            cdp_tabs_flat.extend(b.tabs.iter().cloned());
        }
        let mut merged_tabs = merge_extension_and_cdp_tabs(
            std::mem::take(&mut ext_tabs),
            cdp_tabs_flat,
        );
        for tab in merged_tabs.iter_mut() {
            let is_child = spawned_ids.contains(&tab.target_id);
            tab.match_score = score_parent_tab_candidate(tab, ctx, is_child);
        }

        if matches!(action.as_str(), "detect_surface" | "list") {
            let mut web_tabs: Vec<(i32, Value)> = merged_tabs
                .iter()
                .filter(|t| t.surface.is_some())
                .map(|t| {
                    let acct = extract_google_account_prefix(&t.url);
                    let is_child = spawned_ids.contains(&t.target_id);
                    let transport = if t.target_id.starts_with("ext:") { "extension" } else { "cdp" };
                    (
                        t.match_score,
                        json!({
                            "targetId": t.target_id,
                            "browserContextId": t.browser_context_id,
                            "browser": t.browser,
                            "cdpPort": t.cdp_port,
                            "transport": transport,
                            "surface": t.surface.map(|s| s.as_str()).unwrap_or(""),
                            "accountPrefix": acct,
                            "accountLabel": t.account_label,
                            "streaming": t.streaming,
                            "mentionsProject": t.mentions_project,
                            "mcpConnector": t.mcp_connector,
                            "matchScore": t.match_score,
                            "title": t.title,
                            "url": t.url,
                            "isSpawnedChild": is_child,
                        }),
                    )
                })
                .collect();
            web_tabs.sort_by(|a, b| b.0.cmp(&a.0));
            let web_tabs_json: Vec<Value> = web_tabs.into_iter().map(|(_, v)| v).collect();

            let recommended_idx = select_tab_index_with_policy(
                &merged_tabs,
                parent_target_id.or(target_id),
                browser_filter,
                browser_context_id,
                url_contains,
                title,
                surface_arg,
                Some(&spawned_ids),
                false,
            )
            .ok()
            .or_else(|| {
                select_tab_index_with_policy(
                    &merged_tabs,
                    target_id,
                    browser_filter,
                    browser_context_id,
                    url_contains,
                    title,
                    surface_arg,
                    None,
                    false,
                )
                .ok()
            });

            let mut active_inspection = Value::Null;
            let mut rec_tid = String::new();
            let mut rec_ctx = String::new();
            let mut rec_port: u16 = 0;
            let mut rec_browser = String::new();
            let mut rec_transport = "hybrid";

            if let Some(idx) = recommended_idx {
                let tab = &merged_tabs[idx];
                rec_tid = tab.target_id.clone();
                rec_ctx = tab.browser_context_id.clone();
                rec_port = tab.cdp_port;
                rec_browser = tab.browser.clone();
                if tab.target_id.starts_with("ext:") {
                    rec_transport = "extension";
                    if action == "detect_surface" {
                        if let Some(surf) = tab.surface {
                            if let Some(cid) = ext_client_id_from_target(&tab.target_id) {
                                if let Ok(info) = send_ui_ext_command(
                                    Some(&cid),
                                    json!({
                                        "type": "EXT_READ_TAB",
                                        "targetId": tab.target_id,
                                        "surface": surf.as_str(),
                                        "maxChars": 280,
                                    }),
                                    step_timeout,
                                )
                                .await
                                {
                                    active_inspection = info;
                                }
                            }
                        }
                    }
                } else {
                    rec_transport = "cdp";
                    if action == "detect_surface" {
                        if let Some(surf) = tab.surface {
                            if let Some(b_idx) = browsers
                                .iter()
                                .position(|b| b.ep.port == tab.cdp_port && b.tabs.iter().any(|bt| bt.target_id == tab.target_id))
                            {
                                if let Ok(sid) = open_session(&mut browsers[b_idx], &tab.target_id, step_timeout, false).await {
                                    if let Ok(info) = browsers[b_idx]
                                        .cdp
                                        .eval_json(&sid, &js_inspect_tab_script(surf, 280), step_timeout)
                                        .await
                                    {
                                        active_inspection = info;
                                    }
                                }
                            }
                        }
                    }
                }
            }

            let mut scanned = ext_scanned;
            for b in &browsers {
                scanned.push(json!({
                    "browser": b.ep.browser,
                    "cdpPort": b.ep.port,
                    "transport": "cdp",
                    "pageCount": b.tabs.len(),
                }));
            }

            let children: Vec<Value> = registry()
                .lock()
                .unwrap()
                .list()
                .into_iter()
                .map(|c| {
                    json!({
                        "targetId": c.target_id,
                        "browserContextId": c.browser_context_id,
                        "parentTargetId": c.parent_target_id,
                        "surface": c.surface.as_str(),
                        "role": c.role,
                        "model": c.model,
                        "effort": c.effort,
                        "autoContinue": c.auto_continue,
                        "maxTurns": c.max_turns,
                        "depth": c.depth,
                        "cdpPort": c.cdp_port,
                        "parentSession": c.parent_session,
                        "url": c.url,
                    })
                })
                .collect();

            let me = recommended_idx.map(|i| {
                let tab = &merged_tabs[i];
                let home = browsers.iter().find(|b| b.ep.port == tab.cdp_port && !tab.target_id.starts_with("ext:"));
                (tab, home.and_then(|b| profiles::profile_of(&b.ep, tab)))
            });
            let you = identity::you(ctx, me);
            close_all_browsers(browsers).await;
            return Ok(serde_json::to_string_pretty(&json!({
                "ok": true,
                "action": action,
                "you": you,
                "transport": rec_transport,
                "browser": rec_browser,
                "cdpPort": rec_port,
                "browsersScanned": scanned,
                "recommendedParentTargetId": rec_tid,
                "recommendedBrowserContextId": rec_ctx,
                "webOrchestrationAvailable": !web_tabs_json.is_empty(),
                "limits": {
                    "maxConcurrentChildren": MAX_CONCURRENT_CHILDREN,
                    "maxDepth": MAX_SPAWN_DEPTH,
                    "defaultEffort": DEFAULT_EFFORT,
                    "defaultChildMaxTurns": DEFAULT_CHILD_MAX_TURNS,
                },
                "workflowHint": "Pass parent_target_id=recommendedParentTargetId on spawn, and exact target_id on configure/send/status/read/close. `you` says who and where you are, and where each tab opens.",
                "activeTab": active_inspection,
                "openWebAiTabs": web_tabs_json,
                "spawnedChildren": children,
            }))?);
        }

        if action == "spawn" {
            let distinct_browser_keys: HashSet<String> = merged_tabs
                .iter()
                .map(tab_browser_identity_key)
                .collect();
            let total_browsers = distinct_browser_keys
                .len()
                .max(ext_clients.iter().collect::<HashSet<_>>().len() + browsers.len());
            let picked_res = resolve_spawn_parent_index(
                &merged_tabs,
                &spawned_ids,
                parent_target_id.or(target_id),
                browser_filter,
                browser_context_id,
                url_contains,
                title,
                total_browsers,
            );
            let picked_surface = picked_res.as_ref().ok().copied().flatten().and_then(|i| merged_tabs[i].surface);
            let child = surface_arg.or(picked_surface).unwrap_or(WebSurfaceKind::GeminiWeb);
            match picked_res {
                // Opened by the browser itself, not beside the chat.
                _ if profiles::wanted(args, child, identity::site_of(&ctx.client_name)).is_some() => {}
                Err(e) => {
                    close_all_browsers(browsers).await;
                    return Err(e);
                }
                Ok(Some(idx)) => {
                    let chosen_tid = merged_tabs[idx].target_id.clone();
                    if chosen_tid.starts_with("ext:") {
                        close_all_browsers(browsers).await;
                        if let Some(ext_res) = try_execute_web_agent_sessions_via_extension(
                            args,
                            ctx,
                            &action,
                            cdp_port,
                            target_id,
                            Some(&chosen_tid),
                            browser_filter,
                            browser_context_id,
                            url_contains,
                            title,
                            surface_arg,
                            model_arg,
                            effort_explicit,
                            &effort_arg,
                            require_max_effort,
                            &auto_cfg,
                            budget,
                        )
                        .await
                        {
                            return ext_res;
                        }
                        bail!("Selected extension parent tab '{chosen_tid}' is no longer available.");
                    }
                    resolved_cdp_parent_tid = Some(chosen_tid);
                }
                Ok(None) => {}
            }
        }

        if matches!(action.as_str(), "configure" | "send" | "status" | "read") {
            let picked = select_tab_index_with_policy(
                &merged_tabs,
                None,
                browser_filter,
                browser_context_id,
                url_contains,
                title,
                surface_arg,
                None,
                true,
            );
            let chosen = match picked {
                Ok(idx) => merged_tabs[idx].target_id.clone(),
                Err(e) => {
                    close_all_browsers(browsers).await;
                    return Err(e);
                }
            };
            if chosen.starts_with("ext:") {
                close_all_browsers(browsers).await;
                return try_execute_web_agent_sessions_via_extension(
                    args,
                    ctx,
                    &action,
                    cdp_port,
                    Some(&chosen),
                    None,
                    browser_filter,
                    browser_context_id,
                    url_contains,
                    title,
                    surface_arg,
                    model_arg,
                    effort_explicit,
                    &effort_arg,
                    require_max_effort,
                    &auto_cfg,
                    budget,
                )
                .await
                .unwrap_or_else(|| Err(anyhow!("Selected extension tab '{chosen}' is no longer available.")));
            }
            resolved_cdp_target = Some(chosen);
        }
    }
    let target_id = resolved_cdp_target.as_deref().or(target_id);

    // Flatten tabs with index back to owning browser
    let mut flat_tabs: Vec<CdpTab> = Vec::new();
    let mut tab_owner: Vec<usize> = Vec::new();
    for (b_idx, b) in browsers.iter().enumerate() {
        for t in &b.tabs {
            flat_tabs.push(t.clone());
            tab_owner.push(b_idx);
        }
    }

    let action_res: Result<String> = async {
        match action.as_str() {
            "detect_surface" | "list" => {
                let mut web_tabs: Vec<(i32, Value)> = flat_tabs
                    .iter()
                    .filter(|t| t.surface.is_some())
                    .map(|t| {
                        let acct = extract_google_account_prefix(&t.url);
                        let is_child = spawned_ids.contains(&t.target_id);
                        (
                            t.match_score,
                            json!({
                                "targetId": t.target_id,
                                "browserContextId": t.browser_context_id,
                                "browser": t.browser,
                                "cdpPort": t.cdp_port,
                                "surface": t.surface.map(|s| s.as_str()).unwrap_or(""),
                                "accountPrefix": acct,
                                "accountLabel": t.account_label,
                                "streaming": t.streaming,
                                "mentionsProject": t.mentions_project,
                                "mcpConnector": t.mcp_connector,
                                "matchScore": t.match_score,
                                "title": t.title,
                                "url": t.url,
                                "isSpawnedChild": is_child,
                            }),
                        )
                    })
                    .collect();
                web_tabs.sort_by(|a, b| b.0.cmp(&a.0));
                let web_tabs_json: Vec<Value> = web_tabs.into_iter().map(|(_, v)| v).collect();

                let recommended_idx = select_tab_index_with_policy(
                    &flat_tabs,
                    parent_target_id.or(target_id),
                    browser_filter,
                    browser_context_id,
                    url_contains,
                    title,
                    surface_arg,
                    Some(&spawned_ids),
                    false,
                )
                .ok()
                .or_else(|| {
                    select_tab_index_with_policy(
                        &flat_tabs,
                        target_id,
                        browser_filter,
                        browser_context_id,
                        url_contains,
                        title,
                        surface_arg,
                        None,
                        false,
                    )
                    .ok()
                });

                let mut active_inspection = Value::Null;
                let mut rec_tid = String::new();
                let mut rec_ctx = String::new();
                let mut rec_port: u16 = browsers[0].ep.port;
                let mut rec_browser = browsers[0].ep.browser.clone();

                if let Some(idx) = recommended_idx {
                    let tab = &flat_tabs[idx];
                    let b_idx = tab_owner[idx];
                    rec_tid = tab.target_id.clone();
                    rec_ctx = tab.browser_context_id.clone();
                    rec_port = tab.cdp_port;
                    rec_browser = tab.browser.clone();
                    if action == "detect_surface" {
                        if let Some(surf) = tab.surface {
                            if let Ok(sid) = open_session(
                                &mut browsers[b_idx],
                                &tab.target_id,
                                step_timeout,
                                false,
                            )
                            .await
                            {
                                if let Ok(info) = browsers[b_idx]
                                    .cdp
                                    .eval_json(
                                        &sid,
                                        &js_inspect_tab_script(surf, 280),
                                        step_timeout,
                                    )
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
                            "browserContextId": c.browser_context_id,
                            "parentTargetId": c.parent_target_id,
                            "surface": c.surface.as_str(),
                            "role": c.role,
                            "model": c.model,
                            "effort": c.effort,
                            "autoContinue": c.auto_continue,
                            "maxTurns": c.max_turns,
                            "depth": c.depth,
                            "cdpPort": c.cdp_port,
                            "parentSession": c.parent_session,
                            "url": c.url,
                        })
                    })
                    .collect();

                let scanned: Vec<Value> = browsers
                    .iter()
                    .map(|b| {
                        json!({
                            "browser": b.ep.browser,
                            "cdpPort": b.ep.port,
                            "pageCount": b.tabs.len(),
                        })
                    })
                    .collect();

                let me = recommended_idx.map(|i| (&flat_tabs[i], profiles::profile_of(&browsers[tab_owner[i]].ep, &flat_tabs[i])));
                let out = json!({
                    "ok": true,
                    "action": action,
                    "you": identity::you(ctx, me),
                    "browser": rec_browser,
                    "cdpPort": rec_port,
                    "browsersScanned": scanned,
                    "recommendedParentTargetId": rec_tid,
                    "recommendedBrowserContextId": rec_ctx,
                    "webOrchestrationAvailable": !web_tabs_json.is_empty(),
                    "limits": {
                        "maxConcurrentChildren": MAX_CONCURRENT_CHILDREN,
                        "maxDepth": MAX_SPAWN_DEPTH,
                        "defaultEffort": DEFAULT_EFFORT,
                        "defaultChildMaxTurns": DEFAULT_CHILD_MAX_TURNS,
                    },
                    "workflowHint": "`you` says who and where you are, and where each tab opens. To spawn a parallel worker: call action='spawn' with parent_target_id=recommendedParentTargetId, role='<label>', effort='high'|'max'|'medium'|'low', auto_continue=true|false, max_turns=<estimated turns, 0=unlimited>, prompt_preset='dev'|'general', and prompt='<self-contained task>'. Always pass exact target_id on configure/send/status/read/close.",
                    "activeTab": active_inspection,
                    "openWebAiTabs": web_tabs_json,
                    "spawnedChildren": children,
                });
                Ok(serde_json::to_string_pretty(&out)?)
            }

            "spawn" => {
                let explicit_parent = resolved_cdp_parent_tid
                    .as_deref()
                    .or(parent_target_id)
                    .or(target_id);
                let depth = spawn_depth(args, explicit_parent);
                let slot = SpawnSlot::reserve(depth)?;
                let parent_found = resolve_spawn_parent_index(
                    &flat_tabs,
                    &spawned_ids,
                    explicit_parent,
                    browser_filter,
                    browser_context_id,
                    url_contains,
                    title,
                    browsers.len(),
                );
                let known_parent = parent_found.as_ref().ok().copied().flatten();
                let surface = surface_arg
                    .or_else(|| known_parent.and_then(|i| flat_tabs[i].surface))
                    .unwrap_or(WebSurfaceKind::GeminiWeb);
                let profile = match profiles::wanted(args, surface, identity::site_of(&ctx.client_name)) {
                    Some(name) => {
                        let eps: Vec<CdpEndpoint> = browsers.iter().map(|b| b.ep.clone()).collect();
                        Some(profiles::find(&eps, &name, known_parent.map(|i| tab_owner[i]))?)
                    }
                    None => None,
                };
                // A profile of its own needs no parent tab; otherwise the parent decides where to open.
                let parent_idx = if profile.is_some() { known_parent } else { parent_found? };
                let parent_tab_opt = parent_idx.map(|idx| flat_tabs[idx].clone());
                let b_idx = profile.as_ref().map(|p| p.browser).or(parent_idx.map(|idx| tab_owner[idx])).unwrap_or(0);
                // Account and connector of the chat are only worth something in its own profile.
                let beside = parent_tab_opt.as_ref().filter(|_| profile.is_none());
                let role = free_role(args.get("role").and_then(|v| v.as_str()).unwrap_or(""));
                let one_shot = args
                    .get("one_shot")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let bundle_paths: Vec<String> = args
                    .get("bundle_paths")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                let seed_prompt = args
                    .get("prompt")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let mut bundled_files: Vec<String> = Vec::new();
                let prepared_prompt = if let Some(p) = seed_prompt {
                    let combined = if !bundle_paths.is_empty() {
                        let avail = MAX_PROMPT_CHARS.saturating_sub(p.chars().count() + 900);
                        let (bundle_block, files) = build_bundle_context_block(ctx, &bundle_paths, avail)?;
                        bundled_files = files;
                        if bundle_block.is_empty() {
                            p.to_string()
                        } else {
                            format!("{p}\n\n{bundle_block}")
                        }
                    } else {
                        p.to_string()
                    };
                    Some(prepare_spawn_worker_prompt(
                        surface,
                        &combined,
                        &ctx.project_name,
                        &role,
                        &auto_cfg,
                        one_shot,
                    )?)
                } else {
                    None
                };
                let acct_prefix = spawn_account_prefix(args, beside);
                let guard_prof =
                    account_guard_profile(&browsers[b_idx].ep.browser, &build_new_chat_url(surface, &acct_prefix, None));
                let child_context = match &profile {
                    Some(p) => profiles::known_context(&browsers[b_idx].ep, &p.folder, &browsers[b_idx].tabs),
                    None => beside.map(|t| t.browser_context_id.clone()).filter(|c| !c.is_empty()),
                };
                let active_on_surface = flat_tabs
                    .iter()
                    .filter(|t| {
                        t.surface == Some(surface)
                            && t.browser.eq_ignore_ascii_case(&browsers[b_idx].ep.browser)
                            && (spawned_ids.contains(&t.target_id) || t.streaming == Some(true))
                            && child_context.as_ref().is_none_or(|c| t.browser_context_id == *c)
                    })
                    .count();
                crate::aistudio::check_account_guard_for_spawn_or_send(
                    surface.as_str(),
                    &guard_prof,
                    active_on_surface,
                    true,
                )?;

                let mut parent_connector = beside
                    .map(|t| t.mcp_connector.trim().to_string())
                    .filter(|s| !s.is_empty());
                if surface == WebSurfaceKind::GeminiWeb
                    && !one_shot
                    && seed_prompt.is_some()
                    && parent_connector.is_none()
                {
                    if let Some(pt) = beside {
                        if pt.surface == Some(WebSurfaceKind::GeminiWeb) {
                            let mut p_needles = Vec::new();
                            if !ctx.project_slug.is_empty() {
                                p_needles.push(ctx.project_slug.clone());
                            }
                            if !ctx.project_name.is_empty() && ctx.project_name != ctx.project_slug {
                                p_needles.push(ctx.project_name.clone());
                            }
                            let p_timeout = step_timeout.min(Duration::from_secs(2));
                            if let Ok(psid) = open_session(&mut browsers[b_idx], &pt.target_id, p_timeout, false).await {
                                if let Ok(pval) = browsers[b_idx]
                                    .cdp
                                    .eval_json(&psid, &js_caller_probe_script(WebSurfaceKind::GeminiWeb, &p_needles), p_timeout)
                                    .await
                                {
                                    parent_connector = pval
                                        .get("mcpConnector")
                                        .and_then(|v| v.as_str())
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                        .map(String::from);
                                }
                            }
                        }
                    }
                }
                let connector_candidates = if surface == WebSurfaceKind::GeminiWeb
                    && !one_shot
                    && seed_prompt.is_some()
                {
                    build_gemini_mcp_mention_candidates(
                        parent_connector.as_deref(),
                        &ctx.project_slug,
                        &ctx.project_name,
                    )
                } else {
                    Vec::new()
                };

                let new_url = build_new_chat_url(surface, &acct_prefix, model_arg);
                let ep_clone = browsers[b_idx].ep.clone();
                let cdp = &mut browsers[b_idx].cdp;
                let (new_tid, child_ctx, spawn_method) = match &profile {
                    Some(p) => {
                        let ask = |page: &str| profiles::ask_browser(&ep_clone, &p.folder, page);
                        profiles::open(cdp, &ep_clone, &p.folder, &new_url, step_timeout, ask).await?
                    }
                    None => {
                        spawn_tab_in_parent_profile(cdp, &ep_clone, parent_tab_opt.as_ref(), &new_url, step_timeout).await?
                    }
                };

                let parent_tid_str = parent_tab_opt
                    .as_ref()
                    .map(|t| t.target_id.clone())
                    .unwrap_or_default();
                let parent_ctx_str = parent_tab_opt
                    .as_ref()
                    .map(|t| t.browser_context_id.clone())
                    .unwrap_or_default();
                // Null when another profile was wanted: the difference is then the point, not a fault.
                let same_profile_verified = profile
                    .is_none()
                    .then(|| !parent_ctx_str.is_empty() && !child_ctx.is_empty() && parent_ctx_str == child_ctx);

                slot.register(SpawnedChild {
                    target_id: new_tid.clone(),
                    browser_context_id: child_ctx.clone(),
                    surface,
                    url: new_url.clone(),
                    model: model_arg.unwrap_or("").to_string(),
                    effort: effort_arg.clone(),
                    auto_continue: auto_cfg.enabled,
                    max_turns: auto_cfg.max_turns,
                    cdp_port: ep_clone.port,
                    parent_target_id: parent_tid_str.clone(),
                    parent_session: ctx.session_id.clone(),
                    depth: depth + 1,
                    role: role.clone(),
                    created_at_ms: now_ms(),
                });

                let mut config_result = Value::Null;
                let mut config_attempts: u32 = 0;
                let mut auto_continue_result = Value::Null;
                let mut send_result = Value::Null;
                let mut prompt_warning: Option<String> = None;
                let mut prompt_chars: usize = 0;
                let mut ready_report = TabReadyReport {
                    ready: false,
                    url_matched: false,
                    composer_ready: false,
                    controls_ready: false,
                    ready_state: String::new(),
                    elapsed_ms: 0,
                };

                if let Ok(sid) =
                    open_session(&mut browsers[b_idx], &new_tid, step_timeout, true).await
                {
                    let spawn_t0 = Instant::now();
                    let rem_spawn = || budget.saturating_sub(spawn_t0.elapsed());
                    let wait_cap = budget
                        .mul_f32(0.55)
                        .min(Duration::from_secs(24))
                        .max(Duration::from_secs(5));
                    ready_report = wait_for_tab_ready(
                        &mut browsers[b_idx].cdp,
                        &sid,
                        surface,
                        wait_cap,
                        step_timeout,
                        model_arg.is_some() || effort_explicit.is_some() || require_max_effort,
                    )
                    .await;

                    if ready_report.composer_ready {
                        let cfg_wait = rem_spawn()
                            .min(Duration::from_secs(12))
                            .max(Duration::from_secs(3));
                        let (cfg, tries) = configure_tab_with_retries(
                            &mut browsers[b_idx].cdp,
                            &sid,
                            surface,
                            model_arg,
                            &effort_arg,
                            cfg_wait,
                            step_timeout,
                        )
                        .await;
                        config_result = cfg;
                        config_attempts = tries;
                    }

                    if !auto_cfg.is_empty() {
                        let ac_script = js_configure_auto_continue_script(&auto_cfg);
                        if let Ok(ac_res) = browsers[b_idx]
                            .cdp
                            .eval_json(&sid, &ac_script, step_timeout)
                            .await
                        {
                            auto_continue_result = ac_res;
                            if auto_continue_result.get("live").and_then(|v| v.as_bool()) == Some(false) {
                                tokio::time::sleep(Duration::from_millis(450)).await;
                                if let Ok(ac_retry) = browsers[b_idx]
                                    .cdp
                                    .eval_json(&sid, &ac_script, step_timeout)
                                    .await
                                {
                                    auto_continue_result = ac_retry;
                                }
                            }
                        }
                    }

                    if let Some((effective_prompt, warn)) = prepared_prompt {
                        prompt_warning = warn;
                        prompt_chars = effective_prompt.chars().count();
                        let model_applied = model_arg.is_none()
                            || surface == WebSurfaceKind::DeepSeek
                            || config_result.get("modelApplied").and_then(|v| v.as_bool()) == Some(true);
                        let observed_model = config_result
                            .get("observedModel")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();

                        if !ready_report.composer_ready {
                            send_result = json!({
                                "ok": false,
                                "pending": true,
                                "pageNotReady": true,
                                "note": format!(
                                    "Tab '{new_tid}' opened in same profile but page/composer did not finish loading within {}ms (readyState='{}'). Wait briefly and call web_agent_sessions(action='configure'/'send', target_id='{new_tid}', ...).",
                                    ready_report.elapsed_ms,
                                    ready_report.ready_state
                                )
                            });
                        } else if !model_applied {
                            send_result = json!({
                                "ok": false,
                                "pending": true,
                                "modelGuardBlocked": true,
                                "requestedModel": model_arg.unwrap_or(""),
                                "observedModel": observed_model,
                                "configureAttempts": config_attempts,
                                "note": format!(
                                    "Model guard held prompt on '{new_tid}': requested model '{}' was not confirmed after {config_attempts} attempt(s) (observed: '{observed_model}'). Call configure or send with exact target_id='{new_tid}' once loaded, or adjust/omit 'model'.",
                                    model_arg.unwrap_or("")
                                )
                            });
                        } else {
                            let mut effort_blocked: Option<String> = None;
                            if require_max_effort {
                                if let Ok(st) = browsers[b_idx]
                                    .cdp
                                    .eval_json(&sid, &js_inspect_tab_script(surface, 120), step_timeout)
                                    .await
                                {
                                    let eff = st.get("effort").and_then(|v| v.as_str()).unwrap_or("");
                                    if !eff.is_empty()
                                        && !is_junk_ui_token(eff)
                                        && !is_high_effort_label(eff)
                                    {
                                        effort_blocked = Some(eff.to_string());
                                    }
                                }
                            }
                            if let Some(low_eff) = effort_blocked {
                                send_result = json!({
                                    "ok": false,
                                    "effortGuardBlocked": true,
                                    "observedEffort": low_eff,
                                    "note": format!("Effort guard held prompt on '{new_tid}' because observed effort '{low_eff}' is below high/max. Call configure/send or pass effort='medium'/'low' or require_max_effort=false.")
                                });
                            } else {
                                match send_prompt_to_tab_with_connectors(
                                    &mut browsers[b_idx].cdp,
                                    &sid,
                                    surface,
                                    &effective_prompt,
                                    &connector_candidates,
                                    step_timeout,
                                )
                                .await
                                {
                                    Ok(sr) => {
                                        if sr.get("submitVerified").and_then(|v| v.as_bool()) == Some(true) {
                                            crate::aistudio::record_global_account_action(surface.as_str(), &guard_prof);
                                        }
                                        send_result = sr;
                                    }
                                    Err(e) => {
                                        send_result = json!({
                                            "ok": false,
                                            "pending": true,
                                            "note": format!("Tab opened in same Chrome profile; call web_agent_sessions(action='send', target_id='{new_tid}', prompt=...) once page finishes loading ({e})")
                                        });
                                    }
                                }
                            }
                        }
                    }
                }

                let model_applied_out = model_arg.is_none()
                    || surface == WebSurfaceKind::DeepSeek
                    || config_result.get("modelApplied").and_then(|v| v.as_bool()) == Some(true);
                let model_verified_out = model_arg.is_none()
                    || surface == WebSurfaceKind::DeepSeek
                    || config_result.get("modelVerified").and_then(|v| v.as_bool()) == Some(true);
                let composer_ready = ready_report.composer_ready;
                let prompt_submitted = seed_prompt.is_some()
                    && send_result.get("submitVerified").and_then(|v| v.as_bool()) == Some(true);
                let connector_mention_out = send_result
                    .get("connectorMention")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let connector_chip_verified_out = send_result
                    .get("connectorChipVerified")
                    .and_then(|v| v.as_bool());
                let spawn_ok = seed_prompt.is_none() || prompt_submitted;
                let out = json!({
                    "ok": spawn_ok,
                    "action": "spawn",
                    "targetId": new_tid,
                    "parentTargetId": parent_tid_str,
                    "browserContextId": child_ctx,
                    "sameProfileVerified": same_profile_verified,
                    "profile": profile.as_ref().map(|p| json!({ "name": p.name, "folder": p.folder })),
                    "spawnMethod": spawn_method,
                    "browser": ep_clone.browser,
                    "cdpPort": ep_clone.port,
                    "surface": surface.as_str(),
                    "url": new_url,
                    "accountPrefix": acct_prefix,
                    "accountLabel": beside.map(|t| t.account_label.as_str()).unwrap_or(""),
                    "role": role,
                    "requestedModel": model_arg.unwrap_or(""),
                    "requestedEffort": effort_arg,
                    "requireMaxEffort": require_max_effort,
                    "requestedAutoContinue": auto_cfg,
                    "autoContinue": auto_continue_result,
                    "composerReady": composer_ready,
                    "pageReady": ready_report,
                    "modelApplied": model_applied_out,
                    "modelVerified": model_verified_out,
                    "promptSubmitted": prompt_submitted,
                    "promptChars": prompt_chars,
                    "promptWarning": prompt_warning,
                    "connectorMention": connector_mention_out,
                    "connectorChipVerified": connector_chip_verified_out,
                    "oneShot": one_shot,
                    "bundledFiles": bundled_files,
                    "configureAttempts": config_attempts,
                    "depth": depth + 1,
                    "configure": config_result,
                    "send": send_result,
                });
                Ok(serde_json::to_string_pretty(&out)?)
            }

            "configure" => {
                let force = args.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
                let idx = select_tab_index_with_policy(
                    &flat_tabs,
                    target_id,
                    browser_filter,
                    browser_context_id,
                    url_contains,
                    title,
                    surface_arg,
                    None,
                    true,
                )?;
                let tab = &flat_tabs[idx];
                let tracked_child = registry().lock().unwrap().get(&tab.target_id);
                verify_write_target_allowed(tab, tracked_child.as_ref(), force, "configure")?;
                let b_idx = tab_owner[idx];
                let surf = tab.surface.unwrap_or(WebSurfaceKind::GeminiWeb);
                let sid = open_session(&mut browsers[b_idx], &tab.target_id, step_timeout, true)
                    .await?;
                let ready_rep = if model_arg.is_some() || effort_explicit.is_some() {
                    wait_for_tab_ready(
                        &mut browsers[b_idx].cdp,
                        &sid,
                        surf,
                        budget.min(Duration::from_secs(12)),
                        step_timeout,
                        true,
                    )
                    .await
                } else {
                    TabReadyReport {
                        ready: true,
                        url_matched: true,
                        composer_ready: true,
                        controls_ready: true,
                        ready_state: String::new(),
                        elapsed_ms: 0,
                    }
                };
                let (res, cfg_attempts) = if model_arg.is_some() || effort_explicit.is_some() || auto_cfg.is_empty() {
                    configure_tab_with_retries(
                        &mut browsers[b_idx].cdp,
                        &sid,
                        surf,
                        model_arg,
                        &effort_arg,
                        budget.min(Duration::from_secs(10)),
                        step_timeout,
                    )
                    .await
                } else {
                    (json!({ "ok": true, "actions": ["model_effort_unchanged"] }), 0)
                };
                let model_ok = model_arg.is_none()
                    || surf == WebSurfaceKind::DeepSeek
                    || res.get("modelApplied").and_then(|v| v.as_bool()) == Some(true);
                let auto_res = if !auto_cfg.is_empty() {
                    browsers[b_idx]
                        .cdp
                        .eval_json(
                            &sid,
                            &js_configure_auto_continue_script(&auto_cfg),
                            step_timeout,
                        )
                        .await?
                } else {
                    Value::Null
                };
                let state = browsers[b_idx]
                    .cdp
                    .eval_json(&sid, &js_inspect_tab_script(surf, 200), step_timeout)
                    .await?;
                let observed_effort = state.get("effort").and_then(|v| v.as_str()).unwrap_or("");
                let effort_applied = effort_explicit.is_none() || res["effortApplied"] != false;
                let effort_ok = effort_applied
                    && (!require_max_effort
                        || (model_arg.is_none() && effort_explicit.is_none() && !auto_cfg.is_empty())
                        || observed_effort.is_empty()
                        || is_junk_ui_token(observed_effort)
                        || is_high_effort_label(observed_effort));
                registry().lock().unwrap().update_config(
                    &tab.target_id,
                    model_arg,
                    effort_explicit.filter(|_| effort_applied).map(|_| effort_arg.as_str()),
                    if auto_cfg.is_empty() { None } else { Some(&auto_cfg) },
                );
                let out = json!({
                    "ok": effort_ok && model_ok,
                    "action": "configure",
                    "targetId": tab.target_id,
                    "browser": tab.browser,
                    "browserContextId": tab.browser_context_id,
                    "cdpPort": tab.cdp_port,
                    "surface": surf.as_str(),
                    "requestedModel": model_arg.unwrap_or(""),
                    "requestedEffort": effort_explicit.unwrap_or(""),
                    "requireMaxEffort": require_max_effort,
                    "requestedAutoContinue": auto_cfg,
                    "autoContinue": auto_res,
                    "pageReady": ready_rep,
                    "modelApplied": model_ok,
                    "configureAttempts": cfg_attempts,
                    "effortGuardPassed": effort_ok,
                    "details": res,
                    "observed": state,
                });
                Ok(serde_json::to_string_pretty(&out)?)
            }

            "send" => {
                let force = args.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
                let raw_prompt = args
                    .get("prompt")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .context("Missing 'prompt' for action='send'")?;
                let (prompt, prompt_warning) = validate_and_normalize_prompt(raw_prompt)?;
                let idx = select_tab_index_with_policy(
                    &flat_tabs,
                    target_id,
                    browser_filter,
                    browser_context_id,
                    url_contains,
                    title,
                    surface_arg,
                    None,
                    true,
                )?;
                let tab = &flat_tabs[idx];
                let tracked_child = registry().lock().unwrap().get(&tab.target_id);
                verify_write_target_allowed(tab, tracked_child.as_ref(), force, "send")?;
                let b_idx = tab_owner[idx];
                let surf = tab.surface.unwrap_or(WebSurfaceKind::GeminiWeb);
                let guard_prof = account_guard_profile(&tab.browser, &tab.url);
                crate::aistudio::check_account_guard_for_spawn_or_send(surf.as_str(), &guard_prof, 0, false)?;
                let sid = open_session(&mut browsers[b_idx], &tab.target_id, step_timeout, true)
                    .await?;

                let ready_rep = wait_for_tab_ready(
                    &mut browsers[b_idx].cdp,
                    &sid,
                    surf,
                    budget.min(Duration::from_secs(10)),
                    step_timeout,
                    model_arg.is_some() || effort_explicit.is_some() || require_max_effort,
                )
                .await;
                if !ready_rep.composer_ready {
                    bail!(
                        "Page/composer not ready on target '{}' after {}ms (readyState='{}'). Wait briefly and retry send.",
                        tab.target_id,
                        ready_rep.elapsed_ms,
                        ready_rep.ready_state
                    );
                }

                let (effort_arg, require_max_effort) = send_effort(
                    effort_explicit,
                    &effort_arg,
                    require_max_effort,
                    args["require_max_effort"].as_bool(),
                    tracked_child.as_ref(),
                );
                if model_arg.is_some() || effort_explicit.is_some() || require_max_effort {
                    let (cfg_res, cfg_attempts) = configure_tab_with_retries(
                        &mut browsers[b_idx].cdp,
                        &sid,
                        surf,
                        model_arg,
                        &effort_arg,
                        budget.min(Duration::from_secs(10)),
                        step_timeout,
                    )
                    .await;
                    if let Some(m) = model_arg {
                        let model_ok = surf == WebSurfaceKind::DeepSeek
                            || cfg_res.get("modelApplied").and_then(|v| v.as_bool()) == Some(true);
                        if !model_ok {
                            let obs = cfg_res
                                .get("observedModel")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            bail!(
                                "Model guard refused send on target '{}': requested model '{m}' was not confirmed after {cfg_attempts} attempt(s) (observed: '{obs}').",
                                tab.target_id
                            );
                        }
                    }
                    if require_max_effort {
                        let st = browsers[b_idx]
                            .cdp
                            .eval_json(&sid, &js_inspect_tab_script(surf, 120), step_timeout)
                            .await?;
                        let eff = st.get("effort").and_then(|v| v.as_str()).unwrap_or("");
                        if !eff.is_empty() && !is_junk_ui_token(eff) && !is_high_effort_label(eff) {
                            bail!(
                                "Effort guard refused send on target '{}': observed effort '{}' is below required high/max effort. Re-run configure or pass effort='medium'/'low' or require_max_effort=false.",
                                tab.target_id,
                                eff
                            );
                        }
                    }
                }

                let mut auto_res = Value::Null;
                if !auto_cfg.is_empty() {
                    match browsers[b_idx]
                        .cdp
                        .eval_json(&sid, &js_configure_auto_continue_script(&auto_cfg), step_timeout)
                        .await
                    {
                        Ok(r) => {
                            auto_res = r;
                            registry().lock().unwrap().update_config(
                                &tab.target_id,
                                model_arg,
                                effort_explicit.map(|_| effort_arg.as_str()),
                                Some(&auto_cfg).filter(|_| auto_res["ok"] != false),
                            );
                        }
                        Err(e) => auto_res = json!({ "ok": false, "error": e.to_string() }),
                    }
                }

                let send_connectors: Vec<String> = if surf == WebSurfaceKind::GeminiWeb
                    && is_blank_gemini_new_chat_url(&tab.url)
                    && !prompt_has_leading_gemini_mcp_mention(&prompt)
                {
                    build_gemini_mcp_mention_candidates(None, &ctx.project_slug, &ctx.project_name)
                } else {
                    Vec::new()
                };
                let sent = send_prompt_to_tab_with_connectors(
                    &mut browsers[b_idx].cdp,
                    &sid,
                    surf,
                    &prompt,
                    &send_connectors,
                    step_timeout,
                )
                .await?;
                crate::aistudio::record_global_account_action(surf.as_str(), &guard_prof);
                let out = json!({
                    "ok": true,
                    "action": "send",
                    "targetId": tab.target_id,
                    "browser": tab.browser,
                    "browserContextId": tab.browser_context_id,
                    "cdpPort": tab.cdp_port,
                    "surface": surf.as_str(),
                    "promptSubmitted": true,
                    "promptChars": prompt.chars().count(),
                    "promptWarning": prompt_warning,
                    "autoContinue": auto_res,
                    "submit": sent,
                });
                Ok(serde_json::to_string_pretty(&out)?)
            }

            "status" | "read" => {
                let idx = select_tab_index_with_policy(
                    &flat_tabs,
                    target_id,
                    browser_filter,
                    browser_context_id,
                    url_contains,
                    title,
                    surface_arg,
                    None,
                    true,
                )?;
                let tab = &flat_tabs[idx];
                let b_idx = tab_owner[idx];
                let surf = tab.surface.unwrap_or(WebSurfaceKind::GeminiWeb);
                let max_chars = args
                    .get("max_chars")
                    .and_then(|v| v.as_u64())
                    .map(|n| (n as usize).clamp(200, 64_000))
                    .unwrap_or(if action == "read" { 16_000 } else { 400 });
                let sid = open_session(&mut browsers[b_idx], &tab.target_id, step_timeout, false)
                    .await?;
                let mut info = browsers[b_idx]
                    .cdp
                    .eval_json(&sid, &js_inspect_tab_script(surf, max_chars), step_timeout)
                    .await?;
                if let Some(risk) = info.get("accountRisk").filter(|v| v.is_object()) {
                    let kind = risk.get("kind").and_then(|v| v.as_str()).unwrap_or("account_suspended");
                    let reason = risk.get("reason").and_then(|v| v.as_str()).unwrap_or("Account risk detected");
                    let until_ms = risk.get("lockedUntilMs").and_then(|v| v.as_u64()).unwrap_or(0);
                    let snippet = risk.get("snippet").and_then(|v| v.as_str()).unwrap_or("");
                    let guard_prof = account_guard_profile(&tab.browser, &tab.url);
                    let _ = crate::aistudio::report_global_account_risk(
                        surf.as_str(),
                        &guard_prof,
                        kind,
                        reason,
                        until_ms,
                        snippet,
                    );
                }
                let status_str = info
                    .get("status")
                    .and_then(|v| v.as_str())
                    .unwrap_or("idle")
                    .to_string();
                let streaming = status_str == "streaming";
                let reply_str = info
                    .get("lastReply")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let ac_val = info.get("autoContinue").cloned();
                let risk_val = info.get("accountRisk").cloned();
                let worker_state = classify_worker_state(
                    &status_str,
                    streaming,
                    &reply_str,
                    ac_val.as_ref(),
                    risk_val.as_ref(),
                );
                let include_thought = args
                    .get("include_thought")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(action == "read");
                if let Some(obj) = info.as_object_mut() {
                    obj.insert("ok".into(), json!(true));
                    obj.insert("action".into(), json!(action));
                    obj.insert("targetId".into(), json!(tab.target_id));
                    obj.insert("browser".into(), json!(tab.browser));
                    obj.insert("browserContextId".into(), json!(tab.browser_context_id));
                    obj.insert("cdpPort".into(), json!(tab.cdp_port));
                    obj.insert("workerState".into(), json!(worker_state));
                    if !include_thought {
                        obj.remove("lastThought");
                    }
                }
                Ok(serde_json::to_string_pretty(&info)?)
            }

            "close" => {
                let tid = target_id.context("Missing 'target_id' for action='close'")?;
                let force = args.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
                let tracked = registry().lock().unwrap().contains(tid);
                if !tracked && !force {
                    bail!(
                        "Refused to close untracked tab '{tid}' without force=true (only child tabs spawned by web_agent_sessions are closed by default)."
                    );
                }
                if tracked && !flat_tabs.iter().any(|t| t.target_id == tid) {
                    return forget_closed_child(tid);
                }
                let idx = select_best_tab_index(
                    &flat_tabs,
                    Some(tid),
                    None,
                    None,
                    None,
                    None,
                    None,
                )?;
                let b_idx = tab_owner[idx];
                let closed = browsers[b_idx]
                    .cdp
                    .send_cmd(None, "Target.closeTarget", json!({ "targetId": tid }), step_timeout)
                    .await?;
                registry().lock().unwrap().remove(tid);
                let out = json!({
                    "ok": true,
                    "action": "close",
                    "targetId": tid,
                    "cdpPort": browsers[b_idx].ep.port,
                    "result": closed,
                });
                Ok(serde_json::to_string_pretty(&out)?)
            }

            other => bail!(
                "Invalid web_agent_sessions action '{other}' (expected: detect_surface, list, spawn, configure, send, status, read, close)"
            ),
        }
    }
    .await;

    close_all_browsers(browsers).await;
    action_res
}

#[cfg(test)]
mod page_tests;
#[cfg(test)]
mod safety_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_worker_has_a_name_of_its_own_that_leads_to_its_tab() {
        let open = |role: &str, tab: &str| {
            let role = free_role(role);
            registry().lock().unwrap().register(SpawnedChild {
                target_id: tab.into(),
                browser_context_id: String::new(),
                surface: WebSurfaceKind::GeminiWeb,
                url: String::new(),
                model: String::new(),
                effort: String::new(),
                auto_continue: None,
                max_turns: None,
                cdp_port: 0,
                parent_target_id: String::new(),
                parent_session: String::new(),
                depth: 1,
                role: role.clone(),
                created_at_ms: 0,
            });
            role
        };
        let (a, b) = (open("Name test reader", "T-READER-1"), open("name test READER", "T-READER-2"));
        let found = (tab_of_agent("name-test reader"), tab_of_agent(&b), tab_of_agent("Name test"), tab_of_agent(""));
        registry().lock().unwrap().children.retain(|id, _| !id.starts_with("T-READER-"));
        assert_eq!((a.as_str(), b.as_str()), ("Name test reader", "name test READER 2"));
        assert_eq!(found, (Some("T-READER-1".into()), Some("T-READER-2".into()), None, None));
    }

    fn mk_tab(
        target_id: &str,
        browser_context_id: &str,
        title: &str,
        url: &str,
        cdp_port: u16,
    ) -> CdpTab {
        CdpTab {
            target_id: target_id.to_string(),
            browser_context_id: browser_context_id.to_string(),
            title: title.to_string(),
            url: url.to_string(),
            surface: detect_surface_kind(url),
            cdp_port,
            browser: "Chrome".to_string(),
            account_label: String::new(),
            streaming: None,
            visible: None,
            has_focus: None,
            mentions_project: false,
            mcp_connector: String::new(),
            match_score: 0,
        }
    }

    #[test]
    fn surface_detection_and_account_prefix_urls() {
        let g_url = format!("{HTTPS_SCHEME}://{GEMINI_HOST}/u/3/app/abc123");
        let c_url = format!("{HTTPS_SCHEME}://{CLAUDE_HOST}/chat/1234");
        let a_url = format!("{HTTPS_SCHEME}://{AISTUDIO_HOST}/u/1/prompts/new_chat");
        let d_url = format!("{HTTPS_SCHEME}://{DEEPSEEK_HOST}/a/chat/s/ds-123");
        assert_eq!(detect_surface_kind(&g_url), Some(WebSurfaceKind::GeminiWeb));
        assert_eq!(detect_surface_kind(&c_url), Some(WebSurfaceKind::ClaudeWeb));
        assert_eq!(detect_surface_kind(&a_url), Some(WebSurfaceKind::AiStudio));
        assert_eq!(detect_surface_kind(&d_url), Some(WebSurfaceKind::DeepSeek));
        assert_eq!(WebSurfaceKind::parse("deepseek"), Some(WebSurfaceKind::DeepSeek));
        assert_eq!(WebSurfaceKind::from_client_name("DeepSeek Web"), Some(WebSurfaceKind::DeepSeek));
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
        assert_eq!(
            build_new_chat_url(WebSurfaceKind::DeepSeek, "/u/1", None),
            format!("{HTTPS_SCHEME}://{DEEPSEEK_HOST}/")
        );
    }

    #[test]
    fn effort_normalization_junk_filter_and_max_guard() {
        assert_eq!(normalize_effort(None).unwrap(), "high");
        assert_eq!(normalize_effort(Some("max")).unwrap(), "max");
        assert_eq!(normalize_effort(Some("xhigh")).unwrap(), "xhigh");
        assert!(normalize_effort(Some("turbo")).is_err());

        assert!(is_junk_ui_token("more_vert"));
        assert!(is_junk_ui_token("\u{21bb}"));
        assert!(!is_junk_ui_token("High"));

        assert!(is_high_effort_label("High"));
        assert!(is_high_effort_label("xhigh"));
        assert!(is_high_effort_label("Neon High"));
        assert!(is_high_effort_label("Extended thinking on"));
        assert!(!is_high_effort_label("more_vert"));
        assert!(!is_high_effort_label("low"));
        assert!(!is_high_effort_label("off"));
    }

    #[test]
    fn verify_spawned_profile_blocks_cross_profile_tab() {
        assert!(verify_spawned_profile("CTX_PROFILE_B", "CTX_PROFILE_B").is_ok());
        assert!(verify_spawned_profile("", "CTX_PROFILE_A").is_ok());
        assert!(verify_spawned_profile("CTX_PROFILE_B", "").is_ok());
        let err = verify_spawned_profile("CTX_PROFILE_B", "CTX_PROFILE_A")
            .expect_err("different Chrome browserContextId must be rejected");
        assert!(err.to_string().contains("different browser profile"));
    }

    #[test]
    fn parent_tab_scoring_prefers_caller_profile_over_unrelated_default_profile() {
        let ctx = WebSessionContext {
            session_id: "s1".into(),
            session_title: "Fix web_agent_sessions profile".into(),
            project_name: "rebound-mcp".into(),
            project_slug: "easy-mcp".into(),
            client_name: "Gemini Web".into(),
            ..Default::default()
        };
        let mut wrong_profile_tab = mk_tab(
            "TAB_OTHER_PROFILE",
            "CTX_DEFAULT_PROFILE",
            "UI V6.4 Lore Modes",
            &format!("{HTTPS_SCHEME}://{GEMINI_HOST}/app/aaa"),
            9224,
        );
        wrong_profile_tab.streaming = Some(false);
        wrong_profile_tab.visible = Some(true);

        let mut caller_profile_tab = mk_tab(
            "TAB_CALLER_PROFILE",
            "CTX_CALLER_PROFILE",
            "Fix Chrome agent profile",
            &format!("{HTTPS_SCHEME}://{GEMINI_HOST}/app/bbb"),
            9224,
        );
        caller_profile_tab.streaming = Some(true);
        caller_profile_tab.visible = Some(true);
        caller_profile_tab.mentions_project = true;

        let mut spawned_child_tab = mk_tab(
            "TAB_CHILD",
            "CTX_CALLER_PROFILE",
            "Worker chat",
            &format!("{HTTPS_SCHEME}://{GEMINI_HOST}/app/ccc"),
            9224,
        );
        spawned_child_tab.streaming = Some(true);
        spawned_child_tab.mentions_project = true;

        let mut spawned = HashSet::new();
        spawned.insert("TAB_CHILD".to_string());

        wrong_profile_tab.match_score = score_parent_tab_candidate(&wrong_profile_tab, &ctx, false);
        caller_profile_tab.match_score =
            score_parent_tab_candidate(&caller_profile_tab, &ctx, false);
        spawned_child_tab.match_score = score_parent_tab_candidate(&spawned_child_tab, &ctx, true);

        let tabs = vec![wrong_profile_tab, caller_profile_tab, spawned_child_tab];
        let picked = select_best_tab_index(&tabs, None, None, None, None, None, Some(&spawned))
            .expect("should pick caller tab");
        assert_eq!(tabs[picked].target_id, "TAB_CALLER_PROFILE");
        assert_eq!(tabs[picked].browser_context_id, "CTX_CALLER_PROFILE");

        // Explicit browser_context_id filter restricts selection to that profile.
        let filtered = select_best_tab_index(
            &tabs,
            None,
            Some("CTX_DEFAULT_PROFILE"),
            None,
            None,
            None,
            Some(&spawned),
        )
        .expect("should honor explicit browser_context_id");
        assert_eq!(tabs[filtered].target_id, "TAB_OTHER_PROFILE");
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
                browser_context_id: "CTX_1".into(),
                surface: WebSurfaceKind::GeminiWeb,
                url: format!("{HTTPS_SCHEME}://{GEMINI_HOST}/app"),
                model: "Pro".into(),
                effort: "high".into(),
                auto_continue: Some(true),
                max_turns: Some(12),
                cdp_port: 9222,
                parent_target_id: "parent-0".into(),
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

    #[tokio::test]
    async fn spawn_in_parent_profile_preserves_context_and_aborts_on_mismatch() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        // Spin up a local mock CDP WebSocket server simulating a two-profile Chrome instance:
        // Profile A (default, CTX_A) and Profile B (caller, CTX_B).
        async fn start_mock_cdp(force_wrong_ctx_on_create: bool) -> u16 {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    let wrong_mode = force_wrong_ctx_on_create;
                    tokio::spawn(async move {
                        let mut buf = vec![0u8; 4096];
                        let n = stream.read(&mut buf).await.unwrap_or(0);
                        let _req = String::from_utf8_lossy(&buf[..n]);
                        let resp = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: mock-accept\r\n\r\n";
                        if stream.write_all(resp.as_bytes()).await.is_err() {
                            return;
                        }
                        let mut spawned_child: Option<(String, String, String)> = None;
                        let mut closed_ids: Vec<String> = Vec::new();
                        loop {
                            let Some(frame) = read_ws_client_text(&mut stream).await else {
                                break;
                            };
                            let Ok(v) = serde_json::from_str::<Value>(&frame) else {
                                continue;
                            };
                            let id = v.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
                            let method = v.get("method").and_then(|x| x.as_str()).unwrap_or("");
                            let reply = match method {
                                "Target.getTargets" => {
                                    let mut infos = vec![
                                        json!({
                                            "targetId": "T_PROF_A",
                                            "type": "page",
                                            "title": "Other profile tab",
                                            "url": "https://gemini.google.com/app/other",
                                            "browserContextId": "CTX_A"
                                        }),
                                        json!({
                                            "targetId": "T_PROF_B",
                                            "type": "page",
                                            "title": "Caller profile tab",
                                            "url": "https://gemini.google.com/u/2/app/caller",
                                            "browserContextId": "CTX_B"
                                        }),
                                    ];
                                    if let Some((ref tid, ref ctx_id, ref url)) = spawned_child {
                                        if !closed_ids.contains(tid) {
                                            infos.push(json!({
                                                "targetId": tid,
                                                "type": "page",
                                                "title": "New Gemini Chat",
                                                "url": url,
                                                "browserContextId": ctx_id
                                            }));
                                        }
                                    }
                                    json!({ "id": id, "result": { "targetInfos": infos } })
                                }
                                "Target.attachToTarget" => {
                                    json!({ "id": id, "result": { "sessionId": "SID_PARENT" } })
                                }
                                "Emulation.setFocusEmulationEnabled" | "Target.activateTarget" => {
                                    json!({ "id": id, "result": {} })
                                }
                                "Runtime.evaluate" => {
                                    let expr = v
                                        .pointer("/params/expression")
                                        .and_then(|x| x.as_str())
                                        .unwrap_or("");
                                    if expr.contains("createElement('a')") {
                                        if !wrong_mode {
                                            spawned_child = Some((
                                                "T_CHILD_B".into(),
                                                "CTX_B".into(),
                                                "https://gemini.google.com/u/2/app".into(),
                                            ));
                                        }
                                        json!({ "id": id, "result": { "result": { "value": { "ok": true } } } })
                                    } else {
                                        json!({ "id": id, "result": { "result": { "value": {} } } })
                                    }
                                }
                                "Target.createTarget" => {
                                    let req_ctx = v
                                        .pointer("/params/browserContextId")
                                        .and_then(|x| x.as_str());
                                    if req_ctx.is_some() {
                                        // Simulate real Chrome rejecting existing profile browserContextId
                                        json!({
                                            "id": id,
                                            "error": { "code": -32602, "message": "Failed to find browser context" }
                                        })
                                    } else {
                                        spawned_child = Some((
                                            "T_STRAY_A".into(),
                                            "CTX_A".into(),
                                            "https://gemini.google.com/u/2/app".into(),
                                        ));
                                        json!({ "id": id, "result": { "targetId": "T_STRAY_A" } })
                                    }
                                }
                                "Target.closeTarget" => {
                                    if let Some(tid) =
                                        v.pointer("/params/targetId").and_then(|x| x.as_str())
                                    {
                                        closed_ids.push(tid.to_string());
                                    }
                                    json!({ "id": id, "result": { "success": true } })
                                }
                                _ => json!({ "id": id, "result": {} }),
                            };
                            if write_ws_server_text(&mut stream, &reply.to_string())
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                    });
                }
            });
            port
        }

        async fn read_ws_client_text(stream: &mut tokio::net::TcpStream) -> Option<String> {
            let mut hdr = [0u8; 2];
            stream.read_exact(&mut hdr).await.ok()?;
            let opcode = hdr[0] & 0x0f;
            if opcode == 0x8 {
                return None;
            }
            let masked = (hdr[1] & 0x80) != 0;
            let mut len = (hdr[1] & 0x7f) as usize;
            if len == 126 {
                let mut b = [0u8; 2];
                stream.read_exact(&mut b).await.ok()?;
                len = u16::from_be_bytes(b) as usize;
            } else if len == 127 {
                let mut b = [0u8; 8];
                stream.read_exact(&mut b).await.ok()?;
                len = u64::from_be_bytes(b) as usize;
            }
            let mut mask = [0u8; 4];
            if masked {
                stream.read_exact(&mut mask).await.ok()?;
            }
            let mut payload = vec![0u8; len];
            stream.read_exact(&mut payload).await.ok()?;
            if masked {
                for (i, byte) in payload.iter_mut().enumerate() {
                    *byte ^= mask[i % 4];
                }
            }
            String::from_utf8(payload).ok()
        }

        async fn write_ws_server_text(
            stream: &mut tokio::net::TcpStream,
            text: &str,
        ) -> std::io::Result<()> {
            let bytes = text.as_bytes();
            let mut frame = Vec::with_capacity(bytes.len() + 10);
            frame.push(0x81);
            if bytes.len() < 126 {
                frame.push(bytes.len() as u8);
            } else if bytes.len() <= 65535 {
                frame.push(126);
                frame.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
            } else {
                frame.push(127);
                frame.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
            }
            frame.extend_from_slice(bytes);
            stream.write_all(&frame).await
        }

        // Case 1: Parent anchor click opens child in the EXACT SAME profile (CTX_B)
        let port_ok = start_mock_cdp(false).await;
        let ep_ok = CdpEndpoint {
            browser: "Chrome".into(),
            port: port_ok,
            ws_path: "/devtools/browser/test".into(),
            source: "test".into(),
            pid: None,
            profiles: Vec::new(),
            window_titles: Vec::new(),
        };
        let mut cdp_ok = CdpClient::connect_for_endpoint(&ep_ok).await.unwrap();
        let parent = mk_tab(
            "T_PROF_B",
            "CTX_B",
            "Caller profile tab",
            "https://gemini.google.com/u/2/app/caller",
            port_ok,
        );
        let (tid, ctx_id, method) = spawn_tab_in_parent_profile(
            &mut cdp_ok,
            &ep_ok,
            Some(&parent),
            "https://gemini.google.com/u/2/app",
            Duration::from_secs(3),
        )
        .await
        .expect("spawn in same profile should succeed");
        assert_eq!(tid, "T_CHILD_B");
        assert_eq!(ctx_id, "CTX_B");
        assert_eq!(method, "parent_anchor_background");
        cdp_ok.close().await;

        // Case 2: If anchor click fails and fallback Target.createTarget opens in wrong profile (CTX_A),
        // the guard MUST abort and close the stray tab automatically.
        let port_bad = start_mock_cdp(true).await;
        let ep_bad = CdpEndpoint {
            browser: "Chrome".into(),
            port: port_bad,
            ws_path: "/devtools/browser/test".into(),
            source: "test".into(),
            pid: None,
            profiles: Vec::new(),
            window_titles: Vec::new(),
        };
        let mut cdp_bad = CdpClient::connect_for_endpoint(&ep_bad).await.unwrap();
        let err = spawn_tab_in_parent_profile(
            &mut cdp_bad,
            &ep_bad,
            Some(&parent),
            "https://gemini.google.com/u/2/app",
            Duration::from_secs(3),
        )
        .await
        .expect_err("wrong-profile fallback must be rejected");
        assert!(err.to_string().contains("different browser profile"));
        // Verify the stray tab was closed on the server
        let remaining = list_page_tabs(&mut cdp_bad, &ep_bad, Duration::from_secs(2))
            .await
            .unwrap();
        assert!(
            !remaining.iter().any(|t| t.target_id == "T_STRAY_A"),
            "stray tab in wrong profile must be closed automatically"
        );
        cdp_bad.close().await;
    }

    #[test]
    fn auto_continue_config_parsing_smart_effort_and_strict_disambiguation() {
        // 1. Spawn with prompt defaults to auto_continue=true, max_turns=8, auto_allow=true.
        let cfg_default = parse_auto_continue_config(&json!({ "prompt": "Implement tests" }), true, true).unwrap();
        assert_eq!(cfg_default.enabled, Some(true));
        assert_eq!(cfg_default.max_turns, Some(DEFAULT_CHILD_MAX_TURNS));
        assert_eq!(cfg_default.auto_allow, Some(true));

        // 2. Spawn estimated at 1 turn defaults to auto_continue=false.
        let cfg_single = parse_auto_continue_config(&json!({ "prompt": "One-shot summary", "max_turns": 1 }), true, true).unwrap();
        assert_eq!(cfg_single.enabled, Some(false));
        assert_eq!(cfg_single.max_turns, Some(1));

        // 3. Spawn with explicit autonomy calibration (dev preset, 20 turns, auto_allow, delay).
        let cfg_dev = parse_auto_continue_config(
            &json!({
                "auto_continue": true,
                "max_turns": 20,
                "auto_allow": true,
                "continue_mode": "until_done",
                "prompt_preset": "dev",
                "min_delay_sec": 5
            }),
            true,
            true,
        )
        .unwrap();
        let js_payload = cfg_dev.to_js_payload();
        assert_eq!(js_payload["enabled"], json!(true));
        assert_eq!(js_payload["maxConsecutive"], json!(20));
        assert_eq!(js_payload["promptPreset"], json!("dev"));
        assert_eq!(js_payload["continueMode"], json!("until_done"));
        assert_eq!(js_payload["minDelaySec"], json!(5));
        let script = js_configure_auto_continue_script(&cfg_dev);
        assert!(script.contains("reboundAcPendingConfig"));
        assert!(script.contains("rebound-autocontinue-configure"));

        // 4. Configure with no auto params produces empty config (never clobbers live Auto state).
        let cfg_noop = parse_auto_continue_config(&json!({ "model": "Pro" }), false, false).unwrap();
        assert!(cfg_noop.is_empty());

        // 5. Smart require_max_effort: true for high/max/xhigh, false for medium/low unless overridden.
        assert!(resolve_require_max_effort("high", None));
        assert!(resolve_require_max_effort("max", None));
        assert!(resolve_require_max_effort("xhigh", None));
        assert!(!resolve_require_max_effort("medium", None));
        assert!(!resolve_require_max_effort("low", None));
        assert!(resolve_require_max_effort("low", Some(true)));
        assert!(!resolve_require_max_effort("high", Some(false)));

        // 6. Strict disambiguation refuses ambiguous same-site tabs across profiles/browsers.
        let mut t1 = mk_tab(
            "T_AI_1",
            "CTX_1",
            "Google AI Studio",
            "https://aistudio.google.com/u/0/prompts/new_chat",
            9224,
        );
        t1.browser = "Chrome".into();
        let mut t2 = mk_tab(
            "T_AI_2",
            "CTX_2",
            "Google AI Studio",
            "https://aistudio.google.com/u/2/prompts/new_chat",
            9225,
        );
        t2.browser = "Brave".into();
        let tabs = vec![t1, t2];

        let err = select_tab_index_with_policy(
            &tabs,
            None,
            None,
            None,
            Some("aistudio.google.com"),
            None,
            None,
            None,
            true,
        )
        .expect_err("ambiguous AI Studio tabs must be rejected in strict mode");
        assert!(err.to_string().contains("Refused ambiguous target"));
        assert!(err.to_string().contains("T_AI_1"));
        assert!(err.to_string().contains("T_AI_2"));

        // Filtering by browser disambiguates cleanly.
        let picked_brave = select_tab_index_with_policy(
            &tabs,
            None,
            Some("brave"),
            None,
            Some("aistudio.google.com"),
            None,
            None,
            None,
            true,
        )
        .unwrap();
        assert_eq!(tabs[picked_brave].target_id, "T_AI_2");

        // Exact target_id with mismatched browser is rejected.
        let mismatch = select_tab_index_with_policy(
            &tabs,
            Some("T_AI_1"),
            Some("brave"),
            None,
            None,
            None,
            None,
            None,
            true,
        );
        assert!(mismatch.is_err());
    }

    #[test]
    fn write_target_guard_and_cross_browser_spawn_disambiguation() {
        let mut chrome_tab = mk_tab(
            "T_CHROME_USER",
            "CTX_CHROME",
            "User session",
            "https://gemini.google.com/app/aaa",
            9224,
        );
        chrome_tab.browser = "Chrome".into();
        chrome_tab.match_score = 110;

        let mut brave_tab = mk_tab(
            "T_BRAVE_USER",
            "CTX_BRAVE",
            "Brave session",
            "https://gemini.google.com/app/bbb",
            50498,
        );
        brave_tab.browser = "Brave".into();
        brave_tab.match_score = 65;

        // 1. Untracked user tab cannot be targeted by send/configure unless force=true.
        let err_send = verify_write_target_allowed(&brave_tab, None, false, "send")
            .expect_err("untracked tab must be blocked by default on send");
        assert!(err_send.to_string().contains("untracked tab"));
        let err_cfg = verify_write_target_allowed(&brave_tab, None, false, "configure")
            .expect_err("untracked tab must be blocked by default on configure");
        assert!(err_cfg.to_string().contains("force=true"));
        assert!(verify_write_target_allowed(&brave_tab, None, true, "send").is_ok());

        // 2. Tracked spawned child is allowed when cdp_port & browserContextId match, rejected on drift.
        let child = SpawnedChild {
            target_id: "T_CHROME_USER".into(),
            browser_context_id: "CTX_CHROME".into(),
            surface: WebSurfaceKind::GeminiWeb,
            url: "https://gemini.google.com/app/aaa".into(),
            model: "Neon".into(),
            effort: "high".into(),
            auto_continue: Some(true),
            max_turns: Some(8),
            cdp_port: 9224,
            parent_target_id: "T_PARENT".into(),
            parent_session: "s1".into(),
            depth: 1,
            role: "worker".into(),
            created_at_ms: 1,
        };
        assert!(verify_write_target_allowed(&chrome_tab, Some(&child), false, "send").is_ok());

        let mut drifted_port = chrome_tab.clone();
        drifted_port.cdp_port = 50498;
        assert!(verify_write_target_allowed(&drifted_port, Some(&child), false, "send").is_err());

        let mut drifted_ctx = chrome_tab.clone();
        drifted_ctx.browser_context_id = "CTX_OTHER".into();
        assert!(verify_write_target_allowed(&drifted_ctx, Some(&child), false, "send").is_err());

        // 3. Cross-browser spawn without parent_target_id refuses to guess when no unique mentions_project winner exists,
        // even if one tab has a large score advantage from streaming/focus.
        let tabs = vec![chrome_tab.clone(), brave_tab.clone()];
        let empty_spawned = HashSet::new();
        let cross_err = check_spawn_parent_ambiguity(&tabs, &empty_spawned, None, None, None)
            .expect_err("cross-browser spawn without mentions_project must fail closed");
        assert!(cross_err.to_string().contains("cross-browser spawn"));

        // Explicit browser filter or parent_target_id resolves the ambiguity cleanly.
        assert!(check_spawn_parent_ambiguity(&tabs, &empty_spawned, None, Some("chrome"), None).is_ok());
        assert!(check_spawn_parent_ambiguity(&tabs, &empty_spawned, Some("T_CHROME_USER"), None, None).is_ok());

        // Unique mentions_project winner with >= 25 margin passes cleanly.
        let mut chrome_proj = chrome_tab.clone();
        chrome_proj.mentions_project = true;
        chrome_proj.match_score = 180;
        let tabs_unique = vec![chrome_proj, brave_tab];
        assert!(check_spawn_parent_ambiguity(&tabs_unique, &empty_spawned, None, None, None).is_ok());

        // 4. Probe/inspect scripts ignore AI Studio "Stop sequences" controls and sample first + last turns.
        let probe_js = js_caller_probe_script(WebSurfaceKind::AiStudio, &["easy-mcp".into()]);
        assert!(probe_js.contains("stop\\s*sequence"));
        assert!(probe_js.contains("turns.slice(0, 2).concat(turns.slice(-4))"));
        let inspect_js = js_inspect_tab_script(WebSurfaceKind::AiStudio, 500);
        assert!(inspect_js.contains("stop\\s*sequence"));
        let ds_probe = js_caller_probe_script(WebSurfaceKind::DeepSeek, &["easy-mcp".into()]);
        assert!(ds_probe.contains(".ds-markdown"));
        let ds_inspect = js_inspect_tab_script(WebSurfaceKind::DeepSeek, 500);
        assert!(ds_inspect.contains(".ds-think-content"));
        let ds_cfg = js_configure_tab_script(WebSurfaceKind::DeepSeek, None, "high");
        assert!(ds_cfg.contains("deepseek_deepthink_enabled"));

        // 5. Qwen surface adapter + automatic compact <rebound_call> arming for DeepSeek & Qwen spawns.
        let qw_url = format!("{HTTPS_SCHEME}://{QWEN_HOST}/c/qw-99");
        assert_eq!(detect_surface_kind(&qw_url), Some(WebSurfaceKind::Qwen));
        assert_eq!(WebSurfaceKind::parse("qwen"), Some(WebSurfaceKind::Qwen));
        assert_eq!(WebSurfaceKind::from_client_name("Qwen Web"), Some(WebSurfaceKind::Qwen));
        assert_eq!(build_new_chat_url(WebSurfaceKind::Qwen, "/u/1", None), format!("{HTTPS_SCHEME}://{QWEN_HOST}/"));
        let qw_probe = js_caller_probe_script(WebSurfaceKind::Qwen, &["easy-mcp".into()]);
        assert!(qw_probe.contains(".response-message-content.phase-answer"));
        let qw_inspect = js_inspect_tab_script(WebSurfaceKind::Qwen, 500);
        assert!(qw_inspect.contains(".qwen-chat-thinking-status-card-title-text"));
        let qw_cfg = js_configure_tab_script(WebSurfaceKind::Qwen, Some("Qwen3"), "high");
        assert!(qw_cfg.contains("qwen_thinking_enabled"));
        let armed_ds = arm_chat_agent_spawn_prompt(WebSurfaceKind::DeepSeek, "Audit tests", "rebound-mcp");
        assert!(armed_ds.contains("<!-- REBOUND_MCP_START -->") && armed_ds.contains("\"project\":\"rebound-mcp\"") && armed_ds.ends_with("Audit tests"));
        let armed_qw = arm_chat_agent_spawn_prompt(WebSurfaceKind::Qwen, "Check UI", "rebound-mcp");
        assert!(armed_qw.contains("rebound_help") && armed_qw.contains("Check UI"));
        let untouched_gem = arm_chat_agent_spawn_prompt(WebSurfaceKind::GeminiWeb, "Native MCP task", "rebound-mcp");
        assert_eq!(untouched_gem, "Native MCP task");
    }

    #[tokio::test]
    async fn spawn_pacing_waits_for_hydration_retries_model_picker_and_verifies_submit() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        // 1. Surface-aware ready, configure, submit, and verify scripts carry expected guards.
        let gem_ready = js_composer_ready_script(WebSurfaceKind::GeminiWeb);
        assert!(gem_ready.contains("urlMatched") && gem_ready.contains("controlsReady") && gem_ready.contains("bard-mode-menu-button"));
        let gem_cfg = js_configure_tab_script(WebSurfaceKind::GeminiWeb, Some("Pro"), "high");
        assert!(gem_cfg.contains("waitAndClickOption") && gem_cfg.contains("scoreOptionText") && gem_cfg.contains("modelVerified"));
        assert!(gem_cfg.contains("dismissMenu") && gem_cfg.contains("model_selected_verified:"));
        let ds_model_cfg = js_configure_tab_script(WebSurfaceKind::DeepSeek, Some("DeepSeek"), "high");
        assert!(ds_model_cfg.contains("deepseek_no_model_dropdown"));
        let qw_submit = js_submit_composer_script("Hello Qwen");
        assert!(qw_submit.contains("textarea.message-input-textarea") && qw_submit.contains("send_disabled") && qw_submit.contains("text_mismatch"));
        let verify_js = js_verify_submitted_script(WebSurfaceKind::GeminiWeb, "Hello");
        assert!(verify_js.contains("stillInComposer") && verify_js.contains("submitted"));

        // 2. Mock CDP server: tab loads slowly (about:blank -> loading composer -> complete + controls),
        // model picker fails on attempt 1 and succeeds on attempt 2, send button disabled once then clicks,
        // and composer clears to verify submission.
        async fn read_ws_client_text(stream: &mut tokio::net::TcpStream) -> Option<String> {
            let mut h = [0u8; 2];
            stream.read_exact(&mut h).await.ok()?;
            let masked = (h[1] & 0x80) != 0;
            let mut len = (h[1] & 0x7f) as usize;
            if len == 126 {
                let mut b = [0u8; 2];
                stream.read_exact(&mut b).await.ok()?;
                len = u16::from_be_bytes(b) as usize;
            } else if len == 127 {
                let mut b = [0u8; 8];
                stream.read_exact(&mut b).await.ok()?;
                len = u64::from_be_bytes(b) as usize;
            }
            let mut mask = [0u8; 4];
            if masked {
                stream.read_exact(&mut mask).await.ok()?;
            }
            let mut payload = vec![0u8; len];
            stream.read_exact(&mut payload).await.ok()?;
            if masked {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= mask[i & 3];
                }
            }
            String::from_utf8(payload).ok()
        }
        async fn write_ws_server_text(stream: &mut tokio::net::TcpStream, text: &str) -> std::io::Result<()> {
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
            stream.write_all(&frame).await?;
            stream.flush().await
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let Ok((mut stream, _)) = listener.accept().await else { return; };
            let mut buf = vec![0u8; 4096];
            let _ = stream.read(&mut buf).await.unwrap_or(0);
            let resp = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: mock-accept\r\n\r\n";
            if stream.write_all(resp.as_bytes()).await.is_err() { return; }

            let mut ready_probes = 0u32;
            let mut cfg_calls = 0u32;
            let mut submit_calls = 0u32;
            loop {
                let Some(frame) = read_ws_client_text(&mut stream).await else { break; };
                let Ok(v) = serde_json::from_str::<Value>(&frame) else { continue; };
                let id = v.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
                let method = v.get("method").and_then(|x| x.as_str()).unwrap_or("");
                let reply = match method {
                    "Runtime.evaluate" => {
                        let expr = v.pointer("/params/expression").and_then(|x| x.as_str()).unwrap_or("");
                        let val = if expr.contains("urlMatched") {
                            ready_probes += 1;
                            match ready_probes {
                                1 => json!({ "ready": false, "urlMatched": false, "composerReady": false, "controlsReady": false, "readyState": "loading" }),
                                2 => json!({ "ready": false, "urlMatched": true, "composerReady": true, "controlsReady": false, "readyState": "interactive" }),
                                _ => json!({ "ready": true, "urlMatched": true, "composerReady": true, "controlsReady": true, "readyState": "complete" }),
                            }
                        } else if expr.contains("waitAndClickOption") {
                            cfg_calls += 1;
                            if cfg_calls == 1 {
                                json!({ "ok": false, "modelSelectorFound": false, "modelOptionFound": false, "modelApplied": false, "modelVerified": false, "observedModel": "", "effortControlFound": false, "effortApplied": true, "observedEffort": "", "actions": ["model_selector_not_found"] })
                            } else {
                                json!({ "ok": true, "modelSelectorFound": true, "modelOptionFound": true, "modelApplied": true, "modelVerified": true, "observedModel": "Pro", "effortControlFound": true, "effortApplied": true, "observedEffort": "high", "actions": ["model_selected_verified:Pro"] })
                            }
                        } else if expr.contains("el.focus();") {
                            json!({ "ok": true, "selector": "textarea", "tag": "TEXTAREA" })
                        } else if expr.contains("sawDisabledSend") {
                            submit_calls += 1;
                            if submit_calls == 1 {
                                json!({ "ok": false, "status": "send_disabled", "textConfirmed": true, "reason": "Send button is still disabled while page initializes" })
                            } else {
                                json!({ "ok": true, "status": "clicked", "method": "click", "textConfirmed": true, "selector": "button[aria-label*=\"Send\" i]" })
                            }
                        } else if expr.contains("stillInComposer") {
                            json!({ "submitted": true, "stillInComposer": false, "streaming": submit_calls > 1 })
                        } else {
                            json!({ "ok": true })
                        };
                        json!({ "id": id, "result": { "result": { "value": val } } })
                    }
                    "Input.insertText" | "Input.dispatchKeyEvent" => json!({ "id": id, "result": {} }),
                    _ => json!({ "id": id, "result": {} }),
                };
                if write_ws_server_text(&mut stream, &serde_json::to_string(&reply).unwrap()).await.is_err() {
                    break;
                }
            }
        });

        let ep = CdpEndpoint {
            browser: "Chrome".into(),
            port,
            ws_path: "/devtools/browser/test".into(),
            source: "test".into(),
            pid: None,
            profiles: Vec::new(),
            window_titles: Vec::new(),
        };
        let mut cdp = CdpClient::connect_for_endpoint(&ep).await.unwrap();
        let rep = wait_for_tab_ready(&mut cdp, "S1", WebSurfaceKind::GeminiWeb, Duration::from_secs(6), Duration::from_secs(2), true).await;
        assert!(rep.ready && rep.url_matched && rep.composer_ready && rep.controls_ready);

        let (cfg, attempts) = configure_tab_with_retries(&mut cdp, "S1", WebSurfaceKind::GeminiWeb, Some("Pro"), "high", Duration::from_secs(6), Duration::from_secs(2)).await;
        assert_eq!(attempts, 2);
        assert_eq!(cfg["modelApplied"], json!(true));
        assert_eq!(cfg["modelVerified"], json!(true));
        assert_eq!(cfg["observedModel"], json!("Pro"));

        let sent = send_prompt_to_tab(&mut cdp, "S1", WebSurfaceKind::GeminiWeb, "Hello world", Duration::from_secs(2)).await.unwrap();
        assert_eq!(sent["status"], json!("clicked"));
        assert_eq!(sent["submitVerified"], json!(true));
        assert_eq!(sent["attempts"], json!(1));
        cdp.close().await;
    }

    #[test]
    fn worker_autonomy_banner_prompt_bounds_and_worker_state_classification() {
        // 1. Prompt length validation rejects oversized prompts (> MAX_PROMPT_CHARS), warns above SOFT_PROMPT_WARN_CHARS, collapses excessive blank lines.
        let oversized = "a".repeat(MAX_PROMPT_CHARS + 1);
        let err = validate_and_normalize_prompt(&oversized).expect_err("oversized prompt must be rejected");
        assert!(err.to_string().contains("Prompt too long"));

        let medium_long = "b".repeat(SOFT_PROMPT_WARN_CHARS + 50);
        let (norm_long, warn_long) = validate_and_normalize_prompt(&medium_long).unwrap();
        assert_eq!(norm_long.chars().count(), SOFT_PROMPT_WARN_CHARS + 50);
        assert!(warn_long.is_some());

        let (norm_blank, warn_short) = validate_and_normalize_prompt("Line 1\r\n\r\n\r\n\r\n\r\nLine 2").unwrap();
        assert_eq!(norm_blank, "Line 1\n\n\nLine 2");
        assert!(warn_short.is_none());

        // 2. Spawned workers on ALL surfaces explicitly learn Auto-Continue status & tool-call cap behavior.
        let cfg_auto = parse_auto_continue_config(&json!({ "prompt": "Audit", "max_turns": 12 }), true, true).unwrap();
        let (gem_prompt, _) = prepare_spawn_worker_prompt(
            WebSurfaceKind::GeminiWeb,
            "Audit tests",
            "rebound-mcp",
            "reviewer",
            &cfg_auto,
            false,
        )
        .unwrap();
        assert!(gem_prompt.contains("[Rebound Worker (reviewer) | Auto-Continue ON (12 turns)"));
        assert!(gem_prompt.contains("per-turn tool-call limit"));
        assert!(gem_prompt.contains("WITHOUT [REBOUND_DONE]/[REBOUND_ASK]"));
        assert!(gem_prompt.ends_with("Audit tests"));
        assert!(gem_prompt.contains("pass conversation=\"reviewer\""), "the worker signs its calls: {gem_prompt}");

        // Single-turn / 1-Shot DeepThink Brain spawn explicitly tells worker Auto-Continue is OFF AND that Rebound reads its thinking trace.
        let cfg_one = parse_auto_continue_config(&json!({ "prompt": "Summarize", "one_shot": true }), true, true).unwrap();
        assert_eq!(cfg_one.enabled, Some(false));
        assert_eq!(cfg_one.max_turns, Some(1));
        assert_eq!(cfg_one.auto_allow, Some(false));
        let (one_prompt, _) = prepare_spawn_worker_prompt(
            WebSurfaceKind::DeepSeek,
            "Analyze architecture",
            "rebound-mcp",
            "deepthink-brain",
            &cfg_one,
            true,
        )
        .unwrap();
        assert!(one_prompt.contains("1-Shot DeepThink Mode (Auto-Continue OFF, 1 turn)"));
        assert!(one_prompt.contains("Rebound reads BOTH your full thinking/reasoning trace and your final reply"));
        assert!(one_prompt.contains("inside your thinking trace OR final reply"));
        assert!(!one_prompt.contains("<!-- REBOUND_MCP_START -->"), "1-shot DeepSeek must not inject multi-turn batch_read loop preamble");

        // Multi-turn DeepSeek / Qwen get BOTH the <rebound_call> arming (with Thought-Bridge awareness) AND worker autonomy banner.
        let (ds_prompt, _) = prepare_spawn_worker_prompt(
            WebSurfaceKind::DeepSeek,
            "Check rust tests",
            "rebound-mcp",
            "auditor",
            &cfg_auto,
            false,
        )
        .unwrap();
        assert!(ds_prompt.contains("<!-- REBOUND_MCP_START -->"));
        assert!(ds_prompt.contains("Thought-Bridge: Rebound reads your DeepThink/thinking trace live"));
        assert!(ds_prompt.contains("[Rebound Worker (auditor) | Auto-Continue ON (12 turns)"));

        // 3. js_inspect_tab_script defines isOwnUi & extracts lastThought/thoughtChars.
        let insp = js_inspect_tab_script(WebSurfaceKind::DeepSeek, 400);
        assert!(insp.contains("const isOwnUi ="));
        assert!(insp.contains("lastThought"));
        assert!(insp.contains("thoughtChars"));
        assert!(insp.contains(".ds-think-content"));

        // 3b. build_bundle_context_block packs safe project files and rejects secret files.
        let tmp = std::env::temp_dir().join(format!("rebound-bundle-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("sample.rs"), "fn hello() -> u32 { 42 }\n").unwrap();
        std::fs::write(tmp.join(".env"), "SECRET=nope\n").unwrap();
        let bctx = WebSessionContext {
            project_name: "demo".into(),
            project_root: tmp.clone(),
            rules: RulesConfig::default(),
            skip_jail: false,
            ..Default::default()
        };
        let (bundle_txt, bundled_list) = build_bundle_context_block(&bctx, &["sample.rs".into()], 4000).unwrap();
        assert_eq!(bundled_list, vec!["sample.rs".to_string()]);
        assert!(bundle_txt.contains("=== FILE: sample.rs ==="));
        assert!(bundle_txt.contains("fn hello() -> u32 { 42 }"));
        let secret_err = build_bundle_context_block(&bctx, &[".env".into()], 4000);
        assert!(secret_err.is_err(), "secret .env file must be rejected by bundle_paths");
        let _ = std::fs::remove_dir_all(&tmp);

        // 4. classify_worker_state accurately distinguishes partial tool-call cap, auto_continuing, done, ask, account_risk.
        assert_eq!(
            classify_worker_state("done", false, "PARTIEL (plafond d'appels outils atteint)", Some(&json!({ "enabled": true, "status": "waiting" })), None),
            "auto_continuing"
        );
        assert_eq!(
            classify_worker_state("done", false, "PARTIEL (plafond d'appels outils atteint)", Some(&json!({ "enabled": false, "status": "idle" })), None),
            "partial_tool_limit"
        );
        assert_eq!(
            classify_worker_state("done", false, "All tests pass.\n[REBOUND_DONE]", Some(&json!({ "enabled": true, "status": "done" })), None),
            "done"
        );
        assert_eq!(
            classify_worker_state("done", false, "Need API token.\n[REBOUND_ASK]", None, None),
            "needs_user_input"
        );
        assert_eq!(
            classify_worker_state("done", false, "Suspended", None, Some(&json!({ "kind": "account_suspended" }))),
            "account_risk"
        );
    }

    #[tokio::test]
    async fn gemini_web_spawn_binds_mcp_connector_chip_and_inserts_long_prompt_atomically() {
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        // 1. Connector mention normalization, candidate ordering, leading-mention stripping & anchor checks.
        assert_eq!(
            normalize_gemini_mcp_mention("Connecting to Rebound Mcp/video-of-trois.").as_deref(),
            Some("@Rebound Mcp/video-of-trois")
        );
        let cands = build_gemini_mcp_mention_candidates(
            Some("Rebound Mcp/video-of-trois"),
            "video-of-trois",
            "video-of-trois",
        );
        assert_eq!(cands, vec!["@Rebound Mcp/video-of-trois".to_string()]);
        let alias_cands = build_gemini_mcp_mention_candidates(None, "rebound-mcp", "rebound-mcp");
        assert_eq!(
            alias_cands,
            vec![
                "@Rebound Mcp/rebound-mcp".to_string(),
                "@Rebound Mcp/easy-mcp".to_string()
            ]
        );
        assert!(prompt_has_leading_gemini_mcp_mention("@Rebound Mcp/video-of-trois [Rebound Worker]"));
        assert!(!prompt_has_leading_gemini_mcp_mention("[Rebound Worker (x)] Do work"));
        assert_eq!(
            strip_leading_gemini_mcp_mention("@Rebound Mcp/video-of-trois [Rebound Worker] Hello"),
            "[Rebound Worker] Hello"
        );
        assert!(is_blank_gemini_new_chat_url("https://gemini.google.com/app"));
        assert!(is_blank_gemini_new_chat_url("https://gemini.google.com/u/2/app/"));
        assert!(!is_blank_gemini_new_chat_url("https://gemini.google.com/app/1680aaa689cec599"));

        let long_body = format!(
            "[Rebound Worker (v23-audio) | Auto-Continue ON (12 turns)] {}\nFINAL_TAIL_MARKER_999 [REBOUND_DONE]",
            "Audio pipeline segment check with path TikTok-of-Trois/previs/s1e01_mer_ouverte/audio/raw/L01_cap_quatre.wav and metrics. ".repeat(42)
        );
        assert!(long_body.chars().count() > 4500);
        let prefixed = prepend_gemini_mcp_mention(
            WebSurfaceKind::GeminiWeb,
            &long_body,
            Some("Rebound Mcp/easy-mcp"),
            false,
        );
        assert!(prefixed.starts_with("@Rebound Mcp/easy-mcp [Rebound Worker"));
        let one_shot_unchanged = prepend_gemini_mcp_mention(
            WebSurfaceKind::GeminiWeb,
            &long_body,
            Some("Rebound Mcp/easy-mcp"),
            true,
        );
        assert_eq!(one_shot_unchanged, long_body);

        let (head, tail, min_len) = extract_prompt_verify_anchors(&prefixed);
        assert!(head.starts_with("[Rebound Worker (v23-audio)"));
        assert!(tail.ends_with("FINAL_TAIL_MARKER_999 [REBOUND_DONE]"));
        assert!(min_len > 3500);

        // 2. Generated JS scripts probe mcpConnector and verify head + tail + tail order + min length.
        let probe = js_caller_probe_script(WebSurfaceKind::GeminiWeb, &["video-of-trois".into()]);
        assert!(probe.contains("data-at-mention-chip") && probe.contains("mcpConnector"));
        let submit = js_submit_composer_script(&prefixed);
        assert!(submit.contains("headAnchor") && submit.contains("tailAnchor") && submit.contains("tailOrderOk") && submit.contains("mentionChips"));

        // 3. Mock CDP server: verifies atomic single-call Input.insertText (even > 4500 chars) and
        //    automatic fallback from unmatched alias (@Rebound Mcp/rebound-mcp -> 0 chips) to matched
        //    connector (@Rebound Mcp/easy-mcp -> 1 chip) before verified submit.
        async fn read_ws_client_text(stream: &mut tokio::net::TcpStream) -> Option<String> {
            let mut h = [0u8; 2];
            stream.read_exact(&mut h).await.ok()?;
            let masked = (h[1] & 0x80) != 0;
            let mut len = (h[1] & 0x7f) as usize;
            if len == 126 {
                let mut b = [0u8; 2];
                stream.read_exact(&mut b).await.ok()?;
                len = u16::from_be_bytes(b) as usize;
            } else if len == 127 {
                let mut b = [0u8; 8];
                stream.read_exact(&mut b).await.ok()?;
                len = u64::from_be_bytes(b) as usize;
            }
            let mut mask = [0u8; 4];
            if masked {
                stream.read_exact(&mut mask).await.ok()?;
            }
            let mut payload = vec![0u8; len];
            stream.read_exact(&mut payload).await.ok()?;
            if masked {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= mask[i & 3];
                }
            }
            String::from_utf8(payload).ok()
        }
        async fn write_ws_server_text(stream: &mut tokio::net::TcpStream, text: &str) -> std::io::Result<()> {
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
            stream.write_all(&frame).await?;
            stream.flush().await
        }

        let inserted_texts: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let inserted_srv = Arc::clone(&inserted_texts);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let Ok((mut stream, _)) = listener.accept().await else { return; };
            let mut buf = vec![0u8; 4096];
            let _ = stream.read(&mut buf).await.unwrap_or(0);
            let resp = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: mock-accept\r\n\r\n";
            if stream.write_all(resp.as_bytes()).await.is_err() { return; }

            let mut clicked = false;
            let mut last_text = String::new();
            loop {
                let Some(frame) = read_ws_client_text(&mut stream).await else { break; };
                let Ok(v) = serde_json::from_str::<Value>(&frame) else { continue; };
                let id = v.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
                let method = v.get("method").and_then(|x| x.as_str()).unwrap_or("");
                let reply = match method {
                    "Input.insertText" => {
                        let t = v.pointer("/params/text").and_then(|x| x.as_str()).unwrap_or("").to_string();
                        last_text = t.clone();
                        inserted_srv.lock().unwrap().push(t);
                        json!({ "id": id, "result": {} })
                    }
                    "Runtime.evaluate" => {
                        let expr = v.pointer("/params/expression").and_then(|x| x.as_str()).unwrap_or("");
                        let val = if expr.contains("Composer input not found") {
                            json!({ "ok": true, "selector": "div.ql-editor[contenteditable=\"true\"]", "tag": "DIV" })
                        } else if expr.contains("textIntact") {
                            let matched_chip = last_text.starts_with("@Rebound Mcp/easy-mcp ");
                            json!({ "ok": true, "mentionChips": if matched_chip { 1 } else { 0 }, "textIntact": true })
                        } else if expr.contains("sawDisabledSend") {
                            clicked = true;
                            json!({ "ok": true, "status": "clicked", "method": "click", "textConfirmed": true, "mentionChips": 1, "selector": "button.send-button" })
                        } else if expr.contains("stillInComposer") {
                            json!({ "submitted": true, "stillInComposer": false, "streaming": clicked })
                        } else {
                            json!({ "ok": true })
                        };
                        json!({ "id": id, "result": { "result": { "value": val } } })
                    }
                    _ => json!({ "id": id, "result": {} }),
                };
                if write_ws_server_text(&mut stream, &serde_json::to_string(&reply).unwrap()).await.is_err() {
                    break;
                }
            }
        });

        let ep = CdpEndpoint {
            browser: "Chrome".into(),
            port,
            ws_path: "/devtools/browser/test".into(),
            source: "test".into(),
            pid: None,
            profiles: Vec::new(),
            window_titles: Vec::new(),
        };
        let mut cdp = CdpClient::connect_for_endpoint(&ep).await.unwrap();
        let sent = send_prompt_to_tab_with_connectors(
            &mut cdp,
            "S1",
            WebSurfaceKind::GeminiWeb,
            &long_body,
            &alias_cands,
            Duration::from_secs(3),
        )
        .await
        .unwrap();
        cdp.close().await;

        assert_eq!(sent["submitVerified"], json!(true));
        assert_eq!(sent["connectorMention"], json!("@Rebound Mcp/easy-mcp"));
        assert_eq!(sent["connectorChipVerified"], json!(true));
        let inserts = inserted_texts.lock().unwrap();
        assert_eq!(inserts.len(), 2, "each candidate must be inserted in ONE atomic Input.insertText call (never chunked)");
        assert!(inserts[0].starts_with("@Rebound Mcp/rebound-mcp "));
        assert!(inserts[1].starts_with("@Rebound Mcp/easy-mcp "));
        assert!(inserts[1].ends_with("FINAL_TAIL_MARKER_999 [REBOUND_DONE]"));
    }

    #[test]
    fn browser_targeting_fixes_cross_surface_spawn_extension_ambiguity_connector_scoring_and_hybrid_merge() {
        // 1. Extension tabs have cdp_port=0: check_spawn_parent_ambiguity MUST still detect
        //    two distinct extension browsers (ext:chrome vs ext:brave) and fail closed.
        let mut ext_chrome = mk_tab(
            "ext:cli_chrome:11",
            "win:1",
            "Gemini",
            "https://gemini.google.com/app/aaa",
            0,
        );
        ext_chrome.browser = "Chrome".into();
        ext_chrome.match_score = 95;

        let mut ext_brave = mk_tab(
            "ext:cli_brave:22",
            "win:1",
            "Gemini",
            "https://gemini.google.com/app/bbb",
            0,
        );
        ext_brave.browser = "Brave".into();
        ext_brave.match_score = 60;

        let empty_spawned = HashSet::new();
        let err_ext = check_spawn_parent_ambiguity(
            &[ext_chrome.clone(), ext_brave.clone()],
            &empty_spawned,
            None,
            None,
            None,
        )
        .expect_err("two extension browsers on cdp_port=0 must trigger cross-browser ambiguity guard");
        assert!(err_ext.to_string().contains("cross-browser spawn"));
        assert_ne!(
            tab_browser_identity_key(&ext_chrome),
            tab_browser_identity_key(&ext_brave)
        );

        // 2. resolve_spawn_parent_index NEVER filters the parent by child surface and NEVER
        //    silently falls back to browser 0 when an explicit parent_target_id is missing or
        //    multiple browsers are open with no matching parent.
        let mut brave_gemini = mk_tab(
            "BRAVE_GEM_1",
            "CTX_BRAVE",
            "Rebound easy-mcp",
            "https://gemini.google.com/app/brave1",
            50498,
        );
        brave_gemini.browser = "Brave".into();
        brave_gemini.mentions_project = true;
        brave_gemini.mcp_connector = "Rebound Mcp/easy-mcp".into();
        brave_gemini.match_score = 210;

        let mut chrome_other = mk_tab(
            "CHROME_OTHER_1",
            "CTX_CHROME",
            "Jeux Mobiles",
            "https://gemini.google.com/app/chrome1",
            9224,
        );
        chrome_other.browser = "Chrome".into();
        chrome_other.mcp_connector = "Rebound Mcp/jeux-mobiles".into();
        chrome_other.match_score = 35;

        let multi_tabs = vec![chrome_other.clone(), brave_gemini.clone()];
        // Spawning a Claude child while working in Brave Gemini must keep Brave as parent.
        let picked = resolve_spawn_parent_index(
            &multi_tabs,
            &empty_spawned,
            Some("BRAVE_GEM_1"),
            None,
            None,
            None,
            None,
            2,
        )
        .expect("explicit Brave parent must succeed even when child surface differs")
        .expect("expected parent index");
        assert_eq!(multi_tabs[picked].target_id, "BRAVE_GEM_1");
        assert_eq!(multi_tabs[picked].browser, "Brave");

        // Stale explicit parent_target_id MUST error instead of falling back to Chrome (index 0).
        let stale_err = resolve_spawn_parent_index(
            &multi_tabs,
            &empty_spawned,
            Some("STALE_NONEXISTENT_ID"),
            None,
            None,
            None,
            None,
            2,
        )
        .expect_err("stale parent_target_id must fail closed");
        assert!(stale_err.to_string().contains("STALE_NONEXISTENT_ID"));

        // Zero AI tabs across 2 open browsers without browser filter MUST fail closed (no browser[0] guess).
        let non_ai_tabs = vec![
            mk_tab("C1", "CTX1", "Docs", "https://example.com", 9224),
            mk_tab("B1", "CTX2", "Docs", "https://example.org", 50498),
        ];
        let no_ai_err = resolve_spawn_parent_index(
            &non_ai_tabs,
            &empty_spawned,
            None,
            None,
            None,
            None,
            None,
            2,
        )
        .expect_err("multi-browser spawn with no matched parent must refuse guessing browser 0");
        assert!(no_ai_err.to_string().contains("Refused to guess which browser"));

        // 3. mcp_connector + foreground_browser scoring strongly prefers the active project's tab
        //    and penalizes tabs explicitly connected to another project.
        let ctx = WebSessionContext {
            project_name: "rebound-mcp".into(),
            project_slug: "easy-mcp".into(),
            client_name: "Gemini Web".into(),
            foreground_browser: "Brave".into(),
            ..Default::default()
        };
        assert_eq!(
            classify_mcp_connector_for_project("Rebound Mcp/easy-mcp", "easy-mcp", "rebound-mcp"),
            ConnectorProjectMatch::CurrentProject
        );
        assert_eq!(
            classify_mcp_connector_for_project("Rebound Mcp/jeux-mobiles", "easy-mcp", "rebound-mcp"),
            ConnectorProjectMatch::OtherProject
        );
        let s_brave = score_parent_tab_candidate(&brave_gemini, &ctx, false);
        let s_chrome = score_parent_tab_candidate(&chrome_other, &ctx, false);
        assert!(
            s_brave - s_chrome >= 150,
            "current-project connector + foreground Brave ({s_brave}) must decisively outscore other-project Chrome ({s_chrome})"
        );

        // 4. Hybrid merge preserves Brave CDP tabs alongside Chrome extension tabs and deduplicates
        //    the same Chrome tab seen via both transports (keeping the extension copy).
        let mut cdp_chrome_dup = mk_tab(
            "CDP_CHROME_AAA",
            "CTX_CHROME",
            "Gemini",
            "https://gemini.google.com/app/aaa",
            9224,
        );
        cdp_chrome_dup.browser = "Chrome".into();
        cdp_chrome_dup.mcp_connector = "Rebound Mcp/easy-mcp".into();

        let merged = merge_extension_and_cdp_tabs(
            vec![ext_chrome.clone()],
            vec![cdp_chrome_dup, brave_gemini.clone()],
        );
        assert_eq!(merged.len(), 2, "duplicate Chrome tab must collapse while Brave CDP tab survives");
        assert_eq!(merged[0].target_id, "ext:cli_chrome:11");
        assert_eq!(merged[0].mcp_connector, "Rebound Mcp/easy-mcp");
        assert_eq!(merged[1].target_id, "BRAVE_GEM_1");
        assert_eq!(merged[1].browser, "Brave");
    }
}
