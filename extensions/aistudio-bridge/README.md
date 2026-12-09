# rebound-mcp for Google AI Studio & Gemini Web (v3.25.0)

Connect **Google AI Studio** (`aistudio.google.com`) and **Gemini Web** (`gemini.google.com`) directly to local **rebound-mcp** project folders in **Full Auto** mode — zero API key, zero proxy, zero tunnel required.

---

## 1. Direct Mode — Zero Extension (Recommended)

Built directly into the native `rebound-mcp` binary over loopback Chrome DevTools Protocol (CDP):

1. Enable remote debugging in Chrome, Edge, Brave, or Vivaldi: open `chrome://inspect/#remote-debugging` (or `edge://` / `brave://`) and allow remote debugging.
2. In **rebound-mcp**, start your project folder(s), open **Integrate -> Google AI Studio**, pick your target browser (open windows and profiles are listed with a **Show** button to focus any window), and click **Attach to selected browser**.
   - CLI alternative: `rebound-mcp aistudio [--browser chrome|brave|edge|vivaldi|chromium|port:NNNN] [--launch] [--auto-approve-prompt]`.
   - Enable **Persistent browser bridge** to auto-attach across all AI Studio / Gemini tabs and reconnect automatically; optional Windows **Auto-approve** clicks "Allow" only on the remote-debugging prompt during handshakes.
3. On `aistudio.google.com`, click the **Rebound** pill (bottom-right), pick which active projects to include in the preset, verify the **Update Existing** vs **Create New** preview, and click **Inject / Update instructions**.

---

## 2. Alternative — Chrome / Edge Extension (`extensions/aistudio-bridge/`)

If you prefer a Manifest V3 browser extension instead of CDP:

1. Open `chrome://extensions` (or `edge://extensions`), enable **Developer mode**, click **Load unpacked**, and select `extensions/aistudio-bridge`.
2. In **rebound-mcp**, click **Integrate -> Google AI Studio**, copy the project bundle, paste it in the **Rebound** pill on `aistudio.google.com`, and click **+ Connect project(s)** then **Inject / Update instructions**.

---

## 3. What's Included (Power Suite + Gemini Web)

- **Fast Full-Auto Multi-Tab Loop:** detects fenced ` ```json ` `<rebound_call>` blocks (immune to AI Studio Markdown stripping) and native Gemini Function Calling widgets across multiple concurrent AI Studio & Gemini Web tabs without blocking, uses a cross-world CDP/Extension takeover lock + in-flight `batch` idempotency to prevent duplicate edits, strips ANSI terminal noise, truncates large reads with exact `read_file(offset, limit)` hints inside a 220k budget, surfaces `partial_error` batch failures, guards against runaway loops (auto-clicks Stop), and syncs chat titles + per-tab **Undo** with rebound-mcp Studio.
- **Native Function Calling Sync:** syncs multi-project Gemini Function Calling JSON declarations straight into AI Studio (with copy fallback).
- **Live Context & Token Telemetry:** passive capture of prompt/output/thought tokens and `finishReason`, shown as a live context-pressure gauge (60% / 80% alerts) in both the cockpit and rebound-mcp UI.
- **Repo Context Pack & Branch Tab:** 1-click secret-free `.md` repo snapshot attached to the composer, plus 1-click **Branch Tab** opening a clean handoff tab.
- **Full Multimodal Loop + Studio Media:** `read_file` images, audio, video, and PDFs attach directly to the AI Studio composer; **Studio Media** attaches the latest Studio H.264 recording or capture in 1 click.
- **Run Settings Profiles, Output Length & Isolated Dynamic Thinking:** 1-click **Architect**, **Deep Code**, **Fast Exec**, **Debug / Audit**, and **Multimodal** profiles that auto-open Run Settings & Advanced Settings and control **Model**, **Thinking**, **Temperature**, **Output length** (clamped to the active model maximum, plus a 1-click **Max Output** button), and native tool toggles; isolated Dynamic Thinking adjusts Thinking only (never flipping your web tools) and auto-boosts Output length on `MAX_TOKENS`.
- **Multi-Tab Swarm, Compare, Build/Apps & Live:** launch parallel worker tabs on isolated git worktrees (`.claude/worktrees/rebound-swarm-*`) with an optional **Compare** reviewer tab and **Stop Swarm**, open **Build / Apps** (+ **Sync Build Code -> Local** via `write_files`) or **Live** tabs.
- **Gemini Web Auto-Continuation (`autocontinue.js`):** lightweight opt-in cockpit (**OFF by default per tab**) on `gemini.google.com` that detects active generation, Continue buttons, truncated output, checklists, and transient errors with stagnation/oscillation guards and an instant **STOP** button.
