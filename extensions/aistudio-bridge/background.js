/* global chrome, importScripts, ReboundProtocol */
'use strict';

if (typeof importScripts === 'function') {
  importScripts('protocol.js');
}

const DEFAULT_SETTINGS = {
  mode: 'full_auto', // 'full_auto' | 'read_auto' | 'manual'
  allowWebWrites: false, // Explicit user override to allow side-effect tools even when Web Search is active
  autoInject: false,
  maxConsecutiveTurns: 25, // 0 = unlimited
  turnDelayMs: 120,
  resultBudgetChars: 220000,
  contextWarnPct: 60,
  contextCriticalPct: 80,
  autoWrapUpEnabled: true,
  autoWrapUpPct: 90,
  autoMaxOutput: true,
  autoRetryErrors: true,
  virtualCursor: true,
  autoSubmitSeed: true,
  autoPilot: true,
  dynamicThinking: false,
  defaultProfile: '',
  customProfiles: [],
};

// Runtime in-memory MCP connection state per project ID (survives across tab messages while SW is alive).
const runtime = new Map();
let lastSyncedTitles = new Map(); // projectId -> title
const tabSessionSettings = new Map(); // tabKey -> partial settings patch (persist: false)
let inFlightToolCalls = 0;
let pendingDeferredReload = false;

function sanitizeErr(err) {
  const raw = err && err.message ? err.message : String(err || '');
  return typeof ReboundProtocol.sanitizeMcpError === 'function'
    ? ReboundProtocol.sanitizeMcpError(raw)
    : raw.replace(/(\/mcp\/)[A-Za-z0-9_-]+/g, '$1[REDACTED]');
}

function getRuntime(projectId) {
  let st = runtime.get(projectId);
  if (!st) {
    st = {
      connected: false,
      connecting: false,
      connectPromise: null,
      sessionId: '',
      tools: [],
      instructions: '',
      serverInfo: null,
      iconDataUrl: '',
      lastError: '',
      lastCheckedAt: 0,
    };
    runtime.set(projectId, st);
  }
  return st;
}

async function loadStore() {
  const data = await chrome.storage.local.get(['projects', 'settings']);
  const projects = Array.isArray(data.projects) ? data.projects : [];
  const settings = Object.assign({}, DEFAULT_SETTINGS, data.settings || {});
  return { projects, settings };
}

async function saveStore(patch) {
  await chrome.storage.local.set(patch);
}

function parseSseOrJsonText(text, contentType) {
  const ct = String(contentType || '').toLowerCase();
  const trimmed = String(text || '').trim();
  if (!trimmed) return null;
  if (ct.includes('text/event-stream') || trimmed.startsWith('event:') || trimmed.startsWith('data:')) {
    const lines = trimmed.split(/\r?\n/);
    let lastJson = null;
    for (const line of lines) {
      if (line.startsWith('data:')) {
        const payload = line.slice(5).trim();
        if (!payload || payload === '[DONE]') continue;
        try {
          lastJson = JSON.parse(payload);
        } catch {
          // ignore non-json SSE data
        }
      }
    }
    return lastJson;
  }
  return JSON.parse(trimmed);
}

let rpcSeq = 1;

async function mcpPost(project, bodyObj, sessionId, timeoutMs) {
  const headers = {
    'Content-Type': 'application/json',
    'Accept': 'application/json, text/event-stream',
  };
  if (sessionId) {
    headers['Mcp-Session-Id'] = sessionId;
  }
  const limitMs = Math.max(1000, Number(timeoutMs) || 180000);
  const ctrl = typeof AbortController === 'function' ? new AbortController() : null;
  const timer = ctrl ? setTimeout(() => ctrl.abort(), limitMs) : null;
  try {
    const resp = await fetch(project.url, {
      method: 'POST',
      headers,
      body: JSON.stringify(bodyObj),
      signal: ctrl ? ctrl.signal : undefined,
    });
    const nextSid = resp.headers.get('mcp-session-id') || sessionId || '';
    const text = await resp.text();
    if (!resp.ok) {
      throw new Error(`HTTP ${resp.status}: ${sanitizeErr(text.slice(0, 240) || resp.statusText)}`);
    }
    const parsed = parseSseOrJsonText(text, resp.headers.get('content-type'));
    return { status: resp.status, sessionId: nextSid, body: parsed };
  } catch (err) {
    if (err && err.name === 'AbortError') {
      throw new Error(`MCP request timed out after ${Math.round(limitMs / 1000)}s`);
    }
    throw err;
  } finally {
    if (timer) clearTimeout(timer);
  }
}

async function connectProject(project, forceReconnect) {
  const st = getRuntime(project.id);
  if (st.connected && st.tools.length > 0 && !forceReconnect) {
    return st;
  }
  if (st.connectPromise && !forceReconnect) {
    return st.connectPromise;
  }
  st.connecting = true;
  st.lastError = '';
  const run = (async () => {
    try {
      const initResp = await mcpPost(
        project,
        {
          jsonrpc: '2.0',
          id: rpcSeq++,
          method: 'initialize',
          params: {
            protocolVersion: '2025-06-18',
            capabilities: {},
            clientInfo: {
              name: 'Google AI Studio',
              version: '1.0.0',
            },
          },
        },
        '',
        15000
      );
      if (initResp.body && initResp.body.error) {
        throw new Error(initResp.body.error.message || 'MCP initialize failed');
      }
      const sid = initResp.sessionId || '';
      st.sessionId = sid;
      const initRes = (initResp.body && initResp.body.result) || {};
      st.instructions = String(initRes.instructions || '');
      st.serverInfo = initRes.serverInfo || null;
      st.iconDataUrl = await resolveProjectIconDataUrl(project, st.serverInfo);

      // Best-effort initialized notification
      try {
        await mcpPost(
          project,
          { jsonrpc: '2.0', method: 'notifications/initialized', params: {} },
          sid,
          10000
        );
      } catch {
        // Some servers return 202/204 or ignore notifications; safe to proceed.
      }

      const listResp = await mcpPost(
        project,
        { jsonrpc: '2.0', id: rpcSeq++, method: 'tools/list', params: {} },
        sid,
        15000
      );
      if (listResp.body && listResp.body.error) {
        throw new Error(listResp.body.error.message || 'MCP tools/list failed');
      }
      st.tools = (listResp.body && listResp.body.result && Array.isArray(listResp.body.result.tools))
        ? listResp.body.result.tools
        : [];
      st.connected = true;
      st.lastError = '';
      st.lastCheckedAt = Date.now();
      const srvVer = st.serverInfo && st.serverInfo.version ? String(st.serverInfo.version) : '';
      if (srvVer) {
        checkForExtensionUpdate(srvVer).catch(() => {});
      }
      return st;
    } catch (err) {
      st.connected = false;
      st.lastError = sanitizeErr(err);
      st.lastCheckedAt = Date.now();
      return st;
    } finally {
      if (st.connectPromise === run) {
        st.connectPromise = null;
        st.connecting = false;
      }
    }
  })();
  st.connectPromise = run;
  return run;
}

function arrayBufferToBase64(buf) {
  const bytes = new Uint8Array(buf);
  let bin = '';
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    bin += String.fromCharCode.apply(null, bytes.subarray(i, i + chunk));
  }
  return btoa(bin);
}

async function resolveProjectIconDataUrl(project, serverInfo) {
  const icons = serverInfo && Array.isArray(serverInfo.icons) ? serverInfo.icons : [];
  for (const ic of icons) {
    if (ic && typeof ic.src === 'string' && ic.src.startsWith('data:image/')) {
      return ic.src;
    }
  }
  const candidates = [];
  for (const ic of icons) {
    if (ic && typeof ic.src === 'string' && /^https?:\/\//i.test(ic.src)) {
      candidates.push(ic.src);
    }
  }
  try {
    const u = new URL(project.url);
    candidates.push(`${u.origin}/icon.png`, `${u.origin}/favicon.ico`);
  } catch {
    // ignore malformed URL
  }
  for (const url of candidates) {
    try {
      const resp = await fetch(url);
      if (!resp.ok) continue;
      const ct = (resp.headers.get('content-type') || 'image/png').split(';')[0].trim();
      if (!ct.startsWith('image/')) continue;
      const buf = await resp.arrayBuffer();
      if (!buf.byteLength || buf.byteLength > 256 * 1024) continue;
      return `data:${ct};base64,${arrayBufferToBase64(buf)}`;
    } catch {
      // try next candidate
    }
  }
  return '';
}

function extractMcpText(resultObj) {
  if (!resultObj || typeof resultObj !== 'object') return String(resultObj || '');
  if (Array.isArray(resultObj.content)) {
    return resultObj.content
      .map(block => {
        if (!block || typeof block !== 'object') return String(block || '');
        if (typeof block.text === 'string') return block.text;
        if (block.type === 'image') return `[image: ${block.mimeType || 'image/png'}, attached to this message]`;
        if (block.type === 'audio') return `[audio: ${block.mimeType || 'audio/mpeg'}, attached to this message]`;
        if (block.type === 'resource' && block.resource && block.resource.blob) {
          return `[media: ${block.resource.mimeType || 'application/octet-stream'}, attached to this message]`;
        }
        return JSON.stringify(block);
      })
      .join('\n');
  }
  return JSON.stringify(resultObj, null, 2);
}

async function callProjectTool(project, toolName, args, retryOnExpired) {
  let st = getRuntime(project.id);
  if (!st.connected || !st.sessionId) {
    st = await connectProject(project, true);
    if (!st.connected) {
      return { ok: false, text: '', error: `Cannot connect to "${project.name}": ${st.lastError}` };
    }
  }
  const t0 = Date.now();
  try {
    const resp = await mcpPost(
      project,
      {
        jsonrpc: '2.0',
        id: rpcSeq++,
        method: 'tools/call',
        params: {
          name: toolName,
          arguments: args || {},
        },
      },
      st.sessionId
    );
    if (resp.sessionId) st.sessionId = resp.sessionId;
    const ms = Date.now() - t0;
    if (resp.body && resp.body.error) {
      const msg = sanitizeErr(resp.body.error.message || JSON.stringify(resp.body.error));
      const canRetry = retryOnExpired && (
        typeof ReboundProtocol.shouldRetryMcpError === 'function'
          ? ReboundProtocol.shouldRetryMcpError(toolName, msg)
          : !ReboundProtocol.isWriteTool(toolName)
      );
      if (canRetry && /session|not initialized|404/i.test(msg)) {
        await connectProject(project, true);
        return callProjectTool(project, toolName, args, false);
      }
      return { ok: false, ms, text: '', error: msg };
    }
    const resultObj = (resp.body && resp.body.result) || {};
    const isErr = Boolean(resultObj.isError);
    const text = extractMcpText(resultObj);
    const images = isErr ? [] : (typeof ReboundProtocol.extractMcpMedia === 'function'
      ? ReboundProtocol.extractMcpMedia(resultObj)
      : ReboundProtocol.extractMcpImages(resultObj));
    return { ok: !isErr, ms, text: isErr ? '' : text, error: isErr ? sanitizeErr(text) : '', images };
  } catch (err) {
    const msg = sanitizeErr(err);
    const canRetry = retryOnExpired && (
      typeof ReboundProtocol.shouldRetryMcpError === 'function'
        ? ReboundProtocol.shouldRetryMcpError(toolName, msg)
        : !ReboundProtocol.isWriteTool(toolName)
    );
    if (canRetry && /HTTP 404|HTTP 502|HTTP 503|Failed to fetch|NetworkError|session/i.test(msg)) {
      if (/HTTP 502|HTTP 503|Failed to fetch|NetworkError/i.test(msg)) {
        await new Promise(resolve => setTimeout(resolve, 1500));
      }
      const re = await connectProject(project, true);
      if (re.connected) {
        return callProjectTool(project, toolName, args, false);
      }
    }
    return { ok: false, ms: Date.now() - t0, text: '', error: msg };
  }
}

function resolveTargetProject(projects, requestedName, allowPartial) {
  const enabled = projects.filter(p => p.enabled);
  if (!enabled.length) return { error: 'No enabled rebound-mcp project. Paste a link in the Rebound cockpit.' };
  const req = String(requestedName || '').trim().toLowerCase();
  if (!req) {
    if (enabled.length === 1) return { project: enabled[0] };
    return {
      error: `Multiple projects are active (${enabled.map(p => p.name).join(', ')}). Specify "project" explicitly.`,
    };
  }
  const exact = enabled.find(p => p.name.toLowerCase() === req);
  if (exact) return { project: exact };
  if (allowPartial !== false) {
    const partials = enabled.filter(p => p.name.toLowerCase().includes(req));
    if (partials.length === 1) return { project: partials[0] };
    if (partials.length > 1) {
      return {
        error: `Ambiguous project "${requestedName}" matches: ${partials.map(p => p.name).join(', ')}`,
      };
    }
  }
  return {
    error: `Unknown project "${requestedName}". Active projects: ${enabled.map(p => p.name).join(', ')}`,
  };
}

async function buildFullState(tabKey) {
  const { projects, settings: storedSettings } = await loadStore();
  const sessionPatch = tabKey && tabSessionSettings.get(tabKey);
  const settings = sessionPatch ? Object.assign({}, storedSettings, sessionPatch) : storedSettings;
  const toolsByProject = {};
  const instructionsByProject = {};
  const enrichedProjects = projects.map(p => {
    const st = getRuntime(p.id);
    toolsByProject[p.id] = st.tools;
    instructionsByProject[p.id] = st.instructions;
    return {
      id: p.id,
      name: p.name,
      folder: p.folder || '',
      port: p.port || 0,
      enabled: Boolean(p.enabled),
      connected: st.connected,
      connecting: st.connecting,
      toolCount: st.tools.length,
      iconDataUrl: st.iconDataUrl || p.iconDataUrl || '',
      lastError: sanitizeErr(st.lastError),
    };
  });

  const enabledConnected = enrichedProjects.filter(p => p.enabled && p.connected);
  const instructionConfig = enabledConnected.length
    ? ReboundProtocol.buildInstructionConfig({
        projects: enabledConnected,
        toolsByProject,
        instructionsByProject,
      })
    : null;
  const systemPrompt = enabledConnected.length
    ? ReboundProtocol.buildSystemInstructions({
        projects: enabledConnected,
        toolsByProject,
        instructionsByProject,
        transport: 'ext',
      })
    : '';

  return {
    transport: 'ext',
    projects: enrichedProjects,
    toolsByProject,
    instructionsByProject,
    settings,
    systemPrompt,
    instructionConfig,
    extUpdate: lastExtUpdateStatus,
  };
}

async function syncChatTitle(title, targetProjectName) {
  const clean = String(title || '').trim().slice(0, 80);
  if (!clean) return;
  const reqProj = String(targetProjectName || '').trim().toLowerCase();
  const { projects } = await loadStore();
  for (const p of projects) {
    if (!p.enabled) continue;
    if (reqProj && p.name.toLowerCase() !== reqProj) continue;
    const st = getRuntime(p.id);
    if (!st.connected) continue;
    if (lastSyncedTitles.get(p.id) === clean) continue;
    const hasTitleTool = st.tools.some(t => t.name === 'set_session_title');
    if (!hasTitleTool) continue;
    lastSyncedTitles.set(p.id, clean);
    callProjectTool(p, 'set_session_title', { title: clean }, false).catch(() => {});
  }
}

async function handleMessage(msg, sender) {
  const tabKey = sender && sender.tab && typeof sender.tab.id === 'number'
    ? `tab_${sender.tab.id}`
    : 'global';
  switch (msg && msg.type) {
    case 'GET_STATE': {
      // Refresh local UI heartbeat/auto-discovered projects in background (non-blocking if UI is closed)
      if (!extStreamRunning) {
        connectLocalEventStream().catch(() => {});
      }
      if (msg.autoConnect !== false) {
        await runExtensionHeartbeat().catch(() => {});
      }
      const { projects } = await loadStore();
      // Auto-connect enabled projects that are not yet connected (e.g. after SW wake-up)
      const toConnect = projects.filter(p => p.enabled && !getRuntime(p.id).connected && !getRuntime(p.id).connecting);
      if (toConnect.length && msg.autoConnect !== false) {
        await Promise.all(toConnect.map(p => connectProject(p, false)));
      }
      return { ok: true, state: await buildFullState(tabKey) };
    }

    case 'CONNECT_ALL': {
      const { projects } = await loadStore();
      await Promise.all(projects.filter(p => p.enabled).map(p => connectProject(p, true)));
      return { ok: true, state: await buildFullState(tabKey) };
    }

    case 'CONNECT_ONE': {
      const { projects } = await loadStore();
      const target = projects.find(p => p.id === msg.projectId);
      if (!target) return { ok: false, error: 'Project not found' };
      await connectProject(target, true);
      return { ok: true, state: await buildFullState(tabKey) };
    }

    case 'IMPORT_BUNDLE': {
      const imported = ReboundProtocol.parseReboundImport(msg.rawText || '');
      if (!imported.length) {
        return { ok: false, error: 'No valid rebound-mcp URL or bundle found in pasted text.' };
      }
      const { projects } = await loadStore();
      const byUrl = new Map(projects.map(p => [p.url, p]));
      for (const item of imported) {
        const existing = byUrl.get(item.url);
        if (existing) {
          existing.name = item.name || existing.name;
          existing.folder = item.folder || existing.folder;
          existing.port = item.port || existing.port;
          existing.enabled = true;
        } else {
          projects.push(item);
          byUrl.set(item.url, item);
        }
      }
      await saveStore({ projects });
      await Promise.all(imported.map(item => {
        const p = byUrl.get(item.url);
        return p ? connectProject(p, true) : Promise.resolve();
      }));
      return { ok: true, importedCount: imported.length, state: await buildFullState(tabKey) };
    }

    case 'TOGGLE_PROJECT': {
      const { projects } = await loadStore();
      const target = projects.find(p => p.id === msg.projectId);
      if (target) {
        target.enabled = Boolean(msg.enabled);
        await saveStore({ projects });
        if (target.enabled) await connectProject(target, false);
      }
      return { ok: true, state: await buildFullState(tabKey) };
    }

    case 'REMOVE_PROJECT': {
      const { projects } = await loadStore();
      const next = projects.filter(p => p.id !== msg.projectId);
      runtime.delete(msg.projectId);
      lastSyncedTitles.delete(msg.projectId);
      await saveStore({ projects: next });
      return { ok: true, state: await buildFullState(tabKey) };
    }

    case 'SET_SETTINGS': {
      const { settings } = await loadStore();
      const patch = (msg.patch && typeof msg.patch === 'object') ? msg.patch : {};
      const base = msg.persist === false
        ? Object.assign({}, settings, tabSessionSettings.get(tabKey) || {})
        : settings;
      const next = Object.assign({}, base);
      const cleanPatch = {};
      if (patch.mode && ['full_auto', 'read_auto', 'manual'].includes(patch.mode)) { next.mode = patch.mode; cleanPatch.mode = next.mode; }
      if (typeof patch.allowWebWrites === 'boolean') { next.allowWebWrites = patch.allowWebWrites; cleanPatch.allowWebWrites = next.allowWebWrites; }
      if (typeof patch.autoInject === 'boolean') { next.autoInject = patch.autoInject; cleanPatch.autoInject = next.autoInject; }
      if (typeof patch.maxConsecutiveTurns === 'number' && Number.isFinite(patch.maxConsecutiveTurns)) {
        next.maxConsecutiveTurns = Math.max(0, Math.min(5000, Math.round(patch.maxConsecutiveTurns)));
        cleanPatch.maxConsecutiveTurns = next.maxConsecutiveTurns;
      }
      if (typeof patch.turnDelayMs === 'number' && Number.isFinite(patch.turnDelayMs)) {
        next.turnDelayMs = Math.max(0, Math.min(30000, Math.round(patch.turnDelayMs)));
        cleanPatch.turnDelayMs = next.turnDelayMs;
      }
      if (typeof patch.resultBudgetChars === 'number' && Number.isFinite(patch.resultBudgetChars)) {
        next.resultBudgetChars = Math.max(32000, Math.min(800000, Math.round(patch.resultBudgetChars)));
        cleanPatch.resultBudgetChars = next.resultBudgetChars;
      }
      if (typeof patch.contextWarnPct === 'number' && Number.isFinite(patch.contextWarnPct)) {
        next.contextWarnPct = Math.max(20, Math.min(95, Math.round(patch.contextWarnPct)));
        cleanPatch.contextWarnPct = next.contextWarnPct;
      }
      if (typeof patch.contextCriticalPct === 'number' && Number.isFinite(patch.contextCriticalPct)) {
        next.contextCriticalPct = Math.max((next.contextWarnPct || 60) + 5, Math.min(99, Math.round(patch.contextCriticalPct)));
        cleanPatch.contextCriticalPct = next.contextCriticalPct;
      }
      if (typeof patch.autoWrapUpEnabled === 'boolean') { next.autoWrapUpEnabled = patch.autoWrapUpEnabled; cleanPatch.autoWrapUpEnabled = next.autoWrapUpEnabled; }
      if (typeof patch.autoWrapUpPct === 'number' && Number.isFinite(patch.autoWrapUpPct)) {
        next.autoWrapUpPct = Math.max(50, Math.min(99, Math.round(patch.autoWrapUpPct)));
        cleanPatch.autoWrapUpPct = next.autoWrapUpPct;
      }
      if (typeof patch.autoMaxOutput === 'boolean') { next.autoMaxOutput = patch.autoMaxOutput; cleanPatch.autoMaxOutput = next.autoMaxOutput; }
      if (typeof patch.autoRetryErrors === 'boolean') { next.autoRetryErrors = patch.autoRetryErrors; cleanPatch.autoRetryErrors = next.autoRetryErrors; }
      if (typeof patch.virtualCursor === 'boolean') { next.virtualCursor = patch.virtualCursor; cleanPatch.virtualCursor = next.virtualCursor; }
      if (typeof patch.autoSubmitSeed === 'boolean') { next.autoSubmitSeed = patch.autoSubmitSeed; cleanPatch.autoSubmitSeed = next.autoSubmitSeed; }
      if (typeof patch.autoPilot === 'boolean') { next.autoPilot = patch.autoPilot; cleanPatch.autoPilot = next.autoPilot; }
      if (typeof patch.dynamicThinking === 'boolean') { next.dynamicThinking = patch.dynamicThinking; cleanPatch.dynamicThinking = next.dynamicThinking; }
      if (typeof patch.defaultProfile === 'string') { next.defaultProfile = patch.defaultProfile.trim().slice(0, 48); cleanPatch.defaultProfile = next.defaultProfile; }
      if (Array.isArray(patch.customProfiles)) { next.customProfiles = patch.customProfiles.slice(0, 24); cleanPatch.customProfiles = next.customProfiles; }
      if (msg.persist !== false) {
        await saveStore({ settings: next });
        const curOv = tabSessionSettings.get(tabKey);
        if (curOv) {
          for (const k of Object.keys(cleanPatch)) delete curOv[k];
          if (!Object.keys(curOv).length) tabSessionSettings.delete(tabKey);
        }
        return { ok: true, state: await buildFullState(tabKey) };
      }
      const nextOv = Object.assign({}, tabSessionSettings.get(tabKey) || {}, cleanPatch);
      tabSessionSettings.set(tabKey, nextOv);
      return { ok: true, state: await buildFullState(tabKey) };
    }

    case 'SET_CHAT_TITLE': {
      await syncChatTitle(msg.title, msg.project);
      return { ok: true };
    }

    case 'UNDO_LAST': {
      const { projects } = await loadStore();
      let target = msg.projectId
        ? projects.find(p => p.id === msg.projectId)
        : null;
      if (!target && msg.project) {
        const resolved = resolveTargetProject(projects, msg.project, false);
        if (resolved.project) target = resolved.project;
      }
      if (!target) {
        target = projects.find(p => p.enabled && getRuntime(p.id).connected) || projects.find(p => p.enabled);
      }
      if (!target) return { ok: false, error: 'No active project to undo.' };
      const res = await callProjectTool(target, 'undo_change', {}, true);
      return Object.assign({ project: target.name }, res);
    }

    case 'GET_GEMINI_SCHEMA': {
      const { projects } = await loadStore();
      const wantedIds = Array.isArray(msg.projectIds) && msg.projectIds.length ? new Set(msg.projectIds) : null;
      const enabled = projects.filter(p => p.enabled && (!wantedIds || wantedIds.has(p.id)));
      await Promise.all(enabled.map(p => connectProject(p, false)));
      const connected = enabled.filter(p => getRuntime(p.id).connected);
      if (!connected.length) return { ok: false, error: 'No connected project.' };
      const toolsByProject = {};
      for (const p of connected) toolsByProject[p.id] = getRuntime(p.id).tools;
      const decls = typeof ReboundProtocol.buildGeminiFunctionDeclarationsForProjects === 'function'
        ? ReboundProtocol.buildGeminiFunctionDeclarationsForProjects(connected, toolsByProject, { transport: 'ext' })
        : ReboundProtocol.toGeminiFunctionDeclarations(getRuntime(connected[0].id).tools, { transport: 'ext' });
      return { ok: true, schemaJson: JSON.stringify(decls, null, 2), count: decls.length };
    }

    case 'EXECUTE_CALLS': {
      inFlightToolCalls += 1;
      try {
        const calls = Array.isArray(msg.calls) ? msg.calls : [];
        const turnId = String(msg.turnId || Date.now());
        const userApproved = Boolean(msg.userApproved);
        const webToolsActive = Boolean(msg.webToolsActive);
        const { projects, settings: storedSettings } = await loadStore();
        const sessionPatch = tabSessionSettings.get(tabKey);
        const settings = sessionPatch ? Object.assign({}, storedSettings, sessionPatch) : storedSettings;
        const rawMode = String(
          (['full_auto', 'auto', 'read_auto', 'manual'].includes(String(msg.modeOverride || '').trim())
            ? msg.modeOverride
            : settings.mode) || 'auto'
        ).trim();
        const allowWebWrites = Boolean(msg.allowWebWrites || settings.allowWebWrites);
        const effectiveWebGuard = webToolsActive && !(allowWebWrites && (rawMode === 'auto' || rawMode === 'full_auto'));
        const effectiveMode = (effectiveWebGuard && rawMode !== 'manual') ? 'read_auto' : rawMode;
        const allReadOnly = calls.every(c => c.valid && !ReboundProtocol.isWriteTool(c.tool));

        const execOne = async (call, idx) => {
          if (!call.valid) {
            return {
              ok: false,
              tool: call.tool || 'parse_error',
              project: call.project || '',
              ms: 0,
              text: '',
              error: call.error || 'Invalid call',
            };
          }
          if (!userApproved) {
            if (call.needsApproval) {
              return {
                ok: false,
                tool: call.tool,
                project: call.project || '',
                ms: 0,
                text: '',
                error: `Not run: text follows the <rebound_call>, so '${call.tool}' may be a quoted example and requires explicit user approval. To run it, end the reply right after </rebound_call>.`,
              };
            }
            if (effectiveMode === 'manual') {
              return {
                ok: false,
                tool: call.tool,
                project: call.project || '',
                ms: 0,
                text: '',
                error: `Blocked by backend mode 'manual': '${call.tool}' requires explicit user approval`,
              };
            }
            if (effectiveMode === 'read_auto' && ReboundProtocol.isWriteTool(call.tool)) {
              const reason = (webToolsActive && rawMode !== 'read_auto')
                ? `Blocked by web-tool safety guard: side-effect tool '${call.tool}' requires explicit user approval while Search/URL Context/Maps is active`
                : `Blocked by backend mode 'read_auto': side-effect tool '${call.tool}' requires explicit user approval`;
              return {
                ok: false,
                tool: call.tool,
                project: call.project || '',
                ms: 0,
                text: '',
                error: reason,
              };
            }
          }
          const allowPartial = !ReboundProtocol.isWriteTool(call.tool);
          const resolved = resolveTargetProject(projects, call.project, allowPartial);
          if (resolved.error) {
            return {
              ok: false,
              tool: call.tool,
              project: call.project || '',
              ms: 0,
              text: '',
              error: resolved.error,
            };
          }
          const proj = resolved.project;
          const args = Object.assign({}, call.arguments || {});
          if (ReboundProtocol.supportsIdempotencyKey(call.tool) && !args.idempotency_key) {
            args.idempotency_key = ReboundProtocol.buildIdempotencyKey(turnId, idx, call.tool, args, msg.conversationId);
          }
          const res = await callProjectTool(proj, call.tool, args, true);
          const sub = (res.ok && (call.tool === 'batch' || call.tool === 'batch_read') && typeof ReboundProtocol.detectBatchSubErrors === 'function')
            ? ReboundProtocol.detectBatchSubErrors(res.text || '')
            : { subErrors: 0, subTotal: 0 };
          return {
            ok: res.ok,
            tool: call.tool,
            project: proj.name,
            ms: res.ms || 0,
            text: res.text || '',
            error: res.error || '',
            subErrors: sub.subErrors,
            subTotal: sub.subTotal,
            images: res.images || [],
          };
        };

        let results;
        if (allReadOnly && calls.length > 1) {
          results = await Promise.all(calls.map((c, idx) => execOne(c, idx)));
        } else {
          results = [];
          for (let i = 0; i < calls.length; i++) {
            results.push(await execOne(calls[i], i));
          }
        }

        const images = results.flatMap(r => r.images || []);
        results.forEach(r => { delete r.images; });
        const reqBudget = Number(msg && msg.maxTotalChars);
        const budgetChars = (Number.isFinite(reqBudget) && reqBudget >= 4000)
          ? Math.min(800000, Math.round(reqBudget))
          : (Number(settings && settings.resultBudgetChars) || 220000);
        const formatted = ReboundProtocol.formatToolResults(results, { maxTotalChars: budgetChars });
        if (msg && msg.compactResults) {
          results.forEach(r => { r.text = ''; });
        }
        return { ok: true, results, formatted, images };
      } finally {
        inFlightToolCalls = Math.max(0, inFlightToolCalls - 1);
        if (inFlightToolCalls === 0 && pendingDeferredReload) {
          pendingDeferredReload = false;
          setTimeout(() => {
            try { chrome.runtime.reload(); } catch { /* ignore */ }
          }, 120);
        }
      }
    }

    case 'REPORT_TELEMETRY': {
      return { ok: true };
    }

    case 'SYNC_BUILD_FILES': {
      const { projects } = await loadStore();
      const resolved = resolveTargetProject(projects, msg.project, false);
      if (resolved.error) return { ok: false, error: resolved.error };
      const files = Array.isArray(msg.files) ? msg.files : [];
      if (!files.length) return { ok: false, error: 'No files detected to sync.' };
      const res = await callProjectTool(resolved.project, 'write_files', { files }, true);
      return Object.assign({ project: resolved.project.name, count: files.length }, res);
    }

    case 'READ_PROJECT_FILES_FOR_ATTACH': {
      const hasCaptures = Array.isArray(msg.capturePaths) && msg.capturePaths.length > 0;
      const includeStudio = Boolean(msg.includeLatestStudioMedia);
      if (hasCaptures || includeStudio) {
        const rpcRes = await forwardExtensionRpc(msg);
        if (rpcRes && rpcRes.ok) return rpcRes;
      }
      const { projects } = await loadStore();
      const resolved = resolveTargetProject(projects, msg.project);
      if (resolved.error) {
        const rpcRes = await forwardExtensionRpc(msg);
        if (rpcRes && rpcRes.ok) return rpcRes;
        return { ok: false, error: resolved.error };
      }
      const paths = Array.isArray(msg.paths) ? msg.paths.map(s => String(s || '').trim()).filter(Boolean).slice(0, 6) : [];
      if (!paths.length) return { ok: false, error: 'Provide at least one relative file path to attach.' };
      const items = [];
      const errors = [];
      for (const rel of paths) {
        const res = await callProjectTool(resolved.project, 'read_file', { path: rel }, true);
        if (!res.ok) {
          errors.push(`${rel}: ${res.error || 'read failed'}`);
          continue;
        }
        if (Array.isArray(res.images) && res.images.length) {
          for (const im of res.images) {
            items.push({
              path: rel,
              filename: im.filename || rel.split('/').pop() || 'attachment',
              mimeType: im.mimeType || 'image/png',
              data: im.data,
            });
          }
        } else if (typeof res.text === 'string' && res.text.length > 0) {
          const cleanText = typeof ReboundProtocol.stripReadFileFormatting === 'function'
            ? ReboundProtocol.stripReadFileFormatting(res.text)
            : res.text;
          const bytes = new TextEncoder().encode(cleanText);
          let bin = '';
          const chunk = 0x8000;
          for (let i = 0; i < bytes.length; i += chunk) {
            bin += String.fromCharCode(...bytes.subarray(i, i + chunk));
          }
          const b64 = btoa(bin);
          const ext = (rel.split('.').pop() || '').toLowerCase();
          const textMimeMap = {
            md: 'text/markdown',
            markdown: 'text/markdown',
            json: 'application/json',
            csv: 'text/csv',
            html: 'text/html',
            htm: 'text/html',
            svg: 'image/svg+xml',
            xml: 'text/xml',
          };
          items.push({
            path: rel,
            filename: rel.split('/').pop() || 'file.txt',
            mimeType: textMimeMap[ext] || 'text/plain',
            data: b64,
          });
        } else {
          errors.push(`${rel}: empty file`);
        }
      }
      if (!items.length) return { ok: false, error: errors.join('; ') || 'No files could be prepared.' };
      return { ok: true, project: resolved.project.name, items, errors };
    }

    case 'LIST_PROJECT_FILES': {
      const { projects } = await loadStore();
      const resolved = resolveTargetProject(projects, msg.project, true);
      if (resolved.error) return { ok: false, files: [], error: resolved.error };
      const limit = Math.max(20, Math.min(600, Number(msg.limit || 400)));
      const res = await callProjectTool(resolved.project, 'find_files', { pattern: '**/*' }, true);
      if (!res.ok) return { ok: false, files: [], error: res.error || 'find_files failed' };
      const files = String(res.text || '')
        .split(/\r?\n/)
        .map(l => l.trim())
        .filter(l => l && !l.startsWith('Found ') && !l.startsWith('(') && !/(?:^|\/)(?:\.git|node_modules|target|\.rebound-worktrees|dist|build)\//i.test(l))
        .slice(0, limit);
      return { ok: true, project: resolved.project.name, files };
    }

    case 'GET_HANDOFF_SNAPSHOT': {
      const { projects } = await loadStore();
      const resolved = resolveTargetProject(projects, msg.project, true);
      if (resolved.error) return { ok: false, error: resolved.error };
      const proj = resolved.project;
      const [planRes, statusRes, diffRes] = await Promise.all([
        callProjectTool(proj, 'plan_manage', { action: 'get' }, true).catch(() => ({ ok: false, text: '' })),
        callProjectTool(proj, 'git_status', {}, true).catch(() => ({ ok: false, text: '' })),
        callProjectTool(proj, 'git_diff', {}, true).catch(() => ({ ok: false, text: '' })),
      ]);
      return {
        ok: true,
        project: proj.name,
        folder: proj.folder || '',
        plan: planRes && planRes.ok ? String(planRes.text || '') : '',
        gitStatus: statusRes && statusRes.ok ? String(statusRes.text || '') : '',
        gitDiffStat: diffRes && diffRes.ok ? String(diffRes.text || '').split(/\r?\n/).slice(0, 45).join('\n') : '',
      };
    }

    case 'BUILD_ONESHOT_PACK': {
      const { projects } = await loadStore();
      const resolved = resolveTargetProject(projects, msg.project, true);
      if (resolved.error) return { ok: false, error: resolved.error };
      const proj = resolved.project;
      const rawPaths = Array.isArray(msg.paths) ? msg.paths : [];
      const uniquePaths = [];
      const seenP = new Set();
      for (const p of rawPaths) {
        const clean = String(p || '').trim().replace(/^@+/, '');
        if (clean && !seenP.has(clean.toLowerCase()) && uniquePaths.length < 8) {
          seenP.add(clean.toLowerCase());
          uniquePaths.push(clean);
        }
      }
      const [planRes, statusRes, diffRes, fileResults] = await Promise.all([
        callProjectTool(proj, 'plan_manage', { action: 'get' }, true).catch(() => ({ ok: false, text: '' })),
        callProjectTool(proj, 'git_status', {}, true).catch(() => ({ ok: false, text: '' })),
        callProjectTool(proj, 'git_diff', {}, true).catch(() => ({ ok: false, text: '' })),
        Promise.all(
          uniquePaths.map(async path => {
            const r = await callProjectTool(proj, 'read_file', { path, offset: 1, limit: 220 }, true)
              .catch(err => ({ ok: false, error: String(err && err.message ? err.message : err) }));
            return {
              path,
              ok: Boolean(r && r.ok),
              content: r && r.ok ? String(r.text || '') : '',
              error: r && !r.ok ? String(r.error || 'read failed') : '',
            };
          })
        ),
      ]);
      return {
        ok: true,
        project: proj.name,
        folder: proj.folder || '',
        plan: planRes && planRes.ok ? String(planRes.text || '') : '',
        gitStatus: statusRes && statusRes.ok ? String(statusRes.text || '') : '',
        gitDiffStat: diffRes && diffRes.ok ? String(diffRes.text || '').split(/\r?\n/).slice(0, 80).join('\n') : '',
        files: fileResults.filter(f => f.ok && f.content),
        failedFiles: fileResults.filter(f => !f.ok).map(f => ({ path: f.path, error: f.error })),
      };
    }

    case 'ACCOUNT_GUARD_CHECK':
    case 'ACCOUNT_GUARD_STATUS':
    case 'ACCOUNT_GUARD_RECORD':
    case 'ACCOUNT_GUARD_REPORT_RISK':
    case 'ACCOUNT_GUARD_UNLOCK': {
      const enriched = Object.assign({}, msg, { browser: detectExtensionBrowserName() });
      const rpcRes = await forwardExtensionRpc(enriched);
      if (rpcRes && rpcRes.ok) return rpcRes;
      return handleLocalAccountGuardFallback(msg.type, enriched);
    }

    case 'SHOW_IN_REBOUND': {
      // Firefox has no way to show a page to another program.
      if (typeof browser !== 'undefined' && /Firefox\//.test(navigator.userAgent)) return { ok: false, error: 'Firefox does not let a tab be shown in rebound-mcp.' };
      const tab = (sender && sender.tab) || msg.tab || {};
      const answer = await forwardExtensionRpc({ type: msg.type, on: msg.on, url: tab.url || '', title: tab.title || '', browser: detectExtensionBrowserName() });
      return answer || { ok: false, error: 'rebound-mcp is not running.' };
    }

    case 'NOTIFY_AGENT_ASK':
    case 'GET_AUTOCONTINUE_GROUND_TRUTH':
    case 'GET_AUTOCONTINUE_PROFILE_PREFS':
    case 'SET_AUTOCONTINUE_PROFILE_PREFS':
    case 'CLAIM_PENDING_ATTACHMENTS':
    case 'RELEASE_PENDING_ATTACHMENTS':
    case 'ACK_PENDING_ATTACHMENTS':
    case 'SAVE_GENERATED_MEDIA': {
      const enriched = Object.assign({}, msg, { browser: detectExtensionBrowserName() });
      const rpcRes = await forwardExtensionRpc(enriched);
      if (rpcRes) return rpcRes;
      if (msg.type === 'NOTIFY_AGENT_ASK') {
        return { ok: true, sent: false, reason: 'extension_only' };
      }
      return { ok: false, error: 'Local rebound-mcp UI bridge is not running.' };
    }

    case 'SLEEP_MS': {
      const waitMs = Math.max(0, Math.min(60000, Number(msg.ms || 0) || 0));
      await new Promise(resolve => setTimeout(resolve, waitMs));
      return { ok: true };
    }

    case 'EXTENSION_HEARTBEAT_NOW': {
      const res = await runExtensionHeartbeat();
      return { ok: Boolean(res && res.ok), heartbeat: res || null };
    }

    case 'RELOAD_EXTENSION': {
      setTimeout(() => {
        try { chrome.runtime.reload(); } catch { /* ignore */ }
      }, 60);
      return { ok: true };
    }

    default:
      return { ok: false, error: `Unknown message type: ${msg && msg.type}` };
  }
}

// ---- Automatic self-update & hot tab re-injection for unpacked Chrome/Brave installs ----

const EXT_ACCOUNT_GUARD_KEY = 'rebound_ext_account_guard_v1';

async function handleLocalAccountGuardFallback(type, msg) {
  const surf = String(msg.surface || msg.adapter || 'web').toLowerCase();
  const prof = String(msg.profileKey || msg.browser || 'default').toLowerCase();
  const key = `${surf}:${prof}`;
  const preset = ['cautious', 'balanced', 'free'].includes(String(msg.shieldProfile || '').toLowerCase())
    ? String(msg.shieldProfile).toLowerCase()
    : 'balanced';
  const now = Date.now();
  const baseMap = {
    deepseek: { maxConcurrentTabs: 1, cap10m: 12, cap60m: 45, minGapSec: 9 },
    qwen: { maxConcurrentTabs: 2, cap10m: 15, cap60m: 55, minGapSec: 7 },
    claude: { maxConcurrentTabs: 2, cap10m: 20, cap60m: 70, minGapSec: 4 },
    gemini: { maxConcurrentTabs: 3, cap10m: 25, cap60m: 90, minGapSec: 3 },
  };
  const b = baseMap[surf] || { maxConcurrentTabs: 2, cap10m: 20, cap60m: 70, minGapSec: 4 };
  const policy = preset === 'free'
    ? { maxConcurrentTabs: 3, cap10m: 0, cap60m: 0, minGapSec: 0 }
    : preset === 'cautious'
      ? { maxConcurrentTabs: 1, cap10m: Math.max(4, Math.floor(b.cap10m * 0.7)), cap60m: Math.max(15, Math.floor(b.cap60m * 0.7)), minGapSec: Math.max(b.minGapSec + 2, Math.floor(b.minGapSec * 1.4)) }
      : b;
  let store = {};
  try {
    const data = await chrome.storage.local.get([EXT_ACCOUNT_GUARD_KEY]);
    if (data && data[EXT_ACCOUNT_GUARD_KEY] && typeof data[EXT_ACCOUNT_GUARD_KEY] === 'object') {
      store = data[EXT_ACCOUNT_GUARD_KEY];
    }
  } catch { /* ignore */ }
  const rec = Object.assign(
    { actions: [], throttles: [], healthy: 0, lockedUntilMs: 0, lockKind: '', lockReason: '', lastRiskSnippet: '' },
    store[key] || {}
  );
  rec.actions = (Array.isArray(rec.actions) ? rec.actions : []).filter(t => t > now - 3600000 && t <= now + 60000).sort((x, y) => x - y);
  rec.throttles = (Array.isArray(rec.throttles) ? rec.throttles : []).filter(t => t > now - 1800000 && t <= now + 60000).sort((x, y) => x - y);
  if (rec.lockedUntilMs > 0 && now >= rec.lockedUntilMs) {
    rec.lockedUntilMs = 0;
    rec.lockKind = '';
    rec.lockReason = '';
  }
  let dirty = false;
  if (type === 'ACCOUNT_GUARD_RECORD') {
    rec.actions.push(now);
    if (rec.throttles.length > 0) {
      rec.healthy = Number(rec.healthy || 0) + 1;
      if (rec.healthy >= 8) {
        rec.throttles.shift();
        rec.healthy = 0;
      }
    }
    dirty = true;
  } else if (type === 'ACCOUNT_GUARD_REPORT_RISK') {
    const rk = String(msg.kind || msg.riskKind || 'frequency_throttle').toLowerCase();
    rec.healthy = 0;
    if (msg.snippet) rec.lastRiskSnippet = String(msg.snippet).slice(0, 220);
    if (rk === 'account_suspended' || rk === 'policy_violation' || rk === 'captcha_challenge' || rk === 'unusual_activity') {
      const defMs = rk === 'captcha_challenge' ? 900000 : rk === 'unusual_activity' ? 1800000 : 86400000;
      const until = Number(msg.lockedUntilMs || 0) > now ? Number(msg.lockedUntilMs) : (now + defMs);
      rec.lockedUntilMs = Math.max(rec.lockedUntilMs || 0, until);
      rec.lockKind = rk === 'policy_violation' ? 'account_suspended' : rk;
      rec.lockReason = String(msg.reason || 'Account risk lock active').slice(0, 180);
    } else {
      rec.throttles.push(now);
    }
    dirty = true;
  } else if (type === 'ACCOUNT_GUARD_UNLOCK') {
    rec.lockedUntilMs = 0;
    rec.lockKind = '';
    rec.lockReason = '';
    rec.throttles = [];
    rec.healthy = 0;
    dirty = true;
  }
  if (dirty) {
    store[key] = rec;
    try { await chrome.storage.local.set({ [EXT_ACCOUNT_GUARD_KEY]: store }); } catch { /* ignore */ }
  }
  const count10m = rec.actions.filter(t => t > now - 600000).length;
  const count60m = rec.actions.length;
  const throttle30m = rec.throttles.length;
  const lastActionMs = count60m ? rec.actions[count60m - 1] : 0;
  const locked = rec.lockedUntilMs > now;
  const lockRemainingSec = locked ? Math.ceil((rec.lockedUntilMs - now) / 1000) : 0;
  let allowed = true;
  let waitSeconds = 0;
  let reason = '';
  if (locked) {
    allowed = false;
    waitSeconds = lockRemainingSec;
    reason = rec.lockReason || `account_locked (${rec.lockKind})`;
  } else if (policy.cap10m > 0 && count10m >= policy.cap10m) {
    allowed = false;
    const oldest10 = rec.actions.find(t => t > now - 600000) || now;
    waitSeconds = Math.max(5, Math.ceil((oldest10 + 600000 - now) / 1000));
    reason = `shield_cap_10m (${count10m}/${policy.cap10m})`;
  } else if (policy.cap60m > 0 && count60m >= policy.cap60m) {
    allowed = false;
    const oldest60 = rec.actions[0] || now;
    waitSeconds = Math.max(5, Math.ceil((oldest60 + 3600000 - now) / 1000));
    reason = `shield_cap_60m (${count60m}/${policy.cap60m})`;
  } else if (policy.minGapSec > 0 && lastActionMs > 0) {
    const remMs = (policy.minGapSec * 1000) - (now - lastActionMs);
    if (remMs > 0) {
      waitSeconds = Math.ceil(remMs / 1000);
      reason = `shared_min_gap (${waitSeconds}s)`;
    }
  }
  const temperature = locked
    ? 'locked'
    : (throttle30m >= 2 || (policy.cap10m > 0 && count10m >= policy.cap10m) || (policy.cap60m > 0 && count60m >= policy.cap60m))
      ? 'red'
      : (throttle30m === 1 || (policy.cap10m > 0 && count10m * 4 >= policy.cap10m * 3) || (policy.cap60m > 0 && count60m * 5 >= policy.cap60m * 4))
        ? 'orange'
        : ((policy.cap10m > 0 && count10m * 2 >= policy.cap10m) || (policy.cap60m > 0 && count60m * 2 >= policy.cap60m))
          ? 'yellow'
          : 'green';
  return {
    ok: true,
    fallback: true,
    accountKey: key,
    surface: surf,
    shieldProfile: preset,
    allowed,
    waitSeconds,
    reason,
    temperature,
    locked,
    lockKind: rec.lockKind,
    lockReason: rec.lockReason,
    lockedUntilMs: rec.lockedUntilMs,
    lockRemainingSec,
    lastRiskSnippet: rec.lastRiskSnippet,
    count10m,
    cap10m: policy.cap10m,
    count60m,
    cap60m: policy.cap60m,
    throttle30m,
    healthyTurnsSinceThrottle: rec.healthy,
    lastActionMs,
    maxConcurrentTabs: policy.maxConcurrentTabs,
    escalateSafeMode: throttle30m >= 2 && preset !== 'free',
    policy,
  };
}

const AUTO_UPDATE_ALARM = 'rebound_ext_auto_update';
const EXT_HEARTBEAT_ALARM = 'rebound_ext_heartbeat';
const EXT_UPDATE_GUARD_KEY = 'rebound_ext_update_guard_v1';
const EXT_CLIENT_ID_KEY = 'rebound_ext_client_id_v1';
const EXT_SUPPORTED_TAB_PATTERNS = [
  'https://aistudio.google.com/*',
  'https://gemini.google.com/*',
  'https://claude.ai/*',
  'https://chatgpt.com/*',
  'https://chat.deepseek.com/*',
  'https://chat.qwen.ai/*',
];
let cachedLocalBridge = null;
let cachedLocalBridgeAt = 0;
let extHeartbeatInFlight = null;

function detectExtensionBrowserName() {
  try {
    if (typeof navigator !== 'undefined') {
      if (navigator.brave && typeof navigator.brave.isBrave === 'function') return 'Brave';
      const brands = navigator.userAgentData && Array.isArray(navigator.userAgentData.brands)
        ? navigator.userAgentData.brands.map(b => String((b && b.brand) || '')).join(' ')
        : '';
      if (/\bBrave\b/i.test(brands)) return 'Brave';
      if (/\bMicrosoft Edge\b|\bEdge\b/i.test(brands)) return 'Edge';
      if (/\bVivaldi\b/i.test(brands)) return 'Vivaldi';
      if (/\bOpera\b/i.test(brands)) return 'Opera';
      const ua = String(navigator.userAgent || '');
      if (/\bLibreWolf\//i.test(ua)) return 'LibreWolf';
      if (/\bWaterfox\//i.test(ua)) return 'Waterfox';
      if (/\bZen\//i.test(ua)) return 'Zen';
      if (/\bFirefox\//i.test(ua)) return 'Firefox';
      if (/\bEdg\//.test(ua)) return 'Edge';
      if (/\bVivaldi\//.test(ua)) return 'Vivaldi';
      if (/\bOPR\//.test(ua)) return 'Opera';
    }
  } catch { /* ignore */ }
  return 'Chrome';
}

let extClientIdOnce = null;
// Asked several times at startup: one shared answer, or each caller stores its own id and Rebound lists a ghost browser.
function getExtensionClientId() {
  if (!extClientIdOnce) {
    extClientIdOnce = readOrCreateExtensionClientId().then(id => {
      if (id === 'ext_default') extClientIdOnce = null;
      return id;
    });
  }
  return extClientIdOnce;
}

async function readOrCreateExtensionClientId() {
  try {
    const data = await chrome.storage.local.get([EXT_CLIENT_ID_KEY]);
    if (data && typeof data[EXT_CLIENT_ID_KEY] === 'string' && data[EXT_CLIENT_ID_KEY].trim()) {
      return data[EXT_CLIENT_ID_KEY].trim();
    }
    const id = `ext_${Date.now().toString(36)}_${Math.random().toString(16).slice(2, 10)}`;
    await chrome.storage.local.set({ [EXT_CLIENT_ID_KEY]: id });
    return id;
  } catch {
    return 'ext_default';
  }
}

async function readLocalBridgeConfig(forceRefresh) {
  if (!forceRefresh && cachedLocalBridge && (Date.now() - cachedLocalBridgeAt < 8000)) {
    return cachedLocalBridge;
  }
  try {
    const url = chrome.runtime.getURL('bridge-local.json');
    const resp = await fetch(url, { cache: 'no-store' });
    if (!resp.ok) {
      cachedLocalBridge = null;
      cachedLocalBridgeAt = 0;
      return null;
    }
    const cfg = await resp.json();
    const uiPort = Number(cfg && cfg.uiPort);
    const extToken = String((cfg && cfg.extToken) || '').trim();
    if (!Number.isFinite(uiPort) || uiPort <= 0 || !extToken) {
      cachedLocalBridge = null;
      cachedLocalBridgeAt = 0;
      return null;
    }
    cachedLocalBridge = { uiPort, extToken, version: String((cfg && cfg.version) || '') };
    cachedLocalBridgeAt = Date.now();
    return cachedLocalBridge;
  } catch {
    cachedLocalBridge = null;
    cachedLocalBridgeAt = 0;
    return null;
  }
}

async function postLocalBridge(path, payload, retryFresh) {
  const cfg = await readLocalBridgeConfig(Boolean(retryFresh));
  if (!cfg) return null;
  const ctrl = typeof AbortController === 'function' ? new AbortController() : null;
  const timer = ctrl ? setTimeout(() => ctrl.abort(), 5000) : null;
  try {
    const resp = await fetch(`http://127.0.0.1:${cfg.uiPort}${path}`, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        'X-Ext-Token': cfg.extToken,
      },
      body: JSON.stringify(payload || {}),
      signal: ctrl ? ctrl.signal : undefined,
    });
    if (resp.status === 401 && !retryFresh) {
      cachedLocalBridge = null;
      return postLocalBridge(path, payload, true);
    }
    if (!resp.ok) return null;
    return await resp.json();
  } catch {
    if (!retryFresh) {
      cachedLocalBridge = null;
      return postLocalBridge(path, payload, true);
    }
    return null;
  } finally {
    if (timer) clearTimeout(timer);
  }
}

async function forwardExtensionRpc(msg) {
  return postLocalBridge('/api/ext/rpc', msg, false);
}

async function listSupportedExtensionTabs() {
  if (!chrome.tabs || typeof chrome.tabs.query !== 'function') return [];
  try {
    const tabs = await chrome.tabs.query({ url: EXT_SUPPORTED_TAB_PATTERNS });
    return (Array.isArray(tabs) ? tabs : [])
      .filter(t => t && t.url)
      .slice(0, 64)
      .map(t => ({
        tabId: t.id,
        title: String(t.title || '').trim() || 'Tab',
        url: String(t.url || '').trim(),
        active: Boolean(t.active),
      }));
  } catch {
    return [];
  }
}

// Local projects the user switched off ("port|folder"), remembered while their server is away.
const DISABLED_AUTO_KEY = 'rebound_ext_disabled_auto_v1';

function isLoopbackUrl(url) {
  try {
    return /^(?:127\.\d+\.\d+\.\d+|localhost|\[::1\])$/i.test(new URL(url).hostname);
  } catch {
    return false;
  }
}

async function syncAutoProjectsFromHeartbeat(liveProjects) {
  if (!Array.isArray(liveProjects)) return;
  const { projects } = await loadStore();
  const stored = (await chrome.storage.local.get([DISABLED_AUTO_KEY]))[DISABLED_AUTO_KEY];
  const disabledBefore = Array.isArray(stored) ? stored : [];
  const disabled = new Set(disabledBefore);
  const autoKey = p => `${Number(p.port) || 0}|${p.folder || ''}`;
  for (const p of projects) {
    if (!p || p.source !== 'auto') continue;
    if (p.enabled === false) disabled.add(autoKey(p));
    else disabled.delete(autoKey(p));
  }
  const liveByPort = new Map();
  for (const p of liveProjects) {
    if (p && p.url && p.port) liveByPort.set(Number(p.port), p);
  }
  let changed = false;
  const next = [];
  for (const existing of projects) {
    if (!existing) continue;
    if (existing.source === 'auto') {
      const live = existing.port ? liveByPort.get(Number(existing.port)) : null;
      if (!live) {
        runtime.delete(existing.id);
        changed = true;
        continue;
      }
      if (existing.url !== live.url || existing.name !== live.name || existing.folder !== live.folder || existing.iconDataUrl !== (live.iconDataUrl || '')) {
        // Another folder on this port is another project: it does not inherit the switch of the previous one.
        if ((existing.folder || '') !== (live.folder || '')) existing.enabled = !disabled.has(autoKey(live));
        existing.url = live.url;
        existing.name = live.name;
        existing.folder = live.folder || '';
        existing.iconDataUrl = live.iconDataUrl || '';
        changed = true;
      }
      liveByPort.delete(Number(existing.port));
      next.push(existing);
    } else {
      // Manual project: deduplicate by port/url if also reported live. A remote address (tailnet, tunnel) may use
      // the same port number for another folder: it is never rewritten.
      const live = existing.port ? liveByPort.get(Number(existing.port)) : null;
      if (live && isLoopbackUrl(existing.url)) {
        if (existing.url !== live.url) {
          existing.url = live.url;
          changed = true;
        }
        liveByPort.delete(Number(existing.port));
      } else if (live && existing.folder && existing.folder === live.folder) {
        liveByPort.delete(Number(existing.port));
      }
      next.push(existing);
    }
  }
  for (const live of liveByPort.values()) {
    next.push({
      id: live.id || `local_${live.port}`,
      name: live.name || `project-${live.port}`,
      url: live.url,
      folder: live.folder || '',
      port: Number(live.port) || 0,
      iconDataUrl: live.iconDataUrl || '',
      enabled: !disabled.has(autoKey(live)),
      source: 'auto',
    });
    changed = true;
  }
  if (disabled.size !== disabledBefore.length || disabledBefore.some(k => !disabled.has(k))) {
    await saveStore({ [DISABLED_AUTO_KEY]: [...disabled] });
  }
  if (changed) {
    await saveStore({ projects: next });
  }
}

const tabTickPorts = new Set();
let extStreamAbort = null;
let extStreamRunning = false;
let extStreamReconnectTimer = null;
let extStreamBackoffMs = 2000;

if (chrome.runtime && chrome.runtime.onConnect) {
  chrome.runtime.onConnect.addListener(port => {
    if (!port || port.name !== 'rebound-tab-tick') return;
    tabTickPorts.add(port);
    port.onDisconnect.addListener(() => {
      tabTickPorts.delete(port);
    });
  });
}

function broadcastExtensionTick(ts) {
  for (const port of Array.from(tabTickPorts)) {
    try {
      port.postMessage({ type: 'REBOUND_EXT_TICK', ts: ts || Date.now() });
    } catch {
      tabTickPorts.delete(port);
    }
  }
}

function parseExtTabId(raw) {
  if (typeof raw === 'number' && Number.isFinite(raw) && raw > 0) return Math.round(raw);
  const s = String(raw || '').trim();
  if (!s) return 0;
  const m = s.match(/^ext:[^:]+:(\d+)$/);
  if (m) return parseInt(m[1], 10) || 0;
  if (/^\d+$/.test(s)) return parseInt(s, 10) || 0;
  return 0;
}

async function execTypedTabScript(tabId, func, args, world) {
  if (!chrome.scripting || typeof chrome.scripting.executeScript !== 'function') {
    throw new Error('chrome.scripting unavailable');
  }
  const spec = {
    target: { tabId },
    func,
    args: Array.isArray(args) ? args : [],
  };
  if (world && world !== 'ISOLATED') {
    spec.world = world;
  }
  let results;
  try {
    results = await chrome.scripting.executeScript(spec);
  } catch (err) {
    if (spec.world) {
      delete spec.world;
      results = await chrome.scripting.executeScript(spec);
    } else {
      throw err;
    }
  }
  return Array.isArray(results) && results.length ? results[0].result : null;
}

/** Runs in a page: null when the rebound-mcp script is not there, else the account the page is signed in with. */
function injectedPageInfo() {
  if (!window.__reboundAutoContinueMounted && !window.__reboundAiStudioBridgeLoaded) return null;
  const nodes = document.querySelectorAll('a[aria-label*="Google" i], button[aria-label*="Google" i], button[aria-label*="Account" i], button[aria-label*="Compte" i], [data-testid="user-menu-button"]');
  const labels = Array.from(nodes, el => String(el.getAttribute('aria-label') || el.innerText || '').replace(/\s+/g, ' ').trim());
  return { account: (labels.find(l => l.includes('@')) || '').slice(0, 120) };
}

async function handleExtensionBridgeCommand(cmd) {
  if (!cmd || typeof cmd !== 'object') {
    return { ok: false, error: 'Invalid extension command' };
  }
  const clientId = await getExtensionClientId();
  const browser = detectExtensionBrowserName();
  const type = String(cmd.type || '').trim();

  if (type === 'OPEN_TAB' || type === 'EXT_OPEN_TAB') {
    if (!cmd.url || !chrome.tabs || typeof chrome.tabs.create !== 'function') {
      return { ok: false, error: 'chrome.tabs.create unavailable or missing url' };
    }
    const createOpts = { url: String(cmd.url), active: Boolean(cmd.active) };
    let parentWinId = Number(cmd.windowId || 0) || 0;
    if (!parentWinId && cmd.parentTargetId) {
      const pid = parseExtTabId(cmd.parentTargetId);
      if (pid > 0) {
        try {
          const ptab = await chrome.tabs.get(pid);
          if (ptab && typeof ptab.windowId === 'number') parentWinId = ptab.windowId;
        } catch { /* ignore */ }
      }
    }
    if (parentWinId > 0) createOpts.windowId = parentWinId;
    const created = await chrome.tabs.create(createOpts);
    const tid = created && typeof created.id === 'number' ? created.id : 0;
    const wid = created && typeof created.windowId === 'number' ? created.windowId : parentWinId;
    if (tid > 0 && cmd.waitLoadMs) {
      const deadline = Date.now() + Math.min(15000, Math.max(500, Number(cmd.waitLoadMs) || 3000));
      while (Date.now() < deadline) {
        try {
          const cur = await chrome.tabs.get(tid);
          if (cur && cur.status === 'complete') break;
        } catch { break; }
        await new Promise(r => setTimeout(r, 150));
      }
    }
    return {
      ok: true,
      result: {
        targetId: `ext:${clientId}:${tid}`,
        tabId: tid,
        windowId: wid,
        browserContextId: wid > 0 ? `win:${wid}` : `ext:${clientId}`,
        browser,
        url: String((created && (created.pendingUrl || created.url)) || cmd.url),
      },
    };
  }

  if (type === 'FOCUS_TAB' || type === 'EXT_FOCUS_TAB') {
    const tabId = parseExtTabId(cmd.tabId || cmd.targetId);
    if (tabId <= 0 || !chrome.tabs) return { ok: false, error: 'Invalid tabId' };
    const updated = await chrome.tabs.update(tabId, { active: true });
    if (updated && typeof updated.windowId === 'number' && chrome.windows && typeof chrome.windows.update === 'function') {
      try { await chrome.windows.update(updated.windowId, { focused: true }); } catch { /* ignore */ }
    }
    return { ok: true, result: { tabId, focused: true } };
  }

  if (type === 'EXT_CLOSE_TAB') {
    const tabId = parseExtTabId(cmd.tabId || cmd.targetId);
    if (tabId <= 0 || !chrome.tabs) return { ok: false, error: 'Invalid tabId' };
    await chrome.tabs.remove(tabId);
    return { ok: true, result: { tabId, closed: true } };
  }

  if (type === 'REINJECT') {
    await reinjectSupportedTabs();
    return { ok: true, result: { reinjected: true } };
  }

  if (type === 'EXT_LIST_TABS') {
    if (!chrome.tabs || typeof chrome.tabs.query !== 'function') {
      return { ok: false, error: 'chrome.tabs.query unavailable' };
    }
    const queryObj = cmd.supportedOnly ? { url: EXT_SUPPORTED_TAB_PATTERNS } : {};
    const allTabs = await chrome.tabs.query(queryObj);
    let listed = (Array.isArray(allTabs) ? allTabs : [])
      .filter(t => t && typeof t.id === 'number' && (t.url || t.pendingUrl))
      .slice(0, 120);
    const accounts = new Map();
    if (cmd.injectedOnly) {
      const inside = await Promise.all(listed.map(t => execTypedTabScript(t.id, injectedPageInfo).catch(() => null)));
      listed.forEach((t, i) => { if (inside[i]) accounts.set(t.id, inside[i].account); });
      listed = listed.filter(t => accounts.has(t.id));
    }
    const tabs = listed
      .map(t => ({
        targetId: `ext:${clientId}:${t.id}`,
        tabId: t.id,
        windowId: typeof t.windowId === 'number' ? t.windowId : 0,
        browserContextId: typeof t.windowId === 'number' ? `win:${t.windowId}` : `ext:${clientId}`,
        browser,
        title: String(t.title || '').trim(),
        url: String(t.url || t.pendingUrl || '').trim(),
        active: Boolean(t.active),
        incognito: Boolean(t.incognito),
        account: accounts.get(t.id) || '',
      }));
    return { ok: true, result: { clientId, browser, tabs } };
  }

  if (type === 'EXT_WAIT_READY') {
    const tabId = parseExtTabId(cmd.tabId || cmd.targetId);
    if (tabId <= 0) return { ok: false, error: 'Invalid tabId' };
    const surface = String(cmd.surface || 'gemini_web').toLowerCase();
    const expectedHost = String(cmd.expectedHost || '').toLowerCase();
    const maxWaitMs = Math.max(1500, Math.min(20000, Number(cmd.maxWaitMs || 12000) || 12000));
    const waitForControls = Boolean(cmd.waitForControls);
    const t0 = Date.now();
    let composerSeenAt = 0;
    const controlsGraceMs = 5500;
    let last = { ready: false, urlMatched: false, composerReady: false, controlsReady: false, readyState: '' };
    const probeOnce = async () => {
      try {
        return await execTypedTabScript(tabId, (surf, expHost) => {
          const norm = s => String(s || '').replace(/\s+/g, ' ').trim();
          const isVis = el => {
            if (!el || !el.isConnected || !el.getBoundingClientRect) return false;
            const r = el.getBoundingClientRect();
            if (r.width <= 12 || r.height <= 12) return false;
            const cs = getComputedStyle(el);
            return cs.display !== 'none' && cs.visibility !== 'hidden';
          };
          const excluded = '#rebound-autocontinue-host, #rebound-aistudio-host, nav, aside, [role="dialog"], [role="alertdialog"]';
          const isExcl = el => Boolean(el && el.closest && el.closest(excluded));
          const href = String(location.href || '');
          const urlMatched = !expHost || href.toLowerCase().includes(expHost);
          const sels = [
            'textarea.message-input-textarea',
            'div.ql-editor[contenteditable="true"]',
            '[data-lexical-editor="true"][contenteditable="true"]',
            'div.ProseMirror[contenteditable="true"]',
            '[role="textbox"][contenteditable="true"]',
            'textarea#prompt-textarea',
            'textarea[aria-label*="prompt" i]',
            'textarea[placeholder]',
            'textarea',
          ];
          let composerEl = null;
          for (const sel of sels) {
            const hits = Array.from(document.querySelectorAll(sel)).filter(el => isVis(el) && !isExcl(el));
            if (hits.length) {
              hits.sort((a, b) => b.getBoundingClientRect().bottom - a.getBoundingClientRect().bottom);
              composerEl = hits[0];
              break;
            }
          }
          let controlsReady = false;
          if (surf === 'gemini_web') {
            controlsReady = Array.from(document.querySelectorAll('[data-test-id="bard-mode-menu-button"], button.gm-pill-btn, button[aria-label*="mode picker" i], button[aria-label*="model" i], .input-area-switch button')).some(el => isVis(el) && !isExcl(el));
          } else if (surf === 'claude_web') {
            controlsReady = Array.from(document.querySelectorAll('[data-testid="model-selector-dropdown"], button[aria-label*="model" i]')).some(el => isVis(el) && !isExcl(el))
              || Array.from(document.querySelectorAll('button')).some(b => isVis(b) && !isExcl(b) && /extended|thinking|effort/i.test(norm(b.innerText || b.getAttribute('aria-label'))));
          } else if (surf === 'ai_studio') {
            controlsReady = Array.from(document.querySelectorAll('[data-test-id="model-selector"], .model-selector-card, button[aria-label*="model" i]')).some(el => isVis(el) && !isExcl(el));
          } else if (surf === 'deepseek') {
            controlsReady = Array.from(document.querySelectorAll('button, [role="button"]')).some(b => isVis(b) && !isExcl(b) && /deepthink|r1|raisonnement|\u6df1\u5ea6\u601d\u8003/i.test(norm((b.innerText || '') + ' ' + (b.getAttribute('aria-label') || ''))));
          } else if (surf === 'qwen') {
            controlsReady = Array.from(document.querySelectorAll('[class*="model-selector"] button, button[aria-label*="model" i], [class*="model-selector"]')).some(el => isVis(el) && !isExcl(el))
              || Array.from(document.querySelectorAll('button, [role="button"]')).some(b => isVis(b) && !isExcl(b) && /\bthinking\b|think|raisonnement|\u6df1\u5ea6\u601d\u8003/i.test(norm((b.innerText || '') + ' ' + (b.getAttribute('aria-label') || ''))));
          } else {
            controlsReady = Array.from(document.querySelectorAll('[data-testid="model-switcher-dropdown-button"], button[aria-label*="Model" i]')).some(el => isVis(el) && !isExcl(el));
          }
          return {
            urlMatched,
            composerReady: Boolean(composerEl),
            controlsReady,
            readyState: String(document.readyState || ''),
            url: href,
          };
        }, [surface, expectedHost], 'ISOLATED');
      } catch {
        return null;
      }
    };
    while (Date.now() - t0 < maxWaitMs) {
      const p = await probeOnce();
      if (p) {
        last = p;
        if (p.urlMatched && p.composerReady) {
          if (!composerSeenAt) composerSeenAt = Date.now();
          const controlsOk = !waitForControls || p.controlsReady;
          const docComplete = p.readyState === 'complete';
          if ((docComplete && controlsOk) || (Date.now() - composerSeenAt >= controlsGraceMs)) {
            await new Promise(r => setTimeout(r, 700));
            const confirm = await probeOnce();
            if (confirm && confirm.urlMatched && confirm.composerReady) {
              return {
                ok: true,
                result: {
                  ready: confirm.readyState === 'complete' || (Date.now() - composerSeenAt >= controlsGraceMs),
                  urlMatched: confirm.urlMatched,
                  composerReady: confirm.composerReady,
                  controlsReady: confirm.controlsReady,
                  readyState: confirm.readyState,
                  elapsedMs: Date.now() - t0,
                },
              };
            }
            composerSeenAt = 0;
          }
        } else {
          composerSeenAt = 0;
        }
      }
      await new Promise(r => setTimeout(r, 300));
    }
    return {
      ok: true,
      result: {
        ready: Boolean(last.urlMatched && last.composerReady && last.readyState === 'complete'),
        urlMatched: Boolean(last.urlMatched),
        composerReady: Boolean(last.composerReady),
        controlsReady: Boolean(last.controlsReady),
        readyState: String(last.readyState || ''),
        elapsedMs: Date.now() - t0,
      },
    };
  }

  if (type === 'EXT_PROBE_TAB') {
    const tabId = parseExtTabId(cmd.tabId || cmd.targetId);
    if (tabId <= 0) return { ok: false, error: 'Invalid tabId' };
    const needles = Array.isArray(cmd.needles) ? cmd.needles.map(s => String(s || '').toLowerCase()).filter(Boolean) : [];
    const data = await execTypedTabScript(tabId, (projNeedles) => {
      const norm = s => String(s || '').replace(/\s+/g, ' ').trim();
      const isVis = el => {
        if (!el || !el.getBoundingClientRect) return false;
        const r = el.getBoundingClientRect();
        if (r.width <= 0 || r.height <= 0) return false;
        const cs = getComputedStyle(el);
        return cs.display !== 'none' && cs.visibility !== 'hidden';
      };
      let accountLabel = '';
      const acctNodes = Array.from(document.querySelectorAll(
        'a[aria-label*="Google" i], button[aria-label*="Google" i], button[aria-label*="Account" i], button[aria-label*="Compte" i], [data-testid="user-menu-button"]'
      ));
      for (const el of acctNodes) {
        const lbl = norm(el.getAttribute('aria-label') || el.innerText);
        if (/@/.test(lbl)) { accountLabel = lbl.slice(0, 120); break; }
      }
      const isStopBtn = b => {
        if (!isVis(b)) return false;
        const lbl = norm((b.getAttribute('aria-label') || '') + ' ' + (b.innerText || '')).toLowerCase();
        if (!lbl || /stop\s*sequence|add\s*stop|clear\s*stop|s[e\u00e9]quence.*arr[e\u00ea]t/i.test(lbl)) return false;
        return /^(stop|cancel|arr\u00eater|annuler)(\s+(response|generating|generation|streaming|request|run|r\u00e9ponse|la\s+g\u00e9n\u00e9ration|la\s+r\u00e9ponse))?$/i.test(lbl)
          || /\b(stop\s+(generating|response|streaming|run|execution)|cancel\s+(generation|request|run)|arr\u00eater\s+(la\s+g\u00e9n\u00e9ration|la\s+r\u00e9ponse))\b/i.test(lbl);
      };
      const streaming = Array.from(document.querySelectorAll('button, [role="button"]')).some(isStopBtn)
        || Boolean(document.querySelector('.message-input-right-button-stop, [data-is-streaming="true"]'));
      let autoState = null;
      try {
        const raw = document.documentElement && document.documentElement.dataset && document.documentElement.dataset.reboundAcState;
        if (raw) autoState = JSON.parse(raw);
      } catch { /* ignore */ }
      const bodySample = String((document.title || '') + ' ' + ((document.body && document.body.innerText) || '').slice(-4000)).toLowerCase();
      const mentionsProject = Array.isArray(projNeedles) && projNeedles.some(n => n && bodySample.includes(n));
      let mcpConnector = '';
      if (/gemini\.google\.com/i.test(String(location.hostname || ''))) {
        const normChip = s => String(s || '').replace(/[\u200B-\u200D\uFEFF]/g, '').replace(/\s+/g, ' ').replace(/^@+/, '').trim();
        const expandNeedles = new Set((Array.isArray(projNeedles) ? projNeedles : []).map(x => String(x || '').toLowerCase()).filter(Boolean));
        if (expandNeedles.has('rebound-mcp')) expandNeedles.add('easy-mcp');
        if (expandNeedles.has('easy-mcp')) expandNeedles.add('rebound-mcp');
        const needleArr = Array.from(expandNeedles);
        const chipCandidates = [];
        for (const el of Array.from(document.querySelectorAll('[data-at-mention-chip]'))) {
          const name = normChip(el.getAttribute('data-doc-chip-title') || el.textContent);
          if (!name) continue;
          const tool = String(el.getAttribute('data-mention-tool-name') || '').trim();
          const low = name.toLowerCase();
          let score = 0;
          if (tool.startsWith('custom_mcp__')) score += 40;
          if (/^rebound[- ]mcp\//i.test(name)) score += 30;
          if (needleArr.some(n => low.includes(n))) score += 50;
          chipCandidates.push({ name, score });
        }
        chipCandidates.sort((a, b) => b.score - a.score);
        if (chipCandidates.length && chipCandidates[0].score >= 30) {
          mcpConnector = chipCandidates[0].name;
        } else {
          const rawText = String((document.body && document.body.innerText) || '').slice(0, 12000);
          const re = /(?:@Rebound[- ]Mcp\/|Connecting to Rebound Mcp\/|\bRebound Mcp\/)([A-Za-z0-9_.-]+)/gi;
          const found = [];
          let m;
          while ((m = re.exec(rawText)) !== null) {
            const slug = String(m[1] || '').replace(/\.+$/, '').trim();
            if (slug) found.push(slug);
          }
          const matched = found.find(s => needleArr.some(n => s.toLowerCase() === n));
          if (matched) mcpConnector = 'Rebound Mcp/' + matched;
          else if (found.length) mcpConnector = 'Rebound Mcp/' + found[0];
        }
      }
      return {
        title: String(document.title || ''),
        url: String(location.href || ''),
        accountLabel,
        visible: document.visibilityState === 'visible',
        hasFocus: typeof document.hasFocus === 'function' ? document.hasFocus() : false,
        streaming,
        mentionsProject,
        mcpConnector,
        autoState,
      };
    }, [needles], 'ISOLATED');
    return { ok: true, result: data || {} };
  }

  if (type === 'EXT_CONFIGURE_TAB') {
    const tabId = parseExtTabId(cmd.tabId || cmd.targetId);
    if (tabId <= 0) return { ok: false, error: 'Invalid tabId' };
    const cfg = (cmd.config && typeof cmd.config === 'object') ? cmd.config : null;
    const surface = String(cmd.surface || 'gemini_web').toLowerCase();
    const wantModel = String(cmd.model || '').trim();
    const wantEffort = String(cmd.effort || 'high').trim();
    const doModelEffort = Boolean(cmd.configureModelEffort || wantModel);
    const data = await execTypedTabScript(tabId, async (surf, modelName, effortName, runModelEffort, acPayload) => {
      const sleep = ms => new Promise(r => setTimeout(r, ms));
      const norm = s => String(s || '').replace(/\s+/g, ' ').trim();
      const escapeRe = s => String(s || '').replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
      const isVis = el => {
        if (!el || !el.getBoundingClientRect) return false;
        const r = el.getBoundingClientRect();
        if (r.width <= 0 || r.height <= 0) return false;
        const cs = getComputedStyle(el);
        return cs.display !== 'none' && cs.visibility !== 'hidden';
      };
      const isOwnUi = el => Boolean(el && el.closest && el.closest('#rebound-autocontinue-host, #rebound-aistudio-host'));
      const isNavLink = el => Boolean(el && el.closest && el.closest('nav, aside, a[href]'));
      const firstVis = (sels, exclFn) => {
        for (const sel of sels) {
          for (const el of Array.from(document.querySelectorAll(sel))) {
            if (!isVis(el) || isOwnUi(el)) continue;
            if (exclFn && exclFn(el)) continue;
            return el;
          }
        }
        return null;
      };
      const scoreOpt = (lbl, needle) => {
        const l = norm(lbl).toLowerCase();
        const q = norm(needle).toLowerCase();
        if (!l || !q) return 0;
        if (l === q) return 1000;
        if (new RegExp('\\b' + escapeRe(q) + '\\b', 'i').test(l)) return 800 - Math.min(200, Math.abs(l.length - q.length));
        if (l.startsWith(q)) return 600 - Math.min(200, l.length);
        if (l.includes(q)) return 400 - Math.min(200, l.length);
        return 0;
      };
      const pickOpt = (needle, triggerEl) => {
        const menuSels = [
          '[role="menu"] [role="menuitem"]',
          '[role="menu"] [role="menuitemradio"]',
          '[role="listbox"] [role="option"]',
          'mat-option',
          '[data-radix-popper-content-wrapper] button',
          '[data-radix-popper-content-wrapper] [role="menuitem"]',
          '[class*="popover" i] [role="option"]',
          '[class*="popover" i] button',
          '[class*="dropdown" i] [role="option"]',
          '[class*="dropdown" i] li',
          '[class*="dropdown" i] button',
          '[class*="menu" i] [role="option"]',
        ];
        const collect = (sels, skipNav) => {
          const seen = new Set();
          const hits = [];
          for (const sel of sels) {
            for (const el of Array.from(document.querySelectorAll(sel))) {
              if (seen.has(el) || el === triggerEl || !isVis(el) || isOwnUi(el)) continue;
              if (skipNav && isNavLink(el)) continue;
              const lbl = norm(el.innerText || el.getAttribute('aria-label') || el.textContent);
              const sc = scoreOpt(lbl, needle);
              if (sc > 0) { seen.add(el); hits.push({ el, lbl, sc }); }
            }
          }
          hits.sort((a, b) => b.sc - a.sc || a.lbl.length - b.lbl.length);
          return hits;
        };
        let hits = collect(menuSels, false);
        if (!hits.length) hits = collect(['[role="menuitem"]', '[role="menuitemradio"]', '[role="option"]'], true);
        return hits.length ? hits[0] : null;
      };
      const waitClickOpt = async (needle, triggerEl, ms) => {
        const deadline = Date.now() + (ms || 2000);
        while (Date.now() < deadline) {
          const hit = pickOpt(needle, triggerEl);
          if (hit) { hit.el.click(); await sleep(420); return hit.lbl; }
          await sleep(140);
        }
        return '';
      };
      const dismissMenu = () => {
        try { document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', code: 'Escape', bubbles: true })); } catch {}
      };
      const readToggleOn = btn => {
        const pr = (btn.getAttribute('aria-pressed') || btn.getAttribute('data-state') || btn.getAttribute('aria-checked') || '').toLowerCase();
        const cls = String(btn.className || '').toLowerCase();
        return pr === 'true' || pr === 'on' || pr === 'checked' || /\b(selected|active|is-active|checked)\b/.test(cls);
      };
      const getModelTrigger = () => {
        const isRef = el => /resync|refresh|reload/i.test(norm((el.getAttribute('aria-label') || '') + ' ' + (el.getAttribute('title') || '') + ' ' + (el.className || '')));
        if (surf === 'gemini_web') return firstVis(['[data-test-id="bard-mode-menu-button"]', 'button[aria-label*="mode picker" i]', 'button[aria-label*="model" i]', '.input-area-switch button'], isRef);
        if (surf === 'claude_web') return firstVis(['[data-testid="model-selector-dropdown"]', 'button[aria-label*="model" i]']);
        if (surf === 'ai_studio') return firstVis(['[data-test-id="model-selector"]', '.model-selector-card', 'button[aria-label*="model" i]']);
        if (surf === 'deepseek') return null;
        if (surf === 'qwen') return firstVis(['[class*="model-selector"] button', 'button[aria-label*="model" i]', '[class*="model-selector"]']);
        return firstVis(['[data-testid="model-switcher-dropdown-button"]', 'button[aria-label*="Model" i]']);
      };
      const readLbl = el => el ? norm(el.innerText || el.getAttribute('aria-label') || el.textContent) : '';

      const actions = [];
      let modelApplied = !modelName;
      let modelVerified = !modelName;
      let observedModel = '';
      let effortApplied = true;
      let observedEffort = '';

      if (runModelEffort) {
        const maxAttempts = modelName ? 3 : 2;
        for (let attempt = 0; attempt < maxAttempts; attempt++) {
          if (modelName && !modelApplied) {
            if (surf === 'deepseek') {
              modelApplied = true; modelVerified = true; observedModel = 'DeepSeek';
              actions.push('deepseek_no_model_dropdown');
            } else {
              let doneDirect = false;
              if (surf === 'gemini_web') {
                const pills = Array.from(document.querySelectorAll('button.gm-pill-btn')).filter(el => isVis(el) && !isOwnUi(el));
                const scored = pills
                  .map(p => ({ el: p, lbl: norm((p.innerText || '') + ' ' + (p.getAttribute('title') || '')), sc: scoreOpt(norm((p.innerText || '') + ' ' + (p.getAttribute('title') || '')), modelName) }))
                  .filter(x => x.sc > 0)
                  .sort((a, b) => b.sc - a.sc);
                if (scored.length) {
                  const pill = scored[0].el;
                  const already = pill.getAttribute('aria-pressed') === 'true' || /\bactive\b/.test(String(pill.className || ''));
                  if (!already) { pill.click(); await sleep(380); actions.push('model_pill_clicked:' + norm(pill.innerText)); }
                  else actions.push('model_pill_already_active:' + norm(pill.innerText));
                  observedModel = norm(pill.innerText);
                  modelApplied = true;
                  modelVerified = true;
                  doneDirect = true;
                }
              }
              if (!doneDirect) {
                const trig = getModelTrigger();
                if (trig) {
                  const cur = readLbl(trig);
                  observedModel = cur;
                  if (scoreOpt(cur, modelName) > 0) {
                    modelApplied = true; modelVerified = true; actions.push('model_already_active:' + cur);
                  } else {
                    trig.click();
                    const picked = await waitClickOpt(modelName, trig, 1800);
                    if (picked) {
                      const afterLbl = readLbl(getModelTrigger() || trig);
                      observedModel = afterLbl || picked;
                      modelApplied = true;
                      modelVerified = scoreOpt(afterLbl, modelName) > 0;
                      actions.push(modelVerified ? ('model_selected_verified:' + afterLbl) : ('model_selected:' + picked));
                    } else {
                      dismissMenu();
                      await sleep(150);
                      actions.push('model_option_not_found:' + modelName);
                    }
                  }
                } else {
                  actions.push('model_selector_not_found');
                }
              }
            }
          } else if (!modelName) {
            const trig = getModelTrigger();
            if (trig) observedModel = readLbl(trig);
          }

          const wantHigh = /^(high|max|xhigh)$/i.test(effortName);
          const wantMaxExact = /^(max|xhigh)$/i.test(effortName);
          if (surf === 'gemini_web') {
            const badge = firstVis(['.gm-effort-badge']);
            if (badge) {
              const matchesWant = txt => {
                const low = norm(txt).toLowerCase();
                if (wantMaxExact) return /\b(max|xhigh)\b/.test(low);
                if (effortName.toLowerCase() === 'high') return /\bhigh\b/.test(low) && !/\b(xhigh|max)\b/.test(low);
                if (effortName.toLowerCase() === 'medium') return /\b(med|medium)\b/.test(low);
                if (effortName.toLowerCase() === 'low') return /\blow\b/.test(low);
                return low.includes(effortName.toLowerCase());
              };
              let cur = norm(badge.innerText || badge.getAttribute('aria-label'));
              if (!matchesWant(cur)) {
                let matched = false;
                for (let step = 0; step < 6; step++) {
                  badge.click(); await sleep(240);
                  cur = norm(badge.innerText || badge.getAttribute('aria-label'));
                  if (matchesWant(cur)) { matched = true; break; }
                }
                effortApplied = matched;
              }
              observedEffort = cur;
            }
          } else if (surf === 'claude_web') {
            const extBtn = Array.from(document.querySelectorAll('button')).find(b => isVis(b) && !isOwnUi(b) && /extended|thinking|effort/i.test(norm(b.innerText || b.getAttribute('aria-label'))));
            if (extBtn) {
              let isOn = readToggleOn(extBtn);
              if (wantHigh !== isOn) { extBtn.click(); await sleep(320); isOn = readToggleOn(extBtn); }
              effortApplied = wantHigh === isOn;
              observedEffort = isOn ? 'Extended thinking on' : 'Extended thinking off';
            }
          } else if (surf === 'deepseek') {
            const dtBtn = Array.from(document.querySelectorAll('button, [role="button"]')).find(b => isVis(b) && !isOwnUi(b) && /deepthink|r1|raisonnement|\u6df1\u5ea6\u601d\u8003/i.test(norm((b.innerText || '') + ' ' + (b.getAttribute('aria-label') || ''))));
            if (dtBtn) {
              let isOn = readToggleOn(dtBtn);
              if (wantHigh !== isOn) { dtBtn.click(); await sleep(320); isOn = readToggleOn(dtBtn); }
              effortApplied = wantHigh === isOn;
              observedEffort = isOn ? 'DeepThink on' : 'DeepThink off';
            }
          } else if (surf === 'qwen') {
            const qtBtn = Array.from(document.querySelectorAll('button, [role="button"]')).find(b => isVis(b) && !isOwnUi(b) && /\bthinking\b|think|raisonnement|\u6df1\u5ea6\u601d\u8003/i.test(norm((b.innerText || '') + ' ' + (b.getAttribute('aria-label') || ''))));
            if (qtBtn) {
              let isOn = readToggleOn(qtBtn);
              if (wantHigh !== isOn) { qtBtn.click(); await sleep(320); isOn = readToggleOn(qtBtn); }
              effortApplied = wantHigh === isOn;
              observedEffort = isOn ? 'Thinking on' : 'Thinking off';
            }
          } else if (surf === 'ai_studio') {
            const thinkSel = firstVis(['[data-test-id="thinking-level-select"]', '[aria-label*="thinking" i]']);
            if (thinkSel) {
              thinkSel.click();
              const picked = await waitClickOpt(effortName, thinkSel, 1400)
                || (wantMaxExact && (await waitClickOpt('xhigh', thinkSel, 500) || await waitClickOpt('max', thinkSel, 500)))
                || (wantHigh && await waitClickOpt('high', thinkSel, 500));
              if (!picked) dismissMenu();
              effortApplied = Boolean(picked);
              observedEffort = readLbl(thinkSel) || picked;
            }
          }

          if (modelApplied && effortApplied) break;
          if (attempt + 1 < maxAttempts) await sleep(650);
        }
      }

      let autoContinue = null;
      if (acPayload && typeof acPayload === 'object' && Object.keys(acPayload).length) {
        const docRoot = document.documentElement;
        for (let acTry = 0; acTry < 3; acTry++) {
          try { if (docRoot && docRoot.dataset) docRoot.dataset.reboundAcPendingConfig = JSON.stringify(acPayload); } catch {}
          if (window.__reboundAutoContinueControl && typeof window.__reboundAutoContinueControl.configure === 'function') {
            try {
              autoContinue = window.__reboundAutoContinueControl.configure(acPayload);
              if (docRoot && docRoot.dataset) delete docRoot.dataset.reboundAcPendingConfig;
            } catch {}
          } else {
            try { document.dispatchEvent(new CustomEvent('rebound-autocontinue-configure', { detail: acPayload })); } catch {}
          }
          if (!autoContinue && docRoot && docRoot.dataset && docRoot.dataset.reboundAcState) {
            try { autoContinue = JSON.parse(docRoot.dataset.reboundAcState); } catch {}
          }
          if (autoContinue && (acPayload.enabled === undefined || autoContinue.enabled === acPayload.enabled)) break;
          await sleep(350);
        }
      }
      const pendingQueued = Boolean(document.documentElement && document.documentElement.dataset && document.documentElement.dataset.reboundAcPendingConfig);
      return {
        ok: modelApplied && effortApplied,
        modelApplied,
        modelVerified,
        observedModel,
        effortApplied,
        observedEffort,
        actions,
        autoContinue: autoContinue ? Object.assign({ ok: true, live: true, pending: pendingQueued }, autoContinue) : (acPayload ? { ok: true, live: false, pending: pendingQueued, requested: acPayload } : null),
        autoState: autoContinue,
      };
    }, [surface, wantModel, wantEffort, doModelEffort, cfg], 'ISOLATED');
    if (!data) return { ok: false, error: 'The tab gave no result: settings not confirmed.' };
    return { ok: true, result: data };
  }

  if (type === 'EXT_SEND_PROMPT') {
    const tabId = parseExtTabId(cmd.tabId || cmd.targetId);
    if (tabId <= 0) return { ok: false, error: 'Invalid tabId' };
    const promptText = String(cmd.prompt || '');
    if (!promptText.trim()) return { ok: false, error: 'Empty prompt' };
    const surface = String(cmd.surface || 'gemini_web').toLowerCase();
    const connectorCandidates = Array.isArray(cmd.connectorCandidates)
      ? cmd.connectorCandidates.map(x => String(x || '').trim()).filter(Boolean)
      : [];
    const data = await execTypedTabScript(tabId, async (text, surf, connCands) => {
      const wait = ms => new Promise(r => setTimeout(r, ms));
      const norm = s => String(s || '').replace(/[\u200B-\u200D\uFEFF]/g, '').replace(/\s+/g, ' ').trim();
      const stripLeadingMcp = s => String(s || '').trimStart().replace(/^@(?:Rebound[- ]Mcp|easy-mcp)\/[A-Za-z0-9_.-]+\s*/i, '');
      const isVis = el => {
        if (!el || !el.isConnected || !el.getBoundingClientRect) return false;
        const r = el.getBoundingClientRect();
        if (r.width <= 12 || r.height <= 12) return false;
        const cs = getComputedStyle(el);
        return cs.display !== 'none' && cs.visibility !== 'hidden';
      };
      const excluded = '#rebound-autocontinue-host, #rebound-aistudio-host, nav, aside, [role="dialog"], [role="alertdialog"]';
      const isExcl = el => Boolean(el && el.closest && el.closest(excluded));
      const selectors = [
        'textarea.message-input-textarea',
        'div[contenteditable="true"][data-lexical-editor="true"]',
        'div.ql-editor[contenteditable="true"]',
        'div.ProseMirror[contenteditable="true"]',
        'div[contenteditable="true"][role="textbox"]',
        'textarea#prompt-textarea',
        'textarea[aria-label*="prompt" i]',
        'textarea[placeholder]',
        'textarea',
      ];
      const findComposer = () => {
        for (const sel of selectors) {
          const hits = Array.from(document.querySelectorAll(sel)).filter(el => isVis(el) && !isExcl(el));
          if (hits.length) {
            hits.sort((a, b) => b.getBoundingClientRect().bottom - a.getBoundingClientRect().bottom);
            return hits[0];
          }
        }
        return null;
      };
      let comp = null;
      for (let attempt = 0; attempt < 25 && !comp; attempt++) {
        comp = findComposer();
        if (!comp) await wait(200);
      }
      if (!comp) return { ok: false, submitVerified: false, error: 'Composer not found on tab' };

      const readComposer = el => norm(el.value !== undefined ? el.value : (el.innerText || el.textContent));
      const bodyNorm = norm(stripLeadingMcp(text));
      const headAnchor = bodyNorm.slice(0, 36);
      const tailAnchor = bodyNorm.length > 48 ? bodyNorm.slice(-36) : '';
      const minExpectedLen = Math.floor(bodyNorm.length * 0.85);
      const verifyTextIntegrity = el => {
        const cur = readComposer(el);
        const headOk = !headAnchor || cur.includes(headAnchor);
        const tailOk = !tailAnchor || cur.includes(tailAnchor);
        const tailOrderOk = !tailAnchor || cur.endsWith(tailAnchor) || (cur.lastIndexOf(tailAnchor) >= Math.max(0, cur.length - tailAnchor.length - 8));
        const lenOk = minExpectedLen <= 0 || cur.length >= minExpectedLen;
        return { intact: headOk && tailOk && tailOrderOk && lenOk, headOk, tailOk, tailOrderOk, lenOk, observedLen: cur.length };
      };
      const insertTextIntoComposer = async (el, val) => {
        el.focus();
        if (el.tagName === 'TEXTAREA' || el.tagName === 'INPUT') {
          const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
          const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set;
          if (setter) setter.call(el, val); else el.value = val;
          el.dispatchEvent(new Event('input', { bubbles: true }));
          el.dispatchEvent(new Event('change', { bubbles: true }));
        } else {
          const sel = window.getSelection();
          if (sel) {
            const range = document.createRange();
            range.selectNodeContents(el);
            sel.removeAllRanges();
            sel.addRange(range);
          }
          try { document.execCommand('selectAll', false); } catch { /* ignore */ }
          try { document.execCommand('delete', false); } catch { /* ignore */ }
          await wait(40);
          let pasted = false;
          try {
            const dt = new DataTransfer();
            dt.setData('text/plain', val);
            const ev = new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true });
            el.dispatchEvent(ev);
            for (let w = 0; w < 6; w++) {
              await wait(80);
              if (verifyTextIntegrity(el).intact) { pasted = true; break; }
            }
          } catch { /* ignore */ }
          if (!pasted) {
            try { document.execCommand('selectAll', false); document.execCommand('delete', false); } catch { /* ignore */ }
            await wait(30);
            try { document.execCommand('insertText', false, val); await wait(90); } catch { /* ignore */ }
          }
          if (!verifyTextIntegrity(el).intact) {
            el.textContent = val;
            el.dispatchEvent(new InputEvent('input', { bubbles: true, data: val, inputType: 'insertText' }));
          }
        }
      };

      const expectedNeedle = headAnchor.slice(0, 24);
      const checkSubmitted = () => {
        const curComp = findComposer();
        const curText = curComp ? readComposer(curComp) : '';
        const stillInComposer = expectedNeedle ? curText.includes(expectedNeedle) : curText.length > 0;
        let streaming = false;
        if (surf === 'deepseek') {
          streaming = Boolean(document.querySelector('button[aria-label*="Stop" i], button[aria-label*="Arr\u00eater" i], [data-is-streaming="true"], .ds-loading'));
        } else if (surf === 'qwen') {
          streaming = Boolean(document.querySelector('.message-input-right-button-stop, button[aria-label*="Stop" i], [data-is-streaming="true"]'));
        } else {
          const sb = document.querySelector('button[data-testid="stop-button"], button[aria-label*="Stop generating" i], button[aria-label*="Stop response" i], button[aria-label*="Arr\u00eater" i]');
          streaming = Boolean(sb && isVis(sb));
        }
        return { submitted: !stillInComposer, stillInComposer, streaming, chars: curText.length };
      };
      // A prompt typed while the chat answers stays in the box, and a draft there would be lost.
      const before = checkSubmitted();
      if (before.streaming) {
        return { ok: false, submitVerified: false, error: "The chat is still answering: nothing was sent. Wait until its status is no longer 'streaming'." };
      }
      if (before.chars > 0 && !before.stillInComposer) {
        return { ok: false, submitVerified: false, error: 'composer_not_empty: the input box already holds a draft: nothing was sent.' };
      }

      let chosenText = text;
      let connectorMention = '';
      let connectorChipVerified = null;
      const alreadyHasMcp = /^@(?:Rebound[- ]Mcp|easy-mcp)\//i.test(text.trimStart());
      if (surf === 'gemini_web' && Array.isArray(connCands) && connCands.length && !alreadyHasMcp) {
        let matched = false;
        for (let idx = 0; idx < connCands.length; idx++) {
          const cand = connCands[idx];
          const candText = `${cand} ${text}`;
          await insertTextIntoComposer(comp, candText);
          let chips = 0;
          for (let w = 0; w < 4; w++) {
            await wait(160);
            chips = comp.querySelectorAll ? comp.querySelectorAll('[data-at-mention-chip]').length : 0;
            if (chips > 0) break;
          }
          if (chips > 0) {
            chosenText = candText;
            connectorMention = cand;
            connectorChipVerified = true;
            matched = true;
            break;
          }
          if (idx === 0) {
            chosenText = candText;
            connectorMention = cand;
          }
        }
        if (!matched) {
          connectorChipVerified = false;
          if (connCands.length > 1) {
            await insertTextIntoComposer(comp, chosenText);
            await wait(160);
          }
        }
      } else {
        await insertTextIntoComposer(comp, chosenText);
      }

      let integrity = verifyTextIntegrity(comp);
      for (let i = 0; i < 6 && !integrity.intact; i++) {
        await wait(120);
        integrity = verifyTextIntegrity(comp);
      }
      if (!integrity.intact) {
        await insertTextIntoComposer(comp, chosenText);
        for (let i = 0; i < 5 && !integrity.intact; i++) {
          await wait(120);
          integrity = verifyTextIntegrity(comp);
        }
      }
      if (!integrity.intact) {
        return {
          ok: false,
          submitVerified: false,
          textConfirmed: false,
          integrity,
          error: !integrity.headOk
            ? 'Prompt head was not confirmed in composer after insertion'
            : (!integrity.tailOk || !integrity.tailOrderOk)
              ? 'Prompt tail missing or scrambled in composer after insertion'
              : 'Prompt length truncated in composer after insertion',
        };
      }

      const isExcludedControl = b => {
        if (isExcl(b)) return true;
        const label = norm((b.getAttribute('aria-label') || '') + ' ' + (b.innerText || '') + ' ' + (b.getAttribute('title') || '')).toLowerCase();
        return /\bstop\b|arr\u00eater|dictat|microphone|voice|speech|\bmicro\b|voix|deepthink|\bsearch\b|recherch|attach|upload|joindre|\u6df1\u5ea6\u601d\u8003|\u8054\u7f51\u641c\u7d22/.test(label) || b.getAttribute('aria-pressed') !== null;
      };
      const sendSelectors = [
        '.message-input-right-button-send',
        'button[data-testid="send-button"]',
        'button[aria-label*="Send" i]',
        'button[aria-label*="Envoyer" i]',
        'button.send-button',
        'button[type="submit"]',
      ];
      const clickSendOrEnter = async () => {
        const deadline = Date.now() + 3200;
        let sawDisabled = false;
        while (Date.now() < deadline) {
          for (const sel of sendSelectors) {
            const btns = Array.from(document.querySelectorAll(sel));
            for (const b of btns) {
              if (!isVis(b) || isExcludedControl(b)) continue;
              if (b.disabled || b.getAttribute('aria-disabled') === 'true') {
                sawDisabled = true;
                continue;
              }
              b.click();
              return { triggered: true, method: 'click', selector: sel };
            }
          }
          if (!sawDisabled && Date.now() + 1800 < deadline) {
            await wait(200);
            continue;
          }
          await wait(220);
        }
        if (sawDisabled) {
          return { triggered: false, method: 'send_disabled', error: 'Send button remained disabled' };
        }
        const curComp = findComposer() || comp;
        const form = curComp.closest && curComp.closest('form');
        if (form && typeof form.requestSubmit === 'function') {
          try { form.requestSubmit(); return { triggered: true, method: 'requestSubmit' }; } catch {}
        }
        curComp.focus();
        curComp.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', code: 'Enter', keyCode: 13, which: 13, bubbles: true, cancelable: true }));
        curComp.dispatchEvent(new KeyboardEvent('keyup', { key: 'Enter', code: 'Enter', keyCode: 13, which: 13, bubbles: true, cancelable: true }));
        return { triggered: true, method: 'enter_key' };
      };


      let attempts = 0;
      let lastTrigger = await clickSendOrEnter();
      if (!lastTrigger.triggered) {
        return { ok: false, submitVerified: false, textConfirmed: true, attempts: 0, error: lastTrigger.error || 'Could not trigger send' };
      }
      attempts += 1;
      let submitVerified = false;
      for (let checkIdx = 0; checkIdx < 2; checkIdx++) {
        await wait(650);
        const st = checkSubmitted();
        if (st.submitted) {
          submitVerified = true;
          break;
        }
        if (checkIdx === 0) {
          attempts += 1;
          lastTrigger = await clickSendOrEnter();
        }
      }
      const outRes = {
        ok: submitVerified,
        submitted: submitVerified,
        submitVerified,
        textConfirmed: true,
        method: lastTrigger.method || 'click',
        attempts,
        error: submitVerified ? '' : 'Prompt stayed in composer and streaming did not start after submit retry',
      };
      if (connectorMention) outRes.connectorMention = connectorMention;
      if (connectorChipVerified !== null) {
        outRes.connectorChipVerified = connectorChipVerified;
        if (!connectorChipVerified) {
          outRes.connectorWarning = 'Gemini Web did not convert the @Rebound Mcp/... mention into an active MCP connector chip; verify that the connector is installed in this Google account.';
        }
      }
      return outRes;
    }, [promptText, surface, connectorCandidates], 'ISOLATED');
    if (data && data.ok === false) return { ok: false, error: data.error || 'Send prompt failed', result: data };
    if (!data) return { ok: false, error: 'State unknown: the page changed while sending. Read the tab before sending again.' };
    return { ok: true, result: data };
  }

  if (type === 'EXT_READ_TAB') {
    const tabId = parseExtTabId(cmd.tabId || cmd.targetId);
    if (tabId <= 0) return { ok: false, error: 'Invalid tabId' };
    const maxChars = Math.max(200, Math.min(64000, Number(cmd.maxChars || 16000) || 16000));
    const surface = String(cmd.surface || 'gemini_web').toLowerCase();
    const data = await execTypedTabScript(tabId, (limit, surf) => {
      const norm = s => String(s || '').replace(/\s+/g, ' ').trim();
      // Answers keep their lines: code is unusable without them.
      const keep = s => String(s || '').trim();
      const lastChars = (s, n) => Array.from(s).slice(-n).join('');
      const firstChars = (s, n) => Array.from(s).slice(0, n).join('');
      // Never an account notice: the chat (both sides), the input box, the history (same list as web_agent_sessions.rs).
      const chatText = 'user-query, .user-query-container, model-response, message-content, .model-response-text, .response-content, ms-chat-turn, .font-user-message, .font-claude-response, .font-claude-message, [data-is-streaming], [data-testid="user-message"], [data-testid="user-prompt-bubble"], .ds-markdown, .ds-message, [data-message-author-role], .response-message-content, .user-message, .chat-user-message, textarea, [contenteditable="true"], nav, aside, bard-sidenav, mat-sidenav';
      const isChatText = el => Boolean((el.closest && el.closest(chatText)) || (el.querySelector && el.querySelector(chatText)));
      const isVis = el => {
        if (!el || !el.getBoundingClientRect) return false;
        const r = el.getBoundingClientRect();
        if (r.width <= 0 || r.height <= 0) return false;
        const cs = getComputedStyle(el);
        return cs.display !== 'none' && cs.visibility !== 'hidden';
      };
      const isOwnUi = el => Boolean(el && el.closest && el.closest('#rebound-autocontinue-host, #rebound-aistudio-host'));
      const isJunk = s => {
        const low = norm(s).toLowerCase();
        if (!low) return true;
        if (/^(more_vert|more_horiz|refresh|sync|menu|close|expand_more|expand_less|keyboard_arrow_down|arrow_drop_down|settings|tune|add|mic|send|stop)$/.test(low)) return true;
        return !/[a-z0-9]/i.test(low);
      };
      const firstVis = (sels, exclFn) => {
        for (const sel of sels) {
          for (const el of Array.from(document.querySelectorAll(sel))) {
            if (!isVis(el) || isOwnUi(el)) continue;
            if (exclFn && exclFn(el)) continue;
            return el;
          }
        }
        return null;
      };
      const isStopBtn = b => {
        if (!isVis(b)) return false;
        const lbl = norm((b.getAttribute('aria-label') || '') + ' ' + (b.innerText || '')).toLowerCase();
        if (!lbl || /stop\s*sequence|add\s*stop|clear\s*stop|s[e\u00e9]quence.*arr[e\u00ea]t/i.test(lbl)) return false;
        return /^(stop|cancel|arr\u00eater|annuler)(\s+(response|generating|generation|streaming|request|run|r\u00e9ponse|la\s+g\u00e9n\u00e9ration|la\s+r\u00e9ponse))?$/i.test(lbl)
          || /\b(stop\s+(generating|response|streaming|run|execution)|cancel\s+(generation|request|run)|arr\u00eater\s+(la\s+g\u00e9n\u00e9ration|la\s+r\u00e9ponse))\b/i.test(lbl);
      };
      let model = '';
      let effort = '';
      let streaming = false;
      const assistantTexts = [];
      const thoughtTexts = [];
      const collectThoughts = sels => {
        for (const sel of sels) {
          for (const el of Array.from(document.querySelectorAll(sel))) {
            if (isOwnUi(el)) continue;
            const clone = el.cloneNode(true);
            clone.querySelectorAll('button').forEach(x => x.remove());
            const t = String(clone.innerText || clone.textContent || '').trim();
            if (t && !thoughtTexts.includes(t)) thoughtTexts.push(t);
          }
        }
      };

      if (surf === 'gemini_web') {
        const isRef = el => /resync|refresh|reload/i.test(norm((el.getAttribute('aria-label') || '') + ' ' + (el.getAttribute('title') || '') + ' ' + (el.className || '')));
        const mBtn = firstVis(['[data-test-id="bard-mode-menu-button"]', 'button.gm-pill-btn[aria-pressed="true"]', 'button.gm-pill-btn.active', 'button[aria-label*="mode picker" i]', 'button[aria-label*="model" i]', '.input-area-switch button'], isRef);
        if (mBtn) {
          const t = norm(mBtn.innerText); const a = norm(mBtn.getAttribute('aria-label'));
          model = !isJunk(t) ? t : (!isJunk(a) ? a : '');
        }
        const eBadge = firstVis(['.gm-effort-badge', '#gemini-effort-slider-pill', '[data-effort]'], isRef);
        if (eBadge) {
          const raw = norm(eBadge.getAttribute('data-effort') || eBadge.innerText || eBadge.getAttribute('aria-label'));
          if (!isJunk(raw)) {
            const m = raw.match(/\b(xhigh|max|high|medium|low|extended|deep)\b/i);
            effort = m ? m[1].toLowerCase() : raw;
          }
        }
        streaming = Array.from(document.querySelectorAll('button')).some(isStopBtn);
        const wrappers = Array.from(document.querySelectorAll('model-response'));
        if (wrappers.length) {
          for (const r of wrappers) {
            const inner = r.querySelector('message-content') || r.querySelector('.markdown, .model-response-text');
            let t = keep(inner ? inner.innerText : r.innerText).replace(/^Gemini said\s*/i, '').trim();
            if (t && !/^Connecting to\b/i.test(t)) assistantTexts.push(t);
          }
        }
        collectThoughts(['model-thoughts', '.thoughts-container', '.thought-panel']);
      } else if (surf === 'claude_web') {
        const mBtn = firstVis(['[data-testid="model-selector-dropdown"]', 'button[aria-label*="model" i]']);
        if (mBtn) model = norm(mBtn.innerText || mBtn.getAttribute('aria-label'));
        streaming = Boolean(document.querySelector('button[aria-label*="Stop" i], button[aria-label*="Arr\u00eater" i], button[data-testid="stop-button"]'));
        for (const n of Array.from(document.querySelectorAll('[data-is-streaming], .font-claude-response, .font-claude-message'))) {
          const t = keep(n.innerText); if (t) assistantTexts.push(t);
        }
        collectThoughts(['[data-testid*="thinking" i]', '[class*="thinking-content" i]', '[class*="thought-content" i]']);
      } else if (surf === 'ai_studio') {
        const mBtn = firstVis(['[data-test-id="model-selector"]', '.model-selector-card', 'button[aria-label*="model" i]']);
        if (mBtn) model = norm(mBtn.innerText || mBtn.getAttribute('aria-label'));
        streaming = Array.from(document.querySelectorAll('button')).some(isStopBtn);
        for (const n of Array.from(document.querySelectorAll('ms-chat-turn[data-turn-role="Model"], .model-prompt-container'))) {
          const t = keep(n.innerText); if (t) assistantTexts.push(t);
        }
        collectThoughts(['ms-thought-chunk', '[class*="thought-content" i]', '[class*="thinking-content" i]']);
      } else if (surf === 'deepseek') {
        model = 'DeepSeek';
        streaming = Boolean(document.querySelector('button[aria-label*="Stop" i], button[aria-label*="Arr\u00eater" i], [data-is-streaming="true"], .ds-loading'));
        collectThoughts(['.ds-think-content', '.ds-thinking-content', '[data-testid="think-content"]']);
        for (const n of Array.from(document.querySelectorAll('.ds-markdown, [data-message-author-role="assistant"]'))) {
          const clone = n.cloneNode(true);
          clone.querySelectorAll('.ds-think-content, .ds-thinking-content, [data-testid="think-content"], button').forEach(x => x.remove());
          const t = keep(clone.innerText || clone.textContent); if (t) assistantTexts.push(t);
        }
      } else if (surf === 'qwen') {
        const mBtn = firstVis(['[class*="model-selector"] button', 'button[aria-label*="model" i]', '[class*="model-name"]']);
        model = mBtn ? norm(mBtn.innerText || mBtn.getAttribute('aria-label')) : 'Qwen';
        streaming = Boolean(document.querySelector('.message-input-right-button-stop, button[aria-label*="Stop" i], [data-is-streaming="true"]'));
        collectThoughts(['[class*="think-content"]', '[class*="thinking-content"]', '[data-testid="think-content"]']);
        for (const n of Array.from(document.querySelectorAll('.response-message-content.phase-answer, .response-message-content, [data-message-author-role="assistant"]'))) {
          const clone = n.cloneNode(true);
          clone.querySelectorAll('.qwen-chat-thinking-status-card-title-text, [class*="thinking-status"], [class*="think-content"], button').forEach(x => x.remove());
          const t = keep(clone.innerText || clone.textContent); if (t) assistantTexts.push(t);
        }
      } else {
        const mBtn = firstVis(['[data-testid="model-switcher-dropdown-button"]', 'button[aria-label*="Model" i]']);
        if (mBtn) model = norm(mBtn.innerText || mBtn.getAttribute('aria-label'));
        streaming = Boolean(document.querySelector('[data-testid="stop-button"], button[aria-label*="Stop" i], button[aria-label*="Arr\u00eater" i]'));
        for (const n of Array.from(document.querySelectorAll('[data-message-author-role="assistant"]'))) {
          const t = keep(n.innerText); if (t) assistantTexts.push(t);
        }
      }

      let autoContinue = null;
      try {
        if (window.__reboundAutoContinueControl && typeof window.__reboundAutoContinueControl.getState === 'function') {
          autoContinue = window.__reboundAutoContinueControl.getState();
        } else if (document.documentElement && document.documentElement.dataset && document.documentElement.dataset.reboundAcState) {
          autoContinue = JSON.parse(document.documentElement.dataset.reboundAcState);
        }
      } catch { /* ignore */ }

      let accountRisk = null;
      try {
        const riskNodes = Array.from(document.querySelectorAll('[role="alert"], [role="dialog"], [role="alertdialog"], [class*="banner" i], [class*="warning" i], [class*="error" i], [class*="notice" i], [class*="suspend" i], [class*="captcha" i], iframe[src*="turnstile" i], iframe[src*="captcha" i], p, div'));
        for (const el of riskNodes) {
          if (isOwnUi(el) || !isVis(el)) continue;
          if (el.tagName === 'IFRAME') {
            accountRisk = { kind: 'captcha_challenge', reason: 'CAPTCHA / Turnstile iframe detected', lockedUntilMs: 0, snippet: String(el.getAttribute('src') || 'captcha').slice(0, 140) };
            break;
          }
          if (isChatText(el)) continue;
          const raw = norm(el.innerText || el.textContent);
          if (!raw || raw.length < 12 || raw.length > 360) continue;
          const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
          if (/\b(?:votre\s+compte\s+a\s+ete\s+suspendu|compte\s+(?:suspendu|restreint|bloque|desactive)|infraction\s+aux?\s+politiques?\s+d['\u2019]utilisation|account\s+(?:has\s+been\s+)?(?:suspended|banned|disabled|restricted|locked|terminated)|violat(?:ed|ion\s+of)\s+(?:our\s+)?(?:usage\s+)?polic(?:y|ies)|terms\s+of\s+(?:use|service)\s+violation)\b/i.test(ascii) || /(?:\u8d26\u53f7\u5df2\u88ab(?:\u6682\u505c|\u5c01\u7981|\u9650\u5236)|\u8fdd\u53cd\u4f7f\u7528\u653f\u7b56)/.test(raw)) {
            accountRisk = { kind: 'account_suspended', reason: 'Account suspension / policy violation banner', lockedUntilMs: 0, snippet: raw.slice(0, 180) };
            break;
          }
          if (/\b(?:verify\s+you\s+are\s+(?:a\s+)?human|human\s+verification|verifiez\s+que\s+vous\s+etes\s+(?:un\s+)?humain|complete\s+(?:the\s+)?(?:captcha|security\s+check)|cloudflare\s+turnstile|unusual\s+activity|activite\s+inhabituelle)\b/i.test(ascii)) {
            const isUnusual = /\b(?:unusual\s+activity|activite\s+inhabituelle)\b/i.test(ascii);
            accountRisk = { kind: isUnusual ? 'unusual_activity' : 'captcha_challenge', reason: isUnusual ? 'Unusual activity warning' : 'Human verification / CAPTCHA', lockedUntilMs: 0, snippet: raw.slice(0, 180) };
            break;
          }
        }
      } catch { accountRisk = null; }

      const lastReply = assistantTexts.length ? assistantTexts[assistantTexts.length - 1] : '';
      const lastThought = thoughtTexts.length ? thoughtTexts[thoughtTexts.length - 1] : '';
      const status = document.readyState !== 'complete' ? 'loading' : (streaming ? 'streaming' : (assistantTexts.length > 0 ? 'done' : 'idle'));
      return {
        title: String(document.title || ''),
        url: String(location.href || ''),
        surface: surf,
        status,
        model,
        effort,
        streaming,
        messageCount: assistantTexts.length,
        turnCount: assistantTexts.length,
        lastReply: lastChars(lastReply, limit),
        lastResponse: lastChars(lastReply, limit),
        preview: firstChars(lastReply, 280),
        thoughtChars: lastThought.length,
        lastThought: lastChars(lastThought, limit),
        thoughtPreview: firstChars(lastThought, 280),
        autoContinue,
        autoState: autoContinue,
        accountRisk,
      };
    }, [maxChars, surface], 'ISOLATED');
    if (!data) return { ok: false, error: 'The tab gave no result (it may be loading): try again.' };
    return { ok: true, result: data };
  }

  if (type === 'EXT_UPLOAD_FILES') {
    const tabId = parseExtTabId(cmd.tabId || cmd.targetId);
    if (tabId <= 0) return { ok: false, error: 'Invalid tabId' };
    const files = Array.isArray(cmd.files) ? cmd.files : [];
    if (!files.length) return { ok: false, error: 'No files provided' };
    const selector = String(cmd.selector || '').trim();
    const data = await execTypedTabScript(tabId, (fileItems, explicitSel) => {
      const b64ToBytes = b64 => {
        const bin = atob(b64);
        const out = new Uint8Array(bin.length);
        for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
        return out;
      };
      const dt = new DataTransfer();
      for (const item of fileItems) {
        const bytes = b64ToBytes(item.dataBase64 || '');
        const f = new File([bytes], item.filename || 'file.bin', { type: item.mimeType || 'application/octet-stream' });
        dt.items.add(f);
      }
      let input = explicitSel ? document.querySelector(explicitSel) : null;
      if (explicitSel && (!input || input.tagName !== 'INPUT' || input.type !== 'file')) {
        return { ok: false, error: 'No file input matches the selector: nothing was sent.' };
      }
      if (!input) {
        const all = Array.from(document.querySelectorAll('input[type="file"]')).filter(
          i => !i.hasAttribute('webkitdirectory') && !i.hasAttribute('capture')
        );
        input = all[0] || null;
      }
      if (input && dt.files.length > 1 && !input.multiple) {
        return { ok: false, error: 'This file input takes a single file: nothing was sent.' };
      }
      if (input) {
        input.files = dt.files;
        input.dispatchEvent(new Event('input', { bubbles: true }));
        input.dispatchEvent(new Event('change', { bubbles: true }));
        return { ok: true, mode: 'extension_file_input', count: dt.files.length };
      }
      return { ok: false, error: 'No file input on this page: nothing was sent. Give trigger_selector for the button that opens the file chooser.' };
    }, [files, selector], 'ISOLATED');
    if (!data || data.ok === false) return { ok: false, error: (data && data.error) || 'Extension file upload failed' };
    return { ok: true, result: data };
  }

  return { ok: false, error: `Unknown extension bridge command: ${type}` };
}

async function executeExtensionCommands(commands) {
  if (!Array.isArray(commands) || !commands.length) return;
  for (const cmd of commands) {
    if (!cmd || typeof cmd !== 'object') continue;
    try {
      const outcome = await handleExtensionBridgeCommand(cmd);
      if (cmd.id) {
        await postLocalBridge('/api/ext/reply', {
          id: String(cmd.id),
          ok: Boolean(outcome && outcome.ok),
          result: outcome && outcome.result !== undefined ? outcome.result : {},
          error: (outcome && outcome.error) || '',
        }, false);
      }
    } catch (err) {
      if (cmd.id) {
        await postLocalBridge('/api/ext/reply', {
          id: String(cmd.id),
          ok: false,
          error: sanitizeErr(err),
        }, false).catch(() => {});
      }
    }
  }
}

function scheduleEventStreamReconnect() {
  if (extStreamReconnectTimer) return;
  const delay = extStreamBackoffMs;
  extStreamBackoffMs = Math.min(12000, Math.round(extStreamBackoffMs * 1.5));
  extStreamReconnectTimer = setTimeout(() => {
    extStreamReconnectTimer = null;
    connectLocalEventStream().catch(() => {});
  }, delay);
}

async function connectLocalEventStream() {
  if (extStreamRunning) return;
  // Set before the first await: two starts at once would open two streams, and the server keeps only one.
  extStreamRunning = true;
  const cfg = await readLocalBridgeConfig(false);
  if (!cfg) {
    extStreamRunning = false;
    scheduleEventStreamReconnect();
    return;
  }
  const ctrl = typeof AbortController === 'function' ? new AbortController() : null;
  extStreamAbort = ctrl;
  try {
    const clientId = await getExtensionClientId();
    const browser = detectExtensionBrowserName();
    const version = (chrome.runtime && chrome.runtime.getManifest && chrome.runtime.getManifest().version) || '';
    const qs = new URLSearchParams({ clientId, browser, version }).toString();
    const resp = await fetch(`http://127.0.0.1:${cfg.uiPort}/api/ext/events?${qs}`, {
      method: 'GET',
      headers: {
        'Accept': 'text/event-stream',
        'X-Ext-Token': cfg.extToken,
      },
      signal: ctrl ? ctrl.signal : undefined,
    });
    if (resp.status === 401) {
      cachedLocalBridge = null;
      throw new Error('Unauthorized extension stream token');
    }
    if (!resp.ok || !resp.body || typeof resp.body.getReader !== 'function') {
      throw new Error(`Extension stream HTTP ${resp.status}`);
    }
    extStreamBackoffMs = 2000;
    const reader = resp.body.getReader();
    const decoder = new TextDecoder('utf-8');
    let buffer = '';
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      buffer += decoder.decode(value, { stream: true });
      const blocks = buffer.split(/\r?\n\r?\n/);
      buffer = blocks.pop() || '';
      for (const block of blocks) {
        if (!block.trim() || block.trim().startsWith(':')) continue;
        let evName = 'message';
        const dataLines = [];
        for (const line of block.split(/\r?\n/)) {
          if (line.startsWith('event:')) evName = line.slice(6).trim();
          else if (line.startsWith('data:')) dataLines.push(line.slice(5).trim());
        }
        if (!dataLines.length) continue;
        let parsed = null;
        try { parsed = JSON.parse(dataLines.join('\n')); } catch { continue; }
        if (evName === 'ready') {
          if (parsed && parsed.bridgeVersion) {
            checkForExtensionUpdate(String(parsed.bridgeVersion)).catch(() => {});
          }
          runExtensionHeartbeat().catch(() => {});
        } else if (evName === 'tick') {
          broadcastExtensionTick(parsed && parsed.ts);
        } else if (evName === 'cmd' && parsed) {
          executeExtensionCommands([parsed]).catch(() => {});
        }
      }
    }
  } catch {
    cachedLocalBridge = null;
  } finally {
    extStreamRunning = false;
    if (extStreamAbort === ctrl) extStreamAbort = null;
    scheduleEventStreamReconnect();
  }
}

async function runExtensionHeartbeat() {
  if (extHeartbeatInFlight) return extHeartbeatInFlight;
  const task = (async () => {
    try {
      const clientId = await getExtensionClientId();
      const browser = detectExtensionBrowserName();
      const version = (chrome.runtime && chrome.runtime.getManifest && chrome.runtime.getManifest().version) || '';
      const tabs = await listSupportedExtensionTabs();
      const resp = await postLocalBridge('/api/ext/heartbeat', {
        clientId,
        browser,
        version,
        tabs,
      }, false);
      if (resp && resp.ok) {
        if (resp.bridgeVersion) {
          checkForExtensionUpdate(String(resp.bridgeVersion)).catch(() => {});
        }
        await syncAutoProjectsFromHeartbeat(resp.projects);
        await executeExtensionCommands(resp.commands);
      }
      return resp;
    } catch {
      return null;
    } finally {
      extHeartbeatInFlight = null;
    }
  })();
  extHeartbeatInFlight = task;
  return task;
}
let lastExtUpdateStatus = {
  runningVersion: (chrome.runtime && chrome.runtime.getManifest && chrome.runtime.getManifest().version) || '',
  availableVersion: '',
  needsManualUpdate: false,
  lastCheckedAt: 0,
};
let updateCheckInFlight = null;

async function readDiskManifestVersion() {
  try {
    const url = chrome.runtime.getURL('manifest.json');
    const resp = await fetch(url, { cache: 'no-store' });
    if (!resp.ok) return '';
    const data = await resp.json();
    return data && typeof data.version === 'string' ? data.version.trim() : '';
  } catch {
    return '';
  }
}

async function checkForExtensionUpdate(hintServerVersion) {
  if (updateCheckInFlight) return updateCheckInFlight;
  const task = (async () => {
    try {
      const runningVersion = (chrome.runtime && chrome.runtime.getManifest && chrome.runtime.getManifest().version) || '';
      if (!runningVersion) return lastExtUpdateStatus;
      let targetVersion = '';
      const diskVer = await readDiskManifestVersion();
      if (diskVer && ReboundProtocol.compareSemver(diskVer, runningVersion) > 0) {
        targetVersion = diskVer;
      }
      const candidates = [];
      if (hintServerVersion) candidates.push(String(hintServerVersion));
      for (const st of runtime.values()) {
        if (st && st.serverInfo && st.serverInfo.version) {
          candidates.push(String(st.serverInfo.version));
        }
      }
      for (const v of candidates) {
        if (ReboundProtocol.compareSemver(v, runningVersion) > 0) {
          if (!targetVersion || ReboundProtocol.compareSemver(v, targetVersion) > 0) {
            targetVersion = v;
          }
        }
      }
      const store = await chrome.storage.local.get([EXT_UPDATE_GUARD_KEY]);
      const guardState = store && store[EXT_UPDATE_GUARD_KEY] ? store[EXT_UPDATE_GUARD_KEY] : null;
      const plan = ReboundProtocol.planExtensionAutoReload({
        runningVersion,
        targetVersion,
        guardState,
        nowMs: Date.now(),
      });
      lastExtUpdateStatus = {
        runningVersion,
        availableVersion: targetVersion || runningVersion,
        needsManualUpdate: plan.reason === 'loop_guard',
        lastCheckedAt: Date.now(),
      };
      if (plan.shouldReload) {
        await chrome.storage.local.set({ [EXT_UPDATE_GUARD_KEY]: plan.nextGuard });
        if (inFlightToolCalls > 0) {
          pendingDeferredReload = true;
        } else {
          setTimeout(() => {
            try { chrome.runtime.reload(); } catch { /* ignore */ }
          }, 80);
        }
      } else if (plan.reason === 'up_to_date' && guardState &&
        ReboundProtocol.compareSemver(runningVersion, guardState.targetVersion) >= 0) {
        // Only once the update is really loaded: at startup the server version is not known yet.
        await chrome.storage.local.remove([EXT_UPDATE_GUARD_KEY]);
      }
      return lastExtUpdateStatus;
    } catch {
      return lastExtUpdateStatus;
    } finally {
      updateCheckInFlight = null;
    }
  })();
  updateCheckInFlight = task;
  return task;
}

async function reinjectSupportedTabs() {
  if (!chrome.tabs || !chrome.scripting) return;
  try {
    const aiTabs = await chrome.tabs.query({ url: ['https://aistudio.google.com/*'] });
    for (const tab of aiTabs) {
      if (!tab || typeof tab.id !== 'number') continue;
      try {
        await chrome.scripting.insertCSS({ target: { tabId: tab.id }, files: ['overlay.css'] });
      } catch { /* ignore */ }
      try {
        await chrome.scripting.executeScript({
          target: { tabId: tab.id },
          files: ['telemetry-main.js'],
          world: 'MAIN',
        });
      } catch { /* ignore */ }
      try {
        await chrome.scripting.executeScript({
          target: { tabId: tab.id },
          files: ['protocol.js', 'power.js', 'content.js'],
        });
      } catch { /* ignore */ }
    }
  } catch { /* ignore */ }
  try {
    const gemTabs = await chrome.tabs.query({ url: ['https://gemini.google.com/*', 'https://claude.ai/*'] });
    for (const tab of gemTabs) {
      if (!tab || typeof tab.id !== 'number') continue;
      try {
        await chrome.scripting.executeScript({
          target: { tabId: tab.id },
          files: ['autocontinue.js'],
        });
      } catch { /* ignore */ }
    }
  } catch { /* ignore */ }
  try {
    const chatAgentTabs = await chrome.tabs.query({ url: ['https://chat.deepseek.com/*', 'https://chat.qwen.ai/*'] });
    for (const tab of chatAgentTabs) {
      if (!tab || typeof tab.id !== 'number') continue;
      try {
        await chrome.scripting.executeScript({
          target: { tabId: tab.id },
          files: ['protocol.js', 'chat-agent.js', 'autocontinue.js'],
        });
      } catch { /* ignore */ }
    }
  } catch { /* ignore */ }
}

function ensureAutoUpdateAlarm() {
  try {
    if (chrome.alarms && typeof chrome.alarms.create === 'function') {
      chrome.alarms.create(AUTO_UPDATE_ALARM, { delayInMinutes: 1, periodInMinutes: 2 });
      chrome.alarms.create(EXT_HEARTBEAT_ALARM, { delayInMinutes: 0.5, periodInMinutes: 0.5 });
    }
  } catch { /* ignore */ }
}

if (chrome.alarms && chrome.alarms.onAlarm) {
  chrome.alarms.onAlarm.addListener(alarm => {
    if (alarm && alarm.name === AUTO_UPDATE_ALARM) {
      checkForExtensionUpdate('').catch(() => {});
    } else if (alarm && alarm.name === EXT_HEARTBEAT_ALARM) {
      runExtensionHeartbeat().catch(() => {});
      connectLocalEventStream().catch(() => {});
    }
  });
}

const AUTO_MULTI_DOWNLOAD_PATTERNS = [
  'https://aistudio.google.com/*',
  'https://gemini.google.com/*',
  'https://claude.ai/*',
  'https://chat.deepseek.com/*',
  'https://chat.qwen.ai/*',
  'https://chatgpt.com/*',
  'https://grok.com/*',
  'https://chat.mistral.ai/*',
  'https://www.perplexity.ai/*',
  'http://127.0.0.1/*',
  'http://localhost/*',
];

function ensureAutoMultiDownloadsAllowed() {
  try {
    const cs = typeof chrome !== 'undefined' && chrome.contentSettings && chrome.contentSettings.automaticDownloads;
    if (!cs || typeof cs.set !== 'function') return;
    for (const primaryPattern of AUTO_MULTI_DOWNLOAD_PATTERNS) {
      try {
        cs.set({ primaryPattern, setting: 'allow' }, () => { void chrome.runtime?.lastError; });
      } catch { /* ignore unsupported pattern */ }
    }
  } catch { /* ignore */ }
}

if (chrome.runtime && chrome.runtime.onInstalled) {
  chrome.runtime.onInstalled.addListener(() => {
    ensureAutoUpdateAlarm();
    ensureAutoMultiDownloadsAllowed();
    runExtensionHeartbeat().catch(() => {});
    connectLocalEventStream().catch(() => {});
    reinjectSupportedTabs().catch(() => {});
  });
}

if (chrome.runtime && chrome.runtime.onStartup) {
  chrome.runtime.onStartup.addListener(() => {
    ensureAutoUpdateAlarm();
    ensureAutoMultiDownloadsAllowed();
    checkForExtensionUpdate('').catch(() => {});
    runExtensionHeartbeat().catch(() => {});
    connectLocalEventStream().catch(() => {});
    reinjectSupportedTabs().catch(() => {});
  });
}

ensureAutoUpdateAlarm();
ensureAutoMultiDownloadsAllowed();
checkForExtensionUpdate('').catch(() => {});
runExtensionHeartbeat().catch(() => {});
connectLocalEventStream().catch(() => {});

let tabHeartbeatDebounce = null;
function scheduleTabHeartbeat() {
  if (tabHeartbeatDebounce) clearTimeout(tabHeartbeatDebounce);
  tabHeartbeatDebounce = setTimeout(() => {
    tabHeartbeatDebounce = null;
    runExtensionHeartbeat().catch(() => {});
  }, 1200);
}

if (chrome.tabs && chrome.tabs.onUpdated) {
  chrome.tabs.onUpdated.addListener((_tabId, changeInfo, tab) => {
    const url = String((changeInfo && changeInfo.url) || (tab && tab.url) || '');
    if (/(?:aistudio\.google\.com|gemini\.google\.com|claude\.ai|chat\.deepseek\.com|chat\.qwen\.ai)/i.test(url)) {
      if (changeInfo.status === 'complete' || changeInfo.url || changeInfo.title) {
        if (!extStreamRunning) connectLocalEventStream().catch(() => {});
        scheduleTabHeartbeat();
      }
    }
  });
}

if (typeof self !== 'undefined' && typeof self.addEventListener === 'function') {
  self.addEventListener('online', () => {
    loadStore()
      .then(({ projects }) => {
        const enabled = projects.filter(p => p && p.enabled && p.url);
        for (const p of enabled) {
          const st = getRuntime(p.id);
          st.sessionId = '';
          connectProject(p, true).catch(() => {});
        }
      })
      .catch(() => {});
  });
}

if (chrome.tabs && chrome.tabs.onRemoved) {
  chrome.tabs.onRemoved.addListener(tabId => {
    tabSessionSettings.delete(`tab_${tabId}`);
    scheduleTabHeartbeat();
  });
}

chrome.runtime.onMessage.addListener((msg, sender, sendResponse) => {
  handleMessage(msg, sender)
    .then(res => sendResponse(res))
    .catch(err => sendResponse({ ok: false, error: sanitizeErr(err) }));
  return true;
});
