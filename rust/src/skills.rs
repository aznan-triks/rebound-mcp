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
description: Audit, bootstrap, or synchronize a project's AI agent harness (AGENTS.md, CLAUDE.md, NEXT_SESSION.md, project skills, .claude/settings.json hooks) AND align rebound-mcp settings with installed machine harnesses (Claude Code, Claude Desktop, Gemini, Codex, Cursor).
---
# Rebound Harness — Intelligent Project & Rebound Config Setup

Configure or synchronize **both** this project's AI agent harness and your `rebound-mcp` integration settings so every AI client connected through `rebound-mcp` (Gemini Web, Claude, ChatGPT, Google AI Studio, Cursor, Codex, etc.) automatically receives consistent instructions, session state, skills, MCP servers, and hooks — with zero redundant hardcoded paths.

## 1. Inspect First (Read-Only)
Before writing anything, gather ground truth in one parallel `batch_read` / read-only pass:
1. Call `get_current_project`, `list_directory`, `list_skills`, and `ext_search` (to see already auto-discovered MCP servers).
2. Check which project harness files already exist: `AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, `NEXT_SESSION.md`, `.claude/settings.json`, `.claude/rappel.md`, `.claude/skills/`, and project manifests (`package.json`, `Cargo.toml`, `pyproject.toml`, `Makefile`, etc.).
3. Classify the project:
   - **Already configured** (`AGENTS.md` + hooks or project skills exist): **never overwrite or destroy** existing user rules, hooks, or work in progress. Load any required project skill via `use_skill`, audit for broken hook paths / stale references / missing pieces, and apply only targeted, non-destructive improvements.
   - **Unconfigured or partial**: scaffold a minimal, high-signal harness tailored to the detected stack and real commands in the repo.

## 2. Project Harness Architecture (Create or Sync Only What Is Missing)
1. **`AGENTS.md`** — Single canonical entry point for all AI agents:
   - Start with `@NEXT_SESSION.md` so `rebound-mcp` auto-expands current session state.
   - State project purpose, tech stack, exact verified build/test/lint commands, architecture boundaries, and key project rules.
2. **`CLAUDE.md`** (and `GEMINI.md` if absent) — Thin pointer (`@AGENTS.md`) so every harness reads one source of truth without drift.
3. **`NEXT_SESSION.md`** — Compact handoff file: current status, active branch/version, immediate next priorities, and known blockers.
4. **Project skill (`.claude/skills/project-rules/SKILL.md` or existing project skill)** — Project-specific pitfalls, non-obvious invariants, and conventions discovered automatically by `list_skills` / `use_skill`.
5. **Harness hooks (`.claude/settings.json`)** — Compatible with both Claude Code and `rebound-mcp` auto-discovery (`PreToolUse`, `PostToolUse`, `UserPromptSubmit`):
   - `UserPromptSubmit`: short, fast reminder of core invariants (e.g., load project skill, verify before claiming done).
   - `PreToolUse` (optional, e.g., `Edit|Write`): lightweight guard protecting sensitive/generated files or requiring the project skill to be loaded first.
   - `PostToolUse` (optional): fast (<3s) non-destructive check (syntax/lint) only if a fast command exists in the repo.
   - Keep hook scripts portable, fast, and strictly free of secrets or hardcoded personal paths.

## 3. Rebound Settings Alignment (*Settings -> AI, MCP & Tools*)
Audit what `rebound-mcp` already auto-discovers natively vs. what should be configured in Rebound's **Settings -> AI, MCP & Tools** (report concrete recommendations to the user; never leak tokens or secrets):
- **Auto-discovered natively (no manual path needed):**
  - Skills from project `.claude/skills/`, `.agents/skills/`, global `~/.claude/skills/`, `~/.claude/plugins/cache/*/*/*/skills/`, Claude Desktop MSIX (`Packages/Claude_*/LocalCache/Roaming/Claude/`), `~/.gemini/config/skills/`, `~/.gemini/config/plugins/*/skills/`, `~/.codex/skills/`, and `@lecture` folders.
  - External MCP configs from `.mcp.json`, `~/.claude.json`, `~/.claude/.claude.json`, `~/.claude/plugins/cache/*/*/*/.mcp.json`, Claude Desktop (classic & MSIX), Cursor, Windsurf, Gemini, Codex, VS Code, Zed, Hermes.
  - Hooks from project & global `.claude/settings.json`, `.claude/settings.local.json`, `.gemini/settings.json`, `.cursor/hooks.json`, `.agents/hooks.json`.
- **Recommended Rebound rules to verify / align:**
  - `blockedPaths`: include `.obsidian`, `__pycache__`, `node_modules`, `.venv` (and any private/generated folders).
  - `readOnlyFiles`: protect generated/tracker files (e.g., `KANBAN.md`, `recu-verif.json`, methodology files like `METHODE.md` if used).
  - `warnOnRead`: add files that agents must read carefully without editing directly (e.g., `KANBAN.md`).
  - `instructionsFile`: prefer relative `AGENTS.md` (resolves per project) over a single hardcoded absolute file unless a shared global file is intentional.
  - `extraInstructions`: add concise cross-project workflow reminders (startup reading order, verification command before commit, `@lecture` folder map).
  - `passExternalImages`: enable for multimodal clients (Claude, ChatGPT, AI Studio); keep off for strict single-text-block clients if needed.
  - `skillDirs` / `mcpConfigFiles`: keep empty for standard Claude/Gemini/Codex paths (already auto-discovered); add only custom kit/methodology folders outside standard locations.

## 4. Safety & Verification
- Never write API keys, tokens, or machine-specific private paths into repository files.
- Preserve existing user edits and conventions; merge rather than replace.
- After writing, verify:
  1. Call `list_skills` to confirm project and global/plugin skills are discovered.
  2. If hooks were added or modified, verify the hook JSON is valid and any referenced script exists and exits cleanly.
- Finish with a concise summary of: (a) what was detected, (b) what was created or updated in the project, and (c) any recommended *Settings -> AI, MCP & Tools* adjustments for `rebound-mcp`.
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
            for line in fm.lines() {
                if let Some(v) = line.strip_prefix("name:") {
                    name = unquote_yaml(v);
                } else if let Some(v) = line.strip_prefix("description:") {
                    desc = unquote_yaml(v);
                }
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

    let plugins_dir = home.join(".gemini").join("config").join("plugins");
    if let Ok(entries) = fs::read_dir(&plugins_dir) {
        let mut pdirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        pdirs.sort();
        for pdir in pdirs {
            let ns = pdir.file_name().and_then(|s| s.to_str()).unwrap_or("");
            let sdir = pdir.join("skills");
            if sdir.is_dir() {
                scan(sdir, &format!("plugin:{ns}"), Some(ns));
            }
        }
    }
    scan(home.join(".codex").join("skills"), "global", None);

    // 5. Claude Code plugins cache (~/.claude/plugins/cache/<marketplace>/<plugin>/<version>/skills)
    for (plugin_name, sdir) in collect_claude_plugin_cache_skill_dirs(&home) {
        scan(sdir, &format!("claude-plugin:{plugin_name}"), Some(&plugin_name));
    }

    // 6. Claude Desktop MSIX packages on Windows (%LOCALAPPDATA%/Packages/Claude_*/LocalCache/Roaming/Claude/...)
    for sdir in collect_claude_desktop_msix_skill_dirs() {
        scan(sdir, "claude-desktop", None);
    }

    append_builtin_skills(&mut seen_keys, &mut out);
    out
}

fn collect_claude_plugin_cache_skill_dirs(home: &Path) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    let cache_root = home.join(".claude").join("plugins").join("cache");
    let Ok(mkts) = fs::read_dir(&cache_root) else {
        return found;
    };
    let mut mkt_dirs: Vec<PathBuf> = mkts.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    mkt_dirs.sort();
    for mkt in mkt_dirs {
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
            if plugin_name.is_empty() {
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

        let found = collect_claude_plugin_cache_skill_dirs(&base);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, "ecc");
        assert!(found[0].1.ends_with(Path::new("2.2.3").join("skills")));

        let _ = fs::remove_dir_all(&base);
    }
}
