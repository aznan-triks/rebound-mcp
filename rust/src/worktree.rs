//! Per-session Git worktree isolation for parallel AI sessions (especially in sandbox mode).
//! Creates lightweight linked worktrees under `<repo>/.rebound-worktrees/<slug>` on dedicated
//! branches (`rebound/session-<slug>`), normalizes `.git` pointers to POSIX relative paths so
//! they work identically on Windows hosts and inside Linux Docker containers (`/travail/...`),
//! and cleans up clean/empty worktrees automatically while preserving dirty or committed work.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use chrono::Utc;
use serde::Serialize;
use serde_json::{json, Value};

use crate::config::{current_rules_for_project, display_path};
use crate::security::{run_host_git, sha256_hex};

pub const WORKTREES_DIR_NAME: &str = ".rebound-worktrees";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionWorktree {
    pub session_id: String,
    pub slug: String,
    pub branch: String,
    pub base_root: PathBuf,
    pub worktree_path: PathBuf,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupOutcome {
    pub session_id: String,
    pub slug: String,
    pub branch: String,
    pub path: String,
    pub removed: bool,
    pub branch_deleted: bool,
    pub preserved_reason: String,
}

#[derive(Debug, Default)]
pub struct WorktreeManager {
    pub enabled: bool,
    entries: HashMap<String, SessionWorktree>,
}

/// Runs git in `cwd`, the repository `base_root` or one of its worktrees, under the rules of `base_root`.
fn run_git_plain(base_root: &Path, cwd: &Path, args: &[&str]) -> Result<String> {
    run_host_git(cwd, args, current_rules_for_project(base_root).allow_unsafe_host_git)
}

pub fn sandbox_dir_for(base_sandbox_dir: &str, slug: &str) -> String {
    let base = base_sandbox_dir.trim_end_matches('/');
    format!("{base}/{WORKTREES_DIR_NAME}/{slug}")
}

/// Derives a filesystem- and branch-safe deterministic slug from a session ID.
pub fn session_slug(session_id: &str) -> String {
    let trimmed = session_id.trim();
    let mut cleaned = String::new();
    let mut prev_dash = false;
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() {
            cleaned.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !cleaned.is_empty() {
            cleaned.push('-');
            prev_dash = true;
        }
        if cleaned.len() >= 14 {
            break;
        }
    }
    let prefix = cleaned.trim_matches('-');
    let hash = &sha256_hex(trimmed)[..8];
    if prefix.is_empty() {
        format!("s-{hash}")
    } else if trimmed.len() <= 14
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        format!("{prefix}-{hash}")
    } else {
        format!("{prefix}-{hash}")
    }
}

/// Sanitizes an explicit agent-provided worktree/task name into a safe folder & branch slug.
pub fn sanitize_worktree_name(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 36 {
            break;
        }
    }
    out.trim_matches('-').to_string()
}

/// Ensures `.rebound-worktrees/` is listed in `<repo>/.git/info/exclude` without touching `.gitignore`.
pub fn ensure_git_info_exclude(base_root: &Path) -> Result<()> {
    let info_dir = base_root.join(".git").join("info");
    if !info_dir.exists() {
        fs::create_dir_all(&info_dir)?;
    }
    let exclude_file = info_dir.join("exclude");
    let existing = fs::read_to_string(&exclude_file).unwrap_or_default();
    let needle = format!("{WORKTREES_DIR_NAME}/");
    let already = existing.lines().any(|l| {
        let t = l.trim();
        t == WORKTREES_DIR_NAME || t == needle || t == format!("/{needle}")
    });
    if !already {
        let mut updated = existing;
        if !updated.is_empty() && !updated.ends_with('\n') {
            updated.push('\n');
        }
        updated.push_str(&needle);
        updated.push('\n');
        fs::write(&exclude_file, updated)?;
    }
    Ok(())
}

/// Rewrites `<worktree>/.git` to use a POSIX relative `gitdir: ../../.git/worktrees/<name>`
/// pointer so both Windows host git and Linux Docker container git resolve it identically.
fn rewrite_worktree_gitfile_relative(base_root: &Path, worktree_path: &Path) -> Result<()> {
    let dotgit_file = worktree_path.join(".git");
    if !dotgit_file.is_file() {
        return Ok(());
    }
    let content = fs::read_to_string(&dotgit_file)?;
    let raw_target = content
        .lines()
        .find_map(|l| l.trim().strip_prefix("gitdir:"))
        .map(str::trim)
        .unwrap_or("");
    if raw_target.is_empty() {
        return Ok(());
    }
    let normalized = raw_target.replace('\\', "/");
    let wt_admin_name = normalized
        .rsplit('/')
        .find(|s| !s.is_empty())
        .unwrap_or("");
    if wt_admin_name.is_empty() {
        return Ok(());
    }
    let admin_dir = base_root.join(".git").join("worktrees").join(wt_admin_name);
    if !admin_dir.is_dir() {
        return Ok(());
    }
    let rel_gitdir = format!("gitdir: ../../.git/worktrees/{wt_admin_name}\n");
    fs::write(&dotgit_file, rel_gitdir)?;
    Ok(())
}

/// Folders that a tool rebuilds by itself: losing them with the worktree costs nothing.
fn is_rebuildable(path: &str) -> bool {
    path.trim_end_matches('/').split('/').any(|seg| {
        matches!(
            seg,
            "node_modules" | "target" | "__pycache__" | "venv" | ".pytest_cache" | ".mypy_cache" | ".ruff_cache"
                | ".next" | ".nuxt" | ".turbo" | ".gradle" | ".tox" | ".parcel-cache" | ".svelte-kit" | ".DS_Store"
        ) || seg.starts_with(".venv")
    })
}

/// Files that exist nowhere else: uncommitted changes, and files git ignores that no tool rebuilds.
fn unsaved_files(base_root: &Path, wt_path: &Path) -> Result<Option<&'static str>> {
    let status = run_git_plain(base_root, wt_path, &["status", "--porcelain", "--ignored", "-z"])?;
    let mut ignored = false;
    for entry in status.split('\0').filter(|e| !e.trim().is_empty()) {
        match entry.strip_prefix("!! ") {
            Some(path) => ignored |= !is_rebuildable(path),
            None => return Ok(Some("uncommitted changes")),
        }
    }
    Ok(ignored.then_some("files ignored by git"))
}

fn branch_commits_ahead(base_root: &Path, branch: &str) -> Result<u64> {
    if !branch_exists(base_root, branch)? {
        return Ok(0);
    }
    let range = format!("HEAD..refs/heads/{branch}");
    run_git_plain(base_root, base_root, &["rev-list", "--count", &range])?.trim().parse().context("unexpected git answer")
}

/// Commits the worktree is on that no branch or tag holds (detached `HEAD`).
fn loose_commits(base_root: &Path, wt_path: &Path) -> Result<u64> {
    let args = ["rev-list", "--count", "HEAD", "--not", "--branches", "--tags", "--remotes"];
    run_git_plain(base_root, wt_path, &args)?.trim().parse().context("unexpected git answer")
}

fn branch_exists(base_root: &Path, branch: &str) -> Result<bool> {
    let ref_name = format!("refs/heads/{branch}");
    let found = run_git_plain(base_root, base_root, &["for-each-ref", "--format=%(refname)", &ref_name])?;
    Ok(found.lines().any(|l| l == ref_name))
}

fn repo_has_head(base_root: &Path) -> Result<bool> {
    if !base_root.join(".git").is_dir() {
        return Ok(false);
    }
    // A repository git refuses is an error to show; one without a commit yet simply has no HEAD.
    run_git_plain(base_root, base_root, &["rev-parse", "--git-dir"])?;
    Ok(run_git_plain(base_root, base_root, &["rev-parse", "--verify", "HEAD"]).is_ok())
}

/// Why removing this worktree would lose work; empty when nothing would. In doubt, there is a reason to keep it.
fn reason_to_keep(entry: &SessionWorktree) -> String {
    let base = &entry.base_root;
    let mut reasons = Vec::new();
    let mut commits = 0;
    if entry.worktree_path.is_dir() {
        match unsaved_files(base, &entry.worktree_path) {
            Ok(Some(what)) => reasons.push(what.to_string()),
            Ok(None) => {}
            Err(e) => reasons.push(format!("git cannot tell what it holds: {e:#}")),
        }
        match loose_commits(base, &entry.worktree_path) {
            Ok(n) => commits += n,
            Err(e) => reasons.push(format!("git cannot count its commits: {e:#}")),
        }
    }
    match branch_commits_ahead(base, &entry.branch) {
        Ok(n) => commits += n,
        Err(e) => reasons.push(format!("git cannot compare its branch: {e:#}")),
    }
    if commits > 0 {
        reasons.push(format!("{commits} commit(s) ahead of HEAD"));
    }
    reasons.join(" and ")
}

impl WorktreeManager {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            entries: HashMap::new(),
        }
    }

    pub fn ensure_session(
        &mut self,
        base_root: &Path,
        session_id: &str,
    ) -> Result<Option<SessionWorktree>> {
        if session_id.trim().is_empty() {
            return Ok(None);
        }
        let canon_base = fs::canonicalize(base_root).unwrap_or_else(|_| base_root.to_path_buf());
        // Always honor an explicit per-session worktree entered via manage_worktree, even if global isolation is off.
        if let Some(existing) = self.entries.get(session_id).filter(|e| e.base_root == canon_base) {
            if existing.worktree_path.is_dir() {
                return Ok(Some(existing.clone()));
            }
            // Never fall back to the main copy in silence: the session believes it is isolated.
            if !self.enabled || existing.slug != session_slug(session_id) {
                bail!(
                    "The worktree '{}' of this session is gone ({}). Call manage_worktree(action=\"enter\", name=\"{}\") to recreate it, or manage_worktree(action=\"leave\") to work in the main copy.",
                    existing.slug,
                    display_path(&existing.worktree_path),
                    existing.slug
                );
            }
        }
        if !self.enabled || !repo_has_head(&canon_base)? {
            return Ok(None);
        }
        self.create_or_attach_worktree(&canon_base, session_id, None).map(Some)
    }

    /// Explicitly enters (creates or reattaches by name) an isolated Git worktree for `session_id`,
    /// regardless of whether global `worktreeIsolation` is enabled.
    pub fn enter_named_session(
        &mut self,
        base_root: &Path,
        session_id: &str,
        name: Option<&str>,
    ) -> Result<SessionWorktree> {
        if session_id.trim().is_empty() {
            bail!("Cannot enter a session worktree without an MCP session ID.");
        }
        let canon_base = fs::canonicalize(base_root).unwrap_or_else(|_| base_root.to_path_buf());
        self.create_or_attach_worktree(&canon_base, session_id, name)
    }

    fn create_or_attach_worktree(
        &mut self,
        canon_base: &Path,
        session_id: &str,
        explicit_name: Option<&str>,
    ) -> Result<SessionWorktree> {
        if !repo_has_head(canon_base)? {
            bail!("Project root is not a Git repository with an existing HEAD commit.");
        }
        let _ = ensure_git_info_exclude(canon_base);

        let clean_name = explicit_name.map(sanitize_worktree_name).filter(|s| !s.is_empty());
        let (slug, mut branch) = match clean_name {
            Some(n) => (n.clone(), format!("rebound/{n}")),
            None => {
                let s = session_slug(session_id);
                (s.clone(), format!("rebound/session-{s}"))
            }
        };
        let container_dir = canon_base.join(WORKTREES_DIR_NAME);
        fs::create_dir_all(&container_dir)?;
        let wt_path = container_dir.join(&slug);

        if wt_path.join(".git").is_file() {
            // Reattach to existing managed worktree (e.g. after stateless client reconnect)
            if let Ok(cur_branch) = run_git_plain(canon_base, &wt_path, &["rev-parse", "--abbrev-ref", "HEAD"]) {
                if !cur_branch.is_empty() && cur_branch != "HEAD" {
                    branch = cur_branch;
                }
            }
        } else {
            let suffix = Utc::now().format("%H%M%S").to_string();
            if wt_path.exists() {
                // Not a worktree: someone's files, set aside rather than erased.
                let kept = container_dir.join(format!("{slug}-kept-{suffix}"));
                fs::rename(&wt_path, &kept)
                    .with_context(|| format!("{} is in the way and cannot be renamed", display_path(&wt_path)))?;
            }
            let wt_str = display_path(&wt_path);
            if branch_exists(canon_base, &branch)? {
                if run_git_plain(canon_base, canon_base, &["worktree", "add", "--force", &wt_str, &branch])
                    .is_err()
                {
                    branch = format!("{branch}-{suffix}");
                    run_git_plain(
                        canon_base,
                        canon_base,
                        &["worktree", "add", "-b", &branch, &wt_str, "HEAD"],
                    )?;
                }
            } else {
                run_git_plain(
                    canon_base,
                    canon_base,
                    &["worktree", "add", "-b", &branch, &wt_str, "HEAD"],
                )?;
            }
            rewrite_worktree_gitfile_relative(canon_base, &wt_path)?;
        }

        let canon_wt = fs::canonicalize(&wt_path).unwrap_or(wt_path);
        let entry = SessionWorktree {
            session_id: session_id.to_string(),
            slug,
            branch,
            base_root: canon_base.to_path_buf(),
            worktree_path: canon_wt,
            created_at: Utc::now().to_rfc3339(),
        };
        self.entries.insert(session_id.to_string(), entry.clone());
        Ok(entry)
    }

    /// Detaches `session_id` from its worktree back to the main project root.
    /// Clean worktrees are removed automatically; dirty/committed ones are preserved on disk.
    pub fn leave_session(&mut self, session_id: &str) -> Result<Option<CleanupOutcome>> {
        let outcome = self.cleanup_session(session_id, false, false)?;
        self.entries.remove(session_id);
        Ok(outcome)
    }

    pub fn get(&self, session_id: &str) -> Option<SessionWorktree> {
        self.entries.get(session_id).cloned()
    }

    pub fn is_managed_worktree(&self, base_root: &Path, candidate: &Path) -> bool {
        let canon_base = fs::canonicalize(base_root).unwrap_or_else(|_| base_root.to_path_buf());
        let canon_cand = fs::canonicalize(candidate).unwrap_or_else(|_| candidate.to_path_buf());
        if self
            .entries
            .values()
            .any(|e| e.base_root == canon_base && e.worktree_path == canon_cand)
        {
            return true;
        }
        let parent = canon_base.join(WORKTREES_DIR_NAME);
        let canon_parent = fs::canonicalize(&parent).unwrap_or(parent);
        canon_cand.starts_with(&canon_parent) && canon_cand != canon_parent
    }

    pub fn list_info(&self, base_root: &Path) -> Vec<Value> {
        let canon_base = fs::canonicalize(base_root).unwrap_or_else(|_| base_root.to_path_buf());
        let mut items: Vec<Value> = self
            .entries
            .values()
            .filter(|e| e.base_root == canon_base)
            .map(|e| {
                let exists = e.worktree_path.is_dir();
                let dirty = exists && !matches!(unsaved_files(&e.base_root, &e.worktree_path), Ok(None));
                let ahead = branch_commits_ahead(&e.base_root, &e.branch).unwrap_or(0);
                json!({
                    "sessionId": e.session_id,
                    "slug": e.slug,
                    "branch": e.branch,
                    "path": display_path(&e.worktree_path),
                    "exists": exists,
                    "dirty": dirty,
                    "commitsAhead": ahead,
                    "createdAt": e.created_at,
                })
            })
            .collect();
        items.sort_by(|a, b| a["slug"].as_str().cmp(&b["slug"].as_str()));
        items
    }

    pub fn cleanup_session(
        &mut self,
        session_id: &str,
        force: bool,
        delete_branch: bool,
    ) -> Result<Option<CleanupOutcome>> {
        let Some(entry) = self.entries.get(session_id).cloned() else {
            return Ok(None);
        };
        let kept = |reason: String| CleanupOutcome {
            session_id: entry.session_id.clone(),
            slug: entry.slug.clone(),
            branch: entry.branch.clone(),
            path: display_path(&entry.worktree_path),
            removed: false,
            branch_deleted: false,
            preserved_reason: reason,
        };
        let shared = self
            .entries
            .values()
            .any(|e| e.session_id != entry.session_id && e.worktree_path == entry.worktree_path);
        if shared {
            self.entries.remove(session_id);
            return Ok(Some(kept("still used by another session".to_string())));
        }
        let reason = reason_to_keep(&entry);
        if !force && !reason.is_empty() {
            return Ok(Some(kept(reason)));
        }

        let base = &entry.base_root;
        if entry.worktree_path.is_dir() {
            let wt_str = display_path(&entry.worktree_path);
            if run_git_plain(base, base, &["worktree", "remove", "--force", &wt_str]).is_err() {
                let _ = fs::remove_dir_all(&entry.worktree_path);
                let _ = run_git_plain(base, base, &["worktree", "prune"]);
            }
        } else {
            let _ = run_git_plain(base, base, &["worktree", "prune"]);
        }

        // Only a branch made here goes away with its worktree: one the user checked out in it stays.
        let should_delete_branch = delete_branch || (reason.is_empty() && entry.branch.starts_with("rebound/"));
        let branch_deleted =
            should_delete_branch && run_git_plain(base, base, &["branch", "-D", &entry.branch]).is_ok();

        // Remove the parent `.rebound-worktrees` folder if now empty
        let container_dir = entry.base_root.join(WORKTREES_DIR_NAME);
        if container_dir.is_dir()
            && fs::read_dir(&container_dir)
                .map(|mut rd| rd.next().is_none())
                .unwrap_or(false)
        {
            let _ = fs::remove_dir(&container_dir);
        }

        self.entries.remove(session_id);
        Ok(Some(CleanupOutcome {
            session_id: entry.session_id,
            slug: entry.slug,
            branch: entry.branch,
            path: display_path(&entry.worktree_path),
            removed: true,
            branch_deleted,
            preserved_reason: String::new(),
        }))
    }

    pub fn cleanup_all(&mut self, force: bool, delete_branch: bool) -> Vec<CleanupOutcome> {
        let ids: Vec<String> = self.entries.keys().cloned().collect();
        let mut results = Vec::new();
        for sid in ids {
            if let Ok(Some(outcome)) = self.cleanup_session(&sid, force, delete_branch) {
                results.push(outcome);
            }
        }
        results
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init_temp_repo(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rebound-wt-test-{tag}-{}-{}",
            std::process::id(),
            crate::config::random_hex(4)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        run_git_plain(&dir, &dir, &["init"]).unwrap();
        run_git_plain(&dir, &dir, &["config", "user.name", "Test"]).unwrap();
        run_git_plain(&dir, &dir, &["config", "user.email", "test@example.com"]).unwrap();
        fs::write(dir.join("app.txt"), "base\n").unwrap();
        run_git_plain(&dir, &dir, &["add", "."]).unwrap();
        run_git_plain(&dir, &dir, &["commit", "-m", "initial"]).unwrap();
        dir
    }

    #[test]
    fn isolates_two_sessions_and_rewrites_relative_gitdir() {
        let repo = init_temp_repo("iso");
        let mut mgr = WorktreeManager::new(true);

        let wt_a = mgr.ensure_session(&repo, "sess-alpha").unwrap().unwrap();
        let wt_b = mgr.ensure_session(&repo, "sess-beta").unwrap().unwrap();
        assert_ne!(wt_a.worktree_path, wt_b.worktree_path);
        assert_ne!(wt_a.branch, wt_b.branch);
        assert!(mgr.is_managed_worktree(&repo, &wt_a.worktree_path));

        // .git file uses POSIX relative gitdir for Docker Linux compatibility
        let dotgit = fs::read_to_string(wt_a.worktree_path.join(".git")).unwrap();
        assert!(
            dotgit.starts_with("gitdir: ../../.git/worktrees/"),
            "unexpected .git file: {dotgit}"
        );

        // .git/info/exclude hides .rebound-worktrees/
        let exclude = fs::read_to_string(repo.join(".git").join("info").join("exclude")).unwrap();
        assert!(exclude.contains(".rebound-worktrees/"));

        // Edits in A do not affect B or main repo
        fs::write(wt_a.worktree_path.join("app.txt"), "from-A\n").unwrap();
        fs::write(wt_b.worktree_path.join("app.txt"), "from-B\n").unwrap();
        assert_eq!(fs::read_to_string(repo.join("app.txt")).unwrap(), "base\n");
        assert_eq!(fs::read_to_string(wt_a.worktree_path.join("app.txt")).unwrap(), "from-A\n");
        assert_eq!(fs::read_to_string(wt_b.worktree_path.join("app.txt")).unwrap(), "from-B\n");

        // Git operations work inside relative-gitdir worktrees
        run_git_plain(&wt_a.worktree_path, &wt_a.worktree_path, &["add", "app.txt"]).unwrap();
        run_git_plain(&wt_a.worktree_path, &wt_a.worktree_path, &["commit", "-m", "commit A"]).unwrap();
        assert_eq!(branch_commits_ahead(&repo, &wt_a.branch).unwrap(), 1);

        // Non-force cleanup preserves committed A and dirty B
        let res_a = mgr.cleanup_session("sess-alpha", false, false).unwrap().unwrap();
        assert!(!res_a.removed, "committed worktree must be preserved");
        assert!(res_a.preserved_reason.contains("commit"));
        let res_b = mgr.cleanup_session("sess-beta", false, false).unwrap().unwrap();
        assert!(!res_b.removed, "dirty worktree must be preserved");
        assert!(res_b.preserved_reason.contains("uncommitted"));

        // Force cleanup removes both cleanly
        let force_res = mgr.cleanup_all(true, true);
        assert_eq!(force_res.len(), 2);
        assert!(force_res.iter().all(|r| r.removed && r.branch_deleted));
        assert!(!repo.join(WORKTREES_DIR_NAME).exists());

        let _ = fs::remove_dir_all(&repo);
    }

    #[test]
    fn clean_worktree_is_removed_automatically_and_non_git_falls_back() {
        let repo = init_temp_repo("clean");
        let mut mgr = WorktreeManager::new(true);
        let wt = mgr.ensure_session(&repo, "sess-clean").unwrap().unwrap();
        assert!(wt.worktree_path.is_dir());

        let outcome = mgr.cleanup_session("sess-clean", false, false).unwrap().unwrap();
        assert!(outcome.removed);
        assert!(outcome.branch_deleted);
        assert!(!wt.worktree_path.exists());

        // Non-git folder gracefully returns None
        let plain = std::env::temp_dir().join(format!(
            "rebound-wt-nongit-{}-{}",
            std::process::id(),
            crate::config::random_hex(4)
        ));
        let _ = fs::create_dir_all(&plain);
        assert!(mgr.ensure_session(&plain, "sess-1").unwrap().is_none());

        let _ = fs::remove_dir_all(&repo);
        let _ = fs::remove_dir_all(&plain);
    }

    #[test]
    fn sandbox_dir_helper_appends_worktree_slug() {
        assert_eq!(
            sandbox_dir_for("/travail", "abc-1234"),
            "/travail/.rebound-worktrees/abc-1234"
        );
        assert_eq!(
            sandbox_dir_for("/travail/", "abc-1234"),
            "/travail/.rebound-worktrees/abc-1234"
        );
    }

    #[test]
    fn on_demand_named_worktree_works_when_global_disabled_and_reattaches() {
        let repo = init_temp_repo("ondemand");
        let mut mgr = WorktreeManager::new(false);
        assert!(mgr.ensure_session(&repo, "s1").unwrap().is_none());

        let wt1 = mgr
            .enter_named_session(&repo, "s1", Some("Ticket 02 / UI"))
            .unwrap();
        assert_eq!(wt1.slug, "ticket-02-ui");
        assert_eq!(wt1.branch, "rebound/ticket-02-ui");
        // Subsequent ensure_session honors explicit worktree even with global enabled=false
        assert_eq!(
            mgr.ensure_session(&repo, "s1").unwrap().unwrap().worktree_path,
            wt1.worktree_path
        );
        fs::write(wt1.worktree_path.join("app.txt"), "ticket-02\n").unwrap();

        // Stateless reconnect with a new session_id reattaches to the same named worktree
        let wt2 = mgr
            .enter_named_session(&repo, "s2", Some("Ticket 02 / UI"))
            .unwrap();
        assert_eq!(wt2.worktree_path, wt1.worktree_path);
        assert_eq!(
            fs::read_to_string(wt2.worktree_path.join("app.txt")).unwrap(),
            "ticket-02\n"
        );

        // Leaving detaches the session while preserving uncommitted changes on disk
        let left = mgr.leave_session("s2").unwrap().unwrap();
        assert!(!left.removed);
        assert!(mgr.get("s2").is_none());
        assert!(wt2.worktree_path.is_dir());

        let _ = mgr.cleanup_all(true, true);
        let _ = fs::remove_dir_all(&repo);
    }
}
