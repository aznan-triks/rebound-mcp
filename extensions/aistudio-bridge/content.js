/* global chrome, ReboundProtocol */
(function () {
  'use strict';

  const BRIDGE_VERSION = '3.68.0';
  function compareBridgeSemver(a, b) {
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
  const transportKind = typeof window.__reboundCdpSend === 'function' ? 'cdp' : 'ext';
  const docRoot = typeof document !== 'undefined' ? document.documentElement : null;
  if (docRoot && docRoot.dataset) {
    const existingOwner = docRoot.dataset.reboundAistudioOwner || '';
    const existingTransport = docRoot.dataset.reboundAistudioTransport || '';
    const existingVersion = docRoot.dataset.reboundAistudioVersion || '';
    if (existingOwner && document.getElementById('rebound-aistudio-host')) {
      // Direct CDP always takes precedence over the browser extension on the same tab to prevent duplicate execution.
      if (existingTransport === 'cdp' && transportKind !== 'cdp') return;
      if (existingTransport === transportKind && existingVersion && compareBridgeSemver(existingVersion, BRIDGE_VERSION) >= 0) return;
    }
  }
  if (
    window.__reboundAiStudioBridgeLoaded &&
    window.__reboundAiStudioBridgeTransport === transportKind &&
    window.__reboundAiStudioBridgeVersion &&
    compareBridgeSemver(window.__reboundAiStudioBridgeVersion, BRIDGE_VERSION) >= 0
  ) {
    return;
  }
  let carryoverAiStudioState = null;
  if (docRoot && docRoot.dataset && docRoot.dataset.reboundAcState) {
    try {
      const prev = JSON.parse(docRoot.dataset.reboundAcState);
      if (prev && typeof prev === 'object' && prev.surface === 'ai_studio') {
        carryoverAiStudioState = prev;
      }
    } catch { /* ignore */ }
  }
  if (typeof window.__reboundAiStudioBridgeUnmount === 'function') {
    try { window.__reboundAiStudioBridgeUnmount(); } catch { /* ignore */ }
  }

  const P = window.ReboundProtocol;
  const PWR = window.ReboundAiStudioPower || null;
  if (!P) return;

  const instanceId = `as_${Date.now()}_${Math.random().toString(16).slice(2, 8)}`;
  try {
    document.dispatchEvent(new CustomEvent('rebound-aistudio-takeover', {
      detail: { instanceId, transport: transportKind, version: BRIDGE_VERSION },
    }));
  } catch { /* ignore */ }
  if (docRoot && docRoot.dataset) {
    docRoot.dataset.reboundAistudioOwner = instanceId;
    docRoot.dataset.reboundAistudioTransport = transportKind;
    docRoot.dataset.reboundAistudioVersion = BRIDGE_VERSION;
  }
  window.__reboundAiStudioBridgeLoaded = true;
  window.__reboundAiStudioBridgeVersion = BRIDGE_VERSION;
  window.__reboundAiStudioBridgeTransport = transportKind;

  let dead = false;
  // Chrome clears runtime.id in the pages of an extension that was reloaded: this copy is then an orphan.
  const readRuntimeId = () => (typeof chrome !== 'undefined' && chrome && chrome.runtime && chrome.runtime.id) || '';
  const hadRuntimeId = transportKind === 'ext' && Boolean(readRuntimeId());
  function isOwnerActive() {
    if (dead || (hadRuntimeId && !readRuntimeId())) return false;
    if (docRoot && docRoot.dataset && docRoot.dataset.reboundAistudioOwner && docRoot.dataset.reboundAistudioOwner !== instanceId) {
      return false;
    }
    return true;
  }

  let bridgeState = {
    projects: [],
    settings: {
      mode: 'full_auto',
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
    },
    systemPrompt: '',
    instructionConfig: null,
    stateVersion: '',
  };

  let tabMaxTurnsOverride = (carryoverAiStudioState && Number.isFinite(Number(carryoverAiStudioState.maxConsecutive)))
    ? Math.max(0, Math.round(Number(carryoverAiStudioState.maxConsecutive)))
    : null;
  let tabAutoModeOverride = (carryoverAiStudioState && (carryoverAiStudioState.mode === 'full_auto' || carryoverAiStudioState.mode === 'manual' || carryoverAiStudioState.mode === 'read_auto'))
    ? carryoverAiStudioState.mode
    : '';

  function getEffectiveMode() {
    if (tabAutoModeOverride === 'full_auto' || tabAutoModeOverride === 'manual' || tabAutoModeOverride === 'read_auto') {
      return tabAutoModeOverride;
    }
    return (bridgeState.settings && bridgeState.settings.mode) || 'full_auto';
  }

  function getTurnCap() {
    if (tabMaxTurnsOverride !== null) return tabMaxTurnsOverride;
    const raw = bridgeState.settings && bridgeState.settings.maxConsecutiveTurns;
    if (raw === 0 || raw === '0') return 0; // unlimited
    const n = Number(raw);
    return Number.isFinite(n) && n >= 0 ? Math.round(n) : 25;
  }

  function getAiStudioAutoStateSnapshot() {
    const mode = getEffectiveMode();
    const cap = getTurnCap();
    return {
      surface: 'ai_studio',
      version: BRIDGE_VERSION,
      enabled: mode !== 'manual',
      mode,
      status: executing ? 'executing' : (aborted ? 'stopped' : 'watching'),
      consecutiveCount: consecutiveAutoTurns,
      maxConsecutive: cap,
      maxTurns: cap,
      thinkingLevel: currentThinkingLevel,
      updatedAtMs: Date.now(),
    };
  }

  function publishAiStudioAutoState() {
    if (!docRoot || !docRoot.dataset) return;
    try {
      docRoot.dataset.reboundAcState = JSON.stringify(getAiStudioAutoStateSnapshot());
    } catch { /* ignore */ }
  }

  function applyAiStudioExternalConfig(raw) {
    if (!raw || typeof raw !== 'object') return getAiStudioAutoStateSnapshot();
    const rawEnabled = raw.enabled !== undefined
      ? raw.enabled
      : (raw.autoContinue !== undefined ? raw.autoContinue : raw.auto_continue);
    if (typeof rawEnabled === 'boolean') {
      tabAutoModeOverride = rawEnabled ? 'full_auto' : 'manual';
      if (rawEnabled) {
        aborted = false;
        pausedByManualStop = false;
      }
    }
    const rawMax = raw.maxConsecutive !== undefined
      ? raw.maxConsecutive
      : (raw.maxTurns !== undefined ? raw.maxTurns : raw.max_turns);
    if (rawMax !== undefined && rawMax !== null && rawMax !== '') {
      const n = Number(rawMax);
      if (Number.isFinite(n) && n >= 0) {
        tabMaxTurnsOverride = Math.min(5000, Math.round(n));
      }
    }
    if (raw.resetCounters === true) {
      consecutiveAutoTurns = 0;
      turnLimitWrapUpSent = false;
    }
    publishAiStudioAutoState();
    try { renderUI(); } catch { /* ignore before UI mounts */ }
    if (tabAutoModeOverride === 'full_auto') {
      try { maybeSendImmediateQuotaWrapUpOnAutoEnable().then(sent => { if (!sent) scanLatestTurn().catch(() => {}); }).catch(() => {}); } catch { /* ignore */ }
    }
    return getAiStudioAutoStateSnapshot();
  }

  function consumeAiStudioPendingConfig(detail) {
    let payload = (detail && typeof detail === 'object') ? detail : null;
    if (!payload && docRoot && docRoot.dataset && docRoot.dataset.reboundAcPendingConfig) {
      try {
        payload = JSON.parse(docRoot.dataset.reboundAcPendingConfig);
      } catch {
        payload = null;
      }
      delete docRoot.dataset.reboundAcPendingConfig;
    }
    if (payload) applyAiStudioExternalConfig(payload);
  }

  function resolveWrapUpMcpName() {
    const defProj = typeof resolveDefaultProjectName === 'function' ? resolveDefaultProjectName() : '';
    if (defProj) return '@Rebound Mcp/' + defProj;
    const list = (bridgeState && Array.isArray(bridgeState.projects)) ? bridgeState.projects : [];
    const first = list.find(p => p && p.enabled !== false && p.connected && p.name);
    if (first && first.name) return '@Rebound Mcp/' + first.name;
    return 'Rebound MCP / @Rebound Mcp/<project>';
  }

  async function maybeSendImmediateQuotaWrapUpOnAutoEnable() {
    if (!isOwnerActive() || executing || aborted) return false;
    if (getEffectiveMode() !== 'full_auto') return false;
    const wrapEnabled = !(bridgeState.settings && bridgeState.settings.autoWrapUpEnabled === false);
    if (!wrapEnabled || sessionWrapUpSent) return false;
    if (typeof P.buildSessionQuotaWrapUpNotice !== 'function') return false;
    if (typeof findModelTurns !== 'function' || !findModelTurns().length) return false;
    if (typeof findStopButton === 'function' && findStopButton()) return false;
    if (PWR && typeof PWR.readDomTokenCount === 'function') {
      const domTok = PWR.readDomTokenCount(document);
      if (domTok && domTok.totalTokens > 0) {
        updateTelemetry({ totalTokens: Math.max(Number(liveTelemetry.totalTokens || 0), domTok.totalTokens), contextWindow: domTok.contextWindow || liveTelemetry.contextWindow });
      }
    }
    const wrapThreshold = Math.max(50, Math.min(99, Number(bridgeState.settings && bridgeState.settings.autoWrapUpPct) || 90));
    const ctxLimitNow = Number(liveTelemetry.contextWindow || 1048576) || 1048576;
    const ctxPctNow = liveTelemetry.totalTokens ? Math.round((liveTelemetry.totalTokens / ctxLimitNow) * 100) : 0;
    if (ctxPctNow < wrapThreshold) return false;
    const qNotice = P.buildSessionQuotaWrapUpNotice(ctxPctNow, wrapThreshold, 'context_' + ctxPctNow + 'pct', { mcpName: resolveWrapUpMcpName() });
    if (!qNotice) return false;
    const okSent = await submitPromptToAiStudio(qNotice, []);
    if (!okSent) return false;
    sessionWrapUpSent = true;
    addLog({ kind: 'info', label: 'Auto wrap-up sent on Auto enable (' + ctxPctNow + '% >= ' + wrapThreshold + '% context quota)', ok: true });
    renderUI(true);
    return true;
  }

  function syncRuntimeFromBridgeSettings() {
    const s = (bridgeState && bridgeState.settings) || {};
    if (PWR && typeof PWR.setVirtualCursorEnabled === 'function') {
      PWR.setVirtualCursorEnabled(s.virtualCursor !== false);
    }
    try {
      if (sessionStorage.getItem(AUTOPILOT_TAB_KEY) == null) {
        if (typeof s.autoPilot === 'boolean') autoPilotEnabled = s.autoPilot;
      }
      if (sessionStorage.getItem(DYN_THINKING_TAB_KEY) == null) {
        if (typeof s.dynamicThinking === 'boolean') dynamicThinkingEnabled = s.dynamicThinking;
      }
    } catch { /* ignore */ }
  }

  let drawerOpen = false;
  let harnessConfirmOpen = false;
  let harnessDraft = '';
  const HARNESS_COMMAND = '/rebound-harness';
  function buildHarnessCommandPrompt(projectName) {
    const cleanProj = String(projectName || '').trim();
    const scope = cleanProj ? ` for project "${cleanProj}"` : '';
    return `${HARNESS_COMMAND}${scope} — Call use_skill(name="rebound-harness") first: it says who and where you are and which AI tools this user has. Follow it to check and complete how agents start on this project, for these tools only, without duplicating inherited layers or overwriting user rules.`;
  }
  let executing = false;
  let executingStartedAt = 0;
  let execSeq = 0;
  const openDetailsKeys = new Set();
  let aborted = false;
  let pausedByManualStop = false;
  let consecutiveAutoTurns = 0;
  let sessionWrapUpSent = false;
  let turnLimitWrapUpSent = false;
  let consecutiveSmoothTurns = 0;
  let activeProfileId = '';
  let currentThinkingLevel = 'high';
  let autoPilotEnabled = true;
  let dynamicThinkingEnabled = false;
  let lastAutoThinkingTurn = -99;
  let lastOutputLength = 0;
  let autoMaxOutputAppliedForUrl = '';
  let activeMediaTask = null;
  let maxTokensRecoveredTurns = new Set();
  let transientRetryState = {
    turnKey: '',
    attempts: 0,
    maxAttempts: 4,
    nextAt: 0,
    kind: '',
    reason: '',
    triedModels: [],
    inProgress: false,
  };
  let liveTelemetry = { promptTokens: 0, outputTokens: 0, thoughtsTokens: 0, totalTokens: 0, contextWindow: 1048576, finishReason: '', model: '' };
  let lastReportedTelemetryAt = 0;
  let swarmTasksText = '';
  let swarmUseWorktrees = true;
  let swarmOpenCompare = true;
  let lastUrl = location.href;
  let lastSyncedChatTitle = '';
  let lastTitleCheckAt = 0;
  let pendingManual = null; // { calls, turnId, turnSig }
  let pendingSend = null; // { text, media, native }: tool results waiting for a free chat box
  let ownComposerText = ''; // last text Rebound wrote in the chat box: anything else there is the user's draft
  // Conversation identity. Any change of conversation raises execSeq, which cancels whatever was started before it.
  let conversationId = newConversationId();
  let generationSeen = false; // an answer was written in this conversation while we watched: before that, all is history
  let threadAnchor = null; // { first, last, text }: what identifies a chat that has no address yet (/new_chat)
  let saveCheckUntil = 0; // after /new_chat got its address, the page may still draw the previous conversation
  let injectAttemptKey = '';
  const notifiedAskTurnSigs = new Set();

  function isUserDictatingInAiStudio() {
    try {
      const input = findPromptInput();
      const zone = (input && input.closest && input.closest('ms-prompt-box, .prompt-box, .prompt-input-wrapper, footer, form'))
        || (input && input.parentElement && input.parentElement.parentElement)
        || document;
      if (!zone || typeof zone.querySelectorAll !== 'function') return false;
      const activeLabelRe = /\b(?:stop\s+(?:microphone|mic|dictat\w*|listening|recording|voice|audio)|cancel\s+(?:dictat\w*|recording)|arreter\s+(?:le\s+micro(?:phone)?|l['’]?ecoute|la\s+dictee|l['’]?enregistrement)|ecoute\s+en\s+cours)\b/i;
      const micRe = /\b(?:mic|micro|microphone|dictat\w*|dictee|voice|speech|voix|audio)\b/i;
      const activeClsRe = /(?:^|[\s_-])(?:recording|listening|dictating|transcribing|mic[-_]?active|is[-_]?recording)(?:$|[\s_-])/i;
      for (const b of zone.querySelectorAll('button, [role="button"]')) {
        if (b.closest && b.closest('#rebound-aistudio-host')) continue;
        const rect = typeof b.getBoundingClientRect === 'function' ? b.getBoundingClientRect() : null;
        if (rect && rect.width <= 0 && rect.height <= 0) continue;
        const raw = `${b.getAttribute('aria-label') || ''} ${b.getAttribute('title') || ''} ${b.textContent || ''}`;
        const ascii = (raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw).toLowerCase();
        if (activeLabelRe.test(ascii)) return true;
        if (micRe.test(ascii) && (b.getAttribute('aria-pressed') === 'true' || b.getAttribute('data-recording') === 'true' || activeClsRe.test(String(b.className || '')))) {
          return true;
        }
      }
    } catch { /* ignore */ }
    return false;
  }

  function hasLiveAskTag(text) {
    const raw = String(text || '');
    if (!/\[REBOUND_ASK\]/i.test(raw)) return false;
    const stripped = raw
      .replace(/```[\s\S]*?```/g, ' ')
      .replace(/`[^`\n]+`/g, ' ');
    const tail = stripped.slice(-260);
    return /(?:^|\n)\s*(?:[-*]\s*)?\[REBOUND_ASK\]\s*$/i.test(tail);
  }

  function extractAskSnippet(text) {
    const cleaned = String(text || '')
      .replace(/\[REBOUND_(?:ASK|DONE|CONTINUE|WAIT(?::[^\]]+)?)\]/gi, '')
      .trim();
    if (!cleaned) return '';
    const lines = cleaned.split(/\r?\n/).map(l => l.trim()).filter(Boolean);
    if (!lines.length) return '';
    let out = lines[lines.length - 1];
    if (out.length < 40 && lines.length >= 2) {
      out = `${lines[lines.length - 2]} ${out}`;
    }
    return out.length > 180 ? out.slice(0, 177) + '...' : out;
  }

  function notifyAgentAsk(turnSig, reason, snippet) {
    const key = String(turnSig || '').trim();
    if (!key || notifiedAskTurnSigs.has(key)) return;
    notifiedAskTurnSigs.add(key);
    if (notifiedAskTurnSigs.size > 60) {
      notifiedAskTurnSigs.delete(notifiedAskTurnSigs.values().next().value);
    }
    const msg = {
      type: 'NOTIFY_AGENT_ASK',
      source: 'Google AI Studio',
      chatTitle: detectChatTitle(),
      turnKey: key,
      reason: reason || 'ask',
      snippet: String(snippet || '').trim().slice(0, 220),
    };
    // 3 retries (5s, 10s, 15s), then forget the key so a later pass can try again.
    const send = left => sendBg(msg)
      .then(r => { if (!r || r.ok === false || r.reason === 'extension_only') throw new Error('not sent'); })
      .catch(() => {
        if (left > 0) setTimeout(() => send(left - 1), 5000 * (4 - left));
        else notifiedAskTurnSigs.delete(key);
      });
    send(3);
  }
  let activityLog = [];
  let lastInjection = { url: '', configKey: '', profileName: '', projects: [], action: '', verified: false, verifyNote: '', projectCount: 0, toolCount: 0 };
  let injectingNow = false;
  let injectInFlight = null;
  let injectAttemptsForUrl = 0;
  let lastStateRefreshAt = 0;
  let refreshInFlight = null;

  const PRESET_SEL_STORAGE_KEY = 'rebound_aistudio_preset_projects_v1';
  const PRESET_SEL_TAB_KEY = 'rebound_aistudio_tab_preset_v1';
  const PROFILE_TAB_KEY = 'rebound_aistudio_tab_profile_v1';
  const AUTOPILOT_TAB_KEY = 'rebound_aistudio_tab_autopilot_v1';
  const DYN_THINKING_TAB_KEY = 'rebound_aistudio_tab_dynthinking_v1';
  let selectedProjectIds = null; // null = default to all connected; Set<string> = explicit user subset
  let userClearedSelection = false;

  function loadSavedPresetSelection() {
    try {
      // Per-tab sessionStorage takes precedence so concurrent AI Studio tabs can target different projects independently.
      const tabRaw = sessionStorage.getItem(PRESET_SEL_TAB_KEY);
      const raw = tabRaw || localStorage.getItem(PRESET_SEL_STORAGE_KEY);
      if (raw) {
        const parsed = JSON.parse(raw);
        if (parsed && Array.isArray(parsed.ids)) {
          selectedProjectIds = new Set(parsed.ids.map(String));
          userClearedSelection = Boolean(parsed.cleared);
        }
      }
      const savedProf = sessionStorage.getItem(PROFILE_TAB_KEY);
      if (savedProf) {
        activeProfileId = savedProf;
        const pObj = PWR && typeof PWR.getAgentProfile === 'function' ? PWR.getAgentProfile(savedProf) : null;
        if (pObj && pObj.thinking) currentThinkingLevel = pObj.thinking;
      }
      const savedAutoPilot = sessionStorage.getItem(AUTOPILOT_TAB_KEY);
      if (savedAutoPilot === '0') {
        autoPilotEnabled = false;
      } else if (savedAutoPilot === '1') {
        autoPilotEnabled = true;
      }
      const savedDynThinking = sessionStorage.getItem(DYN_THINKING_TAB_KEY);
      if (savedDynThinking === '0') {
        dynamicThinkingEnabled = false;
      } else if (savedDynThinking === '1') {
        dynamicThinkingEnabled = true;
      }
    } catch {
      // ignore storage restrictions
    }
  }

  function savePresetSelection() {
    try {
      if (selectedProjectIds == null) {
        sessionStorage.removeItem(PRESET_SEL_TAB_KEY);
        localStorage.removeItem(PRESET_SEL_STORAGE_KEY);
      } else {
        const serialized = JSON.stringify({
          ids: [...selectedProjectIds],
          cleared: userClearedSelection,
        });
        sessionStorage.setItem(PRESET_SEL_TAB_KEY, serialized);
        localStorage.setItem(PRESET_SEL_STORAGE_KEY, serialized);
      }
    } catch {
      // ignore storage restrictions
    }
  }

  loadSavedPresetSelection();

  // Track already-seen / already-executed model turn signatures so history never replays.
  const seenTurnSignatures = new Set();
  const textStability = new Map(); // turnKey -> { text, since }
  let lastProcessedTurnEl = null;
  let lastProcessedRaw = '';
  let runawayStoppedTurn = -1;
  let scanTimer = null;
  let stabilityTimer = null;

  let shownInRebound = false;
  let shownAskedAt = 0;
  function sendBg(msg) {
    if (typeof window.__reboundCdpSend === 'function') {
      return Promise.resolve(window.__reboundCdpSend(msg)).catch(err => ({
        ok: false,
        error: err && err.message ? err.message : String(err),
      }));
    }
    return new Promise(resolve => {
      let settled = false;
      const msgType = msg && msg.type ? String(msg.type) : 'rpc';
      const timeoutMs = msgType === 'EXECUTE_CALLS' ? 210000 : 30000;
      const done = payload => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        resolve(payload);
      };
      const timer = setTimeout(() => {
        done({ ok: false, error: `Extension bridge reply timed out (${msgType})` });
      }, timeoutMs);
      try {
        chrome.runtime.sendMessage(msg, resp => {
          if (chrome.runtime.lastError) {
            const em = chrome.runtime.lastError.message || '';
            if (/Extension context invalidated/i.test(em)) {
              dead = true;
            }
            done({ ok: false, error: em });
            return;
          }
          done(resp || { ok: false, error: 'Empty response' });
        });
      } catch (err) {
        const em = err && err.message ? err.message : String(err);
        if (/Extension context invalidated/i.test(em)) {
          dead = true;
        }
        done({ ok: false, error: em });
      }
    });
  }

  function addLog(entry) {
    activityLog.unshift(Object.assign({ ts: new Date().toLocaleTimeString() }, entry));
    if (activityLog.length > 20) activityLog.length = 20;
    renderUI();
  }

  function bgSleep(ms) {
    const wait = Math.max(0, Number(ms) || 0);
    if (
      wait > 0 &&
      typeof document !== 'undefined' &&
      document.hidden &&
      typeof window !== 'undefined' &&
      typeof window.__reboundCdpSend === 'function'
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
        Promise.resolve(window.__reboundCdpSend({ type: 'SLEEP_MS', ms: wait }))
          .then(finish, finish);
      });
    }
    return new Promise(resolve => setTimeout(resolve, wait));
  }

  // ---- AI Studio DOM Adapters (multi-strategy, resilient to Angular updates) ----

  function isVisible(el) {
    if (!el || !el.isConnected) return false;
    if (el.closest && el.closest('[hidden]')) return false;
    const minimized = typeof document !== 'undefined' &&
      document.hidden &&
      typeof window !== 'undefined' &&
      (window.innerWidth === 0 || window.innerHeight === 0);
    if (!minimized) {
      if (el.getClientRects().length === 0) return false;
      const rect = el.getBoundingClientRect();
      if (rect.width === 0 && rect.height === 0) return false;
    }
    const style = getComputedStyle(el);
    return style.display !== 'none' && style.visibility !== 'hidden' && style.opacity !== '0';
  }

  function isButtonDisabled(btn) {
    if (!btn) return true;
    return Boolean(
      btn.disabled ||
      btn.getAttribute('aria-disabled') === 'true' ||
      btn.classList.contains('disabled') ||
      btn.classList.contains('mat-mdc-button-disabled')
    );
  }

  function cleanButtonText(btn) {
    if (!btn) return '';
    const clone = btn.cloneNode(true);
    clone.querySelectorAll('mat-icon, .material-symbols-outlined, .material-icons, .google-symbols').forEach(n => n.remove());
    return (clone.textContent || '').replace(/\s+/g, ' ').trim();
  }

  const STOP_BTN_SELECTORS = [
    'ms-run-button button.stoppable',
    'ms-run-button button[aria-label*="Stop" i]',
    'ms-run-button button[aria-label*="Arr\u00eat" i]',
    'ms-run-button button[aria-label*="Arret" i]',
    '.run-button.stoppable',
    'button[aria-label*="Stop generating" i]',
    'button[aria-label*="Arr\u00eater" i]',
    'button[aria-label*="Cancel" i][class*="run"]',
    'button[aria-label*="Annuler" i][class*="run"]',
    'button[mattooltip*="Stop" i]',
    'button[mattooltip*="Arr\u00eat" i]',
    'button[aria-label="Stop"]',
  ];

  const NON_COMPOSER_ANCESTOR = '#rebound-aistudio-host, ms-chat-turn, .chat-turn-container, ms-system-instructions, [class*="system-instruction"], mat-dialog-container, header, nav, aside, ms-right-side-panel, [class*="run-settings"], [class*="right-panel"]';

  function findStopButton() {
    for (const sel of STOP_BTN_SELECTORS) {
      const candidates = document.querySelectorAll(sel);
      for (const btn of candidates) {
        if (!isVisible(btn)) continue;
        if (btn.closest('#rebound-aistudio-host, ms-chat-turn, .chat-turn-container, mat-dialog-container, audio, video')) continue;
        return btn;
      }
    }
    const runBtns = document.querySelectorAll('ms-run-button button, button.run-button');
    for (const runBtn of runBtns) {
      if (!isVisible(runBtn) || runBtn.closest(NON_COMPOSER_ANCESTOR)) continue;
      const rawLbl = `${runBtn.getAttribute('aria-label') || ''} ${cleanButtonText(runBtn)}`.trim();
      const asciiLbl = rawLbl.normalize ? rawLbl.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : rawLbl;
      if (/\b(stop|arreter|arret|cancel|annuler)\b/i.test(asciiLbl)) return runBtn;
      const iconTxt = (runBtn.querySelector('mat-icon, .material-symbols-outlined, .material-icons')?.textContent || '').trim();
      if (/^stop(_circle)?$/i.test(iconTxt)) return runBtn;
    }
    return null;
  }

  function isGenerating() {
    return Boolean(findStopButton());
  }

  function findModelTurns() {
    const strategies = [
      () => [...document.querySelectorAll('ms-chat-turn[data-turn-role="Model"], ms-chat-turn[data-turn-role="model"]')],
      () => [...document.querySelectorAll('.chat-turn-container.model')],
      () => [...document.querySelectorAll('ms-chat-turn')].filter(el => {
        if (el.querySelector('.model-prompt-container, [data-turn-role="Model"], [data-turn-role="model"]')) return true;
        const role = (el.getAttribute('data-turn-role') || '').toLowerCase();
        return role === 'model' || role === 'assistant';
      }),
      () => [...document.querySelectorAll('[data-turn-role="Model"], [data-turn-role="model"]')],
    ];
    for (const fn of strategies) {
      const found = fn().filter(el => el && el.isConnected);
      if (found.length) return found;
    }
    return [];
  }

  const STRIP_TURN_CHROME_QUERY = [
    'ms-thought-chunk',
    '.thought-container',
    '.thinking-container',
    '[class*="thought-panel"]',
    '[class*="thought-chunk"]',
    '[aria-label*="Thought" i]',
    '[aria-label*="R\u00e9flexion" i]',
    '[aria-label*="Pens\u00e9e" i]',
    'ms-code-block .code-block-header',
    'ms-code-block header',
    '[class*="code-block-header"]',
    '[class*="code-header"]',
    '[class*="code-block-language"]',
    '.code-block-decoration',
    '.mat-mdc-button-touch-target',
    '.material-symbols-outlined',
    '.material-icons',
    'mat-icon',
    'button',
    '.turn-footer',
    'ms-turn-actions',
  ].join(', ');

  function extractCleanTurnText(turnEl) {
    if (!turnEl) return '';
    // Clone and strip Gemini thinking/thought blocks and code-block UI chrome so draft calls or icons never leak.
    const clone = turnEl.cloneNode(true);
    clone.querySelectorAll(STRIP_TURN_CHROME_QUERY).forEach(n => n.remove());
    clone.querySelectorAll('br').forEach(br => br.replaceWith('\n'));
    clone.querySelectorAll('pre').forEach(pre => {
      if (pre.parentNode) {
        pre.parentNode.insertBefore(document.createTextNode('\n'), pre);
        pre.parentNode.insertBefore(document.createTextNode('\n'), pre.nextSibling);
      }
    });
    return (clone.textContent || '').trim();
  }

  function findPromptInput() {
    const selectors = [
      'ms-prompt-input-wrapper textarea',
      'ms-autosize-textarea textarea',
      'footer textarea',
      'textarea[aria-label*="Type something" i]',
      'textarea[aria-label*="Start typing" i]',
      'textarea[aria-label*="prompt" i]',
      'textarea[placeholder*="Type something" i]',
      'textarea[placeholder*="Start typing" i]',
      'textarea[placeholder*="Ask" i]',
      'div[contenteditable="true"][role="textbox"]',
    ];
    for (const sel of selectors) {
      const els = [...document.querySelectorAll(sel)].filter(isVisible);
      // Skip system instructions textarea when searching for the main chat box
      const match = els.find(el => !el.closest('ms-system-instructions, [class*="system-instruction"]'));
      if (match) return match;
    }
    return null;
  }

  const COMPOSER_RUN_SELECTORS = [
    'ms-run-button button',
    'button.run-button',
    'button[aria-label="Run"]',
    'button[aria-label="Ex\u00e9cuter"]',
    'button[aria-label^="Run " i]',
    'button[aria-label^="Run(" i]',
    'button[aria-label^="Ex\u00e9cuter " i]',
    'button[type="submit"]',
  ];

  const GLOBAL_RUN_SELECTORS = [
    'ms-run-button button',
    'button.run-button',
    'button[aria-label="Run"]',
    'button[aria-label="Ex\u00e9cuter"]',
    'button[aria-label^="Run " i]',
    'button[aria-label^="Run(" i]',
    'button[aria-label^="Ex\u00e9cuter " i]',
  ];

  function isValidComposerRunButton(btn) {
    if (!btn || !isVisible(btn) || isButtonDisabled(btn)) return false;
    if (btn.classList.contains('stoppable')) return false;
    if (btn.closest(NON_COMPOSER_ANCESTOR)) return false;
    const iconTxt = (btn.querySelector('mat-icon, .material-symbols-outlined, .material-icons')?.textContent || '').trim();
    if (/^(stop|stop_circle|refresh|replay|restart_alt|autorenew|settings|tune)$/i.test(iconTxt)) return false;
    const meta = [
      btn.getAttribute('aria-label') || '',
      btn.getAttribute('mattooltip') || '',
      btn.getAttribute('title') || '',
      cleanButtonText(btn),
    ].join(' ');
    if (typeof P.isDisallowedRunButtonMeta === 'function' && P.isDisallowedRunButtonMeta(meta)) {
      return false;
    }
    return true;
  }

  function findRunButton(inputEl) {
    // 1. Prefer Run button inside the active composer container (strict priority order, never DOM-order merged).
    const composerRoot = inputEl && inputEl.closest
      ? inputEl.closest('ms-prompt-input-wrapper, ms-prompt-box, footer, form')
      : null;
    if (composerRoot) {
      for (const sel of COMPOSER_RUN_SELECTORS) {
        for (const btn of composerRoot.querySelectorAll(sel)) {
          if (isValidComposerRunButton(btn)) return btn;
        }
      }
    }
    // 2. Document-wide fallback in strict priority order, strictly excluding chat turns ("Rerun") and sidebars ("Run settings").
    for (const sel of GLOBAL_RUN_SELECTORS) {
      for (const btn of document.querySelectorAll(sel)) {
        if (isValidComposerRunButton(btn)) return btn;
      }
    }
    return null;
  }

  function setNativeInputValue(el, value) {
    if (!el) return false;
    el.focus();
    if (el.tagName === 'TEXTAREA' || el.tagName === 'INPUT') {
      const proto = el.tagName === 'TEXTAREA'
        ? window.HTMLTextAreaElement.prototype
        : window.HTMLInputElement.prototype;
      const desc = Object.getOwnPropertyDescriptor(proto, 'value');
      if (desc && desc.set) {
        desc.set.call(el, value);
      } else {
        el.value = value;
      }
      try {
        el.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText', data: value }));
      } catch {
        el.dispatchEvent(new Event('input', { bubbles: true }));
      }
      el.dispatchEvent(new Event('change', { bubbles: true }));
      return true;
    }
    if (el.isContentEditable) {
      el.textContent = value;
      try {
        el.dispatchEvent(new InputEvent('input', { bubbles: true, data: value, inputType: 'insertText' }));
      } catch {
        el.dispatchEvent(new Event('input', { bubbles: true }));
      }
      return true;
    }
    return false;
  }

  function getConnectedProjects() {
    return (bridgeState.projects || []).filter(p => p && p.enabled !== false && p.connected);
  }

  function getSelectedPresetProjects() {
    const connected = getConnectedProjects();
    if (!connected.length) return [];
    if (selectedProjectIds == null) return connected;
    if (typeof P.filterSelectedProjects === 'function') {
      return P.filterSelectedProjects(connected, selectedProjectIds);
    }
    return connected.filter(p => selectedProjectIds.has(p.id));
  }

  function getTargetInstructionBundle() {
    const selected = getSelectedPresetProjects();
    const emptyCfg = { key: '', profileName: '', exactName: '', legacyName: '', projects: [], readOnly: false };
    if (!selected.length) {
      return { projects: [], config: emptyCfg, prompt: '', toolCount: 0 };
    }
    const toolsByProject = bridgeState.toolsByProject || {};
    const instructionsByProject = bridgeState.instructionsByProject || {};
    const hasToolsMap = Object.keys(toolsByProject).length > 0;
    const allConnected = getConnectedProjects();
    const isFullSet = selected.length === allConnected.length;

    let config = emptyCfg;
    if (typeof P.buildInstructionConfig === 'function') {
      config = P.buildInstructionConfig({
        projects: selected,
        toolsByProject,
        instructionsByProject,
      });
    } else if (isFullSet && bridgeState.instructionConfig && bridgeState.instructionConfig.key) {
      config = bridgeState.instructionConfig;
    } else {
      const nm = selected[0] ? String(selected[0].name || '').trim() : '';
      config = { key: nm, profileName: nm ? 'Rebound · ' + nm : '', exactName: nm, legacyName: nm, projects: selected, readOnly: false };
    }

    let prompt = '';
    const curTransport = bridgeState.transport === 'cdp' ? 'cdp' : 'ext';
    if (hasToolsMap && typeof P.buildSystemInstructions === 'function') {
      prompt = P.buildSystemInstructions({
        projects: selected,
        toolsByProject,
        instructionsByProject,
        transport: curTransport,
      });
    } else if (isFullSet && bridgeState.systemPrompt) {
      prompt = bridgeState.systemPrompt;
    } else if (typeof P.buildSystemInstructions === 'function') {
      prompt = P.buildSystemInstructions({
        projects: selected,
        toolsByProject,
        instructionsByProject,
        transport: curTransport,
      });
    }

    const toolCount = selected.reduce((acc, p) => {
      const arr = Array.isArray(toolsByProject[p.id]) ? toolsByProject[p.id] : null;
      return acc + (arr ? arr.length : Number(p.toolCount || 0));
    }, 0);

    return { projects: selected, config, prompt, toolCount };
  }

  function getTargetInstructionConfig() {
    return getTargetInstructionBundle().config;
  }

  function inspectAiStudioDomState() {
    const ta = findSystemInstructionsTextarea();
    const panel = findSystemInstructionsPanel(ta);
    const panelOpen = Boolean(ta || panel);
    const currentName = readCurrentInstructionProfileName(panel);
    const visibleSavedNames = panel
      ? findVisibleSavedInstructionItems(panel)
          .map(el => String(el.innerText || el.textContent || '').split(/\r?\n/)[0].trim())
          .filter(Boolean)
      : [];
    const hasProfileUi = Boolean(
      panel && (findProfileSelector(panel) || findProfileNameInput(panel) || visibleSavedNames.length)
    );
    return {
      panelOpen,
      hasProfileUi,
      currentText: ta ? String(ta.value || '') : '',
      currentName,
      visibleSavedNames,
    };
  }

  function getInstructionStatus(targetConfig) {
    if (!targetConfig || !targetConfig.key) return 'empty';
    const ta = findSystemInstructionsTextarea();
    if (ta) {
      const panel = findSystemInstructionsPanel(ta);
      const curName = readCurrentInstructionProfileName(panel);
      if (typeof P.doesInstructionMatchConfig === 'function') {
        const m = P.doesInstructionMatchConfig(ta.value || '', curName, targetConfig);
        if (m.matches) return 'synced';
        if (m.hasReboundBlock) return 'outdated';
      }
    }
    if (lastInjection.url === location.href && lastInjection.configKey) {
      return lastInjection.configKey === targetConfig.key ? 'synced' : 'outdated';
    }
    return 'not_injected';
  }

  function findSystemInstructionsTextarea() {
    const selectors = [
      'ms-system-instructions textarea',
      'textarea[aria-label*="System instructions" i]',
      'textarea[aria-label*="Instructions syst" i]',
      'textarea[placeholder*="Optional tone and style" i]',
      'textarea[placeholder*="system instruction" i]',
      'textarea[placeholder*="instructions syst" i]',
      '[class*="system-instruction"] textarea',
      'mat-dialog-container textarea[aria-label*="System" i]',
      'mat-dialog-container textarea',
    ];
    for (const sel of selectors) {
      const el = document.querySelector(sel);
      if (el && isVisible(el)) return el;
    }
    return null;
  }

  function findSystemInstructionsPanel(ta) {
    if (ta) {
      const ancestor = ta.closest(
        'mat-dialog-container, ms-system-instructions-panel, ms-system-instructions, [class*="system-instruction"], .cdk-overlay-pane'
      );
      if (ancestor && isVisible(ancestor)) return ancestor;
    }
    const candidates = [
      'mat-dialog-container',
      'ms-system-instructions-panel',
      'ms-system-instructions',
      '[class*="system-instruction"]',
    ];
    for (const sel of candidates) {
      const el = document.querySelector(sel);
      if (el && isVisible(el)) return el;
    }
    return null;
  }

  function findProfileNameInput(root) {
    if (P && typeof P.findProfileNameInput === 'function') {
      return P.findProfileNameInput(root, isVisible);
    }
    return null;
  }

  function findProfileSelector(panelRoot) {
    if (P && typeof P.findProfileSelector === 'function') {
      return P.findProfileSelector(panelRoot, isVisible);
    }
    return null;
  }

  function findVisibleSavedInstructionItems(panelRoot) {
    if (!panelRoot) return [];
    const sel = 'mat-list-item, [role="option"], [role="listitem"], [class*="instruction-item"], [class*="saved-instruction"]';
    return [...panelRoot.querySelectorAll(sel)].filter(el => isVisible(el) && !el.closest('textarea'));
  }

  function readCurrentInstructionProfileName(panelRoot) {
    if (P && typeof P.readCurrentInstructionProfileName === 'function') {
      return P.readCurrentInstructionProfileName(panelRoot, isVisible);
    }
    return '';
  }

  function findSaveProfileButton(root) {
    const scopes = [root, ...document.querySelectorAll('mat-dialog-container, .cdk-overlay-pane')].filter(Boolean);
    for (const scope of scopes) {
      const btns = [...scope.querySelectorAll('button:not([disabled]), [role="button"]:not([aria-disabled="true"])')].filter(isVisible);
      const hit = btns.find(b => {
        const raw = ((b.getAttribute('aria-label') || '') + ' ' + (b.innerText || b.textContent || '')).trim();
        const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
        if (/\b(cancel|annuler|close|fermer|delete|supprimer|reset)\b/i.test(ascii)) return false;
        return /\b(save|enregistrer|sauvegarder|apply|appliquer|done|valider)\b/i.test(ascii);
      });
      if (hit) return hit;
    }
    return null;
  }

  function itemMatchesCandidateName(el, candidateNames) {
    if (P && typeof P.itemMatchesCandidateName === 'function') {
      return P.itemMatchesCandidateName(el, candidateNames);
    }
    return '';
  }

  function isCreateInstructionText(raw) {
    if (P && typeof P.isCreateInstructionText === 'function') {
      return P.isCreateInstructionText(raw);
    }
    const ascii = String(raw || '').normalize ? String(raw || '').normalize('NFD').replace(/[\u0300-\u036f]/g, '') : String(raw || '');
    return /(create new|new instruction|new preset|new profile|nouvelle instruction|nouveau profil|creer un profil|creer une nouvelle|add instruction|save as|enregistrer sous)/i.test(ascii);
  }

  function findInstructionMenuItems(panelRoot, selectorEl) {
    if (P && typeof P.findInstructionMenuItems === 'function') {
      return P.findInstructionMenuItems(panelRoot, selectorEl, document, isVisible);
    }
    return [];
  }

  function findCreateNewInstructionEl(panelRoot, selectorEl) {
    const items = findInstructionMenuItems(panelRoot, selectorEl);
    const fromMenu = items.find(it => {
      const raw = (it.getAttribute('aria-label') || '') + ' ' + (it.innerText || it.textContent || '');
      return isCreateInstructionText(raw);
    });
    if (fromMenu) return fromMenu;

    const scopes = [
      ...document.querySelectorAll('.cdk-overlay-pane'),
      panelRoot,
    ].filter(Boolean);
    for (const scope of scopes) {
      const btns = [...scope.querySelectorAll('button:not([disabled]), [role="button"], [role="option"], [role="menuitem"], li, a, div, span')].filter(el => {
        if (!isVisible(el)) return false;
        if (selectorEl && (el === selectorEl || el.contains(selectorEl))) return false;
        if (el.closest('textarea')) return false;
        const txt = String(el.innerText || el.textContent || '').trim();
        if (!txt || txt.length > 80) return false;
        // Prefer leaf/direct menu items, never whole panels containing multiple lines
        if (txt.includes('\n')) return false;
        return isCreateInstructionText((el.getAttribute('aria-label') || '') + ' ' + txt);
      });
      if (btns.length) {
        // Pick the innermost clickable match so Angular click handlers fire reliably
        const preferred = btns.find(b => /^(BUTTON|A|LI|MAT-OPTION)$/i.test(b.tagName) || /^(button|option|menuitem)$/i.test(b.getAttribute('role') || ''));
        return preferred || btns[btns.length - 1];
      }
    }
    return null;
  }

  function isProfileDropdownOpen(panelRoot, selectorEl) {
    if (P && typeof P.isProfileDropdownOpen === 'function') {
      return P.isProfileDropdownOpen(panelRoot, selectorEl, document, isVisible);
    }
    return false;
  }

  async function clickAiElement(el, opts) {
    if (!el) return false;
    if (PWR && typeof PWR.humanClick === 'function') {
      return PWR.humanClick(el, opts);
    }
    try { el.focus && el.focus({ preventScroll: true }); } catch { /* ignore */ }
    if (typeof el.click === 'function') {
      el.click();
      return true;
    }
    return false;
  }

  async function ensureProfileDropdownOpen(panelRoot, selectorEl) {
    if (!selectorEl) return false;
    if (isProfileDropdownOpen(panelRoot, selectorEl)) return true;
    await clickAiElement(selectorEl);
    const deadline = Date.now() + 900;
    while (Date.now() < deadline) {
      await new Promise(r => setTimeout(r, 60));
      if (isProfileDropdownOpen(panelRoot, selectorEl)) {
        const items = findInstructionMenuItems(panelRoot, selectorEl);
        if (items.length > 0) {
          // Allow Angular one brief tick to finish rendering all options
          await new Promise(r => setTimeout(r, 90));
          return true;
        }
      }
    }
    return isProfileDropdownOpen(panelRoot, selectorEl);
  }

  async function closeProfileDropdown(panelRoot, selectorEl) {
    if (PWR && typeof PWR.humanPressKey === 'function') {
      await PWR.humanPressKey('Escape');
    } else {
      const target = document.activeElement && document.activeElement !== document.body ? document.activeElement : document;
      const evOpts = { key: 'Escape', code: 'Escape', keyCode: 27, which: 27, bubbles: true, cancelable: true };
      try { target.dispatchEvent(new KeyboardEvent('keydown', evOpts)); } catch {}
      try { document.dispatchEvent(new KeyboardEvent('keydown', evOpts)); } catch {}
    }
    await new Promise(r => setTimeout(r, 140));
    if (!isProfileDropdownOpen(panelRoot, selectorEl)) return;
    const backdrop = [...document.querySelectorAll('.cdk-overlay-backdrop')].find(isVisible);
    if (backdrop) {
      await clickAiElement(backdrop, { silentCursor: true });
      await new Promise(r => setTimeout(r, 140));
      if (!isProfileDropdownOpen(panelRoot, selectorEl)) return;
    }
    if (selectorEl && isVisible(selectorEl)) {
      await clickAiElement(selectorEl);
      await new Promise(r => setTimeout(r, 140));
    }
  }

  async function waitForSelectedPresetSettle(prevTaValue, matchedName) {
    const normMatched = P && typeof P.normalizeInstructionName === 'function'
      ? P.normalizeInstructionName(matchedName)
      : String(matchedName || '').trim().toLowerCase();
    const deadline = Date.now() + 500;
    while (Date.now() < deadline) {
      await new Promise(r => setTimeout(r, 60));
      const taNow = findSystemInstructionsTextarea();
      const panelNow = findSystemInstructionsPanel(taNow);
      const nameNow = readCurrentInstructionProfileName(panelNow);
      const normNow = P && typeof P.normalizeInstructionName === 'function'
        ? P.normalizeInstructionName(nameNow)
        : String(nameNow || '').trim().toLowerCase();
      if ((taNow && String(taNow.value || '') !== prevTaValue) || (normMatched && normNow === normMatched)) {
        await new Promise(r => setTimeout(r, 80));
        return;
      }
    }
  }

  async function selectSavedInstructionByName(panelRoot, candidateNames, opts) {
    const cleanCandidates = (candidateNames || []).filter(Boolean);
    const keepOpenIfMissing = Boolean(opts && opts.keepOpenIfMissing);
    if (!panelRoot || !cleanCandidates.length) return { found: false, matchedName: '', hadUi: false };

    const taBefore = findSystemInstructionsTextarea();
    const prevTaValue = taBefore ? String(taBefore.value || '') : '';
    const selectorEl = findProfileSelector(panelRoot);
    const initialItems = findInstructionMenuItems(panelRoot, selectorEl);
    for (const item of initialItems) {
      const hit = itemMatchesCandidateName(item, cleanCandidates);
      if (hit) {
        await clickAiElement(item);
        await waitForSelectedPresetSettle(prevTaValue, hit);
        return { found: true, matchedName: hit, hadUi: true };
      }
    }

    if (!selectorEl) {
      return { found: false, matchedName: '', hadUi: initialItems.length > 0 };
    }
    await ensureProfileDropdownOpen(panelRoot, selectorEl);
    let menuItems = findInstructionMenuItems(panelRoot, selectorEl);
    for (let attempt = 0; attempt < 2; attempt++) {
      for (const item of menuItems) {
        const hit = itemMatchesCandidateName(item, cleanCandidates);
        if (hit) {
          await clickAiElement(item);
          await waitForSelectedPresetSettle(prevTaValue, hit);
          return { found: true, matchedName: hit, hadUi: true };
        }
      }
      if (attempt === 0) {
        await new Promise(r => setTimeout(r, 120));
        menuItems = findInstructionMenuItems(panelRoot, selectorEl);
      }
    }
    if (!keepOpenIfMissing) {
      await closeProfileDropdown(panelRoot, selectorEl);
    }
    return { found: false, matchedName: '', hadUi: true };
  }

  async function clickCreateNewInstruction(panelRoot) {
    if (!panelRoot) return false;
    const selectorEl = findProfileSelector(panelRoot);

    const alreadyVisible = findCreateNewInstructionEl(panelRoot, selectorEl);
    if (alreadyVisible) {
      await clickAiElement(alreadyVisible);
      await new Promise(r => setTimeout(r, 320));
      return true;
    }

    if (!selectorEl) return false;
    await ensureProfileDropdownOpen(panelRoot, selectorEl);
    const createOpt = findCreateNewInstructionEl(panelRoot, selectorEl);
    if (createOpt) {
      await clickAiElement(createOpt);
      await new Promise(r => setTimeout(r, 320));
      return true;
    }
    await closeProfileDropdown(panelRoot, selectorEl);
    return false;
  }

  async function refreshBridgeState(force) {
    const now = Date.now();
    if (!force && now - lastStateRefreshAt < 4000) return bridgeState;
    if (refreshInFlight && !force) return refreshInFlight;
    lastStateRefreshAt = now;
    const req = {
      type: force ? 'CONNECT_ALL' : 'GET_STATE',
      autoConnect: true,
    };
    if (!force && bridgeState.stateVersion) {
      req.knownVersion = bridgeState.stateVersion;
    }
    const p = sendBg(req).then(r => {
      if (r && r.unchanged) {
        return bridgeState;
      }
      if (r && r.state) {
        bridgeState = r.state;
        syncRuntimeFromBridgeSettings();
        renderUI();
      }
      return bridgeState;
    }).finally(() => {
      if (refreshInFlight === p) refreshInFlight = null;
    });
    refreshInFlight = p;
    return p;
  }

  async function injectSystemInstructions(silentOrOpts) {
    if (injectInFlight) {
      return injectInFlight;
    }
    const run = _injectSystemInstructionsImpl(silentOrOpts);
    injectInFlight = run;
    injectingNow = true;
    try {
      return await run;
    } finally {
      if (injectInFlight === run) injectInFlight = null;
      injectingNow = false;
    }
  }

  async function _injectSystemInstructionsImpl(silentOrOpts) {
    const opts = typeof silentOrOpts === 'object' && silentOrOpts !== null
      ? silentOrOpts
      : { silent: Boolean(silentOrOpts), forceNew: false };
    const silent = Boolean(opts.silent);
    const forceNew = Boolean(opts.forceNew);

    if (!silent) {
      await refreshBridgeState(false);
    }
    const bundle = getTargetInstructionBundle();
    const targetConfig = bundle.config;
    const targetPrompt = bundle.prompt;
    if (!targetPrompt || !bundle.projects.length) {
      if (!silent) {
        const msg = getConnectedProjects().length
          ? (selectedProjectIds && selectedProjectIds.size > 0
            ? 'Selected project is offline or disconnected. Re-select a connected project before injecting.'
            : 'Select at least one project in the Rebound menu before injecting.')
          : 'Start at least one active project in rebound-mcp first.';
        showToast(msg, true);
      }
      return false;
    }
    const desiredProfile = targetConfig.profileName;

    let ta = findSystemInstructionsTextarea();
    let openedPanel = false;
    if (!ta) {
      const toggleSelectors = [
        'button[aria-label*="System instructions" i]',
        'button[aria-label*="Instructions syst" i]',
        'ms-system-instructions button',
        '[data-test-id*="system-instruction" i]',
        'button.system-instructions-card',
      ];
      for (const sel of toggleSelectors) {
        const btn = document.querySelector(sel);
        if (btn && isVisible(btn)) {
          await clickAiElement(btn);
          openedPanel = true;
          break;
        }
      }
      if (!openedPanel) {
        const allBtns = [...document.querySelectorAll('button, [role="button"]')].filter(isVisible);
        const hit = allBtns.find(b => /system instructions|instructions syst/i.test((b.textContent || '') + ' ' + (b.getAttribute('aria-label') || '')));
        if (hit) {
          await clickAiElement(hit);
          openedPanel = true;
        }
      }
      if (openedPanel) {
        await new Promise(r => setTimeout(r, 380));
        ta = findSystemInstructionsTextarea();
      }
    }

    let panelRoot = findSystemInstructionsPanel(ta);
    if (!ta && !panelRoot) {
      if (!silent) {
        try {
          await navigator.clipboard.writeText(targetPrompt);
          showToast('System Instructions panel not found: copied instructions to clipboard.', false);
        } catch {
          showToast('Open System Instructions in AI Studio, then click Inject.', true);
        }
      }
      return false;
    }

    const hasProfileUi = Boolean(
      panelRoot && (findProfileSelector(panelRoot) || findProfileNameInput(panelRoot) || findVisibleSavedInstructionItems(panelRoot).length)
    );
    const currentName = readCurrentInstructionProfileName(panelRoot);
    const currentMatch = typeof P.doesInstructionMatchConfig === 'function'
      ? P.doesInstructionMatchConfig(ta ? ta.value : '', currentName, targetConfig)
      : { matches: false, reason: 'empty', hasReboundBlock: Boolean(ta && (ta.value || '').includes(P.MARKER_START)) };
    const initialDecision = typeof P.resolvePresetInjectionDecision === 'function'
      ? P.resolvePresetInjectionDecision({
        forceNew,
        currentName,
        currentText: ta ? ta.value : '',
        targetConfig,
      })
      : { action: forceNew ? 'create' : (currentMatch.matches ? 'update' : 'select_or_create'), chosenName: desiredProfile, writeFresh: forceNew };

    let action = 'injected';
    let chosenName = initialDecision.chosenName || desiredProfile;
    let writeFresh = false;

    if (forceNew) {
      if (hasProfileUi) {
        const created = await clickCreateNewInstruction(panelRoot);
        ta = findSystemInstructionsTextarea() || ta;
        panelRoot = findSystemInstructionsPanel(ta) || panelRoot;
        if (created) {
          action = 'created';
          writeFresh = true;
        } else if (currentMatch.reason === 'empty') {
          action = 'created';
          writeFresh = true;
        } else {
          if (!silent) {
            try { await navigator.clipboard.writeText(targetPrompt); } catch {}
            showToast('Could not trigger New instructions in AI Studio (existing profile preserved). Copied to clipboard.', true);
          }
          return false;
        }
      } else {
        action = 'created';
        writeFresh = true;
      }
    } else if (initialDecision.action === 'update') {
      action = 'updated';
      chosenName = initialDecision.chosenName || desiredProfile || currentName;
    } else if (hasProfileUi) {
      const primaryNames = [targetConfig.profileName, targetConfig.exactName, targetConfig.legacyName].filter(Boolean);
      const selRes = await selectSavedInstructionByName(panelRoot, primaryNames, { keepOpenIfMissing: currentMatch.reason !== 'empty' });
      ta = findSystemInstructionsTextarea() || ta;
      panelRoot = findSystemInstructionsPanel(ta) || panelRoot;

      if (selRes.found) {
        const afterName = readCurrentInstructionProfileName(panelRoot) || selRes.matchedName;
        const afterDecision = typeof P.resolvePresetInjectionDecision === 'function'
          ? P.resolvePresetInjectionDecision({
            forceNew: false,
            currentName: afterName,
            currentText: ta ? ta.value : '',
            targetConfig,
            selectedName: selRes.matchedName,
          })
          : { action: 'update', chosenName: targetConfig.profileName };
        if (afterDecision.action === 'update') {
          action = 'updated';
          chosenName = afterDecision.chosenName || targetConfig.profileName;
        } else {
          // Existing profile shares a legacy non-Rebound name: match exactName or create with distinct exactName (#hash).
          const exactRes = targetConfig.exactName && targetConfig.exactName !== selRes.matchedName
            ? await selectSavedInstructionByName(panelRoot, [targetConfig.exactName])
            : { found: false };
          ta = findSystemInstructionsTextarea() || ta;
          panelRoot = findSystemInstructionsPanel(ta) || panelRoot;
          if (exactRes.found) {
            action = 'updated';
            chosenName = targetConfig.exactName;
          } else {
            const created = await clickCreateNewInstruction(panelRoot);
            ta = findSystemInstructionsTextarea() || ta;
            panelRoot = findSystemInstructionsPanel(ta) || panelRoot;
            if (!created) {
              if (!silent) {
                try { await navigator.clipboard.writeText(targetPrompt); } catch {}
                showToast('Existing instructions belong to another config and were preserved. New instructions copied to clipboard.', true);
              }
              return false;
            }
            action = 'created';
            chosenName = targetConfig.exactName || desiredProfile;
            writeFresh = true;
          }
        }
      } else if (currentMatch.reason === 'empty') {
        action = 'created';
        writeFresh = true;
      } else {
        const created = await clickCreateNewInstruction(panelRoot);
        ta = findSystemInstructionsTextarea() || ta;
        panelRoot = findSystemInstructionsPanel(ta) || panelRoot;
        if (!created) {
          if (!silent) {
            try { await navigator.clipboard.writeText(targetPrompt); } catch {}
            const label = currentName ? ' (' + currentName + ')' : '';
            showToast('Existing instructions' + label + ' preserved. Click + New in AI Studio and paste (copied to clipboard).', true);
          }
          return false;
        }
        action = 'created';
        writeFresh = true;
      }
    } else {
      action = currentMatch.hasReboundBlock ? 'updated' : 'injected';
    }

    if (!ta) {
      if (!silent) {
        try {
          await navigator.clipboard.writeText(targetPrompt);
          showToast('System Instructions textarea not open: copied instructions to clipboard.', false);
        } catch {
          showToast('Open the System Instructions panel in AI Studio, then click Inject.', true);
        }
      }
      return false;
    }

    if (chosenName && panelRoot) {
      const nameInput = findProfileNameInput(panelRoot);
      if (nameInput && String(nameInput.value || '').trim().toLowerCase() !== chosenName.toLowerCase()) {
        setNativeInputValue(nameInput, chosenName);
        await new Promise(r => setTimeout(r, 120));
      }
    }

    const nextText = writeFresh
      ? targetPrompt
      : P.mergeSystemInstructions(ta.value || '', targetPrompt);
    setNativeInputValue(ta, nextText);

    if (chosenName && panelRoot) {
      const lateNameInput = findProfileNameInput(panelRoot);
      if (lateNameInput && String(lateNameInput.value || '').trim().toLowerCase() !== chosenName.toLowerCase()) {
        setNativeInputValue(lateNameInput, chosenName);
      }
    }

    let clickedSave = false;
    if (panelRoot) {
      await new Promise(r => setTimeout(r, 150));
      const saveBtn = findSaveProfileButton(panelRoot);
      if (saveBtn) {
        await clickAiElement(saveBtn);
        clickedSave = true;
        await new Promise(r => setTimeout(r, 240));
      }
    }

    // Verify actual DOM state after injection & save so the user knows with certainty what happened.
    const verifyTa = findSystemInstructionsTextarea();
    const verifyPanel = findSystemInstructionsPanel(verifyTa);
    const verifyName = readCurrentInstructionProfileName(verifyPanel);
    let verified = false;
    let verifyNote = '';
    if (verifyTa && verifyTa.isConnected) {
      const val = String(verifyTa.value || '');
      const hasMarker = val.includes(P.MARKER_START) && val.includes(targetConfig.key);
      const nameMatches = !chosenName || !verifyName || verifyName.toLowerCase() === chosenName.toLowerCase();
      verified = hasMarker && nameMatches;
      if (hasMarker && !nameMatches) {
        verifyNote = `Written, but AI Studio shows profile "${verifyName}" instead of "${chosenName}".`;
      } else if (!hasMarker) {
        verifyNote = 'AI Studio reset the textarea — paste from clipboard or retry.';
      }
    } else if (clickedSave) {
      // Save button closed the dialog cleanly after we wrote the exact value.
      verified = true;
    } else {
      verifyNote = 'Written to editor; confirm Save in AI Studio if prompted.';
    }

    lastInjection = {
      url: location.href,
      configKey: targetConfig.key,
      profileName: chosenName,
      projects: bundle.projects.map(p => p.name).filter(Boolean),
      action,
      verified,
      verifyNote,
      projectCount: bundle.projects.length,
      toolCount: bundle.toolCount,
    };

    if ((silent || verified) && openedPanel) {
      await new Promise(r => setTimeout(r, 120));
      const closeBtn = document.querySelector(
        'mat-dialog-container button[aria-label*="Close" i], mat-dialog-container button[aria-label*="Fermer" i], ms-system-instructions button[aria-label*="Close" i], ms-system-instructions button[aria-label*="Collapse" i], .cdk-overlay-pane button[aria-label*="Close" i], .cdk-overlay-pane button[aria-label*="Fermer" i]'
      );
      if (closeBtn && isVisible(closeBtn)) {
        await clickAiElement(closeBtn);
      } else {
        document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', code: 'Escape', bubbles: true }));
      }
    }

    if (verified && bridgeState.settings && bridgeState.settings.autoMaxOutput !== false && autoMaxOutputAppliedForUrl !== location.href) {
      autoMaxOutputAppliedForUrl = location.href;
      const liveSt = getLiveAiStudioStateMeta();
      const isMediaOnly = PWR && typeof PWR.isMediaOnlyModelName === 'function' && PWR.isMediaOnlyModelName(liveSt && liveSt.model);
      if (!isMediaOnly && PWR && typeof PWR.setOutputLengthDom === 'function') {
        PWR.setOutputLengthDom(document, 'max').then(oRes => {
          if (oRes && oRes.ok) {
            lastOutputLength = oRes.value;
            addLog({ kind: 'info', label: `Auto Max Output -> ${oRes.value}`, ok: true });
            renderUI();
          }
        }).catch(() => {});
      }
    }

    const labelVerb = action === 'created' ? 'Created' : action === 'updated' ? 'Updated' : 'Injected';
    const suffix = chosenName ? ' "' + chosenName + '"' : '';
    const scopeInfo = ` (${bundle.projects.length} proj, ${bundle.toolCount} tools)`;
    if (!silent) {
      if (verified) {
        showToast('✓ Verified: ' + labelVerb + suffix + scopeInfo + '.', false);
      } else {
        showToast(labelVerb + suffix + ' — ' + (verifyNote || 'check AI Studio panel.'), true);
      }
      addLog({ kind: 'info', label: (verified ? 'Verified ' : '') + labelVerb + suffix, ok: verified, detail: verifyNote });
    } else {
      addLog({ kind: 'info', label: 'Auto-' + action + suffix, ok: verified, detail: verifyNote });
    }
    renderUI();
    return verified;
  }

  async function ensurePersistentInjection() {
    if (injectingNow) return;
    if (!bridgeState.settings || !bridgeState.settings.autoInject) return;
    const bundle = getTargetInstructionBundle();
    if (!bundle.prompt || !bundle.projects.length) return;
    const targetConfig = bundle.config;
    if (!targetConfig.key) return;
    const configChanged = Boolean(lastInjection.configKey && lastInjection.configKey !== targetConfig.key);
    if (lastInjection.url === location.href && !configChanged) return;
    if (configChanged && injectAttemptKey !== targetConfig.key) injectAttemptsForUrl = 0;
    injectAttemptKey = targetConfig.key;
    if (injectAttemptsForUrl >= 6) return;
    const ta = findSystemInstructionsTextarea();
    if (!configChanged && ta && typeof P.doesInstructionMatchConfig === 'function') {
      const panel = findSystemInstructionsPanel(ta);
      const curName = readCurrentInstructionProfileName(panel);
      const match = P.doesInstructionMatchConfig(ta.value || '', curName, targetConfig);
      if (match.matches) {
        lastInjection = {
          url: location.href,
          configKey: targetConfig.key,
          profileName: targetConfig.profileName,
          projects: bundle.projects.map(p => p.name).filter(Boolean),
          action: 'synced',
          verified: true,
          verifyNote: '',
          projectCount: bundle.projects.length,
          toolCount: bundle.toolCount,
        };
        renderUI();
        return;
      }
    }
    if (!findPromptInput() && !ta) return;
    injectingNow = true;
    injectAttemptsForUrl += 1;
    try {
      await injectSystemInstructions({ silent: true, forceNew: false });
    } finally {
      injectingNow = false;
    }
  }

  function detectChatTitle() {
    const titleInputs = [
      'input[aria-label*="Prompt name" i]',
      'input[aria-label*="Title" i]',
      '.prompt-title input',
      'ms-prompt-header h1',
      'header h1',
    ];
    for (const sel of titleInputs) {
      const el = document.querySelector(sel);
      if (el && isVisible(el)) {
        const v = (el.value || el.textContent || '').trim();
        if (v && !/^untitled prompt$/i.test(v) && !/^google ai studio$/i.test(v)) return v;
      }
    }
    const dt = String(document.title || '')
      .replace(/\s*[-|]\s*Google AI Studio\s*$/i, '')
      .trim();
    if (dt && !/^google ai studio$/i.test(dt) && !/^untitled prompt$/i.test(dt)) return dt;
    return '';
  }

  function base64ToFile(item, idx) {
    const bin = atob(item.data);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    const mime = item.mimeType || 'image/png';
    const mimeExtMap = {
      'image/jpeg': 'jpg',
      'image/png': 'png',
      'image/webp': 'webp',
      'image/gif': 'gif',
      'video/mp4': 'mp4',
      'video/webm': 'webm',
      'video/quicktime': 'mov',
      'audio/mpeg': 'mp3',
      'audio/wav': 'wav',
      'audio/ogg': 'ogg',
      'audio/mp4': 'm4a',
      'audio/flac': 'flac',
      'application/pdf': 'pdf',
      'text/markdown': 'md',
      'text/plain': 'txt',
    };
    const ext = mimeExtMap[mime] || (mime.split('/')[1] || 'bin').replace(/[^a-z0-9]/gi, '') || 'bin';
    const prefix = mime.startsWith('video/')
      ? 'rebound-video'
      : mime.startsWith('audio/')
        ? 'rebound-audio'
        : mime === 'application/pdf'
          ? 'rebound-doc'
          : mime.startsWith('text/')
            ? 'rebound-context'
            : 'rebound-image';
    const fname = (item.filename && String(item.filename).trim()) || `${prefix}-${idx + 1}.${ext}`;
    return new File([bytes], fname, { type: mime });
  }

  async function waitForCondition(check, timeoutMs, stepMs) {
    const t0 = Date.now();
    const interval = Math.max(20, Number(stepMs) || 150);
    while (true) {
      if (check()) return true;
      if (Date.now() - t0 >= timeoutMs) return false;
      await bgSleep(interval);
    }
  }

  // Attach multimodal files (images, video, audio, PDF, context markdown) to the AI Studio composer
  // via paste, drop, or the page's file input, stopping at the first method that mutates the composer.
  async function attachImagesToComposer(input, items) {
    if (!items || !items.length) return { attached: 0, via: '' };
    const files = items.map(base64ToFile);
    const zone = input.closest('ms-prompt-input-wrapper, ms-prompt-box, footer, form') || input.parentElement || input;
    let changed = false;
    const obs = new MutationObserver(muts => {
      if (muts.some(m => [...m.addedNodes].some(n => n.nodeType === 1))) changed = true;
    });
    obs.observe(zone, { childList: true, subtree: true });
    const makeDt = () => { const dt = new DataTransfer(); files.forEach(f => dt.items.add(f)); return dt; };
    const isMediaOnly = files.every(f => f.type.startsWith('image/'));
    const ways = [];
    if (isMediaOnly) {
      ways.push(['paste', () => input.dispatchEvent(new ClipboardEvent('paste', { clipboardData: makeDt(), bubbles: true, cancelable: true }))]);
    }
    ways.push(['drop', () => {
      const dt = makeDt();
      for (const type of ['dragenter', 'dragover', 'drop']) {
        zone.dispatchEvent(new DragEvent(type, { dataTransfer: dt, bubbles: true, cancelable: true }));
      }
    }]);
    ways.push(['file-input', () => {
      const allFi = [...document.querySelectorAll('input[type="file"]')];
      const fi = allFi.find(i => !i.accept || i.accept === '*' || i.accept.includes('*/*'))
        || allFi.find(i => !i.accept || /image|video|audio|pdf|text|\*/.test(i.accept))
        || allFi[0];
      if (!fi) return;
      fi.files = makeDt().files;
      fi.dispatchEvent(new Event('change', { bubbles: true }));
    }]);
    if (!isMediaOnly) {
      ways.push(['paste', () => input.dispatchEvent(new ClipboardEvent('paste', { clipboardData: makeDt(), bubbles: true, cancelable: true }))]);
    }
    try {
      for (const [via, run] of ways) {
        changed = false;
        run();
        if (await waitForCondition(() => changed, 4500)) {
          // Wait for media/video upload to finish: composer Run comes back enabled.
          await waitForCondition(() => !!findRunButton(input), 45000);
          return { attached: files.length, via };
        }
      }
      return { attached: 0, via: '' };
    } finally {
      obs.disconnect();
    }
  }

  function readComposerText(el) {
    if (!el) return '';
    return (el.tagName === 'TEXTAREA' || el.tagName === 'INPUT')
      ? String(el.value || '')
      : String(el.innerText || el.textContent || '');
  }

  const squash = s => String(s || '').replace(/\s+/g, '');

  // Why Rebound must not write in the chat box now: 'generating', 'draft' (the user's own text) or ''.
  function composerBusy() {
    if (isGenerating()) return 'generating';
    const cur = squash(readComposerText(findPromptInput()));
    return cur && cur !== squash(ownComposerText) ? 'draft' : '';
  }

  // Sends tool results, or keeps them until the chat box is free. Returns true once really sent.
  async function sendOrHold(item) {
    const seq = execSeq;
    let sent = false;
    if (!composerBusy()) {
      sent = item.native ? item.native() : await submitPromptToAiStudio(item.text, item.media);
    }
    if (seq !== execSeq) return false; // stopped, or another conversation is open
    if (sent) {
      consecutiveAutoTurns += 1;
      return true;
    }
    const busy = composerBusy();
    if (busy) {
      if (!pendingSend) {
        showToast(busy === 'draft'
          ? 'Your text is in the chat box: Rebound will send its message once you have sent or cleared it.'
          : 'Rebound will send its message when the current answer ends.', false);
      }
      pendingSend = item;
    } else {
      showToast('Failed to submit Rebound\'s message to the AI Studio composer — click Run manually.', true);
      addLog({ kind: 'error', label: 'Failed to submit results to AI Studio composer', ok: false });
    }
    renderUI();
    return false;
  }

  async function submitPromptToAiStudio(text, mediaItems) {
    const input = findPromptInput();
    if (!input) {
      showToast('Could not locate AI Studio chat input box.', true);
      return false;
    }
    const busy = composerBusy();
    if (busy) {
      showToast(busy === 'draft'
        ? 'Not sent: the chat box contains your own text. Send or clear it first.'
        : 'Not sent: an answer is being written. Try again when it ends.', true);
      return false;
    }
    const seq = execSeq;
    const cancelled = () => {
      syncConversation();
      return seq !== execSeq || !isOwnerActive();
    };
    if (!generationSeen) markTurnsSeen();
    if (threadState() === 'empty') {
      // A chat without address lost its turns: redrawn, or replaced by "New chat"?
      await waitForCondition(() => threadState() !== 'empty', 1500);
      syncConversation(true);
    }
    if (cancelled()) return false;
    if (mediaItems && mediaItems.length) {
      const res = await attachImagesToComposer(input, mediaItems);
      addLog({
        kind: res.attached ? 'info' : 'error',
        label: res.attached ? `${res.attached} attachment(s) added (${res.via})` : 'Media attachment failed',
        ok: !!res.attached,
      });
      if (!res.attached) {
        text += `\n[rebound-mcp: ${mediaItems.length} attachment(s) from the tools could not be attached in this browser.]`;
      } else {
        mediaItems.length = 0; // already in the chat box: a later try must not add them again
      }
      if (cancelled() || composerBusy()) return false;
    }
    const normalizeComposerText = s => String(s || '').replace(/\r\n?/g, '\n').trim();
    const normalizedTarget = normalizeComposerText(text);
    const initialTurnsCount = findModelTurns().length;
    const getActiveInput = () => (input && input.isConnected ? input : findPromptInput());
    const readInputText = () => readComposerText(getActiveInput());
    let hadWrittenText = false;
    const hasLeft = () => {
      if (isGenerating()) return true;
      if (findModelTurns().length > initialTurnsCount) return true;
      const cur = squash(readInputText());
      if (!cur) return hadWrittenText;
      return !cur.includes(squash(normalizedTarget).slice(0, 80));
    };
    const didSubmit = () => {
      if (!hasLeft()) return false;
      ownComposerText = '';
      generationSeen = true;
      rememberThread();
      return true;
    };
    // Checked before every click or key that sends: STOP, another conversation, or words added by the user.
    const mustNotSend = () => {
      const cur = squash(readInputText());
      const onlyOurs = !cur || cur === squash(normalizedTarget);
      if (cancelled()) {
        if (cur && onlyOurs) {
          setNativeInputValue(getActiveInput(), '');
          ownComposerText = '';
        }
        return true;
      }
      return !onlyOurs;
    };

    ownComposerText = normalizedTarget;
    setNativeInputValue(input, text);
    if (normalizeComposerText(readInputText()).length > 0) {
      hadWrittenText = true;
    }
    // Poll briefly so we click composer Run the instant Angular enables it (~25-50ms typical, up to 1.2s for large results).
    let runBtn = null;
    const pollRunBtn = async maxWaitMs => {
      const deadline = Date.now() + maxWaitMs;
      while (Date.now() < deadline) {
        await bgSleep(25);
        const btn = findRunButton(getActiveInput());
        if (btn) return btn;
      }
      return null;
    };
    runBtn = await pollRunBtn(1200);

    if (mustNotSend()) return false;

    // If Angular ignored synthetic setNativeInputValue (Run stayed disabled), wake it up via trusted CDP Input.insertText.
    if (!runBtn && typeof window.__reboundCdpSend === 'function') {
      const activeEl = getActiveInput();
      if (activeEl) {
        activeEl.focus();
        const curNorm = normalizeComposerText(readInputText());
        if (!curNorm) {
          await sendBg({ type: 'CDP_INSERT_TEXT', text });
          if (normalizeComposerText(readInputText()).length > 0) {
            hadWrittenText = true;
          }
        } else {
          if (activeEl.tagName === 'TEXTAREA' || activeEl.tagName === 'INPUT') {
            try {
              const len = activeEl.value.length;
              activeEl.setSelectionRange(len, len);
            } catch { /* ignore */ }
          }
          await sendBg({ type: 'CDP_INSERT_TEXT', text: '\n' });
        }
        runBtn = await pollRunBtn(900);
        if (mustNotSend()) return false;
      }
    }

    if (runBtn) {
      await clickAiElement(runBtn);
      // Verify composer cleared or generation started; if Angular ignored the click, fall back to Ctrl/Cmd+Enter.
      if (await waitForCondition(didSubmit, 450, 60)) return true;
      if (mustNotSend()) return false;
    }

    const isMac = typeof navigator !== 'undefined' && /mac/i.test(navigator.platform || navigator.userAgent || '');
    const activeEl = getActiveInput();
    if (activeEl) {
      // Synthetic keyboard fallback (Ctrl+Enter / Cmd+Enter submits in Google AI Studio)
      activeEl.focus();
      activeEl.dispatchEvent(new KeyboardEvent('keydown', {
        key: 'Enter',
        code: 'Enter',
        ctrlKey: !isMac,
        metaKey: isMac,
        bubbles: true,
        cancelable: true,
      }));
      if (await waitForCondition(didSubmit, 350, 60)) return true;
      if (mustNotSend()) return false;
    }

    // Trusted CDP Ctrl+Enter / Cmd+Enter fallback (works in background tabs without stealing focus)
    if (typeof window.__reboundCdpSend === 'function') {
      const targetEl = getActiveInput();
      if (targetEl) targetEl.focus();
      await sendBg({ type: 'CDP_DISPATCH_ENTER', ctrlKey: !isMac, metaKey: isMac });
      if (await waitForCondition(didSubmit, 450, 60)) return true;
      if (mustNotSend()) return false;
    }

    const lateRunBtn = findRunButton(getActiveInput());
    if (lateRunBtn) {
      lateRunBtn.click();
      if (await waitForCondition(didSubmit, 350, 60)) return true;
    }
    return didSubmit();
  }

  function updateTelemetry(sample) {
    if (!sample) return;
    liveTelemetry = Object.assign({}, liveTelemetry, sample);
    const now = Date.now();
    if (now - lastReportedTelemetryAt >= 1500) {
      lastReportedTelemetryAt = now;
      sendBg({ type: 'REPORT_TELEMETRY', telemetry: liveTelemetry }).catch(() => {});
    }
    if (drawerOpen) renderUI();
  }

  async function syncNativeFunctionDeclarations() {
    const bundle = getTargetInstructionBundle();
    const projectIds = bundle.projects.map(p => p.id);
    if (!projectIds.length) {
      showToast('Select at least one connected project first.', true);
      return false;
    }
    const resp = await sendBg({ type: 'GET_GEMINI_SCHEMA', projectIds });
    if (!resp || !resp.ok || !resp.schemaJson) {
      showToast((resp && resp.error) || 'Failed to build Gemini Function Calling schema.', true);
      return false;
    }
    if (PWR && typeof PWR.syncNativeFunctionDeclarationsDom === 'function') {
      const domRes = await PWR.syncNativeFunctionDeclarationsDom(document, resp.schemaJson);
      if (domRes && domRes.ok) {
        showToast(`Synced ${resp.count} native Function Declarations into AI Studio.`, false);
        addLog({ kind: 'info', label: `Native FC synced (${resp.count} tools)`, ok: true });
        return true;
      }
    }
    try {
      await navigator.clipboard.writeText(resp.schemaJson);
      showToast(`Copied ${resp.count} Gemini Function Declarations to clipboard — paste into AI Studio Function Calling -> Edit.`, false);
      addLog({ kind: 'info', label: `Native FC copied (${resp.count} tools)`, ok: true });
      return true;
    } catch {
      showToast('Open Function Calling -> Edit in AI Studio and retry.', true);
      return false;
    }
  }

  async function attachRepoContextPack() {
    const bundle = getTargetInstructionBundle();
    const projectIds = bundle.projects.map(p => p.id);
    if (!projectIds.length) {
      showToast('Select at least one connected project first.', true);
      return false;
    }
    showToast('Building secret-free Repo Context Pack...', false);
    const resp = await sendBg({ type: 'BUILD_CONTEXT_PACK', projectIds, maxChars: 180000 });
    if (!resp || !resp.ok) {
      showToast((resp && resp.error) || 'Context Pack build failed.', true);
      return false;
    }
    const input = findPromptInput();
    if (input && resp.data) {
      const att = await attachImagesToComposer(input, [{
        filename: resp.filename || 'rebound-context.md',
        mimeType: resp.mimeType || 'text/markdown',
        data: resp.data,
      }]);
      if (att.attached) {
        showToast(`Attached ${resp.filename} (${resp.filesIncluded}/${resp.totalFiles} files, ${Math.round(resp.chars / 1000)}k chars).`, false);
        addLog({ kind: 'info', label: `Context Pack attached (${resp.filesIncluded} files)`, ok: true });
        return true;
      }
    }
    try {
      await navigator.clipboard.writeText(resp.content || '');
      showToast(`Context Pack copied to clipboard (${resp.filesIncluded} files, ${Math.round(resp.chars / 1000)}k chars).`, false);
      addLog({ kind: 'info', label: `Context Pack copied (${resp.filesIncluded} files)`, ok: true });
      return true;
    } catch {
      showToast('Could not attach or copy Context Pack.', true);
      return false;
    }
  }

  async function attachLatestStudioMedia() {
    const resp = await sendBg({ type: 'GET_LATEST_STUDIO_MEDIA' });
    if (!resp || !resp.ok || !resp.data) {
      showToast((resp && resp.error) || 'No recent Studio recording or capture found.', true);
      return false;
    }
    const input = findPromptInput();
    if (!input) {
      showToast('Open an AI Studio chat before attaching Studio media.', true);
      return false;
    }
    const att = await attachImagesToComposer(input, [{
      filename: resp.filename || 'studio-media',
      mimeType: resp.mimeType || 'video/mp4',
      data: resp.data,
    }]);
    if (att.attached) {
      showToast(`Attached Studio media: ${resp.filename} (${Math.round((resp.size || 0) / 1024)} KB).`, false);
      addLog({ kind: 'info', label: `Studio media: ${resp.filename}`, ok: true });
      return true;
    }
    showToast(`Could not attach ${resp.filename} automatically.`, true);
    return false;
  }

  async function branchToCleanHandoffTab() {
    if (!PWR || typeof PWR.buildHandoffPrompt !== 'function') return false;
    const turns = findModelTurns();
    const lastText = turns.length ? extractCleanTurnText(turns[turns.length - 1]) : '';
    const bundle = getTargetInstructionBundle();
    const prompt = PWR.buildHandoffPrompt({
      projects: bundle.projects,
      activityLog,
      lastModelText: lastText,
      telemetry: liveTelemetry,
    });
    const resp = await sendBg({ type: 'OPEN_HANDOFF_TAB', prompt, sourceUrl: location.href });
    if (resp && resp.ok) {
      showToast('Opened clean handoff tab in AI Studio with context summary.', false);
      addLog({ kind: 'info', label: 'Branched clean handoff tab', ok: true });
      return true;
    }
    try {
      await navigator.clipboard.writeText(prompt);
      showToast('Handoff prompt copied to clipboard — paste into a fresh AI Studio chat.', false);
      return true;
    } catch {
      showToast((resp && resp.error) || 'Could not branch tab.', true);
      return false;
    }
  }

  async function applyAgentProfile(profileId) {
    if (!PWR || typeof PWR.applyRunSettingsProfileDom !== 'function') return false;
    const customProfiles = (bridgeState.settings && bridgeState.settings.customProfiles) || [];
    const res = await PWR.applyRunSettingsProfileDom(document, profileId, { customProfiles });
    if (res && res.ok) {
      activeProfileId = res.profile;
      const pObj = typeof PWR.getAgentProfile === 'function' ? PWR.getAgentProfile(res.profile, customProfiles) : null;
      if (pObj && pObj.thinking) currentThinkingLevel = pObj.thinking;
      if (res.outputLength) lastOutputLength = res.outputLength;
      try { sessionStorage.setItem(PROFILE_TAB_KEY, activeProfileId); } catch { /* ignore */ }
      const summary = res.applied.length ? res.applied.join(', ') : 'Open Run Settings panel to apply toggles';
      showToast(`Profile "${res.label}": ${summary}`, false);
      addLog({ kind: 'info', label: `Profile: ${res.label}`, ok: true });
      renderUI();
      return true;
    }
    showToast((res && res.error) || 'Failed to apply profile.', true);
    return false;
  }

  async function saveCurrentAsCustomProfile() {
    if (!PWR || typeof PWR.readRunSettingsStateDom !== 'function') return false;
    const st = getLiveAiStudioStateMeta();
    const rawName = typeof window.prompt === 'function'
      ? window.prompt('Preset name (saved to rebound-mcp config):', st.model && st.model !== 'unknown' ? `Custom ${st.model.slice(0, 16)}` : 'My Preset')
      : '';
    const label = String(rawName || '').trim().slice(0, 48);
    if (!label) return false;
    const id = 'custom_' + label.toLowerCase().replace(/[^a-z0-9]+/g, '_').replace(/^_|_$/g, '').slice(0, 28) + '_' + P.fnv1aHex(label).slice(0, 4);
    const entry = {
      id,
      label,
      short: label.slice(0, 20),
      description: `Saved preset (${st.model}, thinking=${st.thinkingLevel}${st.temperature != null ? `, temp=${st.temperature}` : ''})`,
      modelHints: st.model && st.model !== 'unknown' ? [st.model] : [],
      thinking: st.thinkingLevel || 'medium',
      thinkingBudget: st.thinkingLevel === 'high' ? 24576 : st.thinkingLevel === 'low' ? 2048 : 10240,
      maxOutputTokens: st.outputLength > 0 ? st.outputLength : 'max',
      temperature: typeof st.temperature === 'number' ? st.temperature : null,
      topP: typeof st.topP === 'number' ? st.topP : null,
      mediaResolution: st.mediaResolution || '',
      googleSearch: st.tools && typeof st.tools.googleSearch === 'boolean' ? st.tools.googleSearch : null,
      urlContext: st.tools && typeof st.tools.urlContext === 'boolean' ? st.tools.urlContext : null,
      codeExecution: st.tools && typeof st.tools.codeExecution === 'boolean' ? st.tools.codeExecution : null,
      functionCalling: st.tools && typeof st.tools.functionCalling === 'boolean' ? st.tools.functionCalling : null,
      structuredOutput: st.tools && typeof st.tools.structuredOutput === 'boolean' ? st.tools.structuredOutput : null,
    };
    const existing = Array.isArray(bridgeState.settings && bridgeState.settings.customProfiles)
      ? bridgeState.settings.customProfiles.filter(p => p && p.id !== id)
      : [];
    const nextList = [...existing, entry];
    const r = await sendBg({ type: 'SET_SETTINGS', patch: { customProfiles: nextList } });
    if (r && r.state) {
      bridgeState = r.state;
      syncRuntimeFromBridgeSettings();
    }
    showToast(`Saved custom preset "${label}".`, false);
    addLog({ kind: 'info', label: `Saved preset: ${label}`, ok: true });
    renderUI();
    return true;
  }

  async function maximizeOutputLength() {
    if (!PWR || typeof PWR.setOutputLengthDom !== 'function') return false;
    const res = await PWR.setOutputLengthDom(document, 'max');
    if (res && res.ok) {
      lastOutputLength = res.value;
      showToast(`Output length set to max (${res.value.toLocaleString('en-US')} tokens).`, false);
      addLog({ kind: 'info', label: `Output length -> ${res.value}`, ok: true });
      renderUI();
      return true;
    }
    showToast('Open Run Settings -> Advanced settings to set Output length.', true);
    return false;
  }

  async function syncBuildCodeToLocal() {
    if (!PWR || typeof PWR.extractBuildExportFiles !== 'function') return false;
    const bundle = getTargetInstructionBundle();
    const targetProj = bundle.projects[0];
    if (!targetProj) {
      showToast('Select a target project before syncing Build files.', true);
      return false;
    }
    // Inspect both Build/Apps DOM Monaco editors and latest model turn markdown code blocks
    const mergedMap = new Map();
    if (typeof PWR.extractBuildDomFiles === 'function') {
      for (const f of PWR.extractBuildDomFiles(document)) {
        if (f && f.path) mergedMap.set(f.path, f);
      }
    }
    const turns = findModelTurns();
    if (turns.length) {
      const mdFiles = PWR.extractBuildExportFiles(extractCleanTurnText(turns[turns.length - 1]));
      for (const f of mdFiles) {
        if (f && f.path && !mergedMap.has(f.path)) mergedMap.set(f.path, f);
      }
    }
    const docFiles = [...mergedMap.values()];
    if (!docFiles.length) {
      showToast('No Build editor files or file-tagged code blocks found (e.g. ```tsx // file: src/App.tsx).', true);
      return false;
    }
    const resp = await sendBg({ type: 'SYNC_BUILD_FILES', project: targetProj.name, files: docFiles });
    if (resp && resp.ok) {
      showToast(`Synced ${docFiles.length} file(s) to ${targetProj.name} (undoable via Undo).`, false);
      addLog({ kind: 'info', label: `Build sync: ${docFiles.length} file(s) -> ${targetProj.name}`, ok: true });
      return true;
    }
    showToast((resp && resp.error) || 'Build sync failed.', true);
    return false;
  }

  function resolveDefaultProjectName() {
    // 1. Open System Instructions textarea meta takes top precedence (exact tab binding).
    const ta = findSystemInstructionsTextarea();
    if (ta && typeof P.parseInstructionMeta === 'function') {
      const meta = P.parseInstructionMeta(ta.value || '');
      if (meta.projects && meta.projects.length === 1 && meta.projects[0]) {
        return String(meta.projects[0]).trim();
      }
    }
    // 2. Last verified injection on this tab URL.
    if (lastInjection.url === location.href && Array.isArray(lastInjection.projects) && lastInjection.projects.length === 1) {
      return String(lastInjection.projects[0]).trim();
    }
    // 3. Visible System Instructions header/card button displaying a "Rebound · <project>" preset name.
    const connected = getConnectedProjects();
    if (connected.length > 1) {
      const card = document.querySelector('button.system-instructions-card, [data-test-id*="system-instruction" i], ms-system-instructions');
      if (card && isVisible(card)) {
        const cardTxt = String(card.innerText || card.textContent || '').toLowerCase();
        const matches = connected.filter(p => p.name && cardTxt.includes(`rebound · ${p.name.toLowerCase()}`));
        if (matches.length === 1) return matches[0].name;
      }
    }
    // 4. Current single selected project in the Rebound preset picker.
    const selected = getSelectedPresetProjects();
    if (selected.length === 1 && selected[0] && selected[0].name) {
      return String(selected[0].name).trim();
    }
    return '';
  }

  async function extractAndSaveLatestMedia(opts) {
    if (!PWR || typeof PWR.extractGeneratedMediaFromTurnDom !== 'function') {
      return { ok: false, error: 'Media extractor unavailable.' };
    }
    const o = opts || {};
    const turns = findModelTurns();
    if (!turns.length) {
      return { ok: false, error: 'No model turn found in AI Studio.' };
    }
    const idx = typeof o.turnIndex === 'number' && o.turnIndex >= 0 && o.turnIndex < turns.length
      ? o.turnIndex
      : turns.length - 1;
    const targetTurn = turns[idx];
    const items = await PWR.extractGeneratedMediaFromTurnDom(targetTurn, {
      filenamePrefix: o.filenamePrefix || 'aistudio-asset',
    });
    if (!items.length) {
      return { ok: false, error: 'No generated image, SVG, audio, or video found in the model turn.' };
    }
    const targetProj = String(o.project || resolveDefaultProjectName() || (getSelectedPresetProjects()[0]?.name) || '').trim();
    const outputDir = String(o.outputDir || 'aistudio-media').trim() || 'aistudio-media';
    const resp = await sendBg({
      type: 'SAVE_GENERATED_MEDIA',
      project: targetProj,
      outputDir,
      items,
    });
    if (resp && resp.ok) {
      showToast(`Saved ${resp.count} generated media file(s) to ${resp.project}/${resp.outputDir}.`, false);
      addLog({ kind: 'info', label: `Saved ${resp.count} media -> ${resp.outputDir}`, ok: true });
      return resp;
    }
    const errMsg = (resp && resp.error) || 'Failed to save generated media (Direct CDP required for binary saves).';
    showToast(errMsg, true);
    return { ok: false, error: errMsg };
  }

  async function deliverPendingSeedPrompt() {
    const payload = window.__reboundPendingSeedPayload && typeof window.__reboundPendingSeedPayload === 'object'
      ? window.__reboundPendingSeedPayload
      : null;
    const seed = (payload && typeof payload.prompt === 'string' && payload.prompt) || window.__reboundPendingSeedPrompt;
    if (!seed || typeof seed !== 'string' || !seed.trim()) return;
    const seedKey = 'rebound_seed_delivered_' + P.fnv1aHex(seed);
    try {
      if (sessionStorage.getItem(seedKey)) {
        delete window.__reboundPendingSeedPrompt;
        delete window.__reboundPendingSeedPayload;
        return;
      }
    } catch {
      // ignore storage errors
    }
    const ready = await waitForCondition(() => Boolean(findPromptInput()), 14000);
    if (!ready) {
      // Do NOT lock sessionStorage if the page redirected before the composer mounted.
      return;
    }
    // Lock only once composer is confirmed mounted on the final page.
    delete window.__reboundPendingSeedPrompt;
    delete window.__reboundPendingSeedPayload;
    try {
      sessionStorage.setItem(seedKey, '1');
    } catch { /* ignore */ }

    if (payload && payload.mediaTask && typeof payload.mediaTask === 'object') {
      activeMediaTask = Object.assign({ deliveredAt: Date.now(), saved: false }, payload.mediaTask);
      const patch = {};
      if (activeMediaTask.aspectRatio) patch.aspectRatio = activeMediaTask.aspectRatio;
      if (activeMediaTask.imageSize) patch.imageSize = activeMediaTask.imageSize;
      if (Object.keys(patch).length && PWR && typeof PWR.configureAiStudioDom === 'function') {
        try { await PWR.configureAiStudioDom(document, patch); } catch { /* best-effort */ }
      }
      const refPaths = Array.isArray(activeMediaTask.referencePaths) ? activeMediaTask.referencePaths.filter(Boolean) : [];
      if (refPaths.length && typeof window.__reboundCdpSend === 'function') {
        try {
          await sendBg({
            type: 'CDP_ATTACH_FILES',
            project: activeMediaTask.project || resolveDefaultProjectName() || '',
            paths: refPaths,
          });
          await waitForCondition(() => Boolean(findRunButton(findPromptInput())), 15000);
        } catch { /* best-effort */ }
      }
    } else {
      if (payload && payload.injectInstructions !== false && getConnectedProjects().length) {
        try {
          await injectSystemInstructions({ silent: true, forceNew: false });
        } catch { /* best-effort */ }
      }
      if (payload && payload.profile) {
        try {
          await applyAgentProfile(payload.profile);
        } catch { /* best-effort */ }
      }
    }

    const shouldAutoSubmit = payload
      ? Boolean(payload.autoSubmit)
      : Boolean(bridgeState.settings && bridgeState.settings.autoSubmitSeed);

    if (shouldAutoSubmit) {
      const sent = await submitPromptToAiStudio(seed, []);
      if (sent) {
        showToast(activeMediaTask ? 'Auto-started AI Studio media generation worker.' : 'Auto-started handoff / swarm prompt in new tab.', false);
        addLog({ kind: 'info', label: activeMediaTask ? `Media worker: ${activeMediaTask.kind}` : 'Auto-started seeded tab', ok: true });
        return;
      }
    }

    const inp = findPromptInput();
    if (inp && composerBusy() === 'draft') {
      try { await navigator.clipboard.writeText(seed); } catch { /* ignore */ }
      showToast('Rebound prompt not loaded: the chat box contains your own text. The prompt is in the clipboard.', true);
      addLog({ kind: 'info', label: 'Seed prompt copied (chat box not empty)', ok: false });
      return;
    }
    if (inp) {
      setNativeInputValue(inp, seed);
      showToast('Loaded Rebound handoff / swarm prompt into composer.', false);
      addLog({ kind: 'info', label: 'Seeded prompt in new tab', ok: true });
    }
  }

  // ---- Turn Observation & Full-Auto Execution Loop ----

  // Unsaved chats and pages without an id get a random id per opened chat; saved ones, the path of the page.
  function newConversationId() {
    let path = '';
    try { path = new URL(location.href).pathname.replace(/\/+$/, ''); } catch { /* keep the random id */ }
    if (path && !/\/(?:new_\w+|prompts|live|apps|agents|u\/\d+)$/i.test(path)) return path;
    return `new-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 12)}`;
  }

  function isThreadUnsaved() {
    return conversationId.startsWith('new-') && (Date.now() < saveCheckUntil || /\/prompts\/new_\w+\/?(?:[?#]|$)/i.test(location.href));
  }

  function readThreadEnds() {
    const first = document.querySelector('ms-chat-turn, .chat-turn-container');
    const turns = findModelTurns();
    return { first, last: turns[turns.length - 1] || first };
  }

  // 'same', 'other' or 'empty': does the page still show the unsaved chat we were following?
  function threadState() {
    if (!threadAnchor || !isThreadUnsaved()) return 'same';
    const { first, last } = readThreadEnds();
    if (!first && !last) return 'empty';
    const a = threadAnchor;
    const known = el => Boolean(el) && (el === a.first || el === a.last);
    if (known(first) || known(last) || (a.last && a.last !== a.first && findModelTurns().includes(a.last))) return 'same';
    return a.text && first && String(first.textContent || '').trim() === a.text ? 'same' : 'other';
  }

  function rememberThread() {
    if (!isThreadUnsaved() || threadState() !== 'same') return;
    const { first, last } = readThreadEnds();
    if (first || last) threadAnchor = { first, last, text: String((first && first.textContent) || '').trim() };
  }

  // Called while the page shows its Stop button: from now on, new turns are answers written under our eyes.
  function noteGeneration() {
    if (!generationSeen) {
      markTurnsSeen();
      generationSeen = true;
    }
    rememberThread();
  }

  function readTurnCallText(turnEl, nativeCalls) {
    if (nativeCalls.length && !String(turnEl.textContent || '').includes('<rebound_call')) {
      return JSON.stringify(nativeCalls.map(c => ({ t: c.tool, a: c.arguments })));
    }
    return extractCleanTurnText(turnEl);
  }

  function findNativeCalls(turnEl) {
    return PWR && typeof PWR.findNativeFunctionCallWidgets === 'function' ? PWR.findNativeFunctionCallWidgets(turnEl) : [];
  }

  // The calls already on the page are done or refused: they never run (again).
  function markTurnsSeen() {
    findModelTurns().forEach((turnEl, idx) => {
      const txt = readTurnCallText(turnEl, findNativeCalls(turnEl));
      if (txt) seenTurnSignatures.add(`${idx}:${P.fnv1aHex(txt)}`);
    });
  }

  // Follows the address of the page. Returns true when another conversation is open: the work in progress is cancelled.
  function syncConversation(emptyMeansOther) {
    const moved = location.href !== lastUrl;
    const thread = threadState();
    let other = thread === 'other' || (thread === 'empty' && Boolean(emptyMeansOther));
    if (!moved && !other) return false;
    const prevUrl = lastUrl;
    lastUrl = location.href;
    if (moved && !other) {
      const isFirstSave = typeof P.isNewAiStudioChatSaveTransition === 'function'
        && P.isNewAiStudioChatSaveTransition(prevUrl, lastUrl);
      const samePath = prevUrl.split(/[?#]/)[0] === lastUrl.split(/[?#]/)[0];
      // An address given to the current chat: its turns are still there, or its first answer is being written.
      other = isFirstSave ? !(threadAnchor ? thread === 'same' : isGenerating()) : !samePath;
      if (!other) {
        // AI Studio just assigned a Drive prompt ID to this active new_chat (or only changed its parameters):
        // keep the live turn eligible for execution and preserve lastInjection & sessionWrapUpSent.
        if (isFirstSave) saveCheckUntil = Date.now() + 10000;
        if (lastInjection.url === prevUrl) {
          lastInjection.url = lastUrl;
        }
        if (autoMaxOutputAppliedForUrl === prevUrl) {
          autoMaxOutputAppliedForUrl = lastUrl;
        }
        if (transientRetryState.turnKey && transientRetryState.turnKey.startsWith(prevUrl + '#')) {
          transientRetryState.turnKey = lastUrl + transientRetryState.turnKey.slice(prevUrl.length);
        }
        renderUI();
        return false;
      }
    }
    const dropped = executing || pendingSend;
    execSeq += 1;
    executing = false;
    executingStartedAt = 0;
    autoMaxOutputAppliedForUrl = '';
    activeMediaTask = null;
    maxTokensRecoveredTurns.clear();
    transientRetryState = { turnKey: '', attempts: 0, maxAttempts: 4, nextAt: 0, kind: '', reason: '', triedModels: [], inProgress: false };
    lastInjection = { url: '', configKey: '', profileName: '', projects: [], action: '', verified: false, verifyNote: '', projectCount: 0, toolCount: 0 };
    injectAttemptsForUrl = 0;
    lastTitleCheckAt = 0;
    snapshotExistingHistory();
    if (dropped) {
      showToast('Another conversation is open: the tool results of the previous one were not sent.', true);
      addLog({ kind: 'info', label: 'Results not sent: another conversation was opened', ok: false });
    }
    renderUI();
    if (bridgeState.settings && bridgeState.settings.autoInject) {
      setTimeout(() => { ensurePersistentInjection().catch(() => {}); }, 600);
    }
    return true;
  }

  function snapshotExistingHistory() {
    conversationId = newConversationId();
    generationSeen = false;
    threadAnchor = null;
    saveCheckUntil = 0;
    pendingSend = null;
    seenTurnSignatures.clear();
    textStability.clear();
    lastProcessedTurnEl = null;
    lastProcessedRaw = '';
    if (stabilityTimer) {
      clearTimeout(stabilityTimer);
      stabilityTimer = null;
    }
    pendingManual = null;
    consecutiveAutoTurns = 0;
    sessionWrapUpSent = false;
    turnLimitWrapUpSent = false;
    runawayStoppedTurn = -1;
    markTurnsSeen();
  }

  // STOP, from the pill or from the page: nothing already prepared may leave.
  function stopByUser() {
    aborted = true;
    pausedByManualStop = true;
    execSeq += 1;
    executing = false;
    executingStartedAt = 0;
    pendingSend = null;
    transientRetryState.nextAt = 0;
    if (stabilityTimer) {
      clearTimeout(stabilityTimer);
      stabilityTimer = null;
    }
  }

  function resumeOnUserSend() {
    // What was stopped, or was there before the user wrote, stays as it is: only the next answers may run.
    if (aborted || !generationSeen) markTurnsSeen();
    consecutiveAutoTurns = 0;
    sessionWrapUpSent = false;
    turnLimitWrapUpSent = false;
    const wasPaused = pausedByManualStop;
    aborted = false;
    pausedByManualStop = false;
    runawayStoppedTurn = -1;
    if (wasPaused) {
      addLog({ kind: 'info', label: 'User sent a new message — resuming auto-execution', ok: true });
      renderUI();
    }
  }

  function getLiveAiStudioStateMeta(turnOffset = 0) {
    const turnsInfo = { used: consecutiveAutoTurns + (Number(turnOffset) || 0), max: getTurnCap() };
    if (PWR && typeof PWR.readRunSettingsStateDom === 'function') {
      return PWR.readRunSettingsStateDom(document, {
        model: liveTelemetry.model,
        activeProfileId,
        currentThinkingLevel,
        lastOutputLength,
        totalTokens: liveTelemetry.totalTokens,
        contextWindow: liveTelemetry.contextWindow,
        finishReason: liveTelemetry.finishReason,
        autoPilotEnabled,
        turns: turnsInfo,
      });
    }
    return {
      model: liveTelemetry.model || 'unknown',
      profile: activeProfileId,
      thinkingLevel: currentThinkingLevel,
      outputLength: lastOutputLength,
      context: {
        used: liveTelemetry.totalTokens || 0,
        limit: liveTelemetry.contextWindow || 1048576,
        pct: liveTelemetry.totalTokens ? Math.round((liveTelemetry.totalTokens / (liveTelemetry.contextWindow || 1048576)) * 1000) / 10 : 0,
      },
      turns: turnsInfo,
      autoPilot: autoPilotEnabled,
    };
  }

  async function executeAiStudioMetaTool(call, budgetState) {
    const t0 = Date.now();
    const tool = String((call && call.tool) || '').trim();
    const args = (call && call.arguments && typeof call.arguments === 'object') ? call.arguments : {};
    const makeRes = (ok, text, error, extra) => Object.assign({
      ok: Boolean(ok),
      tool,
      project: 'aistudio',
      ms: Date.now() - t0,
      text: ok ? String(text || '') : '',
      error: ok ? '' : String(error || 'AI Studio meta-tool error'),
    }, extra || {});

    if (tool === 'aistudio_get_state') {
      const st = getLiveAiStudioStateMeta();
      const s = bridgeState.settings || {};
      const customProfiles = (s.customProfiles || []).map(p => p && p.id).filter(Boolean);
      return makeRes(true, JSON.stringify({
        state: st,
        bridgeSettings: {
          mode: s.mode || 'full_auto',
          maxConsecutiveTurns: getTurnCap(),
          turnDelayMs: Number(s.turnDelayMs ?? 120),
          resultBudgetChars: Number(s.resultBudgetChars || 220000),
          contextWarnPct: Number(s.contextWarnPct || 60),
          contextCriticalPct: Number(s.contextCriticalPct || 80),
          autoWrapUpEnabled: s.autoWrapUpEnabled !== false,
          autoWrapUpPct: Number(s.autoWrapUpPct || 90),
          autoMaxOutput: s.autoMaxOutput !== false,
          autoRetryErrors: s.autoRetryErrors !== false,
          dynamicThinking: Boolean(dynamicThinkingEnabled),
          virtualCursor: s.virtualCursor !== false,
          autoSubmitSeed: s.autoSubmitSeed !== false,
          customProfiles,
        },
      }, null, 2));
    }

    if (tool === 'aistudio_list_models') {
      if (!PWR || typeof PWR.listAvailableModelsDom !== 'function') {
        return makeRes(false, '', 'Model discovery unavailable.');
      }
      const mRes = await PWR.listAvailableModelsDom(document);
      addLog({ kind: 'info', label: `Listed ${mRes.models.length} models`, ok: mRes.ok });
      return makeRes(mRes.ok, JSON.stringify(mRes, null, 2), mRes.ok ? '' : 'Model selector not found in AI Studio.');
    }

    if (tool === 'aistudio_attach_files') {
      const paths = Array.isArray(args.paths) ? args.paths.map(s => String(s || '').trim()).filter(Boolean) : [];
      const includeStudio = Boolean(args.includeLatestStudioMedia);
      if (!paths.length && !includeStudio) {
        return makeRes(false, '', 'Provide paths[] and/or includeLatestStudioMedia=true.');
      }
      const projName = String(args.project || resolveDefaultProjectName() || '').trim();
      const desiredRes = String(args.mediaResolution || '').trim().toLowerCase() ||
        (PWR && typeof PWR.recommendedMediaResolutionForFiles === 'function'
          ? PWR.recommendedMediaResolutionForFiles(paths.map(p => ({ path: p })))
          : '');
      if (desiredRes && PWR && typeof PWR.setMediaResolutionDom === 'function') {
        try { await PWR.setMediaResolutionDom(document, desiredRes); } catch { /* best-effort */ }
      }
      // Prefer native CDP DOM.setFileInputFiles in Direct CDP mode (zero base64 overhead, handles large videos/PDFs/Office docs),
      // verifying that the AI Studio composer DOM actually mutated before reporting success.
      if (typeof window.__reboundCdpSend === 'function') {
        const inp = findPromptInput();
        const zone = (inp && inp.closest && inp.closest('ms-prompt-input-wrapper, ms-prompt-box, footer, form'))
          || (inp && inp.parentElement)
          || document.body;
        let domMutated = false;
        const obs = zone && typeof MutationObserver === 'function'
          ? new MutationObserver(muts => {
              if (muts.some(m => [...m.addedNodes].some(n => n && n.nodeType === 1))) domMutated = true;
            })
          : null;
        if (obs) obs.observe(zone, { childList: true, subtree: true });
        try {
          const cdpResp = await sendBg({
            type: 'CDP_ATTACH_FILES',
            project: projName,
            paths,
            includeLatestStudioMedia: includeStudio,
          });
          if (cdpResp && cdpResp.ok && cdpResp.attached > 0) {
            const mutated = obs ? await waitForCondition(() => domMutated, 2600, 80) : true;
            if (mutated) {
              await waitForCondition(() => Boolean(findRunButton(findPromptInput())), 30000);
              addLog({ kind: 'info', label: `Attached ${cdpResp.attached} file(s) (CDP native)`, ok: true });
              return makeRes(true, JSON.stringify({
                attached: cdpResp.attached,
                via: 'cdp-native',
                mediaResolution: desiredRes || 'default',
                warnings: cdpResp.warnings || [],
              }, null, 2));
            }
          }
        } finally {
          if (obs) obs.disconnect();
        }
      }
      const mediaToAttach = [];
      const warnings = [];
      if (paths.length) {
        const resp = await sendBg({ type: 'READ_PROJECT_FILES_FOR_ATTACH', project: projName, paths });
        if (resp && resp.ok && Array.isArray(resp.items)) {
          mediaToAttach.push(...resp.items);
          if (Array.isArray(resp.errors) && resp.errors.length) warnings.push(...resp.errors);
        } else {
          warnings.push((resp && resp.error) || 'Failed to read project files for attachment.');
        }
      }
      if (includeStudio) {
        const sResp = await sendBg({ type: 'GET_LATEST_STUDIO_MEDIA' });
        if (sResp && sResp.ok && sResp.data) {
          mediaToAttach.push({
            filename: sResp.filename || 'studio-media',
            mimeType: sResp.mimeType || 'video/mp4',
            data: sResp.data,
          });
        } else {
          warnings.push((sResp && sResp.error) || 'No Studio media found.');
        }
      }
      if (!mediaToAttach.length) {
        return makeRes(false, '', warnings.join('; ') || 'No attachments prepared.');
      }
      addLog({ kind: 'info', label: `Queued ${mediaToAttach.length} file attachment(s)`, ok: true });
      return makeRes(
        true,
        JSON.stringify({
          queuedAttachments: mediaToAttach.map(m => ({ filename: m.filename, mimeType: m.mimeType })),
          mediaResolution: desiredRes || 'default',
          warnings,
        }, null, 2),
        '',
        { images: mediaToAttach }
      );
    }

    if (tool === 'aistudio_extract_media') {
      const res = await extractAndSaveLatestMedia({
        project: args.project,
        outputDir: args.outputDir,
        filenamePrefix: args.filenamePrefix,
        turnIndex: typeof args.turnIndex === 'number' ? args.turnIndex : undefined,
      });
      return makeRes(Boolean(res && res.ok), JSON.stringify(res, null, 2), (res && res.error) || 'Media extraction failed');
    }

    if (tool === 'aistudio_generate_media') {
      if (budgetState.tabActions >= 1) {
        return makeRes(false, '', 'Only 1 tab/worker action is allowed per turn.');
      }
      const kind = String(args.kind || 'image').trim().toLowerCase();
      const prompt = String(args.prompt || '').trim();
      if (!prompt) return makeRes(false, '', 'Missing required "prompt" argument.');
      budgetState.tabActions += 1;
      const resp = await sendBg({
        type: 'SPAWN_MEDIA_WORKER',
        sourceUrl: location.href,
        kind,
        prompt,
        model: typeof args.model === 'string' ? args.model.trim() : '',
        aspectRatio: typeof args.aspectRatio === 'string' ? args.aspectRatio.trim() : '',
        imageSize: typeof args.imageSize === 'string' ? args.imageSize.trim() : '',
        referencePaths: Array.isArray(args.referencePaths) ? args.referencePaths : [],
        outputDir: typeof args.outputDir === 'string' && args.outputDir.trim() ? args.outputDir.trim() : 'aistudio-media',
        filenamePrefix: typeof args.filenamePrefix === 'string' && args.filenamePrefix.trim() ? args.filenamePrefix.trim() : `aistudio-${kind}`,
        project: String(args.project || resolveDefaultProjectName() || '').trim(),
      });
      if (resp && resp.ok) {
        addLog({ kind: 'info', label: `Spawned ${kind} worker (${resp.model || ''})`, ok: true });
        return makeRes(true, JSON.stringify(resp, null, 2));
      }
      return makeRes(false, '', (resp && resp.error) || 'SPAWN_MEDIA_WORKER requires Direct CDP mode.');
    }

    if (tool === 'aistudio_sync_native_fc') {
      const ok = await syncNativeFunctionDeclarations();
      return makeRes(ok, ok ? 'Synced native Gemini Function Calling declarations into AI Studio.' : '', ok ? '' : 'Could not sync native Function Calling.');
    }

    if (tool === 'aistudio_set_settings') {
      if (!autoPilotEnabled) {
        return makeRes(false, '', 'Agent Auto-Pilot is disabled. Ask the user to enable Auto-Pilot to change bridge settings.');
      }
      const blockedHumanKeys = ['mode', 'maxConsecutiveTurns', 'autoWrapUpEnabled', 'autoWrapUpPct'].filter(k => args[k] !== undefined);
      const patch = {};
      if (typeof args.turnDelayMs === 'number' && Number.isFinite(args.turnDelayMs)) patch.turnDelayMs = Math.max(0, Math.min(30000, Math.round(args.turnDelayMs)));
      if (typeof args.resultBudgetChars === 'number' && Number.isFinite(args.resultBudgetChars)) patch.resultBudgetChars = Math.max(32000, Math.min(800000, Math.round(args.resultBudgetChars)));
      if (typeof args.virtualCursor === 'boolean') patch.virtualCursor = args.virtualCursor;
      if (typeof args.autoSubmitSeed === 'boolean') patch.autoSubmitSeed = args.autoSubmitSeed;
      if (typeof args.autoMaxOutput === 'boolean') patch.autoMaxOutput = args.autoMaxOutput;
      if (typeof args.autoRetryErrors === 'boolean') patch.autoRetryErrors = args.autoRetryErrors;
      if (typeof args.dynamicThinking === 'boolean') {
        patch.dynamicThinking = args.dynamicThinking;
        dynamicThinkingEnabled = args.dynamicThinking;
      }
      if (!Object.keys(patch).length) {
        if (blockedHumanKeys.length) {
          return makeRes(false, '', `Refused: ${blockedHumanKeys.join(', ')} are user-controlled guardrails and cannot be changed by the agent.`);
        }
        return makeRes(false, '', 'No valid bridge settings supplied.');
      }
      const r = await sendBg({ type: 'SET_SETTINGS', patch, persist: false });
      if (r && r.state) {
        bridgeState = r.state;
        syncRuntimeFromBridgeSettings();
        renderUI();
      }
      addLog({ kind: 'info', label: `Bridge settings updated (session only): ${Object.keys(patch).join(', ')}`, ok: true });
      return makeRes(true, JSON.stringify({ updated: patch, blockedHumanKeys, persisted: false, settings: bridgeState.settings }, null, 2));
    }

    if (tool === 'aistudio_ui_action') {
      const act = String(args.action || '').trim().toLowerCase();
      if (act !== 'inspect_controls' && act !== 'read_notices' && !autoPilotEnabled) {
        return makeRes(false, '', 'Agent Auto-Pilot is disabled. Ask the user to enable Auto-Pilot for UI actions.');
      }
      if (act === 'open_surface' || act === 'new_chat') {
        if (budgetState.tabActions >= 1) return makeRes(false, '', 'Only 1 tab action is allowed per turn.');
        budgetState.tabActions += 1;
        const surface = act === 'new_chat' ? 'chat' : String(args.surface || 'chat');
        const resp = await sendBg({
          type: 'OPEN_SURFACE_TAB',
          sourceUrl: location.href,
          surface,
          model: typeof args.model === 'string' ? args.model.trim() : '',
          prompt: String(args.prompt || ''),
          autoSubmit: Boolean(args.autoSubmit),
        });
        if (resp && resp.ok) {
          addLog({ kind: 'info', label: `Opened ${surface} tab`, ok: true });
          return makeRes(true, JSON.stringify(resp, null, 2));
        }
        return makeRes(false, '', (resp && resp.error) || 'OPEN_SURFACE_TAB requires Direct CDP mode.');
      }
      if (act === 'compact_context') {
        if (args.applyToDom === true && PWR && typeof PWR.compactOldTurnsInDom === 'function') {
          const domRes = await PWR.compactOldTurnsInDom(document, { minChars: 12000, keepTail: 4 });
          addLog({ kind: 'info', label: `Compacted ${domRes.compactedCount} DOM turn(s) (-${Math.round((domRes.charsSaved || 0) / 1000)}k chars)`, ok: Boolean(domRes.ok) });
          return makeRes(Boolean(domRes.ok), JSON.stringify(domRes, null, 2));
        }
        const turns = findModelTurns();
        const compacted = turns.slice(0, Math.max(0, turns.length - 2)).map(t => {
          const raw = extractCleanTurnText(t);
          return raw.includes('<rebound_results') && PWR && typeof PWR.compactOldToolResultsText === 'function'
            ? PWR.compactOldToolResultsText(raw)
            : raw.slice(0, 280);
        }).filter(Boolean);
        return makeRes(true, JSON.stringify({
          ok: true,
          compactedTurns: compacted.length,
          digest: compacted.slice(-8).join('\n---\n'),
          tip: 'Pass applyToDom=true to compact oversized old <rebound_results> in-place, or call aistudio_branch_handoff for a clean 0%-context tab.',
        }, null, 2));
      }
      if (act === 'append_turn') {
        const textToAppend = String(args.text || args.prompt || '').trim();
        if (!textToAppend) return makeRes(false, '', 'Missing "text" or "prompt" for append_turn.');
        const input = findPromptInput();
        if (!input) return makeRes(false, '', 'AI Studio prompt composer not found.');
        if (composerBusy()) return makeRes(false, '', 'The chat box contains the user\'s own text (or an answer is being written): nothing was added.');
        setNativeInputValue(input, textToAppend);
        await bgSleep(120);
        if (PWR && typeof PWR.humanPressKey === 'function') {
          await PWR.humanPressKey('Enter', { altKey: true }, input);
        } else {
          input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', code: 'Enter', altKey: true, bubbles: true, cancelable: true }));
        }
        await bgSleep(220);
        addLog({ kind: 'info', label: `Appended turn (Alt+Enter, ${textToAppend.length} chars)`, ok: true });
        return makeRes(true, JSON.stringify({ ok: true, action: 'append_turn', length: textToAppend.length }));
      }
      if (act === 'delete_turn') {
        const allTurns = [...document.querySelectorAll('ms-chat-turn, .chat-turn-container')].filter(el => el && el.isConnected && !el.closest('#rebound-aistudio-host'));
        const turns = allTurns.length ? allTurns : findModelTurns();
        if (!turns.length) return makeRes(false, '', 'No turn available to delete.');
        const idx = typeof args.turnIndex === 'number' && args.turnIndex >= 0 && args.turnIndex < turns.length ? args.turnIndex : turns.length - 1;
        const dRes = PWR && typeof PWR.deleteTurnDom === 'function'
          ? await PWR.deleteTurnDom(document, turns[idx])
          : { ok: false, error: 'Delete helper unavailable.' };
        addLog({ kind: 'info', label: `Deleted turn #${idx + 1}`, ok: Boolean(dRes.ok) });
        return makeRes(Boolean(dRes.ok), JSON.stringify(dRes, null, 2), dRes.error || 'Delete turn failed');
      }
      if (act === 'edit_turn') {
        const replacement = String(args.text ?? args.prompt ?? '');
        if (!replacement) return makeRes(false, '', 'Missing "text" or "prompt" for edit_turn.');
        const allTurns = [...document.querySelectorAll('ms-chat-turn, .chat-turn-container')].filter(el => el && el.isConnected && !el.closest('#rebound-aistudio-host'));
        const turns = allTurns.length ? allTurns : findModelTurns();
        if (!turns.length) return makeRes(false, '', 'No turn available to edit.');
        const idx = typeof args.turnIndex === 'number' && args.turnIndex >= 0 && args.turnIndex < turns.length ? args.turnIndex : turns.length - 1;
        const eRes = PWR && typeof PWR.editTurnDom === 'function'
          ? await PWR.editTurnDom(document, turns[idx], replacement)
          : { ok: false, error: 'Edit helper unavailable.' };
        addLog({ kind: 'info', label: `Edited turn #${idx + 1}`, ok: Boolean(eRes.ok) });
        return makeRes(Boolean(eRes.ok), JSON.stringify(eRes, null, 2), eRes.error || 'Edit turn failed');
      }
      if (act === 'branch_from_turn') {
        const turns = findModelTurns();
        if (!turns.length) return makeRes(false, '', 'No model turn available to branch from.');
        const idx = typeof args.turnIndex === 'number' && args.turnIndex >= 0 && args.turnIndex < turns.length ? args.turnIndex : turns.length - 1;
        const bRes = PWR && typeof PWR.branchFromTurnDom === 'function'
          ? await PWR.branchFromTurnDom(document, turns[idx])
          : { ok: false, error: 'Branch helper unavailable.' };
        return makeRes(Boolean(bRes.ok), JSON.stringify(bRes, null, 2), bRes.error || 'Branch failed');
      }
      if (act === 'rerun_turn') {
        const turns = findModelTurns();
        if (!turns.length) return makeRes(false, '', 'No model turn available to rerun.');
        const idx = typeof args.turnIndex === 'number' && args.turnIndex >= 0 && args.turnIndex < turns.length ? args.turnIndex : turns.length - 1;
        const btn = PWR && typeof PWR.findTurnRerunButton === 'function' ? PWR.findTurnRerunButton(turns[idx], document) : null;
        if (!btn) return makeRes(false, '', 'Rerun button not found on target turn.');
        if (PWR && typeof PWR.humanClick === 'function') await PWR.humanClick(btn);
        else btn.click();
        addLog({ kind: 'info', label: `Reran turn #${idx + 1}`, ok: true });
        return makeRes(true, JSON.stringify({ ok: true, action: 'rerun_turn', turnIndex: idx }));
      }
      if (act === 'open_panel' && String(args.panel || '').toLowerCase() === 'system_instructions') {
        const ta = findSystemInstructionsTextarea();
        if (ta) return makeRes(true, JSON.stringify({ ok: true, panel: 'system_instructions', alreadyOpen: true }));
        const btn = document.querySelector('button[aria-label*="System instructions" i], button[aria-label*="Instructions syst" i], ms-system-instructions button, button.system-instructions-card');
        if (btn && isVisible(btn)) {
          if (PWR && typeof PWR.humanClick === 'function') await PWR.humanClick(btn);
          else btn.click();
          await bgSleep(260);
          return makeRes(Boolean(findSystemInstructionsTextarea()), JSON.stringify({ ok: true, panel: 'system_instructions' }));
        }
        return makeRes(false, '', 'System instructions button not found.');
      }
      if (!PWR || typeof PWR.performUiActionDom !== 'function') {
        return makeRes(false, '', 'UI action controller unavailable.');
      }
      const uiRes = await PWR.performUiActionDom(document, args);
      addLog({ kind: 'info', label: `UI ${act}${args.target ? ': ' + String(args.target).slice(0, 28) : ''}`, ok: Boolean(uiRes && uiRes.ok) });
      return makeRes(Boolean(uiRes && uiRes.ok), JSON.stringify(uiRes, null, 2), (uiRes && uiRes.error) || 'UI action failed');
    }

    if (!autoPilotEnabled) {
      return makeRes(false, '', 'Agent Auto-Pilot is disabled in the AI Studio Power Suite drawer. Ask the user to enable Auto-Pilot to allow self-reconfiguration.');
    }

    if (tool === 'aistudio_configure') {
      if (budgetState.configChanges >= 4) {
        return makeRes(false, '', 'Per-turn self-configuration limit reached (max 4 per turn).');
      }
      if (!PWR || typeof PWR.configureAiStudioDom !== 'function') {
        return makeRes(false, '', 'AI Studio Power Suite DOM controller unavailable.');
      }
      budgetState.configChanges += 1;
      const res = await PWR.configureAiStudioDom(document, args);
      if (res.thinkingLevel) currentThinkingLevel = res.thinkingLevel;
      if (res.outputLength) lastOutputLength = res.outputLength;
      const liveSt = getLiveAiStudioStateMeta();
      const summary = res.applied.length ? res.applied.join(', ') : 'no changes applied';
      addLog({ kind: 'info', label: `Agent self-config: ${summary}`, ok: res.ok });
      renderUI();
      return makeRes(
        res.ok,
        JSON.stringify({ applied: res.applied, skipped: res.skipped, state: liveSt }, null, 2),
        res.ok ? '' : `Could not apply requested settings (skipped: ${res.skipped.join(', ')})`
      );
    }

    if (tool === 'aistudio_apply_profile') {
      if (budgetState.configChanges >= 4) {
        return makeRes(false, '', 'Per-turn self-configuration limit reached (max 4 per turn).');
      }
      const profileId = String(args.profile || '').trim();
      if (!profileId) return makeRes(false, '', 'Missing required "profile" argument.');
      budgetState.configChanges += 1;
      const ok = await applyAgentProfile(profileId);
      const liveSt = getLiveAiStudioStateMeta();
      return makeRes(
        ok,
        JSON.stringify({ profile: activeProfileId || profileId, state: liveSt }, null, 2),
        ok ? '' : `Unknown or unapplicable profile "${profileId}".`
      );
    }

    if (tool === 'aistudio_branch_handoff') {
      if (budgetState.tabActions >= 1) {
        return makeRes(false, '', 'Only 1 branch/swarm tab action is allowed per turn.');
      }
      budgetState.tabActions += 1;
      const turns = findModelTurns();
      const lastText = turns.length ? extractCleanTurnText(turns[turns.length - 1]) : '';
      const bundle = getTargetInstructionBundle();
      const customBlocks = [];
      if (args.summary) customBlocks.push(`## Agent handoff summary\n${String(args.summary).trim()}`);
      if (args.nextSteps) customBlocks.push(`## Next steps\n${String(args.nextSteps).trim()}`);
      const basePrompt = PWR && typeof PWR.buildHandoffPrompt === 'function'
        ? PWR.buildHandoffPrompt({
            projects: bundle.projects,
            activityLog,
            lastModelText: lastText,
            telemetry: liveTelemetry,
          })
        : '';
      const prompt = customBlocks.length ? `${customBlocks.join('\n\n')}\n\n${basePrompt}` : basePrompt;
      const autoSubmit = typeof args.autoSubmit === 'boolean'
        ? args.autoSubmit
        : Boolean(bridgeState.settings && bridgeState.settings.autoSubmitSeed !== false);
      const resp = await sendBg({
        type: 'OPEN_HANDOFF_TAB',
        sourceUrl: location.href,
        prompt,
        autoSubmit,
        profile: typeof args.profile === 'string' ? args.profile.trim() : '',
        model: typeof args.model === 'string' ? args.model.trim() : '',
      });
      if (resp && resp.ok) {
        addLog({ kind: 'info', label: `Agent branched handoff tab${autoSubmit ? ' (auto-start)' : ''}`, ok: true });
        return makeRes(true, `Opened a fresh AI Studio handoff tab${autoSubmit ? ' (auto-submitting)' : ''} with your summary and next steps.`);
      }
      return makeRes(false, '', (resp && resp.error) || 'OPEN_HANDOFF_TAB requires Direct CDP mode.');
    }

    if (tool === 'aistudio_spawn_swarm') {
      if (budgetState.tabActions >= 1) {
        return makeRes(false, '', 'Only 1 branch/swarm tab action is allowed per turn.');
      }
      const rawTasks = Array.isArray(args.tasks) ? args.tasks.map(s => String(s || '').trim()).filter(Boolean) : [];
      if (!rawTasks.length) {
        return makeRes(false, '', 'Missing required non-empty "tasks" array.');
      }
      budgetState.tabActions += 1;
      const defaultProj = resolveDefaultProjectName();
      const autoSubmit = typeof args.autoSubmit === 'boolean'
        ? args.autoSubmit
        : Boolean(bridgeState.settings && bridgeState.settings.autoSubmitSeed !== false);
      const resp = await sendBg({
        type: 'SPAWN_SWARM',
        sourceUrl: location.href,
        project: defaultProj || '',
        goal: String(args.goal || '').trim(),
        tasks: rawTasks.slice(0, 10),
        useWorktrees: args.useWorktrees !== false,
        openCompare: args.openCompare !== false,
        autoSubmit,
        profile: typeof args.profile === 'string' ? args.profile.trim() : '',
        model: typeof args.model === 'string' ? args.model.trim() : '',
      });
      if (resp && resp.ok) {
        addLog({ kind: 'info', label: `Agent launched Swarm (${rawTasks.slice(0, 10).length} workers)`, ok: true });
        return makeRes(true, JSON.stringify(resp.result || resp, null, 2));
      }
      return makeRes(false, '', (resp && resp.error) || 'SPAWN_SWARM requires Direct CDP mode.');
    }

    return makeRes(false, '', `Unknown AI Studio meta-tool: ${tool}`);
  }

  function hasActiveWebTools() {
    try {
      const st = getLiveAiStudioStateMeta(0);
      const tools = st && st.tools;
      return Boolean(tools && (tools.googleSearch || tools.urlContext || tools.googleMaps));
    } catch {
      return false;
    }
  }

  async function executeAndReply(calls, turnId, turnSig, userApproved = false) {
    if (!isOwnerActive() || executing || syncConversation()) return;
    const myExecSeq = ++execSeq;
    const cancelled = () => {
      syncConversation();
      return !isOwnerActive() || myExecSeq !== execSeq;
    };
    executing = true;
    executingStartedAt = Date.now();
    aborted = false;
    pausedByManualStop = false;
    pendingManual = null;
    transientRetryState.nextAt = 0;
    transientRetryState.inProgress = false;
    renderUI();

    try {
      const defaultProj = resolveDefaultProjectName();
      const routedCalls = defaultProj
        ? calls.map(c => (c && c.valid && !c.project ? Object.assign({}, c, { project: defaultProj }) : c))
        : calls;

      const chatTitle = detectChatTitle();
      if (chatTitle && chatTitle !== lastSyncedChatTitle) {
        lastSyncedChatTitle = chatTitle;
        sendBg({ type: 'SET_CHAT_TITLE', title: chatTitle, project: defaultProj || undefined }).catch(() => {});
      }

      const isMeta = c => Boolean(c && c.valid && typeof P.isAiStudioMetaTool === 'function' && P.isAiStudioMetaTool(c.tool));
      const mcpCalls = [];
      const mcpPositions = [];
      const orderedResults = new Array(routedCalls.length);
      const metaBudget = { configChanges: 0, tabActions: 0 };
      let hasMetaCalls = false;

      for (let i = 0; i < routedCalls.length; i++) {
        const c = routedCalls[i];
        if (isMeta(c)) {
          hasMetaCalls = true;
          orderedResults[i] = await executeAiStudioMetaTool(c, metaBudget);
          if (cancelled()) return;
        } else {
          mcpPositions.push(i);
          mcpCalls.push(c);
        }
      }

      const hasNativeWidgets = calls.some(c => c && c.native && c.responseInput && c.responseInput.isConnected);
      let resp = { ok: true, results: [], formatted: '', images: [] };
      // Seen before it leaves: without an answer (timeout, lost connection) the tools may have run all the same.
      seenTurnSignatures.add(turnSig);
      if (mcpCalls.length) {
        resp = await sendBg({
          type: 'EXECUTE_CALLS',
          calls: mcpCalls,
          turnId,
          conversationId,
          modeOverride: tabAutoModeOverride || undefined,
          userApproved: Boolean(userApproved),
          webToolsActive: hasActiveWebTools(),
          compactResults: !hasMetaCalls && !hasNativeWidgets,
        });
      }
      if (cancelled()) return;
      if (!resp || !resp.ok) {
        if (/Receiving end does not exist/i.test(String(resp && resp.error))) seenTurnSignatures.delete(turnSig); // never left
        showToast(resp && resp.error ? resp.error : 'Tool execution failed', true);
        addLog({ kind: 'error', label: (resp && resp.error) || 'Execution error', ok: false });
        return;
      }
      const mcpResList = resp.results || [];
      for (let k = 0; k < mcpPositions.length; k++) {
        orderedResults[mcpPositions[k]] = mcpResList[k] || { ok: false, tool: mcpCalls[k]?.tool || 'unknown', error: 'Missing tool result' };
      }
      const resultsList = orderedResults.filter(Boolean);
      let hadError = false;
      let hadSubError = false;
      for (const r of resultsList) {
        const subErr = Number(r.subErrors || 0) || 0;
        const subTot = Number(r.subTotal || 0) || 0;
        if (!r.ok) hadError = true;
        if (subErr > 0) {
          hadSubError = true;
          hadError = true;
        }
        addLog({
          kind: 'tool',
          label: `${r.project ? r.project + ':' : ''}${r.tool}${subErr > 0 ? ` (${subErr}/${subTot} err)` : ''}`,
          ms: r.ms,
          ok: Boolean(r.ok && subErr === 0),
          detail: r.ok ? (subErr > 0 ? 'partial batch error' : '') : (r.error || '').slice(0, 90),
        });
      }

      const hadParseError = calls.some(c => !c || !c.valid);
      if (hadError || hadSubError || hadParseError) {
        consecutiveSmoothTurns = 0;
      } else {
        consecutiveSmoothTurns += 1;
      }
      const selfAdjustedThinking = hasMetaCalls && routedCalls.some(c => c && (c.tool === 'aistudio_configure' || c.tool === 'aistudio_apply_profile'));
      if (liveTelemetry.finishReason === 'MAX_TOKENS' && bridgeState.settings && bridgeState.settings.autoMaxOutput !== false && PWR && typeof PWR.setOutputLengthDom === 'function') {
        try {
          const outRes = await PWR.setOutputLengthDom(document, 'max');
          if (outRes && outRes.ok) {
            lastOutputLength = outRes.value;
            addLog({ kind: 'info', label: `Max output -> ${outRes.value} (MAX_TOKENS)`, ok: true });
          }
        } catch { /* ignore */ }
      }
      // Dynamic Thinking is opt-in (OFF by default) because changing thinking_level mid-session invalidates 100% of Gemini 4's implicit 95% prefix cache.
      if (dynamicThinkingEnabled && !selfAdjustedThinking && PWR && typeof PWR.suggestThinkingLevel === 'function') {
        try {
          const suggestion = PWR.suggestThinkingLevel({
            currentLevel: currentThinkingLevel,
            hadToolError: hadError,
            hadSubError,
            hadParseError,
            finishReason: liveTelemetry.finishReason,
            consecutiveSmoothTurns,
          });
          const canShift = (consecutiveAutoTurns - lastAutoThinkingTurn) >= 2 || suggestion.level === 'high';
          if (suggestion.changed && canShift && typeof PWR.applyThinkingDom === 'function') {
            await PWR.applyThinkingDom(document, suggestion.level, suggestion.budget);
            currentThinkingLevel = suggestion.level;
            lastAutoThinkingTurn = consecutiveAutoTurns;
            addLog({ kind: 'info', label: `Dynamic thinking -> ${suggestion.level} (${suggestion.reason})`, ok: true });
          }
        } catch (err) {
          addLog({
            kind: 'info',
            label: 'Dynamic thinking skipped',
            ok: false,
            detail: (err && err.message ? err.message : String(err)).slice(0, 90),
          });
        }
      }

      let stateMeta = null;
      try {
        stateMeta = getLiveAiStudioStateMeta(1);
      } catch {
        stateMeta = null;
      }
      let formattedPayload = '';
      const budgetChars = Number(bridgeState.settings && bridgeState.settings.resultBudgetChars) || 220000;
      const metaAttachments = resultsList.flatMap(r => (r && Array.isArray(r.images)) ? r.images : []);
      const allMedia = [...(resp.images || []), ...metaAttachments];
      if (hasMetaCalls || !resp.formatted) {
        formattedPayload = P.formatToolResults(resultsList, { stateMeta, maxTotalChars: budgetChars });
      } else {
        const stateTag = typeof P.formatStateMetaTag === 'function' ? P.formatStateMetaTag(stateMeta) : '';
        formattedPayload = stateTag && resp.formatted.startsWith('<rebound_results>\n')
          ? `<rebound_results>\n${stateTag}\n${resp.formatted.slice('<rebound_results>\n'.length)}`
          : resp.formatted;
      }

      if (PWR && typeof PWR.readDomTokenCount === 'function') {
        const domTokNow = PWR.readDomTokenCount(document);
        if (domTokNow && domTokNow.totalTokens > 0) {
          updateTelemetry({
            totalTokens: Math.max(Number(liveTelemetry.totalTokens || 0), domTokNow.totalTokens),
            contextWindow: domTokNow.contextWindow || liveTelemetry.contextWindow,
          });
        }
      }
      const maxTurnsNow = getTurnCap();
      const nextTurnNum = consecutiveAutoTurns + 1;
      const wrapEnabled = !(bridgeState.settings && bridgeState.settings.autoWrapUpEnabled === false);
      const wrapThreshold = Math.max(50, Math.min(99, Number(bridgeState.settings && bridgeState.settings.autoWrapUpPct) || 90));
      const ctxLimitNow = Number(liveTelemetry.contextWindow || 1048576) || 1048576;
      const ctxPctNow = liveTelemetry.totalTokens ? Math.round((liveTelemetry.totalTokens / ctxLimitNow) * 100) : 0;
      const turnPctNow = maxTurnsNow > 0 ? Math.round((nextTurnNum / maxTurnsNow) * 100) : 0;
      const quotaPctNow = Math.max(ctxPctNow, turnPctNow);
      const quotaReason = ctxPctNow >= turnPctNow ? `context_${ctxPctNow}pct` : `turns_${nextTurnNum}_of_${maxTurnsNow}`;
      const penultimateTurnWarn = maxTurnsNow >= 2 && nextTurnNum >= maxTurnsNow - 1 && turnPctNow >= 50;
      let activeWrapNotice = '';

      if (maxTurnsNow > 0 && nextTurnNum >= maxTurnsNow && typeof P.buildTurnLimitWrapUpNotice === 'function') {
        const wrapNotice = P.buildTurnLimitWrapUpNotice(nextTurnNum, maxTurnsNow, { mcpName: resolveWrapUpMcpName() });
        if (wrapNotice) {
          activeWrapNotice = wrapNotice;
          formattedPayload = formattedPayload.endsWith('</rebound_results>')
            ? `${formattedPayload.slice(0, -'</rebound_results>'.length)}${wrapNotice}\n</rebound_results>`
            : `${formattedPayload}\n${wrapNotice}`;
          sessionWrapUpSent = true;
          turnLimitWrapUpSent = true;
          addLog({ kind: 'info', label: `Final turn (${nextTurnNum}/${maxTurnsNow}): sent wrap-up notice`, ok: true });
        }
      } else if (wrapEnabled && !sessionWrapUpSent && (quotaPctNow >= wrapThreshold || penultimateTurnWarn) && typeof P.buildSessionQuotaWrapUpNotice === 'function') {
        const effPct = quotaPctNow >= wrapThreshold ? quotaPctNow : turnPctNow;
        const effThr = quotaPctNow >= wrapThreshold ? wrapThreshold : Math.max(50, Math.min(wrapThreshold, turnPctNow));
        const effReason = quotaPctNow >= wrapThreshold ? quotaReason : `turns_${nextTurnNum}_of_${maxTurnsNow}`;
        const qNotice = P.buildSessionQuotaWrapUpNotice(effPct, effThr, effReason, { mcpName: resolveWrapUpMcpName() });
        if (qNotice) {
          activeWrapNotice = qNotice;
          formattedPayload = formattedPayload.endsWith('</rebound_results>')
            ? `${formattedPayload.slice(0, -'</rebound_results>'.length)}${qNotice}\n</rebound_results>`
            : `${formattedPayload}\n${qNotice}`;
          sessionWrapUpSent = true;
          addLog({
            kind: 'info',
            label: effReason.startsWith('turns_')
              ? `Auto wrap-up (${nextTurnNum}/${maxTurnsNow} turns — wrap up for next session)`
              : `Auto wrap-up (${effPct}% >= ${effThr}% session quota — anti-degradation)`,
            ok: true,
          });
        }
      }

      const rawDelay = bridgeState.settings && typeof bridgeState.settings.turnDelayMs === 'number'
        ? bridgeState.settings.turnDelayMs
        : 120;
      const delay = Math.max(0, rawDelay);
      if (delay > 0) {
        await bgSleep(delay);
      }
      if (cancelled()) return;

      // If calls originated from AI Studio Native Function Calling widgets with inline response boxes, fill them directly.
      const nativeWidgets = calls.filter(c => c && c.native && c.responseInput && c.responseInput.isConnected);
      const fillNativeWidgets = () => {
        for (let i = 0; i < nativeWidgets.length; i++) {
          const w = nativeWidgets[i];
          const r = resultsList[i];
          const payloadObj = {
            status: r.ok ? 'ok' : 'error',
            project: r.project || '',
            output: r.ok ? (r.text || '') : (r.error || ''),
          };
          if (activeWrapNotice && i === nativeWidgets.length - 1) {
            payloadObj.rebound_notice = activeWrapNotice;
          }
          const payload = JSON.stringify(payloadObj);
          setNativeInputValue(w.responseInput, payload);
          if (w.submitButton && w.submitButton.isConnected) {
            w.submitButton.click();
          }
        }
        const runBtn = findRunButton(findPromptInput());
        if (runBtn) runBtn.click();
        return true;
      };
      const isNative = nativeWidgets.length > 0 && nativeWidgets.length === resultsList.length;
      const held = pendingSend; // earlier results still waiting: they leave first, in the same message
      pendingSend = null;
      await sendOrHold(held
        ? { text: `${held.text}\n${formattedPayload}`, media: [...held.media, ...allMedia] }
        : { text: formattedPayload, media: allMedia, native: isNative ? fillNativeWidgets : null });
    } catch (err) {
      const errMsg = (err && err.message ? err.message : String(err)).slice(0, 140);
      try { console.error('[rebound-mcp] executeAndReply failed:', err); } catch { /* ignore */ }
      showToast(`Bridge reply error: ${errMsg}`, true);
      addLog({ kind: 'error', label: 'Bridge reply error', ok: false, detail: errMsg });
    } finally {
      if (myExecSeq === execSeq) {
        executing = false;
        executingStartedAt = 0;
      }
      renderUI();
    }
  }

  async function runTransientErrorRecovery(turnEl, turnIdx, errInfo, immediate) {
    if (!isOwnerActive() || executing || transientRetryState.inProgress) return;
    if (!turnEl || !turnEl.isConnected) return;
    const now = Date.now();
    if (!immediate && transientRetryState.nextAt > now) return;

    const seq = execSeq;
    transientRetryState.inProgress = true;
    transientRetryState.nextAt = 0;
    transientRetryState.attempts += 1;
    const attemptNum = transientRetryState.attempts;
    renderUI();

    try {
      const shouldSwitchModel =
        (errInfo.kind === 'quota' || attemptNum >= 2) &&
        PWR &&
        typeof PWR.pickNextFallbackModel === 'function' &&
        typeof PWR.selectModelDom === 'function';
      if (shouldSwitchModel) {
        const curState = getLiveAiStudioStateMeta();
        const curModel = curState && curState.model ? curState.model : '';
        const nextModel = PWR.pickNextFallbackModel(curModel, transientRetryState.triedModels);
        if (nextModel) {
          transientRetryState.triedModels.push(nextModel);
          const mRes = await PWR.selectModelDom(document, [nextModel]);
          if (mRes && mRes.found && mRes.changed) {
            showToast(`Switched model to ${mRes.model} after ${errInfo.kind} error.`, false);
            addLog({ kind: 'info', label: `Fallback model -> ${mRes.model}`, ok: true });
            await bgSleep(300);
          }
        }
      }

      syncConversation();
      if (seq !== execSeq || !turnEl.isConnected) return; // stopped, or another conversation is open
      const rerunBtn = PWR && typeof PWR.findTurnRerunButton === 'function'
        ? PWR.findTurnRerunButton(turnEl, document)
        : null;
      if (rerunBtn) {
        if (PWR && typeof PWR.humanClick === 'function') await PWR.humanClick(rerunBtn);
        else rerunBtn.click();
        addLog({ kind: 'info', label: `Auto-retried turn #${turnIdx + 1} (${attemptNum}/${transientRetryState.maxAttempts})`, ok: true });
        showToast(`Auto-retrying failed turn (${attemptNum}/${transientRetryState.maxAttempts})...`, false);
        lastProcessedTurnEl = null;
        lastProcessedRaw = '';
      } else {
        addLog({ kind: 'error', label: 'Auto-retry: Rerun button not found', ok: false });
      }
    } catch (err) {
      addLog({ kind: 'error', label: 'Auto-retry failed', ok: false, detail: String(err && err.message || err).slice(0, 80) });
    } finally {
      transientRetryState.inProgress = false;
      renderUI();
    }
  }

  async function scanLatestTurn() {
    if (!isOwnerActive()) return;
    if (syncConversation()) return;
    const scanSeq = execSeq;
    const targetCfg = getTargetInstructionConfig();
    if (
      bridgeState.settings &&
      bridgeState.settings.autoInject &&
      targetCfg.key &&
      (lastInjection.url !== location.href || lastInjection.configKey !== targetCfg.key)
    ) {
      ensurePersistentInjection().catch(() => {});
    }

    const now = Date.now();
    if (!lastSyncedChatTitle || now - lastTitleCheckAt >= 5000) {
      lastTitleCheckAt = now;
      const chatTitle = detectChatTitle();
      if (chatTitle && chatTitle !== lastSyncedChatTitle) {
        lastSyncedChatTitle = chatTitle;
        const scopedProj = resolveDefaultProjectName();
        sendBg({ type: 'SET_CHAT_TITLE', title: chatTitle, project: scopedProj || undefined }).catch(() => {});
      }
    }

    if (executing) {
      renderPill(); // keep live elapsed timer ticking smoothly without rebuilding the open drawer
      return;
    }
    if (aborted) return;
    const hasConnected = bridgeState.projects.some(p => p.enabled && p.connected);
    if (!hasConnected && !activeMediaTask) return;

    const turns = findModelTurns();
    if (!turns.length) return;
    const lastIdx = turns.length - 1;
    const lastTurn = turns[lastIdx];

    // Check streaming state BEFORE cloning the turn DOM.
    const stopBtn = findStopButton();
    rememberThread();
    const rawText = lastTurn.textContent || '';
    if (stopBtn) {
      noteGeneration();
      if (transientRetryState.nextAt > 0) {
        transientRetryState.nextAt = 0;
        renderUI();
      }
      if (stabilityTimer) {
        clearTimeout(stabilityTimer);
        stabilityTimer = null;
      }
      // Watchdog during streaming: only clone & check if closing/hallucinated tags actually appeared.
      if (
        runawayStoppedTurn !== lastIdx &&
        typeof P.detectRunawayLoop === 'function' &&
        (rawText.includes('</rebound_call') || rawText.includes('<rebound_results'))
      ) {
        const txt = extractCleanTurnText(lastTurn);
        if (txt) {
          const loop = P.detectRunawayLoop(txt);
          if (loop.runaway) {
            runawayStoppedTurn = lastIdx;
            stopBtn.click();
            showToast(`Auto-stopped runaway generation (${loop.reason}).`, true);
            addLog({ kind: 'info', label: `Auto-stopped loop: ${loop.reason}`, ok: false });
          }
        }
      }
      return;
    }

    // Active media generation worker: automatically extract & save generated images/SVG/audio/video to disk!
    if (activeMediaTask && !activeMediaTask.saved && !activeMediaTask.saving && PWR && typeof PWR.extractGeneratedMediaFromTurnDom === 'function') {
      const hasMediaEl = Boolean(lastTurn.querySelector('img, audio, video, svg'));
      if (hasMediaEl) {
        activeMediaTask.saving = true;
        try {
          const mediaItems = await PWR.extractGeneratedMediaFromTurnDom(lastTurn, {
            filenamePrefix: activeMediaTask.filenamePrefix || `aistudio-${activeMediaTask.kind || 'asset'}`,
          });
          if (mediaItems.length) {
            const saveResp = await sendBg({
              type: 'SAVE_GENERATED_MEDIA',
              project: activeMediaTask.project || resolveDefaultProjectName() || '',
              outputDir: activeMediaTask.outputDir || 'aistudio-media',
              items: mediaItems,
            });
            if (saveResp && saveResp.ok) {
              activeMediaTask.saved = true;
              showToast(`Media worker saved ${saveResp.count} file(s) to ${saveResp.outputDir}.`, false);
              addLog({ kind: 'info', label: `Media saved (${saveResp.count} file(s))`, ok: true });
            } else {
              activeMediaTask.failCount = (activeMediaTask.failCount || 0) + 1;
              if (activeMediaTask.failCount >= 3) activeMediaTask.saved = true;
              addLog({ kind: 'error', label: 'Media save failed', ok: false, detail: (saveResp && saveResp.error) || '' });
            }
            renderUI();
          }
        } finally {
          if (activeMediaTask) activeMediaTask.saving = false;
        }
      }
    }

    // Results kept back (user draft, answer in progress): they leave now, or with the results of a newer call.
    if (pendingSend && !pendingManual) {
      const newest = `${lastIdx}:${P.fnv1aHex(readTurnCallText(lastTurn, findNativeCalls(lastTurn)))}`;
      const newCall = (rawText.includes('<rebound_call') || findNativeCalls(lastTurn).length) && !seenTurnSignatures.has(newest);
      if (!newCall) {
        if (composerBusy()) return;
        const item = pendingSend;
        pendingSend = null;
        const seq = ++execSeq;
        executing = true;
        executingStartedAt = Date.now();
        try {
          await sendOrHold(item);
        } finally {
          if (seq === execSeq) {
            executing = false;
            executingStartedAt = 0;
          }
          renderUI();
        }
        return;
      }
    }

    // Check scheduled transient error retry countdown even when turn DOM hasn't changed!
    if (transientRetryState.nextAt > 0 && !transientRetryState.inProgress) {
      if (Date.now() >= transientRetryState.nextAt) {
        await runTransientErrorRecovery(lastTurn, lastIdx, { kind: transientRetryState.kind, reason: transientRetryState.reason }, false);
      } else {
        renderPill();
      }
      return;
    }

    // Fast O(1) idle skip: avoids cloning and hashing unchanged turns on every tick.
    if (lastTurn === lastProcessedTurnEl && rawText === lastProcessedRaw) return;
    if (PWR && typeof PWR.readDomTokenCount === 'function') {
      const domTok = PWR.readDomTokenCount(document);
      if (domTok && domTok.totalTokens > 0) {
        updateTelemetry({ totalTokens: domTok.totalTokens, contextWindow: domTok.contextWindow });
      }
    }

    const nativeCalls = findNativeCalls(lastTurn);
    const surfaceNow = (PWR && typeof PWR.detectAiStudioSurface === 'function')
      ? PWR.detectAiStudioSurface(location.href)
      : 'chat';
    const liveVoiceTrigger = (surfaceNow === 'live' && PWR && typeof PWR.parseLiveVoiceTrigger === 'function')
      ? PWR.parseLiveVoiceTrigger(rawText)
      : null;
    const hasTagCall = Boolean(rawText && rawText.includes('<rebound_call'));
    if (!hasTagCall && !nativeCalls.length && !liveVoiceTrigger) {
      // Detect transient AI Studio errors ("Model isn't available right now. Please wait a minute and try again.", 429/quota, internal error)
      const autoRetryOn = !(bridgeState.settings && bridgeState.settings.autoRetryErrors === false);
      if (autoRetryOn && PWR && typeof PWR.detectTransientTurnError === 'function') {
        const notices = typeof PWR.readAiStudioNoticesDom === 'function' ? PWR.readAiStudioNoticesDom(document) : [];
        const errHit = PWR.detectTransientTurnError(lastTurn, notices);
        if (errHit && errHit.matched) {
          const turnKey = `${location.href}#${lastIdx}`;
          if (transientRetryState.turnKey !== turnKey) {
            transientRetryState = {
              turnKey,
              attempts: 0,
              maxAttempts: 4,
              nextAt: 0,
              kind: errHit.kind,
              reason: errHit.reason,
              triedModels: [],
              inProgress: false,
            };
          }
          if (transientRetryState.attempts < transientRetryState.maxAttempts) {
            const backoffSec = errHit.kind === 'quota'
              ? Math.max(8, errHit.waitSec)
              : Math.min(90, Math.round(errHit.waitSec * (1 + transientRetryState.attempts * 0.4)));
            transientRetryState.kind = errHit.kind;
            transientRetryState.reason = errHit.reason;
            transientRetryState.nextAt = Date.now() + backoffSec * 1000;
            addLog({
              kind: 'info',
              label: `AI Studio ${errHit.kind} error -> retry in ${backoffSec}s (${transientRetryState.attempts + 1}/${transientRetryState.maxAttempts})`,
              ok: false,
              detail: errHit.reason.slice(0, 80),
            });
            showToast(`AI Studio model unavailable — retrying automatically in ${backoffSec}s...`, true);
            renderUI();
            return;
          }
        }
      }
      // Auto-recover truncated response on MAX_TOKENS (when full_auto + autoMaxOutput enabled)
      const maxTokKey = `${location.href}#${lastIdx}:${P.fnv1aHex(rawText.slice(-200))}`;
      if (
        liveTelemetry.finishReason === 'MAX_TOKENS' &&
        bridgeState.settings &&
        getEffectiveMode() === 'full_auto' &&
        bridgeState.settings.autoMaxOutput !== false &&
        !maxTokensRecoveredTurns.has(maxTokKey) &&
        !(getTurnCap() > 0 && consecutiveAutoTurns >= getTurnCap()) &&
        rawText.trim().length > 200
      ) {
        maxTokensRecoveredTurns.add(maxTokKey);
        liveTelemetry.finishReason = '';
        if (PWR && typeof PWR.setOutputLengthDom === 'function') {
          try {
            const oRes = await PWR.setOutputLengthDom(document, 'max');
            if (oRes && oRes.ok) lastOutputLength = oRes.value;
          } catch { /* best-effort */ }
        }
        addLog({ kind: 'info', label: 'MAX_TOKENS hit -> maximized output & resuming', ok: true });
        if (scanSeq !== execSeq) return;
        await sendOrHold({
          text: 'Your previous output was truncated at MAX_TOKENS. Output length has been set to maximum — continue cleanly from exactly where you stopped without repeating previous text.',
          media: [],
        });
      }
      if (hasLiveAskTag(rawText)) {
        const askSig = `ask:${lastIdx}:${P.fnv1aHex(rawText.slice(-240))}`;
        notifyAgentAsk(askSig, 'ask', extractAskSnippet(rawText));
      }
      lastProcessedTurnEl = lastTurn;
      lastProcessedRaw = rawText;
      return;
    }

    if (liveVoiceTrigger && !hasTagCall && !nativeCalls.length) {
      const vSig = `live:${lastIdx}:${P.fnv1aHex(liveVoiceTrigger.command)}`;
      if (!seenTurnSignatures.has(vSig)) {
        seenTurnSignatures.add(vSig);
        lastProcessedTurnEl = lastTurn;
        lastProcessedRaw = rawText;
        addLog({ kind: 'info', label: `Live trigger: ${liveVoiceTrigger.command.slice(0, 48)}`, ok: true });
        showToast(`Live command detected: "${liveVoiceTrigger.command.slice(0, 60)}"`, false);
        renderUI();
      }
      return;
    }

    const txt = readTurnCallText(lastTurn, nativeCalls);
    if (hasTagCall && (!txt || !txt.includes('<rebound_call'))) {
      lastProcessedTurnEl = lastTurn;
      lastProcessedRaw = rawText;
      return;
    }

    const turnSig = `${lastIdx}:${P.fnv1aHex(txt)}`;
    if (!generationSeen && !seenTurnSignatures.has(turnSig)) {
      // The history of the conversation finished loading after we started: this call is not a new one.
      markTurnsSeen();
      addLog({ kind: 'info', label: 'Tool call already in this conversation: not run again', ok: true });
    }
    if (seenTurnSignatures.has(turnSig)) {
      lastProcessedTurnEl = lastTurn;
      lastProcessedRaw = rawText;
      return;
    }

    // Dedicated stability timer instead of waiting for the slow fallback interval.
    const waitMs = (nativeCalls.length || /<\/rebound_call>\s*$/i.test(txt)) ? 180 : 320;
    const stabKey = `turn_${lastIdx}`;
    const prev = textStability.get(stabKey);
    if (!prev || prev.text !== txt) {
      textStability.set(stabKey, { text: txt, since: now });
      if (stabilityTimer) clearTimeout(stabilityTimer);
      stabilityTimer = setTimeout(() => {
        stabilityTimer = null;
        scanLatestTurn().catch(() => {});
      }, waitMs + 20);
      return;
    }
    const elapsed = now - prev.since;
    if (elapsed < waitMs) {
      if (!stabilityTimer) {
        stabilityTimer = setTimeout(() => {
          stabilityTimer = null;
          scanLatestTurn().catch(() => {});
        }, Math.max(20, waitMs - elapsed + 15));
      }
      return;
    }
    if (stabilityTimer) {
      clearTimeout(stabilityTimer);
      stabilityTimer = null;
    }

    const calls = nativeCalls.length
      ? nativeCalls.map(c => Object.assign({}, c, { isWrite: P.isWriteTool(c.tool), hash: P.fnv1aHex(`${c.project}|${c.tool}|${JSON.stringify(c.arguments)}`) }))
      : P.extractToolCalls(txt);
    if (!calls.length) {
      seenTurnSignatures.add(turnSig);
      lastProcessedTurnEl = lastTurn;
      lastProcessedRaw = rawText;
      return;
    }

    const mode = getEffectiveMode();
    const webToolsActive = hasActiveWebTools();
    const effectiveMode = (webToolsActive && mode !== 'manual') ? 'read_auto' : mode;
    const maxTurns = getTurnCap(); // 0 = unlimited
    const turnLimitHit = maxTurns > 0 && consecutiveAutoTurns >= maxTurns;
    const hasWrite = calls.some(c => c.isWrite);

    if (isUserDictatingInAiStudio()) {
      if (!stabilityTimer) {
        stabilityTimer = setTimeout(() => {
          stabilityTimer = null;
          scanLatestTurn().catch(() => {});
        }, 700);
      }
      return;
    }

    if (scanSeq !== execSeq) return; // stopped, or another conversation was opened, during this scan
    const quoted = calls.some(c => c.needsApproval);

    if (
      turnLimitHit &&
      !quoted &&
      effectiveMode !== 'manual' &&
      !(effectiveMode === 'read_auto' && hasWrite) &&
      !turnLimitWrapUpSent &&
      typeof P.buildTurnLimitWrapUpNotice === 'function'
    ) {
      const wrapNotice = P.buildTurnLimitWrapUpNotice(consecutiveAutoTurns, maxTurns, { mcpName: resolveWrapUpMcpName() });
      if (wrapNotice) {
        executing = true;
        executingStartedAt = Date.now();
        try {
          const sentWrap = await submitPromptToAiStudio(wrapNotice, []);
          if (sentWrap) {
            seenTurnSignatures.add(turnSig);
            lastProcessedTurnEl = lastTurn;
            lastProcessedRaw = rawText;
            sessionWrapUpSent = true;
            turnLimitWrapUpSent = true;
            addLog({
              kind: 'info',
              label: `Turn limit reached (${consecutiveAutoTurns}/${maxTurns}): auto-sent wrap-up instruction for next session`,
              ok: true,
            });
            showToast(`Turn limit reached (${consecutiveAutoTurns}/${maxTurns}) — asked agent to wrap up for next session.`, false);
            renderUI();
            return;
          }
        } finally {
          executing = false;
          executingStartedAt = 0;
        }
        if (scanSeq !== execSeq) return;
      }
    }

    if (effectiveMode === 'manual' || (effectiveMode === 'read_auto' && hasWrite) || turnLimitHit || quoted) {
      pendingManual = {
        calls,
        turnId: `${lastIdx}-${P.fnv1aHex(txt)}`,
        turnSig,
        turnLimitHit,
        maxTurns,
        reason: turnLimitHit
          ? `Turn limit reached (${maxTurns}/${maxTurns}) — session complete, wrap up for next session`
          : quoted ? 'Text follows the tool call: it may be a quoted example'
          : (webToolsActive && mode !== 'read_auto' && mode !== 'manual'
            ? 'Web tool active (Search/URL Context/Maps) — write tool requires approval'
            : (effectiveMode === 'read_auto' ? 'Write tool requires approval' : 'Manual approval mode')),
      };
      lastProcessedTurnEl = lastTurn;
      lastProcessedRaw = rawText;
      drawerOpen = true;
      const toolSummary = calls.map(c => c.tool).slice(0, 4).join(', ');
      notifyAgentAsk(
        `approval:${turnSig}`,
        'approval',
        `${pendingManual.reason}${toolSummary ? ' (' + toolSummary + ')' : ''}`
      );
      renderUI();
      return;
    }

    lastProcessedTurnEl = lastTurn;
    lastProcessedRaw = rawText;
    await executeAndReply(calls, `${lastIdx}-${P.fnv1aHex(txt)}`, turnSig);
  }

  // Reset consecutive auto-turn counter when the user manually types/sends a message,
  // and pause auto-execution when the user voluntarily clicks the Stop button.
  const onDocKeydown = ev => {
    if (!isOwnerActive()) return;
    if (ev.key === 'Escape' && drawerOpen) {
      drawerOpen = false;
      renderUI();
      return;
    }
    // Only a key that sends: not a line break (Shift), an append (Alt), an IME validation or another field.
    if (ev.isTrusted && !executing && ev.key === 'Enter' && !ev.shiftKey && !ev.altKey && !ev.isComposing && ev.keyCode !== 229) {
      const input = findPromptInput();
      if (!input || !(ev.target === input || input.contains(ev.target))) return;
      resumeOnUserSend();
    }
  };
  const onDocClick = ev => {
    if (!isOwnerActive()) return;
    if (!ev.isTrusted) return;
    const target = ev.target;
    if (!target || target === host || (target.closest && host.contains(target))) return;
    const stopBtn = findStopButton();
    if (stopBtn && (target === stopBtn || stopBtn.contains(target))) {
      stopByUser();
      addLog({ kind: 'info', label: 'Paused: you clicked Stop (send a message to resume)', ok: true });
      renderUI();
      return;
    }
    if (!executing) {
      const runBtn = target.closest && target.closest('ms-run-button, button.run-button');
      if (runBtn) resumeOnUserSend();
    }
  };
  const onDocPointerDown = ev => {
    if (!isOwnerActive() || !drawerOpen) return;
    const path = typeof ev.composedPath === 'function' ? ev.composedPath() : [];
    const target = ev.target;
    const inside = path.includes(host)
      || Boolean(target && (target === host || host.contains(target) || (target.closest && target.closest('#rebound-aistudio-host'))));
    if (inside) return;
    drawerOpen = false;
    renderUI();
  };
  document.addEventListener('pointerdown', onDocPointerDown, true);
  document.addEventListener('keydown', onDocKeydown, true);
  document.addEventListener('click', onDocClick, true);

  // ---- Shadow DOM Floating Cockpit UI ----

  const host = document.createElement('div');
  host.id = 'rebound-aistudio-host';
  function mountHost() {
    if (!isOwnerActive()) return;
    document.querySelectorAll('#rebound-aistudio-host').forEach(el => {
      if (el !== host) el.remove();
    });
    if (host.isConnected) return;
    const root = document.documentElement || document.body;
    if (root) root.appendChild(host);
  }
  mountHost();
  const shadow = host.attachShadow({ mode: 'open' });

  const CSS_TEXT = `
    :host { all: initial; font-family: system-ui, -apple-system, Segoe UI, Roboto, sans-serif; color: #e6edf3; }
    :host([data-rebound-passthrough="1"]), :host([data-rebound-passthrough="1"]) * { pointer-events: none !important; }
    * { box-sizing: border-box; }
    .wrap { position: fixed; right: 24px; bottom: 96px; z-index: 2147483000; display: flex; flex-direction: column; align-items: flex-end; gap: 8px; }
    .wrap.dragging .pill { cursor: grabbing; border-color: #60a5fa; box-shadow: 0 12px 32px rgba(37,99,235,0.35), 0 4px 16px rgba(0,0,0,0.55); }
    .seg-modes { display: inline-flex; flex: 1; background: #0b0f17; border: 1px solid #2a3548; border-radius: 8px; padding: 2px; gap: 2px; }
    .seg-mode-btn { flex: 1; background: transparent; color: #94a3b8; border: 0; border-radius: 6px; padding: 5px 7px; font-size: 11.5px; font-weight: 600; cursor: pointer; white-space: nowrap; transition: background .12s, color .12s; }
    .seg-mode-btn:hover { color: #e2e8f0; background: #172033; }
    .seg-mode-btn.active { background: #2563eb; color: #fff; }
    .pill { display: inline-flex; align-items: center; gap: 7px; padding: 6px 11px; border-radius: 999px; background: rgba(17, 23, 36, 0.86); backdrop-filter: blur(14px); -webkit-backdrop-filter: blur(14px); border: 1px solid rgba(96, 165, 250, 0.24); color: #e6edf3; font-size: 12px; font-weight: 600; cursor: pointer; box-shadow: 0 8px 26px rgba(0,0,0,0.42), inset 0 1px 0 rgba(255,255,255,0.06); transition: transform .12s, border-color .15s, box-shadow .15s, padding .15s; user-select: none; }
    .pill:hover { border-color: rgba(96, 165, 250, 0.62); box-shadow: 0 10px 30px rgba(0,0,0,0.52), 0 0 0 1px rgba(96,165,250,0.18); transform: translateY(-1px); }
    .pill.collapsed { padding: 5px 8px; gap: 5px; }
    .pill-grip { display: inline-flex; align-items: center; color: #64748b; font-size: 11px; cursor: grab; padding: 0 2px; line-height: 1; letter-spacing: -1px; }
    .pill-grip:hover { color: #cbd5e1; }
    .pill-collapse-btn { background: transparent; color: #64748b; border: 0; border-radius: 999px; width: 18px; height: 18px; display: inline-flex; align-items: center; justify-content: center; font-size: 13px; line-height: 1; cursor: pointer; padding: 0; }
    .pill-collapse-btn:hover { background: rgba(148,163,184,0.16); color: #e2e8f0; }
    .pill:empty { display: none; }
    .pill-icos { display: inline-flex; align-items: center; }
    .pill-ico { width: 17px; height: 17px; border-radius: 4px; object-fit: contain; flex-shrink: 0; background: rgba(255,255,255,0.06); }
    .pill-ico.custom { width: 22px; height: 22px; border-radius: 6px; padding: 1.5px; background: rgba(255,255,255,0.12); border: 1px solid rgba(96,165,250,0.62); box-shadow: 0 2px 8px rgba(37,99,235,0.34); }
    .pill-ico + .pill-ico { margin-left: -4px; box-shadow: 0 0 0 1.5px #141923; }
    .pill-ico.custom + .pill-ico.custom { margin-left: -3px; box-shadow: 0 0 0 1.5px #141923, 0 2px 8px rgba(37,99,235,0.34); }
    .chip-ico { width: 15px; height: 15px; border-radius: 3px; object-fit: contain; flex-shrink: 0; }
    .chip-ico.custom { width: 19px; height: 19px; border-radius: 5px; padding: 1px; background: rgba(255,255,255,0.1); border: 1px solid rgba(96,165,250,0.52); }
    .proj-ico { width: 20px; height: 20px; border-radius: 5px; object-fit: contain; flex-shrink: 0; background: rgba(255,255,255,0.06); }
    .proj-ico.custom { width: 26px; height: 26px; border-radius: 7px; padding: 2px; background: rgba(255,255,255,0.12); border: 1px solid rgba(96,165,250,0.58); box-shadow: 0 2px 8px rgba(37,99,235,0.28); }
    .dot { width: 9px; height: 9px; border-radius: 50%; background: #64748b; flex-shrink: 0; }
    .dot.ok { background: #22c55e; box-shadow: 0 0 0 3px rgba(34,197,94,0.22); }
    .dot.busy { background: #3b82f6; box-shadow: 0 0 0 3px rgba(59,130,246,0.3); animation: pulse 1s infinite; }
    .dot.warn { background: #f59e0b; box-shadow: 0 0 0 3px rgba(245,158,11,0.25); }
    @keyframes pulse { 0%,100% { opacity: 1; } 50% { opacity: .45; } }
    .stop-mini { background: #ef4444; color: #fff; border: 0; border-radius: 999px; padding: 3px 9px; font-size: 11px; font-weight: 700; cursor: pointer; }
    .drawer { width: 370px; max-width: calc(100vw - 28px); max-height: 78vh; overflow-y: auto; background: #111620; border: 1px solid #273245; border-radius: 14px; box-shadow: 0 18px 44px rgba(0,0,0,0.55); padding: 12px; display: flex; flex-direction: column; gap: 10px; font-size: 12.5px; }
    .drawer[hidden] { display: none; }
    .head { display: flex; align-items: center; justify-content: space-between; gap: 8px; border-bottom: 1px solid #222c3c; padding-bottom: 8px; }
    .title { font-size: 13.5px; font-weight: 700; display: flex; align-items: center; gap: 7px; }
    .badge { font-size: 10.5px; padding: 2px 6px; border-radius: 6px; background: #1e293b; color: #93c5fd; font-weight: 600; }
    .badge.direct { background: #14532d; color: #86efac; }
    .row { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; }
    .btn { background: #1e293b; color: #e2e8f0; border: 1px solid #334155; border-radius: 8px; padding: 6px 10px; font-size: 12px; font-weight: 600; cursor: pointer; }
    .btn:hover { background: #293548; border-color: #475569; }
    .btn.primary { background: #2563eb; border-color: #3b82f6; color: #fff; }
    .btn.primary:hover { background: #1d4ed8; }
    .btn.danger { background: #dc2626; border-color: #ef4444; color: #fff; }
    .btn.sm { padding: 4px 8px; font-size: 11px; }
    .btn.full { width: 100%; text-align: center; padding: 8px 10px; }
    .btn:disabled { opacity: .45; cursor: not-allowed; }
    select, textarea { width: 100%; background: #0b0f17; color: #e2e8f0; border: 1px solid #2a3548; border-radius: 8px; padding: 7px 8px; font-size: 12px; font-family: inherit; }
    textarea { resize: vertical; min-height: 54px; font-family: ui-monospace, SFMono-Regular, Consolas, monospace; font-size: 11px; }
    .card { background: #171e2b; border: 1px solid #243044; border-radius: 10px; padding: 10px; display: flex; flex-direction: column; gap: 7px; }
    .card.pending { border-color: #f59e0b; background: #221c10; }
    .card-head { display: flex; align-items: center; justify-content: space-between; gap: 6px; }
    .status-pill { font-size: 10.5px; font-weight: 600; padding: 2px 7px; border-radius: 999px; background: #1e293b; color: #94a3b8; white-space: nowrap; }
    .status-pill.ok { background: #14532d; color: #86efac; }
    .status-pill.warn { background: #451a03; color: #fcd34d; }
    .chips { display: flex; flex-wrap: wrap; gap: 5px; }
    .chip { display: inline-flex; align-items: center; gap: 5px; padding: 4px 8px; border-radius: 999px; background: #0e131d; border: 1px solid #243044; font-size: 11.5px; color: #e2e8f0; max-width: 100%; }
    .chip.selectable { cursor: pointer; user-select: none; transition: border-color .12s, background .12s; }
    .chip.selectable:hover { border-color: #4f8cff; }
    .chip.selectable.selected { background: #172554; border-color: #3b82f6; color: #eff6ff; }
    .chip.selectable.unselected { opacity: .55; }
    .chip-chk { font-size: 11px; font-weight: 700; color: #60a5fa; }
    .chip-name { font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 170px; }
    .chip-dot { width: 7px; height: 7px; border-radius: 50%; background: #22c55e; flex-shrink: 0; }
    .chip-dot.err { background: #ef4444; }
    .sel-head { display: flex; align-items: center; justify-content: space-between; gap: 6px; font-size: 11px; color: #94a3b8; }
    .sel-links { display: inline-flex; gap: 6px; }
    .link-btn { background: none; border: 0; color: #60a5fa; font-size: 11px; font-weight: 600; cursor: pointer; padding: 0; }
    .link-btn:hover { text-decoration: underline; }
    .plan-box { background: #0e131d; border: 1px solid #243044; border-radius: 8px; padding: 7px 9px; display: flex; flex-direction: column; gap: 4px; font-size: 11.5px; }
    .plan-box.update { border-color: #2563eb; background: #0f1b33; }
    .plan-box.create { border-color: #0891b2; background: #0b222c; }
    .plan-top { display: flex; align-items: center; justify-content: space-between; gap: 6px; }
    .plan-badge { font-size: 10px; font-weight: 700; letter-spacing: .04em; text-transform: uppercase; padding: 2px 6px; border-radius: 5px; background: #1e293b; color: #93c5fd; white-space: nowrap; }
    .plan-badge.update { background: #1d4ed8; color: #dbeafe; }
    .plan-badge.create { background: #0e7490; color: #cffafe; }
    .plan-name { font-weight: 600; color: #f1f5f9; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .plan-desc { font-size: 11px; color: #94a3b8; line-height: 1.35; }
    .verify-line { font-size: 11px; padding: 5px 8px; border-radius: 7px; border: 1px solid #166534; background: #0f291a; color: #86efac; }
    .verify-line.warn { border-color: #b45309; background: #2b1d0b; color: #fcd34d; }
    details.preview-box { background: #0b0f17; border: 1px solid #202a3b; border-radius: 8px; padding: 5px 8px; }
    details.preview-box summary { cursor: pointer; font-size: 11.5px; color: #93c5fd; font-weight: 600; user-select: none; }
    .prompt-pre { margin: 6px 0 0; max-height: 160px; overflow: auto; white-space: pre-wrap; word-break: break-word; font-family: ui-monospace, SFMono-Regular, Consolas, monospace; font-size: 10.5px; color: #cbd5e1; line-height: 1.35; }
    .proj { display: flex; align-items: center; justify-content: space-between; gap: 6px; padding: 5px 7px; border-radius: 7px; background: #0e131d; border: 1px solid #202a3b; }
    .proj-meta { display: flex; flex-direction: column; min-width: 0; flex: 1; }
    .proj-name { font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .proj-sub { font-size: 11px; color: #94a3b8; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .proj-sub.err { color: #f87171; }
    .log { display: flex; flex-direction: column; gap: 4px; max-height: 150px; overflow-y: auto; }
    .log-item { display: flex; justify-content: space-between; gap: 6px; font-size: 11px; padding: 4px 6px; border-radius: 6px; background: #0d121b; color: #cbd5e1; }
    .log-item.err { color: #fca5a5; }
    .meter-wrap { display: flex; flex-direction: column; gap: 4px; }
    .meter-bar { width: 100%; height: 6px; border-radius: 999px; background: #0b0f17; overflow: hidden; border: 1px solid #243044; }
    .meter-fill { height: 100%; background: #22c55e; transition: width .2s; }
    .meter-fill.warn { background: #f59e0b; }
    .meter-fill.critical { background: #ef4444; }
    .prof-grid { display: grid; grid-template-columns: repeat(2, 1fr); gap: 5px; }
    .prof-btn { background: #0e131d; color: #cbd5e1; border: 1px solid #243044; border-radius: 7px; padding: 5px 7px; font-size: 11px; font-weight: 600; cursor: pointer; text-align: left; }
    .prof-btn:hover { border-color: #4f8cff; color: #fff; }
    .prof-btn.active { background: #172554; border-color: #3b82f6; color: #eff6ff; }
    .act-grid { display: grid; grid-template-columns: repeat(2, 1fr); gap: 5px; }
    .confirm-box { background: #142033; border: 1px solid #3b82f6; border-radius: 9px; padding: 8px; display: flex; flex-direction: column; gap: 6px; }
    .confirm-title { font-size: 11.5px; font-weight: 700; color: #bfdbfe; }
    .muted { color: #94a3b8; font-size: 11.5px; }
    .turns-box { display: flex; flex-direction: column; gap: 6px; background: #0d121b; border: 1px solid #243044; border-radius: 8px; padding: 7px 8px; }
    .turns-top { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
    .turns-val-wrap { display: inline-flex; align-items: center; gap: 6px; }
    .turns-input { width: 64px; background: #141c2b; color: #f8fafc; border: 1px solid #3b82f6; border-radius: 6px; padding: 3px 6px; font-size: 12px; font-weight: 700; text-align: center; font-variant-numeric: tabular-nums; }
    .turns-input:focus { outline: none; box-shadow: 0 0 0 2px rgba(59,130,246,0.35); }
    .turns-presets { display: flex; flex-wrap: wrap; gap: 4px; }
    .turns-preset-btn { flex: 1 0 36px; background: #161f30; color: #cbd5e1; border: 1px solid #2a3548; border-radius: 6px; padding: 3px 6px; font-size: 11px; font-weight: 600; cursor: pointer; text-align: center; font-variant-numeric: tabular-nums; }
    .turns-preset-btn:hover { border-color: #4f8cff; color: #fff; }
    .turns-preset-btn.active { background: #2563eb; border-color: #3b82f6; color: #fff; }
    .toast { position: fixed; right: 18px; bottom: 64px; z-index: 2147483001; background: #14532d; color: #dcfce7; border: 1px solid #22c55e; padding: 8px 12px; border-radius: 9px; font-size: 12px; font-weight: 600; box-shadow: 0 8px 20px rgba(0,0,0,0.45); max-width: 340px; }
    .toast.err { background: #7f1d1d; color: #fee2e2; border-color: #ef4444; }
  `;
  let cssAttached = false;
  try {
    if (typeof CSSStyleSheet === 'function' && 'adoptedStyleSheets' in shadow) {
      const sheet = new CSSStyleSheet();
      sheet.replaceSync(CSS_TEXT);
      shadow.adoptedStyleSheets = [sheet];
      cssAttached = true;
    }
  } catch {
    cssAttached = false;
  }
  if (!cssAttached) {
    const styleEl = document.createElement('style');
    styleEl.textContent = CSS_TEXT;
    shadow.appendChild(styleEl);
  }

  const wrap = document.createElement('div');
  wrap.className = 'wrap';
  const drawer = document.createElement('div');
  drawer.className = 'drawer';
  drawer.hidden = true;
  drawer.addEventListener('click', ev => ev.stopPropagation());
  drawer.addEventListener('pointerdown', ev => ev.stopPropagation());
  const pill = document.createElement('div');
  pill.className = 'pill';
  wrap.append(drawer, pill);
  shadow.appendChild(wrap);

  let wrapHovered = false;
  wrap.addEventListener('pointerenter', () => { wrapHovered = true; });
  wrap.addEventListener('pointerleave', () => { wrapHovered = false; });

  let pillCollapsed = (() => {
    try { return localStorage.getItem('rebound_aistudio_pill_collapsed_v1') === '1'; } catch { return false; }
  })();
  let customPillPos = (() => {
    try {
      const raw = localStorage.getItem('rebound_aistudio_pill_pos_v1');
      const p = raw ? JSON.parse(raw) : null;
      if (p && Number.isFinite(p.right) && Number.isFinite(p.bottom)) return p;
    } catch { /* ignore */ }
    return null;
  })();
  let pillDragMoved = false;
  let pillDragStart = null;
  function applyCustomPillPos() {
    if (!customPillPos) return false;
    const vw = Number(window.innerWidth || 1280);
    const vh = Number(window.innerHeight || 720);
    const r = Math.max(8, Math.min(Math.max(8, vw - 72), Math.round(customPillPos.right)));
    const b = Math.max(8, Math.min(Math.max(8, vh - 48), Math.round(customPillPos.bottom)));
    wrap.style.right = `${r}px`;
    wrap.style.bottom = `${b}px`;
    lastAnchorRight = r;
    lastAnchorBottom = b;
    return true;
  }
  pill.addEventListener('pointerdown', ev => {
    if (ev.button !== 0) return;
    const t = ev.target;
    if (t && t.closest && t.closest('button')) return;
    pillDragMoved = false;
    const rect = wrap.getBoundingClientRect();
    const vw = Number(window.innerWidth || 1280);
    const vh = Number(window.innerHeight || 720);
    pillDragStart = {
      x: ev.clientX,
      y: ev.clientY,
      right: Math.max(8, Math.round(vw - rect.right)),
      bottom: Math.max(8, Math.round(vh - rect.bottom)),
    };
    const onMove = mv => {
      if (!pillDragStart) return;
      const dx = mv.clientX - pillDragStart.x;
      const dy = mv.clientY - pillDragStart.y;
      if (!pillDragMoved && Math.hypot(dx, dy) < 6) return;
      pillDragMoved = true;
      wrap.classList.add('dragging');
      customPillPos = {
        right: Math.max(8, Math.min(Math.max(8, vw - 72), pillDragStart.right - dx)),
        bottom: Math.max(8, Math.min(Math.max(8, vh - 48), pillDragStart.bottom - dy)),
      };
      applyCustomPillPos();
    };
    const onUp = () => {
      window.removeEventListener('pointermove', onMove, true);
      window.removeEventListener('pointerup', onUp, true);
      wrap.classList.remove('dragging');
      if (pillDragMoved && customPillPos) {
        try { localStorage.setItem('rebound_aistudio_pill_pos_v1', JSON.stringify(customPillPos)); } catch { /* ignore */ }
      }
      pillDragStart = null;
    };
    window.addEventListener('pointermove', onMove, true);
    window.addEventListener('pointerup', onUp, true);
  });

  let lastAnchorPosKey = '';
  let lastAnchorBottom = 96;
  let lastAnchorRight = 24;
  function positionWrapAboveChatBar(force) {
    if (typeof window === 'undefined' || typeof document === 'undefined') return;
    if (customPillPos) {
      applyCustomPillPos();
      return;
    }
    // Never shift the floating cockpit while the user is interacting with the open drawer or hovering the pill.
    if (!force) {
      if (drawerOpen || wrapHovered) return;
    }
    const vw = Number(window.innerWidth || 0);
    const vh = Number(window.innerHeight || 0);
    if (vw <= 0 || vh <= 0) return;
    let bottomPx = 96;
    let rightPx = 24;
    let maxDrawerH = Math.max(240, Math.round(vh * 0.72));
    try {
      const input = findPromptInput();
      const bar = (input && input.closest && input.closest('ms-prompt-input-wrapper, ms-prompt-box, .prompt-input-wrapper, footer, form'))
        || document.querySelector('ms-prompt-input-wrapper, ms-prompt-box')
        || input;
      if (bar && typeof bar.getBoundingClientRect === 'function') {
        const rect = bar.getBoundingClientRect();
        if (rect && rect.width > 120 && rect.height > 20 && rect.top > 70 && rect.bottom <= vh + 48) {
          bottomPx = Math.max(18, Math.round(vh - rect.top + 8));
          rightPx = Math.max(18, Math.min(Math.round(vw - rect.right), Math.max(18, vw - 260)));
          maxDrawerH = Math.max(220, Math.min(Math.round(vh * 0.76), Math.round(rect.top - 58)));
        }
      }
      // Never overlap the right-hand Run Settings sidebar (e.g. Safety settings -> Edit).
      const sidebars = document.querySelectorAll('ms-right-side-panel, [class*="right-side-panel"], [class*="run-settings"], [class*="right-panel"], aside');
      for (const sb of sidebars) {
        if (!isVisible(sb) || typeof sb.getBoundingClientRect !== 'function') continue;
        const r = sb.getBoundingClientRect();
        if (r && r.width >= 160 && r.height >= 200 && r.right >= vw - 24 && r.left > vw * 0.45 && r.left < vw - 120) {
          const minRight = Math.min(Math.round(vw - r.left + 16), Math.max(18, vw - 260));
          if (minRight > rightPx) rightPx = minRight;
        }
      }
    } catch { /* fallback to default above-bar offset */ }
    // Anti-jitter deadband: ignore sub-6px layout oscillations when already positioned.
    if (!force && lastAnchorPosKey && Math.abs(bottomPx - lastAnchorBottom) < 6 && Math.abs(rightPx - lastAnchorRight) < 6) {
      return;
    }
    const posKey = `${bottomPx}:${rightPx}:${maxDrawerH}`;
    if (posKey === lastAnchorPosKey) return;
    lastAnchorPosKey = posKey;
    lastAnchorBottom = bottomPx;
    lastAnchorRight = rightPx;
    wrap.style.bottom = `${bottomPx}px`;
    wrap.style.right = `${rightPx}px`;
    drawer.style.maxHeight = `${maxDrawerH}px`;
    if (toastEl) {
      toastEl.style.bottom = `${bottomPx + 44}px`;
      toastEl.style.right = `${rightPx}px`;
    }
  }

  let toastEl = null;
  let toastTimer = null;
  function showToast(msg, isErr) {
    if (toastEl) toastEl.remove();
    clearTimeout(toastTimer);
    toastEl = document.createElement('div');
    toastEl.className = `toast${isErr ? ' err' : ''}`;
    toastEl.textContent = msg;
    toastEl.style.bottom = `${lastAnchorBottom + 44}px`;
    toastEl.style.right = `${lastAnchorRight}px`;
    shadow.appendChild(toastEl);
    toastTimer = setTimeout(() => {
      if (toastEl) {
        toastEl.remove();
        toastEl = null;
      }
    }, 3400);
  }

  function isCustomProjectIcon(proj) {
    if (!proj) return false;
    if (proj.hasCustomIcon === true) return true;
    const def = bridgeState && typeof bridgeState.defaultIconDataUrl === 'string' ? bridgeState.defaultIconDataUrl : '';
    return Boolean(typeof proj.iconDataUrl === 'string' && proj.iconDataUrl && def && proj.iconDataUrl !== def);
  }

  function getProjectIconSrc(proj) {
    if (proj && typeof proj.iconDataUrl === 'string' && proj.iconDataUrl) return proj.iconDataUrl;
    if (bridgeState && typeof bridgeState.defaultIconDataUrl === 'string' && bridgeState.defaultIconDataUrl) {
      return bridgeState.defaultIconDataUrl;
    }
    try {
      if (typeof chrome !== 'undefined' && chrome.runtime && typeof chrome.runtime.getURL === 'function') {
        return chrome.runtime.getURL('icon.png');
      }
    } catch { /* ignore */ }
    return '';
  }

  function makeIconImg(src, cls, size, title) {
    if (!src) return null;
    const img = document.createElement('img');
    img.className = cls;
    img.src = src;
    img.alt = '';
    img.width = size;
    img.height = size;
    if (title) img.title = title;
    img.addEventListener('error', () => { img.hidden = true; }, { once: true });
    return img;
  }

  let initialStateLoaded = false;

  function renderPill() {
    const connectedProjects = bridgeState.projects.filter(p => p.enabled && p.connected);
    const selectedProjects = getSelectedPresetProjects();
    const displayProjs = selectedProjects.length ? selectedProjects : connectedProjects;
    const targetConfig = getTargetInstructionConfig();
    const instStatus = getInstructionStatus(targetConfig);
    const shortNames = displayProjs.map(p => p.name).slice(0, 2).join(' + ') + (displayProjs.length > 2 ? ' (+' + (displayProjs.length - 2) + ')' : '');

    // Pill
    const retryWaitSec = transientRetryState.nextAt > Date.now()
      ? Math.max(1, Math.ceil((transientRetryState.nextAt - Date.now()) / 1000))
      : 0;
    const execElapsed = executing && executingStartedAt > 0
      ? ((Date.now() - executingStartedAt) / 1000).toFixed(1) + 's'
      : '';
    const dotCls = executing || transientRetryState.inProgress || !initialStateLoaded
      ? 'busy'
      : pausedByManualStop || retryWaitSec > 0 || pendingManual || pendingSend || instStatus === 'outdated'
        ? 'warn'
        : connectedProjects.length
          ? 'ok'
          : '';
    const statusText = !initialStateLoaded
      ? 'Rebound · Connecting...'
      : executing
      ? `Rebound · Running tools${execElapsed ? ' (' + execElapsed + ')' : '...'}`
      : pausedByManualStop
        ? 'Rebound · Auto PAUSE (Stop)'
      : transientRetryState.inProgress
        ? 'Rebound · Retrying turn...'
        : retryWaitSec > 0
          ? `Rebound · Retry in ${retryWaitSec}s (${transientRetryState.attempts + 1}/${transientRetryState.maxAttempts})`
          : pendingManual
            ? 'Rebound · Approve (' + pendingManual.calls.length + ')'
            : pendingSend
              ? 'Rebound · Message waiting (chat box in use)'
            : !connectedProjects.length
              ? 'Rebound · No active project'
              : instStatus === 'outdated'
                ? 'Rebound · Update instructions'
                : 'Rebound · ' + shortNames;

    pill.classList.toggle('collapsed', Boolean(pillCollapsed && !drawerOpen));
    pill.replaceChildren();
    if (!pillCollapsed || drawerOpen) {
      const grip = document.createElement('span');
      grip.className = 'pill-grip';
      grip.textContent = '\u22ee\u22ee';
      grip.title = 'Drag to reposition (double-click to reset)';
      grip.addEventListener('dblclick', ev => {
        ev.stopPropagation();
        customPillPos = null;
        try { localStorage.removeItem('rebound_aistudio_pill_pos_v1'); } catch { /* ignore */ }
        positionWrapAboveChatBar(true);
      });
      pill.append(grip);
    }
    const dot = document.createElement('span');
    dot.className = 'dot ' + dotCls;
    pill.append(dot);
    const pillProjs = displayProjs.length ? displayProjs.slice(0, pillCollapsed && !drawerOpen ? 1 : 3) : [null];
    const pillIcos = document.createElement('span');
    pillIcos.className = 'pill-icos';
    for (const p of pillProjs) {
      const custom = isCustomProjectIcon(p);
      const img = makeIconImg(getProjectIconSrc(p), custom ? 'pill-ico custom' : 'pill-ico', custom ? 22 : 17, p ? p.name : 'rebound-mcp');
      if (img) pillIcos.append(img);
    }
    if (pillIcos.childElementCount) pill.append(pillIcos);
    if (!pillCollapsed || drawerOpen) {
      const txt = document.createElement('span');
      txt.textContent = statusText;
      pill.append(txt);
    }
    if (executing || pendingSend) {
      const stopBtn = document.createElement('button');
      stopBtn.className = 'stop-mini';
      stopBtn.textContent = 'STOP';
      stopBtn.addEventListener('click', ev => {
        ev.stopPropagation();
        stopByUser();
        showToast('Auto-execution stopped.', true);
        renderUI();
      });
      pill.append(stopBtn);
    }
    if (!pillCollapsed || drawerOpen) {
      const minBtn = document.createElement('button');
      minBtn.type = 'button';
      minBtn.className = 'pill-collapse-btn';
      minBtn.textContent = '\u2212';
      minBtn.title = 'Minimize pill to compact badge';
      minBtn.addEventListener('click', ev => {
        ev.stopPropagation();
        pillCollapsed = true;
        drawerOpen = false;
        try { localStorage.setItem('rebound_aistudio_pill_collapsed_v1', '1'); } catch { /* ignore */ }
        renderUI();
      });
      pill.append(minBtn);
    }
    if (drawerOpen) {
      const retryTitleEl = drawer.querySelector('[data-rebound-retry-title]');
      if (retryTitleEl) {
        retryTitleEl.textContent = transientRetryState.inProgress
          ? 'Retrying AI Studio turn...'
          : `Auto-retrying in ${retryWaitSec}s (attempt ${transientRetryState.attempts + 1}/${transientRetryState.maxAttempts})`;
      }
    }
    positionWrapAboveChatBar();
    return { connectedProjects, targetConfig, instStatus, retryWaitSec };
  }

  function renderUI(forceRebuild) {
    publishAiStudioAutoState();
    const mode = getEffectiveMode();
    const { connectedProjects, targetConfig, instStatus, retryWaitSec } = renderPill();

    drawer.hidden = !drawerOpen;
    if (!drawerOpen) return;

    // Never destroy the open drawer while the user is interacting with a <select>, <input>, or <textarea> inside it.
    if (!forceRebuild) {
      const activeInDrawer = shadow.activeElement;
      if (
        activeInDrawer &&
        drawer.contains(activeInDrawer) &&
        (activeInDrawer.tagName === 'SELECT' || activeInDrawer.tagName === 'INPUT' || activeInDrawer.tagName === 'TEXTAREA')
      ) {
        return;
      }
    }

    const prevDrawerScrollTop = drawer.scrollTop;
    drawer.replaceChildren();

    // Header (pure DOM, zero innerHTML for Google Trusted Types compatibility)
    const head = document.createElement('div');
    head.className = 'head';
    const title = document.createElement('div');
    title.className = 'title';
    const headProj = connectedProjects.length === 1 ? connectedProjects[0] : null;
    const headCustom = isCustomProjectIcon(headProj);
    const headIco = makeIconImg(getProjectIconSrc(headProj), headCustom ? 'pill-ico custom' : 'pill-ico', headCustom ? 22 : 18, '');
    if (headIco) title.append(headIco);
    const tName = document.createElement('span');
    tName.textContent = 'rebound-mcp';
    const tBadge = document.createElement('span');
    const isDirect = bridgeState.transport === 'cdp';
    tBadge.className = 'badge' + (isDirect ? ' direct' : '');
    tBadge.textContent = isDirect ? 'Direct' : 'Extension';
    title.append(tName, tBadge);
    const headBtns = document.createElement('div');
    headBtns.className = 'row';
    const bRefresh = Object.assign(document.createElement('button'), {
      className: 'btn sm',
      textContent: '↻',
      title: 'Refresh active projects from rebound-mcp',
    });
    bRefresh.addEventListener('click', async () => {
      await refreshBridgeState(true);
      showToast('Synced active projects from rebound-mcp.', false);
    });
    const bClose = Object.assign(document.createElement('button'), { className: 'btn sm', textContent: '×' });
    bClose.addEventListener('click', () => { drawerOpen = false; renderUI(); });
    headBtns.append(bRefresh, bClose);
    head.append(title, headBtns);
    drawer.append(head);

    // Transient error auto-retry countdown card ("Model isn't available right now...")
    if (retryWaitSec > 0 || transientRetryState.inProgress) {
      const rCard = document.createElement('div');
      rCard.className = 'card pending';
      const rTitle = document.createElement('strong');
      rTitle.setAttribute('data-rebound-retry-title', '1');
      rTitle.textContent = transientRetryState.inProgress
        ? 'Retrying AI Studio turn...'
        : `Auto-retrying in ${retryWaitSec}s (attempt ${transientRetryState.attempts + 1}/${transientRetryState.maxAttempts})`;
      const rDesc = document.createElement('div');
      rDesc.className = 'muted';
      rDesc.textContent = transientRetryState.reason || 'AI Studio model temporarily unavailable.';
      const rRow = document.createElement('div');
      rRow.className = 'row';
      const bNow = Object.assign(document.createElement('button'), { className: 'btn primary sm', textContent: 'Retry now', disabled: transientRetryState.inProgress });
      bNow.addEventListener('click', () => {
        const turnsNow = findModelTurns();
        if (turnsNow.length) {
          runTransientErrorRecovery(turnsNow[turnsNow.length - 1], turnsNow.length - 1, { kind: transientRetryState.kind, reason: transientRetryState.reason }, true);
        }
      });
      const bCancel = Object.assign(document.createElement('button'), { className: 'btn sm', textContent: 'Cancel' });
      bCancel.addEventListener('click', () => {
        transientRetryState.nextAt = 0;
        transientRetryState.attempts = transientRetryState.maxAttempts;
        renderUI();
      });
      rRow.append(bNow, bCancel);
      rCard.append(rTitle, rDesc, rRow);
      drawer.append(rCard);
    }

    // Pending approval banner (only shown in Read Auto / Manual or after turn limit)
    if (pendingManual) {
      const pCard = document.createElement('div');
      pCard.className = 'card pending';
      const pTitle = document.createElement('strong');
      pTitle.textContent = pendingManual.reason + ' (' + pendingManual.calls.length + ' call' + (pendingManual.calls.length > 1 ? 's' : '') + ')';
      const pList = document.createElement('div');
      pList.className = 'muted';
      pList.textContent = pendingManual.calls.map(c => c.tool + '(' + Object.keys(c.arguments || {}).join(', ') + ')').join(' · ');
      const pRow = document.createElement('div');
      pRow.className = 'row';
      const bRun = Object.assign(document.createElement('button'), { className: 'btn primary sm', textContent: 'Run & reply' });
      bRun.addEventListener('click', () => {
        const pm = pendingManual;
        if (!pm) return;
        consecutiveAutoTurns = 0;
        sessionWrapUpSent = false;
        turnLimitWrapUpSent = false;
        executeAndReply(pm.calls, pm.turnId, pm.turnSig, true);
      });
      const bSkip = Object.assign(document.createElement('button'), { className: 'btn sm', textContent: 'Skip' });
      bSkip.addEventListener('click', () => {
        seenTurnSignatures.add(pendingManual.turnSig);
        pendingManual = null;
        renderUI();
      });
      if (pendingManual.turnLimitHit && typeof P.buildTurnLimitWrapUpNotice === 'function') {
        const bWrap = Object.assign(document.createElement('button'), {
          className: 'btn sm',
          textContent: 'Send wrap-up',
          title: 'Tell the agent the turn limit is reached and ask it to wrap up cleanly for the next session',
        });
        bWrap.addEventListener('click', async () => {
          const pm = pendingManual;
          if (!pm || syncConversation()) return;
          const notice = P.buildTurnLimitWrapUpNotice(pm.maxTurns || consecutiveAutoTurns, pm.maxTurns || consecutiveAutoTurns, { mcpName: resolveWrapUpMcpName() });
          if (!notice || !(await submitPromptToAiStudio(notice, []))) return;
          seenTurnSignatures.add(pm.turnSig);
          if (pendingManual === pm) pendingManual = null;
          sessionWrapUpSent = true;
          turnLimitWrapUpSent = true;
          addLog({ kind: 'info', label: 'Sent session wrap-up instruction', ok: true });
        });
        pRow.append(bRun, bWrap, bSkip);
      } else {
        pRow.append(bRun, bSkip);
      }
      pCard.append(pTitle, pList, pRow);
      drawer.append(pCard);
    }

    // Main card: System Instructions (the core purpose of the AI Studio menu)
    const bundle = getTargetInstructionBundle();
    const selectedProjects = bundle.projects;
    const selectedSet = new Set(selectedProjects.map(p => p.id));
    const domSnap = inspectAiStudioDomState();
    const plan = typeof P.planInstructionAction === 'function'
      ? P.planInstructionAction(domSnap, targetConfig, { forceNew: false })
      : { action: targetConfig.key ? 'match_or_create' : 'none', targetName: targetConfig.profileName || '', currentName: domSnap.currentName, summary: '' };

    const instCard = document.createElement('div');
    instCard.className = 'card';
    const instHead = document.createElement('div');
    instHead.className = 'card-head';
    const instTitle = document.createElement('strong');
    instTitle.textContent = 'System Instructions & Presets';
    const stPill = document.createElement('span');
    if (instStatus === 'synced') {
      stPill.className = 'status-pill ok';
      stPill.textContent = 'Up to date';
    } else if (instStatus === 'outdated') {
      stPill.className = 'status-pill warn';
      stPill.textContent = 'Update needed';
    } else if (selectedProjects.length) {
      stPill.className = 'status-pill';
      stPill.textContent = 'Ready';
    } else {
      stPill.className = 'status-pill';
      stPill.textContent = connectedProjects.length ? 'Select project' : 'No project';
    }
    instHead.append(instTitle, stPill);
    instCard.append(instHead);

    // Explicit per-preset project picker (choose 1, several, or a subset before injecting)
    if (bridgeState.projects.length) {
      const selHead = document.createElement('div');
      selHead.className = 'sel-head';
      const selLbl = document.createElement('span');
      selLbl.textContent = `Projects in preset (${selectedProjects.length}/${connectedProjects.length} active)`;
      const selLinks = document.createElement('span');
      selLinks.className = 'sel-links';
      if (connectedProjects.length > 1) {
        const bAll = Object.assign(document.createElement('button'), { type: 'button', className: 'link-btn', textContent: 'All' });
        bAll.addEventListener('click', () => {
          selectedProjectIds = null;
          userClearedSelection = false;
          savePresetSelection();
          renderUI();
        });
        const bNone = Object.assign(document.createElement('button'), { type: 'button', className: 'link-btn', textContent: 'None' });
        bNone.addEventListener('click', () => {
          selectedProjectIds = new Set();
          userClearedSelection = true;
          savePresetSelection();
          renderUI();
        });
        selLinks.append(bAll, bNone);
      }
      selHead.append(selLbl, selLinks);
      instCard.append(selHead);

      const chips = document.createElement('div');
      chips.className = 'chips';
      for (const p of bridgeState.projects) {
        const isConn = Boolean(p.enabled !== false && p.connected);
        const isSel = isConn && selectedSet.has(p.id);
        const chip = document.createElement('button');
        chip.type = 'button';
        chip.className = 'chip' + (isConn ? (' selectable ' + (isSel ? 'selected' : 'unselected')) : '');
        chip.disabled = !isConn;
        chip.title = (p.folder || p.name) + (isConn ? ' — click to include/exclude from this preset' : ' (offline)');
        if (isConn) {
          const chk = document.createElement('span');
          chk.className = 'chip-chk';
          chk.textContent = isSel ? '☑' : '☐';
          chip.append(chk);
          chip.addEventListener('click', () => {
            const next = new Set(selectedSet);
            if (next.has(p.id)) {
              next.delete(p.id);
            } else {
              next.add(p.id);
            }
            if (next.size === connectedProjects.length) {
              selectedProjectIds = null;
              userClearedSelection = false;
            } else {
              selectedProjectIds = next;
              userClearedSelection = next.size === 0;
            }
            savePresetSelection();
            renderUI();
          });
        } else {
          const cDot = document.createElement('span');
          cDot.className = 'chip-dot err';
          chip.append(cDot);
        }
        const chipCustom = isCustomProjectIcon(p);
        const chipImg = makeIconImg(getProjectIconSrc(p), chipCustom ? 'chip-ico custom' : 'chip-ico', chipCustom ? 19 : 15, p.name);
        if (chipImg) chip.append(chipImg);
        const cName = document.createElement('span');
        cName.className = 'chip-name';
        cName.textContent = p.name;
        const cMeta = document.createElement('span');
        cMeta.className = 'muted';
        cMeta.textContent = isConn ? String(p.toolCount || 0) : 'offline';
        chip.append(cName, cMeta);
        chips.append(chip);
      }
      instCard.append(chips);
    } else {
      const empty = document.createElement('div');
      empty.className = 'muted';
      empty.textContent = isDirect
        ? 'Active projects are managed in rebound-mcp. Start a folder there, then click Refresh.'
        : 'Paste your Rebound bundle below to connect local project(s).';
      instCard.append(empty);
    }

    // Clear Create vs Update action plan preview
    if (selectedProjects.length && targetConfig.profileName) {
      const planBox = document.createElement('div');
      const kindCls = plan.action === 'update' ? ' update' : plan.action === 'create' ? ' create' : '';
      planBox.className = 'plan-box' + kindCls;
      const planTop = document.createElement('div');
      planTop.className = 'plan-top';
      const pName = document.createElement('span');
      pName.className = 'plan-name';
      pName.textContent = targetConfig.profileName;
      pName.title = targetConfig.profileName;
      const pBadge = document.createElement('span');
      pBadge.className = 'plan-badge' + kindCls;
      pBadge.textContent = plan.action === 'update'
        ? 'UPDATE EXISTING'
        : plan.action === 'create'
          ? 'CREATE NEW'
          : plan.action === 'inject'
            ? 'INJECT'
            : 'MATCH / CREATE';
      planTop.append(pName, pBadge);
      const pDesc = document.createElement('div');
      pDesc.className = 'plan-desc';
      const curNote = domSnap.panelOpen && domSnap.currentName
        ? `Active in AI Studio: "${domSnap.currentName}". `
        : '';
      pDesc.textContent = curNote + plan.summary;
      planBox.append(planTop, pDesc);
      instCard.append(planBox);
    } else if (connectedProjects.length && !selectedProjects.length) {
      const noSel = document.createElement('div');
      noSel.className = 'plan-box';
      noSel.textContent = 'Click one or more projects above to build a preset.';
      instCard.append(noSel);
    }

    // Last verified DOM injection feedback
    if (lastInjection.url === location.href && lastInjection.configKey === targetConfig.key && lastInjection.action) {
      const vLine = document.createElement('div');
      vLine.className = 'verify-line' + (lastInjection.verified ? '' : ' warn');
      const vVerb = lastInjection.action === 'created'
        ? 'Created'
        : lastInjection.action === 'updated'
          ? 'Updated'
          : lastInjection.action === 'synced'
            ? 'Synced'
            : 'Injected';
      vLine.textContent = lastInjection.verified
        ? `✓ Verified in AI Studio: ${vVerb} "${lastInjection.profileName || targetConfig.profileName}" (${lastInjection.projectCount} proj, ${lastInjection.toolCount} tools).`
        : `⚠ ${vVerb} "${lastInjection.profileName || targetConfig.profileName}" — ${lastInjection.verifyNote || 'check AI Studio Save button.'}`;
      instCard.append(vLine);
    }

    const primaryLabel = !selectedProjects.length
      ? 'Select project(s) above'
      : plan.action === 'update'
        ? 'Update existing preset'
        : plan.action === 'create'
          ? 'Create new preset'
          : 'Inject / Update preset';

    const bInject = Object.assign(document.createElement('button'), {
      className: 'btn primary full',
      textContent: primaryLabel,
      disabled: !selectedProjects.length,
      title: plan.summary || 'Finds existing AI Studio instructions matching this exact preset and updates them, or creates a new preset.',
    });
    bInject.addEventListener('click', () => injectSystemInstructions({ silent: false, forceNew: false }));
    instCard.append(bInject);

    const subActRow = document.createElement('div');
    subActRow.className = 'row';
    const bNewInst = Object.assign(document.createElement('button'), {
      className: 'btn sm',
      textContent: '+ Create as new preset',
      disabled: !selectedProjects.length,
      title: 'Always create a brand-new System Instructions preset in AI Studio for the selected projects (keeps existing ones untouched)',
    });
    bNewInst.style.flex = '1';
    bNewInst.addEventListener('click', () => injectSystemInstructions({ silent: false, forceNew: true }));

    const bCopyPrompt = Object.assign(document.createElement('button'), {
      className: 'btn sm',
      textContent: 'Copy',
      disabled: !bundle.prompt,
      title: 'Copy generated System Instructions for selected projects to clipboard',
    });
    bCopyPrompt.addEventListener('click', async () => {
      await navigator.clipboard.writeText(bundle.prompt);
      showToast(`Copied preset "${targetConfig.profileName}" (${selectedProjects.length} proj).`, false);
    });
    subActRow.append(bNewInst, bCopyPrompt);
    instCard.append(subActRow);

    const autoRow = document.createElement('label');
    autoRow.className = 'row muted';
    autoRow.style.cursor = 'pointer';
    const autoCb = Object.assign(document.createElement('input'), {
      type: 'checkbox',
      checked: Boolean(bridgeState.settings && bridgeState.settings.autoInject),
    });
    autoCb.addEventListener('change', async () => {
      const r = await sendBg({ type: 'SET_SETTINGS', patch: { autoInject: autoCb.checked } });
      if (r && r.state) bridgeState = r.state;
      if (autoCb.checked) {
        lastInjection = { url: '', configKey: '', profileName: '', projects: [], action: '', verified: false, verifyNote: '', projectCount: 0, toolCount: 0 };
        injectAttemptsForUrl = 0;
        ensurePersistentInjection().catch(() => {});
      }
      renderUI();
    });
    const autoTxt = document.createElement('span');
    autoTxt.textContent = 'Auto-inject on new chats (off by default)';
    autoRow.append(autoCb, autoTxt);
    instCard.append(autoRow);

    if (bundle.prompt) {
      const prevBox = document.createElement('details');
      prevBox.className = 'preview-box';
      prevBox.open = openDetailsKeys.has('preview');
      prevBox.addEventListener('toggle', () => {
        if (prevBox.open) openDetailsKeys.add('preview');
        else openDetailsKeys.delete('preview');
      });
      const prevSum = document.createElement('summary');
      prevSum.textContent = `Preview instructions (${selectedProjects.length} proj · ${bundle.toolCount} tools · ${bundle.prompt.length} chars)`;
      const prevPre = document.createElement('pre');
      prevPre.className = 'prompt-pre';
      prevPre.textContent = bundle.prompt;
      prevBox.append(prevSum, prevPre);
      instCard.append(prevBox);
    }
    drawer.append(instCard);

    // Compact tool execution & presets card (zero hardcoded caps)
    const ctrlCard = document.createElement('div');
    ctrlCard.className = 'card';
    const modeRow = document.createElement('div');
    modeRow.className = 'row';
    const modeSeg = document.createElement('div');
    modeSeg.className = 'seg-modes';
    modeSeg.setAttribute('role', 'radiogroup');
    modeSeg.setAttribute('aria-label', 'Execution mode');
    for (const [val, label, tip] of [
      ['full_auto', 'Full Auto', 'Runs tool calls and replies automatically'],
      ['read_auto', 'Read Auto', 'Runs read-only tools automatically, asks before writes'],
      ['manual', 'Manual', 'Asks before every tool call'],
    ]) {
      const mb = document.createElement('button');
      mb.type = 'button';
      mb.className = 'seg-mode-btn' + (val === mode ? ' active' : '');
      mb.textContent = label;
      mb.title = tip;
      mb.setAttribute('aria-pressed', String(val === mode));
      mb.addEventListener('click', async ev => {
        ev.stopPropagation();
        const wasFullAuto = getEffectiveMode() === 'full_auto';
        tabAutoModeOverride = null;
        const r = await sendBg({ type: 'SET_SETTINGS', patch: { mode: val } });
        if (r && r.state) { bridgeState = r.state; syncRuntimeFromBridgeSettings(); }
        renderUI(true);
        if (val === 'full_auto' && !wasFullAuto) {
          sessionWrapUpSent = false;
          maybeSendImmediateQuotaWrapUpOnAutoEnable().catch(() => {});
        }
      });
      modeSeg.append(mb);
    }
    const bUndo = Object.assign(document.createElement('button'), {
      type: 'button',
      className: 'btn sm',
      textContent: 'Undo',
      title: 'Undo last file edit in rebound-mcp',
      disabled: !connectedProjects.length,
    });
    bUndo.addEventListener('click', async () => {
      const targetProj = resolveDefaultProjectName();
      const r = await sendBg({ type: 'UNDO_LAST', project: targetProj || undefined });
      if (r && r.ok) {
        showToast('Undid last change in ' + (r.project || 'project') + '.', false);
        addLog({ kind: 'info', label: 'undo_change (' + (r.project || '') + ')', ok: true });
      } else {
        showToast((r && r.error) || 'Nothing to undo.', true);
      }
    });
    modeRow.append(modeSeg, bUndo);
    ctrlCard.append(modeRow);

    // Editable Max Consecutive Turns + clickable quick presets row underneath (0 = ∞, 0..5000)
    const curTurnCap = getTurnCap();
    const curDelayMs = Number(bridgeState.settings && bridgeState.settings.turnDelayMs != null ? bridgeState.settings.turnDelayMs : 120);
    const curBudget = Number(bridgeState.settings && bridgeState.settings.resultBudgetChars) || 220000;
    const turnsBox = document.createElement('div');
    turnsBox.className = 'turns-box';
    const turnsTop = document.createElement('div');
    turnsTop.className = 'turns-top';
    const turnsLbl = document.createElement('span');
    turnsLbl.className = 'muted';
    turnsLbl.textContent = 'Max consecutive turns';
    const turnsValWrap = document.createElement('div');
    turnsValWrap.className = 'turns-val-wrap';
    const turnInput = document.createElement('input');
    turnInput.type = 'text';
    turnInput.inputMode = 'numeric';
    turnInput.className = 'turns-input';
    turnInput.dataset.role = 'max-turns-input';
    turnInput.value = curTurnCap === 0 ? '∞' : String(curTurnCap);
    turnInput.title = 'Click to type a number (0 = ∞, max 5000) and press Enter';
    turnInput.setAttribute('aria-label', 'Max consecutive turns (0 = unlimited, 1 to 5000)');

    const applyTurnCap = async (nextVal) => {
      const clamped = Math.max(0, Math.min(5000, Math.round(Number(nextVal) || 0)));
      const r = await sendBg({ type: 'SET_SETTINGS', patch: { maxConsecutiveTurns: clamped } });
      if (r && r.state) { bridgeState = r.state; syncRuntimeFromBridgeSettings(); }
      if (clamped === 0 || consecutiveAutoTurns < clamped) {
        turnLimitWrapUpSent = false;
        const wrapThr = Math.max(50, Math.min(99, Number(bridgeState.settings && bridgeState.settings.autoWrapUpPct) || 90));
        if (clamped === 0 || Math.round(((consecutiveAutoTurns + 1) / clamped) * 100) < wrapThr) {
          sessionWrapUpSent = false;
        }
      }
      showToast(clamped === 0 ? 'Turn cap set to Unlimited (∞).' : `Turn cap set to ${clamped} turns.`, false);
      renderUI();
    };
    const parseTurnInput = (raw) => {
      const s = String(raw == null ? '' : raw).trim().toLowerCase();
      if (!s) return null;
      if (s === '∞' || s === 'inf' || s === 'infinity' || s === 'unlimited' || s === 'illimite' || s === 'illimit\\u00e9') return 0;
      if (!/^\d+$/.test(s)) return null;
      const n = Number(s);
      return Number.isFinite(n) ? Math.max(0, Math.min(5000, Math.round(n))) : null;
    };
    const commitTurnInput = () => {
      const parsed = parseTurnInput(turnInput.value);
      if (parsed === null) {
        turnInput.value = curTurnCap === 0 ? '∞' : String(curTurnCap);
        return;
      }
      if (parsed !== curTurnCap) applyTurnCap(parsed);
      else turnInput.value = parsed === 0 ? '∞' : String(parsed);
    };
    turnInput.addEventListener('focus', () => {
      if (turnInput.value === '∞') turnInput.value = '0';
      turnInput.select();
    });
    turnInput.addEventListener('keydown', (ev) => {
      if (ev.key === 'Enter') {
        ev.preventDefault();
        commitTurnInput();
        turnInput.blur();
      } else if (ev.key === 'Escape') {
        ev.preventDefault();
        turnInput.value = curTurnCap === 0 ? '∞' : String(curTurnCap);
        turnInput.blur();
      }
    });
    turnInput.addEventListener('blur', () => {
      commitTurnInput();
    });

    const turnCounter = document.createElement('span');
    turnCounter.className = 'muted';
    turnCounter.textContent = curTurnCap === 0 ? `${consecutiveAutoTurns}/∞` : `${consecutiveAutoTurns}/${curTurnCap}`;
    turnCounter.title = 'Consecutive auto turns used in this run';
    turnsValWrap.append(turnInput, turnCounter);
    turnsTop.append(turnsLbl, turnsValWrap);

    const turnsPresetsRow = document.createElement('div');
    turnsPresetsRow.className = 'turns-presets';
    const quickTurnPresets = [
      { value: 8, label: '8' },
      { value: 15, label: '15' },
      { value: 25, label: '25' },
      { value: 50, label: '50' },
      { value: 100, label: '100' },
      { value: 0, label: '∞' },
    ];
    for (const pr of quickTurnPresets) {
      const pb = document.createElement('button');
      pb.type = 'button';
      pb.className = 'turns-preset-btn' + (pr.value === curTurnCap ? ' active' : '');
      pb.dataset.turnsPreset = String(pr.value);
      pb.textContent = pr.label;
      pb.title = pr.value === 0 ? 'Unlimited (∞)' : `Set max turns to ${pr.value}`;
      pb.addEventListener('click', () => applyTurnCap(pr.value));
      turnsPresetsRow.append(pb);
    }
    turnsBox.append(turnsTop, turnsPresetsRow);
    ctrlCard.append(turnsBox);

    const tuneDet = document.createElement('details');
    tuneDet.className = 'preview-box';
    tuneDet.open = openDetailsKeys.has('presets');
    tuneDet.addEventListener('toggle', () => {
      if (tuneDet.open) openDetailsKeys.add('presets');
      else openDetailsKeys.delete('presets');
    });
    const tuneSum = document.createElement('summary');
    tuneSum.textContent = `Loop & Human Control Presets (${curDelayMs}ms · ${Math.round(curBudget / 1000)}k)`;
    const tuneBody = document.createElement('div');
    tuneBody.style.display = 'flex';
    tuneBody.style.flexDirection = 'column';
    tuneBody.style.gap = '6px';
    tuneBody.style.marginTop = '6px';

    const delaySel = document.createElement('select');
    const delayPresets = Array.isArray(P.TURN_DELAY_PRESETS) ? P.TURN_DELAY_PRESETS : [{ value: 120, label: '120 ms' }];
    for (const pr of delayPresets) {
      delaySel.add(new Option(`Reply delay: ${pr.label}`, String(pr.value), pr.value === curDelayMs, pr.value === curDelayMs));
    }
    if (!delayPresets.some(pr => pr.value === curDelayMs)) {
      delaySel.add(new Option(`Reply delay: ${curDelayMs} ms`, String(curDelayMs), true, true));
    }
    delaySel.addEventListener('change', async () => {
      const r = await sendBg({ type: 'SET_SETTINGS', patch: { turnDelayMs: Number(delaySel.value) } });
      if (r && r.state) { bridgeState = r.state; syncRuntimeFromBridgeSettings(); }
      renderUI();
    });

    const budSel = document.createElement('select');
    const budPresets = Array.isArray(P.RESULT_BUDGET_PRESETS) ? P.RESULT_BUDGET_PRESETS : [{ value: 220000, label: '220k chars' }];
    for (const pr of budPresets) {
      budSel.add(new Option(`Result budget: ${pr.label}`, String(pr.value), pr.value === curBudget, pr.value === curBudget));
    }
    if (!budPresets.some(pr => pr.value === curBudget)) {
      budSel.add(new Option(`Result budget: ${Math.round(curBudget / 1000)}k chars`, String(curBudget), true, true));
    }
    budSel.addEventListener('change', async () => {
      const r = await sendBg({ type: 'SET_SETTINGS', patch: { resultBudgetChars: Number(budSel.value) } });
      if (r && r.state) { bridgeState = r.state; syncRuntimeFromBridgeSettings(); }
      renderUI();
    });

    const curWarn = Number(bridgeState.settings && bridgeState.settings.contextWarnPct) || 60;
    const curCrit = Number(bridgeState.settings && bridgeState.settings.contextCriticalPct) || 80;
    const ctxSel = document.createElement('select');
    const ctxPresets = Array.isArray(P.CONTEXT_THRESHOLD_PRESETS) ? P.CONTEXT_THRESHOLD_PRESETS : [{ id: 'balanced', label: 'Balanced (60% / 80%)', warn: 60, critical: 80 }];
    let matchedCtx = false;
    for (const pr of ctxPresets) {
      const isCur = pr.warn === curWarn && pr.critical === curCrit;
      if (isCur) matchedCtx = true;
      ctxSel.add(new Option(`Context alerts: ${pr.label}`, `${pr.warn}:${pr.critical}`, isCur, isCur));
    }
    if (!matchedCtx) {
      ctxSel.add(new Option(`Context alerts: ${curWarn}% / ${curCrit}%`, `${curWarn}:${curCrit}`, true, true));
    }
    ctxSel.addEventListener('change', async () => {
      const [w, c] = ctxSel.value.split(':').map(Number);
      const r = await sendBg({ type: 'SET_SETTINGS', patch: { contextWarnPct: w, contextCriticalPct: c } });
      if (r && r.state) { bridgeState = r.state; syncRuntimeFromBridgeSettings(); }
      renderUI();
    });

    const mkToggle = (label, checked, onChange) => {
      const l = document.createElement('label');
      l.className = 'row muted';
      l.style.cursor = 'pointer';
      const cb = Object.assign(document.createElement('input'), { type: 'checkbox', checked: Boolean(checked) });
      cb.addEventListener('change', () => onChange(cb.checked));
      l.append(cb, document.createTextNode(label));
      return l;
    };

    const vcToggle = mkToggle(
      'Independent virtual cursor overlay (no physical mouse)',
      bridgeState.settings && bridgeState.settings.virtualCursor !== false,
      async val => {
        const r = await sendBg({ type: 'SET_SETTINGS', patch: { virtualCursor: val } });
        if (r && r.state) { bridgeState = r.state; syncRuntimeFromBridgeSettings(); }
        renderUI();
      }
    );
    const seedToggle = mkToggle(
      'Auto-start Handoff & Swarm prompts in new tabs',
      bridgeState.settings && bridgeState.settings.autoSubmitSeed !== false,
      async val => {
        const r = await sendBg({ type: 'SET_SETTINGS', patch: { autoSubmitSeed: val } });
        if (r && r.state) { bridgeState = r.state; syncRuntimeFromBridgeSettings(); }
        renderUI();
      }
    );

    const wrapToggle = mkToggle(
      'Auto wrap-up at >=90% quota (AI Studio context/turns · Gemini 5h/7d · Claude 90%)',
      !(bridgeState.settings && bridgeState.settings.autoWrapUpEnabled === false),
      async val => {
        const r = await sendBg({ type: 'SET_SETTINGS', patch: { autoWrapUpEnabled: val } });
        if (r && r.state) { bridgeState = r.state; syncRuntimeFromBridgeSettings(); }
        renderUI();
      }
    );

    const maxOutToggle = mkToggle(
      'Auto Max Output (65k) & resume on MAX_TOKENS',
      !(bridgeState.settings && bridgeState.settings.autoMaxOutput === false),
      async val => {
        const r = await sendBg({ type: 'SET_SETTINGS', patch: { autoMaxOutput: val } });
        if (r && r.state) { bridgeState = r.state; syncRuntimeFromBridgeSettings(); }
        renderUI();
      }
    );

    const retryToggle = mkToggle(
      'Auto-retry transient errors ("Model unavailable" / 429) + safe fallback',
      !(bridgeState.settings && bridgeState.settings.autoRetryErrors === false),
      async val => {
        const r = await sendBg({ type: 'SET_SETTINGS', patch: { autoRetryErrors: val } });
        if (r && r.state) { bridgeState = r.state; syncRuntimeFromBridgeSettings(); }
        renderUI();
      }
    );

    const dynThinkToggle = mkToggle(
      'Dynamic Thinking mid-session (OFF recommended: preserves Gemini 4 95% cache)',
      Boolean(dynamicThinkingEnabled),
      async val => {
        dynamicThinkingEnabled = val;
        try { sessionStorage.setItem(DYN_THINKING_TAB_KEY, val ? '1' : '0'); } catch { /* ignore */ }
        const r = await sendBg({ type: 'SET_SETTINGS', patch: { dynamicThinking: val } });
        if (r && r.state) { bridgeState = r.state; syncRuntimeFromBridgeSettings(); }
        renderUI();
      }
    );

    tuneBody.append(delaySel, budSel, ctxSel, maxOutToggle, retryToggle, wrapToggle, dynThinkToggle, vcToggle, seedToggle);
    tuneDet.append(tuneSum, tuneBody);
    ctrlCard.append(tuneDet);
    drawer.append(ctrlCard);

    // AI Studio Power Suite Card: Telemetry, Agent Profiles, Native FC, Context Pack, Multimodal, Swarm & Surfaces
    if (PWR) {
      const surface = typeof PWR.detectAiStudioSurface === 'function' ? PWR.detectAiStudioSurface(location.href) : 'chat';
      const health = typeof PWR.evaluateContextHealth === 'function'
        ? PWR.evaluateContextHealth(liveTelemetry.totalTokens, liveTelemetry.contextWindow, {
            warnPct: Number(bridgeState.settings && bridgeState.settings.contextWarnPct) || 60,
            criticalPct: Number(bridgeState.settings && bridgeState.settings.contextCriticalPct) || 80,
          })
        : { used: 0, limit: 1048576, pct: 0, level: 'ok', recommendation: '' };

      const pwrCard = document.createElement('div');
      pwrCard.className = 'card';
      const pwrHead = document.createElement('div');
      pwrHead.className = 'card-head';
      const pwrTitle = document.createElement('strong');
      pwrTitle.textContent = 'AI Studio Power Suite';
      const surfPill = document.createElement('span');
      surfPill.className = 'status-pill' + (health.level === 'critical' ? ' warn' : '');
      surfPill.textContent = surface.toUpperCase() + (liveTelemetry.finishReason ? ' · ' + liveTelemetry.finishReason : '');
      pwrHead.append(pwrTitle, surfPill);
      pwrCard.append(pwrHead);

      // Context & Token Telemetry Gauge
      const mWrap = document.createElement('div');
      mWrap.className = 'meter-wrap';
      const mInfo = document.createElement('div');
      mInfo.className = 'sel-head';
      const mLeft = document.createElement('span');
      mLeft.textContent = health.used > 0
        ? `Context: ${health.used.toLocaleString('en-US')} / ${Math.round(health.limit / 1000)}k (${health.pct}%)`
        : 'Context telemetry: waiting for turn';
      const mRight = document.createElement('span');
      mRight.textContent = liveTelemetry.model ? liveTelemetry.model.replace(/^models\//, '') : '';
      mInfo.append(mLeft, mRight);
      const mBar = document.createElement('div');
      mBar.className = 'meter-bar';
      const mFill = document.createElement('div');
      mFill.className = 'meter-fill' + (health.level === 'critical' ? ' critical' : health.level === 'warn' ? ' warn' : '');
      mFill.style.width = `${Math.max(health.used > 0 ? 2 : 0, Math.min(100, health.pct))}%`;
      mBar.append(mFill);
      mWrap.append(mInfo, mBar);
      if (health.recommendation) {
        const mRec = document.createElement('div');
        mRec.className = 'plan-desc';
        mRec.textContent = health.recommendation;
        mWrap.append(mRec);
      }
      pwrCard.append(mWrap);

      // Agent Profiles (built-in + user-saved custom presets) + Dynamic Thinking toggle
      const customProfiles = (bridgeState.settings && bridgeState.settings.customProfiles) || [];
      const profGrid = document.createElement('div');
      profGrid.className = 'prof-grid';
      for (const prof of PWR.listAgentProfiles(customProfiles)) {
        const b = document.createElement('button');
        b.type = 'button';
        b.className = 'prof-btn' + (activeProfileId === prof.id ? ' active' : '');
        b.textContent = prof.custom ? `★ ${prof.short}` : prof.short;
        b.title = prof.description + (prof.custom ? ' (right-click to delete custom preset)' : '');
        b.addEventListener('click', () => applyAgentProfile(prof.id));
        if (prof.custom) {
          b.addEventListener('contextmenu', async ev => {
            ev.preventDefault();
            const remaining = customProfiles.filter(cp => cp && cp.id !== prof.id);
            const r = await sendBg({ type: 'SET_SETTINGS', patch: { customProfiles: remaining } });
            if (r && r.state) { bridgeState = r.state; syncRuntimeFromBridgeSettings(); }
            showToast(`Removed custom preset "${prof.short}".`, false);
            renderUI();
          });
        }
        profGrid.append(b);
      }
      const bSaveProf = document.createElement('button');
      bSaveProf.type = 'button';
      bSaveProf.className = 'prof-btn';
      bSaveProf.textContent = '+ Save preset';
      bSaveProf.title = 'Save current AI Studio Run Settings as a reusable custom preset';
      bSaveProf.addEventListener('click', () => saveCurrentAsCustomProfile());
      profGrid.append(bSaveProf);
      pwrCard.append(profGrid);

      const apRow = document.createElement('label');
      apRow.className = 'row muted';
      apRow.style.cursor = 'pointer';
      const apCb = Object.assign(document.createElement('input'), { type: 'checkbox', checked: autoPilotEnabled });
      apCb.addEventListener('change', async () => {
        autoPilotEnabled = apCb.checked;
        try { sessionStorage.setItem(AUTOPILOT_TAB_KEY, autoPilotEnabled ? '1' : '0'); } catch { /* ignore */ }
        await sendBg({ type: 'SET_SETTINGS', patch: { autoPilot: autoPilotEnabled } });
        showToast(autoPilotEnabled
          ? 'Agent Auto-Pilot ON (self-config + human UI tools + Max Output).'
          : 'Agent Auto-Pilot OFF (manual Run Settings control).', false);
        renderUI();
      });
      const apTxt = document.createElement('span');
      apTxt.textContent = `Agent Auto-Pilot (${currentThinkingLevel}, self-config tools + Max Output)`;
      apRow.append(apCb, apTxt);
      pwrCard.append(apRow);

      // Core Power Actions: Max Output, Native FC, Repo Context Pack, Studio Media, Branch Handoff, Build Sync
      const actGrid = document.createElement('div');
      actGrid.className = 'act-grid';
      const mkAct = (label, title, disabled, fn) => {
        const b = Object.assign(document.createElement('button'), { type: 'button', className: 'btn sm', textContent: label, title, disabled });
        b.addEventListener('click', fn);
        return b;
      };
      // This tab, seen and used in the Browser tab of rebound-mcp once switched on here.
      const bShow = Object.assign(document.createElement('button'), { type: 'button', className: 'btn sm', title: 'See and use this tab in the Browser tab of rebound-mcp' });
      const askShow = async on => {
        const r = await sendBg({ type: 'SHOW_IN_REBOUND', on }).catch(err => ({ ok: false, error: String(err) }));
        if (r && r.ok) shownInRebound = Boolean(r.shown);
        else if (on !== undefined) showToast((r && r.error) || 'rebound-mcp is not running.', true);
        paintShow();
      };
      const paintShow = () => {
        bShow.textContent = shownInRebound ? 'Shown in Rebound ✓' : 'Show in Rebound';
        bShow.setAttribute('aria-pressed', String(Boolean(shownInRebound)));
      };
      bShow.addEventListener('click', () => askShow(!shownInRebound));
      paintShow();
      // It can also be stopped from rebound-mcp: asked again while the panel is open.
      if (Date.now() - shownAskedAt > 3000) { shownAskedAt = Date.now(); askShow(); }
      actGrid.append(
        bShow,
        mkAct(
          lastOutputLength ? `Max Output (${Math.round(lastOutputLength / 1024)}k)` : 'Max Output',
          'Auto-open Advanced settings and set AI Studio Output length to the active model maximum (e.g. 65536)',
          false,
          () => maximizeOutputLength()
        ),
        mkAct('Sync Native FC', 'Push Gemini Function Calling JSON declarations into AI Studio', !selectedProjects.length, () => syncNativeFunctionDeclarations()),
        mkAct('Context Pack', isDirect ? 'Generate secret-free repo digest (.md) & attach to composer' : 'Requires Direct CDP mode', !isDirect || !selectedProjects.length, () => attachRepoContextPack()),
        mkAct('Studio Media', isDirect ? 'Attach latest Rebound Studio H.264 video or capture' : 'Requires Direct CDP mode', !isDirect, () => attachLatestStudioMedia()),
        mkAct('Save Media', isDirect ? 'Extract generated images/SVG/audio/video from latest AI Studio turn into project' : 'Requires Direct CDP mode', !isDirect || !selectedProjects.length, () => extractAndSaveLatestMedia({})),
        mkAct('Branch Tab', 'Open a fresh AI Studio tab pre-seeded with a clean handoff summary', !isDirect, () => branchToCleanHandoffTab()),
        mkAct(
          'Setup Harness',
          'Run built-in /rebound-harness skill to audit or configure hooks, AGENTS.md & skills (asks confirmation before sending)',
          !selectedProjects.length,
          () => {
            const projLabel = selectedProjects.length === 1 ? selectedProjects[0].name : '';
            harnessDraft = buildHarnessCommandPrompt(projLabel);
            harnessConfirmOpen = !harnessConfirmOpen;
            renderUI();
          }
        ),
        mkAct('Models', 'List all models currently available in AI Studio', false, async () => {
          if (!PWR || typeof PWR.listAvailableModelsDom !== 'function') return;
          const res = await PWR.listAvailableModelsDom(document);
          showToast(res.ok ? `Models (${res.models.length}): ${res.models.slice(0, 4).join(', ')}` : 'Model selector not found.', !res.ok);
          addLog({ kind: 'info', label: `Models: ${res.models.length} detected`, ok: res.ok });
        })
      );
      pwrCard.append(actGrid);

      if (harnessConfirmOpen) {
        const cBox = document.createElement('div');
        cBox.className = 'confirm-box';
        const cTitle = document.createElement('div');
        cTitle.className = 'confirm-title';
        cTitle.textContent = `Confirm sending ${HARNESS_COMMAND} prompt?`;
        const cNote = document.createElement('div');
        cNote.className = 'muted';
        cNote.textContent = 'This will inject and submit the built-in Rebound Harness command into the AI Studio composer.';
        const cTa = Object.assign(document.createElement('textarea'), {
          value: harnessDraft || buildHarnessCommandPrompt(''),
        });
        cTa.addEventListener('input', () => { harnessDraft = cTa.value; });
        const cRow = document.createElement('div');
        cRow.className = 'row';
        const bSendHarness = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'btn primary sm',
          textContent: `Send ${HARNESS_COMMAND}`,
        });
        bSendHarness.addEventListener('click', async () => {
          const promptText = String(harnessDraft || buildHarnessCommandPrompt('')).trim();
          if (!promptText) return;
          harnessConfirmOpen = false;
          renderUI();
          const sentOk = await submitPromptToAiStudio(promptText, []);
          showToast(
            sentOk ? `Sent ${HARNESS_COMMAND} prompt to AI Studio.` : 'Could not submit /rebound-harness prompt — chat box not found, in use, or holding your own text.',
            !sentOk
          );
          addLog({ kind: 'harness', label: sentOk ? `Sent ${HARNESS_COMMAND} prompt` : `Failed to send ${HARNESS_COMMAND}`, ok: Boolean(sentOk) });
        });
        const bCancelHarness = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'btn sm',
          textContent: 'Cancel',
        });
        bCancelHarness.addEventListener('click', () => {
          harnessConfirmOpen = false;
          renderUI();
        });
        cRow.append(bSendHarness, bCancelHarness);
        cBox.append(cTitle, cNote, cTa, cRow);
        pwrCard.append(cBox);
      }

      if (surface === 'build' || selectedProjects.length) {
        const buildRow = document.createElement('div');
        buildRow.className = 'row';
        const bSyncBuild = mkAct(
          'Sync Build Code -> Local',
          'Extract file-tagged code blocks from latest response and write locally via write_files (undoable)',
          !selectedProjects.length,
          () => syncBuildCodeToLocal()
        );
        bSyncBuild.style.flex = '1';
        buildRow.append(bSyncBuild);
        pwrCard.append(buildRow);
      }

      // Collapsible Multi-Tab Swarm & AI Studio Surfaces (Compare / Build / Live)
      if (isDirect && !window.__reboundUserscriptMode) {
        const swDet = document.createElement('details');
        swDet.className = 'preview-box';
        swDet.open = openDetailsKeys.has('swarm');
        swDet.addEventListener('toggle', () => {
          if (swDet.open) openDetailsKeys.add('swarm');
          else openDetailsKeys.delete('swarm');
        });
        const swSum = document.createElement('summary');
        swSum.textContent = 'Swarm (Worktrees) & Surfaces (Compare / Build / Live)';
        const swBody = document.createElement('div');
        swBody.style.display = 'flex';
        swBody.style.flexDirection = 'column';
        swBody.style.gap = '6px';
        swBody.style.marginTop = '6px';

        const surfRow = document.createElement('div');
        surfRow.className = 'row';
        surfRow.append(
          mkAct('Compare', 'Open AI Studio Compare mode tab', false, () => sendBg({ type: 'OPEN_SURFACE_TAB', surface: 'compare', sourceUrl: location.href }).then(() => showToast('Opened Compare tab.', false))),
          mkAct('Build / Apps', 'Open AI Studio Build / Apps tab', false, () => sendBg({ type: 'OPEN_SURFACE_TAB', surface: 'build', sourceUrl: location.href }).then(() => showToast('Opened Build / Apps tab.', false))),
          mkAct('Live', 'Open AI Studio Stream Realtime (Live) tab', false, () => sendBg({ type: 'OPEN_SURFACE_TAB', surface: 'live', sourceUrl: location.href }).then(() => showToast('Opened Live Realtime tab.', false))),
          mkAct('Speech TTS', 'Open AI Studio Generate Speech (Gemini 3.8 Flash TTS) tab', false, () => sendBg({ type: 'OPEN_SURFACE_TAB', surface: 'speech', sourceUrl: location.href }).then(() => showToast('Opened Speech TTS tab.', false))),
          mkAct('Agents', 'Open AI Studio Managed Agents Dashboard tab', false, () => sendBg({ type: 'OPEN_SURFACE_TAB', surface: 'agents', sourceUrl: location.href }).then(() => showToast('Opened Managed Agents tab.', false)))
        );
        swBody.append(surfRow);

        const swTa = Object.assign(document.createElement('textarea'), {
          placeholder: 'Parallel worker tasks (1 per line):\nWorker 1: implement backend\nWorker 2: add unit tests',
          value: swarmTasksText,
        });
        swTa.addEventListener('input', () => { swarmTasksText = swTa.value; });
        const swOpts = document.createElement('div');
        swOpts.className = 'row muted';
        const wtLbl = document.createElement('label');
        wtLbl.className = 'row';
        const wtCb = Object.assign(document.createElement('input'), { type: 'checkbox', checked: swarmUseWorktrees });
        wtCb.addEventListener('change', () => { swarmUseWorktrees = wtCb.checked; });
        wtLbl.append(wtCb, document.createTextNode('Git worktrees'));
        const cmpLbl = document.createElement('label');
        cmpLbl.className = 'row';
        const cmpCb = Object.assign(document.createElement('input'), { type: 'checkbox', checked: swarmOpenCompare });
        cmpCb.addEventListener('change', () => { swarmOpenCompare = cmpCb.checked; });
        cmpLbl.append(cmpCb, document.createTextNode('+ Compare tab'));
        swOpts.append(wtLbl, cmpLbl);

        const swBtns = document.createElement('div');
        swBtns.className = 'row';
        const bLaunchSwarm = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'btn primary sm',
          textContent: 'Launch Swarm',
          disabled: !selectedProjects.length,
        });
        bLaunchSwarm.style.flex = '1';
        bLaunchSwarm.addEventListener('click', async () => {
          const lines = swarmTasksText.split(/\r?\n/).map(s => s.trim()).filter(Boolean);
          if (!lines.length) {
            showToast('Enter at least 1 worker task (one per line).', true);
            return;
          }
          const targetProj = selectedProjects[0] ? selectedProjects[0].name : '';
          const resp = await sendBg({
            type: 'SPAWN_SWARM',
            sourceUrl: location.href,
            project: targetProj,
            goal: detectChatTitle() || `Swarm on ${targetProj}`,
            tasks: lines,
            useWorktrees: swarmUseWorktrees,
            openCompare: swarmOpenCompare,
          });
          if (resp && resp.ok) {
            showToast(`Spawned ${resp.count} Swarm worker tab(s)${resp.compareOpened ? ' + Compare reviewer' : ''}.`, false);
            addLog({ kind: 'info', label: `Swarm launched (${resp.count} workers)`, ok: true });
          } else {
            showToast((resp && resp.error) || 'Swarm launch failed.', true);
          }
        });
        const bStopSwarm = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'btn danger sm',
          textContent: 'Stop',
        });
        bStopSwarm.addEventListener('click', async () => {
          await sendBg({ type: 'STOP_SWARM' });
          showToast('Closed Swarm worker tabs.', false);
          addLog({ kind: 'info', label: 'Swarm stopped', ok: true });
        });
        swBtns.append(bLaunchSwarm, bStopSwarm);
        swBody.append(swTa, swOpts, swBtns);
        swDet.append(swSum, swBody);
        pwrCard.append(swDet);
      }
      drawer.append(pwrCard);
    }

    // Extension-only connection card (never shown in Direct CDP mode)
    if (!isDirect) {
      const extCard = document.createElement('div');
      extCard.className = 'card';
      const extHead = document.createElement('strong');
      extHead.textContent = 'Extension connection';
      extCard.append(extHead);
      for (const p of bridgeState.projects) {
        const item = document.createElement('div');
        item.className = 'proj';
        const pCustom = isCustomProjectIcon(p);
        const pImg = makeIconImg(getProjectIconSrc(p), pCustom ? 'proj-ico custom' : 'proj-ico', pCustom ? 26 : 20, p.name);
        if (pImg) item.append(pImg);
        const meta = document.createElement('div');
        meta.className = 'proj-meta';
        const nm = document.createElement('div');
        nm.className = 'proj-name';
        nm.textContent = p.name;
        const sub = document.createElement('div');
        sub.className = 'proj-sub' + (p.lastError ? ' err' : '');
        sub.textContent = p.connected ? 'Connected · ' + p.toolCount + ' tools' : (p.lastError || 'Disconnected');
        meta.append(nm, sub);
        const bRm = Object.assign(document.createElement('button'), { className: 'btn sm', textContent: '×', title: 'Remove' });
        bRm.addEventListener('click', async () => {
          const r = await sendBg({ type: 'REMOVE_PROJECT', projectId: p.id });
          if (r && r.state) bridgeState = r.state;
          renderUI();
        });
        item.append(meta);
        if (!window.__reboundUserscriptMode) item.append(bRm); // the userscript server refuses REMOVE_PROJECT
        extCard.append(item);
      }
      const impInput = document.createElement('textarea');
      impInput.placeholder = 'Paste Rebound AI Studio bundle JSON or http://127.0.0.1:PORT/mcp/TOKEN';
      const impBtn = Object.assign(document.createElement('button'), { className: 'btn primary sm', textContent: '+ Connect project(s)' });
      impBtn.addEventListener('click', async () => {
        const raw = impInput.value.trim();
        if (!raw) return;
        impBtn.disabled = true;
        const r = await sendBg({ type: 'IMPORT_BUNDLE', rawText: raw });
        impBtn.disabled = false;
        if (r && r.ok && r.state) {
          bridgeState = r.state;
          impInput.value = '';
          renderUI();
          showToast('Connected ' + r.importedCount + ' project(s). Click Inject / Update instructions when ready.', false);
        } else {
          showToast((r && r.error) || 'Invalid bundle or URL.', true);
        }
      });
      if (!window.__reboundUserscriptMode) extCard.append(impInput, impBtn); // nor IMPORT_BUNDLE
      drawer.append(extCard);
    }

    // Recent tool log
    if (activityLog.length) {
      const logCard = document.createElement('div');
      logCard.className = 'card';
      const lh = document.createElement('strong');
      lh.textContent = 'Live tool activity';
      const list = document.createElement('div');
      list.className = 'log';
      for (const entry of activityLog) {
        const row = document.createElement('div');
        row.className = 'log-item' + (entry.ok ? '' : ' err');
        const left = document.createElement('span');
        left.textContent = (entry.ok ? '✓ ' : '✕ ') + entry.label + (entry.detail ? ' — ' + entry.detail : '');
        const right = document.createElement('span');
        right.className = 'muted';
        right.textContent = typeof entry.ms === 'number' ? entry.ms + 'ms' : entry.ts;
        row.append(left, right);
        list.append(row);
      }
      logCard.append(lh, list);
      drawer.append(logCard);
    }
    if (prevDrawerScrollTop > 0) {
      drawer.scrollTop = prevDrawerScrollTop;
    }
  }

  pill.addEventListener('click', ev => {
    ev.stopPropagation();
    if (pillDragMoved) {
      pillDragMoved = false;
      return;
    }
    if (pillCollapsed) {
      pillCollapsed = false;
      try { localStorage.setItem('rebound_aistudio_pill_collapsed_v1', '0'); } catch { /* ignore */ }
      renderUI();
      return;
    }
    drawerOpen = !drawerOpen;
    renderUI(true);
    if (drawerOpen) {
      refreshBridgeState(false).catch(() => {});
    }
  });

  // ---- Boot ----

  async function init() {
    if (document.readyState === 'loading' || !document.body) {
      await new Promise(resolve => {
        if (document.body) return resolve();
        document.addEventListener('DOMContentLoaded', () => resolve(), { once: true });
        const waitBody = setInterval(() => {
          if (document.body) {
            clearInterval(waitBody);
            resolve();
          }
        }, 50);
      });
    }
    mountHost();
    renderPill();
    positionWrapAboveChatBar(true);
    snapshotExistingHistory();
    if (PWR && typeof PWR.installPassiveNetworkTelemetry === 'function') {
      PWR.installPassiveNetworkTelemetry(updateTelemetry);
    }
    if (PWR && typeof PWR.setHumanActor === 'function' && typeof window.__reboundCdpSend === 'function') {
      PWR.setHumanActor(sendBg, { showVirtualCursor: true });
    }
    const r = await sendBg({ type: 'GET_STATE', autoConnect: true });
    initialStateLoaded = true;
    if (r && r.state) {
      bridgeState = r.state;
      syncRuntimeFromBridgeSettings();
    }
    lastStateRefreshAt = Date.now();
    consumeAiStudioPendingConfig(null);
    publishAiStudioAutoState();
    renderUI();
    deliverPendingSeedPrompt().catch(() => {});
    if (bridgeState.systemPrompt && bridgeState.settings && bridgeState.settings.autoInject) {
      ensurePersistentInjection().catch(() => {});
      setTimeout(() => { ensurePersistentInjection().catch(() => {}); }, 1500);
    }

    const onWinFocus = () => {
      if (!isOwnerActive()) return;
      positionWrapAboveChatBar();
      refreshBridgeState(false).catch(() => {});
    };
    const onWinResize = () => {
      if (!isOwnerActive()) return;
      positionWrapAboveChatBar();
    };
    const onVisChange = () => {
      if (!isOwnerActive()) return;
      if (!document.hidden) {
        positionWrapAboveChatBar();
        refreshBridgeState(false).catch(() => {});
      }
    };
    window.addEventListener('focus', onWinFocus);
    window.addEventListener('resize', onWinResize);
    document.addEventListener('visibilitychange', onVisChange);

    let lastGenerationCheckAt = 0;
    const observer = new MutationObserver(muts => {
      if (!isOwnerActive()) return;
      if (muts.every(m => m.target && host.contains(m.target))) return;
      // The scan below waits for a quiet page: a short answer could start and end before it.
      if ((!generationSeen || isThreadUnsaved()) && Date.now() - lastGenerationCheckAt >= 100) {
        lastGenerationCheckAt = Date.now();
        if (!syncConversation() && isGenerating()) noteGeneration();
      }
      if (scanTimer) clearTimeout(scanTimer);
      scanTimer = setTimeout(() => {
        positionWrapAboveChatBar();
        scanLatestTurn().catch(() => {});
      }, 120);
    });
    const observeTarget = document.body || document.documentElement;
    if (observeTarget) {
      observer.observe(observeTarget, { childList: true, subtree: true, characterData: true });
    }

    const runAiStudioHostTick = () => {
      if (!isOwnerActive()) {
        unmountSelf();
        return;
      }
      mountHost();
      if (Date.now() - lastStateRefreshAt >= 15000) {
        refreshBridgeState(false).catch(() => {});
      }
      scanLatestTurn().catch(() => {});
    };
    let unsubCdpTick = () => {};
    // Host-driven unthrottled tick (CDP or real-time Extension SSE port) keeps background AI Studio tabs alive.
    if (typeof window.__reboundOnCdpTick === 'function') {
      unsubCdpTick = window.__reboundOnCdpTick(runAiStudioHostTick);
    }
    let extTickPort = null;
    let extTickReconnectTimer = null;
    let extTickStopped = false;
    function connectAiStudioExtTick() {
      if (extTickStopped || typeof window.__reboundCdpSend === 'function') return;
      if (typeof chrome === 'undefined' || !chrome.runtime || typeof chrome.runtime.connect !== 'function') return;
      try {
        const port = chrome.runtime.connect({ name: 'rebound-tab-tick' });
        extTickPort = port;
        port.onMessage.addListener(msg => {
          if (msg && msg.type === 'REBOUND_EXT_TICK') runAiStudioHostTick();
        });
        port.onDisconnect.addListener(() => {
          if (extTickPort === port) extTickPort = null;
          if (!extTickStopped && !extTickReconnectTimer) {
            extTickReconnectTimer = setTimeout(() => {
              extTickReconnectTimer = null;
              connectAiStudioExtTick();
            }, 5000);
          }
        });
      } catch { /* ignore */ }
    }
    connectAiStudioExtTick();
    const unsubExtTick = () => {
      extTickStopped = true;
      if (extTickReconnectTimer) { clearTimeout(extTickReconnectTimer); extTickReconnectTimer = null; }
      if (extTickPort) {
        try { extTickPort.disconnect(); } catch { /* ignore */ }
        extTickPort = null;
      }
    };

    // Light fallback interval for route transitions & host re-mount
    const fallbackInterval = setInterval(() => {
      if (!isOwnerActive()) {
        unmountSelf();
        return;
      }
      mountHost();
      positionWrapAboveChatBar();
      scanLatestTurn().catch(() => {});
    }, 1500);

    const onExternalConfigure = ev => {
      if (!isOwnerActive()) return;
      consumeAiStudioPendingConfig(ev && ev.detail);
    };
    document.addEventListener('rebound-autocontinue-configure', onExternalConfigure);
    window.__reboundAutoContinueControl = {
      configure: applyAiStudioExternalConfig,
      getState: getAiStudioAutoStateSnapshot,
    };

    const onTakeover = ev => {
      const det = ev && ev.detail;
      if (!det || det.instanceId === instanceId) return;
      // Direct CDP always wins over extension; same transport newer mount also replaces cleanly.
      if (det.transport === 'cdp' || det.transport === transportKind) {
        unmountSelf();
      }
    };
    document.addEventListener('rebound-aistudio-takeover', onTakeover);

    let unmounted = false;
    function unmountSelf() {
      // Not `dead`: a reloaded extension sets it first, and everything below would stay on the page.
      if (unmounted) return;
      unmounted = true;
      dead = true;
      aborted = true;
      try { unsubCdpTick(); } catch { /* ignore */ }
      try { unsubExtTick(); } catch { /* ignore */ }
      if (scanTimer) { clearTimeout(scanTimer); scanTimer = null; }
      if (stabilityTimer) { clearTimeout(stabilityTimer); stabilityTimer = null; }
      if (toastTimer) { clearTimeout(toastTimer); toastTimer = null; }
      clearInterval(fallbackInterval);
      observer.disconnect();
      window.removeEventListener('focus', onWinFocus);
      window.removeEventListener('resize', onWinResize);
      document.removeEventListener('visibilitychange', onVisChange);
      document.removeEventListener('pointerdown', onDocPointerDown, true);
      document.removeEventListener('keydown', onDocKeydown, true);
      document.removeEventListener('click', onDocClick, true);
      document.removeEventListener('rebound-aistudio-takeover', onTakeover);
      document.removeEventListener('rebound-autocontinue-configure', onExternalConfigure);
      if (host.isConnected) host.remove();
      if (docRoot && docRoot.dataset && docRoot.dataset.reboundAistudioOwner === instanceId) {
        delete docRoot.dataset.reboundAistudioOwner;
        delete docRoot.dataset.reboundAistudioTransport;
        delete docRoot.dataset.reboundAistudioVersion;
        delete docRoot.dataset.reboundAcState;
      }
      window.__reboundAiStudioBridgeLoaded = false;
      delete window.__reboundAutoContinueControl;
    }

    window.__reboundAiStudioBridgeUnmount = unmountSelf;
  }

  init().catch(err => {
    // A silent failure here leaves the page without any bridge: always say why.
    try { console.error('[rebound-mcp] AI Studio bridge failed to start:', err); } catch { /* ignore */ }
  });
})();
