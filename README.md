# rebound-mcp

Let a web AI (Gemini Web, Claude.ai, ChatGPT, Mistral Le Chat, Perplexity, Cursor, VS Code) work on a folder of your PC through the official custom MCP connector, **with or without Docker**, with security hardening, an undo safety net, multiple sandbox engines (Direct mode, Docker, Podman, nerdctl, bubblewrap, or any Docker-compatible CLI), a built-in 4-step Setup Guide, a live multi-agent Studio, and a native cross-platform Rust binary.

Hardened fork of [mrkaylabs/easy-mcp](https://github.com/mrkaylabs/easy-mcp) (MIT), originally created by **Anh Phong**. The window, Setup Guide, tray icon, settings, and installers are bilingual (French / English, auto-detected from system locale with a 1-click language switch).

## Credits & Origin

- **Upstream origin**: **rebound-mcp** comes directly from **Easy MCP** (`mrkaylabs/easy-mcp`), created and open-sourced under the MIT License by **Anh Phong**. The core concept — connecting a local folder directly to web AI clients via standard MCP connectors and a secure tunnel without wrappers or browser automation — is built on that foundation.
- **Acknowledgments**: Warm thanks to **Anh Phong (`mrkaylabs`)** for creating Easy MCP, as well as to the open-source communities behind Rust (Tokio, Axum, Serde, ignore, sysinfo), Node.js, Docker, Tailscale Funnel, Cloudflare Tunnel, rclone, and Python.
- **License**: MIT — see [LICENSE](LICENSE).

## What rebound-mcp adds

**Security hardening** (`node test-durci.js` checks them)
- The upstream OAuth flow gave full access to anyone holding the URL without the token: it is off by default (`EASY_MCP_OAUTH=1` turns it back on).
- Read-only mode also blocks the shell.
- On Windows an AI could write `.GIT/CONFIG` or a new `.gitmodules` and run a program through a git filter even with the shell off: blocked (case-insensitive, any `.git` segment).
- The local dashboard exposed its admin secret without the token: it now requires the token.
- A malformed URL crashed the server remotely: handled cleanly.
- `fetch_url` SSRF protection completed (blocks private, loopback, link-local, CGNAT, and DNS-rebinding targets).
- `cloudflared` is refused unless signed by Cloudflare, Inc.
- Secret files (`.env`, keys, tokens, passwords) are never lent nor listed.

**Safety net**
- Every write, edit, move, and delete keeps its previous state; `undo_change` restores it (latest change or by number), `list_changes` lists them, and an undo can itself be undone. Both the **Studio** and **Session** tabs have **Undo** buttons per change.

**Built for Web AI limits & comfort**
- Web AI clients enforce strict per-call timeouts (e.g. 20 s on Gemini Web, tight cutoffs on Claude.ai and ChatGPT): every answer leaves before 15 s; longer commands continue as background jobs (`job_status`), and `batch` stops cleanly and lists what was not run.
- `batch` (up to 50 calls in one) and `batch_read` (read-only, in parallel) minimize confirmation prompts.
- `find_files` (`**/*.md`), regex `search_files`, `read_file` by range, multi-edit `edit_file` (all or nothing), `move_path`, `delete_path` (recoverable), and git tools that locate repositories in subfolders.
- External read-only folders (`@name/path`) configurable dynamically in Settings without restarting.
- On connect, the AI receives instructions (read `AGENTS.md`, optional tool registry).

**Works with or without Docker — flexible execution & sandbox engines** (Linux, macOS, Windows)
- **No Docker needed (`moteur: "none"` — Direct mode):** works immediately on any PC. The AI can read, search, write, edit, patch, undo changes in 1 click, use Git, call external MCPs / LSPs, and run allowlisted host tasks (`run_task`). The local shell stays disabled by default.
- **Auto-detect (`moteur: "auto"`):** automatically picks the best available engine on your machine (Docker, Podman, nerdctl, native `bwrap`, or WSL2+`bwrap`), or runs in Direct mode if none is installed.
- **Alternative container engines:** full support for **Docker** (Docker Desktop, OrbStack, Colima, Linux `dockerd`), **Podman** (auto-starts `podman machine` and qualifies short image names), **nerdctl** (Rancher Desktop / Lima / containerd), and **any other Docker-compatible CLI** (`moteur: "custom"` + `binaireConteneur`, e.g. `finch`).
- **Lightweight zero-Docker sandboxes:** native Linux `bubblewrap` (`--sandbox-bwrap` / `moteur: "bwrap"`) and Windows WSL2 + `bubblewrap` (`--sandbox-wsl` / `moteur: "wsl-bwrap"`, with 1-click setup in the UI).
- **Verified MCP links only:** every Copy button and snippet verifies that the project is running and its tunnel (Tailscale Funnel route, Cloudflare URL, or local `127.0.0.1` endpoint) is actually live — broken or stopped links are never copied silently.
- Tray icon, auto-shutdown after 15 min idle, optional Drive sync with `rclone`. Design notes: `GUIDE-AGENT-bac-a-sable.md`.

**rebound-mcp Studio, Guided Setup & Clear Settings** (`rust/src/ui.rs` / `interface/serveur.ps1`)
- **Built-in 4-step Setup Guide:** opens automatically on first launch (and replayable anytime via the **Guide** button in the top bar or Settings): scans your machine's engines & tunnels, lets you pick Direct mode or your sandbox engine, sets up Cloudflare / Tailscale / Local tunnel + confirmation comfort, and launches your first folder.
- **Clarified Settings:** **Essential / All settings** toggle (clean 5-group layout: *Connection & tunnel*, *Security & permissions*, *Sandbox & engines*, *AI rules & integrations*, *Automation & Drive*), live engine diagnostic cards with 1-click switch, and automatic hiding of irrelevant fields for your chosen engine/tunnel.
- Top bar (active project selector, live tunnel status, verified Copy MCP link, Integrate snippets, Guide button) and tabs: **Projects**, **Studio**, **Session**, and **Settings**.
- **Studio**: live file tree (read in blue, written in green, created files slide in, deleted ones are struck out), multi-file editor with diff/code views, change markers in the scrollbar, a live terminal for commands, contextual multi-agent cursor presence, timeline replay, and a **Multi-Project Studio** (`Solo` / `Multi`, `Ctrl+M`) with adaptive grid layouts (`Auto`, `Columns`, `Rows`) to monitor multiple active folders simultaneously.
- **Site preview**: the project's HTML page in an isolated frame, reloaded on every write. Served by a separate local-only server (secret URL, never behind the tunnel, jailed to the folder, no `.git`, no secret files, Host header checked).
- **In-window fullscreen** (`Esc` to leave) and a **Record** button that captures and compresses a video of the Studio.
- **Responsive for every window shape**: adapts cleanly down to `300x260`, vertical/portrait screens (locked split view with zero double-scroll), square windows, and narrow sidebars, with native macOS `Cmd` shortcuts and Linux Wayland/X11/KDE support.
- **100% Modular Widgets & Dashboard Integrations**: embed any single module (`editor`, `terminal`, `tree`, `preview`, `activity`, `changes`, `live-strip`, `projects`, `kpis`, `permissions`, `calls`, `multi`, `doctor`, `studio`) or compose multiple modules (`?modules=kpis,activity,terminal`) via `<iframe ...>`, the `<rebound-widget>` Web Component (`/embed.js`), or JSON/SSE endpoints (`/api/widgets/summary`, `/api/events`) with a dedicated read-only token, fixed-port server CLI (`rebound-mcp ui --no-browser --port 9490`), CORS/CSP/reverse-proxy controls, and templates for Homepage, Caddy, Nginx, Tailscale Serve, systemd, launchd, Waybar, and SwiftBar.
- **Google AI Studio Direct Bridge (Zero-Extension Priority + Chrome/Edge Extension + Gemini CLI)**:
  - **1. Zero-Extension Direct Mode (Recommended):** built right into the native Rust binary (`rebound-mcp aistudio --launch` or **Integrate -> Google AI Studio -> Open AI Studio window** / **Attach to open Chrome/Edge tab** via `chrome://inspect/#remote-debugging`). Auto-discovers all active local projects, injects the live Rebound cockpit over loopback CDP, and runs in **Full Auto** with zero extension, zero proxy, and zero API key (uses your regular Google AI Studio subscription).
  - **2. Alternative Chrome/Edge Extension (`extensions/aistudio-bridge/`):** Manifest V3 zero-proxy extension for permanent in-browser integration with 1-click multi-project bundle import.
  - **3. Gemini CLI (`~/.gemini/settings.json`):** ready-to-paste `httpUrl` snippet for Google-account sign-in (no API key).
- Multiple project folders and multiple concurrent AI sessions (`S1`, `S2`, ...) isolated in parallel.

## Native Rust binary (cross-platform: Linux, macOS, Windows)

`rust/` contains a standalone Rust implementation covering the MCP server, native Studio desktop window (WebKitGTK on Linux Wayland/X11, WKWebView on macOS, WebView2 on Windows, with automatic headless fallback on Linux servers without a display), embedded frontend assets, local preview server, idle supervisor, and Docker / bubblewrap sandbox controller.

**Linux build dependencies (Debian/Ubuntu):**
```bash
sudo apt-get install -y pkg-config libssl-dev libgtk-3-dev libwebkit2gtk-4.1-dev libayatana-appindicator3-dev libxdo-dev bubblewrap
```

**Build from source (Linux / macOS / Windows):**
```bash
cd rust
cargo build --release
```

Run `rebound-mcp` (or `easy-mcp ui`) to open the **rebound-mcp** Studio UI, or `rebound-mcp serve /path/to/project` for headless MCP (`--sandbox-bwrap` on Linux for native bubblewrap isolation).

## Quick start — With or without an AI agent

### Path 1 — Without an AI (3-minute click-through, recommended)

1. **Get the native app** (no Node.js, Rust, or Docker required):
   - **Windows (x64):** download **`rebound-mcp-windows-x64.exe`** (and `SHA256SUMS.txt`) from the [latest GitHub Release](https://github.com/aznan-triks/rebound-mcp/releases/latest) and double-click it — OR run **`INSTALLER.cmd`** (bilingual EN/FR, downloads the native app with SHA-256 verification, detects Docker across PATH/Rancher Desktop/Registry + Podman/nerdctl/WSL2/Tailscale, and lets you continue at your own risk on non-fatal warnings).
   - **Linux (x64 / arm64) & macOS (Apple Silicon / Intel):**
     ```bash
     curl -fsSL https://raw.githubusercontent.com/aznan-triks/rebound-mcp/main/install.sh | sh
     ```
     Verifies `SHA256SUMS.txt`, installs `~/.local/bin/rebound-mcp`, creates a Linux `.desktop` launcher, and prints detected engines.
2. **Follow the built-in 4-step Setup Guide** (opens automatically on first launch, replayable anytime via **Guide**):
   - **Step 1 (Machine):** scans Docker/Podman/nerdctl/WSL2/bubblewrap/Tailscale/Cloudflare + picks your language.
   - **Step 2 (Mode):** choose **Without Docker (Direct mode)**, **Auto**, **Lightweight sandbox**, or **Docker / Podman / nerdctl / Custom CLI**.
   - **Step 3 (Connection):** pick **Cloudflare** (zero account), **Tailscale Funnel** (with 1-click live health check + login/enable link), or **Local only**, and keep **`undoable`** confirmation comfort (sticky *Always allow* in Gemini/Claude while all server guards stay active).
   - **Step 4 (First folder):** click **Create Desktop shortcut**, pick your first project folder, and click **Save & start** — then wait for the green tunnel badge and click **Copy MCP link** (or **Integrate** for Claude Desktop / Cursor / VS Code JSON).

### Path 2 — With an AI agent (1 copy-paste prompt)

Have Claude Code, Codex, Gemini CLI, or Cursor install and reproduce the full "golden setup" (`doctor --json` + idempotent `init`) in minutes. Paste this prompt into your coding agent:

> Read `LLM-GUIDE.md` in `aznan-triks/rebound-mcp`. Run `rebound-mcp doctor --json` (after installing the latest release binary if missing), then configure my machine with `rebound-mcp init --engine <auto|none|docker|podman|nerdctl|wsl-bwrap|bwrap> --tunnel <cloudflare|funnel|none> --trust undoable --tray true --shortcut --add-project "<my-project-path>" --mark-onboarded --json`. Verify every "Done when" check and pause for any owner-only step (Tailscale sign-in/Funnel, pasting the MCP URL into Gemini/Claude).

- **Work inside a connected project:**
  > Follow the connected-LLM rules in `LLM-GUIDE.md`: read `AGENTS.md` first, use `batch_read` for reads, bundle writes with `apply_patch` / `write_files` + `idempotency_key`, and never print tokens.

### CLI one-liners (`doctor` & `init`)

```bash
# Diagnose engines, tunnels, desktop shortcut, OCR, ffmpeg, and next steps
rebound-mcp doctor          # or: rebound-mcp doctor --json

# Reproducible golden setup in one command (idempotent)
rebound-mcp init --engine auto --tunnel cloudflare --trust undoable --tray true --shortcut \
  --add-project "/path/to/project" --read-only-folder "docs=/path/to/notes" --mark-onboarded
```

> Note: do **not** run `npx easy-mcp` — that npm package belongs to the upstream `mrkaylabs/easy-mcp` project (older UI and without rebound-mcp hardening).

### Option 3 — Build from source or use the Node.js fallback

Needs Node.js 18+ (or Rust to build the native Studio binary via `cd rust && cargo build --release`). Clone this repository, then run `node easy-mcp.js /path/to/your/project` (refuses to launch without a folder so the repo is never exposed accidentally). `README-WINDOWS.txt` (English), `LISEZ-MOI.txt` (French), `LLM-GUIDE.md`, and `GUIDE-AGENT-bac-a-sable.md` cover every detail.

## Rules & Hooks (Claude Code / Antigravity compatible)

Add a `"rules"` object to `~/.easy-mcp/config.json` (hot-reloaded without restarting; core options are also exposed in **Settings -> Rules & Skills**) so web AIs obey the same project rules and guards as local agents:

```json
{
  "rules": {
    "blockedPaths": [".obsidian", "node_modules", "__pycache__", "private-folder"],
    "readOnlyFiles": ["GENERATED.md", "LOCKFILE.md"],
    "warnOnRead": ["GENERATED.md"],
    "blockedCommands": ["\\brm\\s+-rf\\s+/"],
    "blockUnsafeGit": true,
    "autoDiscoverSkills": true,
    "extraInstructions": "Read PROJECT_NOTES.md before acting.",
    "instructionsFile": "~/my-agent-rules.md",
    "preToolHook": "python /path/to/pre-tool-guard.py"
  }
}
```

- `blockedPaths`: case-insensitive names, relative paths, or regexes refused across all file tools and commands, and hidden from directory/search listings.
- `readOnlyFiles` / `warnOnRead`: block writes/edits/moves/deletes (and `undo_change`) on generated/protected files, or append a warning note when read.
- `blockedCommands` & `blockUnsafeGit`: block matching shell commands; `blockUnsafeGit` (on by default) blocks `git push -f/--force`, `--no-verify`, and `git add -A/--all`.
- `extraInstructions` / `instructionsFile`: appended to MCP `instructions` on every connection (`instructionsFile` is also configurable in **Settings -> Rules & Skills**).
- `autoDiscoverSkills` / `skillDirs`: `autoDiscoverSkills` (`true` by default, toggleable in **Settings -> Rules & Skills**) discovers user global skills on demand without preloading them into context; `skillDirs` adds extra directories (`<dir>/<name>/SKILL.md`).
- `preToolHook` / `postToolHook`: runs external `PreToolUse` / `PostToolUse` scripts (both configurable in **Settings -> Rules & Skills**), receiving JSON on stdin and returning `permissionDecision` / `additionalContext` on stdout (`postToolHook` appends lint/typecheck feedback directly to write/patch/command outputs within the call budget).
- `tasks`: declared host project tasks (`run_task` / `list_tasks`, zero arbitrary shell) with typed parameter validation (`string`, `enum`, `path`, `bool`, `number`) and automatic background detachment if longer than the call budget.

## Agent Harness & External MCP Gateway

- **Idempotent retries & crash recovery**: pass optional `idempotency_key` on `write_file`, `write_files`, `edit_file`, `apply_patch`, `move_path`, `delete_path`, `git_commit`, `run_task`, and `ext_call`; inspect server-side history with `get_recent_calls`.
- **Atomic multi-file patching & session planning**: `apply_patch` applies unified diffs across multiple files in a single undoable entry; `plan_manage` keeps a structured plan across reconnects; `interact_job` sends stdin/EOF to running background jobs.
- **MCP Resources**: `resources/list` and `resources/read` expose `rebound://project/overview`, `rebound://session/plan`, `rebound://session/recent-calls`, `rebound://session/changes`, and `rebound://jobs/list`.
- **External MCP servers (`mcpServers`)**: add an `"mcpServers"` map in `~/.easy-mcp/config.json` (stdio or Streamable HTTP, with `policy: "auto" | "ask" | "deny"`, `allowTools`, `denyTools`, `autoTools`, `timeoutMs`), or import existing servers auto-discovered across Claude Code, Cursor, VS Code, Windsurf, Gemini, Antigravity, Codex, OpenCode, Zed, Cline, Roo Code, and Hermes. Agents discover and call them progressively through just two tools — `ext_search` and `ext_call` — without bloating `tools/list`.
- **Universal Computer Use & Browser automation (1-click presets + local OCR bridge)**: in **Settings -> External MCP servers**, add cross-platform presets (`cua-driver` for background native desktop apps, `playwright` / `playwright-chrome` for browser & logged-in Chrome via extension, `chrome-devtools` for Chrome 144+ `--autoConnect`, and `windows-mcp` on Windows) in `ask` mode by default. Screenshots returned by external tools are automatically saved to `~/.easy-mcp/captures/` (bounded to the 40 newest) and annotated with clickable `[x,y]` pixel coordinates via local OS OCR (`rules.ocrExternalImages`, Windows WinRT OCR or `tesseract`) so web AIs without native MCP image support can still read and click canvas/GUI surfaces (`rules.passExternalImages` optionally forwards raw base64 image blocks for vision-capable MCP clients).

## Skills & Slash Commands (`/name`)

When a user types `/skill-name`, `rebound-mcp` resolves it automatically on demand without manual paths or preloading:
- Discovery order (project wins on name conflicts): `.claude/skills` and `.agents/skills` in the project folder, `rules.skillDirs`, and (when `autoDiscoverSkills` is enabled, the default) configured read-only folders (`lecture`) plus standard global folders (`~/.claude/skills`, `~/.agents/skills`, `~/.gemini/config/skills`, `~/.gemini/config/plugins/*/skills`, `~/.codex/skills`).
- Read-only MCP tools `list_skills` and `use_skill` (zero confirmation prompts) load `SKILL.md` by slash name (including `plugin:skill`), plus MCP Prompts (`prompts/list`, `prompts/get`) for native slash-command clients.

## Tests

```
node test-couches.js && node test-langue.js && node test-durci.js && node test-historique.js && node test-git-lecture.js && node test-multi.js && node test-batch.js && node test-correctifs.js && node test-scene.js && node test-compat-agents.js && node test-multisession.js
```

Rust end-to-end suite (requires compiled binary): `node test-rust.js`.

Windows only: `pwsh -File superviseur/test-logique.ps1`, `pwsh -File test-fermeture.ps1`, `pwsh -File reglages/test-donnees.ps1`. `test-bac-a-sable.js` needs Docker.

## Safety

- The MCP link is the key: anyone holding it has the same access as the AI. Never paste it anywhere except your connector.
- Keep the shell off unless you run tests; with the shell on, an AI can do anything the machine allows. Prefer sandbox mode.
- Some users report account issues with heavy MCP use on web AI accounts: start on a non-essential account.

## License

MIT — see [LICENSE](LICENSE). Original work Copyright (c) 2026 Anh Phong (`mrkaylabs/easy-mcp`).
