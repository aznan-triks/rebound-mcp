# rebound-mcp

Connect local project folders to web and desktop AIs (**Claude.ai**, **Claude Desktop**, **Claude Code**, **Gemini Web**, **Google AI Studio**, **Gemini CLI**, **ChatGPT**, **Mistral Le Chat**, **Perplexity**, **Cursor**, **VS Code**, **Codex**) over standard MCP connectors — **with or without Docker**.

Hardened, cross-platform Rust fork of [mrkaylabs/easy-mcp](https://github.com/mrkaylabs/easy-mcp) (MIT, originally created by **Anh Phong**). Bilingual UI, Setup Guide, and installers (English / French, auto-detected with 1-click switch).

---

## Quick Start

### Option 1 — Without an AI (3 minutes, recommended)

1. **Install the native app** (no Node.js, Rust, or Docker required):
   - **Windows (x64):** download `rebound-mcp-windows-x64.exe` (+ `SHA256SUMS.txt`) from [Releases](https://github.com/aznan-triks/rebound-mcp/releases/latest) and double-click it, or run `INSTALLER.cmd` (bilingual, SHA-256 verified).
   - **Linux (x64 / arm64) & macOS (arm64 / x64):**
     ```bash
     curl -fsSL https://raw.githubusercontent.com/aznan-triks/rebound-mcp/main/install.sh | sh
     ```
2. **Follow the 4-step Setup Guide** (opens on first launch, replayable via **Guide**):
   - **1. Machine:** detects engines, tunnels, and optional custom config directory.
   - **2. Mode:** Direct mode (no Docker), Auto, lightweight `bubblewrap` / WSL2+`bwrap`, or Docker / Podman / nerdctl / custom CLI.
   - **3. Connection:** Cloudflare Quick Tunnel (zero account), Tailscale Funnel (permanent URLs), or Local only (`127.0.0.1`), plus confirmation comfort (`undoable` recommended).
   - **4. First folder:** create Desktop shortcut, add your project, wait for the green tunnel pill, then click **Copy MCP link** (or **Integrate** for client JSON / Google AI Studio).

### Option 2 — With an AI Agent (1 prompt)

Paste into Claude Code, Codex, Gemini CLI, or Cursor:

> Read `LLM-GUIDE.md` in `aznan-triks/rebound-mcp`. Run `rebound-mcp doctor --json` (installing the latest release if missing), then run `rebound-mcp init --engine auto --tunnel cloudflare --trust undoable --tray true --shortcut --add-project "<project-path>" --mark-onboarded --json`. Verify every "Done when" check and pause for owner-only steps.

> **Do not run `npx easy-mcp`:** that npm package belongs to upstream `mrkaylabs/easy-mcp` without rebound-mcp hardening or Studio UI.

---

## Key Capabilities (v3.22.0)

| Area | What you get |
| :--- | :--- |
| **Zero-Docker or Sandbox** | **Direct mode (`none`)** works on any PC (file tools, Git, 1-click Undo, LSP, external MCPs, shell-free `run_task`, host shell off by default). Optional isolated sandboxes: `auto`, **Docker** (Desktop/OrbStack/Colima/`dockerd`), **Podman**, **nerdctl**, Linux **`bwrap`**, Windows **WSL2+`bwrap`**, or any Docker-compatible CLI (`custom`). |
| **Security & Safety Net** | OAuth off by default (`EASY_MCP_OAUTH=1` to re-enable), strict folder jail, `.git/*` & secret (`.env`, keys, tokens) blocking, Authenticode-verified `cloudflared`, SSRF-hardened `fetch_url`, verified-only MCP link copy, and **1-click Undo** (`undo_change` / `list_changes`) for every write, edit, patch, move, or delete. |
| **Studio UI & Widgets** | Native desktop window (WebView2 / WKWebView / WebKitGTK + headless fallback) with 3 streamlined tabs (**Projects**, **Studio**, **Settings** — with **Session & Live Controls** integrated directly into Studio), Command Palette (`Ctrl+K`), Solo & editable **Multi-Project Studio** (`Ctrl+M`), intra-line diffs, isolated live HTML preview, H.264 video recording, native OS/sound approval alerts, **Essential / All** settings, custom config dir (`--config-dir` / `REBOUND_MCP_HOME`), Debug mode, 3-step **Factory Reset**, and embeddable `<rebound-widget>` / iframe / SSE modules. |
| **Google AI Studio Power Suite & Gemini Web** | Zero-extension direct CDP bridge (`Integrate -> Google AI Studio` or `rebound-mcp aistudio`) with browser/window/profile picker, **Show** button, persistent multi-tab attach, project-filtered System Instruction presets, **Native Function Calling** sync, live token/context gauge (60%/80% alerts), 1-click secret-free **Repo Context Pack** & **Branch Tab**, **Studio Media** attach, **Run Settings** profiles + Dynamic Thinking, multi-tab **Swarm** (git worktrees + **Compare**), **Build/Apps** (+ Sync to local) & **Live** tabs, plus opt-in **Gemini Web Auto-Continuation** (`gemini.google.com`, OFF by default). Optional MV3 extension in `extensions/aistudio-bridge/`. |
| **Multimodal & Web-AI Ergonomics** | `read_file` returns **images** (`.png`/`.jpg`/`.gif`/`.webp`, `rules.imageMaxBytes` = 8 MB), **audio** (`.mp3`/`.wav`/`.ogg`/`.m4a`/`.flac`), **video** (`.mp4`/`.webm`/`.mov`), and **PDF** blocks. Stays under the 15 s reply budget (20 s web client cutoff) with background jobs (`job_status`/`interact_job`), parallel `batch_read` (up to 50 reads), atomic `apply_patch`, and `idempotency_key` retries. |
| **Rules, Hooks & Agent Harness** | Hot-reloaded `~/.easy-mcp/config.json` with per-project overrides: `rules.autoApproveRequests` (`off` / `safe` / `session`), `blockedPaths`, `readOnlyFiles`, `warnOnRead`, `blockedCommands`, `blockUnsafeGit`, `preToolHook`/`postToolHook`, typed shell-free `tasks` (`run_task`), persistent LSP `code_intel`, per-session Git worktrees, `plan_manage`, MCP Resources, on-demand `/skills`, and progressive external MCP hub (`ext_search`/`ext_call`) with 1-click Computer Use / browser presets (`cua-driver`, `playwright`, `chrome-devtools`, `windows-mcp`) + local OS OCR. |

---

## CLI & Build From Source

```bash
rebound-mcp                       # Native Studio UI (or: rebound-mcp ui --web / --no-browser --port 9490)
rebound-mcp doctor [--json]       # Diagnose engines, tunnels, shortcut, OCR, ffmpeg
rebound-mcp init --engine auto --tunnel cloudflare --trust undoable --shortcut --add-project /path
rebound-mcp serve /path --cloudflare | --funnel [--path-slug slug] | --no-tunnel
rebound-mcp aistudio [--browser chrome] [--launch] [--auto-approve-prompt]
rebound-mcp sandbox start | stop | rotate-key | check-wsl | setup-wsl | check-bwrap
```

Global flags: `--config-dir <dir>` (process-only override) and `--debug` (`debug.log` with token redaction).

**Build native Rust binary** (Debian/Ubuntu first: `sudo apt-get install -y pkg-config libssl-dev libgtk-3-dev libwebkit2gtk-4.1-dev libayatana-appindicator3-dev libxdo-dev bubblewrap`):
```bash
cd rust && cargo build --release
```

**Node.js 18+ fallback:** `node easy-mcp.js /path/to/project` (requires an explicit folder path).

---

## Documentation Map

| File | Purpose |
| :--- | :--- |
| [LLM-GUIDE.md](LLM-GUIDE.md) | Complete CLI, `config.json` schema, agent operating rules, verification, and troubleshooting (for AI agents & power users). |
| [llms.txt](llms.txt) | Compact index and operating rules for LLMs. |
| [LISEZ-MOI.txt](LISEZ-MOI.txt) / [README-WINDOWS.txt](README-WINDOWS.txt) | 1-page Windows quick guides (French / English). |
| [GUIDE-AGENT-bac-a-sable.md](GUIDE-AGENT-bac-a-sable.md) | Windows sandbox isolation testing, Docker/WSL2 setup, and optional Google Drive (`rclone`) sync. |
| [extensions/aistudio-bridge/README.md](extensions/aistudio-bridge/README.md) | Google AI Studio Direct CDP bridge, Power Suite, MV3 extension, and Gemini Web Auto-Continuation. |
| [CHANGELOG.md](CHANGELOG.md) | Full release history (plain-words + technical notes). |

---

## Tests

```bash
node test-couches.js && node test-langue.js && node test-durci.js && node test-historique.js && node test-git-lecture.js && node test-multi.js && node test-batch.js && node test-correctifs.js && node test-scene.js && node test-aistudio-bridge.js && node test-compat-agents.js && node test-multisession.js
cargo test --release --manifest-path rust/Cargo.toml && node test-rust.js
```

Windows PowerShell suites: `pwsh -File superviseur/test-logique.ps1`, `pwsh -File test-fermeture.ps1`, `pwsh -File reglages/test-donnees.ps1`, `pwsh -File interface/test-serveur.ps1`. Docker sandbox: `pwsh -File bac-a-sable/tester.ps1`.

---

## Safety & Credits

- **Treat your MCP link as a password:** anyone holding it has the same access as your AI. Rotate it anytime via **Rotate key** or `rebound-mcp serve --rotate-token`.
- **Keep the host shell off** unless running trusted tests; use `run_task` or a sandbox engine instead.
- **Web AI accounts:** heavy custom-MCP usage can trigger account reviews on some providers; start on a non-essential account.
- **License & Origin:** MIT — see [LICENSE](LICENSE). Built on **Easy MCP** (`mrkaylabs/easy-mcp`), Copyright (c) 2026 **Anh Phong**, and the open-source communities behind Rust, Node.js, Docker, Podman, bubblewrap, Tailscale, Cloudflare, and rclone.
