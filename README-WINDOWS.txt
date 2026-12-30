rebound-mcp -- WINDOWS QUICK GUIDE (v3.45.0)
============================================

What rebound-mcp does
---------------------
Connects local folders to any web or desktop AI (Claude, Grok, ChatGPT, Mistral Le Chat,
Perplexity, Gemini Web, Google AI Studio, Cursor, VS Code, Codex...) with a live Studio and 1-click Undo.
- Direct mode (no Docker): works on any Windows 10/11 64-bit PC (read, write, Git,
  images/audio/video/PDF, allowlisted tasks, external MCPs; host shell off by default).
- Sandbox mode (optional): isolated Linux shell blocked from your PC and LAN via Docker,
  Podman, nerdctl (Rancher Desktop), WSL2+bubblewrap, or a custom Docker-compatible CLI.

Start in 3 minutes
------------------
1. Standalone app (fastest): download `rebound-mcp-windows-x64.exe` from GitHub Releases
   and double-click it. The built-in 4-step Setup Guide opens automatically (replayable
   anytime via "Settings -> Guide" or Ctrl+K).
2. OR Guided installer: extract the zip and run `INSTALLER.cmd` (bilingual EN/FR, SHA-256
   verified, custom install/config folder; `INSTALLER.cmd -Verifier` runs read-only checks).
3. OR With an AI agent (Claude Code, Codex, Gemini CLI, Cursor): point it to `LLM-GUIDE.md`
   and have it run `rebound-mcp doctor --json` then `rebound-mcp init ...`.

Connect your AI
---------------
A. Standard MCP connector (Claude.ai, Grok, ChatGPT, Gemini Web, Le Chat, Cursor, VS Code...)
   1. In the "Projects" tab, start your folder and wait for the green tunnel pill:
      - Cloudflare: zero account (new URL on each restart).
      - Tailscale Funnel: free account, permanent URL per project (first DNS setup: up to 10 min).
      - Local (127.0.0.1): for Claude Desktop, Cursor, or VS Code.
   2. Click "Copy MCP link" (verified live) or "Integrate" for ready-made JSON snippets.
   3. Paste the URL into your AI connector with Authentication = None.
   Gemini Web note: eligible personal account (18+, English at myaccount.google.com/language,
   Gemini activity on) required to see "Add custom app" at gemini.google.com/customize/connectors.

B. Google AI Studio (Zero-Extension Direct Mode + Power Suite) & Gemini Web Auto-Continue
   1. Enable remote debugging in Chrome/Edge/Brave (`chrome://inspect/#remote-debugging`).
   2. In rebound-mcp: "Integrate -> Google AI Studio", pick your browser ("Show" focuses the
      window) and click "Attach to selected browser".
   3. On aistudio.google.com: click the Rebound pill, select your projects, and inject tools
      (Native Function Calling, 1-click Context Pack, Studio Media, Run Settings profiles,
      Swarm, Compare, Build/Live). On gemini.google.com: opt-in auto-continue cockpit (OFF by default).
   Alternative: Chrome/Edge MV3 extension in `extensions/aistudio-bridge/` (see its README).

Key settings & safety
---------------------
- Undo safety net: every file change is reversible in 1 click from "Studio" or "Session".
- Smart auto-approval (`rules.autoApproveRequests`): `off` (manual), `safe` (read-only/safe
  tasks), or `session` (remaining session requests while keeping deny rules active).
- Custom config folder: set in the Guide, Settings, or per-process via `--config-dir`.
- Debug mode: toggle `debug.log` (tokens masked as `[REDACTED]`) in Settings.
- Factory Reset: red DANGER card in Settings (3 confirmations; never touches project code).
- Google Drive sync (optional): see `GUIDE-AGENT-bac-a-sable.md` (rclone).
- Secret key: never share your MCP link; rotate it via "Rotate key" if ever exposed.

Troubleshooting
---------------
- Re-run `INSTALLER.cmd -Verifier` or click "Rescan" in Settings -> Sandbox & engines.
- "Copy MCP link" disabled: project stopped or tunnel down (click "Repair tunnel" or switch
  to Cloudflare in Settings).
- DNS filter (Pi-hole, AdGuard): allow `tailscale.com`, `docker.io`, and `github.com`.
- Detailed installer log: `%LOCALAPPDATA%\rebound-mcp\installation.log`

More details: `README.md`, `LLM-GUIDE.md`, and `GUIDE-AGENT-bac-a-sable.md`.
Credits: hardened fork of Easy MCP (mrkaylabs/easy-mcp) by Anh Phong -- MIT License.
