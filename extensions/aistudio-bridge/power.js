/* global document, window, location, MutationObserver, Event, InputEvent, KeyboardEvent, getComputedStyle */
(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) {
    module.exports = api;
  }
  if (root) {
    root.ReboundAiStudioPower = api;
  }
})(typeof globalThis !== 'undefined' ? globalThis : this, function () {
  'use strict';

  // ---- 1. Agent Run-Settings Profiles & Dynamic Thinking ----

  const AGENT_PROFILES = {
    architect: {
      id: 'architect',
      label: 'Architect / Research',
      short: 'Architect',
      description: 'Pro model, High thinking (24k), Max output (65k), temp 0.4, Google Search & URL Context ON for deep planning and docs.',
      modelHints: ['gemini 3 pro', 'gemini 2.5 pro', '3 pro', '2.5 pro', 'pro', 'thinking'],
      thinking: 'high',
      thinkingBudget: 24576,
      maxOutputTokens: 65536,
      temperature: 0.4,
      googleSearch: true,
      urlContext: true,
      codeExecution: false,
      functionCalling: true,
    },
    deep_code: {
      id: 'deep_code',
      label: 'Deep Code / Refactor',
      short: 'Deep Code',
      description: 'Pro model, High thinking (20k), Max output (65k), low temp 0.15, web tools OFF for large reliable multi-file batches.',
      modelHints: ['gemini 3 pro', 'gemini 2.5 pro', '3 pro', '2.5 pro', 'pro'],
      thinking: 'high',
      thinkingBudget: 20480,
      maxOutputTokens: 65536,
      temperature: 0.15,
      googleSearch: false,
      urlContext: false,
      codeExecution: false,
      functionCalling: true,
    },
    fast_exec: {
      id: 'fast_exec',
      label: 'Fast Execution',
      short: 'Fast Exec',
      description: 'Flash model, Low thinking (2k), 16k output, temp 0.1, web tools OFF for rapid targeted edits.',
      modelHints: ['gemini 2.5 flash', 'gemini 3 flash', '2.5 flash', 'flash', 'lite'],
      thinking: 'low',
      thinkingBudget: 2048,
      maxOutputTokens: 16384,
      temperature: 0.1,
      googleSearch: false,
      urlContext: false,
      codeExecution: false,
      functionCalling: true,
    },
    debug_audit: {
      id: 'debug_audit',
      label: 'Debug / Audit',
      short: 'Debug / Audit',
      description: 'Pro model, High thinking (16k), Max output (65k), temp 0.1, Search & Code Execution ON for root-cause debugging.',
      modelHints: ['gemini 3 pro', 'gemini 2.5 pro', '3 pro', '2.5 pro', 'pro', 'flash'],
      thinking: 'high',
      thinkingBudget: 16384,
      maxOutputTokens: 65536,
      temperature: 0.1,
      googleSearch: true,
      urlContext: false,
      codeExecution: true,
      functionCalling: true,
    },
    multimodal: {
      id: 'multimodal',
      label: 'Multimodal Debug (Video/Audio/UI)',
      short: 'Multimodal',
      description: 'Pro model, Medium thinking (12k), 32k output, temp 0.3 for screenshots, H.264 Studio videos, audio, and PDFs.',
      modelHints: ['gemini 3 pro', 'gemini 2.5 pro', '3 pro', '2.5 pro', 'pro', 'flash'],
      thinking: 'medium',
      thinkingBudget: 12288,
      maxOutputTokens: 32768,
      temperature: 0.3,
      googleSearch: false,
      urlContext: false,
      codeExecution: false,
      functionCalling: true,
    },
  };

  const PROFILE_ALIASES = {
    analyst: 'debug_audit',
    code: 'deep_code',
    debug: 'debug_audit',
  };

  function normalizeCustomProfiles(customProfiles) {
    if (!Array.isArray(customProfiles)) return [];
    const out = [];
    const seen = new Set();
    for (const raw of customProfiles) {
      if (!raw || typeof raw !== 'object') continue;
      const id = String(raw.id || '').trim().toLowerCase().replace(/[^a-z0-9_-]+/g, '_');
      if (!id || seen.has(id)) continue;
      seen.add(id);
      const label = String(raw.label || raw.short || id).trim().slice(0, 60);
      const short = String(raw.short || label).trim().slice(0, 24);
      out.push({
        id,
        label,
        short,
        custom: true,
        description: String(raw.description || `Custom preset (${label})`).trim().slice(0, 200),
        modelHints: Array.isArray(raw.modelHints)
          ? raw.modelHints.map(String).filter(Boolean)
          : (typeof raw.model === 'string' && raw.model.trim() ? [raw.model.trim()] : []),
        thinking: ['off', 'low', 'medium', 'high'].includes(String(raw.thinking || '').toLowerCase())
          ? String(raw.thinking).toLowerCase()
          : 'medium',
        thinkingBudget: typeof raw.thinkingBudget === 'number' ? raw.thinkingBudget : 10240,
        maxOutputTokens: raw.maxOutputTokens === 'max'
          ? 'max'
          : (typeof raw.maxOutputTokens === 'number' ? raw.maxOutputTokens : 65536),
        temperature: typeof raw.temperature === 'number' ? raw.temperature : null,
        topP: typeof raw.topP === 'number' ? raw.topP : null,
        mediaResolution: typeof raw.mediaResolution === 'string' ? raw.mediaResolution : '',
        googleSearch: typeof raw.googleSearch === 'boolean' ? raw.googleSearch : null,
        urlContext: typeof raw.urlContext === 'boolean' ? raw.urlContext : null,
        codeExecution: typeof raw.codeExecution === 'boolean' ? raw.codeExecution : null,
        functionCalling: typeof raw.functionCalling === 'boolean' ? raw.functionCalling : null,
        structuredOutput: typeof raw.structuredOutput === 'boolean' ? raw.structuredOutput : null,
      });
    }
    return out;
  }

  function getAgentProfile(id, customProfiles) {
    const raw = String(id || '').trim().toLowerCase();
    const key = PROFILE_ALIASES[raw] || raw;
    if (AGENT_PROFILES[key]) return AGENT_PROFILES[key];
    const customs = normalizeCustomProfiles(customProfiles);
    return customs.find(p => p.id === key || p.short.toLowerCase() === raw || p.label.toLowerCase() === raw) || null;
  }

  function listAgentProfiles(customProfiles) {
    return [...Object.values(AGENT_PROFILES), ...normalizeCustomProfiles(customProfiles)];
  }

  /**
   * Recommends the next Thinking level (and optional Output Length boost) based on recent turn telemetry and tool outcomes.
   * Isolated from tool toggles: Dynamic Thinking never flips Google Search / URL Context / Code Exec.
   */
  function suggestThinkingLevel(ctx) {
    const c = ctx || {};
    const current = String(c.currentLevel || 'medium').toLowerCase();
    const hadToolError = Boolean(c.hadToolError);
    const hadSubError = Boolean(c.hadSubError);
    const hadParseError = Boolean(c.hadParseError);
    const finishReason = String(c.finishReason || '').toUpperCase();
    const smoothTurns = Number(c.consecutiveSmoothTurns || 0);
    const isPlanning = Boolean(c.isPlanningTurn);

    if (hadToolError || hadSubError || hadParseError || finishReason === 'MALFORMED_FUNCTION_CALL') {
      return {
        level: 'high',
        budget: 24576,
        changed: current !== 'high',
        boostMaxOutput: false,
        reason: hadParseError
          ? 'parse_error_recovery'
          : hadSubError
            ? 'batch_sub_error_recovery'
            : 'tool_error_recovery',
      };
    }
    if (isPlanning) {
      return {
        level: 'high',
        budget: 20480,
        changed: current !== 'high',
        boostMaxOutput: false,
        reason: 'planning_phase',
      };
    }
    if (finishReason === 'MAX_TOKENS') {
      return {
        level: 'medium',
        budget: 8192,
        changed: current !== 'medium',
        boostMaxOutput: true,
        reason: 'max_tokens_balance',
      };
    }
    if (smoothTurns >= 3) {
      return {
        level: 'low',
        budget: 2048,
        changed: current !== 'low',
        boostMaxOutput: false,
        reason: 'smooth_execution_streak',
      };
    }
    return {
      level: current || 'medium',
      budget: current === 'high' ? 24576 : current === 'low' ? 2048 : 10240,
      changed: false,
      boostMaxOutput: false,
      reason: 'steady',
    };
  }

  function clampSettingValue(desired, min, max, fallbackMax) {
    const lo = Number.isFinite(Number(min)) ? Number(min) : 0;
    const rawHi = Number(max);
    const hi = Number.isFinite(rawHi) && rawHi > lo ? rawHi : (Number(fallbackMax) || 65536);
    if (desired === 'max' || desired === Infinity) {
      return { value: hi, min: lo, max: hi, clamped: false };
    }
    const num = Number(desired);
    if (!Number.isFinite(num)) {
      return { value: hi, min: lo, max: hi, clamped: true };
    }
    const clampedVal = Math.max(lo, Math.min(hi, num));
    return { value: clampedVal, min: lo, max: hi, clamped: clampedVal !== num };
  }

  // ---- 2. CDP Network / Usage Telemetry & Context Pressure ----

  const DEFAULT_CONTEXT_WINDOW = 1048576; // 1M tokens standard in Gemini AI Studio

  function parseUsageTelemetry(payload) {
    if (!payload) return null;
    let text = '';
    if (typeof payload === 'string') {
      text = payload;
    } else {
      try {
        text = JSON.stringify(payload);
      } catch {
        return null;
      }
    }
    if (!text) return null;

    let promptTokens = 0;
    let outputTokens = 0;
    let thoughtsTokens = 0;
    let totalTokens = 0;
    let finishReason = '';
    let model = '';

    // 1. Standard JSON shape: usageMetadata / candidates[0].finishReason
    try {
      const obj = typeof payload === 'object' ? payload : JSON.parse(text);
      const list = Array.isArray(obj) ? obj : [obj];
      for (const item of list) {
        if (!item || typeof item !== 'object') continue;
        const um = item.usageMetadata || item.usage_metadata;
        if (um && typeof um === 'object') {
          promptTokens = Number(um.promptTokenCount || um.prompt_token_count || promptTokens) || promptTokens;
          outputTokens = Number(um.candidatesTokenCount || um.candidates_token_count || outputTokens) || outputTokens;
          thoughtsTokens = Number(um.thoughtsTokenCount || um.thoughts_token_count || thoughtsTokens) || thoughtsTokens;
          totalTokens = Number(um.totalTokenCount || um.total_token_count || totalTokens) || totalTokens;
        }
        const cands = Array.isArray(item.candidates) ? item.candidates : [];
        for (const cand of cands) {
          if (cand && typeof cand.finishReason === 'string' && cand.finishReason) {
            finishReason = cand.finishReason;
          }
        }
        if (typeof item.modelVersion === 'string' && item.modelVersion) {
          model = item.modelVersion;
        }
      }
    } catch {
      // Streaming SSE / batchexecute / gRPC-web text fallback: regex extraction on known keys
      const pickLastNum = re => {
        let last = 0;
        let m;
        while ((m = re.exec(text)) !== null) {
          const n = Number(m[1]);
          if (Number.isFinite(n) && n > 0) last = n;
        }
        return last;
      };
      promptTokens = pickLastNum(/"(?:promptTokenCount|prompt_token_count)"\s*:\s*(\d+)/g);
      outputTokens = pickLastNum(/"(?:candidatesTokenCount|candidates_token_count)"\s*:\s*(\d+)/g);
      thoughtsTokens = pickLastNum(/"(?:thoughtsTokenCount|thoughts_token_count)"\s*:\s*(\d+)/g);
      totalTokens = pickLastNum(/"(?:totalTokenCount|total_token_count)"\s*:\s*(\d+)/g);
      const frMatches = [...text.matchAll(/"finishReason"\s*:\s*"([A-Z_]+)"/g)];
      if (frMatches.length) {
        finishReason = frMatches[frMatches.length - 1][1];
      }
      const mMatch = text.match(/"modelVersion"\s*:\s*"([^"]+)"/);
      if (mMatch) model = mMatch[1];
    }

    if (!totalTokens && (promptTokens || outputTokens || thoughtsTokens)) {
      totalTokens = promptTokens + outputTokens + thoughtsTokens;
    }
    if (!totalTokens && !finishReason && !model) return null;
    return {
      promptTokens,
      outputTokens,
      thoughtsTokens,
      totalTokens,
      finishReason,
      model,
      ts: Date.now(),
    };
  }

  function parseDomTokenCounter(rawText) {
    const s = String(rawText || '').replace(/,/g, '').replace(/\u00a0/g, ' ').trim();
    if (!s) return null;
    // Matches shapes like "12,450 / 1,048,576 tokens", "12450 / 1000000", "45.2k / 1M"
    const parseUnit = (numStr, unit) => {
      const n = parseFloat(numStr);
      if (!Number.isFinite(n)) return 0;
      const u = String(unit || '').toLowerCase();
      if (u === 'm') return Math.round(n * 1000000);
      if (u === 'k') return Math.round(n * 1000);
      return Math.round(n);
    };
    const m = s.match(/(\d+(?:\.\d+)?)\s*([kKmM])?\s*\/\s*(\d+(?:\.\d+)?)\s*([kKmM])?/);
    if (!m) return null;
    const used = parseUnit(m[1], m[2]);
    const limit = parseUnit(m[3], m[4]) || DEFAULT_CONTEXT_WINDOW;
    if (limit <= 0) return null;
    return {
      totalTokens: used,
      contextWindow: limit,
      ratio: Math.min(1, used / limit),
    };
  }

  function evaluateContextHealth(totalTokens, contextWindow, opts) {
    const limit = Number(contextWindow || DEFAULT_CONTEXT_WINDOW) || DEFAULT_CONTEXT_WINDOW;
    const used = Math.max(0, Number(totalTokens || 0) || 0);
    const pct = Math.min(100, Math.round((used / limit) * 1000) / 10);
    const warnPct = Math.max(20, Math.min(95, Number(opts && opts.warnPct) || 60));
    const criticalPct = Math.max(warnPct + 5, Math.min(99, Number(opts && opts.criticalPct) || 80));
    let level = 'ok';
    let recommendation = '';
    if (pct >= criticalPct) {
      level = 'critical';
      recommendation = `Context >=${criticalPct}% full — branch to a clean handoff tab now to preserve reasoning quality.`;
    } else if (pct >= warnPct) {
      level = 'warn';
      recommendation = `Context >=${warnPct}% full — consider compacting older tool results or branching soon.`;
    }
    return { used, limit, pct, warnPct, criticalPct, level, recommendation };
  }

  // ---- 3. Context Compaction & Handoff Branching ----

  function buildHandoffPrompt(opts) {
    const o = opts || {};
    const projects = Array.isArray(o.projects) ? o.projects : [];
    const recentLog = Array.isArray(o.activityLog) ? o.activityLog : [];
    const lastModelSummary = String(o.lastModelText || '').trim();
    const userGoal = String(o.goal || '').trim();
    const tokenInfo = o.telemetry && o.telemetry.totalTokens
      ? `${o.telemetry.totalTokens.toLocaleString('en-US')} tokens`
      : '';

    const lines = [
      '# Rebound Handoff (Clean Context Branch)',
      '',
      'Continuing work from a previous Google AI Studio tab to keep the context window fast and sharp.',
    ];
    if (tokenInfo) {
      lines.push(`- Previous context size: ${tokenInfo}`);
    }
    if (projects.length) {
      lines.push(`- Active projects: ${projects.map(p => `${p.name}${p.folder ? ` (${p.folder})` : ''}`).join(', ')}`);
    }
    if (userGoal) {
      lines.push('', '## Goal', userGoal);
    }
    if (recentLog.length) {
      lines.push('', '## Recent tool calls');
      for (const item of recentLog.slice(0, 12)) {
        lines.push(`- ${item.ok ? 'OK' : 'ERR'} ${item.label}${item.detail ? ` — ${item.detail}` : ''}`);
      }
    }
    if (lastModelSummary) {
      const trimmed = lastModelSummary.length > 2600
        ? lastModelSummary.slice(0, 1200) + '\n...\n' + lastModelSummary.slice(-1200)
        : lastModelSummary;
      lines.push('', '## Latest state from previous tab', trimmed);
    }
    lines.push(
      '',
      '## Next step',
      'Inspect `git_status` / `plan_manage(action="get")` if needed, then continue seamlessly from where the previous tab stopped without redoing completed steps.'
    );
    return lines.join('\n');
  }

  function compactOldToolResultsText(rawText) {
    const s = String(rawText || '');
    if (!s.includes('<rebound_results')) return s;
    const summaryParts = [];
    const re = /<result\s+([^>]*)>([\s\S]*?)<\/result>/gi;
    let m;
    while ((m = re.exec(s)) !== null) {
      const attrs = m[1] || '';
      const body = (m[2] || '').trim();
      const toolM = attrs.match(/tool="([^"]+)"/i);
      const statusM = attrs.match(/status="([^"]+)"/i);
      const tool = toolM ? toolM[1] : 'tool';
      const status = statusM ? statusM[1] : 'ok';
      const firstLine = (body.split(/\r?\n/).find(l => l.trim()) || '').slice(0, 100);
      summaryParts.push(`- ${tool} [${status}] (${body.length} chars): ${firstLine}`);
    }
    if (!summaryParts.length) return s;
    return `<rebound_results compacted="true">\n${summaryParts.join('\n')}\n</rebound_results>`;
  }

  // ---- 4. Native Function Calling DOM Extractor & Parser ----

  function parseNativeFunctionCallBlock(rawText, explicitName) {
    const text = String(rawText || '').trim();
    const nameHint = String(explicitName || '').trim();
    if (!text && !nameHint) return null;

    // Shape A: explicit function name + JSON arguments
    if (nameHint) {
      let args = {};
      if (text) {
        const jsonMatch = text.match(/\{[\s\S]*\}/);
        if (jsonMatch) {
          try {
            const parsed = JSON.parse(jsonMatch[0]);
            if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
              args = parsed;
            } else {
              return {
                valid: false,
                native: true,
                tool: nameHint,
                project: '',
                arguments: {},
                error: `Invalid JSON object arguments for native function call "${nameHint}"`,
              };
            }
          } catch (err) {
            return {
              valid: false,
              native: true,
              tool: nameHint,
              project: '',
              arguments: {},
              error: `Malformed JSON arguments for native function call "${nameHint}": ${err && err.message ? err.message : String(err)}`,
            };
          }
        } else if (/[{[\]}":]/.test(text)) {
          return {
            valid: false,
            native: true,
            tool: nameHint,
            project: '',
            arguments: {},
            error: `Malformed or truncated arguments for native function call "${nameHint}"`,
          };
        }
      }
      const project = typeof args.project === 'string' ? args.project.trim() : '';
      if (Object.prototype.hasOwnProperty.call(args, 'project')) delete args.project;
      return {
        valid: true,
        native: true,
        tool: nameHint,
        project,
        arguments: args,
      };
    }

    // Shape B: "tool_name({ ... })" or JSON { "name": "...", "args": {...} }
    const callRe = /^([a-zA-Z0-9_.-]+)\s*\(\s*(\{[\s\S]*\})\s*\)$/;
    const cm = text.match(callRe);
    if (cm) {
      try {
        const args = JSON.parse(cm[2]);
        const project = typeof args.project === 'string' ? args.project.trim() : '';
        if (Object.prototype.hasOwnProperty.call(args, 'project')) delete args.project;
        return { valid: true, native: true, tool: cm[1], project, arguments: args };
      } catch (err) {
        return {
          valid: false,
          native: true,
          tool: cm[1],
          project: '',
          arguments: {},
          error: `Malformed JSON arguments for native function call "${cm[1]}": ${err && err.message ? err.message : String(err)}`,
        };
      }
    }

    try {
      const obj = JSON.parse(text);
      if (obj && typeof obj === 'object' && (obj.name || obj.tool)) {
        const args = (obj.args && typeof obj.args === 'object')
          ? Object.assign({}, obj.args)
          : (obj.arguments && typeof obj.arguments === 'object')
            ? Object.assign({}, obj.arguments)
            : {};
        const project = String(obj.project || args.project || '').trim();
        if (Object.prototype.hasOwnProperty.call(args, 'project')) delete args.project;
        return {
          valid: true,
          native: true,
          tool: String(obj.name || obj.tool).trim(),
          project,
          arguments: args,
        };
      }
    } catch {
      // not JSON
    }
    return null;
  }

  // ---- 5. Build / Apps Mode Code Extractor & Live Realtime Detector ----

  function sanitizeRelativeExportPath(raw) {
    const p = String(raw || '')
      .trim()
      .replace(/\\/g, '/')
      .replace(/^\/+/, '')
      .replace(/^\.\//, '');
    if (!p || p.includes('..') || /^[a-zA-Z]:/.test(p) || /^\.git(\/|$)/i.test(p)) {
      return '';
    }
    return p;
  }

  /**
   * Extracts file entries from AI Studio Build / Apps mode markdown or code blocks
   * (e.g. ```tsx // file: src/App.tsx or explicit { path, content } items).
   */
  function extractBuildExportFiles(rawTextOrItems) {
    const files = [];
    const seen = new Set();

    const pushFile = (rawPath, content) => {
      const cleanPath = sanitizeRelativeExportPath(rawPath);
      if (!cleanPath || seen.has(cleanPath)) return;
      if (typeof content !== 'string' || !content.trim()) return;
      seen.add(cleanPath);
      files.push({ path: cleanPath, content });
    };

    if (Array.isArray(rawTextOrItems)) {
      for (const it of rawTextOrItems) {
        if (it && it.path && typeof it.content === 'string') {
          pushFile(it.path, it.content);
        }
      }
      return files;
    }

    const text = String(rawTextOrItems || '');
    const fenceRe = /(?:^|\n)(?:###?\s+`?([^\n`]+?)`?\s*\n)?```[a-zA-Z0-9_+-]*[^\n]*\n([\s\S]*?)```/g;
    let m;
    while ((m = fenceRe.exec(text)) !== null) {
      let pathHint = (m[1] || '').trim();
      let body = m[2] || '';
      if (!pathHint) {
        const firstLine = body.split(/\r?\n/)[0] || '';
        const commentM = firstLine.match(/^(?:\/\/|#|\/\*|<!--)\s*(?:file|path)?\s*:?\s*([a-zA-Z0-9_./-]+\.[a-zA-Z0-9]+)\s*(?:\*\/|-->)?\s*$/i);
        if (commentM) {
          pathHint = commentM[1];
          body = body.slice(firstLine.length).replace(/^\r?\n/, '');
        }
      }
      if (pathHint && /\.[a-zA-Z0-9]{1,8}$/.test(pathHint)) {
        pushFile(pathHint, body);
      }
    }
    return files;
  }

  function detectAiStudioSurface(urlStr) {
    const u = String(urlStr || '').toLowerCase();
    if (u.includes('/live')) return 'live';
    if (u.includes('/apps') || u.includes('/build')) return 'build';
    if (u.includes('compare=true') || u.includes('/compare')) return 'compare';
    return 'chat';
  }

  /**
   * Parses explicit spoken/transcribed Live commands like "Rebound: run tests" or "<rebound_call>..."
   */
  function parseLiveVoiceTrigger(transcriptText) {
    const raw = String(transcriptText || '').trim();
    if (!raw) return null;
    const m = raw.match(/(?:^|\n)\s*rebound\s*[:,-]\s*(.+)$/i);
    if (!m) return null;
    const cmd = m[1].trim();
    if (!cmd) return null;
    return { command: cmd, raw };
  }

  // ---- 6. Multi-Tab Swarm Plan Builder ----

  function buildSwarmWorkerPrompt(worker, globalGoal) {
    const w = worker || {};
    const role = String(w.role || 'Worker').trim();
    const task = String(w.task || '').trim();
    const project = String(w.project || '').trim();
    const lines = [
      `# Rebound Swarm Worker — ${role}`,
      '',
    ];
    if (project) lines.push(`- Target project: **${project}**`);
    if (w.branch) lines.push(`- Isolated worktree branch: \`${w.branch}\``);
    if (globalGoal) lines.push('', '## Overall objective', globalGoal);
    if (task) lines.push('', '## Your assigned task', task);
    lines.push(
      '',
      '## Swarm discipline',
      '1. Work strictly within your assigned scope and avoid editing files outside your task.',
      '2. Run relevant checks/tests for your changes before finishing.',
      '3. End your final message with a concise summary of changed files and verification results.'
    );
    return lines.join('\n');
  }

  function buildCompareReviewPrompt(workers, globalGoal) {
    const list = Array.isArray(workers) ? workers : [];
    const lines = [
      '# Rebound Swarm Reviewer / Compare',
      '',
      globalGoal ? `Overall objective: ${globalGoal}` : 'Review and compare the parallel worker outputs below.',
      '',
      '## Workers to review',
    ];
    for (const w of list) {
      lines.push(`- **${w.role || w.id}** (${w.project || 'project'}${w.branch ? `, branch \`${w.branch}\`` : ''}) — status: ${w.status || 'active'}`);
      if (w.task) lines.push(`  Task: ${w.task}`);
    }
    lines.push(
      '',
      '## Review instructions',
      'Use `git_status` and `git_diff` to inspect every worker change, flag bugs or edge cases, compare trade-offs, and produce a clear merge verdict.'
    );
    return lines.join('\n');
  }

  // ---- 7. Browser DOM Automation Helpers (Human-like CDP + Virtual Cursor, Run Settings, Native FC, Telemetry) ----

  let humanActor = null; // optional async ({ type, ... }) => resp (injected by content.js over CDP)
  let showVirtualCursorPref = true;

  function setHumanActor(fn, opts) {
    humanActor = typeof fn === 'function' ? fn : null;
    if (opts && typeof opts.showVirtualCursor === 'boolean') {
      showVirtualCursorPref = opts.showVirtualCursor;
    }
  }

  function setVirtualCursorEnabled(enabled) {
    showVirtualCursorPref = Boolean(enabled);
  }

  function computeElementPoint(el) {
    if (!el || typeof el.getBoundingClientRect !== 'function') return null;
    const rect = el.getBoundingClientRect();
    if (!rect || rect.width <= 0 || rect.height <= 0) return null;
    const x = Math.round((rect.left + rect.width / 2) * 10) / 10;
    const y = Math.round((rect.top + rect.height / 2) * 10) / 10;
    let screenX = null;
    let screenY = null;
    if (typeof window !== 'undefined' && typeof window.screenX === 'number' && typeof window.screenY === 'number') {
      const chromeX = Math.max(0, Math.round(((window.outerWidth || window.innerWidth || 0) - (window.innerWidth || 0)) / 2));
      const chromeY = Math.max(0, Math.round((window.outerHeight || window.innerHeight || 0) - (window.innerHeight || 0)));
      screenX = Math.round(window.screenX + chromeX + x);
      screenY = Math.round(window.screenY + chromeY + y);
    }
    return { x, y, screenX, screenY, width: rect.width, height: rect.height };
  }

  async function humanClick(el, opts) {
    if (!el) return false;
    try {
      if (typeof el.scrollIntoView === 'function') {
        el.scrollIntoView({ block: 'center', inline: 'nearest' });
      }
    } catch { /* ignore */ }
    const pt = computeElementPoint(el);
    const useCdp = Boolean(humanActor && pt && !(opts && opts.domOnly));
    if (useCdp) {
      try {
        const resp = await humanActor({
          type: 'CDP_CLICK_POINT',
          x: pt.x,
          y: pt.y,
          button: (opts && opts.button) || 'left',
          clickCount: (opts && opts.clickCount) || 1,
          showCursor: showVirtualCursorPref && !(opts && opts.silentCursor),
          screenX: pt.screenX,
          screenY: pt.screenY,
        });
        if (resp && resp.ok) return true;
      } catch {
        // fallback to native DOM click
      }
    }
    if (typeof el.click === 'function') {
      el.click();
      return true;
    }
    return false;
  }

  async function humanPressKey(key, mods) {
    const k = String(key || 'Escape');
    const m = mods || {};
    if (humanActor) {
      try {
        const resp = await humanActor({
          type: 'CDP_PRESS_KEY',
          key: k,
          code: m.code || k,
          ctrlKey: Boolean(m.ctrlKey),
          altKey: Boolean(m.altKey),
          metaKey: Boolean(m.metaKey),
          shiftKey: Boolean(m.shiftKey),
        });
        if (resp && resp.ok) return true;
      } catch { /* fallback */ }
    }
    if (typeof document !== 'undefined' && typeof KeyboardEvent === 'function') {
      document.dispatchEvent(new KeyboardEvent('keydown', {
        key: k,
        code: m.code || k,
        ctrlKey: Boolean(m.ctrlKey),
        altKey: Boolean(m.altKey),
        metaKey: Boolean(m.metaKey),
        shiftKey: Boolean(m.shiftKey),
        bubbles: true,
      }));
      return true;
    }
    return false;
  }

  async function humanScroll(el, deltaY, deltaX) {
    const dy = Number(deltaY || 360);
    const dx = Number(deltaX || 0);
    const pt = el ? computeElementPoint(el) : null;
    if (humanActor) {
      const vx = pt ? pt.x : (typeof window !== 'undefined' ? Math.round((window.innerWidth || 800) / 2) : 400);
      const vy = pt ? pt.y : (typeof window !== 'undefined' ? Math.round((window.innerHeight || 600) / 2) : 300);
      try {
        const resp = await humanActor({
          type: 'CDP_SCROLL_POINT',
          x: vx,
          y: vy,
          deltaX: dx,
          deltaY: dy,
          showCursor: showVirtualCursorPref,
          screenX: pt ? pt.screenX : null,
          screenY: pt ? pt.screenY : null,
        });
        if (resp && resp.ok) return true;
      } catch { /* fallback */ }
    }
    if (el && typeof el.scrollBy === 'function') {
      el.scrollBy({ top: dy, left: dx, behavior: 'auto' });
      return true;
    }
    if (typeof window !== 'undefined' && typeof window.scrollBy === 'function') {
      window.scrollBy(dx, dy);
      return true;
    }
    return false;
  }

  function isVisible(el) {
    if (!el || !el.isConnected) return false;
    if (typeof el.getClientRects === 'function' && el.getClientRects().length === 0) return false;
    const rect = typeof el.getBoundingClientRect === 'function' ? el.getBoundingClientRect() : { width: 1, height: 1 };
    if (rect.width === 0 && rect.height === 0) return false;
    if (typeof getComputedStyle === 'function') {
      const style = getComputedStyle(el);
      return style.display !== 'none' && style.visibility !== 'hidden' && style.opacity !== '0';
    }
    return true;
  }

  function findRunSettingsToggle(doc, regex) {
    const root = doc || document;
    const toggles = [...root.querySelectorAll('mat-slide-toggle, [role="switch"], input[type="checkbox"]')].filter(isVisible);
    for (const el of toggles) {
      if (el.closest('#rebound-aistudio-host')) continue;
      const container = el.closest('.settings-item, .tool-row, .setting-row, mat-expansion-panel, div') || el.parentElement;
      const labelTxt = `${el.getAttribute('aria-label') || ''} ${el.textContent || ''} ${(container && container.textContent) || ''}`;
      if (regex.test(labelTxt)) {
        const input = el.tagName === 'INPUT' ? el : el.querySelector('button[role="switch"], input[type="checkbox"]');
        const checked = input
          ? (input.getAttribute('aria-checked') === 'true' || Boolean(input.checked))
          : el.getAttribute('aria-checked') === 'true';
        return { el: input || el, checked };
      }
    }
    return null;
  }

  function setToggleState(doc, regex, desired) {
    const found = findRunSettingsToggle(doc, regex);
    if (!found) return { found: false, changed: false };
    if (found.checked !== Boolean(desired)) {
      found.el.click();
      return { found: true, changed: true, value: Boolean(desired) };
    }
    return { found: true, changed: false, value: Boolean(desired) };
  }

  async function setToggleStateHuman(doc, regex, desired) {
    const found = findRunSettingsToggle(doc, regex);
    if (!found) return { found: false, changed: false };
    if (found.checked !== Boolean(desired)) {
      await humanClick(found.el);
      await new Promise(r => setTimeout(r, 90));
      const after = findRunSettingsToggle(doc, regex);
      if (after && after.checked !== Boolean(desired)) {
        after.el.click();
      }
      return { found: true, changed: true, value: Boolean(desired) };
    }
    return { found: true, changed: false, value: Boolean(desired) };
  }

  async function ensureToolsSectionOpen(doc) {
    const root = doc || document;
    if (findRunSettingsToggle(root, /grounding with google search|google search|function calling|code execution/i)) {
      return true;
    }
    const scope = findRunSettingsPanel(root) || root;
    const trigger = [...scope.querySelectorAll('button, mat-expansion-panel-header, [role="button"], summary')]
      .filter(el => !el.closest('#rebound-aistudio-host') && isVisible(el))
      .find(el => {
        const txt = `${el.getAttribute('aria-label') || ''} ${el.textContent || ''}`.trim();
        if (!/^\s*(tools|outils)\b|\b(tools|outils)\s*$/i.test(txt)) return false;
        return el.getAttribute('aria-expanded') !== 'true';
      });
    if (trigger) {
      await humanClick(trigger);
      await new Promise(r => setTimeout(r, 220));
    }
    return Boolean(findRunSettingsToggle(root, /grounding with google search|google search|function calling|code execution/i));
  }

  function setNativeInputElValue(el, strVal) {
    if (!el) return false;
    const proto = typeof window !== 'undefined' && window.HTMLInputElement && window.HTMLInputElement.prototype;
    const desc = proto && Object.getOwnPropertyDescriptor(proto, 'value');
    if (desc && desc.set) desc.set.call(el, String(strVal));
    else el.value = String(strVal);
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
    el.dispatchEvent(new Event('blur', { bubbles: true }));
    return true;
  }

  function findRunSettingsPanel(doc) {
    const root = doc || document;
    const sels = [
      'ms-run-settings',
      'ms-right-side-panel',
      '[class*="run-settings"]',
      '[data-test-id*="run-settings" i]',
      'aside',
    ];
    for (const sel of sels) {
      for (const el of root.querySelectorAll(sel)) {
        if (!el.closest('#rebound-aistudio-host') && isVisible(el)) return el;
      }
    }
    return null;
  }

  async function ensureRunSettingsPanelOpen(doc) {
    const root = doc || document;
    const hasControls = () => {
      const panel = findRunSettingsPanel(root);
      if (panel && panel.querySelector('input, mat-slide-toggle, mat-select, select, [role="switch"]')) {
        return true;
      }
      return Boolean(findRunSettingsToggle(root, /thinking|function calling|google search/i));
    };
    if (hasControls()) return true;
    const btn = [...root.querySelectorAll('button:not([disabled])')].filter(isVisible).find(b => {
      if (b.closest('#rebound-aistudio-host, ms-chat-turn, .chat-turn-container')) return false;
      const meta = `${b.getAttribute('aria-label') || ''} ${b.getAttribute('mattooltip') || ''} ${b.textContent || ''}`;
      return /run settings|param\u00e8tres d['\u2019]ex\u00e9cution|toggle run settings|show run settings/i.test(meta);
    });
    if (btn) {
      await humanClick(btn);
      await new Promise(r => setTimeout(r, 260));
    }
    return hasControls();
  }

  function findOutputLengthInput(doc) {
    const root = doc || document;
    const scope = findRunSettingsPanel(root) || root;
    const inputs = [...scope.querySelectorAll('input[type="number"], input[type="range"], input[inputmode="numeric"], mat-slider input')].filter(el => {
      if (el.closest('#rebound-aistudio-host') || !isVisible(el)) return false;
      return true;
    });
    const re = /output\s*length|max\s*output|output\s*tokens?|token\s*limit|longueur\s*de\s*sortie|jetons\s*de\s*sortie/i;
    for (const el of inputs) {
      const container = el.closest('.settings-item, .setting-row, .slider-container, mat-form-field, ms-slider, div') || el.parentElement;
      const ctx = `${el.getAttribute('aria-label') || ''} ${el.getAttribute('name') || ''} ${el.getAttribute('data-test-id') || ''} ${(container && container.textContent) || ''}`;
      if (re.test(ctx) && !/thinking|budget|temperature|top[\s-]?p|top[\s-]?k/i.test(el.getAttribute('aria-label') || '')) {
        return el;
      }
    }
    return null;
  }

  async function ensureAdvancedSettingsOpen(doc) {
    const root = doc || document;
    if (findOutputLengthInput(root)) return true;
    const scope = findRunSettingsPanel(root) || root;
    const trigger = [...scope.querySelectorAll('button, mat-expansion-panel-header, [role="button"], summary')]
      .filter(el => !el.closest('#rebound-aistudio-host') && isVisible(el))
      .find(el => {
        const txt = `${el.getAttribute('aria-label') || ''} ${el.textContent || ''}`.trim();
        if (!/advanced\s*settings|param\u00e8tres\s*avanc\u00e9s/i.test(txt)) return false;
        const expanded = el.getAttribute('aria-expanded');
        return expanded !== 'true';
      });
    if (trigger) {
      await humanClick(trigger);
      await new Promise(r => setTimeout(r, 240));
    }
    return Boolean(findOutputLengthInput(root));
  }

  function findTopPInputs(doc) {
    const root = doc || document;
    const scope = findRunSettingsPanel(root) || root;
    return [...scope.querySelectorAll('input[type="number"], input[type="range"], mat-slider input')]
      .filter(el => {
        if (el.closest('#rebound-aistudio-host') || !isVisible(el)) return false;
        const container = el.closest('.settings-item, .setting-row, .slider-container, ms-slider, div') || el.parentElement;
        const ctx = `${el.getAttribute('aria-label') || ''} ${el.getAttribute('name') || ''} ${(container && container.textContent) || ''}`;
        return /\btop[\s-]?p\b/i.test(ctx) && !/temperature|thinking|budget|output/i.test(el.getAttribute('aria-label') || '');
      });
  }

  async function setTopPDom(doc, desiredTopP) {
    const root = doc || document;
    await ensureRunSettingsPanelOpen(root);
    await ensureAdvancedSettingsOpen(root);
    const hits = findTopPInputs(root);
    if (!hits.length) return { found: false, value: null };
    const preferred = hits.find(el => el.type === 'number') || hits[0];
    const clamped = clampSettingValue(desiredTopP, Number(preferred.min || 0), Number(preferred.max || 1), 1);
    const val = Math.round(clamped.value * 100) / 100;
    for (const el of hits) {
      setNativeInputElValue(el, String(val));
    }
    return { found: true, value: val };
  }

  async function setMediaResolutionDom(doc, desiredRes) {
    const root = doc || document;
    const target = String(desiredRes || '').trim().toLowerCase();
    if (!['low', 'medium', 'high'].includes(target)) return { found: false, value: '' };
    await ensureRunSettingsPanelOpen(root);
    await ensureAdvancedSettingsOpen(root);
    const scope = findRunSettingsPanel(root) || root;
    const sel = [...scope.querySelectorAll('mat-select, select')].find(el => {
      if (el.closest('#rebound-aistudio-host') || !isVisible(el)) return false;
      const ctx = `${el.getAttribute('aria-label') || ''} ${(el.closest('.settings-item, .setting-row, div')?.textContent || '')}`;
      return /media\s*resolution|r\u00e9solution\s*m\u00e9dia/i.test(ctx);
    });
    if (!sel) return { found: false, value: '' };
    if (sel.tagName === 'SELECT') {
      const opt = [...sel.options].find(o => o.value.toLowerCase().includes(target) || (o.textContent || '').toLowerCase().includes(target));
      if (!opt) return { found: true, value: '' };
      sel.value = opt.value;
      sel.dispatchEvent(new Event('change', { bubbles: true }));
      return { found: true, value: target };
    }
    await humanClick(sel);
    await new Promise(r => setTimeout(r, 180));
    const opts = [...root.querySelectorAll('.cdk-overlay-pane mat-option, .cdk-overlay-pane [role="option"]')].filter(isVisible);
    const hit = opts.find(o => (o.textContent || '').trim().toLowerCase().includes(target));
    if (hit) {
      await humanClick(hit);
      await new Promise(r => setTimeout(r, 120));
      return { found: true, value: target };
    }
    await humanPressKey('Escape');
    return { found: true, value: '' };
  }

  async function addStopSequencesDom(doc, sequences) {
    const root = doc || document;
    const list = Array.isArray(sequences) ? sequences.map(s => String(s || '').trim()).filter(Boolean).slice(0, 5) : [];
    if (!list.length) return { found: false, added: [] };
    await ensureRunSettingsPanelOpen(root);
    await ensureAdvancedSettingsOpen(root);
    const scope = findRunSettingsPanel(root) || root;
    const inp = [...scope.querySelectorAll('input[type="text"], input:not([type])')].find(el => {
      if (el.closest('#rebound-aistudio-host') || !isVisible(el)) return false;
      const ctx = `${el.getAttribute('aria-label') || ''} ${el.getAttribute('placeholder') || ''} ${(el.closest('.settings-item, .setting-row, div')?.textContent || '')}`;
      return /stop\s*sequence|s\u00e9quence\s*d['\u2019]arr\u00eat|add\s*stop/i.test(ctx);
    });
    if (!inp) return { found: false, added: [] };
    const added = [];
    for (const seq of list) {
      setNativeInputElValue(inp, seq);
      if (typeof KeyboardEvent === 'function') {
        inp.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', code: 'Enter', bubbles: true }));
      }
      await new Promise(r => setTimeout(r, 80));
      added.push(seq);
    }
    return { found: true, added };
  }

  async function setOutputLengthDom(doc, desiredTokens) {
    const root = doc || document;
    await ensureRunSettingsPanelOpen(root);
    await ensureAdvancedSettingsOpen(root);
    const inp = findOutputLengthInput(root);
    if (!inp) {
      return { ok: false, found: false, value: 0, max: 0, clamped: false };
    }
    const min = Number(inp.min || 1) || 1;
    const rawMax = Number(inp.max || inp.getAttribute('aria-valuemax') || 0);
    const clamped = clampSettingValue(desiredTokens, min, rawMax, 65536);
    setNativeInputElValue(inp, String(Math.round(clamped.value)));
    return { ok: true, found: true, value: Math.round(clamped.value), max: clamped.max, clamped: clamped.clamped };
  }

  function setTemperatureDom(doc, desiredTemp) {
    const root = doc || document;
    const scope = findRunSettingsPanel(root) || root;
    const candidates = [...scope.querySelectorAll('input[type="number"], input[type="range"], mat-slider input')]
      .filter(el => !el.closest('#rebound-aistudio-host') && isVisible(el));
    const hits = candidates.filter(el => {
      const container = el.closest('.settings-item, .setting-row, .slider-container, ms-slider, div') || el.parentElement;
      const ctx = `${el.getAttribute('aria-label') || ''} ${el.getAttribute('name') || ''} ${(container && container.textContent) || ''}`;
      return /temperature|temp\u00e9rature/i.test(ctx) && !/thinking|budget|output/i.test(el.getAttribute('aria-label') || '');
    });
    if (!hits.length) return { found: false, value: null };
    const preferred = hits.find(el => el.type === 'number') || hits[0];
    const clamped = clampSettingValue(desiredTemp, Number(preferred.min || 0), Number(preferred.max || 2), 2);
    const val = Math.round(clamped.value * 100) / 100;
    for (const el of hits) {
      setNativeInputElValue(el, String(val));
    }
    return { found: true, value: val };
  }

  function findModelSelectorTrigger(doc) {
    const root = doc || document;
    const scope = findRunSettingsPanel(root) || root;
    return [...scope.querySelectorAll(
      'ms-model-selector button, ms-model-selector, [data-test-id*="model-selector" i], button[aria-label*="model" i], mat-select[aria-label*="model" i]'
    )].find(el => !el.closest('#rebound-aistudio-host') && isVisible(el)) || null;
  }

  async function listAvailableModelsDom(doc) {
    const root = doc || document;
    await ensureRunSettingsPanelOpen(root);
    const trigger = findModelSelectorTrigger(root);
    if (!trigger) return { ok: false, activeModel: '', models: [] };
    const activeModel = `${trigger.textContent || trigger.getAttribute('aria-label') || ''}`.replace(/\s+/g, ' ').trim().slice(0, 80);
    await humanClick(trigger);
    await new Promise(r => setTimeout(r, 260));
    const opts = [...root.querySelectorAll(
      '.cdk-overlay-pane mat-option, .cdk-overlay-pane [role="option"], .cdk-overlay-pane button, mat-dialog-container [role="option"], mat-dialog-container button'
    )].filter(el => !el.closest('#rebound-aistudio-host') && isVisible(el));
    const seen = new Set();
    const models = [];
    for (const o of opts) {
      const txt = (o.textContent || '').replace(/\s+/g, ' ').trim();
      if (!txt || txt.length < 3 || txt.length > 140) continue;
      if (/^(close|cancel|learn more|pricing|compare|all|featured|new|experimental|free|paid)$/i.test(txt)) continue;
      if (!/(gemini|gemma|learnlm|flash|pro|nano|ultra)/i.test(txt)) continue;
      const key = txt.toLowerCase();
      if (seen.has(key)) continue;
      seen.add(key);
      models.push(txt.slice(0, 90));
    }
    await humanPressKey('Escape');
    await new Promise(r => setTimeout(r, 120));
    return { ok: true, activeModel, models };
  }

  async function selectModelDom(doc, modelHints) {
    const root = doc || document;
    const hints = Array.isArray(modelHints) ? modelHints.map(h => String(h || '').trim().toLowerCase()).filter(Boolean) : [];
    if (!hints.length) return { found: false, changed: false, model: '' };

    const trigger = findModelSelectorTrigger(root);
    if (!trigger) return { found: false, changed: false, model: '' };

    const curText = `${trigger.getAttribute('aria-label') || ''} ${trigger.textContent || ''}`.replace(/\s+/g, ' ').trim();
    const curLow = curText.toLowerCase();
    // Only short-circuit when the CURRENT model matches the FIRST (most specific) requested hint
    if (hints[0] && curLow.includes(hints[0])) {
      return { found: true, changed: false, model: curText.slice(0, 80) };
    }

    await humanClick(trigger);
    await new Promise(r => setTimeout(r, 260));
    const opts = [...root.querySelectorAll(
      '.cdk-overlay-pane mat-option, .cdk-overlay-pane [role="option"], .cdk-overlay-pane button, mat-dialog-container [role="option"], mat-dialog-container button'
    )].filter(el => !el.closest('#rebound-aistudio-host') && isVisible(el));

    let chosen = null;
    for (const hint of hints) {
      chosen = opts.find(o => {
        const txt = (o.textContent || '').replace(/\s+/g, ' ').trim().toLowerCase();
        if (!txt || txt.length > 160) return false;
        if (/paid|billing|deprecated|imagen|veo|lyria|tts|embedding|live/i.test(txt) && !hint.includes('imagen') && !hint.includes('veo') && !hint.includes('live')) return false;
        return txt.includes(hint);
      });
      if (chosen) break;
    }

    if (chosen) {
      const label = (chosen.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 80);
      await humanClick(chosen);
      await new Promise(r => setTimeout(r, 180));
      return { found: true, changed: true, model: label };
    }
    await humanPressKey('Escape');
    return { found: true, changed: false, model: curText.slice(0, 80) };
  }

  /**
   * Isolated Thinking-only DOM updater used by Dynamic Thinking so tool toggles (Search/URL/Code Exec)
   * are NEVER overwritten mid-session.
   */
  async function applyThinkingDom(doc, level, budget) {
    const root = doc || document;
    const applied = [];
    const targetLvl = String(level || 'medium').toLowerCase();

    const toggleRes = setToggleState(root, /\bthinking\b/i, targetLvl !== 'off');
    if (toggleRes.found) {
      applied.push(`Thinking: ${targetLvl !== 'off' ? 'ON' : 'OFF'}`);
    }

    const slider = [...root.querySelectorAll('input[type="range"], input[type="number"], mat-slider input')].find(el => {
      if (el.closest('#rebound-aistudio-host') || !isVisible(el)) return false;
      const ctx = `${el.getAttribute('aria-label') || ''} ${(el.closest('.settings-item, .setting-row, div')?.textContent || '')}`;
      return /thinking.*budget|budget.*thinking|\bthinking\b/i.test(ctx) && !/output\s*length|temperature/i.test(ctx);
    });
    if (slider && typeof budget === 'number' && targetLvl !== 'off') {
      const clamped = clampSettingValue(budget, Number(slider.min || 0), Number(slider.max || 32768), 32768);
      setNativeInputElValue(slider, String(Math.round(clamped.value)));
      applied.push(`Thinking budget: ${Math.round(clamped.value)}`);
    }

    const thinkSel = [...root.querySelectorAll('mat-select, select')].find(el => {
      if (el.closest('#rebound-aistudio-host') || !isVisible(el)) return false;
      const ctx = `${el.getAttribute('aria-label') || ''} ${(el.closest('.settings-item, .setting-row, div')?.textContent || '')}`;
      return /thinking\s*level/i.test(ctx);
    });
    if (thinkSel && targetLvl !== 'off') {
      if (thinkSel.tagName === 'SELECT') {
        const opt = [...thinkSel.options].find(o => o.value.toLowerCase().includes(targetLvl) || o.textContent.toLowerCase().includes(targetLvl));
        if (opt) {
          thinkSel.value = opt.value;
          thinkSel.dispatchEvent(new Event('change', { bubbles: true }));
          applied.push(`Thinking level: ${targetLvl}`);
        }
      } else {
        thinkSel.click();
        await new Promise(r => setTimeout(r, 180));
        const matOpts = [...root.querySelectorAll('.cdk-overlay-pane mat-option, .cdk-overlay-pane [role="option"]')].filter(isVisible);
        const hit = matOpts.find(o => (o.textContent || '').trim().toLowerCase().includes(targetLvl));
        if (hit) {
          hit.click();
          await new Promise(r => setTimeout(r, 120));
          applied.push(`Thinking level: ${targetLvl}`);
        } else if (typeof KeyboardEvent === 'function') {
          root.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', code: 'Escape', bubbles: true }));
        }
      }
    }

    return { ok: applied.length > 0, level: targetLvl, applied };
  }

  function readToggleState(doc, regex) {
    const found = findRunSettingsToggle(doc, regex);
    if (!found) return null;
    return Boolean(found.checked);
  }

  function readRunSettingsStateDom(doc, extra) {
    const root = doc || document;
    const ext = extra || {};
    const trigger = findModelSelectorTrigger(root) || root.querySelector(
      'ms-model-selector button, ms-model-selector, [data-test-id*="model-selector" i], button[aria-label*="model" i], mat-select[aria-label*="model" i]'
    );
    const domModel = trigger ? (trigger.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 80) : '';
    const model = domModel || String(ext.model || '').replace(/^models\//, '');

    const outEl = findOutputLengthInput(root);
    const outputLength = outEl && Number.isFinite(Number(outEl.value)) && Number(outEl.value) > 0
      ? Number(outEl.value)
      : (Number(ext.lastOutputLength || 0) || 0);
    const outputMax = outEl && Number.isFinite(Number(outEl.max || outEl.getAttribute('aria-valuemax')))
      ? Number(outEl.max || outEl.getAttribute('aria-valuemax'))
      : 0;

    const tempEl = [...root.querySelectorAll('input[type="range"], input[type="number"], mat-slider input')]
      .filter(isVisible)
      .find(el => {
        const ctx = `${el.getAttribute('aria-label') || ''} ${el.closest('.settings-item, .setting-row, div')?.textContent || ''}`;
        return /temperature|temp\u00e9rature/i.test(ctx) && !/thinking|budget|output/i.test(el.getAttribute('aria-label') || '');
      });
    const temperature = tempEl && Number.isFinite(Number(tempEl.value)) ? Number(tempEl.value) : null;

    const topPEls = findTopPInputs(root);
    const topPEl = topPEls.find(el => el.type === 'number') || topPEls[0] || null;
    const topP = topPEl && Number.isFinite(Number(topPEl.value)) ? Number(topPEl.value) : null;

    const scope = findRunSettingsPanel(root) || root;
    const mediaSel = [...scope.querySelectorAll('mat-select, select')].find(el => {
      if (el.closest('#rebound-aistudio-host') || !isVisible(el)) return false;
      const ctx = `${el.getAttribute('aria-label') || ''} ${(el.closest('.settings-item, .setting-row, div')?.textContent || '')}`;
      return /media\s*resolution|r\u00e9solution\s*m\u00e9dia/i.test(ctx);
    });
    const mediaResolution = mediaSel
      ? String(mediaSel.tagName === 'SELECT' ? (mediaSel.value || '') : (mediaSel.textContent || '')).replace(/\s+/g, ' ').trim().slice(0, 32)
      : '';

    const tools = {
      googleSearch: readToggleState(root, /grounding with google search|google search/i),
      urlContext: readToggleState(root, /url context|browse the url/i),
      codeExecution: readToggleState(root, /code execution/i),
      functionCalling: readToggleState(root, /function calling/i),
      structuredOutput: readToggleState(root, /structured\s*output|sortie\s*structur/i),
      thinking: readToggleState(root, /\bthinking\b/i),
    };

    const domTok = readDomTokenCount(root);
    const totalTokens = Number(ext.totalTokens || 0) || (domTok ? domTok.totalTokens : 0);
    const contextWindow = Number(ext.contextWindow || 0) || (domTok ? domTok.contextWindow : DEFAULT_CONTEXT_WINDOW) || DEFAULT_CONTEXT_WINDOW;
    const contextPct = totalTokens > 0 ? Math.round((totalTokens / contextWindow) * 1000) / 10 : 0;

    return {
      surface: detectAiStudioSurface(typeof location !== 'undefined' ? location.href : ''),
      model: model || 'unknown',
      profile: ext.activeProfileId || '',
      thinkingLevel: ext.currentThinkingLevel || 'medium',
      temperature,
      topP,
      mediaResolution,
      outputLength,
      outputMax,
      tools,
      context: {
        used: totalTokens,
        limit: contextWindow,
        pct: contextPct,
      },
      turns: ext.turns || null,
      finishReason: ext.finishReason || '',
      autoPilot: ext.autoPilotEnabled !== false,
    };
  }

  /**
   * Granular self-configuration handler used by the agent's `aistudio_configure` meta-tool.
   * Applies only the fields explicitly supplied in `patch`, auto-opening Run Settings / Tools / Advanced Settings when needed.
   */
  async function configureAiStudioDom(doc, patch) {
    const root = doc || document;
    const p = patch && typeof patch === 'object' ? patch : {};
    const applied = [];
    const skipped = [];

    await ensureRunSettingsPanelOpen(root);

    if (p.model != null && String(p.model).trim()) {
      const rawModel = String(p.model).trim();
      const hints = Array.isArray(p.model) ? p.model : [rawModel];
      const mRes = await selectModelDom(root, hints);
      if (mRes.found) {
        applied.push(mRes.changed ? `Model: ${mRes.model}` : `Model: ${mRes.model} (already active)`);
      } else {
        skipped.push(`Model (${rawModel})`);
      }
    }

    const wantsAnyTool = ['googleSearch', 'urlContext', 'codeExecution', 'functionCalling', 'structuredOutput']
      .some(k => typeof p[k] === 'boolean');
    if (wantsAnyTool) {
      await ensureToolsSectionOpen(root);
    }

    const toolSpecs = [
      ['googleSearch', 'Google Search', /grounding with google search|google search/i],
      ['urlContext', 'URL Context', /url context|browse the url/i],
      ['codeExecution', 'Code Execution', /code execution/i],
      ['functionCalling', 'Function Calling', /function calling/i],
      ['structuredOutput', 'Structured Output', /structured\s*output|sortie\s*structur/i],
    ];
    for (const [key, label, re] of toolSpecs) {
      if (typeof p[key] === 'boolean') {
        const res = await setToggleStateHuman(root, re, p[key]);
        if (res.found) applied.push(`${label}: ${p[key] ? 'ON' : 'OFF'}`);
        else skipped.push(label);
      }
    }

    let nextThinking = '';
    if (p.thinking != null || typeof p.thinkingBudget === 'number') {
      const lvl = p.thinking != null ? String(p.thinking).trim().toLowerCase() : 'medium';
      const defaultBudget = lvl === 'off' ? 0 : lvl === 'low' ? 2048 : lvl === 'high' ? 24576 : 10240;
      const budget = typeof p.thinkingBudget === 'number' ? p.thinkingBudget : defaultBudget;
      const tRes = await applyThinkingDom(root, lvl, budget);
      if (tRes.applied.length) {
        nextThinking = tRes.level;
        applied.push(...tRes.applied);
      } else {
        skipped.push('Thinking');
      }
    }

    let appliedTemp = null;
    if (typeof p.temperature === 'number' && Number.isFinite(p.temperature)) {
      const clampedT = Math.max(0, Math.min(2, p.temperature));
      const tRes = setTemperatureDom(root, clampedT);
      if (tRes.found) {
        appliedTemp = tRes.value;
        applied.push(`Temp: ${tRes.value}`);
      } else {
        skipped.push('Temperature');
      }
    }

    if (typeof p.topP === 'number' && Number.isFinite(p.topP)) {
      const tpRes = await setTopPDom(root, p.topP);
      if (tpRes.found) applied.push(`Top-P: ${tpRes.value}`);
      else skipped.push('Top-P');
    }

    if (typeof p.mediaResolution === 'string' && p.mediaResolution.trim()) {
      const mrRes = await setMediaResolutionDom(root, p.mediaResolution);
      if (mrRes.found && mrRes.value) applied.push(`Media resolution: ${mrRes.value}`);
      else skipped.push('Media resolution');
    }

    if (Array.isArray(p.stopSequences) && p.stopSequences.length) {
      const ssRes = await addStopSequencesDom(root, p.stopSequences);
      if (ssRes.found && ssRes.added.length) applied.push(`Stop sequences: ${ssRes.added.join(', ')}`);
      else skipped.push('Stop sequences');
    }

    let appliedOutput = 0;
    if (p.outputLength != null) {
      const desiredOut = String(p.outputLength).trim().toLowerCase() === 'max'
        ? 'max'
        : Number(p.outputLength);
      const oRes = await setOutputLengthDom(root, desiredOut);
      if (oRes.found) {
        appliedOutput = oRes.value;
        applied.push(`Output: ${oRes.value}${oRes.clamped ? ' (max)' : ''}`);
      } else {
        skipped.push('Output length');
      }
    }

    return {
      ok: applied.length > 0 || skipped.length === 0,
      applied,
      skipped,
      thinkingLevel: nextThinking,
      temperature: appliedTemp,
      outputLength: appliedOutput,
    };
  }

  async function applyRunSettingsProfileDom(doc, profileId, opts) {
    const root = doc || document;
    const o = opts || {};
    const profile = getAgentProfile(profileId, o.customProfiles);
    if (!profile) return { ok: false, error: `Unknown profile: ${profileId}`, applied: [], skipped: [] };

    await ensureRunSettingsPanelOpen(root);
    await ensureToolsSectionOpen(root);

    const applied = [];
    const skipped = [];

    // 1. Model selection (best-effort; never breaks profile application if dropdown structure differs)
    if (!o.skipModel && Array.isArray(profile.modelHints) && profile.modelHints.length) {
      const mRes = await selectModelDom(root, profile.modelHints);
      if (mRes.found && mRes.changed && mRes.model) {
        applied.push(`Model: ${mRes.model}`);
      }
    }

    // 2. Toggle native tools in Run Settings panel
    const toggles = [
      ['Google Search', /grounding with google search|google search/i, profile.googleSearch],
      ['URL Context', /url context|browse the url/i, profile.urlContext],
      ['Code Execution', /code execution/i, profile.codeExecution],
      ['Function Calling', /function calling/i, profile.functionCalling],
      ['Structured Output', /structured\s*output|sortie\s*structur/i, profile.structuredOutput],
    ];

    for (const [label, re, desired] of toggles) {
      if (typeof desired !== 'boolean') continue;
      const res = await setToggleStateHuman(root, re, desired);
      if (res.found) {
        applied.push(`${label}: ${desired ? 'ON' : 'OFF'}`);
      } else {
        skipped.push(label);
      }
    }

    // 3. Thinking (toggle, budget slider, level dropdown)
    if (profile.thinking) {
      const thinkRes = await applyThinkingDom(root, profile.thinking, profile.thinkingBudget);
      if (thinkRes.applied.length) {
        applied.push(...thinkRes.applied);
      } else {
        skipped.push('Thinking');
      }
    }

    // 4. Temperature & Top-P
    let appliedTemp = null;
    if (typeof profile.temperature === 'number') {
      const tRes = setTemperatureDom(root, profile.temperature);
      if (tRes.found) {
        appliedTemp = tRes.value;
        applied.push(`Temp: ${tRes.value}`);
      } else {
        skipped.push('Temperature');
      }
    }
    if (typeof profile.topP === 'number') {
      const tpRes = await setTopPDom(root, profile.topP);
      if (tpRes.found) applied.push(`Top-P: ${tpRes.value}`);
    }
    if (profile.mediaResolution) {
      const mrRes = await setMediaResolutionDom(root, profile.mediaResolution);
      if (mrRes.found && mrRes.value) applied.push(`Media resolution: ${mrRes.value}`);
    }

    // 5. Output length (auto-expands Advanced settings if collapsed and clamps to model max)
    let appliedOutput = 0;
    if (typeof profile.maxOutputTokens === 'number' || profile.maxOutputTokens === 'max') {
      const oRes = await setOutputLengthDom(root, profile.maxOutputTokens);
      if (oRes.found) {
        appliedOutput = oRes.value;
        applied.push(`Output: ${oRes.value}${oRes.clamped ? ' (max)' : ''}`);
      } else {
        skipped.push('Output length');
      }
    }

    return {
      ok: true,
      profile: profile.id,
      label: profile.label,
      applied,
      skipped,
      outputLength: appliedOutput,
      temperature: appliedTemp,
    };
  }

  function inspectUiControlsDom(doc, filterText) {
    const root = doc || document;
    const filter = String(filterText || '').trim().toLowerCase();
    const els = [...root.querySelectorAll(
      'button:not([disabled]), [role="button"], [role="switch"], [role="tab"], mat-slide-toggle, mat-select, select, input:not([type="hidden"]), textarea, a[href]'
    )].filter(el => !el.closest('#rebound-aistudio-host') && isVisible(el));
    const items = [];
    for (const el of els) {
      const label = [
        el.getAttribute('aria-label') || '',
        el.getAttribute('mattooltip') || '',
        el.getAttribute('placeholder') || '',
        (el.textContent || '').replace(/\s+/g, ' ').trim(),
      ].filter(Boolean).join(' · ').slice(0, 110);
      if (!label) continue;
      if (filter && !label.toLowerCase().includes(filter)) continue;
      const pt = computeElementPoint(el);
      items.push({
        tag: el.tagName.toLowerCase(),
        role: el.getAttribute('role') || el.getAttribute('type') || '',
        label,
        checked: el.getAttribute('aria-checked') || (el.type === 'checkbox' ? String(Boolean(el.checked)) : undefined),
        expanded: el.getAttribute('aria-expanded') || undefined,
        x: pt ? Math.round(pt.x) : 0,
        y: pt ? Math.round(pt.y) : 0,
      });
      if (items.length >= 60) break;
    }
    return items;
  }

  function readAiStudioNoticesDom(doc) {
    const root = doc || document;
    const sels = [
      'snack-bar-container',
      'simple-snack-bar',
      '[role="alert"]',
      '[role="status"]',
      '.error-message',
      '[class*="error-banner"]',
      '[class*="warning-banner"]',
      'mat-snack-bar-container',
    ];
    const out = [];
    const seen = new Set();
    for (const sel of sels) {
      for (const el of root.querySelectorAll(sel)) {
        if (el.closest('#rebound-aistudio-host') || !isVisible(el)) continue;
        const txt = (el.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 260);
        if (txt && !seen.has(txt)) {
          seen.add(txt);
          out.push(txt);
        }
      }
    }
    return out;
  }

  function extractBuildDomFiles(doc) {
    const root = doc || document;
    const files = [];
    const seen = new Set();
    // Look for active file tab / header paired with Monaco / code editor content in AI Studio Build/Apps
    const activeTab = root.querySelector(
      '[role="tab"][aria-selected="true"], .file-tab.active, [class*="file-item"][class*="active"], [class*="file-tree"] [aria-selected="true"]'
    );
    const tabName = activeTab ? (activeTab.textContent || '').replace(/\s+/g, ' ').trim() : '';
    const monacoLines = [...root.querySelectorAll('.monaco-editor .view-line')];
    if (tabName && monacoLines.length) {
      const cleanPath = sanitizeRelativeExportPath(tabName);
      const code = monacoLines.map(l => l.textContent || '').join('\n');
      if (cleanPath && code.trim() && !seen.has(cleanPath)) {
        seen.add(cleanPath);
        files.push({ path: cleanPath, content: code });
      }
    }
    return files;
  }

  async function performUiActionDom(doc, args) {
    const root = doc || document;
    const a = args || {};
    const action = String(a.action || '').trim().toLowerCase();

    if (action === 'inspect_controls') {
      const controls = inspectUiControlsDom(root, a.target || '');
      return { ok: true, action, count: controls.length, controls };
    }
    if (action === 'read_notices') {
      const notices = readAiStudioNoticesDom(root);
      return { ok: true, action, count: notices.length, notices };
    }
    if (action === 'press_key') {
      const key = String(a.key || 'Escape').trim();
      await humanPressKey(key);
      return { ok: true, action, key };
    }
    if (action === 'scroll') {
      const dy = Number.isFinite(Number(a.deltaY)) ? Number(a.deltaY) : 420;
      const targetEl = root.querySelector('ms-autoscroll-container, main, .chat-container') || root.scrollingElement || null;
      await humanScroll(targetEl, dy, 0);
      return { ok: true, action, deltaY: dy };
    }
    if (action === 'open_panel') {
      const panel = String(a.panel || 'run_settings').toLowerCase();
      if (panel === 'run_settings') {
        const opened = await ensureRunSettingsPanelOpen(root);
        return { ok: opened, action, panel };
      }
      if (panel === 'advanced') {
        await ensureRunSettingsPanelOpen(root);
        const opened = await ensureAdvancedSettingsOpen(root);
        return { ok: opened, action, panel };
      }
      if (panel === 'tools') {
        await ensureRunSettingsPanelOpen(root);
        const opened = await ensureToolsSectionOpen(root);
        return { ok: opened, action, panel };
      }
      return { ok: false, action, error: `Panel "${panel}" must be handled by content.js or is unsupported` };
    }
    if (action === 'close_panel') {
      await humanPressKey('Escape');
      return { ok: true, action };
    }
    if (action === 'click') {
      const target = String(a.target || '').trim();
      if (!target) return { ok: false, action, error: 'Missing "target" label or CSS selector for click.' };
      let hit = null;
      if (/^[#.\[]|[a-z]+\[/i.test(target)) {
        try {
          const el = root.querySelector(target);
          if (el && !el.closest('#rebound-aistudio-host') && isVisible(el)) hit = el;
        } catch { /* not a valid selector */ }
      }
      if (!hit) {
        const low = target.toLowerCase();
        const cands = [...root.querySelectorAll(
          'button:not([disabled]), [role="button"], [role="option"], [role="menuitem"], [role="tab"], [role="switch"], mat-slide-toggle, a[href]'
        )].filter(el => !el.closest('#rebound-aistudio-host') && isVisible(el));
        hit = cands.find(el => {
          const lbl = `${el.getAttribute('aria-label') || ''} ${el.getAttribute('mattooltip') || ''} ${el.textContent || ''}`.replace(/\s+/g, ' ').trim().toLowerCase();
          return lbl === low;
        }) || cands.find(el => {
          const lbl = `${el.getAttribute('aria-label') || ''} ${el.getAttribute('mattooltip') || ''} ${el.textContent || ''}`.replace(/\s+/g, ' ').trim().toLowerCase();
          return lbl.includes(low);
        }) || null;
      }
      if (!hit) return { ok: false, action, error: `Visible control matching "${target}" not found.` };
      const label = (hit.getAttribute('aria-label') || hit.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 80);
      await humanClick(hit);
      return { ok: true, action, clicked: label || target };
    }
    return { ok: false, action, error: `Unsupported DOM UI action: ${action}` };
  }

  /**
   * Installs a passive fetch/Response tee on AI Studio API responses to capture
   * real usageMetadata (token counts) and finishReason with zero impact on streaming.
   * Also receives samples posted from the MV3 MAIN-world telemetry-main.js bridge.
   */
  function installPassiveNetworkTelemetry(onTelemetry) {
    if (typeof window === 'undefined') return false;
    if (window.__reboundTelemetryInstalled) return true;
    window.__reboundTelemetryInstalled = true;

    const emitFromRaw = rawText => {
      if (typeof onTelemetry !== 'function' || !rawText) return;
      const parsed = parseUsageTelemetry(rawText);
      if (parsed) onTelemetry(parsed);
    };

    if (typeof window.addEventListener === 'function') {
      window.addEventListener('message', ev => {
        if (!ev || ev.source !== window || !ev.data || ev.data.__reboundTelemetryBridge !== 1) return;
        emitFromRaw(ev.data.rawText);
      });
    }

    if (typeof window.fetch !== 'function' || window.__reboundTelemetryMainInstalled) return true;

    const MAX_CAPTURE_CHARS = 512 * 1024;
    const origFetch = window.fetch.bind(window);
    window.fetch = function (...args) {
      const reqUrl = typeof args[0] === 'string'
        ? args[0]
        : (args[0] && typeof args[0].url === 'string' ? args[0].url : '');
      const isInteresting = /GenerateContent|CountTokens|alkalimakersuite|generativelanguage/i.test(reqUrl);
      const promise = origFetch(...args);
      if (isInteresting && typeof onTelemetry === 'function') {
        promise.then(async resp => {
          try {
            if (!resp || !resp.clone || resp.bodyUsed) return;
            const cloned = resp.clone();
            if (cloned.body && typeof cloned.body.getReader === 'function' && typeof TextDecoder === 'function') {
              const reader = cloned.body.getReader();
              const decoder = new TextDecoder('utf-8', { fatal: false });
              let buf = '';
              for (;;) {
                const { done, value } = await reader.read();
                if (value) {
                  const chunk = decoder.decode(value, { stream: !done });
                  buf += chunk;
                  if (buf.length > MAX_CAPTURE_CHARS) buf = buf.slice(-MAX_CAPTURE_CHARS);
                  if (/(?:usageMetadata|usage_metadata|finishReason)/i.test(chunk)) {
                    emitFromRaw(buf.slice(-32768));
                  }
                }
                if (done) break;
              }
              emitFromRaw(buf.slice(-65536));
              return;
            }
            const bodyText = await cloned.text();
            emitFromRaw(bodyText);
          } catch {
            // never disrupt page fetch
          }
        }).catch(() => {});
      }
      return promise;
    };
    return true;
  }

  function readDomTokenCount(doc) {
    const root = doc || document;
    const selectors = [
      'ms-token-count',
      '[class*="token-count"]',
      '[aria-label*="token" i]',
      '[data-test-id*="token" i]',
    ];
    for (const sel of selectors) {
      for (const el of root.querySelectorAll(sel)) {
        if (el.closest('#rebound-aistudio-host')) continue;
        if (!isVisible(el)) continue;
        const parsed = parseDomTokenCounter(el.textContent || el.getAttribute('aria-label') || '');
        if (parsed) return parsed;
      }
    }
    return null;
  }

  /**
   * Detects native AI Studio Function Call widgets inside a model turn.
   */
  function findNativeFunctionCallWidgets(turnEl) {
    if (!turnEl) return [];
    const thoughtSel = 'ms-thought-chunk, .thought-container, .thinking-container, [class*="thought-panel"], [class*="thought-chunk"]';
    const rawBlocks = [...turnEl.querySelectorAll(
      'ms-function-call-chunk, [class*="function-call"], [data-test-id*="function-call" i]'
    )].filter(el => !el.closest('#rebound-aistudio-host') && !el.closest(thoughtSel));
    const blocks = rawBlocks.filter(el => !rawBlocks.some(other => other !== el && other.contains(el)));

    const calls = [];
    for (const blk of blocks) {
      const nameEl = blk.querySelector('.function-name, [class*="function-name"], code, strong');
      const argsEl = blk.querySelector('pre, textarea[readonly], [class*="function-args"], [class*="arguments"]');
      const respTa = blk.querySelector('textarea:not([readonly]), [contenteditable="true"]');
      const submitBtn = [...blk.querySelectorAll('button:not([disabled])')].find(b => {
        if (b.getAttribute('aria-disabled') === 'true') return false;
        const lbl = `${b.getAttribute('aria-label') || ''} ${b.textContent || ''}`;
        if (/\b(rerun|re-run|stop|cancel|annuler|delete|supprimer)\b/i.test(lbl)) return false;
        return /\b(submit|send|envoyer|run|executer)\b/i.test(lbl);
      }) || null;
      const explicitName = nameEl ? (nameEl.textContent || '').trim() : '';
      const rawArgs = argsEl ? (argsEl.value || argsEl.textContent || '').trim() : (blk.textContent || '').trim();
      const parsed = parseNativeFunctionCallBlock(rawArgs, explicitName);
      if (parsed) {
        calls.push(Object.assign(parsed, {
          responseInput: respTa || null,
          submitButton: submitBtn || null,
        }));
      }
    }
    return calls;
  }

  async function syncNativeFunctionDeclarationsDom(doc, schemaJson) {
    const root = doc || document;
    if (!schemaJson) return { ok: false, method: 'none', error: 'Empty schema' };

    // 1. Ensure Function Calling toggle is ON
    setToggleState(root, /function calling/i, true);
    await new Promise(r => setTimeout(r, 220));

    // 2. Click "Edit" button near Function Calling if editor modal is not yet open
    let editor = root.querySelector(
      'mat-dialog-container textarea, [class*="function-declaration"] textarea, .monaco-editor textarea'
    );
    if (!editor || !isVisible(editor)) {
      const editBtn = [...root.querySelectorAll('button:not([disabled])')].filter(isVisible).find(b => {
        if (b.closest('#rebound-aistudio-host')) return false;
        const txt = `${b.getAttribute('aria-label') || ''} ${b.textContent || ''}`;
        const rowTxt = (b.closest('.settings-item, .tool-row, div')?.textContent || '');
        return /edit|declare|declaration/i.test(txt) && /function/i.test(txt + ' ' + rowTxt);
      });
      if (editBtn) {
        editBtn.click();
        await new Promise(r => setTimeout(r, 380));
        editor = root.querySelector(
          'mat-dialog-container textarea, [class*="function-declaration"] textarea, .monaco-editor textarea'
        );
      }
    }

    if (editor && isVisible(editor)) {
      const proto = window.HTMLTextAreaElement && window.HTMLTextAreaElement.prototype;
      const desc = proto && Object.getOwnPropertyDescriptor(proto, 'value');
      if (desc && desc.set) desc.set.call(editor, schemaJson);
      else editor.value = schemaJson;
      editor.dispatchEvent(new Event('input', { bubbles: true }));
      editor.dispatchEvent(new Event('change', { bubbles: true }));
      await new Promise(r => setTimeout(r, 180));
      const saveBtn = [...root.querySelectorAll('mat-dialog-container button:not([disabled])')].filter(isVisible).find(b => {
        const txt = `${b.getAttribute('aria-label') || ''} ${b.textContent || ''}`;
        return /\b(save|apply|done)\b/i.test(txt);
      });
      if (saveBtn) {
        saveBtn.click();
        await new Promise(r => setTimeout(r, 220));
      }
      return { ok: true, method: 'dom', saved: Boolean(saveBtn) };
    }

    return { ok: false, method: 'clipboard_fallback', error: 'Function Calling editor not open' };
  }

  return {
    AGENT_PROFILES,
    PROFILE_ALIASES,
    DEFAULT_CONTEXT_WINDOW,
    normalizeCustomProfiles,
    getAgentProfile,
    listAgentProfiles,
    suggestThinkingLevel,
    clampSettingValue,
    parseUsageTelemetry,
    parseDomTokenCounter,
    evaluateContextHealth,
    buildHandoffPrompt,
    compactOldToolResultsText,
    parseNativeFunctionCallBlock,
    sanitizeRelativeExportPath,
    extractBuildExportFiles,
    extractBuildDomFiles,
    detectAiStudioSurface,
    parseLiveVoiceTrigger,
    buildSwarmWorkerPrompt,
    buildCompareReviewPrompt,
    setHumanActor,
    setVirtualCursorEnabled,
    humanClick,
    humanPressKey,
    humanScroll,
    ensureRunSettingsPanelOpen,
    ensureAdvancedSettingsOpen,
    ensureToolsSectionOpen,
    setOutputLengthDom,
    setTemperatureDom,
    setTopPDom,
    setMediaResolutionDom,
    addStopSequencesDom,
    listAvailableModelsDom,
    selectModelDom,
    applyThinkingDom,
    readToggleState,
    readRunSettingsStateDom,
    configureAiStudioDom,
    applyRunSettingsProfileDom,
    inspectUiControlsDom,
    readAiStudioNoticesDom,
    performUiActionDom,
    installPassiveNetworkTelemetry,
    readDomTokenCount,
    findNativeFunctionCallWidgets,
    syncNativeFunctionDeclarationsDom,
  };
});
