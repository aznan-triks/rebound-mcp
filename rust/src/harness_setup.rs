//! What the user's setup looks like, read from the disk and the settings. The setup skill adapts to it
//! instead of assuming one AI tool. Names, sizes and counts only: never what a file says.
use std::path::Path;

use crate::config::{current_mcp_servers_for_project, display_path, RulesConfig};
use crate::hooks::{is_ancestor_stop_dir, summarize_discovered_hooks};

/// The skill, written for any AI tool.
pub const SKILL: &str = include_str!("harness_setup.md");

/// AI tool, its folder in the user's home, and what it reads there.
const TOOLS: &[(&str, &str, &[&str])] = &[
    ("Claude Code", ".claude", &["CLAUDE.md", "settings.json", "rules", "skills", "agents", "commands"]),
    ("Gemini CLI / Antigravity", ".gemini", &["GEMINI.md", "settings.json", "config/skills", "config/mcp_config.json"]),
    ("Codex", ".codex", &["AGENTS.md", "config.toml", "skills"]),
    ("Cursor", ".cursor", &["rules", "hooks.json", "mcp.json"]),
    ("Windsurf", ".codeium/windsurf", &["memories/global_rules.md", "mcp_config.json"]),
    ("OpenCode", ".config/opencode", &["AGENTS.md", "opencode.json"]),
    ("DeepSeek Harness", ".dsh", &["AGENTS.md", "skills"]),
    ("Shared by several tools", ".agents", &["AGENTS.md", "skills"]),
];

const PROJECT: &[&str] = &[
    "AGENTS.md", "CLAUDE.md", "CLAUDE.local.md", "GEMINI.md", "NEXT_SESSION.md", ".claude/CLAUDE.md", ".claude/settings.json",
    ".claude/rules", ".claude/skills", ".claude/agents", ".claude/commands", ".gemini/settings.json", ".cursor/rules",
    ".cursorrules", ".windsurfrules", ".github/copilot-instructions.md", ".mcp.json",
];

/// "AGENTS.md (6 KB)", "skills (12)"; `None` when absent or empty.
fn seen(base: &Path, rel: &str) -> Option<String> {
    let path = base.join(rel);
    let meta = std::fs::metadata(&path).ok()?;
    if meta.is_dir() {
        let count = std::fs::read_dir(&path).ok()?.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')).count();
        return (count > 0).then(|| format!("{rel} ({count})"));
    }
    Some(format!("{rel} ({} KB)", meta.len().div_ceil(1024)))
}

fn all_seen(base: &Path, names: &[&str]) -> Vec<String> {
    names.iter().filter_map(|n| seen(base, n)).collect()
}

/// Browser profile for the sites agents open, against the profiles that exist.
fn browser_line(set: Option<&str>, existing: &[String]) -> String {
    match set {
        Some(p) if existing.iter().any(|e| e.eq_ignore_ascii_case(p)) => format!("'{p}', chosen by the user"),
        Some(p) => format!("'{p}', chosen by the user, but no browser has a profile of that name: tell the user"),
        None if existing.len() > 1 => format!("not chosen, and {} profiles exist: ask the user which one, unless their rules name it", existing.len()),
        None => "not chosen (one profile at most: nothing to choose)".into(),
    }
}

/// The end of the skill: what was found for this user. `me`: name of the calling agent.
pub fn detected(project: &Path, home: &Path, rules: &RulesConfig, me: &str) -> String {
    let mut out = vec![format!("## Detected on this machine\n- You: {me}, on the project {}", display_path(project))];
    for (tool, folder, names) in TOOLS {
        let base = home.join(folder);
        if base.is_dir() {
            let has = all_seen(&base, names);
            out.push(format!("- {tool}: ~/{folder} - {}", if has.is_empty() { "nothing read at start".into() } else { has.join(", ") }));
        }
    }
    let parents = project.ancestors().skip(1).take(4).take_while(|d| !is_ancestor_stop_dir(d, Some(home)));
    for dir in parents {
        let has = all_seen(dir, &["AGENTS.md", "CLAUDE.md", "GEMINI.md", ".claude/CLAUDE.md", ".claude/settings.json"]);
        if !has.is_empty() {
            out.push(format!("- Parent folder {}: {}", display_path(dir), has.join(", ")));
        }
    }
    let has = all_seen(project, PROJECT);
    out.push(format!("- Project: {}", if has.is_empty() { "no file for agents yet".into() } else { has.join(", ") }));
    let hooks = summarize_discovered_hooks(project, rules);
    out.push(format!("- Hooks rebound-mcp runs: {}", if hooks.is_empty() { "none" } else { &hooks }));
    out.push(format!("- MCP servers behind rebound-mcp: {}", current_mcp_servers_for_project(project).len()));
    let file = if rules.instructions_file.trim().is_empty() { "none" } else { rules.instructions_file.trim() };
    out.push(format!(
        "- Settings: rules file at connection {file}; forbidden paths {}; read-only files {}; extra instructions {} characters",
        rules.blocked_paths.len(), rules.read_only_files.len(), rules.extra_instructions.trim().chars().count()
    ));
    let profile = crate::web_agent_sessions::agent_profile();
    out.push(format!("- Browser profile for the sites agents open: {}", browser_line(profile.as_deref(), &crate::web_agent_sessions::profile_names())));
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_this_user_has_is_listed() {
        let base = std::env::temp_dir().join(format!("rebound-setup-{}", std::process::id()));
        let (home, project) = (base.join("home"), base.join("work/demo"));
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::create_dir_all(project.join(".claude/skills/map")).unwrap();
        std::fs::write(home.join(".codex/AGENTS.md"), "SECRET RULE").unwrap();
        std::fs::write(project.join("AGENTS.md"), "x".repeat(3000)).unwrap();
        std::fs::write(base.join("work/CLAUDE.md"), "parent").unwrap();
        let rules = RulesConfig { auto_discover_hooks: false, instructions_file: "AGENTS.md".into(), ..Default::default() };
        let text = detected(&project, &home, &rules, "Gemini");
        std::fs::remove_dir_all(&base).unwrap();
        assert!(text.contains("- You: Gemini, on the project ") && text.contains("- Codex: ~/.codex - AGENTS.md (1 KB)"), "{text}");
        assert!(text.contains("- Project: AGENTS.md (3 KB), .claude/skills (1)") && text.contains("rules file at connection AGENTS.md"), "{text}");
        assert!(!text.contains("Claude Code") && !text.contains("Cursor") && !text.contains("SECRET"), "{text}");
    }

    #[test]
    fn the_browser_profile_is_the_one_of_the_user() {
        let some = ["Home".to_string(), "Robots".to_string()];
        assert_eq!(browser_line(Some("robots"), &some), "'robots', chosen by the user");
        assert!(browser_line(Some("Gone"), &some).contains("tell the user"));
        assert!(browser_line(None, &some).contains("2 profiles exist"));
        assert!(browser_line(None, &some[..1]).contains("nothing to choose"));
    }

    #[test]
    fn the_skill_names_no_profile_and_no_tool_as_the_only_one() {
        for tool in ["Claude Code", "Gemini CLI", "Codex", "Cursor", "Web chats"] {
            assert!(SKILL.contains(tool), "{tool}");
        }
        assert!(SKILL.contains("detect_surface") && SKILL.contains("Browser profile for agents' tabs"));
    }
}
