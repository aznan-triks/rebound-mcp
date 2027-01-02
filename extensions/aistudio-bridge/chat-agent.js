(function (root, factory) {
  const api = factory(root);
  if (typeof module === 'object' && module.exports) {
    module.exports = api;
  }
  if (root) {
    root.ReboundChatAgent = api;
    // Firefox content scripts: `globalThis` and `window` are two objects, and the other scripts read `window`.
    if (typeof window !== 'undefined' && window !== root) window.ReboundChatAgent = api;
  }
})(typeof globalThis !== 'undefined' ? globalThis : this, function (root) {
  'use strict';

  const DEFAULT_CHAT_BUDGET_CHARS = 28000;
  const DEFAULT_CONTEXT_WINDOW_TOKENS = 128000;
  const CHAT_BUDGET_PRESETS = [
    { value: 16000, label: '16 KB (tight)' },
    { value: 28000, label: '28 KB (128k default)' },
    { value: 48000, label: '48 KB (medium)' },
    { value: 96000, label: '96 KB (large)' },
  ];
  const HANDOFF_STORAGE_PREFIX = 'rebound_chat_handoff_v1:';
  const HANDOFF_TTL_MS = 5 * 60 * 1000;
  const ARMED_MARKER_PREFIX = '<!-- REBOUND_CHAT_ARMED:';
  const ARMED_MARKER_SUFFIX = ' -->';

  const CORE_TOOL_NAMES = [
    'batch_read',
    'read_file',
    'search_files',
    'find_files',
    'list_directory',
    'edit_file',
    'write_file',
    'write_files',
    'apply_patch',
    'execute_command',
    'git_status',
    'git_diff',
    'plan_manage',
    'batch',
  ];

  const CORE_TOOL_SET = new Set(CORE_TOOL_NAMES);

  const WRITE_INVALIDATE_ALL_TOOLS = new Set([
    'batch',
    'write_files',
    'apply_patch',
    'undo_change',
    'execute_command',
    'run_task',
    'git_commit',
    'manage_worktree',
  ]);

  const WRITE_INVALIDATE_PATH_TOOLS = new Set([
    'write_file',
    'edit_file',
    'delete_path',
    'move_path',
  ]);

  const STRICT_READ_ONLY_TOOLS = new Set([
    'read_file',
    'read_files',
    'batch_read',
    'list_directory',
    'find_files',
    'search_files',
    'get_file_info',
    'git_status',
    'git_diff',
    'list_changes',
    'get_recent_calls',
    'list_skills',
    'list_tasks',
    'get_current_project',
    'rebound_help',
    'code_intel',
  ]);

  function isStrictReadOnlyCall(call, protocol) {
    if (!call || !call.valid) return false;
    const tool = String(call.tool || '').trim();
    if (!tool) return false;
    if (protocol && typeof protocol.isWriteTool === 'function' && protocol.isWriteTool(tool)) {
      return false;
    }
    if (!STRICT_READ_ONLY_TOOLS.has(tool)) return false;
    const args = (call.arguments && typeof call.arguments === 'object') ? call.arguments : {};
    if (tool === 'code_intel') {
      const act = String(args.action || '').trim().toLowerCase();
      if (act === 'restart') return false;
    }
    if (tool === 'batch_read') {
      if (!Array.isArray(args.calls) || !args.calls.length) return false;
      for (const sub of args.calls) {
        const subTool = String((sub && sub.tool) || '').trim();
        if (!subTool || subTool === 'batch_read') return false;
        if (protocol && typeof protocol.isWriteTool === 'function' && protocol.isWriteTool(subTool)) {
          return false;
        }
        if (!STRICT_READ_ONLY_TOOLS.has(subTool)) return false;
        if (subTool === 'code_intel') {
          const subAct = String((sub && sub.arguments && sub.arguments.action) || '').trim().toLowerCase();
          if (subAct === 'restart') return false;
        }
      }
    }
    return true;
  }

  function speculativeCallKey(call) {
    if (!call || !call.tool) return '';
    const proj = String(call.project || '').trim().toLowerCase();
    const tool = String(call.tool || '').trim();
    let argsStr = '{}';
    try { argsStr = JSON.stringify(call.arguments || {}); } catch { argsStr = '{}'; }
    return `${proj}|${tool}|${argsStr}`;
  }

  function extractLastReboundCallBlock(rawText) {
    const text = String(rawText || '');
    if (!text || !text.includes('<rebound_call')) return '';
    const sanitized = text
      .replace(/<rebound_results\b[^>]*>[\s\S]*?<\/rebound_results>/gi, '')
      .replace(/<!-- REBOUND_MCP_START -->[\s\S]*?<!-- REBOUND_MCP_END -->/g, '');
    const re = /<rebound_call\b[^>]*>([\s\S]*?)<\/rebound_call>/gi;
    let m;
    let last = '';
    while ((m = re.exec(sanitized)) !== null) {
      const inner = String(m[1] || '').trim();
      if (!inner) continue;
      if (inner.includes('"<tool_name>"') || inner.includes('"<project_name>"')) continue;
      last = m[0];
    }
    return last;
  }

  /**
   * Thought-Bridge #1: Recover a forgotten <rebound_call> drafted inside the model's visible
   * reasoning trace (e.g. DeepSeek DeepThink / Qwen Think) when the final reply contains none.
   * Guardrails:
   * - Final reply always wins (never recovers if reply already has tool calls or terminal DONE/ASK).
   * - Only recovers the LAST drafted <rebound_call> block (avoids earlier brainstormed drafts).
   * - Pure read-only calls can auto-run; ANY write/side-effect call ALWAYS requires explicit approval.
   */
  function recoverCallsFromThought(replyText, thoughtText, protocol, opts) {
    const o = opts || {};
    if (!protocol || typeof protocol.extractToolCalls !== 'function') {
      return { recovered: false, calls: [], allReadOnly: false, requiresApproval: false, source: '', reason: 'no_protocol' };
    }
    const reply = String(replyText || '').trim();
    const thought = String(thoughtText || '').trim();
    if (!thought || !thought.includes('<rebound_call')) {
      return { recovered: false, calls: [], allReadOnly: false, requiresApproval: false, source: '', reason: 'no_thought_calls' };
    }
    if (reply) {
      const replyCalls = protocol.extractToolCalls(reply);
      if (replyCalls.length > 0) {
        return { recovered: false, calls: [], allReadOnly: false, requiresApproval: false, source: '', reason: 'reply_has_calls' };
      }
      if (!o.allowTerminalReply && /(?:^|\n)\s*\[REBOUND_(?:DONE|ASK)\]\s*$/i.test(reply)) {
        return { recovered: false, calls: [], allReadOnly: false, requiresApproval: false, source: '', reason: 'terminal_reply' };
      }
    }
    const lastBlock = extractLastReboundCallBlock(thought);
    if (!lastBlock) {
      return { recovered: false, calls: [], allReadOnly: false, requiresApproval: false, source: '', reason: 'no_thought_calls' };
    }
    const parsed = protocol.extractToolCalls(lastBlock).filter(c => c && c.valid);
    if (!parsed.length) {
      return { recovered: false, calls: [], allReadOnly: false, requiresApproval: false, source: '', reason: 'no_valid_thought_calls' };
    }
    const calls = parsed.map(c => Object.assign({}, c, { fromThought: true }));
    const allReadOnly = calls.every(c => isStrictReadOnlyCall(c, protocol));
    return {
      recovered: true,
      calls,
      allReadOnly,
      requiresApproval: !allReadOnly,
      source: 'thought_recovery',
      reason: allReadOnly ? 'recovered_readonly_thought_call' : 'thought_write_requires_approval',
    };
  }

  /**
   * Thought-Bridge #2: Live reasoning probe — summarizes what the model is currently inspecting
   * in its visible thought trace so the Live watchdog stays accurate and the vignette shows real progress.
   */
  function summarizeLiveThoughtActivity(thoughtText) {
    const raw = String(thoughtText || '').trim();
    if (!raw) {
      return { active: false, len: 0, hash: '', summary: '', mentionedTool: '', mentionedPath: '' };
    }
    const tail = raw.slice(-700);
    const hash = fnv1aHex(tail);

    const toolRe = /\b(batch_read|read_files|read_file|search_files|find_files|list_directory|get_file_info|edit_file|write_files|write_file|apply_patch|execute_command|git_diff|git_status|git_commit|code_intel|plan_manage|run_task|rebound_help)\b/g;
    let mentionedTool = '';
    let tm;
    while ((tm = toolRe.exec(tail)) !== null) {
      mentionedTool = tm[1];
    }

    const sanitizedTail = tail.replace(/https?:\/\/[^\s"'<>]+/gi, ' ');
    const pathRe = /(?:^|[\s`"'(,=:])((?:[a-zA-Z0-9_.-]+\/)+[a-zA-Z0-9_.-]+\.[a-zA-Z0-9]{1,8}|(?:Cargo\.toml|package\.json|NEXT_SESSION\.md|CHANGELOG\.md|AGENTS\.md|regressions\.json|publish\.json|[a-zA-Z0-9_-]{2,}\.(?:rs|js|mjs|ts|tsx|py|ps1|json|md|css|html|toml|ya?ml)))(?=$|[\s`"'),;:!?])/g;
    let mentionedPath = '';
    let pm;
    while ((pm = pathRe.exec(sanitizedTail)) !== null) {
      mentionedPath = pm[1];
    }

    const shortPath = mentionedPath.length > 34
      ? `…${mentionedPath.slice(-33)}`
      : mentionedPath;
    let summary = '';
    if (mentionedTool && shortPath) {
      summary = `${mentionedTool} ${shortPath}`;
    } else if (shortPath) {
      summary = `inspecting ${shortPath}`;
    } else if (mentionedTool) {
      summary = `preparing ${mentionedTool}`;
    } else {
      const cleaned = tail
        .replace(/<rebound_call\b[^>]*>[\s\S]*?(?:<\/rebound_call>|$)/gi, ' ')
        .replace(/```[\s\S]*?(?:```|$)/g, ' ');
      const lines = cleaned.split(/\r?\n/).map(s => s.replace(/^[\s>*#-]+/, '').trim()).filter(Boolean);
      const lastLine = lines.length ? lines[lines.length - 1] : '';
      summary = lastLine.length > 52 ? `${lastLine.slice(0, 51)}…` : lastLine;
    }
    if (summary.length > 56) summary = `${summary.slice(0, 55)}…`;

    return {
      active: true,
      len: raw.length,
      hash,
      summary,
      mentionedTool,
      mentionedPath,
    };
  }

  /**
   * Thought-Bridge #3: Extract complete, strictly read-only <rebound_call> blocks from a streaming
   * thought trace for speculative background prefetch (zero side effects).
   */
  function extractSpeculativeReadCalls(thoughtText, protocol, opts) {
    if (!protocol || typeof protocol.extractToolCalls !== 'function') return [];
    const thought = String(thoughtText || '');
    if (!thought || !thought.includes('<rebound_call') || !thought.includes('</rebound_call>')) return [];
    const maxCalls = Math.max(1, Math.min(6, Number((opts && opts.maxCalls) || 3) || 3));
    const all = protocol.extractToolCalls(thought);
    const out = [];
    const seen = new Set();
    for (let i = all.length - 1; i >= 0 && out.length < maxCalls; i--) {
      const c = all[i];
      if (!c || !c.valid || c.tool === 'rebound_help') continue;
      if (!isStrictReadOnlyCall(c, protocol)) continue;
      const key = speculativeCallKey(c);
      if (!key || seen.has(key)) continue;
      seen.add(key);
      out.unshift(c);
    }
    return out;
  }

  function createSpeculativePrefetchCache(opts) {
    const o = opts || {};
    const ttlMs = Math.max(10000, Number(o.ttlMs || 90000) || 90000);
    const maxEntries = Math.max(4, Number(o.maxEntries || 16) || 16);
    const entries = new Map();
    const pending = new Map();

    function prune(nowMs) {
      const now = Number.isFinite(Number(nowMs)) ? Number(nowMs) : Date.now();
      for (const [k, v] of entries.entries()) {
        if (now - v.createdAt > ttlMs) entries.delete(k);
      }
      for (const [k, ts] of pending.entries()) {
        if (now - ts > ttlMs) pending.delete(k);
      }
    }

    function hasOrPending(call, nowMs) {
      const key = typeof call === 'string' ? call : speculativeCallKey(call);
      if (!key) return false;
      prune(nowMs);
      return entries.has(key) || pending.has(key);
    }

    function markPending(call, nowMs) {
      const key = typeof call === 'string' ? call : speculativeCallKey(call);
      if (!key) return '';
      const now = Number.isFinite(Number(nowMs)) ? Number(nowMs) : Date.now();
      pending.set(key, now);
      return key;
    }

    function clearPending(call) {
      const key = typeof call === 'string' ? call : speculativeCallKey(call);
      if (key) pending.delete(key);
    }

    function store(call, result, images, nowMs) {
      const key = speculativeCallKey(call);
      if (!key) return false;
      pending.delete(key);
      if (!result || !result.ok) return false;
      const now = Number.isFinite(Number(nowMs)) ? Number(nowMs) : Date.now();
      prune(now);
      if (entries.size >= maxEntries) {
        const firstKey = entries.keys().next().value;
        if (firstKey) entries.delete(firstKey);
      }
      entries.set(key, {
        result: Object.assign({}, result, { prefetched: true }),
        images: Array.isArray(images) ? images : [],
        createdAt: now,
        project: String((call && call.project) || '').trim().toLowerCase(),
      });
      return true;
    }

    function consume(call, nowMs) {
      const key = speculativeCallKey(call);
      if (!key) return null;
      prune(nowMs);
      const hit = entries.get(key);
      if (!hit) return null;
      entries.delete(key);
      return { result: hit.result, images: hit.images };
    }

    function invalidateForWrite(call) {
      if (!call || !call.tool) return 0;
      const tool = String(call.tool);
      if (!WRITE_INVALIDATE_ALL_TOOLS.has(tool) && !WRITE_INVALIDATE_PATH_TOOLS.has(tool)) return 0;
      const projLow = String(call.project || '').trim().toLowerCase();
      let removed = 0;
      for (const [k, v] of entries.entries()) {
        if (!projLow || !v.project || v.project === projLow) {
          entries.delete(k);
          removed += 1;
        }
      }
      return removed;
    }

    function clear() {
      entries.clear();
      pending.clear();
    }

    function size() {
      return entries.size;
    }

    return { hasOrPending, markPending, clearPending, store, consume, invalidateForWrite, clear, size };
  }

  /**
   * Thought-Bridge #4: High-confidence live drift detector for armed tool-bridge chats.
   * Catches hallucinated <rebound_results>, runaway <rebound_call> loops, or explicit
   * "I cannot access local files" amnesia inside the visible reasoning block.
   */
  function detectThoughtDrift(thoughtText, opts) {
    const o = opts || {};
    if (!o.threadArmed || !(Number(o.connectedProjects || 0) > 0)) {
      return { drifted: false, kind: '', reason: '', correctionPrompt: '' };
    }
    const raw = String(thoughtText || '').trim();
    if (raw.length < 60) {
      return { drifted: false, kind: '', reason: '', correctionPrompt: '' };
    }
    const sanitized = raw.replace(/<!-- REBOUND_MCP_START -->[\s\S]*?<!-- REBOUND_MCP_END -->/g, '');
    const primaryProject = String(o.primaryProject || '').trim();
    const projHint = primaryProject ? ` with "project":"${primaryProject}"` : '';

    const firstCallIdx = sanitized.search(/<rebound_call\b/i);
    if (firstCallIdx !== -1) {
      const afterFirst = sanitized.slice(firstCallIdx);
      // A result block written on its own line, not a sentence that names the tag.
      if (/(?:\n|<\/rebound_call>)[ \t]*<rebound_results\b[^>]*>(?:\s*<result\b|[\s\S]*?<\/rebound_results>)/i.test(afterFirst)) {
        return {
          drifted: true,
          kind: 'hallucinated_results',
          reason: 'hallucinated <rebound_results> inside thought',
          correctionPrompt: `Stop inventing <rebound_results>. Emit ONE <rebound_call> JSON block${projHint} directly in your visible reply and stop immediately so rebound-mcp can run the real tool and return the real output.`,
        };
      }
      const openCount = (afterFirst.match(/<rebound_call\b/gi) || []).length;
      if (/(?:<\/rebound_call>\s*){3,}/i.test(afterFirst) || openCount >= 8) {
        return {
          drifted: true,
          kind: 'runaway_calls',
          reason: `excessive <rebound_call> loop in thought (${openCount})`,
          correctionPrompt: `Emit ONE clean <rebound_call> JSON block${projHint} (use batch_read for multiple reads) directly in your visible reply and stop immediately.`,
        };
      }
    }

    if (sanitized.length >= 120 && !sanitized.includes('<rebound_call')) {
      const tail = sanitized.slice(-600);
      if (!/\brebound[-_ ]?mcp\b/i.test(tail)) {
        const amnesiaRe = /(?:i\s+(?:don['\u2019]t|do\s+not|cannot|can['\u2019]t)\s+(?:have\s+access\s+to|read|access|inspect|see|open|modify|edit)\s+(?:the\s+|your\s+)?(?:local\s+)?(?:files?|filesystem|file\s+system|repo|repository|codebase|disk|folder|directory)|i\s+have\s+no\s+(?:access\s+to\s+(?:local\s+)?files?|file\s*system\s+access|local\s+tool\s+access)|je\s+n['\u2019]ai\s+pas\s+acc[e\u00e8]s\s+aux?\s+fichiers?\s+locau[x]|je\s+ne\s+peux\s+pas\s+(?:lire|acc[e\u00e9]der\s+aux?|modifier|ouvrir)\s+(?:les\s+|tes\s+|vos\s+)?fichiers?\s+locau[x]|pas\s+d['\u2019]outils?\s+locau[x]\s+disponibles?)/i;
        if (amnesiaRe.test(tail)) {
          return {
            drifted: true,
            kind: 'tool_amnesia',
            reason: 'claimed no local file access despite armed rebound-mcp bridge',
            correctionPrompt: `Reminder: rebound-mcp IS active on this chat. You CAN read/edit local project files by writing ONE literal <rebound_call> JSON block${projHint} directly in your visible reply, then stopping immediately.`,
          };
        }
      }
    }

    return { drifted: false, kind: '', reason: '', correctionPrompt: '' };
  }

  /**
   * Thought-Bridge #5: Distill dead-ends, ruled-out approaches, and key findings from the
   * latest reasoning block into a compact memory note for /handoff (never raw verbose dumps).
   */
  function extractThoughtMemoryForHandoff(thoughtText, opts) {
    const raw = String(thoughtText || '').trim();
    if (!raw) return '';
    const maxChars = Math.max(160, Math.min(1200, Number((opts && opts.maxChars) || 600) || 600));
    const maxBullets = Math.max(2, Math.min(8, Number((opts && opts.maxBullets) || 5) || 5));

    const cleaned = raw
      .replace(/<rebound_call\b[^>]*>[\s\S]*?<\/rebound_call>/gi, ' ')
      .replace(/<rebound_results\b[^>]*>[\s\S]*?<\/rebound_results>/gi, ' ')
      .replace(/```[\s\S]*?```/g, ' ');

    const rawPieces = cleaned
      .split(/(?:\r?\n)+|(?<=[.!?])\s+/)
      .map(s => s.replace(/^[\s>*#-]+/, '').replace(/\s+/g, ' ').trim())
      .filter(s => s.length >= 24 && s.length <= 240);

    const signalRe = /\b(?:ruled\s+out|instead|doesn['\u2019]t\s+work|won['\u2019]t\s+work|not\s+the\s+cause|dead\s+end|avoid|failed|root\s+cause|turns\s+out|because|actually|wait\b|however|must\s+not|never|should\s+use|[e\u00e9]cart[e\u00e9]|ne\s+marche\s+pas|ne\s+fonctionne\s+pas|cause\s+racine|plut[o\u00f4]t|en\s+fait|attention|ne\s+pas|faux\s+positif)\b|(?:[a-zA-Z0-9_.-]+\/)+[a-zA-Z0-9_.-]+\.[a-zA-Z0-9]{1,8}/i;
    const picked = [];
    const seen = new Set();
    for (let i = rawPieces.length - 1; i >= 0 && picked.length < maxBullets; i--) {
      const piece = rawPieces[i];
      if (!signalRe.test(piece)) continue;
      const norm = piece.toLowerCase().replace(/[^a-z0-9]+/g, ' ').trim();
      if (!norm || seen.has(norm)) continue;
      seen.add(norm);
      picked.unshift(`- ${piece}`);
    }
    if (!picked.length) return '';

    let out = '';
    for (const line of picked) {
      const candidate = out ? `${out}\n${line}` : line;
      if (candidate.length > maxChars) {
        if (!out) out = `${line.slice(0, maxChars - 1)}…`;
        break;
      }
      out = candidate;
    }
    return out;
  }

  const SLASH_COMMANDS = [
    { cmd: '/pack', desc: 'Build 1-shot DeepThink context pack (apply locally, 0 auto-replies)' },
    { cmd: '/plan', desc: 'Insert current session plan (plan_manage)' },
    { cmd: '/diff', desc: 'Insert compact git diff summary' },
    { cmd: '/git', desc: 'Insert git status snapshot' },
    { cmd: '/handoff', desc: 'Open a fresh chat with compiled context' },
    { cmd: '/tools', desc: 'Show active projects & secondary tool catalog' },
  ];

  function fnv1aHex(str) {
    let h = 0x811c9dc5;
    const s = String(str || '');
    for (let i = 0; i < s.length; i++) {
      h ^= s.charCodeAt(i);
      h = Math.imul(h, 0x01000193) >>> 0;
    }
    return h.toString(16).padStart(8, '0');
  }

  function estimateTokens(text) {
    const s = String(text || '');
    if (!s) return 0;
    return Math.ceil(s.length / 3.7);
  }

  function compactParamList(tool) {
    const schema = (tool && tool.inputSchema) || {};
    const props = (schema.properties && typeof schema.properties === 'object') ? schema.properties : {};
    const req = new Set(Array.isArray(schema.required) ? schema.required : []);
    const keys = Object.keys(props);
    if (!keys.length) return '';
    return keys.slice(0, 6).map(k => (req.has(k) ? `${k}*` : k)).join(',');
  }

  function compactCoreToolSpec(tool) {
    const name = String((tool && tool.name) || '').trim();
    if (!name) return '';
    const params = compactParamList(tool);
    return params ? `${name}(${params})` : `${name}()`;
  }

  /**
   * Builds an ultra-compact inline Chat-to-Agent preamble (~450-650 tokens)
   * filtered strictly on the checked/selected projects of the tab, with
   * progressive discovery of secondary tools via the local `rebound_help` tool.
   */
  function buildCompactPreamble(opts) {
    const o = opts || {};
    const projects = (Array.isArray(o.projects) ? o.projects : [])
      .filter(p => p && p.enabled !== false && p.connected !== false)
      .slice()
      .sort((a, b) => String(a.name || '').toLowerCase().localeCompare(String(b.name || '').toLowerCase()));
    const toolsByProject = (o.toolsByProject && typeof o.toolsByProject === 'object') ? o.toolsByProject : {};
    const instructionsByProject = (o.instructionsByProject && typeof o.instructionsByProject === 'object') ? o.instructionsByProject : {};
    const primaryName = projects[0] ? projects[0].name : 'project';
    const projNames = projects.map(p => p.name).filter(Boolean);

    const uniqueTools = new Map();
    for (const p of projects) {
      const list = Array.isArray(toolsByProject[p.id]) ? toolsByProject[p.id] : [];
      for (const t of list) {
        if (t && t.name && !uniqueTools.has(t.name)) {
          uniqueTools.set(t.name, t);
        }
      }
    }

    const coreSpecs = [];
    for (const name of CORE_TOOL_NAMES) {
      if (uniqueTools.has(name)) {
        coreSpecs.push(compactCoreToolSpec(uniqueTools.get(name)));
      }
    }
    const secondaryNames = [];
    for (const [name] of uniqueTools.entries()) {
      if (!CORE_TOOL_SET.has(name)) {
        secondaryNames.push(name);
      }
    }
    secondaryNames.sort();

    const isLocalOnly = String(o.mode || '').toLowerCase() === 'local_only';
    const lines = isLocalOnly
      ? [
          '<!-- REBOUND_MCP_START -->',
          `${ARMED_MARKER_PREFIX}${projNames.join(',')}${ARMED_MARKER_SUFFIX}`,
          `[rebound-mcp Local 1-Shot mode — ZERO automated chat replies] Projects: ${projects.map(p => `${p.name}${p.folder ? ` (${p.folder})` : ''}`).join(' | ') || primaryName}`,
          'IMPORTANT: Rebound Thought-Bridge reads BOTH your DeepThink/thinking trace and your final reply. Zero automated messages will be sent back to this chat (anti-ban 1-shot mode). Reason deeply in your thinking trace, and emit ONE self-contained <rebound_call> block (apply_patch, edit_file, write_files, batch, or execute_command) with strict JSON inside ```json directly in your thinking trace OR your final reply — the user will click "Apply Locally (0 reply)" to run it on disk without replying to this chat:',
          '<rebound_call>',
          '```json',
          `{"project":"${primaryName}","tool":"apply_patch","arguments":{"patch":"..."}}`,
          '```',
          '</rebound_call>',
          `Rules: 1) Always set "project" (${projNames.length > 1 ? projNames.map(n => `"${n}"`).join('|') : `"${primaryName}"`}). 2) Do NOT request multi-turn file-by-file reads; work from the provided context in one pass (put the <rebound_call> in your thinking trace if you want a clean human-only visible reply, or in your visible reply). 3) End your visible summary with [REBOUND_DONE].`,
        ]
      : [
          '<!-- REBOUND_MCP_START -->',
          `${ARMED_MARKER_PREFIX}${projNames.join(',')}${ARMED_MARKER_SUFFIX}`,
          `[rebound-mcp bridge active] Projects: ${projects.map(p => `${p.name}${p.folder ? ` (${p.folder})` : ''}`).join(' | ') || primaryName}`,
          'IMPORTANT: rebound-mcp is a text bridge (NOT a native/internal function call). To run a local tool in multi-turn mode, WRITE ONE literal <rebound_call> block with strict JSON inside a ```json fence directly in your visible reply (never inside thoughts/reasoning for normal loops, never via web search), then STOP immediately (never invent <rebound_results>). Thought-Bridge also reads your DeepThink/thinking trace live: it prefetches read-only <rebound_call> blocks while you think, can recover a forgotten <rebound_call> from your thinking trace (with approval on writes), and in Local 1-Shot mode lets you emit a <rebound_call> in your thinking trace or reply so the user can click "Apply Locally (0 reply)":',
          '<rebound_call>',
          '```json',
          `{"project":"${primaryName}","tool":"batch_read","arguments":{"calls":[{"tool":"list_directory","arguments":{}},{"tool":"read_file","arguments":{"path":"AGENTS.md"}}]}}`,
          '```',
          '</rebound_call>',
          `Rules: 1) Always set "project" (${projNames.length > 1 ? projNames.map(n => `"${n}"`).join('|') : `"${primaryName}"`}). 2) MINIMIZE ROUND-TRIPS to stay under platform anti-flood limits: ALWAYS group multiple reads into ONE batch_read and multiple edits/commands into ONE batch (never read 1 file per turn or poll job_status in tight loops); pass offset/limit on large files. 3) Read AGENTS.md first if present. 4) When completely done (no more tool calls), answer normally and end with [REBOUND_DONE] (or [REBOUND_ASK] if blocked on user input).`,
        ];

    if (coreSpecs.length) {
      lines.push(`Core tools (*=req): ${coreSpecs.join('; ')}`);
    }
    if (secondaryNames.length) {
      lines.push(`More tools (call {"project":"${primaryName}","tool":"rebound_help","arguments":{"query":"<name>"}} for params): ${secondaryNames.join(', ')}`);
    }

    // Include at most 3 ultra-short lines of project instructions if any
    for (const p of projects) {
      const inst = String(instructionsByProject[p.id] || '').trim();
      if (!inst) continue;
      const joined = inst
        .split(/\r?\n/)
        .map(l => l.trim())
        .filter(Boolean)
        .slice(0, 3)
        .join(' | ');
      const snippet = joined.length <= 320
        ? joined
        : `${joined.slice(0, 317).replace(/\s+\S*$/, '').trim()}...`;
      if (snippet) {
        lines.push(`Note (${p.name}): ${snippet}`);
      }
    }

    lines.push('<!-- REBOUND_MCP_END -->');
    return lines.join('\n');
  }

  function wrapFirstUserMessage(userText, preamble, opts) {
    const cleanUser = String(userText || '').trim();
    const cleanPre = String(preamble || '').trim();
    if (!cleanUser || !cleanPre) {
      return { armed: false, text: String(userText || '') };
    }
    if (cleanUser.includes('<!-- REBOUND_MCP_START -->') || cleanUser.includes('<rebound_results')) {
      return { armed: false, text: String(userText || '') };
    }
    if (opts && opts.skipSlash && cleanUser.startsWith('/')) {
      return { armed: false, text: String(userText || '') };
    }
    return {
      armed: true,
      text: `${cleanPre}\n\n${cleanUser}`,
    };
  }

  /**
   * Local progressive-discovery tool: answers `rebound_help` without touching the MCP server.
   */
  function handleReboundHelpCall(call, ctx) {
    const c = call || {};
    const projects = (ctx && Array.isArray(ctx.projects)) ? ctx.projects : [];
    const toolsByProject = (ctx && ctx.toolsByProject && typeof ctx.toolsByProject === 'object') ? ctx.toolsByProject : {};
    const query = String((c.arguments && (c.arguments.query || c.arguments.tool || c.arguments.name)) || '').trim().toLowerCase();
    const projFilter = String(c.project || '').trim().toLowerCase();
    const targetProjects = projFilter
      ? projects.filter(p => p && String(p.name || '').toLowerCase() === projFilter)
      : projects;
    const pool = targetProjects.length ? targetProjects : projects;

    const catalog = new Map();
    for (const p of pool) {
      const list = Array.isArray(toolsByProject[p.id]) ? toolsByProject[p.id] : [];
      for (const t of list) {
        if (t && t.name && !catalog.has(t.name)) {
          catalog.set(t.name, t);
        }
      }
    }

    const matches = [];
    for (const [name, tool] of catalog.entries()) {
      const desc = String(tool.description || '');
      if (!query || query === 'all' || query === '*') {
        if (!CORE_TOOL_SET.has(name) || query === 'all') matches.push(tool);
      } else if (name.toLowerCase().includes(query) || desc.toLowerCase().includes(query)) {
        matches.push(tool);
      }
    }

    if (!matches.length) {
      const names = [...catalog.keys()].sort().join(', ');
      return {
        ok: true,
        tool: 'rebound_help',
        project: c.project || (pool[0] && pool[0].name) || '',
        ms: 0,
        text: `No tool matched "${query}". Available tools: ${names}`,
      };
    }

    const P = (root && root.ReboundProtocol) || null;
    const lines = matches.slice(0, 20).map(t => {
      if (P && typeof P.compactToolLine === 'function') {
        return P.compactToolLine(t);
      }
      const desc = String(t.description || '').replace(/\s+/g, ' ').trim().slice(0, 140);
      return `- ${compactCoreToolSpec(t)}: ${desc}`;
    });
    if (matches.length > 20) {
      lines.push(`... (+${matches.length - 20} more; narrow your query)`);
    }

    return {
      ok: true,
      tool: 'rebound_help',
      project: c.project || (pool[0] && pool[0].name) || '',
      ms: 0,
      text: lines.join('\n'),
    };
  }

  /**
   * Per-chat file read cache / delta engine for 128k context preservation.
   */
  function createFileReadCache() {
    const entries = new Map(); // key -> { hash, turnNum, lines, chars, project, path }

    function normPath(p) {
      return String(p || '').trim().replace(/\\/g, '/').replace(/^\.\//, '');
    }

    function makeKey(project, path, offset, limit) {
      return `${String(project || '').toLowerCase()}|${normPath(path)}|${offset || ''}|${limit || ''}`;
    }

    function processResult(call, result, turnNum) {
      if (!call || !result || !result.ok) return result;
      const tool = String(call.tool || '');
      if (tool !== 'read_file') return result;
      const args = (call.arguments && typeof call.arguments === 'object') ? call.arguments : {};
      if (args.force === true) return result;
      const path = normPath(args.path);
      if (!path) return result;
      const rawText = String(result.text || '');
      // Skip tiny files or media placeholders
      if (rawText.length < 600 || /^\[(image|audio|media):/i.test(rawText.trim())) {
        return result;
      }
      const proj = String(result.project || call.project || '');
      const key = makeKey(proj, path, args.offset, args.limit);
      const hash = `${rawText.length}:${fnv1aHex(rawText)}`;
      const lineCount = rawText.split(/\r?\n/).length;
      const prev = entries.get(key);
      if (prev && prev.hash === hash) {
        const rangeInfo = (args.offset || args.limit)
          ? ` (offset=${args.offset || 1}, limit=${args.limit || 'eof'})`
          : '';
        return Object.assign({}, result, {
          cachedDelta: true,
          savedChars: rawText.length,
          text: `[rebound-mcp cache: "${path}"${rangeInfo} unchanged since turn #${prev.turnNum} (${lineCount} lines, ${rawText.length} chars) — reuse earlier content from this thread or re-read with {"force":true} / different offset+limit]`,
        });
      }
      entries.set(key, {
        hash,
        turnNum: Number(turnNum || 1),
        lines: lineCount,
        chars: rawText.length,
        project: proj.toLowerCase(),
        path,
      });
      return result;
    }

    function invalidateForWrite(call) {
      if (!call || !call.tool) return 0;
      const tool = String(call.tool);
      const projLow = String(call.project || '').toLowerCase();
      const args = (call.arguments && typeof call.arguments === 'object') ? call.arguments : {};
      let removed = 0;

      if (WRITE_INVALIDATE_ALL_TOOLS.has(tool)) {
        for (const [k, v] of entries.entries()) {
          if (!projLow || v.project === projLow) {
            entries.delete(k);
            removed += 1;
          }
        }
        return removed;
      }

      if (WRITE_INVALIDATE_PATH_TOOLS.has(tool)) {
        const targets = [args.path, args.from, args.to]
          .map(normPath)
          .filter(Boolean);
        if (!targets.length) return 0;
        for (const [k, v] of entries.entries()) {
          if ((!projLow || v.project === projLow) && targets.includes(v.path)) {
            entries.delete(k);
            removed += 1;
          }
        }
        return removed;
      }

      return 0;
    }

    function clear() {
      entries.clear();
    }

    function size() {
      return entries.size;
    }

    return { processResult, invalidateForWrite, clear, size };
  }

  /**
   * Estimates live context usage against a 128k (or adapter-specified) window.
   */
  function estimateConversationContext(adapter, doc, opts) {
    const windowTokens = Number(
      (opts && opts.contextWindowTokens) ||
      (adapter && adapter.contextWindowTokens) ||
      DEFAULT_CONTEXT_WINDOW_TOKENS
    ) || DEFAULT_CONTEXT_WINDOW_TOKENS;
    let totalChars = 0;
    let userCount = 0;
    let modelCount = 0;
    try {
      const rootDoc = doc || (typeof document !== 'undefined' ? document : null);
      if (rootDoc && adapter) {
        const users = typeof adapter.findUserTurns === 'function' ? adapter.findUserTurns(rootDoc) : [];
        const models = typeof adapter.findModelTurns === 'function' ? adapter.findModelTurns(rootDoc) : [];
        userCount = users.length;
        modelCount = models.length;
        for (const u of users) {
          const raw = (u && u.dataset && u.dataset.reboundRawText) || (u && u.textContent) || '';
          totalChars += raw.length;
        }
        for (const m of models) {
          const raw = (m && m.dataset && m.dataset.reboundRawText)
            || (typeof adapter.extractTurnText === 'function' ? adapter.extractTurnText(m) : String((m && m.textContent) || ''));
          totalChars += raw.length;
        }
      }
    } catch { /* ignore */ }
    const estTokens = estimateTokens('x'.repeat(Math.min(totalChars, 2000000)));
    const pct = Math.max(0, Math.min(100, Math.round((estTokens / windowTokens) * 100)));
    const level = pct >= 85 ? 'critical' : pct >= 65 ? 'warn' : 'ok';
    return {
      totalChars,
      estTokens,
      windowTokens,
      pct,
      level,
      turnCount: userCount + modelCount,
    };
  }

  function buildAntiDriftReminder(opts) {
    const o = opts || {};
    const turnNum = Number(o.turnNum || 0);
    const hadParseError = Boolean(o.hadParseError);
    const contextPct = Number(o.contextPct || 0);
    const primaryProject = String(o.primaryProject || '').trim();
    const bits = [];
    if (hadParseError) {
      bits.push('Use strict JSON inside ```json inside <rebound_call>...</rebound_call> (escape \\" and \\\\, no trailing commas).');
    } else if (turnNum > 0 && turnNum % 6 === 0) {
      bits.push(`Protocol check: group multiple reads/writes into ONE batch_read/batch <rebound_call> with strict JSON${primaryProject ? ` ("project":"${primaryProject}")` : ''} to minimize turn volume, stop immediately after </rebound_call>, or finish with [REBOUND_DONE].`);
    }
    if (contextPct >= 80) {
      bits.push(`Context ~${contextPct}% full: checkpoint progress in plan_manage / NEXT_SESSION.md and wrap up cleanly (user can run /handoff for a fresh chat).`);
    }
    if (!bits.length) return '';
    return `<rebound_reminder>${bits.join(' ')}</rebound_reminder>`;
  }

  /**
   * Compiles a clean, self-contained /handoff continuation prompt for a fresh chat tab.
   */
  function buildHandoffPrompt(opts) {
    const o = opts || {};
    const projects = Array.isArray(o.projects) ? o.projects : [];
    const projNames = projects.map(p => p.name).filter(Boolean);
    const snap = (o.snapshot && typeof o.snapshot === 'object') ? o.snapshot : {};
    const recentLog = Array.isArray(o.recentLog) ? o.recentLog.slice(0, 8) : [];
    const preamble = String(o.compactPreamble || '').trim();
    const parts = [];
    if (preamble) parts.push(preamble);
    parts.push('## Session Handoff (fresh context relay)');
    if (projNames.length) {
      parts.push(`Active project(s): ${projNames.join(', ')}`);
    }
    if (o.chatTitle) {
      parts.push(`Previous thread: ${o.chatTitle}`);
    }
    if (o.contextPct) {
      parts.push(`Previous context usage: ~${o.contextPct}%`);
    }
    if (snap.plan && String(snap.plan).trim()) {
      parts.push('### Task plan (plan_manage)\n' + String(snap.plan).trim().slice(0, 2200));
    }
    if (snap.gitStatus && String(snap.gitStatus).trim()) {
      parts.push('### Git status\n```\n' + String(snap.gitStatus).trim().slice(0, 1200) + '\n```');
    }
    if (snap.gitDiffStat && String(snap.gitDiffStat).trim()) {
      parts.push('### Git diff --stat\n```\n' + String(snap.gitDiffStat).trim().slice(0, 1500) + '\n```');
    }
    if (o.thoughtMemory && String(o.thoughtMemory).trim()) {
      parts.push('### Recent reasoning notes (dead-ends & context)\n' + String(o.thoughtMemory).trim().slice(0, 800));
    }
    if (recentLog.length) {
      parts.push('### Recent bridge activity\n' + recentLog.map(l => `- [${l.ts || ''}] ${l.label || ''}`).join('\n'));
    }
    parts.push('Continue the work cleanly from this exact state without redoing finished steps. Inspect any needed files via <rebound_call> and end with [REBOUND_DONE] when complete.');
    return parts.join('\n\n');
  }

  /**
   * Builds a 1-shot DeepThink context pack for zero-auto-reply local workflows (/pack).
   * Explicitly informs DeepSeek/Qwen that Rebound reads BOTH its thinking trace and final reply,
   * and that it can emit ONE <rebound_call> inside its thinking trace OR final reply for 1-click
   * local execution ("Apply Locally (0 reply)") with zero automated messages sent back to the chat.
   */
  function buildOneShotPackPrompt(opts) {
    const o = opts || {};
    const project = String(o.project || 'project').trim() || 'project';
    const folder = String(o.folder || '').trim();
    const userTask = String(o.userTask || '').trim();
    const plan = String(o.plan || '').trim();
    const gitStatus = String(o.gitStatus || '').trim();
    const gitDiffStat = String(o.gitDiffStat || '').trim();
    const files = Array.isArray(o.files) ? o.files : [];
    const maxChars = Math.max(2500, Math.min(24000, Number(o.maxChars || 13500) || 13500));

    const header = [
      '<!-- REBOUND_MCP_START -->',
      `${ARMED_MARKER_PREFIX}${project}${ARMED_MARKER_SUFFIX}`,
      `[Local 1-Shot DeepThink Pack — ZERO automated replies] Project: ${project}${folder ? ` (${folder})` : ''}`,
      'Rebound Thought-Bridge reads BOTH your DeepThink/thinking trace and your final reply. No automated follow-up messages will be sent back to this chat.',
      `Instructions: Analyze everything below in one pass. You may place ONE self-contained <rebound_call> (apply_patch, edit_file, write_files, batch, or execute_command with "project":"${project}") directly inside your thinking trace OR your final reply — Rebound will extract it so the user can click "Apply Locally (0 reply)" without sending anything back to the chat. End your visible summary with [REBOUND_DONE].`,
      '<!-- REBOUND_MCP_END -->',
    ].join('\n');

    const sections = [header];
    if (userTask) {
      sections.push(`## Task\n${userTask}`);
    }
    if (plan && !/No active plan/i.test(plan)) {
      sections.push(`## Plan\n${plan.slice(0, 1200)}`);
    }
    if (gitStatus) {
      sections.push(`## Git status\n\`\`\`\n${gitStatus.slice(0, 1200)}\n\`\`\``);
    }
    if (gitDiffStat) {
      sections.push(`## Git diff\n\`\`\`diff\n${gitDiffStat.slice(0, 2200)}\n\`\`\``);
    }

    let used = sections.join('\n\n').length;
    if (files.length) {
      const fileBlocks = [];
      const remBudget = Math.max(800, maxChars - used - 200);
      const perFile = Math.max(500, Math.min(4500, Math.floor(remBudget / files.length)));
      for (const f of files) {
        if (!f || !f.path || !f.content) continue;
        const body = String(f.content);
        const clipped = body.length > perFile ? `${body.slice(0, perFile)}\n... [truncated]` : body;
        const block = `### ${f.path}\n\`\`\`\n${clipped}\n\`\`\``;
        if (used + block.length > maxChars && fileBlocks.length > 0) break;
        used += block.length + 2;
        fileBlocks.push(block);
      }
      if (fileBlocks.length) {
        sections.push(`## Bundled files (${fileBlocks.length})\n\n${fileBlocks.join('\n\n')}`);
      }
    }

    return sections.join('\n\n');
  }

  function savePendingHandoff(origin, payload) {
    try {
      if (typeof localStorage === 'undefined' || !origin) return false;
      const key = `${HANDOFF_STORAGE_PREFIX}${String(origin).toLowerCase()}`;
      localStorage.setItem(key, JSON.stringify({
        createdAt: Date.now(),
        prompt: String((payload && payload.prompt) || ''),
        autoSubmit: Boolean(payload && payload.autoSubmit),
        projectIds: Array.isArray(payload && payload.projectIds) ? payload.projectIds : [],
        toolBridgeMode: String((payload && payload.toolBridgeMode) || ''),
      }));
      return true;
    } catch {
      return false;
    }
  }

  function consumePendingHandoff(origin) {
    try {
      if (typeof localStorage === 'undefined' || !origin) return null;
      const key = `${HANDOFF_STORAGE_PREFIX}${String(origin).toLowerCase()}`;
      const raw = localStorage.getItem(key);
      if (!raw) return null;
      localStorage.removeItem(key);
      const data = JSON.parse(raw);
      if (!data || !data.prompt) return null;
      if (Date.now() - Number(data.createdAt || 0) > HANDOFF_TTL_MS) return null;
      return data;
    } catch {
      return null;
    }
  }

  /**
   * Fuzzy file matching for `@file` composer autocomplete.
   */
  function fuzzyMatchFiles(files, query, limit) {
    const list = Array.isArray(files) ? files : [];
    const cap = Math.max(1, Math.min(30, Number(limit || 10)));
    const q = String(query || '').trim().toLowerCase();
    if (!q) {
      return list.slice(0, cap);
    }
    const scored = [];
    for (const rawPath of list) {
      const p = String(rawPath || '').trim();
      if (!p) continue;
      const low = p.toLowerCase();
      const base = low.split('/').pop() || low;
      let score = 0;
      if (base === q || low === q) {
        score = 1000;
      } else if (base.startsWith(q)) {
        score = 700 - base.length;
      } else if (low.includes(q)) {
        const idx = low.indexOf(q);
        score = 500 - idx;
      } else {
        // Subsequence match
        let qi = 0;
        let gaps = 0;
        for (let i = 0; i < low.length && qi < q.length; i++) {
          if (low[i] === q[qi]) {
            qi += 1;
          } else if (qi > 0) {
            gaps += 1;
          }
        }
        if (qi === q.length) {
          score = Math.max(10, 300 - gaps * 2 - low.length);
        }
      }
      if (score > 0) {
        scored.push({ path: p, score });
      }
    }
    scored.sort((a, b) => (b.score - a.score) || a.path.localeCompare(b.path));
    return scored.slice(0, cap).map(x => x.path);
  }

  function extractAtQuery(text, caretPos) {
    const s = String(text || '');
    const pos = typeof caretPos === 'number' && caretPos >= 0 ? Math.min(caretPos, s.length) : s.length;
    const before = s.slice(0, pos);
    const m = before.match(/(^|[\s(\[{"'])@([^\s@]{0,80})$/);
    if (!m) return null;
    const query = m[2];
    const start = pos - query.length - 1;
    return { query, start, end: pos };
  }

  function extractSlashQuery(text, caretPos) {
    const s = String(text || '');
    const pos = typeof caretPos === 'number' && caretPos >= 0 ? Math.min(caretPos, s.length) : s.length;
    const before = s.slice(0, pos);
    const m = before.match(/^\s*(\/[a-z0-9_-]{0,24})$/i);
    if (!m) return null;
    const token = m[1].toLowerCase();
    const matches = SLASH_COMMANDS.filter(c => c.cmd.startsWith(token));
    if (!matches.length) return null;
    return { token, matches, start: before.indexOf('/'), end: pos };
  }

  /**
   * Auto-attach base64 images/media returned by MCP tools to the chat composer.
   */
  function base64ToFile(b64, mimeType, filename) {
    const binStr = typeof atob === 'function' ? atob(String(b64 || '')) : '';
    const bytes = new Uint8Array(binStr.length);
    for (let i = 0; i < binStr.length; i++) {
      bytes[i] = binStr.charCodeAt(i);
    }
    const mime = String(mimeType || 'image/png');
    const ext = mime.split('/')[1] ? mime.split('/')[1].split(';')[0].replace('jpeg', 'jpg') : 'png';
    const name = String(filename || `rebound-tool-image.${ext}`);
    return new File([bytes], name, { type: mime });
  }

  async function attachMediaFilesToComposer(doc, adapter, mediaItems) {
    const items = Array.isArray(mediaItems) ? mediaItems.filter(m => m && m.data) : [];
    if (!items.length || typeof File === 'undefined' || typeof DataTransfer === 'undefined') {
      return { ok: false, count: 0, reason: 'no_media_or_unsupported' };
    }
    const rootDoc = doc || (typeof document !== 'undefined' ? document : null);
    if (!rootDoc) return { ok: false, count: 0, reason: 'no_document' };

    const files = [];
    for (let i = 0; i < Math.min(items.length, 4); i++) {
      try {
        const it = items[i];
        files.push(base64ToFile(it.data, it.mimeType, it.filename || `rebound-media-${i + 1}.png`));
      } catch { /* skip malformed item */ }
    }
    if (!files.length) return { ok: false, count: 0, reason: 'decode_failed' };

    const makeDt = () => {
      const dt = new DataTransfer();
      for (const f of files) dt.items.add(f);
      return dt;
    };

    // 1. Prefer <input type="file"> inside composer zone or document
    const zone = (adapter && typeof adapter.findComposerZone === 'function' && adapter.findComposerZone(rootDoc)) || null;
    const inputCandidates = [
      ...(zone && typeof zone.querySelectorAll === 'function' ? [...zone.querySelectorAll('input[type="file"]')] : []),
      ...([...rootDoc.querySelectorAll('input[type="file"]')]),
    ].filter((el, idx, arr) => el && arr.indexOf(el) === idx && !(el.closest && el.closest('#rebound-autocontinue-host')));

    for (const inp of inputCandidates) {
      try {
        const dt = makeDt();
        inp.files = dt.files;
        inp.dispatchEvent(new Event('input', { bubbles: true }));
        inp.dispatchEvent(new Event('change', { bubbles: true }));
        return { ok: true, count: files.length, method: 'file_input' };
      } catch { /* try next */ }
    }

    // 2. Fallback: ClipboardEvent('paste') or DragEvent('drop') on composer
    const comp = (adapter && typeof adapter.findComposer === 'function' && adapter.findComposer(rootDoc)) || zone;
    if (comp) {
      try {
        if (typeof ClipboardEvent === 'function') {
          const dt = makeDt();
          const pev = new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: dt });
          comp.dispatchEvent(pev);
          return { ok: true, count: files.length, method: 'paste' };
        }
      } catch { /* fall through */ }
      try {
        if (typeof DragEvent === 'function') {
          const dt = makeDt();
          for (const evType of ['dragenter', 'dragover', 'drop']) {
            comp.dispatchEvent(new DragEvent(evType, { bubbles: true, cancelable: true, dataTransfer: dt }));
          }
          return { ok: true, count: files.length, method: 'drop' };
        }
      } catch { /* ignore */ }
    }

    return { ok: false, count: 0, reason: 'no_upload_target' };
  }

  /**
   * Summarizes a parsed tool call into a short readable target string for DOM cards.
   */
  function summarizeCallTarget(call) {
    if (!call || !call.valid) return call && call.error ? String(call.error).slice(0, 64) : 'invalid call';
    const a = (call.arguments && typeof call.arguments === 'object') ? call.arguments : {};
    if (a.path) return String(a.path);
    if (Array.isArray(a.paths) && a.paths.length) return a.paths.slice(0, 2).join(', ') + (a.paths.length > 2 ? ` (+${a.paths.length - 2})` : '');
    if (Array.isArray(a.calls)) return `${a.calls.length} sub-call(s)`;
    if (Array.isArray(a.files)) return `${a.files.length} file(s)`;
    if (a.command) return String(a.command).slice(0, 60);
    if (a.query) return `"${String(a.query).slice(0, 48)}"`;
    if (a.pattern) return String(a.pattern);
    if (a.action) return String(a.action);
    if (a.from && a.to) return `${a.from} -> ${a.to}`;
    return call.project || '';
  }

  /**
   * Injects lightweight scoped CSS into the host page for native DOM tool cards,
   * collapsible <rebound_results> pills, armed-message badges, and @file / /cmd popup.
   */
  function ensureDomStyles(doc) {
    const rootDoc = doc || (typeof document !== 'undefined' ? document : null);
    if (!rootDoc || !rootDoc.head) return;
    if (rootDoc.getElementById('rebound-chat-agent-dom-style')) return;
    const style = rootDoc.createElement('style');
    style.id = 'rebound-chat-agent-dom-style';
    style.textContent = `
      .rebound-dom-ui { font-family: system-ui, -apple-system, Segoe UI, Roboto, sans-serif; color: #e2e8f0; }
      .rebound-tool-deck { display: flex; flex-direction: column; gap: 6px; margin: 8px 0; }
      .rebound-tool-card { background: rgba(15, 23, 42, 0.92); border: 1px solid rgba(71, 85, 105, 0.65); border-radius: 10px; padding: 8px 11px; font-size: 12.5px; box-shadow: 0 4px 14px rgba(0,0,0,0.22); }
      .rebound-tool-card[data-status="running"] { border-color: rgba(59, 130, 246, 0.75); }
      .rebound-tool-card[data-status="ok"] { border-color: rgba(34, 197, 94, 0.55); }
      .rebound-tool-card[data-status="error"] { border-color: rgba(239, 68, 68, 0.65); }
      .rebound-tool-card[data-status="pending"] { border-color: rgba(245, 158, 11, 0.78); background: rgba(34, 26, 12, 0.92); }
      .rebound-tc-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; flex-wrap: wrap; }
      .rebound-tc-left { display: inline-flex; align-items: center; gap: 7px; min-width: 0; }
      .rebound-tc-tool { font-weight: 700; color: #93c5fd; font-family: ui-monospace, Consolas, monospace; font-size: 12px; }
      .rebound-tc-target { color: #cbd5e1; font-size: 11.5px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 320px; }
      .rebound-tc-badge { font-size: 10.5px; font-weight: 700; padding: 2px 7px; border-radius: 999px; background: rgba(30, 41, 59, 0.9); color: #94a3b8; white-space: nowrap; }
      .rebound-tc-badge.running { background: rgba(30, 58, 138, 0.8); color: #93c5fd; }
      .rebound-tc-badge.ok { background: rgba(20, 83, 45, 0.85); color: #86efac; }
      .rebound-tc-badge.error { background: rgba(127, 29, 29, 0.85); color: #fca5a5; }
      .rebound-tc-badge.pending { background: rgba(120, 53, 15, 0.88); color: #fde68a; }
      .rebound-tc-actions { display: flex; align-items: center; gap: 6px; margin-top: 7px; }
      .rebound-tc-btn { border: 1px solid #334155; background: #1e293b; color: #e2e8f0; border-radius: 7px; padding: 4px 10px; font-size: 11.5px; font-weight: 600; cursor: pointer; }
      .rebound-tc-btn:hover { background: #334155; }
      .rebound-tc-btn.approve { background: #2563eb; border-color: #3b82f6; color: #fff; }
      .rebound-tc-btn.approve:hover { background: #1d4ed8; }
      .rebound-tc-btn.reject { background: #7f1d1d; border-color: #ef4444; color: #fecaca; }
      .rebound-tc-details { margin-top: 6px; }
      .rebound-tc-details summary { cursor: pointer; font-size: 11px; color: #94a3b8; user-select: none; }
      .rebound-tc-pre { margin: 5px 0 0; padding: 7px 9px; border-radius: 7px; background: rgba(2, 6, 23, 0.82); color: #cbd5e1; font-family: ui-monospace, Consolas, monospace; font-size: 11px; max-height: 180px; overflow: auto; white-space: pre-wrap; word-break: break-word; }
      .rebound-collapse-pill { display: inline-flex; align-items: center; gap: 7px; padding: 4px 10px; border-radius: 999px; background: rgba(15, 23, 42, 0.88); border: 1px solid rgba(59, 130, 246, 0.45); color: #bfdbfe; font-size: 11.5px; font-weight: 600; cursor: pointer; user-select: none; margin: 2px 0; }
      .rebound-collapse-pill:hover { border-color: #60a5fa; background: rgba(30, 41, 59, 0.95); }
      .rebound-collapse-pill.results { border-color: rgba(34, 197, 94, 0.42); color: #bbf7d0; }
      .rebound-collapse-raw { margin-top: 6px; padding: 8px 10px; border-radius: 8px; background: rgba(2, 6, 23, 0.84); border: 1px solid rgba(51, 65, 85, 0.7); color: #cbd5e1; font-family: ui-monospace, Consolas, monospace; font-size: 11px; max-height: 220px; overflow: auto; white-space: pre-wrap; word-break: break-word; }
      .rebound-hidden-src { display: none !important; }
    `;
    rootDoc.head.appendChild(style);
  }

  /**
   * Collapses `<rebound_results>` and armed inline preambles in user bubbles,
   * and upgrades `<rebound_call>` blocks in assistant turns into native DOM cards.
   */
  function enhanceChatDom(doc, adapter, ctx) {
    const rootDoc = doc || (typeof document !== 'undefined' ? document : null);
    if (!rootDoc || !adapter) return { userCollapsed: 0, cardsRendered: 0 };
    ensureDomStyles(rootDoc);

    const P = (root && root.ReboundProtocol) || null;
    const callStatuses = (ctx && ctx.callStatuses) || new Map(); // turnKey -> { status, results, ms }
    const pendingInfo = (ctx && ctx.pendingToolCalls) || null;
    const onApprove = (ctx && typeof ctx.onApprove === 'function') ? ctx.onApprove : null;
    const onApplyLocal = (ctx && typeof ctx.onApplyLocal === 'function') ? ctx.onApplyLocal : null;
    const onReject = (ctx && typeof ctx.onReject === 'function') ? ctx.onReject : null;
    const confirmDestructive = !(ctx && ctx.confirmDestructive === false);

    let userCollapsed = 0;
    let cardsRendered = 0;

    // 1. User turns: collapse <rebound_results> and <!-- REBOUND_MCP_START --> preambles
    const userTurns = typeof adapter.findUserTurns === 'function' ? adapter.findUserTurns(rootDoc) : [];
    for (const uEl of userTurns) {
      if (!uEl || !uEl.isConnected) continue;
      const raw = (uEl.dataset && uEl.dataset.reboundRawText) || String(uEl.textContent || '');
      if (!raw) continue;

      if (raw.includes('<rebound_results') && !uEl.querySelector('.rebound-results-wrap')) {
        if (uEl.dataset) uEl.dataset.reboundRawText = raw;
        const count = (raw.match(/<result\b/gi) || []).length || 1;
        const kb = (raw.length / 1024).toFixed(1);
        const hasErr = /status="(?:error|partial_error)"/i.test(raw);
        for (const ch of [...uEl.children]) {
          if (!ch.classList || !ch.classList.contains('rebound-dom-ui')) {
            ch.classList.add('rebound-hidden-src');
          }
        }
        // Clear bare text nodes safely while keeping raw text in dataset
        for (const n of [...uEl.childNodes]) {
          if (n.nodeType === 3 && n.textContent && n.textContent.trim()) {
            n.textContent = '';
          }
        }
        const wrap = rootDoc.createElement('div');
        wrap.className = 'rebound-dom-ui rebound-results-wrap';
        const pill = rootDoc.createElement('button');
        pill.type = 'button';
        pill.className = 'rebound-collapse-pill results';
        pill.textContent = `\u21b3 ${count} result${count > 1 ? 's' : ''} \u00b7 ${kb} KB${hasErr ? ' \u00b7 warn' : ''}`;
        const rawPre = rootDoc.createElement('pre');
        rawPre.className = 'rebound-collapse-raw';
        rawPre.hidden = true;
        rawPre.textContent = raw;
        pill.addEventListener('click', ev => {
          ev.stopPropagation();
          rawPre.hidden = !rawPre.hidden;
        });
        wrap.append(pill, rawPre);
        uEl.prepend(wrap);
        userCollapsed += 1;
        continue;
      }

      if (raw.includes('<!-- REBOUND_MCP_START -->') && raw.includes('<!-- REBOUND_MCP_END -->') && !uEl.querySelector('.rebound-armed-wrap')) {
        if (uEl.dataset) uEl.dataset.reboundRawText = raw;
        const startIdx = raw.indexOf('<!-- REBOUND_MCP_START -->');
        const endIdx = raw.indexOf('<!-- REBOUND_MCP_END -->');
        if (startIdx !== -1 && endIdx > startIdx) {
          const preBlock = raw.slice(startIdx, endIdx + '<!-- REBOUND_MCP_END -->'.length);
          const userRest = `${raw.slice(0, startIdx)}${raw.slice(endIdx + '<!-- REBOUND_MCP_END -->'.length)}`.trim();
          const armedMatch = preBlock.match(/<!-- REBOUND_CHAT_ARMED:([^>]*) -->/);
          const projLabel = armedMatch && armedMatch[1] ? armedMatch[1].trim() : 'connected';

          for (const ch of [...uEl.children]) {
            if (!ch.classList || !ch.classList.contains('rebound-dom-ui')) {
              ch.classList.add('rebound-hidden-src');
            }
          }
          for (const n of [...uEl.childNodes]) {
            if (n.nodeType === 3 && n.textContent && n.textContent.trim()) {
              n.textContent = '';
            }
          }

          const wrap = rootDoc.createElement('div');
          wrap.className = 'rebound-dom-ui rebound-armed-wrap';
          const badge = rootDoc.createElement('button');
          badge.type = 'button';
          badge.className = 'rebound-collapse-pill';
          badge.textContent = `\u26a1 rebound-mcp \u00b7 ${projLabel}`;
          badge.title = 'Click to view armed rebound-mcp preamble';
          const rawPre = rootDoc.createElement('pre');
          rawPre.className = 'rebound-collapse-raw';
          rawPre.hidden = true;
          rawPre.textContent = preBlock;
          badge.addEventListener('click', ev => {
            ev.stopPropagation();
            rawPre.hidden = !rawPre.hidden;
          });
          wrap.append(badge, rawPre);
          if (userRest) {
            const msgDiv = rootDoc.createElement('div');
            msgDiv.style.marginTop = '6px';
            msgDiv.style.whiteSpace = 'pre-wrap';
            msgDiv.textContent = userRest;
            wrap.append(msgDiv);
          }
          uEl.prepend(wrap);
          userCollapsed += 1;
        }
      }
    }

    // 2. Assistant turns: render native DOM tool cards for <rebound_call> blocks
    if (P && typeof P.extractToolCalls === 'function') {
      const modelTurns = typeof adapter.findModelTurns === 'function' ? adapter.findModelTurns(rootDoc) : [];
      const isStreamingNow = typeof adapter.isGenerating === 'function' && adapter.isGenerating(rootDoc);
      const getTurnKey = (ctx && typeof ctx.getTurnKey === 'function')
        ? ctx.getTurnKey
        : ((el, i, text) => `${i}:${fnv1aHex(text)}`);
      modelTurns.forEach((mEl, idx) => {
        if (!mEl || !mEl.isConnected) return;
        // Never freeze dataset.reboundRawText or hide raw source nodes on the actively streaming last turn.
        if (isStreamingNow && idx === modelTurns.length - 1) return;
        const readLive = () => (typeof adapter.extractTurnText === 'function' ? adapter.extractTurnText(mEl) : String(mEl.textContent || ''));
        const frozen = (mEl.dataset && mEl.dataset.reboundRawText) || '';
        let raw = frozen || readLive();
        if (frozen && idx === modelTurns.length - 1) {
          // The site may have added to the last answer since ("Continue"): the kept text must follow.
          delete mEl.dataset.reboundRawText;
          const live = readLive();
          if (live.length > frozen.length) raw = live;
          else mEl.dataset.reboundRawText = frozen;
        }
        const turnKey = getTurnKey(mEl, idx, raw);
        const isPending = Boolean(pendingInfo && pendingInfo.turnKey === turnKey);
        const stInfo = callStatuses.get(turnKey) || null;
        let calls = (raw && raw.includes('<rebound_call')) ? P.extractToolCalls(raw) : [];
        let callsFromThought = false;
        if (!calls.length && isPending && Array.isArray(pendingInfo.calls) && pendingInfo.calls.length) {
          calls = pendingInfo.calls;
          callsFromThought = Boolean(pendingInfo.fromThought);
        } else if (!calls.length && stInfo && Array.isArray(stInfo.calls) && stInfo.calls.length) {
          calls = stInfo.calls;
          callsFromThought = Boolean(stInfo.fromThought);
        }
        if (!calls.length) return;
        if (mEl.dataset && !mEl.dataset.reboundRawText && raw && raw.includes('<rebound_call')) {
          mEl.dataset.reboundRawText = raw;
        }
        const statusSig = `${turnKey}|${isPending ? 'pending' : (stInfo ? stInfo.status : 'detected')}|${stInfo && stInfo.ms ? stInfo.ms : 0}|${calls.length}|${callsFromThought ? 't' : 'r'}`;

        let deck = mEl.querySelector('.rebound-tool-deck');
        if (deck && deck.dataset.sig === statusSig) {
          cardsRendered += calls.length;
          return;
        }
        if (deck) deck.remove();

        // Hide raw <rebound_call> code blocks visually while preserving original text in dataset
        const rawBlocks = [...mEl.querySelectorAll('pre, p, div')].filter(n => {
          if (n.closest && n.closest('.rebound-dom-ui')) return false;
          if (n === mEl) return false;
          const t = String(n.textContent || '');
          return t.includes('<rebound_call') || t.includes('</rebound_call>');
        });
        for (const rb of rawBlocks) {
          if (!rb.querySelector('.rebound-dom-ui')) {
            rb.classList.add('rebound-hidden-src');
          }
        }

        deck = rootDoc.createElement('div');
        deck.className = 'rebound-dom-ui rebound-tool-deck';
        deck.dataset.sig = statusSig;

        calls.forEach((c, cIdx) => {
          const perRes = stInfo && Array.isArray(stInfo.results) ? stInfo.results[cIdx] : null;
          const cardStatus = isPending
            ? 'pending'
            : (stInfo && stInfo.status === 'running')
              ? 'running'
              : perRes
                ? (perRes.ok ? 'ok' : 'error')
                : (stInfo ? stInfo.status : 'detected');

          const card = rootDoc.createElement('div');
          card.className = 'rebound-tool-card';
          card.dataset.status = cardStatus;
          card.dataset.tool = c.tool || 'parse_error';

          const head = rootDoc.createElement('div');
          head.className = 'rebound-tc-head';
          const left = rootDoc.createElement('div');
          left.className = 'rebound-tc-left';
          const toolEl = rootDoc.createElement('span');
          toolEl.className = 'rebound-tc-tool';
          toolEl.textContent = c.valid ? c.tool : 'parse_error';
          const targetEl = rootDoc.createElement('span');
          targetEl.className = 'rebound-tc-target';
          targetEl.textContent = summarizeCallTarget(c);
          left.append(toolEl, targetEl);

          const badge = rootDoc.createElement('span');
          badge.className = `rebound-tc-badge ${cardStatus}`;
          const fromThoughtTag = (callsFromThought || c.fromThought) ? ' \u00b7 thought' : '';
          const localOnlyTag = (stInfo && stInfo.appliedLocally) ? ' (0 reply)' : '';
          badge.textContent = cardStatus === 'pending'
            ? (pendingInfo && pendingInfo.effectiveMode === 'local_only'
              ? `Apply Locally (0 reply)${fromThoughtTag}`
              : (pendingInfo && pendingInfo.fromThought
                ? 'Approve (from thought)'
                : (pendingInfo && pendingInfo.webToolsActive ? 'Approve (Web Search ON)' : 'Approval needed')))
            : cardStatus === 'running'
              ? `Running...${fromThoughtTag}`
              : cardStatus === 'ok'
                ? `\u2713 ${perRes && typeof perRes.ms === 'number' ? `${perRes.ms}ms` : 'done'}${localOnlyTag}${perRes && perRes.prefetched ? ' (prefetched)' : (perRes && perRes.cachedDelta ? ' (cache)' : '')}${fromThoughtTag}`
                : cardStatus === 'error'
                  ? `\u2717 error${localOnlyTag}${fromThoughtTag}`
                  : 'queued';
          head.append(left, badge);
          card.append(head);

          const det = rootDoc.createElement('details');
          det.className = 'rebound-tc-details';
          const sum = rootDoc.createElement('summary');
          sum.textContent = c.project ? `Details (${c.project})` : 'Details';
          const pre = rootDoc.createElement('pre');
          pre.className = 'rebound-tc-pre';
          pre.textContent = c.valid
            ? JSON.stringify({ project: c.project, tool: c.tool, arguments: c.arguments }, null, 2)
            : String(c.error || c.raw || '');
          det.append(sum, pre);
          card.append(det);

          if (isPending && cIdx === calls.length - 1 && (onApprove || onApplyLocal || onReject)) {
            const act = rootDoc.createElement('div');
            act.className = 'rebound-tc-actions';
            const isLocalMode = Boolean(pendingInfo && pendingInfo.effectiveMode === 'local_only');
            if (onApplyLocal && isLocalMode) {
              const bLoc = rootDoc.createElement('button');
              bLoc.type = 'button';
              bLoc.className = 'rebound-tc-btn approve';
              bLoc.textContent = calls.length > 1 ? `Apply Locally (${calls.length}, 0 reply)` : 'Apply Locally (0 reply)';
              bLoc.addEventListener('click', ev => {
                ev.stopPropagation();
                onApplyLocal(pendingInfo);
              });
              act.append(bLoc);
            }
            if (onApprove && !isLocalMode) {
              const bApp = rootDoc.createElement('button');
              bApp.type = 'button';
              bApp.className = 'rebound-tc-btn approve';
              bApp.textContent = calls.length > 1 ? `Approve & Run (${calls.length})` : 'Approve & Run';
              bApp.addEventListener('click', ev => {
                ev.stopPropagation();
                onApprove(pendingInfo);
              });
              act.append(bApp);
            }
            if (onApplyLocal && !isLocalMode) {
              const bLocAlt = rootDoc.createElement('button');
              bLocAlt.type = 'button';
              bLocAlt.className = 'rebound-tc-btn';
              bLocAlt.textContent = 'Apply Locally (0 reply)';
              bLocAlt.title = 'Run locally on disk without sending any <rebound_results> reply back to the chat';
              bLocAlt.addEventListener('click', ev => {
                ev.stopPropagation();
                onApplyLocal(pendingInfo);
              });
              act.append(bLocAlt);
            }
            if (onReject) {
              const bRej = rootDoc.createElement('button');
              bRej.type = 'button';
              bRej.className = 'rebound-tc-btn reject';
              bRej.textContent = 'Reject';
              bRej.addEventListener('click', ev => {
                ev.stopPropagation();
                if (confirmDestructive && bRej.dataset.armed !== '1') {
                  bRej.dataset.armed = '1';
                  bRej.textContent = 'Confirm Reject?';
                  setTimeout(() => {
                    if (bRej.dataset.armed === '1') {
                      delete bRej.dataset.armed;
                      bRej.textContent = 'Reject';
                    }
                  }, 4000);
                  return;
                }
                delete bRej.dataset.armed;
                onReject(pendingInfo);
              });
              act.append(bRej);
            }
            card.append(act);
          }

          deck.append(card);
          cardsRendered += 1;
        });

        mEl.append(deck);
      });
    }

    return { userCollapsed, cardsRendered };
  }

  /**
   * Detects whether the current chat thread already carries an armed rebound-mcp preamble
   * or active tool-bridge exchange in the DOM.
   */
  function detectThreadArmedState(doc, adapter) {
    const rootDoc = doc || (typeof document !== 'undefined' ? document : null);
    if (!rootDoc || !adapter) return { armed: false, projects: [], source: 'none', userTurns: 0, modelTurns: 0 };
    const users = typeof adapter.findUserTurns === 'function' ? adapter.findUserTurns(rootDoc) : [];
    const models = typeof adapter.findModelTurns === 'function' ? adapter.findModelTurns(rootDoc) : [];
    for (const uEl of users) {
      if (!uEl) continue;
      const raw = (uEl.dataset && uEl.dataset.reboundRawText) || String(uEl.textContent || '');
      const hasBadge = typeof uEl.querySelector === 'function' && Boolean(uEl.querySelector('.rebound-armed-wrap'));
      if (raw.includes('<!-- REBOUND_MCP_START -->') || raw.includes(ARMED_MARKER_PREFIX) || hasBadge) {
        const m = raw.match(/<!-- REBOUND_CHAT_ARMED:([^>]*) -->/);
        let projects = m && m[1]
          ? m[1].split(',').map(s => s.trim()).filter(Boolean)
          : [];
        if (!projects.length && hasBadge) {
          const badgeEl = uEl.querySelector('.rebound-armed-wrap .rebound-collapse-pill');
          const bt = badgeEl ? String(badgeEl.textContent || '') : '';
          const parts = bt.split('\u00b7');
          if (parts.length > 1) {
            projects = parts[1].split(',').map(s => s.trim()).filter(s => s && s !== 'connected');
          }
        }
        return {
          armed: true,
          projects,
          source: hasBadge ? 'dom_badge' : 'dom_marker',
          userTurns: users.length,
          modelTurns: models.length,
        };
      }
      if (raw.includes('<rebound_results')) {
        return { armed: true, projects: [], source: 'protocol_seen', userTurns: users.length, modelTurns: models.length };
      }
    }
    for (const mEl of models) {
      if (!mEl) continue;
      const raw = (mEl.dataset && mEl.dataset.reboundRawText)
        || (typeof adapter.extractTurnText === 'function' ? adapter.extractTurnText(mEl) : String(mEl.textContent || ''));
      if (raw.includes('<rebound_call')) {
        return { armed: true, projects: [], source: 'protocol_seen', userTurns: users.length, modelTurns: models.length };
      }
    }
    return { armed: false, projects: [], source: 'none', userTurns: users.length, modelTurns: models.length };
  }

  /**
   * Computes a clear 3-part readiness summary separating Bridge/Extension,
   * Connected Projects/Sync, and Current Thread Arming state.
   */
  function resolveBridgeReadiness(info) {
    const o = info || {};
    const hasCdp = Boolean(o.hasCdp);
    const hasExtension = Boolean(o.hasExtension);
    const extInvalidated = Boolean(o.extInvalidated);
    const syncing = Boolean(o.syncing);
    const lastSyncAt = Number(o.lastSyncAt || 0);
    const lastSyncError = String(o.lastSyncError || '').trim();
    const connectedCount = Number(o.connectedCount || 0);
    const selectedCount = Number(o.selectedCount || 0);
    const totalConfigured = Number(o.totalConfigured || 0);
    const threadArmed = Boolean(o.threadArmed);
    const armedProjects = Array.isArray(o.armedProjects) ? o.armedProjects.filter(Boolean) : [];
    const autoArm = Boolean(o.autoArm);
    const isBlankChat = Boolean(o.isBlankChat);

    // 1. Bridge / Extension health
    let extension;
    if (extInvalidated) {
      extension = {
        level: 'err',
        label: 'Reload tab',
        detail: 'Extension was reloaded — refresh this page (F5) to reconnect',
      };
    } else if (hasCdp) {
      extension = { level: 'ok', label: 'CDP live', detail: 'Direct host bridge active' };
    } else if (hasExtension) {
      extension = { level: 'ok', label: 'Ext OK', detail: 'Browser extension loaded' };
    } else {
      extension = { level: 'err', label: 'No bridge', detail: 'Install/enable extension or connect via rebound-mcp' };
    }

    // 2. Server / Projects connection & sync
    let projects;
    if (extInvalidated) {
      projects = { level: 'err', label: 'Paused', detail: 'Waiting for page reload (F5)' };
    } else if (syncing) {
      projects = { level: 'syncing', label: 'Syncing...', detail: 'Checking connected rebound-mcp projects' };
    } else if (lastSyncError && connectedCount === 0) {
      projects = { level: 'err', label: 'Sync error', detail: lastSyncError };
    } else if (connectedCount > 0 && selectedCount === 0) {
      projects = {
        level: 'warn',
        label: `0/${connectedCount} sel`,
        detail: 'Projects connected, none checked for this tab',
      };
    } else if (connectedCount > 0) {
      projects = {
        level: 'ok',
        label: selectedCount === connectedCount ? `${connectedCount} ready` : `${selectedCount}/${connectedCount} sel`,
        detail: lastSyncError ? `Connected (last sync warn: ${lastSyncError})` : 'Connected & ready for <rebound_call>',
      };
    } else if (lastSyncAt > 0 && totalConfigured > 0) {
      projects = {
        level: 'warn',
        label: 'Offline',
        detail: `${totalConfigured} saved project(s), none reachable right now`,
      };
    } else if (lastSyncAt > 0) {
      projects = {
        level: 'warn',
        label: 'No project',
        detail: 'Add or start a project in the rebound-mcp popup/app',
      };
    } else {
      projects = {
        level: 'idle',
        label: 'Checking...',
        detail: 'Initial project sync pending',
      };
    }

    // 3. Current thread armed state
    let thread;
    if (threadArmed) {
      thread = {
        level: 'ok',
        label: 'Armed',
        detail: armedProjects.length
          ? `Thread armed for ${armedProjects.join(', ')}`
          : 'Thread contains rebound-mcp preamble / tool exchange',
      };
    } else if (autoArm && isBlankChat && !extInvalidated && (selectedCount > 0 || (lastSyncAt === 0 && (hasCdp || hasExtension)))) {
      thread = {
        level: 'warn',
        label: 'Auto-arm',
        detail: 'Will arm automatically on your 1st message',
      };
    } else {
      thread = {
        level: 'idle',
        label: 'Unarmed',
        detail: isBlankChat ? 'Click Arm Now or enable Auto-arm' : 'Existing chat without preamble — click Arm Now if needed',
      };
    }

    // Overall badge + short pill chip
    let overall = 'idle';
    let pillChip = '';
    if (extInvalidated) {
      overall = 'err';
      pillChip = 'Reload';
    } else if (syncing) {
      overall = 'syncing';
      pillChip = 'Sync';
    } else if (threadArmed) {
      overall = 'ok';
      pillChip = 'Armed';
    } else if (lastSyncError && connectedCount === 0) {
      overall = 'err';
      pillChip = 'Sync err';
    } else if (lastSyncAt > 0 && connectedCount === 0) {
      overall = 'warn';
      pillChip = 'No proj';
    } else if (connectedCount > 0 && selectedCount === 0) {
      overall = 'warn';
      pillChip = '0 sel';
    } else if (autoArm && isBlankChat && selectedCount > 0) {
      overall = 'warn';
      pillChip = 'Auto-arm';
    } else if (connectedCount > 0) {
      overall = 'ok';
      pillChip = '';
    }

    return { extension, projects, thread, overall, pillChip };
  }

  return {
    DEFAULT_CHAT_BUDGET_CHARS,
    DEFAULT_CONTEXT_WINDOW_TOKENS,
    CHAT_BUDGET_PRESETS,
    CORE_TOOL_NAMES,
    STRICT_READ_ONLY_TOOLS,
    SLASH_COMMANDS,
    ARMED_MARKER_PREFIX,
    ARMED_MARKER_SUFFIX,
    isStrictReadOnlyCall,
    speculativeCallKey,
    extractLastReboundCallBlock,
    recoverCallsFromThought,
    summarizeLiveThoughtActivity,
    extractSpeculativeReadCalls,
    createSpeculativePrefetchCache,
    detectThoughtDrift,
    extractThoughtMemoryForHandoff,
    estimateTokens,
    buildCompactPreamble,
    wrapFirstUserMessage,
    handleReboundHelpCall,
    createFileReadCache,
    estimateConversationContext,
    buildAntiDriftReminder,
    buildHandoffPrompt,
    buildOneShotPackPrompt,
    savePendingHandoff,
    consumePendingHandoff,
    fuzzyMatchFiles,
    extractAtQuery,
    extractSlashQuery,
    attachMediaFilesToComposer,
    summarizeCallTarget,
    ensureDomStyles,
    enhanceChatDom,
    detectThreadArmedState,
    resolveBridgeReadiness,
  };
});
