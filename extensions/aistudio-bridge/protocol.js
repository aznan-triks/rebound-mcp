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

  function isWriteTool(toolName) {
    return WRITE_TOOLS.has(String(toolName || '').trim());
  }

  function supportsIdempotencyKey(toolName) {
    return IDEMPOTENT_TOOLS.has(String(toolName || '').trim());
  }

  function buildIdempotencyKey(turnId, callIndex, tool, args) {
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
      .replace(/\s+/g, ' ')
      .trim()
      .slice(0, 140);
    const schema = (tool && tool.inputSchema) || {};
    const props = (schema.properties && typeof schema.properties === 'object') ? schema.properties : {};
    const req = new Set(Array.isArray(schema.required) ? schema.required : []);
    const keys = Object.keys(props);
    const argsSpec = keys.length
      ? keys.map(k => `${k}${req.has(k) ? '*' : ''}:${compactPropType(props[k])}`).join(', ')
      : '';
    return `- ${name}(${argsSpec})${desc ? ` — ${desc}` : ''}`;
  }

  function buildSystemInstructions(opts) {
    const projects = (opts && Array.isArray(opts.projects) ? opts.projects : []).filter(p => p && p.enabled);
    const toolsByProject = (opts && opts.toolsByProject) || {};
    const instructionsByProject = (opts && opts.instructionsByProject) || {};
    const multi = projects.length > 1;
    const primaryName = projects[0] ? projects[0].name : 'project';

    const lines = [
      MARKER_START,
      'You are connected to local project folders through rebound-mcp (live local bridge, full-auto tool execution).',
      '',
      '## How to call tools',
      'Whenever you need to read, search, edit, run tests, or inspect git in the project, emit ONE <rebound_call> block with strict JSON (either a single object or a JSON array of calls):',
      '',
      '<rebound_call>',
      multi
        ? `{"project":"${primaryName}","tool":"batch_read","arguments":{"calls":[{"tool":"list_directory","arguments":{}},{"tool":"read_file","arguments":{"path":"AGENTS.md"}}]}}`
        : '{"tool":"batch_read","arguments":{"calls":[{"tool":"list_directory","arguments":{}},{"tool":"read_file","arguments":{"path":"AGENTS.md"}}]}}',
      '</rebound_call>',
      '',
      '## Strict execution rules',
      '1. Emit ONLY valid JSON inside <rebound_call>...</rebound_call> (no comments, no trailing commas; escape double quotes as \\" and Windows backslashes as \\\\ inside strings).',
      '2. Prefer a SINGLE <rebound_call> block per turn (use batch_read, batch, or a JSON array [{...}, {...}] inside one <rebound_call>...</rebound_call>).',
      '3. Immediately after the single closing </rebound_call> tag, END your response completely. NEVER repeat </rebound_call> and NEVER invent or guess <rebound_results>.',
      '4. Group writes with write_files, edit_file (edits[]), apply_patch, or batch.',
      '5. Always read AGENTS.md at the project root first if it exists, and follow its rules.',
      '6. When you have finished your task (no more tools needed), respond normally without any <rebound_call> tags.',
    ];

    if (multi) {
      lines.push(`7. Multiple projects are connected. Always include "project" set to one of: ${projects.map(p => `"${p.name}"`).join(', ')}.`);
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

  function buildInstructionProfileName(projects) {
    const active = (Array.isArray(projects) ? projects : []).filter(p => p && p.enabled);
    if (!active.length) return '';
    const seen = new Set();
    const names = [];
    for (const p of active) {
      const nm = String(p.name || '').trim();
      if (!nm) continue;
      const key = nm.toLowerCase();
      if (seen.has(key)) continue;
      seen.add(key);
      names.push(nm);
    }
    if (!names.length) return '';
    let label = names[0];
    if (names.length === 2) {
      label = `${names[0]} + ${names[1]}`;
    } else if (names.length > 2) {
      label = `${names[0]} + ${names[1]} (+${names.length - 2})`;
    }
    return label.length > 60 ? `${label.slice(0, 57).trimEnd()}...` : label;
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

  function tryParseJsonLoose(raw) {
    let s = String(raw || '').trim();
    // Strip optional markdown code fences inside <rebound_call>
    s = s.replace(/^```(?:json)?\s*/i, '').replace(/\s*```$/, '').trim();
    try {
      return { ok: true, value: JSON.parse(s) };
    } catch (e1) {
      // Attempt safe trailing-comma cleanup
      const cleaned = s.replace(/,\s*([}\]])/g, '$1');
      try {
        return { ok: true, value: JSON.parse(cleaned) };
      } catch (e2) {
        return { ok: false, error: e1.message || 'Invalid JSON', raw: s };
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
          error: `Malformed JSON inside <rebound_call>: ${parsed.error}. Tip: escape inner quotes as \\" and backslashes as \\\\.`,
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

  function truncateSmart(str, maxChars) {
    const s = String(str || '');
    if (s.length <= maxChars) return s;
    const headLen = Math.floor(maxChars * 0.72);
    const tailLen = Math.max(200, maxChars - headLen - 120);
    const omitted = s.length - headLen - tailLen;
    return `${s.slice(0, headLen)}\n\n... [truncated ${omitted} chars by rebound-mcp bridge] ...\n\n${s.slice(s.length - tailLen)}`;
  }

  // Image blocks of an MCP result as { mimeType, data } (base64), for the page to attach to the reply.
  function extractMcpImages(resultObj) {
    if (!resultObj || !Array.isArray(resultObj.content)) return [];
    return resultObj.content
      .filter(b => b && b.type === 'image' && typeof b.data === 'string' && b.data)
      .map(b => ({ mimeType: b.mimeType || 'image/png', data: b.data }));
  }

  function formatToolResults(results, opts) {
    const maxPer = (opts && opts.maxCharsPerResult) || 36000;
    const maxTotal = (opts && opts.maxTotalChars) || 120000;
    const parts = ['<rebound_results>'];
    let budget = maxTotal - 120;

    for (const r of results || []) {
      const status = r.ok ? 'ok' : 'error';
      const projAttr = r.project ? ` project="${String(r.project).replace(/"/g, "'")}"` : '';
      const msAttr = typeof r.ms === 'number' ? ` ms="${r.ms}"` : '';
      const toolAttr = String(r.tool || 'unknown').replace(/"/g, "'");
      const allowed = Math.max(400, Math.min(maxPer, budget));
      const body = truncateSmart(r.text || r.error || '', allowed);
      budget -= body.length + 100;
      parts.push(`<result tool="${toolAttr}"${projAttr} status="${status}"${msAttr}>`);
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

  function toGeminiFunctionDeclarations(tools) {
    return (tools || []).map(t => {
      const decl = {
        name: String(t.name || '').trim(),
        description: String(t.description || '').replace(/\s+/g, ' ').trim().slice(0, 300),
      };
      const schema = t.inputSchema || {};
      const hasProps = schema.properties && Object.keys(schema.properties).length > 0;
      if (hasProps) {
        decl.parameters = sanitizeGeminiSchema(schema);
      }
      return decl;
    });
  }

  return {
    MARKER_START,
    MARKER_END,
    fnv1aHex,
    isWriteTool,
    supportsIdempotencyKey,
    buildIdempotencyKey,
    normalizeMcpUrl,
    parseReboundImport,
    compactToolLine,
    buildSystemInstructions,
    buildInstructionProfileName,
    mergeSystemInstructions,
    detectRunawayLoop,
    extractToolCalls,
    formatToolResults,
    extractMcpImages,
    toGeminiFunctionDeclarations,
  };
});
