(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) {
    module.exports = api;
  }
  if (root) {
    root.ReboundProtocol = api;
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

  const AISTUDIO_META_TOOLS = [
    {
      name: 'aistudio_get_state',
      description: 'Inspect current AI Studio runtime settings (active model, thinking level, temperature, output length, Google Search / URL Context / Code Execution / Function Calling toggles, context usage %).',
      inputSchema: { type: 'object', properties: {} },
    },
    {
      name: 'aistudio_configure',
      description: 'Dynamically change your own AI Studio settings for subsequent turns (model, thinking, thinkingBudget, temperature, outputLength or "max", googleSearch, urlContext, codeExecution, functionCalling).',
      inputSchema: {
        type: 'object',
        properties: {
          model: { type: 'string', description: 'Model name hint (e.g. "gemini 3 pro", "gemini 2.5 pro", "flash")' },
          thinking: { type: 'string', enum: ['off', 'low', 'medium', 'high'], description: 'Thinking level' },
          thinkingBudget: { type: 'integer', description: 'Optional thinking token budget (0..32768)' },
          temperature: { type: 'number', description: 'Sampling temperature (0.0..2.0)' },
          outputLength: { type: 'string', description: 'Max output tokens number or "max"' },
          googleSearch: { type: 'boolean', description: 'Enable/disable Grounding with Google Search' },
          urlContext: { type: 'boolean', description: 'Enable/disable URL Context' },
          codeExecution: { type: 'boolean', description: 'Enable/disable Code Execution' },
          functionCalling: { type: 'boolean', description: 'Enable/disable Native Function Calling' },
        },
      },
    },
    {
      name: 'aistudio_apply_profile',
      description: 'Apply a complete AI Studio Run Settings preset profile in one call.',
      inputSchema: {
        type: 'object',
        properties: {
          profile: { type: 'string', enum: ['architect', 'deep_code', 'fast_exec', 'debug_audit', 'multimodal'], description: 'Target profile id' },
        },
        required: ['profile'],
      },
    },
    {
      name: 'aistudio_branch_handoff',
      description: 'Open a fresh AI Studio tab pre-seeded with a clean context handoff summary (recommended when context >60% full or changing phase).',
      inputSchema: {
        type: 'object',
        properties: {
          summary: { type: 'string', description: 'Optional concise progress summary to include in the handoff' },
          nextSteps: { type: 'string', description: 'Optional next steps for the fresh tab' },
        },
      },
    },
    {
      name: 'aistudio_spawn_swarm',
      description: 'Launch parallel AI Studio worker tabs (with optional isolated Git worktrees and Compare review tab) to divide independent subtasks.',
      inputSchema: {
        type: 'object',
        properties: {
          goal: { type: 'string', description: 'Overall goal shared by all swarm workers' },
          tasks: { type: 'array', items: { type: 'string' }, description: '2 to 5 independent worker tasks' },
          useWorktrees: { type: 'boolean', description: 'Isolate each worker in its own Git worktree (default true)' },
          openCompare: { type: 'boolean', description: 'Open a Compare review tab (default true)' },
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

  function buildIdempotencyKey(turnId, callIndex, tool, args) {
    const cleanTurn = String(turnId || '').trim().replace(/[^a-zA-Z0-9_-]/g, '');
    if (cleanTurn) {
      return `aistudio-${cleanTurn}-${String(callIndex)}`.slice(0, 128);
    }
    const payload = JSON.stringify({ t: String(turnId || ''), i: callIndex, tool, args: args || {} });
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

  function normalizeMcpUrl(raw) {
    const trimmed = String(raw || '').trim();
    if (!trimmed) return '';
    try {
      const u = new URL(trimmed);
      if (u.protocol !== 'http:' && u.protocol !== 'https:') return '';
      return u.toString();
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
        .map(s => s.trim().toLowerCase());
      const savedHit = savedNames.find(nm => candidates.includes(nm.toLowerCase())) || '';
      if (savedHit) {
        return {
          action: 'update',
          targetName: desiredName || savedHit,
          currentName,
          preservesCurrent: Boolean(currentName && currentName.toLowerCase() !== savedHit.toLowerCase()),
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

  function buildSystemInstructions(opts) {
    const projects = (opts && Array.isArray(opts.projects) ? opts.projects : []).filter(p => p && p.enabled !== false);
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

    lines.push('', '## AI Studio self-control tools (dynamic runtime)');
    lines.push('You can dynamically inspect and adapt AI Studio itself (model, thinking, temperature, output length, Google Search, URL Context, Code Execution, profiles, clean branch handoff, or parallel Swarm tabs) using the same <rebound_call> JSON syntax whenever the task requires it (for example: enable googleSearch/urlContext for up-to-date docs, switch to fast_exec for quick edits, deep_code for multi-file refactors, debug_audit with codeExecution for tricky bugs, set outputLength:"max" before large outputs, or branch when context >60%):');
    for (const mt of AISTUDIO_META_TOOLS) {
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

  function tryParseJsonLoose(raw) {
    let s = String(raw || '').trim();
    // Strip optional markdown code fences or stray AI Studio code-block headers (e.g. "code JSON{..." or "json\n{...")
    s = s.replace(/^```(?:json)?\s*/i, '').replace(/\s*```$/, '').trim();
    s = s.replace(/^(?:code\s+)?(?:json|javascript|js)\s*(?=[\[{])/i, '').trim();
    try {
      return { ok: true, value: JSON.parse(s) };
    } catch (e1) {
      // Attempt 1: safe trailing-comma cleanup outside strings
      const noTrail = stripTrailingCommasOutsideStrings(s);
      try {
        return { ok: true, value: JSON.parse(noTrail) };
      } catch {
        // Attempt 2: repair unescaped control chars and invalid backslash escapes inside string literals
        const repaired = stripTrailingCommasOutsideStrings(repairJsonStringLiterals(s));
        try {
          return { ok: true, value: JSON.parse(repaired) };
        } catch {
          return { ok: false, error: e1.message || 'Invalid JSON', raw: s };
        }
      }
    }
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

  function detectRunawayLoop(rawText) {
    const text = String(rawText || '');
    if (!text) return { runaway: false, reason: '' };
    const sanitized = text.replace(/<!-- REBOUND_MCP_START -->[\s\S]*?<!-- REBOUND_MCP_END -->/g, '');
    if (/(?:<\/rebound_call>\s*){2,}/i.test(sanitized)) {
      return { runaway: true, reason: 'repeated </rebound_call> closing tags' };
    }
    const firstCall = sanitized.search(/<rebound_call\b/i);
    if (firstCall !== -1) {
      const afterFirstCall = sanitized.slice(firstCall);
      if (/<rebound_results\b/i.test(afterFirstCall)) {
        return { runaway: true, reason: 'hallucinated <rebound_results> after tool call' };
      }
      const openCount = (afterFirstCall.match(/<rebound_call\b/gi) || []).length;
      if (openCount > 12) {
        return { runaway: true, reason: `excessive <rebound_call> blocks (${openCount})` };
      }
    }
    return { runaway: false, reason: '' };
  }

  function extractToolCalls(rawText) {
    const text = String(rawText || '');
    if (!text || !text.includes('<rebound_call')) return [];
    // Never parse anything inside <rebound_results> or our own system instructions markers.
    const sanitized = text
      .replace(/<rebound_results\b[^>]*>[\s\S]*?<\/rebound_results>/gi, '')
      .replace(/<!-- REBOUND_MCP_START -->[\s\S]*?<!-- REBOUND_MCP_END -->/g, '');

    const calls = [];
    const re = /<rebound_call\b[^>]*>([\s\S]*?)<\/rebound_call>/gi;
    let m;
    while ((m = re.exec(sanitized)) !== null) {
      const inner = m[1].trim();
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
    if (stateMeta.surface) pushAttr('surface', stateMeta.surface);
    if (!attrs.length) return '';
    return `<aistudio_state ${attrs.join(' ')} />`;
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
      const dynamicCap = explicitMaxPer > 0
        ? explicitMaxPer
        : (remaining === 1 ? Math.min(200000, budget) : Math.min(110000, Math.max(48000, Math.floor(budget / remaining))));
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
    return (tools || []).map(t => {
      const decl = {
        name: String(t.name || '').trim(),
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
      if (multiProject && !filteredProps.project) {
        filteredProps.project = {
          type: 'string',
          enum: projectNames,
          description: 'Target connected rebound-mcp project name',
        };
        if (!reqList.includes('project')) reqList.unshift('project');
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

  function buildGeminiFunctionDeclarationsForProjects(projects, toolsByProject) {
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
    for (const mt of AISTUDIO_META_TOOLS) {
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
    AISTUDIO_META_TOOLS,
    isAiStudioMetaTool,
    formatStateMetaTag,
    fnv1aHex,
    isWriteTool,
    supportsIdempotencyKey,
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
