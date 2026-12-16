# rebound-mcp

**Give any web or desktop AI direct access to a local folder — safely, in 30 seconds, with or without Docker.**

Works with **Claude Desktop**, **Antigravity**, **Claude.ai**, **Claude Code**, **ChatGPT**, **Grok**, **Gemini Web**, **Google AI Studio**, **Mistral Le Chat**, **Perplexity**, **Cursor**, **VS Code**, **Codex**, and **Gemini CLI**.  
Bilingual app (English / French, auto-detected). Hardened Rust fork of [mrkaylabs/easy-mcp](https://github.com/mrkaylabs/easy-mcp) (MIT).

<p align="center">
  <img src="medias/showcase-demo.webp" alt="rebound-mcp Live Studio editing app.ts in real time" width="900">
  <br>
  <sub>Real live capture: AI edits a local file over MCP with instant diff highlighting and 1-click Undo (<a href="medias/showcase-demo.gif">GIF</a> · <a href="medias/showcase-demo.webm">WebM</a> · <a href="medias/showcase-demo.mp4">MP4</a>).</sub>
</p>

---

## Install (30 seconds)

- **Windows:** download [`rebound-mcp-windows-x64.exe`](https://github.com/aznan-triks/rebound-mcp/releases/latest) and double-click it (or run `INSTALLER.cmd`).
- **macOS & Linux:**
  ```bash
  curl -fsSL https://raw.githubusercontent.com/aznan-triks/rebound-mcp/main/install.sh | sh
  ```
  *Debian/Ubuntu runtime libs:* `sudo apt-get install -y libwebkit2gtk-4.1-0 libgtk-3-0`

> **Do not run `npx easy-mcp`** — that npm package is upstream `easy-mcp` without rebound-mcp's Studio UI or safety features.

---

## Quick Connect (pick your setup)

| You use… | How to connect in 2 clicks |
| :--- | :--- |
| **Claude Desktop / Antigravity / Cursor / VS Code** | Pick **Local only (`127.0.0.1`)** in the Setup Guide → open **Integrate → MCP Clients** → copy the JSON snippet into `claude_desktop_config.json`, `mcp_config.json` (Antigravity), or `.cursor/mcp.json`. Zero tunnel needed. |
| **Claude.ai / ChatGPT / Gemini Web / Grok / Le Chat** | Pick **Cloudflare** (zero account, instant) or **Tailscale Funnel** (permanent URL) → click **Copy MCP link** → paste it into your AI's MCP connector with **Auth: None**. |
| **Tailscale Funnel (permanent links)** | 1) Install & sign in to [Tailscale](https://tailscale.com/download) · 2) Enable HTTPS + Funnel in [Tailscale DNS](https://login.tailscale.com/admin/dns) · 3) Click **Check Tailscale Funnel** in Step 3 of the Setup Guide. |
| **Google AI Studio & Gemini Web** | Open **Integrate → Google AI Studio & Gemini Web** → click **Attach** (zero extension, automatic multi-file downloads, Auto-Continue). |

---

## Tour (real screenshots)

| Live Studio (Solo & 1-click Undo) | Multi-Project Studio (`Ctrl+M`) |
| :---: | :---: |
| ![Studio Solo](medias/showcase-studio.png) | ![Multi-Project Studio](medias/showcase-multi.png) |

| Clean Integrate Hub (Web AIs, Claude Desktop, Antigravity, CLI) | 4-Step Setup Guide (Direct, Docker, Cloudflare, Tailscale) |
| :---: | :---: |
| ![Integrate Tab](medias/showcase-integrate.png) | ![Setup Guide](medias/showcase-guide.png) |

---

## Why use rebound-mcp

- **Safe by default:** strict folder jail, `.env`/keys blocked automatically, host shell off by default, and **1-click Undo** for every file change.
- **No Docker required:** Direct mode works out of the box on any PC; optional Docker, Podman, `nerdctl`, or lightweight `bubblewrap` sandboxes when you want container isolation.
- **Built for real workflows:** parallel reads (`batch_read`), `tail`-style negative offsets, fast `files_only` search, multimodal files (images, audio, video, PDF), LSP `code_intel`, Git worktrees, and an external MCP hub.
- **Smooth on low-spec PCs:** native Rust single binary, layout-isolated live feeds, and Reduced Motion mode that disables GPU-heavy blurs automatically.

---

<details>
<summary><strong>AI Agent 1-Prompt Setup, CLI, Build from Source, Docs &amp; Tests</strong></summary>

### Install with an AI Agent (1 prompt)

Paste into Claude Code, Codex, Gemini CLI, or Cursor:

> Read `LLM-GUIDE.md` in `aznan-triks/rebound-mcp`. Run `rebound-mcp doctor --json`, then `rebound-mcp init --engine auto --tunnel cloudflare --trust undoable --tray true --shortcut --add-project "<folder>" --mark-onboarded --json`.

### CLI commands

```bash
rebound-mcp                       # Native Studio UI (or: rebound-mcp ui --web / --no-browser --port 9490)
rebound-mcp doctor [--json]       # Check engines, tunnels, shortcut, OCR, ffmpeg
rebound-mcp init --engine auto --tunnel cloudflare --trust undoable --shortcut --add-project /path
rebound-mcp serve /path --cloudflare | --funnel [--path-slug slug] | --no-tunnel
rebound-mcp aistudio [--browser chrome] [--launch] [--auto-approve-prompt]
rebound-mcp sandbox start | stop | rotate-key | check-wsl | setup-wsl | check-bwrap
```

Global flags: `--config-dir <dir>` and `--debug`.

### Build from source (100% Rust, no Node.js required to run)

```bash
# Debian/Ubuntu build deps:
# sudo apt-get install -y pkg-config libssl-dev libgtk-3-dev libwebkit2gtk-4.1-dev libayatana-appindicator3-dev bubblewrap
cd rust && cargo build --release
```

### Tests

```bash
cargo test --manifest-path rust/Cargo.toml
node test-scene.js && node test-aistudio-bridge.js && node test-parcours.js && node test-ui-browser.js
```

Windows PowerShell: `pwsh -File reglages/test-donnees.ps1` · Docker sandbox: `pwsh -File bac-a-sable/tester.ps1`.

### Documentation map

| File | What's inside |
| :--- | :--- |
| [LLM-GUIDE.md](LLM-GUIDE.md) | Full CLI, `config.json` schema, and agent operating rules |
| [llms.txt](llms.txt) | Compact LLM index |
| [LISEZ-MOI.txt](LISEZ-MOI.txt) / [README-WINDOWS.txt](README-WINDOWS.txt) | 1-page Windows quick guides (FR / EN) |
| [GUIDE-AGENT-bac-a-sable.md](GUIDE-AGENT-bac-a-sable.md) | Sandbox testing (Docker / WSL2) and optional Drive sync |
| [extensions/aistudio-bridge/README.md](extensions/aistudio-bridge/README.md) | Google AI Studio & Gemini Web bridge |
| [CHANGELOG.md](CHANGELOG.md) | Full release history |

</details>

---

## Safety & Credits

- **Treat your MCP link like a password:** rotate it anytime via **Rotate key** or `rebound-mcp serve --rotate-token`.
- **Keep host shell off** unless running trusted tests; prefer `run_task` or a sandbox engine.
- **License:** MIT ([LICENSE](LICENSE)) — built on **Easy MCP** (`mrkaylabs/easy-mcp`, Copyright (c) 2026 **Anh Phong**).
