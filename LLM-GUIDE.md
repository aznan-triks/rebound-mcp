# LLM Guide — Installing, Configuring, and Operating `rebound-mcp` (v3.45.0)

Authoritative reference for AI agents (Claude Code, Codex, Gemini CLI, Cursor, or any connected web AI) delegated setup, configuration, verification, or project work through **`rebound-mcp`** (hardened MIT fork of `mrkaylabs/easy-mcp`). Compact index: [llms.txt](llms.txt).

Verify every **Done when** check from real command output, never by assumption.

---

## 1. Non-Negotiable Rules

- **Owner-only actions (ask the owner, never do them yourself):** accept OS/installer/Docker prompts, sign in to Tailscale, enable Tailscale Funnel, authorize Google OAuth for `rclone`, paste the MCP URL into a web AI client, click "Always allow", approve/deny inline access banners (`request_access`, `ext_tool`, `ext_server`), and trigger Factory Reset.
- **Never leak secrets:** never print, log, or commit `~/.easy-mcp/token` (`%USERPROFILE%\.easy-mcp\token` or custom `--config-dir`), full `/mcp/<token>` URLs, server logs containing tokens, or `rclone` client secrets.
- **Keep host shell off by default:** never pass `--enable-shell` or `--dangerously-skip-jail` without explicit owner approval. Prefer typed shell-free `rules.tasks` (`run_task`) or an isolated sandbox.
- **Mandatory sandbox isolation:** if any network probe reports `OPEN` for an internal target (gateway, DNS, host, Tailscale peers), stop immediately and alert the owner.
- **Respect client terms:** never install a VPN to bypass regional connector limits without explicit consent.

---

## 2. Setup Modes

| Goal | Mode | Entry Point |
| :--- | :--- | :--- |
| Web AI **without Docker** (zero account) | Direct (`moteur: "none"`) + Cloudflare | `rebound-mcp` (4-step Guide) or `rebound-mcp serve <dir> --cloudflare` |
| Permanent URLs + multiple projects | Direct or Sandbox + Tailscale Funnel | `rebound-mcp` or `rebound-mcp serve <dir> --funnel --path-slug <slug>` |
| Lightweight Linux sandbox (no Docker) | Linux `bwrap` / Windows `wsl-bwrap` | `rebound-mcp serve <dir> --sandbox-bwrap` or `rebound-mcp sandbox setup-wsl` |
| Full container + firewall guard | Docker / Podman / nerdctl / Custom CLI | `rebound-mcp sandbox start` (set `moteur` in Settings or `sandbox.json`) |
| Google AI Studio (zero API key/proxy) | Direct CDP bridge + Power Suite | `Integrate -> Google AI Studio` or `rebound-mcp aistudio` |
| Local MCP client (Cursor, VS Code, tests) | Local HTTP only | `rebound-mcp serve <dir> --no-tunnel` |

---

## 3. Install & CLI Reference

### Step 1 — Install Binary (or Build From Source)

- **Linux / macOS:** `curl -fsSL https://raw.githubusercontent.com/aznan-triks/rebound-mcp/main/install.sh | sh` (verifies `SHA256SUMS.txt`, supports `INSTALL_DIR`, `CONFIG_DIR`, `VERSION`). Linux runtime libraries (Debian/Ubuntu): `sudo apt-get install -y libwebkit2gtk-4.1-0 libgtk-3-0`.
- **Windows:** download `rebound-mcp-windows-x64.exe` + `SHA256SUMS.txt` from GitHub Releases (or run `INSTALLER.cmd`).
- **Build from source:** `cd rust && cargo build --release` (Debian/Ubuntu deps: `pkg-config libssl-dev libgtk-3-dev libwebkit2gtk-4.1-dev libayatana-appindicator3-dev bubblewrap`).

**Done when:** `rebound-mcp --version` prints `rebound-mcp 3.45.0`.

### Step 2 — Golden One-Shot Setup (`doctor` + `init`)

Inspect engines, tunnels, shortcut, OCR, and projects first:
```bash
rebound-mcp doctor --json
```

Apply an idempotent setup in one command (never prints tokens):
```bash
rebound-mcp init \
  --engine auto \
  --tunnel cloudflare \
  --trust undoable \
  --lang en \
  --tray true \
  --shortcut \
  --add-project "/path/to/project" \
  --read-only-folder "docs=/path/to/shared-notes" \
  --mark-onboarded \
  --json
```

- `--engine`: `auto | none | docker | podman | nerdctl | wsl-bwrap | bwrap | custom` (with `--custom-cli <path>`).
- `--tunnel`: `cloudflare | funnel | none`.
- `--trust`: `standard | undoable` (recommended) `| full`.
- Global flags on any subcommand: `--config-dir <dir>` (process-only override; persistent custom dir also supported via `REBOUND_MCP_HOME`, portable `rebound-home.txt`, or OS `data-dir.txt`), `--debug` (`<data-dir>/debug.log`, 5 MB rotation, token redaction).

**Done when:** `rebound-mcp doctor --json` reflects the chosen `configured.*`, `shortcutExists: true`, and project in `permanentProjects`.

### Step 3 — Key Subcommands

- `rebound-mcp ui [--web | --no-browser] [--port N] [--host 127.0.0.1] [--allowed-hosts ...] [--embed-origins ...] [--cors-origins ...]`
- `rebound-mcp serve <project> [--port 9494] [--funnel | --cloudflare | --no-tunnel] [--path-slug slug] [--read-only] [--worktree-isolation] [--sandbox-bwrap | --sandbox-wsl distro] [--sandbox-net none|shared] [--trust-mode standard|undoable|full] [--rotate-token]`
- `rebound-mcp aistudio [--browser auto|chrome|brave|edge|vivaldi|chromium|port:NNNN] [--cdp-port N] [--launch] [--auto-approve-prompt]`
- `rebound-mcp sandbox start|stop|rotate-key|check-bwrap|check-wsl|setup-wsl`

### Step 4 — Client Attachment & Smoke Test

- **Supported MCP clients:** Claude.ai, Claude Desktop, Claude Code, Grok, ChatGPT, Mistral Le Chat, Perplexity, Gemini Web, Google AI Studio, Gemini CLI, Cursor, VS Code, Codex (Streamable HTTP `2025-11-25`, `HEAD` probes, `POST` SSE, `x-api-key`, legacy `/sse/<token>`).
- **Gemini Web eligibility:** personal Google account, 18+, English language (`myaccount.google.com/language`), Gemini activity enabled (`myactivity.google.com/product/gemini`), and "Add custom app" visible at `gemini.google.com/customize/connectors`.
- **Tailscale Funnel:** owner signs in (`tailscale up`), enables Funnel + HTTPS on first `tailscale funnel --bg 9494`, then cleans up with `tailscale funnel reset`. Use `--path-slug` (or permanent projects in the **Projects** tab) so multiple folders share port 443 cleanly (`https://<host>.ts.net/<slug>/mcp/<token>`). First `.ts.net` propagation can take up to 10 min.
- **Attach:** start the project in **Projects**, wait for the green tunnel badge, click **Copy MCP link** (or **Integrate**), paste with **Authentication = None**, then create and `undo_change` a test file.

**Done when:** the test file is created and cleanly reverted in **Session** (`list_changes`).

---

## 4. Configuration Schema (`~/.easy-mcp/config.json`)

Hot-reloaded without restarting. Any setting, `rules`, `mcpServers`, or `lspServers` entry can be overridden per folder under `"projects"`. Verified against `rust/src/config.rs` and `rust/src/aistudio.rs`:

```json
{
  "trustMode": "undoable",
  "lecture": {
    "docs": "/path/to/shared-notes"
  },
  "aistudio": {
    "browser": "auto",
    "persistent": false,
    "autoApproveCdpPrompt": false
  },
  "rules": {
    "blockedPaths": [".obsidian", "node_modules", "__pycache__"],
    "readOnlyFiles": ["GENERATED.md"],
    "warnOnRead": ["GENERATED.md"],
    "blockedCommands": ["\\brm\\s+-rf\\s+/"],
    "blockUnsafeGit": true,
    "allowSecretFiles": false,
    "allowUnsafeHostGit": false,
    "autoApproveRequests": "off",
    "autoDiscoverSkills": true,
    "skillDirs": [],
    "autoDiscoverMcp": true,
    "mcpConfigFiles": [],
    "ocrExternalImages": true,
    "passExternalImages": false,
    "imageMaxBytes": 8388608,
    "extraInstructions": "Read PROJECT_NOTES.md before acting.",
    "instructionsFile": "~/my-agent-rules.md",
    "preToolHook": "",
    "postToolHook": "",
    "tasks": [
      {
        "name": "test",
        "description": "Run unit tests",
        "program": "cargo",
        "args": ["test", "{{filter}}"],
        "cwd": "",
        "policy": "auto",
        "timeoutSecs": 60,
        "params": {
          "filter": { "type": "string", "required": false, "default": "" }
        }
      }
    ]
  },
  "mcpServers": {
    "example": {
      "enabled": true,
      "command": "npx",
      "args": ["-y", "some-mcp-server"],
      "policy": "ask",
      "allowTools": [],
      "denyTools": [],
      "autoTools": [],
      "timeoutMs": 10000
    }
  },
  "projects": {
    "/path/to/project": {
      "readOnly": false,
      "disableShell": true,
      "trustMode": "undoable"
    }
  }
}
```

Key options:
- **`rules.autoApproveRequests`:** `off` (manual banners), `safe` (auto-approves read-only external tools, safe non-sensitive folders, local MCP server discovery, and declared tasks; holds writes/ad-hoc/read-only overrides), or `session` (auto-approves remaining session requests while still enforcing deny/blocked rules).
- **`rules.imageMaxBytes`:** max size for `read_file` image blocks (default 8 MB); audio/video/PDF cap is `max(4 * imageMaxBytes, 32 MB)`.
- **`rules.tasks`:** executed directly without a shell; typed params: `string` (optional `pattern`), `enum` (`values`), `path` (jailed), `bool`, `number`.
- **`rules.preToolHook` / `postToolHook`:** Claude Code-compatible stdin/stdout JSON hooks (`postToolHook` capped at 4 s, appends lint/typecheck feedback to writes/patches/tasks).
- **`mcpServers`:** stdio or Streamable HTTP servers lazily proxied through `ext_search` / `ext_call`.
- **`aistudio`:** persisted CDP bridge prefs (`browser`, `persistent`, opt-in Windows `autoApproveCdpPrompt`).

**Done when:** `config.json` parses cleanly and contains no secrets in any repo.

---

## 5. Verification Suite (Editing or Auditing `rebound-mcp`)

> **Warning:** tests bind fixed ports (`9494`, `9511`) and start/stop local servers. Ensure no live session is active on the same checkout.

```bash
node test-couches.js && node test-langue.js && node test-durci.js && node test-historique.js && node test-git-lecture.js && node test-multi.js && node test-batch.js && node test-correctifs.js && node test-scene.js && node test-aistudio-bridge.js && node test-compat-agents.js && node test-multisession.js
cargo build --release --manifest-path rust/Cargo.toml && cargo test --release --manifest-path rust/Cargo.toml
node test-rust.js
```

Windows PowerShell suites:
```powershell
pwsh -NoProfile -File superviseur/test-logique.ps1
pwsh -NoProfile -File test-fermeture.ps1
pwsh -NoProfile -File reglages/test-donnees.ps1
pwsh -NoProfile -File interface/test-serveur.ps1
```

**Done when:** every command exits `0` with zero `FAIL` lines.

---

## 6. Operating as a Connected LLM

1. **Session start:** read `AGENTS.md` first if present; call `get_current_project` to locate nested Git repos (pass `repo` to `git_*`); discover lent read-only folders via `list_directory({ "path": "@" })` (`@alias/path`); invoke `/name` skills via `use_skill({ "name": "name" })` (discover with `list_skills`).
2. **Batching & prompts:** always bundle multiple reads into `batch_read` (up to 50 parallel, zero write prompts — never use `batch` for pure reads). Bundle writes via `write_files`, multi-edit `edit_file`, atomic `apply_patch`, or one `batch`.
3. **15 s reply budget & retries:** web clients drop calls past ~20 s. Long commands/tasks detach into background jobs (`job_status`, `interact_job`, `list_jobs`). Always pass a unique `idempotency_key` on write/commit/task/`ext_call` tools, and inspect `get_recent_calls`, `list_changes`, `git_status`, or `list_jobs` after any timeout before retrying.
4. **Multimodal `read_file`:** supports `.png`/`.jpg`/`.gif`/`.webp` (MCP `image`), `.mp3`/`.wav`/`.ogg`/`.m4a`/`.flac` (`audio`), `.mp4`/`.webm`/`.mov` & `.pdf` (binary `resource`).
5. **Harness, LSP, Browser Upload & Multi-Agent Invocation:** use `plan_manage` for persistent plans, `list_tasks`/`run_task` instead of host shell, `code_intel` for persistent LSP diagnostics/definitions/references, `ext_search`/`ext_call` for external MCPs (pass `include_schema: true` only for chosen tools), `browser_upload` (call `action="list_tabs"` first, then pass exact `target_id` / `browser` / `browser_context_id` / `account_prefix` — fails closed on multi-tab ambiguity) to attach project files to open Chromium tabs in the background via CDP without OS file dialogs or focus stealing (supports static `selector` and dynamic `trigger_selector`/`trigger_text`), `web_agent_sessions` (when browser interaction rights are active, i.e. not read-only) to invoke and coordinate other AI agents in parallel Chromium tabs in your exact profile/window with calibrated `effort`, `auto_continue`, `max_turns`, `auto_allow`, and `prompt_preset`, `request_access`/`check_access_request` when blocked, MCP Resources (`rebound://project/overview`, `rebound://session/*`, `rebound://jobs/list`), and `undo_change` to revert mistakes.
6. **Boundaries:** folder jail, case-insensitive `.git/*`, `.gitmodules`, sensitive `.gitattributes`, secret files (`.env`, keys, tokens), `blockUnsafeGit`, no host git hooks on `git_commit`, and SSRF-blocked `fetch_url` (hidden in sandbox mode).

---

## 7. Quick Troubleshooting

| Symptom | Likely Cause | Fix |
| :--- | :--- | :--- |
| `.ts.net` URL unreachable | Initial Funnel DNS propagation or server stopped | Wait up to 10 min on a new tailnet; verify project is running and re-paste URL. |
| 2nd folder disconnects active AI | Funnel collision on port 443 | Use `--path-slug <slug>` or permanent projects in **Projects**. |
| `cloudflared rejected: invalid signature` | Corrupted/unsigned binary on Windows | Delete `%USERPROFILE%\.easy-mcp\bin\cloudflared.exe` and restart. |
| DNS returns `0.0.0.0` for Tailscale | Pi-hole / AdGuard / DNS filter | Ask owner to allow `tailscale.com`. |
| AI Studio bridge finds no browser | Remote debugging not enabled | Enable `chrome://inspect/#remote-debugging` (or `edge://` / `brave://`) or run `rebound-mcp aistudio --launch`. |
| `edit_file` fails (`old_text not found`) | Line drift or whitespace | Use `closest_line_hint` or `apply_patch`. |
| External screenshots unseen by web AI | Client strips MCP image blocks | Keep `rules.ocrExternalImages: true` (saved captures + `[x,y]` OCR); prefer DOM/accessibility snapshots. |
| Suspected token leak | Link exposed outside connector | Stop server, rotate key (`--rotate-token` / **Rotate key**), replace URL in connector. |
| Need a clean wipe | Corrupted state or reset requested | Owner triggers **Settings -> DANGER Factory Reset** (3 confirmations; project code untouched). |
| Windows installer failure | Missing prerequisite or permissions | Run `INSTALLER.cmd -Verifier` and inspect `%LOCALAPPDATA%\rebound-mcp\installation.log`. |

For Windows sandbox isolation testing and `rclone` Google Drive sync, see [GUIDE-AGENT-bac-a-sable.md](GUIDE-AGENT-bac-a-sable.md). For AI Studio Power Suite details, see [extensions/aistudio-bridge/README.md](extensions/aistudio-bridge/README.md).
