use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::config::{current_rules_for_project, easy_mcp_home, random_hex, write_atomic};
use crate::security::{assert_not_git_internal, assert_write_allowed, rel_of, resolve_in_project, sha256_hex};

const HIST_MAX: usize = 1000;
const HIST_DIR_MAX_FILES: usize = 5000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryStep {
    pub path: String,
    pub existed: bool,
    pub copy: Option<String>,
    pub dir: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangeRecord {
    pub id: u64,
    pub ts: String,
    pub tool: String,
    pub summary: String,
    pub steps: Vec<HistoryStep>,
    pub undone: bool,
    #[serde(rename = "sessionId", default, skip_serializing_if = "String::is_empty")]
    pub session_id: String,
}

pub fn hist_dir(project_root: &Path) -> PathBuf {
    let key = project_root.to_string_lossy().to_ascii_lowercase();
    let hash = &sha256_hex(&key)[..16];
    easy_mcp_home().join("historique").join(hash)
}

fn hist_journal(project_root: &Path) -> PathBuf {
    hist_dir(project_root).join("journal.jsonl")
}

pub fn load_changes(project_root: &Path) -> Result<Vec<ChangeRecord>> {
    let path = hist_journal(project_root);
    match fs::read_to_string(&path) {
        Ok(content) => {
            let mut out = Vec::new();
            for line in content.lines().filter(|l| !l.trim().is_empty()) {
                let rec: ChangeRecord = serde_json::from_str(line)
                    .with_context(|| format!("History unreadable ({})", path.display()))?;
                out.push(rec);
            }
            Ok(out)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => bail!("History unreadable ({}): {e}", path.display()),
    }
}

pub fn save_changes(project_root: &Path, list: &mut Vec<ChangeRecord>) -> Result<()> {
    let dir = hist_dir(project_root);
    let max_changes = crate::config::effective_config_for_project(project_root)
        .get("historyMaxChanges")
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).clamp(10, 10_000))
        .unwrap_or(HIST_MAX);
    if list.len() > max_changes {
        let drop_count = list.len() - max_changes;
        for c in list.drain(0..drop_count) {
            for s in c.steps {
                if let Some(copy) = s.copy {
                    let _ = remove_any(&dir.join(&copy));
                }
            }
        }
    }
    fs::create_dir_all(&dir)?;
    let mut lines = String::new();
    for rec in list.iter() {
        lines.push_str(&serde_json::to_string(rec)?);
        lines.push('\n');
    }
    write_atomic(&hist_journal(project_root), lines.as_bytes(), false)?;
    Ok(())
}

fn is_link(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink())
}

fn create_link(target: &Path, dst: &Path, is_dir: bool) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let _ = is_dir;
        std::os::unix::fs::symlink(target, dst)
    }
    #[cfg(windows)]
    {
        use std::os::windows::{fs as winfs, process::CommandExt};
        if !is_dir {
            return winfs::symlink_file(target, dst);
        }
        // Symbolic links need a privilege; a junction does the same for a folder without one.
        winfs::symlink_dir(target, dst).or_else(|e| {
            // `mklink` takes a `/` in a path for an option.
            let quoted = |p: &Path| format!("\"{}\"", crate::config::display_path(p).replace('/', "\\"));
            let made = std::process::Command::new("cmd")
                .raw_arg(format!("/d /c mklink /J {} {}", quoted(dst), quoted(target)))
                .creation_flags(0x08000000)
                .output()?;
            if made.status.success() { Ok(()) } else { Err(e) }
        })
    }
}

/// Copies links as links: following them would pull outside content into the history, or never end.
fn copy_recursive(src: &Path, dst: &Path) -> Result<()> {
    if is_link(src) {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        let target = fs::read_link(src)?;
        match create_link(&target, dst, src.is_dir()) {
            Ok(()) => return Ok(()),
            // Without the right to make file links, keep what the link shows.
            Err(_) if src.is_file() => {}
            Err(e) => return Err(e).with_context(|| format!("Cannot copy the link {}", src.display())),
        }
    }
    if src.is_dir() {
        fs::create_dir_all(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy_recursive(&entry.path(), &dst.join(entry.file_name()))?;
        }
    } else {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(src, dst)?;
    }
    Ok(())
}

fn remove_any(path: &Path) -> Result<()> {
    if !path.exists() && path.symlink_metadata().is_err() {
        return Ok(());
    }
    if is_link(path) {
        fs::remove_file(path).or_else(|_| fs::remove_dir(path))?;
    } else if path.is_dir() {
        fs::remove_dir_all(path)?;
    } else {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// Makes `dst` equal to the saved `src`, touching only what differs, so that a file another program
/// holds open does not stop the rest from coming back.
fn restore_over(src: &Path, dst: &Path) -> Result<()> {
    if is_link(src) {
        if is_link(dst) && fs::read_link(src).ok() == fs::read_link(dst).ok() {
            return Ok(());
        }
        remove_any(dst)?;
        return copy_recursive(src, dst);
    }
    if src.is_dir() {
        if is_link(dst) || !dst.is_dir() {
            remove_any(dst)?;
            fs::create_dir_all(dst)?;
        }
        let mut failed = None;
        for entry in fs::read_dir(dst)?.flatten() {
            if src.join(entry.file_name()).symlink_metadata().is_err() {
                if let Err(e) = remove_any(&entry.path()) {
                    failed = Some(e.context(format!("Cannot remove {}", entry.path().display())));
                }
            }
        }
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            if let Err(e) = restore_over(&entry.path(), &dst.join(entry.file_name())) {
                failed = Some(e);
            }
        }
        return failed.map_or(Ok(()), Err);
    }
    if !is_link(dst) && dst.is_file() {
        let same_len = fs::metadata(src)?.len() == fs::metadata(dst)?.len();
        if same_len && fs::read(src)? == fs::read(dst)? {
            return Ok(());
        }
    } else {
        remove_any(dst)?;
    }
    copy_recursive(src, dst).with_context(|| format!("Cannot restore {}", dst.display()))
}

/// Puts every path back as `steps` saved it, going on after a failure and reporting the last one.
pub fn restore_steps(project_root: &Path, targets: &[(PathBuf, &HistoryStep)]) -> Result<()> {
    let dir = hist_dir(project_root);
    let mut failed = None;
    for (abs, step) in targets.iter().rev() {
        let done = match &step.copy {
            Some(copy) if step.existed => {
                let saved = dir.join(copy);
                if saved.symlink_metadata().is_err() {
                    Err(anyhow::anyhow!("The saved copy of {} is missing from the history", step.path))
                } else {
                    restore_over(&saved, abs)
                }
            }
            _ => remove_any(abs).with_context(|| format!("Cannot remove {}", abs.display())),
        };
        if let Err(e) = done {
            failed = Some(e);
        }
    }
    failed.map_or(Ok(()), Err)
}

/// Deletes the saved copies of a change that is not kept.
pub fn discard_copies(project_root: &Path, steps: &[HistoryStep]) {
    let dir = hist_dir(project_root);
    for copy in steps.iter().filter_map(|s| s.copy.as_ref()) {
        let _ = remove_any(&dir.join(copy));
    }
}

/// After `err` interrupted a change, puts the files back and says so; if that fails too, the change
/// is recorded so that the saved content stays reachable.
pub fn roll_back(
    project_root: &Path,
    tool: &str,
    summary: &str,
    paths: &[PathBuf],
    steps: Vec<HistoryStep>,
    session_id: &str,
    err: anyhow::Error,
) -> anyhow::Error {
    let targets: Vec<(PathBuf, &HistoryStep)> = paths.iter().cloned().zip(steps.iter()).collect();
    match restore_steps(project_root, &targets) {
        Ok(()) => {
            discard_copies(project_root, &steps);
            anyhow::anyhow!("{err:#} (nothing changed: the files were put back as they were)")
        }
        Err(back) => match record_change(project_root, tool, summary, steps, session_id) {
            Ok(id) => anyhow::anyhow!(
                "{err:#}. Some files could not be put back ({back:#}); their previous content is saved as change #{id}: undo_change to restore it"
            ),
            Err(rec) => anyhow::anyhow!(
                "{err:#}. Some files could not be put back ({back:#}) and the change could not be recorded ({rec:#}); their previous content is in {}",
                hist_dir(project_root).display()
            ),
        },
    }
}

pub fn snapshot_path(
    project_root: &Path,
    read_only_folders: &std::collections::HashMap<String, PathBuf>,
    abs: &Path,
) -> Result<HistoryStep> {
    let rel = rel_of(project_root, read_only_folders, abs);
    if abs.symlink_metadata().is_err() {
        return Ok(HistoryStep {
            path: rel,
            existed: false,
            copy: None,
            dir: false,
        });
    }
    let is_dir = abs.is_dir() && !is_link(abs);
    if is_dir {
        let count = WalkDir::new(abs).into_iter().take(HIST_DIR_MAX_FILES + 1).count();
        if count > HIST_DIR_MAX_FILES {
            bail!(
                "Folder too large to keep in history (more than {HIST_DIR_MAX_FILES} files): nothing was modified"
            );
        }
    }
    let dir = hist_dir(project_root);
    fs::create_dir_all(&dir)?;
    let copy_name = format!("{}-{}", Utc::now().timestamp_millis(), random_hex(4));
    let copy = dir.join(&copy_name);
    if let Err(e) = copy_recursive(abs, &copy) {
        let _ = remove_any(&copy);
        return Err(e.context(format!("Cannot save {rel} to the history: nothing was modified")));
    }
    Ok(HistoryStep {
        path: rel,
        existed: true,
        copy: Some(copy_name),
        dir: is_dir,
    })
}

pub fn record_change(
    project_root: &Path,
    tool: &str,
    summary: &str,
    steps: Vec<HistoryStep>,
    session_id: &str,
) -> Result<u64> {
    let mut list = load_changes(project_root)?;
    let id = list.last().map(|c| c.id + 1).unwrap_or(1);
    list.push(ChangeRecord {
        id,
        ts: Utc::now().to_rfc3339(),
        tool: tool.to_string(),
        summary: summary.to_string(),
        steps,
        undone: false,
        session_id: session_id.to_string(),
    });
    save_changes(project_root, &mut list)?;
    Ok(id)
}

pub fn dedup_paths(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for p in paths {
        if seen.insert(p.clone()) {
            out.push(p.clone());
        }
    }
    out
}

fn undo_target(list: &[ChangeRecord], id: Option<u64>) -> Option<&ChangeRecord> {
    match id {
        Some(n) if n > 0 => list.iter().find(|c| c.id == n),
        _ => list.iter().rev().find(|c| !c.undone && c.tool != "undo_change"),
    }
}

/// The project-relative paths `undo_change` would write for this `id`.
pub fn undo_paths(project_root: &Path, id: Option<u64>) -> Result<Vec<String>> {
    let list = load_changes(project_root)?;
    Ok(undo_target(&list, id).map(|c| c.steps.iter().map(|s| s.path.clone()).collect()).unwrap_or_default())
}

pub fn undo_change(
    project_root: &Path,
    read_only_folders: &std::collections::HashMap<String, PathBuf>,
    skip_jail: bool,
    disable_shell: bool,
    id: Option<u64>,
) -> Result<(u64, String, Vec<PathBuf>)> {
    let list = load_changes(project_root)?;
    let Some(c) = undo_target(&list, id).cloned() else {
        match id {
            Some(n) if n > 0 => bail!("Change #{n} not found"),
            _ => bail!("Nothing to undo"),
        }
    };
    if c.undone {
        bail!("Change #{} already undone", c.id);
    }

    let rules = current_rules_for_project(project_root);
    let mut affected = Vec::new();
    for s in &c.steps {
        let abs = resolve_in_project(project_root, &s.path, skip_jail)?;
        assert_not_git_internal(project_root, &abs, disable_shell)?;
        assert_write_allowed(&rules, &s.path, &abs, &s.path)?;
        affected.push(abs);
    }
    let uniques = dedup_paths(&affected);
    let mut new_steps = Vec::new();
    for abs in &uniques {
        match snapshot_path(project_root, read_only_folders, abs) {
            Ok(step) => new_steps.push(step),
            Err(e) => {
                discard_copies(project_root, &new_steps);
                return Err(e);
            }
        }
    }

    let summary = format!("undo #{} ({})", c.id, c.summary);
    let targets: Vec<(PathBuf, &HistoryStep)> = affected.iter().cloned().zip(c.steps.iter()).collect();
    let undone = restore_steps(project_root, &targets).and_then(|()| {
        let mut list = load_changes(project_root)?;
        let new_id = list.last().map(|x| x.id + 1).unwrap_or(1);
        if let Some(orig) = list.iter_mut().find(|x| x.id == c.id) {
            orig.undone = true;
        }
        list.push(ChangeRecord {
            id: new_id,
            ts: Utc::now().to_rfc3339(),
            tool: "undo_change".to_string(),
            summary: summary.clone(),
            steps: new_steps.clone(),
            undone: false,
            session_id: String::new(),
        });
        save_changes(project_root, &mut list)?;
        Ok(new_id)
    });
    let new_id = match undone {
        Ok(id) => id,
        Err(e) => return Err(roll_back(project_root, "undo_change", &summary, &uniques, new_steps, "", e)),
    };

    let msg = format!(
        "Change #{} undone ({}); this undo is change #{new_id}, itself undoable.",
        c.id, c.summary
    );
    Ok((new_id, msg, uniques))
}
