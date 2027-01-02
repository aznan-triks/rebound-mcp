(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) {
    module.exports = api;
  }
  if (root) {
    root.ReboundProtocol = api;
    // Firefox content scripts: `globalThis` and `window` are two objects, and the other scripts read `window`.
    if (typeof window !== 'undefined' && window !== root) window.ReboundProtocol = api;
  }
})(typeof globalThis !== 'undefined' ? globalThis : this, function () {
  'use strict';

  const MARKER_START = '<!-- REBOUND_MCP_START -->';
  const MARKER_END = '<!-- REBOUND_MCP_END -->';
  const META_PREFIX = '<!-- REBOUND_MCP_META:';
  const META_SUFFIX = ' -->';

  const WRITE_TOOLS = new Set([
    'write_file',
    'write_files',
    'edit_file',
    'apply_patch',
    'move_path',
    'delete_path',
    'undo_change',
    'execute_command',
    'start_job',
    'interact_job',
    'stop_job',
    'git_commit',
    'git_push',
    'run_task',
    'ext_call',
    'batch',
    'set_project',
    'virtual_mouse',
    'browser_upload',
    'web_agent_sessions',
    'fetch_url',
    'manage_worktree',
    'plan_manage',
    'request_access',
    'aistudio_extract_media',
    'aistudio_generate_media',
    'aistudio_spawn_swarm',
    'aistudio_branch_handoff',
    'aistudio_ui_action',
    'aistudio_configure',
    'aistudio_apply_profile',
    'aistudio_set_settings',
    'aistudio_sync_native_fc',
  ]);

  const CDP_ONLY_META_TOOLS = new Set([
    'aistudio_extract_media',
    'aistudio_generate_media',
    'aistudio_branch_handoff',
    'aistudio_spawn_swarm',
  ]);

  const IDEMPOTENT_TOOLS = new Set([
    'batch',
    'write_file',
    'write_files',
    'edit_file',
    'apply_patch',
    'move_path',
    'delete_path',
    'git_commit',
    'run_task',
    'ext_call',
  ]);

  function fnv1aHex(str) {
    let h = 0x811c9dc5;
    const s = String(str || '');
    for (let i = 0; i < s.length; i++) {
      h ^= s.charCodeAt(i);
      h = Math.imul(h, 0x01000193) >>> 0;
    }
    return h.toString(16).padStart(8, '0');
  }

  const TURN_LIMIT_PRESETS = [
    { value: 10, label: '10 turns (cautious)' },
    { value: 25, label: '25 turns (default)' },
    { value: 50, label: '50 turns (deep run)' },
    { value: 100, label: '100 turns (marathon)' },
    { value: 0, label: 'Unlimited (no turn cap)' },
  ];

  const TURN_DELAY_PRESETS = [
    { value: 0, label: '0 ms (instant)' },
    { value: 120, label: '120 ms (default)' },
    { value: 400, label: '400 ms (paced)' },
    { value: 1000, label: '1000 ms (slow)' },
  ];

  const RESULT_BUDGET_PRESETS = [
    { value: 120000, label: '120k chars (compact)' },
    { value: 220000, label: '220k chars (default)' },
    { value: 400000, label: '400k chars (large)' },
    { value: 650000, label: '650k chars (max)' },
  ];

  const CONTEXT_THRESHOLD_PRESETS = [
    { id: 'early', label: 'Early (50% / 70%)', warn: 50, critical: 70 },
    { id: 'balanced', label: 'Balanced (60% / 80%)', warn: 60, critical: 80 },
    { id: 'late', label: 'Late (75% / 90%)', warn: 75, critical: 90 },
  ];

  const AISTUDIO_META_TOOLS = [
    {
      name: 'aistudio_get_state',
      description: 'Inspect full AI Studio runtime state: active model, thinking, temperature, topP, output length, media resolution, structured output, stop sequences, native tools, context usage %, surface, and bridge settings.',
      inputSchema: { type: 'object', properties: {} },
    },
    {
      name: 'aistudio_list_models',
      description: 'Open the AI Studio model selector and list all models currently available in this session (including paid-tier flags) so you can pick an exact model name.',
      inputSchema: { type: 'object', properties: {} },
    },
    {
      name: 'aistudio_configure',
      description: 'Dynamically change AI Studio Run Settings (model, thinking, thinkingBudget, temperature, topP, outputLength or "max" / "long_decode" up to 1048576, mediaResolution, safetySettings, structuredOutput, structuredOutputSchema, stopSequences, googleSearch, searchSource, googleMaps, urlContext, codeExecution, functionCalling, aspectRatio, imageSize). Note: keep thinking stable during a coding session to preserve Gemini 4 implicit 95% prefix cache.',
      inputSchema: {
        type: 'object',
        properties: {
          model: { type: 'string', description: 'Exact or partial model name from aistudio_list_models (e.g. "gemini 4 neon", "gemini 4 hydrogen", "gemini 3.8 flash", "nano banana 3", "lyria 3.5")' },
          thinking: { type: 'string', enum: ['off', 'minimal', 'low', 'medium', 'high', 'xhigh'], description: 'Thinking level (xhigh supported on Gemini 4 Neon & Hydrogen)' },
          thinkingBudget: { type: 'integer', description: 'Optional thinking token budget (0..32768)' },
          temperature: { type: 'number', description: 'Sampling temperature (0.0..2.0)' },
          topP: { type: 'number', description: 'Nucleus sampling Top-P (0.0..1.0)' },
          outputLength: { type: 'string', description: 'Max output tokens number (up to 1048576 for Long Decode), "max" (65536), or "long_decode" (1048576). Omit on Nano Banana image models.' },
          mediaResolution: { type: 'string', enum: ['low', 'medium', 'high', 'ultra_high'], description: 'Multimodal media resolution (high=images, medium=PDF/Office, low=long video)' },
          safetySettings: { type: 'string', enum: ['off', 'block_none', 'block_only_high', 'block_medium_and_above', 'block_low_and_above', 'default'], description: 'Adjust AI Studio Safety settings dialog threshold' },
          structuredOutput: { type: 'boolean', description: 'Enable/disable Structured output' },
          structuredOutputSchema: { type: 'string', description: 'Optional JSON Schema string to inject into Structured output -> Edit JSON schema' },
          stopSequences: { type: 'array', items: { type: 'string' }, description: 'Optional stop sequences to add' },
          googleSearch: { type: 'boolean', description: 'Enable/disable Grounding with Google Search' },
          searchSource: { type: 'string', description: 'Grounding search source option (e.g. "Google Search", "Google Maps") when Grounding with Search is enabled' },
          googleMaps: { type: 'boolean', description: 'Enable/disable Grounding with Google Maps' },
          urlContext: { type: 'boolean', description: 'Enable/disable URL Context' },
          codeExecution: { type: 'boolean', description: 'Enable/disable Code Execution' },
          functionCalling: { type: 'boolean', description: 'Enable/disable Native Function Calling' },
          aspectRatio: { type: 'string', description: 'Image/video aspect ratio for Nano Banana / Omni (e.g. "1:1", "16:9", "9:16", "21:9")' },
          imageSize: { type: 'string', enum: ['1K', '2K', '4K', '8K'], description: 'Output resolution for Nano Banana models' },
        },
      },
    },
    {
      name: 'aistudio_apply_profile',
      description: 'Apply a built-in or user-saved AI Studio Run Settings preset profile in one call (architect, deep_code, fast_exec, debug_audit, multimodal, image_gen, or custom profile id).',
      inputSchema: {
        type: 'object',
        properties: {
          profile: { type: 'string', description: 'Target profile id (architect, deep_code, fast_exec, debug_audit, multimodal, image_gen, or custom id)' },
        },
        required: ['profile'],
      },
    },
    {
      name: 'aistudio_ui_action',
      description: 'Operate the Google AI Studio Playground interface like a human via background CDP input + independent virtual cursor (never touches physical mouse or focus): inspect visible controls, click by label/selector, open/close panels, scroll, press keys, read notices/errors, append a turn (Alt+Enter without running), edit/delete/rerun/branch a turn, compact old turns, export Get code snippet, reset default settings, edit prompt title, Make this an app, attach a YouTube URL, open the composer tools menu, switch surfaces, or start a new chat.',
      inputSchema: {
        type: 'object',
        properties: {
          action: {
            type: 'string',
            enum: [
              'inspect_controls', 'click', 'open_panel', 'close_panel', 'scroll', 'press_key', 'read_notices',
              'open_surface', 'new_chat', 'compact_context', 'branch_from_turn', 'rerun_turn',
              'append_turn', 'delete_turn', 'edit_turn', 'reset_settings', 'get_code', 'make_app',
              'set_title', 'attach_youtube', 'open_tools_menu',
            ],
            description: 'UI action to perform',
          },
          target: { type: 'string', description: 'Visible text, aria-label, or CSS selector (for click / inspect_controls filter)' },
          panel: { type: 'string', enum: ['run_settings', 'advanced', 'tools', 'system_instructions'], description: 'Target AI Studio panel (for open_panel/close_panel)' },
          surface: { type: 'string', enum: ['chat', 'compare', 'build', 'live', 'speech', 'agents', 'history', 'my_apps', 'gallery', 'dashboard'], description: 'Target surface (for open_surface)' },
          model: { type: 'string', description: 'Optional model ID query param when opening a new chat/surface (e.g. "gemini-4-neon", "gemini-nano-banana-3")' },
          key: { type: 'string', description: 'Key name for press_key (e.g. Escape, Enter, Tab, ArrowDown)' },
          deltaY: { type: 'integer', description: 'Vertical scroll delta in pixels (positive = down, negative = up)' },
          prompt: { type: 'string', description: 'Optional seed prompt (for open_surface / new_chat / append_turn / edit_turn)' },
          text: { type: 'string', description: 'Replacement turn text (for edit_turn) or appended prompt (for append_turn)' },
          title: { type: 'string', description: 'Prompt title (for set_title)' },
          description: { type: 'string', description: 'Optional prompt description (for set_title)' },
          url: { type: 'string', description: 'YouTube video URL (for attach_youtube)' },
          autoSubmit: { type: 'boolean', description: 'Auto-submit seed prompt when opening a new tab' },
          applyToDom: { type: 'boolean', description: 'For compact_context: edit old oversized <rebound_results> turns in the AI Studio DOM (default false = read-only digest)' },
          turnIndex: { type: 'integer', description: 'Optional 0-based turn index (for branch_from_turn / rerun_turn / edit_turn / delete_turn; defaults to latest)' },
        },
        required: ['action'],
      },
    },
    {
      name: 'aistudio_attach_files',
      description: 'Attach local project files (images, video, audio, PDFs, Office/OpenDocument .docx/.pptx/.xlsx, markdown, or code) via native CDP file upload into the AI Studio composer for multimodal inspection.',
      inputSchema: {
        type: 'object',
        properties: {
          project: { type: 'string', description: 'Connected project name (optional if single project active)' },
          paths: { type: 'array', items: { type: 'string' }, description: '1 to 6 relative file paths inside the project folder' },
          includeLatestStudioMedia: { type: 'boolean', description: 'Attach the latest rebound-mcp Studio capture or H.264 recording' },
          mediaResolution: { type: 'string', enum: ['low', 'medium', 'high', 'ultra_high'], description: 'Optional media resolution to set before attaching (defaults smartly: high for images, medium for docs, low for video)' },
        },
      },
    },
    {
      name: 'aistudio_extract_media',
      description: 'Extract generated images (PNG/JPEG/SVG/layers), audio (WAV/MP3), video (MP4), or Code Execution charts from the latest AI Studio model turn and save them directly into the connected local project folder (undoable).',
      inputSchema: {
        type: 'object',
        properties: {
          project: { type: 'string', description: 'Target connected project name (optional if single project active)' },
          outputDir: { type: 'string', description: 'Relative destination folder inside the project (default "aistudio-media")' },
          filenamePrefix: { type: 'string', description: 'Optional filename prefix (e.g. "hero-icon")' },
          turnIndex: { type: 'integer', description: 'Optional 0-based model turn index (defaults to latest model turn)' },
        },
      },
    },
    {
      name: 'aistudio_generate_media',
      description: 'Spawn a clean AI Studio media-generation worker tab (preserving /u/N/ account, using Nano Banana 3 for images/transparent PNG/layers/SVG, Gemini 3.8 Flash TTS for speech, Lyria 3.5 for music, or Omni 1.2 Flash for video), attach optional local reference images, run the prompt, and auto-save generated media to the project.',
      inputSchema: {
        type: 'object',
        properties: {
          kind: { type: 'string', enum: ['image', 'audio', 'music', 'video'], description: 'Media type to generate' },
          prompt: { type: 'string', description: 'Detailed generation or editing prompt' },
          model: { type: 'string', description: 'Optional model ID (defaults: gemini-nano-banana-3, gemini-3.8-flash-tts, lyria-3.5, gemini-omni-1.2-flash)' },
          aspectRatio: { type: 'string', description: 'Optional aspect ratio (e.g. "1:1", "16:9", "9:16", "21:9")' },
          imageSize: { type: 'string', enum: ['1K', '2K', '4K', '8K'], description: 'Optional image resolution for Nano Banana' },
          referencePaths: { type: 'array', items: { type: 'string' }, description: 'Optional relative project file paths to attach as reference images/media' },
          outputDir: { type: 'string', description: 'Relative project folder where generated media will be saved automatically (default "aistudio-media")' },
          filenamePrefix: { type: 'string', description: 'Optional output filename prefix' },
          project: { type: 'string', description: 'Target connected project name (optional if single project active)' },
        },
        required: ['kind', 'prompt'],
      },
    },
    {
      name: 'aistudio_sync_native_fc',
      description: 'Sync all connected project MCP tools into AI Studio Native Function Calling declarations.',
      inputSchema: { type: 'object', properties: {} },
    },
    {
      name: 'aistudio_set_settings',
      description: 'Temporarily adjust non-safety bridge tuning for this tab (turnDelayMs, resultBudgetChars, virtualCursor, autoSubmitSeed, autoMaxOutput, autoRetryErrors, dynamicThinking). Human guardrails (mode, maxConsecutiveTurns, autoWrapUp) are strictly user-controlled.',
      inputSchema: {
        type: 'object',
        properties: {
          turnDelayMs: { type: 'integer', description: 'Delay before auto-reply in ms (0..30000)' },
          resultBudgetChars: { type: 'integer', description: 'Max XML result characters per turn (32000..800000)' },
          virtualCursor: { type: 'boolean', description: 'Show independent overlay virtual cursor during AI Studio UI actions' },
          autoSubmitSeed: { type: 'boolean', description: 'Auto-submit handoff and swarm prompts in newly spawned tabs' },
          autoMaxOutput: { type: 'boolean', description: 'Automatically set Output length to max on text models' },
          autoRetryErrors: { type: 'boolean', description: 'Automatically retry transient AI Studio model errors with backoff & safe fallback' },
          dynamicThinking: { type: 'boolean', description: 'Auto-adjust thinking mid-session (OFF by default to preserve Gemini 4 95% prefix cache)' },
        },
      },
    },
    {
      name: 'aistudio_branch_handoff',
      description: 'Open a fresh AI Studio tab (preserving /u/N/ account) pre-seeded with a clean context handoff summary (recommended when context exceeds warn threshold or changing phase).',
      inputSchema: {
        type: 'object',
        properties: {
          summary: { type: 'string', description: 'Optional concise progress summary to include in the handoff' },
          nextSteps: { type: 'string', description: 'Optional next steps for the fresh tab' },
          autoSubmit: { type: 'boolean', description: 'Automatically inject instructions and submit the handoff prompt (default from bridge preset)' },
          profile: { type: 'string', description: 'Optional Run Settings profile to apply in the new tab' },
          model: { type: 'string', description: 'Optional model ID query param for the fresh tab (e.g. "gemini-4-neon", "gemini-4-hydrogen")' },
        },
      },
    },
    {
      name: 'aistudio_spawn_swarm',
      description: 'Launch parallel AI Studio worker tabs (preserving /u/N/ account, with optional isolated Git worktrees, ?model= selection, auto-start, and Compare review tab) to divide independent subtasks.',
      inputSchema: {
        type: 'object',
        properties: {
          goal: { type: 'string', description: 'Overall goal shared by all swarm workers' },
          tasks: { type: 'array', items: { type: 'string' }, description: '1 to 10 independent worker tasks' },
          useWorktrees: { type: 'boolean', description: 'Isolate each worker in its own Git worktree (default true)' },
          openCompare: { type: 'boolean', description: 'Open a Compare review tab (default true)' },
          autoSubmit: { type: 'boolean', description: 'Automatically start each worker tab (default from bridge preset)' },
          profile: { type: 'string', description: 'Optional Run Settings profile for each worker tab' },
          model: { type: 'string', description: 'Optional model ID query param for worker tabs (e.g. "gemini-4-neon", "gemini-4-hydrogen")' },
        },
        required: ['tasks'],
      },
    },
  ];

  const AISTUDIO_META_TOOL_NAMES = new Set(AISTUDIO_META_TOOLS.map(t => t.name));

  function isAiStudioMetaTool(toolName) {
    return AISTUDIO_META_TOOL_NAMES.has(String(toolName || '').trim());
  }

  function isWriteTool(toolName) {
    return WRITE_TOOLS.has(String(toolName || '').trim());
  }

  function supportsIdempotencyKey(toolName) {
    return IDEMPOTENT_TOOLS.has(String(toolName || '').trim());
  }

  function getMetaToolsForTransport(transport) {
    if (String(transport || '').trim().toLowerCase() === 'ext') {
      return AISTUDIO_META_TOOLS.filter(t => !CDP_ONLY_META_TOOLS.has(t.name));
    }
    return AISTUDIO_META_TOOLS;
  }

  function sanitizeMcpError(msg) {
    return String(msg || '').replace(/(\/mcp\/)[A-Za-z0-9_-]+/g, '$1[REDACTED]');
  }

  function shouldRetryMcpError(toolName, errMsg) {
    const tool = String(toolName || '').trim();
    const low = String(errMsg || '').toLowerCase();
    const isTimeout = low.includes('timed out') || low.includes('timeout') || low.includes('aborted');
    if (!WRITE_TOOLS.has(tool)) return true;
    if (isTimeout) return false;
    if (IDEMPOTENT_TOOLS.has(tool)) return true;
    return /http 404|session not found|invalid session|not initialized|unknown session/.test(low);
  }

  function stripReadFileFormatting(rawText) {
    let text = String(rawText || '');
    const headerMatch = text.match(/^File: [^\r\n]+\(\d+ lines[^\r\n]*\)\r?\n\r?\n/);
    if (!headerMatch) return text;
    text = text.slice(headerMatch[0].length);
    text = text.replace(/\r?\n\r?\n\[hook note\][\s\S]*$/, '');
    const hadTrailingNewline = /\r?\n$/.test(text);
    const rawLines = text.replace(/\r?\n$/, '').split(/\r?\n/);
    const stripped = rawLines.map(line => line.replace(/^\s*\d+ \| /, ''));
    return stripped.join('\n') + (hadTrailingNewline ? '\n' : '');
  }

  // conversationId: two conversations often share a turn number and text, their calls must not share a key.
  function buildIdempotencyKey(turnId, callIndex, tool, args, conversationId) {
    const conv = String(conversationId || '').trim();
    const cleanTurn = String(turnId || '').trim().replace(/[^a-zA-Z0-9_-]/g, '');
    if (cleanTurn) {
      return `aistudio-${conv ? fnv1aHex(conv) + '-' : ''}${cleanTurn}-${String(callIndex)}`.slice(0, 128);
    }
    const payload = JSON.stringify({ t: String(turnId || ''), i: callIndex, tool, args: args || {}, ...(conv ? { conv } : {}) });
    return `aistudio-${fnv1aHex(payload)}-${String(callIndex)}`;
  }

  function inferProjectNameFromUrl(urlStr, fallbackIdx) {
    try {
      const u = new URL(urlStr);
      const segs = u.pathname.split('/').filter(Boolean);
      const mcpIdx = segs.indexOf('mcp');
      if (mcpIdx > 0) return segs[mcpIdx - 1];
      if (u.port) return `rebound-${u.port}`;
      return u.hostname || `project-${fallbackIdx + 1}`;
    } catch {
      return `project-${fallbackIdx + 1}`;
    }
  }

  function isLoopbackHost(hostname) {
    const h = String(hostname || '').trim().toLowerCase().replace(/^\[|\]$/g, '');
    return h === 'localhost' || h === '127.0.0.1' || h === '::1' || h === '0:0:0:0:0:0:0:1';
  }

  function normalizeMcpUrl(raw) {
    const trimmed = String(raw || '').trim();
    if (!trimmed) return '';
    try {
      const u = new URL(trimmed);
      if (u.protocol === 'https:') return u.toString();
      if (u.protocol === 'http:' && isLoopbackHost(u.hostname)) return u.toString();
      return '';
    } catch {
      return '';
    }
  }

  function makeProjectId(url, name) {
    return `proj_${fnv1aHex(`${url}|${name}`)}`;
  }

  function parseReboundImport(rawText) {
    const text = String(rawText || '').trim();
    if (!text) return [];
    const results = [];
    const seenUrls = new Set();

    const pushEntry = (url, name, folder, port) => {
      const normUrl = normalizeMcpUrl(url);
      if (!normUrl || seenUrls.has(normUrl)) return;
      seenUrls.add(normUrl);
      const cleanName = String(name || '').trim() || inferProjectNameFromUrl(normUrl, results.length);
      results.push({
        id: makeProjectId(normUrl, cleanName),
        name: cleanName,
        url: normUrl,
        folder: String(folder || '').trim(),
        port: Number(port || 0) || 0,
        enabled: true,
      });
    };

    try {
      const parsed = JSON.parse(text);
      if (parsed && Array.isArray(parsed.projects)) {
        for (const p of parsed.projects) {
          if (p && p.url) pushEntry(p.url, p.name, p.folder, p.port);
        }
        return results;
      }
      if (parsed && parsed.mcpServers && typeof parsed.mcpServers === 'object') {
        for (const [k, v] of Object.entries(parsed.mcpServers)) {
          const u = v && (v.url || v.httpUrl);
          if (u) pushEntry(u, k, '', 0);
        }
        return results;
      }
      if (parsed && parsed.servers && typeof parsed.servers === 'object') {
        for (const [k, v] of Object.entries(parsed.servers)) {
          const u = v && (v.url || v.httpUrl);
          if (u) pushEntry(u, k, '', 0);
        }
        return results;
      }
      if (parsed && typeof parsed.url === 'string') {
        pushEntry(parsed.url, parsed.name, parsed.folder, parsed.port);
        return results;
      }
    } catch {
      // Not JSON; fall through to URL extraction.
    }

    const urlMatches = text.match(/https?:\/\/[^\s"'<>]+/g) || [];
    for (const m of urlMatches) {
      const cleaned = m.replace(/[),;]+$/, '');
      if (/\/(mcp|sse)\b/i.test(cleaned)) {
        pushEntry(cleaned, '', '', 0);
      }
    }
    return results;
  }

  function compactPropType(prop) {
    if (!prop || typeof prop !== 'object') return 'any';
    if (Array.isArray(prop.enum) && prop.enum.length) {
      return prop.enum.slice(0, 8).map(v => JSON.stringify(v)).join('|');
    }
    if (prop.type === 'array') {
      const inner = prop.items ? compactPropType(prop.items) : 'any';
      return `[${inner}]`;
    }
    if (prop.type === 'object' && prop.properties && typeof prop.properties === 'object') {
      const req = new Set(Array.isArray(prop.required) ? prop.required : []);
      const fields = Object.entries(prop.properties)
        .slice(0, 6)
        .map(([k, v]) => `${k}${req.has(k) ? '*' : ''}:${compactPropType(v)}`);
      return `{${fields.join(',')}}`;
    }
    return String(prop.type || 'any');
  }

  function compactToolLine(tool) {
    const name = String(tool && tool.name || '').trim();
    const desc = String(tool && tool.description || '')
      .replace(/^\[[^\]]+\]\s*/, '')
      .replace(/\s+/g, ' ')
      .trim()
      .slice(0, 96);
    const schema = (tool && tool.inputSchema) || {};
    const props = (schema.properties && typeof schema.properties === 'object') ? schema.properties : {};
    const req = new Set(Array.isArray(schema.required) ? schema.required : []);
    // Bridge injects idempotency_key automatically for idempotent tools; omit it from the prompt to save tokens.
    const keys = Object.keys(props).filter(k => k !== 'idempotency_key');
    const argsSpec = keys.length
      ? keys.map(k => `${k}${req.has(k) ? '*' : ''}:${compactPropType(props[k])}`).join(', ')
      : '';
    return `- ${name}(${argsSpec})${desc ? ` — ${desc}` : ''}`;
  }

  function normalizeFolderForConfig(folder) {
    return String(folder || '').trim().split('\\').join('/').replace(/\/+$/, '').toLowerCase();
  }

  function extractReadOnlyFolders(instText) {
    const m = String(instText || '').match(/Read-only folders:\s*([^\r\n.]+)/i);
    if (!m) return [];
    return m[1]
      .split(',')
      .map(s => s.trim().toLowerCase())
      .filter(Boolean)
      .sort();
  }

  function buildInstructionConfig(opts) {
    const rawProjects = Array.isArray(opts)
      ? opts
      : (opts && Array.isArray(opts.projects) ? opts.projects : []);
    const toolsByProject = (!Array.isArray(opts) && opts && opts.toolsByProject) || {};
    const instructionsByProject = (!Array.isArray(opts) && opts && opts.instructionsByProject) || {};

    const active = rawProjects
      .filter(p => p && p.enabled !== false)
      .map(p => {
        const name = String(p.name || '').trim() || 'project';
        const folder = String(p.folder || '').trim();
        const pTools = Array.isArray(toolsByProject[p.id]) ? toolsByProject[p.id] : [];
        const hasWrite = pTools.some(t => isWriteTool(t && t.name));
        const readOnly = pTools.length > 0 && !hasWrite;
        const roFolders = extractReadOnlyFolders(instructionsByProject[p.id]);
        return {
          id: p.id || '',
          name,
          folder,
          folderNorm: normalizeFolderForConfig(folder),
          toolCount: pTools.length,
          readOnly,
          roFolders,
        };
      })
      .sort((a, b) => {
        const cmpName = a.name.toLowerCase().localeCompare(b.name.toLowerCase());
        if (cmpName !== 0) return cmpName;
        return a.folderNorm.localeCompare(b.folderNorm);
      });

    if (!active.length) {
      return {
        key: '',
        profileName: '',
        exactName: '',
        legacyName: '',
        projects: [],
        readOnly: false,
      };
    }

    const canonical = active.map(p => ({
      n: p.name.toLowerCase(),
      f: p.folderNorm,
      ro: p.readOnly ? 1 : 0,
      rf: p.roFolders,
    }));
    const key = fnv1aHex(JSON.stringify(canonical));

    const names = [];
    const seen = new Set();
    let hasDuplicateNames = false;
    for (const p of active) {
      const k = p.name.toLowerCase();
      if (seen.has(k)) {
        hasDuplicateNames = true;
      } else {
        seen.add(k);
        names.push(p.name);
      }
    }

    const allReadOnly = active.every(p => p.readOnly);
    const flagSuffix = allReadOnly ? ' [RO]' : '';
    const shortTag = ' #' + key.slice(0, 4);
    const joined = names.join(' + ');
    const baseName = 'Rebound · ' + joined + flagSuffix;

    const fitWithTag = (bodyBase, suffix, tag) => {
      const maxBody = 60 - suffix.length - tag.length;
      const trimmedBody = bodyBase.length > maxBody
        ? bodyBase.slice(0, Math.max(12, maxBody - 3)).trimEnd() + '...'
        : bodyBase;
      return trimmedBody + suffix + tag;
    };

    const exactName = fitWithTag('Rebound · ' + joined, flagSuffix, shortTag);
    const profileName = (hasDuplicateNames || baseName.length > 60) ? exactName : baseName;

    let legacyName = names[0];
    if (names.length === 2) {
      legacyName = names[0] + ' + ' + names[1];
    } else if (names.length > 2) {
      legacyName = names[0] + ' + ' + names[1] + ' (+' + (names.length - 2) + ')';
    }
    if (legacyName.length > 60) {
      legacyName = legacyName.slice(0, 57).trimEnd() + '...';
    }

    return {
      key,
      profileName,
      exactName,
      legacyName,
      projects: active.map(p => ({ name: p.name, folder: p.folder, toolCount: p.toolCount })),
      readOnly: allReadOnly,
    };
  }

  function parseInstructionMeta(text) {
    const raw = String(text || '');
    const hasReboundBlock = raw.includes(MARKER_START) && raw.includes(MARKER_END);
    const start = raw.indexOf(META_PREFIX);
    if (start !== -1) {
      const end = raw.indexOf(META_SUFFIX, start + META_PREFIX.length);
      if (end !== -1) {
        const jsonStr = raw.slice(start + META_PREFIX.length, end).trim();
        try {
          const parsed = JSON.parse(jsonStr);
          if (parsed && typeof parsed === 'object') {
            return {
              hasReboundBlock,
              key: String(parsed.key || ''),
              name: String(parsed.name || ''),
              projects: Array.isArray(parsed.projects) ? parsed.projects : [],
            };
          }
        } catch {
          // ignore malformed meta comment
        }
      }
    }
    return {
      hasReboundBlock,
      key: '',
      name: '',
      projects: [],
    };
  }

  function doesInstructionMatchConfig(existingText, existingName, targetConfig) {
    const text = String(existingText || '');
    const name = String(existingName || '').trim();
    const meta = parseInstructionMeta(text);
    if (!targetConfig || !targetConfig.key) {
      return { matches: false, reason: 'no_target', hasReboundBlock: meta.hasReboundBlock, meta };
    }
    if (meta.key) {
      if (meta.key === targetConfig.key) {
        return { matches: true, reason: 'meta_key', hasReboundBlock: meta.hasReboundBlock, meta };
      }
      return { matches: false, reason: 'different_config', hasReboundBlock: meta.hasReboundBlock, meta };
    }
    const normName = name.toLowerCase();
    const targetNames = [targetConfig.profileName, targetConfig.exactName, targetConfig.legacyName]
      .filter(Boolean)
      .map(s => s.trim().toLowerCase());
    if (normName && targetNames.includes(normName)) {
      if (!text.trim() || meta.hasReboundBlock) {
        return { matches: true, reason: 'profile_name', hasReboundBlock: meta.hasReboundBlock, meta };
      }
      return { matches: false, reason: 'non_rebound_same_name', hasReboundBlock: false, meta };
    }
    if (!text.trim() && !normName) {
      return { matches: false, reason: 'empty', hasReboundBlock: false, meta };
    }
    return { matches: false, reason: meta.hasReboundBlock ? 'legacy_rebound' : 'user_instruction', hasReboundBlock: meta.hasReboundBlock, meta };
  }

  function filterSelectedProjects(projects, selectedIds) {
    const active = (Array.isArray(projects) ? projects : []).filter(p => p && p.enabled !== false && p.connected !== false);
    if (selectedIds == null) return active;
    const set = selectedIds instanceof Set ? selectedIds : new Set(Array.isArray(selectedIds) ? selectedIds : []);
    return active.filter(p => set.has(p.id));
  }

  function planInstructionAction(domSnapshot, targetConfig, opts) {
    const snap = domSnapshot || {};
    const forceNew = Boolean(opts && opts.forceNew);
    const currentName = String(snap.currentName || '').trim();
    const currentText = String(snap.currentText || '');
    const panelOpen = Boolean(snap.panelOpen);
    const hasProfileUi = Boolean(snap.hasProfileUi);
    const savedNames = Array.isArray(snap.visibleSavedNames) ? snap.visibleSavedNames.map(s => String(s || '').trim()).filter(Boolean) : [];

    if (!targetConfig || !targetConfig.key) {
      return {
        action: 'none',
        targetName: '',
        currentName,
        preservesCurrent: true,
        matchedSavedName: '',
        reason: 'no_selection',
        summary: 'Select at least one connected project to build a preset.',
      };
    }

    const desiredName = targetConfig.profileName || targetConfig.exactName || '';
    if (forceNew) {
      return {
        action: 'create',
        targetName: desiredName,
        currentName,
        preservesCurrent: Boolean(currentName || currentText.trim()),
        matchedSavedName: '',
        reason: 'force_new',
        summary: currentName
          ? `Create new preset "${desiredName}" (keeps "${currentName}" untouched).`
          : `Create new preset "${desiredName}".`,
      };
    }

    if (!panelOpen) {
      return {
        action: 'match_or_create',
        targetName: desiredName,
        currentName: '',
        preservesCurrent: true,
        matchedSavedName: '',
        reason: 'panel_closed',
        summary: `Will open AI Studio instructions, update "${desiredName}" if it exists, or create it as a new preset.`,
      };
    }

    const curMatch = doesInstructionMatchConfig(currentText, currentName, targetConfig);
    if (curMatch.matches) {
      const targetName = desiredName || currentName;
      return {
        action: 'update',
        targetName,
        currentName,
        preservesCurrent: false,
        matchedSavedName: currentName,
        reason: 'matches_current',
        summary: `Update active preset "${targetName}" in place.`,
      };
    }

    if (hasProfileUi) {
      const candidates = [targetConfig.profileName, targetConfig.exactName, targetConfig.legacyName]
        .filter(Boolean)
        .map(s => normalizeInstructionName(s));
      const savedHit = savedNames.find(nm => candidates.includes(normalizeInstructionName(nm))) || '';
      if (savedHit) {
        return {
          action: 'update',
          targetName: desiredName || savedHit,
          currentName,
          preservesCurrent: Boolean(currentName && normalizeInstructionName(currentName) !== normalizeInstructionName(savedHit)),
          matchedSavedName: savedHit,
          reason: 'matches_saved',
          summary: `Select & update existing preset "${savedHit}".`,
        };
      }
      if (curMatch.reason === 'empty') {
        return {
          action: 'create',
          targetName: desiredName,
          currentName,
          preservesCurrent: false,
          matchedSavedName: '',
          reason: 'empty_slot',
          summary: `Create preset "${desiredName}" in the empty instructions slot.`,
        };
      }
      return {
        action: 'create',
        targetName: desiredName,
        currentName,
        preservesCurrent: true,
        matchedSavedName: '',
        reason: 'create_alongside',
        summary: currentName
          ? `Create new preset "${desiredName}" (keeps "${currentName}" untouched).`
          : `Create new preset "${desiredName}" (preserves existing instructions).`,
      };
    }

    if (curMatch.hasReboundBlock) {
      return {
        action: 'update',
        targetName: desiredName,
        currentName,
        preservesCurrent: false,
        matchedSavedName: '',
        reason: 'inline_update',
        summary: `Replace existing Rebound block with "${desiredName}".`,
      };
    }
    return {
      action: 'inject',
      targetName: desiredName,
      currentName,
      preservesCurrent: true,
      matchedSavedName: '',
      reason: 'inline_inject',
      summary: `Inject "${desiredName}" into System Instructions (preserving your own text).`,
    };
  }

  const MATERIAL_ICON_TOKENS_RE = /^(check|check_circle|done|description|article|subject|notes|tune|arrow_drop_down|expand_more|keyboard_arrow_down|unfold_more|more_vert|more_horiz|delete|delete_outline|edit|close|add|star|star_border|push_pin)$/i;

  function normalizeInstructionName(raw) {
    return String(raw || '')
      .replace(/\u00a0/g, ' ')
      .replace(/[\u2022\u00b7\u2219\u25cf]/g, '\u00b7')
      .replace(/\s*\u00b7\s*/g, ' \u00b7 ')
      .replace(/\s+/g, ' ')
      .trim()
      .toLowerCase();
  }

  function stripMaterialIconTokens(raw) {
    const parts = String(raw || '').replace(/\u00a0/g, ' ').trim().split(/\s+/).filter(Boolean);
    while (parts.length > 1 && MATERIAL_ICON_TOKENS_RE.test(parts[0])) parts.shift();
    while (parts.length > 1 && MATERIAL_ICON_TOKENS_RE.test(parts[parts.length - 1])) parts.pop();
    return parts.join(' ').trim();
  }

  function isIconOrActionChild(node, rootEl) {
    if (!node || node === rootEl) return false;
    const tag = String(node.tagName || '').toUpperCase();
    if (tag === 'MAT-ICON' || tag === 'SVG') return true;
    const cls = String(node.className || '');
    if (/(material-icons|material-symbols)/i.test(cls)) return true;
    if (typeof node.getAttribute === 'function') {
      if (node.getAttribute('aria-hidden') === 'true') return true;
      if (tag === 'BUTTON' || node.getAttribute('role') === 'button') return true;
    }
    return false;
  }

  function extractCleanElementLabel(el) {
    if (!el) return '';
    const collect = (node, rootEl) => {
      if (!node) return '';
      if (node.nodeType === 3) return String(node.nodeValue || '');
      if (isIconOrActionChild(node, rootEl)) return '';
      const childList = node.childNodes && node.childNodes.length
        ? [...node.childNodes]
        : (Array.isArray(node.children) ? node.children : []);
      if (childList.length) {
        return childList.map(c => collect(c, rootEl)).filter(Boolean).join('\n');
      }
      if (typeof node._text === 'string') return node._text;
      return String(node.innerText || node.textContent || '');
    };
    const collected = collect(el, el);
    const firstNonEmpty = collected
      .split(/\r?\n/)
      .map(l => stripMaterialIconTokens(l))
      .find(Boolean) || '';
    if (firstNonEmpty) return firstNonEmpty;
    if (typeof el.getAttribute === 'function') {
      const aria = stripMaterialIconTokens(el.getAttribute('aria-label') || '');
      if (aria) return aria;
      const title = stripMaterialIconTokens(el.getAttribute('title') || '');
      if (title) return title;
    }
    const rawFirst = String(el.innerText || el.textContent || '')
      .split(/\r?\n/)
      .map(l => stripMaterialIconTokens(l))
      .find(Boolean) || '';
    return rawFirst;
  }

  function isCreateInstructionText(raw) {
    const ascii = String(raw || '').normalize ? String(raw || '').normalize('NFD').replace(/[\u0300-\u036f]/g, '') : String(raw || '');
    return /(create new|new instruction|new preset|new profile|nouvelle instruction|nouveau profil|creer un profil|creer une nouvelle|add instruction|save as|enregistrer sous)/i.test(ascii);
  }

  function itemMatchesCandidateName(el, candidateNames) {
    if (!el || !Array.isArray(candidateNames) || !candidateNames.length) return '';
    const cleanLabel = extractCleanElementLabel(el);
    const raw = String(el.innerText || el.textContent || '').trim();
    const rawFirst = raw ? stripMaterialIconTokens(raw.split(/\r?\n/)[0] || '') : '';
    const rawFull = raw ? stripMaterialIconTokens(raw.replace(/\s+/g, ' ')) : '';
    const aria = typeof el.getAttribute === 'function' ? stripMaterialIconTokens(el.getAttribute('aria-label') || '') : '';
    const title = typeof el.getAttribute === 'function' ? stripMaterialIconTokens(el.getAttribute('title') || '') : '';
    const probes = [cleanLabel, aria, title, rawFirst, rawFull]
      .map(normalizeInstructionName)
      .filter(Boolean);
    if (!probes.length) return '';
    for (const cand of candidateNames) {
      const c = normalizeInstructionName(cand);
      if (!c) continue;
      if (probes.includes(c)) return cand;
    }
    return '';
  }

  function findProfileNameInput(root, isVisibleFn) {
    if (!root) return null;
    const isVis = typeof isVisibleFn === 'function' ? isVisibleFn : () => true;
    const inputs = [...root.querySelectorAll('input')].filter(el => {
      if (!isVis(el) || el.disabled || el.readOnly) return false;
      const tp = (el.getAttribute('type') || 'text').toLowerCase();
      if (!['text', 'search', ''].includes(tp)) return false;
      const meta = (el.getAttribute('aria-label') || '') + ' ' + (el.getAttribute('placeholder') || '') + ' ' + (el.name || '') + ' ' + (el.id || '');
      if (/\b(search|recherch|filter|filtr)\b/i.test(meta)) return false;
      return true;
    });
    if (!inputs.length) return null;
    const priority = inputs.find(el => {
      const meta = (el.getAttribute('aria-label') || '') + ' ' + (el.getAttribute('placeholder') || '') + ' ' + (el.name || '') + ' ' + (el.className || '');
      return /(name|title|nom|titre|profile|profil|preset|instruction)/i.test(meta);
    });
    return priority || (inputs.length === 1 ? inputs[0] : null);
  }

  function findProfileSelector(panelRoot, isVisibleFn) {
    if (!panelRoot) return null;
    const isVis = typeof isVisibleFn === 'function' ? isVisibleFn : () => true;
    const candidates = [...panelRoot.querySelectorAll('mat-select, [role="combobox"], button[aria-haspopup="listbox"], button[aria-haspopup="menu"], button[aria-haspopup="true"], button')].filter(el => isVis(el) && !el.disabled);
    const badControlMetaRe = /\b(close|fermer|delete|supprimer|cancel|annuler|save|enregistrer|copy|copier|create|creer|more|options|settings|parametres|actions)\b/i;

    // Pass 1: explicit dropdown triggers (never reject based on active preset display text such as "Rebound · new-game")
    const explicit = candidates.find(el => {
      const tag = String(el.tagName || '').toUpperCase();
      const role = el.getAttribute('role') || '';
      const hasPopup = el.getAttribute('aria-haspopup') || '';
      const isTrigger = tag === 'MAT-SELECT' || role === 'combobox' || hasPopup === 'listbox' || hasPopup === 'menu' || hasPopup === 'true';
      if (!isTrigger) return false;
      const attrMeta = (el.getAttribute('aria-label') || '') + ' ' + (el.getAttribute('data-test-id') || '') + ' ' + (el.className || '');
      if (badControlMetaRe.test(attrMeta)) return false;
      return true;
    });
    if (explicit) return explicit;

    // Pass 2: generic button fallback matching preset/profile/instruction keywords
    return candidates.find(el => {
      const meta = el.tagName + ' ' + (el.className || '') + ' ' + (el.getAttribute('aria-label') || '') + ' ' + (el.innerText || el.textContent || '');
      if (/\b(close|fermer|delete|supprimer|cancel|annuler|save|enregistrer|copy|copier|create|creer|new|nouveau|nouvelle)\b/i.test(meta)) return false;
      return /(preset|profile|profil|saved instruction|select instruction|choose instruction|default instruction|par d[e\u00e9]faut)/i.test(meta);
    }) || null;
  }

  function readCurrentInstructionProfileName(panelRoot, isVisibleFn) {
    if (!panelRoot) return '';
    const nameInput = findProfileNameInput(panelRoot, isVisibleFn);
    if (nameInput && String(nameInput.value || '').trim()) {
      return String(nameInput.value || '').trim();
    }
    const sel = findProfileSelector(panelRoot, isVisibleFn);
    if (sel) {
      const clean = extractCleanElementLabel(sel);
      if (clean && !/^(select|choose|default|none|aucun|par d|untitled|no preset)/i.test(clean)) {
        return clean;
      }
    }
    return '';
  }

  function findDropdownOverlayContainers(panelRoot, selectorEl, doc, isVisibleFn) {
    const d = doc || (typeof document !== 'undefined' ? document : null);
    if (!d) return [];
    const isVis = typeof isVisibleFn === 'function' ? isVisibleFn : () => true;
    const panelOverlay = panelRoot && typeof panelRoot.closest === 'function'
      ? panelRoot.closest('.cdk-overlay-pane')
      : null;
    const out = [];
    const seen = new Set();
    const add = el => {
      if (!el || seen.has(el) || !isVis(el)) return;
      seen.add(el);
      out.push(el);
    };
    const menuPanels = d.querySelectorAll('.mat-mdc-select-panel, .mat-mdc-menu-panel, .mat-select-panel, .mat-menu-panel, [role="listbox"], [role="menu"]');
    for (const el of menuPanels) add(el);
    const panes = d.querySelectorAll('.cdk-overlay-pane');
    for (const pane of panes) {
      if (panelOverlay && pane === panelOverlay) continue;
      if (panelRoot && (pane === panelRoot || (typeof pane.contains === 'function' && pane.contains(panelRoot)))) continue;
      if (selectorEl && typeof pane.contains === 'function' && pane.contains(selectorEl)) continue;
      add(pane);
    }
    return out;
  }

  function findInstructionMenuItems(panelRoot, selectorEl, doc, isVisibleFn) {
    const isVis = typeof isVisibleFn === 'function' ? isVisibleFn : () => true;
    const seen = new Set();
    const out = [];
    const addEl = el => {
      if (!el || seen.has(el) || !isVis(el)) return;
      if (selectorEl && (el === selectorEl || (typeof el.contains === 'function' && el.contains(selectorEl)))) return;
      if (typeof el.closest === 'function' && el.closest('textarea')) return;
      seen.add(el);
      out.push(el);
    };
    const itemSel = 'mat-option, [role="option"], [role="menuitem"], [role="menuitemradio"], [role="menuitemcheckbox"], [role="listitem"], mat-list-item, .mat-mdc-option, .mat-mdc-menu-item, .mdc-list-item, button, a, li';
    const overlays = findDropdownOverlayContainers(panelRoot, selectorEl, doc, isVis);
    for (const container of overlays) {
      for (const el of container.querySelectorAll(itemSel)) addEl(el);
    }
    if (panelRoot) {
      const panelSel = 'mat-option, [role="option"], [role="menuitem"], [role="menuitemradio"], [role="menuitemcheckbox"], [role="listitem"], mat-list-item, [class*="instruction-item"], [class*="saved-instruction"]';
      for (const el of panelRoot.querySelectorAll(panelSel)) addEl(el);
    }
    return out;
  }

  function isProfileDropdownOpen(panelRoot, selectorEl, doc, isVisibleFn) {
    const isVis = typeof isVisibleFn === 'function' ? isVisibleFn : () => true;
    if (selectorEl && selectorEl.getAttribute('aria-expanded') === 'true') return true;
    const overlays = findDropdownOverlayContainers(panelRoot, selectorEl, doc, isVis);
    if (!overlays.length) return false;
    const optSel = 'mat-option, [role="option"], [role="menuitem"], [role="menuitemradio"], [role="menuitemcheckbox"], .mat-mdc-option, .mat-mdc-menu-item, button, li';
    for (const container of overlays) {
      const items = [...container.querySelectorAll(optSel)].filter(el => isVis(el) && (!selectorEl || el !== selectorEl));
      if (items.length > 0) return true;
    }
    return false;
  }

  function resolvePresetInjectionDecision(params) {
    const p = params || {};
    const targetConfig = p.targetConfig || {};
    const desiredName = targetConfig.profileName || targetConfig.exactName || '';
    if (p.forceNew) {
      return { action: 'create', chosenName: desiredName, writeFresh: true, reason: 'force_new' };
    }
    const currentName = String(p.currentName || '').trim();
    const selectedName = String(p.selectedName || '').trim();
    const currentText = String(p.currentText || '');
    const effectiveName = selectedName || currentName;
    const match = doesInstructionMatchConfig(currentText, effectiveName, targetConfig);
    if (match.matches) {
      return { action: 'update', chosenName: desiredName || effectiveName, writeFresh: false, reason: match.reason };
    }
    const candidates = [targetConfig.profileName, targetConfig.exactName, targetConfig.legacyName]
      .filter(Boolean)
      .map(normalizeInstructionName);
    const normEffective = normalizeInstructionName(effectiveName);
    const nameMatchesTarget = Boolean(normEffective && candidates.includes(normEffective));
    const isReboundNamed = /^rebound\s*\u00b7/i.test(normEffective);
    if (nameMatchesTarget && (match.hasReboundBlock || !currentText.trim() || isReboundNamed)) {
      // Strictly idempotent: update the existing Rebound preset in place instead of creating a duplicate with the same name.
      return { action: 'update', chosenName: desiredName || effectiveName, writeFresh: false, reason: 'same_name_rebound_update' };
    }
    if (selectedName && nameMatchesTarget) {
      return { action: 'collision_non_rebound', chosenName: targetConfig.exactName || desiredName, writeFresh: true, reason: 'non_rebound_same_name' };
    }
    if (match.reason === 'empty') {
      return { action: 'select_or_create_in_empty', chosenName: desiredName, writeFresh: true, reason: 'empty' };
    }
    return { action: 'select_or_create', chosenName: desiredName, writeFresh: true, reason: match.reason };
  }

  function buildSystemInstructions(opts) {
    const projects = (opts && Array.isArray(opts.projects) ? opts.projects : [])
      .filter(p => p && p.enabled !== false)
      .slice()
      .sort((a, b) => {
        const cmpName = String(a.name || '').toLowerCase().localeCompare(String(b.name || '').toLowerCase());
        if (cmpName !== 0) return cmpName;
        return normalizeFolderForConfig(a.folder).localeCompare(normalizeFolderForConfig(b.folder));
      });
    const toolsByProject = (opts && opts.toolsByProject) || {};
    const instructionsByProject = (opts && opts.instructionsByProject) || {};
    const cfg = buildInstructionConfig({ projects, toolsByProject, instructionsByProject });
    const multi = projects.length > 1;
    const primaryName = projects[0] ? projects[0].name : 'project';
    const metaJson = JSON.stringify({
      key: cfg.key,
      name: cfg.profileName,
      projects: cfg.projects.map(p => p.name),
    });

    const lines = [
      MARKER_START,
      META_PREFIX + metaJson + META_SUFFIX,
      'You are connected to local project folders through rebound-mcp (live local bridge, full-auto tool execution).',
      '',
      '## How to call tools',
      'Whenever you need to read, search, edit, run tests, or inspect git in the project, emit ONE <rebound_call> block wrapping strict JSON inside a ```json code fence (either a single object or a JSON array of calls):',
      '',
      '<rebound_call>',
      '```json',
      `{"project":"${primaryName}","tool":"batch_read","arguments":{"calls":[{"tool":"list_directory","arguments":{}},{"tool":"read_file","arguments":{"path":"AGENTS.md"}}]}}`,
      '```',
      '</rebound_call>',
      '',
      '## Strict execution rules',
      '1. ALWAYS wrap the JSON in a ```json code fence inside <rebound_call>...</rebound_call> so AI Studio Markdown never alters quotes, backslashes, underscores, asterisks, or backticks. Emit ONLY strict valid JSON (no comments, no trailing commas; escape double quotes as \\", backslashes as \\\\, and newlines as \\n inside strings).',
      '2. Prefer a SINGLE <rebound_call> block per turn (use batch_read for read-only calls only, batch for writes/commands, or a JSON array [{...}, {...}] inside one <rebound_call>...</rebound_call>).',
      '3. Immediately after the single closing </rebound_call> tag, END your response completely. NEVER repeat </rebound_call> and NEVER invent or guess <rebound_results>.',
      '4. Group writes with write_files, edit_file (edits[]), apply_patch, or batch. For large files, pass offset/limit to read_file.',
      '5. Always read AGENTS.md at the project root first if it exists, and follow its rules.',
      '6. When you have finished your task (no more tools needed), respond normally without any <rebound_call> tags.',
    ];

    if (multi) {
      lines.push(`7. Multiple projects are connected. Always include "project" set to one of: ${projects.map(p => `"${p.name}"`).join(', ')}.`);
    } else if (primaryName) {
      lines.push(`7. Always include "project":"${primaryName}" in every call so calls always route to this folder even when multiple projects are active in rebound-mcp.`);
    }

    lines.push('', '## Connected projects');
    for (const p of projects) {
      const pTools = Array.isArray(toolsByProject[p.id]) ? toolsByProject[p.id] : [];
      lines.push(`- **${p.name}**${p.folder ? ` (${p.folder})` : ''} — ${pTools.length} tools`);
      const inst = String(instructionsByProject[p.id] || '').trim();
      if (inst) {
        const compactInst = inst.split(/\r?\n/).filter(Boolean).slice(0, 12).join('\n  ');
        lines.push(`  Project instructions:\n  ${compactInst}`);
      }
    }

    // Deduplicate identical tool lists across projects to keep System Instructions compact.
    const toolSignatures = new Map();
    for (const p of projects) {
      const pTools = Array.isArray(toolsByProject[p.id]) ? toolsByProject[p.id] : [];
      const sig = pTools.map(t => t.name).join(',');
      if (!toolSignatures.has(sig)) {
        toolSignatures.set(sig, { names: [p.name], tools: pTools });
      } else {
        toolSignatures.get(sig).names.push(p.name);
      }
    }

    const metaTools = getMetaToolsForTransport(opts && opts.transport);
    const hasWebAgentSessions = projects.some(p =>
      (Array.isArray(toolsByProject[p.id]) ? toolsByProject[p.id] : []).some(t => t && t.name === 'web_agent_sessions')
    );
    const hasSwarmMeta = metaTools.some(mt => mt && mt.name === 'aistudio_spawn_swarm');
    if (!cfg.readOnly && (hasWebAgentSessions || hasSwarmMeta)) {
      const invokeTools = [];
      if (hasSwarmMeta) invokeTools.push('aistudio_spawn_swarm');
      if (hasWebAgentSessions) invokeTools.push('web_agent_sessions');
      lines.push(
        '',
        '## Multi-agent delegation (browser rights active)',
        `Because you have browser interaction rights, you can invoke and coordinate other AI agents in parallel using ${invokeTools.join(' or ')} (delegate subtasks, independent reviews, or cross-model checks, collect replies, and close worker tabs when done).`,
        'When using web_agent_sessions: ALWAYS start with action="detect_surface" to get your recommendedParentTargetId (same browser/profile/window), then call action="spawn" with parent_target_id + role + concise self-contained prompt (<= 6000 chars recommended, hard cap 16000; pass file paths rather than large pastes — spawn automatically tells the worker Auto-Continue is active) + calibrated effort ("low"/"medium" for simple tasks, "high"/"max"/"xhigh" for complex code/audits) + auto_continue (true for multi-turn, false for 1-turn) + estimated max_turns (e.g. 4-8 review, 12-25 coding+tests, 0=unlimited) + prompt_preset ("dev" or "general"). Check promptSubmitted=true, poll action="status" (live workerState & autoContinue progress), adjust via action="configure" if needed, collect action="read", and clean up with action="close". Always pass exact target_id (and call browser_upload(action="list_tabs") -> target_id before uploading) so nothing ever hits the wrong browser, profile, or active tab. Never use Playwright or external browser MCPs to open sibling AI chats (they launch a different profile). If parallel workers will edit the same Git repo, tell them to call manage_worktree(action="enter", name="<task>") first.'
      );
    }
    lines.push('', '## AI Studio self-control tools (dynamic runtime, bidirectional media & human-like UI)');
    lines.push('You can operate Google AI Studio itself like a human (list & pick 2026 models, adjust thinking up to xhigh, temperature, topP, outputLength, mediaResolution, structuredOutput + schema, stopSequences, Google Search, Google Maps, URL Context, Code Execution, Function Calling, attach local project files/images/video/audio/PDF/Office docs via native CDP upload, extract generated images/SVG/audio/video directly to disk, spawn Nano Banana 3 / TTS / Lyria / Omni media workers, inspect/click/rerun/branch UI controls via background CDP + independent virtual cursor, change bridge presets, branch clean handoff tabs, or launch Swarm workers) using the same <rebound_call> JSON syntax:');
    for (const mt of metaTools) {
      lines.push(compactToolLine(mt));
    }

    lines.push('', '## Available tools (* = required)');
    for (const group of toolSignatures.values()) {
      if (toolSignatures.size > 1) {
        lines.push(`### Tools for ${group.names.join(', ')}`);
      }
      for (const tool of group.tools) {
        lines.push(compactToolLine(tool));
      }
    }

    lines.push(MARKER_END);
    return lines.join('\n');
  }

  function buildInstructionProfileName(projectsOrOpts) {
    return buildInstructionConfig(projectsOrOpts).profileName;
  }

  function mergeSystemInstructions(existingText, reboundBlock) {
    const existing = String(existingText || '');
    const startIdx = existing.indexOf(MARKER_START);
    const endIdx = existing.indexOf(MARKER_END);
    if (startIdx !== -1 && endIdx !== -1 && endIdx > startIdx) {
      const before = existing.slice(0, startIdx).trimEnd();
      const after = existing.slice(endIdx + MARKER_END.length).trimStart();
      return [before, reboundBlock, after].filter(Boolean).join('\n\n');
    }
    const trimmed = existing.trim();
    if (!trimmed) return reboundBlock;
    return `${trimmed}\n\n${reboundBlock}`;
  }

  function stripTrailingCommasOutsideStrings(src) {
    let out = '';
    let inStr = false;
    let esc = false;
    for (let i = 0; i < src.length; i++) {
      const ch = src[i];
      if (inStr) {
        out += ch;
        if (esc) {
          esc = false;
        } else if (ch === '\\') {
          esc = true;
        } else if (ch === '"') {
          inStr = false;
        }
        continue;
      }
      if (ch === '"') {
        inStr = true;
        out += ch;
        continue;
      }
      if (ch === ',') {
        let j = i + 1;
        while (j < src.length && /\s/.test(src[j])) j++;
        if (j < src.length && (src[j] === '}' || src[j] === ']')) {
          continue;
        }
      }
      out += ch;
    }
    return out;
  }

  function repairJsonStringLiterals(src) {
    let out = '';
    let inStr = false;
    for (let i = 0; i < src.length; i++) {
      const ch = src[i];
      if (!inStr) {
        if (ch === '"') inStr = true;
        out += ch;
        continue;
      }
      if (ch === '\\') {
        const next = src[i + 1];
        if (next === undefined) {
          out += '\\\\';
          continue;
        }
        if (next === '"' || next === '\\' || next === '/' || next === 'b' || next === 'f' || next === 'n' || next === 'r' || next === 't') {
          out += '\\' + next;
          i++;
          continue;
        }
        if (next === 'u' && /^[0-9a-fA-F]{4}$/.test(src.slice(i + 2, i + 6))) {
          out += src.slice(i, i + 6);
          i += 5;
          continue;
        }
        // Invalid JSON escape (e.g. \s, \d, \w, \. in regexes or Windows paths): escape the backslash.
        out += '\\\\';
        continue;
      }
      if (ch === '"') {
        inStr = false;
        out += ch;
        continue;
      }
      const code = ch.charCodeAt(0);
      if (code < 0x20) {
        if (code === 0x0a) out += '\\n';
        else if (code === 0x0d) out += '\\r';
        else if (code === 0x09) out += '\\t';
        else out += '\\u' + code.toString(16).padStart(4, '0');
        continue;
      }
      out += ch;
    }
    return out;
  }

  function extractBalancedJsonSlice(src) {
    const s = String(src || '');
    const start = s.search(/[\[{]/);
    if (start === -1) return null;
    // Allow stripping short non-JSON UI banner prefixes (e.g. DeepSeek "jsonCopyDownload",
    // "jsonCopier...", "textCopier...", Qwen/AI Studio code headers) before { or [.
    if (start > 0) {
      const prefix = s.slice(0, start);
      if (prefix.length > 140 || /["}\]]/.test(prefix)) return null;
    }
    const openCh = s[start];
    const closeCh = openCh === '{' ? '}' : ']';
    let depth = 0;
    let inStr = false;
    let esc = false;
    for (let i = start; i < s.length; i++) {
      const ch = s[i];
      if (inStr) {
        if (esc) { esc = false; continue; }
        if (ch === '\\') { esc = true; continue; }
        if (ch === '"') inStr = false;
        continue;
      }
      if (ch === '"') { inStr = true; continue; }
      if (ch === openCh) depth++;
      else if (ch === closeCh) {
        depth--;
        if (depth === 0) {
          const suffix = s.slice(i + 1).trim();
          // Only strip trailing non-JSON UI chrome (e.g. "Copy", "Copier", closing fence)
          if (suffix && (suffix.length > 140 || /[\[{]/.test(suffix))) return null;
          return s.slice(start, i + 1);
        }
      }
    }
    return start > 0 ? s.slice(start) : null;
  }

  function tryParseJsonLoose(raw) {
    let s = String(raw || '').trim();
    // Strip optional markdown code fences or stray web-chat code-block headers
    // (e.g. "code JSON{...", "json\n{...", "jsonCopyDownload{...", "textCopier...{...")
    s = s.replace(/^```(?:[a-z0-9_-]+)?\s*/i, '').replace(/\s*```$/, '').trim();
    s = s.replace(/^(?:code\s+)?(?:json|javascript|js|text|plaintext|txt)\s*(?=[\[{])/i, '').trim();
    const tryAll = candidate => {
      try {
        return { ok: true, value: JSON.parse(candidate) };
      } catch (e1) {
        const noTrail = stripTrailingCommasOutsideStrings(candidate);
        try {
          return { ok: true, value: JSON.parse(noTrail) };
        } catch {
          const repaired = stripTrailingCommasOutsideStrings(repairJsonStringLiterals(candidate));
          try {
            return { ok: true, value: JSON.parse(repaired) };
          } catch {
            return { ok: false, error: e1.message || 'Invalid JSON', raw: candidate };
          }
        }
      }
    };
    const first = tryAll(s);
    if (first.ok) return first;
    const sliced = extractBalancedJsonSlice(s);
    if (sliced && sliced !== s) {
      const second = tryAll(sliced);
      if (second.ok) return second;
    }
    return first;
  }

  function pushParsedCallObj(calls, obj, rawFallback) {
    if (!obj || typeof obj !== 'object' || Array.isArray(obj)) {
      calls.push({
        valid: false,
        error: 'Expected a JSON object inside <rebound_call>',
        raw: rawFallback.slice(0, 600),
        project: '',
        tool: '',
        arguments: {},
        hash: fnv1aHex(rawFallback),
      });
      return;
    }
    const tool = String(obj.tool || obj.name || '').trim();
    if (!tool) {
      calls.push({
        valid: false,
        error: 'Missing "tool" property inside <rebound_call>',
        raw: rawFallback.slice(0, 600),
        project: '',
        tool: '',
        arguments: {},
        hash: fnv1aHex(rawFallback),
      });
      return;
    }
    const args = (obj.arguments && typeof obj.arguments === 'object' && !Array.isArray(obj.arguments))
      ? obj.arguments
      : (obj.args && typeof obj.args === 'object' && !Array.isArray(obj.args))
        ? obj.args
        : {};
    const project = String(obj.project || '').trim();
    calls.push({
      valid: true,
      project,
      tool,
      arguments: args,
      isWrite: isWriteTool(tool),
      hash: fnv1aHex(`${project}|${tool}|${JSON.stringify(args)}`),
    });
  }

  // Finds the closing tag of the call whose body starts at `from`. A tag written inside a JSON string is content.
  // Broken quotes hide the real tag: a finished answer then falls back to the first tag, an answer still being
  // written accepts a tag alone on its line.
  function findCallEnd(text, from, streaming) {
    const re = /"|\\|<\/rebound_call>/gi;
    re.lastIndex = from;
    let inStr = false;
    let first = null;
    let m;
    while ((m = re.exec(text)) !== null) {
      if (m[0] === '\\') {
        if (inStr) re.lastIndex = m.index + 2;
        continue;
      }
      if (m[0] === '"') {
        inStr = !inStr;
        continue;
      }
      if (!inStr && !first) return m;
      const alone = /\n\s*$/.test(text.slice(from, m.index)) && /^\s*(?:\n|$|<)/.test(text.slice(re.lastIndex));
      if (streaming ? (!inStr || alone) : tryParseJsonLoose(text.slice(from, m.index)).ok) return m;
      first = first || m;
    }
    return streaming ? null : first;
  }

  // Splits an answer into its call bodies and the text around them (<rebound_results> blocks and our own system
  // instructions are dropped, only outside the calls). While streaming, results are kept and a call still being
  // written is returned as text without its JSON strings.
  function splitReboundCalls(text, streaming) {
    const re = /<rebound_call\b[^>]*>|<rebound_results\b[^>]*>|<!-- REBOUND_MCP_START -->/gi;
    const bodies = [];
    const around = [''];
    let pos = 0;
    let m;
    while ((m = re.exec(text)) !== null) {
      const start = re.lastIndex;
      let stop = -1;
      if (/^<rebound_call/i.test(m[0])) {
        const end = findCallEnd(text, start, streaming);
        if (!end && !streaming) break;
        around[around.length - 1] += text.slice(pos, m.index);
        if (!end) {
          around.push(text.slice(start).replace(/"(?:[^"\\]|\\[\s\S])*(?:"|$)/g, '""'));
          return { bodies, around };
        }
        around.push('');
        bodies.push(text.slice(start, end.index));
        stop = end.index + end[0].length;
      } else {
        const isResults = m[0][1] !== '!';
        if (isResults && streaming) continue;
        const close = isResults ? /<\/rebound_results>/gi : /<!-- REBOUND_MCP_END -->/g;
        close.lastIndex = start;
        const end = close.exec(text);
        if (!end) continue;
        around[around.length - 1] += text.slice(pos, m.index);
        stop = end.index + end[0].length;
      }
      pos = stop;
      re.lastIndex = stop;
    }
    around[around.length - 1] += text.slice(pos);
    return { bodies, around };
  }

  function detectRunawayLoop(rawText) {
    const text = String(rawText || '');
    if (!text) return { runaway: false, reason: '' };
    const { around } = splitReboundCalls(text, true);
    const after = around.slice(1);
    if (after.some(s => /^\s*<\/rebound_call>/i.test(s)) || around.some(s => /(?:<\/rebound_call>\s*){2,}/i.test(s))) {
      return { runaway: true, reason: 'repeated </rebound_call> closing tags' };
    }
    if (after.some(s => /<rebound_results\b/i.test(s))) {
      return { runaway: true, reason: 'hallucinated <rebound_results> after tool call' };
    }
    if (after.length > 12) {
      return { runaway: true, reason: `excessive <rebound_call> blocks (${after.length})` };
    }
    return { runaway: false, reason: '' };
  }

  // Words after the last call: it may be a quoted example ("never run this: ... it would delete everything").
  // Closing tags, code fences, [REBOUND_*] tags and a one-word button label are not words of the answer.
  function hasProseAfterCalls(tail) {
    const rest = String(tail || '')
      .replace(/<rebound_results\b[\s\S]*$/i, ' ')
      .replace(/\[REBOUND_[^\]]*\]|<\/?rebound_\w+[^>]*>/gi, ' ');
    return /\p{L}{2,}[^\p{L}]+\p{L}{2,}/u.test(rest);
  }

  function extractToolCalls(rawText) {
    const text = String(rawText || '');
    if (!text || !text.includes('<rebound_call')) return [];
    // Never parse anything inside <rebound_results> or our own system instructions markers.
    const { bodies, around } = splitReboundCalls(text, false);

    const calls = [];
    for (const body of bodies) {
      const inner = body.trim();
      if (!inner) continue;
      // Ignore documentation template placeholders
      if (inner.includes('"<tool_name>"') || inner.includes('"<project_name>"')) continue;
      const parsed = tryParseJsonLoose(inner);
      if (!parsed.ok) {
        calls.push({
          valid: false,
          error: `Malformed JSON inside <rebound_call>: ${parsed.error}. Tip: wrap the JSON in a \`\`\`json code fence inside <rebound_call>...</rebound_call> and escape inner quotes as \\" and backslashes as \\\\.`,
          raw: inner.slice(0, 600),
          project: '',
          tool: '',
          arguments: {},
          hash: fnv1aHex(inner),
        });
        continue;
      }
      const val = parsed.value;
      if (Array.isArray(val)) {
        for (const item of val) {
          pushParsedCallObj(calls, item, inner);
        }
        continue;
      }
      pushParsedCallObj(calls, val, inner);
    }
    if (hasProseAfterCalls(around[around.length - 1])) {
      calls.forEach(c => { if (c.isWrite) c.needsApproval = true; });
    }
    return calls;
  }

  function stripAnsiCodes(str) {
    const s = String(str || '');
    if (!s || !s.includes('\u001b')) return s;
    return s
      .replace(/\u001b\[[0-9;?]*[ -/]*[@-~]/g, '')
      .replace(/\u001b\][^\u0007\u001b]*(?:\u0007|\u001b\\)/g, '')
      .replace(/\u001b[@-Z\\-_]/g, '');
  }

  function detectBatchSubErrors(text) {
    const s = String(text || '');
    const markerRe = /(?:^|\n)(===== \[\d+\][^\n]*=====)/g;
    const starts = [];
    let m;
    while ((m = markerRe.exec(s)) !== null) {
      starts.push(m[0].startsWith('\n') ? m.index + 1 : m.index);
    }
    if (!starts.length) return { subErrors: 0, subTotal: 0 };
    let subErrors = 0;
    for (let i = 0; i < starts.length; i++) {
      const end = i + 1 < starts.length ? starts[i + 1] : s.length;
      const sec = s.slice(starts[i], end);
      const nl = sec.indexOf('\n');
      const body = nl === -1 ? '' : sec.slice(nl + 1);
      const lines = body.split(/\r?\n/);
      const failed = lines.some(l => {
        const t = l.trimStart();
        if (t.startsWith('ERROR:') || t.startsWith('[error]')) return true;
        const ec = t.match(/^Exit code:\s*(-?\d+)\b/);
        return Boolean(ec && ec[1] !== '0');
      });
      if (failed) subErrors += 1;
    }
    return { subErrors, subTotal: starts.length };
  }

  function extractNumberedLine(line) {
    const m = String(line || '').match(/^\s*(\d{1,8})\s*\|/);
    if (!m) return null;
    const n = Number(m[1]);
    return Number.isFinite(n) && n > 0 ? n : null;
  }

  function truncateSmart(str, maxChars) {
    const s = String(str || '');
    if (s.length <= maxChars) return s;
    let headLen = Math.floor(maxChars * 0.72);
    const tailBudget = Math.max(200, maxChars - headLen - 160);
    let tailStart = Math.max(headLen, s.length - tailBudget);

    const headNl = s.lastIndexOf('\n', headLen);
    if (headNl > Math.floor(headLen / 2)) {
      headLen = headNl;
    }
    const tailNl = s.indexOf('\n', tailStart);
    if (tailNl !== -1 && tailNl + 1 < s.length && (s.length - (tailNl + 1)) >= 80) {
      tailStart = tailNl + 1;
    }

    const head = s.slice(0, headLen);
    const tail = s.slice(tailStart);
    const omitted = Math.max(0, s.length - head.length - tail.length);

    let lastHeadLn = null;
    const headLines = head.split(/\r?\n/);
    for (let i = headLines.length - 1; i >= 0; i--) {
      const n = extractNumberedLine(headLines[i]);
      if (n !== null) {
        lastHeadLn = n;
        break;
      }
    }
    let firstTailLn = null;
    const tailLines = tail.split(/\r?\n/);
    for (let i = 0; i < tailLines.length; i++) {
      const n = extractNumberedLine(tailLines[i]);
      if (n !== null) {
        firstTailLn = n;
        break;
      }
    }

    const marker = (lastHeadLn !== null && firstTailLn !== null && firstTailLn > lastHeadLn + 1)
      ? `... [truncated ${omitted} chars (~lines ${lastHeadLn + 1}-${firstTailLn - 1} omitted) — re-read with read_file(offset=${lastHeadLn + 1}, limit=${firstTailLn - lastHeadLn - 1})] ...`
      : `... [truncated ${omitted} chars by rebound-mcp bridge] ...`;
    return `${head}\n\n${marker}\n\n${tail}`;
  }

  // Water-fill truncation for batch_read / batch outputs split by "===== [N] ... =====" headers,
  // so small sub-results stay 100% intact and middle files never vanish completely.
  function truncateBatchSections(str, maxChars) {
    const s = String(str || '');
    if (s.length <= maxChars) return s;
    const markerRe = /(?:^|\n)(===== \[\d+\][^\n]*=====)/g;
    const starts = [];
    let m;
    while ((m = markerRe.exec(s)) !== null) {
      const idx = m[0].startsWith('\n') ? m.index + 1 : m.index;
      starts.push(idx);
    }
    if (starts.length < 2) {
      return truncateSmart(s, maxChars);
    }
    const prefix = starts[0] > 0 ? s.slice(0, starts[0]) : '';
    const sections = [];
    for (let i = 0; i < starts.length; i++) {
      const end = i + 1 < starts.length ? starts[i + 1] : s.length;
      sections.push(s.slice(starts[i], end).trimEnd());
    }
    const overhead = prefix.length + sections.length * 2;
    let remainingBudget = Math.max(sections.length * 300, maxChars - overhead);
    const caps = new Array(sections.length).fill(0);
    const pending = sections.map((_, i) => i);

    while (pending.length) {
      const share = Math.max(300, Math.floor(remainingBudget / pending.length));
      let settledAny = false;
      for (let k = pending.length - 1; k >= 0; k--) {
        const idx = pending[k];
        if (sections[idx].length <= share) {
          caps[idx] = sections[idx].length;
          remainingBudget -= sections[idx].length;
          pending.splice(k, 1);
          settledAny = true;
        }
      }
      if (!settledAny) {
        const finalShare = Math.max(300, Math.floor(remainingBudget / pending.length));
        for (const idx of pending) caps[idx] = finalShare;
        break;
      }
    }

    const out = sections.map((sec, i) => truncateSmart(sec, caps[i]));
    return (prefix ? prefix : '') + out.join('\n\n');
  }

  // Image blocks of an MCP result as { mimeType, data } (base64), for the page to attach to the reply.
  function extractMcpImages(resultObj) {
    if (!resultObj || !Array.isArray(resultObj.content)) return [];
    return resultObj.content
      .filter(b => b && b.type === 'image' && typeof b.data === 'string' && b.data)
      .map(b => ({ mimeType: b.mimeType || 'image/png', data: b.data }));
  }

  // Full multimodal media extractor: images, audio, and embedded binary resources (video/mp4, video/webm, application/pdf).
  function extractMcpMedia(resultObj) {
    if (!resultObj || !Array.isArray(resultObj.content)) return [];
    const out = [];
    for (const b of resultObj.content) {
      if (!b || typeof b !== 'object') continue;
      if ((b.type === 'image' || b.type === 'audio') && typeof b.data === 'string' && b.data) {
        out.push({
          kind: b.type,
          mimeType: b.mimeType || (b.type === 'audio' ? 'audio/mpeg' : 'image/png'),
          data: b.data,
          filename: typeof b.filename === 'string' ? b.filename : '',
        });
      } else if (b.type === 'resource' && b.resource && typeof b.resource.blob === 'string' && b.resource.blob) {
        const mime = b.resource.mimeType || 'application/octet-stream';
        const uri = String(b.resource.uri || '');
        const fname = uri ? decodeURIComponent(uri.split('/').pop() || '') : '';
        out.push({
          kind: mime.startsWith('video/') ? 'video' : mime.startsWith('audio/') ? 'audio' : mime === 'application/pdf' ? 'pdf' : 'file',
          mimeType: mime,
          data: b.resource.blob,
          filename: fname,
        });
      }
    }
    return out;
  }

  function formatStateMetaTag(stateMeta) {
    if (!stateMeta || typeof stateMeta !== 'object') return '';
    const attrs = [];
    const pushAttr = (k, v) => {
      if (v === undefined || v === null || v === '') return;
      attrs.push(`${k}="${String(v).replace(/"/g, "'")}"`);
    };
    pushAttr('model', stateMeta.model);
    pushAttr('profile', stateMeta.profile);
    pushAttr('thinking', stateMeta.thinkingLevel);
    if (typeof stateMeta.temperature === 'number') pushAttr('temp', stateMeta.temperature);
    if (typeof stateMeta.topP === 'number') pushAttr('top_p', stateMeta.topP);
    if (stateMeta.mediaResolution) pushAttr('media_res', stateMeta.mediaResolution);
    if (Number(stateMeta.outputLength) > 0) {
      pushAttr('output', stateMeta.outputMax ? `${stateMeta.outputLength}/${stateMeta.outputMax}` : stateMeta.outputLength);
    }
    if (stateMeta.tools && typeof stateMeta.tools === 'object') {
      const enabledTools = Object.entries(stateMeta.tools)
        .filter(([, v]) => v === true)
        .map(([k]) => k);
      if (enabledTools.length) pushAttr('tools_on', enabledTools.join(','));
    }
    if (stateMeta.context && Number(stateMeta.context.used) > 0) {
      pushAttr('context', `${stateMeta.context.used}/${stateMeta.context.limit} (${stateMeta.context.pct}%)`);
    }
    if (stateMeta.turns && typeof stateMeta.turns === 'object') {
      const usedT = Number(stateMeta.turns.used || 0);
      const maxT = Number(stateMeta.turns.max);
      pushAttr('turns', maxT === 0 ? `${usedT}/unlimited` : `${usedT}/${maxT || 25}`);
    }
    if (stateMeta.surface) pushAttr('surface', stateMeta.surface);
    if (!attrs.length) return '';
    return `<aistudio_state ${attrs.join(' ')} />`;
  }

  const CLOSING_LESSONS = 'what this session learned (each non-trivial error fixed: cause, what to do, evidence)';

  function buildTurnLimitWrapUpNotice(usedTurns, maxTurns, opts) {
    const mcpHint = opts && opts.mcpName ? String(opts.mcpName).trim() : 'Rebound MCP / @Rebound Mcp/<project>';
    const cap = Number(maxTurns || 0);
    const used = Number(usedTurns || 0);
    if (!Number.isFinite(cap) || cap <= 0 || used < cap) return '';
    return `<rebound_notice type="turn_limit_reached" turns="${used}/${cap}">\nTURN LIMIT REACHED (${used}/${cap}): Automated execution is ending now because your configured Rebound MCP turn limit is reached. Wrap up cleanly for the next session: summarize what is completed, state exact current status and remaining next steps for the next session (noting any NEXT_SESSION.md / plan_manage updates needed), do NOT start new work or emit further <rebound_call> blocks, state in your reply ${CLOSING_LESSONS} so the next session records it first (\`learn\` skill if available; nothing new: say so), give a short, simple copy-paste prompt for the next session that explicitly mentions the MCP (${mcpHint}), and end with [REBOUND_DONE].\n</rebound_notice>`;
  }

  function buildSessionQuotaWrapUpNotice(quotaPct, thresholdPct, reason, opts) {
    const mcpHint = opts && opts.mcpName ? String(opts.mcpName).trim() : 'Rebound MCP / @Rebound Mcp/<project>';
    const pct = Math.round(Number(quotaPct || 0));
    const thr = Math.max(50, Math.min(99, Math.round(Number(thresholdPct || 90) || 90)));
    if (!Number.isFinite(pct) || pct < thr) return '';
    const why = String(reason || 'session_quota').replace(/"/g, "'");
    const turnsMatch = /^turns_(\d+)_of_(\d+)$/.exec(why);
    if (turnsMatch) {
      return `<rebound_notice type="session_quota_wrap_up" quota="${pct}%" threshold="${thr}%" reason="${why}">\nTURN LIMIT WRAP-UP (${turnsMatch[1]}/${turnsMatch[2]} — ${pct}% >= ${thr}% of configured Rebound MCP turn limit): Approaching your configured turn cap. Wrap up cleanly for the next session now: finish or safely checkpoint any in-progress edit, update NEXT_SESSION.md and plan_manage with exact remaining steps, run verification/commit if ready, do NOT start new tasks, record ${CLOSING_LESSONS} with the \`learn\` skill if available, otherwise in the project pitfalls file or AGENTS.md (nothing new: say so), then give a short, simple copy-paste prompt for the next session that explicitly mentions the MCP (${mcpHint}), and end with [REBOUND_DONE].\n</rebound_notice>`;
    }
    return `<rebound_notice type="session_quota_wrap_up" quota="${pct}%" threshold="${thr}%" reason="${why}">\nSESSION QUOTA WRAP-UP (${pct}% >= ${thr}% — anti-model-degradation): To preserve reasoning quality before context saturation, wrap up this session cleanly now: finish or safely checkpoint any in-progress edit, update NEXT_SESSION.md and plan_manage with exact remaining steps, run verification/commit if ready, do NOT start new tasks, record ${CLOSING_LESSONS} with the \`learn\` skill if available, otherwise in the project pitfalls file or AGENTS.md (nothing new: say so), then give a short, simple copy-paste prompt for the next session that explicitly mentions the MCP (${mcpHint}), and end with [REBOUND_DONE].\n</rebound_notice>`;
  }

  function compareSemver(a, b) {
    const parse = v => String(v || '').trim().replace(/^v/i, '').split('-')[0].split('.').map(n => parseInt(n, 10) || 0);
    const pa = parse(a);
    const pb = parse(b);
    const len = Math.max(pa.length, pb.length, 3);
    for (let i = 0; i < len; i++) {
      const da = pa[i] || 0;
      const db = pb[i] || 0;
      if (da > db) return 1;
      if (da < db) return -1;
    }
    return 0;
  }

  function planExtensionAutoReload(opts) {
    const o = opts || {};
    const runningVersion = String(o.runningVersion || '').trim();
    const targetVersion = String(o.targetVersion || '').trim();
    const nowMs = Number(o.nowMs || Date.now());
    const windowMs = Number(o.windowMs || 600000);
    const maxAttempts = Math.max(1, Number(o.maxAttempts || 2));
    if (!runningVersion || !targetVersion || compareSemver(targetVersion, runningVersion) <= 0) {
      return { shouldReload: false, reason: 'up_to_date', nextGuard: null };
    }
    const prev = o.guardState && typeof o.guardState === 'object' ? o.guardState : null;
    const sameWindow = Boolean(
      prev &&
      prev.targetVersion === targetVersion &&
      Number(prev.firstAttemptAt || 0) > 0 &&
      (nowMs - Number(prev.firstAttemptAt)) < windowMs
    );
    const prevAttempts = sameWindow ? (Number(prev.attempts || 0) || 0) : 0;
    if (prevAttempts >= maxAttempts) {
      return { shouldReload: false, reason: 'loop_guard', nextGuard: prev };
    }
    return {
      shouldReload: true,
      reason: 'newer_version',
      nextGuard: {
        targetVersion,
        attempts: prevAttempts + 1,
        firstAttemptAt: sameWindow ? Number(prev.firstAttemptAt) : nowMs,
        lastAttemptAt: nowMs,
      },
    };
  }

  function formatToolResults(results, opts) {
    const list = Array.isArray(results) ? results : [];
    const explicitMaxPer = opts && opts.maxCharsPerResult ? Number(opts.maxCharsPerResult) : 0;
    const maxTotal = (opts && opts.maxTotalChars) || 220000;
    const parts = ['<rebound_results>'];
    const stateTag = formatStateMetaTag(opts && opts.stateMeta);
    if (stateTag) parts.push(stateTag);
    let budget = maxTotal - 120 - stateTag.length;

    for (let i = 0; i < list.length; i++) {
      const r = list[i];
      const remaining = list.length - i;
      const projAttr = r.project ? ` project="${String(r.project).replace(/"/g, "'")}"` : '';
      const msAttr = typeof r.ms === 'number' ? ` ms="${r.ms}"` : '';
      const toolAttr = String(r.tool || 'unknown').replace(/"/g, "'");
      const rawBody = stripAnsiCodes(r.ok ? (r.text || '') : (r.error || r.text || ''));
      let subErrors = Number(r.subErrors || 0) || 0;
      let subTotal = Number(r.subTotal || 0) || 0;
      if (r.ok && (toolAttr === 'batch' || toolAttr === 'batch_read') && !subTotal) {
        const sub = detectBatchSubErrors(rawBody);
        subErrors = sub.subErrors;
        subTotal = sub.subTotal;
      }
      const status = !r.ok ? 'error' : (subErrors > 0 ? 'partial_error' : 'ok');
      const errAttr = (subErrors > 0 && subTotal > 0) ? ` errors="${subErrors}/${subTotal}"` : '';
      const share = Math.floor(budget / remaining);
      const dynamicCap = explicitMaxPer > 0
        ? explicitMaxPer
        : (remaining === 1
          ? Math.min(200000, budget)
          : (budget >= 96000
            ? Math.min(110000, Math.max(48000, share))
            : Math.min(110000, Math.max(800, share))));
      const allowed = Math.max(400, Math.min(dynamicCap, budget));
      const body = rawBody.length > allowed ? truncateBatchSections(rawBody, allowed) : rawBody;
      budget = Math.max(0, budget - (body.length + 100));
      parts.push(`<result tool="${toolAttr}"${projAttr} status="${status}"${errAttr}${msAttr}>`);
      parts.push(body);
      parts.push('</result>');
    }

    parts.push('</rebound_results>');
    return parts.join('\n');
  }

  function sanitizeGeminiSchema(node) {
    if (!node || typeof node !== 'object') return { type: 'STRING' };
    const out = {};
    const rawType = Array.isArray(node.type)
      ? (node.type.find(t => t !== 'null') || 'string')
      : (node.type || (node.properties ? 'object' : 'string'));
    const typeMap = {
      string: 'STRING',
      number: 'NUMBER',
      integer: 'INTEGER',
      boolean: 'BOOLEAN',
      array: 'ARRAY',
      object: 'OBJECT',
    };
    out.type = typeMap[String(rawType).toLowerCase()] || 'STRING';
    if (typeof node.description === 'string' && node.description.trim()) {
      out.description = node.description.trim().slice(0, 300);
    }
    if (Array.isArray(node.enum) && node.enum.length && out.type === 'STRING') {
      out.enum = node.enum.map(String);
    }
    if (out.type === 'ARRAY') {
      out.items = sanitizeGeminiSchema(node.items || { type: 'string' });
    }
    if (out.type === 'OBJECT') {
      const props = (node.properties && typeof node.properties === 'object') ? node.properties : {};
      const cleanProps = {};
      for (const [k, v] of Object.entries(props)) {
        cleanProps[k] = sanitizeGeminiSchema(v);
      }
      out.properties = cleanProps;
      if (Array.isArray(node.required) && node.required.length) {
        const validReq = node.required.filter(k => Object.prototype.hasOwnProperty.call(cleanProps, k));
        if (validReq.length) out.required = validReq;
      }
    }
    return out;
  }

  function toGeminiFunctionDeclarations(tools, opts) {
    const projectNames = opts && Array.isArray(opts.projectNames) ? opts.projectNames.filter(Boolean) : [];
    const multiProject = projectNames.length > 1;
    const includeMeta = Boolean(opts && opts.includeMetaTools);
    const baseList = Array.isArray(tools) ? [...tools] : [];
    if (includeMeta) {
      const seen = new Set(baseList.map(t => String((t && t.name) || '').trim()));
      for (const mt of getMetaToolsForTransport(opts && opts.transport)) {
        if (!seen.has(mt.name)) {
          baseList.push(mt);
          seen.add(mt.name);
        }
      }
    }
    return baseList.map(t => {
      const name = String(t.name || '').trim();
      const isMeta = isAiStudioMetaTool(name);
      const decl = {
        name,
        description: String(t.description || '').replace(/\s+/g, ' ').trim().slice(0, 300),
      };
      const schema = (t && t.inputSchema) || {};
      const rawProps = (schema.properties && typeof schema.properties === 'object') ? schema.properties : {};
      const filteredProps = {};
      for (const [k, v] of Object.entries(rawProps)) {
        if (k === 'idempotency_key') continue;
        filteredProps[k] = v;
      }
      const reqList = Array.isArray(schema.required) ? schema.required.filter(k => k !== 'idempotency_key') : [];
      if (multiProject) {
        if (!isMeta && !filteredProps.project) {
          filteredProps.project = {
            type: 'string',
            enum: projectNames,
            description: 'Target connected rebound-mcp project name',
          };
          if (!reqList.includes('project')) reqList.unshift('project');
        } else if (isMeta && filteredProps.project && !filteredProps.project.enum) {
          // Meta-tools that optionally target a project get the enum hint without forcing required on non-project meta-tools.
          filteredProps.project = Object.assign({}, filteredProps.project, { enum: projectNames });
        }
      }
      if (Object.keys(filteredProps).length > 0) {
        decl.parameters = sanitizeGeminiSchema({
          type: 'object',
          properties: filteredProps,
          required: reqList,
        });
      }
      return decl;
    });
  }

  function buildGeminiFunctionDeclarationsForProjects(projects, toolsByProject, opts) {
    const active = (Array.isArray(projects) ? projects : []).filter(p => p && p.enabled !== false && p.connected !== false);
    const map = toolsByProject || {};
    const projectNames = active.map(p => String(p.name || '').trim()).filter(Boolean);
    const byName = new Map();
    for (const p of active) {
      const list = Array.isArray(map[p.id]) ? map[p.id] : [];
      for (const tool of list) {
        if (tool && tool.name && !byName.has(tool.name)) {
          byName.set(tool.name, tool);
        }
      }
    }
    for (const mt of getMetaToolsForTransport(opts && opts.transport)) {
      if (!byName.has(mt.name)) byName.set(mt.name, mt);
    }
    return toGeminiFunctionDeclarations([...byName.values()], { projectNames });
  }

  function isDisallowedRunButtonMeta(rawMeta) {
    const raw = String(rawMeta || '').trim();
    if (!raw) return false;
    const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
    return /\b(stop|arreter|arret|cancel|annuler|rerun|re-run|regenerate|regenerer|retry|reessayer|settings|parametres|parametre|clear|effacer|reset|reinitialiser|delete|supprimer|feedback|commentaire)\b/i.test(ascii);
  }

  function isNewAiStudioChatSaveTransition(prevUrl, nextUrl) {
    try {
      const p1 = new URL(String(prevUrl || '')).pathname.replace(/\/+$/, '');
      const p2 = new URL(String(nextUrl || '')).pathname.replace(/\/+$/, '');
      const wasNew = /\/prompts\/new_chat$/i.test(p1);
      const isSaved = /^\/(?:u\/\d+\/)?prompts\/[^/]+$/i.test(p2) && !/\/prompts\/new_chat$/i.test(p2);
      return wasNew && isSaved;
    } catch {
      return false;
    }
  }

  return {
    MARKER_START,
    MARKER_END,
    TURN_LIMIT_PRESETS,
    TURN_DELAY_PRESETS,
    RESULT_BUDGET_PRESETS,
    CONTEXT_THRESHOLD_PRESETS,
    AISTUDIO_META_TOOLS,
    CDP_ONLY_META_TOOLS,
    isAiStudioMetaTool,
    getMetaToolsForTransport,
    formatStateMetaTag,
    buildTurnLimitWrapUpNotice,
    buildSessionQuotaWrapUpNotice,
    compareSemver,
    planExtensionAutoReload,
    fnv1aHex,
    isWriteTool,
    supportsIdempotencyKey,
    sanitizeMcpError,
    shouldRetryMcpError,
    stripReadFileFormatting,
    buildIdempotencyKey,
    normalizeMcpUrl,
    parseReboundImport,
    compactToolLine,
    buildSystemInstructions,
    buildInstructionConfig,
    buildInstructionProfileName,
    parseInstructionMeta,
    doesInstructionMatchConfig,
    filterSelectedProjects,
    planInstructionAction,
    normalizeInstructionName,
    stripMaterialIconTokens,
    extractCleanElementLabel,
    isCreateInstructionText,
    itemMatchesCandidateName,
    findProfileNameInput,
    findProfileSelector,
    readCurrentInstructionProfileName,
    findInstructionMenuItems,
    isProfileDropdownOpen,
    resolvePresetInjectionDecision,
    mergeSystemInstructions,
    isDisallowedRunButtonMeta,
    isNewAiStudioChatSaveTransition,
    detectRunawayLoop,
    extractToolCalls,
    stripAnsiCodes,
    detectBatchSubErrors,
    truncateSmart,
    truncateBatchSections,
    formatToolResults,
    extractMcpImages,
    extractMcpMedia,
    toGeminiFunctionDeclarations,
    buildGeminiFunctionDeclarationsForProjects,
  };
});
