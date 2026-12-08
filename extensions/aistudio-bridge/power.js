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
      description: 'Pro model, high thinking, Google Search & URL Context enabled for deep planning and up-to-date docs.',
      modelHints: ['pro', '2.5 pro', '3 pro', 'thinking'],
      thinking: 'high',
      thinkingBudget: 24576,
      googleSearch: true,
      urlContext: true,
      codeExecution: false,
      functionCalling: true,
    },
    fast_exec: {
      id: 'fast_exec',
      label: 'Fast Execution',
      short: 'Fast Exec',
      description: 'Flash model, low thinking, external web tools off for rapid multi-file edits and refactors.',
      modelHints: ['flash', '2.5 flash', '2.0 flash', 'lite'],
      thinking: 'low',
      thinkingBudget: 2048,
      googleSearch: false,
      urlContext: false,
      codeExecution: false,
      functionCalling: true,
    },
    analyst: {
      id: 'analyst',
      label: 'Analyst / Code Exec',
      short: 'Analyst',
      description: 'Pro model, medium thinking, Google Code Execution & Search enabled for prototyping and data verification.',
      modelHints: ['pro', '2.5 pro', 'flash'],
      thinking: 'medium',
      thinkingBudget: 10240,
      googleSearch: true,
      urlContext: false,
      codeExecution: true,
      functionCalling: true,
    },
    multimodal: {
      id: 'multimodal',
      label: 'Multimodal Debug (Video/Audio/UI)',
      short: 'Multimodal',
      description: 'Pro model, medium thinking tuned for inspecting screenshots, H.264 Studio videos, audio clips, and PDFs.',
      modelHints: ['pro', '2.5 pro', 'flash'],
      thinking: 'medium',
      thinkingBudget: 12288,
      googleSearch: false,
      urlContext: false,
      codeExecution: false,
      functionCalling: true,
    },
  };

  function getAgentProfile(id) {
    const key = String(id || '').trim().toLowerCase();
    return AGENT_PROFILES[key] || null;
  }

  function listAgentProfiles() {
    return Object.values(AGENT_PROFILES);
  }

  /**
   * Recommends the next Thinking level based on recent turn telemetry and tool outcomes.
   * Steps UP on errors/planning/MAX_TOKENS and steps DOWN during smooth consecutive edits.
   */
  function suggestThinkingLevel(ctx) {
    const c = ctx || {};
    const current = String(c.currentLevel || 'medium').toLowerCase();
    const hadToolError = Boolean(c.hadToolError);
    const hadParseError = Boolean(c.hadParseError);
    const finishReason = String(c.finishReason || '').toUpperCase();
    const smoothTurns = Number(c.consecutiveSmoothTurns || 0);
    const isPlanning = Boolean(c.isPlanningTurn);

    if (hadToolError || hadParseError || finishReason === 'MALFORMED_FUNCTION_CALL') {
      return {
        level: 'high',
        budget: 24576,
        changed: current !== 'high',
        reason: hadParseError ? 'parse_error_recovery' : 'tool_error_recovery',
      };
    }
    if (isPlanning) {
      return {
        level: 'high',
        budget: 20480,
        changed: current !== 'high',
        reason: 'planning_phase',
      };
    }
    if (finishReason === 'MAX_TOKENS') {
      return {
        level: 'medium',
        budget: 8192,
        changed: current !== 'medium',
        reason: 'max_tokens_balance',
      };
    }
    if (smoothTurns >= 3) {
      return {
        level: 'low',
        budget: 2048,
        changed: current !== 'low',
        reason: 'smooth_execution_streak',
      };
    }
    return {
      level: current || 'medium',
      budget: current === 'high' ? 24576 : current === 'low' ? 2048 : 10240,
      changed: false,
      reason: 'steady',
    };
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

  function evaluateContextHealth(totalTokens, contextWindow) {
    const limit = Number(contextWindow || DEFAULT_CONTEXT_WINDOW) || DEFAULT_CONTEXT_WINDOW;
    const used = Math.max(0, Number(totalTokens || 0) || 0);
    const pct = Math.min(100, Math.round((used / limit) * 1000) / 10);
    let level = 'ok';
    let recommendation = '';
    if (pct >= 80) {
      level = 'critical';
      recommendation = 'Context >80% full — branch to a clean handoff tab now to preserve reasoning quality.';
    } else if (pct >= 60) {
      level = 'warn';
      recommendation = 'Context >60% full — consider compacting older tool results or branching soon.';
    }
    return { used, limit, pct, level, recommendation };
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

  // ---- 7. Browser DOM Automation Helpers (Run Settings, Native FC, Network Telemetry) ----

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

  async function applyRunSettingsProfileDom(doc, profileId) {
    const root = doc || document;
    const profile = getAgentProfile(profileId);
    if (!profile) return { ok: false, error: `Unknown profile: ${profileId}`, applied: [], skipped: [] };

    const applied = [];
    const skipped = [];

    // 1. Toggle native tools in Run Settings panel
    const toggles = [
      ['Google Search', /grounding with google search|google search/i, profile.googleSearch],
      ['URL Context', /url context|browse the url/i, profile.urlContext],
      ['Code Execution', /code execution/i, profile.codeExecution],
      ['Function Calling', /function calling/i, profile.functionCalling],
      ['Thinking', /\bthinking\b/i, profile.thinking !== 'off'],
    ];

    for (const [label, re, desired] of toggles) {
      const res = setToggleState(root, re, desired);
      if (res.found) {
        applied.push(`${label}: ${desired ? 'ON' : 'OFF'}`);
      } else {
        skipped.push(label);
      }
    }

    // 2. Thinking budget slider if present
    const slider = [...root.querySelectorAll('input[type="range"], mat-slider input')].find(el => {
      if (el.closest('#rebound-aistudio-host') || !isVisible(el)) return false;
      const ctx = `${el.getAttribute('aria-label') || ''} ${(el.closest('div')?.textContent || '')}`;
      return /thinking|budget/i.test(ctx);
    });
    if (slider && typeof profile.thinkingBudget === 'number') {
      const min = Number(slider.min || 0);
      const max = Number(slider.max || 32768);
      const val = Math.max(min, Math.min(max, profile.thinkingBudget));
      const proto = window.HTMLInputElement && window.HTMLInputElement.prototype;
      const desc = proto && Object.getOwnPropertyDescriptor(proto, 'value');
      if (desc && desc.set) desc.set.call(slider, String(val));
      else slider.value = String(val);
      slider.dispatchEvent(new Event('input', { bubbles: true }));
      slider.dispatchEvent(new Event('change', { bubbles: true }));
      applied.push(`Thinking budget: ${val}`);
    }

    // 3. Thinking level dropdown (Low / Medium / High) — supports native <select> and Angular Material <mat-select>
    const thinkSel = [...root.querySelectorAll('mat-select, select')].find(el => {
      if (el.closest('#rebound-aistudio-host') || !isVisible(el)) return false;
      const ctx = `${el.getAttribute('aria-label') || ''} ${(el.closest('div')?.textContent || '')}`;
      return /thinking\s*level/i.test(ctx);
    });
    if (thinkSel) {
      const targetLvl = String(profile.thinking || '').toLowerCase();
      if (thinkSel.tagName === 'SELECT') {
        const opt = [...thinkSel.options].find(o => o.value.toLowerCase().includes(targetLvl) || o.textContent.toLowerCase().includes(targetLvl));
        if (opt) {
          thinkSel.value = opt.value;
          thinkSel.dispatchEvent(new Event('change', { bubbles: true }));
          applied.push(`Thinking level: ${profile.thinking}`);
        }
      } else {
        thinkSel.click();
        await new Promise(r => setTimeout(r, 180));
        const matOpts = [...root.querySelectorAll('.cdk-overlay-pane mat-option, .cdk-overlay-pane [role="option"]')].filter(isVisible);
        const hit = matOpts.find(o => (o.textContent || '').trim().toLowerCase().includes(targetLvl));
        if (hit) {
          hit.click();
          await new Promise(r => setTimeout(r, 120));
          applied.push(`Thinking level: ${profile.thinking}`);
        } else if (typeof KeyboardEvent === 'function') {
          root.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', code: 'Escape', bubbles: true }));
        }
      }
    }

    return { ok: true, profile: profile.id, label: profile.label, applied, skipped };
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
    DEFAULT_CONTEXT_WINDOW,
    getAgentProfile,
    listAgentProfiles,
    suggestThinkingLevel,
    parseUsageTelemetry,
    parseDomTokenCounter,
    evaluateContextHealth,
    buildHandoffPrompt,
    compactOldToolResultsText,
    parseNativeFunctionCallBlock,
    sanitizeRelativeExportPath,
    extractBuildExportFiles,
    detectAiStudioSurface,
    parseLiveVoiceTrigger,
    buildSwarmWorkerPrompt,
    buildCompareReviewPrompt,
    applyRunSettingsProfileDom,
    installPassiveNetworkTelemetry,
    readDomTokenCount,
    findNativeFunctionCallWidgets,
    syncNativeFunctionDeclarationsDom,
  };
});
