rebound-mcp -- WINDOWS GUIDE (WITH OR WITHOUT DOCKER)
======================================================

What it is
----------
rebound-mcp (hardened fork of Easy MCP by Anh Phong, MIT License) connects your local folders
to web or desktop AIs (Gemini Web, Claude.ai, ChatGPT, Mistral Le Chat, Cursor, VS Code...)
through the official custom MCP connector, with a live multi-agent Studio and 1-click Undo.

Two ways to run it (you choose in the installer or the built-in 4-step Guide):
1. DIRECT MODE (no Docker required -- works on any PC):
   The AI reads, searches, writes, edits, uses Git, runs allowlisted host tasks, and calls
   external MCPs. Every file change is undoable in 1 click. The local shell stays off by default.
2. SANDBOX MODE (optional -- Docker, Podman, nerdctl, WSL2+bubblewrap, or custom CLI):
   Gives the AI a free Linux shell isolated from your PC and local network (verified on startup).
   Works with Docker Desktop, Rancher Desktop (docker/nerdctl), Podman, lightweight WSL2+bubblewrap
   (no Docker Desktop), or any other Docker-compatible CLI.

What you need
-------------
- Direct mode (no Docker): Windows 10 or 11 (64-bit). That's it!
  - Download rebound-mcp-windows-x64.exe (standalone app, no Node/Docker/Tailscale required), OR
  - Run INSTALLER.cmd (bilingual English/French, lets you skip optional steps or continue at your own risk).
- Sandbox mode (optional): Windows 10 22H2+ or Windows 11 (64-bit), virtualization enabled,
  and one engine of your choice: Docker, Podman, nerdctl (Rancher Desktop), WSL2+bubblewrap, or custom CLI.
- Tunnel (for web AIs):
  - Cloudflare Quick Tunnel: zero account needed, works right away (URL changes on restart).
  - Tailscale Funnel: free account, permanent fixed URL per project (.../my-project/mcp/...).
  - Local only (127.0.0.1): no tunnel needed for Claude Desktop, Cursor, VS Code, or local clients.
No paid subscription is required.

First: if you use Gemini Web, check custom connector eligibility
----------------------------------------------------------------
(Skip this if you use Claude.ai, ChatGPT, Cursor, VS Code, or another MCP client.)
Google only offers "Add custom app" (custom MCP connector) on eligible personal accounts:
1. Account language set to English: https://myaccount.google.com/language -> "English".
2. Gemini activity enabled: https://myactivity.google.com/product/gemini -> "Turn on" if off.
3. Open https://gemini.google.com -> Settings -> Connected apps (or https://gemini.google.com/customize/connectors)
   and check for an "Add custom app" / "Add connector" button.

Install (Choose your path: without an AI, or with an AI agent)
--------------------------------------------------------------
Option A -- Standalone native app without an AI (fastest, 3 minutes):
1. Download rebound-mcp-windows-x64.exe from GitHub Releases and double-click it.
2. On first launch, the built-in 4-step Setup Guide opens automatically:
   - Step 1: Scans your machine (Docker, Podman, nerdctl, WSL2, Tailscale, Cloudflare) & language.
   - Step 2: Pick Direct mode (no Docker), Auto, Lightweight WSL2+bubblewrap, or Docker/Podman/nerdctl/Custom.
   - Step 3: Pick your tunnel (Cloudflare / Tailscale Funnel with 1-click live check / Local) &
     confirmation comfort ("Undoable writes" recommended for sticky Always allow).
   - Step 4: Click "Create Desktop shortcut", pick your first folder, and launch immediately!
   You can replay this guide anytime from the "Guide" button in the top bar (or in Settings).

Option B -- Guided source/package installer (INSTALLER.cmd):
1. Extract this folder anywhere (right-click the .zip -> Extract All).
2. Double-click INSTALLER.cmd.
   If Windows shows "Windows protected your PC": "More info" -> "Run anyway".
3. Choose your language (English / French), your mode (Direct / WSL2+bwrap / Docker / Podman /
   nerdctl / Custom), and your tunnel (Cloudflare / Tailscale / Local).
   - Offers to download the verified native rebound-mcp-windows-x64.exe automatically (SHA-256 checked)
     and pre-configures golden comfort defaults (trustMode: undoable, tray icon on).
   - Detects Docker across PATH, Rancher Desktop, Scoop, Chocolatey, standard folders, and Registry.
   - If any check or optional tool fails, you can stop & resume later OR continue at your own risk.
   - Run "INSTALLER.cmd -Verifier" to inspect your PC read-only without changing anything.

Option C -- Let an AI agent install everything for you (Claude Code, Codex, Gemini CLI, Cursor):
1. Point your agent to LLM-GUIDE.md and ask it to run:
   - `rebound-mcp doctor --json` (diagnoses engines, tunnels, shortcut, OCR, ffmpeg)
   - `rebound-mcp init --engine auto --tunnel cloudflare --trust undoable --tray true --shortcut --add-project "C:\path\to\project" --mark-onboarded --json`
2. The agent configures everything cleanly and only asks you for owner-only actions (Tailscale sign-in,
   pasting the MCP URL into Gemini/Claude).

Accounts and external sites, step by step (optional)
----------------------------------------------------
A. Container engine (only if using Sandbox mode)
   - Docker Desktop: click "Accept", then "Skip" on sign-in (no Docker account needed).
   - Podman: install Podman and run `podman machine init && podman machine start` once.
   - Rancher Desktop: exposes both `docker` and `nerdctl` -- rebound-mcp detects both automatically.
   - WSL2 + bubblewrap: zero Docker Desktop; click "Install WSL2+bwrap" in Settings or the Guide.

B. Tailscale Funnel (only if you want permanent fixed URLs instead of Cloudflare)
   1. Sign in to Tailscale (free "Personal" plan with Google, Microsoft, GitHub, or Apple).
   2. Authorize this PC ("Connect").
   3. Enable "Funnel" (+ HTTPS certificates) when prompted the first time.
   ! The very first time, a brand-new ".ts.net" URL can take up to 10 minutes to propagate.
   ! The MCP link contains a secret key: never share it, paste it only into your AI connector.

C. Connecting your AI client
   1. Start a project in the "Projects" tab (Direct mode or Sandbox).
   2. Wait for the tunnel badge to turn green, then click "Copy MCP link" (or "Integrate" for
      ready-made Claude Desktop / Cursor / VS Code JSON snippets).
      Note: rebound-mcp refuses to copy a broken or inactive link so you never paste a dead URL.
   3. In Gemini / Claude / ChatGPT: add a custom MCP connector, paste the URL, leave Auth = None.

D. Google Drive sync (optional, rclone)
   1. Create a free OAuth Desktop Client ID + Secret on https://console.cloud.google.com
      (enable Google Drive API, set OAuth consent screen to External + Publish app).
   2. Run `rclone config create bac drive scope=drive config_is_local=true` with your ID & secret.
   3. Set `drive.distant` to `bac:bac-a-sable` in Settings -> Automation & Drive.

Using it
--------
- Built-in Guide: click "Guide" in the top bar anytime to re-scan your PC or switch modes.
- Clear Settings: Settings open on "Essential" by default (~12 key options); switch to "All settings"
  or use the search bar to see everything. Irrelevant fields hide automatically based on your engine/tunnel.
- Safety net: every write, edit, patch, move, or delete is reversible via "Undo" in Studio or Session.
- Read-only folders: lend extra folders (@name/path) in Settings -> Security & permissions (secrets filtered).
- Allowlisted host tasks & external MCPs: run safe build/test commands without opening a host shell,
  and proxy local MCP servers (Playwright, Blender, Obsidian, etc.) with live approval.
- Auto-shutdown: in Sandbox mode, 15 minutes of inactivity automatically shuts down the sandbox to free RAM.

Troubleshooting
---------------
- Re-run INSTALLER.cmd -Verifier (or click "Rescan" in Settings -> Sandbox & engines).
- Copy MCP link is disabled: the project is stopped or the tunnel (Funnel/Cloudflare) is down;
  check the tunnel pill in the top bar, click "Repair tunnel", or switch to Cloudflare in Settings.
- No Docker installed: pick Direct mode (no Docker), Podman, nerdctl, or WSL2+bubblewrap in the Guide.
- Sites blocked by DNS filter (Pi-hole, AdGuard): allow tailscale.com / docker.io / github.com.
- Detailed installer log: %LOCALAPPDATA%\BacASable\installation.log

For an AI agent (Claude Code, Codex...): see LLM-GUIDE.md and GUIDE-AGENT-bac-a-sable.md.

Credits & Origin
----------------
- rebound-mcp is a hardened fork of Easy MCP (https://github.com/mrkaylabs/easy-mcp), created by Anh Phong (MIT License).
- Thanks to Anh Phong (mrkaylabs) and the open-source projects Rust, Node.js, Docker, Podman, bubblewrap, Tailscale, Cloudflare, and rclone.
