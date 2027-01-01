---
name: rebound-harness
description: Set up or check how AI agents start on this project, for the tools this user really has (Claude Code, Gemini, Antigravity, Codex, Cursor, web chats) - instructions, state, skills, hooks, browser profile, rebound-mcp settings. Completes what is missing and keeps the user's rules.
---
# Rebound Harness

Any agent that opens this project, from any tool, starts with the same things: who and where it is, the user's rules, the state of the work, the guards. **Adapt to the setup detected at the end of this page.** The user's rules win over every example below.

## 1. Know who and where you are
Call `get_current_project`, `list_skills` and `web_agent_sessions(action="detect_surface")`, then read `you` in its answer.

Two cases decide where a browser tab opens. Keep them apart:
- **Another agent like you** (same site as your chat) is invoked beside you, in the browser profile you are in.
- **Any other site you open or drive** (another AI site, a tool, a web page) goes to the profile the user set for agents.

Done when you can state your name, your conversation, your project, your tab with its browser and profile (or "I live outside the browser"), and the profile for the sites you open.

## 2. Read what each detected tool loads at start
From the widest to the narrowest: the user's home, the parent folders, the project. A tool that was not detected gets no file.

| Tool | Loaded when a conversation starts |
|---|---|
| Claude Code | `CLAUDE.md` of `~/.claude`, of each parent folder and of the project, `CLAUDE.local.md`, `.claude/rules/*.md`, the memory `~/.claude/projects/<project>/memory/MEMORY.md`, hooks and plugins of `.claude/settings.json` at each level |
| Gemini CLI, Antigravity | `GEMINI.md` of `~/.gemini`, of the parent folders and of the project |
| Codex | `AGENTS.md` of `~/.codex`, then from the repository root down |
| Cursor | `.cursor/rules/`, `AGENTS.md` |
| Web chats and any other client of rebound-mcp | what rebound-mcp sends: the project's instructions, its skills, the answers of its hooks |

A file outside the project may be closed to you: say "not read", and ask the user for the part you need.

Done when each detected tool has its list of files, and each rule you rely on has the file it comes from.

## 3. Complete what is missing
A rule already written at a wider level stays there: writing it again makes two versions. Merge into existing files, line by line.

1. **One source of rules**: `AGENTS.md`. The file of each other detected tool points to it (`CLAUDE.md` containing `@AGENTS.md`, `GEMINI.md` likewise). A file that already holds rules of its own keeps them.
2. **State of the work**: `NEXT_SESSION.md`, short: where things stand, the next step, what blocks.
3. **Skills**: `.claude/skills/<name>/SKILL.md` for the traps and procedures of this project that no other file states.
4. **Hooks** (`.claude/settings.json`), only those no wider level gives: a guard before writing (`PreToolUse`), a check under 3 seconds after (`PostToolUse`), a reminder at start (`SessionStart`).
5. **Browser**: when the user's rules name a profile or an order of AI sites, compare them with "Detected". The profile is a setting of rebound-mcp, personal to this user: it stays out of the project's files.

Done when every detected tool reaches the same rules by its own way in.

## 4. Settings the user changes
You cannot change them: give the user the exact field and value, in *Settings > AI, MCP & Tools*.
- **Browser profile for agents' tabs**: the profile named by the user's rules.
- **Forbidden paths**, **read-only files**: private folders, generated files.
- **Rules file at connection**: relative (`AGENTS.md`), so that it follows each project.
- Skills, hooks and MCP servers in their usual folders are found without a setting; only another folder needs one.

## 5. Prove it
- `list_skills` shows each skill added; each JSON file written is read back; each hook script exists and has run once.
- No key, token or path of this machine in a file tracked by git.
- Report, in the user's language: who and where you are, what each detected tool loads, what you changed, the settings to change, and what was not checked.
