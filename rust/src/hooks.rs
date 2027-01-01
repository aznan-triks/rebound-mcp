use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use chrono::Utc;
use regex::Regex;
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
use tokio::process::Command as TokioCommand;

use crate::config::{display_path, easy_mcp_home, expand_env_vars, user_home, write_atomic, RulesConfig};
use crate::security::{is_path_blocked_by_rules, is_secret_rel_path, normalize_lexical, realpath_or_ancestor, sha256_hex};

static LAST_TRANSCRIPT_PRUNE_SECS: AtomicU64 = AtomicU64::new(0);
static SESSION_CLIENTS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
static RECENT_SKILL_ENTRIES: OnceLock<Mutex<Vec<(Instant, String, String, String)>>> = OnceLock::new();
const SKILL_CARRYOVER_TTL_SECS: u64 = 7200;

pub fn register_session_client(session_id: &str, client: &str) {
    let sid = sanitize_session_id(session_id);
    let cli = client.trim().to_ascii_lowercase();
    if sid.is_empty() || cli.is_empty() {
        return;
    }
    let map = SESSION_CLIENTS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap();
    if guard.len() > 256 {
        guard.clear();
    }
    guard.insert(sid, cli);
}

fn client_key_for_session(session_id: &str) -> String {
    let sid = sanitize_session_id(session_id);
    SESSION_CLIENTS
        .get()
        .and_then(|m| m.lock().ok())
        .and_then(|g| g.get(&sid).cloned())
        .unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HookEvent {
    SessionStart,
    PreToolUse,
    PostToolUse,
    UserPromptSubmit,
}

#[derive(Debug, Clone)]
pub struct DiscoveredHook {
    pub event: HookEvent,
    pub matcher: String,
    pub command: String,
    pub timeout_secs: u64,
    #[allow(dead_code)]
    pub source: String,
}

fn path_for_hook(p: &Path) -> String {
    display_path(p).replace('\\', "/")
}

fn sanitize_session_id(session_id: &str) -> String {
    let clean: String = session_id
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(64)
        .collect();
    if clean.is_empty() {
        "default".to_string()
    } else {
        clean
    }
}

pub fn session_transcript_path(session_id: &str) -> PathBuf {
    let dir = easy_mcp_home().join("transcripts");
    dir.join(format!("session-{}.jsonl", sanitize_session_id(session_id)))
}

fn maybe_prune_old_transcripts(dir: &Path) {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let prev = LAST_TRANSCRIPT_PRUNE_SECS.load(Ordering::Relaxed);
    if now_secs.saturating_sub(prev) < 600 {
        return;
    }
    if LAST_TRANSCRIPT_PRUNE_SECS
        .compare_exchange(prev, now_secs, Ordering::Relaxed, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(24 * 3600))
        .unwrap_or(UNIX_EPOCH);
    for entry in entries.flatten() {
        let p = entry.path();
        if p.extension().and_then(|s| s.to_str()) != Some("jsonl") {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            if let Ok(modified) = meta.modified() {
                if modified < cutoff {
                    let _ = fs::remove_file(&p);
                }
            }
        }
    }
}

fn recent_skill_entries(client_key: &str) -> Vec<(String, String)> {
    let store = RECENT_SKILL_ENTRIES.get_or_init(|| Mutex::new(Vec::new()));
    let mut guard = store.lock().unwrap();
    let now = Instant::now();
    guard.retain(|(ts, _, _, _)| now.saturating_duration_since(*ts).as_secs() < SKILL_CARRYOVER_TTL_SECS);
    guard
        .iter()
        .filter(|(_, cli, _, _)| cli == client_key)
        .map(|(_, _, k, line)| (k.clone(), line.clone()))
        .collect()
}

pub fn ensure_session_transcript(session_id: &str) -> Option<PathBuf> {
    let path = session_transcript_path(session_id);
    if let Some(parent) = path.parent() {
        if fs::create_dir_all(parent).is_err() {
            return None;
        }
        maybe_prune_old_transcripts(parent);
    }
    let client_key = client_key_for_session(session_id);
    let recent = recent_skill_entries(&client_key);
    let is_fresh = !path.is_file() || fs::metadata(&path).map(|m| m.len() == 0).unwrap_or(true);
    if is_fresh {
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
            for (_, line) in &recent {
                let _ = writeln!(f, "{line}");
            }
        }
    } else if !recent.is_empty() {
        // Propagate recently loaded skills to already-active pooled sessions of the same client
        // (e.g. Gemini Web rotating across multiple Mcp-Session-Id values within one chat).
        if let Ok(existing) = fs::read_to_string(&path) {
            if !existing.contains("compact_boundary") {
                let missing: Vec<&String> = recent
                    .iter()
                    .filter(|(k, _)| !existing.contains(&format!("\"skill\":\"{k}\"")))
                    .map(|(_, line)| line)
                    .collect();
                if !missing.is_empty() {
                    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
                        for line in missing {
                            let _ = writeln!(f, "{line}");
                        }
                    }
                }
            }
        }
    }
    Some(path)
}

fn compact_input_for_transcript(tool_input: &Value) -> Value {
    let Some(obj) = tool_input.as_object() else {
        return json!({});
    };
    let mut out = serde_json::Map::new();
    for k in ["skill", "name", "file_path", "path", "command", "pattern", "query"] {
        if let Some(v) = obj.get(k).and_then(|x| x.as_str()) {
            let trimmed: String = v.chars().take(400).collect();
            out.insert(k.to_string(), Value::String(trimmed));
        }
    }
    Value::Object(out)
}

pub fn record_transcript_tool_use(session_id: &str, tool_name: &str, tool_input: &Value) {
    let Some(path) = ensure_session_transcript(session_id) else {
        return;
    };
    let entry = json!({
        "type": "tool_use",
        "name": tool_name,
        "input": compact_input_for_transcript(tool_input),
        "ts": Utc::now().to_rfc3339(),
    });
    let line = entry.to_string();
    if tool_name == "Skill" {
        if let Some(skill_key) = entry
            .pointer("/input/skill")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            let client_key = client_key_for_session(session_id);
            let store = RECENT_SKILL_ENTRIES.get_or_init(|| Mutex::new(Vec::new()));
            let mut guard = store.lock().unwrap();
            let now = Instant::now();
            guard.retain(|(ts, cli, k, _)| {
                !(cli == &client_key && k == skill_key)
                    && now.saturating_duration_since(*ts).as_secs() < SKILL_CARRYOVER_TTL_SECS
            });
            guard.push((now, client_key, skill_key.to_string(), line.clone()));
            if guard.len() > 64 {
                let drop_n = guard.len() - 64;
                guard.drain(0..drop_n);
            }
        }
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{line}");
    }
}

pub fn cleanup_session_transcript(session_id: &str) {
    if session_id.trim().is_empty() {
        return;
    }
    let path = session_transcript_path(session_id);
    let _ = fs::remove_file(path);
}

/// Detects when `read_file` directly reads a skill file (`.../.claude/skills/<name>/SKILL.md` or
/// `.../.agents/skills/<name>/SKILL.md`) so Claude Code skill guards also recognize direct reads.
pub fn skill_name_from_skill_md_path(abs_path: &Path) -> Option<String> {
    let fname = abs_path.file_name()?.to_str()?;
    if !fname.eq_ignore_ascii_case("SKILL.md") {
        return None;
    }
    let parent = abs_path.parent()?;
    let skill_dir_name = parent.file_name()?.to_str()?.trim();
    if skill_dir_name.is_empty() {
        return None;
    }
    let grand = parent.parent()?.file_name()?.to_str()?;
    if !grand.eq_ignore_ascii_case("skills") {
        return None;
    }
    Some(skill_dir_name.to_string())
}

pub fn matcher_matches_tool(matcher: &str, tool_name: &str) -> bool {
    let m = matcher.trim();
    if m.is_empty() || m == "*" || m == ".*" {
        return true;
    }
    let anchored = format!("^(?:{m})$");
    if let Ok(re) = Regex::new(&anchored) {
        return re.is_match(tool_name);
    }
    m.split('|')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .any(|tok| tok == "*" || tok.eq_ignore_ascii_case(tool_name))
}

/// The name under which a hook listens to this tool. A tool with no built-in twin (`web_agent_sessions`) also goes by the name
/// that Claude gives to the tools of a server, so a hook on `mcp__.*` guards it too.
fn heard_as(matcher: &str, tool_name: &str) -> Option<String> {
    let served = format!("mcp__rebound__{tool_name}");
    let own = tool_name.starts_with(|c: char| c.is_ascii_lowercase()) && !tool_name.starts_with("mcp__");
    if matcher_matches_tool(matcher, tool_name) {
        Some(tool_name.to_string())
    } else {
        (own && matcher_matches_tool(matcher, &served)).then_some(served)
    }
}

fn map_event_key(key: &str) -> Option<HookEvent> {
    match key.trim().to_ascii_lowercase().as_str() {
        "sessionstart" | "session_start" | "startup" => Some(HookEvent::SessionStart),
        "pretooluse" | "pre_tool_use" | "beforetool" | "before_tool" => Some(HookEvent::PreToolUse),
        "posttooluse" | "post_tool_use" | "aftertool" | "after_tool" => Some(HookEvent::PostToolUse),
        "userpromptsubmit" | "user_prompt_submit" | "beforeagent" | "before_agent" => {
            Some(HookEvent::UserPromptSubmit)
        }
        _ => None,
    }
}

/// Project files whose hooks this computer runs on its own.
const PROJECT_HOOK_FILES: [&str; 6] = [
    ".claude/settings.json",
    ".claude/settings.local.json",
    ".gemini/settings.json",
    ".gemini/antigravity/hooks.json",
    ".cursor/hooks.json",
    ".agents/hooks.json",
];

/// Files of the project a hook command names (`scripts/guard.py`, `$CLAUDE_PROJECT_DIR/guard.sh`), whether they exist or not.
fn script_paths(command: &str, project_root: &Path) -> Vec<PathBuf> {
    let root = display_path(project_root);
    let mut cmd = command.to_string();
    for var in ["${CLAUDE_PROJECT_DIR}", "$CLAUDE_PROJECT_DIR", "%CLAUDE_PROJECT_DIR%"] {
        cmd = cmd.replace(var, &root);
    }
    // Quoted parts first: they may hold spaces.
    let quoted = cmd.split(['"', '\'']);
    let words = cmd.split(|c: char| c.is_whitespace() || "\"'`;|&<>()=,".contains(c));
    let mut out = Vec::new();
    for w in quoted.chain(words).map(str::trim).filter(|w| !w.is_empty() && !w.starts_with('-') && w.len() < 1024) {
        let path = realpath_or_ancestor(&normalize_lexical(&project_root.join(w)));
        if path.starts_with(project_root) && path != project_root && !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

/// With the shell off (or sandboxed), an agent must not choose what this computer runs: hook files, the folders
/// that hold them and the project scripts they call are the user's to change.
pub fn assert_not_project_hook(project_root: &Path, abs: &Path, shown: &str, rules: &RulesConfig) -> Result<()> {
    let refuse = || {
        bail!(
            "Blocked: only the user can change {shown} while the shell is off or sandboxed, because this computer runs the commands it holds (project hooks)"
        )
    };
    let real = realpath_or_ancestor(abs);
    let same_or_inside = |file: &str, path: &str| path == file || path.ends_with(&format!("/{file}"));
    for path in [abs, real.as_path()] {
        let norm = display_path(path)
            .replace('\\', "/")
            .to_lowercase()
            .split('/')
            .map(|seg| seg.trim_end_matches(['.', ' ']))
            .collect::<Vec<_>>()
            .join("/");
        for file in PROJECT_HOOK_FILES {
            let folders = file.match_indices('/').map(|(i, _)| &file[..i]);
            if folders.chain([file]).any(|f| same_or_inside(f, &norm)) {
                return refuse();
            }
        }
    }
    // Reached through a link, or named by the command of a hook that already exists.
    let root = realpath_or_ancestor(project_root);
    let mut guarded: Vec<PathBuf> = PROJECT_HOOK_FILES.iter().map(|f| realpath_or_ancestor(&root.join(f))).collect();
    for hook in discover_hooks_for_project(&root, rules) {
        for script in script_paths(&hook.command, &root) {
            // `cmd` looks for a bare program name in the project folder before PATH.
            #[cfg(windows)]
            if script.parent() == Some(root.as_path()) {
                guarded.extend(["exe", "com", "bat", "cmd"].map(|ext| {
                    let mut name = script.as_os_str().to_os_string();
                    name.push(format!(".{ext}"));
                    PathBuf::from(name)
                }));
            }
            guarded.push(script);
        }
    }
    let same_case = |p: &Path| if cfg!(windows) { PathBuf::from(p.to_string_lossy().to_lowercase()) } else { p.to_path_buf() };
    let target = same_case(&real);
    if guarded.iter().any(|g| same_case(g).starts_with(&target)) {
        return refuse();
    }
    Ok(())
}

/// Hooks as they were when a sandboxed server started. Its shell writes the project folder without going through
/// the tools, so a hook that changes afterwards may be the agent's: it is never run on this computer.
struct HookTrust {
    project: PathBuf,
    trusted: HashSet<String>,
}

static HOOK_TRUST: Mutex<Option<HookTrust>> = Mutex::new(None);

/// Changed hooks already refused once: a restart alone must not make them trusted.
fn rejected_hooks_file() -> PathBuf {
    easy_mcp_home().join("rejected-hooks.json")
}

fn load_rejected_hooks() -> HashSet<String> {
    fs::read_to_string(rejected_hooks_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Everything the sandbox could change about a hook; `None` when nothing of it lies in the shared `project`.
fn hook_fingerprint(hook: &DiscoveredHook, project_root: &Path, project: &Path) -> Option<String> {
    let in_project = match hook.source.strip_prefix("ancestor") {
        Some(rest) => rest
            .split(':')
            .next()
            .and_then(|depth| depth.parse::<usize>().ok())
            .and_then(|depth| project_root.ancestors().nth(depth))
            .is_some_and(|dir| dir.starts_with(project)),
        None => hook.source.starts_with("project:"),
    };
    let scripts: Vec<PathBuf> = script_paths(&hook.command, project_root).into_iter().filter(|p| p.is_file()).collect();
    if !in_project && scripts.is_empty() {
        return None;
    }
    let mut text = format!("{:?}\n{}\n{}", hook.event, hook.matcher, hook.command);
    for script in scripts {
        let body = fs::read(&script).unwrap_or_default();
        text.push_str(&format!("\n{}", sha256_hex(&String::from_utf8_lossy(&body).replace('\r', ""))));
    }
    Some(sha256_hex(&text))
}

/// Called once when a sandboxed server starts, before any agent can act.
pub fn trust_current_hooks(project_root: &Path, rules: &RulesConfig) {
    let project = realpath_or_ancestor(project_root);
    let rejected = load_rejected_hooks();
    let trusted = discover_hooks_for_project(&project, rules)
        .iter()
        .filter_map(|h| hook_fingerprint(h, &project, &project))
        .filter(|f| !rejected.contains(f))
        .collect();
    *HOOK_TRUST.lock().unwrap() = Some(HookTrust { project, trusted });
}

/// Splits off the hooks that changed since the sandboxed server started, and remembers them as refused.
fn refuse_changed_hooks(hooks: Vec<DiscoveredHook>, project_root: &Path) -> (Vec<DiscoveredHook>, Vec<DiscoveredHook>) {
    let guard = HOOK_TRUST.lock().unwrap();
    let Some(trust) = guard.as_ref() else {
        return (hooks, Vec::new());
    };
    let root = realpath_or_ancestor(project_root);
    let mut refused = HashSet::new();
    let (kept, changed) = hooks.into_iter().partition(|h| match hook_fingerprint(h, &root, &trust.project) {
        Some(f) if !trust.trusted.contains(&f) => {
            refused.insert(f);
            false
        }
        _ => true,
    });
    let mut known = load_rejected_hooks();
    if !refused.is_subset(&known) {
        known.extend(refused);
        if let Err(e) = write_atomic(&rejected_hooks_file(), json!(known).to_string().as_bytes(), true) {
            eprintln!("rebound-mcp: cannot record refused hooks: {e:#}");
        }
    }
    (kept, changed)
}

/// At shutdown, remembers the hooks the sandbox changed since the last tool call.
pub fn record_changed_hooks(project_root: &Path, rules: &RulesConfig) {
    let _ = refuse_changed_hooks(discover_hooks_for_project(project_root, rules), project_root);
}

fn changed_hook_message(hook: &DiscoveredHook) -> String {
    format!(
        "A hook of this project ({}) changed while the sandbox was running, so it was not run. Ask the user to check it; \
         they can accept it by stopping rebound-mcp, deleting {} and starting it again.",
        hook.source,
        display_path(&rejected_hooks_file())
    )
}

fn default_timeout_for(event: HookEvent) -> u64 {
    match event {
        HookEvent::SessionStart => 4,
        HookEvent::PreToolUse => 5,
        HookEvent::PostToolUse => 4,
        HookEvent::UserPromptSubmit => 4,
    }
}

fn push_hook_dedup(
    out: &mut Vec<DiscoveredHook>,
    seen: &mut HashMap<(HookEvent, String), usize>,
    event: HookEvent,
    matcher: String,
    command: String,
    timeout_secs: u64,
    source: &str,
) {
    let cmd_clean = command.trim().to_string();
    if cmd_clean.is_empty() {
        return;
    }
    let timeout = timeout_secs.clamp(1, 30);
    let key = (event, cmd_clean.clone());
    if let Some(&idx) = seen.get(&key) {
        // If duplicate appears with a broader wildcard matcher, widen the existing entry.
        let existing_m = out[idx].matcher.trim();
        let new_m = matcher.trim();
        if !existing_m.is_empty() && (new_m.is_empty() || new_m == "*" || new_m == ".*") {
            out[idx].matcher = String::new();
        }
        return;
    }
    let idx = out.len();
    seen.insert(key, idx);
    out.push(DiscoveredHook {
        event,
        matcher: matcher.trim().to_string(),
        command: cmd_clean,
        timeout_secs: timeout,
        source: source.to_string(),
    });
}

fn parse_hooks_file(
    file: &Path,
    source: &str,
    out: &mut Vec<DiscoveredHook>,
    seen: &mut HashMap<(HookEvent, String), usize>,
) {
    let Ok(raw) = crate::config::read_json_text(file) else {
        return;
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return;
    };
    let hooks_obj = val
        .get("hooks")
        .and_then(|v| v.as_object())
        .or_else(|| val.as_object());
    let Some(obj) = hooks_obj else {
        return;
    };

    for (ev_key, ev_val) in obj {
        let Some(event) = map_event_key(ev_key) else {
            continue;
        };
        let Some(entries) = ev_val.as_array() else {
            continue;
        };
        for entry in entries {
            if let Some(cmd_str) = entry.as_str() {
                push_hook_dedup(
                    out,
                    seen,
                    event,
                    String::new(),
                    cmd_str.to_string(),
                    default_timeout_for(event),
                    source,
                );
                continue;
            }
            let Some(eobj) = entry.as_object() else {
                continue;
            };
            let group_matcher = eobj
                .get("matcher")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            if let Some(inner_hooks) = eobj.get("hooks").and_then(|v| v.as_array()) {
                for ih in inner_hooks {
                    if let Some(cmd_str) = ih.as_str() {
                        push_hook_dedup(
                            out,
                            seen,
                            event,
                            group_matcher.clone(),
                            cmd_str.to_string(),
                            default_timeout_for(event),
                            source,
                        );
                        continue;
                    }
                    let Some(iobj) = ih.as_object() else {
                        continue;
                    };
                    let kind = iobj
                        .get("type")
                        .and_then(|v| v.as_str())
                        .unwrap_or("command");
                    if !kind.eq_ignore_ascii_case("command") {
                        continue;
                    }
                    let cmd = iobj
                        .get("command")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let timeout = iobj
                        .get("timeout")
                        .and_then(|v| v.as_u64())
                        .unwrap_or_else(|| default_timeout_for(event));
                    let matcher = iobj
                        .get("matcher")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| group_matcher.clone());
                    push_hook_dedup(out, seen, event, matcher, cmd, timeout, source);
                }
            } else {
                let kind = eobj
                    .get("type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("command");
                if !kind.eq_ignore_ascii_case("command") {
                    continue;
                }
                let cmd = eobj
                    .get("command")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let timeout = eobj
                    .get("timeout")
                    .and_then(|v| v.as_u64())
                    .unwrap_or_else(|| default_timeout_for(event));
                push_hook_dedup(out, seen, event, group_matcher, cmd, timeout, source);
            }
        }
    }
}

/// Returns true when `dir` should stop parent-directory traversal (active home, OS temp dir,
/// or a user-home root whose global `.claude/` is handled explicitly rather than as an ancestor).
pub(crate) fn is_ancestor_stop_dir(dir: &Path, home_dir: Option<&Path>) -> bool {
    let norm = |p: &Path| {
        display_path(p)
            .trim_end_matches(['\\', '/'])
            .replace('\\', "/")
            .to_ascii_lowercase()
    };
    let d = norm(dir);
    if let Some(h) = home_dir {
        if d == norm(h) {
            return true;
        }
        if let Ok(ch) = fs::canonicalize(h) {
            if d == norm(&ch) {
                return true;
            }
        }
    }
    let sys_tmp = std::env::temp_dir();
    if d == norm(&sys_tmp) {
        return true;
    }
    if let Ok(ct) = fs::canonicalize(&sys_tmp) {
        if d == norm(&ct) {
            return true;
        }
    }
    // Never treat a user-profile root (home root under Users or /home) as a project ancestor.
    if let Some(parent) = dir.parent() {
        let pn = norm(parent);
        if pn == "/users" || pn == "/home" || pn.ends_with(":/users") {
            return true;
        }
    }
    false
}

pub fn discover_hooks_with_home(
    project_root: &Path,
    home_dir: Option<&Path>,
    rules: &RulesConfig,
) -> Vec<DiscoveredHook> {
    let mut out = Vec::new();
    let mut seen: HashMap<(HookEvent, String), usize> = HashMap::new();

    if rules.auto_discover_hooks {
        for rel in PROJECT_HOOK_FILES {
            let p = project_root.join(rel);
            if p.is_file() && !is_path_blocked_by_rules(rules, rel, &p) {
                parse_hooks_file(&p, &format!("project:{rel}"), &mut out, &mut seen);
            }
        }

        // Ancestor workspace .claude/settings*.json (mirrors Claude Code parent directory traversal).
        let mut cur_anc = project_root.parent();
        for depth in 0..4 {
            let Some(anc) = cur_anc else { break };
            if is_ancestor_stop_dir(anc, home_dir) {
                break;
            }
            for rel in [".claude/settings.json", ".claude/settings.local.json"] {
                let p = anc.join(rel);
                if p.is_file() {
                    let fstr = display_path(&p);
                    if !is_path_blocked_by_rules(rules, &fstr, &p) {
                        let src = format!("ancestor{}:{rel}", depth + 1);
                        parse_hooks_file(&p, &src, &mut out, &mut seen);
                    }
                }
            }
            cur_anc = anc.parent();
        }

        if let Some(home) = home_dir {
            let global_candidates = [
                (".claude/settings.json", "global:~/.claude/settings.json"),
                (".claude/settings.local.json", "global:~/.claude/settings.local.json"),
                (".gemini/settings.json", "global:~/.gemini/settings.json"),
                (".gemini/antigravity/hooks.json", "global:~/.gemini/antigravity/hooks.json"),
                (".cursor/hooks.json", "global:~/.cursor/hooks.json"),
                (".agents/hooks.json", "global:~/.agents/hooks.json"),
            ];
            for (rel, src) in global_candidates {
                let p = home.join(rel);
                if p.is_file() {
                    let fstr = display_path(&p);
                    if !is_path_blocked_by_rules(rules, &fstr, &p) {
                        parse_hooks_file(&p, src, &mut out, &mut seen);
                    }
                }
            }
        }
    }

    if !rules.pre_tool_hook.trim().is_empty() {
        push_hook_dedup(
            &mut out,
            &mut seen,
            HookEvent::PreToolUse,
            String::new(),
            rules.pre_tool_hook.clone(),
            15,
            "config:rules.preToolHook",
        );
    }
    if !rules.post_tool_hook.trim().is_empty() {
        push_hook_dedup(
            &mut out,
            &mut seen,
            HookEvent::PostToolUse,
            String::new(),
            rules.post_tool_hook.clone(),
            4,
            "config:rules.postToolHook",
        );
    }

    out
}

pub fn discover_hooks_for_project(project_root: &Path, rules: &RulesConfig) -> Vec<DiscoveredHook> {
    let home = user_home();
    discover_hooks_with_home(project_root, Some(&home), rules)
}

fn spawn_shell_hook(hook_cmd: &str, project_root: &Path) -> Result<tokio::process::Child> {
    let mut cmd = if cfg!(target_os = "windows") {
        #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
        let mut sc = StdCommand::new("cmd");
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            sc.creation_flags(0x08000000);
            sc.raw_arg(format!("/d /s /c \"{hook_cmd}\""));
        }
        TokioCommand::from(sc)
    } else {
        let mut c = TokioCommand::new("sh");
        c.args(["-c", hook_cmd]);
        c
    };
    cmd.current_dir(project_root)
        .env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd.spawn()
        .with_context(|| format!("hook failed to start: {hook_cmd}"))
}

/// Hands `payload` to a hook and waits for its answer; `None` once `timeout` is over, with the hook stopped.
/// The text of a write can outgrow the pipe: a hook that never reads it must hit the timeout, not hang the call.
async fn hook_answer(
    mut child: tokio::process::Child,
    payload: &Value,
    timeout: Duration,
) -> Option<std::io::Result<std::process::Output>> {
    let pid = child.id();
    let answer = async move {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(payload.to_string().as_bytes()).await;
            let _ = stdin.shutdown().await;
        }
        child.wait_with_output().await
    };
    match tokio::time::timeout(timeout, answer).await {
        Ok(out) => Some(out),
        Err(_) => {
            if let Some(pid) = pid {
                let _ = tokio::task::spawn_blocking(move || crate::platform::kill_process_tree(pid)).await;
            }
            None
        }
    }
}

fn parse_json_stdout(stdout_str: &str) -> Option<Value> {
    if stdout_str.is_empty() {
        return None;
    }
    serde_json::from_str(stdout_str).ok().or_else(|| {
        stdout_str
            .lines()
            .rev()
            .find(|l| l.trim_start().starts_with('{'))
            .and_then(|l| serde_json::from_str(l.trim()).ok())
    })
}

async fn run_single_pre_hook(
    hook: &DiscoveredHook,
    tool_name: &str,
    tool_input: &Value,
    project_root: &Path,
    session_id: &str,
    transcript_path: Option<&Path>,
) -> Result<String> {
    let child = spawn_shell_hook(&hook.command, project_root)
        .with_context(|| format!("preToolHook failed to start: {}", hook.command))?;

    let mut payload = json!({
        "hook_event_name": "PreToolUse",
        "tool_name": tool_name,
        "tool_input": tool_input,
        "cwd": path_for_hook(project_root),
        "session_id": if session_id.is_empty() { "rebound-mcp".to_string() } else { format!("rebound-{session_id}") },
    });
    if let Some(tp) = transcript_path {
        payload["transcript_path"] = Value::String(path_for_hook(tp));
    }
    let timeout = Duration::from_secs(hook.timeout_secs.clamp(1, 30));
    let out = match hook_answer(child, &payload, timeout).await {
        Some(res) => res?,
        None => bail!("preToolHook timed out after {} s", timeout.as_secs()),
    };

    let stdout_str = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr_str = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let parsed = parse_json_stdout(&stdout_str);

    if let Some(v) = parsed.as_ref() {
        if v.get("decision").and_then(|d| d.as_str()) == Some("block") {
            let reason = v
                .get("reason")
                .and_then(|r| r.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Blocked by preToolHook");
            bail!("{reason}");
        }
        if let Some(ho) = v.get("hookSpecificOutput") {
            if ho.get("permissionDecision").and_then(|x| x.as_str()) == Some("deny") {
                let reason = ho
                    .get("permissionDecisionReason")
                    .and_then(|x| x.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Blocked by preToolHook");
                bail!("{reason}");
            }
            if !out.status.success() {
                let msg = if !stderr_str.is_empty() {
                    &stderr_str
                } else {
                    &stdout_str
                };
                bail!("preToolHook exited with code {:?}: {}", out.status.code(), msg);
            }
            let ctx_note = ho
                .get("additionalContext")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            return Ok(ctx_note);
        }
    }

    if !out.status.success() {
        let msg = if !stderr_str.is_empty() {
            stderr_str
        } else if !stdout_str.is_empty() {
            stdout_str
        } else {
            "no output".to_string()
        };
        bail!(
            "preToolHook exited with code {:?}: {}",
            out.status.code(),
            msg.chars().take(400).collect::<String>()
        );
    }

    if let Some(v) = parsed.as_ref() {
        if let Some(msg) = v
            .get("systemMessage")
            .or_else(|| v.get("additionalContext"))
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Ok(msg.chars().take(2000).collect());
        }
    }
    Ok(String::new())
}

pub async fn run_pre_tool_hooks(
    rules: &RulesConfig,
    tool_name: &str,
    tool_input: Value,
    project_root: &Path,
    session_id: &str,
) -> Result<String> {
    let hooks: Vec<DiscoveredHook> = discover_hooks_for_project(project_root, rules)
        .into_iter()
        .filter(|h| h.event == HookEvent::PreToolUse && heard_as(&h.matcher, tool_name).is_some())
        .collect();
    let (hooks, changed) = refuse_changed_hooks(hooks, project_root);
    if let Some(h) = changed.first() {
        bail!("{}", changed_hook_message(h));
    }
    if hooks.is_empty() {
        return Ok(String::new());
    }
    let transcript = ensure_session_transcript(session_id);
    let mut notes = Vec::new();
    for h in &hooks {
        let note = run_single_pre_hook(
            h,
            &heard_as(&h.matcher, tool_name).unwrap_or_else(|| tool_name.to_string()),
            &tool_input,
            project_root,
            session_id,
            transcript.as_deref(),
        )
        .await?;
        if !note.is_empty() {
            notes.push(note);
        }
    }
    Ok(notes.join("\n"))
}

async fn run_single_post_hook(
    hook: &DiscoveredHook,
    tool_name: &str,
    tool_input: &Value,
    tool_response: &str,
    project_root: &Path,
    session_id: &str,
    transcript_path: Option<&Path>,
    deadline: Instant,
) -> String {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining < Duration::from_millis(300) {
        return String::new();
    }
    let timeout = remaining.min(Duration::from_secs(hook.timeout_secs.clamp(1, 10)));

    let Ok(child) = spawn_shell_hook(&hook.command, project_root) else {
        return format!("failed to start postToolHook: {}", hook.command);
    };

    let preview: String = tool_response.chars().take(4000).collect();
    let mut payload = json!({
        "hook_event_name": "PostToolUse",
        "tool_name": tool_name,
        "tool_input": tool_input,
        "tool_response": preview,
        "cwd": path_for_hook(project_root),
        "session_id": if session_id.is_empty() { "rebound-mcp".to_string() } else { format!("rebound-{session_id}") },
    });
    if let Some(tp) = transcript_path {
        payload["transcript_path"] = Value::String(path_for_hook(tp));
    }
    let out = match hook_answer(child, &payload, timeout).await {
        Some(Ok(o)) => o,
        Some(Err(e)) => return format!("postToolHook error: {e}"),
        None => return "postToolHook timed out (skipped)".to_string(),
    };

    let stdout_str = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr_str = String::from_utf8_lossy(&out.stderr).trim().to_string();

    if let Some(v) = parse_json_stdout(&stdout_str) {
        if let Some(ctx_note) = v
            .pointer("/hookSpecificOutput/additionalContext")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return ctx_note.chars().take(2000).collect();
        }
        if let Some(reason) = v
            .get("reason")
            .or_else(|| v.get("systemMessage"))
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return reason.chars().take(2000).collect();
        }
    }

    let mut combined = String::new();
    if !stdout_str.is_empty() {
        combined.push_str(&stdout_str);
    }
    if !stderr_str.is_empty() {
        if !combined.is_empty() {
            combined.push('\n');
        }
        combined.push_str(&stderr_str);
    }
    if !out.status.success() {
        let code = out.status.code().unwrap_or(-1);
        if combined.is_empty() {
            return format!("exited with code {code}");
        }
        return format!(
            "exited with code {code}:\n{}",
            combined.chars().take(2000).collect::<String>()
        );
    }
    combined.chars().take(2000).collect()
}

pub async fn run_post_tool_hooks(
    rules: &RulesConfig,
    tool_name: &str,
    tool_input: Value,
    tool_response: &str,
    project_root: &Path,
    session_id: &str,
    deadline: Instant,
) -> String {
    let hooks: Vec<DiscoveredHook> = discover_hooks_for_project(project_root, rules)
        .into_iter()
        .filter(|h| h.event == HookEvent::PostToolUse && heard_as(&h.matcher, tool_name).is_some())
        .collect();
    let (hooks, changed) = refuse_changed_hooks(hooks, project_root);
    let mut notes: Vec<String> = changed.iter().map(changed_hook_message).collect();
    if hooks.is_empty() {
        return notes.join("\n");
    }
    let transcript = ensure_session_transcript(session_id);
    for h in &hooks {
        let note = run_single_post_hook(
            h,
            &heard_as(&h.matcher, tool_name).unwrap_or_else(|| tool_name.to_string()),
            &tool_input,
            tool_response,
            project_root,
            session_id,
            transcript.as_deref(),
            deadline,
        )
        .await;
        if !note.is_empty() {
            notes.push(note);
        }
    }
    notes.join("\n")
}

pub async fn run_session_start_hooks_with_home(
    rules: &RulesConfig,
    project_root: &Path,
    home_dir: Option<&Path>,
    session_id: &str,
    deadline: Instant,
) -> Vec<String> {
    if !rules.auto_discover_hooks {
        return Vec::new();
    }
    let hooks: Vec<DiscoveredHook> = discover_hooks_with_home(project_root, home_dir, rules)
        .into_iter()
        .filter(|h| h.event == HookEvent::SessionStart)
        .collect();
    let (hooks, _) = refuse_changed_hooks(hooks, project_root);
    if hooks.is_empty() {
        return Vec::new();
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining < Duration::from_millis(600) {
        return Vec::new();
    }
    let budget = remaining.min(Duration::from_millis(3000));
    let transcript = ensure_session_transcript(session_id);

    let mut set: tokio::task::JoinSet<(usize, Option<String>)> = tokio::task::JoinSet::new();
    for (idx, h) in hooks.into_iter().enumerate() {
        let root = project_root.to_path_buf();
        let sid = session_id.to_string();
        let tp = transcript.clone();
        set.spawn(async move {
            let Ok(child) = spawn_shell_hook(&h.command, &root) else {
                return (idx, None);
            };
            let mut payload = json!({
                "hook_event_name": "SessionStart",
                "source": "startup",
                "cwd": path_for_hook(&root),
                "session_id": if sid.is_empty() { "rebound-mcp".to_string() } else { format!("rebound-{sid}") },
            });
            if let Some(ref p) = tp {
                payload["transcript_path"] = Value::String(path_for_hook(p));
            }
            let per_timeout = budget.min(Duration::from_secs(h.timeout_secs.clamp(1, 8)));
            let Some(Ok(out)) = hook_answer(child, &payload, per_timeout).await else {
                return (idx, None);
            };
            if !out.status.success() {
                return (idx, None);
            }
            let stdout_str = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if stdout_str.is_empty() {
                return (idx, None);
            }
            if let Some(v) = parse_json_stdout(&stdout_str) {
                if let Some(ctx) = v
                    .pointer("/hookSpecificOutput/additionalContext")
                    .or_else(|| v.get("additionalContext"))
                    .or_else(|| v.get("systemMessage"))
                    .and_then(|x| x.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return (idx, Some(ctx.chars().take(1200).collect()));
                }
                return (idx, None);
            }
            Some(stdout_str.chars().take(1200).collect())
                .map(|s| (idx, Some(s)))
                .unwrap_or((idx, None))
        });
    }

    let mut ordered: Vec<(usize, String)> = Vec::new();
    while let Some(joined) = set.join_next().await {
        if let Ok((idx, Some(txt))) = joined {
            ordered.push((idx, txt));
        }
    }
    ordered.sort_by_key(|(idx, _)| *idx);
    ordered.into_iter().map(|(_, s)| s).collect()
}

pub async fn run_user_prompt_submit_hooks_with_home(
    rules: &RulesConfig,
    project_root: &Path,
    home_dir: Option<&Path>,
    session_id: &str,
    deadline: Instant,
) -> Vec<String> {
    if !rules.auto_discover_hooks {
        return Vec::new();
    }
    let hooks: Vec<DiscoveredHook> = discover_hooks_with_home(project_root, home_dir, rules)
        .into_iter()
        .filter(|h| h.event == HookEvent::UserPromptSubmit)
        .collect();
    let (hooks, _) = refuse_changed_hooks(hooks, project_root);
    if hooks.is_empty() {
        return Vec::new();
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining < Duration::from_millis(600) {
        return Vec::new();
    }
    let budget = remaining.min(Duration::from_millis(3000));
    let transcript = ensure_session_transcript(session_id);

    let mut set: tokio::task::JoinSet<(usize, Option<String>)> = tokio::task::JoinSet::new();
    for (idx, h) in hooks.into_iter().enumerate() {
        let root = project_root.to_path_buf();
        let sid = session_id.to_string();
        let tp = transcript.clone();
        set.spawn(async move {
            let Ok(child) = spawn_shell_hook(&h.command, &root) else {
                return (idx, None);
            };
            let mut payload = json!({
                "hook_event_name": "UserPromptSubmit",
                "prompt": "",
                "cwd": path_for_hook(&root),
                "session_id": if sid.is_empty() { "rebound-mcp".to_string() } else { format!("rebound-{sid}") },
            });
            if let Some(ref p) = tp {
                payload["transcript_path"] = Value::String(path_for_hook(p));
            }
            let per_timeout = budget.min(Duration::from_secs(h.timeout_secs.clamp(1, 8)));
            let Some(Ok(out)) = hook_answer(child, &payload, per_timeout).await else {
                return (idx, None);
            };
            if !out.status.success() {
                return (idx, None);
            }
            let stdout_str = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if stdout_str.is_empty() {
                return (idx, None);
            }
            if let Some(v) = parse_json_stdout(&stdout_str) {
                if let Some(ctx) = v
                    .pointer("/hookSpecificOutput/additionalContext")
                    .or_else(|| v.get("additionalContext"))
                    .or_else(|| v.get("systemMessage"))
                    .and_then(|x| x.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return (idx, Some(ctx.chars().take(1200).collect()));
                }
                return (idx, None);
            }
            Some(stdout_str.chars().take(1200).collect())
                .map(|s| (idx, Some(s)))
                .unwrap_or((idx, None))
        });
    }

    let mut ordered: Vec<(usize, String)> = Vec::new();
    while let Some(joined) = set.join_next().await {
        if let Ok((idx, Some(txt))) = joined {
            ordered.push((idx, txt));
        }
    }
    ordered.sort_by_key(|(idx, _)| *idx);
    ordered.into_iter().map(|(_, s)| s).collect()
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let prefix: String = trimmed.chars().take(max_chars).collect();
    if let Some(nl) = prefix.rfind('\n') {
        if nl > max_chars / 2 {
            return format!("{}\n... [truncated; use read_file for full file]", &prefix[..nl]);
        }
    }
    format!("{prefix}\n... [truncated; use read_file for full file]")
}

fn extract_at_imports(text: &str) -> Vec<String> {
    let mut imports = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix('@') {
            let candidate = rest.trim();
            if !candidate.is_empty()
                && !candidate.contains(char::is_whitespace)
                && !candidate.starts_with('/')
                && !candidate.contains("..")
                && !candidate.contains(':')
            {
                imports.push(candidate.to_string());
            }
        }
    }
    imports
}

fn read_safe_project_doc(project_root: &Path, rel: &str, rules: &RulesConfig) -> Option<String> {
    let clean_rel = rel.trim().replace('\\', "/");
    if clean_rel.is_empty() || clean_rel.contains("..") || clean_rel.starts_with('/') {
        return None;
    }
    if !rules.allow_secret_files && is_secret_rel_path(&clean_rel) {
        return None;
    }
    let path = project_root.join(&clean_rel);
    if !path.is_file() {
        return None;
    }
    let canon_root = fs::canonicalize(project_root).unwrap_or_else(|_| project_root.to_path_buf());
    let canon_file = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
    if !canon_file.starts_with(&canon_root) {
        return None;
    }
    if is_path_blocked_by_rules(rules, &clean_rel, &canon_file) {
        return None;
    }
    fs::read_to_string(&canon_file).ok().filter(|s| !s.trim().is_empty())
}

pub fn summarize_discovered_hooks(project_root: &Path, rules: &RulesConfig) -> String {
    let hooks = discover_hooks_for_project(project_root, rules);
    if hooks.is_empty() {
        return String::new();
    }
    let ss = hooks.iter().filter(|h| h.event == HookEvent::SessionStart).count();
    let pre = hooks.iter().filter(|h| h.event == HookEvent::PreToolUse).count();
    let post = hooks.iter().filter(|h| h.event == HookEvent::PostToolUse).count();
    let ups = hooks.iter().filter(|h| h.event == HookEvent::UserPromptSubmit).count();
    let mut parts = Vec::new();
    if ss > 0 {
        parts.push(format!("SessionStart ({ss})"));
    }
    if pre > 0 {
        parts.push(format!("PreToolUse ({pre})"));
    }
    if post > 0 {
        parts.push(format!("PostToolUse ({post})"));
    }
    if ups > 0 {
        parts.push(format!("UserPromptSubmit ({ups})"));
    }
    parts.join(", ")
}

/// Encodes a project path the same way Claude Code maps `~/.claude/projects/<encoded>/memory/MEMORY.md`
/// (replaces `:`, `\`, `/`, `.` and other non-alphanumeric separators with `-`).
pub fn encode_claude_project_key(path: &Path) -> String {
    let s = display_path(path);
    let trimmed = s.trim_end_matches(['\\', '/']);
    trimmed
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect()
}

fn load_claude_md_excludes(home_dir: Option<&Path>) -> Vec<String> {
    let Some(home) = home_dir else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for rel in [".claude/settings.json", ".claude/settings.local.json"] {
        let Ok(raw) = crate::config::read_json_text(&home.join(rel)) else { continue };
        let Ok(v) = serde_json::from_str::<Value>(&raw) else { continue };
        if let Some(arr) = v.get("claudeMdExcludes").and_then(|x| x.as_array()) {
            for item in arr {
                if let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    out.push(s.replace('\\', "/").to_ascii_lowercase());
                }
            }
        }
    }
    out
}

fn is_excluded_claude_md(path: &Path, excludes: &[String]) -> bool {
    if excludes.is_empty() {
        return false;
    }
    let norm = display_path(path).replace('\\', "/").to_ascii_lowercase();
    excludes.iter().any(|ex| norm.contains(ex))
}

/// Loads Claude Code `enabledPlugins` flags across user and project settings
/// (`~/.claude/settings.json`, `~/.claude/settings.local.json`, and optional
/// `<project>/.claude/settings*.json`, with later files overriding earlier ones).
pub(crate) fn load_claude_enabled_plugins(
    home: &Path,
    project_root: Option<&Path>,
) -> HashMap<String, bool> {
    let mut map = HashMap::new();
    let mut candidates = vec![
        home.join(".claude/settings.json"),
        home.join(".claude/settings.local.json"),
    ];
    if let Some(root) = project_root {
        candidates.push(root.join(".claude/settings.json"));
        candidates.push(root.join(".claude/settings.local.json"));
    }
    for path in candidates {
        let Ok(raw) = crate::config::read_json_text(&path) else { continue };
        let Ok(v) = serde_json::from_str::<Value>(&raw) else { continue };
        if let Some(obj) = v.get("enabledPlugins").and_then(|x| x.as_object()) {
            for (k, val) in obj {
                if let Some(b) = val.as_bool() {
                    let key = k.trim().to_ascii_lowercase();
                    if !key.is_empty() {
                        map.insert(key, b);
                    }
                }
            }
        }
    }
    map
}

/// Returns true when a cached Claude plugin (`<marketplace>/<plugin>`) should be skipped
/// because it is a hidden/temporary cache directory or explicitly disabled in `enabledPlugins`.
pub(crate) fn is_claude_plugin_cache_entry_disabled(
    marketplace: &str,
    plugin: &str,
    enabled_plugins: &HashMap<String, bool>,
) -> bool {
    let mkt = marketplace.trim();
    let plg = plugin.trim();
    if mkt.is_empty()
        || plg.is_empty()
        || mkt.starts_with('.')
        || plg.starts_with('.')
        || mkt.to_ascii_lowercase().starts_with("temp_git_")
    {
        return true;
    }
    let full_key = format!("{}@{}", plg.to_ascii_lowercase(), mkt.to_ascii_lowercase());
    if let Some(&enabled) = enabled_plugins.get(&full_key) {
        return !enabled;
    }
    if let Some(&enabled) = enabled_plugins.get(&plg.to_ascii_lowercase()) {
        return !enabled;
    }
    false
}

fn collect_rules_dir_files(dir: &Path, max_files: usize) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if !dir.is_dir() {
        return files;
    }
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(entries) = fs::read_dir(&cur) else { continue };
        let mut sub: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        sub.sort();
        for p in sub {
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("md")) {
                files.push(p);
                if files.len() >= max_files {
                    return files;
                }
            }
        }
    }
    files.sort();
    files
}

/// Builds a compact, bounded `[rebound-mcp session context]` block injected once on the first
/// tool response of each MCP session so clients that ignore `initialize.result.instructions`
/// (e.g. Gemini Web) automatically receive project rules, skills, and `UserPromptSubmit` hook notes.
pub async fn build_session_context_block(
    project_root: &Path,
    read_only_folders: &HashMap<String, PathBuf>,
    rules: &RulesConfig,
    session_id: &str,
    deadline: Instant,
    browser_agent_guidance: Option<&str>,
) -> Option<String> {
    if !rules.auto_inject_project_context {
        return None;
    }
    let home = user_home();
    build_session_context_with_home(
        project_root,
        Some(&home),
        read_only_folders,
        rules,
        session_id,
        deadline,
        browser_agent_guidance,
    )
    .await
}

pub async fn build_session_context_with_home(
    project_root: &Path,
    home_dir: Option<&Path>,
    read_only_folders: &HashMap<String, PathBuf>,
    rules: &RulesConfig,
    session_id: &str,
    deadline: Instant,
    browser_agent_guidance: Option<&str>,
) -> Option<String> {
    if !rules.auto_inject_project_context {
        return None;
    }

    let mut sections: Vec<String> = Vec::new();
    let mut total_budget: usize = 11_000;

    let mut push_section = |header: &str, body: &str, cap: usize| {
        if total_budget < 200 {
            return;
        }
        let allowed = cap.min(total_budget.saturating_sub(header.len() + 16));
        if allowed < 80 {
            return;
        }
        let snippet = truncate_chars(body, allowed);
        if snippet.is_empty() {
            return;
        }
        let block = format!("--- {header} ---\n{snippet}");
        total_budget = total_budget.saturating_sub(block.chars().count() + 2);
        sections.push(block);
    };

    // 1. Project skills + active hooks summary
    let project_skills: Vec<String> = crate::skills::discover_skills(project_root, read_only_folders)
        .into_iter()
        .filter(|s| s.source == "project")
        .map(|s| {
            if s.description.is_empty() {
                format!("/{}", s.name)
            } else {
                format!("/{} — {}", s.name, s.description)
            }
        })
        .collect();
    let hooks = discover_hooks_with_home(project_root, home_dir, rules);
    let mut meta_lines = Vec::new();
    if !project_skills.is_empty() {
        meta_lines.push(format!(
            "Project skills (load via use_skill before writing): {}",
            project_skills.join(" | ")
        ));
    }
    if !hooks.is_empty() {
        let ss = hooks.iter().filter(|h| h.event == HookEvent::SessionStart).count();
        let pre = hooks.iter().filter(|h| h.event == HookEvent::PreToolUse).count();
        let post = hooks.iter().filter(|h| h.event == HookEvent::PostToolUse).count();
        let ups = hooks.iter().filter(|h| h.event == HookEvent::UserPromptSubmit).count();
        let mut hparts = Vec::new();
        if ss > 0 {
            hparts.push(format!("SessionStart={ss}"));
        }
        if pre > 0 {
            hparts.push(format!("PreToolUse={pre}"));
        }
        if post > 0 {
            hparts.push(format!("PostToolUse={post}"));
        }
        if ups > 0 {
            hparts.push(format!("UserPromptSubmit={ups}"));
        }
        meta_lines.push(format!("Active harness hooks: {}", hparts.join(", ")));
    }
    if let Some(guidance) = browser_agent_guidance.map(str::trim).filter(|s| !s.is_empty()) {
        meta_lines.push(guidance.to_string());
    }
    if !meta_lines.is_empty() {
        push_section("rebound-mcp auto-detected harness", &meta_lines.join("\n"), 3600);
    }

    // 2. Claude conversation startup hooks (SessionStart + UserPromptSubmit)
    if rules.auto_discover_hooks {
        let ss_outputs =
            run_session_start_hooks_with_home(rules, project_root, home_dir, session_id, deadline)
                .await;
        if !ss_outputs.is_empty() {
            push_section("SessionStart hooks", &ss_outputs.join("\n---\n"), 1800);
        }
        let ups_outputs =
            run_user_prompt_submit_hooks_with_home(rules, project_root, home_dir, session_id, deadline)
                .await;
        if !ups_outputs.is_empty() {
            push_section("UserPromptSubmit hooks", &ups_outputs.join("\n---\n"), 2000);
        }
    }

    // 3. Project instruction files (Claude-native hierarchy: root, .claude/, CLAUDE.local.md, AGENTS.md, + 1-level @import)
    let claude_excludes = load_claude_md_excludes(home_dir);
    let mut included_files: HashSet<String> = HashSet::new();
    let mut pending_imports: Vec<String> = Vec::new();
    let doc_candidates = [
        (".claude/rappel.md", 800usize),
        ("AGENTS.md", 4200usize),
        ("CLAUDE.md", 3200usize),
        (".claude/CLAUDE.md", 2400usize),
        ("CLAUDE.local.md", 1600usize),
        (".claude/CLAUDE.local.md", 1600usize),
        ("GEMINI.md", 3200usize),
        (".cursorrules", 2000usize),
        (".github/copilot-instructions.md", 2000usize),
    ];
    for (rel, cap) in doc_candidates {
        let full_p = project_root.join(rel);
        if is_excluded_claude_md(&full_p, &claude_excludes) {
            continue;
        }
        let Some(txt) = read_safe_project_doc(project_root, rel, rules) else {
            continue;
        };
        let imports = extract_at_imports(&txt);
        // Skip wrapper files that only contain `@AGENTS.md` when AGENTS.md is already included.
        let non_import_lines = txt
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('@') && !l.starts_with("<!--"))
            .count();
        if non_import_lines == 0 && imports.iter().all(|imp| included_files.contains(&imp.to_ascii_lowercase())) {
            continue;
        }
        included_files.insert(rel.to_ascii_lowercase());
        for imp in imports {
            if !included_files.contains(&imp.to_ascii_lowercase()) {
                pending_imports.push(imp);
            }
        }
        push_section(rel, &txt, cap);
    }

    // 3b. Modular Claude rules (.claude/rules/*.md)
    for rule_file in collect_rules_dir_files(&project_root.join(".claude/rules"), 8) {
        if is_excluded_claude_md(&rule_file, &claude_excludes) {
            continue;
        }
        let rel = rule_file
            .strip_prefix(project_root)
            .unwrap_or(&rule_file)
            .to_string_lossy()
            .replace('\\', "/");
        if let Some(txt) = read_safe_project_doc(project_root, &rel, rules) {
            push_section(&rel, &txt, 1000);
        }
    }

    // 3c. Ancestor workspace instructions (mirrors Claude Code walking up parent directories)
    {
        let mut ancestors = Vec::new();
        let mut cur_anc = project_root.parent();
        for _ in 0..4 {
            let Some(anc) = cur_anc else { break };
            if is_ancestor_stop_dir(anc, home_dir) {
                break;
            }
            ancestors.push(anc.to_path_buf());
            cur_anc = anc.parent();
        }
        for anc in ancestors {
            for rel in ["CLAUDE.md", ".claude/CLAUDE.md", "CLAUDE.local.md"] {
                let p = anc.join(rel);
                if !p.is_file() || is_excluded_claude_md(&p, &claude_excludes) {
                    continue;
                }
                let fstr = display_path(&p);
                if is_path_blocked_by_rules(rules, &fstr, &p) {
                    continue;
                }
                if let Ok(txt) = fs::read_to_string(&p) {
                    if !txt.trim().is_empty() {
                        push_section(&format!("ancestor:{fstr}"), &txt, 1200);
                    }
                }
            }
        }
    }

    // 4. Local @imports referenced by AGENTS.md / CLAUDE.md (e.g. @NEXT_SESSION.md)
    for imp in pending_imports {
        let key = imp.to_ascii_lowercase();
        if !included_files.insert(key) {
            continue;
        }
        if let Some(txt) = read_safe_project_doc(project_root, &imp, rules) {
            push_section(&imp, &txt, 2200);
        }
    }

    // 4b. Claude native per-project Auto-Memory (~/.claude/projects/<encoded>/memory/MEMORY.md)
    if let Some(home) = home_dir {
        let proj_key = encode_claude_project_key(project_root);
        let mem_path = home.join(".claude").join("projects").join(&proj_key).join("memory").join("MEMORY.md");
        if mem_path.is_file() && !is_excluded_claude_md(&mem_path, &claude_excludes) {
            let fstr = display_path(&mem_path);
            if !is_path_blocked_by_rules(rules, &fstr, &mem_path) {
                if let Ok(txt) = fs::read_to_string(&mem_path) {
                    if !txt.trim().is_empty() {
                        push_section(&format!("~/.claude/projects/{proj_key}/memory/MEMORY.md"), &txt, 1400);
                    }
                }
            }
        }
    }

    // 5. Configured instructionsFile & extraInstructions (deduplicated against already-loaded project docs)
    if !rules.instructions_file.is_empty() {
        let expanded = expand_env_vars(&rules.instructions_file);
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
        let norm_rel = resolved
            .strip_prefix(project_root)
            .ok()
            .map(|r| r.to_string_lossy().replace('\\', "/").to_ascii_lowercase())
            .unwrap_or_else(|| expanded.replace('\\', "/").to_ascii_lowercase());
        if !included_files.contains(&norm_rel) {
            if let Ok(txt) = fs::read_to_string(&resolved) {
                included_files.insert(norm_rel);
                push_section("rules.instructionsFile", &txt, 1800);
            }
        }
    }
    if !rules.extra_instructions.is_empty() {
        push_section("rules.extraInstructions", &rules.extra_instructions, 1500);
    }

    // 6. Global user instructions (~/.claude/CLAUDE.md or fallback ~/.gemini/GEMINI.md) if budget remains
    if let Some(home) = home_dir {
        for (rel, label) in [
            (".claude/CLAUDE.md", "~/.claude/CLAUDE.md"),
            (".gemini/GEMINI.md", "~/.gemini/GEMINI.md"),
        ] {
            let p = home.join(rel);
            if p.is_file() {
                let fstr = display_path(&p);
                if !is_path_blocked_by_rules(rules, &fstr, &p) {
                    if let Ok(txt) = fs::read_to_string(&p) {
                        if !txt.trim().is_empty() {
                            push_section(label, &txt, 1500);
                            break;
                        }
                    }
                }
            }
        }
    }

    if sections.is_empty() {
        return None;
    }
    Some(format!(
        "[rebound-mcp session context — auto-detected project rules & hooks]\n{}\n[/rebound-mcp session context]",
        sections.join("\n\n")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matcher_matches_claude_regex_and_wildcards() {
        assert!(matcher_matches_tool("", "Read"));
        assert!(matcher_matches_tool("*", "Write"));
        assert!(matcher_matches_tool(".*", "Bash"));
        assert!(matcher_matches_tool("Edit|Write|NotebookEdit", "Edit"));
        assert!(matcher_matches_tool("Edit|Write|NotebookEdit", "Write"));
        assert!(!matcher_matches_tool("Edit|Write|NotebookEdit", "Read"));
        assert!(matcher_matches_tool("Read|Bash|mcp__.*", "mcp__demo__ping"));
        assert!(!matcher_matches_tool("Read|Bash|mcp__.*", "Write"));
    }

    #[test]
    fn a_hook_on_mcp_tools_also_hears_the_tools_of_rebound() {
        let mcp = "Read|Bash|mcp__.*";
        assert_eq!(heard_as(mcp, "web_agent_sessions").as_deref(), Some("mcp__rebound__web_agent_sessions"));
        assert_eq!(heard_as("web_agent_sessions", "web_agent_sessions").as_deref(), Some("web_agent_sessions"));
        assert_eq!(heard_as(mcp, "mcp__demo__ping").as_deref(), Some("mcp__demo__ping"));
        assert_eq!(heard_as(mcp, "Bash").as_deref(), Some("Bash"));
        assert_eq!(heard_as(mcp, "Write"), None);
        assert_eq!(heard_as("Edit|Write", "browser_upload"), None);
    }

    #[test]
    fn discovers_project_and_global_hooks_deduplicates_and_respects_toggle() {
        let tmp = std::env::temp_dir().join(format!(
            "rebound-hooks-test-{}",
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let proj = tmp.join("proj");
        let home = tmp.join("home");
        fs::create_dir_all(proj.join(".claude")).unwrap();
        fs::create_dir_all(home.join(".claude")).unwrap();

        fs::write(
            proj.join(".claude/settings.json"),
            json!({
                "hooks": {
                    "PreToolUse": [{
                        "matcher": "Edit|Write",
                        "hooks": [{ "type": "command", "command": "echo proj-guard", "timeout": 8 }]
                    }],
                    "UserPromptSubmit": [{
                        "hooks": [{ "type": "command", "command": "echo shared-reminder" }]
                    }]
                }
            })
            .to_string(),
        )
        .unwrap();

        fs::write(
            home.join(".claude/settings.json"),
            json!({
                "hooks": {
                    "UserPromptSubmit": [{
                        "hooks": [{ "type": "command", "command": "echo shared-reminder" }]
                    }],
                    "PostToolUse": [{
                        "matcher": "Edit|Write",
                        "hooks": [{ "type": "command", "command": "echo global-post" }]
                    }]
                }
            })
            .to_string(),
        )
        .unwrap();

        let mut rules = RulesConfig::default();
        rules.pre_tool_hook = "echo manual-pre".to_string();
        let hooks = discover_hooks_with_home(&proj, Some(&home), &rules);
        assert_eq!(
            hooks.iter().filter(|h| h.event == HookEvent::PreToolUse).count(),
            2
        );
        assert_eq!(
            hooks.iter().filter(|h| h.event == HookEvent::PostToolUse).count(),
            1
        );
        assert_eq!(
            hooks
                .iter()
                .filter(|h| h.event == HookEvent::UserPromptSubmit)
                .count(),
            1,
            "duplicate UserPromptSubmit command across project and global must be deduplicated"
        );

        // Manual mode: autoDiscoverHooks = false keeps only explicit preToolHook/postToolHook
        rules.auto_discover_hooks = false;
        let manual = discover_hooks_with_home(&proj, Some(&home), &rules);
        assert_eq!(manual.len(), 1);
        assert_eq!(manual[0].command, "echo manual-pre");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn session_context_collects_agents_imports_and_respects_toggle() {
        let tmp = std::env::temp_dir().join(format!(
            "rebound-ctx-test-{}",
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let proj = tmp.join("proj");
        let home = tmp.join("home");
        fs::create_dir_all(proj.join(".claude/skills/regles-projet")).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::write(proj.join("AGENTS.md"), "# Rules\n@NEXT_SESSION.md\nAlways verify.").unwrap();
        fs::write(proj.join("CLAUDE.md"), "@AGENTS.md\n").unwrap();
        fs::write(proj.join("NEXT_SESSION.md"), "Current state: v3.29.0 ready.").unwrap();
        fs::write(
            proj.join(".claude/skills/regles-projet/SKILL.md"),
            "---\nname: regles-projet\ndescription: Project traps\n---\nBody",
        )
        .unwrap();

        let mut rules = RulesConfig::default();
        let ro = HashMap::new();
        let dl = Instant::now() + Duration::from_secs(5);
        let ctx = build_session_context_with_home(&proj, Some(&home), &ro, &rules, "s-test", dl, None)
            .await
            .expect("context should be built");
        assert!(ctx.contains("AGENTS.md"));
        assert!(ctx.contains("Always verify."));
        assert!(ctx.contains("NEXT_SESSION.md"));
        assert!(ctx.contains("v3.29.0 ready."));
        assert!(ctx.contains("/regles-projet"));
        assert!(!ctx.contains("--- CLAUDE.md ---"), "wrapper CLAUDE.md with only @AGENTS.md must not duplicate");

        let guidance = "Browser-based multi-agent invocation (browser rights active): use web_agent_sessions.";
        let ctx_with_browser = build_session_context_with_home(
            &proj,
            Some(&home),
            &ro,
            &rules,
            "s-test",
            dl,
            Some(guidance),
        )
        .await
        .expect("context with browser guidance should be built");
        assert!(
            ctx_with_browser.contains("Browser-based multi-agent invocation")
                && ctx_with_browser.contains("web_agent_sessions"),
            "session context must include browser-agent guidance when provided: {ctx_with_browser}"
        );

        rules.auto_inject_project_context = false;
        let off = build_session_context_with_home(&proj, Some(&home), &ro, &rules, "s-test", dl, Some(guidance)).await;
        assert!(off.is_none());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn skill_md_path_detection_works() {
        assert_eq!(
            skill_name_from_skill_md_path(Path::new("D:/proj/.claude/skills/regles-projet/SKILL.md")).as_deref(),
            Some("regles-projet")
        );
        assert_eq!(
            skill_name_from_skill_md_path(Path::new("D:/proj/README.md")),
            None
        );
    }

    #[tokio::test]
    async fn claude_native_hierarchy_discovers_session_start_rules_ancestors_and_memory() {
        let tmp = std::env::temp_dir().join(format!(
            "rebound-claude-hier-{}",
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let workspace = tmp.join("workspace");
        let proj = workspace.join("my-app");
        let home = tmp.join("home");
        fs::create_dir_all(workspace.join(".claude")).unwrap();
        fs::create_dir_all(proj.join(".claude/rules")).unwrap();
        let proj_key = encode_claude_project_key(&proj);
        fs::create_dir_all(home.join(".claude/projects").join(&proj_key).join("memory")).unwrap();

        fs::write(workspace.join("CLAUDE.md"), "Workspace ancestor invariant.").unwrap();
        fs::write(
            workspace.join(".claude/settings.json"),
            json!({
                "hooks": {
                    "SessionStart": [{
                        "hooks": [{ "type": "command", "command": "echo session-boot-ok" }]
                    }]
                }
            })
            .to_string(),
        )
        .unwrap();
        fs::write(proj.join("CLAUDE.local.md"), "Local personal override.").unwrap();
        fs::write(proj.join(".claude/rules/style.md"), "Always keep diffs minimal.").unwrap();
        fs::write(
            home.join(".claude/projects").join(&proj_key).join("memory/MEMORY.md"),
            "Remembered user preference: prefer Rust.",
        )
        .unwrap();

        let rules = RulesConfig::default();
        let hooks = discover_hooks_with_home(&proj, Some(&home), &rules);
        assert!(
            hooks.iter().any(|h| h.event == HookEvent::SessionStart && h.command == "echo session-boot-ok"),
            "must discover SessionStart hook from ancestor workspace"
        );

        let ro = HashMap::new();
        let dl = Instant::now() + Duration::from_secs(5);
        let ctx = build_session_context_with_home(&proj, Some(&home), &ro, &rules, "s-hier", dl, None)
            .await
            .expect("hierarchical context should be built");
        assert!(ctx.contains("SessionStart=1"), "meta must report SessionStart hook: {ctx}");
        assert!(ctx.contains("session-boot-ok"), "SessionStart stdout must be injected: {ctx}");
        assert!(ctx.contains("Workspace ancestor invariant."), "ancestor CLAUDE.md must load: {ctx}");
        assert!(ctx.contains("Local personal override."), "CLAUDE.local.md must load: {ctx}");
        assert!(ctx.contains("Always keep diffs minimal."), ".claude/rules/*.md must load: {ctx}");
        assert!(ctx.contains("Remembered user preference: prefer Rust."), "Claude auto-memory MEMORY.md must load: {ctx}");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn pooled_sessions_receive_recently_loaded_skill_even_when_non_empty() {
        let s1 = format!("pool-s1-{}", crate::config::random_hex(6));
        let s2 = format!("pool-s2-{}", crate::config::random_hex(6));
        register_session_client(&s1, "Gemini Pooled Test");
        register_session_client(&s2, "Gemini Pooled Test");
        // Seed s2 as an already-active non-empty transcript BEFORE the skill is loaded on s1.
        record_transcript_tool_use(&s2, "Bash", &json!({ "command": "echo hi" }));
        // Load skill on s1.
        record_transcript_tool_use(
            &s1,
            "Skill",
            &json!({ "skill": "regles-projet-test", "path": "SKILL.md" }),
        );
        // Ensure s2 now receives the recently loaded skill line from the same client key.
        let p2 = ensure_session_transcript(&s2).expect("s2 transcript");
        let txt2 = fs::read_to_string(&p2).unwrap_or_default();
        assert!(
            txt2.contains("\"skill\":\"regles-projet-test\""),
            "expected pooled session transcript to receive skill loaded on sibling session: {txt2}"
        );
        cleanup_session_transcript(&s1);
        cleanup_session_transcript(&s2);
    }
}
