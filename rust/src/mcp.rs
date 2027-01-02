use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::config::APP_VERSION;
use crate::tools::{execute_tool_rich, extract_target, tool_definitions, ToolContext};

pub mod conversation;

pub const DEFAULT_PROTOCOL_VERSION: &str = "2025-06-18";

#[derive(Debug, Clone, Serialize)]
pub struct CallRecord {
    pub id: u64,
    pub ts: String,
    pub tool: String,
    pub ok: bool,
    pub ms: u64,
    pub cible: String,
    #[serde(rename = "isBatch", skip_serializing_if = "std::ops::Not::not")]
    pub is_batch: bool,
    #[serde(rename = "sessionId", skip_serializing_if = "String::is_empty")]
    pub session_id: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ActiveCall {
    pub id: u64,
    pub tool: String,
    pub cible: String,
    pub debut: String,
    #[serde(rename = "isBatch", skip_serializing_if = "std::ops::Not::not")]
    pub is_batch: bool,
    #[serde(rename = "sessionId", skip_serializing_if = "String::is_empty")]
    pub session_id: String,
}

#[derive(Debug, Clone)]
pub struct McpSession {
    pub id: String,
    pub slot: u32,
    #[allow(dead_code)]
    pub label: String,
    pub client: String,
    pub title: String,
    pub protocol_version: String,
    pub created_at: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    pub last_action_at: Option<DateTime<Utc>>,
    pub calls: u64,
    pub errors: u64,
    pub last_tool: String,
    pub last_target: String,
    pub last_zone: String,
    pub recent_targets: VecDeque<String>,
    pub context_injected: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PendingAttachment {
    pub id: u64,
    pub kind: String,
    pub path: String,
    #[serde(rename = "mimeType")]
    pub mime_type: String,
    pub tool: String,
    #[serde(rename = "sessionId")]
    pub session_id: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(skip)]
    pub created_dt: DateTime<Utc>,
    #[serde(skip)]
    pub claimed_by: Option<String>,
    #[serde(skip)]
    pub claimed_until: Option<DateTime<Utc>>,
}

#[derive(Debug, Default)]
pub struct SessionHub {
    pub sessions: HashMap<String, McpSession>,
    pub sse_senders: HashMap<String, mpsc::UnboundedSender<String>>,
    pub sse_tokens: HashMap<String, String>,
    pub active_calls: HashMap<u64, ActiveCall>,
    pub active_seq: u64,
    pub call_seq: u64,
    pub recent_calls: VecDeque<CallRecord>,
    pub total_calls: u64,
    pub total_errors: u64,
    pub last_call_at: Option<String>,
    pub attachment_seq: u64,
    pub pending_attachments: VecDeque<PendingAttachment>,
    pub last_context_injected_by_client: HashMap<String, Instant>,
}

pub(crate) fn readable_client_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "Agent".to_string();
    }
    let low = trimmed.to_lowercase();
    if low.contains("ai studio") || low.contains("aistudio") {
        return "AI Studio".to_string();
    }
    if low.contains("gemini") {
        return "Gemini".to_string();
    }
    if low.contains("claude-code") || low.contains("claude code") {
        return "Claude Code".to_string();
    }
    if low.contains("claude") {
        return "Claude".to_string();
    }
    if low.contains("chatgpt") || low.contains("openai") {
        return "ChatGPT".to_string();
    }
    if low.contains("deepseek") {
        return "DeepSeek".to_string();
    }
    if low.contains("qwen") {
        return "Qwen".to_string();
    }
    if low.contains("grok") || low.contains("xai") || low.contains("x.ai") {
        return "Grok".to_string();
    }
    if low.contains("mistral") || low.contains("le chat") || low.contains("lechat") {
        return "Le Chat".to_string();
    }
    if low.contains("perplexity") {
        return "Perplexity".to_string();
    }
    if low.contains("codex") {
        return "Codex".to_string();
    }
    if low.contains("cursor") {
        return "Cursor".to_string();
    }
    if low.contains("vscode") || low.contains("vs code") || low.contains("visual studio code") {
        return "VS Code".to_string();
    }
    if low.contains("windsurf") || low.contains("codeium") {
        return "Windsurf".to_string();
    }
    if low.contains("cline") {
        return "Cline".to_string();
    }
    if low.contains("roo") {
        return "Roo Code".to_string();
    }
    if low.contains("opencode") {
        return "OpenCode".to_string();
    }
    if low.contains("zed") {
        return "Zed".to_string();
    }
    if low.contains("copilot") {
        return "Copilot".to_string();
    }
    if low.contains("antigravity") || low.contains("agy") {
        return "Antigravity".to_string();
    }
    let clean: String = trimmed.chars().take(20).collect();
    clean
}

pub fn sanitize_session_title(raw: &str) -> String {
    let collapsed = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    collapsed.chars().take(80).collect()
}

pub fn shorten_session_target(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == "./" || trimmed == "/" {
        return String::new();
    }
    // Strip trailing line range or edit count hints like `:12-40` or ` (3 edits)`
    let cleaned = trimmed
        .split(" (")
        .next()
        .unwrap_or(trimmed)
        .trim();
    let without_range = if let Some(idx) = cleaned.rfind(':') {
        let after = &cleaned[idx + 1..];
        if !after.is_empty() && after.chars().all(|c| c.is_ascii_digit() || c == '-' || c == '+') {
            &cleaned[..idx]
        } else {
            cleaned
        }
    } else {
        cleaned
    };
    let norm = without_range.replace('\\', "/");
    let display = if norm.contains('/') && !norm.starts_with("http://") && !norm.starts_with("https://") {
        let parts: Vec<&str> = norm.split('/').filter(|p| !p.is_empty()).collect();
        if parts.len() >= 2 {
            let last2 = format!("{}/{}", parts[parts.len() - 2], parts[parts.len() - 1]);
            if last2.chars().count() <= 34 {
                last2
            } else {
                parts[parts.len() - 1].to_string()
            }
        } else if let Some(last) = parts.last() {
            (*last).to_string()
        } else {
            norm
        }
    } else {
        norm
    };
    let collapsed = display.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = collapsed.chars().count();
    if count > 34 {
        let mut s: String = collapsed.chars().take(33).collect();
        s.push('…');
        s
    } else {
        collapsed
    }
}

/// Tools whose target is a command line, not a file or a page.
fn targets_a_command(tool: &str) -> bool {
    matches!(tool, "execute_command" | "start_job")
}

/// What a session works on, as shown next to its tool: a command keeps its beginning (the program),
/// it is never cut like a path, which would leave the tail of its last argument.
fn shorten_tool_target(tool: &str, raw: &str) -> String {
    if !targets_a_command(tool) {
        return shorten_session_target(raw);
    }
    let line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= 34 {
        return line;
    }
    line.chars().take(33).chain(['…']).collect()
}

fn remember_target(s: &mut McpSession, tool: &str, target: &str) {
    s.last_target = target.chars().take(120).collect();
    if targets_a_command(tool) {
        return;
    }
    let short = shorten_session_target(target);
    if short.is_empty() {
        return;
    }
    s.recent_targets.retain(|x| x != &short);
    s.recent_targets.push_front(short);
    s.recent_targets.truncate(4);
}

/// Title of a session nobody named: its latest file or page. A command says nothing about the subject.
/// One agent as Studio shows it, with every session it was seen through.
struct VisibleSession<'a> {
    session: &'a McpSession,
    active: u64,
    calls: u64,
    errors: u64,
    title: String,
    last_action_at: Option<DateTime<Utc>>,
    ids: Vec<String>,
}

fn alone(s: &McpSession, active: u64) -> VisibleSession<'_> {
    VisibleSession {
        session: s,
        active,
        calls: s.calls,
        errors: s.errors,
        title: s.title.trim().to_string(),
        last_action_at: s.last_action_at,
        ids: vec![s.id.clone()],
    }
}

fn infer_session_focus(s: &McpSession) -> String {
    let from_last = if targets_a_command(&s.last_tool) { String::new() } else { shorten_session_target(&s.last_target) };
    if !from_last.is_empty() {
        return from_last;
    }
    for t in &s.recent_targets {
        let short = shorten_session_target(t);
        if !short.is_empty() {
            return short;
        }
    }
    String::new()
}

impl SessionHub {
    fn alloc_slot(&self, now: DateTime<Utc>) -> u32 {
        let mut used = HashSet::new();
        let active_ids: HashSet<&str> = self
            .active_calls
            .values()
            .filter(|c| !c.session_id.is_empty())
            .map(|c| c.session_id.as_str())
            .collect();
        for s in self.sessions.values() {
            let busy = active_ids.contains(s.id.as_str())
                || self.sse_senders.contains_key(&s.id)
                || (s.calls == 0 && (now - s.created_at).num_seconds() < 10);
            if busy && s.slot > 0 {
                used.insert(s.slot);
            }
        }
        let mut slot = 1;
        while used.contains(&slot) {
            slot += 1;
        }
        slot
    }

    pub fn touch_session(&mut self, session_id: &str, client: Option<&str>, proto: Option<&str>) {
        if session_id.is_empty() {
            return;
        }
        let now = Utc::now();
        if !self.sessions.contains_key(session_id) {
            let slot = self.alloc_slot(now);
            self.sessions.insert(
                session_id.to_string(),
                McpSession {
                    id: session_id.to_string(),
                    slot,
                    label: format!("S{slot}"),
                    client: String::new(),
                    title: String::new(),
                    protocol_version: DEFAULT_PROTOCOL_VERSION.to_string(),
                    created_at: now,
                    last_seen: now,
                    last_action_at: None,
                    calls: 0,
                    errors: 0,
                    last_tool: String::new(),
                    last_target: String::new(),
                    last_zone: "project".to_string(),
                    recent_targets: VecDeque::new(),
                    context_injected: false,
                },
            );
            if self.sessions.len() > 100 {
                let cutoff = now - chrono::Duration::hours(1);
                let live_sse: HashSet<String> = self.sse_senders.keys().cloned().collect();
                self.sessions
                    .retain(|k, v| v.last_seen >= cutoff || live_sse.contains(k));
            }
        }
        if let Some(s) = self.sessions.get_mut(session_id) {
            s.last_seen = now;
            if let Some(c) = client.filter(|x| !x.is_empty()) {
                s.client = c.to_string();
            }
            if let Some(p) = proto.filter(|x| !x.is_empty()) {
                s.protocol_version = p.to_string();
            }
        }
    }

    pub fn needs_context_injection(&self, session_id: &str) -> bool {
        if session_id.is_empty() {
            return false;
        }
        let Some(s) = self.sessions.get(session_id) else {
            return true;
        };
        if s.context_injected {
            return false;
        }
        if conversation::is_named_agent(session_id) {
            return true; // another chat of the same site was told nothing
        }
        let client_key = readable_client_name(&s.client);
        if let Some(prev) = self.last_context_injected_by_client.get(&client_key) {
            if prev.elapsed() < Duration::from_secs(900) {
                return false;
            }
        }
        true
    }

    /// Atomically checks and claims context injection for this session AND client so parallel calls
    /// (including stateless reconnects with distinct session IDs) cannot double-inject.
    /// Call `release_context_injection` if no context block was actually produced.
    pub fn claim_context_injection(&mut self, session_id: &str) -> bool {
        if !self.needs_context_injection(session_id) {
            return false;
        }
        self.touch_session(session_id, None, None);
        if let Some(s) = self.sessions.get_mut(session_id) {
            s.context_injected = true;
            let client_key = readable_client_name(&s.client);
            self.last_context_injected_by_client
                .insert(client_key, Instant::now());
        }
        true
    }

    pub fn release_context_injection(&mut self, session_id: &str) {
        if let Some(s) = self.sessions.get_mut(session_id) {
            s.context_injected = false;
            let client_key = readable_client_name(&s.client);
            self.last_context_injected_by_client.remove(&client_key);
        }
    }

    pub fn mark_context_injected(&mut self, session_id: &str) {
        if session_id.is_empty() {
            return;
        }
        self.touch_session(session_id, None, None);
        if let Some(s) = self.sessions.get_mut(session_id) {
            s.context_injected = true;
            let client_key = readable_client_name(&s.client);
            self.last_context_injected_by_client
                .insert(client_key, Instant::now());
        }
    }

    pub fn reset_context_injection_cache(&mut self) {
        self.last_context_injected_by_client.clear();
    }

    pub fn set_session_title(&mut self, session_id: &str, title: &str, agent: Option<&str>) -> bool {
        if session_id.is_empty() {
            return false;
        }
        let clean_title = sanitize_session_title(title);
        self.touch_session(session_id, agent, None);
        if let Some(s) = self.sessions.get_mut(session_id) {
            s.title = clean_title;
            return true;
        }
        false
    }

    pub fn set_session_title_if_empty(&mut self, session_id: &str, title: &str) {
        if session_id.is_empty() {
            return;
        }
        let clean = sanitize_session_title(title);
        if clean.is_empty() {
            return;
        }
        if let Some(s) = self.sessions.get_mut(session_id) {
            if s.title.is_empty() {
                s.title = clean;
            }
        }
    }

    fn prune_expired_attachments(&mut self) {
        let now = Utc::now();
        self.pending_attachments
            .retain(|a| (now - a.created_dt).num_seconds() <= 900);
    }

    pub fn enqueue_attachment(
        &mut self,
        kind: &str,
        path: &str,
        mime_type: &str,
        tool: &str,
        session_id: &str,
    ) -> Option<u64> {
        let norm_path = path.trim().replace('\\', "/").trim_start_matches('/').to_string();
        let norm_kind = if kind == "capture" { "capture" } else { "project" };
        if norm_path.is_empty() {
            return None;
        }
        self.prune_expired_attachments();
        let now = Utc::now();
        if let Some(existing) = self
            .pending_attachments
            .iter_mut()
            .find(|a| a.kind == norm_kind && a.path == norm_path)
        {
            existing.created_dt = now;
            existing.created_at = now.to_rfc3339();
            if !session_id.is_empty() {
                existing.session_id = session_id.to_string();
            }
            if !mime_type.is_empty() {
                existing.mime_type = mime_type.to_string();
            }
            existing.claimed_by = None;
            existing.claimed_until = None;
            return Some(existing.id);
        }
        self.attachment_seq = self.attachment_seq.saturating_add(1);
        let id = self.attachment_seq;
        self.pending_attachments.push_back(PendingAttachment {
            id,
            kind: norm_kind.to_string(),
            path: norm_path,
            mime_type: mime_type.to_string(),
            tool: tool.to_string(),
            session_id: session_id.to_string(),
            created_at: now.to_rfc3339(),
            created_dt: now,
            claimed_by: None,
            claimed_until: None,
        });
        while self.pending_attachments.len() > 16 {
            self.pending_attachments.pop_front();
        }
        Some(id)
    }

    #[cfg(test)]
    pub fn list_pending_attachments(&mut self) -> Vec<PendingAttachment> {
        self.prune_expired_attachments();
        self.pending_attachments.iter().cloned().collect()
    }

    pub fn list_existing_pending_attachments(
        &mut self,
        project_root: &std::path::Path,
        captures_root: &std::path::Path,
    ) -> Vec<PendingAttachment> {
        self.prune_expired_attachments();
        let now = Utc::now();
        self.pending_attachments.retain(|a| {
            let candidate = if a.kind == "capture" {
                captures_root.join(&a.path)
            } else {
                project_root.join(&a.path)
            };
            candidate.is_file()
        });
        self.pending_attachments
            .iter()
            .filter(|a| a.claimed_until.map(|u| u <= now).unwrap_or(true))
            .cloned()
            .collect()
    }

    /// Atomically claims pending attachments for a single browser tab (`claimer`) with a short lease
    /// so concurrent tabs / browsers can NEVER attach the same queued files twice.
    /// Enforces `session_id` isolation when both the caller and the attachment carry a session ID.
    pub fn claim_pending_attachments(
        &mut self,
        ids: &[u64],
        claimer: &str,
        session_id: &str,
        lease_secs: i64,
    ) -> Vec<PendingAttachment> {
        self.prune_expired_attachments();
        if ids.is_empty() {
            return Vec::new();
        }
        let now = Utc::now();
        let lease = chrono::Duration::seconds(lease_secs.clamp(10, 300));
        let claimer_clean = claimer.trim();
        let claimer_key = if claimer_clean.is_empty() {
            "anonymous"
        } else {
            claimer_clean
        };
        let sid_clean = session_id.trim();
        let id_set: HashSet<u64> = ids.iter().copied().collect();
        let mut claimed = Vec::new();
        for a in self.pending_attachments.iter_mut() {
            if !id_set.contains(&a.id) {
                continue;
            }
            if !sid_clean.is_empty() && !a.session_id.is_empty() && a.session_id != sid_clean {
                continue;
            }
            let active_other = a.claimed_until.is_some_and(|u| u > now)
                && a.claimed_by.as_deref() != Some(claimer_key);
            if active_other {
                continue;
            }
            a.claimed_by = Some(claimer_key.to_string());
            a.claimed_until = Some(now + lease);
            claimed.push(a.clone());
        }
        claimed
    }

    pub fn release_pending_attachments(&mut self, ids: &[u64], claimer: &str) -> usize {
        self.prune_expired_attachments();
        if ids.is_empty() {
            return 0;
        }
        let claimer_clean = claimer.trim();
        let id_set: HashSet<u64> = ids.iter().copied().collect();
        let mut released = 0usize;
        for a in self.pending_attachments.iter_mut() {
            if !id_set.contains(&a.id) {
                continue;
            }
            let owner_matches = claimer_clean.is_empty()
                || a.claimed_by.as_deref() == Some(claimer_clean);
            if owner_matches && a.claimed_by.is_some() {
                a.claimed_by = None;
                a.claimed_until = None;
                released += 1;
            }
        }
        released
    }

    pub fn ack_pending_attachments(&mut self, ids: &[u64], clear_all: bool) -> usize {
        self.prune_expired_attachments();
        if clear_all {
            let n = self.pending_attachments.len();
            self.pending_attachments.clear();
            return n;
        }
        if ids.is_empty() {
            return 0;
        }
        let id_set: HashSet<u64> = ids.iter().copied().collect();
        let before = self.pending_attachments.len();
        self.pending_attachments.retain(|a| !id_set.contains(&a.id));
        before.saturating_sub(self.pending_attachments.len())
    }

    fn visible_sessions_ranked(&self) -> Vec<VisibleSession<'_>> {
        let now = Utc::now();
        let mut active_by_session: HashMap<&str, u64> = HashMap::new();
        for c in self.active_calls.values() {
            if !c.session_id.is_empty() {
                *active_by_session.entry(c.session_id.as_str()).or_insert(0) += 1;
            }
        }
        let mut candidates: Vec<(&McpSession, u64, bool)> = Vec::new();
        for s in self.sessions.values() {
            let active = active_by_session.get(s.id.as_str()).copied().unwrap_or(0);
            if s.calls == 0 && active == 0 && s.title.is_empty() {
                continue;
            }
            let is_live = active > 0 || self.sse_senders.contains_key(&s.id);
            let max_stale_secs = if s.calls > 0 { 7200 } else { 1800 };
            if !is_live && (now - s.last_seen).num_seconds() > max_stale_secs {
                continue;
            }
            candidates.push((s, active, is_live));
        }
        // Sort live/active sessions first, then persistent SSE, then most recently seen.
        candidates.sort_by(|(a, act_a, live_a), (b, act_b, live_b)| {
            (*act_b > 0)
                .cmp(&(*act_a > 0))
                .then(live_b.cmp(live_a))
                .then(b.last_seen.cmp(&a.last_seen))
                .then(b.calls.cmp(&a.calls))
        });

        // Collapse stateless per-request sessions from the same client/discussion so
        // clients that re-initialize on every request (e.g. Gemini Web) don't spawn
        // duplicate agent cards in Studio, while preserving:
        //   - truly concurrent live sessions (active > 0 or open SSE stream),
        //   - distinct client apps (e.g. Claude Code vs Gemini),
        //   - distinct explicitly-titled discussions on the same client.
        let mut kept: Vec<VisibleSession> = Vec::new();
        for (s, active, _is_live) in candidates {
            let base = readable_client_name(&s.client).to_ascii_lowercase();
            let title_trim = s.title.trim();
            let title_key = title_trim.to_ascii_lowercase();

            // Only truly concurrent active sessions (currently executing a tool) bypass
            // deduplication; idle SSE streams from the same client/discussion collapse cleanly.
            if active > 0 {
                kept.push(alone(s, active));
                continue;
            }
            if conversation::is_named_agent(&s.id) {
                kept.push(alone(s, active)); // already one entry per conversation
                if kept.len() >= 12 {
                    break;
                }
                continue;
            }

            // 1. Same client and title, or 2. no title here and a single unnamed or titled entry of
            //    that client, or 3. a title for the only entry of that client, still without one.
            //    A client with a named agent, or with two titled ones, is several chats: an unnamed
            //    call then stays apart, because nothing says whose it is.
            let of_client = |k: &VisibleSession| readable_client_name(&k.session.client).to_ascii_lowercase() == base;
            let several = self.sessions.values().any(|o| {
                conversation::is_named_agent(&o.id) && readable_client_name(&o.client).to_ascii_lowercase() == base
            }) || kept.iter().filter(|k| of_client(k) && !k.title.is_empty()).count() > 1;
            let same = kept.iter().position(|k| {
                of_client(k) && !conversation::is_named_agent(&k.session.id) && k.title.to_ascii_lowercase() == title_key
            });
            let titled = kept.iter().any(|k| of_client(k) && !k.title.is_empty());
            let target = same.or_else(|| {
                if several || (titled && !title_key.is_empty()) {
                    return None;
                }
                kept.iter().position(|k| of_client(k))
            });
            if let Some(i) = target {
                let k = &mut kept[i];
                k.calls = k.calls.saturating_add(s.calls);
                k.errors = k.errors.saturating_add(s.errors);
                k.last_action_at = k.last_action_at.max(s.last_action_at);
                k.ids.push(s.id.clone());
                if k.title.is_empty() {
                    k.title = title_trim.to_string();
                }
                continue;
            }

            kept.push(alone(s, active));
            if kept.len() >= 12 {
                break;
            }
        }
        kept.truncate(12);
        kept
    }

    fn compute_session_labels(&self) -> HashMap<String, String> {
        let mut kept: Vec<&McpSession> = self
            .visible_sessions_ranked()
            .into_iter()
            .map(|k| k.session)
            .collect();
        kept.sort_by(|a, b| a.slot.cmp(&b.slot).then(a.created_at.cmp(&b.created_at)));

        let mut name_counts: HashMap<String, usize> = HashMap::new();
        for s in &kept {
            *name_counts.entry(readable_client_name(&s.client)).or_insert(0) += 1;
        }
        let mut seen_names: HashMap<String, usize> = HashMap::new();
        let mut out = HashMap::with_capacity(kept.len());
        for s in kept {
            let base = readable_client_name(&s.client);
            let total = *name_counts.get(&base).unwrap_or(&1);
            let idx = {
                let e = seen_names.entry(base.clone()).or_insert(0);
                *e += 1;
                *e
            };
            let label = if total > 1 {
                format!("{base} #{idx}")
            } else {
                base
            };
            out.insert(s.id.clone(), label);
        }
        out
    }

    /// "Gemini" when the title alone tells the agents apart, "Gemini #2" when two share it.
    fn name_before_title(&self, s: &McpSession, label: &str) -> String {
        let base = readable_client_name(&s.client);
        let twin = self
            .sessions
            .values()
            .any(|o| o.id != s.id && o.title.eq_ignore_ascii_case(&s.title) && readable_client_name(&o.client) == base);
        if twin { label.to_string() } else { base }
    }

    /// Returns `(client_name, conversation_title)` for `session_id` (empty strings if unknown).
    pub fn session_client_and_title(&self, session_id: &str) -> (String, String) {
        if session_id.is_empty() {
            return (String::new(), String::new());
        }
        match self.sessions.get(session_id) {
            Some(s) => (s.client.clone(), s.title.clone()),
            None => (String::new(), String::new()),
        }
    }

    /// How the agent of a session is told its own name: with its conversation once it has a title.
    pub fn own_name(&self, session_id: &str) -> Option<String> {
        let (label, title, _) = self.session_display_info(session_id)?;
        Some(if title.is_empty() { label } else { format!("{label}, conversation \"{title}\"") })
    }

    /// Returns `(agent_label, conversation_title, combined_display_name)` for a session.
    pub fn session_display_info(&self, session_id: &str) -> Option<(String, String, String)> {
        if session_id.is_empty() {
            return None;
        }
        let s = self.sessions.get(session_id)?;
        let labels = self.compute_session_labels();
        let label = labels
            .get(session_id)
            .cloned()
            .unwrap_or_else(|| readable_client_name(&s.client));
        let title = s.title.clone();
        let auto_focus = if title.is_empty() {
            infer_session_focus(s)
        } else {
            String::new()
        };
        let display = if !title.is_empty() {
            format!("{} · {title}", self.name_before_title(s, &label))
        } else if !auto_focus.is_empty() {
            format!("{label} · {auto_focus}")
        } else {
            label.clone()
        };
        Some((label, title, display))
    }

    pub fn list_sessions(&self) -> Vec<Value> {
        let now = Utc::now();
        let labels = self.compute_session_labels();
        let mut active_call_info: HashMap<&str, (&str, &str)> = HashMap::new();
        for c in self.active_calls.values() {
            if !c.session_id.is_empty() {
                let entry = active_call_info.entry(c.session_id.as_str()).or_insert((c.tool.as_str(), c.cible.as_str()));
                // Prefer non-batch child call details over the outer batch wrapper
                if !c.is_batch && matches!(entry.0, "batch" | "batch_read") {
                    *entry = (c.tool.as_str(), c.cible.as_str());
                }
            }
        }
        self.visible_sessions_ranked()
            .into_iter()
            .map(|k| {
                let VisibleSession { session: s, active, calls: total_calls, errors: total_errors, title: effective_title, last_action_at: merged_last_action, ids } = k;
                let label = labels
                    .get(&s.id)
                    .cloned()
                    .unwrap_or_else(|| readable_client_name(&s.client));
                let auto_focus = if effective_title.is_empty() {
                    infer_session_focus(s)
                } else {
                    String::new()
                };
                let display_name = if !effective_title.is_empty() {
                    format!("{} · {effective_title}", self.name_before_title(s, &label))
                } else if !auto_focus.is_empty() {
                    format!("{label} · {auto_focus}")
                } else {
                    label.clone()
                };
                let (active_tool, active_target) = active_call_info
                    .get(s.id.as_str())
                    .copied()
                    .unwrap_or(("", ""));
                let ref_ts = merged_last_action.unwrap_or(s.last_seen);
                let idle_sec = if active > 0 {
                    0
                } else {
                    (now - ref_ts).num_seconds().max(0)
                };
                let recent_targets: Vec<String> = s
                    .recent_targets
                    .iter()
                    .take(3)
                    .cloned()
                    .collect();
                let tab_id = crate::web_agent_sessions::tab_of_agent(&effective_title);
                json!({
                    "id": s.id,
                    "ids": ids,
                    "tabId": tab_id,
                    "slot": s.slot,
                    "label": label,
                    "title": effective_title,
                    "autoFocus": auto_focus,
                    "displayName": display_name,
                    "client": s.client,
                    "calls": total_calls,
                    "errors": total_errors,
                    "active": active,
                    "activeTool": active_tool,
                    "activeTarget": shorten_tool_target(active_tool, active_target),
                    "idleSec": idle_sec,
                    "lastTool": s.last_tool,
                    "lastTarget": shorten_tool_target(&s.last_tool, &s.last_target),
                    "recentTargets": recent_targets,
                    "lastZone": s.last_zone,
                    "createdAt": s.created_at.to_rfc3339(),
                    "lastSeen": s.last_seen.to_rfc3339(),
                    "lastActionAt": merged_last_action.map(|t| t.to_rfc3339()),
                })
            })
            .collect()
    }

    /// Summarizes peer AI sessions recently active on this project (excluding `current_session_id`),
    /// so parallel agents know when another session is editing the same repo and can self-isolate.
    pub fn peer_sessions_summary(&self, current_session_id: &str) -> Vec<String> {
        let cur_meta = self.sessions.get(current_session_id);
        let cur_client = cur_meta
            .map(|s| readable_client_name(&s.client).to_ascii_lowercase())
            .unwrap_or_default();
        let cur_title = cur_meta
            .map(|s| s.title.trim().to_ascii_lowercase())
            .unwrap_or_default();
        let mut out = Vec::new();
        for s in self.list_sessions() {
            let sid = s["id"].as_str().unwrap_or("");
            if sid.is_empty() || sid == current_session_id {
                continue;
            }
            let active = s["active"].as_u64().unwrap_or(0);
            let idle = s["idleSec"].as_u64().unwrap_or(u64::MAX);
            if active == 0 && idle > 600 {
                continue;
            }
            let peer_client = readable_client_name(s["client"].as_str().unwrap_or("")).to_ascii_lowercase();
            let peer_title = s["title"].as_str().unwrap_or("").trim().to_ascii_lowercase();
            if !cur_title.is_empty() && peer_client == cur_client && peer_title == cur_title {
                continue;
            }
            let disp = s["displayName"].as_str().unwrap_or("Agent");
            let state = if active > 0 {
                let tool = s["activeTool"].as_str().unwrap_or("working");
                let tgt = s["activeTarget"].as_str().unwrap_or("");
                if tgt.is_empty() {
                    format!("active: {tool}")
                } else {
                    format!("active: {tool} {tgt}")
                }
            } else {
                format!("idle {idle}s")
            };
            let recent: Vec<&str> = s["recentTargets"]
                .as_array()
                .map(|arr| arr.iter().filter_map(|v| v.as_str()).take(3).collect())
                .unwrap_or_default();
            if recent.is_empty() {
                out.push(format!("- {disp} ({state})"));
            } else {
                out.push(format!("- {disp} ({state}; recent: {})", recent.join(", ")));
            }
        }
        out
    }

    pub fn set_session_activity(&mut self, session_id: &str, tool: &str, target: &str, zone: &str) {
        if session_id.is_empty() {
            return;
        }
        if let Some(s) = self.sessions.get_mut(session_id) {
            if tool != "set_session_title" {
                s.last_action_at = Some(Utc::now());
            }
            if !tool.is_empty() {
                s.last_tool = tool.to_string();
            }
            if !target.is_empty() {
                remember_target(s, tool, target);
            }
            if !zone.is_empty() {
                s.last_zone = zone.to_string();
            }
        }
    }

    pub fn start_active_call(&mut self, tool: &str, cible: &str, session_id: &str) -> u64 {
        self.active_seq += 1;
        let id = self.active_seq;
        let is_batch = matches!(tool, "batch" | "batch_read");
        if !session_id.is_empty() && tool != "set_session_title" {
            if let Some(s) = self.sessions.get_mut(session_id) {
                s.last_action_at = Some(Utc::now());
            }
        }
        self.active_calls.insert(
            id,
            ActiveCall {
                id,
                tool: tool.to_string(),
                cible: cible.to_string(),
                debut: Utc::now().to_rfc3339(),
                is_batch,
                session_id: session_id.to_string(),
            },
        );
        id
    }

    pub fn finish_call(
        &mut self,
        active_id: u64,
        tool: &str,
        ok: bool,
        ms: u64,
        cible: String,
        session_id: &str,
    ) {
        self.active_calls.remove(&active_id);
        let now_iso = Utc::now().to_rfc3339();
        self.last_call_at = Some(now_iso.clone());
        self.total_calls += 1;
        if !ok {
            self.total_errors += 1;
        }
        if !session_id.is_empty() {
            self.touch_session(session_id, None, None);
            if let Some(s) = self.sessions.get_mut(session_id) {
                s.calls += 1;
                if tool != "set_session_title" {
                    s.last_action_at = Some(Utc::now());
                }
                if !ok {
                    s.errors += 1;
                }
                if !matches!(tool, "batch" | "batch_read" | "set_session_title") {
                    if !tool.is_empty() {
                        s.last_tool = tool.to_string();
                    }
                    if !cible.is_empty() {
                        remember_target(s, tool, &cible);
                    }
                }
            }
        }
        self.call_seq += 1;
        let is_batch = matches!(tool, "batch" | "batch_read");
        self.recent_calls.push_front(CallRecord {
            id: self.call_seq,
            ts: now_iso,
            tool: tool.to_string(),
            ok,
            ms,
            cible,
            is_batch,
            session_id: session_id.to_string(),
        });
        while self.recent_calls.len() > 100 {
            self.recent_calls.pop_back();
        }
    }
}

pub fn is_browser_mcp_server(name: &str, cfg: &crate::config::ExternalMcpServerConfig) -> bool {
    if !cfg.enabled || cfg.policy.trim().eq_ignore_ascii_case("deny") {
        return false;
    }
    let matches_browser_token = |s: &str| {
        let low = s.to_ascii_lowercase();
        low.contains("playwright")
            || low.contains("chrome-devtools")
            || low.contains("puppeteer")
            || low.contains("browser")
            || low.contains("selenium")
            || low.contains("webdriver")
            || low.contains("chromedriver")
            || low.contains("cua-driver")
    };
    matches_browser_token(name)
        || matches_browser_token(&cfg.command)
        || cfg.args.iter().any(|a| matches_browser_token(a))
}

pub fn enabled_browser_mcp_servers(
    ext_servers: &HashMap<String, crate::config::ExternalMcpServerConfig>,
) -> Vec<String> {
    let mut names: Vec<String> = ext_servers
        .iter()
        .filter(|(name, cfg)| is_browser_mcp_server(name, cfg))
        .map(|(name, _)| name.clone())
        .collect();
    names.sort();
    names
}

/// Returns explicit multi-agent invocation guidance ONLY when the session actually has rights
/// to interact with browsers (`!read_only`: built-in `web_agent_sessions` + any enabled non-denied
/// external browser MCP servers). Returns `None` in read-only mode where browser interaction is blocked.
pub fn browser_agent_invocation_guidance(
    read_only: bool,
    ext_servers: &HashMap<String, crate::config::ExternalMcpServerConfig>,
) -> Option<String> {
    if read_only {
        return None;
    }
    let browser_mcps = enabled_browser_mcp_servers(ext_servers);
    let base = "Browser-based multi-agent invocation (browser rights active): you can invoke and coordinate other AI agents in parallel to offload subtasks, independent reviews, or parallel research using web_agent_sessions (NEVER launch a separate browser for sibling AI chats). Workflow: (1) call web_agent_sessions(action=\"detect_surface\"): `you` says who you are, your tab, browser & profile (recommendedParentTargetId), (2) call action=\"spawn\" passing parent_target_id, role, a CONCISE self-contained prompt (prefer file paths or bundle_paths over pasting large code; recommended <= 6000 chars, hard max 16000 chars — spawn automatically informs the worker of Auto-Continue or 1-shot DeepThink mode), AND calibrated autonomy settings: one_shot=true + bundle_paths=[...] for 1-turn DeepSeek/Qwen DeepThink Brain consultations (zero automated replies; action=\"read\" returns BOTH lastThought reasoning trace and lastReply), effort (\"low\"/\"medium\" for quick reads/summaries, \"high\"/\"max\"/\"xhigh\" for complex code/debug/audits), auto_continue (true for multi-turn tasks, false for 1-turn queries), max_turns (estimated turn budget, e.g. 4-8 for focused tool review, 12-25 for coding+tests, 0=unlimited), auto_allow=true, and prompt_preset (\"dev\" for code/tests, \"general\" otherwise) — opens a background tab, beside you for an agent like you, in the profile set by the user for any other site (up to 3 concurrent workers) and verifies submission (`promptSubmitted: true`), (3) continue your own work or wait via [REBOUND_WAIT:30s], (4) poll action=\"status\" (checks live `workerState`, `thoughtChars` and `autoContinue` turns/status) and adjust with action=\"configure\" if needed, (5) collect replies + `lastThought` with action=\"read\" and clean up with action=\"close\". STRICT TARGETING: ALWAYS pass exact target_id on web_agent_sessions(configure/send/status/read/close), ALWAYS call browser_upload(action=\"list_tabs\") first and pass target_id (plus browser/browser_context_id when helpful) before uploading files, and ALWAYS pass exact hwnd from virtual_mouse(action=\"list_windows\") — never rely on bare URL/title matching when multiple browsers or tabs on the same site (e.g. 2 AI Studio tabs) are open. SINGLE-OWNER CDP: never open direct DevToolsActivePort WebSockets from scripts (triggers Chrome approval modal); use web_agent_sessions, browser_upload, or `rebound-mcp cdp`. If delegated workers will edit files in the same Git repo, instruct each worker to call manage_worktree(action=\"enter\", name=\"<task>\") first";
    if browser_mcps.is_empty() {
        Some(format!("{base}."))
    } else {
        Some(format!(
            "{base}. External browser MCPs via ext_call ({}) are for general web browsing/testing only — do not use them to spawn sibling AI chats because they open an isolated browser profile.",
            browser_mcps.join(", ")
        ))
    }
}

/// First thing an agent is told. An agent that does not know its own name takes the rules of another tool.
fn who_you_are(project_root: &Path, client: &str) -> String {
    let project = project_root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name = readable_client_name(client);
    let you = if name == "Agent" { "an agent".into() } else { format!("{name}, an agent") };
    format!("You are {you} connected through rebound-mcp to the project \"{project}\". Other agents may work on it at the same time (get_current_project lists them).")
}

pub fn server_instructions(
    project_root: &Path,
    read_only_folders: &HashMap<String, std::path::PathBuf>,
    budget_ms: u64,
    read_only: bool,
    client: &str,
) -> String {
    let budget_sec = (budget_ms as f64 / 1000.0).round() as u64;
    let ext_servers = crate::config::current_mcp_servers_for_project(project_root);
    let mut lines = vec![
        who_you_are(project_root, client),
        "Before any task, read AGENTS.md at the root of the shared folder if it exists, then the files it points to.".to_string(),
        "At the start of a conversation (or when switching topic), call set_session_title(title) with the short conversation/chat title (include it in your first batch_read, zero confirmation prompt) so rebound-mcp alerts clearly identify which project, agent, and discussion is active or blocked.".to_string(),
        "Your tool calls per response are limited: ALWAYS use batch_read for multiple read-only calls (up to 50 in parallel, zero confirmation prompts), read_files for multiple files, and search_files / find_files instead of opening files one by one.".to_string(),
        "NEVER use batch for pure reads (use batch_read instead). For writes, ALWAYS group multiple file creations with write_files, multiple edits in one file with edit_file edits[], or mixed write sequences into a single batch so the user gets at most ONE confirmation prompt per turn.".to_string(),
        format!("Every reply returns in under {budget_sec} s: an oversized batch stops and lists the calls NOT run (resend them); a longer command continues as a background job (job_status)."),
        "If a call timed out on your side, it may still have executed: check with get_recent_calls, list_changes (files), git_status, or list_jobs before retrying, and pass idempotency_key on writes/patches/tasks/ext_call for safe retries.".to_string(),
        "For multi-file edits use apply_patch (atomic unified diff, one undo entry); for long tasks track steps with plan_manage.".to_string(),
        "When executing multi-step tasks or auto-continued web sessions: update plan_manage as each step completes; if you hit a per-turn tool-call limit before finishing, output a concise checkpoint of what is done and what remains WITHOUT [REBOUND_DONE] or [REBOUND_ASK] (Rebound Auto-Continue will resume you automatically); end with [REBOUND_WAIT:30s] (or another duration) if waiting for an async/external process to finish before re-checking; and end your final response with [REBOUND_DONE] ONLY once every step is complete, or [REBOUND_ASK] when blocked on a human choice, credentials, or owner-only action.".to_string(),
    ];
    if let Some(guidance) = browser_agent_invocation_guidance(read_only, &ext_servers) {
        lines.push(crate::web_agent_sessions::where_tabs_open());
        lines.push(guidance);
    }
    lines.extend([
        "Git repository in a subfolder: use the repo parameter on git tools (get_current_project lists repositories in the folder).".to_string(),
        "Parallel sessions on the same Git repo: NEVER stop or ask the user for arbitration when a peer session is active — call manage_worktree(action=\"enter\", name=\"<short-task-name>\") immediately to isolate your edits and commits in your own Git worktree (reattachable across reconnects by the same name).".to_string(),
        "Every write, move, or deletion is recorded: list_changes lists them, undo_change reverts them (tell the user after an error).".to_string(),
        "Paths outside this folder are inaccessible, except read-only lent folders read via @name/path (list_directory on \"@\" lists them).".to_string(),
    ]);

    if !read_only_folders.is_empty() {
        let mut names: Vec<String> = read_only_folders.keys().map(|k| format!("@{k}")).collect();
        names.sort();
        lines.push(format!("Read-only folders: {}.", names.join(", ")));
    }
    lines.push("Slash commands (/name) in user messages refer to skills: ALWAYS call use_skill(name) first (strip the leading '/') to load and follow the skill's instructions before acting. Call list_skills to discover available skills.".to_string());
    let project_skills: Vec<String> = crate::skills::discover_skills(project_root, read_only_folders)
        .into_iter()
        .filter(|s| s.source == "project")
        .map(|s| format!("/{}", s.name))
        .collect();
    if !project_skills.is_empty() {
        lines.push(format!("Project skills: {}.", project_skills.join(", ")));
    }

    let cfg = crate::config::effective_config_for_project(project_root);
    let drive = std::env::var("EASY_MCP_DRIVE")
        .ok()
        .or_else(|| {
            cfg.get("driveGemini")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| "IA-Projets".to_string());
    let drive = drive.trim();
    if !drive.is_empty() {
        let base = project_root
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("project");
        lines.push(format!(
            "Google Drive: keep the folder \"{drive}/{base}\" up to date at the root of this account's Drive using your Drive access."
        ));
    }

    let registry = std::env::var("EASY_MCP_REGISTRE")
        .ok()
        .or_else(|| {
            cfg.get("registre")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_default();
    if !registry.trim().is_empty() {
        if let Ok(raw) = fs::read_to_string(registry.trim()) {
            if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                if let Some(arr) = val.get("outils").and_then(|v| v.as_array()) {
                    lines.push(String::new());
                    lines.push("Author's tools and notebooks (use them when applicable):".to_string());
                    for o in arr {
                        let is_carnet = o.get("type").and_then(|v| v.as_str()) == Some("carnet");
                        let has_mots = o
                            .get("mots")
                            .and_then(|v| v.as_str())
                            .is_some_and(|s| !s.is_empty());
                        let has_projets = o
                            .get("projets")
                            .and_then(|v| v.as_array())
                            .is_some_and(|a| !a.is_empty());
                        if !(is_carnet || has_mots || has_projets) {
                            continue;
                        }
                        let nom = o.get("nom").and_then(|v| v.as_str()).unwrap_or("");
                        let sert = o.get("sert_a").and_then(|v| v.as_str()).unwrap_or("");
                        let quand = o.get("quand").and_then(|v| v.as_str()).unwrap_or("");
                        let appel = o.get("appel").and_then(|v| v.as_str()).unwrap_or("");
                        if !nom.is_empty() {
                            lines.push(format!("- {nom}: {sert}. When: {quand}. Call: {appel}."));
                        }
                    }
                }
            }
        }
    }

    let rules = crate::config::current_rules_for_project(project_root);
    let hooks_summary = crate::hooks::summarize_discovered_hooks(project_root, &rules);
    if !hooks_summary.is_empty() {
        lines.push(format!("Active harness hooks (auto-discovered + configured): {hooks_summary}."));
    }
    let enabled_ext: Vec<String> = ext_servers
        .iter()
        .filter(|(_, c)| c.enabled)
        .map(|(k, _)| k.clone())
        .collect();
    let has_enabled_ext = !enabled_ext.is_empty();
    if rules.protect_user_keyboard {
        lines.push(
            "Independent virtual keyboard (protectUserKeyboard=ON): NEVER type through the user's physical keyboard or change their key state (no keybd_event, SendInput, SendKeys, pyautogui write/press/hotkey, xdotool type/key, cua-driver delivery_mode='foreground'). Type and send shortcuts with virtual_mouse: type_text for text, press_key / hotkey for one key, a chord (ctrl+a, ctrl+shift+t) or a sequence (keys=[...]) into a background window; each chord is resolved to the app's menu command or a standard text-field message, and a chord with no background route fails explicitly (nothing sent) -- then use UI Automation (click element_name) or, for Chromium pages, a CDP browser tool."
                .to_string(),
        );
    }
    if rules.protect_user_mouse {
        lines.push(
            "Independent virtual mouse (protectUserMouse=ON): NEVER move/click the user's physical mouse or steal active focus (no SendInput, SetCursorPos, foreground/desktop escalation, bring_to_front, or pyautogui). Always use the built-in virtual_mouse tool (independent colored overlay cursor + background UIA/PostMessage/PrintWindow), browser_upload (background CDP file upload to open Chromium tabs such as Colab/Drive without opening OS file dialogs), cua-driver strictly with delivery_mode='background' + element_token or browser_click (CDP), playwright/chrome-devtools for web pages, or anode for an isolated Windows child session."
                .to_string(),
        );
    }
    if has_enabled_ext {
        let mut sorted = enabled_ext;
        sorted.sort();
        lines.push(format!(
            "External MCP servers available via ext_search / ext_call: {}.",
            sorted.join(", ")
        ));
    }
    let discovered_ext: Vec<String> = crate::mcp_hub::discover_machine_mcp_servers(
        Some(project_root),
        &rules.mcp_config_files,
        rules.auto_discover_mcp,
    )
    .into_iter()
    .filter(|d| !ext_servers.contains_key(&d.name))
    .map(|d| format!("{} ({})", d.name, d.harness))
    .collect();
    if !discovered_ext.is_empty() {
        lines.push(format!(
            "Discovered machine MCP servers (require user approval via ext_search/request_access): {}.",
            discovered_ext.join(", ")
        ));
    }
    if (has_enabled_ext || !discovered_ext.is_empty())
        && !crate::platform::has_interactive_desktop()
    {
        lines.push(
            "Warning: rebound-mcp is running without an interactive desktop session (e.g. Windows Session 0 or headless Linux); GUI/browser automation windows may not be visible."
                .to_string(),
        );
    }

    if !rules.instructions_file.is_empty() {
        let expanded = crate::config::expand_env_vars(&rules.instructions_file);
        let p = Path::new(&expanded);
        let resolved = if p.is_absolute() {
            p.to_path_buf()
        } else {
            let in_proj = project_root.join(p);
            if in_proj.is_file() {
                in_proj
            } else {
                p.to_path_buf()
            }
        };
        if let Ok(txt) = fs::read_to_string(&resolved) {
            let trimmed = txt.trim();
            if !trimmed.is_empty() {
                lines.push(String::new());
                lines.push(trimmed.to_string());
            }
        }
    }
    if !rules.extra_instructions.is_empty() {
        lines.push(String::new());
        lines.push(rules.extra_instructions.clone());
    }

    lines.join("\n")
}

/// RAII guard ensuring an active call is always removed from `SessionHub::active_calls`
/// even if the HTTP request future is cancelled/dropped mid-execution (client disconnect/timeout).
struct ActiveCallGuard {
    hub: Arc<Mutex<SessionHub>>,
    active_id: u64,
    finished: bool,
}

impl ActiveCallGuard {
    fn new(hub: &Arc<Mutex<SessionHub>>, tool: &str, cible: &str, session_id: &str) -> Self {
        let active_id = hub.lock().unwrap().start_active_call(tool, cible, session_id);
        Self {
            hub: Arc::clone(hub),
            active_id,
            finished: false,
        }
    }

    fn finish(
        mut self,
        tool: &str,
        ok: bool,
        ms: u64,
        cible: String,
        session_id: &str,
    ) {
        self.finished = true;
        if let Ok(mut g) = self.hub.lock() {
            g.finish_call(self.active_id, tool, ok, ms, cible, session_id);
        }
    }
}

impl Drop for ActiveCallGuard {
    fn drop(&mut self) {
        if !self.finished {
            if let Ok(mut g) = self.hub.lock() {
                g.active_calls.remove(&self.active_id);
            }
        }
    }
}

pub async fn handle_rpc(
    msg: Value,
    session_id: &str,
    hub: &Arc<Mutex<SessionHub>>,
    tool_ctx: &ToolContext,
    public_url: &str,
    write_activity_fn: impl Fn(),
) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

    let reply = |result: Value| Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    let fail = |code: i64, message: String| {
        Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }))
    };

    match method {
        "initialize" => {
            let ver = params
                .get("protocolVersion")
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or(DEFAULT_PROTOCOL_VERSION);
            let client = params
                .pointer("/clientInfo/name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if !session_id.is_empty() {
                hub.lock().unwrap().touch_session(session_id, Some(client), Some(ver));
                crate::hooks::register_session_client(session_id, client);
            }
            let root = tool_ctx.project_root.read().unwrap().clone();
            let icons = crate::icon::mcp_server_icons(&root, public_url);
            let mut server_info = json!({ "name": "rebound-mcp", "version": APP_VERSION });
            if !icons.is_empty() {
                server_info["icons"] = Value::Array(icons);
            }
            let read_only = *tool_ctx.read_only.read().unwrap();
            reply(json!({
                "protocolVersion": ver,
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": { "subscribe": false, "listChanged": false },
                    "prompts": { "listChanged": false },
                    "logging": {}
                },
                "serverInfo": server_info,
                "instructions": server_instructions(&root, &tool_ctx.current_read_only_folders(), tool_ctx.current_budget_ms(), read_only, client)
            }))
        }
        "notifications/initialized"
        | "notifications/cancelled"
        | "notifications/roots/list_changed" => None,
        "ping" | "logging/setLevel" => reply(json!({})),
        "resources/list" => reply(json!({
            "resources": [
                {
                    "uri": "rebound://project/overview",
                    "name": "Project Overview",
                    "description": "Active project path, git repositories, declared tasks, and external MCP servers.",
                    "mimeType": "text/plain"
                },
                {
                    "uri": "rebound://session/plan",
                    "name": "Session Plan",
                    "description": "Current structured task plan managed via plan_manage.",
                    "mimeType": "text/markdown"
                },
                {
                    "uri": "rebound://session/recent-calls",
                    "name": "Recent Tool Calls",
                    "description": "Latest tool calls handled by this server.",
                    "mimeType": "application/json"
                },
                {
                    "uri": "rebound://session/changes",
                    "name": "Recent File Changes",
                    "description": "Latest undoable file changes recorded for this project.",
                    "mimeType": "text/plain"
                },
                {
                    "uri": "rebound://jobs/list",
                    "name": "Background Jobs",
                    "description": "Running and completed background shell/task jobs.",
                    "mimeType": "application/json"
                }
            ]
        })),
        "resources/read" => {
            let uri = params.get("uri").and_then(|v| v.as_str()).unwrap_or("").trim();
            let root = tool_ctx.project_root.read().unwrap().clone();
            match uri {
                "rebound://project/overview" => {
                    let rules = crate::config::current_rules_for_project(&root);
                    let ext = crate::config::current_mcp_servers_for_project(&root);
                    let lsp_srvs = crate::config::current_lsp_servers_for_project(&root);
                    let tasks: Vec<&str> = rules.tasks.iter().map(|t| t.name.as_str()).collect();
                    let mut srvs: Vec<&str> = ext
                        .iter()
                        .filter(|(_, c)| c.enabled)
                        .map(|(k, _)| k.as_str())
                        .collect();
                    srvs.sort();
                    let mut lsps: Vec<&str> = lsp_srvs
                        .iter()
                        .filter(|(_, c)| c.enabled)
                        .map(|(k, _)| k.as_str())
                        .collect();
                    lsps.sort();
                    let wt_info = {
                        let wt = tool_ctx.worktrees.lock().unwrap();
                        if wt.enabled {
                            format!("enabled ({} active)", wt.list_info(&root).len())
                        } else {
                            "disabled".to_string()
                        }
                    };
                    let sb_summary = tool_ctx
                        .sandbox
                        .as_ref()
                        .map(|s| s.summary())
                        .unwrap_or_else(|| "none".to_string());
                    let text = format!(
                        "Project: {}\nSandbox: {}\nWorktree isolation: {}\nDeclared tasks: {}\nExternal MCP servers: {}\nConfigured LSP servers: {}",
                        crate::config::display_path(&root),
                        sb_summary,
                        wt_info,
                        if tasks.is_empty() { "none".to_string() } else { tasks.join(", ") },
                        if srvs.is_empty() { "none".to_string() } else { srvs.join(", ") },
                        if lsps.is_empty() { "auto".to_string() } else { lsps.join(", ") },
                    );
                    reply(json!({ "contents": [{ "uri": uri, "mimeType": "text/plain", "text": text }] }))
                }
                "rebound://session/plan" => {
                    let text = match tool_ctx.plans.lock().unwrap().get("default") {
                        Some(p) => crate::harness::PlanStore::format_plan(&p),
                        None => "No active plan.".to_string(),
                    };
                    reply(json!({ "contents": [{ "uri": uri, "mimeType": "text/markdown", "text": text }] }))
                }
                "rebound://session/recent-calls" => {
                    let calls: Vec<_> = hub.lock().unwrap().recent_calls.iter().take(30).cloned().collect();
                    let text = serde_json::to_string_pretty(&calls).unwrap_or_else(|_| "[]".to_string());
                    reply(json!({ "contents": [{ "uri": uri, "mimeType": "application/json", "text": text }] }))
                }
                "rebound://session/changes" => {
                    let text = match crate::history::load_changes(&root) {
                        Ok(list) if !list.is_empty() => list
                            .iter()
                            .rev()
                            .take(30)
                            .map(|c| format!("#{} {} - {} ({})", c.id, c.ts, c.summary, c.tool))
                            .collect::<Vec<_>>()
                            .join("\n"),
                        _ => "No recorded changes yet.".to_string(),
                    };
                    reply(json!({ "contents": [{ "uri": uri, "mimeType": "text/plain", "text": text }] }))
                }
                "rebound://jobs/list" => {
                    let snaps = tool_ctx.jobs.lock().unwrap().list_snapshots();
                    let text = serde_json::to_string_pretty(&snaps).unwrap_or_else(|_| "[]".to_string());
                    reply(json!({ "contents": [{ "uri": uri, "mimeType": "application/json", "text": text }] }))
                }
                _ => fail(-32602, format!("Unknown resource URI: {uri}")),
            }
        }
        "resources/templates/list" => reply(json!({ "resourceTemplates": [] })),
        "prompts/list" => {
            let root = tool_ctx.project_root.read().unwrap().clone();
            let skills = crate::skills::discover_skills(&root, &tool_ctx.current_read_only_folders());
            let prompts: Vec<Value> = skills
                .into_iter()
                .map(|s| {
                    json!({
                        "name": s.name,
                        "description": s.description,
                        "arguments": [{ "name": "args", "description": "Optional arguments for the skill", "required": false }]
                    })
                })
                .collect();
            reply(json!({ "prompts": prompts }))
        }
        "prompts/get" => {
            let pname = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let pargs = params
                .pointer("/arguments/args")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let root = tool_ctx.project_root.read().unwrap().clone();
            let skills = crate::skills::discover_skills(&root, &tool_ctx.current_read_only_folders());
            match crate::skills::resolve_skill(&skills, pname)
                .and_then(|s| crate::skills::load_skill_text(s, pargs).map(|t| (s.name.clone(), s.description.clone(), t)))
            {
                Ok((sname, desc, text)) => {
                    crate::hooks::record_transcript_tool_use(
                        session_id,
                        "Skill",
                        &json!({ "skill": sname }),
                    );
                    reply(json!({
                        "description": desc,
                        "messages": [{ "role": "user", "content": { "type": "text", "text": text } }]
                    }))
                }
                Err(e) => fail(-32602, e.to_string()),
            }
        }
        "tools/list" => {
            let sj = *tool_ctx.skip_jail.read().unwrap();
            let apn = *tool_ctx.allow_private_network.read().unwrap();
            let tm = tool_ctx.active_trust_mode();
            reply(json!({ "tools": tool_definitions(sj, tool_ctx.sandbox.is_some(), apn, &tm) }))
        }
        "tools/call" => {
            let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let mut tool_args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let conversation = conversation::take_conversation(&mut tool_args);
            let (agent, client) = {
                let mut hub = hub.lock().unwrap();
                (hub.agent_of_call(session_id, &conversation), hub.session_client_and_title(session_id).0)
            };
            if agent != session_id {
                crate::hooks::register_session_client(&agent, &client);
            }
            let session_id = agent.as_str();
            let cible = extract_target(tool_name, &tool_args);
            let active_guard = ActiveCallGuard::new(hub, tool_name, &cible, session_id);
            let t0 = Instant::now();
            let deadline = t0 + Duration::from_millis(tool_ctx.current_budget_ms());
            let mut res = execute_tool_rich(tool_ctx, tool_name, tool_args, deadline, session_id).await;
            let ms = t0.elapsed().as_millis() as u64;
            let ok = res.is_ok();
            active_guard.finish(tool_name, ok, ms, cible, session_id);
            write_activity_fn();

            let is_structured_json_tool = matches!(
                tool_name,
                "request_access" | "check_access_request" | "list_tasks"
            );
            let output_looks_json = res.as_ref().ok().is_some_and(|o| {
                let t = o.text.trim_start();
                t.starts_with('{') || t.starts_with('[')
            });
            let should_try_ctx = !is_structured_json_tool
                && !output_looks_json
                && hub.lock().unwrap().claim_context_injection(session_id);
            let mut ctx_suffix: Option<String> = None;
            if should_try_ctx {
                let root = tool_ctx.project_root.read().unwrap().clone();
                let rules = crate::config::current_rules_for_project(&root);
                if rules.auto_inject_project_context {
                    let ro = tool_ctx.current_read_only_folders();
                    let read_only = *tool_ctx.read_only.read().unwrap();
                    let ext_servers = crate::config::current_mcp_servers_for_project(&root);
                    let (client, _) = hub.lock().unwrap().session_client_and_title(session_id);
                    let mut about = vec![who_you_are(&root, &client)];
                    if let Some(guidance) = browser_agent_invocation_guidance(read_only, &ext_servers) {
                        about.extend([crate::web_agent_sessions::where_tabs_open(), guidance]);
                    }
                    if let Some(block) = crate::hooks::build_session_context_block(
                        &root,
                        &ro,
                        &rules,
                        session_id,
                        deadline,
                        Some(&about.join("\n")),
                    )
                    .await
                    {
                        hub.lock().unwrap().mark_context_injected(session_id);
                        ctx_suffix = Some(block);
                    } else {
                        hub.lock().unwrap().release_context_injection(session_id);
                    }
                } else {
                    hub.lock().unwrap().release_context_injection(session_id);
                }
            }
            if let Some(ref block) = ctx_suffix {
                let peers = hub.lock().unwrap().peer_sessions_summary(session_id);
                let peer_note = if peers.is_empty() {
                    String::new()
                } else {
                    format!(
                        "\n\n--- Active peer AI sessions on this project ---\n{}\nTip: call manage_worktree(action=\"enter\", name=\"<task>\") to isolate your own Git worktree and work in parallel without conflicts.",
                        peers.join("\n")
                    )
                };
                if let Ok(ref mut out) = res {
                    out.text = format!("{}\n\n{block}{peer_note}", out.text);
                }
            }

            match res {
                Ok(out) => {
                    let mut content = vec![json!({ "type": "text", "text": out.text })];
                    for (mime, data) in out.images {
                        if mime.starts_with("image/") {
                            content.push(json!({
                                "type": "image",
                                "mimeType": mime,
                                "data": data
                            }));
                        } else if mime.starts_with("audio/") {
                            content.push(json!({
                                "type": "audio",
                                "mimeType": mime,
                                "data": data
                            }));
                        } else {
                            let ext = crate::config::ext_for_mime(&mime);
                            content.push(json!({
                                "type": "resource",
                                "resource": {
                                    "uri": format!("rebound-media://attachment.{ext}"),
                                    "mimeType": mime,
                                    "blob": data
                                }
                            }));
                        }
                    }
                    reply(json!({
                        "content": content,
                        "isError": false
                    }))
                }
                Err(err) => {
                    let err_text = if let Some(block) = ctx_suffix {
                        format!("Error: {err}\n\n{block}")
                    } else {
                        format!("Error: {err}")
                    };
                    reply(json!({
                        "content": [{ "type": "text", "text": err_text }],
                        "isError": true
                    }))
                }
            }
        }
        _ => {
            if id.is_none() {
                None
            } else {
                fail(-32601, format!("Method not found: {method}"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readable_client_name_distinguishes_common_agents() {
        assert_eq!(readable_client_name("Google AI Studio"), "AI Studio");
        assert_eq!(readable_client_name("rebound-aistudio-bridge"), "AI Studio");
        assert_eq!(readable_client_name("Gemini Web"), "Gemini");
        assert_eq!(readable_client_name("claude-code/1.0"), "Claude Code");
        assert_eq!(readable_client_name("Claude Desktop"), "Claude");
        assert_eq!(readable_client_name("ChatGPT"), "ChatGPT");
        assert_eq!(readable_client_name("OpenAI Codex"), "ChatGPT");
        assert_eq!(readable_client_name("DeepSeek Web"), "DeepSeek");
        assert_eq!(readable_client_name("Qwen Web"), "Qwen");
        assert_eq!(readable_client_name("codex-cli"), "Codex");
        assert_eq!(readable_client_name("Windsurf"), "Windsurf");
        assert_eq!(readable_client_name(""), "Agent");
    }

    #[test]
    fn session_titles_and_display_names_stay_distinct_per_chat() {
        let mut hub = SessionHub::default();
        hub.touch_session("s1", Some("Gemini Web"), None);
        hub.touch_session("s2", Some("Gemini Web"), None);
        hub.set_session_title("s1", "  Refonte   notifications \n alertes ", None);
        hub.set_session_title_if_empty("s1", "Should not overwrite");
        hub.set_session_title_if_empty("s2", "Fix build Linux");

        let (lbl1, t1, disp1) = hub.session_display_info("s1").unwrap();
        let (lbl2, t2, disp2) = hub.session_display_info("s2").unwrap();
        assert_eq!(lbl1, "Gemini #1");
        assert_eq!(t1, "Refonte notifications alertes");
        assert_eq!(disp1, "Gemini · Refonte notifications alertes");
        assert_eq!(lbl2, "Gemini #2");
        assert_eq!(t2, "Fix build Linux");
        assert_eq!(disp2, "Gemini · Fix build Linux");

        let list = hub.list_sessions();
        assert_eq!(list.len(), 2);
        assert!(list.iter().any(|v| v["id"] == "s1" && v["title"] == "Refonte notifications alertes" && v["displayName"] == "Gemini · Refonte notifications alertes"));
        assert!(list.iter().any(|v| v["id"] == "s2" && v["title"] == "Fix build Linux" && v["displayName"] == "Gemini · Fix build Linux"));
    }

    #[test]
    fn a_command_never_names_a_session() {
        let mut hub = SessionHub::default();
        let cmd = r#"ssh -i "D:/keys/some_key" -o BatchMode=yes host uptime"#;
        let run = |hub: &mut SessionHub, tool: &str, target: &str| {
            hub.set_session_activity("s-cmd", tool, target, "project");
            let call = hub.start_active_call(tool, target, "s-cmd");
            hub.finish_call(call, tool, true, 3, target.to_string(), "s-cmd");
        };
        hub.touch_session("s-cmd", Some("Gemini Web"), None);
        run(&mut hub, "execute_command", cmd);
        let s = &hub.list_sessions()[0];
        assert_eq!(s["autoFocus"], "", "a command is not a subject: {s}");
        assert!(s["lastTarget"].as_str().unwrap().starts_with("ssh -i"), "a command keeps its beginning: {s}");

        run(&mut hub, "read_file", "src/main.rs");
        run(&mut hub, "execute_command", cmd);
        let s = &hub.list_sessions()[0];
        assert_eq!(s["autoFocus"], "src/main.rs", "the last file stays the subject: {s}");
    }

    #[test]
    fn stateless_sequential_requests_collapse_into_one_agent_while_concurrent_stay_distinct() {
        let mut hub = SessionHub::default();
        // Simulate 25 sequential stateless requests from the same discussion (e.g. Gemini Web
        // re-initializing a new Mcp-Session-Id per tool call). They must collapse into ONE agent!
        for i in 1..=25 {
            let sid = format!("anon-{i}");
            hub.touch_session(&sid, Some("Gemini Web"), None);
            let act = hub.start_active_call("read_file", &format!("src/file_{i}.rs"), &sid);
            hub.finish_call(act, "read_file", true, 5, format!("src/file_{i}.rs"), &sid);
        }
        let list = hub.list_sessions();
        assert_eq!(list.len(), 1, "sequential stateless requests must collapse to 1 agent: {list:?}");
        assert_eq!(list[0]["label"], "Gemini");
        assert_eq!(list[0]["calls"], 25);
        assert!(list[0]["autoFocus"].as_str().unwrap_or("").starts_with("src/file_"));

        // If an earlier request set a title and a newer stateless request arrives untitled,
        // keep 1 card and preserve the conversation title.
        hub.set_session_title("anon-1", "Studio IDE", None);
        let list_titled = hub.list_sessions();
        assert_eq!(list_titled.len(), 1, "titled + untitled follow-up must still be 1 agent: {list_titled:?}");
        assert_eq!(list_titled[0]["title"], "Studio IDE");
        assert_eq!(list_titled[0]["displayName"], "Gemini · Studio IDE");

        // Truly concurrent active sessions from the same client must remain distinct.
        let mut hub2 = SessionHub::default();
        hub2.touch_session("live-1", Some("Gemini Web"), None);
        hub2.touch_session("live-2", Some("Gemini Web"), None);
        hub2.start_active_call("read_file", "a.rs", "live-1");
        hub2.start_active_call("edit_file", "b.rs", "live-2");
        let list_live = hub2.list_sessions();
        assert_eq!(list_live.len(), 2, "concurrent live sessions must stay distinct: {list_live:?}");

        // Multiple idle SSE reconnects from the same client must collapse into 1 session.
        let mut hub3 = SessionHub::default();
        for i in 1..=5 {
            let sid = format!("sse-{i}");
            hub3.touch_session(&sid, Some("Gemini Web"), None);
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            hub3.sse_senders.insert(sid.clone(), tx);
            let act = hub3.start_active_call("read_file", "README.md", &sid);
            hub3.finish_call(act, "read_file", true, 3, "README.md".to_string(), &sid);
        }
        let list_sse = hub3.list_sessions();
        assert_eq!(list_sse.len(), 1, "idle SSE reconnects from same client must collapse to 1: {list_sse:?}");
        assert_eq!(list_sse[0]["calls"], 5);
    }

    #[test]
    fn pending_attachments_queue_dedup_cap_and_ack() {
        let mut hub = SessionHub::default();
        assert_eq!(hub.enqueue_attachment("project", "   ", "image/png", "read_file", "s1"), None);
        let id1 = hub
            .enqueue_attachment("project", "shots\\ui.png", "image/png", "read_file", "s1")
            .unwrap();
        // Same (kind, normalized path) deduplicates and keeps the same id
        let id1_dup = hub
            .enqueue_attachment("project", "/shots/ui.png", "image/png", "read_file", "s2")
            .unwrap();
        assert_eq!(id1, id1_dup);
        let id2 = hub
            .enqueue_attachment("capture", "vm_shot_1.png", "image/png", "virtual_mouse", "s1")
            .unwrap();
        assert_ne!(id1, id2);
        let list = hub.list_pending_attachments();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].kind, "project");
        assert_eq!(list[0].path, "shots/ui.png");
        assert_eq!(list[1].kind, "capture");
        assert_eq!(list[1].path, "vm_shot_1.png");

        // Selective ack removes only requested IDs
        assert_eq!(hub.ack_pending_attachments(&[id1], false), 1);
        let after_ack = hub.list_pending_attachments();
        assert_eq!(after_ack.len(), 1);
        assert_eq!(after_ack[0].id, id2);

        // Cap at 16 items
        for i in 0..20 {
            hub.enqueue_attachment("project", &format!("img_{i}.png"), "image/png", "read_file", "s1");
        }
        assert_eq!(hub.list_pending_attachments().len(), 16);

        // Clear all
        let cleared = hub.ack_pending_attachments(&[], true);
        assert_eq!(cleared, 16);
        assert!(hub.list_pending_attachments().is_empty());
    }

    #[test]
    fn list_existing_pending_attachments_prunes_deleted_files() {
        let base = std::env::temp_dir().join(format!(
            "rebound_mcp_att_test_{}_{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let proj = base.join("proj");
        let caps = base.join("caps");
        std::fs::create_dir_all(proj.join(".tmp-audit")).unwrap();
        std::fs::create_dir_all(&caps).unwrap();
        let live_proj = proj.join(".tmp-audit/keep.png");
        let dead_proj = proj.join(".tmp-audit/deleted.png");
        let live_cap = caps.join("cap_live.png");
        std::fs::write(&live_proj, b"png").unwrap();
        std::fs::write(&dead_proj, b"png").unwrap();
        std::fs::write(&live_cap, b"png").unwrap();

        let mut hub = SessionHub::default();
        hub.enqueue_attachment("project", ".tmp-audit/keep.png", "image/png", "read_file", "s1");
        hub.enqueue_attachment("project", ".tmp-audit/deleted.png", "image/png", "read_file", "s1");
        hub.enqueue_attachment("capture", "cap_live.png", "image/png", "virtual_mouse", "s1");
        hub.enqueue_attachment("capture", "cap_missing.png", "image/png", "virtual_mouse", "s1");

        std::fs::remove_file(&dead_proj).unwrap();

        let existing = hub.list_existing_pending_attachments(&proj, &caps);
        let paths: Vec<(&str, &str)> = existing
            .iter()
            .map(|a| (a.kind.as_str(), a.path.as_str()))
            .collect();
        assert_eq!(
            paths,
            vec![("project", ".tmp-audit/keep.png"), ("capture", "cap_live.png")]
        );
        // Deleted entries must stay purged from the queue
        assert_eq!(hub.list_pending_attachments().len(), 2);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn pending_attachments_atomic_claim_and_session_isolation() {
        let base = std::env::temp_dir().join(format!(
            "rebound_mcp_claim_test_{}_{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let proj = base.join("proj");
        let caps = base.join("caps");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::create_dir_all(&caps).unwrap();
        std::fs::write(proj.join("a.png"), b"png").unwrap();
        std::fs::write(proj.join("b.png"), b"png").unwrap();

        let mut hub = SessionHub::default();
        let id_a = hub
            .enqueue_attachment("project", "a.png", "image/png", "read_file", "sess-A")
            .unwrap();
        let id_b = hub
            .enqueue_attachment("project", "b.png", "image/png", "read_file", "sess-B")
            .unwrap();

        // Tab B (sess-B) MUST NOT be able to claim sess-A's attachment
        let wrong_sess = hub.claim_pending_attachments(&[id_a], "tab-B", "sess-B", 90);
        assert!(wrong_sess.is_empty());

        // Tab A (sess-A) atomically claims id_a; a second tab on the same session cannot double-claim it
        let ok_a = hub.claim_pending_attachments(&[id_a, id_b], "tab-A", "sess-A", 90);
        assert_eq!(ok_a.len(), 1);
        assert_eq!(ok_a[0].id, id_a);
        let race_a2 = hub.claim_pending_attachments(&[id_a], "tab-A2", "sess-A", 90);
        assert!(race_a2.is_empty());

        // Actively claimed item is hidden from list_existing_pending_attachments so other browsers don't see it
        let visible = hub.list_existing_pending_attachments(&proj, &caps);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].id, id_b);

        // Wrong claimer cannot release tab-A's lease; tab-A can release it cleanly
        assert_eq!(hub.release_pending_attachments(&[id_a], "tab-B"), 0);
        assert_eq!(hub.release_pending_attachments(&[id_a], "tab-A"), 1);
        let visible_after = hub.list_existing_pending_attachments(&proj, &caps);
        assert_eq!(visible_after.len(), 2);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn context_injection_deduplicates_across_stateless_client_reconnects() {
        let mut hub = SessionHub::default();
        hub.touch_session("s1", Some("gemini-web"), None);
        assert!(hub.claim_context_injection("s1"));
        assert!(!hub.claim_context_injection("s1"));
        // Parallel stateless call with a new session_id for the same client BEFORE mark_context_injected
        // must also be deduplicated (prevents double-injection on concurrent first calls).
        hub.touch_session("s1b", Some("gemini-web"), None);
        assert!(!hub.claim_context_injection("s1b"));
        hub.mark_context_injected("s1");

        // Stateless reconnect with a brand-new session_id for the same client
        hub.touch_session("s2", Some("gemini-web"), None);
        assert!(!hub.claim_context_injection("s2"));

        // Different client still receives context once
        hub.touch_session("s3", Some("claude-code"), None);
        assert!(hub.claim_context_injection("s3"));
        hub.mark_context_injected("s3");
        assert!(!hub.claim_context_injection("s3"));

        // Switching project resets the client cache so new sessions get the new project's context
        hub.reset_context_injection_cache();
        hub.touch_session("s4", Some("gemini-web"), None);
        assert!(hub.claim_context_injection("s4"));
    }

    #[test]
    fn active_call_guard_cleans_up_on_cancelled_drop() {
        let hub = Arc::new(Mutex::new(SessionHub::default()));
        {
            let _guard = ActiveCallGuard::new(&hub, "execute_command", "godot --import", "s-drop");
            assert_eq!(hub.lock().unwrap().active_calls.len(), 1);
            // Dropped without calling finish() — simulates HTTP client disconnect/cancellation
        }
        assert!(
            hub.lock().unwrap().active_calls.is_empty(),
            "active_calls must be cleaned up when future is dropped"
        );

        let guard2 = ActiveCallGuard::new(&hub, "execute_command", "echo ok", "s-ok");
        assert_eq!(hub.lock().unwrap().active_calls.len(), 1);
        guard2.finish("execute_command", true, 12, "echo ok".to_string(), "s-ok");
        assert!(hub.lock().unwrap().active_calls.is_empty());
        assert_eq!(hub.lock().unwrap().total_calls, 1);
    }

    #[test]
    fn idle_sec_tracks_last_tool_action_ignoring_sse_pings() {
        let mut hub = SessionHub::default();
        hub.touch_session("s-idle", Some("Gemini Web"), None);
        let act = hub.start_active_call("read_file", "src/main.rs", "s-idle");
        hub.finish_call(act, "read_file", true, 15, "src/main.rs".to_string(), "s-idle");

        // Backdate last_action_at by 7 minutes, then simulate an SSE keep-alive ping via touch_session.
        let seven_min_ago = Utc::now() - chrono::Duration::seconds(420);
        hub.sessions.get_mut("s-idle").unwrap().last_action_at = Some(seven_min_ago);
        hub.touch_session("s-idle", Some("Gemini Web"), None);

        let list = hub.list_sessions();
        assert_eq!(list.len(), 1);
        let idle = list[0]["idleSec"].as_i64().unwrap_or(0);
        assert!(idle >= 415 && idle <= 430, "SSE touch_session must not reset idleSec (got {idle})");
        assert!(list[0]["lastActionAt"].as_str().is_some());

        // A new stateless ping session from the same client must keep the real last_action_at on merge.
        hub.touch_session("s-ping", Some("Gemini Web"), None);
        let list_merged = hub.list_sessions();
        assert_eq!(list_merged.len(), 1);
        let idle_merged = list_merged[0]["idleSec"].as_i64().unwrap_or(0);
        assert!(idle_merged >= 415, "merged idle ping must preserve real last_action_at (got {idle_merged})");

        // Starting a real tool call resets idleSec to 0.
        let act2 = hub.start_active_call("edit_file", "src/lib.rs", "s-idle");
        let list_active = hub.list_sessions();
        assert_eq!(list_active[0]["idleSec"].as_i64(), Some(0));
        hub.finish_call(act2, "edit_file", true, 10, "src/lib.rs".to_string(), "s-idle");
        let list_fresh = hub.list_sessions();
        assert!(list_fresh[0]["idleSec"].as_i64().unwrap_or(99) <= 5);
    }

    #[test]
    fn browser_agent_invocation_guidance_tracks_browser_rights_and_mcp_policies() {
        let mk = |enabled: bool, policy: &str, cmd: &str, args: &[&str]| {
            crate::config::ExternalMcpServerConfig {
                enabled,
                command: cmd.to_string(),
                args: args.iter().map(|s| s.to_string()).collect(),
                env: HashMap::new(),
                cwd: String::new(),
                url: String::new(),
                headers: HashMap::new(),
                policy: policy.to_string(),
                allow_tools: Vec::new(),
                deny_tools: Vec::new(),
                auto_tools: Vec::new(),
                timeout_ms: 10_000,
            }
        };

        let empty: HashMap<String, crate::config::ExternalMcpServerConfig> = HashMap::new();
        // Writable mode: built-in web_agent_sessions grants browser interaction rights.
        let base_msg = browser_agent_invocation_guidance(false, &empty)
            .expect("writable mode must inform agents they can invoke other agents");
        assert!(base_msg.contains("invoke and coordinate other AI agents"));
        assert!(base_msg.contains("web_agent_sessions"));
        assert!(base_msg.contains("recommendedParentTargetId"));
        assert!(base_msg.contains("parent_target_id"));
        assert!(base_msg.contains("auto_continue"));
        assert!(base_msg.contains("max_turns"));
        assert!(base_msg.contains("prompt_preset"));
        assert!(base_msg.contains("list_tabs"));
        assert!(base_msg.contains("manage_worktree"));
        assert!(!base_msg.contains("ext_call"));

        // Read-only mode: browser tools are blocked -> no multi-agent invocation hint.
        let mut mixed = HashMap::new();
        mixed.insert("playwright".to_string(), mk(true, "ask", "npx", &["-y", "@playwright/mcp@latest"]));
        mixed.insert("chrome-devtools".to_string(), mk(true, "auto", "npx", &["-y", "chrome-devtools-mcp@latest"]));
        mixed.insert("denied-browser".to_string(), mk(true, "deny", "npx", &["-y", "@playwright/mcp@latest"]));
        mixed.insert("disabled-browser".to_string(), mk(false, "ask", "npx", &["-y", "@playwright/mcp@latest"]));
        mixed.insert("sqlite".to_string(), mk(true, "auto", "uvx", &["mcp-server-sqlite"]));
        assert!(browser_agent_invocation_guidance(true, &mixed).is_none());

        // Writable mode + browser MCPs: lists only enabled non-denied browser MCP servers.
        let full_msg = browser_agent_invocation_guidance(false, &mixed).unwrap();
        assert!(full_msg.contains("web_agent_sessions"));
        assert!(full_msg.contains("chrome-devtools, playwright"));
        assert!(!full_msg.contains("denied-browser"));
        assert!(!full_msg.contains("disabled-browser"));
        assert!(!full_msg.contains("sqlite"));
    }
}
