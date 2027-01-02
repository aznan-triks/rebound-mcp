/* global document, window, location, MutationObserver, Event, InputEvent, KeyboardEvent, getComputedStyle */
(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) {
    module.exports = api;
  }
  if (root) {
    root.ReboundAiStudioPower = api;
    // Firefox content scripts: `globalThis` and `window` are two objects, and the other scripts read `window`.
    if (typeof window !== 'undefined' && window !== root) window.ReboundAiStudioPower = api;
  }
})(typeof globalThis !== 'undefined' ? globalThis : this, function () {
  'use strict';

  // ---- 1. Agent Run-Settings Profiles & Dynamic Thinking ----

  const SAFE_MODEL_FALLBACK_CHAIN = [
    'gemini 4 neon',
    'gemini 4 hydrogen',
    'gemini 3.8 flash',
  ];

  function isMediaOnlyModelName(name) {
    const low = String(name || '').trim().toLowerCase();
    if (!low) return false;
    return /(nano[\s-]?banana|flash[\s-]?image|pro[\s-]?image|imagen|lyria|veo|omni|tts|transcribe|genie)/i.test(low);
  }

  function isPaidModelLabel(text) {
    const low = String(text || '').trim().toLowerCase();
    if (!low) return false;
    return /\b(paid|billing|upgrade|ultra)\b/i.test(low) ||
      /gemini\s*4\s*carbon|genie\s*4|antigravity\s*agent/i.test(low);
  }

  function recommendedMediaResolutionForFiles(items) {
    const list = Array.isArray(items) ? items : [];
    if (!list.length) return '';
    let hasImage = false;
    let hasDoc = false;
    let hasVideo = false;
    for (const it of list) {
      const mime = String((it && it.mimeType) || '').toLowerCase();
      const fname = String((it && (it.filename || it.path)) || '').toLowerCase();
      if (mime.startsWith('image/') || /\.(png|jpe?g|webp|gif|bmp)$/i.test(fname)) {
        hasImage = true;
      } else if (mime.startsWith('video/') || /\.(mp4|webm|mov|mkv|avi)$/i.test(fname)) {
        hasVideo = true;
      } else if (
        mime === 'application/pdf' ||
        mime.includes('wordprocessingml') ||
        mime.includes('spreadsheetml') ||
        mime.includes('presentationml') ||
        mime.includes('opendocument') ||
        /\.(pdf|docx?|pptx?|xlsx?|od[tps])$/i.test(fname)
      ) {
        hasDoc = true;
      }
    }
    if (hasImage) return 'high';
    if (hasDoc) return 'medium';
    if (hasVideo) return 'low';
    return '';
  }

  const AGENT_PROFILES = {
    architect: {
      id: 'architect',
      label: 'Architect / Research',
      short: 'Architect',
      description: 'Gemini 4 Neon / Hydrogen, High thinking, Max output (65k), temp 0.4, Google Search & URL Context ON for deep planning and docs.',
      modelHints: ['gemini 4 neon', 'gemini 4 hydrogen', 'gemini 3.8 flash', 'neon', 'hydrogen', '3 pro', 'pro'],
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
      description: 'Gemini 4 Neon / Hydrogen, High thinking, Max output (65k), low temp 0.15, web tools OFF for reliable multi-file batches.',
      modelHints: ['gemini 4 neon', 'gemini 4 hydrogen', 'neon', 'hydrogen', '3 pro', 'pro'],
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
      description: 'Gemini 4 Hydrogen / 3.8 Flash, Low thinking (fast & cache-friendly), full 65k output cap (never truncates thinking), temp 0.1.',
      modelHints: ['gemini 4 hydrogen', 'gemini 3.8 flash', 'hydrogen', '3.8 flash', 'flash', 'lite'],
      thinking: 'low',
      thinkingBudget: 2048,
      maxOutputTokens: 65536,
      temperature: 0.1,
      googleSearch: false,
      urlContext: false,
      codeExecution: false,
      functionCalling: true,
    },
    debug_audit: {
      id: 'debug_audit',
      label: 'Debug / Audit (XHigh)',
      short: 'Debug / Audit',
      description: 'Gemini 4 Neon / Hydrogen, Extra High thinking (xhigh), Max output (65k), temp 0.1, Search & Code Execution ON for root-cause debugging.',
      modelHints: ['gemini 4 neon', 'gemini 4 hydrogen', 'neon', 'hydrogen', 'pro', 'flash'],
      thinking: 'xhigh',
      thinkingBudget: 32768,
      maxOutputTokens: 65536,
      temperature: 0.1,
      googleSearch: true,
      urlContext: false,
      codeExecution: true,
      functionCalling: true,
    },
    multimodal: {
      id: 'multimodal',
      label: 'Multimodal Debug (Video/Audio/UI/Docs)',
      short: 'Multimodal',
      description: 'Gemini 4 Neon / Hydrogen, High thinking, Max output (65k), High media resolution, temp 0.3 for screenshots, H.264 Studio videos, audio, PDF & Office docs.',
      modelHints: ['gemini 4 neon', 'gemini 4 hydrogen', 'neon', 'hydrogen', 'pro', 'flash'],
      thinking: 'high',
      thinkingBudget: 16384,
      maxOutputTokens: 65536,
      mediaResolution: 'high',
      temperature: 0.3,
      googleSearch: false,
      urlContext: false,
      codeExecution: false,
      functionCalling: true,
    },
    image_gen: {
      id: 'image_gen',
      label: 'Image Studio (Nano Banana 3)',
      short: 'Image Gen',
      description: 'Nano Banana 3 / 2.1 for RGBA PNG generation, editing, layer decomposition, 2K/4K/8K upscaling, and editable SVG layering (omits maxOutputTokens per Gemini spec).',
      modelHints: ['nano banana 3', 'nano banana 2.1', 'nano banana pro', 'nano banana 2', 'nano banana'],
      thinking: 'medium',
      thinkingBudget: 8192,
      maxOutputTokens: null,
      temperature: null,
      googleSearch: false,
      urlContext: false,
      codeExecution: false,
      functionCalling: false,
    },
  };

  const PROFILE_ALIASES = {
    analyst: 'debug_audit',
    code: 'deep_code',
    debug: 'debug_audit',
    image: 'image_gen',
    nano_banana: 'image_gen',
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
        thinking: ['off', 'minimal', 'low', 'medium', 'high', 'xhigh'].includes(String(raw.thinking || '').toLowerCase())
          ? String(raw.thinking).toLowerCase()
          : 'medium',
        thinkingBudget: typeof raw.thinkingBudget === 'number' ? raw.thinkingBudget : 10240,
        maxOutputTokens: raw.maxOutputTokens === null
          ? null
          : (raw.maxOutputTokens === 'max'
            ? 'max'
            : (typeof raw.maxOutputTokens === 'number' ? raw.maxOutputTokens : 65536)),
        temperature: typeof raw.temperature === 'number' ? raw.temperature : null,
        topP: typeof raw.topP === 'number' ? raw.topP : null,
        mediaResolution: typeof raw.mediaResolution === 'string' ? raw.mediaResolution : '',
        googleSearch: typeof raw.googleSearch === 'boolean' ? raw.googleSearch : null,
        googleMaps: typeof raw.googleMaps === 'boolean' ? raw.googleMaps : null,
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
    const desNorm = typeof desired === 'string' ? desired.trim().toLowerCase() : desired;
    if (desNorm === 'long_decode' || desNorm === '1m') {
      const ldHi = Number.isFinite(rawHi) && rawHi > lo ? rawHi : 1048576;
      return { value: ldHi, min: lo, max: ldHi, clamped: false };
    }
    const hi = Number.isFinite(rawHi) && rawHi > lo ? rawHi : (Number(fallbackMax) || 65536);
    if (desNorm === 'max' || desired === Infinity) {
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
    const s = String(rawText || '')
      .replace(/[\u00a0\u202f\u2009]/g, ' ')
      .replace(/(\d)[,\s]+(?=\d{3}\b)/g, '$1')
      .replace(/,/g, '')
      .trim();
    if (!s) return null;
    // Matches shapes like "12,450 / 1,048,576 tokens", "950 000 / 1 048 576 jetons", "45.2k / 1M"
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
    if (u.includes('/generate-speech')) return 'speech';
    if (u.includes('/agent-dashboard')) return 'agents';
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
      '2. Auto-Continue is active: if you hit a per-turn tool-call cap, output a brief checkpoint WITHOUT [REBOUND_DONE] or [REBOUND_ASK] and you will be resumed automatically.',
      '3. Run relevant checks/tests for your changes before finishing.',
      '4. End your final message with a concise summary of changed files and verification results, followed by [REBOUND_DONE] (or [REBOUND_ASK] if blocked).'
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

  // ---- 7. Browser DOM Automation Helpers (Human-like CDP + Virtual Cursor, Run Settings, Native FC, Telemetry, Transient Retry, Media Extraction) ----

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

  function bgSleep(ms) {
    const wait = Math.max(0, Number(ms) || 0);
    if (
      wait > 0 &&
      typeof document !== 'undefined' &&
      document.hidden &&
      typeof humanActor === 'function'
    ) {
      return new Promise(resolve => {
        let done = false;
        const finish = () => {
          if (done) return;
          done = true;
          clearTimeout(fallback);
          resolve();
        };
        const fallback = setTimeout(finish, wait + 1500);
        Promise.resolve(humanActor({ type: 'SLEEP_MS', ms: wait }))
          .then(finish, finish);
      });
    }
    return new Promise(resolve => setTimeout(resolve, wait));
  }

  function canShowVirtualCursor() {
    if (!showVirtualCursorPref) return false;
    // Never draw the overlay cursor on top of another active window when this AI Studio tab is in the background.
    if (typeof document !== 'undefined' && document.hidden) return false;
    return true;
  }

  function waitAnimationFrame() {
    if (typeof document !== 'undefined' && document.hidden) {
      return bgSleep(16);
    }
    if (typeof requestAnimationFrame === 'function') {
      return new Promise(resolve => {
        let done = false;
        const finish = () => {
          if (done) return;
          done = true;
          clearTimeout(fallback);
          resolve();
        };
        const fallback = setTimeout(finish, 40);
        requestAnimationFrame(() => finish());
      });
    }
    return Promise.resolve();
  }

  function isRectInViewport(rect) {
    if (!rect || rect.width <= 0 || rect.height <= 0) return false;
    if (typeof window === 'undefined') return true;
    const vw = Number(window.innerWidth || 0);
    const vh = Number(window.innerHeight || 0);
    if (vw <= 0 || vh <= 0) return true;
    return rect.left >= 0 && rect.top >= 0 && rect.right <= vw && rect.bottom <= vh;
  }

  function computePointCoords(x, y, rect) {
    const rx = Math.round(x * 10) / 10;
    const ry = Math.round(y * 10) / 10;
    let screenX = null;
    let screenY = null;
    if (typeof window !== 'undefined' && typeof window.screenX === 'number' && typeof window.screenY === 'number') {
      const dpr = (typeof window.devicePixelRatio === 'number' && window.devicePixelRatio > 0) ? window.devicePixelRatio : 1;
      const chromeX = Math.max(0, Math.round(((window.outerWidth || window.innerWidth || 0) - (window.innerWidth || 0)) / 2));
      const chromeY = Math.max(0, Math.round((window.outerHeight || window.innerHeight || 0) - (window.innerHeight || 0)));
      screenX = Math.round((window.screenX + chromeX + rx) * dpr);
      screenY = Math.round((window.screenY + chromeY + ry) * dpr);
    }
    return { x: rx, y: ry, screenX, screenY, width: rect.width, height: rect.height };
  }

  function computeElementPoint(el) {
    if (!el || typeof el.getBoundingClientRect !== 'function') return null;
    const rect = el.getBoundingClientRect();
    if (!rect || rect.width <= 0 || rect.height <= 0) return null;
    const vw = typeof window !== 'undefined' ? Number(window.innerWidth || 0) : 0;
    const vh = typeof window !== 'undefined' ? Number(window.innerHeight || 0) : 0;
    const left = vw > 0 ? Math.max(2, rect.left) : rect.left;
    const right = vw > 0 ? Math.min(vw - 2, rect.right) : rect.right;
    const top = vh > 0 ? Math.max(2, rect.top) : rect.top;
    const bottom = vh > 0 ? Math.min(vh - 2, rect.bottom) : rect.bottom;
    if (right <= left || bottom <= top) {
      return computePointCoords(rect.left + rect.width / 2, rect.top + rect.height / 2, rect);
    }
    return computePointCoords((left + right) / 2, (top + bottom) / 2, rect);
  }

  async function withReboundHostsPassthrough(fn) {
    const hosts = [];
    if (typeof document !== 'undefined' && typeof document.querySelectorAll === 'function') {
      for (const h of document.querySelectorAll('#rebound-aistudio-host, #rebound-autocontinue-host')) {
        if (h && typeof h.setAttribute === 'function') {
          h.setAttribute('data-rebound-passthrough', '1');
          hosts.push(h);
        }
      }
    }
    try {
      return await fn();
    } finally {
      for (const h of hosts) {
        try { h.removeAttribute('data-rebound-passthrough'); } catch { /* ignore */ }
      }
    }
  }

  function isInteractiveWrapperFor(hit, el) {
    if (!hit || !el || typeof hit.contains !== 'function' || !hit.contains(el)) return false;
    const tag = String(hit.tagName || '').toUpperCase();
    if (tag === 'BODY' || tag === 'HTML' || tag === 'MAIN' || tag === 'SECTION' || tag === 'MAT-DIALOG-CONTAINER') {
      return false;
    }
    if (/^(BUTTON|A|LABEL|MAT-OPTION|MAT-SELECT|MAT-SLIDE-TOGGLE|SUMMARY)$/i.test(tag)) return true;
    const role = String((typeof hit.getAttribute === 'function' && hit.getAttribute('role')) || '').toLowerCase();
    return /^(button|option|menuitem|switch|tab|radio|checkbox|combobox|link)$/.test(role);
  }

  function isElementExposedAtPoint(el, x, y) {
    if (!el) return false;
    if (typeof window !== 'undefined') {
      const vw = Number(window.innerWidth || 0);
      const vh = Number(window.innerHeight || 0);
      if (vw > 0 && vh > 0 && (x < 2 || y < 2 || x > vw - 2 || y > vh - 2)) {
        return false;
      }
    }
    if (typeof document === 'undefined' || typeof document.elementFromPoint !== 'function') {
      return true;
    }
    try {
      const hit = document.elementFromPoint(x, y);
      if (!hit) return false;
      if (hit.id === 'rebound-aistudio-host' || hit.id === 'rebound-autocontinue-host') return false;
      if (hit.closest && hit.closest('#rebound-aistudio-host, #rebound-autocontinue-host')) return false;
      return hit === el ||
        (typeof el.contains === 'function' && el.contains(hit)) ||
        isInteractiveWrapperFor(hit, el);
    } catch {
      return false;
    }
  }

  function findExposedElementPoint(el) {
    if (!el || typeof el.getBoundingClientRect !== 'function') return null;
    const rect = el.getBoundingClientRect();
    if (!rect || rect.width <= 0 || rect.height <= 0) return null;
    const vw = typeof window !== 'undefined' ? Number(window.innerWidth || 0) : 0;
    const vh = typeof window !== 'undefined' ? Number(window.innerHeight || 0) : 0;
    const left = vw > 0 ? Math.max(2, rect.left) : rect.left;
    const right = vw > 0 ? Math.min(vw - 2, rect.right) : rect.right;
    const top = vh > 0 ? Math.max(2, rect.top) : rect.top;
    const bottom = vh > 0 ? Math.min(vh - 2, rect.bottom) : rect.bottom;
    if (right <= left || bottom <= top) return null;
    const w = right - left;
    const h = bottom - top;
    const probes = [
      [left + w * 0.5, top + h * 0.5],
      [left + w * 0.25, top + h * 0.5],
      [left + w * 0.75, top + h * 0.5],
      [left + w * 0.5, top + h * 0.25],
      [left + w * 0.5, top + h * 0.75],
    ];
    for (const [px, py] of probes) {
      if (isElementExposedAtPoint(el, px, py)) {
        return computePointCoords(px, py, rect);
      }
    }
    return null;
  }

  function dispatchSyntheticPointerClick(el, pt) {
    if (!el) return false;
    if (typeof el.focus === 'function') {
      try { el.focus({ preventScroll: true }); } catch { /* ignore */ }
    }
    const cx = pt ? pt.x : 0;
    const cy = pt ? pt.y : 0;
    const common = { bubbles: true, cancelable: true, clientX: cx, clientY: cy, button: 0, buttons: 1 };
    if (typeof el.dispatchEvent === 'function') {
      try {
        if (typeof PointerEvent === 'function') {
          el.dispatchEvent(new PointerEvent('pointerdown', Object.assign({ pointerType: 'mouse', isPrimary: true }, common)));
        }
        if (typeof MouseEvent === 'function') {
          el.dispatchEvent(new MouseEvent('mousedown', common));
        }
        if (typeof PointerEvent === 'function') {
          el.dispatchEvent(new PointerEvent('pointerup', Object.assign({ pointerType: 'mouse', isPrimary: true, buttons: 0 }, common)));
        }
        if (typeof MouseEvent === 'function') {
          el.dispatchEvent(new MouseEvent('mouseup', Object.assign({}, common, { buttons: 0 })));
        }
      } catch { /* ignore */ }
    }
    if (typeof el.click === 'function') {
      el.click();
      return true;
    }
    return false;
  }

  async function humanClick(el, opts) {
    if (!el) return false;
    try {
      const preRect = typeof el.getBoundingClientRect === 'function' ? el.getBoundingClientRect() : null;
      if (preRect && !isRectInViewport(preRect) && typeof el.scrollIntoView === 'function') {
        el.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'instant' });
        await waitAnimationFrame();
      }
    } catch { /* ignore */ }
    const useCdp = Boolean(humanActor && !(opts && opts.domOnly));
    if (useCdp) {
      const cdpOk = await withReboundHostsPassthrough(async () => {
        const pt = findExposedElementPoint(el);
        if (!pt) {
          return false;
        }
        try {
          const resp = await humanActor({
            type: 'CDP_CLICK_POINT',
            x: pt.x,
            y: pt.y,
            button: (opts && opts.button) || 'left',
            clickCount: (opts && opts.clickCount) || 1,
            showCursor: canShowVirtualCursor() && !(opts && opts.silentCursor),
            screenX: pt.screenX,
            screenY: pt.screenY,
          });
          return Boolean(resp && resp.ok);
        } catch {
          return false;
        }
      });
      if (cdpOk) return true;
    }
    return dispatchSyntheticPointerClick(el, computeElementPoint(el));
  }

  // target: the field that must receive the key. Without it, the key goes to the page.
  async function humanPressKey(key, mods, target) {
    const k = String(key || 'Escape');
    const m = mods || {};
    if (target && typeof target.focus === 'function') target.focus();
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
      (target || document).dispatchEvent(new KeyboardEvent('keydown', {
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
        const resp = await withReboundHostsPassthrough(() => humanActor({
          type: 'CDP_SCROLL_POINT',
          x: vx,
          y: vy,
          deltaX: dx,
          deltaY: dy,
          showCursor: canShowVirtualCursor(),
          screenX: pt ? pt.screenX : null,
          screenY: pt ? pt.screenY : null,
        }));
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
      await bgSleep(90);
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
      await bgSleep(220);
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
      await bgSleep(260);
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
      await bgSleep(240);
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
    const rawTarget = String(desiredRes || '').trim().toLowerCase().replace(/[\s-]+/g, '_');
    const target = rawTarget === 'ultrahigh' ? 'ultra_high' : rawTarget;
    if (!['low', 'medium', 'high', 'ultra_high'].includes(target)) return { found: false, value: '' };
    const matchNeedle = target === 'ultra_high' ? /ultra[\s_-]*high/i : new RegExp(`\\b${target}\\b`, 'i');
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
      const opt = [...sel.options].find(o => matchNeedle.test(o.value) || matchNeedle.test(o.textContent || ''));
      if (!opt) return { found: true, value: '' };
      sel.value = opt.value;
      sel.dispatchEvent(new Event('change', { bubbles: true }));
      return { found: true, value: target };
    }
    await humanClick(sel);
    await bgSleep(180);
    const opts = [...root.querySelectorAll('.cdk-overlay-pane mat-option, .cdk-overlay-pane [role="option"]')].filter(isVisible);
    const hit = opts.find(o => matchNeedle.test((o.textContent || '').trim()));
    if (hit) {
      await humanClick(hit);
      await bgSleep(120);
      return { found: true, value: target };
    }
    await humanPressKey('Escape');
    return { found: true, value: '' };
  }

  async function setSelectSettingDom(doc, labelRegex, targetText) {
    const root = doc || document;
    const needle = String(targetText || '').trim().toLowerCase();
    if (!needle) return { found: false, value: '' };
    await ensureRunSettingsPanelOpen(root);
    const scope = findRunSettingsPanel(root) || root;
    const sel = [...scope.querySelectorAll('mat-select, select')].find(el => {
      if (el.closest('#rebound-aistudio-host') || !isVisible(el)) return false;
      const ctx = `${el.getAttribute('aria-label') || ''} ${(el.closest('.settings-item, .setting-row, div')?.textContent || '')}`;
      return labelRegex.test(ctx);
    });
    if (sel) {
      if (sel.tagName === 'SELECT') {
        const opt = [...sel.options].find(o => o.value.toLowerCase().includes(needle) || (o.textContent || '').toLowerCase().includes(needle));
        if (!opt) return { found: true, value: '' };
        sel.value = opt.value;
        sel.dispatchEvent(new Event('change', { bubbles: true }));
        return { found: true, value: targetText };
      }
      await humanClick(sel);
      await bgSleep(180);
      const opts = [...root.querySelectorAll('.cdk-overlay-pane mat-option, .cdk-overlay-pane [role="option"]')].filter(isVisible);
      const hit = opts.find(o => (o.textContent || '').trim().toLowerCase().includes(needle));
      if (hit) {
        await humanClick(hit);
        await bgSleep(120);
        return { found: true, value: targetText };
      }
      await humanPressKey('Escape');
      return { found: true, value: '' };
    }
    // Chip / toggle-button fallback (e.g. Aspect Ratio / Resolution pills on Nano Banana)
    // Strictly scoped to a setting row matching labelRegex so short needles like "1k" never click unrelated controls.
    const rowScope = [...scope.querySelectorAll('.settings-item, .setting-row, fieldset, section, div')].find(el => {
      if (el.closest('#rebound-aistudio-host') || !isVisible(el)) return false;
      const txt = (el.textContent || '').replace(/\s+/g, ' ').trim();
      return txt.length > 0 && txt.length < 320 && labelRegex.test(txt) &&
        el.querySelector('button:not([disabled]), [role="radio"], [role="option"]');
    });
    if (rowScope) {
      const btnHit = [...rowScope.querySelectorAll('button:not([disabled]), [role="radio"], [role="option"]')].filter(el => !el.closest('#rebound-aistudio-host') && isVisible(el)).find(el => {
        const txt = `${el.getAttribute('aria-label') || ''} ${(el.textContent || '')}`.replace(/\s+/g, ' ').trim().toLowerCase();
        return txt === needle || txt.includes(needle);
      });
      if (btnHit) {
        await humanClick(btnHit);
        await bgSleep(120);
        return { found: true, value: targetText };
      }
    }
    return { found: false, value: '' };
  }

  async function setStructuredOutputSchemaDom(doc, schemaInput) {
    const root = doc || document;
    const schemaStr = typeof schemaInput === 'string'
      ? schemaInput.trim()
      : (schemaInput && typeof schemaInput === 'object' ? JSON.stringify(schemaInput, null, 2) : '');
    if (!schemaStr) return { ok: false, error: 'Empty structured output schema' };
    await ensureRunSettingsPanelOpen(root);
    await ensureToolsSectionOpen(root);
    await setToggleStateHuman(root, /structured\s*output|sortie\s*structur/i, true);
    await bgSleep(200);
    const scope = findRunSettingsPanel(root) || root;
    const editBtn = [...scope.querySelectorAll('button:not([disabled])')].filter(el => !el.closest('#rebound-aistudio-host') && isVisible(el)).find(b => {
      const txt = `${b.getAttribute('aria-label') || ''} ${b.textContent || ''}`;
      const rowTxt = (b.closest('.settings-item, .tool-row, div')?.textContent || '');
      return /edit\s*json\s*schema/i.test(txt) || (/\b(edit|schema|modifier)\b/i.test(txt) && /structured|structur/i.test(txt + ' ' + rowTxt));
    });
    if (editBtn) {
      await humanClick(editBtn);
      await bgSleep(320);
    }
    const editor = root.querySelector('mat-dialog-container textarea, [class*="structured-output"] textarea, .monaco-editor textarea');
    if (!editor || !isVisible(editor)) {
      return { ok: false, error: 'Structured output schema editor not found' };
    }
    const proto = typeof window !== 'undefined' && window.HTMLTextAreaElement && window.HTMLTextAreaElement.prototype;
    const desc = proto && Object.getOwnPropertyDescriptor(proto, 'value');
    if (desc && desc.set) desc.set.call(editor, schemaStr);
    else editor.value = schemaStr;
    editor.dispatchEvent(new Event('input', { bubbles: true }));
    editor.dispatchEvent(new Event('change', { bubbles: true }));
    await bgSleep(160);
    const saveBtn = [...root.querySelectorAll('mat-dialog-container button:not([disabled])')].filter(isVisible).find(b => {
      const txt = `${b.getAttribute('aria-label') || ''} ${b.textContent || ''}`;
      return /\b(save|apply|done|enregistrer)\b/i.test(txt);
    });
    if (saveBtn) {
      await humanClick(saveBtn);
      await bgSleep(200);
    }
    return { ok: true, saved: Boolean(saveBtn) };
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
      await humanPressKey('Enter', {}, inp);
      await bgSleep(80);
      // AI Studio empties the field when it turns the text into a chip: text still there = not taken.
      if (String(inp.value || '').trim() !== seq) added.push(seq);
      else setNativeInputElValue(inp, '');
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
    const fallbackMax = typeof desiredTokens === 'number' && desiredTokens > 65536 ? 1048576 : 65536;
    const clamped = clampSettingValue(desiredTokens, min, rawMax, fallbackMax);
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
    if (!trigger) return { ok: false, activeModel: '', models: [], detailed: [] };
    const activeModel = `${trigger.textContent || trigger.getAttribute('aria-label') || ''}`.replace(/\s+/g, ' ').trim().slice(0, 80);
    await humanClick(trigger);
    await bgSleep(260);
    const opts = [...root.querySelectorAll(
      '.cdk-overlay-pane mat-option, .cdk-overlay-pane [role="option"], .cdk-overlay-pane button, mat-dialog-container [role="option"], mat-dialog-container button'
    )].filter(el => !el.closest('#rebound-aistudio-host') && isVisible(el));
    const seen = new Set();
    const models = [];
    const detailed = [];
    for (const o of opts) {
      const txt = (o.textContent || '').replace(/\s+/g, ' ').trim();
      if (!txt || txt.length < 3 || txt.length > 160) continue;
      if (/^(close|cancel|learn more|pricing|compare|all|featured|new|experimental|free|paid)$/i.test(txt)) continue;
      if (!/(gemini|gemma|learnlm|flash|pro|nano|ultra|neon|hydrogen|argon|carbon|decision|lyria|veo|omni|tts|transcribe|live|deep\s*research|genie)/i.test(txt)) continue;
      const key = txt.toLowerCase();
      if (seen.has(key)) continue;
      seen.add(key);
      const label = txt.slice(0, 96);
      models.push(label);
      detailed.push({
        name: label,
        paid: isPaidModelLabel(txt),
        mediaOnly: isMediaOnlyModelName(txt),
      });
    }
    await humanPressKey('Escape');
    await bgSleep(120);
    return { ok: true, activeModel, models, detailed };
  }

  async function selectModelDom(doc, modelHints, opts) {
    const root = doc || document;
    const allowPaid = Boolean(opts && opts.allowPaid);
    const hints = Array.isArray(modelHints) ? modelHints.map(h => String(h || '').trim().toLowerCase()).filter(Boolean) : [];
    if (!hints.length) return { found: false, changed: false, model: '' };

    await ensureRunSettingsPanelOpen(root);
    const trigger = findModelSelectorTrigger(root);
    if (!trigger) return { found: false, changed: false, model: '' };

    const curText = `${trigger.getAttribute('aria-label') || ''} ${trigger.textContent || ''}`.replace(/\s+/g, ' ').trim();
    const curLow = curText.toLowerCase();
    // Only short-circuit when the CURRENT model matches the FIRST (most specific) requested hint
    if (hints[0] && curLow.includes(hints[0])) {
      return { found: true, changed: false, model: curText.slice(0, 80) };
    }

    await humanClick(trigger);
    await bgSleep(260);
    const menuOpts = [...root.querySelectorAll(
      '.cdk-overlay-pane mat-option, .cdk-overlay-pane [role="option"], .cdk-overlay-pane button, mat-dialog-container [role="option"], mat-dialog-container button'
    )].filter(el => !el.closest('#rebound-aistudio-host') && isVisible(el));

    let chosen = null;
    for (const hint of hints) {
      const explicitPaid = /carbon|genie|antigravity/.test(hint);
      const explicitMedia = /nano|banana|imagen|veo|lyria|tts|omni|live|embedding|transcribe/.test(hint);
      chosen = menuOpts.find(o => {
        const txt = (o.textContent || '').replace(/\s+/g, ' ').trim().toLowerCase();
        if (!txt || txt.length > 180) return false;
        if (!allowPaid && !explicitPaid && isPaidModelLabel(txt)) return false;
        if (/deprecated|embedding/i.test(txt) && !hint.includes('embedding')) return false;
        if (!explicitMedia && /(imagen|veo|lyria|tts|live|omni|nano\s*banana)/i.test(txt)) return false;
        return txt.includes(hint);
      });
      if (chosen) break;
    }

    if (chosen) {
      const label = (chosen.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 80);
      await humanClick(chosen);
      await bgSleep(180);
      return { found: true, changed: true, model: label };
    }
    await humanPressKey('Escape');
    await bgSleep(100);
    // Crucial fix: return found: false when NO requested model matched any available option!
    return { found: false, changed: false, model: curText.slice(0, 80) };
  }

  function normalizeThinkingLevelName(raw) {
    const s = String(raw || '').trim().toLowerCase().replace(/[\s_-]+/g, '');
    if (!s) return 'medium';
    if (s === 'off' || s === 'none' || s === 'disabled') return 'off';
    if (s === 'minimal' || s === 'min') return 'minimal';
    if (s === 'low') return 'low';
    if (s === 'medium' || s === 'med') return 'medium';
    if (s === 'xhigh' || s === 'extrahigh' || s === 'max' || s === 'highest') return 'xhigh';
    if (s === 'high') return 'high';
    return 'medium';
  }

  function thinkingOptionMatches(optionText, targetLvl) {
    const low = String(optionText || '').trim().toLowerCase();
    if (!low) return false;
    if (targetLvl === 'xhigh') {
      return /\b(x[\s-]*high|extra[\s-]*high)\b/i.test(low);
    }
    if (targetLvl === 'high') {
      return /\bhigh\b|\b[e\u00e9]lev[e\u00e9]/i.test(low) && !/\b(x[\s-]*high|extra[\s-]*high)\b/i.test(low);
    }
    if (targetLvl === 'minimal') {
      return /\bminimal\b|\bmin\b/i.test(low);
    }
    if (targetLvl === 'low') {
      return /\blow\b|\bfaible\b|\bbas\b/i.test(low);
    }
    if (targetLvl === 'medium') {
      return /\bmedium\b|\bmoyen/i.test(low);
    }
    return low.includes(targetLvl);
  }

  /**
   * Isolated Thinking-only DOM updater (opens Run Settings if needed, uses humanClick/humanPressKey,
   * and supports off | minimal | low | medium | high | xhigh).
   */
  async function applyThinkingDom(doc, level, budget) {
    const root = doc || document;
    await ensureRunSettingsPanelOpen(root);
    const applied = [];
    const targetLvl = normalizeThinkingLevelName(level);

    const toggleRes = await setToggleStateHuman(root, /\bthinking\b/i, targetLvl !== 'off');
    if (toggleRes.found) {
      applied.push(`Thinking: ${targetLvl !== 'off' ? 'ON' : 'OFF'}`);
    }

    const slider = [...root.querySelectorAll('input[type="range"], input[type="number"], mat-slider input')].find(el => {
      if (el.closest('#rebound-aistudio-host') || !isVisible(el)) return false;
      const ctx = `${el.getAttribute('aria-label') || ''} ${(el.closest('.settings-item, .setting-row, div')?.textContent || '')}`;
      return /thinking.*budget|budget.*thinking|\bthinking\b/i.test(ctx) && !/output\s*length|temperature|top[\s-]?p/i.test(ctx);
    });
    if (slider && typeof budget === 'number' && targetLvl !== 'off') {
      const clamped = clampSettingValue(budget, Number(slider.min || 0), Number(slider.max || 32768), 32768);
      setNativeInputElValue(slider, String(Math.round(clamped.value)));
      applied.push(`Thinking budget: ${Math.round(clamped.value)}`);
    }

    const thinkSel = [...root.querySelectorAll('mat-select, select')].find(el => {
      if (el.closest('#rebound-aistudio-host') || !isVisible(el)) return false;
      const ctx = `${el.getAttribute('aria-label') || ''} ${(el.closest('.settings-item, .setting-row, div')?.textContent || '')}`;
      return /thinking\s*level|niveau\s*de\s*r[e\u00e9]flexion/i.test(ctx);
    });
    if (thinkSel && targetLvl !== 'off') {
      if (thinkSel.tagName === 'SELECT') {
        const opt = [...thinkSel.options].find(o => thinkingOptionMatches(o.value, targetLvl) || thinkingOptionMatches(o.textContent, targetLvl));
        if (opt) {
          thinkSel.value = opt.value;
          thinkSel.dispatchEvent(new Event('change', { bubbles: true }));
          applied.push(`Thinking level: ${targetLvl}`);
        }
      } else {
        await humanClick(thinkSel);
        await bgSleep(180);
        const matOpts = [...root.querySelectorAll('.cdk-overlay-pane mat-option, .cdk-overlay-pane [role="option"]')].filter(isVisible);
        const hit = matOpts.find(o => thinkingOptionMatches(o.textContent, targetLvl));
        if (hit) {
          await humanClick(hit);
          await bgSleep(120);
          applied.push(`Thinking level: ${targetLvl}`);
        } else {
          await humanPressKey('Escape');
          await bgSleep(80);
        }
      }
    }

    return { ok: applied.length > 0, level: targetLvl, applied };
  }

  function readThinkingLevelDom(doc) {
    const root = doc || document;
    const scope = findRunSettingsPanel(root) || root;
    const thinkSel = [...scope.querySelectorAll('mat-select, select')].find(el => {
      if (el.closest('#rebound-aistudio-host') || !isVisible(el)) return false;
      const ctx = `${el.getAttribute('aria-label') || ''} ${(el.closest('.settings-item, .setting-row, div')?.textContent || '')}`;
      return /thinking\s*level|niveau\s*de\s*r[e\u00e9]flexion/i.test(ctx);
    });
    if (!thinkSel) return '';
    const raw = thinkSel.tagName === 'SELECT'
      ? (thinkSel.value || (thinkSel.options && thinkSel.selectedIndex >= 0 ? thinkSel.options[thinkSel.selectedIndex].textContent : ''))
      : (thinkSel.textContent || '');
    const txt = String(raw || '').replace(/\s+/g, ' ').trim();
    if (!txt) return '';
    if (/\b(x[\s-]*high|extra[\s-]*high)\b/i.test(txt)) return 'xhigh';
    if (/\bhigh\b|\b[e\u00e9]lev[e\u00e9]/i.test(txt)) return 'high';
    if (/\bmedium\b|\bmoyen/i.test(txt)) return 'medium';
    if (/\blow\b|\bfaible\b|\bbas\b/i.test(txt)) return 'low';
    if (/\bminimal\b|\bmin\b/i.test(txt)) return 'minimal';
    if (/\boff\b|\bnone\b/i.test(txt)) return 'off';
    return '';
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
      googleMaps: readToggleState(root, /grounding with google maps|google maps/i),
      urlContext: readToggleState(root, /url context|browse the url/i),
      codeExecution: readToggleState(root, /code execution/i),
      functionCalling: readToggleState(root, /function calling/i),
      structuredOutput: readToggleState(root, /structured\s*output|sortie\s*structur/i),
      thinking: readToggleState(root, /\bthinking\b/i),
    };
    const domThinking = readThinkingLevelDom(root);

    const domTok = readDomTokenCount(root);
    const totalTokens = Number(ext.totalTokens || 0) || (domTok ? domTok.totalTokens : 0);
    const contextWindow = Number(ext.contextWindow || 0) || (domTok ? domTok.contextWindow : DEFAULT_CONTEXT_WINDOW) || DEFAULT_CONTEXT_WINDOW;
    const contextPct = totalTokens > 0 ? Math.round((totalTokens / contextWindow) * 1000) / 10 : 0;

    return {
      surface: detectAiStudioSurface(typeof location !== 'undefined' ? location.href : ''),
      model: model || 'unknown',
      profile: ext.activeProfileId || '',
      thinkingLevel: domThinking || ext.currentThinkingLevel || 'high',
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

    const wantsAnyTool = ['googleSearch', 'googleMaps', 'urlContext', 'codeExecution', 'functionCalling', 'structuredOutput']
      .some(k => typeof p[k] === 'boolean') || Boolean(p.structuredOutputSchema);
    if (wantsAnyTool) {
      await ensureToolsSectionOpen(root);
    }

    const toolSpecs = [
      ['googleSearch', 'Google Search', /grounding with google search|google search/i],
      ['googleMaps', 'Google Maps', /grounding with google maps|google maps/i],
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

    if (p.structuredOutputSchema) {
      const sRes = await setStructuredOutputSchemaDom(root, p.structuredOutputSchema);
      if (sRes.ok) applied.push('Structured Output schema');
      else skipped.push('Structured Output schema');
    }

    if (typeof p.searchSource === 'string' && p.searchSource.trim()) {
      await ensureToolsSectionOpen(root);
      await setToggleStateHuman(root, /grounding with google search|google search/i, true);
      await bgSleep(160);
      const srcRes = await setSelectSettingDom(root, /grounding.*source|\bsource\b/i, p.searchSource.trim());
      if (srcRes.found && srcRes.value) applied.push(`Search source: ${srcRes.value}`);
      else skipped.push('Search source');
    }

    if (typeof p.safetySettings === 'string' && p.safetySettings.trim()) {
      const safRes = await setSafetySettingsDom(root, p.safetySettings.trim());
      if (safRes.ok) applied.push(`Safety settings: ${safRes.level}`);
      else skipped.push('Safety settings');
    }

    let nextThinking = '';
    if (p.thinking != null || typeof p.thinkingBudget === 'number') {
      const lvl = p.thinking != null ? normalizeThinkingLevelName(p.thinking) : 'high';
      const defaultBudget = lvl === 'off' ? 0 : lvl === 'minimal' ? 512 : lvl === 'low' ? 2048 : lvl === 'xhigh' ? 32768 : lvl === 'high' ? 24576 : 10240;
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

    if (typeof p.aspectRatio === 'string' && p.aspectRatio.trim()) {
      const arRes = await setSelectSettingDom(root, /aspect\s*ratio|format|rapport/i, p.aspectRatio.trim());
      if (arRes.found && arRes.value) applied.push(`Aspect ratio: ${arRes.value}`);
      else skipped.push('Aspect ratio');
    }

    if (typeof p.imageSize === 'string' && p.imageSize.trim()) {
      const szRes = await setSelectSettingDom(root, /image\s*size|output\s*resolution|resolution|taille/i, p.imageSize.trim());
      if (szRes.found && szRes.value) applied.push(`Image size: ${szRes.value}`);
      else skipped.push('Image size');
    }

    if (Array.isArray(p.stopSequences) && p.stopSequences.length) {
      const ssRes = await addStopSequencesDom(root, p.stopSequences);
      if (ssRes.found && ssRes.added.length) applied.push(`Stop sequences: ${ssRes.added.join(', ')}`);
      else skipped.push('Stop sequences');
    }

    let appliedOutput = 0;
    if (p.outputLength != null) {
      const curState = readRunSettingsStateDom(root, {});
      if (isMediaOnlyModelName(p.model || curState.model)) {
        skipped.push('Output length (unsupported on media/Nano Banana models)');
      } else {
        const rawOutStr = String(p.outputLength).trim().toLowerCase();
        const desiredOut = (rawOutStr === 'max' || rawOutStr === 'long_decode' || rawOutStr === '1m')
          ? rawOutStr
          : Number(p.outputLength);
        const oRes = await setOutputLengthDom(root, desiredOut);
        if (oRes.found) {
          appliedOutput = oRes.value;
          applied.push(`Output: ${oRes.value}${oRes.clamped ? ' (max)' : ''}`);
        } else {
          skipped.push('Output length');
        }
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
      } else if (mRes.found && mRes.model) {
        applied.push(`Model: ${mRes.model} (active)`);
      }
    }

    // 2. Toggle native tools in Run Settings panel
    const toggles = [
      ['Google Search', /grounding with google search|google search/i, profile.googleSearch],
      ['Google Maps', /grounding with google maps|google maps/i, profile.googleMaps],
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

    // 5. Output length (omitted for Nano Banana / media-only profiles)
    let appliedOutput = 0;
    if (profile.maxOutputTokens !== null && (typeof profile.maxOutputTokens === 'number' || profile.maxOutputTokens === 'max')) {
      const oRes = await setOutputLengthDom(root, profile.maxOutputTokens);
      if (oRes.found) {
        appliedOutput = oRes.value;
        applied.push(`Output: ${oRes.value}${oRes.clamped ? ' (max)' : ''}`);
      } else {
        skipped.push('Output length');
      }
    }

    return {
      ok: applied.length > 0 || skipped.length === 0,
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
    if (action === 'reset_settings') {
      await ensureRunSettingsPanelOpen(root);
      const btn = root.querySelector('#resetSettingsBtn') || [...root.querySelectorAll('button:not([disabled])')].filter(el => !el.closest('#rebound-aistudio-host') && isVisible(el)).find(b => /reset\s*default\s*settings|r[e\u00e9]initialiser/i.test(`${b.getAttribute('aria-label') || ''} ${b.getAttribute('mattooltip') || ''} ${b.textContent || ''}`));
      if (!btn) return { ok: false, action, error: 'Reset default settings button not found.' };
      await humanClick(btn);
      await bgSleep(220);
      return { ok: true, action };
    }
    if (action === 'get_code') {
      return getCodeSnippetDom(root);
    }
    if (action === 'make_app') {
      const btn = [...root.querySelectorAll('button:not([disabled])')].filter(el => !el.closest('#rebound-aistudio-host') && isVisible(el)).find(b => /make\s*this\s*an\s*app|cr[e\u00e9]er\s*une\s*app/i.test(`${b.getAttribute('aria-label') || ''} ${b.getAttribute('mattooltip') || ''} ${b.textContent || ''}`));
      if (!btn) return { ok: false, action, error: '"Make this an app" button not found.' };
      await humanClick(btn);
      await bgSleep(260);
      return { ok: true, action };
    }
    if (action === 'set_title') {
      return setPromptTitleDom(root, a.title || a.target || '', a.description || '');
    }
    if (action === 'attach_youtube') {
      return attachYoutubeUrlDom(root, a.url || a.target || '');
    }
    if (action === 'open_tools_menu') {
      const btn = [...root.querySelectorAll('button:not([disabled])')].filter(el => !el.closest('#rebound-aistudio-host') && isVisible(el)).find(b => /open\s*tools\s*menu|tools\s*enabled/i.test(`${b.getAttribute('aria-label') || ''} ${b.getAttribute('mattooltip') || ''} ${b.textContent || ''}`));
      if (!btn) return { ok: false, action, error: 'Composer tools menu button not found.' };
      await humanClick(btn);
      await bgSleep(220);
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

    const expectedOrigin = (window.location && window.location.origin) ? window.location.origin : '';
    if (typeof window.addEventListener === 'function') {
      window.addEventListener('message', ev => {
        if (!ev || ev.source !== window || !ev.data || ev.data.__reboundTelemetryBridge !== 1) return;
        if (expectedOrigin && ev.origin && ev.origin !== expectedOrigin) return;
        emitFromRaw(ev.data.rawText);
      });
    }

    // In MV3 Extension mode, telemetry-main.js runs in the MAIN world and bridges via postMessage;
    // installing an isolated-world window.fetch hook would be dead code.
    const isMv3IsolatedWorld = typeof chrome !== 'undefined' && Boolean(chrome && chrome.runtime && chrome.runtime.id);
    if (isMv3IsolatedWorld || typeof window.fetch !== 'function' || window.__reboundTelemetryMainInstalled) return true;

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

  // ---- 8. Transient Error Auto-Recovery, Rerun, Branching, DOM Compaction & Generated Media Extraction ----

  // The banners AI Studio writes in place of an answer. Without an error marker in the page, every sentence of the
  // turn must be one of them: an answer that only talks about an outage is never relaunched.
  const BANNER_SENTENCE_RE = new RegExp(
    '^(?:error\\W+)?(?:\\d{3}\\W+)?(?:the\\s+|this\\s+)?(?:' + [
      "model\\s+isn['\u2019]t\\s+available(?:\\s+right\\s+now)?",
      'model\\s+is\\s+(?:currently\\s+|temporarily\\s+)?(?:unavailable|overloaded)',
      '(?:service|model)\\s+(?:is\\s+)?(?:currently\\s+|temporarily\\s+)?(?:unavailable|overloaded)',
      'temporarily\\s+unavailable|currently\\s+overloaded',
      '(?:daily\\s+)?(?:quota|limit)\\s+(?:exceeded|reached)|daily\\s+(?:limit|quota)',
      'resource\\s+(?:has\\s+been\\s+)?exhausted|rate\\s+limit\\s+(?:exceeded|reached)|too\\s+many\\s+requests',
      "you(?:['\u2019]ve|\\s+have)?\\s+(?:exceeded|reached)\\s+your\\s+[\\w\\s]{0,30}(?:quota|limit)",
      'an\\s+internal\\s+error\\s+(?:has\\s+)?occurred|une\\s+erreur\\s+interne\\s+est\\s+survenue',
      'failed\\s+to\\s+(?:generate\\s+content|run\\s+prompt)|unable\\s+to\\s+process\\s+your\\s+request',
      'network\\s+error|something\\s+went\\s+wrong',
      'please\\s+(?:wait|try|retry|check)\\b.*|(?:wait|try|retry)\\s+[\\w\\s]*(?:again|later|minute)[\\w\\s]*|r[e\u00e9]essayez\\b.*',
    ].join('|') + ')(?:\\s*[:(].*|,\\s*(?:please|try|wait)\\b.*)?$', 'i');

  function isErrorBannerText(txt) {
    const sentences = String(txt || '')
      .replace(/^(?:model\s+)?\d{1,2}:\d{2}(?:\s*[ap]\.?m\.?)?\s+/i, '')
      .split(/[.!]+(?:\s+|$)/)
      .map(s => s.trim())
      .filter(Boolean);
    return sentences.length > 0 && sentences.every(s => BANNER_SENTENCE_RE.test(s));
  }

  /**
   * Detects AI Studio transient/availability/quota turn errors such as:
   * "Model isn't available right now. Please wait a minute and try again."
   * Strictly guards against false positives on normal long model replies or tool calls.
   */
  function detectTransientTurnError(turnTextOrEl, notices) {
    const flat = s => String(s || '').replace(/\s+/g, ' ').trim();
    let rawText = '';
    let markerText = '';
    let hasErrorMarker = false;
    if (typeof turnTextOrEl === 'string') {
      rawText = turnTextOrEl;
    } else if (turnTextOrEl && typeof turnTextOrEl === 'object') {
      rawText = String(turnTextOrEl.textContent || '');
      if (typeof turnTextOrEl.querySelector === 'function') {
        const marker = turnTextOrEl.querySelector(
          '.error, [class*="error"], [role="alert"], mat-icon[data-mat-icon-name*="error" i], .model-error, ms-error-message'
        );
        markerText = flat(marker && marker.textContent);
        // On a long answer, a class named "error" (code colors, formulas) only vouches for its own text.
        hasErrorMarker = Boolean(marker) && flat(rawText).length <= 420;
      }
      if (!hasErrorMarker && typeof turnTextOrEl.cloneNode === 'function') {
        // Button and icon labels are not part of the answer.
        const clone = turnTextOrEl.cloneNode(true);
        clone.querySelectorAll('button, mat-icon, .material-symbols-outlined, .material-icons, .google-symbols, .turn-footer, ms-turn-actions').forEach(n => n.remove());
        rawText = String(clone.textContent || '');
      }
    }
    const clean = flat(rawText);
    const noticeList = Array.isArray(notices) ? notices.map(s => String(s || '').trim()).filter(Boolean) : [];
    const combinedNotices = noticeList.join(' | ');

    // Never classify a real tool call or long multi-paragraph answer as a transient error turn.
    if (clean.includes('<rebound_call') || clean.includes('```')) {
      return { matched: false, kind: '', reason: '', waitSec: 0 };
    }

    const inspectText = (txt, fromNotice) => {
      if (!txt) return null;
      const trustedErrorSource = Boolean(fromNotice || hasErrorMarker);
      // Short error-shaped turn (or explicit error DOM marker / snackbar notice)
      if (!trustedErrorSource && txt.length > 420) return null;
      // Without a DOM error marker or snackbar notice, ignore conversational prose/explanations that merely discuss HTTP codes or errors.
      const looksConversational = !trustedErrorSource && !isErrorBannerText(txt);
      if (/(?:quota\s*exceeded|daily\s*(?:limit|quota)|resource\s*exhausted|rate\s*limit\s*(?:exceeded|reached)|too\s*many\s*requests|exceeded\s+your\s+current\s+quota)/i.test(txt) && !looksConversational) {
        return { matched: true, kind: 'quota', reason: txt.slice(0, 140), waitSec: 12 };
      }
      if (trustedErrorSource && /\b429\b/.test(txt)) {
        return { matched: true, kind: 'quota', reason: txt.slice(0, 140), waitSec: 12 };
      }
      if (/(?:model\s+isn['\u2019]t\s+available\s+right\s+now|model\s+is\s+(?:currently\s+)?(?:unavailable|overloaded)|please\s+wait\s+a\s+minute\s+and\s+try\s+again|temporarily\s+unavailable|service\s+unavailable|currently\s+overloaded)/i.test(txt) && !looksConversational) {
        const waitSec = /wait\s+a\s+minute/i.test(txt) ? 45 : 25;
        return { matched: true, kind: 'unavailable', reason: txt.slice(0, 140), waitSec };
      }
      if (trustedErrorSource && /(?:\b503\b|high\s+demand)/i.test(txt)) {
        return { matched: true, kind: 'unavailable', reason: txt.slice(0, 140), waitSec: 25 };
      }
      if (/(?:an\s+internal\s+error\s+has\s+occurred|failed\s+to\s+generate\s+content|failed\s+to\s+run\s+prompt|unable\s+to\s+process\s+your\s+request|network\s+error.*try\s+again|une\s+erreur\s+interne\s+est\s+survenue)/i.test(txt) && !looksConversational) {
        return { matched: true, kind: 'transient', reason: txt.slice(0, 140), waitSec: 15 };
      }
      if (trustedErrorSource && /something\s+went\s+wrong/i.test(txt)) {
        return { matched: true, kind: 'transient', reason: txt.slice(0, 140), waitSec: 15 };
      }
      return null;
    };

    const hitTurn = inspectText(clean, false) || inspectText(markerText, false);
    if (hitTurn) return hitTurn;
    // Only fall back to toast/snackbar notices when the latest model turn has no text (failed before streaming): a
    // short answer is an answer, even while an old notice is still displayed.
    if (combinedNotices && !/\p{L}{2,}[^\p{L}]+\p{L}{2,}/u.test(clean)) {
      const hitNotice = inspectText(combinedNotices, true);
      if (hitNotice) return hitNotice;
    }
    return { matched: false, kind: '', reason: '', waitSec: 0 };
  }

  function normalizeModelMatchKey(name) {
    return String(name || '')
      .toLowerCase()
      .replace(/[^a-z0-9.]+/g, ' ')
      .trim();
  }

  function pickNextFallbackModel(activeModel, triedModels, customChain) {
    const chain = (Array.isArray(customChain) && customChain.length)
      ? customChain.map(s => String(s || '').trim()).filter(Boolean)
      : SAFE_MODEL_FALLBACK_CHAIN;
    const curNorm = normalizeModelMatchKey(activeModel);
    const tried = new Set((Array.isArray(triedModels) ? triedModels : []).map(normalizeModelMatchKey));
    for (const candidate of chain) {
      const cNorm = normalizeModelMatchKey(candidate);
      if (!cNorm || tried.has(cNorm)) continue;
      if (curNorm && (curNorm === cNorm || curNorm.includes(cNorm) || cNorm.includes(curNorm))) {
        continue;
      }
      return candidate;
    }
    return '';
  }

  /**
   * Finds the "Rerun this turn" / "Retry" button inside a failed model turn (e.g. sparkle/refresh icon button).
   */
  function findTurnRerunButton(turnEl, doc) {
    if (!turnEl || typeof turnEl.querySelectorAll !== 'function') return null;
    const isEnabledBtn = b => b && isVisible(b) && !b.disabled && b.getAttribute('aria-disabled') !== 'true';
    const btns = [...turnEl.querySelectorAll('button, [role="button"]')].filter(isEnabledBtn);
    // 1. Explicit aria-label / mattooltip / title match ("Rerun this turn", "Retry", "Regenerate")
    for (const b of btns) {
      const meta = `${b.getAttribute('aria-label') || ''} ${b.getAttribute('mattooltip') || ''} ${b.getAttribute('title') || ''} ${b.textContent || ''}`;
      if (/\b(edit|modifier|delete|supprimer|copy|copier|more|options|thumbs|feedback)\b/i.test(meta)) continue;
      if (/\b(rerun|re-run|retry|regenerate|r[e\u00e9]ex[e\u00e9]cuter|r[e\u00e9]essayer|relancer)\b/i.test(meta)) {
        return b;
      }
    }
    // 2. Sparkle / refresh icon button in the turn footer/action bar (next to edit pencil & 3-dots menu)
    for (const b of btns) {
      const iconEl = b.querySelector('mat-icon, .material-symbols-outlined, .material-icons, .google-symbols');
      const iconTxt = (iconEl && iconEl.textContent || '').trim().toLowerCase();
      if (/^(spark|auto_awesome|refresh|replay|restart_alt|autorenew|cached)$/.test(iconTxt)) {
        return b;
      }
    }
    // 3. Fallback: previous sibling turn (user turn) sometimes owns the Rerun button in older AI Studio layouts
    const prev = turnEl.previousElementSibling;
    if (prev && typeof prev.querySelectorAll === 'function' && prev !== doc) {
      const prevBtns = [...prev.querySelectorAll('button, [role="button"]')].filter(isEnabledBtn);
      for (const b of prevBtns) {
        const meta = `${b.getAttribute('aria-label') || ''} ${b.getAttribute('mattooltip') || ''} ${b.getAttribute('title') || ''}`;
        if (/\b(rerun|re-run|retry|regenerate)\b/i.test(meta)) return b;
      }
    }
    return null;
  }

  async function branchFromTurnDom(doc, turnEl) {
    const root = doc || document;
    if (!turnEl || typeof turnEl.querySelectorAll !== 'function') {
      return { ok: false, error: 'Target turn not found for branching.' };
    }
    const moreBtn = [...turnEl.querySelectorAll('button:not([disabled]), [role="button"]')].filter(isVisible).find(b => {
      const meta = `${b.getAttribute('aria-label') || ''} ${b.getAttribute('mattooltip') || ''} ${b.textContent || ''}`;
      return /\b(more|options|menu|plus)\b/i.test(meta) || /more_vert|more_horiz/i.test(meta);
    });
    if (!moreBtn) {
      return { ok: false, error: 'Turn options menu button not found.' };
    }
    await humanClick(moreBtn);
    await bgSleep(220);
    const menuItems = [...root.querySelectorAll('.cdk-overlay-pane [role="menuitem"], .cdk-overlay-pane button')].filter(isVisible);
    const branchBtn = menuItems.find(it => /branch\s*from\s*here|dupliquer|cr[e\u00e9]er\s*une\s*branche/i.test(`${it.getAttribute('aria-label') || ''} ${it.textContent || ''}`));
    if (!branchBtn) {
      await humanPressKey('Escape');
      return { ok: false, error: '"Branch from here" menu item not found.' };
    }
    await humanClick(branchBtn);
    await bgSleep(240);
    return { ok: true, action: 'branch_from_turn' };
  }

  async function setSafetySettingsDom(doc, levelInput) {
    const root = doc || document;
    const raw = String(levelInput || '').trim().toLowerCase().replace(/[\s-]+/g, '_');
    if (!raw) return { ok: false, level: '', error: 'Missing safetySettings level.' };
    await ensureRunSettingsPanelOpen(root);
    await ensureAdvancedSettingsOpen(root);
    const scope = findRunSettingsPanel(root) || root;
    const editBtn = [...scope.querySelectorAll('button:not([disabled])')].filter(el => !el.closest('#rebound-aistudio-host') && isVisible(el)).find(b => {
      const meta = `${b.getAttribute('aria-label') || ''} ${b.getAttribute('mattooltip') || ''} ${b.textContent || ''}`;
      return /edit\s*safety\s*settings|safety\s*settings/i.test(meta);
    });
    if (!editBtn) return { ok: false, level: raw, error: 'Edit safety settings button not found.' };
    await humanClick(editBtn);
    await bgSleep(260);
    const dialog = root.querySelector('mat-dialog-container, [role="dialog"]');
    if (!dialog || !isVisible(dialog)) {
      return { ok: false, level: raw, error: 'Safety settings dialog did not open.' };
    }
    const sliderValMap = {
      off: 0, block_none: 0,
      block_only_high: 1,
      block_medium_and_above: 2, default: 2,
      block_low_and_above: 3,
    };
    const labelMap = {
      off: /off|block\s*none|aucun/i,
      block_none: /off|block\s*none|aucun/i,
      block_only_high: /block\s*(?:few|only\s*high)|[e\u00e9]lev/i,
      block_medium_and_above: /block\s*(?:some|medium)|moyen/i,
      default: /block\s*(?:some|medium)|default/i,
      block_low_and_above: /block\s*(?:most|low)|faible/i,
    };
    let adjusted = 0;
    const sliders = [...dialog.querySelectorAll('input[type="range"], mat-slider input')].filter(isVisible);
    if (sliders.length && raw in sliderValMap) {
      const targetNum = sliderValMap[raw];
      for (const s of sliders) {
        const min = Number(s.min || 0);
        const max = Number(s.max || 3);
        const val = Math.max(min, Math.min(max, targetNum));
        setNativeInputElValue(s, String(val));
        adjusted += 1;
      }
    }
    const selects = [...dialog.querySelectorAll('mat-select, select')].filter(isVisible);
    const wantRe = labelMap[raw] || new RegExp(raw.replace(/_/g, '\\s*'), 'i');
    for (const sel of selects) {
      if (sel.tagName === 'SELECT') {
        const opt = [...sel.options].find(o => wantRe.test(`${o.value} ${o.textContent || ''}`));
        if (opt) {
          sel.value = opt.value;
          sel.dispatchEvent(new Event('change', { bubbles: true }));
          adjusted += 1;
        }
      } else {
        await humanClick(sel);
        await bgSleep(160);
        const opts = [...root.querySelectorAll('.cdk-overlay-pane mat-option, .cdk-overlay-pane [role="option"]')].filter(isVisible);
        const hit = opts.find(o => wantRe.test((o.textContent || '').trim()));
        if (hit) {
          await humanClick(hit);
          await bgSleep(100);
          adjusted += 1;
        } else {
          await humanPressKey('Escape');
        }
      }
    }
    const closeBtn = [...dialog.querySelectorAll('button:not([disabled])')].filter(isVisible).find(b => /\b(save|apply|done|close|enregistrer|fermer)\b/i.test(`${b.getAttribute('aria-label') || ''} ${b.textContent || ''}`));
    if (closeBtn) {
      await humanClick(closeBtn);
      await bgSleep(180);
    } else {
      await humanPressKey('Escape');
    }
    return { ok: adjusted > 0, level: raw, adjusted };
  }

  async function deleteTurnDom(doc, turnEl) {
    const root = doc || document;
    if (!turnEl || typeof turnEl.querySelectorAll !== 'function') {
      return { ok: false, error: 'Target turn not found for deletion.' };
    }
    const moreBtn = [...turnEl.querySelectorAll('button:not([disabled]), [role="button"]')].filter(isVisible).find(b => {
      const meta = `${b.getAttribute('aria-label') || ''} ${b.getAttribute('mattooltip') || ''} ${b.textContent || ''}`;
      return /\b(open\s*options|more|options|menu|plus)\b/i.test(meta) || /more_vert|more_horiz/i.test(meta);
    });
    if (!moreBtn) return { ok: false, error: 'Turn options menu button not found.' };
    await humanClick(moreBtn);
    await bgSleep(220);
    const menuItems = [...root.querySelectorAll('.cdk-overlay-pane [role="menuitem"], .cdk-overlay-pane button')].filter(isVisible);
    const delBtn = menuItems.find(it => /\b(delete|remove|supprimer)\b/i.test(`${it.getAttribute('aria-label') || ''} ${it.textContent || ''}`));
    if (!delBtn) {
      await humanPressKey('Escape');
      return { ok: false, error: '"Delete" menu item not found.' };
    }
    await humanClick(delBtn);
    await bgSleep(220);
    const confirmBtn = [...root.querySelectorAll('mat-dialog-container button:not([disabled])')].filter(isVisible).find(b => /\b(delete|confirm|supprimer)\b/i.test(`${b.getAttribute('aria-label') || ''} ${b.textContent || ''}`));
    if (confirmBtn) {
      await humanClick(confirmBtn);
      await bgSleep(180);
    }
    return { ok: true, action: 'delete_turn' };
  }

  async function editTurnDom(doc, turnEl, newText) {
    if (!turnEl || typeof turnEl.querySelectorAll !== 'function') {
      return { ok: false, error: 'Target turn not found for editing.' };
    }
    const replacement = String(newText || '');
    const editBtn = [...turnEl.querySelectorAll('button:not([disabled]), [role="button"]')].filter(isVisible).find(b => {
      const meta = `${b.getAttribute('aria-label') || ''} ${b.getAttribute('mattooltip') || ''} ${b.textContent || ''}`;
      return /\b(edit|modifier)\b/i.test(meta) || /^edit$/i.test((b.querySelector('mat-icon, .material-symbols-outlined')?.textContent || '').trim());
    });
    if (!editBtn) return { ok: false, error: 'Turn Edit button not found.' };
    await humanClick(editBtn);
    await bgSleep(220);
    const ta = turnEl.querySelector('textarea, [contenteditable="true"]');
    if (!ta || !isVisible(ta)) return { ok: false, error: 'Turn editor textarea not found.' };
    if (ta.tagName === 'TEXTAREA') {
      const proto = typeof window !== 'undefined' && window.HTMLTextAreaElement && window.HTMLTextAreaElement.prototype;
      const desc = proto && Object.getOwnPropertyDescriptor(proto, 'value');
      if (desc && desc.set) desc.set.call(ta, replacement);
      else ta.value = replacement;
    } else {
      ta.textContent = replacement;
    }
    ta.dispatchEvent(new Event('input', { bubbles: true }));
    ta.dispatchEvent(new Event('change', { bubbles: true }));
    await bgSleep(140);
    const doneBtn = [...turnEl.querySelectorAll('button:not([disabled])')].filter(isVisible).find(b => {
      const meta = `${b.getAttribute('aria-label') || ''} ${b.getAttribute('mattooltip') || ''} ${b.textContent || ''}`;
      return /\b(stop\s*editing|done|save|terminer|enregistrer|check)\b/i.test(meta);
    });
    if (doneBtn) await humanClick(doneBtn);
    else await humanPressKey('Escape');
    await bgSleep(160);
    return { ok: true, action: 'edit_turn', length: replacement.length };
  }

  async function getCodeSnippetDom(doc) {
    const root = doc || document;
    const btn = root.querySelector('#getCodeBtn') || [...root.querySelectorAll('button:not([disabled])')].filter(el => !el.closest('#rebound-aistudio-host') && isVisible(el)).find(b => /\bget\s*code\b/i.test(`${b.getAttribute('aria-label') || ''} ${b.textContent || ''}`));
    if (!btn) return { ok: false, action: 'get_code', error: '"Get code" button not found.' };
    await humanClick(btn);
    await bgSleep(340);
    const dialog = root.querySelector('mat-dialog-container, [role="dialog"]');
    let code = '';
    if (dialog) {
      const codeEl = dialog.querySelector('pre code, pre, code, textarea');
      if (codeEl) code = String(codeEl.value || codeEl.textContent || '').trim();
    }
    await humanPressKey('Escape');
    await bgSleep(120);
    return { ok: Boolean(code), action: 'get_code', code: code.slice(0, 24000), error: code ? '' : 'Code snippet dialog empty.' };
  }

  async function setPromptTitleDom(doc, title, description) {
    const root = doc || document;
    const cleanTitle = String(title || '').trim();
    if (!cleanTitle) return { ok: false, action: 'set_title', error: 'Missing "title" argument.' };
    const btn = [...root.querySelectorAll('button:not([disabled])')].filter(el => !el.closest('#rebound-aistudio-host') && isVisible(el)).find(b => /edit\s*prompt\s*title|rename\s*prompt/i.test(`${b.getAttribute('aria-label') || ''} ${b.getAttribute('mattooltip') || ''} ${b.textContent || ''}`));
    if (!btn) return { ok: false, action: 'set_title', error: 'Edit prompt title button not found.' };
    await humanClick(btn);
    await bgSleep(260);
    const dialog = root.querySelector('mat-dialog-container, [role="dialog"]') || root;
    const titleInp = [...dialog.querySelectorAll('input[type="text"], input:not([type])')].find(isVisible);
    if (!titleInp) {
      await humanPressKey('Escape');
      return { ok: false, action: 'set_title', error: 'Prompt title input not found.' };
    }
    setNativeInputElValue(titleInp, cleanTitle);
    const cleanDesc = String(description || '').trim();
    if (cleanDesc) {
      const descTa = dialog.querySelector('textarea');
      if (descTa && isVisible(descTa)) {
        const proto = typeof window !== 'undefined' && window.HTMLTextAreaElement && window.HTMLTextAreaElement.prototype;
        const desc = proto && Object.getOwnPropertyDescriptor(proto, 'value');
        if (desc && desc.set) desc.set.call(descTa, cleanDesc);
        else descTa.value = cleanDesc;
        descTa.dispatchEvent(new Event('input', { bubbles: true }));
        descTa.dispatchEvent(new Event('change', { bubbles: true }));
      }
    }
    await bgSleep(140);
    const saveBtn = [...dialog.querySelectorAll('button:not([disabled])')].filter(isVisible).find(b => /\b(save|apply|done|enregistrer)\b/i.test(`${b.getAttribute('aria-label') || ''} ${b.textContent || ''}`));
    if (saveBtn) {
      await humanClick(saveBtn);
      await bgSleep(180);
    } else {
      await humanPressKey('Enter', {}, titleInp);
    }
    return { ok: true, action: 'set_title', title: cleanTitle };
  }

  async function attachYoutubeUrlDom(doc, url) {
    const root = doc || document;
    const cleanUrl = String(url || '').trim();
    if (!/^https?:\/\/(?:www\.|m\.)?(?:youtube\.com|youtu\.be)\//i.test(cleanUrl)) {
      return { ok: false, action: 'attach_youtube', error: 'Valid YouTube URL required.' };
    }
    const plusBtn = [...root.querySelectorAll('button:not([disabled])')].filter(el => !el.closest('#rebound-aistudio-host') && isVisible(el)).find(b => /insert\s*images|add\s*media|attach|upload/i.test(`${b.getAttribute('aria-label') || ''} ${b.getAttribute('mattooltip') || ''}`));
    if (!plusBtn) return { ok: false, action: 'attach_youtube', error: 'Composer insert media (+) button not found.' };
    await humanClick(plusBtn);
    await bgSleep(220);
    const ytItem = [...root.querySelectorAll('.cdk-overlay-pane [role="menuitem"], .cdk-overlay-pane button')].filter(isVisible).find(it => /youtube/i.test(`${it.getAttribute('aria-label') || ''} ${it.textContent || ''}`));
    if (!ytItem) {
      await humanPressKey('Escape');
      return { ok: false, action: 'attach_youtube', error: 'YouTube Video option not found in insert menu.' };
    }
    await humanClick(ytItem);
    await bgSleep(240);
    const dialog = root.querySelector('mat-dialog-container, [role="dialog"]') || root;
    const inp = [...dialog.querySelectorAll('input[type="url"], input[type="text"], input:not([type])')].find(isVisible);
    if (!inp) {
      await humanPressKey('Escape');
      return { ok: false, action: 'attach_youtube', error: 'YouTube URL input not found.' };
    }
    setNativeInputElValue(inp, cleanUrl);
    await bgSleep(140);
    const okBtn = [...dialog.querySelectorAll('button:not([disabled])')].filter(isVisible).find(b => /\b(save|add|insert|done|ok|ajouter)\b/i.test(`${b.getAttribute('aria-label') || ''} ${b.textContent || ''}`));
    if (okBtn) await humanClick(okBtn);
    else await humanPressKey('Enter', {}, inp);
    await bgSleep(200);
    return { ok: true, action: 'attach_youtube', url: cleanUrl };
  }

  /**
   * Real DOM context compaction: edits older oversized <rebound_results> user turns (never touching the last 2 turns)
   * to replace raw multi-kilobyte dumps with compact summaries. Only runs when explicitly requested (applyToDom=true)
   * because editing past turns invalidates Gemini 4's implicit prefix cache from that turn onward.
   */
  async function compactOldTurnsInDom(doc, opts) {
    const root = doc || document;
    const minChars = Math.max(2000, Number(opts && opts.minChars) || 12000);
    const keepTail = Math.max(2, Number(opts && opts.keepTail) || 4);
    const allTurns = [...root.querySelectorAll('ms-chat-turn, .chat-turn-container')].filter(el => el && el.isConnected && !el.closest('#rebound-aistudio-host'));
    if (allTurns.length <= keepTail) {
      return { ok: true, compactedCount: 0, charsSaved: 0, note: 'Too few turns to compact.' };
    }
    const candidates = allTurns.slice(0, allTurns.length - keepTail);
    let compactedCount = 0;
    let charsSaved = 0;
    for (const turn of candidates) {
      const txt = String(turn.textContent || '');
      if (!txt.includes('<rebound_results') || txt.includes('compacted="true"') || txt.length < minChars) continue;
      const editBtn = [...turn.querySelectorAll('button:not([disabled]), [role="button"]')].filter(isVisible).find(b => {
        const meta = `${b.getAttribute('aria-label') || ''} ${b.getAttribute('mattooltip') || ''} ${b.textContent || ''}`;
        return /\b(edit|modifier)\b/i.test(meta) || /^edit$/i.test((b.querySelector('mat-icon, .material-symbols-outlined')?.textContent || '').trim());
      });
      if (!editBtn) continue;
      await humanClick(editBtn);
      await bgSleep(220);
      const ta = turn.querySelector('textarea, [contenteditable="true"]');
      if (!ta || !isVisible(ta)) continue;
      const origVal = ta.tagName === 'TEXTAREA' ? String(ta.value || '') : String(ta.textContent || '');
      if (!origVal.includes('<rebound_results') || origVal.length < minChars) {
        await humanPressKey('Escape');
        await bgSleep(120);
        continue;
      }
      const compacted = compactOldToolResultsText(origVal);
      if (compacted.length >= origVal.length) {
        await humanPressKey('Escape');
        await bgSleep(120);
        continue;
      }
      if (ta.tagName === 'TEXTAREA') {
        const proto = typeof window !== 'undefined' && window.HTMLTextAreaElement && window.HTMLTextAreaElement.prototype;
        const desc = proto && Object.getOwnPropertyDescriptor(proto, 'value');
        if (desc && desc.set) desc.set.call(ta, compacted);
        else ta.value = compacted;
      } else {
        ta.textContent = compacted;
      }
      ta.dispatchEvent(new Event('input', { bubbles: true }));
      ta.dispatchEvent(new Event('change', { bubbles: true }));
      await bgSleep(140);
      const stopEditBtn = [...turn.querySelectorAll('button:not([disabled])')].filter(isVisible).find(b => {
        const meta = `${b.getAttribute('aria-label') || ''} ${b.getAttribute('mattooltip') || ''} ${b.textContent || ''}`;
        return /\b(stop\s*editing|done|save|terminer|enregistrer|check)\b/i.test(meta);
      });
      if (stopEditBtn) {
        await humanClick(stopEditBtn);
      } else {
        await humanPressKey('Escape');
      }
      await bgSleep(180);
      compactedCount += 1;
      charsSaved += (origVal.length - compacted.length);
      if (compactedCount >= 6) break;
    }
    return { ok: true, compactedCount, charsSaved };
  }

  function blobToBase64(blob) {
    return new Promise((resolve, reject) => {
      if (typeof FileReader !== 'function') return reject(new Error('FileReader unavailable'));
      const reader = new FileReader();
      reader.onload = () => {
        const res = String(reader.result || '');
        const idx = res.indexOf(',');
        resolve(idx !== -1 ? res.slice(idx + 1) : res);
      };
      reader.onerror = () => reject(new Error('Failed to read media blob'));
      reader.readAsDataURL(blob);
    });
  }

  function extForMediaMime(mime) {
    const m = String(mime || '').toLowerCase().split(';')[0].trim();
    const map = {
      'image/png': 'png',
      'image/jpeg': 'jpg',
      'image/webp': 'webp',
      'image/gif': 'gif',
      'image/svg+xml': 'svg',
      'audio/wav': 'wav',
      'audio/mpeg': 'mp3',
      'audio/mp3': 'mp3',
      'audio/ogg': 'ogg',
      'audio/webm': 'webm',
      'video/mp4': 'mp4',
      'video/webm': 'webm',
    };
    return map[m] || 'bin';
  }

  /**
   * Extracts generated images (PNG/JPEG/WebP), inline SVGs (Nano Banana 3 SVG layering),
   * audio (WAV/MP3 from TTS / Lyria), and video (MP4 from Omni) from a model turn DOM node.
   */
  async function extractGeneratedMediaFromTurnDom(turnEl, opts) {
    if (!turnEl || typeof turnEl.querySelectorAll !== 'function') return [];
    const prefix = String((opts && opts.filenamePrefix) || 'aistudio-asset').replace(/[^a-zA-Z0-9_-]+/g, '-').replace(/^-|-$/g, '') || 'aistudio-asset';
    const items = [];
    const seenUrls = new Set();
    let seq = 1;

    const pushFromSrc = async (src, fallbackMime, kind) => {
      const s = String(src || '').trim();
      if (!s || seenUrls.has(s)) return;
      seenUrls.add(s);
      if (s.startsWith('data:')) {
        const m = s.match(/^data:([^;,]+)(?:;charset=[^;,]+)?;base64,([\s\S]+)$/i);
        if (!m) return;
        const mimeType = m[1].toLowerCase();
        const ext = extForMediaMime(mimeType);
        items.push({
          kind,
          mimeType,
          filename: `${prefix}-${seq++}.${ext}`,
          data: m[2].replace(/\s+/g, ''),
        });
        return;
      }
      if (typeof fetch !== 'function') return;
      try {
        const resp = await fetch(s);
        if (!resp.ok) return;
        const blob = await resp.blob();
        if (!blob || !blob.size || blob.size > 48 * 1024 * 1024) return;
        const mimeType = (blob.type || fallbackMime || 'application/octet-stream').split(';')[0].trim().toLowerCase();
        const data = await blobToBase64(blob);
        if (!data) return;
        const ext = extForMediaMime(mimeType);
        items.push({
          kind,
          mimeType,
          filename: `${prefix}-${seq++}.${ext}`,
          data,
        });
      } catch {
        // skip unreachable cross-origin media
      }
    };

    const imgs = [...turnEl.querySelectorAll('img')].filter(img => {
      if (img.closest('#rebound-aistudio-host, ms-thought-chunk, .thought-container')) return false;
      const w = Number(img.naturalWidth || img.width || 0);
      const h = Number(img.naturalHeight || img.height || 0);
      // Skip tiny UI icons / avatars (< 64px)
      if ((w > 0 && w < 64) && (h > 0 && h < 64)) return false;
      return Boolean(img.src);
    });
    for (const img of imgs) {
      await pushFromSrc(img.src, 'image/png', 'image');
    }

    // Nano Banana 3 layered SVG or inline code-execution SVG charts
    const svgs = [...turnEl.querySelectorAll('svg')].filter(svg => {
      if (svg.closest('#rebound-aistudio-host, button, mat-icon, ms-thought-chunk, .thought-container')) return false;
      const rect = typeof svg.getBoundingClientRect === 'function' ? svg.getBoundingClientRect() : { width: 0, height: 0 };
      return rect.width >= 96 || rect.height >= 96;
    });
    for (const svg of svgs) {
      try {
        const markup = svg.outerHTML || '';
        if (markup.length < 120) continue;
        let b64 = '';
        if (typeof TextEncoder === 'function' && typeof btoa === 'function') {
          const bytes = new TextEncoder().encode(markup);
          let bin = '';
          const chunk = 0x8000;
          for (let i = 0; i < bytes.length; i += chunk) {
            bin += String.fromCharCode(...bytes.subarray(i, i + chunk));
          }
          b64 = btoa(bin);
        } else if (typeof Buffer !== 'undefined') {
          b64 = Buffer.from(markup, 'utf8').toString('base64');
        }
        if (!b64) continue;
        items.push({
          kind: 'svg',
          mimeType: 'image/svg+xml',
          filename: `${prefix}-${seq++}.svg`,
          data: b64,
        });
      } catch { /* ignore */ }
    }

    const audios = [...turnEl.querySelectorAll('audio, audio source')];
    for (const a of audios) {
      const src = a.currentSrc || a.src || a.getAttribute('src') || '';
      if (src) await pushFromSrc(src, 'audio/wav', 'audio');
    }

    const videos = [...turnEl.querySelectorAll('video, video source')];
    for (const v of videos) {
      const src = v.currentSrc || v.src || v.getAttribute('src') || '';
      if (src) await pushFromSrc(src, 'video/mp4', 'video');
    }

    return items;
  }

  async function syncNativeFunctionDeclarationsDom(doc, schemaJson) {
    const root = doc || document;
    if (!schemaJson) return { ok: false, method: 'none', error: 'Empty schema' };

    await ensureRunSettingsPanelOpen(root);
    await ensureToolsSectionOpen(root);

    // 1. Ensure Function Calling toggle is ON
    await setToggleStateHuman(root, /function calling/i, true);
    await bgSleep(220);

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
        await humanClick(editBtn);
        await bgSleep(380);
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
      await bgSleep(180);
      const saveBtn = [...root.querySelectorAll('mat-dialog-container button:not([disabled])')].filter(isVisible).find(b => {
        const txt = `${b.getAttribute('aria-label') || ''} ${b.textContent || ''}`;
        return /\b(save|apply|done)\b/i.test(txt);
      });
      if (saveBtn) {
        await humanClick(saveBtn);
        await bgSleep(220);
      }
      return { ok: true, method: 'dom', saved: Boolean(saveBtn) };
    }

    return { ok: false, method: 'clipboard_fallback', error: 'Function Calling editor not open' };
  }

  return {
    AGENT_PROFILES,
    PROFILE_ALIASES,
    SAFE_MODEL_FALLBACK_CHAIN,
    DEFAULT_CONTEXT_WINDOW,
    isMediaOnlyModelName,
    isPaidModelLabel,
    recommendedMediaResolutionForFiles,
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
    bgSleep,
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
    setSelectSettingDom,
    setStructuredOutputSchemaDom,
    setSafetySettingsDom,
    addStopSequencesDom,
    listAvailableModelsDom,
    selectModelDom,
    applyThinkingDom,
    readThinkingLevelDom,
    readToggleState,
    readRunSettingsStateDom,
    configureAiStudioDom,
    applyRunSettingsProfileDom,
    inspectUiControlsDom,
    readAiStudioNoticesDom,
    performUiActionDom,
    detectTransientTurnError,
    pickNextFallbackModel,
    findTurnRerunButton,
    branchFromTurnDom,
    deleteTurnDom,
    editTurnDom,
    getCodeSnippetDom,
    setPromptTitleDom,
    attachYoutubeUrlDom,
    compactOldTurnsInDom,
    extractGeneratedMediaFromTurnDom,
    installPassiveNetworkTelemetry,
    readDomTokenCount,
    findNativeFunctionCallWidgets,
    syncNativeFunctionDeclarationsDom,
  };
});
