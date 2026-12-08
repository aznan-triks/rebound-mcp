# rebound-mcp for Google AI Studio (Chrome / Edge Extension)

Direct, zero-proxy Manifest V3 bridge connecting **Google AI Studio** (`aistudio.google.com`) to your local **rebound-mcp** project folders in **Full Auto** mode — using your regular Google AI Studio web session (no API key, no Cloudflare/Tailscale tunnel, no `npx` proxy).

## Features

- **Zero proxy, zero tunnel:** talks directly from the extension service worker to `http://127.0.0.1:<port>/mcp/<token>` (also supports remote Tailscale Funnel / Cloudflare URLs).
- **Full Auto loop by default:** detects `<rebound_call>` blocks after Gemini finishes generating, runs read-only calls in parallel (writes sequentially with automatic `idempotency_key`), sends `<rebound_results>` back, and clicks Run automatically. Includes an instant **STOP** button and optional **Read Auto** / **Manual** modes.
- **Thought-safe & history-safe:** ignores Gemini thinking/thought panels and snapshots pre-existing chat turns on load so old chats never replay tool calls.
- **Native Studio integration:** identifies itself as `AI Studio` in rebound-mcp Studio, syncs the AI Studio chat title via `set_session_title`, and provides a 1-click **Undo last edit** button.
- **Multi-project support:** import all running local projects in one paste from **rebound-mcp -> Integrate -> Google AI Studio**.

## Setup (30 seconds)

1. Open `chrome://extensions` (or `edge://extensions`) and enable **Developer mode**.
2. Click **Load unpacked** and select this folder (`extensions/aistudio-bridge`).
3. In **rebound-mcp**, start your project folder(s), click **Integrate -> MCP Clients -> Google AI Studio (Chrome/Edge)**, and click **Copy**.
4. Open [aistudio.google.com](https://aistudio.google.com/prompts/new_chat), click the **Rebound** pill in the bottom-right corner, paste the bundle, and click **+ Connect project(s)**.
5. Click **Inject / Update instructions** (updates matching System Instructions for the exact config, or creates new ones) and start chatting!
