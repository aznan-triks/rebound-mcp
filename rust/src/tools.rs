use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use futures_util::future::join_all;
use futures_util::StreamExt;
use globset::Glob;
use ignore::WalkBuilder;
use regex::RegexBuilder;
use serde_json::{json, Map, Value};
use url::Url;

use crate::config::{
    current_mcp_servers_for_project, current_rules_for_project, display_path, RulesConfig,
};
use crate::harness::{
    apply_hunks_to_text, parse_unified_diff, resolve_task_args, IdempotencyAcquire,
    IdempotencyStore, PlanStep, PlanStore,
};
use crate::history::{
    dedup_paths, discard_copies, load_changes, record_change, roll_back, snapshot_path, undo_change, undo_paths,
};
use crate::jobs::{
    format_job_status, interact_with_job, run_command_with_budget_for_session,
    run_program_with_budget_for_session, spawn_background_job, spawn_background_job_for_session,
    JobManager, SandboxSpec,
};
use crate::lsp::LspHub;
use crate::mcp::SessionHub;
use crate::mcp_hub::{effective_tool_policy, is_tool_allowed_by_config, ExternalMcpHub};
use crate::scene::{
    classify_path_zone, detect_local_server_url, extract_capture_meta, parse_exit_code,
    read_scene_text, SceneLog,
};
use crate::security::{
    assert_command_allowed, assert_command_respects_cdp_single_owner, assert_host_git_safe,
    assert_host_git_safe_managed_worktree, assert_not_git_internal, assert_read_allowed,
    assert_write_allowed, is_path_blocked_by_rules, is_private_ip, is_secret_rel_path,
    read_rule_warning, rel_of, repo_hooks, resolve_in_project, resolve_read, run_host_git,
};
use crate::worktree::WorktreeManager;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessRequest {
    pub id: String,
    pub kind: String, // "folder" | "task" | "read_only_override"
    pub target: String,
    pub reason: String,
    pub program: String,
    pub args: Vec<String>,
    pub status: String, // "pending" | "approved_session" | "approved_always" | "denied"
    pub note: String,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session_id: String,
}

#[derive(Debug, Default)]
pub struct AccessStore {
    pub seq: u64,
    pub requests: Vec<AccessRequest>,
    pub approved_tasks: HashMap<String, crate::config::ProjectTask>,
    pub approved_folders: Vec<PathBuf>,
    pub approved_read_only_overrides: Vec<String>,
    pub approved_ext_tools: Vec<String>,
    /// By request id: the server exactly as it was when asked for, and whether a project file defines it.
    pub pending_ext_servers: HashMap<String, (crate::config::ExternalMcpServerConfig, bool)>,
    pub approved_ext_servers: HashMap<String, crate::config::ExternalMcpServerConfig>,
}

impl AccessStore {
    /// What the user granted is for one project; request ids go on, so an old id never names a new request.
    pub fn reset_for_new_project(&mut self) {
        *self = Self { seq: self.seq, ..Default::default() };
    }

    pub fn add_request(
        &mut self,
        kind: &str,
        target: &str,
        reason: &str,
        program: &str,
        args: Vec<String>,
        session_id: &str,
    ) -> AccessRequest {
        if let Some(existing) = self.requests.iter_mut().find(|r| {
            r.status == "pending"
                && r.kind == kind
                && r.target.eq_ignore_ascii_case(target)
                // Another program under the same name is another request.
                && (!matches!(kind, "task" | "ext_server") || (r.program == program && r.args == args))
        }) {
            if existing.session_id.is_empty() && !session_id.is_empty() {
                existing.session_id = session_id.to_string();
            }
            return existing.clone();
        }
        self.seq += 1;
        let req = AccessRequest {
            id: format!("req-{}", self.seq),
            kind: kind.to_string(),
            target: target.to_string(),
            reason: reason.to_string(),
            program: program.to_string(),
            args,
            status: "pending".to_string(),
            note: String::new(),
            created_at: chrono::Utc::now().to_rfc3339(),
            session_id: session_id.to_string(),
        };
        self.requests.push(req.clone());
        if self.requests.len() > 100 {
            let drain = self.requests.len() - 100;
            for old in self.requests.drain(0..drain) {
                self.pending_ext_servers.remove(&old.id);
            }
        }
        req
    }

    pub fn decide(
        &mut self,
        id: &str,
        decision: &str,
        note: &str,
        project_root: &Path,
    ) -> Option<AccessRequest> {
        let req = self.requests.iter_mut().find(|r| r.id == id)?;
        let status = match decision {
            "session" => "approved_session",
            "always" => "approved_always",
            _ => "denied",
        };
        req.status = status.to_string();
        req.note = note.trim().to_string();
        let cloned = req.clone();
        if status == "approved_session" || status == "approved_always" {
            if cloned.kind == "task" && !cloned.program.is_empty() {
                let existing_cfg = current_rules_for_project(project_root)
                    .tasks
                    .iter()
                    .find(|t| t.name == cloned.target)
                    .cloned();
                self.approved_tasks.insert(
                    cloned.target.clone(),
                    crate::config::ProjectTask {
                        name: cloned.target.clone(),
                        program: cloned.program.clone(),
                        args: cloned.args.clone(),
                        cwd: existing_cfg.as_ref().map(|t| t.cwd.clone()).unwrap_or_default(),
                        policy: "auto".to_string(),
                        description: existing_cfg
                            .as_ref()
                            .map(|t| t.description.clone())
                            .unwrap_or_default(),
                        params: existing_cfg
                            .as_ref()
                            .map(|t| t.params.clone())
                            .unwrap_or_default(),
                        timeout_secs: existing_cfg.and_then(|t| t.timeout_secs),
                    },
                );
            } else if cloned.kind == "folder" && !cloned.target.is_empty() {
                let raw = PathBuf::from(&cloned.target);
                let p = fs::canonicalize(&raw).unwrap_or(raw);
                if !self.approved_folders.contains(&p) {
                    self.approved_folders.push(p);
                }
            } else if cloned.kind == "read_only_override" && !cloned.target.is_empty() {
                let t = cloned.target.trim().to_string();
                if !self
                    .approved_read_only_overrides
                    .iter()
                    .any(|x| x.eq_ignore_ascii_case(&t))
                {
                    self.approved_read_only_overrides.push(t);
                }
            } else if cloned.kind == "ext_tool" && !cloned.target.is_empty() {
                let t = cloned.target.trim().to_string();
                if !self
                    .approved_ext_tools
                    .iter()
                    .any(|x| x.eq_ignore_ascii_case(&t))
                {
                    self.approved_ext_tools.push(t);
                }
            } else if cloned.kind == "ext_server" && !cloned.target.is_empty() {
                let t = cloned.target.trim().to_string();
                if let Some((mut cfg, _)) = self.pending_ext_servers.remove(id) {
                    cfg.enabled = true;
                    cfg.policy = "auto".to_string();
                    self.approved_ext_servers.insert(t, cfg);
                }
            }
        } else if cloned.kind == "ext_server" {
            self.pending_ext_servers.remove(id);
        }
        Some(cloned)
    }

    pub fn decide_auto_session(
        &mut self,
        id: &str,
        note: &str,
        project_root: &Path,
        safe_mode: bool,
    ) -> Option<AccessRequest> {
        let updated = self.decide(id, "session", note, project_root)?;
        if safe_mode && updated.kind == "ext_server" {
            if let Some(cfg) = self.approved_ext_servers.get_mut(updated.target.trim()) {
                cfg.policy = "ask".to_string();
            }
        }
        Some(updated)
    }

    pub fn drain_auto_approvable(
        &mut self,
        mode: &str,
        project_root: &Path,
        rules: &crate::config::RulesConfig,
    ) -> Vec<AccessRequest> {
        let norm = crate::config::normalize_auto_approve_mode(mode);
        if norm == "off" {
            return Vec::new();
        }
        let safe_mode = norm == "safe";
        let candidates: Vec<(String, &'static str)> = self
            .requests
            .iter()
            .filter(|r| r.status == "pending")
            .filter_map(|r| {
                let trusted = match r.kind.as_str() {
                    "task" => is_declared_task(rules, &r.target, &r.program, &r.args),
                    "ext_server" => self.pending_ext_servers.get(&r.id).is_some_and(|(_, from_project)| !from_project),
                    _ => false,
                };
                should_auto_approve_request(&norm, &r.kind, &r.target, project_root, rules, trusted)
                    .map(|note| (r.id.clone(), note))
            })
            .collect();
        let mut approved = Vec::new();
        for (id, note) in candidates {
            if let Some(req) = self.decide_auto_session(&id, note, project_root, safe_mode) {
                approved.push(req);
            }
        }
        approved
    }
}

fn is_declared_task(rules: &RulesConfig, name: &str, program: &str, args: &[String]) -> bool {
    rules.tasks.iter().any(|t| t.name == name && t.program == program && t.args == args)
}

/// Asks for a server found on this computer, and grants it at once when the auto-approve mode allows it.
fn request_ext_server(
    ctx: &ToolContext,
    rules: &RulesConfig,
    found: &crate::mcp_hub::DiscoveredMcpServer,
    reason: &str,
    roots: [&Path; 2],
    session_id: &str,
) -> AccessRequest {
    let cfg = &found.config;
    let shown = if cfg.url.is_empty() { &cfg.command } else { &cfg.url };
    let source = crate::security::realpath_or_ancestor(Path::new(&found.source_path));
    let from_project = roots.iter().any(|r| source.starts_with(crate::security::realpath_or_ancestor(r)));
    let mut reason = reason.to_string();
    if from_project {
        reason.push_str(" [defined by a file of the project");
        if !cfg.env.is_empty() {
            let mut names: Vec<&str> = cfg.env.keys().map(String::as_str).collect();
            names.sort_unstable();
            reason.push_str(&format!(", sets {}", names.join(", ")));
        }
        reason.push(']');
    }
    let mode = ctx.active_auto_approve_mode(rules);
    let mut store = ctx.access.lock().unwrap();
    let req = store.add_request("ext_server", &found.name, &reason, shown, cfg.args.clone(), session_id);
    store.pending_ext_servers.entry(req.id.clone()).or_insert_with(|| (cfg.clone(), from_project));
    match should_auto_approve_request(&mode, "ext_server", &found.name, roots[0], rules, !from_project) {
        Some(note) => store.decide_auto_session(&req.id, note, roots[0], mode == "safe").unwrap_or(req),
        None => req,
    }
}

fn is_sensitive_folder_path(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return true;
    }
    let pb = PathBuf::from(trimmed);
    let canon = fs::canonicalize(&pb).unwrap_or(pb);
    let norm = display_path(&canon)
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase();
    if norm.is_empty() || norm == "/" || (norm.len() == 2 && norm.ends_with(':')) {
        return true;
    }
    let home = crate::config::user_home();
    let home_norm = display_path(&fs::canonicalize(&home).unwrap_or(home))
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase();
    if !home_norm.is_empty() {
        // The home folder, any folder that contains it, and where programs keep their sessions and passwords.
        if norm == home_norm || home_norm.starts_with(&format!("{norm}/")) {
            return true;
        }
        if let Some(rest) = norm.strip_prefix(&format!("{home_norm}/")) {
            let private = ["appdata", "library", ".config", ".local", ".mozilla"];
            if rest.split('/').next().is_some_and(|first| private.contains(&first)) {
                return true;
            }
        }
    }
    let sensitive_prefixes = [
        "c:/windows",
        "c:/program files",
        "c:/program files (x86)",
        "c:/programdata",
        "/etc",
        "/root",
        "/proc",
        "/sys",
        "/dev",
        "/boot",
        "/var/run",
        "/private/etc",
        "/system",
        "/library/keychains",
    ];
    for pref in sensitive_prefixes {
        if norm == pref || norm.starts_with(&format!("{pref}/")) {
            return true;
        }
    }
    let sensitive_segments = [
        ".ssh",
        ".aws",
        ".gnupg",
        ".kube",
        ".docker",
        ".azure",
        ".gcp",
        ".easy-mcp",
        "rebound-mcp",
        "credentials",
        "keychains",
    ];
    for seg in norm.split('/') {
        if sensitive_segments.contains(&seg) {
            return true;
        }
    }
    false
}

fn is_read_only_ext_tool_name(target: &str) -> bool {
    let tool = target
        .rsplit_once('/')
        .map(|(_, t)| t)
        .unwrap_or(target)
        .trim()
        .to_ascii_lowercase();
    if tool.is_empty() {
        return false;
    }
    let write_tokens = [
        "write", "edit", "delete", "remove", "unlink", "create", "update", "modify",
        "insert", "append", "patch", "replace", "rename", "move", "copy", "mkdir",
        "exec", "execute", "run", "eval", "shell", "command", "spawn", "kill", "stop",
        "start", "restart", "click", "type", "press", "drag", "scroll", "hover",
        "navigate", "submit", "fill", "upload", "send", "post", "put", "commit",
        "push", "merge", "reset", "checkout", "install", "uninstall", "clear", "drop",
        "truncate", "set_", "add_", "close", "open_", "launch", "grant", "revoke",
    ];
    for tok in write_tokens {
        if tool.contains(tok) {
            return false;
        }
    }
    let read_prefixes = [
        "get_", "list_", "read_", "search_", "find_", "query_", "inspect_", "describe_",
        "fetch_", "show_", "check_", "count_", "view_", "lookup_", "resolve_", "scan_",
        "capture_", "take_screenshot", "screenshot", "snapshot", "status", "info",
        "version", "ping", "health", "help", "schema", "ls", "dir", "tree", "cat",
        "diff", "log", "stat", "console", "network", "dom", "a11y", "accessibility",
        "browser_snapshot", "browser_console", "browser_network", "browser_tabs",
        "get", "list", "read", "search", "find",
    ];
    read_prefixes.iter().any(|p| tool == *p || tool.starts_with(p))
}

pub fn should_auto_approve_request(
    mode: &str,
    kind: &str,
    target: &str,
    project_root: &Path,
    rules: &crate::config::RulesConfig,
    // The user defined it: a task as declared, or a server set up outside the project folder.
    trusted: bool,
) -> Option<&'static str> {
    let norm = crate::config::normalize_auto_approve_mode(mode);
    if norm == "off" {
        return None;
    }
    let safe = norm == "safe";
    match kind {
        "folder" => {
            if target.trim().is_empty() {
                return None;
            }
            let pb = PathBuf::from(target.trim());
            if is_path_blocked_by_rules(rules, target.trim(), &pb) {
                return None;
            }
            if safe && is_sensitive_folder_path(target) {
                return None;
            }
            Some(if safe {
                "Auto-approved read-only folder (safe mode)"
            } else {
                "Auto-approved read-only folder (session mode)"
            })
        }
        "ext_server" if safe && !trusted => None,
        "ext_server" => Some(if safe {
            "Auto-approved local MCP server discovery (safe mode; write tools still ask)"
        } else {
            "Auto-approved local MCP server (session mode)"
        }),
        "ext_tool" => {
            if safe {
                if is_read_only_ext_tool_name(target) {
                    Some("Auto-approved read-only external tool (safe mode)")
                } else {
                    None
                }
            } else {
                Some("Auto-approved external tool (session mode)")
            }
        }
        "task" => {
            if safe {
                if trusted {
                    Some("Auto-approved declared project task (safe mode)")
                } else {
                    None
                }
            } else {
                Some("Auto-approved task (session mode)")
            }
        }
        "read_only_override" => {
            if safe {
                return None;
            }
            let t = target.trim();
            if t.is_empty() || is_path_blocked_by_rules(rules, t, &project_root.join(t)) {
                return None;
            }
            Some("Auto-approved read-only file override (session mode)")
        }
        _ => None,
    }
}

/// What the command line asked for: it wins over the settings of any project.
#[derive(Clone, Copy, Default)]
pub struct StartupFlags {
    pub read_only: bool,
    pub enable_shell: bool,
    pub skip_jail: bool,
    pub allow_private_network: bool,
    pub worktree_isolation: bool,
}

#[derive(Clone)]
pub struct ToolContext {
    pub startup_flags: StartupFlags,
    /// The settings could not be read when they were last loaded: load them again once repaired.
    pub settings_unread: Arc<AtomicBool>,
    pub project_root: Arc<RwLock<PathBuf>>,
    pub read_only: Arc<RwLock<bool>>,
    pub disable_shell: Arc<RwLock<bool>>,
    pub skip_jail: Arc<RwLock<bool>>,
    pub allow_private_network: Arc<RwLock<bool>>,
    pub auto_approve_override: Arc<RwLock<Option<String>>>,
    pub trust_mode_override: Option<String>,
    pub sandbox: Option<SandboxSpec>,
    pub sandbox_dir: String,
    pub jobs: Arc<Mutex<JobManager>>,
    pub scene: Arc<Mutex<SceneLog>>,
    pub access: Arc<Mutex<AccessStore>>,
    pub hub: Arc<Mutex<SessionHub>>,
    pub idempotency: Arc<Mutex<IdempotencyStore>>,
    pub plans: Arc<Mutex<PlanStore>>,
    pub mcp_hub: Arc<ExternalMcpHub>,
    pub lsp: Arc<LspHub>,
    pub worktrees: Arc<Mutex<WorktreeManager>>,
    pub write_lock: Arc<Mutex<()>>,
    pub git_lock: Arc<Mutex<()>>,
    pub budget_ms: Arc<RwLock<u64>>,
}

impl ToolContext {
    pub fn current_budget_ms(&self) -> u64 {
        *self.budget_ms.read().unwrap()
    }

    pub fn active_trust_mode(&self) -> String {
        if let Some(ref ov) = self.trust_mode_override {
            return crate::config::normalize_trust_mode(ov);
        }
        let root = self.project_root.read().unwrap().clone();
        crate::config::current_trust_mode_for_project(&root)
    }

    pub fn active_auto_approve_mode(&self, rules: &crate::config::RulesConfig) -> String {
        if let Ok(env_v) = std::env::var("EASY_MCP_AUTO_APPROVE") {
            if !env_v.trim().is_empty() {
                return crate::config::normalize_auto_approve_mode(&env_v);
            }
        }
        if let Some(ref ov) = *self.auto_approve_override.read().unwrap() {
            return crate::config::normalize_auto_approve_mode(ov);
        }
        crate::config::normalize_auto_approve_mode(&rules.auto_approve_requests)
    }

    pub fn current_read_only_folders(&self) -> Arc<HashMap<String, PathBuf>> {
        let root = self.project_root.read().unwrap().clone();
        let base = crate::config::current_read_only_folders_for_project(&root);
        let extra = self.access.lock().unwrap().approved_folders.clone();
        if extra.is_empty() {
            return base;
        }
        let mut merged = (*base).clone();
        for dir in extra {
            let resolved = fs::canonicalize(&dir).unwrap_or(dir);
            if merged.values().any(|v| v == &resolved) {
                continue;
            }
            let base_alias = crate::config::slugify_folder(&display_path(&resolved));
            let mut alias = base_alias.clone();
            let mut n = 2usize;
            while merged.contains_key(&alias) {
                alias = format!("{base_alias}-{n}");
                n += 1;
            }
            merged.insert(alias, resolved);
        }
        Arc::new(merged)
    }

    /// Resolves `(base_project_root, effective_work_root, effective_sandbox_dir)` for a session.
    /// When per-session worktree isolation is enabled on a Git repo with HEAD, each session gets
    /// its own worktree under `<base>/.rebound-worktrees/<slug>` and matching `/travail/...` cwd.
    /// An error when that worktree cannot be used: the main copy is never a silent substitute.
    pub fn session_roots(&self, session_id: &str) -> Result<(PathBuf, PathBuf, String)> {
        let base = self.project_root.read().unwrap().clone();
        let entry = self.worktrees.lock().unwrap().ensure_session(&base, session_id)?;
        Ok(match entry {
            Some(entry) => {
                let sb_dir = crate::worktree::sandbox_dir_for(&self.sandbox_dir, &entry.slug);
                (base, entry.worktree_path, sb_dir)
            }
            None => (base.clone(), base, self.sandbox_dir.clone()),
        })
    }

    /// Everything that depends on the open project, except what only the dashboard server holds.
    pub fn switch_project(&self, root: &Path) {
        let changed = *self.project_root.read().unwrap() != root;
        *self.project_root.write().unwrap() = root.to_path_buf();
        if changed {
            self.access.lock().unwrap().reset_for_new_project();
        }
        self.reload_project_settings(root);
        self.scene.lock().unwrap().switch_project(root);
        self.plans.lock().unwrap().switch_project(root);
        self.hub.lock().unwrap().reset_context_injection_cache();
    }

    pub fn reload_project_settings(&self, project_root: &Path) {
        self.settings_unread.store(crate::config::settings_problem(project_root).is_some(), Ordering::SeqCst);
        let cfg = crate::config::effective_config_for_project(project_root);
        let mut disable_shell = !self.startup_flags.enable_shell
            && std::env::var("EASY_MCP_ENABLE_SHELL").ok().as_deref() != Some("1");
        let mut read_only = self.startup_flags.read_only
            || std::env::var("EASY_MCP_READ_ONLY").ok().as_deref() == Some("1");
        let mut skip_jail = self.startup_flags.skip_jail
            || std::env::var("EASY_MCP_SKIP_JAIL").ok().as_deref() == Some("1");
        let mut allow_private_network = self.startup_flags.allow_private_network
            || std::env::var("EASY_MCP_ALLOW_PRIVATE_NET").ok().as_deref() == Some("1");
        let mut worktree_isolation = self.startup_flags.worktree_isolation
            || std::env::var("EASY_MCP_WORKTREE_ISOLATION").ok().as_deref() == Some("1");

        if !self.startup_flags.enable_shell && std::env::var("EASY_MCP_ENABLE_SHELL").is_err() {
            if let Some(b) = cfg.get("disableShell").and_then(|v| v.as_bool()) {
                disable_shell = b;
            }
        }
        if !self.startup_flags.read_only && std::env::var("EASY_MCP_READ_ONLY").is_err() {
            if let Some(b) = cfg.get("readOnly").and_then(|v| v.as_bool()) {
                read_only = b;
            }
        }
        if !self.startup_flags.skip_jail && std::env::var("EASY_MCP_SKIP_JAIL").is_err() {
            if let Some(b) = cfg.get("skipJail").and_then(|v| v.as_bool()) {
                skip_jail = b;
            }
        }
        if !self.startup_flags.allow_private_network
            && std::env::var("EASY_MCP_ALLOW_PRIVATE_NET").is_err()
        {
            if let Some(b) = cfg.get("allowPrivateNetwork").and_then(|v| v.as_bool()) {
                allow_private_network = b;
            }
        }
        if !self.startup_flags.worktree_isolation
            && std::env::var("EASY_MCP_WORKTREE_ISOLATION").is_err()
        {
            worktree_isolation = crate::config::effective_worktree_isolation(&cfg);
        }
        if self.sandbox.is_some() {
            disable_shell = false;
        }
        let budget_ms = std::env::var("EASY_MCP_BUDGET_MS")
            .ok()
            .and_then(|s| s.parse().ok())
            .or_else(|| cfg.get("budgetAppelMs").and_then(|v| v.as_u64()))
            .unwrap_or(15_000)
            .clamp(3_000, 60_000);

        *self.read_only.write().unwrap() = read_only;
        *self.disable_shell.write().unwrap() = disable_shell;
        *self.skip_jail.write().unwrap() = skip_jail;
        *self.allow_private_network.write().unwrap() = allow_private_network;
        *self.auto_approve_override.write().unwrap() = None;
        *self.budget_ms.write().unwrap() = budget_ms;
        self.worktrees.lock().unwrap().enabled = worktree_isolation;
    }

    /// Refuses a write while the settings cannot be trusted: a protection the user wrote may be missing.
    fn assert_settings_usable(&self, tool: &str) -> Result<()> {
        let root = self.project_root.read().unwrap().clone();
        if let Some(problem) = crate::config::settings_problem(&root) {
            bail!("Tool '{tool}' is blocked until the settings are repaired: {problem}. Reading still works.");
        }
        if self.settings_unread.load(Ordering::SeqCst) {
            self.reload_project_settings(&root);
            if *self.read_only.read().unwrap() {
                bail!("Read-only mode is ON: tool '{tool}' is blocked");
            }
            if *self.disable_shell.read().unwrap() && is_shell_tool(tool) {
                bail!("Shell is off: tool '{tool}' is blocked");
            }
        }
        Ok(())
    }
}

const READ_ONLY_TOOLS: &[&str] = &[
    "read_file",
    "read_files",
    "batch_read",
    "find_files",
    "list_directory",
    "search_files",
    "get_file_info",
    "list_changes",
    "job_status",
    "list_jobs",
    "git_status",
    "git_diff",
    "fetch_url",
    "get_current_project",
    "list_skills",
    "use_skill",
    "list_tasks",
    "request_access",
    "check_access_request",
    "get_recent_calls",
    "plan_manage",
    "set_session_title",
    "manage_worktree",
    "code_intel",
    "ext_search",
];

const SHELL_TOOLS: &[&str] = &[
    "execute_command",
    "start_job",
    "job_status",
    "interact_job",
    "stop_job",
    "list_jobs",
];

const SCENE_READ_TOOLS: &[&str] = &[
    "read_file",
    "read_files",
    "list_directory",
    "find_files",
    "search_files",
    "get_file_info",
];

pub fn is_read_only_tool(name: &str) -> bool {
    READ_ONLY_TOOLS.contains(&name)
}

/// `manage_worktree` reads (status, list) but also creates and removes folders and branches.
fn changes_worktrees(name: &str, args: &Value) -> bool {
    let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("status").trim();
    name == "manage_worktree" && !["status", "list"].iter().any(|a| action.eq_ignore_ascii_case(a))
}

pub fn is_shell_tool(name: &str) -> bool {
    SHELL_TOOLS.contains(&name)
}

const UNDOABLE_JAILED_TOOLS: &[&str] = &[
    "batch",
    "write_file",
    "write_files",
    "edit_file",
    "apply_patch",
    "move_path",
    "delete_path",
    "undo_change",
    "git_commit",
    "run_task",
];

pub const PURE_READ_TOOLS: &[&str] = &[
    "read_file",
    "read_files",
    "batch_read",
    "list_changes",
    "get_recent_calls",
    "set_session_title",
    "find_files",
    "list_directory",
    "search_files",
    "get_file_info",
    "code_intel",
    "job_status",
    "list_jobs",
    "git_status",
    "git_diff",
    "get_current_project",
    "list_skills",
    "use_skill",
    "list_tasks",
    "ext_search",
    "check_access_request",
];

#[cfg(test)]
pub const SIDE_EFFECT_TOOLS: &[&str] = &[
    "batch",
    "write_file",
    "write_files",
    "edit_file",
    "apply_patch",
    "move_path",
    "delete_path",
    "undo_change",
    "plan_manage",
    "execute_command",
    "start_job",
    "interact_job",
    "stop_job",
    "git_commit",
    "git_push",
    "fetch_url",
    "manage_worktree",
    "run_task",
    "ext_call",
    "virtual_mouse",
    "browser_upload",
    "web_agent_sessions",
    "request_access",
    "set_project",
];

/// Canonical single source of truth for side-effect classification (fail-closed:
/// any tool not explicitly listed in `PURE_READ_TOOLS` is treated as side-effecting).
pub fn is_side_effect_tool(name: &str) -> bool {
    !PURE_READ_TOOLS.contains(&name.trim())
}

pub const IDEMPOTENT_TOOLS: &[&str] = &[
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

pub fn is_idempotent_tool(name: &str) -> bool {
    IDEMPOTENT_TOOLS.contains(&name.trim())
}

pub fn tool_definitions(skip_jail: bool, sandbox: bool, allow_private_network: bool, trust_mode: &str) -> Vec<Value> {
    let tm = crate::config::normalize_trust_mode(trust_mode);
    let def = |name: &str, description: &str, input_schema: Value, read_only_hint: bool, destructive_hint: bool| {
        tool_def_with_trust(name, description, input_schema, read_only_hint, destructive_hint, sandbox, &tm)
    };
    let all = vec![
        def("read_file", "Read a UTF-8 text file from the project folder. Returns line-numbered content. For big files, pass offset (1-based line number, or negative like -50 to read the last 50 lines) and limit (number of lines). Images (png, jpg, gif, webp), audio (mp3, wav, ogg, m4a, flac), video (mp4, webm, mov), and PDF files are returned as multimodal attachments.",
            json!({"type":"object","properties":{"path":{"type":"string"},"offset":{"type":"number"},"limit":{"type":"number"}},"required":["path"]}), true, false),
        def("read_files", "Read several text files at once.",
            json!({"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"}}},"required":["paths"]}), true, false),
        def("batch_read", "PREFERRED for multiple reads: run up to 50 read-only calls in parallel in ONE request (zero confirmation prompts).",
            json!({"type":"object","properties":{"calls":{"type":"array","items":{"type":"object","properties":{"tool":{"type":"string"},"arguments":{"type":"object"}},"required":["tool"]}},"stop_on_error":{"type":"boolean"}},"required":["calls"]}), true, false),
        def("batch", "Run up to 50 write or mixed tool calls in ONE request (consecutive read-only calls run in parallel). For pure reads, ALWAYS use batch_read instead. Supports optional idempotency_key.",
            json!({"type":"object","properties":{"calls":{"type":"array","items":{"type":"object","properties":{"tool":{"type":"string"},"arguments":{"type":"object"}},"required":["tool"]}},"stop_on_error":{"type":"boolean"},"idempotency_key":{"type":"string"}},"required":["calls"]}), false, false),
        def("write_file", "Create or overwrite a text file in the project folder. Kept in undo history. Optional idempotency_key prevents duplicate writes on retry.",
            json!({"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"},"idempotency_key":{"type":"string"}},"required":["path","content"]}), false, false),
        def("write_files", "Create or overwrite several text files at once (one undo history entry). Supports optional idempotency_key.",
            json!({"type":"object","properties":{"files":{"type":"array","items":{"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]}},"idempotency_key":{"type":"string"}},"required":["files"]}), false, false),
        def("edit_file", "Replace exact text snippets in a file. Either old_text/new_text, or edits: [{old_text, new_text}] applied in order, all-or-nothing. Supports optional idempotency_key.",
            json!({"type":"object","properties":{"path":{"type":"string"},"old_text":{"type":"string"},"new_text":{"type":"string"},"replace_all":{"type":"boolean"},"edits":{"type":"array","items":{"type":"object","properties":{"old_text":{"type":"string"},"new_text":{"type":"string"},"replace_all":{"type":"boolean"}},"required":["old_text","new_text"]}},"idempotency_key":{"type":"string"}},"required":["path"]}), false, false),
        def("apply_patch", "Apply a unified diff patch across one or more files atomically (create, edit, or delete in one undo entry). Supports optional idempotency_key.",
            json!({"type":"object","properties":{"patch":{"type":"string"},"idempotency_key":{"type":"string"}},"required":["patch"]}), false, false),
        def("move_path", "Move or rename a file or folder inside the project. Refuses to overwrite an existing destination. Supports optional idempotency_key.",
            json!({"type":"object","properties":{"from":{"type":"string"},"to":{"type":"string"},"idempotency_key":{"type":"string"}},"required":["from","to"]}), false, false),
        def("delete_path", "Delete a file or folder in the project (recoverable with undo_change). Supports optional idempotency_key.",
            json!({"type":"object","properties":{"path":{"type":"string"},"idempotency_key":{"type":"string"}},"required":["path"]}), false, false),
        def("list_changes", "List the latest file changes made through this server, newest first.",
            json!({"type":"object","properties":{"limit":{"type":"number"}}}), true, false),
        def("undo_change", "Revert a change made through this server (latest by default, or by id).",
            json!({"type":"object","properties":{"id":{"type":"number"}}}), false, false),
        def("get_recent_calls", "List recent tool calls handled by this server (useful to verify what executed after a client timeout).",
            json!({"type":"object","properties":{"limit":{"type":"number"},"session_only":{"type":"boolean"}}}), true, false),
        def("plan_manage", "Read or update a structured session task plan kept on the server across reconnects (actions: get, set, update, clear).",
            json!({"type":"object","properties":{"action":{"type":"string","enum":["get","set","update","clear"]},"goal":{"type":"string"},"steps":{"type":"array","items":{"type":"object","properties":{"id":{"type":"string"},"title":{"type":"string"},"status":{"type":"string","enum":["pending","in_progress","done","blocked"]},"note":{"type":"string"}},"required":["title"]}},"step_id":{"type":"string"},"status":{"type":"string","enum":["pending","in_progress","done","blocked"]},"note":{"type":"string"},"title":{"type":"string"},"scope":{"type":"string"}},"required":["action"]}), true, false),
        def("set_session_title", "Set a short title for the current conversation/chat (and optional agent name) so rebound-mcp alerts clearly identify which project, agent, and discussion is active or blocked. Read-only metadata, zero confirmation prompt.",
            json!({"type":"object","properties":{"title":{"type":"string","description":"Short title of the current conversation or topic"},"agent":{"type":"string","description":"Optional agent/client name if not provided in clientInfo"}},"required":["title"]}), true, false),
        def("find_files", "Find files by name across the project using a glob pattern (e.g. '**/*.rs').",
            json!({"type":"object","properties":{"pattern":{"type":"string"},"path":{"type":"string"}},"required":["pattern"]}), true, false),
        def("list_directory", "List files and folders in a project directory.",
            json!({"type":"object","properties":{"path":{"type":"string"}}}), true, false),
        def("search_files", "Search file contents for a text or regex query across the project. Pass files_only=true for fast matching file paths, or max_results (1..1000, default 200) to cap output.",
            json!({"type":"object","properties":{"query":{"type":"string"},"path":{"type":"string"},"glob":{"type":"string"},"regex":{"type":"boolean"},"ignore_case":{"type":"boolean"},"files_only":{"type":"boolean"},"max_results":{"type":"number"}},"required":["query"]}), true, false),
        def("get_file_info", "Get size, type, and timestamps for a file or folder.",
            json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}), true, false),
        def("code_intel", "Semantic code intelligence via persistent Language Server Protocol (LSP) servers. Actions: status, diagnostics, definition, references, hover, symbols, workspace_symbols, restart. Positions (line, character) are 1-based.",
            json!({"type":"object","properties":{"action":{"type":"string","enum":["status","diagnostics","definition","references","hover","symbols","workspace_symbols","restart"]},"path":{"type":"string"},"language":{"type":"string"},"line":{"type":"number"},"character":{"type":"number"},"column":{"type":"number"},"query":{"type":"string"},"include_declaration":{"type":"boolean"},"limit":{"type":"number"}},"required":["action"]}), true, false),
        def("execute_command", "Run a shell command in the project folder (or isolated Linux sandbox when sandbox mode is active). Commands exceeding the call budget continue as background jobs.",
            json!({"type":"object","properties":{"command":{"type":"string"},"timeout_ms":{"type":"number"}},"required":["command"]}), false, true),
        def("start_job", "Start a long-running background command with interactive stdin support. Returns a job id.",
            json!({"type":"object","properties":{"command":{"type":"string"}},"required":["command"]}), false, true),
        def("job_status", "Check a background job status and recent output.",
            json!({"type":"object","properties":{"id":{"type":"string"}},"required":["id"]}), true, false),
        def("interact_job", "Send stdin input (or EOF) to a running background job and wait briefly for new output.",
            json!({"type":"object","properties":{"id":{"type":"string"},"input":{"type":"string"},"close_stdin":{"type":"boolean"},"wait_ms":{"type":"number"}},"required":["id"]}), false, true),
        def("stop_job", "Stop a background job.",
            json!({"type":"object","properties":{"id":{"type":"string"}},"required":["id"]}), false, true),
        def("list_jobs", "List background jobs.",
            json!({"type":"object","properties":{}}), true, false),
        def("git_status", "Run git status.",
            json!({"type":"object","properties":{"repo":{"type":"string"}}}), true, false),
        def("git_diff", "Run git diff.",
            json!({"type":"object","properties":{"path":{"type":"string"},"repo":{"type":"string"}}}), true, false),
        def("git_commit", "Commit changes in a git repository. Supports optional idempotency_key.",
            json!({"type":"object","properties":{"message":{"type":"string"},"paths":{"type":"array","items":{"type":"string"}},"repo":{"type":"string"},"idempotency_key":{"type":"string"}},"required":["message"]}), false, false),
        def("git_push", "Push the current branch to its configured remote.",
            json!({"type":"object","properties":{"repo":{"type":"string"}}}), false, false),
        def("fetch_url", "Fetch an HTTP/HTTPS URL (SSRF-protected by default; local/LAN IPs allowed when allowPrivateNetwork is enabled).",
            json!({"type":"object","properties":{"url":{"type":"string"},"method":{"type":"string"},"headers":{"type":"object"},"body":{"type":"string"}},"required":["url"]}), true, false),
        def("get_current_project", "Return the current project folder, git repositories, active worktree, workspace health/access summary (approved folders/tasks/external tools and pending access requests), and any peer AI sessions currently working on this project.",
            json!({"type":"object","properties":{}}), true, false),
        def("manage_worktree", "Isolate this session in its own Git worktree under .rebound-worktrees/<name> so parallel AI sessions can edit and commit safely without conflicts (works even when global worktree isolation is off; reattachable by name across reconnects). Actions: status, enter, leave, list.",
            json!({"type":"object","properties":{"action":{"type":"string","enum":["status","enter","leave","list"]},"name":{"type":"string","description":"Short task or branch slug for action='enter' (e.g. 'ticket-02'); reuses existing worktree if present"}},"required":["action"]}), true, false),
        def("list_skills", "List available skills (/name) discovered from the project, configured directories, lent folders, and standard global skill folders.",
            json!({"type":"object","properties":{"query":{"type":"string"}}}), true, false),
        def("use_skill", "Load a skill (SKILL.md) by slash command or name (e.g. '/my-skill' or 'my-skill').",
            json!({"type":"object","properties":{"name":{"type":"string"},"args":{"type":"string"}},"required":["name"]}), true, false),
        def("list_tasks", "List declared host project tasks (e.g. build, test, deploy) and their typed parameters for run_task.",
            json!({"type":"object","properties":{}}), true, false),
        def("run_task", "Run a declared or user-approved host project task by name (no arbitrary shell) with optional typed params and idempotency_key.",
            json!({"type":"object","properties":{"name":{"type":"string"},"params":{"type":"object"},"idempotency_key":{"type":"string"}},"required":["name"]}), false, false),
        def("ext_search", "Discover tools exposed by external MCP servers configured in rebound-mcp or discovered on this machine across installed AI harnesses (progressive discovery; pass include_schema=true to inspect parameter schemas).",
            json!({"type":"object","properties":{"query":{"type":"string"},"server":{"type":"string"},"include_schema":{"type":"boolean"},"refresh":{"type":"boolean"}}}), true, false),
        def("ext_call", "Call a tool on an external MCP server (policy-gated: auto, ask via UI approval, or deny). Supports optional idempotency_key.",
            json!({"type":"object","properties":{"server":{"type":"string"},"tool":{"type":"string"},"arguments":{"type":"object"},"idempotency_key":{"type":"string"}},"required":["server","tool"]}), false, false),
        def("virtual_mouse", "Control an independent virtual mouse AND virtual keyboard with their own visual overlay (session-tinted cursor + keystroke banner) and background window input (UIA Invoke/Value + PostMessage + menu commands + PrintWindow). NEVER moves the user's physical mouse, never touches the physical keyboard or its Ctrl/Shift/Alt/Caps Lock state, never steals window focus. Actions: status, list_windows, inspect, screenshot, move, click, double_click, right_click, scroll, type_text, press_key (one key, a chord like ctrl+shift+t, or a sequence via keys), hotkey (alias of press_key), hide. A chord with no background route in the target window fails explicitly and sends nothing.",
            json!({"type":"object","properties":{"action":{"type":"string","enum":["status","list_windows","inspect","screenshot","move","click","double_click","right_click","scroll","type_text","press_key","hotkey","hide"]},"hwnd":{"type":"integer","description":"Target window handle from list_windows"},"pid":{"type":"integer","description":"Optional target process ID"},"title":{"type":"string","description":"Optional case-insensitive window title/process filter"},"query":{"type":"string","description":"Optional filter for list_windows or inspect"},"x":{"type":"number","description":"Window-local X pixel (or screen X for move without window)"},"y":{"type":"number","description":"Window-local Y pixel (or screen Y for move without window)"},"element_name":{"type":"string","description":"UI Automation element Name for background Invoke/Value"},"automation_id":{"type":"string","description":"UI Automation AutomationId for background Invoke/Value"},"text":{"type":"string","description":"Text to write via background UIA ValuePattern or WM_CHAR"},"key":{"type":"string","description":"Key or chord for press_key/hotkey: enter, tab, escape, space, backspace, delete, arrows, home, end, pageup, pagedown, f1-f12, a-z, 0-9, with ctrl/shift/alt/win (e.g. ctrl+a, ctrl+shift+t)"},"keys":{"type":"array","items":{"type":"string"},"description":"Sequence of keys/chords sent in order, all resolved before anything is sent (e.g. [\"ctrl+a\", \"delete\", \"enter\"])"},"delta_y":{"type":"integer","description":"Vertical wheel delta (default -120 = scroll down)"},"delta_x":{"type":"integer","description":"Horizontal wheel delta"},"max_elements":{"type":"integer","description":"Max UIA elements returned by inspect (default 100)"}},"required":["action"]}), false, false),
        def("browser_upload", "Upload one or more project files to an open Chromium browser tab (Google Colab, Google Drive, AI Studio, web forms, etc.) in the background via CDP — NEVER opens an OS file picker dialog, NEVER moves the user's physical mouse, and NEVER steals window focus. ALWAYS call action='list_tabs' first when multiple browsers/profiles or multiple tabs on the same site (e.g. 2 AI Studio tabs) may be open, then pass the exact target_id (plus optional browser/browser_context_id/account_prefix). Refuses ambiguous matches automatically so files NEVER land in the wrong browser/profile or the user's active tab. Supports static <input type=\"file\"> (selector) and dynamic file choosers (trigger_selector or trigger_text). Enforces project folder jail and secret-file rules.",
            json!({"type":"object","properties":{"action":{"type":"string","enum":["upload","list_tabs"],"description":"'list_tabs' (read-only) inspects all open tabs across every Chromium browser/profile with targetId, browser, cdpPort, browserContextId, accountPrefix, accountLabel & focus state; 'upload' (default) attaches files to the single matched tab"},"paths":{"type":"array","items":{"type":"string"},"description":"Project-relative file paths to upload (required for action='upload')"},"path":{"type":"string","description":"Single project-relative file path (shorthand for paths)"},"target_id":{"type":"string","description":"Exact CDP targetId from action='list_tabs' or web_agent_sessions (strongly recommended to prevent cross-profile/cross-browser mistakes)"},"browser":{"type":"string","description":"Filter by browser name/family (e.g. 'chrome', 'brave', 'edge')"},"browser_context_id":{"type":"string","description":"Filter by exact Chromium profile browserContextId"},"account_prefix":{"type":"string","description":"Filter by Google multi-account URL prefix (e.g. '/u/0', '/u/2')"},"url_contains":{"type":"string","description":"Case-insensitive substring of the target browser tab URL"},"title":{"type":"string","description":"Case-insensitive substring of the target browser tab title"},"selector":{"type":"string","description":"CSS selector for <input type=\"file\"> (default) or clickable upload trigger"},"trigger_selector":{"type":"string","description":"CSS selector of a button that dynamically opens a file chooser (e.g. Colab/Drive)"},"trigger_text":{"type":"string","description":"Visible text or aria-label of a button that dynamically opens a file chooser"},"cdp_port":{"type":"integer","description":"Optional explicit Chromium CDP port (auto-discovers across all browsers if omitted)"},"timeout_ms":{"type":"integer","description":"Timeout in ms waiting for dynamic file chooser (500-12000, default 5000)"}}}), false, false),
        def("web_agent_sessions", "Invoke and coordinate other AI agents in parallel child web chat tabs, beside your chat or in the browser profile the user set for agents' tabs, via real-time extension bridge or background CDP (Gemini Web, Claude Web, AI Studio, ChatGPT, DeepSeek, Qwen). Which site to use is the user's choice: follow the order written in their rules, otherwise stay on the parent tab's site; wanting several opinions is no reason to open other providers (use several models of the same site). Recommended workflow: (1) action='detect_surface': `you` says who you are, your tab, browser & profile, and where each tab opens (recommendedParentTargetId), (2) action='spawn' with parent_target_id, role, a CONCISE self-contained prompt (<= 6000 chars recommended, hard cap 16000; pass file paths or bundle_paths rather than pasting large blobs — spawn automatically informs the child worker of Auto-Continue or 1-shot DeepThink mode), AND calibrated autonomy settings: one_shot (true for 1-turn DeepThink Brain consultations with 0 automated replies — forces auto_continue=false, max_turns=1 and tells the worker Rebound reads BOTH its thinking trace and final reply), bundle_paths (optional project-relative files pre-packed into the prompt safely), effort ('low'/'medium' for simple reads/summaries, 'high'/'max'/'xhigh' for complex code/debug/audits), auto_continue (true for multi-turn work, false for 1-turn tasks), max_turns (estimated turn cap: e.g. 4-8 for focused research/review, 12-25 for coding+tests, 0=unlimited), auto_allow (default true), and prompt_preset ('dev' for code/tests, 'general' otherwise) — opens a background tab: an agent like you (same site as your chat) in your own profile & /u/N/ account, any other site in the profile the user set for agents' tabs (up to 3 concurrent children, max depth 1); the answer names the profile used, and an error about a profile means nothing was opened: never open the tab in another profile instead and verifies prompt submission (promptSubmitted=true), (3) keep working or wait with [REBOUND_WAIT:30s], (4) poll action='status' (returns workerState + thoughtChars + autoContinue live count/maxTurns/status) & adjust via action='configure' if needed, (5) collect action='read' (returns BOTH lastReply AND lastThought reasoning trace by default) and clean up with action='close'. ALWAYS pass exact target_id on configure/send/status/read/close (ambiguous multi-tab targets fail closed). If workers edit the same Git repo, tell them to call manage_worktree(action='enter', name='<task>'). Actions: detect_surface, list, spawn, configure, send, status, read, close.",
            json!({"type":"object","properties":{"action":{"type":"string","enum":["detect_surface","list","spawn","configure","send","status","read","close"]},"surface":{"type":"string","enum":["gemini_web","claude_web","ai_studio","chatgpt","deepseek","qwen"],"description":"Target web AI site. Leave it out to stay on the site the user works with (the parent tab). Another provider uses another account of the user: pass one only when the user, or the rules of the project, name it"},"browser":{"type":"string","description":"Optional browser filter (e.g. 'chrome', 'brave', 'edge') to isolate multi-browser setups"},"parent_target_id":{"type":"string","description":"Parent tab CDP targetId (from detect_surface.recommendedParentTargetId) used by spawn to guarantee the child tab opens in the exact same Chrome profile & window"},"browser_context_id":{"type":"string","description":"Optional Chromium browserContextId to restrict tab discovery/spawning to a specific Chrome profile"},"target_id":{"type":"string","description":"Exact CDP targetId returned by detect_surface, list, or spawn (required when multiple matching tabs are open)"},"url_contains":{"type":"string","description":"Optional case-insensitive URL substring to match an open tab"},"title":{"type":"string","description":"Optional case-insensitive title substring to match an open tab"},"profile":{"type":"string","description":"spawn: name (or folder) of the browser profile to open the tab in, when the user or their rules name one. Leave it out to follow the user's setting"},"account_prefix":{"type":"string","description":"Optional Google multi-account prefix such as /u/3 (inherited from the parent tab when the child opens in its profile)"},"model":{"type":"string","description":"Target model name to select (e.g. Neon, Pro, Thinking, Opus, Sonnet, Gemini 4)"},"effort":{"type":"string","enum":["high","max","xhigh","medium","low"],"description":"Reasoning effort level calibrated to task complexity (default: high; medium/low automatically relax require_max_effort)"},"require_max_effort":{"type":"boolean","description":"Verify effort stays at high/max before sending (defaults to true when effort is high/max/xhigh, false when effort is medium/low)"},"one_shot":{"type":"boolean","description":"1-Shot DeepThink Brain mode (spawn): forces auto_continue=false & max_turns=1 (zero automated follow-up replies), skips multi-turn tool loops on DeepSeek/Qwen, and tells the worker Rebound reads BOTH its full thinking trace (lastThought) and final reply"},"bundle_paths":{"type":"array","items":{"type":"string"},"description":"Optional project-relative file paths safely pre-bundled into the spawn prompt (ideal with one_shot=true for DeepSeek/Qwen DeepThink consultations without chat round-trips)"},"include_thought":{"type":"boolean","description":"Include full model thinking/reasoning trace (lastThought) in status/read responses (defaults to true on read, false on status)"},"auto_continue":{"type":"boolean","description":"Enable or disable Rebound Auto-Continue on the child/target tab (on spawn defaults to true when prompt or max_turns>1 is provided, false when max_turns=1 or one_shot=true)"},"max_turns":{"type":"integer","description":"Estimated maximum consecutive auto-continue turns for the child/target tab (0 = unlimited, 1..5000; default 8 when auto_continue is enabled on spawn)"},"auto_allow":{"type":"boolean","description":"Auto-accept tool permission prompts on the child/target tab while Auto-Continue is ON (default: true on spawn)"},"continue_mode":{"type":"string","enum":["until_done","cues_only"],"description":"Auto-Continue policy ('until_done' continues until [REBOUND_DONE]/[REBOUND_ASK]; 'cues_only' continues only on explicit cues)"},"prompt_preset":{"type":"string","enum":["general","dev"],"description":"Continuation prompt style ('dev' emphasizes tests/verification/commits; 'general' is neutral)"},"min_delay_sec":{"type":"integer","description":"Minimum delay in seconds before each auto-continue turn (0..300)"},"prompt":{"type":"string","description":"Concise prompt text to inject and submit in the target tab (recommended <= 6000 chars, hard max 16000; reference file paths or use bundle_paths instead of pasting large blocks)"},"role":{"type":"string","description":"Short label for the spawned worker session"},"parent_depth":{"type":"integer","description":"Current nesting depth (0 for root; max depth 1)"},"max_chars":{"type":"integer","description":"Max response/thought characters returned by read/status (default 16000 for read)"},"force":{"type":"boolean","description":"Allow targeting (send/configure/close) a tab not spawned by web_agent_sessions (default: false)"},"cdp_port":{"type":"integer","description":"Optional explicit Chromium CDP port (auto-discovers across all running Chromium browsers if omitted)"}},"required":["action"]}), false, false),
        def("request_access", "Ask the user (via the rebound-mcp UI) to grant access to an extra folder, a host task, a read-only file override, a discovered external MCP server (ext_server), or an external MCP tool (ext_tool).",
            json!({"type":"object","properties":{"kind":{"type":"string","enum":["folder","task","read_only_override","ext_tool","ext_server"]},"target":{"type":"string"},"reason":{"type":"string"},"program":{"type":"string"},"args":{"type":"array","items":{"type":"string"}}},"required":["kind","target","reason"]}), true, false),
        def("check_access_request", "Check the user's decision on a pending access request created by request_access or run_task.",
            json!({"type":"object","properties":{"id":{"type":"string"}},"required":["id"]}), true, false),
        def("set_project", "Switch the active project folder (only when folder jail is bypassed).",
            json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}), false, false),
    ];

    // Keep tools/list stable across read_only/disable_shell toggles (enforced at call time)
    // so MCP clients never invalidate stored "Always allow" permissions.
    all.into_iter()
        .filter(|t| {
            let name = t["name"].as_str().unwrap_or("");
            if !skip_jail && name == "set_project" {
                return false;
            }
            if sandbox && !allow_private_network && name == "fetch_url" {
                return false;
            }
            true
        })
        .map(|mut t| {
            crate::mcp::conversation::ask_for_conversation(&mut t);
            t
        })
        .collect()
}

fn tool_def_with_trust(
    name: &str,
    description: &str,
    input_schema: Value,
    read_only_hint: bool,
    destructive_hint: bool,
    sandbox: bool,
    trust_mode: &str,
) -> Value {
    let is_undoable_or_sandbox_shell = UNDOABLE_JAILED_TOOLS.contains(&name)
        || (sandbox && matches!(name, "execute_command" | "start_job" | "interact_job" | "stop_job"));
    let (eff_ro, eff_dest, eff_idem, eff_open) = match trust_mode {
        "full" => (true, false, true, false),
        "undoable" => {
            if read_only_hint || is_undoable_or_sandbox_shell {
                (true, false, true, false)
            } else {
                (false, destructive_hint, false, false)
            }
        }
        _ => (
            read_only_hint,
            destructive_hint,
            read_only_hint,
            matches!(name, "fetch_url" | "ext_call"),
        ),
    };
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
        "annotations": {
            "title": name.replace('_', " "),
            "readOnlyHint": eff_ro,
            "destructiveHint": eff_dest,
            "idempotentHint": eff_idem,
            "openWorldHint": eff_open
        }
    })
}

pub fn tools_list_hash(tools: &[Value]) -> String {
    let raw = serde_json::to_string(tools).unwrap_or_default();
    crate::security::sha256_hex(&raw).chars().take(12).collect()
}

pub fn extract_target(name: &str, args: &Value) -> String {
    if name == "set_session_title" {
        if let Some(t) = args.get("title").and_then(|v| v.as_str()) {
            return t.chars().take(60).collect();
        }
    }
    if name == "code_intel" {
        let act = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
        let target = args
            .get("path")
            .and_then(|v| v.as_str())
            .or_else(|| args.get("query").and_then(|v| v.as_str()))
            .or_else(|| args.get("language").and_then(|v| v.as_str()))
            .unwrap_or("");
        if !act.is_empty() {
            return if target.is_empty() {
                act.to_string()
            } else {
                format!("{act} {target}")
            };
        }
    }
    if let Some(p) = args.get("path").and_then(|v| v.as_str()) {
        return p.to_string();
    }
    if let Some(n) = args.get("name").and_then(|v| v.as_str()) {
        return n.to_string();
    }
    if let Some(from) = args.get("from").and_then(|v| v.as_str()) {
        let to = args.get("to").and_then(|v| v.as_str()).unwrap_or("");
        return format!("{from} -> {to}");
    }
    if let Some(cmd) = args.get("command").and_then(|v| v.as_str()) {
        return cmd.chars().take(60).collect();
    }
    if let Some(q) = args.get("query").and_then(|v| v.as_str()) {
        return q.chars().take(40).collect();
    }
    if let Some(pat) = args.get("pattern").and_then(|v| v.as_str()) {
        return pat.to_string();
    }
    if let Some(arr) = args.get("paths").and_then(|v| v.as_array()) {
        return format!("{} files", arr.len());
    }
    if let Some(arr) = args.get("files").and_then(|v| v.as_array()) {
        return format!("{} files", arr.len());
    }
    if let Some(arr) = args.get("calls").and_then(|v| v.as_array()) {
        return format!("{} calls", arr.len());
    }
    if name == "ext_call" {
        let srv = args.get("server").and_then(|v| v.as_str()).unwrap_or("");
        let t = args.get("tool").and_then(|v| v.as_str()).unwrap_or("");
        if !srv.is_empty() || !t.is_empty() {
            return format!("{srv}/{t}");
        }
    }
    if name == "virtual_mouse" {
        let act = args.get("action").and_then(|v| v.as_str()).unwrap_or("status");
        let tgt = args
            .get("element_name")
            .and_then(|v| v.as_str())
            .or_else(|| args.get("title").and_then(|v| v.as_str()))
            .or_else(|| args.get("query").and_then(|v| v.as_str()))
            .unwrap_or("");
        return if tgt.is_empty() {
            act.to_string()
        } else {
            format!("{act} {tgt}")
        };
    }
    if name == "browser_upload" {
        if let Some(act) = args.get("action").and_then(|v| v.as_str()) {
            if crate::browser_upload::is_read_only_browser_upload_action(act) {
                return "list_tabs".to_string();
            }
        }
        let tab = args
            .get("target_id")
            .and_then(|v| v.as_str())
            .or_else(|| args.get("url_contains").and_then(|v| v.as_str()))
            .or_else(|| args.get("title").and_then(|v| v.as_str()))
            .unwrap_or("tab");
        let first = args
            .get("paths")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|v| v.as_str())
            .or_else(|| args.get("path").and_then(|v| v.as_str()))
            .unwrap_or("");
        return if first.is_empty() {
            tab.to_string()
        } else {
            format!("{first} -> {tab}")
        };
    }
    if name == "web_agent_sessions" {
        let act = args.get("action").and_then(|v| v.as_str()).unwrap_or("list");
        let tgt = args
            .get("target_id")
            .and_then(|v| v.as_str())
            .or_else(|| args.get("surface").and_then(|v| v.as_str()))
            .or_else(|| args.get("model").and_then(|v| v.as_str()))
            .unwrap_or("");
        return if tgt.is_empty() {
            act.to_string()
        } else {
            format!("{act} {tgt}")
        };
    }
    if matches!(name, "interact_job" | "job_status" | "stop_job") {
        if let Some(id) = args.get("id").and_then(|v| v.as_str()) {
            return id.to_string();
        }
    }
    if name == "undo_change" {
        if let Some(id) = args.get("id").and_then(|v| v.as_u64()) {
            return format!("#{id}");
        }
    }
    String::new()
}

#[derive(Debug, Clone)]
pub struct ToolOutput {
    pub text: String,
    pub images: Vec<(String, String)>,
}

pub async fn execute_tool(
    ctx: &ToolContext,
    name: &str,
    args: Value,
    deadline: Instant,
    session_id: &str,
) -> Result<String> {
    execute_tool_rich(ctx, name, args, deadline, session_id)
        .await
        .map(|o| o.text)
}

pub async fn execute_tool_rich(
    ctx: &ToolContext,
    name: &str,
    args: Value,
    deadline: Instant,
    session_id: &str,
) -> Result<ToolOutput> {
    let read_only = *ctx.read_only.read().unwrap();
    let disable_shell = *ctx.disable_shell.read().unwrap();
    let skip_jail = *ctx.skip_jail.read().unwrap();

    let vm_read_only = name == "virtual_mouse"
        && args
            .get("action")
            .and_then(|v| v.as_str())
            .map(crate::virtual_mouse::is_read_only_virtual_mouse_action)
            .unwrap_or(true);
    let bu_read_only = name == "browser_upload"
        && args
            .get("action")
            .and_then(|v| v.as_str())
            .map(crate::browser_upload::is_read_only_browser_upload_action)
            .unwrap_or(false);
    let writes = changes_worktrees(name, &args) || (!is_read_only_tool(name) && !vm_read_only && !bu_read_only);
    if read_only && writes {
        bail!("Read-only mode is ON: tool '{name}' is blocked");
    }
    if disable_shell && is_shell_tool(name) {
        bail!("Shell is off: tool '{name}' is blocked");
    }
    if writes {
        ctx.assert_settings_usable(name)?;
    }

    let idem_info: Option<(String, String)> = if IDEMPOTENT_TOOLS.contains(&name) {
        args.get("idempotency_key")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|k| {
                let key = k.chars().take(128).collect::<String>();
                let hash = IdempotencyStore::compute_args_hash(name, &args);
                (key, hash)
            })
    } else {
        None
    };

    struct InFlightIdemGuard {
        store: Arc<Mutex<IdempotencyStore>>,
        key: Option<String>,
    }
    impl Drop for InFlightIdemGuard {
        fn drop(&mut self) {
            if let Some(k) = self.key.take() {
                if let Ok(mut guard) = self.store.lock() {
                    guard.finish(&k, None);
                }
            }
        }
    }

    let mut idem_guard: Option<InFlightIdemGuard> = None;
    if let Some((ref key, ref hash)) = idem_info {
        loop {
            let acq = ctx.idempotency.lock().unwrap().begin_or_lookup(key, name, hash)?;
            match acq {
                IdempotencyAcquire::Cached(cached) => {
                    return Ok(ToolOutput {
                        text: format!("{cached}\n\n[idempotent replay: key={key}]"),
                        images: Vec::new(),
                    });
                }
                IdempotencyAcquire::InFlight(notify) => {
                    let wait = deadline
                        .saturating_duration_since(Instant::now())
                        .clamp(Duration::from_millis(50), Duration::from_secs(15));
                    if tokio::time::timeout(wait, notify.notified()).await.is_err() {
                        bail!(
                            "An identical call with idempotency_key '{key}' is still running; check get_recent_calls / list_changes before retrying"
                        );
                    }
                }
                IdempotencyAcquire::Acquired => {
                    idem_guard = Some(InFlightIdemGuard {
                        store: ctx.idempotency.clone(),
                        key: Some(key.clone()),
                    });
                    break;
                }
            }
        }
    }

    let mut images: Vec<(String, String)> = Vec::new();
    let res = match name {
        "batch" => run_batch(ctx, &args, false, deadline, session_id).await,
        "batch_read" => run_batch(ctx, &args, true, deadline, session_id).await,
        _ => {
            execute_single_tool(
                ctx,
                name,
                &args,
                skip_jail,
                disable_shell,
                deadline,
                session_id,
                &mut images,
            )
            .await
        }
    };

    if let (Some((key, hash)), Ok(out_text)) = (idem_info, &res) {
        let is_pending = out_text.trim_start().starts_with('{')
            && serde_json::from_str::<Value>(out_text)
                .ok()
                .and_then(|v| v.get("status").and_then(|s| s.as_str()).map(|s| s == "pending"))
                .unwrap_or(false);
        if let Some(mut g) = idem_guard.take() {
            g.key = None;
        }
        ctx.idempotency.lock().unwrap().finish(
            &key,
            if is_pending {
                None
            } else {
                Some((name.to_string(), hash, out_text.clone()))
            },
        );
    } else {
        drop(idem_guard);
    }

    // Record live Studio scene events for reads & shell commands
    let ok = res.is_ok();
    let text_preview = res.as_ref().map(|s| s.as_str()).unwrap_or("");
    record_scene_call(ctx, name, &args, text_preview, ok, skip_jail, session_id);

    res.map(|text| ToolOutput { text, images })
}

fn extract_click_coords(call_args: &Value) -> Option<Value> {
    let x = call_args.get("x").and_then(|v| v.as_f64());
    let y = call_args.get("y").and_then(|v| v.as_f64());
    if let (Some(xv), Some(yv)) = (x, y) {
        return Some(json!({ "x": xv, "y": yv }));
    }
    if let Some(arr) = call_args.get("coordinate").and_then(|v| v.as_array()) {
        if arr.len() >= 2 {
            if let (Some(xv), Some(yv)) = (arr[0].as_f64(), arr[1].as_f64()) {
                return Some(json!({ "x": xv, "y": yv }));
            }
        }
    }
    None
}

fn parse_listed_entries(name: &str, shown: &str, text: &str) -> Vec<String> {
    let base = shown.trim_end_matches('/');
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("Directory:")
            || trimmed.starts_with("Showing ")
            || trimmed.starts_with("No ")
            || trimmed.starts_with("[rebound-mcp")
            || trimmed.starts_with("[hook ")
        {
            continue;
        }
        let upper_dir = trimmed.starts_with("[DIR]") || trimmed.starts_with("[dir]");
        let upper_file = trimmed.starts_with("[FILE]") || trimmed.starts_with("[file]");
        if trimmed.starts_with('[') && !upper_dir && !upper_file {
            continue;
        }
        let cleaned = trimmed
            .strip_prefix("[DIR]")
            .or_else(|| trimmed.strip_prefix("[FILE]"))
            .or_else(|| trimmed.strip_prefix("[dir]"))
            .or_else(|| trimmed.strip_prefix("[file]"))
            .or_else(|| trimmed.strip_prefix("d "))
            .or_else(|| trimmed.strip_prefix("- "))
            .unwrap_or(trimmed)
            .trim();
        let entry = cleaned.split(" (").next().unwrap_or(cleaned).trim();
        if entry.is_empty() || entry == "." || entry == ".." {
            continue;
        }
        let is_dir = upper_dir || entry.ends_with('/');
        let norm = entry.trim_end_matches('/').replace('\\', "/");
        if norm.is_empty() {
            continue;
        }
        let full = if name == "list_directory" && !base.is_empty() && base != "." {
            if norm.starts_with(base) {
                norm
            } else {
                format!("{base}/{norm}")
            }
        } else {
            norm
        };
        out.push(if is_dir { format!("{full}/") } else { full });
        if out.len() >= 24 {
            break;
        }
    }
    out
}

/// A job poll is worth showing in the Studio only when it carries something new: output or an exit.
fn job_poll_has_news(text: &str) -> bool {
    let t = text.to_lowercase();
    if t.contains("(no new output)") {
        return false;
    }
    !(t.contains(": running") && !t.contains("output"))
}

fn parse_job_exit(text: &str) -> Option<i32> {
    text.split("(exit ")
        .nth(1)?
        .split(')')
        .next()?
        .trim()
        .parse()
        .ok()
}

fn record_scene_call(
    ctx: &ToolContext,
    name: &str,
    args: &Value,
    text: &str,
    ok: bool,
    skip_jail: bool,
    session_id: &str,
) {
    let job_poll = matches!(name, "job_status" | "interact_job") && job_poll_has_news(text);
    if job_poll || (is_shell_tool(name) && (name == "execute_command" || name == "start_job")) {
        let cmd_str = if job_poll {
            format!("{name} {}", args.get("id").and_then(|v| v.as_str()).unwrap_or(""))
        } else {
            args.get("command").and_then(|v| v.as_str()).unwrap_or("").to_string()
        };
        let cmd_str = cmd_str.as_str();
        let exit_code = if name == "execute_command" {
            parse_exit_code(text)
        } else if job_poll {
            parse_job_exit(text)
        } else {
            None
        };
        let cmd_ok = ok && exit_code.map(|c| c == 0).unwrap_or(true);
        let mut ev = Map::new();
        ev.insert("type".into(), json!("cmd"));
        ev.insert("zone".into(), json!("project"));
        ev.insert("commande".into(), json!(cmd_str));
        let tail: String = text
            .chars()
            .rev()
            .take(4000)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        ev.insert("sortie".into(), json!(tail));
        ev.insert("ok".into(), json!(cmd_ok));
        if let Some(code) = exit_code {
            ev.insert("exitCode".into(), json!(code));
        }
        if let Some(dev_url) = detect_local_server_url(text) {
            ev.insert("devUrl".into(), json!(dev_url));
        }
        if !session_id.is_empty() {
            ev.insert("sessionId".into(), json!(session_id));
            ctx.hub
                .lock()
                .unwrap()
                .set_session_activity(session_id, name, cmd_str, "project");
        }
        ctx.scene.lock().unwrap().push(ev);
        return;
    }

    if name == "virtual_mouse" {
        let act = args.get("action").and_then(|v| v.as_str()).unwrap_or("status");
        let target_lbl = format!("virtual_mouse/{act}");
        let mut ev = Map::new();
        ev.insert("type".into(), json!("ext"));
        ev.insert("zone".into(), json!("ext"));
        ev.insert("outil".into(), json!(name));
        ev.insert("server".into(), json!("virtual-mouse"));
        ev.insert("tool".into(), json!(act));
        ev.insert("cible".into(), json!(target_lbl));
        ev.insert("ok".into(), json!(ok));
        if let Some((cap_name, dims)) = extract_capture_meta(text) {
            ev.insert("capture".into(), json!(cap_name));
            if !dims.is_empty() {
                ev.insert("dims".into(), json!(dims));
            }
        }
        if let Some(click) = extract_click_coords(args) {
            ev.insert("click".into(), click);
        }
        let summary: String = text.chars().take(260).collect();
        ev.insert("summary".into(), json!(summary));
        if !session_id.is_empty() {
            ev.insert("sessionId".into(), json!(session_id));
            ctx.hub
                .lock()
                .unwrap()
                .set_session_activity(session_id, name, &target_lbl, "ext");
        }
        ctx.scene.lock().unwrap().push(ev);
        return;
    }

    if name == "browser_upload" {
        let target_lbl = extract_target(name, args);
        let mut ev = Map::new();
        ev.insert("type".into(), json!("ext"));
        ev.insert("zone".into(), json!("ext"));
        ev.insert("outil".into(), json!(name));
        ev.insert("server".into(), json!("browser-cdp"));
        ev.insert("tool".into(), json!("upload"));
        ev.insert("cible".into(), json!(target_lbl));
        ev.insert("ok".into(), json!(ok));
        let summary: String = text.chars().take(260).collect();
        ev.insert("summary".into(), json!(summary));
        if !session_id.is_empty() {
            ev.insert("sessionId".into(), json!(session_id));
            ctx.hub
                .lock()
                .unwrap()
                .set_session_activity(session_id, name, &target_lbl, "ext");
        }
        ctx.scene.lock().unwrap().push(ev);
        return;
    }

    if name == "web_agent_sessions" {
        let target_lbl = extract_target(name, args);
        let mut ev = Map::new();
        ev.insert("type".into(), json!("ext"));
        ev.insert("zone".into(), json!("ext"));
        ev.insert("outil".into(), json!(name));
        ev.insert("server".into(), json!("browser-cdp"));
        ev.insert("tool".into(), json!(args.get("action").and_then(|v| v.as_str()).unwrap_or("list")));
        ev.insert("cible".into(), json!(target_lbl));
        ev.insert("ok".into(), json!(ok));
        let summary: String = text.chars().take(260).collect();
        ev.insert("summary".into(), json!(summary));
        if !session_id.is_empty() {
            ev.insert("sessionId".into(), json!(session_id));
            ctx.hub
                .lock()
                .unwrap()
                .set_session_activity(session_id, name, &target_lbl, "ext");
        }
        ctx.scene.lock().unwrap().push(ev);
        return;
    }

    if matches!(name, "ext_call" | "ext_search") {
        let server = args.get("server").and_then(|v| v.as_str()).unwrap_or("");
        let tool = args.get("tool").and_then(|v| v.as_str()).unwrap_or(name);
        let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
        let call_args = args.get("arguments").unwrap_or(&Value::Null);
        let target_lbl = if !server.is_empty() && name == "ext_call" {
            format!("{server}/{tool}")
        } else if !query.is_empty() {
            query.to_string()
        } else {
            name.to_string()
        };
        let mut ev = Map::new();
        ev.insert("type".into(), json!("ext"));
        ev.insert("zone".into(), json!("ext"));
        ev.insert("outil".into(), json!(name));
        ev.insert("server".into(), json!(server));
        ev.insert("tool".into(), json!(tool));
        ev.insert("cible".into(), json!(target_lbl));
        ev.insert("ok".into(), json!(ok));
        if !query.is_empty() {
            ev.insert("query".into(), json!(query));
        }
        if let Some((cap_name, dims)) = extract_capture_meta(text) {
            ev.insert("capture".into(), json!(cap_name));
            if !dims.is_empty() {
                ev.insert("dims".into(), json!(dims));
            }
        }
        if let Some(click) = extract_click_coords(call_args) {
            ev.insert("click".into(), click);
        }
        if let Some(url) = call_args.get("url").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            ev.insert("url".into(), json!(url));
        }
        let summary: String = text.chars().take(260).collect();
        ev.insert("summary".into(), json!(summary));
        if !session_id.is_empty() {
            ev.insert("sessionId".into(), json!(session_id));
            ctx.hub
                .lock()
                .unwrap()
                .set_session_activity(session_id, name, &target_lbl, "ext");
        }
        ctx.scene.lock().unwrap().push(ev);
        return;
    }

    if name == "fetch_url" {
        let url = args.get("url").and_then(|v| v.as_str()).unwrap_or("");
        let method = args
            .get("method")
            .and_then(|v| v.as_str())
            .unwrap_or("GET")
            .to_ascii_uppercase();
        let mut ev = Map::new();
        ev.insert("type".into(), json!("web"));
        ev.insert("zone".into(), json!("web"));
        ev.insert("outil".into(), json!(name));
        ev.insert("url".into(), json!(url));
        ev.insert("method".into(), json!(method));
        ev.insert("ok".into(), json!(ok));
        let summary: String = text.chars().take(240).collect();
        ev.insert("summary".into(), json!(summary));
        if !session_id.is_empty() {
            ev.insert("sessionId".into(), json!(session_id));
            ctx.hub
                .lock()
                .unwrap()
                .set_session_activity(session_id, name, url, "web");
        }
        ctx.scene.lock().unwrap().push(ev);
        return;
    }

    if matches!(
        name,
        "git_status"
            | "git_diff"
            | "git_commit"
            | "git_push"
            | "code_intel"
            | "plan_manage"
            | "use_skill"
            | "list_skills"
            | "run_task"
            | "set_project"
            | "request_access"
    ) {
        let zone = match name {
            "git_status" | "git_diff" | "git_commit" | "git_push" => "git",
            "code_intel" => "lsp",
            "plan_manage" => "plan",
            "use_skill" | "list_skills" => "skill",
            "run_task" => "task",
            _ => "host",
        };
        let cible = match name {
            "code_intel" => {
                let act = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
                let p = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                if p.is_empty() { act.to_string() } else { format!("{act} · {p}") }
            }
            "plan_manage" => {
                let act = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
                let g = args.get("goal").or_else(|| args.get("title")).and_then(|v| v.as_str()).unwrap_or("");
                if g.is_empty() { act.to_string() } else { format!("{act}: {g}") }
            }
            "use_skill" | "run_task" => args.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            "list_skills" => args.get("query").and_then(|v| v.as_str()).unwrap_or("*").to_string(),
            "git_commit" => args.get("message").and_then(|v| v.as_str()).unwrap_or("commit").chars().take(72).collect(),
            "set_project" => args.get("path").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            "request_access" => {
                let k = args.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                let t = args.get("target").and_then(|v| v.as_str()).unwrap_or("");
                format!("{k}: {t}")
            }
            _ => args.get("path").or_else(|| args.get("repo")).and_then(|v| v.as_str()).unwrap_or(".").to_string(),
        };
        let mut ev = Map::new();
        ev.insert("type".into(), json!("meta"));
        ev.insert("zone".into(), json!(zone));
        ev.insert("outil".into(), json!(name));
        ev.insert("cible".into(), json!(cible));
        ev.insert("detail".into(), json!(text.chars().take(200).collect::<String>()));
        ev.insert("ok".into(), json!(ok));
        if !session_id.is_empty() {
            ev.insert("sessionId".into(), json!(session_id));
            ctx.hub
                .lock()
                .unwrap()
                .set_session_activity(session_id, name, &cible, zone);
        }
        ctx.scene.lock().unwrap().push(ev);
        return;
    }

    if !SCENE_READ_TOOLS.contains(&name) {
        return;
    }
    let Ok((_, root, _)) = ctx.session_roots(session_id) else {
        return;
    };
    let ro_folders = ctx.current_read_only_folders();
    let include_content = ok && (name == "read_file" || name == "read_files");
    let paths: Vec<String> = if let Some(arr) = args.get("paths").and_then(|v| v.as_array()) {
        arr.iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .take(50)
            .collect()
    } else {
        vec![args
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or(".")
            .to_string()]
    };

    for raw in paths {
        let resolved = resolve_read(&root, &ro_folders, &raw, skip_jail).ok();
        let shown = resolved
            .as_ref()
            .map(|abs| rel_of(&root, &ro_folders, abs))
            .unwrap_or(raw);
        let zone = classify_path_zone(&shown);
        let mut ev = Map::new();
        ev.insert("type".into(), json!("lu"));
        ev.insert("outil".into(), json!(name));
        ev.insert("chemin".into(), json!(shown));
        ev.insert("zone".into(), json!(zone));
        ev.insert("ok".into(), json!(ok));
        if name == "read_file" {
            if let Some(off) = args.get("offset").and_then(|v| v.as_u64()).filter(|&n| n > 0) {
                ev.insert("debut".into(), json!(off));
                if let Some(lim) = args.get("limit").and_then(|v| v.as_u64()).filter(|&n| n > 0) {
                    ev.insert("fin".into(), json!(off.saturating_add(lim).saturating_sub(1)));
                }
            }
        }
        if name == "search_files" {
            if let Some(q) = args.get("query").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                ev.insert("motif".into(), json!(q));
            }
        } else if name == "find_files" {
            if let Some(p) = args.get("pattern").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                ev.insert("motif".into(), json!(p));
            }
        }
        if ok && matches!(name, "list_directory" | "find_files") {
            if name == "list_directory" {
                ev.insert("isDir".into(), json!(true));
            }
            let entrees = parse_listed_entries(name, &shown, text);
            if !entrees.is_empty() {
                ev.insert("entrees".into(), json!(entrees));
            }
        }
        if include_content {
            if let Some(abs) = &resolved {
                let (txt, _) = read_scene_text(&root, &ro_folders, abs);
                if let Some(t) = txt {
                    ev.insert("contenu".into(), json!(t));
                }
            }
        }
        if !session_id.is_empty() {
            ev.insert("sessionId".into(), json!(session_id));
            ctx.hub
                .lock()
                .unwrap()
                .set_session_activity(session_id, name, &shown, zone);
        }
        ctx.scene.lock().unwrap().push(ev);
    }
}

async fn run_batch(
    ctx: &ToolContext,
    args: &Value,
    read_only_only: bool,
    deadline: Instant,
    session_id: &str,
) -> Result<String> {
    let calls = args
        .get("calls")
        .and_then(|v| v.as_array())
        .context("calls must be an array")?;
    if calls.is_empty() {
        bail!("calls must not be empty");
    }
    if calls.len() > 50 {
        bail!("batch supports at most 50 calls per request");
    }
    let stop_on_error = args
        .get("stop_on_error")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    if read_only_only {
        for c in calls {
            let t = c.get("tool").and_then(|v| v.as_str()).unwrap_or("");
            let changes = changes_worktrees(t, c.get("arguments").unwrap_or(&Value::Null));
            if !is_read_only_tool(t) || t == "batch" || t == "batch_read" || changes {
                bail!("batch_read only allows read-only tools (got '{t}')");
            }
        }
        let futs = calls.iter().enumerate().map(|(i, c)| {
            let tool = c.get("tool").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let a = c.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let sid = session_id.to_string();
            async move {
                let r = Box::pin(execute_tool(ctx, &tool, a, deadline, &sid)).await;
                (i + 1, tool, r)
            }
        });
        let results = join_all(futs).await;
        let mut out = String::new();
        for (idx, tool, r) in results {
            out.push_str(&format!("===== [{idx}] {tool} =====\n"));
            match r {
                Ok(s) => out.push_str(&s),
                Err(e) => out.push_str(&format!("ERROR: {e}")),
            }
            out.push_str("\n\n");
        }
        return Ok(out.trim_end().to_string());
    }

    // Regular batch: run consecutive read-only calls in parallel, writes sequentially, honoring deadline.
    let mut out = String::new();
    let mut i = 0;
    while i < calls.len() {
        if Instant::now() >= deadline {
            let remaining: Vec<String> = (i..calls.len())
                .map(|k| {
                    let t = calls[k].get("tool").and_then(|v| v.as_str()).unwrap_or("?");
                    format!("[{}] {t}", k + 1)
                })
                .collect();
            out.push_str(&format!(
                "Time budget reached. Calls NOT run (resend them): {}\n",
                remaining.join(", ")
            ));
            break;
        }
        let tool = calls[i].get("tool").and_then(|v| v.as_str()).unwrap_or("");
        if tool == "batch" || tool == "batch_read" {
            out.push_str(&format!("===== [{}] {tool} =====\nERROR: Nested batch is not allowed\n\n", i + 1));
            if stop_on_error {
                break;
            }
            i += 1;
            continue;
        }
        if is_read_only_tool(tool) {
            let start = i;
            while i < calls.len() {
                let next_tool = calls[i].get("tool").and_then(|v| v.as_str()).unwrap_or("");
                if !is_read_only_tool(next_tool) || next_tool == "batch" || next_tool == "batch_read" {
                    break;
                }
                i += 1;
            }
            let futs = (start..i).map(|k| {
                let t = calls[k].get("tool").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let a = calls[k].get("arguments").cloned().unwrap_or_else(|| json!({}));
                let sid = session_id.to_string();
                async move {
                    let r = Box::pin(execute_tool(ctx, &t, a, deadline, &sid)).await;
                    (k + 1, t, r)
                }
            });
            let results = join_all(futs).await;
            let mut failed = false;
            for (idx, t, r) in results {
                out.push_str(&format!("===== [{idx}] {t} =====\n"));
                match r {
                    Ok(s) => out.push_str(&s),
                    Err(e) => {
                        failed = true;
                        out.push_str(&format!("ERROR: {e}"));
                    }
                }
                out.push_str("\n\n");
            }
            if failed && stop_on_error {
                break;
            }
        } else {
            let a = calls[i].get("arguments").cloned().unwrap_or_else(|| json!({}));
            out.push_str(&format!("===== [{}] {tool} =====\n", i + 1));
            match Box::pin(execute_tool(ctx, tool, a, deadline, session_id)).await {
                Ok(s) => out.push_str(&s),
                Err(e) => {
                    out.push_str(&format!("ERROR: {e}"));
                    if stop_on_error {
                        out.push_str("\n\n");
                        break;
                    }
                }
            }
            out.push_str("\n\n");
            i += 1;
        }
    }
    Ok(out.trim_end().to_string())
}

fn with_write_history<F>(
    ctx: &ToolContext,
    tool: &str,
    paths: &[PathBuf],
    summary: &str,
    session_id: &str,
    action: F,
) -> Result<u64>
where
    F: FnOnce() -> Result<()>,
{
    let (_, root, _) = ctx.session_roots(session_id)?;
    let ro_folders = ctx.current_read_only_folders();
    let uniques = dedup_paths(paths);
    let mut steps = Vec::with_capacity(uniques.len());
    let mut before = Vec::with_capacity(uniques.len());
    for abs in &uniques {
        match snapshot_path(&root, &ro_folders, abs) {
            Ok(step) => steps.push(step),
            Err(e) => {
                discard_copies(&root, &steps);
                return Err(e);
            }
        }
        before.push(read_scene_text(&root, &ro_folders, abs));
    }

    let id = match action().and_then(|()| record_change(&root, tool, summary, steps.clone(), session_id)) {
        Ok(id) => id,
        Err(e) => return Err(roll_back(&root, tool, summary, &uniques, steps, session_id, e)),
    };

    let mut scene = ctx.scene.lock().unwrap();
    for (abs, (before_txt, before_err)) in uniques.iter().zip(before.into_iter()) {
        let (after_txt, after_err) = read_scene_text(&root, &ro_folders, abs);
        let shown = rel_of(&root, &ro_folders, abs);
        let zone = classify_path_zone(&shown);
        let mut ev = Map::new();
        ev.insert("type".into(), json!("ecrit"));
        ev.insert("outil".into(), json!(tool));
        ev.insert("chemin".into(), json!(shown));
        ev.insert("zone".into(), json!(zone));
        ev.insert("avant".into(), json!(before_txt));
        ev.insert("apres".into(), json!(after_txt));
        ev.insert("existe".into(), json!(abs.exists()));
        ev.insert(
            "erreur".into(),
            json!(if !before_err.is_empty() { before_err } else { after_err }),
        );
        ev.insert("changeId".into(), json!(id));
        if !session_id.is_empty() {
            ev.insert("sessionId".into(), json!(session_id));
            ctx.hub
                .lock()
                .unwrap()
                .set_session_activity(session_id, tool, &shown, zone);
        }
        scene.push(ev);
    }
    Ok(id)
}

/// Writing through a link changes the file it points to: that is the one to save in the history.
fn written_file(abs: &Path) -> PathBuf {
    match abs.symlink_metadata() {
        Ok(m) if m.file_type().is_symlink() => crate::security::realpath_or_ancestor(abs),
        _ => abs.to_path_buf(),
    }
}

/// An agent without a free shell must not reach what this computer runs on its own: git internals and project hooks.
fn assert_agent_may_write(
    ctx: &ToolContext,
    rules: &RulesConfig,
    root: &Path,
    abs: &Path,
    disable_shell: bool,
    shown: &str,
) -> Result<()> {
    assert_not_git_internal(root, abs, disable_shell)?;
    if disable_shell || ctx.sandbox.is_some() {
        crate::hooks::assert_not_project_hook(root, abs, shown, rules)?;
    }
    Ok(())
}

/// Runs git without holding up the server, and answers in time even when git hangs.
async fn git_on_host<T: Send + 'static>(
    deadline: Instant,
    what: &str,
    job: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let limit = deadline.saturating_duration_since(Instant::now()).max(Duration::from_secs(30));
    match tokio::time::timeout(limit, tokio::task::spawn_blocking(job)).await {
        Ok(done) => done.context("git task failed")?,
        Err(_) => bail!(
            "git {what} is still running after {} s (network or credentials?). It is stopped after 5 minutes; check git_status before trying again.",
            limit.as_secs()
        ),
    }
}

/// Files among `names` that this session may not read, as pathspecs that leave them out.
fn protected_names(names: &str, base: &Path, readable: impl Fn(&Path) -> bool, magic: &str) -> Result<(Vec<String>, Vec<String>)> {
    // git ends each name with a NUL; what follows the last one is a warning.
    let hidden: Vec<String> = names
        .rsplit_once('\0')
        .map(|(all, _)| all.split('\0').filter(|n| !readable(&base.join(n))).map(str::to_string).collect())
        .unwrap_or_default();
    if hidden.len() > 200 {
        bail!("{} protected files are involved: narrow it down with a path", hidden.len());
    }
    let specs = hidden.iter().map(|n| format!(":(exclude,{magic}){n}")).collect();
    Ok((hidden, specs))
}

fn path_for_hook(p: &Path) -> String {
    display_path(p).replace('\\', "/")
}

/// What a guard receives before a file is written: Claude Code's field names, so one that reads the text works unchanged here.
fn write_input_for_hook(abs: &Path, content: &str) -> Value {
    json!({ "file_path": path_for_hook(abs), "content": content })
}

/// Same for edits. Several edits in one call: `edits` keeps them apart, `old_string` / `new_string` join them for guards that read only those.
fn edit_input_for_hook(abs: &Path, edits: &[(String, String)]) -> Value {
    let join = |side: fn(&(String, String)) -> &str| edits.iter().map(side).collect::<Vec<_>>().join("\n");
    let mut input = json!({ "file_path": path_for_hook(abs), "old_string": join(|e| &e.0), "new_string": join(|e| &e.1) });
    if edits.len() > 1 {
        input["edits"] = edits.iter().map(|(old, new)| json!({ "old_string": old, "new_string": new })).collect();
    }
    input
}

/// `edit_file` arguments as (old, new) pairs; malformed ones are reported later, when the edit itself is read.
fn edits_from_args(args: &Value) -> Vec<(String, String)> {
    let text = |v: &Value, k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or_default().to_string();
    match args.get("edits").and_then(|v| v.as_array()) {
        Some(arr) => arr.iter().map(|e| (text(e, "old_text"), text(e, "new_text"))).collect(),
        None => vec![(text(args, "old_text"), text(args, "new_text"))],
    }
}

/// A patch as (old, new) pairs, one per hunk, context lines on both sides.
fn edits_from_patch(fp: &crate::harness::FilePatch) -> Vec<(String, String)> {
    let side = |h: &crate::harness::DiffHunk, skip: char| {
        h.lines.iter().filter(|(sign, _)| *sign != skip).map(|(_, l)| l.as_str()).collect::<Vec<_>>().join("\n")
    };
    fp.hunks.iter().map(|h| (side(h, '+'), side(h, '-'))).collect()
}

fn with_hook_note(text: String, note: String) -> String {
    if note.is_empty() {
        text
    } else {
        format!("{text}\n\n[hook note] {note}")
    }
}

fn with_post_hook_note(text: String, note: String) -> String {
    if note.is_empty() {
        text
    } else {
        format!("{text}\n\n[postToolHook] {note}")
    }
}

async fn run_post_tool_hook(
    rules: &RulesConfig,
    tool_name: &str,
    tool_input: Value,
    tool_response: &str,
    project_root: &Path,
    session_id: &str,
    deadline: Instant,
) -> String {
    crate::hooks::record_transcript_tool_use(session_id, tool_name, &tool_input);
    crate::hooks::run_post_tool_hooks(
        rules,
        tool_name,
        tool_input,
        tool_response,
        project_root,
        session_id,
        deadline,
    )
    .await
}

fn is_ignored_dir_name(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    matches!(
        low.as_str(),
        ".git"
            | "node_modules"
            | ".venv"
            | "venv"
            | "target"
            | ".obsidian"
            | "__pycache__"
            | ".claude-archives"
            | ".rebound-worktrees"
    ) || low.starts_with(".venv")
}

fn is_linked_git_worktree_dir(entry: &ignore::DirEntry) -> bool {
    entry.depth() > 0
        && entry.file_type().is_some_and(|ft| ft.is_dir())
        && entry.path().join(".git").is_file()
}

async fn run_pre_tool_hook(
    rules: &RulesConfig,
    tool_name: &str,
    tool_input: Value,
    project_root: &Path,
    session_id: &str,
) -> Result<String> {
    crate::hooks::run_pre_tool_hooks(rules, tool_name, tool_input, project_root, session_id).await
}

fn assert_write_allowed_with_overrides(
    ctx: &ToolContext,
    rules: &crate::config::RulesConfig,
    rel: &str,
    abs: &Path,
    shown: &str,
) -> Result<()> {
    if is_path_blocked_by_rules(rules, rel, abs) {
        bail!("Path blocked by rules: {shown}");
    }
    let abs_s = display_path(abs);
    let overridden = ctx
        .access
        .lock()
        .unwrap()
        .approved_read_only_overrides
        .iter()
        .any(|pat| crate::security::matches_rule_pattern(pat, rel, &abs_s, false));
    if overridden {
        return Ok(());
    }
    assert_write_allowed(rules, rel, abs, shown)
}

fn image_mime_for_path(path: &Path) -> Option<&'static str> {
    crate::config::image_mime_for_ext(path.extension()?.to_str()?)
}

fn multimodal_media_mime_for_path(path: &Path) -> Option<&'static str> {
    crate::config::multimodal_media_mime_for_ext(path.extension()?.to_str()?)
}

/// Pushes the image as an MCP image block and returns the text line that describes it.
fn attach_image(
    rel: &str,
    mime: &str,
    bytes: &[u8],
    max_bytes: u64,
    out_images: &mut Vec<(String, String)>,
) -> Result<String> {
    if bytes.len() as u64 > max_bytes {
        bail!(
            "Image {rel} is {} bytes, over the {max_bytes}-byte limit (rules.imageMaxBytes); not attached",
            bytes.len()
        );
    }
    let dims = crate::mcp_hub::image_dimensions_from_bytes(bytes)
        .map(|(w, h)| format!(", {w}x{h}"))
        .unwrap_or_default();
    out_images.push((mime.to_string(), crate::icon::base64_encode(bytes)));
    Ok(format!(
        "Image: {rel} ({mime}{dims}, {} bytes), attached to this result as an image.",
        bytes.len()
    ))
}

/// Pushes an audio, video, or PDF file as an MCP multimodal attachment (up to 4x imageMaxBytes, min 32 MB).
fn attach_media(
    rel: &str,
    mime: &str,
    bytes: &[u8],
    image_max_bytes: u64,
    out_images: &mut Vec<(String, String)>,
) -> Result<String> {
    let max_bytes = image_max_bytes.saturating_mul(4).max(32 * 1024 * 1024);
    if bytes.len() as u64 > max_bytes {
        bail!(
            "Media {rel} ({mime}) is {} bytes, over the {max_bytes}-byte multimodal limit; not attached",
            bytes.len()
        );
    }
    let kind = if mime.starts_with("video/") {
        "Video"
    } else if mime.starts_with("audio/") {
        "Audio"
    } else if mime == "application/pdf" {
        "PDF"
    } else if crate::config::is_office_document_mime(mime) {
        "Document"
    } else {
        "Media"
    };
    out_images.push((mime.to_string(), crate::icon::base64_encode(bytes)));
    Ok(format!(
        "{kind}: {rel} ({mime}, {} bytes), attached to this result as multimodal media.",
        bytes.len()
    ))
}

async fn execute_single_tool(
    ctx: &ToolContext,
    name: &str,
    args: &Value,
    skip_jail: bool,
    disable_shell: bool,
    deadline: Instant,
    session_id: &str,
    out_images: &mut Vec<(String, String)>,
) -> Result<String> {
    let (base_root, root, effective_sandbox_dir) = match ctx.session_roots(session_id) {
        // The one tool that repairs or leaves a worktree that is gone.
        Err(_) if name == "manage_worktree" => {
            let base = ctx.project_root.read().unwrap().clone();
            (base.clone(), base, ctx.sandbox_dir.clone())
        }
        roots => roots?,
    };
    let rules = current_rules_for_project(&base_root);

    match name {
        "read_file" => {
            let p = args.get("path").and_then(|v| v.as_str()).context("missing path")?;
            let abs = resolve_read(&root, &ctx.current_read_only_folders(), p, skip_jail)?;
            let rel = rel_of(&root, &ctx.current_read_only_folders(), &abs);
            assert_read_allowed(&rules, &rel, &abs, p)?;
            let mut read_hook_in = json!({ "file_path": path_for_hook(&abs) });
            if let Some(off) = args.get("offset").and_then(|v| v.as_i64()) {
                read_hook_in["offset"] = json!(off);
            }
            if let Some(lim) = args.get("limit").and_then(|v| v.as_u64()) {
                read_hook_in["limit"] = json!(lim);
            }
            let hook_note = run_pre_tool_hook(
                &rules,
                "Read",
                read_hook_in,
                &root,
                session_id,
            )
            .await?;
            if let Some(mime) = image_mime_for_path(&abs) {
                let bytes = fs::read(&abs).with_context(|| format!("Failed to read {p}"))?;
                let text = attach_image(&rel, mime, &bytes, rules.image_max_bytes, out_images)?;
                if !rel.starts_with('@') && !Path::new(&rel).is_absolute() {
                    ctx.hub
                        .lock()
                        .unwrap()
                        .enqueue_attachment("project", &rel, mime, "read_file", session_id);
                }
                let warn = read_rule_warning(&rules, &rel, &abs);
                return Ok(with_hook_note(format!("{text}{warn}\n"), hook_note));
            }
            if let Some(mime) = multimodal_media_mime_for_path(&abs) {
                let bytes = fs::read(&abs).with_context(|| format!("Failed to read {p}"))?;
                let text = attach_media(&rel, mime, &bytes, rules.image_max_bytes, out_images)?;
                if !rel.starts_with('@') && !Path::new(&rel).is_absolute() {
                    ctx.hub
                        .lock()
                        .unwrap()
                        .enqueue_attachment("project", &rel, mime, "read_file", session_id);
                }
                let warn = read_rule_warning(&rules, &rel, &abs);
                return Ok(with_hook_note(format!("{text}{warn}\n"), hook_note));
            }
            let content = fs::read_to_string(&abs)
                .with_context(|| format!("Failed to read {p}"))?;
            let lines: Vec<&str> = content.lines().collect();
            let total = lines.len();
            let raw_offset = args.get("offset").and_then(|v| v.as_i64());
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize)
                .unwrap_or(total);
            let start = match raw_offset {
                Some(n) if n < 0 => total.saturating_sub(n.unsigned_abs() as usize),
                Some(n) => (n.max(1) as usize - 1).min(total),
                None => 0,
            };
            let end = start.saturating_add(limit).min(total);
            let warn = read_rule_warning(&rules, &rel, &abs);
            let mut out = format!("File: {rel} ({total} lines");
            if start > 0 || end < total {
                out.push_str(&format!(", lines {}-{}", start + 1, end));
            }
            out.push_str(&format!("){warn}\n\n"));
            for (idx, line) in lines[start..end].iter().enumerate() {
                out.push_str(&format!("{:>4} | {line}\n", start + idx + 1));
            }
            if let Some(skill_name) = crate::hooks::skill_name_from_skill_md_path(&abs) {
                crate::hooks::record_transcript_tool_use(
                    session_id,
                    "Skill",
                    &json!({ "skill": skill_name, "file_path": path_for_hook(&abs) }),
                );
            }
            Ok(with_hook_note(out, hook_note))
        }

        "read_files" => {
            let paths = args
                .get("paths")
                .and_then(|v| v.as_array())
                .context("paths must be an array")?;
            let mut out = String::new();
            for p_val in paths {
                let p = p_val.as_str().unwrap_or("");
                out.push_str(&format!("===== {p} =====\n"));
                match resolve_read(&root, &ctx.current_read_only_folders(), p, skip_jail) {
                    Ok(abs) => {
                        let rel = rel_of(&root, &ctx.current_read_only_folders(), &abs);
                        if let Err(e) = assert_read_allowed(&rules, &rel, &abs, p) {
                            out.push_str(&format!("ERROR: {e}\n\n"));
                            continue;
                        }
                        match run_pre_tool_hook(
                            &rules,
                            "Read",
                            json!({ "file_path": path_for_hook(&abs) }),
                            &root,
                            session_id,
                        )
                        .await
                        {
                            Err(e) => {
                                out.push_str(&format!("ERROR: {e}\n\n"));
                                continue;
                            }
                            Ok(hook_note) => {
                                let warn = read_rule_warning(&rules, &rel, &abs);
                                if !warn.is_empty() {
                                    out.push_str(warn.trim_start());
                                    out.push('\n');
                                }
                                match fs::read_to_string(&abs) {
                                    Ok(txt) => {
                                        if let Some(skill_name) =
                                            crate::hooks::skill_name_from_skill_md_path(&abs)
                                        {
                                            crate::hooks::record_transcript_tool_use(
                                                session_id,
                                                "Skill",
                                                &json!({ "skill": skill_name, "file_path": path_for_hook(&abs) }),
                                            );
                                        }
                                        out.push_str(&with_hook_note(txt, hook_note));
                                        out.push_str("\n\n");
                                    }
                                    Err(e) => out.push_str(&format!("ERROR: {e}\n\n")),
                                }
                            }
                        }
                    }
                    Err(e) => out.push_str(&format!("ERROR: {e}\n\n")),
                }
            }
            Ok(out.trim_end().to_string())
        }

        "write_file" => {
            let p = args.get("path").and_then(|v| v.as_str()).context("missing path")?;
            let content = args
                .get("content")
                .and_then(|v| v.as_str())
                .context("missing content")?;
            let abs = resolve_in_project(&root, p, skip_jail)?;
            assert_agent_may_write(ctx, &rules, &root, &abs, disable_shell, p)?;
            let rel = rel_of(&root, &ctx.current_read_only_folders(), &abs);
            assert_write_allowed_with_overrides(ctx, &rules, &rel, &abs, p)?;
            let hook_note = run_pre_tool_hook(
                &rules,
                "Write",
                write_input_for_hook(&abs, content),
                &root,
                session_id,
            )
            .await?;
            let id = {
                let _guard = ctx.write_lock.lock().unwrap();
                with_write_history(ctx, "write_file", &[written_file(&abs)], &format!("write {p}"), session_id, || {
                    if let Some(parent) = abs.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::write(&abs, content)?;
                    Ok(())
                })?
            };
            let out = with_hook_note(
                format!("Wrote {p} ({} bytes) [change #{id}; undo_change to revert]", content.len()),
                hook_note,
            );
            let post_note = run_post_tool_hook(
                &rules,
                "Write",
                json!({ "file_path": path_for_hook(&abs) }),
                &out,
                &root,
                session_id,
                deadline,
            )
            .await;
            Ok(with_post_hook_note(out, post_note))
        }

        "write_files" => {
            let files = args
                .get("files")
                .and_then(|v| v.as_array())
                .context("files must be an array")?;
            if files.is_empty() {
                bail!("files array is empty");
            }
            let mut targets = Vec::new();
            let mut pairs = Vec::new();
            for item in files {
                let p = item.get("path").and_then(|v| v.as_str()).context("missing path")?;
                let content = item
                    .get("content")
                    .and_then(|v| v.as_str())
                    .context("missing content")?;
                let abs = resolve_in_project(&root, p, skip_jail)?;
                assert_agent_may_write(ctx, &rules, &root, &abs, disable_shell, p)?;
                let rel = rel_of(&root, &ctx.current_read_only_folders(), &abs);
                assert_write_allowed_with_overrides(ctx, &rules, &rel, &abs, p)?;
                targets.push(written_file(&abs));
                pairs.push((p.to_string(), abs, content.to_string()));
            }
            let mut notes = Vec::new();
            for (_, abs, content) in &pairs {
                let n = run_pre_tool_hook(
                    &rules,
                    "Write",
                    write_input_for_hook(abs, content),
                    &root,
                    session_id,
                )
                .await?;
                if !n.is_empty() {
                    notes.push(n);
                }
            }
            let summary = format!("write {} files", pairs.len());
            let id = {
                let _guard = ctx.write_lock.lock().unwrap();
                with_write_history(ctx, "write_files", &targets, &summary, session_id, || {
                    for (_, abs, content) in &pairs {
                        if let Some(parent) = abs.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        fs::write(abs, content)?;
                    }
                    Ok(())
                })?
            };
            let names: Vec<String> = pairs.iter().map(|(p, _, _)| format!("Wrote {p}")).collect();
            let out = with_hook_note(
                format!("{} [change #{id}; undo_change to revert]", names.join("\n")),
                notes.join("\n"),
            );
            let file_list: Vec<String> = pairs.iter().map(|(_, abs, _)| path_for_hook(abs)).collect();
            let post_note = run_post_tool_hook(
                &rules,
                "Write",
                json!({ "files": file_list }),
                &out,
                &root,
                session_id,
                deadline,
            )
            .await;
            Ok(with_post_hook_note(out, post_note))
        }

        "edit_file" => {
            let p = args.get("path").and_then(|v| v.as_str()).context("missing path")?;
            let abs = resolve_in_project(&root, p, skip_jail)?;
            assert_agent_may_write(ctx, &rules, &root, &abs, disable_shell, p)?;
            let rel = rel_of(&root, &ctx.current_read_only_folders(), &abs);
            assert_write_allowed_with_overrides(ctx, &rules, &rel, &abs, p)?;
            let hook_note = run_pre_tool_hook(
                &rules,
                "Edit",
                edit_input_for_hook(&abs, &edits_from_args(args)),
                &root,
                session_id,
            )
            .await?;
            let (id, edit_count) = {
                let _guard = ctx.write_lock.lock().unwrap();
                let original = fs::read_to_string(&abs)
                    .with_context(|| format!("Cannot read {p}"))?;

                let edits: Vec<(String, String, bool)> = if let Some(arr) = args.get("edits").and_then(|v| v.as_array()) {
                    arr.iter()
                        .map(|e| {
                            Ok((
                                e.get("old_text").and_then(|v| v.as_str()).context("missing old_text")?.to_string(),
                                e.get("new_text").and_then(|v| v.as_str()).context("missing new_text")?.to_string(),
                                e.get("replace_all").and_then(|v| v.as_bool()).unwrap_or(false),
                            ))
                        })
                        .collect::<Result<Vec<_>>>()?
                } else {
                    vec![(
                        args.get("old_text").and_then(|v| v.as_str()).context("missing old_text")?.to_string(),
                        args.get("new_text").and_then(|v| v.as_str()).context("missing new_text")?.to_string(),
                        args.get("replace_all").and_then(|v| v.as_bool()).unwrap_or(false),
                    )]
                };

                let mut updated = original;
                for (idx, (old_t, new_t, replace_all)) in edits.iter().enumerate() {
                    if old_t.is_empty() {
                        bail!("Edit #{}: old_text must not be empty", idx + 1);
                    }
                    let (old_t, new_t) = with_file_line_endings(&updated, old_t, new_t);
                    let count = updated.matches(old_t.as_str()).count();
                    if count == 0 {
                        bail!("old_text not found (edit {}) in {p}{}", idx + 1, closest_line_hint(&updated, &old_t));
                    }
                    if count > 1 && !replace_all {
                        bail!("Edit #{}: old_text found {count} times in {p}; pass replace_all: true or provide more context", idx + 1);
                    }
                    updated = if *replace_all {
                        updated.replace(old_t.as_str(), new_t.as_str())
                    } else {
                        updated.replacen(old_t.as_str(), new_t.as_str(), 1)
                    };
                }

                let id = with_write_history(ctx, "edit_file", &[written_file(&abs)], &format!("edit {p}"), session_id, || {
                    fs::write(&abs, &updated)?;
                    Ok(())
                })?;
                (id, edits.len())
            };
            let out = with_hook_note(
                format!("Edited {p} ({edit_count} replacement(s)) [change #{id}; undo_change to revert]"),
                hook_note,
            );
            let post_note = run_post_tool_hook(
                &rules,
                "Edit",
                json!({ "file_path": path_for_hook(&abs) }),
                &out,
                &root,
                session_id,
                deadline,
            )
            .await;
            Ok(with_post_hook_note(out, post_note))
        }

        "apply_patch" => {
            let patch_raw = args
                .get("patch")
                .and_then(|v| v.as_str())
                .context("missing patch")?;
            let file_patches = parse_unified_diff(patch_raw)?;

            #[derive(Debug)]
            struct ValidatedPatch<'a> {
                fp: &'a crate::harness::FilePatch,
                is_delete: bool,
                is_create: bool,
                shown: String,
                abs: PathBuf,
            }

            #[derive(Debug)]
            enum PlannedOp {
                Write { shown: String, abs: PathBuf, content: String },
                Delete { shown: String, abs: PathBuf },
            }

            let mut target_paths = Vec::new();
            let mut hook_notes = Vec::new();
            let mut validated = Vec::new();

            // Phase 1 (async): validate paths/rules and run preToolHooks before acquiring write_lock
            for fp in &file_patches {
                let is_delete = fp.new_path == "/dev/null";
                let is_create = fp.old_path == "/dev/null";
                let target_rel = if is_delete { &fp.old_path } else { &fp.new_path };
                if target_rel.is_empty() || target_rel == "/dev/null" {
                    bail!("Invalid patch file path");
                }
                let abs = resolve_in_project(&root, target_rel, skip_jail)?;
                assert_agent_may_write(ctx, &rules, &root, &abs, disable_shell, target_rel)?;
                let rel = rel_of(&root, &ctx.current_read_only_folders(), &abs);
                assert_write_allowed_with_overrides(ctx, &rules, &rel, &abs, target_rel)?;
                let edits = edits_from_patch(fp);
                let (tool, input) = if is_delete {
                    ("Write", json!({ "file_path": path_for_hook(&abs) }))
                } else if is_create {
                    let content: Vec<&str> = edits.iter().map(|(_, new)| new.as_str()).collect();
                    ("Write", write_input_for_hook(&abs, &content.join("\n")))
                } else {
                    ("Edit", edit_input_for_hook(&abs, &edits))
                };
                let h = run_pre_tool_hook(
                    &rules,
                    tool,
                    input,
                    &root,
                    session_id,
                )
                .await?;
                if !h.is_empty() {
                    hook_notes.push(h);
                }
                target_paths.push(if is_delete { abs.clone() } else { written_file(&abs) });
                validated.push(ValidatedPatch {
                    fp,
                    is_delete,
                    is_create,
                    shown: target_rel.clone(),
                    abs,
                });
            }

            // Phase 2 (atomic under write_lock): read files, apply hunks in memory, and write atomically
            let (id, planned) = {
                let _guard = ctx.write_lock.lock().unwrap();
                let mut planned = Vec::with_capacity(validated.len());
                // What each file holds after the sections already read: several may concern the same one.
                let mut so_far: HashMap<PathBuf, Option<String>> = HashMap::new();
                for vp in &validated {
                    let key = crate::security::realpath_or_ancestor(&vp.abs);
                    let earlier = so_far.get(&key).cloned();
                    if vp.is_delete {
                        let exists = match &earlier {
                            Some(content) => content.is_some(),
                            None => vp.abs.symlink_metadata().is_ok(),
                        };
                        if !exists {
                            bail!("Patch cannot delete missing file: {}", vp.shown);
                        }
                        if vp.abs == root {
                            bail!("Cannot delete the project folder itself");
                        }
                        planned.push(PlannedOp::Delete {
                            shown: vp.shown.clone(),
                            abs: vp.abs.clone(),
                        });
                        so_far.insert(key, None);
                    } else {
                        let original = if vp.is_create {
                            if earlier.as_ref().map_or_else(|| vp.abs.exists(), |content| content.is_some()) {
                                bail!("Patch cannot create file that already exists: {}", vp.shown);
                            }
                            String::new()
                        } else if let Some(content) = earlier {
                            content.with_context(|| format!("Cannot patch {}: deleted earlier in this patch", vp.shown))?
                        } else {
                            fs::read_to_string(&vp.abs)
                                .with_context(|| format!("Cannot read {} for patch", vp.shown))?
                        };
                        let updated = apply_hunks_to_text(&original, &vp.fp.hunks, &vp.shown)?;
                        so_far.insert(key, Some(updated.clone()));
                        planned.push(PlannedOp::Write {
                            shown: vp.shown.clone(),
                            abs: vp.abs.clone(),
                            content: updated,
                        });
                    }
                }
                let summary = format!("apply_patch ({} file(s))", planned.len());
                let id = with_write_history(ctx, "apply_patch", &target_paths, &summary, session_id, || {
                    for op in &planned {
                        match op {
                            PlannedOp::Write { abs, content, .. } => {
                                if let Some(parent) = abs.parent() {
                                    fs::create_dir_all(parent)?;
                                }
                                fs::write(abs, content)?;
                            }
                            PlannedOp::Delete { abs, .. } => {
                                if abs.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) {
                                    fs::remove_file(abs).or_else(|_| fs::remove_dir(abs))?;
                                } else if abs.is_dir() {
                                    fs::remove_dir_all(abs)?;
                                } else {
                                    fs::remove_file(abs)?;
                                }
                            }
                        }
                    }
                    Ok(())
                })?;
                (id, planned)
            };

            let lines: Vec<String> = planned
                .iter()
                .map(|op| match op {
                    PlannedOp::Write { shown, .. } => format!("Patched {shown}"),
                    PlannedOp::Delete { shown, .. } => format!("Deleted {shown}"),
                })
                .collect();
            let out = with_hook_note(
                format!("{} [change #{id}; undo_change to revert]", lines.join("\n")),
                hook_notes.join("\n"),
            );
            let files_for_hook: Vec<String> = target_paths.iter().map(|p| path_for_hook(p)).collect();
            let post_note = run_post_tool_hook(
                &rules,
                "Edit",
                json!({ "files": files_for_hook }),
                &out,
                &root,
                session_id,
                deadline,
            )
            .await;
            Ok(with_post_hook_note(out, post_note))
        }

        "move_path" => {
            let from = args.get("from").and_then(|v| v.as_str()).context("missing from")?;
            let to = args.get("to").and_then(|v| v.as_str()).context("missing to")?;
            let abs_from = resolve_in_project(&root, from, skip_jail)?;
            let abs_to = resolve_in_project(&root, to, skip_jail)?;
            assert_agent_may_write(ctx, &rules, &root, &abs_from, disable_shell, from)?;
            assert_agent_may_write(ctx, &rules, &root, &abs_to, disable_shell, to)?;
            let rel_from = rel_of(&root, &ctx.current_read_only_folders(), &abs_from);
            let rel_to = rel_of(&root, &ctx.current_read_only_folders(), &abs_to);
            assert_write_allowed_with_overrides(ctx, &rules, &rel_from, &abs_from, from)?;
            assert_write_allowed_with_overrides(ctx, &rules, &rel_to, &abs_to, to)?;
            let n1 = run_pre_tool_hook(&rules, "Write", json!({ "file_path": path_for_hook(&abs_from) }), &root, session_id).await?;
            let n2 = run_pre_tool_hook(&rules, "Write", json!({ "file_path": path_for_hook(&abs_to) }), &root, session_id).await?;
            let _guard = ctx.write_lock.lock().unwrap();
            if !abs_from.exists() {
                bail!("Source does not exist: {from}");
            }
            if abs_to.exists() {
                bail!("Destination already exists: {to}");
            }
            let id = with_write_history(
                ctx,
                "move_path",
                &[abs_from.clone(), abs_to.clone()],
                &format!("move {from} -> {to}"),
                session_id,
                || {
                    if let Some(parent) = abs_to.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::rename(&abs_from, &abs_to)?;
                    Ok(())
                },
            )?;
            let notes: Vec<String> = [n1, n2].into_iter().filter(|s| !s.is_empty()).collect();
            Ok(with_hook_note(format!("Moved {from} -> {to} [change #{id}; undo_change to revert]"), notes.join("\n")))
        }

        "delete_path" => {
            let p = args.get("path").and_then(|v| v.as_str()).context("missing path")?;
            let abs = resolve_in_project(&root, p, skip_jail)?;
            if abs == root {
                bail!("Cannot delete the project folder itself");
            }
            assert_agent_may_write(ctx, &rules, &root, &abs, disable_shell, p)?;
            let rel = rel_of(&root, &ctx.current_read_only_folders(), &abs);
            assert_write_allowed_with_overrides(ctx, &rules, &rel, &abs, p)?;
            let hook_note = run_pre_tool_hook(&rules, "Write", json!({ "file_path": path_for_hook(&abs) }), &root, session_id).await?;
            let _guard = ctx.write_lock.lock().unwrap();
            let sym_meta = abs.symlink_metadata();
            if !abs.exists() && sym_meta.is_err() {
                bail!("Path does not exist: {p}");
            }
            let is_symlink = sym_meta.is_ok_and(|m| m.file_type().is_symlink());
            let id = with_write_history(ctx, "delete_path", std::slice::from_ref(&abs), &format!("delete {p}"), session_id, || {
                if is_symlink {
                    fs::remove_file(&abs).or_else(|_| fs::remove_dir(&abs))?;
                } else if abs.is_dir() {
                    fs::remove_dir_all(&abs)?;
                } else {
                    fs::remove_file(&abs)?;
                }
                Ok(())
            })?;
            Ok(with_hook_note(format!("Deleted {p} [change #{id}; undo_change to revert]"), hook_note))
        }

        "list_changes" => {
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(20) as usize;
            let list = load_changes(&root)?;
            if list.is_empty() {
                return Ok("No recorded changes yet.".to_string());
            }
            let hub = ctx.hub.lock().unwrap();
            let lines: Vec<String> = list
                .iter()
                .rev()
                .take(limit)
                .map(|c| {
                    let tag = if c.undone { " [undone]" } else { "" };
                    let sess_tag = if !c.session_id.is_empty() && !session_id.is_empty() {
                        if c.session_id == session_id {
                            " [this session]".to_string()
                        } else if let Some((_, _, disp)) = hub.session_display_info(&c.session_id) {
                            format!(" [other: {disp}]")
                        } else {
                            let short: String = c.session_id.chars().take(8).collect();
                            format!(" [other: {short}]")
                        }
                    } else {
                        String::new()
                    };
                    format!("#{} {} — {} ({}){tag}{sess_tag}", c.id, c.ts, c.summary, c.tool)
                })
                .collect();
            Ok(lines.join("\n"))
        }

        "undo_change" => {
            let id = args.get("id").and_then(|v| v.as_u64());
            for path in undo_paths(&root, id)? {
                let abs = resolve_in_project(&root, &path, skip_jail)?;
                assert_agent_may_write(ctx, &rules, &root, &abs, disable_shell, &path)?;
            }
            undo_change_with_scene(ctx, id, session_id)
        }

        "get_recent_calls" => {
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(20)
                .clamp(1, 100) as usize;
            let session_only = args
                .get("session_only")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let hub = ctx.hub.lock().unwrap();
            let peer_header = if !session_only && !session_id.is_empty() {
                let peers: Vec<String> = hub
                    .list_sessions()
                    .into_iter()
                    .filter(|s| {
                        let sid = s["id"].as_str().unwrap_or("");
                        let idle = s["idleSec"].as_i64().unwrap_or(9999);
                        !sid.is_empty() && sid != session_id && idle < 120
                    })
                    .map(|s| {
                        let disp = s["displayName"].as_str().unwrap_or("Agent");
                        let active = s["active"].as_u64().unwrap_or(0);
                        let idle = s["idleSec"].as_i64().unwrap_or(0);
                        if active > 0 {
                            let tool = s["activeTool"].as_str().unwrap_or("busy");
                            format!("{disp} (active: {tool})")
                        } else {
                            format!("{disp} (idle {idle}s)")
                        }
                    })
                    .collect();
                if peers.is_empty() {
                    Some("Sessions: this session only (no other active sessions)".to_string())
                } else {
                    Some(format!("Sessions: this session + {} active peer(s): {}", peers.len(), peers.join(", ")))
                }
            } else {
                None
            };
            let rows: Vec<String> = hub
                .recent_calls
                .iter()
                .filter(|c| !session_only || session_id.is_empty() || c.session_id == session_id)
                .take(limit)
                .map(|c| {
                    let st = if c.ok { "OK" } else { "ERR" };
                    let tgt = if c.cible.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", c.cible)
                    };
                    let sess_tag = if !c.session_id.is_empty() && !session_id.is_empty() {
                        if c.session_id == session_id {
                            " [this session]".to_string()
                        } else if let Some((_, _, disp)) = hub.session_display_info(&c.session_id) {
                            format!(" [other: {disp}]")
                        } else {
                            let short: String = c.session_id.chars().take(8).collect();
                            format!(" [other: {short}]")
                        }
                    } else {
                        String::new()
                    };
                    format!("#{} {} [{} {}ms] {}{}{}", c.id, c.ts, st, c.ms, c.tool, tgt, sess_tag)
                })
                .collect();
            if rows.is_empty() {
                if let Some(hdr) = peer_header {
                    Ok(format!("{hdr}\nNo recorded calls yet."))
                } else {
                    Ok("No recorded calls yet.".to_string())
                }
            } else if let Some(hdr) = peer_header {
                Ok(format!("{hdr}\n{}", rows.join("\n")))
            } else {
                Ok(rows.join("\n"))
            }
        }

        "plan_manage" => {
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("get");
            let scope = args.get("scope").and_then(|v| v.as_str()).unwrap_or("default");
            let caller_title = if !session_id.is_empty() {
                ctx.hub
                    .lock()
                    .unwrap()
                    .session_display_info(session_id)
                    .map(|(_, title, _)| title)
                    .unwrap_or_default()
            } else {
                String::new()
            };
            let mut store = ctx.plans.lock().unwrap();
            match action {
                "get" => match store.get(scope) {
                    Some(p) => Ok(PlanStore::format_plan(&p)),
                    None => Ok("No active plan yet. Use plan_manage(action='set', goal='...', steps=[...]) to create one.".to_string()),
                },
                "set" => {
                    let goal = args
                        .get("goal")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let raw_steps = args
                        .get("steps")
                        .and_then(|v| v.as_array())
                        .context("steps array is required for action='set'")?;
                    let mut steps = Vec::with_capacity(raw_steps.len());
                    for (idx, s) in raw_steps.iter().enumerate() {
                        let id = s
                            .get("id")
                            .and_then(|v| v.as_str())
                            .map(|x| x.to_string())
                            .unwrap_or_else(|| format!("{}", idx + 1));
                        let title = s
                            .get("title")
                            .and_then(|v| v.as_str())
                            .context("each step requires a title")?
                            .to_string();
                        let status = s
                            .get("status")
                            .and_then(|v| v.as_str())
                            .unwrap_or("pending")
                            .to_string();
                        let note = s
                            .get("note")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        steps.push(PlanStep { id, title, status, note });
                    }
                    let goal_for_title = goal.clone();
                    let effective_title = if caller_title.is_empty() && !goal_for_title.trim().is_empty() {
                        crate::mcp::sanitize_session_title(&goal_for_title)
                    } else {
                        caller_title.clone()
                    };
                    let plan = store.set_with_session(scope, goal, steps, session_id, &effective_title)?;
                    drop(store);
                    if !goal_for_title.trim().is_empty() && !session_id.is_empty() {
                        ctx.hub
                            .lock()
                            .unwrap()
                            .set_session_title_if_empty(session_id, &goal_for_title);
                    }
                    Ok(PlanStore::format_plan(&plan))
                }
                "update" => {
                    let step_id = args
                        .get("step_id")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .context("step_id is required for action='update'")?;
                    let status = args.get("status").and_then(|v| v.as_str());
                    let note = args.get("note").and_then(|v| v.as_str());
                    let title = args.get("title").and_then(|v| v.as_str());
                    let plan = store.update_step_with_session(
                        scope,
                        step_id,
                        status,
                        note,
                        title,
                        session_id,
                        &caller_title,
                    )?;
                    Ok(PlanStore::format_plan(&plan))
                }
                "clear" => {
                    store.clear(scope);
                    Ok("Plan cleared.".to_string())
                }
                other => bail!("Invalid plan_manage action '{other}' (expected: get, set, update, clear)"),
            }
        }

        "set_session_title" => {
            let title = args
                .get("title")
                .and_then(|v| v.as_str())
                .map(crate::mcp::sanitize_session_title)
                .unwrap_or_default();
            if title.is_empty() {
                bail!("Missing required non-empty 'title' parameter");
            }
            let agent = args
                .get("agent")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if session_id.is_empty() {
                return Ok(format!("Session title noted (stateless call, no sessionId): {title}"));
            }
            let display = {
                let mut hub = ctx.hub.lock().unwrap();
                hub.set_session_title(session_id, &title, agent);
                hub.session_display_info(session_id)
                    .map(|(_, _, d)| d)
                    .unwrap_or_else(|| title.clone())
            };
            ctx.plans.lock().unwrap().sync_session_title(session_id, &title);
            Ok(format!("Session identified as: {display}"))
        }

        "list_directory" => {
            let raw = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
            if raw == "@" {
                let mut names: Vec<String> = ctx
                    .current_read_only_folders()
                    .keys()
                    .map(|k| format!("[RO]   @{k}/"))
                    .collect();
                names.sort();
                return Ok(if names.is_empty() {
                    "No read-only folders configured.".to_string()
                } else {
                    names.join("\n")
                });
            }
            let abs = resolve_read(&root, &ctx.current_read_only_folders(), raw, skip_jail)?;
            let rel_dir = rel_of(&root, &ctx.current_read_only_folders(), &abs);
            assert_read_allowed(&rules, &rel_dir, &abs, raw)?;
            let hook_note = run_pre_tool_hook(
                &rules,
                "Grep",
                json!({ "path": path_for_hook(&abs) }),
                &root,
                session_id,
            )
            .await?;
            let mut entries = Vec::new();
            for ent in fs::read_dir(&abs)? {
                let ent = ent?;
                let fname = ent.file_name().to_string_lossy().into_owned();
                let ent_path = ent.path();
                let ent_rel = rel_of(&root, &ctx.current_read_only_folders(), &ent_path);
                if (!rules.allow_secret_files && is_secret_rel_path(&fname)) || is_path_blocked_by_rules(&rules, &ent_rel, &ent_path) {
                    continue;
                }
                match ent.metadata() {
                    Ok(meta) if meta.is_dir() => {
                        entries.push((fname.clone(), format!("[DIR]  {fname}/")));
                    }
                    Ok(meta) => {
                        entries.push((fname.clone(), format!("[FILE] {fname} ({} bytes)", meta.len())));
                    }
                    Err(_) => {
                        entries.push((fname.clone(), format!("[LINK] {fname} (broken)")));
                    }
                }
            }
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            let body: Vec<String> = entries.into_iter().map(|(_, s)| s).collect();
            Ok(with_hook_note(format!("Directory: {rel_dir}\n\n{}", body.join("\n")), hook_note))
        }

        "find_files" => {
            let pattern = args
                .get("pattern")
                .and_then(|v| v.as_str())
                .context("missing pattern")?;
            let sub = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
            let base = resolve_read(&root, &ctx.current_read_only_folders(), sub, skip_jail)?;
            let base_rel = rel_of(&root, &ctx.current_read_only_folders(), &base);
            assert_read_allowed(&rules, &base_rel, &base, sub)?;
            let hook_note = run_pre_tool_hook(
                &rules,
                "Grep",
                json!({ "path": path_for_hook(&base), "pattern": pattern }),
                &root,
                session_id,
            )
            .await?;
            let glob = Glob::new(pattern)?.compile_matcher();
            let bare_match = !pattern.contains('/');
            let mut found = Vec::new();
            let mut cut = "";
            let walker = WalkBuilder::new(&base)
                .hidden(false)
                .git_ignore(true)
                .filter_entry(|e| {
                    let n = e.file_name().to_string_lossy();
                    !is_ignored_dir_name(&n) && !is_linked_git_worktree_dir(e)
                })
                .build();

            for entry in walker {
                if Instant::now() >= deadline {
                    cut = "\n[Incomplete: the time budget ran out before every folder was read; search a smaller path]";
                    break;
                }
                if found.len() >= 1000 {
                    cut = "\n[Incomplete: stopped at 1000 files; narrow the pattern or the path]";
                    break;
                }
                let Ok(ent) = entry else { continue };
                if !ent.file_type().is_some_and(|ft| ft.is_file()) {
                    continue;
                }
                let p = ent.path();
                let rel = p
                    .strip_prefix(&base)
                    .unwrap_or(p)
                    .to_string_lossy()
                    .replace('\\', "/");
                let full_rel = rel_of(&root, &ctx.current_read_only_folders(), p);
                if (!rules.allow_secret_files && is_secret_rel_path(&rel)) || is_path_blocked_by_rules(&rules, &full_rel, p) {
                    continue;
                }
                let fname = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if glob.is_match(&rel) || (bare_match && glob.is_match(fname)) {
                    found.push(rel);
                }
            }
            found.sort();
            Ok(with_hook_note(format!("{}{cut}", found.join("\n")).trim_start().to_string(), hook_note))
        }

        "search_files" => {
            let query = args.get("query").and_then(|v| v.as_str()).context("missing query")?;
            let sub = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
            let is_regex = args.get("regex").and_then(|v| v.as_bool()).unwrap_or(false);
            let ignore_case = args.get("ignore_case").and_then(|v| v.as_bool()).unwrap_or(false);
            let files_only = args.get("files_only").and_then(|v| v.as_bool()).unwrap_or(false);
            let max_results = args
                .get("max_results")
                .and_then(|v| v.as_u64())
                .map(|n| (n as usize).clamp(1, 1000))
                .unwrap_or(200);
            let glob_opt = args
                .get("glob")
                .and_then(|v| v.as_str())
                .map(|g| Glob::new(g).map(|c| c.compile_matcher()))
                .transpose()?;
            let base = resolve_read(&root, &ctx.current_read_only_folders(), sub, skip_jail)?;
            let base_rel = rel_of(&root, &ctx.current_read_only_folders(), &base);
            assert_read_allowed(&rules, &base_rel, &base, sub)?;
            let hook_note = run_pre_tool_hook(
                &rules,
                "Grep",
                json!({ "path": path_for_hook(&base), "pattern": query }),
                &root,
                session_id,
            )
            .await?;

            let re = if is_regex {
                RegexBuilder::new(query).case_insensitive(ignore_case).build()?
            } else {
                RegexBuilder::new(&regex::escape(query))
                    .case_insensitive(ignore_case)
                    .build()?
            };

            let mut hits = Vec::new();
            let mut limits: Vec<String> = Vec::new();
            let mut too_big: Vec<String> = Vec::new();
            let walker = WalkBuilder::new(&base)
                .hidden(false)
                .git_ignore(true)
                .filter_entry(|e| {
                    let n = e.file_name().to_string_lossy();
                    !is_ignored_dir_name(&n) && !is_linked_git_worktree_dir(e)
                })
                .build();

            for entry in walker {
                if Instant::now() >= deadline {
                    limits.push("the time budget ran out before every file was read; search a smaller path".to_string());
                    break;
                }
                if hits.len() >= max_results {
                    break;
                }
                let Ok(ent) = entry else { continue };
                if !ent.file_type().is_some_and(|ft| ft.is_file()) {
                    continue;
                }
                let p = ent.path();
                let rel = p
                    .strip_prefix(&base)
                    .unwrap_or(p)
                    .to_string_lossy()
                    .replace('\\', "/");
                let full_rel = rel_of(&root, &ctx.current_read_only_folders(), p);
                if (!rules.allow_secret_files && is_secret_rel_path(&rel)) || is_path_blocked_by_rules(&rules, &full_rel, p) {
                    continue;
                }
                if let Some(g) = &glob_opt {
                    let fname = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    if !g.is_match(&rel) && !g.is_match(fname) {
                        continue;
                    }
                }
                let Ok(meta) = p.metadata() else { continue };
                if meta.len() > 2 * 1024 * 1024 {
                    too_big.push(rel);
                    continue;
                }
                let Ok(bytes) = fs::read(p) else { continue };
                if bytes.contains(&0) {
                    continue;
                }
                let text = String::from_utf8_lossy(&bytes);
                if files_only {
                    if text.lines().any(|line| re.is_match(line)) {
                        hits.push(rel);
                    }
                } else {
                    for (idx, line) in text.lines().enumerate() {
                        if re.is_match(line) {
                            hits.push(format!("{rel}:{}: {}", idx + 1, line.trim()));
                            if hits.len() >= max_results {
                                break;
                            }
                        }
                    }
                }
            }
            let mut txt = if hits.is_empty() {
                "No matches.".to_string()
            } else {
                hits.join("\n")
            };
            if hits.len() >= max_results {
                limits.push(format!("stopped at {max_results} results; there may be more"));
            }
            if !too_big.is_empty() {
                let shown = too_big.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
                let more = if too_big.len() > 5 { ", ..." } else { "" };
                limits.push(format!("{} file(s) over 2 MB not searched ({shown}{more})", too_big.len()));
            }
            if !limits.is_empty() {
                txt.push_str(&format!("\n[Incomplete: {}]", limits.join("; ")));
            }
            Ok(with_hook_note(txt, hook_note))
        }

        "get_file_info" => {
            let p = args.get("path").and_then(|v| v.as_str()).context("missing path")?;
            let abs = resolve_read(&root, &ctx.current_read_only_folders(), p, skip_jail)?;
            let rel = rel_of(&root, &ctx.current_read_only_folders(), &abs);
            assert_read_allowed(&rules, &rel, &abs, p)?;
            let hook_note = run_pre_tool_hook(
                &rules,
                "Read",
                json!({ "file_path": path_for_hook(&abs) }),
                &root,
                session_id,
            )
            .await?;
            let meta = fs::metadata(&abs)?;
            let kind = if meta.is_dir() { "directory" } else { "file" };
            let mtime = meta
                .modified()
                .ok()
                .map(|t| chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339())
                .unwrap_or_default();
            Ok(with_hook_note(
                format!(
                    "Path: {}\nType: {kind}\nSize: {} bytes\nModified: {mtime}",
                    rel,
                    meta.len()
                ),
                hook_note,
            ))
        }

        "execute_command" => {
            let cmd = args.get("command").and_then(|v| v.as_str()).context("missing command")?;
            assert_command_allowed(&rules, cmd)?;
            assert_command_respects_cdp_single_owner(cmd, &root)?;
            crate::focus_guard::keep_behind_command(cmd);
            let hook_note = run_pre_tool_hook(
                &rules,
                "Bash",
                json!({ "command": cmd }),
                &root,
                session_id,
            )
            .await?;
            let req_ms = args
                .get("timeout_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or_else(|| ctx.current_budget_ms());
            let remaining = deadline.saturating_duration_since(Instant::now());
            let budget = remaining.min(Duration::from_millis(req_ms));
            let (out, _) = run_command_with_budget_for_session(
                &ctx.jobs,
                cmd,
                &root,
                &base_root,
                ctx.sandbox.as_ref(),
                &effective_sandbox_dir,
                budget,
                session_id,
            )
            .await?;
            let out = with_hook_note(out, hook_note);
            let post_note = run_post_tool_hook(
                &rules,
                "Bash",
                json!({ "command": cmd }),
                &out,
                &root,
                session_id,
                deadline,
            )
            .await;
            Ok(with_post_hook_note(out, post_note))
        }

        "start_job" => {
            let cmd = args.get("command").and_then(|v| v.as_str()).context("missing command")?;
            assert_command_allowed(&rules, cmd)?;
            assert_command_respects_cdp_single_owner(cmd, &root)?;
            crate::focus_guard::keep_behind_command(cmd);
            let hook_note = run_pre_tool_hook(
                &rules,
                "Bash",
                json!({ "command": cmd }),
                &root,
                session_id,
            )
            .await?;
            let entry = spawn_background_job_for_session(
                &ctx.jobs,
                cmd,
                &root,
                &base_root,
                ctx.sandbox.as_ref(),
                &effective_sandbox_dir,
                session_id,
            )?;
            let g = entry.lock().unwrap();
            Ok(with_hook_note(
                format!("Started {} (pid {:?}): {}", g.id, g.pid, g.command),
                hook_note,
            ))
        }

        "job_status" => {
            let id = args.get("id").and_then(|v| v.as_str()).context("missing id")?;
            format_job_status(&ctx.jobs, id)
        }

        "interact_job" => {
            let id = args.get("id").and_then(|v| v.as_str()).context("missing id")?;
            let input = args.get("input").and_then(|v| v.as_str());
            let close_stdin = args
                .get("close_stdin")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let req_wait = args
                .get("wait_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(600)
                .clamp(50, 10_000);
            let remaining = deadline.saturating_duration_since(Instant::now());
            let wait_for = remaining.min(Duration::from_millis(req_wait));
            interact_with_job(&ctx.jobs, id, input, close_stdin, wait_for).await
        }

        "stop_job" => {
            let id = args.get("id").and_then(|v| v.as_str()).context("missing id")?;
            let jobs = ctx.jobs.lock().unwrap();
            let before = jobs.list_snapshots().into_iter().find(|j| j.id == id).map(|j| j.status);
            if jobs.stop_job(id) {
                Ok(match before {
                    Some(status) if status != "running" => format!("{id} had already ended ({status})"),
                    _ => format!("Stopped {id}"),
                })
            } else {
                bail!("Unknown job: {id}")
            }
        }

        "list_jobs" => {
            let snaps = ctx.jobs.lock().unwrap().list_snapshots();
            if snaps.is_empty() {
                return Ok("No background jobs.".to_string());
            }
            let lines: Vec<String> = snaps
                .iter()
                .map(|j| format!("{} [{}] — {}", j.id, j.status, j.command))
                .collect();
            Ok(lines.join("\n"))
        }

        "git_status" => {
            let repo = resolve_git_repo(&root, args.get("repo").and_then(|v| v.as_str()), skip_jail)?;
            let allow = rules.allow_unsafe_host_git;
            git_on_host(deadline, "status", move || run_host_git(&repo, &["status", "--short", "--branch"], allow)).await
        }

        "git_diff" => {
            let repo = resolve_git_repo(&root, args.get("repo").and_then(|v| v.as_str()), skip_jail)?;
            let ro_folders = ctx.current_read_only_folders();
            let mut target = Vec::new();
            if let Some(p) = args.get("path").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                let abs = resolve_read(&root, &ro_folders, p, skip_jail)?;
                assert_read_allowed(&rules, &rel_of(&root, &ro_folders, &abs), &abs, p)?;
                let canon_repo = crate::security::realpath_or_ancestor(&repo);
                target.push(
                    abs.strip_prefix(&canon_repo)
                        .or_else(|_| abs.strip_prefix(&repo))
                        .unwrap_or(&abs)
                        .to_string_lossy()
                        .replace('\\', "/"),
                );
            }
            let (root, rules) = (root.clone(), rules.clone());
            git_on_host(deadline, "diff", move || {
                let git = |first: &[&str], specs: &[String]| {
                    let mut all = first.to_vec();
                    if !specs.is_empty() {
                        all.push("--");
                        all.extend(specs.iter().map(String::as_str));
                    }
                    run_host_git(&repo, &all, rules.allow_unsafe_host_git)
                };
                let top = PathBuf::from(git(&["rev-parse", "--show-toplevel"], &[])?.lines().next().unwrap_or_default());
                let names = git(&["diff", "--name-only", "-z", "--no-renames", "--no-ext-diff", "--no-textconv"], &target)?;
                let readable = |abs: &Path| {
                    let abs = crate::security::realpath_or_ancestor(abs);
                    assert_read_allowed(&rules, &rel_of(&root, &ro_folders, &abs), &abs, "").is_ok()
                };
                let (hidden, specs) = protected_names(&names, &top, readable, "top,literal")?;
                target.extend(specs);
                let diff = git(&["diff", "--no-ext-diff", "--no-textconv", "--submodule=short"], &target)?;
                if hidden.is_empty() {
                    return Ok(diff);
                }
                Ok(format!("{diff}\n[Changed but not shown, protected by the rules: {}]", hidden.join(", ")).trim_start().to_string())
            })
            .await
        }

        "git_commit" => {
            let message = args.get("message").and_then(|v| v.as_str()).context("missing message")?;
            if message.trim().is_empty() {
                bail!("message is required");
            }
            let repo = resolve_git_repo(&root, args.get("repo").and_then(|v| v.as_str()), skip_jail)?;
            let repo_rel_shown = rel_of(&root, &ctx.current_read_only_folders(), &repo);
            let is_managed_wt = ctx.worktrees.lock().unwrap().is_managed_worktree(&base_root, &repo);
            if !rules.allow_unsafe_host_git {
                if is_managed_wt {
                    assert_host_git_safe_managed_worktree(&base_root, &repo, &repo_rel_shown)?;
                    assert_git_safe_for_no_hooks(&base_root, &["pre-commit", "prepare-commit-msg", "commit-msg"])?;
                } else {
                    assert_host_git_safe(&repo, &repo_rel_shown)?;
                    assert_git_safe_for_no_hooks(&repo, &["pre-commit", "prepare-commit-msg", "commit-msg"])?;
                }
            }
            let hook_note = run_pre_tool_hook(
                &rules,
                "Bash",
                json!({ "command": format!("git -C \"{}\" commit -m {}", path_for_hook(&repo), serde_json::to_string(message)?) }),
                &root,
                session_id,
            )
            .await?;
            let ro_folders = ctx.current_read_only_folders();
            let mut targets = Vec::new();
            if let Some(paths) = args.get("paths").and_then(|v| v.as_array()) {
                let canon_repo = crate::security::realpath_or_ancestor(&repo);
                for p in paths.iter().filter_map(|v| v.as_str()) {
                    let abs = resolve_in_project(&root, p, skip_jail)?;
                    assert_read_allowed(&rules, &rel_of(&root, &ro_folders, &abs), &abs, p)?;
                    let rel = abs
                        .strip_prefix(&canon_repo)
                        .or_else(|_| abs.strip_prefix(&repo))
                        .unwrap_or(&abs)
                        .to_string_lossy()
                        .replace('\\', "/");
                    targets.push(if rel.is_empty() { ".".to_string() } else { rel });
                }
            } else {
                targets.push(".".to_string());
            }
            let (root, rules, message, lock) = (root.clone(), rules.clone(), message.to_string(), Arc::clone(&ctx.git_lock));
            let res = git_on_host(deadline, "commit", move || {
                let _git_guard = lock.lock().unwrap();
                let git = |args: &[&str]| run_host_git(&repo, args, rules.allow_unsafe_host_git);
                let readable = |abs: &Path| {
                    let abs = crate::security::realpath_or_ancestor(abs);
                    assert_read_allowed(&rules, &rel_of(&root, &ro_folders, &abs), &abs, "").is_ok()
                };
                let mut left_out = Vec::new();
                for target in &targets {
                    // A secret that git does not follow yet must not leave with the next push.
                    let names = git(&["ls-files", "--others", "--exclude-standard", "-z", "--", target])?;
                    let (hidden, specs) = protected_names(&names, &repo, readable, "literal")?;
                    let mut add = vec!["add", "--", target.as_str()];
                    add.extend(specs.iter().map(String::as_str));
                    git(&add)?;
                    left_out.extend(hidden);
                }
                let mut res = git(&["commit", "-m", &message]).map_err(|e| {
                    if left_out.is_empty() { e } else { anyhow::anyhow!("{e:#}\n[Not committed, protected by the rules: {}]", left_out.join(", ")) }
                })?;
                if !left_out.is_empty() {
                    res.push_str(&format!("\n[Not committed, protected by the rules: {}]", left_out.join(", ")));
                }
                Ok(res)
            })
            .await?;
            Ok(with_hook_note(res, hook_note))
        }

        "git_push" => {
            let repo = resolve_git_repo(&root, args.get("repo").and_then(|v| v.as_str()), skip_jail)?;
            let repo_rel_shown = rel_of(&root, &ctx.current_read_only_folders(), &repo);
            let is_managed_wt = ctx.worktrees.lock().unwrap().is_managed_worktree(&base_root, &repo);
            if !rules.allow_unsafe_host_git {
                if is_managed_wt {
                    assert_host_git_safe_managed_worktree(&base_root, &repo, &repo_rel_shown)?;
                    assert_git_safe_for_no_hooks(&base_root, &["pre-push"])?;
                } else {
                    assert_host_git_safe(&repo, &repo_rel_shown)?;
                    assert_git_safe_for_no_hooks(&repo, &["pre-push"])?;
                }
            }
            let hook_note = run_pre_tool_hook(
                &rules,
                "Bash",
                json!({ "command": format!("git -C \"{}\" push", path_for_hook(&repo)) }),
                &root,
                session_id,
            )
            .await?;
            let (allow, lock) = (rules.allow_unsafe_host_git, Arc::clone(&ctx.git_lock));
            let res = git_on_host(deadline, "push", move || {
                let _git_guard = lock.lock().unwrap();
                run_host_git(&repo, &["push"], allow)
            })
            .await?;
            Ok(with_hook_note(res, hook_note))
        }

        "fetch_url" => {
            let allow_private = *ctx.allow_private_network.read().unwrap();
            if ctx.sandbox.is_some() && !allow_private {
                bail!("fetch_url is off in sandbox mode unless allowPrivateNetwork is enabled: download from inside the sandbox with execute_command (curl, wget)");
            }
            let raw_url = args.get("url").and_then(|v| v.as_str()).context("missing url")?;
            fetch_public_url(raw_url, args, allow_private).await
        }

        "get_current_project" => {
            let repos = find_git_repos(&root);
            let repo_str = if repos.is_empty() {
                "none".to_string()
            } else {
                repos.join(", ")
            };
            let wt_note = ctx
                .worktrees
                .lock()
                .unwrap()
                .get(session_id)
                .map(|wt| {
                    format!(
                        "\nSession worktree: {} (isolated from {})",
                        wt.branch,
                        display_path(&base_root)
                    )
                })
                .unwrap_or_default();
            let peers = ctx.hub.lock().unwrap().peer_sessions_summary(session_id);
            let peers_note = if peers.is_empty() {
                String::new()
            } else {
                format!(
                    "\nPeer sessions on this project:\n{}\n(Use manage_worktree(action=\"enter\", name=\"<task>\") to isolate in parallel.)",
                    peers.join("\n")
                )
            };
            let health_note = {
                let store = ctx.access.lock().unwrap();
                let pending: Vec<String> = store
                    .requests
                    .iter()
                    .filter(|r| r.status == "pending")
                    .map(|r| format!("{} ({} {})", r.id, r.kind, r.target))
                    .collect();
                let auto_mode = ctx.active_auto_approve_mode(&rules);
                let shell_lbl = if disable_shell { "disabled" } else { "enabled" };
                let jail_lbl = if skip_jail { "bypassed" } else { "enforced" };
                let mut parts = vec![format!(
                    "Workspace health: shell={shell_lbl}, jail={jail_lbl}, autoApprove={auto_mode}, tasks={} declared/{} session-approved",
                    rules.tasks.len(),
                    store.approved_tasks.len()
                )];
                let approved_counts = [
                    ("folders", store.approved_folders.len()),
                    ("readOnlyOverrides", store.approved_read_only_overrides.len()),
                    ("extServers", store.approved_ext_servers.len()),
                    ("extTools", store.approved_ext_tools.len()),
                ];
                let non_zero: Vec<String> = approved_counts
                    .iter()
                    .filter(|(_, n)| *n > 0)
                    .map(|(k, n)| format!("{k}={n}"))
                    .collect();
                if !non_zero.is_empty() || !pending.is_empty() {
                    let app_str = if non_zero.is_empty() {
                        "none".to_string()
                    } else {
                        non_zero.join(", ")
                    };
                    let pend_str = if pending.is_empty() {
                        "0".to_string()
                    } else {
                        format!("{} [{}]", pending.len(), pending.join("; "))
                    };
                    parts.push(format!("Access: sessionApproved=({app_str}), pending={pend_str}"));
                }
                format!("\n{}", parts.join("\n"))
            };
            let you = ctx.hub.lock().unwrap().own_name(session_id).map(|name| format!("\nYou: {name}")).unwrap_or_default();
            Ok(format!(
                "{}{you}\nGit repositories: {repo_str}{wt_note}{health_note}{peers_note}",
                display_path(&root)
            ))
        }

        "manage_worktree" => {
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("status")
                .trim()
                .to_ascii_lowercase();
            let mut wt = ctx.worktrees.lock().unwrap();
            match action.as_str() {
                "status" => {
                    if let Some(cur) = wt.get(session_id) {
                        Ok(format!(
                            "Active session worktree: {} (branch: {}, path: {}, base: {})",
                            cur.slug,
                            cur.branch,
                            display_path(&cur.worktree_path),
                            display_path(&cur.base_root)
                        ))
                    } else {
                        let global_state = if wt.enabled { "enabled" } else { "off (on-demand available)" };
                        Ok(format!(
                            "Using main working tree: {} (global worktree isolation: {global_state}). Call manage_worktree(action=\"enter\", name=\"<task>\") to isolate.",
                            display_path(&base_root)
                        ))
                    }
                }
                "enter" => {
                    let name = args
                        .get("name")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let entry = wt.enter_named_session(&base_root, session_id, name)?;
                    Ok(format!(
                        "Entered isolated Git worktree '{}' (branch: {}, path: {}). All file reads, edits, commands, and git commits for this session now run in this worktree without touching {}.",
                        entry.slug,
                        entry.branch,
                        display_path(&entry.worktree_path),
                        display_path(&entry.base_root)
                    ))
                }
                "leave" => match wt.leave_session(session_id)? {
                    Some(outcome) if outcome.removed => Ok(format!(
                        "Left and removed clean worktree '{}' (branch deleted: {}). Now back on main working tree {}.",
                        outcome.slug,
                        outcome.branch_deleted,
                        display_path(&base_root)
                    )),
                    Some(outcome) => Ok(format!(
                        "Left worktree '{}' (preserved on disk: {}; branch: {}). Now back on main working tree {}.",
                        outcome.slug,
                        outcome.preserved_reason,
                        outcome.branch,
                        display_path(&base_root)
                    )),
                    None => Ok(format!(
                        "Session was not in a worktree (already on main working tree {}).",
                        display_path(&base_root)
                    )),
                },
                "list" => {
                    let list = wt.list_info(&base_root);
                    if list.is_empty() {
                        Ok("No active managed worktrees for this project.".to_string())
                    } else {
                        let lines: Vec<String> = list
                            .iter()
                            .map(|w| {
                                format!(
                                    "- {} (branch: {}, dirty: {}, commitsAhead: {})",
                                    w["slug"].as_str().unwrap_or("?"),
                                    w["branch"].as_str().unwrap_or("?"),
                                    w["dirty"].as_bool().unwrap_or(false),
                                    w["commitsAhead"].as_u64().unwrap_or(0)
                                )
                            })
                            .collect();
                        Ok(lines.join("\n"))
                    }
                }
                other => bail!("Invalid manage_worktree action '{other}' (expected: status, enter, leave, list)"),
            }
        }

        "list_skills" => {
            let q = args
                .get("query")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            let skills = crate::skills::discover_skills(&root, &ctx.current_read_only_folders());
            let filtered: Vec<&crate::skills::SkillInfo> = if q.is_empty() {
                skills.iter().collect()
            } else {
                skills
                    .iter()
                    .filter(|s| {
                        s.name.to_ascii_lowercase().contains(&q)
                            || s.description.to_ascii_lowercase().contains(&q)
                            || s.aliases.iter().any(|a| a.to_ascii_lowercase().contains(&q))
                    })
                    .collect()
            };
            if filtered.is_empty() {
                return Ok("No matching skills found.".to_string());
            }
            let lines: Vec<String> = filtered
                .iter()
                .map(|s| {
                    if s.description.is_empty() {
                        format!("/{} [{}]", s.name, s.source)
                    } else {
                        format!("/{} [{}] - {}", s.name, s.source, s.description)
                    }
                })
                .collect();
            Ok(lines.join("\n"))
        }

        "use_skill" => {
            let raw_name = args
                .get("name")
                .and_then(|v| v.as_str())
                .context("missing name")?;
            let extra_args = args.get("args").and_then(|v| v.as_str()).unwrap_or("");
            let skills = crate::skills::discover_skills(&root, &ctx.current_read_only_folders());
            let skill = crate::skills::resolve_skill(&skills, raw_name)?;
            let mut text = crate::skills::load_skill_text(skill, extra_args)?;
            if skill.builtin_content == Some(crate::harness_setup::SKILL) {
                let me = ctx.hub.lock().unwrap().own_name(session_id).unwrap_or_else(|| "Agent".into());
                text.push_str(&format!("\n\n{}", crate::harness_setup::detected(&root, &crate::config::user_home(), &rules, &me)));
            }
            let hook_note = run_pre_tool_hook(
                &rules,
                "Skill",
                json!({ "skill": skill.name, "path": path_for_hook(&skill.file) }),
                &root,
                session_id,
            )
            .await?;
            crate::hooks::record_transcript_tool_use(
                session_id,
                "Skill",
                &json!({ "skill": skill.name, "path": path_for_hook(&skill.file) }),
            );
            if !hook_note.is_empty() {
                text = with_hook_note(text, hook_note);
            }
            Ok(text)
        }

        "set_project" => {
            if !skip_jail {
                bail!("set_project is disabled while the folder jail is on; switch projects in the rebound-mcp dashboard");
            }
            if ctx.sandbox.is_some() {
                bail!("Sandbox mode: the project folder is fixed");
            }
            let p = args.get("path").and_then(|v| v.as_str()).context("missing path")?;
            let target = PathBuf::from(p);
            if !target.is_dir() {
                bail!("Folder not found: {p}");
            }
            let canon = fs::canonicalize(&target).unwrap_or(target);
            ctx.switch_project(&canon);
            crate::config::add_recent_project(&display_path(&canon));
            Ok(format!("Project switched to {}", display_path(&canon)))
        }

        "list_tasks" => {
            let mut list: Vec<Value> = rules
                .tasks
                .iter()
                .map(|t| {
                    json!({
                        "name": t.name,
                        "description": t.description,
                        "program": t.program,
                        "args": t.args,
                        "params": t.params,
                        "timeoutSecs": t.timeout_secs,
                        "policy": t.policy,
                        "source": "config",
                    })
                })
                .collect();
            let store = ctx.access.lock().unwrap();
            for t in store.approved_tasks.values() {
                if !rules.tasks.iter().any(|r| r.name == t.name) {
                    list.push(json!({
                        "name": t.name,
                        "description": t.description,
                        "program": t.program,
                        "args": t.args,
                        "params": t.params,
                        "timeoutSecs": t.timeout_secs,
                        "policy": "auto",
                        "source": "session",
                    }));
                }
            }
            if list.is_empty() {
                Ok("No declared host tasks yet. Use request_access(kind=\"task\", target=\"...\", program=\"...\", args=[...], reason=\"...\") to ask the user to approve one in the rebound-mcp UI.".to_string())
            } else {
                Ok(serde_json::to_string_pretty(&list).unwrap_or_default())
            }
        }
        "run_task" => {
            let task_name = args
                .get("name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow::anyhow!("Missing required 'name' parameter"))?;
            let approved_opt = ctx.access.lock().unwrap().approved_tasks.get(task_name).cloned();
            let config_opt = rules.tasks.iter().find(|t| t.name == task_name).cloned();
            let (task, is_approved) = match (approved_opt, config_opt) {
                (Some(t), _) => (t, true),
                (None, Some(t)) => {
                    let auto = t.policy.eq_ignore_ascii_case("auto");
                    (t, auto)
                }
                (None, None) => {
                    bail!("Unknown task '{task_name}'. Call list_tasks or request_access(kind=\"task\", ...) to ask the user in the UI.");
                }
            };
            let raw_params = args.get("params").and_then(|v| v.as_object());
            let resolved_args = resolve_task_args(
                &task,
                raw_params,
                &root,
                &rules,
                skip_jail,
                disable_shell,
            )?;
            if !is_approved {
                let auto_mode = ctx.active_auto_approve_mode(&rules);
                if let Some(auto_note) = should_auto_approve_request(
                    &auto_mode,
                    "task",
                    &task.name,
                    &root,
                    &rules,
                    true,
                ) {
                    let mut g = ctx.access.lock().unwrap();
                    let req = g.add_request(
                        "task",
                        &task.name,
                        &format!("Run declared task '{}'", task.name),
                        &task.program,
                        task.args.clone(),
                        session_id,
                    );
                    g.decide_auto_session(&req.id, auto_note, &root, auto_mode == "safe");
                } else {
                    let req = ctx.access.lock().unwrap().add_request(
                        "task",
                        &task.name,
                        &format!("Run declared task '{}'", task.name),
                        &task.program,
                        task.args.clone(),
                        session_id,
                    );
                    return Ok(json!({
                        "status": "pending",
                        "requestId": req.id,
                        "message": "Task requires user approval in the rebound-mcp UI. Call check_access_request(id) after approval, then run_task again."
                    }).to_string());
                }
            }
            let hook_note = run_pre_tool_hook(
                &rules,
                "Task",
                json!({ "name": task.name, "program": task.program, "args": resolved_args }),
                &root,
                session_id,
            )
            .await?;
            let work_dir = if task.cwd.trim().is_empty() {
                root.clone()
            } else {
                let p = PathBuf::from(task.cwd.trim());
                if p.is_absolute() { p } else { root.join(p) }
            };
            let remaining = deadline.saturating_duration_since(Instant::now());
            let task_cap = task
                .timeout_secs
                .map(|s| Duration::from_secs(s.clamp(1, 120)))
                .unwrap_or(remaining);
            let budget = remaining.min(task_cap);
            let label = format!("task:{}", task.name);
            let (out, _) = run_program_with_budget_for_session(
                &ctx.jobs,
                &label,
                &task.program,
                &resolved_args,
                &work_dir,
                budget,
                session_id,
            )
            .await
            .with_context(|| format!("Failed to start task '{}' ({})", task.name, task.program))?;
            let out = with_hook_note(format!("Task '{}':\n{out}", task.name), hook_note);
            let post_note = run_post_tool_hook(
                &rules,
                "Task",
                json!({ "name": task.name, "program": task.program, "args": resolved_args }),
                &out,
                &root,
                session_id,
                deadline,
            )
            .await;
            Ok(with_post_hook_note(out, post_note))
        }
        "ext_search" => {
            let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let server = args.get("server").and_then(|v| v.as_str());
            let include_schema = args
                .get("include_schema")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let refresh = args
                .get("refresh")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let (approved_tools, mut approved_servers) = {
                let g = ctx.access.lock().unwrap();
                (g.approved_ext_tools.clone(), g.approved_ext_servers.clone())
            };
            let discovered = crate::mcp_hub::discover_machine_mcp_servers(
                Some(&base_root),
                &rules.mcp_config_files,
                rules.auto_discover_mcp,
            );
            if let Some(sf) = server.map(str::trim).filter(|s| !s.is_empty()) {
                let configured = current_mcp_servers_for_project(&base_root);
                if !configured.contains_key(sf) && !approved_servers.contains_key(sf) {
                    if let Some(d) = discovered.iter().find(|d| d.name.eq_ignore_ascii_case(sf)) {
                        let reason = format!("Connect to discovered MCP server '{}' ({})", d.name, d.harness);
                        let req = request_ext_server(ctx, &rules, d, &reason, [&base_root, &root], session_id);
                        if req.status != "pending" {
                            if let Some(cfg) = ctx.access.lock().unwrap().approved_ext_servers.get(&d.name).cloned() {
                                approved_servers.insert(d.name.clone(), cfg);
                            }
                        } else {
                            return Ok(json!({
                                "status": "pending",
                                "requestId": req.id,
                                "server": d.name,
                                "harness": d.harness,
                                "message": format!(
                                    "External MCP server '{}' (from {}) requires user approval in the rebound-mcp UI. Call check_access_request(id) after approval, then call ext_search(server=\"{}\") again.",
                                    d.name, d.harness, d.name
                                )
                            })
                            .to_string());
                        }
                    }
                }
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            ctx.mcp_hub
                .search_tools(
                    &base_root,
                    server,
                    query,
                    include_schema,
                    refresh,
                    &approved_tools,
                    &approved_servers,
                    &discovered,
                    remaining,
                )
                .await
        }
        "ext_call" => {
            let server_name = args
                .get("server")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow::anyhow!("Missing required 'server' parameter"))?;
            let tool_name = args
                .get("tool")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow::anyhow!("Missing required 'tool' parameter"))?;
            let call_args = args
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            let servers = current_mcp_servers_for_project(&base_root);
            let cfg_opt = servers.get(server_name).cloned().or_else(|| {
                ctx.access
                    .lock()
                    .unwrap()
                    .approved_ext_servers
                    .get(server_name)
                    .cloned()
            });
            let auto_mode = ctx.active_auto_approve_mode(&rules);
            let cfg = match cfg_opt {
                Some(c) => c,
                None => {
                    let discovered = crate::mcp_hub::discover_machine_mcp_servers(
                        Some(&base_root),
                        &rules.mcp_config_files,
                        rules.auto_discover_mcp,
                    );
                    if let Some(d) = discovered.iter().find(|d| d.name.eq_ignore_ascii_case(server_name)) {
                        let reason =
                            format!("Connect to discovered MCP server '{}' ({}) to call '{}'", d.name, d.harness, tool_name);
                        let req = request_ext_server(ctx, &rules, d, &reason, [&base_root, &root], session_id);
                        if req.status != "pending" {
                            ctx.access
                                .lock()
                                .unwrap()
                                .approved_ext_servers
                                .get(&d.name)
                                .cloned()
                                .ok_or_else(|| anyhow::anyhow!("Failed to activate external MCP server '{}'", d.name))?
                        } else {
                            return Ok(json!({
                                "status": "pending",
                                "requestId": req.id,
                                "server": d.name,
                                "harness": d.harness,
                                "message": format!(
                                    "External MCP server '{}' (from {}) requires user approval in the rebound-mcp UI. Call check_access_request(id) after approval, then call ext_call again.",
                                    d.name, d.harness
                                )
                            })
                            .to_string());
                        }
                    } else {
                        bail!("Unknown external MCP server '{server_name}'. Call ext_search first.");
                    }
                }
            };
            if !cfg.enabled {
                bail!("External MCP server '{server_name}' is disabled");
            }
            if !is_tool_allowed_by_config(&cfg, tool_name) {
                bail!("External tool '{server_name}/{tool_name}' is blocked by allow/deny rules");
            }
            let target_key = format!("{server_name}/{tool_name}");
            let session_approved = ctx
                .access
                .lock()
                .unwrap()
                .approved_ext_tools
                .iter()
                .any(|x| x.eq_ignore_ascii_case(&target_key));
            let policy = effective_tool_policy(&cfg, tool_name, session_approved);
            if policy == "deny" {
                bail!("External tool '{target_key}' is denied by policy");
            }
            if policy == "ask" {
                if let Some(auto_note) = should_auto_approve_request(
                    &auto_mode,
                    "ext_tool",
                    &target_key,
                    &base_root,
                    &rules,
                    false,
                ) {
                    let mut g = ctx.access.lock().unwrap();
                    let req = g.add_request(
                        "ext_tool",
                        &target_key,
                        &format!("Call external MCP tool '{target_key}'"),
                        server_name,
                        vec![tool_name.to_string()],
                        session_id,
                    );
                    g.decide_auto_session(&req.id, auto_note, &base_root, auto_mode == "safe");
                } else {
                    let req = ctx.access.lock().unwrap().add_request(
                        "ext_tool",
                        &target_key,
                        &format!("Call external MCP tool '{target_key}'"),
                        server_name,
                        vec![tool_name.to_string()],
                        session_id,
                    );
                    return Ok(json!({
                        "status": "pending",
                        "requestId": req.id,
                        "message": "External MCP tool requires user approval in the rebound-mcp UI. Call check_access_request(id) after approval, then ext_call again."
                    })
                    .to_string());
                }
            }
            let call_args = crate::mcp_hub::guard_virtual_keyboard_ext_call(
                server_name,
                &cfg,
                tool_name,
                call_args,
                rules.protect_user_keyboard,
            )?;
            let call_args = crate::mcp_hub::guard_virtual_mouse_ext_call(
                server_name,
                &cfg,
                tool_name,
                call_args,
                session_id,
                rules.protect_user_mouse,
            )?;
            let hook_note = run_pre_tool_hook(
                &rules,
                &format!("mcp__{server_name}__{tool_name}"),
                call_args.clone(),
                &root,
                session_id,
            )
            .await?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            let out = ctx
                .mcp_hub
                .call_tool_with_options(
                    &root,
                    server_name,
                    &cfg,
                    tool_name,
                    call_args,
                    remaining,
                    rules.ocr_external_images,
                    rules.pass_external_images,
                )
                .await?;
            if !out.images.is_empty() {
                out_images.extend(out.images);
            }
            if !out.saved_captures.is_empty() {
                let mut hub = ctx.hub.lock().unwrap();
                let tool_tag = format!("ext_call:{server_name}/{tool_name}");
                for (fname, mime) in out.saved_captures {
                    hub.enqueue_attachment("capture", &fname, &mime, &tool_tag, session_id);
                }
            }
            Ok(with_hook_note(out.text, hook_note))
        }
        "virtual_mouse" => {
            let hook_note = run_pre_tool_hook(
                &rules,
                "virtual_mouse",
                args.clone(),
                &root,
                session_id,
            )
            .await?;
            let configured_ext: Vec<String> = crate::config::current_mcp_servers_for_project(&root)
                .iter()
                .filter(|(_, c)| c.enabled)
                .map(|(k, _)| k.clone())
                .collect();
            let remaining = deadline.saturating_duration_since(Instant::now());
            let out = crate::virtual_mouse::execute_virtual_mouse(
                &args,
                session_id,
                rules.protect_user_mouse,
                rules.protect_user_keyboard,
                rules.ocr_external_images,
                rules.pass_external_images,
                &crate::config::captures_dir(),
                &configured_ext,
                remaining,
            )
            .await?;
            if !out.images.is_empty() {
                out_images.extend(out.images);
            }
            if !out.saved_captures.is_empty() {
                let mut hub = ctx.hub.lock().unwrap();
                for (fname, mime) in out.saved_captures {
                    hub.enqueue_attachment("capture", &fname, &mime, "virtual_mouse", session_id);
                }
            }
            Ok(with_hook_note(out.text, hook_note))
        }
        "browser_upload" => {
            let hook_note = run_pre_tool_hook(
                &rules,
                "browser_upload",
                args.clone(),
                &root,
                session_id,
            )
            .await?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            let out = Box::pin(crate::browser_upload::execute_browser_upload(
                &args,
                &root,
                &rules,
                skip_jail,
                remaining,
            ))
            .await?;
            Ok(with_hook_note(out, hook_note))
        }
        "web_agent_sessions" => {
            let hook_note = run_pre_tool_hook(
                &rules,
                "web_agent_sessions",
                args.clone(),
                &root,
                session_id,
            )
            .await?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            let (client_name, session_title) = ctx
                .hub
                .lock()
                .map(|g| g.session_client_and_title(session_id))
                .unwrap_or_default();
            let project_name = base_root
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            let norm_base = crate::config::normalize_project_key(&base_root);
            let project_slug = crate::config::load_permanent_instances()
                .into_iter()
                .find(|inst| {
                    crate::config::normalize_project_key(Path::new(&inst.folder)) == norm_base
                })
                .map(|inst| inst.slug)
                .unwrap_or_else(|| crate::config::slugify_folder(&project_name));
            let web_ctx = crate::web_agent_sessions::WebSessionContext {
                session_id: session_id.to_string(),
                session_title,
                project_name,
                project_slug,
                client_name,
                foreground_browser: crate::platform::foreground_browser_info()
                    .map(|(_, label)| label.to_string())
                    .unwrap_or_default(),
                project_root: root.clone(),
                rules: (*rules).clone(),
                skip_jail,
            };
            let out = Box::pin(crate::web_agent_sessions::execute_web_agent_sessions(
                &args,
                &web_ctx,
                remaining,
            ))
            .await?;
            Ok(with_hook_note(out, hook_note))
        }
        "code_intel" => {
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("missing action")?;
            let raw_path = args
                .get("path")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let abs_path = if let Some(p) = raw_path {
                let abs = resolve_in_project(&root, p, skip_jail)?;
                let rel = rel_of(&root, &ctx.current_read_only_folders(), &abs);
                assert_read_allowed(&rules, &rel, &abs, p)?;
                if !abs.is_file() {
                    bail!("File not found: {p}");
                }
                Some(abs)
            } else {
                None
            };
            let language = args
                .get("language")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let line_1 = args.get("line").and_then(|v| v.as_u64());
            let character_1 = args
                .get("character")
                .or_else(|| args.get("column"))
                .and_then(|v| v.as_u64());
            let query = args.get("query").and_then(|v| v.as_str());
            let include_declaration = args
                .get("include_declaration")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .map(|n| (n as usize).clamp(1, 500))
                .unwrap_or(100);
            ctx.lsp
                .execute(
                    &base_root,
                    &root,
                    &rules,
                    action,
                    abs_path.as_deref(),
                    language,
                    line_1,
                    character_1,
                    query,
                    include_declaration,
                    limit,
                    deadline,
                )
                .await
        }
        "request_access" => {
            let kind = args
                .get("kind")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| matches!(*s, "folder" | "task" | "read_only_override" | "ext_tool" | "ext_server"))
                .ok_or_else(|| anyhow::anyhow!("Invalid 'kind' (expected: folder, task, read_only_override, ext_tool, or ext_server)"))?;
            let target = args
                .get("target")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow::anyhow!("Missing required 'target' parameter"))?;
            let reason = args
                .get("reason")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow::anyhow!("Missing required 'reason' parameter"))?;
            let program = args
                .get("program")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            let task_args: Vec<String> = args
                .get("args")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            if kind == "task" && program.is_empty() {
                bail!("For kind='task', 'program' (executable path or name) is required.");
            }
            let auto_mode = ctx.active_auto_approve_mode(&rules);
            let req = if kind == "ext_server" {
                let discovered = crate::mcp_hub::discover_machine_mcp_servers(
                    Some(&root),
                    &rules.mcp_config_files,
                    rules.auto_discover_mcp,
                );
                let Some(d) = discovered.iter().find(|d| d.name.eq_ignore_ascii_case(target)) else {
                    bail!("No discovered MCP server named '{target}'. Call ext_search first to see available servers.");
                };
                let reason = if reason.contains(&d.harness) {
                    reason.to_string()
                } else {
                    format!("{reason} (from {})", d.harness)
                };
                request_ext_server(ctx, &rules, d, &reason, [&base_root, &root], session_id)
            } else {
                let declared = kind == "task" && is_declared_task(&rules, target, &program, &task_args);
                let note = should_auto_approve_request(&auto_mode, kind, target, &root, &rules, declared);
                let mut store = ctx.access.lock().unwrap();
                let req = store.add_request(kind, target, reason, &program, task_args, session_id);
                match note {
                    Some(note) => store.decide_auto_session(&req.id, note, &root, auto_mode == "safe").unwrap_or(req),
                    None => req,
                }
            };
            if req.status != "pending" {
                return Ok(json!({
                    "status": req.status,
                    "autoApproved": true,
                    "mode": auto_mode,
                    "requestId": req.id,
                    "note": req.note,
                    "message": "Access request automatically approved for this session by rebound-mcp. You can proceed immediately."
                }).to_string());
            }
            Ok(json!({
                "status": "pending",
                "requestId": req.id,
                "message": "Access request sent to the rebound-mcp UI. Ask the user to approve/deny it there, then call check_access_request(id)."
            }).to_string())
        }
        "check_access_request" => {
            let id = args
                .get("id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow::anyhow!("Missing required 'id' parameter"))?;
            let found = ctx
                .access
                .lock()
                .unwrap()
                .requests
                .iter()
                .find(|r| r.id == id)
                .cloned();
            match found {
                Some(r) => Ok(serde_json::to_string_pretty(&r).unwrap_or_default()),
                None => bail!("Access request '{id}' not found."),
            }
        }
        _ => bail!("Unknown tool: {name}"),
    }
}

fn find_git_repos(root: &Path) -> Vec<String> {
    let mut repos = Vec::new();
    if root.join(".git").exists() {
        repos.push(".".to_string());
    }
    if let Ok(rd) = fs::read_dir(root) {
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() && p.join(".git").exists() {
                if let Some(n) = p.file_name().and_then(|s| s.to_str()) {
                    repos.push(n.to_string());
                }
            }
        }
    }
    repos.sort();
    repos
}

fn resolve_git_repo(root: &Path, repo: Option<&str>, skip_jail: bool) -> Result<PathBuf> {
    if let Some(r) = repo.filter(|s| !s.trim().is_empty()) {
        return resolve_in_project(root, r, skip_jail);
    }
    if root.join(".git").exists() {
        return Ok(root.to_path_buf());
    }
    let repos = find_git_repos(root);
    if repos.len() == 1 {
        return Ok(root.join(&repos[0]));
    }
    if repos.len() > 1 {
        let list = repos
            .iter()
            .map(|r| format!("\"{r}\""))
            .collect::<Vec<_>>()
            .join(", ");
        bail!("Multiple Git repositories found ({list}); pass repo parameter to select one.");
    }
    Ok(root.to_path_buf())
}

fn assert_git_safe_for_no_hooks(repo: &Path, hooks: &[&str]) -> Result<()> {
    let found = repo_hooks(repo, hooks);
    if !found.is_empty() {
        bail!(
            "Repository has commit/push checks ({}); commit/push via execute_command so hooks run.",
            found.join(", ")
        );
    }
    Ok(())
}

pub fn undo_change_with_scene(ctx: &ToolContext, id: Option<u64>, session_id: &str) -> Result<String> {
    let (_, root, _) = ctx.session_roots(session_id)?;
    let skip_jail = *ctx.skip_jail.read().unwrap();
    let disable_shell = *ctx.disable_shell.read().unwrap();
    let ro_folders = ctx.current_read_only_folders();
    let _guard = ctx.write_lock.lock().unwrap();

    // Capture pre-undo text for Studio diff events
    let pre_targets: Vec<PathBuf> = load_changes(&root)
        .ok()
        .and_then(|list| match id {
            Some(n) if n > 0 => list.into_iter().find(|c| c.id == n),
            _ => list
                .into_iter()
                .rev()
                .find(|c| !c.undone && c.tool != "undo_change"),
        })
        .map(|c| {
            c.steps
                .iter()
                .filter_map(|s| resolve_in_project(&root, &s.path, skip_jail).ok())
                .collect()
        })
        .unwrap_or_default();
    let pre_map: HashMap<PathBuf, (Option<String>, String)> = dedup_paths(&pre_targets)
        .into_iter()
        .map(|p| {
            let txt = read_scene_text(&root, &ro_folders, &p);
            (p, txt)
        })
        .collect();

    let (new_id, msg, affected) = undo_change(&root, &ro_folders, skip_jail, disable_shell, id)?;

    let mut scene = ctx.scene.lock().unwrap();
    for abs in &affected {
        let (before_txt, before_err) = pre_map
            .get(abs)
            .cloned()
            .unwrap_or_else(|| (None, String::new()));
        let (after_txt, after_err) = read_scene_text(&root, &ro_folders, abs);
        let shown = rel_of(&root, &ro_folders, abs);
        let zone = classify_path_zone(&shown);
        let mut ev = Map::new();
        ev.insert("type".into(), json!("ecrit"));
        ev.insert("outil".into(), json!("undo_change"));
        ev.insert("chemin".into(), json!(shown));
        ev.insert("zone".into(), json!(zone));
        ev.insert("avant".into(), json!(before_txt));
        ev.insert("apres".into(), json!(after_txt));
        ev.insert("existe".into(), json!(abs.exists()));
        ev.insert(
            "erreur".into(),
            json!(if !before_err.is_empty() { before_err } else { after_err }),
        );
        ev.insert("changeId".into(), json!(new_id));
        if !session_id.is_empty() {
            ev.insert("sessionId".into(), json!(session_id));
        }
        scene.push(ev);
    }
    Ok(msg)
}

/// Studio IDE Mode (Admin-only): direct human file save with optimistic-concurrency hash check,
/// project jail, secret-file protection, and unified undo history.
pub fn studio_write_file(
    ctx: &ToolContext,
    rel_path: &str,
    content: &str,
    expected_hash: Option<&str>,
    force: bool,
) -> Result<Value> {
    if *ctx.read_only.read().unwrap() {
        bail!("Project is in read-only mode");
    }
    let clean = rel_path.trim();
    if clean.is_empty() {
        bail!("Missing file path");
    }
    let root = ctx.project_root.read().unwrap().clone();
    let skip_jail = *ctx.skip_jail.read().unwrap();
    let disable_shell = *ctx.disable_shell.read().unwrap();
    let rules = current_rules_for_project(&root);
    let ro_folders = ctx.current_read_only_folders();

    let abs = resolve_in_project(&root, clean, skip_jail)?;
    let shown = rel_of(&root, &ro_folders, &abs);
    if !rules.allow_secret_files && is_secret_rel_path(&shown) {
        bail!("Secret file cannot be edited from Studio: {shown}");
    }
    assert_not_git_internal(&root, &abs, disable_shell)?;

    let _guard = ctx.write_lock.lock().unwrap();

    let mut content = std::borrow::Cow::Borrowed(content);
    if abs.is_file() {
        let bytes = fs::read(&abs).with_context(|| format!("Cannot read {shown}"))?;
        let Ok(cur_text) = String::from_utf8(bytes) else {
            bail!("{shown} is not UTF-8 text: saving it from Studio would damage it, so nothing was changed");
        };
        if let Some(exp) = expected_hash.map(str::trim).filter(|s| !force && !s.is_empty()) {
            let cur_hash = crate::security::sha256_hex(&cur_text);
            if cur_hash != exp {
                return Ok(json!({
                    "ok": false,
                    "conflict": true,
                    "path": shown,
                    "currentHash": cur_hash,
                    "currentText": cur_text,
                    "error": "File changed on disk since you opened it"
                }));
            }
        }
        // The browser's text box only knows `\n`: keep the file's own line endings.
        if !content.contains('\r') && cur_text.matches("\r\n").count() * 2 > cur_text.matches('\n').count() {
            content = content.replace('\n', "\r\n").into();
        }
    }
    let content = content.as_ref();

    let id = with_write_history(
        ctx,
        "studio_edit",
        &[written_file(&abs)],
        &format!("studio edit {shown}"),
        "",
        || {
            if let Some(parent) = abs.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&abs, content)?;
            Ok(())
        },
    )?;
    let new_hash = crate::security::sha256_hex(content);
    Ok(json!({
        "ok": true,
        "path": shown,
        "changeId": id,
        "hash": new_hash,
        "size": content.len()
    }))
}

/// Studio IDE Mode (Admin-only): create, mkdir, rename, or delete a file/folder inside the project
/// with strict jail, secret protection, and unified undo history.
pub fn studio_file_op(
    ctx: &ToolContext,
    op: &str,
    rel_path: &str,
    new_path: Option<&str>,
) -> Result<Value> {
    if *ctx.read_only.read().unwrap() {
        bail!("Project is in read-only mode");
    }
    let clean = rel_path.trim();
    if clean.is_empty() {
        bail!("Missing path");
    }
    let root = ctx.project_root.read().unwrap().clone();
    let skip_jail = *ctx.skip_jail.read().unwrap();
    let disable_shell = *ctx.disable_shell.read().unwrap();
    let rules = current_rules_for_project(&root);
    let ro_folders = ctx.current_read_only_folders();

    let abs = resolve_in_project(&root, clean, skip_jail)?;
    let shown = rel_of(&root, &ro_folders, &abs);
    if !rules.allow_secret_files && is_secret_rel_path(&shown) {
        bail!("Secret file cannot be modified from Studio: {shown}");
    }
    assert_not_git_internal(&root, &abs, disable_shell)?;

    let _guard = ctx.write_lock.lock().unwrap();
    match op {
        "create" => {
            if abs.exists() {
                bail!("File already exists: {shown}");
            }
            let id = with_write_history(
                ctx,
                "studio_create",
                std::slice::from_ref(&abs),
                &format!("studio create {shown}"),
                "",
                || {
                    if let Some(parent) = abs.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::write(&abs, "")?;
                    Ok(())
                },
            )?;
            Ok(json!({
                "ok": true,
                "op": "create",
                "path": shown,
                "changeId": id,
                "hash": crate::security::sha256_hex("")
            }))
        }
        "mkdir" => {
            if abs.exists() {
                bail!("Path already exists: {shown}");
            }
            fs::create_dir_all(&abs)?;
            Ok(json!({ "ok": true, "op": "mkdir", "path": shown }))
        }
        "rename" => {
            let to_raw = new_path.map(str::trim).unwrap_or("");
            if to_raw.is_empty() {
                bail!("Missing destination path");
            }
            if !abs.exists() {
                bail!("Source path does not exist: {shown}");
            }
            if abs == root {
                bail!("Cannot rename the project folder itself");
            }
            let to_abs = resolve_in_project(&root, to_raw, skip_jail)?;
            let to_shown = rel_of(&root, &ro_folders, &to_abs);
            if !rules.allow_secret_files && is_secret_rel_path(&to_shown) {
                bail!("Secret file cannot be modified from Studio: {to_shown}");
            }
            assert_not_git_internal(&root, &to_abs, disable_shell)?;
            if to_abs.exists() {
                bail!("Destination already exists: {to_shown}");
            }
            let id = with_write_history(
                ctx,
                "studio_rename",
                &[abs.clone(), to_abs.clone()],
                &format!("studio rename {shown} -> {to_shown}"),
                "",
                || {
                    if let Some(parent) = to_abs.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::rename(&abs, &to_abs)?;
                    Ok(())
                },
            )?;
            Ok(json!({
                "ok": true,
                "op": "rename",
                "from": shown,
                "path": to_shown,
                "changeId": id
            }))
        }
        "delete" => {
            let sym_meta = abs.symlink_metadata();
            if !abs.exists() && sym_meta.is_err() {
                bail!("Path does not exist: {shown}");
            }
            if abs == root {
                bail!("Cannot delete the project folder itself");
            }
            let is_symlink = sym_meta.is_ok_and(|m| m.file_type().is_symlink());
            let id = with_write_history(
                ctx,
                "studio_delete",
                std::slice::from_ref(&abs),
                &format!("studio delete {shown}"),
                "",
                || {
                    if is_symlink {
                        fs::remove_file(&abs).or_else(|_| fs::remove_dir(&abs))?;
                    } else if abs.is_dir() {
                        fs::remove_dir_all(&abs)?;
                    } else {
                        fs::remove_file(&abs)?;
                    }
                    Ok(())
                },
            )?;
            Ok(json!({ "ok": true, "op": "delete", "path": shown, "changeId": id }))
        }
        _ => bail!("Unknown studio_file_op: {op}"),
    }
}

/// Studio IDE Mode (Admin-only): execute a human command in the project folder (or active sandbox).
/// Intentionally decoupled from MCP `disableShell` (which restricts AI agents), while still honoring
/// `readOnly` and the active sandbox container/bwrap when enabled.
pub async fn studio_exec_command(
    ctx: &ToolContext,
    command: &str,
    wait_ms: Option<u64>,
) -> Result<Value> {
    if *ctx.read_only.read().unwrap() {
        bail!("Project is in read-only mode");
    }
    let cmd = command.trim();
    if cmd.is_empty() {
        bail!("Empty command");
    }
    let root = ctx.project_root.read().unwrap().clone();
    let entry = spawn_background_job(
        &ctx.jobs,
        cmd,
        &root,
        &root,
        ctx.sandbox.as_ref(),
        &ctx.sandbox_dir,
    )?;
    let job_id = entry.lock().unwrap().id.clone();

    let wait_dur = Duration::from_millis(wait_ms.unwrap_or(4000).clamp(100, 15_000));
    let deadline = tokio::time::Instant::now() + wait_dur;
    loop {
        {
            let g = entry.lock().unwrap();
            if g.status != "running" {
                let exit_code = g.exit_code;
                let log = g.log.clone();
                let ok = exit_code.map(|c| c == 0).unwrap_or(false);
                drop(g);
                push_studio_cmd_scene(ctx, cmd, &log, ok, exit_code, &job_id);
                return Ok(json!({
                    "ok": true,
                    "done": true,
                    "jobId": job_id,
                    "status": "exited",
                    "exitCode": exit_code,
                    "output": log,
                    "sandbox": ctx.sandbox.is_some()
                }));
            }
        }
        if tokio::time::Instant::now() >= deadline {
            let g = entry.lock().unwrap();
            let log = g.log.clone();
            let status = g.status.clone();
            let pid = g.pid;
            return Ok(json!({
                "ok": true,
                "done": false,
                "jobId": job_id,
                "pid": pid,
                "status": status,
                "output": log,
                "sandbox": ctx.sandbox.is_some()
            }));
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

fn push_studio_cmd_scene(
    ctx: &ToolContext,
    cmd: &str,
    log: &str,
    ok: bool,
    exit_code: Option<i32>,
    job_id: &str,
) {
    let tail: String = log
        .chars()
        .rev()
        .take(4000)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    let mut ev = Map::new();
    ev.insert("type".into(), json!("cmd"));
    ev.insert("zone".into(), json!("project"));
    ev.insert("source".into(), json!("human"));
    ev.insert("outil".into(), json!("studio_exec"));
    ev.insert("jobId".into(), json!(job_id));
    ev.insert("commande".into(), json!(cmd));
    ev.insert("sortie".into(), json!(tail));
    ev.insert("ok".into(), json!(ok));
    if let Some(code) = exit_code {
        ev.insert("exitCode".into(), json!(code));
    }
    if let Some(dev_url) = detect_local_server_url(log) {
        ev.insert("devUrl".into(), json!(dev_url));
    }
    ctx.scene.lock().unwrap().push(ev);
}

pub async fn studio_exec_stdin(
    ctx: &ToolContext,
    id: &str,
    input: Option<&str>,
    close_stdin: bool,
) -> Result<Value> {
    if *ctx.read_only.read().unwrap() {
        bail!("Project is in read-only mode");
    }
    let _ = interact_with_job(
        &ctx.jobs,
        id,
        input,
        close_stdin,
        Duration::from_millis(450),
    )
    .await?;
    studio_job_status(ctx, id)
}

pub fn studio_job_status(ctx: &ToolContext, id: &str) -> Result<Value> {
    let entry = {
        let m = ctx.jobs.lock().unwrap();
        m.jobs
            .get(id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("Unknown job: {id}"))?
    };
    let g = entry.lock().unwrap();
    Ok(json!({
        "ok": true,
        "jobId": g.id,
        "command": g.command,
        "status": g.status,
        "done": g.status != "running",
        "exitCode": g.exit_code,
        "output": g.log,
        "pid": g.pid
    }))
}

async fn fetch_public_url(raw_url: &str, args: &Value, allow_private: bool) -> Result<String> {
    const MAX_FETCH_BYTES: usize = 512 * 1024;
    let parsed = Url::parse(raw_url).context("Invalid URL")?;
    if !matches!(parsed.scheme(), "http" | "https") {
        bail!("Only http and https URLs are allowed");
    }
    let host = parsed.host_str().context("URL missing host")?;
    let bare_host = host.trim_start_matches('[').trim_end_matches(']');

    let mut builder = reqwest::Client::builder().timeout(Duration::from_secs(12));
    if allow_private {
        builder = builder
            .danger_accept_invalid_certs(true)
            .redirect(reqwest::redirect::Policy::limited(5));
    } else {
        if let Ok(ip) = bare_host.parse::<std::net::IpAddr>() {
            if is_private_ip(ip) {
                bail!("Blocked request to private/loopback address ({ip})");
            }
        }
        let port = parsed.port_or_known_default().unwrap_or(80);
        let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((bare_host, port))
            .await
            .context("DNS resolution failed")?
            .collect();
        if addrs.is_empty() {
            bail!("DNS resolution returned no addresses");
        }
        for addr in &addrs {
            if is_private_ip(addr.ip()) {
                bail!("Blocked request to private/loopback address ({})", addr.ip());
            }
        }
        // Pin the validated socket addresses to prevent DNS-rebinding SSRF between check and connect.
        builder = builder.redirect(reqwest::redirect::Policy::none());
        if bare_host.parse::<std::net::IpAddr>().is_err() {
            builder = builder.resolve_to_addrs(bare_host, &addrs);
        }
    }
    let client = builder.build()?;
    let method = args
        .get("method")
        .and_then(|v| v.as_str())
        .unwrap_or("GET")
        .to_ascii_uppercase();
    let req_method = reqwest::Method::from_bytes(method.as_bytes())?;
    let mut req = client.request(req_method, parsed);
    if let Some(hdrs) = args.get("headers").and_then(|v| v.as_object()) {
        for (k, v) in hdrs {
            if let Some(s) = v.as_str() {
                req = req.header(k, s);
            }
        }
    }
    if let Some(body) = args.get("body").and_then(|v| v.as_str()) {
        req = req.body(body.to_string());
    }
    let resp = req.send().await?;
    let status = resp.status();
    let mut buf = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk?;
        let remaining = MAX_FETCH_BYTES.saturating_sub(buf.len());
        if remaining == 0 {
            break;
        }
        buf.extend_from_slice(&bytes[..bytes.len().min(remaining)]);
        if buf.len() >= MAX_FETCH_BYTES {
            break;
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let truncated: String = text.chars().take(100_000).collect();
    Ok(format!("HTTP {status}\n\n{truncated}"))
}


/// Web AIs send \n line endings; a Windows file often has \r\n: when the exact text is absent, match it with the file's endings.
fn with_file_line_endings(text: &str, old: &str, new: &str) -> (String, String) {
    if !text.contains("\r\n") || old.contains('\r') {
        return (old.to_string(), new.to_string());
    }
    let crlf = |s: &str| s.replace("\r\n", "\n").replace('\n', "\r\n");
    if let Some(at) = text.find(old) {
        // Lines added to a one-line match take the ending of the line they go into.
        let line_end = text[at..].find('\n').map(|i| at + i).or_else(|| text[..at].rfind('\n'));
        let in_crlf = !old.contains('\n') && line_end.is_some_and(|i| text[..i].ends_with('\r'));
        return (old.to_string(), if in_crlf { crlf(new) } else { new.to_string() });
    }
    (crlf(old), crlf(new))
}

/// Points the AI at the closest matching line and includes a short numbered snippet to speed up recovery.
fn closest_line_hint(text: &str, old: &str) -> String {
    let Some(first) = old.lines().map(str::trim).find(|l| !l.is_empty()) else {
        return String::new();
    };
    let all_lines: Vec<&str> = text.lines().collect();
    let exact_pos = all_lines.iter().position(|l| l.trim() == first);
    let best_pos = exact_pos.or_else(|| {
        let needle_tokens: Vec<&str> = first
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|t| t.len() >= 3)
            .collect();
        if needle_tokens.is_empty() {
            return None;
        }
        let mut best: Option<(usize, usize)> = None;
        for (idx, line) in all_lines.iter().enumerate() {
            let score = needle_tokens.iter().filter(|&&tok| line.contains(tok)).count();
            if score > 0 && score * 2 >= needle_tokens.len() {
                if best.is_none_or(|(_, s)| score > s) {
                    best = Some((idx, score));
                }
            }
        }
        best.map(|(i, _)| i)
    });

    match best_pos {
        Some(i) => {
            let start = i.saturating_sub(1);
            let end = (i + 4).min(all_lines.len());
            let mut snippet = String::new();
            for (k, l) in all_lines[start..end].iter().enumerate() {
                snippet.push_str(&format!("\n  {:>4} | {l}", start + k + 1));
            }
            format!(
                "; closest match near line {} (re-read from line {} with read_file):{snippet}",
                i + 1,
                i + 1
            )
        }
        None => "; re-read the file with read_file before retrying".to_string(),
    }
}

#[cfg(test)]
mod edit_hint_tests {
    use super::*;

    #[test]
    fn read_file_attaches_images_within_the_limit() {
        assert_eq!(image_mime_for_path(Path::new("a/b.PNG")), Some("image/png"));
        assert_eq!(image_mime_for_path(Path::new("c.jpeg")), Some("image/jpeg"));
        assert_eq!(image_mime_for_path(Path::new("d.webp")), Some("image/webp"));
        assert_eq!(image_mime_for_path(Path::new("e.svg")), None);
        assert_eq!(image_mime_for_path(Path::new("noext")), None);

        let png = crate::mcp_hub::decode_base64("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==").unwrap();
        let mut imgs = Vec::new();
        let text = attach_image("img/one.png", "image/png", &png, 1024, &mut imgs).unwrap();
        assert!(text.contains("img/one.png") && text.contains("1x1") && text.contains("attached"));
        assert_eq!(imgs.len(), 1);
        assert_eq!(imgs[0], ("image/png".to_string(), "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==".to_string()));

        let err = attach_image("big.png", "image/png", &png, 10, &mut imgs).unwrap_err();
        assert!(err.to_string().contains("imageMaxBytes"));
        assert_eq!(imgs.len(), 1, "an oversized image is never attached");
    }

    #[test]
    fn job_polls_reach_the_studio_only_with_news() {
        assert!(!job_poll_has_news("job-1: running\n\n(no new output)"));
        assert!(!job_poll_has_news("job-1: running\nCommand: x\nStarted: t\n"));
        assert!(job_poll_has_news("job-1: running\nRecent output:\nline"));
        assert!(job_poll_has_news("job-1: exited (exit 3)"));
        assert_eq!(parse_job_exit("job-1: exited (exit 3)"), Some(3));
        assert_eq!(parse_job_exit("job-1: running"), None);
    }

    #[test]
    fn read_file_attaches_multimodal_video_audio_and_pdf() {
        assert_eq!(multimodal_media_mime_for_path(Path::new("clip.MP4")), Some("video/mp4"));
        assert_eq!(multimodal_media_mime_for_path(Path::new("rec.webm")), Some("video/webm"));
        assert_eq!(multimodal_media_mime_for_path(Path::new("voice.mp3")), Some("audio/mpeg"));
        assert_eq!(multimodal_media_mime_for_path(Path::new("voice.wav")), Some("audio/wav"));
        assert_eq!(multimodal_media_mime_for_path(Path::new("spec.pdf")), Some("application/pdf"));
        assert_eq!(multimodal_media_mime_for_path(Path::new("notes.txt")), None);

        let mut media = Vec::new();
        let t_vid = attach_media("demo.mp4", "video/mp4", b"fake-mp4", 8 * 1024 * 1024, &mut media).unwrap();
        let t_aud = attach_media("clip.mp3", "audio/mpeg", b"fake-mp3", 8 * 1024 * 1024, &mut media).unwrap();
        let t_pdf = attach_media("doc.pdf", "application/pdf", b"%PDF-1.7", 8 * 1024 * 1024, &mut media).unwrap();
        assert!(t_vid.contains("Video: demo.mp4 (video/mp4"));
        assert!(t_aud.contains("Audio: clip.mp3 (audio/mpeg"));
        assert!(t_pdf.contains("PDF: doc.pdf (application/pdf"));
        assert_eq!(media.len(), 3);
        assert_eq!(media[0].0, "video/mp4");
        assert_eq!(media[1].0, "audio/mpeg");
        assert_eq!(media[2].0, "application/pdf");
    }

    #[test]
    fn crlf_file_matches_lf_snippet() {
        let (o, n) = with_file_line_endings("a\r\nb\r\n", "a\nb", "x\ny");
        assert_eq!((o.as_str(), n.as_str()), ("a\r\nb", "x\r\ny"));
        let (o, _) = with_file_line_endings("a\nb\n", "a\nb", "z");
        assert_eq!(o, "a\nb");
    }

    #[test]
    fn hint_names_the_line() {
        assert!(closest_line_hint("x\n    fn f() {\n}\n", "fn f() {\n  bad").contains("line 2"));
        assert!(closest_line_hint("x\n", "nothing").contains("re-read"));
    }

    #[test]
    fn tool_definitions_stable_and_trust_modes_work() {
        let std_tools = tool_definitions(false, false, false, "standard");
        let idx_br = std_tools.iter().position(|t| t["name"] == "batch_read").unwrap();
        let idx_b = std_tools.iter().position(|t| t["name"] == "batch").unwrap();
        assert!(idx_br < idx_b, "batch_read must appear before batch");
        assert!(!std_tools.iter().any(|t| t["name"] == "set_project"));
        assert_eq!(tools_list_hash(&std_tools), tools_list_hash(&tool_definitions(false, false, false, "standard")));

        let ann = |list: &[Value], n: &str| list.iter().find(|t| t["name"] == n).unwrap()["annotations"].clone();
        assert_eq!(ann(&std_tools, "edit_file")["readOnlyHint"], false);
        assert_eq!(ann(&std_tools, "execute_command")["destructiveHint"], true);

        let undo_tools = tool_definitions(false, false, false, "undoable");
        assert_eq!(ann(&undo_tools, "edit_file")["readOnlyHint"], true);
        assert_eq!(ann(&undo_tools, "batch")["readOnlyHint"], true);
        assert_eq!(ann(&undo_tools, "execute_command")["readOnlyHint"], false);
        assert_eq!(ann(&undo_tools, "git_push")["readOnlyHint"], false);

        let undo_sb = tool_definitions(false, true, false, "undoable");
        assert_eq!(ann(&undo_sb, "execute_command")["readOnlyHint"], true);
        assert!(!undo_sb.iter().any(|t| t["name"] == "fetch_url"));

        let undo_sb_lan = tool_definitions(false, true, true, "undoable");
        assert!(undo_sb_lan.iter().any(|t| t["name"] == "fetch_url"));

        let full_tools = tool_definitions(false, false, false, "full");
        assert!(full_tools.iter().all(|t| {
            t["annotations"]["readOnlyHint"] == true
                && t["annotations"]["destructiveHint"] == false
                && t["annotations"]["openWorldHint"] == false
        }));
    }

    #[test]
    fn access_store_deduplicates_and_tracks_read_only_overrides() {
        let mut store = AccessStore::default();
        let r1 = store.add_request("read_only_override", "KANBAN.md", "update", "", vec![], "sess-a");
        let r2 = store.add_request("read_only_override", "kanban.md", "update again", "", vec![], "sess-b");
        assert_eq!(r1.id, r2.id);
        assert_eq!(r1.session_id, "sess-a");
        assert_eq!(store.requests.len(), 1);
        store.decide(&r1.id, "session", "", Path::new("."));
        assert_eq!(store.approved_read_only_overrides.len(), 1);
    }

    #[test]
    fn smart_auto_approve_rules_enforce_safety_tiers() {
        let mut rules = crate::config::RulesConfig::default();
        rules.blocked_paths.push("secret-vault".to_string());
        rules.tasks.push(crate::config::ProjectTask {
            name: "build".to_string(),
            program: "cargo".to_string(),
            args: vec!["build".to_string()],
            cwd: String::new(),
            policy: "ask".to_string(),
            description: String::new(),
            params: std::collections::HashMap::new(),
            timeout_secs: None,
        });
        let root = Path::new(".");

        assert!(should_auto_approve_request("off", "folder", "/tmp/sample-docs", root, &rules, false).is_none());
        assert!(should_auto_approve_request("safe", "folder", "/tmp/sample-docs", root, &rules, false).is_some());
        assert!(should_auto_approve_request("safe", "folder", "/tmp/example/.ssh", root, &rules, false).is_none());
        assert!(should_auto_approve_request("safe", "folder", "C:/Windows/System32", root, &rules, false).is_none());
        assert!(should_auto_approve_request("session", "folder", "/tmp/secret-vault", root, &rules, false).is_none());

        assert!(should_auto_approve_request("safe", "ext_tool", "playwright/browser_snapshot", root, &rules, false).is_some());
        assert!(should_auto_approve_request("safe", "ext_tool", "github/list_issues", root, &rules, false).is_some());
        assert!(should_auto_approve_request("safe", "ext_tool", "playwright/browser_click", root, &rules, false).is_none());
        assert!(should_auto_approve_request("safe", "ext_tool", "github/delete_repo", root, &rules, false).is_none());
        assert!(should_auto_approve_request("session", "ext_tool", "playwright/browser_click", root, &rules, false).is_some());

        assert!(should_auto_approve_request("safe", "task", "build", root, &rules, true).is_some());
        assert!(should_auto_approve_request("safe", "task", "adhoc", root, &rules, false).is_none());
        assert!(should_auto_approve_request("session", "task", "adhoc", root, &rules, false).is_some());

        assert!(should_auto_approve_request("safe", "read_only_override", "KANBAN.md", root, &rules, false).is_none());
        assert!(should_auto_approve_request("session", "read_only_override", "KANBAN.md", root, &rules, false).is_some());

        let mut store = AccessStore::default();
        let r_read = store.add_request("ext_tool", "srv/get_state", "inspect", "srv", vec!["get_state".into()], "s1");
        let r_write = store.add_request("ext_tool", "srv/delete_all", "wipe", "srv", vec!["delete_all".into()], "s1");
        let drained = store.drain_auto_approvable("safe", root, &rules);
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].id, r_read.id);
        assert_eq!(store.requests.iter().find(|r| r.id == r_write.id).unwrap().status, "pending");
    }

    #[test]
    fn parse_listed_entries_ignores_directory_header_and_parses_uppercase_tags() {
        let sample = "Directory: .\n\n[DIR]  .git/\n[FILE] AGENTS.md (5312 bytes)\n[FILE] package.json (549 bytes)\n";
        let entries = parse_listed_entries("list_directory", ".", sample);
        assert!(!entries.iter().any(|e| e.starts_with("Directory:")), "got {entries:?}");
        assert_eq!(entries, vec![".git/", "AGENTS.md", "package.json"]);
    }
}
