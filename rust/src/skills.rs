use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

use crate::config::{current_rules_for_project, display_path, expand_env_vars, user_home, RulesConfig};
use crate::security::{is_path_blocked_by_rules, is_secret_rel_path};

#[derive(Debug, Clone)]
pub struct SkillInfo {
    pub name: String,
    pub aliases: Vec<String>,
    pub description: String,
    pub source: String,
    pub dir: PathBuf,
    pub file: PathBuf,
    pub builtin_content: Option<&'static str>,
}

const BUILTIN_REBOUND_HARNESS_MD: &str = r#"---
name: rebound-harness
description: Audit, bootstrap, or synchronize a project's AI agent harness following Claude Code's native conversation startup hierarchy (global ~/.claude, ancestor workspace, project CLAUDE.md/.claude/rules, per-project auto-memory MEMORY.md, SessionStart/UserPromptSubmit/PreToolUse/PostToolUse hooks, plugins, .mcp.json) AND align rebound-mcp settings.
---
# Rebound Harness — Claude-Native Conversation Startup & Rebound Setup

Configure or synchronize **both** this project's AI harness and your `rebound-mcp` settings by mirroring **how Claude Code / Claude Desktop actually initializes a conversation**, rather than only checking files at the repository root.

## 1. Inspect Claude's Real Startup Chain (Read-Only First)
Before writing anything, gather ground truth across **every layer Claude loads when starting a conversation** (in one parallel `batch_read` / read-only pass):
1. Call `get_current_project`, `list_directory`, `list_skills`, and `ext_search`.
2. Trace the full Claude conversation-boot hierarchy (from widest to narrowest scope):
   - **Global / User layer (`~/.claude/`):** `~/.claude/CLAUDE.md`, `~/.claude/settings.json` & `settings.local.json` (hooks, `enabledPlugins`, `claudeMdExcludes`, `permissions`), `~/.claude/rules/*.md`, `~/.claude/skills/`, `~/.claude/commands/`, `~/.claude/agents/`, `~/.claude/plugins/cache/*/*/*/`, and `~/.claude.json` (global + per-project `projects["<cwd>"].mcpServers`).
   - **Ancestor / Workspace layer (`../`, `../../`, …):** parent `CLAUDE.md`, `.claude/CLAUDE.md`, `CLAUDE.local.md`, `AGENTS.md`, and parent `.claude/settings.json` hooks inherited when Claude launches inside a subfolder or monorepo.
   - **Project root & `.claude/` layer:** `CLAUDE.md`, `CLAUDE.local.md`, `.claude/CLAUDE.md`, `.claude/CLAUDE.local.md`, `.claude/rules/*.md`, `.claude/rappel.md`, `.claude/settings.json`, `.claude/settings.local.json`, `.claude/skills/*/SKILL.md`, `.claude/commands/*.md`, `.claude/agents/*.md`, `.mcp.json`, plus cross-agent `AGENTS.md`, `GEMINI.md`, and `NEXT_SESSION.md`.
   - **Claude Per-Project Auto-Memory:** `~/.claude/projects/<encoded-project-path>/memory/MEMORY.md` (and topic files linked from it) that Claude injects automatically at conversation start.
   - **Conversation Lifecycle Hooks:** `SessionStart` (fires at boot/resume/compact), `UserPromptSubmit` (fires on every user turn), `PreToolUse` / `PostToolUse` (tool guards and post-checks), and `Stop`.
3. Classify what is already inherited vs. missing:
   - **Never duplicate** global or ancestor rules into project root files.
   - **Never overwrite or destroy** existing user rules, `CLAUDE.local.md`, Claude auto-memory, hooks, or work in progress. Load any required project skill via `use_skill` first.

## 2. Synchronize Only Missing Pieces Across the Hierarchy
1. **`AGENTS.md` + `CLAUDE.md` (and `GEMINI.md` if absent):**
   - Keep `AGENTS.md` as the single canonical project entry point (starting with `@NEXT_SESSION.md` for live state) and `CLAUDE.md` as a thin `@AGENTS.md` pointer (unless project-specific Claude directives already exist — in that case, preserve and merge).
   - Respect `CLAUDE.local.md` (gitignored personal overrides) and `.claude/rules/*.md` (modular scoped rules, optionally with `paths:` frontmatter) rather than bloating one monolithic file.
2. **`NEXT_SESSION.md` & Claude Auto-Memory alignment:**
   - Keep `NEXT_SESSION.md` compact (current status, branch/version, immediate next priorities, blockers).
   - If `~/.claude/projects/<encoded-path>/memory/MEMORY.md` exists, note what Claude already remembers so project docs stay consistent without leaking private machine paths into git.
3. **Project Skills, Commands & Subagents:**
   - Use `.claude/skills/<name>/SKILL.md` for reusable project pitfalls/workflows (`list_skills` / `use_skill`). Keep `.claude/commands/` and `.claude/agents/` intact if already present.
4. **Lifecycle Hooks (`.claude/settings.json` — only if not already provided by ancestor/global):**
   - `SessionStart`: boot context or environment check on conversation start.
   - `UserPromptSubmit`: short, fast reminder of non-negotiable invariants.
   - `PreToolUse` (`Edit|Write|Bash`): lightweight guard (e.g., require project skill or protect generated files).
   - `PostToolUse`: fast (<3s) non-destructive check only if a quick repo check exists.
   - Keep hook commands portable, fast, and free of hardcoded personal secrets.

## 3. Rebound Settings Alignment (*Settings -> AI, MCP & Tools*)
Verify what `rebound-mcp` already auto-discovers natively (mirrors Claude's own startup) vs. what belongs in Rebound's **Settings -> AI, MCP & Tools**:
- **Auto-discovered natively by `rebound-mcp` (zero manual path needed):**
  - Startup hooks (`SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`) from project, ancestor workspace, and global `.claude/settings*.json`, `.gemini/settings.json`, `.cursor/hooks.json`, `.agents/hooks.json`.
  - Hierarchical instructions & memory: `AGENTS.md`, `CLAUDE.md`, `CLAUDE.local.md`, `.claude/CLAUDE.md`, `.claude/rules/*.md`, ancestor `CLAUDE.md`, `@imports`, `~/.claude/projects/<encoded>/memory/MEMORY.md`, and `~/.claude/CLAUDE.md` (honoring `claudeMdExcludes`).
  - Skills & MCP configs from project `.claude/skills/`, `.agents/skills/`, `~/.claude/skills/`, `~/.claude/plugins/cache/*/*/*/{skills,.mcp.json}`, Claude Desktop (classic & MSIX), `~/.claude.json`, `~/.claude/.claude.json`, `.mcp.json`, Gemini, Codex, Cursor, Windsurf, VS Code, Zed, Hermes.
- **Recommended Rebound rules to verify / align:**
  - `blockedPaths`: `.obsidian`, `__pycache__`, `node_modules`, `.venv`, and private/generated folders.
  - `readOnlyFiles` / `warnOnRead`: protect generated trackers (e.g., `KANBAN.md`, `recu-verif.json`).
  - `instructionsFile`: prefer relative `AGENTS.md` (per-project) over a hardcoded single absolute file.
  - `extraInstructions`: concise cross-project workflow reminders only (don't duplicate `~/.claude/CLAUDE.md`).
  - `skillDirs` / `mcpConfigFiles`: leave empty for standard Claude/Gemini/Codex locations; add only custom folders outside standard paths.

## 4. Safety & Verification
- Never write API keys, tokens, or private machine paths into tracked repository files.
- Merge rather than replace; preserve existing Claude hooks, rules, and local overrides.
- Verify with `list_skills` and validate any modified `.claude/settings.json` JSON + script paths.
- Finish with a concise report: (a) full startup chain detected (global -> ancestor -> project -> memory -> hooks), (b) targeted creations/updates made, and (c) recommended *Settings -> AI, MCP & Tools* adjustments.
"#;

fn append_builtin_skills(seen_keys: &mut HashSet<String>, out: &mut Vec<SkillInfo>) {
    let builtins: [(&str, &[&str], &str); 1] = [(
        "rebound-harness",
        &["rebound-setup", "harness-setup", "harness"],
        BUILTIN_REBOUND_HARNESS_MD,
    )];
    for (fallback_name, extra_aliases, raw) in builtins {
        let (name, description) = parse_skill_frontmatter(raw, fallback_name);
        let key = name.to_ascii_lowercase();
        if !seen_keys.insert(key) {
            continue;
        }
        let aliases = extra_aliases.iter().map(|s| (*s).to_string()).collect();
        out.push(SkillInfo {
            name,
            aliases,
            description,
            source: "builtin".to_string(),
            dir: PathBuf::from("builtin://rebound-mcp"),
            file: PathBuf::from("builtin://rebound-mcp/SKILL.md"),
            builtin_content: Some(raw),
        });
    }
}

pub fn parse_skill_frontmatter(raw: &str, fallback_name: &str) -> (String, String) {
    let mut name = String::new();
    let mut desc = String::new();
    let norm = raw.replace("\r\n", "\n");
    let mut body = norm.as_str();

    if let Some(rest) = norm.strip_prefix("---\n") {
        if let Some(end) = rest.find("\n---") {
            let fm = &rest[..end];
            body = &rest[end + 4..];
            let fm_lines: Vec<&str> = fm.lines().collect();
            let mut i = 0;
            while i < fm_lines.len() {
                let line = fm_lines[i];
                if let Some(v) = line.strip_prefix("name:") {
                    name = unquote_yaml(v);
                } else if let Some(v) = line.strip_prefix("description:") {
                    let trimmed = v.trim();
                    let is_block = matches!(trimmed, ">" | ">-" | ">+" | "|" | "|-" | "|+");
                    let mut parts: Vec<String> = Vec::new();
                    if !is_block && !trimmed.is_empty() {
                        parts.push(trimmed.to_string());
                    }
                    let mut j = i + 1;
                    while j < fm_lines.len() {
                        let next = fm_lines[j];
                        if next.starts_with(' ') || next.starts_with('\t') {
                            let t = next.trim();
                            if !t.is_empty() {
                                parts.push(t.to_string());
                            }
                            j += 1;
                        } else if next.trim().is_empty() && is_block {
                            j += 1;
                        } else {
                            break;
                        }
                    }
                    desc = unquote_yaml(&parts.join(" "));
                    i = j;
                    continue;
                }
                i += 1;
            }
        }
    }
    if name.is_empty() {
        name = fallback_name.to_string();
    }
    if desc.is_empty() {
        for line in body.lines() {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') || t.starts_with("<!--") {
                continue;
            }
            desc = t.chars().take(180).collect();
            break;
        }
    }
    (name, desc)
}

fn load_gemini_disabled_plugins(home: &Path) -> HashSet<String> {
    let mut disabled = HashSet::new();
    let cfg_path = home.join(".gemini").join("config").join("config.json");
    let Ok(raw) = fs::read_to_string(cfg_path) else {
        return disabled;
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return disabled;
    };
    if let Some(plugins) = val.get("plugins").and_then(|v| v.as_object()) {
        for (k, v) in plugins {
            if v.get("enabled").and_then(|b| b.as_bool()) == Some(false) {
                disabled.insert(k.to_ascii_lowercase());
            }
        }
    }
    disabled
}

fn unquote_yaml(raw: &str) -> String {
    let t = raw.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        return t[1..t.len() - 1].trim().to_string();
    }
    t.to_string()
}

fn collect_from_dir(
    dir: &Path,
    source: &str,
    namespace: Option<&str>,
    rules: &RulesConfig,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<SkillInfo>,
) {
    if !dir.is_dir() {
        return;
    }
    let dir_str = display_path(dir);
    if is_path_blocked_by_rules(rules, &dir_str, dir) {
        return;
    }

    // Direct skill folder (dir/SKILL.md)
    let direct_file = dir.join("SKILL.md");
    if direct_file.is_file() {
        if let Some(fname) = dir.file_name().and_then(|s| s.to_str()) {
            add_skill_file(dir, &direct_file, fname, source, namespace, rules, seen_keys, out);
        }
    }

    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut subdirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    subdirs.sort();

    for sub in subdirs {
        let Some(folder_name) = sub.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if folder_name.starts_with('.') || is_secret_rel_path(folder_name) {
            continue;
        }
        let skill_file = sub.join("SKILL.md");
        if skill_file.is_file() {
            add_skill_file(
                &sub,
                &skill_file,
                folder_name,
                source,
                namespace,
                rules,
                seen_keys,
                out,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn add_skill_file(
    skill_dir: &Path,
    skill_file: &Path,
    fallback_name: &str,
    source: &str,
    namespace: Option<&str>,
    rules: &RulesConfig,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<SkillInfo>,
) {
    let fstr = display_path(skill_file);
    if is_path_blocked_by_rules(rules, fallback_name, skill_dir) || is_path_blocked_by_rules(rules, &fstr, skill_file) {
        return;
    }
    let Ok(raw) = fs::read_to_string(skill_file) else {
        return;
    };
    let (name, description) = parse_skill_frontmatter(&raw, fallback_name);
    let key = name.to_ascii_lowercase();
    let mut aliases = Vec::new();
    if let Some(ns) = namespace {
        if !ns.is_empty() {
            aliases.push(format!("{ns}:{name}"));
        }
    }
    if fallback_name.to_ascii_lowercase() != key {
        aliases.push(fallback_name.to_string());
    }
    if !seen_keys.insert(key) {
        // Still allow explicit plugin:name access if shadowed
        if let Some(ns) = namespace {
            let namespaced = format!("{ns}:{name}");
            let ns_key = namespaced.to_ascii_lowercase();
            if seen_keys.insert(ns_key) {
                out.push(SkillInfo {
                    name: namespaced,
                    aliases,
                    description,
                    source: source.to_string(),
                    dir: skill_dir.to_path_buf(),
                    file: skill_file.to_path_buf(),
                    builtin_content: None,
                });
            }
        }
        return;
    }
    out.push(SkillInfo {
        name,
        aliases,
        description,
        source: source.to_string(),
        dir: skill_dir.to_path_buf(),
        file: skill_file.to_path_buf(),
        builtin_content: None,
    });
}

pub fn discover_skills(
    project_root: &Path,
    read_only_folders: &HashMap<String, PathBuf>,
) -> Vec<SkillInfo> {
    let rules = current_rules_for_project(project_root);
    let mut out = Vec::new();
    let mut seen_keys = HashSet::new();
    let mut seen_dirs = HashSet::new();

    let mut scan = |dir: PathBuf, source: &str, ns: Option<&str>| {
        let canon = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        if !seen_dirs.insert(canon) {
            return;
        }
        collect_from_dir(&dir, source, ns, &rules, &mut seen_keys, &mut out);
    };

    // 1. Project skills (highest priority)
    scan(project_root.join(".claude").join("skills"), "project", None);
    scan(project_root.join(".agents").join("skills"), "project", None);

    // 2. User-configured skill directories in rules.skillDirs
    for raw_dir in &rules.skill_dirs {
        let expanded = expand_env_vars(raw_dir);
        scan(PathBuf::from(expanded), "config", None);
    }

    if !rules.auto_discover_skills {
        append_builtin_skills(&mut seen_keys, &mut out);
        return out;
    }

    // 3. Read-only lent folders (e.g. @competences)
    let mut lent_names: Vec<&String> = read_only_folders.keys().collect();
    lent_names.sort();
    for name in lent_names {
        if let Some(dir) = read_only_folders.get(name) {
            scan(dir.clone(), &format!("@{name}"), None);
        }
    }

    // 4. Standard global skill directories
    let home = user_home();
    scan(home.join(".claude").join("skills"), "global", None);
    scan(home.join(".agents").join("skills"), "global", None);
    scan(home.join(".gemini").join("config").join("skills"), "global", None);

    let gemini_disabled = load_gemini_disabled_plugins(&home);
    let plugins_dir = home.join(".gemini").join("config").join("plugins");
    if let Ok(entries) = fs::read_dir(&plugins_dir) {
        let mut pdirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        pdirs.sort();
        for pdir in pdirs {
            let ns = pdir.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if gemini_disabled.contains(&ns.to_ascii_lowercase()) {
                continue;
            }
            let sdir = pdir.join("skills");
            if sdir.is_dir() {
                scan(sdir, &format!("plugin:{ns}"), Some(ns));
            }
        }
    }
    scan(home.join(".codex").join("skills"), "global", None);

    // 5. Claude Code plugins cache (~/.claude/plugins/cache/<marketplace>/<plugin>/<version>/skills)
    for (plugin_name, sdir) in collect_claude_plugin_cache_skill_dirs(&home, Some(project_root)) {
        scan(sdir, &format!("claude-plugin:{plugin_name}"), Some(&plugin_name));
    }

    // 6. Claude Desktop MSIX packages on Windows (%LOCALAPPDATA%/Packages/Claude_*/LocalCache/Roaming/Claude/...)
    for sdir in collect_claude_desktop_msix_skill_dirs() {
        scan(sdir, "claude-desktop", None);
    }

    append_builtin_skills(&mut seen_keys, &mut out);
    out
}

fn collect_claude_plugin_cache_skill_dirs(
    home: &Path,
    project_root: Option<&Path>,
) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    let cache_root = home.join(".claude").join("plugins").join("cache");
    let Ok(mkts) = fs::read_dir(&cache_root) else {
        return found;
    };
    let enabled_plugins = crate::hooks::load_claude_enabled_plugins(home, project_root);
    let mut mkt_dirs: Vec<PathBuf> = mkts.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    mkt_dirs.sort();
    for mkt in mkt_dirs {
        let mkt_name = mkt.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if mkt_name.is_empty()
            || mkt_name.starts_with('.')
            || mkt_name.to_ascii_lowercase().starts_with("temp_git_")
        {
            continue;
        }
        let Ok(plugins) = fs::read_dir(&mkt) else {
            continue;
        };
        let mut plug_dirs: Vec<PathBuf> = plugins.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        plug_dirs.sort();
        for pdir in plug_dirs {
            let plugin_name = pdir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            if crate::hooks::is_claude_plugin_cache_entry_disabled(
                mkt_name,
                &plugin_name,
                &enabled_plugins,
            ) {
                continue;
            }
            // Direct skills/ or versioned <ver>/skills/ (pick highest-sorted version dir containing skills/)
            let direct = pdir.join("skills");
            if direct.is_dir() {
                found.push((plugin_name.clone(), direct));
                continue;
            }
            let Ok(vers) = fs::read_dir(&pdir) else {
                continue;
            };
            let mut ver_dirs: Vec<PathBuf> = vers
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir() && p.join("skills").is_dir())
                .collect();
            ver_dirs.sort();
            if let Some(latest) = ver_dirs.pop() {
                found.push((plugin_name, latest.join("skills")));
            }
        }
    }
    found
}

fn collect_claude_desktop_msix_skill_dirs() -> Vec<PathBuf> {
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut out = Vec::new();
    #[cfg(target_os = "windows")]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            let pkgs = local.join("Packages");
            if let Ok(rd) = fs::read_dir(&pkgs) {
                let mut dirs: Vec<PathBuf> = rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.is_dir()
                            && p.file_name()
                                .and_then(|s| s.to_str())
                                .map(|n| n.starts_with("Claude_"))
                                .unwrap_or(false)
                    })
                    .collect();
                dirs.sort();
                for pkg in dirs {
                    let base = pkg.join("LocalCache").join("Roaming").join("Claude");
                    let direct = base.join("skills");
                    if direct.is_dir() {
                        out.push(direct);
                    }
                    let sessions = base.join("local-agent-mode-sessions").join("skills-plugin");
                    if let Ok(rd1) = fs::read_dir(&sessions) {
                        let mut s1: Vec<PathBuf> = rd1.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
                        s1.sort();
                        for d1 in s1 {
                            let sk1 = d1.join("skills");
                            if sk1.is_dir() {
                                out.push(sk1);
                            }
                            if let Ok(rd2) = fs::read_dir(&d1) {
                                let mut s2: Vec<PathBuf> = rd2.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
                                s2.sort();
                                for d2 in s2 {
                                    let sk2 = d2.join("skills");
                                    if sk2.is_dir() {
                                        out.push(sk2);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

pub fn resolve_skill<'a>(skills: &'a [SkillInfo], query: &str) -> Result<&'a SkillInfo> {
    let q = query.trim().trim_start_matches('/').trim();
    if q.is_empty() {
        bail!("Skill name is required (call list_skills to see available skills)");
    }
    let ql = q.to_ascii_lowercase();

    // Exact match on primary name or alias
    if let Some(s) = skills
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(&ql) || s.aliases.iter().any(|a| a.eq_ignore_ascii_case(&ql)))
    {
        return Ok(s);
    }

    // Namespace fallback: "plugin:skill" -> "skill", or "skill" -> "plugin:skill"
    if let Some((_, short)) = ql.split_once(':') {
        if let Some(s) = skills.iter().find(|s| s.name.eq_ignore_ascii_case(short)) {
            return Ok(s);
        }
    } else if let Some(s) = skills
        .iter()
        .find(|s| s.name.to_ascii_lowercase().ends_with(&format!(":{ql}")))
    {
        return Ok(s);
    }

    let suggestions: Vec<String> = skills
        .iter()
        .filter(|s| {
            let nl = s.name.to_ascii_lowercase();
            nl.contains(&ql) || ql.contains(&nl)
        })
        .take(5)
        .map(|s| format!("/{}", s.name))
        .collect();
    if suggestions.is_empty() {
        bail!("Unknown skill '/{q}'. Call list_skills to see available skills.");
    }
    bail!(
        "Unknown skill '/{q}'. Similar skills: {}. Call list_skills for the full list.",
        suggestions.join(", ")
    );
}

pub fn load_skill_text(skill: &SkillInfo, args: &str) -> Result<String> {
    if let Some(builtin) = skill.builtin_content {
        let mut out = format!("Skill: /{} ({})\nPath: builtin://rebound-mcp/{}", skill.name, skill.source, skill.name);
        let trimmed_args = args.trim();
        if !trimmed_args.is_empty() {
            out.push_str(&format!("\nArguments: {trimmed_args}"));
        }
        out.push_str("\n\n");
        out.push_str(builtin);
        return Ok(out);
    }
    let content = fs::read_to_string(&skill.file)
        .with_context(|| format!("Failed to read skill {}", skill.name))?;
    let mut extras = Vec::new();
    for sub in ["scripts", "references", "examples", "resources"] {
        let p = skill.dir.join(sub);
        if let Ok(rd) = fs::read_dir(&p) {
            for ent in rd.flatten() {
                if let Some(n) = ent.file_name().to_str() {
                    if !is_secret_rel_path(n) {
                        extras.push(format!("{sub}/{n}"));
                    }
                }
            }
        }
    }
    extras.sort();
    extras.truncate(30);

    let mut out = format!("Skill: /{} ({})\nPath: {}", skill.name, skill.source, display_path(&skill.dir).replace('\\', "/"));
    if !extras.is_empty() {
        out.push_str(&format!("\nFiles: {}", extras.join(", ")));
    }
    let trimmed_args = args.trim();
    if !trimmed_args.is_empty() {
        out.push_str(&format!("\nArguments: {trimmed_args}"));
    }
    out.push_str("\n\n");
    out.push_str(&content);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontmatter_and_resolution() {
        let md = "---\nname: my-skill\ndescription: \"Do something cool\"\n---\n\n# Body\nHello";
        let (n, d) = parse_skill_frontmatter(md, "fallback");
        assert_eq!(n, "my-skill");
        assert_eq!(d, "Do something cool");

        let skills = vec![
            SkillInfo {
                name: "my-skill".into(),
                aliases: vec![],
                description: d,
                source: "project".into(),
                dir: PathBuf::from("."),
                file: PathBuf::from("SKILL.md"),
                builtin_content: None,
            },
            SkillInfo {
                name: "code-review".into(),
                aliases: vec!["supermatt:code-review".into()],
                description: "Review".into(),
                source: "plugin:supermatt".into(),
                dir: PathBuf::from("."),
                file: PathBuf::from("SKILL.md"),
                builtin_content: None,
            },
        ];

        assert_eq!(resolve_skill(&skills, "/my-skill").unwrap().name, "my-skill");
        assert_eq!(resolve_skill(&skills, "MY-SKILL").unwrap().name, "my-skill");
        assert_eq!(resolve_skill(&skills, "/supermatt:code-review").unwrap().name, "code-review");
        assert!(resolve_skill(&skills, "/missing-skill").is_err());

        // Multiline YAML block scalars (>, >-, |) must not leak as literal descriptions
        let multi = "---\nname: folded\ndescription: >-\n  First line of description\n  second line here.\n---\nBody";
        let (mn, md2) = parse_skill_frontmatter(multi, "fallback");
        assert_eq!(mn, "folded");
        assert_eq!(md2, "First line of description second line here.");

        let pipe = "---\nname: literal\ndescription: |\n  Alpha beta.\n  Gamma.\n---\nBody";
        let (_, md3) = parse_skill_frontmatter(pipe, "fallback");
        assert_eq!(md3, "Alpha beta. Gamma.");
    }

    #[test]
    fn gemini_disabled_plugins_parsed_from_config() {
        let base = std::env::temp_dir().join(format!("rebound-gem-cfg-{}", crate::config::random_hex(6)));
        fs::create_dir_all(base.join(".gemini/config")).unwrap();
        fs::write(
            base.join(".gemini/config/config.json"),
            r#"{"plugins":{"vercel-plugin":{"enabled":false},"supermatt":{"enabled":true}}}"#,
        )
        .unwrap();
        let disabled = load_gemini_disabled_plugins(&base);
        assert!(disabled.contains("vercel-plugin"));
        assert!(!disabled.contains("supermatt"));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn builtin_rebound_harness_is_registered_and_loadable() {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        append_builtin_skills(&mut seen, &mut out);
        let s = resolve_skill(&out, "/rebound-harness").unwrap();
        assert_eq!(s.source, "builtin");
        assert_eq!(resolve_skill(&out, "rebound-setup").unwrap().name, "rebound-harness");
        let txt = load_skill_text(s, "audit").unwrap();
        assert!(txt.contains("Skill: /rebound-harness (builtin)"));
        assert!(txt.contains("Arguments: audit"));
        assert!(txt.contains("AGENTS.md"));
        assert!(txt.contains(".claude/settings.json"));
        assert!(txt.contains("Settings -> AI, MCP & Tools"));
    }

    #[test]
    fn claude_plugin_cache_picks_latest_version_skills_dir() {
        let base = std::env::temp_dir().join(format!("rebound-skill-cache-{}", crate::config::random_hex(6)));
        let v1 = base.join(".claude/plugins/cache/ecc/ecc/2.1.0/skills/old-skill");
        let v2 = base.join(".claude/plugins/cache/ecc/ecc/2.2.3/skills/new-skill");
        fs::create_dir_all(&v1).unwrap();
        fs::create_dir_all(&v2).unwrap();
        fs::write(v1.join("SKILL.md"), "---\nname: old-skill\n---\nold").unwrap();
        fs::write(v2.join("SKILL.md"), "---\nname: new-skill\n---\nnew").unwrap();

        let found = collect_claude_plugin_cache_skill_dirs(&base, None);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, "ecc");
        assert!(found[0].1.ends_with(Path::new("2.2.3").join("skills")));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn claude_plugin_cache_respects_enabled_plugins_and_skips_temp_dirs() {
        let base = std::env::temp_dir().join(format!("rebound-skill-filter-{}", crate::config::random_hex(6)));
        let proj = base.join("proj");
        fs::create_dir_all(base.join(".claude")).unwrap();
        fs::create_dir_all(proj.join(".claude")).unwrap();
        fs::write(
            base.join(".claude/settings.json"),
            r#"{"enabledPlugins":{"disabled-plug@mkt":false,"re-enabled@mkt":false,"active-plug@mkt":true}}"#,
        )
        .unwrap();
        fs::write(
            proj.join(".claude/settings.json"),
            r#"{"enabledPlugins":{"re-enabled@mkt":true}}"#,
        )
        .unwrap();

        for rel in [
            ".claude/plugins/cache/mkt/disabled-plug/1.0.0/skills/a",
            ".claude/plugins/cache/mkt/re-enabled/1.0.0/skills/b",
            ".claude/plugins/cache/mkt/active-plug/1.0.0/skills/c",
            ".claude/plugins/cache/temp_git_12345/.agents/skills/d",
            ".claude/plugins/cache/mkt/.hidden/skills/e",
        ] {
            let d = base.join(rel);
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("SKILL.md"), "---\nname: x\n---\nx").unwrap();
        }

        let names_global: Vec<String> = collect_claude_plugin_cache_skill_dirs(&base, None)
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(names_global, vec!["active-plug".to_string()]);

        let names_proj: Vec<String> = collect_claude_plugin_cache_skill_dirs(&base, Some(&proj))
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(
            names_proj,
            vec!["active-plug".to_string(), "re-enabled".to_string()]
        );

        let _ = fs::remove_dir_all(&base);
    }
}
