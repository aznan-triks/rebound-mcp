# rebound-mcp for Google AI Studio & Gemini Web (v3.35.1)

Connect **Google AI Studio** (`aistudio.google.com`) and **Gemini Web** (`gemini.google.com`) directly to local **rebound-mcp** project folders in **Full Auto** mode — zero API key, zero proxy, zero tunnel required.

---

## 1. Direct Mode — Zero Extension (Recommended)

Built directly into the native `rebound-mcp` binary over loopback Chrome DevTools Protocol (CDP):

1. Enable remote debugging in Chrome, Edge, Brave, or Vivaldi: open `chrome://inspect/#remote-debugging` (or `edge://` / `brave://`) and allow remote debugging — or click **Launch dedicated window** (`aistudio-launch`) for a zero-popup isolated browser profile.
2. In **rebound-mcp**, start your project folder(s), open **Integrate -> Google AI Studio**, pick your target browser, adjust your **Power Suite presets** (turn cap including **Unlimited**, reply delay, result budget, virtual cursor, auto-start Handoff/Swarm), and click **Attach to selected browser**.
   - CLI alternative: `rebound-mcp aistudio [--browser chrome|brave|edge|vivaldi|chromium|port:NNNN] [--launch] [--auto-approve-prompt]`.
   - Enable **Persistent browser bridge** to auto-attach across all AI Studio / Gemini tabs and reconnect automatically; optional Windows **Auto-approve** clicks "Allow" only on the remote-debugging prompt during handshakes.
3. On `aistudio.google.com`, click the **Rebound** pill (bottom-right), pick which active projects to include in the preset, verify the **Update Existing** vs **Create New** preview, and click **Inject / Update preset**.

---

## 2. Alternative — Chrome / Edge Extension (`extensions/aistudio-bridge/`)

If you prefer a Manifest V3 browser extension instead of CDP:

1. Open `chrome://extensions` (or `edge://extensions`), enable **Developer mode**, click **Load unpacked**, and select `extensions/aistudio-bridge`.
2. In **rebound-mcp**, click **Integrate -> Google AI Studio**, copy the project bundle, paste it in the **Rebound** pill on `aistudio.google.com`, and click **+ Connect project(s)** then **Inject / Update preset**.

---

## 3. What's Included (Power Suite + Gemini Web)

- **Configurable Presets (Zero Hardcoded Limits):** persistent turn-cap presets (`10`, `25`, `50`, `100`, **Unlimited**, or custom `0..5000`), reply-delay presets (`0..1000ms`), result-budget presets (`120k..650k`), context-alert threshold presets (`50/70%`, `60/80%`, `75/90%`), and user-saved custom Run Settings profiles (`+ Save preset`).
- **Human-Like AI Studio Control + Independent Virtual Cursor:** background CDP mouse/wheel/keyboard dispatch (`CDP_CLICK_POINT`, `CDP_MOVE_POINT`, `CDP_SCROLL_POINT`, `CDP_PRESS_KEY`, `CDP_INSERT_TEXT`) paired with rebound-mcp's click-through layered virtual cursor overlay (`virtual_mouse`) — operates Google AI Studio like a human without ever moving your physical mouse or stealing window focus.
- **2026 Models, Cache Protection & Transient Error Auto-Recovery:** supports Gemini 4 (`Neon`, `Hydrogen`) with `xhigh` thinking, `Gemini 3.8 Flash`, `Nano Banana 3` / `2.1` (`image_gen` profile), `Gemini 3.8 Flash TTS` (`/generate-speech`), `Lyria 3.5`, and `Omni 1.2 Flash`; defaults `autoMaxOutput: true` (65k max output + automatic `MAX_TOKENS` continuation), `dynamicThinking: false` (opt-in so Gemini 4's implicit 95% prefix cache stays intact), and `autoRetryErrors: true` (automatic backoff countdown + Rerun click + safe non-`Paid` fallback chain on *"Model isn't available right now"* or `429` quota errors).
- **Bidirectional Multimodal Loop & Native CDP File Upload:** `aistudio_attach_files` uploads local project files (images, video, audio, PDFs, and `.docx`/`.pptx`/`.xlsx`/OpenDocument files up to 64 MB) directly via native CDP `DOM.setFileInputFiles` with automatic `mediaResolution` tuning; `aistudio_extract_media` and `aistudio_generate_media` extract generated PNG/JPEG/SVG/WAV/MP3/MP4 outputs directly into the connected project folder.
- **Complete Self-Control Meta-Tools:** `aistudio_get_state`, `aistudio_list_models`, `aistudio_configure` (Model, Thinking up to `xhigh`, Temperature, Top-P, Output length, Media Resolution, Structured Output + JSON Schema, Stop Sequences, Google Search, Google Maps, URL Context, Code Execution, Function Calling, Aspect Ratio, Image Size), `aistudio_apply_profile`, `aistudio_ui_action` (inspect controls, click, open/close panels, scroll, press keys, read notices, rerun turn, branch from turn, switch surfaces, DOM context compaction), `aistudio_attach_files`, `aistudio_extract_media`, `aistudio_generate_media`, `aistudio_sync_native_fc`, `aistudio_set_settings`, `aistudio_branch_handoff`, and `aistudio_spawn_swarm` (preserving `/u/N/` Google multi-account paths and `?model=` query parameters).
- **Fast Full-Auto Multi-Tab Loop:** detects fenced ` ```json ` `<rebound_call>` blocks and native Gemini Function Calling widgets across multiple concurrent tabs without blocking, uses a cross-world CDP/Extension takeover lock + in-flight `batch` idempotency, strips ANSI noise, truncates large reads with exact `read_file(offset, limit)` hints, surfaces `partial_error` batch failures, guards against runaway loops, and syncs chat titles + per-tab **Undo**.
- **Auto-Starting Handoff, Multi-Tab Swarm, Compare, Build/Apps & Live:** newly spawned Handoff and Swarm tabs can automatically inject instructions, apply a profile, and submit their seed prompt; Build sync extracts both active Monaco editor tabs and markdown code blocks; Live tabs detect `Rebound: ...` voice triggers.
- **Gemini Web Auto-Continuation, Auto-Attach & Media Extraction (`autocontinue.js`):** lightweight opt-in cockpit (**OFF by default per tab**) on `gemini.google.com` with per-tab MCP ground-truth isolation, deterministic `[REBOUND_ASK]` / `[REBOUND_DONE]` stops, auto-accept preferring **Always allow / Toujours autoriser**, automatic local file & screenshot upload into the chat (both from the MCP server's automatic media queue when `read_file`/`virtual_mouse`/`ext_call` returns multimodal media and via `[REBOUND_ATTACH: path1, @latest-capture]` using native CDP `DOM.setFileInputFiles` with paste/drop fallback), and generated media extraction (`[REBOUND_EXTRACT: dir/name.png]` or the **Extract media** button) saved safely into the project folder with `undo_change`.
