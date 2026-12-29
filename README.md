<div align="center">

<img src="medias/icone/icone-1024.png" alt="" width="96">

# rebound-mcp

**Let Claude, ChatGPT, Gemini or your editor work in a folder on your computer, and watch every change live.**

[![Latest release](https://img.shields.io/github/v/release/aznan-triks/rebound-mcp)](https://github.com/aznan-triks/rebound-mcp/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)
![Windows · macOS · Linux](https://img.shields.io/badge/Windows%20%C2%B7%20macOS%20%C2%B7%20Linux-lightgrey)

[Install](#install) · [Connect your AI](#connect-your-ai) · [Features](#features) · [Safety](#safety) · [Docs](#docs)

<img src="medias/showcase-demo.webp" alt="An AI editing app.ts, shown live as a diff in the Studio" width="900">

</div>

rebound-mcp is a local [MCP](https://modelcontextprotocol.io) server with a desktop app. Point it at a folder, paste one link into your AI, and it can read and edit the files there. It is a single native binary (Rust), in English or French, with no Docker or Node.js required.

## Install

**Windows:** download [`rebound-mcp-windows-x64.exe`](https://github.com/aznan-triks/rebound-mcp/releases/latest/download/rebound-mcp-windows-x64.exe) and run it. The binary is not code-signed, so SmartScreen may warn you; you can check it against [`SHA256SUMS.txt`](https://github.com/aznan-triks/rebound-mcp/releases/latest/download/SHA256SUMS.txt).

**macOS and Linux:**

```bash
curl -fsSL https://raw.githubusercontent.com/aznan-triks/rebound-mcp/main/install.sh | sh
```

On Debian/Ubuntu the app also needs `libwebkit2gtk-4.1-0` and `libgtk-3-0`.

> `npx easy-mcp` installs the upstream project, not rebound-mcp.

## Connect your AI

1. Run `rebound-mcp` and follow the 4-step setup guide.
2. Add your folder and start it.
3. Copy the link from the **Integrate** tab into your AI.

| Your AI | How it connects |
| :--- | :--- |
| Claude.ai, Claude Desktop, ChatGPT, Grok, Le Chat, Perplexity, Gemini web | Add the link as a custom connector, authentication **None**. Needs a tunnel. |
| Claude Code, Cursor, VS Code, Codex, Gemini CLI | Copy the snippet from **Integrate**. Works locally on `127.0.0.1`. |
| Google AI Studio | **Integrate → Google AI Studio & Gemini Web**, a browser bridge with no extension or API key. |

Custom connectors depend on your AI provider's plan and region.

**Tunnels:** Cloudflare needs no account. [Tailscale Funnel](https://tailscale.com/kb/1223/funnel) gives you a permanent address.

## Features

- **Live Studio:** diffs, activity feed and terminal, one project or several side by side.
- **Undo:** revert file changes made by the AI in one click.
- **Files:** parallel reads, fast search, atomic patches, images, audio, video and PDF.
- **Code:** Git status, diff, commit, push and worktrees; LSP diagnostics and references.
- **Long work:** background jobs, declared tasks, persistent plans, skills.
- **Beyond the folder:** proxy other MCP servers, upload files to browser tabs, run other web AIs as helpers, and drive windows with a separate virtual mouse (Windows).

| Studio | Several projects |
| :---: | :---: |
| ![Studio showing a live diff](medias/showcase-studio.png) | ![Two projects side by side](medias/showcase-multi.png) |
| **Integrate** | **Setup guide** |
| ![Connection link and client snippets](medias/showcase-integrate.png) | ![Connection step of the setup guide](medias/showcase-guide.png) |
| **AI Studio and Gemini bridge** | |
| ![Browser bridge settings](medias/showcase-aistudio.png) | |

## Safety

You are giving an AI access to your machine. Know what protects you, and what does not.

- File access is limited to the folders you add. `.env` files and keys are blocked.
- The host shell is **off** by default.
- The default direct mode is **not a sandbox**. For isolation, use Docker, Podman, nerdctl or bubblewrap (WSL2 on Windows).
- Undo covers file edits, not side effects of commands, pushes or external tools.
- Browser and window control reach outside the folder. Review approval requests before accepting them.
- **The MCP link is a password.** Never share it; use **Rotate key** if it leaks.

## Command line

```bash
rebound-mcp                               # open the app
rebound-mcp doctor                        # check engines, tunnels and configuration
rebound-mcp serve /path/to/project --cloudflare
rebound-mcp update                        # check and install new releases
rebound-mcp --help
```

To have a coding agent do the setup, ask it to follow [`LLM-GUIDE.md`](LLM-GUIDE.md).

## Build from source

```bash
cd rust && cargo build --release
```

Linux build dependencies: `pkg-config libssl-dev libgtk-3-dev libwebkit2gtk-4.1-dev libayatana-appindicator3-dev`.

## Docs

- [Changelog](CHANGELOG.md)
- [Agent guide](LLM-GUIDE.md) (CLI and `config.json`)
- [AI Studio and Gemini bridge](extensions/aistudio-bridge/README.md)
- [Sandbox testing](GUIDE-AGENT-bac-a-sable.md) (French)
- Guide rapide Windows : [français](LISEZ-MOI.txt) · [English](README-WINDOWS.txt)

## Credits

A fork of [Easy MCP](https://github.com/mrkaylabs/easy-mcp) by **Anh Phong**, under the [MIT license](LICENSE).
